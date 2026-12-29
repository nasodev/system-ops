// git 자식의 환경, 옵션, ssh의 글, 명령 넷의 인자입니다. 환경 변수를 읽지 않습니다(바깥의 값은 Outer로 받습니다).

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use crate::copy::address::{Address, Kind};
use crate::copy::reason::Reason;
use crate::paths;

// 명령 2·3·4에 주는 `-c` 아홉입니다(8.4의 차례 그대로).
pub const C_OPTIONS: [&str; 9] = [
    "credential.helper=",
    "core.askPass=",
    "http.emptyAuth=false",
    "http.followRedirects=false",
    "core.fsmonitor=false",
    "gc.auto=0",
    "maintenance.auto=false",
    "fetch.fsckObjects=true",
    "core.hooksPath=/dev/null",
];

// 있으면 넘기는 프록시 변수 여섯입니다(8.4).
pub const PROXY_NAMES: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "NO_PROXY",
    "no_proxy",
    "ALL_PROXY",
    "all_proxy",
];

// system-ops 프로세스에서 읽어 넘기는 것입니다(읽는 자리는 src/main.rs와 src/agent/unattended.rs의 Real).
pub struct Outer {
    pub path: Option<OsString>,
    pub proxies: Vec<(&'static str, OsString)>,
}

// PATH와 프록시 여섯만 묻습니다. 있는 것만 담고 빈 값도 그대로 담습니다.
pub fn outer(var: impl Fn(&str) -> Option<OsString>) -> Outer {
    let path = var("PATH");
    let proxies = PROXY_NAMES
        .iter()
        .filter_map(|name| var(name).map(|value| (*name, value)))
        .collect();
    Outer { path, proxies }
}

// `/`로 시작하고 영문자·숫자·`.`·`_`·`-`·`/`뿐인가(ssh에 줄 풀어 쓴 절대 경로, 다31).
pub fn path_ok(path: &str) -> bool {
    path.starts_with('/')
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
}

// 풀어 쓴 절대 경로 둘입니다(글자 검사를 지난 것).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    file: String,
    known_hosts: String,
}

// https는 Ok(None)입니다. ssh: key 없음 → NoKey, 풀어 쓴 두 경로의 글자 → OddPath, 보통 파일이 아님 → NoKey.
// 열쇠 자리의 심볼릭 링크는 따라가지 않습니다(symlink_metadata). 프로세스의 HOME을 읽지 않고 준 홈만 씁니다.
pub fn key_for(address: &Address, key: Option<&str>, home: &Path) -> Result<Option<Key>, Reason> {
    if !address.is_ssh() {
        return Ok(None);
    }
    let Some(key) = key else {
        return Err(Reason::NoKey);
    };
    let file = paths::expand_tilde_with(key, home);
    let known_hosts = home.join(".ssh/known_hosts");
    let (Some(file_text), Some(known_text)) = (file.to_str(), known_hosts.to_str()) else {
        return Err(Reason::OddPath);
    };
    if !path_ok(file_text) || !path_ok(known_text) {
        return Err(Reason::OddPath);
    }
    match std::fs::symlink_metadata(&file) {
        Ok(meta) if meta.is_file() => Ok(Some(Key {
            file: file_text.to_string(),
            known_hosts: known_text.to_string(),
        })),
        _ => Err(Reason::NoKey),
    }
}

// 8.4의 ssh의 글 한 줄입니다. 경로 둘은 글자 검사를 지난 것이라 따옴표 없이 그대로 넣습니다.
pub fn ssh_line(key: &Key) -> String {
    format!(
        "ssh -F /dev/null -o BatchMode=yes -o IdentitiesOnly=yes -o IdentityFile={} -o IdentityAgent=none -o PreferredAuthentications=publickey -o StrictHostKeyChecking=yes -o UserKnownHostsFile={} -o ForwardAgent=no -o ClearAllForwardings=yes -o ControlMaster=no -o ControlPath=none -o PermitLocalCommand=no -o CheckHostIP=no -o UpdateHostKeys=no -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -o LogLevel=ERROR",
        key.file, key.known_hosts
    )
}

// 8.3의 git 명령 넷입니다. 이 밖의 명령은 없습니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Call<'a> {
    Init,
    LsRemote,
    Fetch { branch: &'a str },
    SymbolicRef { branch: &'a str },
}

// 8.3의 넷의 인자입니다. 2·3·4는 `-c` 아홉 → `-C <폴더>` → 하위 명령이고, 1(init)에는 `-c`가 없습니다.
// 낱말마다 인자 하나입니다(셸을 거치지 않습니다).
// branch는 여기서 보지 않고 refspec에 그대로 넣습니다: 부르는 쪽이 먼저 base_problem을 지나게 한 이름이어야 합니다.
pub fn args(call: &Call, dir: &Path) -> Vec<OsString> {
    let words: Vec<String> = match call {
        Call::Init => return vec!["init".into(), "-q".into(), "--template=".into(), dir.into()],
        Call::LsRemote => ["ls-remote", "--symref", "--", "origin", "HEAD"]
            .map(String::from)
            .to_vec(),
        Call::Fetch { branch } => vec![
            "fetch".into(),
            "--no-tags".into(),
            "--no-recurse-submodules".into(),
            "--".into(),
            "origin".into(),
            format!("+refs/heads/{branch}:refs/remotes/origin/{branch}"),
        ],
        Call::SymbolicRef { branch } => vec![
            "symbolic-ref".into(),
            "refs/remotes/origin/HEAD".into(),
            format!("refs/remotes/origin/{branch}"),
        ],
    };
    let mut out: Vec<OsString> = Vec::new();
    for option in C_OPTIONS {
        out.push("-c".into());
        out.push(option.into());
    }
    out.push("-C".into());
    out.push(dir.into());
    out.extend(words.into_iter().map(OsString::from));
    out
}

// git 자식 하나가 받을 것입니다. `copies`는 `<데이터 폴더>/copies`, `temp_home`은 이 실행의 임시 HOME입니다.
pub struct Site<'a> {
    pub outer: &'a Outer,
    pub temp_home: &'a Path,
    pub copies: &'a Path,
    pub address: &'a Address,
    pub key: Option<&'a Key>,
}

// 받는 전송의 목록. ssh 주소인데 열쇠가 없으면(부르는 쪽의 잘못) ssh를 빼 git이 사용자의 ssh를 띄우지 못하게 한다.
fn transports(address: &Address, key: Option<&Key>) -> &'static str {
    match address.kind() {
        Kind::Ssh if key.is_none() => "https",
        Kind::Https | Kind::Ssh => "https:ssh",
        #[cfg(test)]
        Kind::Local => "https:ssh:file",
    }
}

// 8.4의 이름만 8.4의 차례로 줍니다. PATH는 바깥에 있을 때만, ssh의 둘은 ssh 주소에 열쇠가 있을 때만 넣습니다.
pub fn env_for(site: &Site) -> Vec<(String, OsString)> {
    let mut out: Vec<(String, OsString)> = Vec::new();
    if let Some(path) = &site.outer.path {
        out.push(("PATH".into(), path.clone()));
    }
    out.push(("HOME".into(), site.temp_home.into()));
    out.push(("LC_ALL".into(), "C".into()));
    for (name, value) in &site.outer.proxies {
        if PROXY_NAMES.contains(name) {
            out.push((name.to_string(), value.clone()));
        }
    }
    for (name, value) in [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("GIT_ALLOW_PROTOCOL", transports(site.address, site.key)),
    ] {
        out.push((name.into(), value.into()));
    }
    out.push(("GIT_CEILING_DIRECTORIES".into(), site.copies.into()));
    out.push(("GIT_HTTP_LOW_SPEED_LIMIT".into(), "1000".into()));
    out.push(("GIT_HTTP_LOW_SPEED_TIME".into(), "20".into()));
    if let (true, Some(key)) = (site.address.is_ssh(), site.key) {
        out.push(("GIT_SSH_COMMAND".into(), ssh_line(key).into()));
        out.push(("GIT_SSH_VARIANT".into(), "ssh".into()));
    }
    out
}

// git을 띄울 명령입니다. 환경을 비운 뒤 env_for의 것만 넣고, 작업 폴더는 `copies`입니다(system-ops를 돌린 폴더를 git이 보지 않게).
// 이름만 줍니다: 자식의 PATH에서 찾습니다.
// `copies` 폴더(site.copies)는 여기서 만들지 않습니다: 부르는 쪽이 부르기 전에 그 폴더가 있게 합니다(없으면 띄우지 못합니다).
pub fn command(call: &Call, dir: &Path, site: &Site) -> Command {
    let mut cmd = Command::new("git");
    cmd.args(args(call, dir))
        .env_clear()
        .envs(env_for(site))
        .current_dir(site.copies);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy::address::parse;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    const SITE: &str = "https://example.com/demo/demo-site.git";
    const BLOG: &str = "git@example.com:demo/demo-blog.git";
    const HOME: &str = "/opt/demo-home";
    const KEY: &str = "~/.ssh/demo-blog-read";
    const TEMP_HOME: &str = "/opt/demo-home/data/copy-home/00112233445566778899aabbccddeeff";
    const COPIES: &str = "/opt/demo-home/data/copies";
    const DIR: &str = "/opt/demo-home/data/copies/0123456789abcdef0123456789abcdef";
    const SSH_TEXT: &str = "ssh -F /dev/null -o BatchMode=yes -o IdentitiesOnly=yes -o IdentityFile=<열쇠> -o IdentityAgent=none -o PreferredAuthentications=publickey -o StrictHostKeyChecking=yes -o UserKnownHostsFile=<홈>/.ssh/known_hosts -o ForwardAgent=no -o ClearAllForwardings=yes -o ControlMaster=no -o ControlPath=none -o PermitLocalCommand=no -o CheckHostIP=no -o UpdateHostKeys=no -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -o LogLevel=ERROR";
    const C_NINE: &str = "-c credential.helper= -c core.askPass= -c http.emptyAuth=false -c http.followRedirects=false -c core.fsmonitor=false -c gc.auto=0 -c maintenance.auto=false -c fetch.fsckObjects=true -c core.hooksPath=/dev/null";

    fn blog() -> Address {
        parse(BLOG).unwrap()
    }
    fn demo_key() -> Key {
        Key {
            file: format!("{HOME}/.ssh/demo-blog-read"),
            known_hosts: format!("{HOME}/.ssh/known_hosts"),
        }
    }
    fn bare(path: &str) -> Outer {
        Outer {
            path: Some(path.into()),
            proxies: Vec::new(),
        }
    }
    fn site<'a>(given: &'a Outer, address: &'a Address, key: Option<&'a Key>) -> Site<'a> {
        Site {
            outer: given,
            temp_home: Path::new(TEMP_HOME),
            copies: Path::new(COPIES),
            address,
            key,
        }
    }
    fn pairs(list: Vec<(String, OsString)>) -> Vec<(String, String)> {
        list.into_iter()
            .map(|(name, value)| (name, value.to_string_lossy().into_owned()))
            .collect()
    }
    fn words(list: &[OsString]) -> Vec<String> {
        list.iter()
            .map(|word| word.to_string_lossy().into_owned())
            .collect()
    }
    fn split(text: &str) -> Vec<String> {
        text.split(' ').map(String::from).collect()
    }
    // 8.4의 이름과 값을 8.4의 차례로(ssh 주소, PATH 있음, 프록시 없음).
    fn designed(path: &str, home: &str, copies: &str, ssh: &str) -> Vec<(String, String)> {
        [
            ("PATH", path),
            ("HOME", home),
            ("LC_ALL", "C"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_OPTIONAL_LOCKS", "0"),
            ("GIT_ALLOW_PROTOCOL", "https:ssh"),
            ("GIT_CEILING_DIRECTORIES", copies),
            ("GIT_HTTP_LOW_SPEED_LIMIT", "1000"),
            ("GIT_HTTP_LOW_SPEED_TIME", "20"),
            ("GIT_SSH_COMMAND", ssh),
            ("GIT_SSH_VARIANT", "ssh"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .to_vec()
    }
    // .ssh 폴더와 보통 파일 .ssh/demo-blog-read를 가진 임시 홈. 임시 폴더의 경로가 글자 규칙을 지나야 아래 시험들이 뜻을 가진다.
    fn home_with_key() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        assert!(path_ok(home.path().to_str().unwrap()), "{:?}", home.path());
        std::fs::create_dir(home.path().join(".ssh")).unwrap();
        std::fs::write(home.path().join(".ssh/demo-blog-read"), "demo\n").unwrap();
        home
    }
    // src/copy 바로 아래 .rs 파일 모두의 시험 밖 글을 (파일 이름, 줄)로 준다. 주석 줄은 뺀다.
    fn product_lines() -> Vec<(String, String)> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/copy")).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() || path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let (name, text) = (
                path.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&path).unwrap(),
            );
            let own = text.split("mod tests {").next().unwrap();
            out.extend(
                own.lines()
                    .filter(|line| !line.trim_start().starts_with("//"))
                    .map(|line| (name.clone(), line.to_string())),
            );
        }
        assert!(
            ["env.rs", "address.rs", "reason.rs"]
                .iter()
                .all(|file| out.iter().any(|(name, _)| name == file))
        );
        out
    }

    #[test]
    fn the_environment_is_the_designed_names_only() {
        let (given, address, key) = (bare("/opt/demo-bin:/usr/bin"), blog(), demo_key());
        assert_eq!(
            pairs(env_for(&site(&given, &address, Some(&key)))),
            designed("/opt/demo-bin:/usr/bin", TEMP_HOME, COPIES, &ssh_line(&key))
        );
        // PATH가 없는 프로세스에서는 PATH를 넣지 않는다(빈 값으로도 넣지 않는다).
        let none = Outer {
            path: None,
            proxies: Vec::new(),
        };
        assert_eq!(
            pairs(env_for(&site(&none, &address, Some(&key)))),
            designed("", TEMP_HOME, COPIES, &ssh_line(&key))[1..]
        );
        // ssh 주소에 열쇠 없이 지은 환경(부르는 쪽의 잘못)으로는 ssh를 띄울 수 없다: ssh의 글이 없고 전송 목록에 ssh가 없다.
        let closed = pairs(env_for(&site(&given, &address, None)));
        assert!(
            !closed.iter().any(|(name, _)| name.starts_with("GIT_SSH")),
            "{closed:?}"
        );
        assert!(
            closed.contains(&("GIT_ALLOW_PROTOCOL".to_string(), "https".to_string())),
            "{closed:?}"
        );
    }

    #[test]
    fn the_parent_environment_is_not_inherited() {
        // outer는 PATH와 프록시 여섯만 묻는다(SSH_AUTH_SOCK, GIT_ASKPASS, SSH_ASKPASS, GIT_DIR는 묻지도 않는다).
        let asked = std::cell::RefCell::new(Vec::new());
        let all = outer(|name| {
            asked.borrow_mut().push(name.to_string());
            Some("demo".into())
        });
        assert_eq!(
            *asked.borrow(),
            [
                "PATH",
                "HTTPS_PROXY",
                "https_proxy",
                "NO_PROXY",
                "no_proxy",
                "ALL_PROXY",
                "all_proxy"
            ]
        );
        assert_eq!(all.proxies.len(), 6);
        // PATH 맨 앞의 가짜 git(스크립트)이 받은 환경을 적는다. 손으로 지은 Outer의 다른 이름도, 시험 프로세스의 환경도 넘어가지 않는다.
        let dir = tempfile::tempdir().unwrap();
        let (bin, copies) = (dir.path().join("bin"), dir.path().join("copies"));
        for made in [&bin, &copies] {
            std::fs::create_dir(made).unwrap();
        }
        std::fs::write(bin.join("git"), "#!/bin/sh\n/usr/bin/env > \"$0.env\"\n").unwrap();
        std::fs::set_permissions(bin.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let odd = [
            "SSH_AUTH_SOCK",
            "GIT_ASKPASS",
            "SSH_ASKPASS",
            "GIT_DIR",
            "HTTP_PROXY",
        ]
        .map(|name| (name, OsString::from("/opt/demo-home/demo")));
        let (given, address, key) = (
            Outer {
                path: Some(bin.clone().into()),
                proxies: odd.to_vec(),
            },
            blog(),
            demo_key(),
        );
        let place = Site {
            outer: &given,
            temp_home: dir.path(),
            copies: &copies,
            address: &address,
            key: Some(&key),
        };
        let mut cmd = command(
            &Call::LsRemote,
            &copies.join("0123456789abcdef0123456789abcdef"),
            &place,
        );
        assert_eq!(
            (cmd.get_program().to_str(), cmd.get_current_dir()),
            (Some("git"), Some(copies.as_path()))
        );
        assert!(cmd.output().unwrap().status.success());
        let dumped = std::fs::read_to_string(bin.join("git.env")).unwrap();
        let mut got: Vec<(String, String)> = dumped
            .lines()
            .filter_map(|line| line.split_once('='))
            .filter(|(name, _)| !["PWD", "OLDPWD", "SHLVL", "_"].contains(name))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        let mut want = designed(
            bin.to_str().unwrap(),
            dir.path().to_str().unwrap(),
            copies.to_str().unwrap(),
            &ssh_line(&key),
        );
        got.sort();
        want.sort();
        assert_eq!(got, want);
        // 시험 프로세스의 환경에 다른 이름이 하나도 없으면 위의 견줌은 아무것도 보지 못한다.
        assert!(
            std::env::vars_os()
                .any(|(name, _)| !want.iter().any(|(wanted, _)| name == wanted.as_str()))
        );
    }

    #[test]
    fn only_the_six_proxy_names_pass_and_only_when_set() {
        assert_eq!(
            PROXY_NAMES,
            [
                "HTTPS_PROXY",
                "https_proxy",
                "NO_PROXY",
                "no_proxy",
                "ALL_PROXY",
                "all_proxy"
            ]
        );
        let some = outer(|name| match name {
            "PATH" => Some("/usr/bin".into()),
            "https_proxy" => Some("http://demo-proxy.example.com:3128".into()),
            "NO_PROXY" => Some("".into()),
            "HTTP_PROXY" | "http_proxy" => Some("http://demo-other.example.com:3128".into()),
            _ => None,
        });
        assert_eq!(some.path, Some("/usr/bin".into()));
        assert_eq!(
            some.proxies,
            [
                (
                    "https_proxy",
                    OsString::from("http://demo-proxy.example.com:3128")
                ),
                ("NO_PROXY", OsString::new())
            ]
        ); // 있는 것만, 빈 값도 그대로
        // 여섯이 모두 있으면 LC_ALL 뒤에 PROXY_NAMES의 차례로 들어간다(https 주소라 ssh의 둘은 없다).
        let all = outer(|name| Some(format!("demo-{name}").into()));
        let base = designed("demo-PATH", TEMP_HOME, COPIES, "");
        let want: Vec<(String, String)> = base[..3]
            .iter()
            .cloned()
            .chain(PROXY_NAMES.map(|name| (name.to_string(), format!("demo-{name}"))))
            .chain(base[3..11].iter().cloned())
            .collect();
        assert_eq!(
            pairs(env_for(&site(&all, &parse(SITE).unwrap(), None))),
            want
        );
    }

    #[test]
    fn the_c_options_are_the_nine_word_for_word() {
        assert_eq!(
            C_OPTIONS.map(|option| format!("-c {option}")).join(" "),
            C_NINE
        );
    }

    #[test]
    fn the_ssh_line_is_the_designed_text_word_for_word() {
        let key = demo_key();
        let line = ssh_line(&key);
        assert_eq!(
            line,
            SSH_TEXT
                .replace("<열쇠>", &key.file)
                .replace("<홈>/.ssh/known_hosts", &key.known_hosts)
        );
        assert_eq!(line.split(' ').count(), SSH_TEXT.split(' ').count());
        assert!(!line.contains(['"', '\'', '\\', '<', '>']), "{line}");
    }

    #[test]
    fn the_four_calls_have_the_designed_arguments() {
        let got = |call: Call| words(&args(&call, Path::new(DIR)));
        assert_eq!(
            got(Call::Init),
            split(&format!("init -q --template= {DIR}"))
        ); // -c도 -C도 없다
        assert_eq!(
            got(Call::LsRemote),
            split(&format!(
                "{C_NINE} -C {DIR} ls-remote --symref -- origin HEAD"
            ))
        );
        assert_eq!(
            got(Call::Fetch { branch: "main" }),
            split(&format!(
                "{C_NINE} -C {DIR} fetch --no-tags --no-recurse-submodules -- origin +refs/heads/main:refs/remotes/origin/main"
            ))
        );
        assert_eq!(
            got(Call::SymbolicRef {
                branch: "release/1.x"
            }),
            split(&format!(
                "{C_NINE} -C {DIR} symbolic-ref refs/remotes/origin/HEAD refs/remotes/origin/release/1.x"
            ))
        );
        let (given, address, key) = (bare("/usr/bin"), blog(), demo_key());
        let cmd = command(
            &Call::Fetch { branch: "main" },
            Path::new(DIR),
            &site(&given, &address, Some(&key)),
        );
        assert_eq!(
            cmd.get_args()
                .map(|arg| arg.to_os_string())
                .collect::<Vec<_>>(),
            args(&Call::Fetch { branch: "main" }, Path::new(DIR))
        );
    }

    #[test]
    fn no_other_git_subcommand_is_written() {
        // Call의 변형은 넷이다: 하나를 더하면 이 match가 지어지지 않는다.
        fn word(call: &Call) -> &'static str {
            match call {
                Call::Init => "init",
                Call::LsRemote => "ls-remote",
                Call::Fetch { .. } => "fetch",
                Call::SymbolicRef { .. } => "symbolic-ref",
            }
        }
        for call in [
            Call::Init,
            Call::LsRemote,
            Call::Fetch { branch: "main" },
            Call::SymbolicRef { branch: "main" },
        ] {
            let at = if matches!(call, Call::Init) { 0 } else { 20 }; // -c 아홉 쌍과 -C <폴더>의 뒤
            assert_eq!(words(&args(&call, Path::new(DIR)))[at], word(&call));
        }
        let lines = product_lines();
        for banned in [
            "clone",
            "pull",
            "checkout",
            "switch",
            "reset",
            "merge",
            "rebase",
            "submodule",
            "worktree",
            "gc",
            "push",
        ] {
            for (file, line) in &lines {
                assert!(
                    !line.contains(&format!("\"{banned}\""))
                        && !line.contains(&format!("\"{banned} ")),
                    "{file}: {line}"
                );
            }
        }
        // git을 띄우는 곳은 command 하나뿐이다.
        let spawns: Vec<&str> = lines
            .iter()
            .filter(|(_, line)| line.contains("Command::new(\"git\")"))
            .map(|(file, _)| file.as_str())
            .collect();
        assert_eq!(spawns, ["env.rs"]);
        // 좁히지 않은 길(crate::exec)을 부르는 줄도 하나뿐이고, 받아 둔 커밋을 읽는 rev-parse다.
        let shared: Vec<&(String, String)> = lines
            .iter()
            .filter(|(_, line)| line.contains("exec::"))
            .collect();
        assert!(
            shared.len() == 1
                && shared[0].1.matches("exec::").count() == 1
                && shared[0].1.contains("\"rev-parse\""),
            "{shared:?}"
        );
    }

    #[test]
    fn an_ssh_address_without_a_key_or_file_is_no_key() {
        let home = home_with_key();
        std::fs::create_dir(home.path().join(".ssh/demo-folder")).unwrap();
        for text in [BLOG, "ssh://git@example.com:2222/demo/demo-blog.git"] {
            let address = parse(text).unwrap();
            assert_eq!(
                key_for(&address, None, home.path()),
                Err(Reason::NoKey),
                "{text}"
            ); // key를 적지 않음
            assert_eq!(
                key_for(&address, Some("~/.ssh/demo-none"), home.path()),
                Err(Reason::NoKey),
                "{text}"
            ); // 파일이 없음
            assert_eq!(
                key_for(&address, Some("~/.ssh/demo-folder"), home.path()),
                Err(Reason::NoKey),
                "{text}"
            ); // 폴더임
            let key = key_for(&address, Some(KEY), home.path()).unwrap().unwrap(); // 보통 파일이면 된다. known_hosts는 없어도 된다(ssh가 본다)
            assert_eq!(
                (PathBuf::from(&key.file), PathBuf::from(&key.known_hosts)),
                (
                    home.path().join(".ssh/demo-blog-read"),
                    home.path().join(".ssh/known_hosts")
                )
            );
        }
    }

    #[test]
    fn a_symlinked_key_file_is_no_key() {
        let home = home_with_key();
        let ssh = home.path().join(".ssh");
        std::fs::write(ssh.join("id_ed25519"), "demo\n").unwrap(); // 기본 이름의 열쇠(검사가 key로 받지 않는 이름)를 링크로 가리킨다
        std::os::unix::fs::symlink(ssh.join("id_ed25519"), ssh.join("demo-link")).unwrap();
        std::os::unix::fs::symlink(ssh.join("demo-none"), ssh.join("demo-dangling")).unwrap();
        std::os::unix::fs::symlink(&ssh, home.path().join("demo-ssh")).unwrap();
        for key in ["~/.ssh/demo-link", "~/.ssh/demo-dangling"] {
            assert_eq!(
                key_for(&blog(), Some(key), home.path()),
                Err(Reason::NoKey),
                "{key}"
            );
        }
        // 막는 것은 열쇠 자리의 링크다. 윗폴더의 링크는 따라간다(임시 폴더나 홈이 링크 아래인 장비가 있다).
        assert!(
            key_for(&blog(), Some("~/demo-ssh/demo-blog-read"), home.path())
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_home_with_odd_letters_is_odd_path() {
        for home in [
            "/opt/demo home",
            "/opt/데모-home",
            "/opt/demo%home",
            "/opt/demo'home",
            "/opt/demo\"home",
            "/opt/demo$home",
            "/opt/demo\\home",
            "/opt/demo\nhome",
            "/opt/demo:home",
            "/opt/demo~home",
            "demo-home",
            "",
        ] {
            assert_eq!(
                key_for(&blog(), Some(KEY), Path::new(home)),
                Err(Reason::OddPath),
                "{home:?}"
            ); // 두 경로 모두 홈 아래
            assert_eq!(
                key_for(
                    &blog(),
                    Some("/opt/demo-keys/demo-blog-read"),
                    Path::new(home)
                ),
                Err(Reason::OddPath),
                "{home:?}"
            );
        } // known_hosts 쪽만
        for key in [
            "/opt/demo keys/demo-blog-read",
            "/opt/데모/demo-blog-read",
            "/opt/demo-keys/demo%h",
            "/opt/demo-keys/demo'read",
            "demo-keys/demo-blog-read",
        ] {
            assert_eq!(
                key_for(&blog(), Some(key), Path::new(HOME)),
                Err(Reason::OddPath),
                "{key:?}"
            );
        } // 열쇠 쪽만
        let raw = PathBuf::from(OsString::from_vec(b"/opt/demo-\xffhome".to_vec())); // UTF-8이 아닌 홈
        assert_eq!(key_for(&blog(), Some(KEY), &raw), Err(Reason::OddPath));
        // 글자가 파일보다 먼저다: 위의 어느 파일도 없지만 no-key가 아니었다. 글자가 멀쩡하고 파일이 없으면 no-key다.
        assert_eq!(
            key_for(
                &blog(),
                Some("/opt/demo-keys/demo-blog-read"),
                Path::new(HOME)
            ),
            Err(Reason::NoKey)
        );
        for (path, ok) in [
            ("/opt/demo-home/.ssh/Demo_Blog.read-2", true),
            ("/", true),
            ("", false),
            ("opt/demo", false),
            ("/opt/demo home", false),
            ("/opt/demo~", false),
            ("/opt/demo+", false),
            ("/opt/dem\u{e9}", false),
        ] {
            assert_eq!(path_ok(path), ok, "{path:?}");
        }
    }

    #[test]
    fn an_https_address_needs_no_key_and_gets_no_ssh_variables() {
        let https = parse(SITE).unwrap();
        for (key, home) in [
            (None, HOME),
            (Some(KEY), HOME),
            (Some(KEY), "/opt/demo home"),
        ] {
            assert_eq!(key_for(&https, key, Path::new(home)), Ok(None));
        } // https는 key도 홈도 보지 않는다
        let (given, key) = (bare("/usr/bin"), demo_key());
        let mut want = designed("/usr/bin", TEMP_HOME, COPIES, "");
        want.truncate(11); // GIT_SSH_COMMAND와 GIT_SSH_VARIANT가 없는 열하나
        assert_eq!(pairs(env_for(&site(&given, &https, None))), want);
        assert_eq!(pairs(env_for(&site(&given, &https, Some(&key)))), want);
    } // 열쇠가 따라와도 https에는 넣지 않는다

    #[test]
    fn the_tilde_is_opened_against_the_given_home() {
        let (home, other) = (home_with_key(), home_with_key());
        let key = key_for(&blog(), Some(KEY), home.path()).unwrap().unwrap();
        assert_eq!(
            PathBuf::from(&key.file),
            home.path().join(".ssh/demo-blog-read")
        );
        assert!(
            key.file.starts_with('/') && !key.file.contains('~'),
            "{}",
            key.file
        );
        // 절대 경로로 적은 key는 그대로이고 known_hosts는 언제나 준 홈의 것이다.
        let absolute = other.path().join(".ssh/demo-blog-read");
        let key = key_for(&blog(), Some(absolute.to_str().unwrap()), home.path())
            .unwrap()
            .unwrap();
        assert_eq!(
            (PathBuf::from(&key.file), PathBuf::from(&key.known_hosts)),
            (absolute, home.path().join(".ssh/known_hosts"))
        );
        // 프로세스의 HOME을 읽지 않는다: 준 홈 아래에 없으면 다른 홈의 것을 찾지 않는다.
        std::fs::remove_file(home.path().join(".ssh/demo-blog-read")).unwrap();
        assert_eq!(key_for(&blog(), Some(KEY), home.path()), Err(Reason::NoKey));
    }

    #[test]
    fn the_file_transport_is_added_for_the_test_address_only() {
        let (given, key) = (bare("/usr/bin"), demo_key());
        let two = |address: &Address, key: Option<&Key>| {
            pairs(env_for(&site(&given, address, key)))
                .into_iter()
                .filter(|(name, _)| {
                    name == "GIT_ALLOW_PROTOCOL" || name == "GIT_CEILING_DIRECTORIES"
                })
                .map(|(_, value)| value)
                .collect::<Vec<_>>()
        };
        let local = Address::local(Path::new("/opt/demo-home/remotes/demo-site.git"));
        assert_eq!(two(&local, None), ["https:ssh:file", COPIES]); // 그때도 GIT_CEILING_DIRECTORIES를 준다
        assert_eq!(two(&parse(SITE).unwrap(), None), ["https:ssh", COPIES]);
        assert_eq!(two(&blog(), Some(&key)), ["https:ssh", COPIES]);
        assert_eq!(key_for(&local, None, Path::new(HOME)), Ok(None));
    } // 로컬 주소에는 열쇠가 없다

    #[test]
    fn product_code_has_no_way_to_widen_the_transport() {
        let lines = product_lines();
        let wide: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, (_, line))| {
                [":file\"", "\"file\"", "\"file:"]
                    .iter()
                    .any(|needle| line.contains(needle))
            })
            .map(|(at, _)| at)
            .collect();
        assert_eq!(wide.len(), 1, "file 전송을 붙이는 줄은 한 곳이다");
        assert_eq!(
            (lines[wide[0]].0.as_str(), lines[wide[0] - 1].1.trim()),
            ("env.rs", "#[cfg(test)]")
        ); // 그 줄의 바로 위가 시험 빌드의 표시다
        assert_eq!(
            lines
                .iter()
                .filter(|(_, line)| line.contains("GIT_ALLOW_PROTOCOL"))
                .count(),
            1
        );
        // 환경 변수는 main과 wake가 읽어 값으로 넘긴다. git 설정으로 전송을 여는 길(protocol.*.allow)도 없다.
        for (file, line) in &lines {
            assert!(
                !line.contains("env::var") && !line.contains("protocol."),
                "{file}: {line}"
            );
        }
    }
}
