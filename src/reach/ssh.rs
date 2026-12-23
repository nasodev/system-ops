// 다른 장비에 닿는 ssh 명령을 만들고, 닿지 못했을 때 ssh가 stderr에 남긴 글에서 까닭과 마지막 줄을 가립니다.
// 옵션은 설계의 줄을 위에서 아래로 그대로 잇고, 별칭은 옵션이 되지 않게 -- 뒤에 둡니다.

use std::process::Command;

use super::{Edge, non_empty, unsafe_to_show};
use crate::report::DeviceReason;

// 설계의 옵션 줄입니다. 터미널 없이 묻지 않고 실패하고, 키 에이전트와 포트를 빌려주지 않고, 연결을 함께 쓰지 않고,
// ~/.ssh/config의 명령이 끼지 않게 하고, 모르는 호스트 키를 받지 않으며 known_hosts를 고치지 않습니다.
// 사용자의 ~/.ssh/config가 같은 옵션을 달리 적었어도 명령 줄이 이깁니다.
// ConnectTimeout=10은 글에 박힌 값이고 Limits의 connect와 잇지 않습니다.
const OPTIONS: [&str; 31] = [
    "-T",
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "ServerAliveInterval=5",
    "-o",
    "ServerAliveCountMax=3",
    "-o",
    "ForwardAgent=no",
    "-o",
    "ForwardX11=no",
    "-o",
    "ClearAllForwardings=yes",
    "-o",
    "ControlMaster=no",
    "-o",
    "ControlPath=none",
    "-o",
    "RemoteCommand=none",
    "-o",
    "PermitLocalCommand=no",
    "-o",
    "StrictHostKeyChecking=yes",
    "-o",
    "CheckHostIP=no",
    "-o",
    "UpdateHostKeys=no",
    "-o",
    "LogLevel=ERROR",
];

// 다른 장비에 닿는 ssh 명령입니다. [-F <ssh_config>] + 설계의 옵션 줄 + `-- <별칭> /bin/sh -s`.
// 환경은 물려받고 LC_ALL=C와 SSH_ASKPASS_REQUIRE=never를 더합니다.
// 환경을 비우지 않는 것은 키 에이전트의 SSH_AUTH_SOCK을 물려받아야 해서입니다.
// 별칭은 여기서 보지 않습니다(띄우기 바로 전에 읽는 쪽이 봅니다).
pub fn ssh_command(edge: &Edge, alias: &str) -> Command {
    let mut cmd = Command::new(&edge.ssh);
    if let Some(config) = non_empty(&edge.ssh_config) {
        cmd.arg("-F").arg(config);
    }
    cmd.args(OPTIONS)
        .args(["--", alias, "/bin/sh", "-s"])
        .env("LC_ALL", "C")
        .env("SSH_ASKPASS_REQUIRE", "never");
    cmd
}

// 설계의 차례 그대로입니다. 위에서부터 먼저 맞는 글을 씁니다. ssh가 찍는 대소문자 그대로 찾습니다(REMOTE HOST IDENTIFICATION HAS CHANGED는 여러 줄 경고의 머리라 stderr 전체에서 찾습니다).
const REASONS: [(DeviceReason, &[&str]); 7] = [
    (
        DeviceReason::HostKey,
        &[
            "Host key verification failed",
            "REMOTE HOST IDENTIFICATION HAS CHANGED",
        ],
    ),
    (
        DeviceReason::Auth,
        &[
            "Permission denied",
            "No more authentication methods",
            "Too many authentication failures",
        ],
    ),
    (DeviceReason::NoHost, &["Could not resolve hostname"]),
    (DeviceReason::Timeout, &["timed out"]),
    (DeviceReason::Refused, &["Connection refused"]),
    (
        DeviceReason::NoRoute,
        &["No route to host", "Network is unreachable", "Host is down"],
    ),
    (
        DeviceReason::Closed,
        &[
            "Connection closed",
            "closed by remote host",
            "Connection reset",
            "kex_exchange_identification",
            "Broken pipe",
            "not responding",
        ],
    ),
];

// 경고에 붙이는 ssh 마지막 줄의 길이(글자 수)입니다. 바꿔 적은 뒤의 글자로 셉니다.
const LAST_LINE_CHARS: usize = 200;

// hello 없이 끝난 ssh의 stderr에서 닿지 못한 까닭을 고릅니다. REASONS의 차례대로 먼저 맞는 글이고,
// 맞는 글이 없으면 timed_out이면 Timeout, 255로 끝났고 stderr가 공백뿐이면 Closed, 그 밖은 Other입니다.
pub fn unreachable_reason(stderr: &[u8], timed_out: bool, code: Option<i32>) -> DeviceReason {
    let text = String::from_utf8_lossy(stderr);
    if let Some((reason, _)) = REASONS
        .iter()
        .find(|(_, texts)| texts.iter().any(|t| text.contains(t)))
    {
        return *reason;
    }
    if timed_out {
        DeviceReason::Timeout
    } else if code == Some(255) && text.trim().is_empty() {
        // LogLevel=ERROR로 띄우면 연결이 끊겼다는 글이 찍히지 않을 수 있어, 아무 글 없이 255로 끝난 ssh는 연결이 닫힌 것으로 봅니다.
        DeviceReason::Closed
    } else {
        DeviceReason::Other
    }
}

// stderr의 비지 않은 마지막 줄입니다. 앞뒤 공백을 떼고 그대로 보이면 안 되는 글자(unsafe_to_show)를 바꿔 적은 뒤 200글자에서 자릅니다.
// 줄이 없으면 None입니다.
pub fn last_line(stderr: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(stderr);
    let line = text.lines().map(str::trim).rfind(|line| !line.is_empty())?;
    // src/main.rs의 cell처럼 지우지 않고 char::escape_default로 바꿔 적습니다. cell은 제어 문자만 바꾸고, 여기서는 다른 장비가
    // 보낸 글이라 글의 방향을 바꾸는 문자와 unsafe_to_show의 목록에 든 보이지 않는 서식 문자, 줄·문단 나눔 문자도 바꿉니다.
    // 바꾼 뒤에 잘라서, 바꿔 적어 길어진 글도 경고에서 200글자를 넘지 않습니다.
    let mut escaped = String::with_capacity(line.len());
    for c in line.chars() {
        if unsafe_to_show(c) {
            escaped.extend(c.escape_default());
        } else {
            escaped.push(c);
        }
    }
    Some(escaped.chars().take(LAST_LINE_CHARS).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reach::tests::{command_args, env_dump, fake};
    use std::ffi::OsString;
    use std::path::PathBuf;

    // 설계의 ssh 명령 줄입니다(-F 없음, 별칭 demo-mini). 기대값은 설계의 글을 그대로 옮겼습니다.
    const DESIGNED: &str = "-T -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3 -o ForwardAgent=no -o ForwardX11=no -o ClearAllForwardings=yes -o ControlMaster=no -o ControlPath=none -o RemoteCommand=none -o PermitLocalCommand=no -o StrictHostKeyChecking=yes -o CheckHostIP=no -o UpdateHostKeys=no -o LogLevel=ERROR -- demo-mini /bin/sh -s";

    // 띄우지 않고 인자만 봅니다.
    #[test]
    fn ssh_command_is_the_designed_line_word_for_word() {
        let cmd = ssh_command(&Edge::new(PathBuf::from("/opt/demo-home")), "demo-mini");
        assert_eq!(cmd.get_program(), "ssh");
        assert_eq!(command_args(&cmd), DESIGNED.split(' ').collect::<Vec<_>>());
    }

    // -F는 값이 있고 비지 않을 때만 맨 앞에 붙고, 공백이 든 값도 한 인자입니다.
    #[test]
    fn ssh_config_is_given_with_f_only_when_set_and_not_empty() {
        let designed: Vec<&str> = DESIGNED.split(' ').collect();
        for (config, front) in [
            (None, vec![]),
            (Some(""), vec![]),
            (
                Some("/opt/demo/ssh_config"),
                vec!["-F", "/opt/demo/ssh_config"],
            ),
            (Some("~/demo ssh/config"), vec!["-F", "~/demo ssh/config"]),
        ] {
            let mut edge = Edge::new(PathBuf::from("/opt/demo-home"));
            edge.ssh_config = config.map(OsString::from);
            let expected: Vec<&str> = front.into_iter().chain(designed.iter().copied()).collect();
            assert_eq!(
                command_args(&ssh_command(&edge, "demo-mini")),
                expected,
                "{config:?}"
            );
        }
    }

    // 키 에이전트 때문에 환경을 물려받고, 두 값만 더합니다. 시험 프로세스의 PATH는 읽기만 합니다.
    #[test]
    fn ssh_keeps_the_environment_and_adds_lc_all_and_askpass_never() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake(dir.path(), "ssh", "/usr/bin/env > \"$0.env\"");
        let mut edge = Edge::new(PathBuf::from("/opt/demo-home"));
        edge.ssh = ssh.clone().into_os_string();
        let mut cmd = ssh_command(&edge, "demo-mini");
        let mut envs: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(name, value)| {
                (
                    name.to_string_lossy().into_owned(),
                    value.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        envs.sort();
        assert_eq!(
            envs,
            [
                ("LC_ALL".to_string(), Some("C".to_string())),
                ("SSH_ASKPASS_REQUIRE".to_string(), Some("never".to_string())),
            ]
        );
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let seen = env_dump(&ssh);
        let path = std::env::var("PATH").expect("시험 프로세스에 PATH가 있어야 합니다");
        for (name, value) in [
            ("LC_ALL", "C".to_string()),
            ("SSH_ASKPASS_REQUIRE", "never".to_string()),
            ("PATH", path),
        ] {
            assert!(seen.contains(&(name.to_string(), value)), "{seen:?}");
        }
    }

    // 닿지 못한 까닭은 stderr 전체에서 REASONS의 차례대로 먼저 맞는 글입니다. 대소문자를 가립니다.
    #[test]
    fn each_ssh_failure_text_gives_its_reason() {
        use DeviceReason::*;
        for (stderr, reason) in [
            ("Host key verification failed.\n", HostKey),
            (
                "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n",
                HostKey,
            ),
            (
                "demo-user@demo-mini: Permission denied (publickey,password).\n",
                Auth,
            ),
            (
                "Received disconnect from demo-mini port 22:2: Too many authentication failures\n",
                Auth,
            ),
            (
                "demo-user@demo-mini: No more authentication methods to try.\n",
                Auth,
            ),
            (
                "ssh: Could not resolve hostname demo-mini: nodename nor servname provided, or not known\n",
                NoHost,
            ),
            (
                "ssh: connect to host demo-mini port 22: Operation timed out\n",
                Timeout,
            ),
            (
                "ssh: connect to host demo-mini port 22: Connection refused\n",
                Refused,
            ),
            (
                "ssh: connect to host demo-mini port 22: No route to host\n",
                NoRoute,
            ),
            (
                "ssh: connect to host demo-mini port 22: Network is unreachable\n",
                NoRoute,
            ),
            (
                "ssh: connect to host demo-mini port 22: Host is down\n",
                NoRoute,
            ),
            ("Connection closed by demo-mini port 22\n", Closed),
            ("Connection to demo-mini closed by remote host.\n", Closed),
            (
                "Read from remote host demo-mini: Connection reset by peer\n",
                Closed,
            ),
            (
                "kex_exchange_identification: read: Connection reset by peer\n",
                Closed,
            ),
            ("client_loop: send disconnect: Broken pipe\n", Closed),
            ("Timeout, server demo-mini not responding.\n", Closed),
            ("demo-mini: something else went wrong\n", Other),
            // stderr의 줄 차례가 아니라 REASONS의 차례로 고릅니다.
            (
                "Permission denied (publickey).\nHost key verification failed.\n",
                HostKey,
            ),
            ("Connection refused\nOperation timed out\n", Timeout),
            ("permission denied\n", Other),
        ] {
            assert_eq!(
                unreachable_reason(stderr.as_bytes(), false, Some(255)),
                reason,
                "{stderr}"
            );
        }
        // 잘못된 UTF-8이 섞여도 나머지 글로 찾습니다.
        assert_eq!(
            unreachable_reason(
                b"\xff\xfe ssh: connect to host demo-mini port 22: Connection refused\n",
                false,
                Some(255)
            ),
            Refused
        );
        // 장비 제한에 걸렸는데 맞는 글이 없으면 timeout이고, 맞는 글이 있으면 그 글의 까닭입니다.
        assert_eq!(
            unreachable_reason(b"demo-mini: still waiting\n", true, None),
            Timeout
        );
        assert_eq!(unreachable_reason(b"", true, None), Timeout);
        assert_eq!(
            unreachable_reason(
                b"ssh: connect to host demo-mini port 22: Connection refused\n",
                true,
                None
            ),
            Refused
        );
    }

    // 경고에 붙는 ssh의 마지막 줄입니다. 바꿔 적은 뒤에 200글자에서 자릅니다.
    #[test]
    fn detail_is_the_last_non_empty_line_escaped_and_cut_at_200_characters() {
        assert_eq!(
            last_line(b"first line\nsecond line\n").as_deref(),
            Some("second line")
        );
        assert_eq!(
            last_line(b"only line\n\n   \n\t\n").as_deref(),
            Some("only line")
        );
        assert_eq!(
            last_line(b"  padded line  \r\n").as_deref(),
            Some("padded line")
        );
        assert_eq!(
            last_line(b"bell\x07 tab\tand esc\x1b[0m\n").as_deref(),
            Some("bell\\u{7} tab\\tand esc\\u{1b}[0m")
        );
        assert_eq!(
            last_line(b"bad \xff byte\n").as_deref(),
            Some("bad \u{fffd} byte")
        );
        // 글의 방향을 바꾸는 문자, unsafe_to_show의 목록에 든 보이지 않는 서식 문자, 줄·문단 나눔 문자도 제어 문자처럼 바꿔 적습니다.
        assert_eq!(
            last_line(
                "denied\u{202e}gnp.exe a\u{200b}b\u{2028}c\u{feff}d\u{61c}e\u{2066}f\n".as_bytes()
            )
            .as_deref(),
            Some("denied\\u{202e}gnp.exe a\\u{200b}b\\u{2028}c\\u{feff}d\\u{61c}e\\u{2066}f")
        );
        assert_eq!(
            last_line("가".repeat(300).as_bytes()),
            Some("가".repeat(200))
        );
        // ESC 하나가 여섯 글자(\u{1b})가 되어 33개와 두 글자가 남습니다.
        assert_eq!(
            last_line(&[0x1b; 100]),
            Some(format!("{}\\u", "\\u{1b}".repeat(33)))
        );
        assert_eq!(last_line(b""), None);
        assert_eq!(last_line(b"\n  \n\t\n"), None);
    }
}
