// 장비를 읽는 스크립트(gather.sh)의 글을 만들고, 거기 넣을 프로그램 명령을 다룹니다. 떠 있는 것을 묻는 장비의 글에는 그것을 읽는 걸음(deploy.sh)을,
// 올리기의 기록을 묻는 장비의 글에는 그 기록을 읽는 걸음(uplog.sh)을 끼웁니다.
// 명령은 낱말 하나(이름, 절대 경로, `~/…`)이고, 그 꼴이 아니면 스크립트에 보내지 않습니다.

use super::update::LOG_LINE_MAX;
use super::uplog::{LOG_READ_BYTES, LOG_READ_LINES};
use super::{DeviceAsks, Limits};

// 프로그램 명령을 스크립트에 보낼 수 없는 까닭입니다. 변형의 차례가 보는 차례입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandProblem {
    // 빈 글입니다.
    Empty,
    // 1024바이트를 넘습니다.
    TooLong,
    // 줄바꿈, 탭, ESC 같은 제어 문자(char::is_control)가 있습니다.
    ControlChar,
    // `~` 하나뿐이거나, `/`가 든 글인데 `/`나 `~/`로 시작하지 않습니다.
    NotAbsolute,
    // `-`로 시작합니다. (`/`가 든 글은 앞에서 걸러져 이름만 걸립니다)
    LeadingDash,
    // `/`가 없는 이름에 공백(char::is_whitespace)이 있습니다.
    HasArguments,
}

impl CommandProblem {
    // 명령을 저장할 때 거절하며 보이는 글입니다.
    pub fn text(self) -> &'static str {
        match self {
            CommandProblem::Empty => "명령이 비어 있습니다.",
            CommandProblem::TooLong => "명령이 너무 깁니다. (1024바이트까지)",
            CommandProblem::ControlChar => "명령에 줄바꿈이나 제어 문자가 있습니다.",
            CommandProblem::NotAbsolute => "경로는 / 나 ~/ 로 시작해야 합니다.",
            CommandProblem::LeadingDash => "명령은 - 로 시작할 수 없습니다.",
            CommandProblem::HasArguments => {
                "명령에는 프로그램 이름이나 경로 하나만 적습니다. 인자는 적을 수 없습니다."
            }
        }
    }
}

// 명령을 스크립트에 보낼 수 없는 까닭을 돌려줍니다. 보낼 수 있으면 None이고, 까닭이 여럿이면 변형의 차례에서 앞의 것입니다.
// 스크립트는 명령을 파일 이름으로만 쓰므로 경로 속 공백은 받습니다. 이름 속 공백은 인자를 함께 적은 것이라 거절합니다.
// `~` 하나뿐인 글은 프로그램 이름이 아니라 홈 폴더라서 경로의 까닭입니다.
pub fn ask_problem(command: &str) -> Option<CommandProblem> {
    let is_path = command.contains('/');
    let absolute = command.starts_with('/') || command.starts_with("~/");
    if command.is_empty() {
        Some(CommandProblem::Empty)
    } else if command.len() > 1024 {
        Some(CommandProblem::TooLong)
    } else if command.chars().any(char::is_control) {
        Some(CommandProblem::ControlChar)
    } else if command == "~" || (is_path && !absolute) {
        Some(CommandProblem::NotAbsolute)
    } else if command.starts_with('-') {
        Some(CommandProblem::LeadingDash)
    } else if !is_path && command.chars().any(char::is_whitespace) {
        Some(CommandProblem::HasArguments)
    } else {
        None
    }
}

// 장비를 읽는 스크립트입니다. 고정된 글이라 실행 파일에 넣어 두고, 읽을 때마다 nonce, 제한 시간, 떠 있는 것을 읽는 걸음, 올리기의 기록을 읽는 걸음, 항목 줄을 채웁니다.
pub(in crate::reach) const GATHER: &str = include_str!("gather.sh");
// 떠 있는 것을 읽는 걸음(fq_deploy)의 글입니다. 떠 있는 것을 묻는 장비의 스크립트에만 끼웁니다.
const DEPLOY: &str = include_str!("deploy.sh");
// 묻지 않는 장비의 스크립트에 끼우는 빈 몸입니다. 자리 표시가 선 줄이 제 줄 끝을 지니므로 줄 끝 없이 둡니다.
const NO_DEPLOY: &str = "fq_deploy() { :; }";
// 올리기의 기록을 읽는 걸음(fq_uplog)의 글입니다. 그 기록을 묻는 장비의 스크립트에만 끼웁니다.
pub const UPLOG: &str = include_str!("uplog.sh");
// 기록을 묻지 않는 장비의 스크립트에 끼우는 빈 몸입니다. 줄 끝 없이 둡니다.
pub const NO_UPLOG: &str = "fq_uplog() { :; }";

// 바이트를 소문자 16진수 두 글자씩으로 씁니다.
pub(in crate::reach) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// 이번 읽기의 표시입니다. 셸 시작 파일이나 프로그램이 찍은 글이 레코드로 읽히지 않게 매번 새로 뽑습니다.
pub fn new_nonce() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)?;
    Ok(hex(&bytes))
}

// 항목 줄이 셸이 풀어 읽을 글자가 없는 꼴인지 봅니다.
// 참인 꼴은 `fq_item `, ASCII 숫자 하나 이상, 공백 하나, 0-9a-f 글자 0개 이상이고 그 뒤에는 아무것도 없습니다.
pub fn line_ok(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("fq_item ") else {
        return false;
    };
    let Some((index, data)) = rest.split_once(' ') else {
        return false;
    };
    !index.is_empty()
        && index.bytes().all(|b| b.is_ascii_digit())
        && data.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

// 명령 하나를 항목 줄로 바꿉니다. 명령 규칙과 줄의 꼴 가운데 하나라도 어긋나면 그 줄은 보내지 않습니다.
pub fn item_line(index: usize, command: &str) -> Option<String> {
    if ask_problem(command).is_some() {
        return None;
    }
    let line = format!("fq_item {index} {}", hex(command.as_bytes()));
    line_ok(&line).then_some(line)
}

// 셸에 넣을 글과 보낸 항목 줄의 수, 떠 있는 것을 묻는지, 올리기의 기록을 묻는지입니다.
#[derive(Clone, Debug)]
pub struct Script {
    // /bin/sh -s의 표준 입력입니다.
    pub text: String,
    // 보낸 항목 줄 수입니다. device_limit에 줍니다.
    pub sent: usize,
    // 떠 있는 것을 묻는지입니다. device_limit에 줍니다.
    pub deploy: bool,
    // 올리기의 기록을 묻는지입니다. device_limit에 줍니다.
    pub uplog: bool,
}

// 스크립트 글을 만듭니다. 규칙에 걸린 명령은 줄만 빠지고, 나머지는 그대로 읽습니다. 떠 있는 것을 묻는 묶음이면 그것을 읽는 걸음의 글을, 아니면 아무것도 하지 않는 한 줄을 끼웁니다.
// 올리기의 기록도 같습니다. 묻는 묶음이면 그 기록을 읽는 걸음의 글을, 아니면 아무것도 하지 않는 한 줄을 끼웁니다.
pub fn build_script(nonce: &str, asks: &DeviceAsks, limits: &Limits) -> Script {
    // 줄의 번호는 asks.programs 안의 차례입니다. 답을 그 차례에 맞출 수 있게, 규칙에 걸려 빠진 차례의 번호는 비워 둡니다.
    let lines: Vec<String> = asks
        .programs
        .iter()
        .enumerate()
        .filter_map(|(i, ask)| item_line(i, &ask.command))
        .collect();
    let items: String = lines.iter().map(|line| format!("{line}\n")).collect();
    // 걸음의 글은 끝의 줄 바꿈 하나를 떼고 넣습니다. 자리 표시가 선 줄에 줄 끝이 이미 있습니다.
    let step = if asks.deploy {
        DEPLOY.strip_suffix('\n').unwrap_or(DEPLOY)
    } else {
        NO_DEPLOY
    };
    let log_step = if asks.uplog {
        UPLOG.strip_suffix('\n').unwrap_or(UPLOG)
    } else {
        NO_UPLOG
    };
    // 두 걸음의 글을 가장 먼저 넣어 그 안의 자리 표시(@TD@와 @TC@, @TR@과 @LB@와 @LN@과 @LM@)가 뒤에서 채워지게 하고,
    // 항목 글을 마지막에 넣어 그 글이 다른 자리 표시에 닿지 않게 합니다.
    // nonce는 new_nonce가 만든 16진수만 들어온다고 보고 따로 보지 않습니다.
    let text = GATHER
        .replace("@DEPLOY@", step)
        .replace("@UPLOG@", log_step)
        .replace("@NONCE@", nonce)
        .replace("@TP@", &limits.program.to_string())
        .replace("@TI@", &limits.path.to_string())
        .replace("@TD@", &limits.deploy.to_string())
        .replace("@TC@", &limits.deploy_command.to_string())
        .replace("@TR@", &limits.uplog.to_string())
        .replace("@LB@", &LOG_READ_BYTES.to_string())
        .replace("@LN@", &LOG_READ_LINES.to_string())
        .replace("@LM@", &LOG_LINE_MAX.to_string())
        .replace("@ITEMS@", &items);
    Script {
        text,
        sent: lines.len(),
        deploy: asks.deploy,
        uplog: asks.uplog,
    }
}

// 답이 끝났다는 표시입니다.
pub fn end_marker(nonce: &str) -> Vec<u8> {
    format!("\nFQ1 {nonce} end ").into_bytes()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::reach::ProgramAsk;
    use crate::reach::answer::{Hello, parse_answer};
    use crate::reach::deploy::{
        ContainerRead, DeployRead, RepoRead, RepoState, SeenRemote, interpret_deploy,
    };
    use crate::reach::tests::only_programs;
    use crate::report::{ContainerHealth, ContainerStatus, DeployState};
    use crate::testutil::{commit_all, git_cmd, include_remote, snapshot};
    use std::collections::BTreeSet;
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;
    use tempfile::TempDir;

    const NONCE: &str = "5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e";
    // 셸 시작 파일에서 임시 홈의 bin을 PATH 앞에 넣는 두 줄입니다.
    const ADD_BIN: &str = "PATH=\"$HOME/bin:$PATH\"\nexport PATH\n";
    // 셸 시작 파일에서 PATH를 임시 홈의 bin 하나로 바꾸는 두 줄입니다. 떠 있는 것을 묻는 글을 돌리는 임시 홈이 씁니다.
    // 이 홈에서는 걸음이 이 장비에 깔린 진짜 docker나 git을 찾을 길이 없습니다.
    const ONLY_BIN: &str = "PATH=\"$HOME/bin\"\nexport PATH\n";
    // 셸이 풀어 읽으면 홈에 PWNED 파일을 남기는 명령들입니다.
    const HOSTILE: [&str; 34] = [
        "$(touch PWNED1)",
        "`touch PWNED2`",
        ";touch${IFS}PWNED3",
        "demo-ok;touch${IFS}PWNED4",
        "/opt/x$(touch PWNED5)",
        "~/bin/demo-ok$(touch${IFS}PWNED6)",
        "'demo-ok'",
        "\"demo-ok\"",
        "demo-ok'||touch${IFS}PWNED7||'",
        "*",
        "/opt/s?",
        "~/bin/*",
        "demo-ok\\",
        "a=b",
        "%s%n%d",
        "demo-ok|touch${IFS}PWNED8",
        "demo-ok&&touch${IFS}PWNED9",
        ">PWNED10",
        "<(touch${IFS}PWNED11)",
        "${PATH}",
        "$0",
        "!!",
        "#demo-ok",
        "demo-ok#",
        "/opt/a b; touch PWNED12",
        "~/bin/demo-ok; touch PWNED13",
        "/opt/$(touch PWNED14)/x",
        "FQ1",
        "한글",
        "demo-ok\ntouch PWNED15",
        "-x",
        "docker compose",
        "bin/demo-ok",
        "~",
    ];
    // 그 가운데 명령 규칙이 막는 일곱입니다. 나머지 스물일곱은 16진수로 보냅니다.
    const REFUSED: [&str; 7] = [
        "$(touch PWNED1)",
        "`touch PWNED2`",
        "demo-ok\ntouch PWNED15",
        "-x",
        "docker compose",
        "bin/demo-ok",
        "~",
    ];

    // 이름과 명령이 같은 프로그램 하나입니다.
    fn ask(command: &str) -> ProgramAsk {
        ProgramAsk {
            name: command.to_string(),
            command: command.to_string(),
        }
    }

    // 진짜 셸 시험의 한도입니다. PATH 읽기와 프로그램을 2초로 줄여 제한에 걸리는 시험이 빨리 끝나게 합니다.
    // 시간에 기대는 곳입니다. 바쁜 기계에서는 PATH 읽기가 2초를 넘겨 이 한도를 쓰는 시험이 흔들릴 수 있습니다.
    fn short() -> Limits {
        Limits {
            path: 2,
            program: 2,
            ..Limits::default()
        }
    }

    // 글의 바이트를 16진수로 씁니다. 기대값을 제품의 함수로 만들지 않으려고 시험이 따로 둡니다.
    fn hex_of(text: &str) -> String {
        text.bytes().map(|b| format!("{b:02x}")).collect()
    }

    // ASCII 영문자·숫자·_가 아닌 글자로 나눈 낱말들입니다. 부분 글이 아니라 낱말로 보려고 씁니다.
    fn words(text: &str) -> Vec<&str> {
        text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|word| !word.is_empty())
            .collect()
    }

    // 스크립트를 돌릴 셸들입니다. dash가 없는 장비에서는 알리고 /bin/sh만 봅니다.
    pub(in crate::reach) fn shells() -> Vec<&'static str> {
        assert!(Path::new("/bin/sh").exists(), "/bin/sh가 없습니다");
        if Path::new("/bin/dash").exists() {
            vec!["/bin/sh", "/bin/dash"]
        } else {
            eprintln!("/bin/dash가 없어 dash로는 보지 않습니다");
            vec!["/bin/sh"]
        }
    }

    // 함수 몸 밖의 줄(주석과 빈 줄은 뺌. 글을 여닫는 `{`와 `}` 줄은 함수 몸 밖의 줄이다). 함수는 `이름() {`로 열고, 여러 줄이면 첫 칸의 `}`로 닫습니다.
    // 읽는 글과 올리는 글의 시험이 함께 씁니다. 걸음의 글만 보는 아래의 loose_lines와는 다른 것입니다.
    // 읽는 글은 지은 글에 씁니다. 자리 표시를 채우기 전의 글에서는 fq_items의 몸이 `@ITEMS@}` 줄로 닫혀 함수의 끝을 찾지 못합니다.
    pub(in crate::reach) fn top_lines(text: &str) -> Vec<&str> {
        let mut loose = Vec::new();
        let mut inside = false;
        for line in text.lines() {
            let head = line
                .split_once("() {")
                .filter(|(name, _)| !name.is_empty() && name.bytes().all(is_name_byte));
            if inside {
                inside = line != "}";
            } else if let Some((_, body)) = head {
                // 한 줄짜리 함수는 같은 줄에서 닫힙니다.
                inside = !body.ends_with('}');
            } else if !(line.trim().is_empty() || line.trim_start().starts_with('#')) {
                loose.push(line);
            }
        }
        loose
    }

    // 글을 잘라 넣을 자리들입니다. 자리는 글의 앞에서 센 바이트 수이고, 그 앞까지만 넣습니다. 낱말의 첫 한두 글자만 간 꼴이 되는 자리들입니다.
    // ⑴ 줄의 처음에서 시작하고 주석이 아닌 모든 줄(`{`, 고정된 대입, 함수를 여는 줄, `</dev/null fq_main`, `exit 0`, `}`)의 처음에서 1바이트와 2바이트 뒤,
    // ⑵ 고정된 대입 줄의 낱말마다 그 처음에서 1바이트와 2바이트 뒤, ⑶ `</dev/null fq_main` 줄의 `fq_main`의 처음에서 1바이트와 2바이트 뒤,
    // ⑷ 글의 끝에서 1바이트 앞(닫는 `}`까지)과 글 전체입니다.
    // ⑴은 들여 쓰지 않은 줄을 모두 잡으므로 함수를 닫는 `}` 줄과 항목 줄을 담는 함수(fq_items, fq_ups)의 몸의 줄(`:`과 항목 줄)도 듭니다.
    // 읽는 글과 올리는 글의 시험이 함께 씁니다.
    pub(in crate::reach) fn cut_places(text: &str) -> BTreeSet<usize> {
        let mut cuts = BTreeSet::new();
        let mut start = 0;
        for line in text.split_inclusive('\n') {
            let body = line.strip_suffix('\n').unwrap_or(line);
            if !(body.is_empty() || body.starts_with([' ', '\t', '#'])) {
                cuts.extend([start + 1, start + 2]);
                let fixed = body
                    .split(' ')
                    .all(|w| w.split_once('=').is_some_and(|(k, _)| k.starts_with("FQ_")));
                if fixed {
                    let mut at = start;
                    for word in body.split(' ') {
                        cuts.extend([at + 1, at + 2]);
                        at += word.len() + 1;
                    }
                }
                if body == "</dev/null fq_main" {
                    let name = start + body.find("fq_main").unwrap();
                    cuts.extend([name + 1, name + 2]);
                }
            }
            start += line.len();
        }
        cuts.extend([text.len() - 1, text.len()]);
        cuts.retain(|cut| *cut <= text.len());
        cuts
    }

    // 실행할 수 있는 셸 스크립트 하나를 둡니다.
    fn write_program(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // bin/demo-ok와 셸 시작 파일(.profile)을 둔 임시 홈입니다.
    fn home_with(profile: &str) -> TempDir {
        let home = TempDir::new().unwrap();
        write_program(&home.path().join("bin/demo-ok"), "echo 'demo-ok 1.2.3'");
        std::fs::write(home.path().join(".profile"), profile).unwrap();
        home
    }

    // 출력에서 이번 nonce로 시작하는 줄만 앞머리를 떼어 모읍니다.
    fn records(out: &str) -> Vec<String> {
        let head = format!("FQ1 {NONCE} ");
        out.lines()
            .filter_map(|line| line.strip_prefix(&head))
            .map(str::to_string)
            .collect()
    }

    // 레코드 하나가 그 글과 같은지 봅니다.
    fn has(recs: &[String], want: &str) -> bool {
        recs.iter().any(|rec| rec == want)
    }

    // 그 글로 시작하는 레코드가 있는지 봅니다.
    fn has_start(recs: &[String], head: &str) -> bool {
        recs.iter().any(|rec| rec.starts_with(head))
    }

    // 명령들로 만든 스크립트(짧은 한도)를 셸에 넣어 받은 레코드입니다.
    fn gather(sh: &str, user_shell: &str, home: &Path, commands: &[&str]) -> Vec<String> {
        let asks: Vec<ProgramAsk> = commands.iter().copied().map(ask).collect();
        let script = build_script(NONCE, &only_programs(&asks), &short());
        records(&feed(sh, user_shell, home, script.text.as_bytes()))
    }

    // PATH를 읽지 못하면 이름은 찾지 않고(st=nopath), 경로를 적은 프로그램만 돌리는지 봅니다.
    fn assert_path_fails(profile: &str) {
        for sh in shells() {
            let home = home_with(profile);
            let recs = gather(sh, sh, home.path(), &["demo-ok", "~/bin/demo-ok"]);
            assert!(
                has(&recs, "path src=none i=fail")
                    && has(&recs, "item i=0 st=nopath")
                    && has_start(&recs, "item i=1 st=ran "),
                "{sh}: {recs:?}"
            );
        }
    }

    // PATH를 읽으면 셸 시작 파일이 넣은 폴더에서 이름을 찾고, 이번 nonce가 아닌 레코드가 섞이지 않는지 봅니다.
    fn assert_path_ok(profile: &str) {
        for sh in shells() {
            let home = home_with(profile);
            let script = build_script(NONCE, &only_programs(&[ask("demo-ok")]), &short());
            let out = feed(sh, sh, home.path(), script.text.as_bytes());
            let recs = records(&out);
            let file = hex_of(&format!("{}/bin/demo-ok", home.path().display()));
            assert!(
                has(&recs, "path src=interactive i=ok")
                    && has_start(&recs, &format!("item i=0 st=ran file={file} ")),
                "{sh}: {out}"
            );
            let head = format!("FQ1 {NONCE} ");
            assert!(
                out.lines()
                    .filter(|line| line.starts_with("FQ1 "))
                    .all(|line| line.starts_with(&head)),
                "{sh}: {out}"
            );
        }
    }

    // 스크립트를 넣은 셸 하나가 끝나기를 기다리는 시간(초)입니다. 넘기면 그 셸을 끝내고 시험이 떨어집니다.
    // 바쁜 기계에서 바르게 도는 스크립트가 이 기다림에 걸리지 않게 넉넉히 둡니다.
    const WATCHDOG_SECS: u64 = 120;

    // 스크립트를 셸의 표준 입력에 넣고 표준 출력을 모두 받습니다.
    // 환경은 다섯 변수만 주고 작업 폴더도 임시 홈이라, 스크립트가 무엇을 만들어도 임시 홈에 남습니다.
    fn feed(sh: &str, user_shell: &str, home: &Path, script: &[u8]) -> String {
        feed_with(sh, Some(user_shell), home, script)
    }

    // feed의 몸입니다. user_shell이 None이면 SHELL을 주지 않아(변수 넷) 스크립트가 계정 기록에서 셸을 찾습니다.
    fn feed_with(sh: &str, user_shell: Option<&str>, home: &Path, script: &[u8]) -> String {
        feed_under(
            sh,
            user_shell,
            home,
            script,
            "/usr/bin:/bin:/usr/sbin:/sbin",
        )
    }

    // 셸이 물려받는 바탕 PATH를 받아 넣습니다. 사용자 셸은 sh 꼴이 아닌 /opt/demo/fish라 PATH 읽기를 건너뜁니다.
    // 잘린 글은 셸의 문법 오류를 찍으므로 표준 오류는 feed처럼 버립니다.
    fn feed_path(sh: &str, home: &Path, script: &[u8], path: &str) -> String {
        feed_under(sh, Some("/opt/demo/fish"), home, script, path)
    }

    // feed_with와 feed_path의 몸입니다. path는 셸이 물려받는 바탕 PATH입니다.
    fn feed_under(
        sh: &str,
        user_shell: Option<&str>,
        home: &Path,
        script: &[u8],
        path: &str,
    ) -> String {
        let mut cmd = Command::new(sh);
        cmd.arg("-s")
            .env_clear()
            .env("HOME", home)
            .env("USER", "demo-user")
            .env("LOGNAME", "demo-user")
            .env("PATH", path)
            .current_dir(home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(shell) = user_shell {
            cmd.env("SHELL", shell);
        }
        let mut child = cmd.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let input = script.to_vec();
        // 셸이 다 읽기 전에 끝나면 쓰기가 BrokenPipe로 끝나므로 그 오류는 버립니다.
        let writer = thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        let mut stdout = child.stdout.take().unwrap();
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut out = Vec::new();
            let _ = stdout.read_to_end(&mut out);
            let _ = sender.send(out);
        });
        let Ok(out) = receiver.recv_timeout(Duration::from_secs(WATCHDOG_SECS)) else {
            let _ = child.kill();
            panic!("{sh}가 {WATCHDOG_SECS}초 안에 끝나지 않았습니다");
        };
        child.wait().unwrap();
        writer.join().unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    // 떠 있는 것도 묻는 묶음입니다. 이름과 명령이 같은 프로그램들을 함께 읽습니다. 올리기의 기록은 묻지 않습니다.
    fn asking(commands: &[&str]) -> DeviceAsks {
        DeviceAsks {
            programs: commands.iter().copied().map(ask).collect(),
            deploy: true,
            uplog: false,
        }
    }

    // 올리기의 기록만 묻는 묶음입니다. 떠 있는 것은 묻지 않습니다.
    fn asking_log(commands: &[&str]) -> DeviceAsks {
        DeviceAsks {
            deploy: false,
            uplog: true,
            ..asking(commands)
        }
    }

    // 같은 프로그램으로 지은 두 글입니다. 떠 있는 것을 묻는지만 다르고, 앞이 묻지 않는 글입니다.
    fn both_texts(commands: &[&str], limits: &Limits) -> [(bool, String); 2] {
        [false, true].map(|deploy| {
            let asks = DeviceAsks {
                deploy,
                ..asking(commands)
            };
            (deploy, build_script(NONCE, &asks, limits).text)
        })
    }

    // 같은 프로그램으로 지은 네 글입니다. 떠 있는 것을 묻는지와 올리기의 기록을 묻는지만 다릅니다.
    // 칸은 (떠 있는 것을 묻는지, 기록을 묻는지, 글)이고, 맨 앞이 아무것도 묻지 않는 글, 맨 뒤가 둘 다 묻는 글입니다.
    fn all_texts(commands: &[&str], limits: &Limits) -> [(bool, bool, String); 4] {
        [(false, false), (false, true), (true, false), (true, true)].map(|(deploy, uplog)| {
            let asks = DeviceAsks {
                deploy,
                uplog,
                ..asking(commands)
            };
            (deploy, uplog, build_script(NONCE, &asks, limits).text)
        })
    }

    // 답의 줄 가운데 빈 줄도 이번 nonce의 레코드도 아닌 줄을 차례대로 돌려줍니다.
    fn stray_lines(out: &str) -> Vec<String> {
        let head = format!("FQ1 {NONCE} ");
        out.lines()
            .filter(|line| !line.is_empty() && !line.starts_with(&head))
            .map(str::to_string)
            .collect()
    }

    // 레코드가 아닌 줄이 없음을 보고 레코드를 돌려줍니다.
    // 걸음이 명령의 답을 받는 자리를 빠뜨려 날것의 글이 표준 출력으로 새는 것을 붙잡습니다.
    fn only_records(out: &str) -> Vec<String> {
        let stray = stray_lines(out);
        assert!(stray.is_empty(), "레코드가 아닌 줄이 있습니다: {stray:?}");
        records(out)
    }

    // 발 걸림입니다. 불리면 제 이름 한 줄을 표시 파일(demo-tripped)에 덧붙이고 64로 끝나는 프로그램들을 dir에 두고,
    // 그 표시 파일의 경로를 돌려줍니다. 셸 내장 명령만 쓰므로 PATH가 무엇이든 돕니다.
    fn trip(dir: &Path, names: &[&str]) -> PathBuf {
        let mark = dir.join("demo-tripped");
        for name in names {
            write_program(
                &dir.join(name),
                &format!("printf '%s\\n' '{name}' >>'{}'\nexit 64", mark.display()),
            );
        }
        mark
    }

    // 임시 홈의 other에 docker와 git의 발 걸림을 두고, 셸이 물려받을 바탕 PATH와 그 표시 파일의 경로를 돌려줍니다.
    // 걸음이 사용자 셸의 PATH가 아닌 곳에서 프로그램을 찾으면 표시 파일이 생깁니다.
    fn base_with_trips(home: &Path) -> (String, PathBuf) {
        let other = home.join("other");
        let mark = trip(&other, &["docker", "git"]);
        (
            format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", other.display()),
            mark,
        )
    }

    // 스크립트를 셸의 표준 입력에 넣고 표준 출력을 모두 받습니다. 사용자 셸은 돌리는 셸 자신입니다.
    // env는 그 위에 덮어 주는 환경이라, 사용자 셸은 ("SHELL", …)로, 바탕 PATH는 ("PATH", …)로 바꿉니다.
    // 표준 오류는 임시 홈 밖의 파일로 받아 비어 있음을 봅니다. 걸음이 부른 명령의 표준 오류가 새지 않는지를 걸음을 돌리는 시험마다 봅니다.
    fn run_script(sh: &str, home: &Path, text: &str, env: &[(&str, &str)]) -> String {
        let side = TempDir::new().unwrap();
        let err_path = side.path().join("stderr");
        let mut cmd = Command::new(sh);
        cmd.arg("-s")
            .env_clear()
            .env("HOME", home)
            .env("USER", "demo-user")
            .env("LOGNAME", "demo-user")
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("SHELL", sh)
            .envs(env.iter().copied())
            .current_dir(home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(&err_path).unwrap());
        let mut child = cmd.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let input = text.as_bytes().to_vec();
        // 셸이 다 읽기 전에 끝나면 쓰기가 BrokenPipe로 끝나므로 그 오류는 버립니다.
        let writer = thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        let mut stdout = child.stdout.take().unwrap();
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut out = Vec::new();
            let _ = stdout.read_to_end(&mut out);
            let _ = sender.send(out);
        });
        let Ok(out) = receiver.recv_timeout(Duration::from_secs(WATCHDOG_SECS)) else {
            let _ = child.kill();
            panic!("{sh}가 {WATCHDOG_SECS}초 안에 끝나지 않았습니다");
        };
        child.wait().unwrap();
        writer.join().unwrap();
        let err = std::fs::read(&err_path).unwrap();
        assert!(
            err.is_empty(),
            "{sh}의 표준 오류: {}",
            String::from_utf8_lossy(&err)
        );
        String::from_utf8_lossy(&out).into_owned()
    }

    // 셸의 이름에 쓰는 바이트(ASCII 영문자·숫자·_)인지 봅니다.
    fn is_name_byte(b: u8) -> bool {
        b.is_ascii_alphanumeric() || b == b'_'
    }

    // 주석 줄(앞의 빈칸을 뗀 것이 #로 시작하는 줄)을 뺀 글입니다. 남은 줄마다 줄 바꿈을 붙입니다.
    fn step_code(step: &str) -> String {
        step.lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .map(|line| format!("{line}\n"))
            .collect()
    }

    // 글에 든 자리 표시의 이름을 나온 차례로, 나온 수만큼 모읍니다(@TD@이면 "TD").
    // @로 나눈 조각 가운데 첫 조각과 끝 조각이 아니고, 비어 있지 않고, 이름 바이트뿐인 조각입니다.
    fn placeholders(text: &str) -> Vec<&str> {
        let parts: Vec<&str> = text.split('@').collect();
        let last = parts.len().saturating_sub(1);
        parts
            .iter()
            .enumerate()
            .filter(|(i, part)| {
                *i != 0 && *i != last && !part.is_empty() && part.bytes().all(is_name_byte)
            })
            .map(|(_, part)| *part)
            .collect()
    }

    // 글이 정의하는 함수의 이름을 차례대로 모읍니다. 줄을 "() {"로 나눈 앞쪽이 비어 있지 않고 이름 바이트뿐이면 이름입니다.
    fn step_functions(code: &str) -> Vec<&str> {
        code.lines()
            .filter_map(|line| line.split_once("() {"))
            .map(|(name, _)| name)
            .filter(|name| !name.is_empty() && name.bytes().all(is_name_byte))
            .collect()
    }

    // `이름=` 꼴로 값을 받는 이름을 차례대로 모읍니다. =마다 바로 앞에 이어진 이름 바이트들이 이름이고,
    // 이름이 비었거나 숫자로 시작하면 버립니다. 이름의 앞 바이트가 줄 바꿈(글의 처음 포함), 빈칸, ;, {, (, |, & 가운데 하나일 때만 모읍니다.
    // 큰따옴표 안에 적힌 레코드의 키와 case의 패턴도 같은 꼴이라 함께 잡힙니다.
    fn assigned_names(code: &str) -> Vec<&str> {
        let bytes = code.as_bytes();
        let mut names = Vec::new();
        for (at, &b) in bytes.iter().enumerate() {
            if b != b'=' {
                continue;
            }
            let mut start = at;
            while start > 0 && is_name_byte(bytes[start - 1]) {
                start -= 1;
            }
            let name = &code[start..at];
            let after_a_break = start == 0
                || matches!(
                    bytes[start - 1],
                    b'\n' | b' ' | b';' | b'{' | b'(' | b'|' | b'&'
                );
            if after_a_break && !name.is_empty() && !name.as_bytes()[0].is_ascii_digit() {
                names.push(name);
            }
        }
        names
    }

    // for와 read가 값을 받는 이름을 모읍니다. 줄을 빈칸으로 나눈 낱말에서 for의 다음 낱말,
    // read의 뒤에서 -로 시작하지 않는 첫 낱말입니다. 이름 뒤에 붙은 ;는 떼지 않습니다.
    fn loop_names(code: &str) -> Vec<&str> {
        let mut names = Vec::new();
        for line in code.lines() {
            let words: Vec<&str> = line.split(' ').filter(|word| !word.is_empty()).collect();
            for (i, word) in words.iter().enumerate() {
                if *word == "for"
                    && let Some(next) = words.get(i + 1)
                {
                    names.push(*next);
                } else if *word == "read"
                    && let Some(name) = words[i + 1..].iter().find(|word| !word.starts_with('-'))
                {
                    names.push(*name);
                }
            }
        }
        names
    }

    // 함수 밖에 놓인 줄 가운데 받지 않는 것을 모읍니다.
    // 함수 밖에는 빈 줄, 주석, 함수의 머리(한 줄짜리 함수 포함), fqd_로 시작하는 이름에 값을 넣는 줄만 둘 수 있습니다.
    // 줄 바꿈 한 글자를 담는 값은 두 줄에 걸치므로, fqd_nl=' 다음 줄의 ' 하나도 받습니다.
    fn loose_lines(step: &str) -> Vec<&str> {
        let mut loose = Vec::new();
        let (mut inside, mut previous) = (false, "");
        for line in step.lines() {
            let head = line
                .split_once("() {")
                .filter(|(name, _)| !name.is_empty() && name.bytes().all(is_name_byte));
            if inside {
                inside = line != "}";
            } else if let Some((_, body)) = head {
                // 한 줄짜리 함수는 같은 줄에서 닫힙니다.
                inside = !body.ends_with('}');
            } else {
                let sets = line.split_once('=').is_some_and(|(name, _)| {
                    name.starts_with("fqd_") && name.bytes().all(is_name_byte)
                });
                let closes_newline = line == "'" && previous == "fqd_nl='";
                if !(line.is_empty() || line.starts_with('#') || sets || closes_newline) {
                    loose.push(line);
                }
            }
            previous = line;
        }
        loose
    }

    // 두 꼴(ps -aq --no-trunc, inspect --type container --format 틀 ID…)만 받는 가짜 docker를 bin의 docker로 두고 그 경로를 돌려줍니다.
    // 불릴 때마다 받은 인자, 표준 입력이 비었는지, 받은 PATH를 제 곁의 docker.calls에 한 줄로 덧붙입니다.
    // ps와 inspect는 그 꼴로 불렸을 때 돌릴 셸 글입니다. 다른 꼴로 불리면 적기만 하고 64로 끝납니다.
    fn fake_docker(bin: &Path, ps: &str, inspect: &str) -> PathBuf {
        let program = bin.join("docker");
        let body = format!(
            r#"got=$PATH
PATH=/usr/bin:/bin
export PATH
line="$#:"
for a in "$@"; do line="$line[$a]"; done
if IFS= read -r first; then line="$line stdin=line"; else line="$line stdin=eof"; fi
printf '%s path=%s\n' "$line" "$got" >>"$0.calls"
if [ "$#" -eq 3 ] && [ "$1 $2 $3" = 'ps -aq --no-trunc' ]; then
:
{ps}
elif [ "$#" -ge 6 ] && [ "$1 $2 $3 $4" = 'inspect --type container --format' ]; then
shift 5
:
{inspect}
else
exit 64
fi"#
        );
        write_program(&program, &body);
        program
    }

    // 가짜 docker가 적은 줄들을 차례대로 돌려줍니다. 한 번도 불리지 않아 파일이 없으면 빈 목록입니다.
    fn calls(program: &Path) -> Vec<String> {
        std::fs::read_to_string(format!("{}.calls", program.display()))
            .map(|text| text.lines().map(str::to_string).collect())
            .unwrap_or_default()
    }

    // 가짜의 한 갈래가 할 일을 셸 글로 짓습니다: out을 표준 출력에, err를 표준 오류에 찍고 code로 끝납니다.
    // 두 글은 작은따옴표 안에 그대로 들어갑니다. 작은따옴표는 넣지 못하고, $( )와 백틱은 글자 그대로 찍힙니다.
    fn says(out: &str, err: &str, code: i32) -> String {
        assert!(!out.contains('\'') && !err.contains('\''));
        format!("printf '%s' '{out}'\nprintf '%s' '{err}' >&2\nexit {code}")
    }

    // 부를 때마다 answers의 다음 글을 한 줄로 찍고, 다 되면 마지막 글을 되풀이하는 가짜 시계를 dir의 demo-clock으로 두고 그 경로를 돌려줍니다.
    // answers가 비었으면 아무것도 찍지 않고 1로 끝납니다(시계를 읽지 못하는 장비). 불린 수는 제 곁의 demo-clock.n에 남습니다.
    fn fake_clock(dir: &Path, answers: &[&str]) -> PathBuf {
        let arms: String = if answers.is_empty() {
            "*) exit 1 ;;\n".to_string()
        } else {
            answers
                .iter()
                .enumerate()
                .map(|(at, answer)| {
                    // 마지막 답은 그 뒤의 부름에도 찍습니다.
                    let turn = if at + 1 == answers.len() {
                        "*".to_string()
                    } else {
                        (at + 1).to_string()
                    };
                    format!("{turn}) printf '%s\\n' '{answer}' ;;\n")
                })
                .collect()
        };
        let program = dir.join("demo-clock");
        let count = "n=0\n[ -f \"$0.n\" ] && read -r n <\"$0.n\"\nn=$((n + 1))\nprintf '%s\\n' \"$n\" >\"$0.n\"\n";
        write_program(&program, &format!("{count}case $n in\n{arms}esac"));
        program
    }

    // 가짜 시계가 불린 수를 돌려줍니다. 한 번도 불리지 않아 파일이 없으면 0입니다.
    fn clock_reads(clock: &Path) -> usize {
        std::fs::read_to_string(format!("{}.n", clock.display()))
            .map(|text| text.trim().parse().unwrap())
            .unwrap_or(0)
    }

    // 지은 글의 시계 자리(date +%s)를 작은따옴표로 싼 가짜 시계의 경로로 바꿉니다. 걸음이 시계를 읽는 곳은 둘이라 그 수를 먼저 봅니다.
    fn with_clock(text: &str, clock: &Path) -> String {
        assert_eq!(text.matches("date +%s").count(), 2);
        text.replace("date +%s", &format!("'{}'", clock.display()))
    }

    // 지은 글에서 perl로 시간을 재는 갈래를 고르는 자리(FQ_LIM=perl)를 FQ_LIM=sh로 바꿉니다. perl이 있는 장비에서도 셸만으로 시간을 재는 갈래로 돕니다.
    // 그 자리는 하나라 그 수를 먼저 봅니다.
    fn with_plain_limit(text: &str) -> String {
        assert_eq!(text.matches("FQ_LIM=perl").count(), 1);
        text.replace("FQ_LIM=perl", "FQ_LIM=sh")
    }

    // 컨테이너 ID 꼴(소문자 16진 64자)의 줄 count개를 이은 글을 돌려줍니다. 값은 지어낸 수에서 만듭니다.
    fn demo_ids(count: usize) -> String {
        (0..count)
            .map(|n| format!("{:064x}\n", 0xa000 + n))
            .collect()
    }

    // 레코드 가운데 걸음의 끝 기록입니다. 꼭 하나이고, end 바로 앞이며, end가 마지막 레코드여야 합니다.
    fn dend_of(recs: &[String]) -> &str {
        let count = recs.iter().filter(|rec| rec.starts_with("dend ")).count();
        assert_eq!(count, 1, "{recs:?}");
        let at = recs
            .iter()
            .position(|rec| rec.starts_with("dend "))
            .unwrap();
        assert!(
            at + 2 == recs.len() && recs[at + 1].starts_with("end n="),
            "{recs:?}"
        );
        &recs[at]
    }

    // 임시 홈의 bin에 ps 갈래가 ps인 가짜 docker를 두고 text를 돌립니다. 돌려주는 것은 레코드와 가짜 docker가 불린 수입니다.
    // 불린 줄은 모두 ps 꼴 그대로여야 합니다: 인자 셋, 빈 표준 입력, 걸음이 준 PATH(임시 홈의 bin). inspect 갈래는 70으로 끝납니다.
    fn run_ps(sh: &str, home: &Path, ps: &str, text: &str) -> (Vec<String>, usize) {
        let docker = fake_docker(&home.join("bin"), ps, "exit 70");
        let recs = only_records(&run_script(sh, home, text, &[]));
        let got = calls(&docker);
        let want = format!(
            "3:[ps][-aq][--no-trunc] stdin=eof path={}/bin",
            home.display()
        );
        assert!(got.iter().all(|line| *line == want), "{sh}: {got:?}");
        (recs, got.len())
    }

    // 두 줄 목록이 처음 어긋나는 자리를 글로 돌려줍니다. 같으면 None입니다.
    fn first_difference(got: &[&str], want: &[&str]) -> Option<String> {
        (0..got.len().max(want.len()))
            .find(|&at| got.get(at) != want.get(at))
            .map(|at| format!("바란 줄 {:?}, 있는 줄 {:?}", want.get(at), got.get(at)))
    }

    // 걸음의 글이 docker를 정해진 꼴로만 부르는지 봅니다. 어긋난 첫 줄을 Err로 돌려줍니다. 주석 줄은 보지 않습니다.
    fn check_docker(step: &str) -> Result<(), String> {
        // docker의 경로를 담은 변수가 든 줄은 이것뿐이어야 합니다. 앞의 둘은 값 넣기와 빈 값 검사이고 뒤의 셋이 docker를 부릅니다.
        let path_lines = [
            "  fqd_dk=$fqd_f",
            r#"  [ -n "$fqd_dk" ] || { fqd_end nodocker; return; }"#,
            r#"  fqd_o=$(fqd_out 65536 fq_limit 2 "$fqd_tl" "$FQ_PR" "$fqd_dk" ps -aq --no-trunc </dev/null)"#,
            r#"    case $(fqd_err 2048 fq_limit 2 "$fqd_tl" "$FQ_PR" "$fqd_dk" ps -aq --no-trunc </dev/null) in"#,
            "  fqd_out 1048576 fq_limit 2 \"$fqd_tl\" \"$FQ_PR\" \"$fqd_dk\" inspect --type container --format \"$fqd_tm\" \"$@\" </dev/null | fqd_take \"$#\"",
        ];
        // 낱말 docker(대소문자를 가리지 않음)가 든 줄은 찾는 줄, 실패한 까닭을 가르는 패턴 한 줄, 라벨 이름 셋뿐이어야 합니다.
        let word_lines = [
            "  fqd_find docker",
            "    *'daemon running'* | *'daemon is running'* | *'onnect to the Docker daemon'* | *'onnect to the docker API'*) fqd_end nodaemon ;;",
            "  fqd_tb com.docker.compose.project 128",
            "  fqd_tb com.docker.compose.service 128",
            "  fqd_tb com.docker.compose.project.working_dir 512",
        ];
        let code = step_code(step);
        let with_path: Vec<&str> = code
            .lines()
            .filter(|line| words(line).contains(&"fqd_dk"))
            .collect();
        let with_word: Vec<&str> = code
            .lines()
            .filter(|line| {
                words(line)
                    .iter()
                    .any(|word| word.eq_ignore_ascii_case("docker"))
            })
            .collect();
        if let Some(wrong) = first_difference(&with_path, &path_lines) {
            return Err(wrong);
        }
        if let Some(wrong) = first_difference(&with_word, &word_lines) {
            return Err(wrong);
        }
        // 어느 데몬에 붙을지를 걸음이 정하지 않습니다. 주석까지 봅니다.
        let lower = step.to_lowercase();
        match ["docker_host", "context"]
            .into_iter()
            .find(|gone| lower.contains(*gone))
        {
            Some(gone) => Err(format!("있으면 안 되는 글: {gone}")),
            None => Ok(()),
        }
    }

    // 가짜 docker가 아는 컨테이너 하나입니다. 칸은 틀이 찍는 낱말의 차례이고, 값은 16진으로 싸기 전의 지어낸 글입니다.
    struct FakeContainer {
        id: String,
        name: String,
        image: String,
        state: String,
        health: String,
        restarts: u64,
        exit: i64,
        project: String,
        service: String,
        folder: String,
        revision: String,
        source: String,
    }

    impl FakeContainer {
        // docker가 틀대로 찍을 한 줄입니다. 낱말이 열셋이고 줄 바꿈은 없습니다.
        // 값은 16진으로, 없는 값은 빈 글로, 윗값(설계가 정한 바이트 수)을 넘는 값은 - 하나로 찍습니다.
        fn line(&self) -> String {
            let v = |text: &str, max: usize| match text.len() {
                0 => String::new(),
                n if n > max => "-".to_string(),
                _ => hex_of(text),
            };
            format!(
                "FQC {} nm={} im={} st={} hl={} rc={} ec={} pj={} sv={} wd={} rv={} so={}",
                self.id,
                v(&self.name, 129),
                v(&self.image, 512),
                v(&self.state, 16),
                v(&self.health, 16),
                self.restarts,
                self.exit,
                v(&self.project, 128),
                v(&self.service, 128),
                v(&self.folder, 512),
                v(&self.revision, 64),
                v(&self.source, 512),
            )
        }
    }

    // inspect 갈래의 셸 글입니다. 받은 ID의 차례대로 그 컨테이너의 한 줄을 찍고, 모르는 ID를 만나면 거기서 1로 끝납니다.
    fn answers_for(containers: &[FakeContainer]) -> String {
        let arms: String = containers
            .iter()
            .map(|one| format!("{}) printf '%s\\n' '{}' ;;\n", one.id, one.line()))
            .collect();
        format!("for id in \"$@\"; do\ncase $id in\n{arms}*) exit 1 ;;\nesac\ndone")
    }

    // 설계 7.3 "docker의 틀"의 토막 열하나입니다. 설계 문서의 줄 그대로이고 V(n)은 설계가 적은 줄임입니다.
    const TEMPLATE_PARTS: [&str; 11] = [
        "FQC {{.Id}}",
        " nm={{with .Name}}V(130){{end}}",
        " im={{with .Config.Image}}V(513){{end}}",
        " st={{with .State.Status}}V(17){{end}}",
        r#" hl={{with index .State "Health"}}{{with index . "Status"}}V(17){{end}}{{end}}"#,
        " rc={{.RestartCount}} ec={{.State.ExitCode}}",
        r#" pj={{with index .Config "Labels"}}{{with index . "com.docker.compose.project"}}V(129){{end}}{{end}}"#,
        r#" sv={{with index .Config "Labels"}}{{with index . "com.docker.compose.service"}}V(129){{end}}{{end}}"#,
        r#" wd={{with index .Config "Labels"}}{{with index . "com.docker.compose.project.working_dir"}}V(513){{end}}{{end}}"#,
        r#" rv={{with index .Config "Labels"}}{{with index . "org.opencontainers.image.revision"}}V(65){{end}}{{end}}"#,
        r#" so={{with index .Config "Labels"}}{{with index . "org.opencontainers.image.source"}}V(513){{end}}{{end}}"#,
    ];

    // docker가 받아야 하는 틀 한 줄입니다. 토막을 줄 바꿈 없이 잇고 V(n)을 설계가 적은 글로 폅니다.
    fn design_template() -> String {
        let open = "{{if lt (len .) ";
        let close = r#"}}{{printf "%x" .}}{{else}}-{{end}}"#;
        let mut text = TEMPLATE_PARTS.concat();
        for n in ["130", "513", "17", "129", "65"] {
            text = text.replace(&format!("V({n})"), &format!("{open}{n}{close}"));
        }
        text
    }

    // 걸음이 docker를 꼭 두 번, ps 한 번과 inspect 한 번의 정해진 꼴로 불렀는지 봅니다.
    // 인자의 수, 틀, ID의 차례, 빈 표준 입력, 걸음이 준 PATH(임시 홈의 bin)를 글자로 봅니다.
    fn assert_two_calls(docker: &Path, home: &Path, ids: &[&str], note: &str) {
        let listed: String = ids.iter().map(|id| format!("[{id}]")).collect();
        assert_eq!(
            calls(docker),
            [
                format!(
                    "3:[ps][-aq][--no-trunc] stdin=eof path={}/bin",
                    home.display()
                ),
                format!(
                    "{}:[inspect][--type][container][--format][{}]{listed} stdin=eof path={}/bin",
                    5 + ids.len(),
                    design_template(),
                    home.display()
                ),
            ],
            "{note}"
        );
    }

    // 지어낸 컨테이너 하나입니다. ID는 demo_ids의 at번째 줄과 같고, 라벨은 하나도 없습니다.
    fn demo_container(at: usize) -> FakeContainer {
        FakeContainer {
            id: format!("{:064x}", 0xa000 + at),
            name: format!("/demo-web-{at}"),
            image: "ghcr.io/demo/demo-blog:latest".to_string(),
            state: "running".to_string(),
            health: String::new(),
            restarts: 0,
            exit: 0,
            project: String::new(),
            service: String::new(),
            folder: String::new(),
            revision: String::new(),
            source: String::new(),
        }
    }

    // ps는 컨테이너들의 ID를 넣은 차례대로 찍고 inspect는 받은 ID의 줄을 찍는 가짜 docker를 bin에 두고 그 경로를 돌려줍니다.
    fn docker_with(bin: &Path, containers: &[FakeContainer]) -> PathBuf {
        let ids: String = containers
            .iter()
            .map(|one| format!("{}\n", one.id))
            .collect();
        fake_docker(bin, &says(&ids, "", 0), &answers_for(containers))
    }

    // inspect의 한 줄이 바르게 읽혔을 때의 ctr 레코드입니다. so는 열쇠의 16진, ?, -, 빈 글 가운데 하나입니다.
    fn ctr_of(line: &str, so: &str) -> String {
        let (front, _) = line.rsplit_once(" so=").unwrap();
        let rest = front.strip_prefix("FQC ").unwrap();
        format!("ctr id={rest} so={so}")
    }

    // 답에서 걸음의 레코드(ctr, repo, dend)만 차례대로 뽑습니다. 끝 기록이 하나이고 end 바로 앞인지도 봅니다.
    fn step_records(out: &str) -> Vec<String> {
        let recs = only_records(out);
        dend_of(&recs);
        recs.into_iter()
            .filter(|rec| {
                rec.starts_with("ctr ") || rec.starts_with("repo ") || rec.starts_with("dend ")
            })
            .collect()
    }

    // 임시 홈과 그 bin 바로 아래에서 이름이 PWNED로 시작하는 것들입니다. 사나운 글이 명령으로 돌면 생깁니다.
    fn marker_files(home: &Path) -> Vec<String> {
        [home.to_path_buf(), home.join("bin")]
            .iter()
            .flat_map(|dir| {
                std::fs::read_dir(dir)
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            })
            .filter(|name| name.starts_with("PWNED"))
            .collect()
    }

    // 폴더 라벨 없이 길이를 줄의 윗값에 맞춘 바른 꼴의 줄입니다. rc가 한 글자면 4,186바이트, 두 글자면 4,187바이트입니다.
    // 진짜 docker는 틀 때문에 이미지 낱말을 이렇게 길게 찍지 못합니다. 걸음이 줄의 길이로만 가르는 자리를 보려고 짓습니다.
    fn long_line(id: &str, rc: &str) -> String {
        format!(
            "FQC {id} nm={} im={} st={} hl= rc={rc} ec=0 pj= sv= wd= rv= so=",
            hex_of("/demo-web"),
            "78".repeat(2020),
            hex_of("running")
        )
    }

    // 따옴표 없이 펼쳐 낱말로 나누는 줄(for … in $이름, set -- $이름)이 정해진 목록과 같은지 봅니다. 주석 줄은 보지 않습니다.
    // 둘째 칸은 그 줄이 파일 이름 펼치기를 끈 구간(set -f와 set +f 사이)에 있어야 하는가입니다. 장비가 답한 글을 펼치는 줄은 모두 참이고, 걸음이 16진인지 본 낱말만 펼치는 줄 하나가 거짓입니다.
    fn check_splits(step: &str) -> Result<(), String> {
        let split_lines = [
            ("  for fqd_x in $FQ_PR; do", true),
            ("  set -- $1", true),
            ("  for fqd_w in $fqd_ws; do", false),
            ("  for fqd_x in $1; do", true),
            ("  for fqd_x in $fqd_bd; do", true),
        ];
        let code = step_code(step);
        let mut found = Vec::new();
        let mut off = false;
        for line in code.lines() {
            let text = line.trim();
            let in_for = text.starts_with("for ") && text.contains(" in $");
            if text == "set -f" || text == "set +f" {
                if off == (text == "set -f") {
                    return Err(format!("짝이 맞지 않는 줄: {line}"));
                }
                off = text == "set -f";
            } else if in_for || text.starts_with("set -- $") {
                found.push((line, off));
            }
        }
        if off {
            return Err("끈 파일 이름 펼치기를 다시 켜지 않았습니다".to_string());
        }
        if found != split_lines {
            return Err(format!("바란 줄 {split_lines:?}, 있는 줄 {found:?}"));
        }
        Ok(())
    }

    // 본보기 폴더 둘과, git이 저장소가 아닌 폴더에서 표준 오류에 찍는 글입니다(종료 코드 128과 함께 나옵니다).
    const DEMO_BLOG: &str = "/srv/demo/demo-blog";
    const DEMO_SHOP: &str = "/srv/demo/demo-shop";
    const NOT_A_REPO: &str =
        "fatal: not a git repository (or any of the parent directories): .git\n";
    // 걸음이 git에 주는 환경 다섯입니다. 가짜 git이 적는 꼴(이름 차례, 줄마다 이름=값)입니다.
    const GIVEN_ENV: &str = "GIT_ALLOW_PROTOCOL=\nGIT_NO_LAZY_FETCH=1\nGIT_OPTIONAL_LOCKS=0\nGIT_TERMINAL_PROMPT=0\nLC_ALL=C";
    // 걸음이 공통 앞머리 뒤에 주는 인자 목록 넷입니다(첫 명령, 커밋, 가지, 원격). 설계가 정한 글자 그대로입니다.
    const ASK_PREFIX: [&str; 2] = ["rev-parse", "--show-prefix"];
    const ASK_HEAD: [&str; 4] = ["rev-parse", "--verify", "-q", "HEAD"];
    const ASK_BRANCH: [&str; 4] = ["symbolic-ref", "--short", "-q", "HEAD"];
    const ASK_REMOTES: [&str; 4] = ["config", "--local", "--get-regexp", r"^remote\..*\.url$"];

    // 가짜 git이 아는 폴더 하나입니다. 명령 넷마다 그 인자로 불렸을 때 돌릴 셸 글을 둡니다. 빈 글이면 그 명령은 64로 끝납니다.
    struct FakeRepo {
        folder: String,
        prefix: String,
        head: String,
        branch: String,
        remotes: String,
    }

    // 공통 앞머리(-C 폴더 -c core.fsmonitor=false -c safe.bareRepository=explicit)로 불렸을 때만 body를 도는 가짜 git을 bin의 git으로 두고 그 경로를 돌려줍니다.
    // 불릴 때마다 받은 인자, 표준 입력이 비었는지, 받은 PATH를 제 곁의 git.calls에 한 줄로 덧붙이고,
    // 받은 환경 가운데 GIT_으로 시작하는 것과 LC_ALL을 이름 차례로 git.env에 덧붙입니다(부름마다 -- 한 줄이 앞섭니다).
    // body는 폴더를 dir로, 앞머리를 뗀 나머지 인자를 "$@"로 받는 셸 글입니다. 앞머리가 다르면 적기만 하고 64로 끝납니다.
    fn fake_git(bin: &Path, body: &str) -> PathBuf {
        let program = bin.join("git");
        let text = format!(
            r#"got=$PATH
PATH=/usr/bin:/bin
export PATH
line="$#:"
for a in "$@"; do line="$line[$a]"; done
if IFS= read -r first; then line="$line stdin=line"; else line="$line stdin=eof"; fi
printf '%s path=%s\n' "$line" "$got" >>"$0.calls"
{{ echo --; env | grep -e '^GIT_' -e '^LC_ALL=' | sort; }} >>"$0.env"
[ "$#" -ge 7 ] && [ "$1" = -C ] && [ "$3 $4 $5 $6" = '-c core.fsmonitor=false -c safe.bareRepository=explicit' ] || exit 64
dir=$2
shift 6
:
{body}"#
        );
        write_program(&program, &text);
        program
    }

    // 저장소들을 아는 가짜 git입니다. 폴더가 글자까지 같은 저장소를 골라, 인자 목록이 수까지 같은 명령의 글을 돕니다.
    // 모르는 폴더, 넷 밖의 인자, 빈 글로 둔 명령은 64로 끝납니다.
    fn git_with(bin: &Path, repos: &[FakeRepo]) -> PathBuf {
        let mut body = String::from("case $dir in\n");
        for repo in repos {
            body.push_str(&format!("{})\ncase \"$#:$*\" in\n", quoted(&repo.folder)));
            for (args, arm) in [
                (&ASK_PREFIX[..], &repo.prefix),
                (&ASK_HEAD[..], &repo.head),
                (&ASK_BRANCH[..], &repo.branch),
                (&ASK_REMOTES[..], &repo.remotes),
            ] {
                let shape = quoted(&format!("{}:{}", args.len(), args.join(" ")));
                body.push_str(&format!("{shape})\n:\n{arm}\n;;\n"));
            }
            body.push_str("esac\n;;\n");
        }
        body.push_str("esac\nexit 64");
        fake_git(bin, &body)
    }

    // 셸의 작은따옴표 글자열 하나로 적은 글입니다. 글 속의 작은따옴표는 닫고, \'를 적고, 다시 엽니다.
    // 줄 바꿈, $( ), 백틱, *가 글자 그대로 들어갑니다.
    fn quoted(text: &str) -> String {
        format!("'{}'", text.replace('\'', r"'\''"))
    }

    // 가짜 git의 한 명령이 할 일을 셸 글로 짓습니다: err를 표준 오류에, out을 표준 출력에 찍고 code로 끝납니다.
    // says와 달리 작은따옴표가 든 글도 받습니다(git의 오류 글은 폴더를 작은따옴표로 쌉니다).
    fn git_says(out: &str, err: &str, code: i32) -> String {
        format!(
            "printf '%s' {} >&2\nprintf '%s' {}\nexit {code}",
            quoted(err),
            quoted(out)
        )
    }

    // 가짜 git이 부름마다 적은 환경을 차례대로 돌려줍니다. 부름 하나가 글 하나이고 그 안의 줄이 이름=값입니다.
    // 한 번도 불리지 않아 파일이 없으면 빈 목록입니다.
    fn envs(program: &Path) -> Vec<String> {
        std::fs::read_to_string(format!("{}.env", program.display()))
            .map(|text| {
                text.split("--\n")
                    .skip(1)
                    .map(|part| part.trim_end().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    // 넷이 다 읽히는 지어낸 저장소입니다. 저장소의 맨 위이고, 커밋은 a 마흔 자, 가지는 main, 원격은 없습니다.
    fn demo_repo(folder: &str) -> FakeRepo {
        FakeRepo {
            folder: folder.to_string(),
            prefix: git_says("\n", "", 0),
            head: git_says(&format!("{}\n", "a".repeat(40)), "", 0),
            branch: git_says("main\n", "", 0),
            remotes: git_says("", "", 1),
        }
    }

    // 저장소가 아닌 폴더입니다. 첫 명령이 저장소가 아니라는 글을 찍고 128로 끝납니다.
    fn not_a_repo(folder: &str) -> FakeRepo {
        FakeRepo {
            prefix: git_says("", NOT_A_REPO, 128),
            ..demo_repo(folder)
        }
    }

    // 걸음이 그 폴더에서 git을 한 번 불렀을 때 가짜가 적는 줄입니다.
    // 인자의 수, 폴더가 인자 하나라는 것, 공통 옵션, 빈 표준 입력, 걸음이 준 PATH(임시 홈의 bin)가 글자로 못 박힙니다.
    fn git_call(home: &Path, folder: &str, args: &[&str]) -> String {
        let listed: String = args.iter().map(|arg| format!("[{arg}]")).collect();
        format!(
            "{}:[-C][{folder}][-c][core.fsmonitor=false][-c][safe.bareRepository=explicit]{listed} stdin=eof path={}/bin",
            6 + args.len(),
            home.display()
        )
    }

    // 읽지 못한 폴더의 repo 레코드입니다.
    fn repo_of(folder: &str, st: &str) -> String {
        format!("repo wd={} st={st} sub=0 hd= br= rk= cr=0", hex_of(folder))
    }

    // 폴더 라벨만 다른 컨테이너들의 inspect 줄입니다. at번째 줄은 demo_container(at)에 그 폴더를 둔 것입니다.
    fn folder_lines(folders: &[&str]) -> Vec<String> {
        folders
            .iter()
            .enumerate()
            .map(|(at, folder)| {
                FakeContainer {
                    folder: folder.to_string(),
                    ..demo_container(at)
                }
                .line()
            })
            .collect()
    }

    // 폴더까지 읽은 걸음이 낼 레코드입니다. 줄마다의 ctr, 그 뒤에 repos, 끝에 수를 적은 끝 기록입니다.
    fn folder_records(lines: &[String], repos: &[String]) -> Vec<String> {
        let mut recs: Vec<String> = lines.iter().map(|line| ctr_of(line, "")).collect();
        recs.extend(repos.iter().cloned());
        recs.push(format!("dend st=ok c={} r={}", lines.len(), repos.len()));
        recs
    }

    // inspect가 lines를 그대로 찍는 가짜 docker를 home의 bin에 두고 글을 한 번 돌려 답을 돌려줍니다.
    // docker가 ps 한 번과 inspect 한 번만 불렸다는 것과, 사나운 글이 돌아 표시 파일이 생기지 않았다는 것을 함께 봅니다.
    fn run_step(
        sh: &str,
        home: &Path,
        text: &str,
        env: &[(&str, &str)],
        lines: &[String],
    ) -> String {
        let ids: Vec<&str> = lines.iter().map(|line| &line[4..68]).collect();
        let docker = fake_docker(
            &home.join("bin"),
            &says(&format!("{}\n", ids.join("\n")), "", 0),
            &says(&format!("{}\n", lines.join("\n")), "", 0),
        );
        let out = run_script(sh, home, text, env);
        assert_two_calls(&docker, home, &ids, sh);
        assert_eq!(marker_files(home), Vec::<String>::new(), "{sh}");
        out
    }

    // 걸음이 첫 git보다 앞에 두는 환경 줄 여덟입니다. 걸음의 글에서 글자 그대로 옮겼습니다.
    // 첫 줄이 주는 다섯의 값 넣기, 둘째가 내보내기, 나머지 여섯이 지우는 이름 쉰여섯입니다.
    const ENV_LINES: [&str; 8] = [
        "  GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0 GIT_ALLOW_PROTOCOL= GIT_NO_LAZY_FETCH=1 LC_ALL=C",
        "  export GIT_OPTIONAL_LOCKS GIT_TERMINAL_PROMPT GIT_ALLOW_PROTOCOL GIT_NO_LAZY_FETCH LC_ALL",
        "  unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_CONFIG GIT_CONFIG_PARAMETERS GIT_CONFIG_COUNT GIT_CONFIG_GLOBAL GIT_CONFIG_SYSTEM",
        "  unset GIT_COMMON_DIR GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_NAMESPACE GIT_CEILING_DIRECTORIES GIT_REFERENCE_BACKEND",
        "  unset GIT_CONFIG_KEY_0 GIT_CONFIG_KEY_1 GIT_CONFIG_KEY_2 GIT_CONFIG_KEY_3 GIT_CONFIG_KEY_4 GIT_CONFIG_KEY_5 GIT_CONFIG_KEY_6 GIT_CONFIG_KEY_7 GIT_CONFIG_KEY_8 GIT_CONFIG_KEY_9",
        "  unset GIT_CONFIG_VALUE_0 GIT_CONFIG_VALUE_1 GIT_CONFIG_VALUE_2 GIT_CONFIG_VALUE_3 GIT_CONFIG_VALUE_4 GIT_CONFIG_VALUE_5 GIT_CONFIG_VALUE_6 GIT_CONFIG_VALUE_7 GIT_CONFIG_VALUE_8 GIT_CONFIG_VALUE_9",
        "  unset GIT_TRACE GIT_TRACE_CURL GIT_TRACE_CURL_NO_DATA GIT_TRACE_FSMONITOR GIT_TRACE_PACKET GIT_TRACE_PACKFILE GIT_TRACE_PACK_ACCESS GIT_TRACE_PERFORMANCE GIT_TRACE_REDACT GIT_TRACE_REFS GIT_TRACE_SETUP GIT_TRACE_SHALLOW",
        "  unset GIT_TRACE2 GIT_TRACE2_BRIEF GIT_TRACE2_CONFIG_PARAMS GIT_TRACE2_DST_DEBUG GIT_TRACE2_ENV_VARS GIT_TRACE2_EVENT GIT_TRACE2_EVENT_BRIEF GIT_TRACE2_EVENT_NESTING GIT_TRACE2_PERF GIT_TRACE2_PERF_BRIEF",
    ];

    // 걸음의 글이 git을 정해진 한 줄로만, 정해진 인자로만, 답을 받는 도우미를 거쳐서만 부르는지 봅니다. 어긋난 첫 곳을 Err로 돌려줍니다.
    fn check_git(step: &str) -> Result<(), String> {
        // git의 경로를 담은 변수가 든 줄은 이것뿐이어야 합니다. 첫 줄이 git을 띄우는 단 한 줄이고, 뒤의 둘은 빈 값 검사와 값 넣기입니다.
        let path_lines = [
            r#"  fq_limit 2 "$fqd_tl" "$FQ_PR" "$fqd_gt" -C "$fqd_d" -c core.fsmonitor=false -c safe.bareRepository=explicit "$@" </dev/null"#,
            r#"  if [ "$fqd_rs" = ok ] && [ -z "$fqd_gt" ]; then"#,
            "  fqd_gt=$fqd_f",
        ];
        // 그 줄을 부르는 곳마다 주는 인자 글입니다. 나온 차례대로입니다. 인자 글은 넷뿐이고 첫 명령만 두 번입니다(둘째는 실패한 까닭을 가를 때).
        let asked = [
            "rev-parse --show-prefix",
            "rev-parse --show-prefix",
            "rev-parse --verify -q HEAD",
            "symbolic-ref --short -q HEAD",
            r"config --local --get-regexp '^remote\..*\.url$'",
        ];
        // git의 다른 명령으로 읽히는 낱말입니다. 낱말로 보고 대소문자를 가립니다(틀의 .State.Status는 걸리지 않습니다).
        let banned = [
            "status", "log", "fetch", "pull", "clone", "push", "checkout", "merge", "rebase",
            "reset", "commit", "gc", "clean", "stash", "add", "init", "diff", "branch", "tag",
            "worktree",
        ];
        // 주석 줄은 보지 않습니다.
        let code = step_code(step);
        let with_path: Vec<&str> = code
            .lines()
            .filter(|line| words(line).contains(&"fqd_gt"))
            .collect();
        if let Some(wrong) = first_difference(&with_path, &path_lines) {
            return Err(wrong);
        }
        let mut found = Vec::new();
        for line in code.lines().filter(|line| words(line).contains(&"fqd_git")) {
            if line == "fqd_git() {" {
                continue;
            }
            let Some((head, tail)) = line.split_once("fqd_git ") else {
                return Err(format!("인자 없이 부르는 줄: {line}"));
            };
            // git의 답은 늘 받아서 씁니다(git의 표준 출력이 터미널이 될 수 없습니다). 부르는 줄에서 fqd_git 앞의 글은
            // 답을 받는 도우미와 윗값(fqd_ask 다음에 수 하나)이거나, 표준 오류만 받는 글 fqd_e=$(fqd_err 2048 뿐이어야 합니다.
            let caller = head.trim_start();
            let sized = caller
                .strip_prefix("fqd_ask ")
                .and_then(|rest| rest.strip_suffix(' '))
                .is_some_and(|size| !size.is_empty() && size.bytes().all(|b| b.is_ascii_digit()));
            if !sized && caller != "fqd_e=$(fqd_err 2048 " {
                return Err(format!("답을 받지 않고 부르는 줄: {line}"));
            }
            // 부르는 줄은 " || return"이나 ")"로 끝납니다. 그 꼬리를 뗀 것이 인자 글입니다.
            let args = tail
                .strip_suffix(" || return")
                .or_else(|| tail.strip_suffix(')'));
            found.push(args.unwrap_or(tail));
        }
        if let Some(wrong) = first_difference(&found, &asked) {
            return Err(wrong);
        }
        if let Some(word) = words(&code).into_iter().find(|word| banned.contains(word)) {
            return Err(format!("git의 다른 명령으로 읽히는 낱말: {word}"));
        }
        // 받은 인자를 그대로 넘기는 줄("$@"가 든 줄)은 이 여섯뿐이어야 합니다. 답을 받는 도우미 둘이 명령을 돌리는 줄(명령의 표준 출력은
        // 파이프나 /dev/null로만 갑니다), git을 띄우는 줄, fqd_ask가 답을 변수에 받는 줄, docker의 inspect에 ID를 모아 넘기는 두 줄입니다.
        let passing = [
            r#"    "$@" 2>/dev/null"#,
            r#"    "$@" 2>&1 >/dev/null"#,
            path_lines[0],
            r#"  fqd_o=$(fqd_out "$@")"#,
            r#"    *) if [ "${#fqd_x}" = 64 ]; then set -- "$@" "$fqd_x"; else fqd_bad=1; fi ;;"#,
            "  fqd_out 1048576 fq_limit 2 \"$fqd_tl\" \"$FQ_PR\" \"$fqd_dk\" inspect --type container --format \"$fqd_tm\" \"$@\" </dev/null | fqd_take \"$#\"",
        ];
        let with_args: Vec<&str> = code
            .lines()
            .filter(|line| line.contains("\"$@\""))
            .collect();
        if let Some(wrong) = first_difference(&with_args, &passing) {
            return Err(wrong);
        }
        // 소유자 검사를 덮어쓰는 설정, 객체를 여는 벗기는 식, 설정이 바꿔 쓴 주소를 답하는 명령, 폴더 밖을 답하는 옵션은 주석에도 적지 않습니다.
        match ["safe.directory", "^{", "get-url", "show-toplevel"]
            .into_iter()
            .find(|gone| step.contains(*gone))
        {
            Some(gone) => Err(format!("있으면 안 되는 글: {gone}")),
            None => Ok(()),
        }
    }

    // 걸음이 폴더마다 부르는 명령 넷의 인자 목록입니다. 부르는 차례 그대로입니다.
    const ASK_ALL: [&[&str]; 4] = [&ASK_PREFIX, &ASK_HEAD, &ASK_BRANCH, &ASK_REMOTES];

    // 걸음이 그 폴더에서 명령들을 차례대로 한 번씩 불렀을 때 가짜 git이 적는 줄들입니다.
    fn git_calls(home: &Path, folder: &str, asks: &[&[&str]]) -> Vec<String> {
        asks.iter()
            .map(|args| git_call(home, folder, args))
            .collect()
    }

    // 넷을 모두 읽은 폴더의 repo 레코드입니다. 설계의 키와 차례 그대로입니다.
    // br과 rk는 레코드에 실리는 낱말 그대로 받습니다(16진, -, ?, 빈 글).
    fn ok_repo(folder: &str, sub: u8, hd: &str, br: &str, rk: &str, cr: u8) -> String {
        format!(
            "repo wd={} st=ok sub={sub} hd={hd} br={br} rk={rk} cr={cr}",
            hex_of(folder)
        )
    }

    // 원격을 읽는 명령이 그 줄들을 찍고 0으로 끝나게 하는 셸 글입니다. 줄마다 줄 바꿈을 붙입니다.
    fn remote_lines(lines: &[&str]) -> String {
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        git_says(&text, "", 0)
    }

    // 폴더마다 다른 저장소를 한 번에 읽혀 폴더마다의 repo 레코드와 git이 불린 줄을 견주고, 답을 돌려줍니다.
    // cases의 줄은 (이름, 저장소, 바라는 repo 레코드, 불려야 하는 명령의 수)입니다. 명령은 첫 명령부터 차례대로 한 번씩 불립니다.
    // 폴더가 많아도 끝까지 읽히게 걸음의 예산을 넉넉히 줍니다. 가짜 docker와 표시 파일은 run_step이 봅니다.
    fn read_folders(sh: &str, home: &Path, cases: Vec<(&str, FakeRepo, String, usize)>) -> String {
        let limits = Limits {
            deploy: 600,
            ..Limits::default()
        };
        let text = build_script(NONCE, &asking(&[]), &limits).text;
        let mut names = Vec::new();
        let mut repos = Vec::new();
        let mut wants = Vec::new();
        let mut called = Vec::new();
        for (name, repo, want, asked) in cases {
            called.extend(git_calls(home, &repo.folder, &ASK_ALL[..asked]));
            names.push(name);
            repos.push(repo);
            wants.push(want);
        }
        let folders: Vec<&str> = repos.iter().map(|repo| repo.folder.as_str()).collect();
        let lines = folder_lines(&folders);
        let git = git_with(&home.join("bin"), &repos);
        let out = run_step(sh, home, &text, &[], &lines);
        let got = step_records(&out);
        // 어느 경우에서 어긋났는지 보이게 폴더마다 먼저 견줍니다.
        for (at, (name, want)) in names.iter().zip(&wants).enumerate() {
            assert_eq!(got.get(lines.len() + at), Some(want), "{sh} {name}");
        }
        assert_eq!(got, folder_records(&lines, &wants), "{sh}");
        assert_eq!(calls(&git), called, "{sh}");
        out
    }

    // 폴더와 그 아래 모든 것의 상대 경로, 크기, 고친 때를 경로 순으로 모읍니다. 링크는 따라가지 않습니다.
    // snapshot이 모으지 않는 고친 때를 봅니다. 폴더는 끝에 /를 붙이고 크기를 0으로 두며, 뿌리 폴더 자신은 ./입니다.
    // 폴더의 고친 때가 그대로면 그 폴더에 파일을 만들었다 지운 일(잠금 파일 같은 것)도 없었던 것입니다.
    fn stamps(root: &Path) -> Vec<(String, u64, std::time::SystemTime)> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, u64, std::time::SystemTime)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let meta = std::fs::symlink_metadata(&path).unwrap();
                let rel = path.strip_prefix(root).unwrap().display().to_string();
                if meta.is_dir() {
                    out.push((format!("{rel}/"), 0, meta.modified().unwrap()));
                    walk(root, &path, out);
                } else {
                    out.push((rel, meta.len(), meta.modified().unwrap()));
                }
            }
        }
        let top = std::fs::symlink_metadata(root).unwrap();
        let mut out = vec![("./".to_string(), 0, top.modified().unwrap())];
        walk(root, root, &mut out);
        out.sort();
        out
    }

    // 진짜 git의 절대 경로입니다. 이 프로세스의 PATH를 앞에서부터 훑어 처음 나오는 git 파일을 돌려줍니다.
    fn git_on_path() -> PathBuf {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path)
            .map(|dir| dir.join("git"))
            .find(|git| git.is_absolute() && git.is_file())
            .expect("PATH에 git이 없습니다")
    }

    // bin의 git에 두 줄짜리 껍데기 스크립트를 쓰고 그 경로를 돌려줍니다. 둘째 줄이 lead의 글 다음에, 사용자와 시스템의 git 설정을 읽지 않게 하는 변수 둘을 주고 진짜 git을 띄웁니다.
    fn git_wrapper(bin: &Path, lead: &str) -> PathBuf {
        let program = bin.join("git");
        let real = quoted(&git_on_path().display().to_string());
        let body = format!(
            "{lead}GIT_CONFIG_GLOBAL=/dev/null; GIT_CONFIG_NOSYSTEM=1; \
             export GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM; exec {real} \"$@\""
        );
        write_program(&program, &body);
        program
    }

    // drop의 환경 변수를 지운 뒤 진짜 git을 부르는 껍데기 스크립트를 bin에 둡니다.
    fn real_git(bin: &Path, drop: &[&str]) -> PathBuf {
        let lead: String = drop.iter().map(|name| format!("unset {name}; ")).collect();
        git_wrapper(bin, &lead)
    }

    // 임시 홈의 bin에 둔 껍데기 스크립트를 걸음 없이 바로 불러 종료 코드, 표준 출력, 표준 오류를 돌려줍니다. git이 찍는 글을 견줄 수 있게 LC_ALL=C를 주고, -C를 빠뜨린 부름도 이 저장소를 읽지 않게 작업 폴더를 임시 홈으로 둡니다.
    fn ask_git(home: &Path, env: &[(&str, &str)], args: &[&str]) -> (i32, String, String) {
        let out = Command::new(home.join("bin").join("git"))
            .args(args)
            .env_clear()
            .env("HOME", home)
            .env("PATH", home.join("bin"))
            .env("LC_ALL", "C")
            .envs(env.iter().copied())
            .current_dir(home)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    // 폴더를 만들고 커밋 하나짜리 저장소를 지어 끝 커밋을 돌려줍니다.
    fn one_commit(dir: &Path) -> String {
        std::fs::create_dir_all(dir).unwrap();
        git_cmd(dir, &["init", "-q"]);
        commit_all(dir, &[("demo.txt", "demo\n")])
    }

    // 돌면 표시 파일(임시 홈의 PWNED-이름)을 만드는 프로그램을 임시 홈의 marks 아래에 두고 그 절대 경로를 돌려줍니다. 몸은 셸 내장 명령뿐이라 PATH가 무엇이든 돕니다.
    fn marking_program(home: &Path, name: &str) -> String {
        let marker = home.join(format!("PWNED-{}", name.replace('/', "-")));
        let program = home.join("marks").join(name);
        let body = format!(": >{}", quoted(&marker.display().to_string()));
        write_program(&program, &body);
        program.display().to_string()
    }

    // 껍데기 스크립트가 지우는 변수의 두 꼴입니다. 둘째는 받아 오기를 끄는 변수를 읽지 않는 git(2.44보다 낮은 판)의 자리를 봅니다.
    const LAZY_DROPS: [&[&str]; 2] = [&[], &["GIT_NO_LAZY_FETCH"]];

    // 읽지 못하는 폴더의 경우 한 줄입니다. 폴더와, 끝 낱말이 st인 그 폴더의 repo 레코드를 돌려줍니다.
    fn folder_end(dir: &Path, st: &str) -> (String, String) {
        let folder = dir.display().to_string();
        let repo = repo_of(&folder, st);
        (folder, repo)
    }

    // 넷이 다 읽히는 폴더의 경우 한 줄입니다. br은 가지 이름이고 rk는 레코드에 실리는 낱말 그대로입니다(16진, ?, 빈 글).
    fn folder_read(dir: &Path, hd: &str, br: &str, rk: &str) -> (String, String) {
        let folder = dir.display().to_string();
        let repo = ok_repo(&folder, 0, hd, &hex_of(br), rk, 0);
        (folder, repo)
    }

    // 떨어질 때 그 폴더의 권한을 되돌립니다. 단언이 져도 임시 홈이 지워지게 합니다.
    struct Unlock(PathBuf);

    impl Drop for Unlock {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }

    // 저장소 설정에 덧붙이는 사나운 글의 틀입니다. 키는 설계가 돌려 본 목록 그대로입니다.
    // <이름>의 자리에는 그 이름의 표시 프로그램이, <hooks>에는 훅 넷을 둔 폴더가, <bundle>에는 묶음 꼴이 아닌 작은 파일이 들어갑니다.
    // 값이 모두 돌 수 있는 것은 아닙니다. filter의 clean과 smudge는 process가 있는 동안 git이 쓰지 않고,
    // git의 제 명령과 이름이 같은 별칭 셋(rev-parse, config, symbolic-ref)은 git이 제 명령을 앞세워 쓰지 않습니다.
    const HOSTILE_CONFIG: &str = "[core]\n\
        \tfsmonitor = <fsmonitor>\n\
        \tpager = <pager>\n\
        \tsshCommand = <ssh-command>\n\
        \thooksPath = <hooks>\n\
        \talternateRefsCommand = <alternate-refs>\n\
        \teditor = <editor>\n\
        \taskPass = <ask-pass>\n\
        \tgitProxy = <git-proxy>\n\
        [credential]\n\thelper = !<credential-helper>\n\
        [diff]\n\texternal = <diff-external>\n\
        [filter \"demo\"]\n\
        \tclean = <filter-clean>\n\
        \tsmudge = <filter-smudge>\n\
        \tprocess = <filter-process>\n\
        [fetch]\n\tbundleURI = <bundle>\n\
        [alias]\n\
        \trev-parse = !<alias-rev-parse>\n\
        \tconfig = !<alias-config>\n\
        \tsymbolic-ref = !<alias-symbolic-ref>\n\
        \tdemo-fire = !<fire>\n\
        [remote \"origin\"]\n\
        \turl = ext::<remote-ext>\n\
        \tpromisor = true\n\
        \tpartialclonefilter = blob:none\n\
        [extensions]\n\tpartialClone = origin\n";

    // 사나운 설정을 적은 임시 저장소(임시 홈의 repos/blog)를 짓고 저장소와 끝 커밋을 돌려줍니다.
    // 임시 홈의 bin에 껍데기 스크립트가 먼저 있어야 합니다. 끝에서 그 git으로 이 설정이 살아 있는지 봅니다.
    fn hostile_repo(home: &Path) -> (PathBuf, String) {
        let repo = home.join("repos").join("blog");
        let head = one_commit(&repo);
        // 끌어오는 파일에만 적는 원격입니다. 주소에 인증 정보가 있어, 걸음이 그 파일까지 읽으면 cr이 1이 됩니다.
        // 준비를 git으로 스스로 확인하는 도우미라 사나운 값을 적기 전에 부릅니다.
        let included = "https://demo-cred:demo-secret-token@example.com/demo/demo-included.git";
        include_remote(&repo, "included", included);
        let git_dir = repo.join(".git");
        // 끌어오는 파일에도 표시 프로그램을 값으로 적어 둡니다. 같은 키(core.pager)가 저장소 설정의 뒤쪽에 다시 적혀 뒤의 값이
        // 이기므로, git이 이 파일을 읽어도 이 표시는 생기지 않습니다. 걸음이 이 파일을 읽었는지는 위의 원격과 cr이 가릅니다.
        let pager = marking_program(home, "included-pager");
        let mut extra = std::fs::read_to_string(git_dir.join("extra.cfg")).unwrap();
        extra.push_str(&format!("[core]\n\tpager = {pager}\n"));
        std::fs::write(git_dir.join("extra.cfg"), extra).unwrap();
        let hooks = home.join("marks").join("hooks");
        let hook_names = "reference-transaction post-index-change post-checkout pre-auto-gc";
        for hook in hook_names.split(' ') {
            marking_program(home, &format!("hooks/{hook}"));
        }
        // git이 받아 오려 들면 이 파일을 .git 아래로 베끼므로 앞뒤를 견주는 단언에 걸립니다.
        let bundle = home.join("marks").join("demo.bundle");
        std::fs::write(&bundle, "demo\n").unwrap();
        let mut added = HOSTILE_CONFIG
            .replace("<hooks>", &hooks.display().to_string())
            .replace("<bundle>", &bundle.display().to_string());
        while let Some(start) = added.find('<') {
            let end = start + added[start..].find('>').unwrap();
            let program = marking_program(home, &added[start + 1..end]);
            added.replace_range(start..=end, &program);
        }
        // 부분 복제 꼴의 확장을 git이 읽게 저장소의 모양 번호를 1로 올립니다.
        let old = "repositoryformatversion = 0";
        let config = std::fs::read_to_string(git_dir.join("config")).unwrap();
        assert_eq!(config.matches(old).count(), 1, "{config}");
        let config = config.replacen(old, "repositoryformatversion = 1", 1) + &added;
        std::fs::write(git_dir.join("config"), config).unwrap();
        std::fs::write(repo.join(".gitattributes"), "* filter=demo\n").unwrap();
        // 이 설정이 살아 있는지 봅니다. 걸음이 부르지 않는 명령(설정에 적은 별칭) 하나를 같은 git에 PATH가 폴더 하나인 채로
        // 시키면 그 값의 프로그램이 돌아 표시 파일이 생깁니다. 이 git이 이 설정을 읽고 값의 프로그램이 이 PATH에서 돈다는 데까지를
        // 보고 키마다 따로 보지는 않습니다. 그래서 걸음을 돌린 뒤에 표시 파일이 없다는 단언이 통째로 빈 단언은 아닙니다.
        let folder = repo.display().to_string();
        let (code, _, err) = ask_git(home, &[], &["-C", folder.as_str(), "demo-fire"]);
        assert_eq!(code, 0, "별칭이 돌지 않았습니다: {err}");
        let fired = std::fs::remove_file(home.join("PWNED-fire"));
        assert!(fired.is_ok(), "별칭이 표시 파일을 만들지 않았습니다");
        let marks = marker_files(home);
        assert!(marks.is_empty(), "읽히기 전의 표시 파일: {marks:?}");
        (repo, head)
    }

    // 진짜 폴더들을 한 번에 걸음에 읽혀, 걸음의 레코드가 바라는 것과 차례까지 같음을 보고 답을 돌려줍니다.
    // cases의 줄은 (폴더, 그 폴더의 바라는 repo 레코드)입니다. docker의 두 부름과 표시 파일이 없음은 run_step이 봅니다.
    fn read_real(sh: &str, home: &Path, cases: &[(String, String)]) -> String {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        let folders: Vec<&str> = cases.iter().map(|(one, _)| one.as_str()).collect();
        let repos: Vec<String> = cases.iter().map(|(_, repo)| repo.clone()).collect();
        let lines = folder_lines(&folders);
        let out = run_step(sh, home, &text, &[], &lines);
        assert_eq!(step_records(&out), folder_records(&lines, &repos), "{sh}");
        out
    }

    // 사나운 저장소 하나를 진짜 git으로 걸음에 읽혀, 어느 값도 돌지 않고 .git 아래가 그대로이며 repo 레코드가 바라는 것임을 봅니다.
    // point_at을 주면 읽히기 전에 가지가 그 값(저장소에 없는 객체)을 가리키게 합니다.
    fn read_hostile(sh: &str, drop: &[&str], point_at: Option<&str>) {
        let note = format!("{sh} {drop:?} {point_at:?}");
        let home = home_with(ONLY_BIN);
        real_git(&home.path().join("bin"), drop);
        let (repo, head) = hostile_repo(home.path());
        let git_dir = repo.join(".git");
        let hd = match point_at {
            Some(other) => {
                let branch = git_dir.join("refs/heads/main");
                let written = std::fs::read_to_string(&branch).unwrap();
                assert_eq!(written, format!("{head}\n"), "{note}: 가지 파일의 글");
                std::fs::write(&branch, format!("{other}\n")).unwrap();
                other.to_string()
            }
            None => head,
        };
        let before = (stamps(&git_dir), snapshot(&git_dir));
        // 원격은 저장소 제 설정의 origin 하나이고 그 주소(ext::…)는 열쇠로 줄지 않아 rk가 ?입니다.
        // 넷째 명령이 0으로 끝나면 원격 줄이 하나도 없어도 ?가 나오므로, 이 낱말이 origin을 읽었다는 것까지 가르지는 않습니다.
        // 끌어온 파일의 원격까지 읽었다면 그 주소의 인증 정보 때문에 cr이 1이 됩니다.
        let cases = [folder_read(&repo, &hd, "main", "?")];
        let out = read_real(sh, home.path(), &cases);
        let after = (stamps(&git_dir), snapshot(&git_dir));
        assert_eq!(after.0, before.0, "{note}: 이름, 크기, 고친 때");
        assert!(after.1 == before.1, "{note}: .git 아래의 내용");
        for word in ["PWNED", "demo-secret-token", "demo-included", "ext::"] {
            let leaked = out.contains(word) || out.contains(&hex_of(word));
            assert!(!leaked, "{note}: {word}");
        }
    }

    // 임시 홈 아래에 상태 폴더(.local/state/system-ops)를 만들고 그 경로를 돌려줍니다. 올리는 글이 기록(updates.log)을 두는 폴더입니다.
    fn state_dir(home: &Path) -> PathBuf {
        let dir = home.join(".local/state/system-ops");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // 답에서 올리기의 기록을 읽는 걸음의 레코드(ulog와 lend)만 차례대로 뽑습니다.
    fn log_records(out: &str) -> Vec<String> {
        records(out)
            .into_iter()
            .filter(|rec| rec.starts_with("ulog ") || rec.starts_with("lend "))
            .collect()
    }

    // 지은 글의 시계 자리(date +%s)를 작은따옴표로 싼 가짜 시계의 경로로 바꿉니다. 기록만 묻는 글에서 시계를 읽는 곳은 하나라 그 수를 먼저 봅니다.
    // 떠 있는 것까지 묻는 글에는 쓰지 않습니다(그 걸음이 시계를 읽는 두 곳까지 바뀝니다).
    fn with_log_clock(text: &str, clock: &Path) -> String {
        assert_eq!(text.matches("date +%s").count(), 1);
        text.replace("date +%s", &format!("'{}'", clock.display()))
    }

    // 올리는 글이 기록에 적는 시작 줄의 꼴입니다: u1 s <nonce>-<번호> <epoch> <길> p <이름 16진> <앞 버전 16진> <찍은 버전 16진>.
    // pair는 <nonce>-<번호>입니다. 줄바꿈은 붙이지 않습니다.
    fn start_line(pair: &str, at: u64, route: char, name: &str, from: &str, to: &str) -> String {
        format!(
            "u1 s {pair} {at} {route} p {} {} {}",
            hex_of(name),
            hex_of(from),
            hex_of(to)
        )
    }

    // 올리는 글이 기록에 적는 끝 줄의 꼴입니다: u1 e <nonce>-<번호> <epoch> <종료 코드나 t> <올린 뒤 첫 줄 16진이나 ->.
    // after가 None이면 끝 칸은 -입니다. 줄바꿈은 붙이지 않습니다.
    fn end_line(pair: &str, at: u64, code: &str, after: Option<&str>) -> String {
        let after = after.map_or_else(|| "-".to_string(), hex_of);
        format!("u1 e {pair} {at} {code} {after}")
    }

    // 바이트를 16진수로 씁니다. 글이 아닌 바이트가 든 줄의 기대값을 적을 때 씁니다.
    fn hex_bytes(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    // 기록에 적힌 올리기 하나의 두 줄(시작 줄과 끝 줄)입니다. 값은 지어낸 것입니다.
    fn demo_log_pair() -> (String, String) {
        let pair = "0123456789abcdef0123456789abcdef-0";
        (
            start_line(pair, 1_700_000_000, 'd', "demo-tool", "1.2.3", "1.3.0"),
            end_line(pair, 1_700_000_200, "0", Some("demo-tool 1.3.0")),
        )
    }

    // 답에서 기록을 읽는 걸음의 레코드를 뽑으며 답의 꼴을 봅니다: 레코드가 아닌 줄이 없고, lend는 꼭 하나이며,
    // 그 바로 뒤가 마지막 레코드인 end이고, ulog는 모두 lend 앞에 번호 차례(0부터)로 놓였으며, lend의 n이 ulog의 수와 같습니다.
    fn log_step(out: &str) -> Vec<String> {
        let recs = only_records(out);
        let lends = recs.iter().filter(|rec| rec.starts_with("lend ")).count();
        assert_eq!(lends, 1, "{recs:?}");
        let at = recs
            .iter()
            .position(|rec| rec.starts_with("lend "))
            .unwrap();
        assert!(
            at + 2 == recs.len() && recs[at + 1].starts_with("end n="),
            "{recs:?}"
        );
        let step = log_records(out);
        let (lend, ulogs) = step.split_last().unwrap();
        for (i, rec) in ulogs.iter().enumerate() {
            assert!(rec.starts_with(&format!("ulog i={i} ")), "{step:?}");
        }
        let count = format!(" n={} ", ulogs.len());
        assert!(lend.contains(&count), "{step:?}");
        step
    }

    // 올리기의 기록만 묻는 글을 그 홈에서 돌려 받은 답입니다. 시계 자리는 answers를 차례로 찍는 가짜 시계로 바꾸고(임시 홈 밖에 둡니다),
    // 걸음이 그 시계를 reads번 읽었는지까지 봅니다. 파일을 읽기 전에 끝나는 갈래는 0번이고 그 밖은 한 번입니다.
    // plain이면 perl 없이 셸만으로 시간을 재는 갈래로 돕니다.
    fn read_log_under(
        sh: &str,
        home: &Path,
        answers: &[&str],
        reads: usize,
        plain: bool,
    ) -> String {
        let side = TempDir::new().unwrap();
        let clock = fake_clock(side.path(), answers);
        let built = build_script(NONCE, &asking_log(&[]), &Limits::default()).text;
        let built = if plain {
            with_plain_limit(&built)
        } else {
            built
        };
        let out = run_script(sh, home, &with_log_clock(&built, &clock), &[]);
        assert_eq!(clock_reads(&clock), reads, "{sh}: {out}");
        out
    }

    // read_log_under를 perl로 시간을 재는 갈래로, 가짜 시계의 답을 1700000300 하나로 두고 부릅니다.
    fn read_log(sh: &str, home: &Path, reads: usize) -> String {
        read_log_under(sh, home, &["1700000300"], reads, false)
    }

    // 떨어질 때 그 경로의 권한을 그 값으로 되돌립니다. 단언이 져도 임시 홈이 지워지게 합니다.
    struct Restore(PathBuf, u32);

    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(self.1));
        }
    }

    #[test]
    fn a_name_or_an_absolute_or_home_path_passes() {
        for command in [
            "node",
            "python3.13",
            "demo_x-1",
            "/opt/homebrew/bin/gh",
            "~/.local/bin/claude",
            "~/도구/bin/demo-x",
            "/Applications/Rancher Desktop.app/Contents/Resources/resources/darwin/bin/docker",
            "/opt/demo tools/bin/node",
            &"a".repeat(1024),
            // 한 글자가 3바이트라 1023바이트입니다.
            &"가".repeat(341),
        ] {
            assert_eq!(ask_problem(command), None, "{command:?}");
        }
    }

    #[test]
    fn each_problem_is_found_in_order() {
        use CommandProblem::{ControlChar, Empty, HasArguments, LeadingDash, NotAbsolute, TooLong};
        let cases: [(CommandProblem, &[&str]); 6] = [
            (Empty, &[""]),
            (
                TooLong,
                &[
                    &"a".repeat(1025),
                    // 342글자지만 1026바이트입니다. 길이는 바이트로 봅니다.
                    &"가".repeat(342),
                    // 뒤의 까닭이 모두 있어도 앞의 하나만 돌려줍니다.
                    &format!("-{}\n x", "a".repeat(1100)),
                ],
            ),
            (
                ControlChar,
                &[
                    "node\n",
                    "no\tde",
                    "\u{1b}[2J",
                    // ASCII 밖의 제어 문자(U+009B)입니다.
                    "demo\u{9b}2J",
                    "-x\n",
                    "bin/node\n",
                ],
            ),
            (
                NotAbsolute,
                &[
                    "bin/node",
                    "./node",
                    "../bin/node",
                    "~node/x",
                    // 이름이 아니라 홈 폴더입니다.
                    "~",
                    " /opt/x",
                    "bin/node --version",
                    // 맨 앞 `-`와 겹치면 경로의 까닭입니다.
                    "-x/y",
                ],
            ),
            (LeadingDash, &["-x", "--version", "-x y"]),
            (
                HasArguments,
                &[
                    "node --version",
                    "node ",
                    " node",
                    "   ",
                    // 전각 공백(U+3000)도 char::is_whitespace의 공백입니다.
                    "node\u{3000}x",
                ],
            ),
        ];
        for (expected, commands) in cases {
            for &command in commands {
                assert_eq!(ask_problem(command), Some(expected), "{command:?}");
            }
        }
    }

    #[test]
    fn each_problem_has_its_saving_text() {
        use CommandProblem::{ControlChar, Empty, HasArguments, LeadingDash, NotAbsolute, TooLong};
        let texts: Vec<&str> = [
            Empty,
            TooLong,
            ControlChar,
            NotAbsolute,
            LeadingDash,
            HasArguments,
        ]
        .into_iter()
        .map(CommandProblem::text)
        .collect();
        assert_eq!(
            texts,
            [
                "명령이 비어 있습니다.",
                "명령이 너무 깁니다. (1024바이트까지)",
                "명령에 줄바꿈이나 제어 문자가 있습니다.",
                "경로는 / 나 ~/ 로 시작해야 합니다.",
                "명령은 - 로 시작할 수 없습니다.",
                "명령에는 프로그램 이름이나 경로 하나만 적습니다. 인자는 적을 수 없습니다.",
            ]
        );
    }

    #[test]
    fn the_script_has_no_word_that_writes_files() {
        assert!(words("x; rm -f y").contains(&"rm"));
        assert!(!words("terminal alarm").contains(&"rm"));
        for (deploy, uplog, text) in all_texts(&HOSTILE, &Limits::default()) {
            let found: Vec<&str> = words(&text)
                .into_iter()
                .filter(|word| ["rm", "mv", "tee", "mktemp"].contains(word))
                .collect();
            assert_eq!(
                found,
                Vec::<&str>::new(),
                "묻는 글: 떠 있는 것 {deploy}, 기록 {uplog}"
            );
            assert!(
                !text.contains("<<"),
                "here-document가 있습니다. 묻는 글: 떠 있는 것 {deploy}, 기록 {uplog}"
            );
        }
    }

    #[test]
    fn the_script_redirects_only_to_descriptors_or_dev_null() {
        for (deploy, uplog, text) in all_texts(&HOSTILE, &Limits::default()) {
            let mut shifts = 0;
            for line in text.lines() {
                let mut rest = line;
                while let Some(at) = rest.find('>') {
                    let after = &rest[at + 1..];
                    // 셈의 자리 옮김(>>)은 출력을 돌리는 것이 아니라 세기만 합니다.
                    if let Some(next) = after.strip_prefix('>') {
                        shifts += 1;
                        rest = next;
                        continue;
                    }
                    let bytes = after.as_bytes();
                    let to_descriptor =
                        bytes.len() >= 2 && bytes[0] == b'&' && bytes[1].is_ascii_digit();
                    assert!(
                        to_descriptor || after.starts_with("&-") || after.starts_with("/dev/null"),
                        "{line}"
                    );
                    rest = after;
                }
            }
            // 기록을 읽는 걸음에는 셈의 자리 옮김도 없어, 네 글 모두 셋입니다.
            assert_eq!(shifts, 3, "묻는 글: 떠 있는 것 {deploy}, 기록 {uplog}");
        }
    }

    // 글 전체가 한 묶음이다. 첫 줄에서 열고 끝 줄에서 닫으며, 그 안의 끝 두 줄만 무엇을 돌린다.
    #[test]
    fn the_read_script_is_one_group() {
        let mut seen = 0;
        for (deploy, uplog, text) in all_texts(&["node"], &Limits::default()) {
            let note = format!("떠 있는 것 {deploy}, 기록 {uplog}");
            assert!(text.starts_with("{\n"), "{note}: {text}");
            assert!(
                text.ends_with("</dev/null fq_main\nexit 0\n}\n"),
                "{note}: {text}"
            );
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(
                &lines[lines.len() - 3..],
                &["</dev/null fq_main", "exit 0", "}"],
                "{note}"
            );
            // 여는 줄은 하나뿐이다. 또 있으면 앞의 묶음이 먼저 닫혀 잘린 글의 앞쪽이 돈다.
            assert_eq!(
                lines.iter().filter(|line| **line == "{").count(),
                1,
                "{note}"
            );
            assert!(!text.contains("fq_main </dev/null"), "{note}");
            seen += 1;
        }
        // 네 글을 다 보았다.
        assert_eq!(seen, 4);
    }

    // 함수 몸 밖에서 도는 줄은 묶음을 여닫는 두 줄, 고정된 대입, 끝의 두 줄뿐이다(올리는 글의 only_the_last_line_runs와 같은 뜻).
    #[test]
    fn only_the_last_line_of_the_read_script_runs() {
        for (asked, uplog, text) in all_texts(&["node"], &Limits::default()) {
            let loose = top_lines(&text);
            let (open, rest) = loose.split_first().unwrap();
            assert_eq!(*open, "{", "{asked} {uplog}");
            let (top, tail) = rest.split_last_chunk::<3>().unwrap();
            assert_eq!(
                tail,
                &["</dev/null fq_main", "exit 0", "}"],
                "{asked} {uplog}"
            );
            // 그 사이는 첫 줄의 대입과, 떠 있는 것을 물을 때 걸음이 두는 줄 바꿈 한 글자(두 줄에 걸친다)뿐이다.
            // 기록을 읽는 걸음은 함수 밖에 줄을 두지 않고, 묻지 않을 때의 빈 몸은 한 줄짜리 함수라 기록을 묻든 말든 같다.
            let first = format!("FQ_M=FQ1 FQ_N={NONCE}");
            let want: Vec<&str> = if asked {
                vec![first.as_str(), "fqd_nl='", "'"]
            } else {
                vec![first.as_str()]
            };
            assert_eq!(top, want.as_slice(), "{asked} {uplog}");
            // 끝 줄이 잘려 다른 함수의 이름이 되는 일이 없다.
            for cut in 1.."fq_main".len() {
                assert!(
                    !text.contains(&format!("\n{}() {{", &"fq_main"[..cut])),
                    "{asked} {uplog} {cut}"
                );
            }
        }
    }

    #[test]
    fn the_built_script_fills_every_placeholder() {
        let script = build_script(
            NONCE,
            &only_programs(&["node", "-x", "~/bin/x", "한글"].map(ask)),
            &Limits::default(),
        );
        for place in [
            "@NONCE@", "@TP@", "@TI@", "@ITEMS@", "@TL@", "@DEPLOY@", "@TD@", "@TC@", "@UPLOG@",
            "@TR@", "@LB@", "@LN@", "@LM@",
        ] {
            assert!(!script.text.contains(place), "{place}");
        }
        for part in [
            "FQ_M=FQ1 FQ_N=5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e\n",
            "fq_v=$(fq_shpath -lic 15)",
            r#"fq_limit 0 "$2" "$FQ_P0" "$FQ_SH" "$1""#,
            r#"fq_limit 2 10 "$FQ_PR" "$fq_f" --version 2>&3"#,
            r#"fq_limit 2 3 "$PATH" /usr/bin/dscl"#,
            r"} | head -c 4096 | tr -d '\000' | fq_hex >&4",
            r"} 3>&1 | head -c 1024 | tr -d '\000' | fq_hex | tr '0-9a-f' 'g-v'",
            r"} | head -c 262144 | tr -d '\000' |",
        ] {
            assert!(script.text.contains(part), "{part}");
        }
        assert!(
            script.text.ends_with(
                "fq_items() {\n:\nfq_item 0 6e6f6465\nfq_item 2 7e2f62696e2f78\nfq_item 3 ed959ceab880\n}\n</dev/null fq_main\nexit 0\n}\n"
            ),
            "{}",
            script.text
        );
        assert_eq!(script.sent, 3);
        // 아무것도 묻지 않는 글은 두 걸음의 빈 몸 두 줄로 끝납니다.
        let none = build_script(NONCE, &only_programs(&[ask("-x")]), &Limits::default());
        assert!(
            none.text.ends_with(
                "  fq_items\n  fq_deploy\n  fq_uplog\n  fq_rec \"end n=$fq_k\"\n}\nfq_deploy() { :; }\nfq_uplog() { :; }\nfq_items() {\n:\n}\n</dev/null fq_main\nexit 0\n}\n"
            ),
            "{}",
            none.text
        );
        assert_eq!((none.sent, none.deploy, none.uplog), (0, false, false));
        // 묻는 글에는 걸음의 글이 fq_main과 fq_items 사이에 빈 줄 없이 들어가고, 걸음의 예산과 명령 하나의 제한이 채워집니다.
        let limits = Limits {
            deploy: 41,
            deploy_command: 7,
            ..Limits::default()
        };
        let asked = build_script(NONCE, &asking(&["node", "-x", "~/bin/x", "한글"]), &limits);
        assert_eq!(placeholders(&asked.text), Vec::<&str>::new());
        for part in [
            "  fq_items\n  fq_deploy\n  fq_uplog\n  fq_rec \"end n=$fq_k\"\n}\n# system-ops deploy v1. ",
            "  fqd_tl=7\n",
            "  fqd_tn=$((41 - (fqd_tn - fqd_t0)))\n",
            "  [ \"$fqd_tn\" -ge 7 ] || fqd_tl=$fqd_tn\n",
            "\n}\nfq_uplog() { :; }\nfq_items() {\n:\nfq_item 0 6e6f6465\n",
        ] {
            assert!(asked.text.contains(part), "{part}");
        }
        assert!(!asked.text.contains("}\n\nfq_items() {"));
        assert_eq!((asked.sent, asked.deploy, asked.uplog), (3, true, false));
        // 기록을 묻는 글에는 그 걸음의 글이 떠 있는 것의 자리 다음, fq_items 앞에 빈 줄 없이 들어가고,
        // 읽는 명령의 제한(@TR@), 끝에서 자르는 바이트(@LB@), 보내는 줄 수(@LN@), 줄 하나의 윗값(@LM@)이 채워집니다.
        let limits = Limits {
            uplog: 9,
            ..Limits::default()
        };
        let logged = build_script(
            NONCE,
            &asking_log(&["node", "-x", "~/bin/x", "한글"]),
            &limits,
        );
        assert_eq!(placeholders(&logged.text), Vec::<&str>::new());
        for part in [
            "  fq_items\n  fq_deploy\n  fq_uplog\n  fq_rec \"end n=$fq_k\"\n}\n",
            "\n}\nfq_deploy() { :; }\n# system-ops uplog v1. ",
            "fq_limit 2 9 \"$PATH\" /usr/bin/tail -c 65536 \"$fql_",
            " | tail -n \"$((60 + 2))\" | ",
            " -gt 512 ]",
            "\n}\nfq_items() {\n:\nfq_item 0 6e6f6465\n",
        ] {
            assert!(logged.text.contains(part), "{part}");
        }
        assert!(!logged.text.contains("}\n\nfq_items() {"));
        assert!(!logged.text.contains("fq_uplog() { :; }"));
        assert_eq!((logged.sent, logged.deploy, logged.uplog), (3, false, true));
        // 둘 다 묻는 글에는 떠 있는 것의 걸음 바로 다음에 기록의 걸음이 옵니다.
        let both = DeviceAsks {
            uplog: true,
            ..asking(&["node"])
        };
        let both = build_script(NONCE, &both, &Limits::default());
        assert_eq!(placeholders(&both.text), Vec::<&str>::new());
        assert!(
            both.text
                .contains(" | fqd_take \"$#\"\n}\n# system-ops uplog v1. "),
            "{}",
            both.text
        );
        assert_eq!((both.sent, both.deploy, both.uplog), (1, true, true));
        assert_eq!(
            end_marker(NONCE),
            b"\nFQ1 5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e end ".to_vec()
        );
    }

    #[test]
    fn the_answer_carries_no_path_value() {
        for (asked, text) in both_texts(&["node"], &Limits::default()) {
            assert!(
                text.contains("fq_rec \"path src=$fq_src i=$fq_i\"\n"),
                "묻는 글 {asked}: {text}"
            );
            // l=은 앞의 공백까지 봅니다. real=에도 l=이 있습니다.
            for gone in ["val=", " l=", "src=login", "src=inherited", "fq_shpath -lc"] {
                assert!(!text.contains(gone), "{gone}");
            }
            // fq_l은 낱말로 봅니다. 부분 글로 보면 fq_pick의 fq_ln에 걸립니다.
            assert!(!words(&text).contains(&"fq_l"));
        }
    }

    #[test]
    fn an_unasked_script_has_no_trace_of_the_step() {
        let [(_, plain), (_, asked)] = both_texts(&HOSTILE, &Limits::default());
        let (plain_lower, asked_lower) = (plain.to_lowercase(), asked.to_lowercase());
        // 묻는 글에서는 셋이 다 잡혀, 찾는 법이 맞다는 것까지 봅니다.
        for word in ["docker", "git", "fqd_"] {
            assert!(!plain_lower.contains(word), "묻지 않는 글: {word}");
            assert!(asked_lower.contains(word), "묻는 글: {word}");
        }
        let lines: Vec<&str> = plain
            .lines()
            .filter(|line| line.contains("fq_deploy"))
            .collect();
        assert_eq!(lines, ["  fq_deploy", "fq_deploy() { :; }"]);

        // 올리기의 기록도 같습니다. 묻지 않은 글(떠 있는 것을 묻든 말든)에는 그 걸음의 흔적이 없고, 부르는 줄과 빈 몸 두 줄만 있습니다.
        // 소문자로 바꾼 글에서 찾고, 묻는 글에서는 넷이 다 잡혀 찾는 법이 맞다는 것까지 봅니다.
        let traces = ["fql_", "updates.log", "ulog", "lend"];
        for (deploy, uplog, text) in all_texts(&HOSTILE, &Limits::default()) {
            let lower = text.to_lowercase();
            for word in traces {
                assert_eq!(
                    lower.contains(word),
                    uplog,
                    "떠 있는 것 {deploy}, 기록 {uplog}: {word}"
                );
            }
            if !uplog {
                let lines: Vec<&str> = text
                    .lines()
                    .filter(|line| line.contains("fq_uplog"))
                    .collect();
                assert_eq!(
                    lines,
                    ["  fq_uplog", "fq_uplog() { :; }"],
                    "떠 있는 것 {deploy}"
                );
            }
            // 기록만 묻고 떠 있는 것을 묻지 않은 글에도 떠 있는 것의 낱말 셋이 없습니다. 기록은 묻고 떠 있는 것은 묻지 않는 장비(이 장비, 다른 컴퓨터)가 받는 글이 이 꼴입니다.
            for word in ["docker", "git", "fqd_"] {
                assert_eq!(
                    lower.contains(word),
                    deploy,
                    "떠 있는 것 {deploy}, 기록 {uplog}: {word}"
                );
            }
        }
    }

    // 글을 셸이 다시 풀어 읽게 하는 낱말이나 글자가 있으면 참입니다. 주석까지 봅니다. 두 걸음의 시험이 함께 씁니다.
    fn reparses(step: &str) -> bool {
        words(step)
            .iter()
            .any(|word| ["eval", "exec"].contains(word))
            || step.contains("sh -c")
            || step.contains('`')
    }

    #[test]
    fn the_step_has_no_eval_exec_sh_c_or_backtick() {
        for made_up in [
            "  eval \"$fqd_x\"\n",
            "  exec \"$fqd_dk\" ps\n",
            "  sh -c \"$fqd_x\"\n",
            "  fqd_x=`date`\n",
        ] {
            assert!(reparses(made_up), "{made_up}");
        }
        assert!(DEPLOY.contains("\nfq_deploy() {\n"));
        assert!(!reparses(DEPLOY));
    }

    #[test]
    fn the_step_and_the_script_hold_only_their_own_placeholders() {
        assert_eq!(
            placeholders("a @X@ \"$@\" b@c d@E_1@ @X@"),
            ["X", "E_1", "X"]
        );
        // 걸음의 글에는 둘뿐입니다. 주석에 다른 자리 표시를 적으면 거기에도 값이 들어갑니다.
        let mut in_step = placeholders(DEPLOY);
        in_step.sort_unstable();
        in_step.dedup();
        assert_eq!(in_step, ["TC", "TD"]);
        // 올리기의 기록을 읽는 걸음의 글에는 넷뿐입니다.
        let mut in_log_step = placeholders(UPLOG);
        in_log_step.sort_unstable();
        in_log_step.dedup();
        assert_eq!(in_log_step, ["LB", "LM", "LN", "TR"]);
        // 장비를 읽는 글에는 여섯이 꼭 한 번씩입니다.
        let mut in_script = placeholders(GATHER);
        in_script.sort_unstable();
        assert_eq!(in_script, ["DEPLOY", "ITEMS", "NONCE", "TI", "TP", "UPLOG"]);
    }

    #[test]
    fn the_step_names_only_its_own_functions_and_variables() {
        // 6단계의 이름을 덮어쓰는 지어낸 글이 잡히는지 먼저 봅니다.
        assert_eq!(
            assigned_names("  fq_k=0\nx; fq_r=1\n  fqd_st= fqd_bd=$1\nPATH=/usr/bin\n"),
            ["fq_k", "fq_r", "fqd_st", "fqd_bd", "PATH"]
        );
        assert!(
            assigned_names("  -c safe.bareRepository=explicit\n[ \"$a\" != \"$b\" ]\n").is_empty()
        );
        assert_eq!(
            step_functions("fq_end() {\n}\nfq_deploy() { :; }\n"),
            ["fq_end", "fq_deploy"]
        );
        assert_eq!(
            loop_names("  for fq_d in $x; do\n  while IFS= read -r fq_ln; do\n"),
            ["fq_d", "fq_ln;"]
        );
        assert_eq!(step_code("# a\n  # b\nc # d\n"), "c # d\n");

        let code = step_code(DEPLOY);
        let functions = step_functions(&code);
        let (last, helpers) = functions.split_last().unwrap();
        assert_eq!(*last, "fq_deploy");
        assert!(
            !helpers.is_empty() && helpers.iter().all(|name| name.starts_with("fqd_")),
            "{functions:?}"
        );
        let mut unique = functions.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), functions.len(), "{functions:?}");
        // 값을 받아도 되는 이름은 fqd_로 시작하는 것, IFS, git에 주는 환경 다섯입니다.
        let given = [
            "IFS",
            "GIT_OPTIONAL_LOCKS",
            "GIT_TERMINAL_PROMPT",
            "GIT_ALLOW_PROTOCOL",
            "GIT_NO_LAZY_FETCH",
            "LC_ALL",
        ];
        // 레코드와 docker에 주는 틀이 쓰는 키 열아홉입니다. 값 넣기가 아니지만 `키=` 꼴이라 함께 잡혀 글자로 받아 둡니다.
        let keys = [
            "id", "nm", "im", "st", "hl", "rc", "ec", "pj", "sv", "wd", "rv", "so", "sub", "hd",
            "br", "rk", "cr", "c", "r",
        ];
        for name in assigned_names(&code) {
            assert!(
                name.starts_with("fqd_") || given.contains(&name) || keys.contains(&name),
                "{name}"
            );
        }
        let loops = loop_names(&code);
        assert!(
            !loops.is_empty() && loops.iter().all(|name| name.starts_with("fqd_")),
            "{loops:?}"
        );
    }

    #[test]
    fn the_step_runs_nothing_outside_its_functions() {
        assert_eq!(loose_lines("a() {\n  :\n}\nfq_rec x\n"), ["fq_rec x"]);
        assert_eq!(
            loose_lines("a() { :; }\n  fq_rec x\nPATH=/usr/bin\n'\n"),
            ["  fq_rec x", "PATH=/usr/bin", "'"]
        );
        assert!(loose_lines("# c\n\nfqd_a=1\nfqd_nl='\n'\na() { :; }\nb() {\n  x\n}\n").is_empty());
        assert_eq!(loose_lines(&format!("{DEPLOY}fq_deploy\n")), ["fq_deploy"]);
        assert_eq!(loose_lines(DEPLOY), Vec::<&str>::new());
        // 끝의 줄 바꿈은 하나입니다. build_script가 그 하나를 떼고 끼웁니다.
        assert!(DEPLOY.ends_with("\n}\n"));
    }

    // 걸음의 글에는 eval, exec, sh -c, 백틱, sudo가 없다. 주석까지 본다.
    #[test]
    fn the_log_step_has_no_eval_exec_sh_c_backtick_or_sudo() {
        // the_step_has_no_eval_exec_sh_c_or_backtick 안의 reparses를 시험 모듈의 함수로 꺼내 함께 쓴다.
        assert!(UPLOG.contains("\nfq_uplog() {\n"));
        assert!(!reparses(UPLOG));
        assert!(!words(UPLOG).contains(&"sudo"));
    }

    // 걸음이 두는 함수는 fq_uplog 하나와 fql_로 시작하는 것뿐이고, 값을 받는 이름은 fql_로 시작한다.
    #[test]
    fn the_log_step_names_only_its_own_functions_and_variables() {
        let code = step_code(UPLOG);
        let functions = step_functions(&code);
        let (last, helpers) = functions.split_last().unwrap();
        assert_eq!(*last, "fq_uplog");
        assert!(
            helpers.iter().all(|name| name.starts_with("fql_")),
            "{functions:?}"
        );
        // 값 넣기가 아니지만 `키=` 꼴이라 함께 잡히는 기록의 키 여섯과, 줄을 읽을 때 비우는 IFS는 글자로 받아 둔다.
        let keys = ["i", "l", "skip", "st", "n", "t"];
        for name in assigned_names(&code) {
            assert!(
                name.starts_with("fql_") || name == "IFS" || keys.contains(&name),
                "{name}"
            );
        }
        let loops = loop_names(&code);
        assert!(
            !loops.is_empty() && loops.iter().all(|name| name.starts_with("fql_")),
            "{loops:?}"
        );
    }

    // 걸음의 글에서 함수 밖에 놓인 줄은 없다(값을 넣는 줄도 없다). 끝의 줄 바꿈은 하나다.
    #[test]
    fn the_log_step_runs_nothing_outside_its_functions() {
        assert_eq!(top_lines(UPLOG), Vec::<&str>::new());
        assert!(UPLOG.ends_with("\n}\n"));
    }

    // 읽는 경로는 글에 박힌 하나이고, 올리는 글이 쓰는 자리와 같다.
    #[test]
    fn the_log_path_is_fixed_and_is_where_the_update_script_writes() {
        assert_eq!(
            UPLOG
                .matches("\"$HOME/.local/state/system-ops/updates.log\"")
                .count(),
            1
        );
        assert_eq!(
            step_code(UPLOG).matches("$HOME").count(),
            2,
            "주석을 뺀 글에서 HOME은 경로 한 번과 절대 경로인지 보는 한 번만 쓴다"
        );
        let update = crate::reach::update::UPDATE;
        assert!(update.contains("FQ_DIR=\"$HOME/.local/state/system-ops\""));
        assert!(update.contains("FQ_LOG=\"$FQ_DIR/updates.log\""));
    }

    // 파일을 읽는 명령은 하나이고 시간 제한 장치를 거친다.
    #[test]
    fn the_log_is_read_by_one_command_under_the_limiter() {
        let code = step_code(UPLOG);
        let reads: Vec<&str> = code
            .lines()
            .filter(|line| line.contains("tail -c"))
            .collect();
        assert_eq!(reads.len(), 1, "{reads:?}");
        // 읽는 경로는 큰따옴표로 싼 제 변수 하나다(따옴표가 없으면 홈의 글자에 따라 다른 파일이 읽힌다).
        assert!(
            reads[0]
                .trim_start()
                .starts_with("fq_limit 2 @TR@ \"$PATH\" /usr/bin/tail -c @LB@ \"$fql_"),
            "{}",
            reads[0]
        );
        // 파일의 내용을 푸는 다른 명령이 없다.
        for word in ["cat", "sed", "awk", "grep", "head", "dd", "wc"] {
            assert!(!words(&code).contains(&word), "{word}");
        }
    }

    // 걸음의 글에는 떠 있는 것의 걸음이 없는 글에서 다른 꼴 시험이 찾는 낱말이 없다(주석에도, 대소문자를 가리지 않고).
    // 그 시험들이 기록의 걸음을 실은 글에서도 그대로 서게 한다.
    #[test]
    fn the_log_step_has_none_of_the_words_other_tests_forbid() {
        let lower = UPLOG.to_lowercase();
        for word in ["docker", "git", "fqd_", ">>", "<<"] {
            assert!(!lower.contains(word), "{word}");
        }
    }

    #[test]
    fn the_step_calls_docker_in_fixed_shapes_only() {
        assert_eq!(check_docker(DEPLOY), Ok(()));
    }

    #[test]
    fn the_docker_check_catches_a_third_command() {
        // 셋째 명령을 더한 글입니다.
        let third =
            format!("{DEPLOY}fq_limit 2 \"$fqd_tl\" \"$FQ_PR\" \"$fqd_dk\" logs demo </dev/null\n");
        assert!(check_docker(&third).is_err());
        // ps를 부르는 첫 줄에서 빈 표준 입력을 뗀 글입니다.
        let ps = "\"$fqd_dk\" ps -aq --no-trunc </dev/null)\n";
        assert_eq!(DEPLOY.matches(ps).count(), 1);
        let open = DEPLOY.replacen(ps, "\"$fqd_dk\" ps -aq --no-trunc)\n", 1);
        assert!(check_docker(&open).is_err());
        // inspect를 부르는 줄에서 빈 표준 입력을 뗀 글입니다.
        let inspect = "\"$@\" </dev/null | fqd_take \"$#\"\n";
        assert_eq!(DEPLOY.matches(inspect).count(), 1);
        let open = DEPLOY.replacen(inspect, "\"$@\" | fqd_take \"$#\"\n", 1);
        assert!(check_docker(&open).is_err());
        // 경로를 담은 변수 없이 이름으로 부르는 줄, 따옴표 없이 쓰는 줄, 데몬을 고르는 환경 변수도 걸립니다.
        for more in ["docker ps\n", "  $fqd_dk version\n", "# DOCKER_HOST\n"] {
            assert!(check_docker(&format!("{DEPLOY}{more}")).is_err(), "{more}");
        }
    }

    #[test]
    fn the_step_splits_words_only_in_listed_lines_with_globbing_off() {
        assert_eq!(check_splits(DEPLOY), Ok(()));
        // inspect의 한 줄은 길이를 본 바로 다음에, 파일 이름 펼치기를 끄고 나눕니다.
        let split = "  [ \"${#1}\" -le 4186 ] || return 1\n  set -f\n  set -- $1\n  set +f\n";
        assert_eq!(DEPLOY.matches(split).count(), 1);
        // 끄는 줄을 뺀 글, 목록에 없는 줄, 끄지 않고 나누는 줄, 짝이 없는 줄이 모두 걸립니다.
        let open = DEPLOY.replacen("  set -f\n  set -- $1\n", "  set -- $1\n", 1);
        assert!(check_splits(&open).is_err());
        for more in [
            "  set -f\n  for fqd_x in $fqd_o; do\n  set +f\n",
            "  for fqd_x in $FQ_PR; do\n",
            "  set -- $fqd_ln\n",
            "  set -f\n",
            "  set +f\n",
        ] {
            assert!(check_splits(&format!("{DEPLOY}{more}")).is_err(), "{more}");
        }
    }

    #[test]
    fn the_step_decodes_hex_with_its_own_helper() {
        // 6단계의 16진 풀기를 부르지 않습니다. 주석에도 그 이름을 적지 않습니다(fqd_unhex에는 그 글이 들어 있지 않습니다).
        assert!(!DEPLOY.contains("fq_unhex"));
        // 앞의 두 글자는 가장 긴 꼬리 떼기로 고릅니다. 가장 짧은 꼬리 떼기는 같은 글자가 이어진 값에서 길이의 세제곱만큼 일이 듭니다.
        assert_eq!(DEPLOY.matches(r#"${fqd_uh%%"$fqd_ut"}"#).count(), 1);
        assert!(!DEPLOY.contains(r#"${fqd_uh%"$fqd_ut"}"#));
        // 소스 라벨은 그 도우미로 풉니다. 끝의 줄 바꿈이 떼이지 않게 x를 붙였다 떼는 꼴까지 한 줄입니다.
        let call = "    fqd_x=$(fqd_unhex \"$fqd_so\" && printf x) || fqd_x=\n";
        assert_eq!(DEPLOY.matches(call).count(), 1);
    }

    #[test]
    fn the_template_reads_only_the_chosen_fields_and_five_labels() {
        let code = step_code(DEPLOY);
        // 설계가 읽지 않기로 한 것의 이름입니다. 대소문자를 가립니다.
        for gone in [
            "json",
            ".Env",
            "Mounts",
            ".Args",
            ".Path",
            "Cmd",
            "Entrypoint",
            "HostConfig",
            "NetworkSettings",
            "GraphDriver",
        ] {
            assert!(!code.contains(gone), "{gone}");
        }
        // 라벨은 다섯뿐이고 윗값까지 설계의 것입니다.
        let labels: Vec<&str> = code
            .lines()
            .filter_map(|line| line.trim().strip_prefix("fqd_tb "))
            .collect();
        assert_eq!(
            labels,
            [
                "com.docker.compose.project 128",
                "com.docker.compose.service 128",
                "com.docker.compose.project.working_dir 512",
                "org.opencontainers.image.revision 64",
                "org.opencontainers.image.source 512",
            ]
        );
        // 없을 수 있는 키는 index로만 읽습니다. .키 꼴로 한 번이라도 읽으면 수가 달라집니다.
        for (key, read) in [
            ("Health", r#"index .State \"Health\""#),
            ("Labels", r#"index .Config \"Labels\""#),
        ] {
            assert_eq!(
                (code.matches(key).count(), code.matches(read).count()),
                (1, 1),
                "{key}"
            );
        }
        // 라벨 하나하나도 index로 읽습니다. 라벨의 이름이 틀에 들어가는 줄은 하나입니다.
        assert_eq!(code.matches(r#"  fqd_tv "index . \"$1\"" "$2""#).count(), 1);
    }

    // [Q2] 걸음이 git에 주는 인자 글은 check_git의 목록에 있는 넷뿐입니다. 색인과 객체를 읽는 명령(status, rev-list 같은 것)은 부르지 않고,
    // 서버 폴더에 고치던 것이 있는지는 읽지 않습니다. 사용자의 답이 달라져 명령이 늘면 그 목록부터 고칩니다.
    #[test]
    fn the_step_calls_git_in_one_line_with_listed_arguments() {
        assert_eq!(check_git(DEPLOY), Ok(()));
        // git을 띄우는 줄은 도우미 fqd_git의 몸 전체입니다.
        let body = "fqd_git() {\n  fq_limit 2 \"$fqd_tl\" \"$FQ_PR\" \"$fqd_gt\" -C \"$fqd_d\" -c core.fsmonitor=false -c safe.bareRepository=explicit \"$@\" </dev/null\n}\n";
        assert_eq!(DEPLOY.matches(body).count(), 1);
    }

    #[test]
    fn the_git_check_catches_calls_outside_the_list() {
        // 걸음의 글 끝에 한 줄씩 덧붙인 글입니다. 다른 명령, 객체를 여는 벗기는 식, 소유자 검사를 덮어쓰며 따로 띄우는 줄이 모두 걸립니다.
        for more in [
            "fqd_git status --porcelain\n",
            "fqd_git rev-parse --verify -q 'HEAD^{commit}'\n",
            "fq_limit 2 \"$fqd_tl\" \"$FQ_PR\" \"$fqd_gt\" -C \"$fqd_d\" -c safe.directory='*' rev-parse --show-prefix </dev/null\n",
        ] {
            assert!(check_git(&format!("{DEPLOY}{more}")).is_err(), "{more}");
        }
        // git을 띄우는 줄에서 빈 표준 입력, 공통 옵션 하나, 폴더를 싼 큰따옴표를 뗀 글도 걸립니다.
        let tail = " -c core.fsmonitor=false -c safe.bareRepository=explicit \"$@\" </dev/null\n";
        let folder = " -C \"$fqd_d\" ";
        assert_eq!(
            (DEPLOY.matches(tail).count(), DEPLOY.matches(folder).count()),
            (1, 1)
        );
        for (from, to) in [
            (
                tail,
                " -c core.fsmonitor=false -c safe.bareRepository=explicit \"$@\"\n",
            ),
            (tail, " -c core.fsmonitor=false \"$@\" </dev/null\n"),
            (tail, " -c safe.bareRepository=explicit \"$@\" </dev/null\n"),
            (folder, " -C $fqd_d "),
        ] {
            assert!(check_git(&DEPLOY.replacen(from, to, 1)).is_err(), "{to}");
        }
        // git의 답을 받는 꼴을 바꾼 글도 걸립니다: 받는 도우미 없이 부르는 줄, 받는 도우미가 명령의 표준 출력을 표준 오류로 돌리는 줄,
        // 받은 답을 변수에 담지 않는 줄. 셋 다 인자 글과 git을 띄우는 줄은 그대로입니다.
        for (from, to) in [
            (
                "  fqd_ask 4096 fqd_git rev-parse --show-prefix || return\n",
                "  fqd_git rev-parse --show-prefix || return\n",
            ),
            ("    \"$@\" 2>/dev/null\n", "    \"$@\" 2>/dev/null >&2\n"),
            ("  fqd_o=$(fqd_out \"$@\")\n", "  fqd_out \"$@\"\n"),
        ] {
            assert_eq!(DEPLOY.matches(from).count(), 1, "{from}");
            assert!(check_git(&DEPLOY.replacen(from, to, 1)).is_err(), "{to}");
        }
        // 규칙 하나에만 걸리는 글입니다: 목록에 있는 인자로 한 번 더 부르는 줄, 다른 명령의 낱말 하나, 주석에 적은 글.
        for more in [
            "  fqd_ask 4096 fqd_git rev-parse --show-prefix || return\n",
            "  log\n",
            "# show-toplevel\n",
        ] {
            assert!(check_git(&format!("{DEPLOY}{more}")).is_err(), "{more}");
        }
        // 원격을 읽는 명령에서 --local을 뗀 글도 걸립니다. 그 옵션이 없으면 git이 저장소 밖의 설정에 적힌 원격까지 답합니다.
        let local = "fqd_git config --local --get-regexp ";
        assert_eq!(DEPLOY.matches(local).count(), 1);
        assert!(check_git(&DEPLOY.replacen(local, "fqd_git config --get-regexp ", 1)).is_err());
    }

    #[test]
    fn the_folder_value_appears_only_in_five_listed_lines() {
        // 폴더 값을 담은 변수가 든 줄은 다섯뿐입니다. git에 주는 줄(-C 다음의 큰따옴표 안), 값 넣기 둘, 길이를 재는 줄, 절대 경로인지 보는 case의 낱말입니다.
        let listed = [
            r#"  fq_limit 2 "$fqd_tl" "$FQ_PR" "$fqd_gt" -C "$fqd_d" -c core.fsmonitor=false -c safe.bareRepository=explicit "$@" </dev/null"#,
            r#"  fqd_d=$(fqd_unhex "$1" && printf x) || fqd_d="#,
            "  fqd_d=${fqd_d%x}",
            r#"  if [ "$((${#fqd_d} * 2))" != "${#1}" ]; then"#,
            "    case $fqd_d in /*) ;; *) fqd_rs=fail ;; esac",
        ];
        let code = step_code(DEPLOY);
        let with_value: Vec<&str> = code
            .lines()
            .filter(|line| words(line).contains(&"fqd_d"))
            .collect();
        assert_eq!(first_difference(&with_value, &listed), None);
        // 폴더가 있는지를 셸로 먼저 보거나 그 폴더로 옮겨 가지 않습니다. 폴더를 여는 것은 git뿐입니다.
        for gone in ["[ -d", "[ ! -d", "ls -d", "test -d", "cd "] {
            assert!(!code.contains(gone), "{gone}");
        }
    }

    #[test]
    fn the_step_sets_five_and_unsets_fifty_six_names_before_any_command() {
        // 환경 줄 여덟은 fq_deploy의 몸에 이 차례로 붙어서 꼭 한 번 나옵니다.
        let block = format!("{}\n", ENV_LINES.join("\n"));
        assert_eq!(DEPLOY.matches(&block).count(), 1);
        let body = DEPLOY.split_once("\nfq_deploy() {\n").unwrap().1;
        let before = &body[..body.find(&block).unwrap()];
        // 그 앞에서는 git을 찾기만 하고 아무것도 띄우지 않습니다. 시계, docker, git이 모두 환경 줄 뒤입니다.
        assert!(before.contains("  fqd_find git\n  fqd_gt=$fqd_f\n"));
        for launch in [
            "$(", "fq_limit", "fqd_out", "fqd_err", "fqd_ask", "fqd_left", "fqd_take",
        ] {
            assert!(!before.contains(launch), "{launch}");
        }
        // 그 밖의 줄에는 환경을 건드리는 글이 없습니다. 주석 줄은 보지 않습니다.
        let code = step_code(DEPLOY);
        let touching: Vec<&str> = code
            .lines()
            .filter(|line| {
                let found = words(line);
                found.contains(&"export")
                    || found.contains(&"unset")
                    || line.contains("GIT_")
                    || line.contains("LC_ALL")
            })
            .collect();
        assert_eq!(first_difference(&touching, &ENV_LINES), None);
        // 주는 다섯은 값 넣기와 내보내기의 이름이 같고, 이름 차례로 놓으면 가짜 git이 적는 글과 같습니다.
        let mut given: Vec<&str> = ENV_LINES[0].split_whitespace().collect();
        let exported: Vec<&str> = ENV_LINES[1].split_whitespace().skip(1).collect();
        let named: Vec<&str> = given
            .iter()
            .map(|pair| pair.split_once('=').unwrap().0)
            .collect();
        assert_eq!(named, exported);
        given.sort_unstable();
        assert_eq!(given.join("\n"), GIVEN_ENV);
        // 지우는 이름은 쉰여섯이고 겹치지 않습니다.
        let unset: Vec<&str> = ENV_LINES[2..]
            .iter()
            .flat_map(|line| line.split_whitespace().skip(1))
            .collect();
        let mut unique = unset.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!((unset.len(), unique.len()), (56, 56));
        // 설계가 글자로 적은 열셋입니다. GIT_CONFIG_COUNT가 빠지면 번호가 붙은 쌍만 지워져 git이 모든 폴더에서 128로 끝납니다.
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_CONFIG",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_SYSTEM",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_NAMESPACE",
            "GIT_CEILING_DIRECTORIES",
        ] {
            assert!(unset.contains(&name), "{name}");
        }
        // 나머지는 번호가 붙은 쌍 스물, GIT_TRACE로 시작하는 스물둘, 참조를 다른 저장소에서 읽게 하는 이름 하나입니다.
        for n in 0..10 {
            for name in [
                format!("GIT_CONFIG_KEY_{n}"),
                format!("GIT_CONFIG_VALUE_{n}"),
            ] {
                assert!(unset.contains(&name.as_str()), "{name}");
            }
        }
        assert_eq!(
            unset
                .iter()
                .filter(|name| name.starts_with("GIT_TRACE"))
                .count(),
            22
        );
        assert!(unset.contains(&"GIT_REFERENCE_BACKEND"));
        // 설계의 목록에 없는 GIT_PREFIX는 지우지 않습니다. 주석에도 그 이름이 없습니다.
        assert!(!DEPLOY.contains("GIT_PREFIX"));
    }

    #[test]
    fn nonce_is_32_hex_chars_and_unique() {
        let first = new_nonce().unwrap();
        let second = new_nonce().unwrap();
        for nonce in [&first, &second] {
            assert_eq!(nonce.len(), 32, "{nonce}");
            assert!(
                nonce
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                "{nonce}"
            );
        }
        assert_ne!(first, second);
    }

    #[test]
    fn every_hostile_command_is_refused_or_sent_as_hex() {
        let mut refused = Vec::new();
        for (i, command) in HOSTILE.into_iter().enumerate() {
            match item_line(i, command) {
                None => refused.push(command),
                Some(line) => {
                    assert_eq!(line, format!("fq_item {i} {}", hex_of(command)));
                    assert!(line_ok(&line), "{line}");
                }
            }
        }
        assert_eq!(refused, REFUSED);
        for command in REFUSED {
            assert!(ask_problem(command).is_some(), "{command:?}");
        }
        assert_eq!(
            item_line(2, ";touch${IFS}PWNED3").as_deref(),
            Some("fq_item 2 3b746f756368247b4946537d50574e454433")
        );
        assert_eq!(item_line(9, "/opt").as_deref(), Some("fq_item 9 2f6f7074"));
    }

    #[test]
    fn a_line_with_a_word_that_is_not_hex_is_refused() {
        let raw = "fq_item 0 zz$(touch${IFS}PWNED31)";
        assert!(!line_ok(raw));
        for line in [
            "fq_item 0 6E6F",
            "fq_item 0 6e 6f",
            "fq_item  0 6e",
            "fq_item x 6e",
            "fq_item 0",
            "fq_item -1 6e",
            " fq_item 0 6e",
            "fq_item 0 6e\n",
            "fq_itemx 0 6e",
            "fq_item 0 6e;",
        ] {
            assert!(!line_ok(line), "{line:?}");
        }
        for line in ["fq_item 0 6e6f6465", "fq_item 12 ", "fq_item 3 7e2f"] {
            assert!(line_ok(line), "{line:?}");
        }
        // 줄 검사 없이 넣으면 셸이 그 줄을 풀어 실행합니다.
        let text = GATHER
            .replace("@DEPLOY@", "fq_deploy() { :; }")
            .replace("@UPLOG@", "fq_uplog() { :; }")
            .replace("@NONCE@", NONCE)
            .replace("@TP@", "2")
            .replace("@TI@", "2")
            .replace("@ITEMS@", &format!("{raw}\n"));
        for sh in shells() {
            let home = home_with("");
            let out = feed(sh, "/opt/demo/fish", home.path(), text.as_bytes());
            assert!(home.path().join("PWNED31").exists(), "{sh}: {out}");
        }
    }

    #[test]
    fn hostile_commands_run_nothing_under_a_real_shell() {
        for sh in shells() {
            let home = home_with(ADD_BIN);
            let recs = gather(sh, sh, home.path(), &HOSTILE);
            assert!(has(&recs, "end n=27"), "{sh}: {recs:?}");
            for (i, command) in HOSTILE.into_iter().enumerate() {
                assert_eq!(
                    has_start(&recs, &format!("item i={i} st=")),
                    item_line(i, command).is_some(),
                    "{sh}: {command:?}: {recs:?}"
                );
            }
            for dir in [home.path().to_path_buf(), home.path().join("bin")] {
                let pwned: Vec<String> = std::fs::read_dir(&dir)
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .filter(|name| name.starts_with("PWNED"))
                    .collect();
                assert!(pwned.is_empty(), "{sh}: {pwned:?}: {recs:?}");
            }
        }
    }

    #[test]
    fn a_shell_that_is_not_sh_like_searches_no_name() {
        for sh in shells() {
            let home = home_with(ADD_BIN);
            let fish = home.path().join("other/fish");
            write_program(&fish, "touch \"$HOME/fish-ran\"");
            let recs = gather(
                sh,
                fish.to_str().unwrap(),
                home.path(),
                &["demo-ok", "~/bin/demo-ok"],
            );
            assert!(
                has(&recs, "path src=none i=unsupported")
                    && has(&recs, "item i=0 st=nopath")
                    && has_start(&recs, "item i=1 st=ran "),
                "{sh}: {recs:?}"
            );
            assert!(!home.path().join("fish-ran").exists(), "{sh}: {recs:?}");
        }
    }

    #[test]
    fn hello_carries_the_real_home() {
        for sh in shells() {
            let dir = TempDir::new().unwrap();
            let real = dir.path().join("real-home");
            std::fs::create_dir(&real).unwrap();
            let link = dir.path().join("link-home");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            let recs = gather(sh, sh, &link, &[]);
            let hello = recs
                .iter()
                .find(|rec| rec.starts_with("hello "))
                .unwrap_or_else(|| panic!("{sh}: hello 레코드가 없습니다: {recs:?}"));
            let canonical = std::fs::canonicalize(&link).unwrap();
            let tail = format!(
                " home={} realhome={} shell={}",
                hex_of(link.to_str().unwrap()),
                hex_of(canonical.to_str().unwrap()),
                hex_of(sh)
            );
            assert!(
                hello.starts_with("hello v=1 ok=1 lim=") && hello.ends_with(&tail),
                "{sh}: {recs:?}"
            );
        }
    }

    // 다른 장비에서는 사용자의 셸이 시작 파일을 읽은 뒤에 /bin/sh -s를 띄웁니다. 그 시작 파일이 줄바꿈 없이 찍은 글이
    // hello 줄 앞에 붙으면 그 줄이 레코드로 읽히지 않으므로, 스크립트는 첫 레코드 앞에 빈 줄을 찍습니다.
    #[test]
    fn output_without_a_newline_before_the_script_does_not_hide_hello() {
        for sh in shells() {
            let home = home_with("");
            // 줄바꿈 없는 글을 찍고 나서 스크립트를 받을 셸로 바뀌는 프로그램입니다.
            let noisy = home.path().join("other/demo-noisy");
            write_program(&noisy, &format!("printf demo-noise\nexec {sh} -s"));
            let script = build_script(NONCE, &only_programs(&[]), &short());
            // sh 꼴이 아닌 사용자 셸이라 PATH 읽기를 건너뜁니다.
            let out = feed(
                noisy.to_str().unwrap(),
                "/opt/demo/fish",
                home.path(),
                script.text.as_bytes(),
            );
            assert!(out.starts_with("demo-noise"), "{sh}: {out}");
            let answer = parse_answer(out.as_bytes(), NONCE);
            assert!(
                matches!(answer.hello, Some(Hello::Ok { .. })),
                "{sh}: {out}"
            );
        }
    }

    // SHELL이 없으면 스크립트가 계정 기록에서 로그인 셸을 찾아 그 셸의 PATH에서 이름을 찾습니다. system-ops는
    // SYSTEM_OPS_USER_SHELL이 없으면 이 장비를 읽는 /bin/sh에 SHELL을 주지 않으므로, 그 /bin/sh가 SHELL을 스스로 채우지 않는
    // 셸(dash 등)이면 이 길로 갑니다.
    // dash로만 봅니다. bash는 SHELL이 없으면 계정 기록의 셸로 스스로 채워, 스크립트가 계정 기록을 묻는 갈래에 닿지 않고
    // 시험을 돌리는 계정의 셸을 띄웁니다.
    // 스크립트 글의 /usr/bin/dscl을 임시 홈의 가짜로 바꿔 넣어 계정 기록을 묻지 않고, 가짜가 답한 /bin/sh만 임시 홈에서 뜹니다.
    #[test]
    fn without_shell_the_script_takes_the_shell_from_the_account_record() {
        if !Path::new("/bin/dash").exists() {
            eprintln!("/bin/dash가 없어 SHELL 없이 계정 기록에서 셸을 찾는 길은 보지 않습니다");
            return;
        }
        let home = home_with(ADD_BIN);
        // 받은 인자를 옆 파일에 남기고 계정 기록의 줄을 찍는 가짜 dscl입니다.
        let dscl = home.path().join("other/demo-dscl");
        write_program(
            &dscl,
            "printf '%s\\n' \"$*\" > \"$0.args\"\necho 'UserShell: /bin/sh'",
        );
        let dscl = dscl.to_str().unwrap();
        let text = build_script(NONCE, &only_programs(&[ask("demo-ok")]), &short())
            .text
            .replace("/usr/bin/dscl", dscl);
        // 진짜 dscl이 한 군데도 남지 않아야 시험을 돌리는 계정의 기록을 묻지 않습니다.
        assert!(
            text.contains(dscl) && !text.contains("/usr/bin/dscl"),
            "{text}"
        );
        let out = feed_with("/bin/dash", None, home.path(), text.as_bytes());
        let recs = records(&out);
        let hello = recs
            .iter()
            .find(|rec| rec.starts_with("hello "))
            .unwrap_or_else(|| panic!("hello 레코드가 없습니다: {out}"));
        assert!(
            hello.ends_with(&format!(" shell={}", hex_of("/bin/sh"))),
            "{recs:?}"
        );
        let file = hex_of(&format!("{}/bin/demo-ok", home.path().display()));
        assert!(
            has(&recs, "path src=interactive i=ok")
                && has_start(&recs, &format!("item i=0 st=ran file={file} ")),
            "{recs:?}"
        );
        // 가짜가 불리지 않았으면 셸이 다른 길로 정해진 것입니다.
        let args =
            std::fs::read_to_string(format!("{dscl}.args")).expect("가짜 dscl이 불려야 합니다");
        assert!(
            args.starts_with(". -read /Users/") && args.ends_with(" UserShell\n"),
            "{args}"
        );
    }

    #[test]
    fn a_cut_script_runs_all_or_nothing() {
        for (asked, uplog, text) in all_texts(&["~/bin/demo-mark"], &short()) {
            let len = text.len();
            for sh in shells() {
                let (mut all, mut nothing) = (0, 0);
                for cut in (0..len).step_by(331).chain(len - 40..=len) {
                    let home = TempDir::new().unwrap();
                    write_program(
                        &home.path().join("bin/demo-mark"),
                        "touch \"$HOME/demo-ran\"",
                    );
                    // sh 꼴이 아닌 사용자 셸이라 PATH 읽기를 건너뜁니다.
                    let out = feed(sh, "/opt/demo/fish", home.path(), &text.as_bytes()[..cut]);
                    let ran = home.path().join("demo-ran").exists();
                    let recs = records(&out);
                    if has_start(&recs, "hello ") {
                        assert!(cut + 1 >= len, "{sh} {cut}: 닫는 줄이 오기 전에 돌았다");
                        assert!(
                            out.contains(&format!("\nFQ1 {NONCE} end n=1\n")) && ran,
                            "{sh} {cut}: {out}"
                        );
                        assert_eq!(
                            has(&recs, "dend st=nopath c=0 r=0"),
                            asked,
                            "{sh} {cut}: {out}"
                        );
                        // 끝까지 간 글에서 lend 기록은 기록을 물었을 때만 있다. 사용자 셸이 sh 꼴이 아니어도 온다(걸음은 사용자 셸의 PATH를 쓰지 않는다).
                        // 이 홈에는 상태 폴더가 없어 없음(none)이다.
                        assert_eq!(
                            has(&recs, "lend st=none n=0 t=-"),
                            uplog,
                            "{sh} {cut}: {out}"
                        );
                        assert_eq!(has_start(&recs, "lend "), uplog, "{sh} {cut}: {out}");
                        all += 1;
                    } else {
                        assert!(recs.is_empty() && !ran, "{sh} {cut}: {out}");
                        nothing += 1;
                    }
                }
                assert!(all > 0 && nothing > 0, "{sh}: all {all}, nothing {nothing}");
            }
        }
    }

    // 가짜가 그 이름으로 불리는 PATH인지 먼저 본다. 아니면 그 뒤에 불리지 않은 것이 아무것도 말해 주지 않는다.
    // 네 이름을 한 줄씩 넣어 저마다 한 번 불린 것을 보고, 표시 파일을 지워 처음으로 되돌린다. 잘린 글을 넣는 두 시험이 함께 쓴다.
    fn assert_trips_run_by_name(sh: &str, home: &Path, path: &str, mark: &Path) {
        feed_path(sh, home, b"f\nfq\ne\nex\n", path);
        assert_eq!(
            std::fs::read_to_string(mark).unwrap(),
            "f\nfq\ne\nex\n",
            "{sh}"
        );
        std::fs::remove_file(mark).unwrap();
    }

    // 맨 위의 줄이 낱말의 가운데에서 끊겨도 그 조각과 이름이 같은 프로그램이 돌지 않는다.
    #[test]
    fn a_read_script_cut_inside_a_word_starts_no_program() {
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let other = home.path().join("other");
            // 불리면 제 이름을 other/demo-tripped 에 적는 가짜들이다. e 와 ex 는 끝의 `exit 0` 줄이 끊긴 조각이다.
            let mark = trip(&other, &["f", "fq", "e", "ex"]);
            let path = format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", other.display());
            assert_trips_run_by_name(sh, home.path(), &path, &mark);
            for (asked, uplog, text) in all_texts(&["node"], &Limits::default()) {
                let cuts = cut_places(&text);
                // 자리를 찾는 식이 빈 목록을 내면 아래가 아무것도 보지 않는다.
                assert!(cuts.len() > 20, "{sh} {asked} {uplog}: {cuts:?}");
                for cut in cuts {
                    let out = feed_path(sh, home.path(), &text.as_bytes()[..cut], &path);
                    assert!(
                        !mark.exists(),
                        "{sh} {asked} {uplog} {cut}: 가짜가 돌았다: {:?}",
                        std::fs::read_to_string(&mark)
                    );
                    if cut + 1 >= text.len() {
                        // 닫는 `}`가 왔으니 글이 끝까지 돈다.
                        assert!(
                            out.contains(&format!("\nFQ1 {NONCE} end n=1\n")),
                            "{sh} {asked} {uplog} {cut}: {out}"
                        );
                        // 끝까지 간 글에서 lend 기록은 기록을 물었을 때만 있다. 이 홈에는 상태 폴더가 없어 없음(none)이다.
                        assert_eq!(
                            out.contains(&format!("\nFQ1 {NONCE} lend st=none n=0 t=-\n")),
                            uplog,
                            "{sh} {asked} {uplog} {cut}: {out}"
                        );
                        assert_eq!(
                            out.contains(" lend "),
                            uplog,
                            "{sh} {asked} {uplog} {cut}: {out}"
                        );
                    } else {
                        assert!(
                            out.is_empty(),
                            "{sh} {asked} {uplog} {cut}: 닫는 줄이 오기 전에 무엇이 찍혔다: {out}"
                        );
                    }
                }
            }
        }
    }

    // 모든 자리(0..=len). 셸을 글의 바이트 수만큼 띄우므로 오래 걸려(네 글과 두 셸에 17만 번쯤) 평소에는 돌리지 않는다.
    #[test]
    #[ignore = "깨 보기: 모든 자리에서 잘라 넣는다(10분 넘게 걸릴 수 있다)"]
    fn every_cut_of_the_read_script_runs_all_or_nothing() {
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let other = home.path().join("other");
            let mark = trip(&other, &["f", "fq", "e", "ex"]);
            let path = format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", other.display());
            assert_trips_run_by_name(sh, home.path(), &path, &mark);
            for (asked, uplog, text) in all_texts(&["node"], &Limits::default()) {
                // 주석의 한글 가운데에서 끊기는 자리도 든다(바이트로 자른다).
                for cut in 0..=text.len() {
                    let out = feed_path(sh, home.path(), &text.as_bytes()[..cut], &path);
                    assert!(
                        !mark.exists(),
                        "{sh} {asked} {uplog} {cut}: 가짜가 돌았다: {:?}",
                        std::fs::read_to_string(&mark)
                    );
                    if cut + 1 >= text.len() {
                        assert!(
                            out.contains(&format!("\nFQ1 {NONCE} end n=1\n")),
                            "{sh} {asked} {uplog} {cut}: {out}"
                        );
                        // 끝까지 간 글에서 lend 기록은 기록을 물었을 때만 있다. 이 홈에는 상태 폴더가 없어 없음(none)이다.
                        assert_eq!(
                            out.contains(&format!("\nFQ1 {NONCE} lend st=none n=0 t=-\n")),
                            uplog,
                            "{sh} {asked} {uplog} {cut}: {out}"
                        );
                        assert_eq!(
                            out.contains(" lend "),
                            uplog,
                            "{sh} {asked} {uplog} {cut}: {out}"
                        );
                    } else {
                        assert!(
                            out.is_empty(),
                            "{sh} {asked} {uplog} {cut}: 닫는 줄이 오기 전에 무엇이 찍혔다: {out}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_step_ends_with_nopath_when_the_path_is_not_read() {
        let slow = format!("{ONLY_BIN}/bin/sleep 30\n");
        // 사용자 셸(None이면 돌리는 셸 자신), 셸 시작 파일, PATH 읽기의 제한(초), 바라는 path 레코드입니다.
        let cases = [
            (
                Some("/opt/demo/fish"),
                ONLY_BIN,
                15,
                "path src=none i=unsupported",
            ),
            (None, "PATH=bin\nexport PATH\n", 15, "path src=none i=fail"),
            (None, slow.as_str(), 1, "path src=none i=fail"),
        ];
        for sh in shells() {
            for (user_shell, profile, path, path_record) in cases {
                let home = home_with(profile);
                // 임시 홈의 bin과 바탕 PATH의 앞에 발 걸림을 둡니다. PATH를 읽지 못한 걸음은 어느 쪽에서도 찾지 않습니다.
                let in_bin = trip(&home.path().join("bin"), &["docker", "git"]);
                let (base, in_base) = base_with_trips(home.path());
                let limits = Limits {
                    path,
                    ..Limits::default()
                };
                let text = build_script(NONCE, &asking(&["demo-ok"]), &limits).text;
                let mut env = vec![("PATH", base.as_str())];
                if let Some(shell) = user_shell {
                    env.push(("SHELL", shell));
                }
                let recs = only_records(&run_script(sh, home.path(), &text, &env));
                assert!(
                    has(&recs, path_record)
                        && has(&recs, "item i=0 st=nopath")
                        && has(&recs, "dend st=nopath c=0 r=0")
                        && has(&recs, "end n=1"),
                    "{sh} {profile:?}: {recs:?}"
                );
                assert!(!in_bin.exists() && !in_base.exists(), "{sh} {profile:?}");
            }
        }
    }

    #[test]
    fn the_step_ends_with_nodocker_when_the_path_has_no_docker() {
        // 임시 홈의 bin에 무엇을 두는 함수입니다.
        type Put = fn(&Path);
        // 셸 시작 파일과, 임시 홈의 bin에 두는 것입니다.
        let cases: [(&str, Put); 4] = [
            // ① bin에 docker가 없습니다. docker는 스크립트를 돌리는 셸이 물려받은 바탕 PATH의 앞 폴더에만 있고(아래에서 경우마다 두는 발 걸림),
            // 사용자 셸의 PATH에는 그 폴더가 없습니다. 걸음이 사용자 셸의 PATH 밖에서도 찾으면 그 발 걸림을 밟습니다.
            (ONLY_BIN, |_| {}),
            // ② docker라는 이름의 폴더입니다.
            (ONLY_BIN, |bin| {
                std::fs::create_dir_all(bin.join("docker")).unwrap()
            }),
            // ③ 실행 권한이 없는 docker 파일입니다.
            (ONLY_BIN, |bin| {
                let docker = bin.join("docker");
                std::fs::write(&docker, "#!/bin/sh\nexit 0\n").unwrap();
                std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o644)).unwrap();
            }),
            // ④ PATH의 낱말이 파일 이름으로 펼쳐지면 bin에 닿는 홈입니다. 걸음은 펼치지 않습니다.
            ("PATH=\"$HOME/b*n\"\nexport PATH\n", |bin| {
                trip(bin, &["docker"]);
            }),
        ];
        for sh in shells() {
            for (n, (profile, put)) in cases.iter().enumerate() {
                let home = home_with(profile);
                let bin = home.path().join("bin");
                put(&bin);
                let (base, in_base) = base_with_trips(home.path());
                let text = build_script(NONCE, &asking(&["demo-ok"]), &Limits::default()).text;
                let recs = only_records(&run_script(
                    sh,
                    home.path(),
                    &text,
                    &[("PATH", base.as_str())],
                ));
                assert!(
                    has(&recs, "path src=interactive i=ok")
                        && has(&recs, "dend st=nodocker c=0 r=0")
                        && has(&recs, "end n=1"),
                    "{sh} {}: {recs:?}",
                    n + 1
                );
                assert!(
                    !bin.join("demo-tripped").exists() && !in_base.exists(),
                    "{sh} {}",
                    n + 1
                );
            }
        }
    }

    #[test]
    fn the_step_runs_after_the_programs_and_before_the_end() {
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let text = build_script(
                NONCE,
                &asking(&["demo-ok", "demo-none"]),
                &Limits::default(),
            )
            .text;
            let recs = only_records(&run_script(sh, home.path(), &text, &[]));
            let kinds: Vec<&str> = recs
                .iter()
                .map(|rec| rec.split(' ').next().unwrap())
                .collect();
            assert_eq!(
                kinds,
                ["hello", "path", "item", "item", "dend", "end"],
                "{sh}: {recs:?}"
            );
            assert!(
                has_start(&recs, "item i=0 st=ran ")
                    && has(&recs, "item i=1 st=absent")
                    && has(&recs, "dend st=nodocker c=0 r=0")
                    && has(&recs, "end n=2"),
                "{sh}: {recs:?}"
            );
        }
    }

    #[test]
    fn the_step_calls_ps_once_with_its_fixed_arguments() {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        // 셸 시작 파일과, 그때 걸음이 docker에 주는 PATH(임시 홈 아래의 폴더 이름들)입니다.
        // 둘째는 PATH의 첫 폴더에 실행할 수 없는 docker가 있어 다음 폴더의 것을 씁니다. 셋째는 절대 경로가 아닌 낱말과 빈 낱말이 빠집니다.
        let cases = [
            (ONLY_BIN, vec!["bin"]),
            (
                "PATH=\"$HOME/bin0:$HOME/bin\"\nexport PATH\n",
                vec!["bin0", "bin"],
            ),
            ("PATH=\":demo-rel:$HOME/bin:\"\nexport PATH\n", vec!["bin"]),
        ];
        for sh in shells() {
            for (profile, folders) in &cases {
                let home = home_with(profile);
                let docker = fake_docker(&home.path().join("bin"), &says("", "", 0), "exit 70");
                let unusable = home.path().join("bin0/docker");
                std::fs::create_dir_all(unusable.parent().unwrap()).unwrap();
                std::fs::write(&unusable, "#!/bin/sh\nexit 9\n").unwrap();
                let recs = only_records(&run_script(sh, home.path(), &text, &[]));
                assert_eq!(dend_of(&recs), "dend st=ok c=0 r=0", "{sh} {profile:?}");
                let path: Vec<String> = folders
                    .iter()
                    .map(|folder| format!("{}/{folder}", home.path().display()))
                    .collect();
                // 성공한 ps는 한 번만 불립니다. 인자 셋, 빈 표준 입력, 받은 PATH까지 글자로 봅니다.
                assert_eq!(
                    calls(&docker),
                    [format!(
                        "3:[ps][-aq][--no-trunc] stdin=eof path={}",
                        path.join(":")
                    )],
                    "{sh} {profile:?}"
                );
            }
        }
    }

    #[test]
    fn the_step_tells_apart_the_ways_ps_fails() {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        // 권한 글에 데몬 글이 섞인 것입니다. 권한을 먼저 봅니다.
        let denied = "demo: permission denied while trying to connect to the Docker daemon socket at unix:///demo/docker.sock\n";
        // 이름, ps 갈래의 글, 바라는 레코드, ps가 불린 수입니다.
        let cases = [
            ("컨테이너 없음", says("", "", 0), "dend st=ok c=0 r=0", 1),
            ("빈 줄만", says("\n\n\n", "", 0), "dend st=ok c=0 r=0", 1),
            (
                "성공했는데 표준 오류에 글",
                says("", "WARNING: demo warning from the client on stderr\n", 0),
                "dend st=ok c=0 r=0",
                1,
            ),
            (
                "권한(데몬 글이 섞임)",
                says("", denied, 1),
                "dend st=noperm c=0 r=0",
                2,
            ),
            (
                "권한(대문자 P, 코드 125)",
                says("", "demo: Got Permission denied on the demo socket\n", 125),
                "dend st=noperm c=0 r=0",
                2,
            ),
            // 띄울 수 없는 파일의 코드 둘입니다. 표준 오류에 권한 글이 있어도 한 번만 부르고 fail입니다.
            (
                "코드 126(권한 글이 있어도 한 번만 부름)",
                says("", "demo: Permission denied\n", 126),
                "dend st=fail c=0 r=0",
                1,
            ),
            (
                "코드 127(권한 글이 있어도 한 번만 부름)",
                says("", "demo: Permission denied\n", 127),
                "dend st=fail c=0 r=0",
                1,
            ),
            (
                "데몬 ①",
                says("", "demo: is the demo daemon running?\n", 1),
                "dend st=nodaemon c=0 r=0",
                2,
            ),
            (
                "데몬 ②",
                says("", "demo: check that the daemon is running\n", 1),
                "dend st=nodaemon c=0 r=0",
                2,
            ),
            (
                "데몬 ③",
                says(
                    "",
                    "demo: Cannot connect to the Docker daemon at unix:///demo/docker.sock\n",
                    1,
                ),
                "dend st=nodaemon c=0 r=0",
                2,
            ),
            (
                "데몬 ④",
                says(
                    "",
                    "demo: failed to connect to the docker API at unix:///demo/docker.sock\n",
                    1,
                ),
                "dend st=nodaemon c=0 r=0",
                2,
            ),
            (
                "그 밖의 글",
                says("", "demo: something else went wrong\n", 1),
                "dend st=fail c=0 r=0",
                2,
            ),
            ("글 없이 코드 3", says("", "", 3), "dend st=fail c=0 r=0", 2),
            (
                "ID를 내고 실패",
                says(&demo_ids(1), "demo: listing stopped early\n", 1),
                "dend st=fail c=0 r=0",
                2,
            ),
            (
                "글 없이 코드 64",
                "exit 64".to_string(),
                "dend st=fail c=0 r=0",
                2,
            ),
        ];
        for sh in shells() {
            for (name, ps, want, times) in &cases {
                let home = home_with(ONLY_BIN);
                let (recs, got) = run_ps(sh, home.path(), ps, &text);
                assert_eq!((dend_of(&recs), got), (*want, *times), "{sh} {name}");
            }
        }
        // 가짜가 아닌 bin/docker 둘입니다. 띄울 수 없는 파일이라 fq_limit이 126이나 127로 끝납니다(어느 쪽인지는 갈래와 셸마다 다릅니다).
        // 지은 글 그대로와, 셸만으로 시간을 재는 갈래로 바꾼 글로 봅니다. 뒤의 갈래에서는 파일을 띄우지 못한 셸이 표준 오류에 제 글을 찍습니다.
        let plain = with_plain_limit(&text);
        for sh in shells() {
            for (road, text) in [("지은 글", &text), ("셸만 쓰는 갈래", &plain)] {
                for body in ["#!/opt/demo/no-such-interpreter\n", "#!/etc/hosts\n"] {
                    let home = home_with(ONLY_BIN);
                    let docker = home.path().join("bin/docker");
                    std::fs::write(&docker, body).unwrap();
                    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755))
                        .unwrap();
                    let recs = only_records(&run_script(sh, home.path(), text, &[]));
                    assert_eq!(
                        dend_of(&recs),
                        "dend st=fail c=0 r=0",
                        "{sh} {road} {body:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_step_fails_when_ps_answers_a_line_that_is_not_an_id() {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        let good = "a1".repeat(32);
        // 이름, ID 201개 뒤에 붙이는 줄, 바라는 레코드, ps가 불린 수입니다. 어긋난 줄을 놓치면 끝이 toomany가 됩니다.
        let cases = [
            (
                "견줄 값(어긋난 줄 없음)",
                String::new(),
                "dend st=toomany c=0 r=0",
                1,
            ),
            (
                "63자",
                format!("{}b\n", "b2".repeat(31)),
                "dend st=fail c=0 r=0",
                1,
            ),
            (
                "65자",
                format!("{}b\n", "b2".repeat(32)),
                "dend st=fail c=0 r=0",
                1,
            ),
            (
                "대문자",
                format!("{}\n", "B2".repeat(32)),
                "dend st=fail c=0 r=0",
                1,
            ),
            (
                "16진이 아닌 글자",
                format!("{}\n", "g2".repeat(32)),
                "dend st=fail c=0 r=0",
                1,
            ),
            (
                "글 한 줄",
                "WARNING: demo warning from the client\n".to_string(),
                "dend st=fail c=0 r=0",
                1,
            ),
            (
                "줄 끝의 CR",
                format!("{good}\r\n"),
                "dend st=fail c=0 r=0",
                1,
            ),
            ("앞의 빈칸", format!(" {good}\n"), "dend st=fail c=0 r=0", 1),
            (
                "한 줄에 둘",
                format!("{good} {good}\n"),
                "dend st=fail c=0 r=0",
                1,
            ),
            (
                "셸의 글",
                "$(touch PWNED-ps1)\n`touch PWNED-ps2`\n; touch PWNED-ps3\n".to_string(),
                "dend st=fail c=0 r=0",
                1,
            ),
            (
                "별표(파일 이름으로 펼치면 good이 됨)",
                "a*\n".to_string(),
                "dend st=fail c=0 r=0",
                1,
            ),
        ];
        for sh in shells() {
            for (name, bad, want, times) in &cases {
                let home = home_with(ONLY_BIN);
                // 걸음은 임시 홈에서 돕니다. 별표가 펼쳐지면 이 파일의 이름이 됩니다.
                std::fs::write(home.path().join(&good), "").unwrap();
                let ps = says(&format!("{}{bad}", demo_ids(201)), "", 0);
                let (recs, got) = run_ps(sh, home.path(), &ps, &text);
                assert_eq!((dend_of(&recs), got), (*want, *times), "{sh} {name}");
                for mark in ["PWNED-ps1", "PWNED-ps2", "PWNED-ps3"] {
                    assert!(!home.path().join(mark).exists(), "{sh} {name} {mark}");
                }
            }
        }
    }

    #[test]
    fn the_step_ends_with_toomany_or_fail_when_ps_answers_too_much() {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        // 답이 64KiB를 넘으면 상태 줄이 잘립니다. 그때까지 읽은 ID가 200개를 넘으면 toomany, 아니면 fail입니다.
        let cases = [
            (
                "ID 201개(13,065바이트)",
                says(&demo_ids(201), "", 0),
                "dend st=toomany c=0 r=0",
                1,
            ),
            (
                "ID 1,009개(65,585바이트)",
                says(&demo_ids(1009), "", 0),
                "dend st=toomany c=0 r=0",
                1,
            ),
            (
                "긴 줄 100개(70,000바이트)",
                says(&format!("{}\n", "x".repeat(699)).repeat(100), "", 0),
                "dend st=fail c=0 r=0",
                1,
            ),
            (
                "짧은 줄 9,000개(72,000바이트)",
                says(&"demo-xx\n".repeat(9000), "", 0),
                "dend st=fail c=0 r=0",
                1,
            ),
            (
                "ID 150개 뒤에 긴 줄 90개(72,750바이트)",
                says(
                    &format!(
                        "{}{}",
                        demo_ids(150),
                        format!("{}\n", "y".repeat(699)).repeat(90)
                    ),
                    "",
                    0,
                ),
                "dend st=fail c=0 r=0",
                1,
            ),
        ];
        for sh in shells() {
            for (name, ps, want, times) in &cases {
                let home = home_with(ONLY_BIN);
                let (recs, got) = run_ps(sh, home.path(), ps, &text);
                assert_eq!((dend_of(&recs), got), (*want, *times), "{sh} {name}");
            }
        }
    }

    #[test]
    fn the_step_keeps_its_time_budget_around_ps() {
        // 가짜 시계의 제 규칙입니다: 답을 차례로 찍고 마지막 답을 되풀이하며, 불린 수를 남깁니다.
        let dir = TempDir::new().unwrap();
        let clock = fake_clock(dir.path(), &["1000", "08"]);
        for want in ["1000\n", "08\n", "08\n"] {
            let out = Command::new(&clock).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), want);
        }
        assert_eq!(clock_reads(&clock), 3);
        let other = TempDir::new().unwrap();
        let out = Command::new(fake_clock(other.path(), &[]))
            .output()
            .unwrap();
        assert!(out.stdout.is_empty());
        assert_eq!(out.status.code(), Some(1));

        let sleeps = "exec /bin/sleep 7".to_string();
        let denied = says("", "demo: permission denied\n", 1);
        let none = says("", "", 0);
        let huge = format!("1{}", "0".repeat(24));
        // 16자리와 19자리 수입니다. 둘 다 셸의 셈에 담기는 크기라, 걸음이 자리 수로 걸러야만 읽지 못한 것이 됩니다.
        let sixteen = format!("1{}", "0".repeat(15));
        let nineteen = format!("1{}", "0".repeat(18));
        // 이름, ps 갈래의 글, 예산, 제한, 시계의 답(None이면 진짜 시계), 바라는 레코드, ps가 불린 수, 시계를 읽은 수입니다.
        // 진짜 시계로 도는 경우에는 읽은 수를 보지 않아 0을 적어 둡니다.
        let cases = [
            (
                "ps가 제한을 넘김",
                &sleeps,
                5,
                1,
                None,
                "dend st=timeout c=0 r=0",
                1,
                0,
            ),
            (
                "예산이 0초",
                &none,
                0,
                10,
                None,
                "dend st=timeout c=0 r=0",
                0,
                0,
            ),
            (
                "ps 앞에서 예산이 다 됨",
                &none,
                40,
                10,
                Some(vec!["1000", "1040"]),
                "dend st=timeout c=0 r=0",
                0,
                2,
            ),
            (
                "한 번 더 부르기 앞에서 다 됨",
                &denied,
                40,
                10,
                Some(vec!["1000", "1000", "1040"]),
                "dend st=timeout c=0 r=0",
                1,
                3,
            ),
            (
                "남은 2초만 줌",
                &sleeps,
                40,
                10,
                Some(vec!["1000", "1038"]),
                "dend st=timeout c=0 r=0",
                1,
                2,
            ),
            (
                "시계를 읽지 못함",
                &none,
                40,
                10,
                Some(vec![]),
                "dend st=ok c=0 r=0",
                1,
                1,
            ),
            (
                "시계 없이 ps가 제한을 넘김",
                &sleeps,
                5,
                1,
                Some(vec![]),
                "dend st=timeout c=0 r=0",
                1,
                1,
            ),
            (
                "수가 아닌 답",
                &none,
                40,
                10,
                Some(vec!["demo-not-a-number"]),
                "dend st=ok c=0 r=0",
                1,
                1,
            ),
            (
                "도중에 깨짐",
                &denied,
                40,
                10,
                Some(vec!["1000", "x", ""]),
                "dend st=noperm c=0 r=0",
                2,
                3,
            ),
            (
                "1000 다음에 08",
                &denied,
                40,
                10,
                Some(vec!["1000", "08"]),
                "dend st=noperm c=0 r=0",
                2,
                3,
            ),
            (
                "1000 다음에 16자리",
                &denied,
                40,
                10,
                Some(vec!["1000", sixteen.as_str()]),
                "dend st=noperm c=0 r=0",
                2,
                3,
            ),
            (
                "1000 다음에 19자리",
                &denied,
                40,
                10,
                Some(vec!["1000", nineteen.as_str()]),
                "dend st=noperm c=0 r=0",
                2,
                3,
            ),
            (
                "1000 다음에 25자리",
                &denied,
                40,
                10,
                Some(vec!["1000", huge.as_str()]),
                "dend st=noperm c=0 r=0",
                2,
                3,
            ),
            (
                "첫 답이 08",
                &denied,
                40,
                10,
                Some(vec!["08", "1000", "5000"]),
                "dend st=noperm c=0 r=0",
                2,
                1,
            ),
            (
                "첫 답이 16자리",
                &none,
                40,
                10,
                Some(vec!["1000000000000000", "1000000000000040"]),
                "dend st=ok c=0 r=0",
                1,
                1,
            ),
            (
                "15자리는 수로 읽음",
                &none,
                40,
                10,
                Some(vec!["999999999999959", "999999999999999"]),
                "dend st=timeout c=0 r=0",
                0,
                2,
            ),
        ];
        for sh in shells() {
            for (name, ps, deploy, deploy_command, answers, want, times, reads) in &cases {
                let limits = Limits {
                    deploy: *deploy,
                    deploy_command: *deploy_command,
                    ..Limits::default()
                };
                let built = build_script(NONCE, &asking(&[]), &limits).text;
                let home = home_with(ONLY_BIN);
                let side = TempDir::new().unwrap();
                let clock = answers
                    .as_ref()
                    .map(|answers| fake_clock(side.path(), answers));
                let text = match &clock {
                    Some(clock) => with_clock(&built, clock),
                    None => built,
                };
                let (recs, got) = run_ps(sh, home.path(), ps, &text);
                assert_eq!((dend_of(&recs), got), (*want, *times), "{sh} {name}");
                if let Some(clock) = &clock {
                    assert_eq!(clock_reads(clock), *reads, "{sh} {name}");
                }
            }
        }
    }

    #[test]
    fn the_program_records_come_even_when_docker_hangs() {
        let limits = Limits {
            deploy: 5,
            deploy_command: 1,
            ..Limits::default()
        };
        let text = build_script(NONCE, &asking(&["demo-ok", "~/bin/demo-ok"]), &limits).text;
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let (recs, got) = run_ps(sh, home.path(), "exec /bin/sleep 7", &text);
            let kinds: Vec<&str> = recs
                .iter()
                .map(|rec| rec.split(' ').next().unwrap())
                .collect();
            assert_eq!(
                kinds,
                ["hello", "path", "item", "item", "dend", "end"],
                "{sh}: {recs:?}"
            );
            assert!(
                has_start(&recs, "item i=0 st=ran ") && has_start(&recs, "item i=1 st=ran "),
                "{sh}: {recs:?}"
            );
            assert_eq!(dend_of(&recs), "dend st=timeout c=0 r=0", "{sh}");
            assert_eq!(recs.last().map(String::as_str), Some("end n=2"), "{sh}");
            assert_eq!(got, 1, "{sh}");
        }
    }

    #[test]
    fn the_step_emits_one_ctr_record_for_each_container() {
        let text = build_script(NONCE, &asking(&["demo-ok"]), &Limits::default()).text;
        // 라벨이 있는 것(폴더 라벨만 없음)과, 멈춰 있고 폴더 라벨이 윗값을 넘는 것입니다.
        let web = FakeContainer {
            name: "/demo-blog-web-1".to_string(),
            health: "healthy".to_string(),
            project: "demo-blog".to_string(),
            service: "web".to_string(),
            revision: "a".repeat(40),
            source: "https://example.com/demo/demo-blog".to_string(),
            ..demo_container(0)
        };
        let worker = FakeContainer {
            state: "exited".to_string(),
            restarts: 7,
            exit: -1,
            folder: format!("/srv/demo/{}", "d".repeat(503)),
            ..demo_container(1)
        };
        // 첫 레코드는 설계의 키와 차례대로 글자로 적습니다. 소스 라벨의 주소는 열쇠로 줄어 실립니다.
        let first = format!(
            "ctr id={} nm={} im={} st={} hl={} rc=0 ec=0 pj={} sv={} wd= rv={} so={}",
            web.id,
            hex_of("/demo-blog-web-1"),
            hex_of("ghcr.io/demo/demo-blog:latest"),
            hex_of("running"),
            hex_of("healthy"),
            hex_of("demo-blog"),
            hex_of("web"),
            hex_of(&"a".repeat(40)),
            hex_of("example.com demo/demo-blog")
        );
        let want = [
            first,
            ctr_of(&worker.line(), ""),
            "dend st=ok c=2 r=0".to_string(),
        ];
        assert!(want[1].ends_with(" rc=7 ec=-1 pj= sv= wd=- rv= so="));
        let all = [web, worker];
        let ids: Vec<&str> = all.iter().map(|one| one.id.as_str()).collect();
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let docker = docker_with(&home.path().join("bin"), &all);
            let out = run_script(sh, home.path(), &text, &[]);
            // 폴더 라벨이 없거나 윗값을 넘는 컨테이너에는 repo가 없고 r에 세지 않습니다.
            assert_eq!(step_records(&out), want, "{sh}");
            // 프로그램 줄의 수는 걸음의 레코드와 상관없이 그대로입니다.
            let last = only_records(&out).pop();
            assert_eq!(last.as_deref(), Some("end n=1"), "{sh}");
            assert_two_calls(&docker, home.path(), &ids, sh);
        }
        // 한 컨테이너짜리 둘입니다. 값마다 윗값을 한 바이트 넘는 것은 - 로, 꼭 윗값인 것은 16진 낱말 그대로 실립니다.
        // 주소가 아닌 소스 라벨은 ? 입니다.
        let over = FakeContainer {
            name: format!("/{}", "n".repeat(129)),
            image: "i".repeat(513),
            state: "s".repeat(17),
            health: "h".repeat(17),
            project: "p".repeat(129),
            service: "v".repeat(129),
            folder: format!("/srv/demo/{}", "w".repeat(503)),
            revision: "r".repeat(65),
            source: "o".repeat(513),
            ..demo_container(1)
        };
        let edge = FakeContainer {
            name: format!("/{}", "n".repeat(128)),
            image: "i".repeat(512),
            state: "s".repeat(16),
            health: "h".repeat(16),
            project: "p".repeat(128),
            service: "v".repeat(128),
            folder: String::new(),
            revision: "r".repeat(64),
            source: "o".repeat(512),
            ..demo_container(2)
        };
        let singles = [
            (
                "윗값을 넘음",
                vec![
                    format!(
                        "ctr id={} nm=- im=- st=- hl=- rc=0 ec=0 pj=- sv=- wd=- rv=- so=-",
                        over.id
                    ),
                    "dend st=ok c=1 r=0".to_string(),
                ],
                over,
            ),
            (
                "꼭 윗값",
                vec![ctr_of(&edge.line(), "?"), "dend st=ok c=1 r=0".to_string()],
                edge,
            ),
        ];
        for sh in shells() {
            for (name, want, one) in &singles {
                let home = home_with(ONLY_BIN);
                let docker = docker_with(&home.path().join("bin"), std::slice::from_ref(one));
                let out = run_script(sh, home.path(), &text, &[]);
                assert_eq!(step_records(&out), *want, "{sh} {name}");
                assert_two_calls(
                    &docker,
                    home.path(),
                    &[one.id.as_str()],
                    &format!("{sh} {name}"),
                );
            }
        }
    }

    #[test]
    fn docker_inspect_receives_the_designed_template_and_the_ids_in_ps_order() {
        // 틀의 기대 값부터 봅니다.
        let template = design_template();
        assert!(
            template.starts_with(
                "FQC {{.Id}} nm={{with .Name}}{{if lt (len .) 130}}{{printf \"%x\" .}}{{else}}-{{end}}{{end}} im="
            ),
            "{template}"
        );
        assert_eq!(template.len(), 1196);
        assert!(!template.contains('\n') && !template.contains("V("));
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        let all = [demo_container(0), demo_container(1), demo_container(2)];
        let lines: Vec<String> = all.iter().map(FakeContainer::line).collect();
        let (c0, c1, c2) = (&all[0].id, &all[1].id, &all[2].id);
        // 이름, ps가 찍는 글, inspect가 받아야 하는 ID, 바라는 레코드입니다.
        let cases = [
            (
                "하나",
                format!("{c0}\n"),
                vec![c0.as_str()],
                vec![ctr_of(&lines[0], ""), "dend st=ok c=1 r=0".to_string()],
            ),
            (
                "차례가 섞이고 빈 줄이 끼고 끝에 줄 바꿈이 없음",
                format!("{c2}\n\n{c0}\n{c1}"),
                vec![c2.as_str(), c0.as_str(), c1.as_str()],
                vec![
                    ctr_of(&lines[2], ""),
                    ctr_of(&lines[0], ""),
                    ctr_of(&lines[1], ""),
                    "dend st=ok c=3 r=0".to_string(),
                ],
            ),
        ];
        for sh in shells() {
            for (name, ps, ids, want) in &cases {
                let home = home_with(ONLY_BIN);
                let docker = fake_docker(
                    &home.path().join("bin"),
                    &says(ps, "", 0),
                    &answers_for(&all),
                );
                let out = run_script(sh, home.path(), &text, &[]);
                assert_eq!(step_records(&out), *want, "{sh} {name}");
                assert_two_calls(&docker, home.path(), ids, &format!("{sh} {name}"));
            }
        }
    }

    #[test]
    fn hostile_source_values_run_nothing_and_become_a_question_mark() {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        // 첫째: 값마다 사나운 글이 든 컨테이너 하나입니다. 폴더 값은 폴더를 읽는 쪽이 따로 봅니다.
        let wild = "$(touch PWNED-v1) `touch PWNED-v2` * ; touch PWNED-v3 ' \" \\ \n\t";
        assert_eq!(wild.len(), 62);
        let one = FakeContainer {
            name: wild.to_string(),
            image: wild.to_string(),
            state: "$(touch PWNED-4)".to_string(),
            health: "`touch PWNED-5`".to_string(),
            project: wild.to_string(),
            service: wild.to_string(),
            revision: wild.to_string(),
            source: wild.to_string(),
            ..demo_container(0)
        };
        let line = one.line();
        // 어느 값도 윗값을 넘지 않아 16진 그대로 찍힙니다.
        assert!(!line.contains("=-"), "{line}");
        let want = [ctr_of(&line, "?"), "dend st=ok c=1 r=0".to_string()];
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let docker = docker_with(&home.path().join("bin"), std::slice::from_ref(&one));
            let out = run_script(sh, home.path(), &text, &[]);
            assert_eq!(step_records(&out), want, "{sh}");
            for gone in ["PWNED", "touch"] {
                assert!(!out.contains(gone), "{sh} {gone}");
            }
            assert_two_calls(&docker, home.path(), &[one.id.as_str()], sh);
            assert_eq!(marker_files(home.path()), Vec::<String>::new(), "{sh}");
        }
        // 둘째: 소스 라벨만 사나운 컨테이너 열하나입니다.
        let sources = [
            "$(touch PWNED-s1)",
            "`touch PWNED-s2`",
            "https://example.com/demo/$(touch PWNED-s3)",
            "https://example.com/*/*",
            "https://example.com/demo/demo-blog; touch PWNED-s4",
            "https://example.com/demo/demo-blog'\"",
            "https://example.com/demo/demo\nblog",
            "https://example.com/demo/demo-blog\n",
            "https://example.com/demo/\0demo-blog",
            "*",
            "-",
        ];
        let all: Vec<FakeContainer> = sources
            .iter()
            .enumerate()
            .map(|(at, source)| FakeContainer {
                source: source.to_string(),
                ..demo_container(at)
            })
            .collect();
        let mut want: Vec<String> = all.iter().map(|one| ctr_of(&one.line(), "?")).collect();
        want.push("dend st=ok c=11 r=0".to_string());
        let ids: Vec<&str> = all.iter().map(|one| one.id.as_str()).collect();
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            // 주소의 * 가 파일 이름으로 펼쳐지면 다른 글이 됩니다.
            std::fs::create_dir_all(home.path().join("https:/example.com/demo/demo-blog")).unwrap();
            let docker = docker_with(&home.path().join("bin"), &all);
            let out = run_script(sh, home.path(), &text, &[]);
            assert_eq!(step_records(&out), want, "{sh}");
            for gone in ["PWNED", "touch", "example.com"] {
                assert!(!out.contains(gone), "{sh} {gone}");
            }
            assert_two_calls(&docker, home.path(), &ids, sh);
            assert_eq!(marker_files(home.path()), Vec::<String>::new(), "{sh}");
        }
    }

    #[test]
    fn the_step_fails_when_an_inspect_line_is_out_of_shape() {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        let fail = || "dend st=fail c=0 r=0".to_string();
        let ok = |n: usize| format!("dend st=ok c={n} r=0");
        let lines: Vec<String> = (0..24).map(|at| demo_container(at).line()).collect();
        // 이름, ps가 찍는 ID의 수, inspect 갈래의 글, 바라는 레코드, 임시 홈에 둘 빈 파일의 이름(사나운 줄의 경우)입니다.
        let mut cases = Vec::new();

        // (가) 어긋난 줄 스물둘을 한 번에 봅니다. 어긋난 줄이 하나라도 ctr로 나오면 떨어집니다.
        let swaps = [
            (" rv= so=", " rv="),
            (" rv= so=", " rv= so= xx="),
            (" rc=0 ", " rc=1e+06 "),
            (" rc=0 ", " rc= "),
            (" rc=0 ", " rc=-1 "),
            (" rc=0 ", " rc=+1 "),
            (" ec=0 ", " ec=1e+06 "),
            (" ec=0 ", " ec= "),
            (" ec=0 ", " ec=- "),
            (" ec=0 ", " ec=--1 "),
            (" ec=0 ", " ec=1-2 "),
            (" ec=0 ", " ec=+1 "),
            (" ec=0 ", " ec=0x1f "),
            (" nm=", " nm=demo-"),
            (" im=", " im=2F"),
            (" hl= ", " hl=-- "),
            (" rv= so=", " rv= so=?"),
            (" rv= so=", " rv= so=\r"),
            (" pj= sv= ", " sv= pj= "),
            ("FQC ", "FQD "),
            ("FQC 0", "FQC "),
            ("a0", "A0"),
        ];
        assert_eq!(swaps.len(), 22);
        let mut answer = format!("{}\n", lines[0]);
        for (at, (find, put)) in swaps.iter().enumerate() {
            let line = &lines[at + 1];
            assert!(line.contains(find), "{find:?} {line}");
            answer.push_str(&format!("{}\n", line.replacen(find, put, 1)));
        }
        answer.push_str(&format!("{}\n", lines[23]));
        cases.push((
            "(가) 어긋난 줄 스물둘",
            24,
            says(&answer, "", 0),
            vec![ctr_of(&lines[0], ""), ctr_of(&lines[23], ""), fail()],
            None,
        ));

        // (나) 걸음이 받는 꼴 넷입니다. 끝에 줄 바꿈이 없습니다.
        let spaced = lines[0]
            .replacen(" im=", "\tim=", 1)
            .replacen(" st=", "  st=", 1);
        let big = FakeContainer {
            restarts: 4294967296,
            exit: -137,
            ..demo_container(1)
        }
        .line();
        let odd = lines[2].replacen(&format!(" nm={}", hex_of("/demo-web-2")), " nm=abc", 1);
        cases.push((
            "(나) 걸음이 받는 꼴 넷",
            4,
            says(&format!("{spaced}\n{big}\n{odd}\n{}", lines[3]), "", 0),
            vec![
                ctr_of(&lines[0], ""),
                ctr_of(&big, ""),
                ctr_of(&odd, ""),
                ctr_of(&lines[3], ""),
                ok(4),
            ],
            None,
        ));

        // (다) 줄의 수와 종료 코드입니다. 표준 오류의 글은 답에 실리지 않습니다.
        let joined = |picked: &[&String]| -> String {
            picked.iter().map(|line| format!("{line}\n")).collect()
        };
        let ctrs = |picked: &[&String]| -> Vec<String> {
            picked.iter().map(|line| ctr_of(line, "")).collect()
        };
        let (l0, l1, l2, l3) = (&lines[0], &lines[1], &lines[2], &lines[3]);
        let bent = l1.replacen(" rc=0 ", " rc=x ", 1);
        let counted = [
            (
                "(다) 두 줄만 찍고 실패",
                joined(&[l0, l1]),
                "demo: no such container\n",
                1,
                ctrs(&[l0, l1]),
            ),
            (
                "(다) 두 줄만 찍고 성공",
                joined(&[l0, l1]),
                "",
                0,
                ctrs(&[l0, l1]),
            ),
            (
                "(다) 네 줄",
                joined(&[l0, l1, l2, l3]),
                "",
                0,
                ctrs(&[l0, l1, l2, l3]),
            ),
            (
                "(다) 한 줄도 없이 실패",
                String::new(),
                "demo: template failed\n",
                1,
                Vec::new(),
            ),
            ("(다) 한 줄도 없이 성공", String::new(), "", 0, Vec::new()),
            (
                "(다) 다 찍고 실패",
                joined(&[l0, l1, l2]),
                "",
                1,
                ctrs(&[l0, l1, l2]),
            ),
            (
                "(다) 어긋난 줄 하나와 남는 줄 하나",
                joined(&[l0, &bent, l2, l3]),
                "",
                0,
                ctrs(&[l0, l2, l3]),
            ),
        ];
        for (name, out, err, code, mut want) in counted {
            want.push(fail());
            cases.push((name, 3, says(&out, err, code), want, None));
        }

        // (라) 16진으로 싸이지 않은 줄입니다. 셋째 줄의 0* 가 파일 이름으로 펼쳐지면 바른 ID가 되어 ctr이 하나 더 나옵니다.
        let c1 = demo_container(1).id;
        let raw = format!(
            "{l0}\nFQC {c1} nm=$(touch PWNED-l1) im=`touch PWNED-l2` st= hl= rc=0 ec=0 pj= sv= wd= rv= so=\nFQC 0* nm= im= st= hl= rc=0 ec=0 pj= sv= wd= rv= so=\n"
        );
        cases.push((
            "(라) 16진으로 싸이지 않은 줄",
            3,
            says(&raw, "", 0),
            vec![ctr_of(l0, ""), fail()],
            Some(demo_container(0).id),
        ));

        // (마) 줄의 길이입니다. 줄의 길이를 보지 않는 걸음이면 뒤의 둘도 ctr과 ok 1을 냅니다.
        let c0 = demo_container(0).id;
        let longest = long_line(&c0, "1");
        assert_eq!(longest.len(), 4186);
        assert_eq!(long_line(&c0, "11").len(), 4187);
        cases.push((
            "(마) 가장 긴 줄",
            1,
            says(&format!("{longest}\n"), "", 0),
            vec![ctr_of(&longest, ""), ok(1)],
            None,
        ));
        cases.push((
            "(마) 한 바이트 긴 줄",
            1,
            says(&format!("{}\n", long_line(&c0, "11")), "", 0),
            vec![fail()],
            None,
        ));
        cases.push((
            "(마) so 낱말이 8,192자 더 긴 줄",
            1,
            says(&format!("{l0}{}\n", "f".repeat(8192)), "", 0),
            vec![fail()],
            None,
        ));

        for sh in shells() {
            for (name, count, inspect, want, plant) in &cases {
                let ps = demo_ids(*count);
                let ids: Vec<&str> = ps.lines().collect();
                let home = home_with(ONLY_BIN);
                if let Some(file) = plant {
                    std::fs::write(home.path().join(file), "").unwrap();
                }
                let docker = fake_docker(&home.path().join("bin"), &says(&ps, "", 0), inspect);
                let out = run_script(sh, home.path(), &text, &[]);
                assert_eq!(step_records(&out), *want, "{sh} {name}");
                assert_two_calls(&docker, home.path(), &ids, &format!("{sh} {name}"));
                if plant.is_some() {
                    assert_eq!(
                        marker_files(home.path()),
                        Vec::<String>::new(),
                        "{sh} {name}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_source_label_is_reduced_to_its_key() {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        // 주소, 열쇠, parse_remote의 시험이 쓰는 주소인지입니다. 앞의 아홉은 설계의 표입니다.
        let cases = [
            (
                "git@example.com:Demo/Demo-Blog.git",
                Some("example.com Demo/Demo-Blog"),
                true,
            ),
            (
                "https://demo-user:demo-secret@example.com/demo/demo-blog.git",
                Some("example.com demo/demo-blog"),
                false,
            ),
            (
                "ssh://git@example.com:2222/demo/demo-blog.git",
                Some("example.com demo/demo-blog"),
                true,
            ),
            (
                "demo-alias:demo/demo-blog.git",
                Some("demo-alias demo/demo-blog"),
                true,
            ),
            (
                "https://example.com/demo-team/demo-sub/demo-blog.git",
                Some("example.com demo-team/demo-sub/demo-blog"),
                false,
            ),
            (
                "https://example.com/demo/demo-blog?token=demo-secret",
                None,
                false,
            ),
            ("https://example.com/demo", None, false),
            ("/srv/demo/local.git", None, false),
            ("file:///srv/demo/x/y", None, false),
            (
                "https://example.com/demo/demo-blog",
                Some("example.com demo/demo-blog"),
                true,
            ),
            (
                "https://example.com/demo/demo-blog.git/",
                Some("example.com demo/demo-blog"),
                true,
            ),
            (
                "https://user:secret@example.com/demo/demo-blog.git",
                Some("example.com demo/demo-blog"),
                true,
            ),
        ];
        // parse_remote가 같은 주소에서 읽은 저장소는 열쇠의 경로를 소문자로 바꾼 글과 같습니다.
        for (url, key, shared) in &cases {
            if *shared {
                let read = crate::repo_ref::parse_remote(url).unwrap();
                let path = key.unwrap().split_once(' ').unwrap().1.to_lowercase();
                assert_eq!(format!("{}/{}", read.owner, read.name), path, "{url}");
            }
        }
        let all: Vec<FakeContainer> = cases
            .iter()
            .enumerate()
            .map(|(at, (url, _, _))| FakeContainer {
                source: url.to_string(),
                ..demo_container(at)
            })
            .collect();
        let mut want: Vec<String> = all
            .iter()
            .zip(&cases)
            .map(|(one, (_, key, _))| {
                let so = key.map_or_else(|| "?".to_string(), hex_of);
                ctr_of(&one.line(), &so)
            })
            .collect();
        want.push("dend st=ok c=12 r=0".to_string());
        let ids: Vec<&str> = all.iter().map(|one| one.id.as_str()).collect();
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let docker = docker_with(&home.path().join("bin"), &all);
            let out = run_script(sh, home.path(), &text, &[]);
            assert_eq!(step_records(&out), want, "{sh}");
            // 주소와 인증 정보는 답에 없습니다.
            for gone in ["demo-secret", "demo-user", "https://"] {
                assert!(!out.contains(gone), "{sh} {gone}");
            }
            for gone in ["demo-secret", "demo-user", "https://", "user:secret"] {
                assert!(!out.contains(&hex_of(gone)), "{sh} {gone}");
            }
            assert_two_calls(&docker, home.path(), &ids, sh);
        }
    }

    #[test]
    fn the_step_ends_with_toomany_or_fail_when_inspect_answers_too_much() {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        // 서로 다른 폴더 예순다섯입니다. 폴더 낱말은 그대로 실리고, 폴더를 읽기 전에 toomany로 끝납니다.
        let all: Vec<FakeContainer> = (0..65)
            .map(|at| FakeContainer {
                folder: format!("/srv/demo/demo-{at}"),
                ..demo_container(at)
            })
            .collect();
        let mut want: Vec<String> = all.iter().map(|one| ctr_of(&one.line(), "")).collect();
        want.push("dend st=toomany c=0 r=0".to_string());
        let ids: Vec<&str> = all.iter().map(|one| one.id.as_str()).collect();
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let bin = home.path().join("bin");
            let mark = trip(&bin, &["git"]);
            let docker = docker_with(&bin, &all);
            let got = step_records(&run_script(sh, home.path(), &text, &[]));
            assert!(
                got == want,
                "{sh} 폴더 65: 레코드 {}개, 끝 {:?}",
                got.len(),
                got.last()
            );
            assert!(!mark.exists(), "{sh}");
            assert_two_calls(&docker, home.path(), &ids, sh);
        }
        // 가장 긴 줄 200개와, 그 뒤에 빈 줄을 이어 1MiB를 넉넉히 넘긴 답입니다.
        let ps = demo_ids(200);
        let ids: Vec<&str> = ps.lines().collect();
        let lines: String = ids
            .iter()
            .map(|id| format!("{}\n", long_line(id, "1")))
            .collect();
        let over = format!("{lines}{}", "\n".repeat(273_200));
        assert_eq!(lines.len(), 837_400);
        assert_eq!(over.len(), 1_110_600);
        let ctrs: Vec<String> = ids
            .iter()
            .map(|id| ctr_of(&long_line(id, "1"), ""))
            .collect();
        let ended = |end: &str| {
            let mut want = ctrs.clone();
            want.push(end.to_string());
            want
        };
        let cases = [
            ("가장 긴 줄 200개", lines, ended("dend st=ok c=200 r=0")),
            ("같은 200줄 뒤에 빈 줄", over, ended("dend st=fail c=0 r=0")),
        ];
        for sh in shells() {
            for (name, answer, want) in &cases {
                let home = home_with(ONLY_BIN);
                // 답이 커서 가짜의 글에 넣지 않고 파일에서 찍습니다.
                let file = home.path().join("demo-inspect.out");
                std::fs::write(&file, answer).unwrap();
                let docker = fake_docker(
                    &home.path().join("bin"),
                    &says(&ps, "", 0),
                    &format!("exec /bin/cat '{}'", file.display()),
                );
                let got = step_records(&run_script(sh, home.path(), &text, &[]));
                assert!(
                    got == *want,
                    "{sh} {name}: 레코드 {}개, 끝 {:?}",
                    got.len(),
                    got.last()
                );
                assert_two_calls(&docker, home.path(), &ids, &format!("{sh} {name}"));
            }
        }
    }

    #[test]
    fn the_step_keeps_its_time_budget_around_inspect() {
        let c0 = demo_container(0);
        let l0 = c0.line();
        let sleeps = "exec /bin/sleep 7".to_string();
        let one_then_sleeps = format!("printf '%s\\n' '{l0}'\nexec /bin/sleep 7");
        let answers = answers_for(std::slice::from_ref(&c0));
        let timeout = "dend st=timeout c=0 r=0".to_string();
        // 이름, inspect 갈래의 글, 예산, 제한, 시계의 답(None이면 진짜 시계), 바라는 레코드, docker가 불린 수, 시계를 읽은 수입니다.
        // 진짜 시계로 도는 경우에는 읽은 수를 보지 않아 0을 적어 둡니다.
        let cases = [
            (
                "inspect가 제한을 넘김",
                &sleeps,
                5,
                1,
                None,
                vec![timeout.clone()],
                2,
                0,
            ),
            (
                "한 줄을 찍고 멈춤",
                &one_then_sleeps,
                5,
                1,
                None,
                vec![ctr_of(&l0, ""), timeout.clone()],
                2,
                0,
            ),
            (
                "inspect 앞에서 예산이 다 됨",
                &answers,
                40,
                10,
                Some(vec!["1000", "1000", "1040"]),
                vec![timeout.clone()],
                1,
                3,
            ),
            (
                "열 초가 남음",
                &answers,
                40,
                10,
                Some(vec!["1000", "1000", "1030"]),
                vec![ctr_of(&l0, ""), "dend st=ok c=1 r=0".to_string()],
                2,
                3,
            ),
        ];
        for sh in shells() {
            for (name, inspect, deploy, deploy_command, answers, want, times, reads) in &cases {
                let limits = Limits {
                    deploy: *deploy,
                    deploy_command: *deploy_command,
                    ..Limits::default()
                };
                let built = build_script(NONCE, &asking(&[]), &limits).text;
                let home = home_with(ONLY_BIN);
                let side = TempDir::new().unwrap();
                let clock = answers
                    .as_ref()
                    .map(|answers| fake_clock(side.path(), answers));
                let text = match &clock {
                    Some(clock) => with_clock(&built, clock),
                    None => built,
                };
                let docker = fake_docker(
                    &home.path().join("bin"),
                    &says(&demo_ids(1), "", 0),
                    inspect,
                );
                let out = run_script(sh, home.path(), &text, &[]);
                assert_eq!(step_records(&out), *want, "{sh} {name}");
                if *times == 2 {
                    assert_two_calls(
                        &docker,
                        home.path(),
                        &[c0.id.as_str()],
                        &format!("{sh} {name}"),
                    );
                } else {
                    assert_eq!(
                        calls(&docker),
                        [format!(
                            "3:[ps][-aq][--no-trunc] stdin=eof path={}/bin",
                            home.path().display()
                        )],
                        "{sh} {name}"
                    );
                }
                if let Some(clock) = &clock {
                    assert_eq!(clock_reads(clock), *reads, "{sh} {name}");
                }
            }
        }
    }

    #[test]
    fn git_receives_the_fixed_arguments_and_the_given_environment() {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        // 컨테이너 다섯입니다. 둘이 같은 폴더, 하나는 다른 폴더, 하나는 폴더 라벨이 없고, 하나는 폴더 라벨이 윗값을 넘습니다.
        let mut lines = folder_lines(&[DEMO_BLOG, DEMO_SHOP, DEMO_BLOG, ""]);
        let long = FakeContainer {
            folder: format!("/srv/demo/{}", "w".repeat(503)),
            ..demo_container(4)
        };
        lines.push(long.line());
        assert!(lines[3].contains(" wd= ") && lines[4].contains(" wd=- "));
        // repo는 서로 다른 폴더마다 하나이고 처음 본 차례입니다. 라벨이 없거나 윗값을 넘는 컨테이너는 r에 세지 않습니다.
        let want = folder_records(
            &lines,
            &[repo_of(DEMO_BLOG, "norepo"), repo_of(DEMO_SHOP, "norepo")],
        );
        assert_eq!(want[7], "dend st=ok c=5 r=2");
        // repo의 wd는 ctr의 wd와 글자까지 같은 낱말입니다. 나머지 키와 차례는 설계의 것입니다.
        let word = format!(" wd={} ", hex_of(DEMO_BLOG));
        assert!(want[0].contains(&word));
        assert_eq!(
            want[5],
            format!("repo{word}st=norepo sub=0 hd= br= rk= cr=0")
        );
        // 참조를 다른 저장소에서 읽게 하는 변수가 남아 있는 셸에서도 한 번 돌립니다.
        let kept = [("GIT_REFERENCE_BACKEND", "files:///srv/demo/demo-other")];
        for sh in shells() {
            for env in [&kept[..0], &kept[..]] {
                let home = home_with(ONLY_BIN);
                let repos = [not_a_repo(DEMO_BLOG), not_a_repo(DEMO_SHOP)];
                let git = git_with(&home.path().join("bin"), &repos);
                let out = run_step(sh, home.path(), &text, env, &lines);
                assert_eq!(step_records(&out), want, "{sh} {env:?}");
                // 첫 명령이 실패한 폴더에서는 같은 명령을 꼭 한 번 더 부릅니다. 다른 명령은 없습니다.
                let called: Vec<String> = [DEMO_BLOG, DEMO_BLOG, DEMO_SHOP, DEMO_SHOP]
                    .iter()
                    .map(|folder| git_call(home.path(), folder, &ASK_PREFIX))
                    .collect();
                assert_eq!(calls(&git), called, "{sh} {env:?}");
                // 부름마다 GIT_으로 시작하는 환경과 LC_ALL은 주는 다섯뿐이고 그 값입니다.
                assert_eq!(envs(&git), [GIVEN_ENV; 4], "{sh} {env:?}");
            }
        }
    }

    #[test]
    fn a_hostile_environment_never_reaches_git() {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        let lines = folder_lines(&[DEMO_BLOG]);
        // 걸음이 지우는 이름 쉰여섯입니다.
        let unset: Vec<&str> = ENV_LINES[2..]
            .iter()
            .flat_map(|line| line.split_whitespace().skip(1))
            .collect();
        assert_eq!(unset.len(), 56);
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            // 지우는 이름의 값은 이 빈 폴더 아래의 없는 파일입니다. 누가 그 값을 쓰면 거기에 파일이 생깁니다.
            let side = home.path().join("demo-side");
            std::fs::create_dir(&side).unwrap();
            let mut env: Vec<(String, String)> = unset
                .iter()
                .map(|name| {
                    let value = match *name {
                        "GIT_CONFIG_COUNT" => "1".to_string(),
                        "GIT_CONFIG_KEY_0" => "core.fsmonitor".to_string(),
                        "GIT_CONFIG_VALUE_0" => "touch PWNED-env".to_string(),
                        _ => format!("{}/{}", side.display(), name.to_lowercase()),
                    };
                    (name.to_string(), value)
                })
                .collect();
            // 걸음이 주는 다섯에 다른 값, 그리고 걸음이 지우지 않는 이름 하나입니다.
            for (name, value) in [
                ("GIT_OPTIONAL_LOCKS", "1"),
                ("GIT_TERMINAL_PROMPT", "1"),
                ("GIT_ALLOW_PROTOCOL", "ext:file"),
                ("GIT_NO_LAZY_FETCH", "0"),
                ("LC_ALL", "POSIX"),
                ("GIT_PREFIX", "demo/"),
            ] {
                env.push((name.to_string(), value.to_string()));
            }
            assert_eq!(env.len(), 62);
            let pairs: Vec<(&str, &str)> = env
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect();
            let git = git_with(&home.path().join("bin"), &[not_a_repo(DEMO_BLOG)]);
            let out = run_step(sh, home.path(), &text, &pairs, &lines);
            assert_eq!(
                step_records(&out),
                folder_records(&lines, &[repo_of(DEMO_BLOG, "norepo")]),
                "{sh}"
            );
            let call = git_call(home.path(), DEMO_BLOG, &ASK_PREFIX);
            assert_eq!(calls(&git), [call.clone(), call], "{sh}");
            // 지우는 이름은 하나도 없고, 주는 다섯은 걸음이 정한 값이며, 목록에 없는 GIT_PREFIX만 그대로 갑니다.
            let reached = GIVEN_ENV.replacen(
                "GIT_TERMINAL_PROMPT",
                "GIT_PREFIX=demo/\nGIT_TERMINAL_PROMPT",
                1,
            );
            assert_eq!(envs(&git), [reached.clone(), reached], "{sh}");
            // 그 값들을 경로로 써서 파일을 만든 것이 없습니다.
            assert_eq!(std::fs::read_dir(&side).unwrap().count(), 0, "{sh}");
        }
    }

    #[test]
    fn hostile_folder_values_reach_git_as_one_argument_or_not_at_all() {
        // 둘째 묶음이 git을 서른 번 띄웁니다. 폴더를 열 개 넘게 읽으므로 걸음의 예산을 넉넉히 줍니다.
        let text = build_script(
            NONCE,
            &asking(&[]),
            &Limits {
                deploy: 600,
                ..Limits::default()
            },
        )
        .text;
        // (가) git에 가지 않는 값 열 개입니다. 그 뒤에 놓인 열한째의 보통 폴더만 git에 가고, 열두째로 손으로 넣은 줄(16진의 자리 수가 홀수)도 가지 않습니다.
        let refused = [
            "demo/rel",
            "./demo",
            "~/demo",
            "$HOME",
            "-C",
            "--git-dir=/srv/demo/demo-blog/.git",
            " ",
            "/srv/demo/\0demo-blog",
            "\0/srv/demo/demo-blog",
            "/srv/demo/demo-blog\0",
        ];
        let mut folders = refused.to_vec();
        folders.push(DEMO_BLOG);
        let mut lines = folder_lines(&folders);
        // 16진의 자리 수가 홀수인 폴더 낱말을 손으로 넣은 줄입니다.
        let odd = format!("{}2", hex_of("/srv/demo"));
        lines.push(
            demo_container(11)
                .line()
                .replacen(" wd= ", &format!(" wd={odd} "), 1),
        );
        let mut repos: Vec<String> = refused
            .iter()
            .map(|folder| repo_of(folder, "fail"))
            .collect();
        repos.push(repo_of(DEMO_BLOG, "norepo"));
        repos.push(format!("repo wd={odd} st=fail sub=0 hd= br= rk= cr=0"));
        let want = folder_records(&lines, &repos);
        assert_eq!(want.last().unwrap(), "dend st=ok c=12 r=12");
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let git = git_with(&home.path().join("bin"), &[not_a_repo(DEMO_BLOG)]);
            let out = run_step(sh, home.path(), &text, &[], &lines);
            assert_eq!(step_records(&out), want, "{sh}");
            let call = git_call(home.path(), DEMO_BLOG, &ASK_PREFIX);
            assert_eq!(calls(&git), [call.clone(), call], "{sh}");
        }
        // (나) 사나운 값 열다섯입니다. 값마다 git에 -C 다음의 인자 하나로 값 그대로 갑니다.
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            for name in ["demo-1", "demo-2"] {
                std::fs::create_dir_all(home.path().join("demo-star").join(name)).unwrap();
            }
            let star = format!("{}/demo-star/demo-*", home.path().display());
            let hostile = [
                "/srv/demo/my blog *",
                "/srv/demo/a  b",
                "/srv/demo/$(touch PWNED-f1)",
                "/srv/demo/`touch PWNED-f2`",
                "/srv/demo/a;touch PWNED-f3",
                "/srv/demo/it's \"quoted\" \\ back",
                "/srv/demo/x -c core.pager=demo --upload-pack=demo",
                "/srv/demo/two\nlines",
                "/srv/demo/demo-blog\n",
                "/srv/demo/demo-blog\n\n",
                "/",
                "//srv//demo//",
                "/srv/demo/데모",
                "/srv/demo/~demo/$HOME/${PATH}",
                star.as_str(),
            ];
            let lines = folder_lines(&hostile);
            let repos: Vec<String> = hostile
                .iter()
                .map(|folder| repo_of(folder, "norepo"))
                .collect();
            let want = folder_records(&lines, &repos);
            assert_eq!(want.last().unwrap(), "dend st=ok c=15 r=15");
            let fakes: Vec<FakeRepo> = hostile.iter().map(|folder| not_a_repo(folder)).collect();
            let git = git_with(&home.path().join("bin"), &fakes);
            let out = run_step(sh, home.path(), &text, &[], &lines);
            assert_eq!(step_records(&out), want, "{sh}");
            let logged: String = hostile
                .iter()
                .map(|folder| format!("{}\n", git_call(home.path(), folder, &ASK_PREFIX)).repeat(2))
                .collect();
            assert_eq!(
                std::fs::read_to_string(format!("{}.calls", git.display())).unwrap(),
                logged,
                "{sh}"
            );
            assert!(!out.contains("PWNED") && !out.contains("touch"), "{sh}");
        }
    }

    #[test]
    fn folders_end_with_timeout_or_skip_when_time_runs_out() {
        let lines = folder_lines(&[DEMO_BLOG, DEMO_SHOP]);
        let not_a_repo_says = git_says("", NOT_A_REPO, 128);
        let sleeps = "exec /bin/sleep 7".to_string();
        // 이름, 첫 폴더의 첫 명령, 예산, 제한, 시계의 답(None이면 진짜 시계), 바라는 끝 낱말 둘, git이 불린 폴더들, 시계를 읽은 수입니다.
        // 진짜 시계로 도는 경우에는 읽은 수를 보지 않아 0을 적어 둡니다.
        let cases = [
            (
                "첫 명령이 제한을 넘김",
                &sleeps,
                10,
                1,
                None,
                ["timeout", "norepo"],
                vec![DEMO_BLOG, DEMO_SHOP, DEMO_SHOP],
                0,
            ),
            (
                "첫 폴더 앞에서 예산이 다 됨",
                &not_a_repo_says,
                40,
                10,
                Some(vec!["1000", "1000", "1000", "1040"]),
                ["skip", "skip"],
                vec![],
                5,
            ),
            (
                "한 번 더 부르기 앞에서 예산이 다 됨",
                &not_a_repo_says,
                40,
                10,
                Some(vec!["1000", "1000", "1000", "1000", "1040"]),
                ["skip", "skip"],
                vec![DEMO_BLOG],
                6,
            ),
            (
                "첫 폴더를 읽은 뒤 예산이 다 됨",
                &not_a_repo_says,
                40,
                10,
                Some(vec!["1000", "1000", "1000", "1000", "1000", "1040"]),
                ["norepo", "skip"],
                vec![DEMO_BLOG, DEMO_BLOG],
                6,
            ),
            (
                "시계가 처음에만 답함",
                &not_a_repo_says,
                40,
                10,
                Some(vec!["1000", ""]),
                ["norepo", "norepo"],
                vec![DEMO_BLOG, DEMO_BLOG, DEMO_SHOP, DEMO_SHOP],
                7,
            ),
        ];
        for sh in shells() {
            for (name, prefix, deploy, deploy_command, answers, ends, called, reads) in &cases {
                let limits = Limits {
                    deploy: *deploy,
                    deploy_command: *deploy_command,
                    ..Limits::default()
                };
                let built = build_script(NONCE, &asking(&[]), &limits).text;
                let home = home_with(ONLY_BIN);
                let side = TempDir::new().unwrap();
                let clock = answers
                    .as_ref()
                    .map(|answers| fake_clock(side.path(), answers));
                let text = match &clock {
                    Some(clock) => with_clock(&built, clock),
                    None => built,
                };
                let git = git_with(
                    &home.path().join("bin"),
                    &[
                        FakeRepo {
                            prefix: (*prefix).clone(),
                            ..not_a_repo(DEMO_BLOG)
                        },
                        not_a_repo(DEMO_SHOP),
                    ],
                );
                let out = run_step(sh, home.path(), &text, &[], &lines);
                let want = folder_records(
                    &lines,
                    &[repo_of(DEMO_BLOG, ends[0]), repo_of(DEMO_SHOP, ends[1])],
                );
                assert_eq!(step_records(&out), want, "{sh} {name}");
                let want_calls: Vec<String> = called
                    .iter()
                    .map(|folder| git_call(home.path(), folder, &ASK_PREFIX))
                    .collect();
                assert_eq!(calls(&git), want_calls, "{sh} {name}");
                if let Some(clock) = &clock {
                    assert_eq!(clock_reads(clock), *reads, "{sh} {name}");
                }
            }
        }
    }

    #[test]
    fn the_first_git_answer_decides_how_a_folder_ends() {
        // 사나운 폴더 값의 시험과 같은 까닭으로 예산을 넉넉히 줍니다.
        let text = build_script(
            NONCE,
            &asking(&[]),
            &Limits {
                deploy: 600,
                ..Limits::default()
            },
        )
        .text;
        // 이름, git이 표준 오류에 찍는 글, 코드, 끝입니다. 글 속의 경로는 git이 찍는 꼴을 흉내 낸 것입니다.
        let cases: Vec<(&str, String, i32, &str)> = vec![
            ("저장소 아님", NOT_A_REPO.to_string(), 128, "norepo"),
            (
                "파일 시스템 경계에서 멈춤",
                "fatal: not a git repository (or any parent up to mount point /mnt)\nStopping at filesystem boundary (GIT_DISCOVERY_ACROSS_FILESYSTEM not set).\n".to_string(),
                128,
                "norepo",
            ),
            (
                "맨 저장소 꼴의 폴더",
                "fatal: cannot use bare repository '/srv/demo/demo-blog' (safe.bareRepository is 'explicit')\n".to_string(),
                128,
                "norepo",
            ),
            (
                "머리 뒤에 긴 글",
                format!("{NOT_A_REPO}{}", "demo filler line\n".repeat(300)),
                128,
                "norepo",
            ),
            (
                "없는 폴더",
                "fatal: cannot change to '/srv/demo/demo-blog': No such file or directory\n".to_string(),
                128,
                "nodir",
            ),
            (
                "폴더의 자리가 파일",
                "fatal: cannot change to '/srv/demo/demo-blog': Not a directory\n".to_string(),
                128,
                "nodir",
            ),
            (
                "경로에 다른 꼬리의 글이 든 없는 폴더",
                "fatal: cannot change to '/srv/demo/a': Permission denied': No such file or directory\n".to_string(),
                128,
                "nodir",
            ),
            (
                "소유자가 다른 폴더",
                "fatal: detected dubious ownership in repository at '/srv/demo/demo-blog'\nTo add an exception for this directory, call:\n\n\tgit config --global --add safe.directory /srv/demo/demo-blog\n".to_string(),
                128,
                "unsafe",
            ),
            (
                "머리 뒤에 바로 :",
                "fatal: not a git repository: /srv/demo/demo-blog/.git/worktrees/demo\n".to_string(),
                128,
                "fail",
            ),
            (
                "깨진 .git 파일",
                "fatal: invalid gitfile format: /srv/demo/demo-blog/.git\n".to_string(),
                128,
                "fail",
            ),
            (
                "설정을 읽을 권한이 없음",
                "warning: unable to access '.git/config': Permission denied\nfatal: unable to access '.git/config': Permission denied\n".to_string(),
                128,
                "fail",
            ),
            (
                "깨진 설정",
                "fatal: bad config line 1 in file .git/config\n".to_string(),
                128,
                "fail",
            ),
            (
                "들어갈 수 없는 폴더",
                "fatal: cannot change to '/srv/demo/demo-blog': Permission denied\n".to_string(),
                128,
                "fail",
            ),
            (
                "머리 앞에 다른 줄",
                format!("warning: demo warning line\n{NOT_A_REPO}"),
                128,
                "fail",
            ),
            (
                "머리가 줄의 처음이 아님",
                format!("error: demo says {NOT_A_REPO}"),
                128,
                "fail",
            ),
            (
                "꼬리 뒤에 다른 줄",
                "fatal: cannot change to '/srv/demo/demo-blog': No such file or directory\nhint: demo extra line\n".to_string(),
                128,
                "fail",
            ),
            (
                "경로가 꼬리를 흉내 냄",
                "fatal: cannot change to '/srv/demo/a': No such file or directory': Permission denied\n".to_string(),
                128,
                "fail",
            ),
            ("글 없음 128", String::new(), 128, "fail"),
            ("글 없음 1", String::new(), 1, "fail"),
            ("글 없음 126", String::new(), 126, "fail"),
            (
                "쓰는 법을 찍음",
                "usage: git rev-parse [<options>]\n".to_string(),
                129,
                "fail",
            ),
            (
                "꼬리가 2KiB 밖",
                format!(
                    "fatal: cannot change to '/srv/demo/{}': No such file or directory\n",
                    "x".repeat(3000)
                ),
                128,
                "fail",
            ),
        ];
        assert_eq!(cases.len(), 22);
        let folders: Vec<String> = (0..cases.len())
            .map(|at| format!("/srv/demo/demo-{at:02}"))
            .collect();
        let folder_refs: Vec<&str> = folders.iter().map(String::as_str).collect();
        let lines = folder_lines(&folder_refs);
        let repos: Vec<String> = cases
            .iter()
            .zip(&folders)
            .map(|((_, _, _, end), folder)| repo_of(folder, end))
            .collect();
        let want = folder_records(&lines, &repos);
        assert_eq!(want.last().unwrap(), "dend st=ok c=22 r=22");
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let fakes: Vec<FakeRepo> = cases
                .iter()
                .zip(&folders)
                .map(|((_, err, code, _), folder)| FakeRepo {
                    prefix: git_says("", err, *code),
                    ..not_a_repo(folder)
                })
                .collect();
            let git = git_with(&home.path().join("bin"), &fakes);
            let out = run_step(sh, home.path(), &text, &[], &lines);
            let got = step_records(&out);
            // ① 어느 글에서 떨어졌는지 보이게 줄마다 견준 뒤 전체를 견줍니다.
            for (at, ((name, _, _, end), folder)) in cases.iter().zip(&folders).enumerate() {
                assert_eq!(got[22 + at], repo_of(folder, end), "{sh} {name}");
            }
            assert_eq!(got, want, "{sh}");
            // ② 실패한 첫 명령은 글이 무엇이든 꼭 한 번 더 불리고, 다른 명령은 불리지 않습니다.
            let called: Vec<String> = folders
                .iter()
                .flat_map(|folder| {
                    let call = git_call(home.path(), folder, &ASK_PREFIX);
                    [call.clone(), call]
                })
                .collect();
            assert_eq!(called.len(), 44);
            assert_eq!(calls(&git), called, "{sh}");
            // ③ git이 찍은 글은 그대로든 16진으로든 답에 실리지 않습니다.
            assert!(
                !out.contains("fatal") && !out.contains(&hex_of("fatal")),
                "{sh}"
            );
        }
        // git을 쓸 수 없는 서버 셋입니다. 글은 기본 한도의 글입니다.
        let plain = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        for sh in shells() {
            // PATH에 git이 없습니다.
            let home = home_with(ONLY_BIN);
            let lines = folder_lines(&[DEMO_BLOG, DEMO_SHOP]);
            let out = run_step(sh, home.path(), &plain, &[], &lines);
            assert_eq!(
                step_records(&out),
                folder_records(
                    &lines,
                    &[repo_of(DEMO_BLOG, "nogit"), repo_of(DEMO_SHOP, "nogit")]
                ),
                "{sh}"
            );
            // git 파일에 실행 권한이 없습니다.
            let home = home_with(ONLY_BIN);
            let git = git_with(&home.path().join("bin"), &[not_a_repo(DEMO_BLOG)]);
            std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o644)).unwrap();
            let lines = folder_lines(&[DEMO_BLOG]);
            let out = run_step(sh, home.path(), &plain, &[], &lines);
            assert_eq!(
                step_records(&out),
                folder_records(&lines, &[repo_of(DEMO_BLOG, "nogit")]),
                "{sh}"
            );
            assert!(calls(&git).is_empty(), "{sh}");
            // git이 없고 폴더 값도 어긋납니다. 폴더 값을 git보다 먼저 봅니다.
            let home = home_with(ONLY_BIN);
            let lines = folder_lines(&["demo/rel", DEMO_SHOP]);
            let out = run_step(sh, home.path(), &plain, &[], &lines);
            assert_eq!(
                step_records(&out),
                folder_records(
                    &lines,
                    &[repo_of("demo/rel", "fail"), repo_of(DEMO_SHOP, "nogit")]
                ),
                "{sh}"
            );
        }
    }

    #[test]
    fn the_step_emits_one_repo_record_for_each_folder_it_reads() {
        let text = build_script(
            NONCE,
            &asking(&["demo-ok", "~/bin/demo-ok"]),
            &Limits::default(),
        )
        .text;
        // 컨테이너 셋입니다. 둘이 같은 폴더를 쓰고 하나는 다른 폴더를 씁니다.
        let lines = folder_lines(&[DEMO_BLOG, DEMO_BLOG, DEMO_SHOP]);
        // 첫 레코드는 설계의 키와 차례대로 글자로 적습니다. 원격의 주소는 열쇠로 줄어 실립니다.
        let commit = "a".repeat(40);
        let first = format!(
            "repo wd={} st=ok sub=0 hd={commit} br={} rk={} cr=0",
            hex_of(DEMO_BLOG),
            hex_of("main"),
            hex_of("example.com demo/demo-blog")
        );
        let key = hex_of("example.com demo/demo-blog");
        assert_eq!(
            first,
            ok_repo(DEMO_BLOG, 0, &commit, &hex_of("main"), &key, 0)
        );
        // 둘째 폴더는 저장소의 아래 폴더이고 커밋, 가지, 원격이 모두 없습니다. 없는 값은 빈 낱말입니다.
        let second = format!("repo wd={} st=ok sub=1 hd= br= rk= cr=0", hex_of(DEMO_SHOP));
        let want = folder_records(&lines, &[first, second]);
        assert_eq!(want[5], "dend st=ok c=3 r=2");
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let repos = [
                FakeRepo {
                    remotes: remote_lines(&[
                        "remote.origin.url git@example.com:demo/demo-blog.git",
                    ]),
                    ..demo_repo(DEMO_BLOG)
                },
                FakeRepo {
                    prefix: git_says("deploy/compose/\n", "", 0),
                    head: git_says("", "", 1),
                    branch: git_says("", "", 1),
                    ..demo_repo(DEMO_SHOP)
                },
            ];
            let git = git_with(&home.path().join("bin"), &repos);
            let out = run_step(sh, home.path(), &text, &[], &lines);
            assert_eq!(step_records(&out), want, "{sh}");
            // 레코드의 차례는 프로그램, 컨테이너, 폴더, 걸음의 끝, 답의 끝입니다.
            let kinds: Vec<String> = only_records(&out)
                .iter()
                .map(|record| record.split(' ').next().unwrap_or_default().to_string())
                .collect();
            assert_eq!(
                kinds,
                [
                    "hello", "path", "item", "item", "ctr", "ctr", "ctr", "repo", "repo", "dend",
                    "end"
                ],
                "{sh}"
            );
            // git은 폴더마다 넷을 한 번씩, 그 차례로 불립니다. 환경은 부름마다 주는 다섯뿐입니다.
            let mut called = git_calls(home.path(), DEMO_BLOG, &ASK_ALL);
            called.extend(git_calls(home.path(), DEMO_SHOP, &ASK_ALL));
            assert_eq!(calls(&git), called, "{sh}");
            assert_eq!(envs(&git), [GIVEN_ENV; 8], "{sh}");
        }
    }

    // 걸음이 낸 답을 읽는 쪽에 넣으면 끝이 read이고, 가짜에 넣은 값이 컨테이너와 폴더 기록으로 그대로 읽힙니다.
    // 걸음이 내는 줄과 풀이가 읽는 줄의 꼴(키 이름, 16진, 수)을 두 쪽이 같게 안다는 것을 못 박습니다.
    #[test]
    fn the_reader_reads_the_step_answer_to_its_values() {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        // 두 컨테이너의 health, 다시 시작한 횟수, 종료 코드, 커밋 라벨은 서로 다르고 0도 빈 값도 아닙니다.
        // 읽는 쪽이 그 넷 가운데 하나를 빠뜨리거나 서로 바꿔 읽으면 값이 어긋납니다.
        let web = FakeContainer {
            health: "healthy".to_string(),
            restarts: 3,
            exit: 137,
            project: "demo-blog".to_string(),
            service: "web".to_string(),
            folder: DEMO_BLOG.to_string(),
            revision: "b".repeat(40),
            source: "https://example.com/demo/demo-blog".to_string(),
            ..demo_container(0)
        };
        let db = FakeContainer {
            image: "postgres:16".to_string(),
            health: "unhealthy".to_string(),
            restarts: 12,
            exit: -1,
            project: "demo-blog".to_string(),
            service: "db".to_string(),
            folder: DEMO_BLOG.to_string(),
            revision: "c".repeat(64),
            ..demo_container(1)
        };
        let lines = [web.line(), db.line()];
        let key = || SeenRemote::Key("example.com demo/demo-blog".to_string());
        // 컨테이너마다 다른 넷(health, 다시 시작한 횟수, 종료 코드, 커밋 라벨)은 여기서 비워 두고 want에서 저마다 적습니다.
        let container =
            |name: &str, image: &str, service: &str, source: SeenRemote| ContainerRead {
                name: name.to_string(),
                image: Some(image.to_string()),
                status: ContainerStatus::Running,
                health: ContainerHealth::None,
                restarts: 0,
                exit_code: 0,
                compose_project: Some("demo-blog".to_string()),
                compose_service: Some(service.to_string()),
                working_dir: Some(DEMO_BLOG.to_string()),
                revision: None,
                source,
                partial: false,
            };
        let want = DeployRead {
            state: DeployState::Read,
            containers: vec![
                ContainerRead {
                    health: ContainerHealth::Healthy,
                    restarts: 3,
                    exit_code: 137,
                    revision: Some("b".repeat(40)),
                    ..container("demo-web-0", "ghcr.io/demo/demo-blog:latest", "web", key())
                },
                ContainerRead {
                    health: ContainerHealth::Unhealthy,
                    restarts: 12,
                    exit_code: -1,
                    revision: Some("c".repeat(64)),
                    ..container("demo-web-1", "postgres:16", "db", SeenRemote::None)
                },
            ],
            repos: vec![RepoRead {
                working_dir: DEMO_BLOG.to_string(),
                state: RepoState::Read,
                sub: false,
                head: Some("a".repeat(40)),
                branch: Some("main".to_string()),
                remote: key(),
                had_credentials: false,
            }],
        };
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let repos = [FakeRepo {
                remotes: remote_lines(&["remote.origin.url git@example.com:demo/demo-blog.git"]),
                ..demo_repo(DEMO_BLOG)
            }];
            git_with(&home.path().join("bin"), &repos);
            let out = run_step(sh, home.path(), &text, &[], &lines);
            assert_eq!(stray_lines(&out), Vec::<String>::new(), "{sh}");
            let read = parse_answer(out.as_bytes(), NONCE).deploy;
            assert_eq!(
                (read.ctr_count, read.repo_count, read.dropped),
                (2, 1, 0),
                "{sh}"
            );
            assert_eq!(interpret_deploy(true, &read), Some(want.clone()), "{sh}");
        }
    }

    #[test]
    fn git_is_asked_four_commands_in_order_and_the_first_only_once() {
        let text = build_script(NONCE, &asking(&[]), &Limits::default()).text;
        let api = "/srv/demo/demo-api";
        let lines = folder_lines(&[DEMO_BLOG, DEMO_SHOP, api]);
        let commit = "a".repeat(40);
        let want = folder_records(
            &lines,
            &[
                ok_repo(DEMO_BLOG, 0, &commit, &hex_of("main"), "", 0),
                repo_of(DEMO_SHOP, "norepo"),
                ok_repo(api, 0, &commit, &hex_of("main"), "", 0),
            ],
        );
        assert_eq!(want.last().unwrap(), "dend st=ok c=3 r=3");
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let git = git_with(
                &home.path().join("bin"),
                &[demo_repo(DEMO_BLOG), not_a_repo(DEMO_SHOP), demo_repo(api)],
            );
            let out = run_step(sh, home.path(), &text, &[], &lines);
            assert_eq!(step_records(&out), want, "{sh}");
            // 첫 폴더의 네 줄은 가짜 git이 적는 글자 그대로 적습니다. 원격을 읽는 식은 인자 하나로 갑니다.
            let bin = format!("{}/bin", home.path().display());
            let mut called = vec![
                format!(
                    "8:[-C][/srv/demo/demo-blog][-c][core.fsmonitor=false][-c][safe.bareRepository=explicit][rev-parse][--show-prefix] stdin=eof path={bin}"
                ),
                format!(
                    "10:[-C][/srv/demo/demo-blog][-c][core.fsmonitor=false][-c][safe.bareRepository=explicit][rev-parse][--verify][-q][HEAD] stdin=eof path={bin}"
                ),
                format!(
                    "10:[-C][/srv/demo/demo-blog][-c][core.fsmonitor=false][-c][safe.bareRepository=explicit][symbolic-ref][--short][-q][HEAD] stdin=eof path={bin}"
                ),
                format!(
                    r"10:[-C][/srv/demo/demo-blog][-c][core.fsmonitor=false][-c][safe.bareRepository=explicit][config][--local][--get-regexp][^remote\..*\.url$] stdin=eof path={bin}"
                ),
            ];
            // 첫 명령이 실패한 폴더에서만 첫 명령이 한 번 더 불리고, 0으로 끝난 폴더에서는 꼭 한 번입니다.
            let shop = git_call(home.path(), DEMO_SHOP, &ASK_PREFIX);
            called.push(shop.clone());
            called.push(shop);
            called.extend(git_calls(home.path(), api, &ASK_ALL));
            assert_eq!(called.len(), 10);
            assert_eq!(calls(&git), called, "{sh}");
            assert_eq!(envs(&git), [GIVEN_ENV; 10], "{sh}");
        }
    }

    #[test]
    fn hostile_git_answers_run_nothing_and_keep_the_record_shape() {
        let wild = "demo $(touch PWNED-b1) `touch PWNED-b2` * ' \" ; touch PWNED-b3";
        let commit = "a".repeat(40);
        let main = hex_of("main");
        let folder = |at: usize| format!("/srv/demo/demo-{at:02}");
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            // 다섯째 줄의 *에 맞는 경로입니다. 걸음은 임시 홈에서 돌므로, 파일 이름으로 펼쳐지면 이 경로가 origin의 줄이 됩니다.
            let star = home
                .path()
                .join("remote.origin.url https:/example.com/demo");
            std::fs::create_dir_all(&star).unwrap();
            std::fs::write(star.join("demo-blog"), "").unwrap();
            let cases = vec![
                (
                    "사나운 가지 이름",
                    FakeRepo {
                        branch: git_says(&format!("{wild}\n"), "", 0),
                        ..demo_repo(&folder(0))
                    },
                    ok_repo(&folder(0), 0, &commit, &hex_of(wild), "", 0),
                    4,
                ),
                (
                    "두 줄짜리 가지 이름",
                    FakeRepo {
                        branch: git_says("demo\n$(touch PWNED-b4)\n", "", 0),
                        ..demo_repo(&folder(1))
                    },
                    // 줄 바꿈까지 싸여 한 낱말입니다.
                    ok_repo(
                        &folder(1),
                        0,
                        &commit,
                        &hex_of("demo\n$(touch PWNED-b4)"),
                        "",
                        0,
                    ),
                    4,
                ),
                (
                    "사나운 첫 답",
                    FakeRepo {
                        prefix: git_says("$(touch PWNED-p1)/ * ;/\n", "", 0),
                        ..demo_repo(&folder(2))
                    },
                    ok_repo(&folder(2), 1, &commit, &main, "", 0),
                    4,
                ),
                (
                    "사나운 원격 줄 둘",
                    FakeRepo {
                        remotes: remote_lines(&[
                            "remote.$(touch PWNED-r1) `touch PWNED-r2`.url $(touch PWNED-r3)",
                            "remote.it's \"x\".url `touch PWNED-r4`; touch PWNED-r5 *",
                        ]),
                        ..demo_repo(&folder(3))
                    },
                    ok_repo(&folder(3), 0, &commit, &main, "?", 0),
                    4,
                ),
                (
                    "*에 맞는 파일이 실제로 있는 원격 줄",
                    FakeRepo {
                        remotes: remote_lines(&["remote.*.url https:/*/demo/demo-b*"]),
                        ..demo_repo(&folder(4))
                    },
                    // 파일 이름으로 펼쳐지면 그 줄이 origin의 줄이 되어 열쇠가 나옵니다.
                    ok_repo(&folder(4), 0, &commit, &main, "?", 0),
                    4,
                ),
            ];
            let out = read_folders(sh, home.path(), cases);
            assert!(!out.contains("PWNED") && !out.contains("touch"), "{sh}");
        }
    }

    #[test]
    fn the_remote_is_chosen_reduced_to_a_key_and_checked_for_credentials() {
        // 표 하나를 새 임시 홈에서 한 번에 읽힙니다. 줄마다 (이름, 원격을 읽는 명령의 글, 열쇠 또는 ?나 빈 글, cr)입니다.
        fn read_table(sh: &str, table: &[(&str, String, &str, u8)]) -> String {
            let home = home_with(ONLY_BIN);
            let commit = "a".repeat(40);
            let cases = table
                .iter()
                .enumerate()
                .map(|(at, (name, remotes, rk, cr))| {
                    let folder = format!("/srv/demo/demo-{at:02}");
                    let word = match *rk {
                        "?" | "" => rk.to_string(),
                        key => hex_of(key),
                    };
                    let want = ok_repo(&folder, 0, &commit, &hex_of("main"), &word, *cr);
                    let repo = FakeRepo {
                        remotes: remotes.clone(),
                        ..demo_repo(&folder)
                    };
                    (*name, repo, want, 4)
                })
                .collect();
            read_folders(sh, home.path(), cases)
        }
        let a = "https://example.com/demo/demo-a.git";
        let b = "git@example.com:demo/demo-b.git";
        let c = "ssh://git@example.com:2222/demo/demo-c";
        // 값에 ".url "이 든 주소입니다. 앞부분에 사용자 정보가 있습니다.
        let w = "https://demo-user:demo-secret@demo-other.example/x.url git@example.com:demo/demo-blog.git";
        // 이름 X 꼴의 줄입니다.
        let named = |name: &str, url: &str| format!("remote.{name}.url {url}");
        let listed = |lines: Vec<String>| {
            let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
            remote_lines(&refs)
        };
        let one = |line: &str| listed(vec![line.to_string()]);
        // (가) 원격 고르기입니다.
        let choose = vec![
            (
                "origin이 둘째",
                listed(vec![
                    named("demo", a),
                    named("origin", b),
                    named("other", c),
                ]),
                "example.com demo/demo-b",
                0,
            ),
            (
                "origin이 없음(먼저 나온 원격)",
                listed(vec![named("demo", a), named("other", c)]),
                "example.com demo/demo-a",
                0,
            ),
            (
                "origin의 값이 둘(처음 값)",
                listed(vec![named("origin", b), named("origin", a)]),
                "example.com demo/demo-b",
                0,
            ),
            (
                "origin의 처음 값이 빈 글",
                listed(vec![
                    "remote.origin.url ".to_string(),
                    named("origin", a),
                    named("demo", b),
                ]),
                "?",
                0,
            ),
            (
                "이름이 Origin인 원격은 origin이 아님",
                listed(vec![named("Origin", a), named("origin", b)]),
                "example.com demo/demo-b",
                0,
            ),
            (
                "이름에 빈칸",
                listed(vec![named("my demo remote", a)]),
                "example.com demo/demo-a",
                0,
            ),
            (
                "이름에 .url과 빈칸",
                listed(vec![named("a.url b", a)]),
                "example.com demo/demo-a",
                0,
            ),
            (
                "줄이지 못하는 주소(서버 안의 경로)",
                one("remote.origin.url /srv/demo/local.git"),
                "?",
                0,
            ),
            (
                "줄이지 못하는 주소(빈 조각이 든 경로)",
                one("remote.origin.url https://example.com//demo//demo-a"),
                "?",
                0,
            ),
            (
                "주소가 .url로 끝남",
                one("remote.backup.url https://example.com/demo/demo-x.url"),
                "example.com demo/demo-x.url",
                0,
            ),
            ("아무것도 찍지 않고 코드 0", git_says("", "", 0), "?", 0),
            // 바꾸지 않은 저장소의 답(코드 1) 그대로입니다.
            ("코드 1(원격 없음)", demo_repo(DEMO_BLOG).remotes, "", 0),
        ];
        assert_eq!(choose.len(), 12);
        // (나) 값 없는 줄과 줄의 꼴입니다. 값 없이 적힌 줄과 빈 값 줄은 둘 다 주소가 빈 원격입니다.
        let shapes = vec![
            (
                "원격 줄의 꼴이 하나도 없음",
                listed(vec![
                    "demo junk line".to_string(),
                    "another line".to_string(),
                ]),
                "?",
                0,
            ),
            ("값 없이 적힌 줄 하나", one("remote.novalue.url"), "?", 0),
            ("빈 값 줄 하나", one("remote.empty.url "), "?", 0),
            (
                "origin이 값 없이 적히고 다른 원격에 주소",
                listed(vec!["remote.origin.url".to_string(), named("backup", a)]),
                "?",
                0,
            ),
            (
                "origin의 처음 줄이 값 없는 줄",
                listed(vec!["remote.origin.url".to_string(), named("origin", a)]),
                "?",
                0,
            ),
            (
                "주소가 있는 원격 뒤에 값 없는 origin",
                listed(vec![named("backup", a), "remote.origin.url".to_string()]),
                "?",
                0,
            ),
            (
                "먼저 나온 원격이 값 없는 줄",
                listed(vec!["remote.novalue.url".to_string(), named("other", a)]),
                "?",
                0,
            ),
            (
                "뒤에 값 없는 줄과 빈 값 줄",
                listed(vec![
                    named("demo", a),
                    "remote.novalue.url".to_string(),
                    "remote.empty.url ".to_string(),
                ]),
                "example.com demo/demo-a",
                0,
            ),
            (
                "값 없는 줄 뒤에 origin",
                listed(vec!["remote.novalue.url".to_string(), named("origin", b)]),
                "example.com demo/demo-b",
                0,
            ),
            (
                "이름에 빈칸이 든 값 없는 줄",
                one("remote.my demo.url"),
                "?",
                0,
            ),
            (
                "이름이 빈 원격(원격 하나로 센다)",
                listed(vec![named("", a), named("other", c)]),
                "example.com demo/demo-a",
                0,
            ),
            (
                "값에 .url 이 든 줄(마지막 .url 뒤가 주소)",
                one("remote.demo.url https://example.com/demo/demo-a.url demo-tail"),
                "?",
                0,
            ),
            (
                "원격이 아닌 줄이 섞임(건너뛴다)",
                listed(vec![
                    "demo junk line".to_string(),
                    named("demo", a),
                    "remote.demo.fetch +refs/heads/*:refs/remotes/demo/*".to_string(),
                ]),
                "example.com demo/demo-a",
                0,
            ),
        ];
        assert_eq!(shapes.len(), 13);
        // (다) 인증 정보입니다. 고른 원격이 아니어도 하나라도 있으면 1입니다.
        // 줄마다 (이름, 원격들의 (이름, 주소), 열쇠 또는 ?, cr)입니다. 원격 줄은 아래에서 이름과 주소로 짓습니다.
        let cred_rows = vec![
            (
                "고른 원격의 주소에 사용자 정보",
                vec![(
                    "origin",
                    "https://demo-user:demo-secret@example.com/demo/demo-blog.git",
                )],
                "example.com demo/demo-blog",
                1,
            ),
            (
                "고르지 않은 원격에만 사용자 정보",
                vec![
                    ("origin", b),
                    (
                        "mirror",
                        "http://demo-user:demo-secret@example.com/demo/demo-m.git",
                    ),
                ],
                "example.com demo/demo-b",
                1,
            ),
            (
                "암호 없이 사용자 이름만",
                vec![("origin", "https://demo-user@example.com/demo/demo-blog")],
                "example.com demo/demo-blog",
                1,
            ),
            (
                "빈 사용자 정보",
                vec![("origin", "https://@example.com/demo/demo-blog")],
                "example.com demo/demo-blog",
                0,
            ),
            (
                "ssh 주소의 사용자 정보는 세지 않음",
                vec![
                    ("origin", "ssh://git@example.com/demo/demo-blog"),
                    (
                        "other",
                        "ssh://demo-user:demo-secret@example.com/demo/demo-x",
                    ),
                ],
                "example.com demo/demo-blog",
                0,
            ),
            (
                "scheme이 대문자",
                vec![(
                    "origin",
                    "HTTPS://Demo-User:Demo-Secret@example.com/demo/demo-blog",
                )],
                "example.com demo/demo-blog",
                1,
            ),
            (
                "경로와 쿼리에만 @",
                vec![
                    ("origin", "https://example.com/demo@x/demo-blog"),
                    ("other", "https://example.com/demo/demo-blog?x=a@b"),
                ],
                "?",
                0,
            ),
            (
                "값의 앞부분에 사용자 정보",
                vec![("up", w)],
                "example.com demo/demo-blog",
                1,
            ),
            (
                "그런 줄이 고르지 않은 원격에 있음",
                vec![("origin", b), ("up", w)],
                "example.com demo/demo-b",
                1,
            ),
            (
                "이름에 .url과 빈칸이 들고 주소에 사용자 정보",
                vec![(
                    "a.url b",
                    "https://demo-user:demo-secret@example.com/demo/demo-a.git",
                )],
                "example.com demo/demo-a",
                1,
            ),
            (
                "값의 앞부분이 ssh 주소의 사용자 정보",
                vec![(
                    "up",
                    "ssh://demo-user:demo-secret@demo-other.example/x.url git@example.com:demo/demo-blog.git",
                )],
                "example.com demo/demo-blog",
                0,
            ),
        ];
        assert_eq!(cred_rows.len(), 11);
        // 원격이 하나뿐인 줄에서는 그 주소를 이 맥의 규칙(url_has_credentials)에도 줍니다.
        // 걸음의 fqd_cred와 같은 규칙을 두 번 적은 것이라, 같은 주소에 낸 답이 그 줄의 cr과 같아야 합니다.
        let mut singles = 0;
        for (name, remotes, _, cr) in &cred_rows {
            if let [(_, address)] = remotes.as_slice() {
                assert_eq!(
                    crate::redact::url_has_credentials(address),
                    *cr == 1,
                    "{name}"
                );
                singles += 1;
            }
        }
        assert_eq!(singles, 7);
        let creds: Vec<(&str, String, &str, u8)> = cred_rows
            .iter()
            .map(|(name, remotes, rk, cr)| {
                let lines = remotes
                    .iter()
                    .map(|(remote, address)| named(remote, address))
                    .collect();
                (*name, listed(lines), *rk, *cr)
            })
            .collect();
        for sh in shells() {
            for (table, secrets) in [(&choose, false), (&shapes, false), (&creds, true)] {
                let out = read_table(sh, table);
                // 답에 실리는 것은 열쇠와 cr뿐입니다. 주소와 원격 줄은 그대로 실리지 않습니다.
                for gone in ["https://", "git@", "remote."] {
                    assert!(!out.contains(gone), "{sh} {gone}");
                }
                if secrets {
                    for gone in ["demo-secret", "Demo-Secret", "demo-user", "demo-other"] {
                        assert!(!out.contains(gone), "{sh} {gone}");
                        assert!(!out.contains(&hex_of(gone)), "{sh} {gone}");
                    }
                }
            }
        }
    }

    #[test]
    fn no_remote_address_or_credential_reaches_the_answer() {
        let text = build_script(
            NONCE,
            &asking(&[]),
            &Limits {
                deploy: 600,
                ..Limits::default()
            },
        )
        .text;
        // 주소, 열쇠, cr입니다. 소스 라벨을 줄이는 시험이 본 주소 열둘을 소스 라벨과 origin으로 함께 줍니다.
        let cases = [
            (
                "git@example.com:Demo/Demo-Blog.git",
                Some("example.com Demo/Demo-Blog"),
                0,
            ),
            (
                "https://demo-user:demo-secret@example.com/demo/demo-blog.git",
                Some("example.com demo/demo-blog"),
                1,
            ),
            (
                "ssh://git@example.com:2222/demo/demo-blog.git",
                Some("example.com demo/demo-blog"),
                0,
            ),
            (
                "demo-alias:demo/demo-blog.git",
                Some("demo-alias demo/demo-blog"),
                0,
            ),
            (
                "https://example.com/demo-team/demo-sub/demo-blog.git",
                Some("example.com demo-team/demo-sub/demo-blog"),
                0,
            ),
            (
                "https://example.com/demo/demo-blog?token=demo-secret",
                None,
                0,
            ),
            ("https://example.com/demo", None, 0),
            ("/srv/demo/local.git", None, 0),
            ("file:///srv/demo/x/y", None, 0),
            (
                "https://example.com/demo/demo-blog",
                Some("example.com demo/demo-blog"),
                0,
            ),
            (
                "https://example.com/demo/demo-blog.git/",
                Some("example.com demo/demo-blog"),
                0,
            ),
            (
                "https://user:secret@example.com/demo/demo-blog.git",
                Some("example.com demo/demo-blog"),
                1,
            ),
        ];
        let commit = "a".repeat(40);
        let folders: Vec<String> = (0..cases.len())
            .map(|at| format!("/srv/demo/demo-{at:02}"))
            .collect();
        let lines: Vec<String> = cases
            .iter()
            .zip(&folders)
            .enumerate()
            .map(|(at, ((url, _, _), folder))| {
                FakeContainer {
                    folder: folder.clone(),
                    source: url.to_string(),
                    ..demo_container(at)
                }
                .line()
            })
            .collect();
        // 같은 주소는 소스 라벨에서든 원격에서든 같은 열쇠로 줄어듭니다.
        let keys: Vec<String> = cases
            .iter()
            .map(|(_, key, _)| key.map_or_else(|| "?".to_string(), hex_of))
            .collect();
        let mut want: Vec<String> = lines
            .iter()
            .zip(&keys)
            .map(|(line, key)| ctr_of(line, key))
            .collect();
        for ((folder, key), (_, _, cr)) in folders.iter().zip(&keys).zip(&cases) {
            want.push(ok_repo(folder, 0, &commit, &hex_of("main"), key, *cr));
        }
        want.push("dend st=ok c=12 r=12".to_string());
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let repos: Vec<FakeRepo> = cases
                .iter()
                .zip(&folders)
                .map(|((url, _, _), folder)| FakeRepo {
                    remotes: remote_lines(&[&format!("remote.origin.url {url}")]),
                    ..demo_repo(folder)
                })
                .collect();
            let git = git_with(&home.path().join("bin"), &repos);
            let out = run_step(sh, home.path(), &text, &[], &lines);
            // ① 레코드가 아닌 줄이 하나라도 있으면 step_records가 떨어지므로, git이 찍은 원격 줄이 새면 여기서 걸립니다.
            assert_eq!(step_records(&out), want, "{sh}");
            // ② 폴더마다 넷이 한 번씩입니다.
            let called: Vec<String> = folders
                .iter()
                .flat_map(|folder| git_calls(home.path(), folder, &ASK_ALL))
                .collect();
            assert_eq!(called.len(), 48);
            assert_eq!(calls(&git), called, "{sh}");
            // ③ 주소와 인증 정보는 그대로든 16진으로든 답에 없습니다.
            for gone in [
                "demo-secret",
                "demo-user",
                "user:secret",
                "https://",
                "ssh://",
                "git@",
                "remote.",
            ] {
                assert!(!out.contains(gone), "{sh} {gone}");
                assert!(!out.contains(&hex_of(gone)), "{sh} {gone}");
            }
        }
    }

    #[test]
    fn a_git_answer_over_its_limit_fails_the_folder() {
        // 원격 줄입니다. 줄 바꿈까지 줄마다 79바이트입니다.
        let remotes = |n: usize| -> Vec<String> {
            (0..n)
                .map(|n| {
                    format!(
                        "remote.demo-{n:03}.url https://example.com/demo/demo-{n:03}-{}.git",
                        "x".repeat(20)
                    )
                })
                .collect()
        };
        let joined =
            |lines: &[String]| -> String { lines.iter().map(|line| format!("{line}\n")).collect() };
        let many = remotes(250);
        let mut last = remotes(205);
        last.push("remote.origin.url git@example.com:demo/demo-b.git".to_string());
        assert_eq!(joined(&many).len(), 19_750);
        assert_eq!(joined(&last).len(), 16_245);
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let last: Vec<&str> = last.iter().map(String::as_str).collect();
        let commit = "a".repeat(40);
        let main = hex_of("main");
        let folder = |at: usize| format!("/srv/demo/demo-{at:02}");
        let printed = |out: String| git_says(&out, "", 0);
        let key_line = |x: usize| {
            format!(
                "remote.origin.url https://example.com/demo/{}",
                "x".repeat(x)
            )
        };
        let host_line = |h: usize| format!("remote.origin.url https://{}/demo/x", "h".repeat(h));
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let cases = vec![
                (
                    "첫 답이 5,000바이트",
                    FakeRepo {
                        prefix: printed(format!("{}\n", "x".repeat(4999))),
                        ..demo_repo(&folder(0))
                    },
                    // 실패한 것이 아니라 답을 다 받지 못한 것이라 한 번 더 부르지 않습니다.
                    repo_of(&folder(0), "fail"),
                    1,
                ),
                (
                    "커밋의 답이 5,000바이트",
                    FakeRepo {
                        head: printed(format!("{}\n", "a".repeat(4999))),
                        ..demo_repo(&folder(1))
                    },
                    repo_of(&folder(1), "fail"),
                    2,
                ),
                (
                    "가지의 답이 5,000바이트",
                    FakeRepo {
                        branch: printed(format!("{}\n", "b".repeat(4999))),
                        ..demo_repo(&folder(2))
                    },
                    // br=-가 아니라 그 폴더의 fail입니다.
                    repo_of(&folder(2), "fail"),
                    3,
                ),
                (
                    "원격 250줄",
                    FakeRepo {
                        remotes: remote_lines(&many),
                        ..demo_repo(&folder(3))
                    },
                    repo_of(&folder(3), "fail"),
                    4,
                ),
                (
                    "원격 206줄, origin이 맨 끝",
                    FakeRepo {
                        remotes: remote_lines(&last),
                        ..demo_repo(&folder(4))
                    },
                    // 끝까지 읽어 origin을 고릅니다.
                    ok_repo(
                        &folder(4),
                        0,
                        &commit,
                        &main,
                        &hex_of("example.com demo/demo-b"),
                        0,
                    ),
                    4,
                ),
                (
                    "첫 답이 3,000바이트",
                    FakeRepo {
                        prefix: printed(format!("{}\n", "x".repeat(2999))),
                        ..demo_repo(&folder(5))
                    },
                    ok_repo(&folder(5), 1, &commit, &main, "", 0),
                    4,
                ),
                (
                    "열쇠가 꼭 300바이트",
                    FakeRepo {
                        remotes: remote_lines(&[&key_line(283)]),
                        ..demo_repo(&folder(6))
                    },
                    ok_repo(
                        &folder(6),
                        0,
                        &commit,
                        &main,
                        &hex_of(&format!("example.com demo/{}", "x".repeat(283))),
                        0,
                    ),
                    4,
                ),
                (
                    "열쇠가 301바이트",
                    FakeRepo {
                        remotes: remote_lines(&[&key_line(284)]),
                        ..demo_repo(&folder(7))
                    },
                    ok_repo(&folder(7), 0, &commit, &main, "?", 0),
                    4,
                ),
                (
                    "호스트가 253자",
                    FakeRepo {
                        remotes: remote_lines(&[&host_line(253)]),
                        ..demo_repo(&folder(8))
                    },
                    ok_repo(
                        &folder(8),
                        0,
                        &commit,
                        &main,
                        &hex_of(&format!("{} demo/x", "h".repeat(253))),
                        0,
                    ),
                    4,
                ),
                (
                    "호스트가 254자",
                    FakeRepo {
                        remotes: remote_lines(&[&host_line(254)]),
                        ..demo_repo(&folder(9))
                    },
                    // 넘는 주소는 잘리지 않고 줄이지 못한 것이며 폴더는 ok입니다.
                    ok_repo(&folder(9), 0, &commit, &main, "?", 0),
                    4,
                ),
            ];
            read_folders(sh, home.path(), cases);
        }
    }

    #[test]
    fn a_folder_stops_with_timeout_or_skip_between_commands() {
        let lines = folder_lines(&[DEMO_BLOG, DEMO_SHOP]);
        let commit = "a".repeat(40);
        let plain = |folder: &str| ok_repo(folder, 0, &commit, &hex_of("main"), "", 0);
        let below = |folder: &str| FakeRepo {
            prefix: git_says("sub/\n", "", 0),
            ..demo_repo(folder)
        };
        // 이름, 저장소 둘, 예산, 제한, 시계의 답(None이면 진짜 시계), 바라는 repo 둘, git이 불린 폴더와 명령의 수, 시계를 읽은 수입니다.
        // 진짜 시계로 도는 경우에는 읽은 수를 보지 않아 0을 적어 둡니다.
        let cases = [
            // 명령 하나의 제한(1초)을 보는 줄입니다. 진짜 시계로 도므로 걸음의 예산은 넉넉히 줍니다.
            (
                "셋째 명령이 제한을 넘김",
                [
                    FakeRepo {
                        branch: "exec /bin/sleep 7".to_string(),
                        ..demo_repo(DEMO_BLOG)
                    },
                    demo_repo(DEMO_SHOP),
                ],
                600,
                1,
                None,
                [repo_of(DEMO_BLOG, "timeout"), plain(DEMO_SHOP)],
                vec![(DEMO_BLOG, 3), (DEMO_SHOP, 4)],
                0,
            ),
            (
                "둘째 명령까지 읽은 뒤 예산이 다 됨",
                [below(DEMO_BLOG), below(DEMO_SHOP)],
                40,
                10,
                Some(vec!["1000", "1000", "1000", "1000", "1000", "1040"]),
                [repo_of(DEMO_BLOG, "skip"), repo_of(DEMO_SHOP, "skip")],
                vec![(DEMO_BLOG, 2)],
                7,
            ),
            (
                "시계가 늘 같은 답",
                [demo_repo(DEMO_BLOG), demo_repo(DEMO_SHOP)],
                40,
                10,
                Some(vec!["1000"]),
                [plain(DEMO_BLOG), plain(DEMO_SHOP)],
                vec![(DEMO_BLOG, 4), (DEMO_SHOP, 4)],
                11,
            ),
        ];
        for sh in shells() {
            for (name, repos, deploy, deploy_command, answers, ends, called, reads) in &cases {
                let limits = Limits {
                    deploy: *deploy,
                    deploy_command: *deploy_command,
                    ..Limits::default()
                };
                let built = build_script(NONCE, &asking(&[]), &limits).text;
                let home = home_with(ONLY_BIN);
                let side = TempDir::new().unwrap();
                let clock = answers
                    .as_ref()
                    .map(|answers| fake_clock(side.path(), answers));
                let text = match &clock {
                    Some(clock) => with_clock(&built, clock),
                    None => built,
                };
                let git = git_with(&home.path().join("bin"), repos);
                let out = run_step(sh, home.path(), &text, &[], &lines);
                // 그 줄에는 읽어 둔 sub와 커밋이 실리지 않습니다.
                assert_eq!(
                    step_records(&out),
                    folder_records(&lines, ends),
                    "{sh} {name}"
                );
                let want_calls: Vec<String> = called
                    .iter()
                    .flat_map(|(folder, asked)| git_calls(home.path(), folder, &ASK_ALL[..*asked]))
                    .collect();
                assert_eq!(calls(&git), want_calls, "{sh} {name}");
                if let Some(clock) = &clock {
                    assert_eq!(clock_reads(clock), *reads, "{sh} {name}");
                }
            }
        }
    }

    #[test]
    fn later_git_answers_fill_the_record_or_fail_the_folder() {
        let commit = "a".repeat(40);
        let main = hex_of("main");
        let folder = |at: usize| format!("/srv/demo/demo-{at:02}");
        let printed = |out: &str| git_says(out, "", 0);
        let code = |n: i32| git_says("", "", n);
        let err = |text: &str, n: i32| git_says("", text, n);
        let ok = |at: usize, sub: u8, hd: &str, br: &str| ok_repo(&folder(at), sub, hd, br, "", 0);
        let fail = |at: usize| repo_of(&folder(at), "fail");
        let below = |at: usize| FakeRepo {
            prefix: printed("sub/\n"),
            ..demo_repo(&folder(at))
        };
        for sh in shells() {
            // (가) 첫 명령의 답과 원격의 종료 코드입니다. 끝의 셋은 아래 폴더인데도 fail이라 sub=0입니다.
            let home = home_with(ONLY_BIN);
            let first = vec![
                (
                    "넷을 모두 읽음, 원격 없음",
                    demo_repo(&folder(0)),
                    ok(0, 0, &commit, &main),
                    4,
                ),
                ("저장소의 아래 폴더", below(1), ok(1, 1, &commit, &main), 4),
                (
                    "첫 명령이 아무것도 찍지 않음",
                    FakeRepo {
                        prefix: code(0),
                        ..demo_repo(&folder(2))
                    },
                    ok(2, 0, &commit, &main),
                    4,
                ),
                (
                    "원격의 코드 2",
                    FakeRepo {
                        remotes: code(2),
                        ..below(3)
                    },
                    fail(3),
                    4,
                ),
                (
                    "원격의 코드 128",
                    FakeRepo {
                        remotes: err("fatal: bad config line 3 in file .git/config\n", 128),
                        ..below(4)
                    },
                    fail(4),
                    4,
                ),
                (
                    "원격 줄을 찍고도 코드 2",
                    FakeRepo {
                        remotes: git_says(
                            "remote.origin.url https://example.com/demo/demo-a.git\n",
                            "",
                            2,
                        ),
                        ..below(5)
                    },
                    fail(5),
                    4,
                ),
            ];
            let out = read_folders(sh, home.path(), first);
            assert!(
                !out.contains("fatal") && !out.contains(&hex_of("fatal")),
                "{sh}"
            );
            // (나) 커밋입니다. 소문자 16진 40자나 64자일 때만 실리고, 코드 1만 커밋이 없는 저장소입니다.
            let home = home_with(ONLY_BIN);
            let head = |at: usize, answer: String| FakeRepo {
                head: answer,
                ..demo_repo(&folder(at))
            };
            let heads = vec![
                (
                    "커밋이 64자",
                    head(0, printed(&format!("{}\n", "c".repeat(64)))),
                    ok(0, 0, &"c".repeat(64), &main),
                    4,
                ),
                (
                    "커밋이 없는 저장소",
                    head(1, code(1)),
                    ok(1, 0, "", &main),
                    4,
                ),
                (
                    "40자를 찍고도 코드 1",
                    head(2, git_says(&format!("{commit}\n"), "", 1)),
                    ok(2, 0, "", &main),
                    4,
                ),
                (
                    "커밋이 39자",
                    head(3, printed(&format!("{}\n", "a".repeat(39)))),
                    fail(3),
                    2,
                ),
                (
                    "커밋이 41자",
                    head(4, printed(&format!("{}\n", "a".repeat(41)))),
                    fail(4),
                    2,
                ),
                (
                    "커밋이 63자",
                    head(5, printed(&format!("{}\n", "c".repeat(63)))),
                    fail(5),
                    2,
                ),
                (
                    "커밋이 대문자 40자",
                    head(6, printed(&format!("{}\n", "A".repeat(40)))),
                    fail(6),
                    2,
                ),
                ("커밋이 빈 글인데 코드 0", head(7, code(0)), fail(7), 2),
                (
                    "커밋이 두 줄",
                    head(8, printed(&format!("{commit}\n{commit}\n"))),
                    fail(8),
                    2,
                ),
                (
                    "커밋 앞에 빈칸",
                    head(9, printed(&format!(" {commit}\n"))),
                    fail(9),
                    2,
                ),
                ("커밋의 코드 2", head(10, code(2)), fail(10), 2),
                (
                    "커밋의 코드 128",
                    head(11, err("fatal: demo head failure\n", 128)),
                    fail(11),
                    2,
                ),
            ];
            let out = read_folders(sh, home.path(), heads);
            assert!(
                !out.contains("fatal") && !out.contains(&hex_of("fatal")),
                "{sh}"
            );
            // (다) 가지입니다. 255바이트까지는 16진으로 싸고, 넘으면 -, 코드 1은 가지 위가 아님입니다.
            let home = home_with(ONLY_BIN);
            let branch = |at: usize, answer: String| FakeRepo {
                branch: answer,
                ..demo_repo(&folder(at))
            };
            let branches = vec![
                (
                    "가지 이름에 /",
                    branch(0, printed("feature/demo-1\n")),
                    ok(0, 0, &commit, &hex_of("feature/demo-1")),
                    4,
                ),
                (
                    "가지 위가 아님",
                    branch(1, code(1)),
                    ok(1, 0, &commit, ""),
                    4,
                ),
                ("가지의 코드 2", branch(2, code(2)), fail(2), 3),
                (
                    "가지의 코드 128",
                    branch(3, err("fatal: demo branch failure\n", 128)),
                    fail(3),
                    3,
                ),
                (
                    "가지가 255바이트",
                    branch(4, printed(&format!("{}\n", "b".repeat(255)))),
                    ok(4, 0, &commit, &hex_of(&"b".repeat(255))),
                    4,
                ),
                (
                    "가지가 256바이트",
                    branch(5, printed(&format!("{}\n", "b".repeat(256)))),
                    ok(5, 0, &commit, "-"),
                    4,
                ),
                (
                    "가지가 빈 글인데 코드 0",
                    branch(6, code(0)),
                    ok(6, 0, &commit, ""),
                    4,
                ),
                (
                    "같은 이름의 꼬리표가 있을 때의 이름",
                    branch(7, printed("heads/main\n")),
                    // 다듬지 않습니다.
                    ok(7, 0, &commit, &hex_of("heads/main")),
                    4,
                ),
                (
                    "한글 가지 이름",
                    branch(8, printed("데모-가지\n")),
                    ok(8, 0, &commit, &hex_of("데모-가지")),
                    4,
                ),
                (
                    "커밋이 없는데 가지 명령이 128",
                    FakeRepo {
                        head: code(1),
                        branch: err("fatal: No such ref: HEAD\n", 128),
                        ..demo_repo(&folder(9))
                    },
                    // 커밋이 없는 저장소로 읽히지 않습니다.
                    fail(9),
                    3,
                ),
            ];
            let out = read_folders(sh, home.path(), branches);
            assert!(
                !out.contains("fatal") && !out.contains(&hex_of("fatal")),
                "{sh}"
            );
        }
    }

    // 설계가 돌려 본 사나운 설정을 진짜 git으로 봅니다. 걸음의 명령 넷은 그 값 가운데 어느 것도 돌리지 않고
    // .git 아래의 이름, 크기, 내용, 고친 때를 그대로 둡니다. 끌어온 파일에만 적은 원격은 읽지 않습니다.
    // 걸음이 git을 부르는 꼴에서의 일입니다. git의 표준 출력이 터미널이면 넷째 명령이 core.pager의 값을 돌리므로,
    // 그 값이 돌지 않게 하는 것은 명령이나 공통 옵션이 아니라 걸음이 git의 답을 늘 받아서 쓰는 꼴입니다.
    #[test]
    fn real_git_under_a_hostile_config_runs_nothing_and_changes_nothing() {
        for sh in shells() {
            for drop in LAZY_DROPS {
                read_hostile(sh, drop, None);
            }
        }
    }

    // 가지가 저장소에 없는 객체를 가리켜도 걸음은 그 16진을 그대로 싣습니다. 객체를 열지 않으므로 받아 오려 하지 않습니다.
    // 저장소가 부분 복제 꼴이라, 벗기는 식으로 읽는 걸음이었다면 받아 오려다 끝 낱말이나 hd가 달라집니다.
    #[test]
    fn real_git_reads_a_head_at_a_missing_object_without_fetching() {
        let missing = "c3".repeat(20);
        for sh in shells() {
            for drop in LAZY_DROPS {
                read_hostile(sh, drop, Some(missing.as_str()));
            }
        }
    }

    // git이 실패하는 꼴 다섯입니다. 뚜렷한 끝(norepo, nodir)과 뚜렷하지 않은 끝(fail)이 섞이지 않습니다.
    #[test]
    fn real_git_failures_end_as_fail_norepo_or_nodir() {
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            real_git(&home.path().join("bin"), &[]);
            let repos = home.path().join("repos");
            // .git이 파일이고 가리키는 곳이 없습니다. git의 판마다 글이 달라 끝 낱말만 봅니다.
            let gitfile = repos.join("gitfile");
            std::fs::create_dir_all(&gitfile).unwrap();
            let nowhere = repos.join("nowhere").join(".git");
            let pointer = format!("gitdir: {}\n", nowhere.display());
            std::fs::write(gitfile.join(".git"), pointer).unwrap();
            // HEAD를 지운 저장소는 저장소가 아닌 폴더와 같은 글로 읽힙니다(알려진 한계).
            let headless = repos.join("headless");
            one_commit(&headless);
            std::fs::remove_file(headless.join(".git/HEAD")).unwrap();
            // 가지 파일이 빈 저장소는 커밋이 없는 것처럼 읽히다가 가지를 읽는 명령에서 128로 멈춥니다.
            let hollow = repos.join("hollow");
            one_commit(&hollow);
            let branch = hollow.join(".git/refs/heads/main");
            assert!(branch.is_file(), "가지를 파일로 두는 저장소가 아닙니다");
            std::fs::write(&branch, "").unwrap();
            // -C의 자리가 보통 파일입니다.
            let file = repos.join("demo-file");
            std::fs::write(&file, "demo\n").unwrap();
            // 들어갈 수 없는 폴더입니다. 권한을 넘어 들어가는 계정(root)에서는 저장소가 아닌 빈 폴더로 읽힙니다.
            let locked = repos.join("locked");
            std::fs::create_dir_all(&locked).unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            let _unlock = Unlock(locked.clone());
            let enters = std::fs::read_dir(&locked).is_ok();
            if enters {
                eprintln!("{sh}: 권한을 넘어 들어가는 계정이라 fail은 보지 않습니다");
            }
            let locked_end = if enters { "norepo" } else { "fail" };
            let cases = [
                folder_end(&gitfile, "fail"),
                folder_end(&headless, "norepo"),
                folder_end(&file, "nodir"),
                folder_end(&hollow, "fail"),
                folder_end(&locked, locked_end),
            ];
            read_real(sh, home.path(), &cases);
        }
    }

    // 맨 저장소 꼴의 폴더와 그 안의 아래 폴더, 없는 폴더, 저장소가 아닌 폴더가 제 낱말로 갈립니다. 넷 모두 뚜렷한 끝(norepo, nodir)입니다.
    #[test]
    fn real_git_tells_a_bare_shaped_a_missing_and_a_plain_folder_apart() {
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            real_git(&home.path().join("bin"), &[]);
            let repos = home.path().join("repos");
            // 맨 저장소 꼴의 폴더입니다. 그 안의 아래 폴더(refs)에서도 같은 글로 거절됩니다.
            let bare = repos.join("bare.git");
            std::fs::create_dir_all(&bare).unwrap();
            git_cmd(&bare, &["init", "-q", "--bare"]);
            // 저장소가 아닌 빈 폴더입니다. none은 만들지 않아 없는 폴더입니다.
            let plain = repos.join("plain");
            std::fs::create_dir_all(&plain).unwrap();
            let cases = [
                folder_end(&bare, "norepo"),
                folder_end(&bare.join("refs"), "norepo"),
                folder_end(&repos.join("none"), "nodir"),
                folder_end(&plain, "norepo"),
            ];
            read_real(sh, home.path(), &cases);
        }
    }

    // 다른 작업 폴더(worktree)와 얕은 저장소는 보통 저장소처럼 읽힙니다. 셋 다 저장소의 맨 위이고 커밋은 끝 커밋입니다.
    // 작업 폴더의 가지는 제 것이고 커밋과 원격은 본 저장소의 것입니다.
    #[test]
    fn real_git_reads_a_worktree_and_a_shallow_repository_like_a_plain_one() {
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            real_git(&home.path().join("bin"), &[]);
            let repos = home.path().join("repos");
            let blog = repos.join("blog");
            let shallow = repos.join("shallow");
            let head = one_commit(&blog);
            let tip = one_commit(&shallow);
            let origin = "git@example.com:demo/demo-blog.git";
            git_cmd(&blog, &["config", "remote.origin.url", origin]);
            // 다른 작업 폴더는 저장소 밖(임시 홈의 trees 아래)에 둡니다.
            let tree = home.path().join("trees").join("tree-1");
            std::fs::create_dir_all(home.path().join("trees")).unwrap();
            let at = tree.display().to_string();
            let add = ["worktree", "add", "-q", "-b", "demo/tree-1", at.as_str()];
            git_cmd(&blog, &add);
            // 복제하지 않고 얕은 저장소의 꼴만 짓습니다. 끝 커밋을 얕은 끝으로 적습니다.
            std::fs::write(shallow.join(".git/shallow"), format!("{tip}\n")).unwrap();
            let key = hex_of("example.com demo/demo-blog");
            let cases = [
                folder_read(&blog, &head, "main", &key),
                folder_read(&tree, &head, "demo/tree-1", &key),
                folder_read(&shallow, &tip, "main", ""),
            ];
            read_real(sh, home.path(), &cases);
        }
    }

    // 소유자가 다른 폴더는 unsafe입니다. git이 폴더의 소유자가 다르다고 여기게 하는 변수를 껍데기 스크립트가 줍니다.
    // 그 변수를 주어도 모든 폴더가 unsafe가 되지는 않습니다. 맨 저장소 꼴, 저장소가 아닌 폴더, 없는 폴더는 제 낱말 그대로입니다.
    #[test]
    fn a_folder_of_another_owner_ends_unsafe_under_real_git() {
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            // 값 1은 글자 그대로 적습니다. 참·거짓으로 읽히지 않는 글이면 git이 다른 오류로 멈춥니다.
            let name = "GIT_TEST_ASSUME_DIFFERENT_OWNER";
            let lead = format!("{name}=1; export {name}; ");
            git_wrapper(&home.path().join("bin"), &lead);
            let repos = home.path().join("repos");
            let blog = repos.join("blog");
            one_commit(&blog);
            let bare = repos.join("bare.git");
            std::fs::create_dir_all(&bare).unwrap();
            git_cmd(&bare, &["init", "-q", "--bare"]);
            let plain = repos.join("plain");
            std::fs::create_dir_all(&plain).unwrap();
            // 준비가 맞는지 먼저 봅니다. 이 git이 그 변수를 읽어 첫 명령을 거절합니다.
            // 글 속의 경로는 git이 링크를 풀어 적은 것이라 글의 머리만 봅니다.
            let folder = blog.display().to_string();
            let args = ["-C", folder.as_str(), "rev-parse", "--show-prefix"];
            let (code, out, err) = ask_git(home.path(), &[], &args);
            assert_eq!((code, out.as_str()), (128, ""), "{sh}: {err}");
            let head = "fatal: detected dubious ownership in repository at '";
            assert!(err.starts_with(head), "{sh}: {err}");
            let cases = [
                folder_end(&blog, "unsafe"),
                folder_end(&bare, "norepo"),
                folder_end(&plain, "norepo"),
                folder_end(&repos.join("none"), "nodir"),
            ];
            read_real(sh, home.path(), &cases);
        }
    }

    #[test]
    fn a_home_with_only_bin_does_not_see_the_base_path() {
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let (base, mark) = base_with_trips(home.path());
            let other = home.path().join("other");
            assert_eq!(trip(&other, &["demo-trip"]), mark);
            let text = build_script(
                NONCE,
                &asking(&["demo-trip", "demo-ok"]),
                &Limits::default(),
            )
            .text;
            let recs = only_records(&run_script(
                sh,
                home.path(),
                &text,
                &[("PATH", base.as_str())],
            ));
            assert!(
                has(&recs, "path src=interactive i=ok")
                    && has(&recs, "item i=0 st=absent")
                    && has_start(&recs, "item i=1 st=ran ")
                    && has(&recs, "dend st=nodocker c=0 r=0"),
                "{sh}: {recs:?}"
            );
            assert!(!mark.exists(), "{sh}");
            // 발 걸림은 불리면 표시를 남깁니다. 앞에서 없던 것은 아무도 부르지 않았기 때문입니다.
            let status = Command::new(other.join("demo-trip")).status().unwrap();
            assert_eq!(status.code(), Some(64), "{sh}");
            assert_eq!(
                std::fs::read_to_string(&mark).unwrap(),
                "demo-trip\n",
                "{sh}"
            );
        }
    }

    // 기록이 없으면 없음(none)이고 시계를 읽기 전에 끝난다. 걸음은 폴더도 파일도 만들지 않는다.
    #[test]
    fn a_missing_log_says_none_and_makes_nothing() {
        for sh in shells() {
            // 상태 폴더가 없는 홈.
            let home = home_with(ONLY_BIN);
            let out = read_log(sh, home.path(), 0);
            assert_eq!(log_step(&out), ["lend st=none n=0 t=-"], "{sh}: {out}");
            assert!(!home.path().join(".local").exists(), "{sh}");
            // 상태 폴더는 있고 기록만 없는 홈.
            let home = home_with(ONLY_BIN);
            let dir = state_dir(home.path());
            let out = read_log(sh, home.path(), 0);
            assert_eq!(log_step(&out), ["lend st=none n=0 t=-"], "{sh}: {out}");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "{sh}");
        }
    }

    // 기록의 줄은 줄마다 16진으로 싸여 차례대로 오고, 끝 기록이 보낸 수와 장비의 시계를 싣는다.
    #[test]
    fn a_log_is_sent_line_by_line_in_hex() {
        let (start, end) = demo_log_pair();
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let log = state_dir(home.path()).join("updates.log");
            std::fs::write(&log, format!("{start}\n{end}\n")).unwrap();
            let out = read_log(sh, home.path(), 1);
            assert_eq!(
                log_step(&out),
                [
                    format!("ulog i=0 l={}", hex_of(&start)),
                    format!("ulog i=1 l={}", hex_of(&end)),
                    "lend st=ok n=2 t=1700000300".to_string(),
                ],
                "{sh}: {out}"
            );
        }
    }

    // 파일의 끝 64KiB 안에서 끝의 예순 줄만 온다.
    #[test]
    fn only_the_last_60_lines_of_the_last_64_kib_are_sent() {
        // 제 번호(1부터)로 시작해 서로 다른 줄 count개입니다. 줄마다 줄바꿈을 뺀 길이가 width바이트입니다.
        fn numbered(count: usize, width: usize) -> Vec<String> {
            (1..=count)
                .map(|n| format!("{:x<width$}", format!("demo-line-{n}-")))
                .collect()
        }
        // 줄 수, 줄 하나의 바이트 수, 처음 오는 줄이 몇째 줄인지입니다.
        // 앞의 것은 파일 전체(20,200바이트)가 끝 64KiB에 들고, 뒤의 것(120,300바이트)은 끝 64KiB에 163줄과 조각 하나가 듭니다.
        let cases = [(200, 100, 141), (300, 400, 241)];
        for sh in shells() {
            for (count, width, first) in cases {
                let lines = numbered(count, width);
                assert!(lines.iter().all(|line| line.len() == width), "{count}");
                let home = home_with(ONLY_BIN);
                let log = state_dir(home.path()).join("updates.log");
                std::fs::write(&log, lines.join("\n") + "\n").unwrap();
                let out = read_log(sh, home.path(), 1);
                let recs = log_step(&out);
                assert_eq!(recs.len(), 61, "{sh} {count}: {recs:?}");
                assert_eq!(recs[60], "lend st=ok n=60 t=1700000300", "{sh} {count}");
                assert_eq!(
                    recs[0],
                    format!("ulog i=0 l={}", hex_of(&lines[first - 1])),
                    "{sh} {count}"
                );
                assert_eq!(
                    recs[59],
                    format!("ulog i=59 l={}", hex_of(&lines[count - 1])),
                    "{sh} {count}"
                );
                // 그 사이의 줄도 파일의 차례 그대로다.
                for (i, rec) in recs[..60].iter().enumerate() {
                    assert_eq!(
                        *rec,
                        format!("ulog i={i} l={}", hex_of(&lines[first - 1 + i])),
                        "{sh} {count}"
                    );
                }
            }
        }
        // 세 줄뿐이어도 끝 64KiB 밖의 줄은 오지 않는다. 가운데 줄이 70,000바이트라 첫 줄은 끝 64KiB 밖에 있고,
        // 끝 64KiB에 든 가운데 줄의 남은 몫은 줄의 윗값을 넘어 자리만 온다.
        let long = "d".repeat(70_000);
        let three = format!("demo-first\n{long}\ndemo-last\n");
        let want = [
            "ulog i=0 skip=1".to_string(),
            format!("ulog i=1 l={}", hex_of("demo-last")),
            "lend st=ok n=2 t=1700000300".to_string(),
        ];
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let log = state_dir(home.path()).join("updates.log");
            std::fs::write(&log, &three).unwrap();
            let out = read_log(sh, home.path(), 1);
            assert_eq!(log_step(&out), want, "{sh}: {out}");
        }
    }

    // 줄바꿈으로 끝나지 않은 끝의 조각은 쓰는 가운데의 줄일 수 있어 보내지 않는다.
    #[test]
    fn a_piece_without_a_newline_at_the_end_is_not_sent() {
        let line = format!("ulog i=0 l={}", hex_of("demo line"));
        let cases = [
            (
                "줄과 조각",
                "demo line\ndemo piece",
                vec![line.as_str(), "lend st=ok n=1 t=1700000300"],
            ),
            ("조각뿐", "demo piece", vec!["lend st=ok n=0 t=1700000300"]),
            ("빈 파일", "", vec!["lend st=ok n=0 t=1700000300"]),
        ];
        for sh in shells() {
            for (name, bytes, want) in &cases {
                let home = home_with(ONLY_BIN);
                let log = state_dir(home.path()).join("updates.log");
                std::fs::write(&log, bytes).unwrap();
                let out = read_log(sh, home.path(), 1);
                assert_eq!(log_step(&out), *want, "{sh} {name}: {out}");
                assert!(!out.contains(&hex_of("demo piece")), "{sh} {name}: {out}");
            }
        }
    }

    // 빈 줄과, 줄바꿈까지 512바이트를 넘는 줄은 내용 없이 자리만 온다(skip=1). 값이 빈 토막은 오지 않는다.
    #[test]
    fn an_empty_line_and_a_line_over_the_cap_are_sent_as_skipped() {
        let fits = "a".repeat(511);
        let over = "b".repeat(512);
        let three = format!("\n{fits}\n{over}\n");
        // 1MiB 한 줄(줄바꿈으로 끝남)뿐인 파일은 끝 64KiB에 든 조각이 한 줄로 온다.
        let huge = "c".repeat((1 << 20) - 1) + "\n";
        assert_eq!(huge.len(), 1_048_576);
        let fits_line = format!("ulog i=1 l={}", hex_of(&fits));
        let cases = [
            (
                "세 줄",
                three.as_str(),
                vec![
                    "ulog i=0 skip=1",
                    fits_line.as_str(),
                    "ulog i=2 skip=1",
                    "lend st=ok n=3 t=1700000300",
                ],
            ),
            (
                "1MiB 한 줄",
                huge.as_str(),
                vec!["ulog i=0 skip=1", "lend st=ok n=1 t=1700000300"],
            ),
        ];
        for sh in shells() {
            for (name, bytes, want) in &cases {
                let home = home_with(ONLY_BIN);
                let log = state_dir(home.path()).join("updates.log");
                std::fs::write(&log, bytes).unwrap();
                let out = read_log(sh, home.path(), 1);
                let recs = log_step(&out);
                assert_eq!(recs, *want, "{sh} {name}");
                // 값이 빈 토막(l= 뒤가 빔)이 없다. 읽는 쪽은 빈 값을 어긋난 줄로 센다.
                for rec in &recs {
                    assert!(
                        !rec.ends_with(" l=") && !rec.contains(" l= "),
                        "{sh} {name}: {rec}"
                    );
                }
            }
        }
    }

    // 기록의 자리에 놓인 것이 링크나 보통 파일이 아닌 것이면 읽지 않는다. 링크가 가리키는 파일의 줄도 오지 않는다.
    #[test]
    fn a_link_a_fifo_and_a_folder_are_not_read() {
        let (start, end) = demo_log_pair();
        for sh in shells() {
            // 보통 파일로 가는 링크, 끊긴 링크, FIFO, 폴더다.
            for name in ["link", "dangling", "fifo", "folder"] {
                let home = home_with(ONLY_BIN);
                let log = state_dir(home.path()).join("updates.log");
                let target = home.path().join("demo-target.log");
                match name {
                    "link" => {
                        std::fs::write(&target, format!("{start}\n{end}\n")).unwrap();
                        std::os::unix::fs::symlink(&target, &log).unwrap();
                    }
                    "dangling" => std::os::unix::fs::symlink(&target, &log).unwrap(),
                    "fifo" => {
                        let made = Command::new("/usr/bin/mkfifo").arg(&log).status().unwrap();
                        assert!(made.success(), "{sh} {name}");
                    }
                    "folder" => std::fs::create_dir(&log).unwrap(),
                    other => panic!("{other}"),
                }
                // 쓰는 쪽이 없는 FIFO를 열면 멈춘다. 걸음은 열지 않으므로 지킴이 시간 안에 끝나고, 시계도 읽기 전이다.
                let out = read_log(sh, home.path(), 0);
                assert_eq!(
                    log_step(&out),
                    ["lend st=odd n=0 t=-"],
                    "{sh} {name}: {out}"
                );
                assert!(!out.contains(&hex_of(&start)), "{sh} {name}: {out}");
            }
        }
    }

    // 읽을 권한이 없는 기록은 읽는 명령이 실패해 못 읽음(fail)이다. 없음이 아니다.
    #[test]
    fn a_log_that_cannot_be_read_says_fail() {
        let (start, end) = demo_log_pair();
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let log = state_dir(home.path()).join("updates.log");
            std::fs::write(&log, format!("{start}\n{end}\n")).unwrap();
            std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o000)).unwrap();
            let _restore = Restore(log.clone(), 0o600);
            if std::fs::read(&log).is_ok() {
                eprintln!(
                    "{sh}: 권한을 넘어 읽는 계정(root)이라 읽을 수 없는 기록은 보지 않습니다"
                );
                continue;
            }
            // 파일 검사는 지나고 읽는 명령에서 멈추므로 시계는 읽은 뒤다.
            let out = read_log(sh, home.path(), 1);
            assert_eq!(
                log_step(&out),
                ["lend st=fail n=0 t=1700000300"],
                "{sh}: {out}"
            );
        }
    }

    // 상태 폴더나 그 윗폴더에 들어갈 수 없으면 기록이 있는지 알 수 없다. 없음(none)이 아니라 못 읽음(fail)이어야 한다.
    // 없음으로 답하면 읽는 쪽이 기록이 없는 장비로 여겨, 올리다 끊긴 일을 알리지 못한다.
    #[test]
    fn a_state_folder_that_cannot_be_entered_is_unread_not_absent() {
        let (start, end) = demo_log_pair();
        for sh in shells() {
            for folder in [".local", ".local/state", ".local/state/system-ops"] {
                // 000은 아무 권한도 없는 것이고, 600은 읽기와 쓰기만 있고 들어갈 수는 없는 것이다.
                for mode in [0o000, 0o600] {
                    let note = format!("{sh} {folder} {mode:o}");
                    let home = home_with(ONLY_BIN);
                    let log = state_dir(home.path()).join("updates.log");
                    std::fs::write(&log, format!("{start}\n{end}\n")).unwrap();
                    let locked = home.path().join(folder);
                    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode))
                        .unwrap();
                    let _restore = Restore(locked.clone(), 0o700);
                    if std::fs::read(&log).is_ok() {
                        eprintln!(
                            "{note}: 권한을 넘어 들어가는 계정(root)이라 들어갈 수 없는 폴더는 보지 않습니다"
                        );
                        continue;
                    }
                    let out = read_log(sh, home.path(), 0);
                    assert_eq!(log_step(&out), ["lend st=fail n=0 t=-"], "{note}: {out}");
                }
            }
        }
    }

    // 기록의 줄은 믿지 않는 글이다. 무엇이 적혀 있어도 걸음은 그 글을 명령으로 돌리지 않고 바이트 그대로 16진으로 싸 보낸다.
    #[test]
    fn lines_with_quotes_dollars_backticks_and_control_bytes_run_nothing() {
        // 기록에 적힌 줄과 답에 올 바이트가 같은 줄이다.
        fn same(line: &[u8]) -> (Vec<u8>, Vec<u8>) {
            (line.to_vec(), line.to_vec())
        }
        let fake_end = format!("FQ1 {NONCE} end n=9");
        // 줄바꿈과 0 바이트를 뺀 모든 바이트(1부터 255까지)가 한 번씩 든 줄이다. 글이 아닌 바이트도 그대로 와야 한다.
        let every_byte: Vec<u8> = (1..=255u8).filter(|b| *b != b'\n').collect();
        assert_eq!(every_byte.len(), 254);
        // (기록에 적힌 줄, 답에 올 바이트)다. 0 바이트만 빠지고 나머지는 그대로다.
        let lines = [
            same(b"$(touch \"$HOME/fq-pwned\")"),
            same(b"`touch \"$HOME/fq-pwned\"`"),
            same(b"'; touch \"$HOME/fq-pwned\"; '"),
            same(b"\"; exit 9; \""),
            same(b"demo line\\"),
            same(b"-n"),
            same(b"demo\x1b[31m red\r\tend"),
            (b"demo\0nul\0".to_vec(), b"demonul".to_vec()),
            same(fake_end.as_bytes()),
            same(b"*"),
            same(b"/*"),
            same(b"%s%d%%"),
            same(b"\\n\\t\\101"),
            same(b" \t demo \t "),
            same(b"demo  two"),
            same(&every_byte),
        ];
        let mut file = Vec::new();
        for (written, _) in &lines {
            file.extend_from_slice(written);
            file.push(b'\n');
        }
        let mut want: Vec<String> = lines
            .iter()
            .enumerate()
            .map(|(i, (_, sent))| format!("ulog i={i} l={}", hex_bytes(sent)))
            .collect();
        want.push("lend st=ok n=16 t=1700000300".to_string());
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let log = state_dir(home.path()).join("updates.log");
            std::fs::write(&log, &file).unwrap();
            let out = read_log(sh, home.path(), 1);
            assert_eq!(log_step(&out), want, "{sh}: {out}");
            assert!(!home.path().join("fq-pwned").exists(), "{sh}");
            // end 기록은 하나이고 진짜 것이다. 기록에 적힌 가짜 end 줄은 16진으로 싸여 레코드가 되지 못한다.
            assert!(stray_lines(&out).is_empty(), "{sh}: {out}");
            let ends: Vec<String> = records(&out)
                .into_iter()
                .filter(|rec| rec.starts_with("end "))
                .collect();
            assert_eq!(ends, ["end n=0"], "{sh}: {out}");
        }
    }

    // 끝 표시 줄은 이번 nonce의 것만 끝으로 읽는다. 다른 nonce로 그 꼴을 흉내 낸 기록의 줄은 여느 줄이다.
    // 흉내 낸 줄에서 읽기를 멈추면 기록의 뒤가 잘리고도 읽음(ok)으로 답한다.
    #[test]
    fn a_log_line_that_imitates_the_trailer_with_another_nonce_is_just_a_line() {
        let (start, _) = demo_log_pair();
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let log = state_dir(home.path()).join("updates.log");
            std::fs::write(&log, format!("FQSdeadbeef 0.\n{start}\n")).unwrap();
            let out = read_log(sh, home.path(), 1);
            assert_eq!(
                log_step(&out),
                [
                    format!("ulog i=0 l={}", hex_of("FQSdeadbeef 0.")),
                    format!("ulog i=1 l={}", hex_of(&start)),
                    "lend st=ok n=2 t=1700000300".to_string(),
                ],
                "{sh}: {out}"
            );
        }
    }

    // 이번 nonce의 끝 표시 줄을 만나면 손에 든 한 줄을 버리고, 그 뒤에 온 글은 읽기만 하고 보내지 않는다.
    // 기록의 줄이 이번 nonce의 끝 표시 줄과 같으면 그 줄에서 끝난 것으로 읽는다. 기록은 그 계정의 파일이다.
    #[test]
    fn text_after_a_trailer_line_of_this_run_is_thrown_away() {
        let (start, end) = demo_log_pair();
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let log = state_dir(home.path()).join("updates.log");
            std::fs::write(&log, format!("{start}\n{end}\nFQS{NONCE} 0.\n{start}\n")).unwrap();
            let out = read_log(sh, home.path(), 1);
            assert_eq!(
                log_step(&out),
                [
                    format!("ulog i=0 l={}", hex_of(&start)),
                    "lend st=ok n=1 t=1700000300".to_string(),
                ],
                "{sh}: {out}"
            );
        }
    }

    // 읽는 명령이 제한 시간 안에 끝나지 않으면 끊기고, 걸음은 timeout으로 끝난다. 보낸 줄은 없고 시계는 읽은 뒤다.
    // 읽는 명령의 자리에 끝나지 않는 가짜를 두고 두 셸과 시간을 재는 두 갈래(perl과 셸만)에서 돌린다.
    // 가짜는 exec로 제 자리에서 멈춘다. 딸린 프로세스가 남으면 셸만의 갈래에서 그것이 끝날 때까지 파이프를 쥔다.
    #[test]
    fn a_read_that_hangs_ends_as_timeout_at_the_limit() {
        let (start, end) = demo_log_pair();
        let limits = Limits {
            uplog: 1,
            ..Limits::default()
        };
        let built = build_script(NONCE, &asking_log(&[]), &limits).text;
        assert_eq!(built.matches("/usr/bin/tail").count(), 1);
        for sh in shells() {
            for plain in [false, true] {
                let home = home_with(ONLY_BIN);
                let log = state_dir(home.path()).join("updates.log");
                std::fs::write(&log, format!("{start}\n{end}\n")).unwrap();
                // 가짜와 가짜 시계는 임시 홈 밖에 둔다.
                let side = TempDir::new().unwrap();
                let hang = side.path().join("demo-hang");
                write_program(&hang, "exec /bin/sleep 30");
                let clock = fake_clock(side.path(), &["1700000300"]);
                let text = built.replace("/usr/bin/tail", &format!("'{}'", hang.display()));
                let text = if plain { with_plain_limit(&text) } else { text };
                let out = run_script(sh, home.path(), &with_log_clock(&text, &clock), &[]);
                assert_eq!(
                    log_step(&out),
                    ["lend st=timeout n=0 t=1700000300"],
                    "{sh} plain={plain}: {out}"
                );
                assert_eq!(clock_reads(&clock), 1, "{sh} plain={plain}");
            }
        }
    }

    // 시계의 답이 때로 읽히지 않으면 기록을 읽지 않고 noclock으로 끝난다. 때 없이는 읽는 쪽이 끊긴 올리기를 가를 수 없다.
    #[test]
    fn a_clock_that_cannot_be_read_says_noclock() {
        let (start, end) = demo_log_pair();
        // 글자, 빈 답(아무것도 찍지 않고 1로 끝남), 0으로 시작하는 수, 숫자 열여섯 자다.
        let cases: [&[&str]; 4] = [&["abc"], &[], &["0123"], &["1700000300000000"]];
        assert_eq!(cases[3][0].len(), 16);
        for sh in shells() {
            for answers in cases {
                let home = home_with(ONLY_BIN);
                let log = state_dir(home.path()).join("updates.log");
                std::fs::write(&log, format!("{start}\n{end}\n")).unwrap();
                let out = read_log_under(sh, home.path(), answers, 1, false);
                assert_eq!(
                    log_step(&out),
                    ["lend st=noclock n=0 t=-"],
                    "{sh} {answers:?}: {out}"
                );
            }
        }
    }

    // 홈이 절대 경로가 아니면 기록의 경로가 작업 폴더에 따라 달라진다. 그런 경로의 기록은 읽지 않는다.
    #[test]
    fn a_home_that_is_not_absolute_reads_nothing() {
        let (start, end) = demo_log_pair();
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            // 읽는 글은 처음에 홈으로 들어가므로(cd "$HOME"), 상대 경로인 홈은 작업 폴더에서 한 번, 들어간 뒤에 또 한 번 풀린다.
            // 어느 쪽으로 풀려도 바른 기록이 있게 두 자리에 모두 둔다. 걸음이 홈의 꼴을 보지 않으면 뒤의 것이 읽힌다.
            for rel in ["demo-rel", "demo-rel/demo-rel"] {
                let log = state_dir(&home.path().join(rel)).join("updates.log");
                std::fs::write(&log, format!("{start}\n{end}\n")).unwrap();
            }
            let side = TempDir::new().unwrap();
            let clock = fake_clock(side.path(), &["1700000300"]);
            let built = build_script(NONCE, &asking_log(&[]), &Limits::default()).text;
            let text = with_log_clock(&built, &clock);
            let out = run_script(sh, home.path(), &text, &[("HOME", "demo-rel")]);
            assert_eq!(log_step(&out), ["lend st=fail n=0 t=-"], "{sh}: {out}");
            assert_eq!(clock_reads(&clock), 0, "{sh}");
            assert!(!out.contains(&hex_of(&start)), "{sh}: {out}");
        }
    }

    // 걸음은 읽기만 한다. 기록도, 상태 폴더도, 홈의 다른 곳도 그대로다.
    #[test]
    fn the_log_step_changes_nothing_on_the_device() {
        let (start, end) = demo_log_pair();
        let bytes = format!("{start}\n{end}\n{start}\n");
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let dir = state_dir(home.path());
            let log = dir.join("updates.log");
            std::fs::write(&log, &bytes).unwrap();
            // 가짜 시계는 불린 수를 제 곁에 적으므로 홈 밖에 둔다(read_log가 그렇게 한다). 홈에 쓰는 것은 걸음뿐이어야 한다.
            let before = (
                std::fs::read(&log).unwrap(),
                std::fs::metadata(&log).unwrap().modified().unwrap(),
                stamps(&dir),
                marker_files(home.path()),
                stamps(home.path()),
            );
            let out = read_log(sh, home.path(), 1);
            let recs = log_step(&out);
            assert_eq!(recs.len(), 4, "{sh}: {recs:?}");
            assert_eq!(recs[3], "lend st=ok n=3 t=1700000300", "{sh}");
            let after = (
                std::fs::read(&log).unwrap(),
                std::fs::metadata(&log).unwrap().modified().unwrap(),
                stamps(&dir),
                marker_files(home.path()),
                stamps(home.path()),
            );
            assert_eq!(after.0, before.0, "{sh}: 기록의 바이트");
            assert_eq!(after.1, before.1, "{sh}: 기록의 고친 때");
            assert_eq!(after.2, before.2, "{sh}: 상태 폴더의 목록");
            assert_eq!(after.3, before.3, "{sh}: 홈의 표시 파일");
            // 홈 아래 모든 것의 이름, 크기, 고친 때도 그대로다. 폴더의 고친 때가 그대로면 파일을 만들었다 지운 일도 없었다.
            assert_eq!(after.4, before.4, "{sh}: 홈 아래의 이름, 크기, 고친 때");
            assert_eq!(after.0, bytes.as_bytes(), "{sh}");
        }
    }

    // perl이 없는 장비의 갈래(셸만으로 시간을 잰다)에서도 같은 줄이 온다.
    #[test]
    fn the_plain_limiter_reads_the_same_lines() {
        let (start, end) = demo_log_pair();
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let log = state_dir(home.path()).join("updates.log");
            std::fs::write(&log, format!("{start}\n{end}\n")).unwrap();
            let out = read_log_under(sh, home.path(), &["1700000300"], 1, true);
            assert_eq!(
                log_step(&out),
                [
                    format!("ulog i=0 l={}", hex_of(&start)),
                    format!("ulog i=1 l={}", hex_of(&end)),
                    "lend st=ok n=2 t=1700000300".to_string(),
                ],
                "{sh}: {out}"
            );
        }
    }

    // 걸음은 떠 있는 것을 읽는 걸음 뒤, 끝 기록(end) 앞에서 돈다.
    // 앞의 걸음이 몸을 끝까지 돌고(git의 환경을 내보내고 IFS와 set -f를 바꿨다 되돌림) 난 뒤에도 같은 줄이 온다.
    // 가짜 docker는 폴더 라벨이 있는 컨테이너 하나를 알고, 홈의 PATH에 git이 없어 그 폴더는 nogit으로 끝난다.
    #[test]
    fn the_log_step_runs_after_deploy_and_before_the_end() {
        let (start, end) = demo_log_pair();
        let web = FakeContainer {
            folder: DEMO_BLOG.to_string(),
            ..demo_container(0)
        };
        for sh in shells() {
            let home = home_with(ONLY_BIN);
            let log = state_dir(home.path()).join("updates.log");
            std::fs::write(&log, format!("{start}\n{end}\n")).unwrap();
            let docker = docker_with(&home.path().join("bin"), std::slice::from_ref(&web));
            let asks = DeviceAsks {
                uplog: true,
                ..asking(&["demo-ok"])
            };
            let text = build_script(NONCE, &asks, &Limits::default()).text;
            let recs = only_records(&run_script(sh, home.path(), &text, &[]));
            let kinds: Vec<&str> = recs
                .iter()
                .map(|rec| rec.split(' ').next().unwrap())
                .collect();
            assert_eq!(
                kinds,
                [
                    "hello", "path", "item", "ctr", "repo", "dend", "ulog", "ulog", "lend", "end"
                ],
                "{sh}: {recs:?}"
            );
            assert_eq!(
                recs[3..6],
                [
                    ctr_of(&web.line(), ""),
                    repo_of(DEMO_BLOG, "nogit"),
                    "dend st=ok c=1 r=1".to_string(),
                ],
                "{sh}"
            );
            assert_two_calls(&docker, home.path(), &[web.id.as_str()], sh);
            assert_eq!(
                recs[6..8],
                [
                    format!("ulog i=0 l={}", hex_of(&start)),
                    format!("ulog i=1 l={}", hex_of(&end)),
                ],
                "{sh}"
            );
            // 시계는 진짜라 값은 그때그때 다르다. 숫자만으로 된 때인지만 본다.
            let Some(clock) = recs[8].strip_prefix("lend st=ok n=2 t=") else {
                panic!("{sh}: {recs:?}");
            };
            assert!(
                clock.len() == 10 && clock.bytes().all(|b| b.is_ascii_digit()),
                "{sh}: {recs:?}"
            );
            assert_eq!(recs[9], "end n=1", "{sh}");
        }
    }

    #[test]
    fn the_fake_docker_takes_only_two_shapes_and_logs_every_call() {
        let dir = TempDir::new().unwrap();
        let docker = fake_docker(
            dir.path(),
            &says("demo-ps\n", "", 0),
            &says("demo-inspect\n", "", 3),
        );
        assert!(calls(&docker).is_empty());
        // 인자, 종료 코드, 표준 출력, 가짜가 적는 줄입니다.
        let cases: [(&[&str], i32, &str, &str); 8] = [
            (
                &["ps", "-aq", "--no-trunc"],
                0,
                "demo-ps\n",
                "3:[ps][-aq][--no-trunc] stdin=eof path=/demo/path",
            ),
            (
                &[
                    "inspect",
                    "--type",
                    "container",
                    "--format",
                    "demo-format",
                    "demo-id",
                ],
                3,
                "demo-inspect\n",
                "6:[inspect][--type][container][--format][demo-format][demo-id] stdin=eof path=/demo/path",
            ),
            (&["ps"], 64, "", "1:[ps] stdin=eof path=/demo/path"),
            (
                &["ps", "-a", "-q", "--no-trunc"],
                64,
                "",
                "4:[ps][-a][-q][--no-trunc] stdin=eof path=/demo/path",
            ),
            (
                &["ps", "-aq", "--no-trunc", "x"],
                64,
                "",
                "4:[ps][-aq][--no-trunc][x] stdin=eof path=/demo/path",
            ),
            (
                &["logs", "demo"],
                64,
                "",
                "2:[logs][demo] stdin=eof path=/demo/path",
            ),
            (
                &["inspect", "--type", "container", "--format", "demo-format"],
                64,
                "",
                "5:[inspect][--type][container][--format][demo-format] stdin=eof path=/demo/path",
            ),
            (&[], 64, "", "0: stdin=eof path=/demo/path"),
        ];
        for (args, code, out, _) in &cases {
            let output = Command::new(&docker)
                .args(*args)
                .env("PATH", "/demo/path")
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(*code), "{args:?}");
            assert_eq!(String::from_utf8_lossy(&output.stdout), *out, "{args:?}");
        }
        let want: Vec<&str> = cases.iter().map(|(_, _, _, line)| *line).collect();
        assert_eq!(calls(&docker), want);
    }

    #[test]
    fn docker_with_prints_one_line_of_thirteen_words_for_each_id() {
        assert_eq!(format!("{}\n", demo_container(0).id), demo_ids(1));
        // 값을 모두 채운 것, 값마다 윗값보다 한 바이트 긴 것, 값마다 꼭 윗값인 것, 라벨이 없는 것입니다.
        let full = FakeContainer {
            health: "healthy".to_string(),
            restarts: 7,
            exit: -1,
            project: "demo-blog".to_string(),
            service: "web".to_string(),
            folder: "/srv/demo/demo-blog".to_string(),
            revision: "a".repeat(40),
            source: "https://example.com/demo/demo-blog".to_string(),
            ..demo_container(0)
        };
        let over = FakeContainer {
            name: format!("/{}", "n".repeat(129)),
            image: "i".repeat(513),
            state: "s".repeat(17),
            health: "h".repeat(17),
            project: "p".repeat(129),
            service: "v".repeat(129),
            folder: format!("/srv/demo/{}", "w".repeat(503)),
            revision: "r".repeat(65),
            source: "o".repeat(513),
            ..demo_container(1)
        };
        let edge = FakeContainer {
            name: format!("/{}", "n".repeat(128)),
            image: "i".repeat(512),
            state: "s".repeat(16),
            health: "h".repeat(16),
            project: "p".repeat(128),
            service: "v".repeat(128),
            folder: format!("/srv/demo/{}", "w".repeat(502)),
            revision: "r".repeat(64),
            source: "o".repeat(512),
            ..demo_container(2)
        };
        let bare = demo_container(3);
        let (full_id, over_id, edge_id, bare_id) = (
            full.id.clone(),
            over.id.clone(),
            edge.id.clone(),
            bare.id.clone(),
        );
        let (full_line, over_line, edge_line, bare_line) =
            (full.line(), over.line(), edge.line(), bare.line());
        assert_eq!(
            full_line,
            format!(
                "FQC {full_id} nm={} im={} st={} hl={} rc=7 ec=-1 pj={} sv={} wd={} rv={} so={}",
                hex_of("/demo-web-0"),
                hex_of("ghcr.io/demo/demo-blog:latest"),
                hex_of("running"),
                hex_of("healthy"),
                hex_of("demo-blog"),
                hex_of("web"),
                hex_of("/srv/demo/demo-blog"),
                hex_of(&"a".repeat(40)),
                hex_of("https://example.com/demo/demo-blog")
            )
        );
        assert_eq!(
            over_line,
            format!("FQC {over_id} nm=- im=- st=- hl=- rc=0 ec=0 pj=- sv=- wd=- rv=- so=-")
        );
        // 설계의 가장 긴 줄 4,187바이트에서 줄 바꿈 하나와 rc·ec의 열아홉 자리씩을 뺀 길이입니다.
        assert!(!edge_line.contains("=-"), "{edge_line}");
        assert_eq!(edge_line.len(), 4148);
        assert_eq!(
            bare_line,
            format!(
                "FQC {bare_id} nm={} im={} st={} hl= rc=0 ec=0 pj= sv= wd= rv= so=",
                hex_of("/demo-web-3"),
                hex_of("ghcr.io/demo/demo-blog:latest"),
                hex_of("running")
            )
        );
        for line in [&full_line, &over_line, &edge_line, &bare_line] {
            assert_eq!(line.split(' ').count(), 13, "{line}");
        }
        let dir = TempDir::new().unwrap();
        let docker = docker_with(dir.path(), &[full, over, edge, bare]);
        let run = |args: &[&str]| {
            let output = Command::new(&docker)
                .args(args)
                .env("PATH", "/demo/path")
                .stdin(Stdio::null())
                .output()
                .unwrap();
            (
                output.status.code(),
                String::from_utf8_lossy(&output.stdout).into_owned(),
            )
        };
        let inspect = ["inspect", "--type", "container", "--format", "demo-format"];
        // ps는 넣은 차례대로 ID를 한 줄에 하나씩 찍습니다.
        assert_eq!(
            run(&["ps", "-aq", "--no-trunc"]),
            (
                Some(0),
                format!("{full_id}\n{over_id}\n{edge_id}\n{bare_id}\n")
            )
        );
        // inspect는 받은 차례대로 찍습니다. 넣은 차례가 아닙니다.
        let mut args = inspect.to_vec();
        args.extend([bare_id.as_str(), full_id.as_str()]);
        assert_eq!(run(&args), (Some(0), format!("{bare_line}\n{full_line}\n")));
        // 모르는 ID를 만나면 거기서 1로 끝납니다.
        let unknown = "f".repeat(64);
        let mut args = inspect.to_vec();
        args.extend([full_id.as_str(), unknown.as_str(), over_id.as_str()]);
        assert_eq!(run(&args), (Some(1), format!("{full_line}\n")));
    }

    #[test]
    fn the_fake_git_refuses_another_prefix_and_logs_calls_and_environment() {
        assert_eq!(quoted("it's"), r"'it'\''s'");
        assert_eq!(
            git_call(Path::new("/demo"), DEMO_BLOG, &ASK_PREFIX),
            "8:[-C][/srv/demo/demo-blog][-c][core.fsmonitor=false][-c][safe.bareRepository=explicit][rev-parse][--show-prefix] stdin=eof path=/demo/bin"
        );
        // 작은따옴표와 끝의 줄 바꿈이 든 폴더입니다. 첫 명령은 작은따옴표가 든 글을 찍고 128로 끝나고, 커밋 명령은 빈 글로 둡니다.
        let odd = "/srv/demo/it's here\n";
        let dir = TempDir::new().unwrap();
        let git = git_with(
            dir.path(),
            &[
                demo_repo(DEMO_BLOG),
                FakeRepo {
                    prefix: git_says("", "fatal: demo 'quoted' text\n", 128),
                    head: String::new(),
                    ..demo_repo(odd)
                },
            ],
        );
        assert!(calls(&git).is_empty());
        assert!(envs(&git).is_empty());
        // 앞머리(폴더)는 인자 여섯입니다. 그 뒤에 나머지 인자를 잇습니다.
        let with = |folder: &'static str, rest: &[&'static str]| -> Vec<&'static str> {
            let mut args = vec![
                "-C",
                folder,
                "-c",
                "core.fsmonitor=false",
                "-c",
                "safe.bareRepository=explicit",
            ];
            args.extend_from_slice(rest);
            args
        };
        // 인자, 종료 코드, 표준 출력, 표준 오류입니다.
        let cases: Vec<(Vec<&str>, i32, String, String)> = vec![
            (
                with(DEMO_BLOG, &ASK_PREFIX),
                0,
                "\n".to_string(),
                String::new(),
            ),
            (
                with(DEMO_BLOG, &ASK_HEAD),
                0,
                format!("{}\n", "a".repeat(40)),
                String::new(),
            ),
            (
                with(DEMO_BLOG, &ASK_BRANCH),
                0,
                "main\n".to_string(),
                String::new(),
            ),
            (
                with(DEMO_BLOG, &ASK_REMOTES),
                1,
                String::new(),
                String::new(),
            ),
            (
                with(odd, &ASK_PREFIX),
                128,
                String::new(),
                "fatal: demo 'quoted' text\n".to_string(),
            ),
            (with(odd, &ASK_HEAD), 64, String::new(), String::new()),
            (
                with("/srv/demo/demo-other", &ASK_PREFIX),
                64,
                String::new(),
                String::new(),
            ),
            (
                with(DEMO_BLOG, &["rev-parse --show-prefix"]),
                64,
                String::new(),
                String::new(),
            ),
            (
                with(DEMO_BLOG, &["rev-parse", "--show-toplevel"]),
                64,
                String::new(),
                String::new(),
            ),
            (
                with(DEMO_BLOG, &["status", "--porcelain"]),
                64,
                String::new(),
                String::new(),
            ),
            (
                vec!["-C", DEMO_BLOG, "rev-parse", "--show-prefix"],
                64,
                String::new(),
                String::new(),
            ),
            (
                vec![
                    "-C",
                    DEMO_BLOG,
                    "-c",
                    "core.fsmonitor=false",
                    "-c",
                    "safe.directory=*",
                    "rev-parse",
                    "--show-prefix",
                ],
                64,
                String::new(),
                String::new(),
            ),
            (
                vec!["rev-parse", "--show-prefix"],
                64,
                String::new(),
                String::new(),
            ),
            (vec![], 64, String::new(), String::new()),
        ];
        for (args, code, out, err) in &cases {
            let output = Command::new(&git)
                .args(args)
                .env_clear()
                .env("PATH", "/demo/bin")
                .env("GIT_DEMO", "1")
                .env("LC_ALL", "C")
                .env("DEMO_OTHER", "x")
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(*code), "{args:?}");
            assert_eq!(String::from_utf8_lossy(&output.stdout), *out, "{args:?}");
            assert_eq!(String::from_utf8_lossy(&output.stderr), *err, "{args:?}");
        }
        // ① 부른 차례대로의 열네 줄입니다. odd의 두 부름은 폴더의 줄 바꿈 때문에 파일에서 두 줄에 걸쳐, 파일의 글로 견줍니다.
        let demo = Path::new("/demo");
        let mut logged = vec![
            git_call(demo, DEMO_BLOG, &ASK_PREFIX),
            git_call(demo, DEMO_BLOG, &ASK_HEAD),
            git_call(demo, DEMO_BLOG, &ASK_BRANCH),
            git_call(demo, DEMO_BLOG, &ASK_REMOTES),
            git_call(demo, odd, &ASK_PREFIX),
            git_call(demo, odd, &ASK_HEAD),
            git_call(demo, "/srv/demo/demo-other", &ASK_PREFIX),
            git_call(demo, DEMO_BLOG, &["rev-parse --show-prefix"]),
            git_call(demo, DEMO_BLOG, &["rev-parse", "--show-toplevel"]),
            git_call(demo, DEMO_BLOG, &["status", "--porcelain"]),
        ];
        logged.extend(
            [
                "4:[-C][/srv/demo/demo-blog][rev-parse][--show-prefix] stdin=eof path=/demo/bin",
                "8:[-C][/srv/demo/demo-blog][-c][core.fsmonitor=false][-c][safe.directory=*][rev-parse][--show-prefix] stdin=eof path=/demo/bin",
                "2:[rev-parse][--show-prefix] stdin=eof path=/demo/bin",
                "0: stdin=eof path=/demo/bin",
            ]
            .map(str::to_string),
        );
        let want: String = logged.iter().map(|line| format!("{line}\n")).collect();
        assert_eq!(
            std::fs::read_to_string(format!("{}.calls", git.display())).unwrap(),
            want
        );
        // ② 부름마다 GIT_으로 시작하는 것과 LC_ALL만 이름 차례로 적습니다. DEMO_OTHER는 없습니다.
        assert_eq!(envs(&git), ["GIT_DEMO=1\nLC_ALL=C"; 14]);
        // ③ 가짜가 둔 파일은 제 몸과 적는 파일 둘뿐입니다.
        let mut names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["git", "git.calls", "git.env"]);
    }

    // 껍데기 스크립트의 제 규칙입니다. 꼭 두 줄이고, 링크가 아니며, PATH가 그 폴더 하나뿐이어도 진짜 git을 돌리고,
    // drop에 적은 변수는 git까지 가지 않습니다.
    #[test]
    fn the_git_wrapper_is_a_two_line_shell_that_runs_the_real_git() {
        let home = home_with(ONLY_BIN);
        let bin = home.path().join("bin");
        let real = git_on_path();
        assert!(real.is_absolute() && real.is_file(), "{real:?}");
        let tail = format!(
            "GIT_CONFIG_GLOBAL=/dev/null; GIT_CONFIG_NOSYSTEM=1; \
             export GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM; exec {} \"$@\"\n",
            quoted(&real.display().to_string())
        );
        let git = real_git(&bin, &[]);
        assert_eq!(git, bin.join("git"));
        let meta = std::fs::symlink_metadata(&git).unwrap();
        assert!(meta.is_file(), "링크입니다");
        let text = std::fs::read_to_string(&git).unwrap();
        assert_eq!(text, format!("#!/bin/sh\n{tail}"));
        let (code, out, err) = ask_git(home.path(), &[], &["--version"]);
        assert_eq!(code, 0, "{err}");
        assert!(out.starts_with("git version "), "{out}");
        // 지우지 않은 변수는 git까지 갑니다. 짝 없는 이 변수를 받은 git은 128로 멈춥니다.
        let repo = home.path().join("repos").join("blog");
        std::fs::create_dir_all(&repo).unwrap();
        git_cmd(&repo, &["init", "-q"]);
        let folder = repo.display().to_string();
        let args = ["-C", folder.as_str(), "rev-parse", "--show-prefix"];
        let stray = [("GIT_CONFIG_COUNT", "1")];
        let (code, out, _) = ask_git(home.path(), &stray, &args);
        assert_eq!((code, out.as_str()), (128, ""));
        // drop에 적으면 껍데기 스크립트가 지우고 부릅니다. 저장소의 맨 위에서는 빈 줄 하나가 답입니다.
        real_git(&bin, &["GIT_CONFIG_COUNT"]);
        let text = std::fs::read_to_string(&git).unwrap();
        assert_eq!(text, format!("#!/bin/sh\nunset GIT_CONFIG_COUNT; {tail}"));
        let (code, out, err) = ask_git(home.path(), &stray, &args);
        assert_eq!((code, out.as_str()), (0, "\n"), "{err}");
    }

    #[test]
    fn stray_lines_are_the_lines_that_are_not_records_of_this_nonce() {
        let other = "0".repeat(32);
        let raw = "remote.origin.url git@example.com:demo/demo-blog.git";
        let out = format!(
            "FQ1 {NONCE} hello v=1 ok=1\nFQ1 {NONCE} end n=0\n\n{raw}\nFQ1 {other} end n=0\n"
        );
        assert_eq!(
            stray_lines(&out),
            [raw.to_string(), format!("FQ1 {other} end n=0")]
        );
        let clean = format!("FQ1 {NONCE} hello v=1 ok=1\nFQ1 {NONCE} end n=0\n\n");
        assert!(stray_lines(&clean).is_empty());
        assert_eq!(only_records(&clean), ["hello v=1 ok=1", "end n=0"]);
    }

    #[test]
    fn a_start_file_that_hangs_before_the_path_line_fails_the_path() {
        // 대화형 셸은 TERM을 무시하므로 KILL이 아니면 제한 뒤에도 PATH 줄을 찍습니다.
        assert_path_fails(&format!("sleep 30\n{ADD_BIN}"));
    }

    #[test]
    fn a_path_line_printed_before_the_limit_is_still_a_failure() {
        // PATH 줄을 찍은 뒤 끝나지 않는 셸입니다. 제한에 걸렸으면 찍힌 줄도 쓰지 않습니다.
        assert_path_fails(&format!("{ADD_BIN}trap 'sleep 30' EXIT\n"));
    }

    #[test]
    fn a_value_without_an_absolute_folder_fails_the_path() {
        assert_path_fails("PATH=demo-rel/bin:other\nexport PATH\n");
    }

    #[test]
    fn fake_markers_in_a_start_file_are_not_taken() {
        let z = "0".repeat(32);
        assert_path_ok(&format!(
            "echo 'FQA{z}/opt/demo-evil/binFQZ{z}'\necho 'FQS{z} 0'\necho 'FQ1 {z} item i=0 st=absent'\necho 'FQ1 {z} end n=99'\n{ADD_BIN}"
        ));
    }

    #[test]
    fn a_start_file_with_a_banner_and_a_read_still_gives_the_path() {
        // 입력이 /dev/null이라 read는 곧바로 지나갑니다.
        assert_path_ok(&format!(
            "echo 'demo banner'\nprintf '\\033[1;32mready\\033[0m\\n'\nread answer\n{ADD_BIN}echo 'after the path'\n"
        ));
        // 다른 셸로 넘어가면 PATH 줄이 없습니다.
        assert_path_fails(&format!("{ADD_BIN}exec /bin/sh\n"));
    }

    // 찍는 매크로 다섯의 이름입니다.
    const PRINTING: [&str; 5] = ["println!", "eprintln!", "print!", "eprint!", "dbg!"];

    // 파일의 글에서 시험 모듈 앞의 제품 코드만 돌려줍니다. 줄 전체가 `#[cfg(test)]`이고 바로 다음 줄이
    // `mod tests`나 `pub(crate) mod tests`나 `pub(super) mod tests`로 시작하면 거기서부터 파일 끝까지가 시험입니다. 그런 곳이 없으면 글 전체입니다.
    fn product_part(text: &str) -> &str {
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let mut at = 0;
        for pair in lines.windows(2) {
            let opens_tests = pair[1].starts_with("mod tests")
                || pair[1].starts_with("pub(crate) mod tests")
                || pair[1].starts_with("pub(super) mod tests");
            if pair[0] == "#[cfg(test)]\n" && opens_tests {
                return &text[..at];
            }
            at += pair[0].len();
        }
        text
    }

    // 찍는 매크로의 이름이 든 줄을 `<파일>:<줄 번호>`로 모읍니다. 글자를 그대로 찾으므로 주석과 문자열 안의 이름도 잡습니다.
    // 이름 하나가 다른 이름 안에 들어 있어도 한 줄은 한 번만 적습니다.
    fn printing_lines(file: &str, text: &str) -> Vec<String> {
        text.lines()
            .enumerate()
            .filter(|(_, line)| PRINTING.iter().any(|name| line.contains(*name)))
            .map(|(i, _)| format!("{file}:{}", i + 1))
            .collect()
    }

    // 보는 곳 하나의 .rs 파일들입니다. place는 저장소 뿌리에서 본 경로입니다.
    // 파일이면 그 파일 하나이고, 폴더면 바로 아래의 .rs 파일 모두입니다(이름 차례). 폴더 안의 폴더는 내려가 보지 않고 멈춥니다.
    fn rs_files(place: &str) -> Vec<std::path::PathBuf> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(place);
        if path.is_file() {
            return vec![path];
        }
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&path).expect(place) {
            let file = entry.unwrap().path();
            assert!(!file.is_dir(), "{}: 폴더는 보지 않습니다", file.display());
            if file.extension().is_some_and(|ext| ext == "rs") {
                files.push(file);
            }
        }
        files.sort();
        files
    }

    // 서버의 답이 지나가는 코드는 시험 모듈 밖에서 찍는 매크로를 쓰지 않습니다. 날것의 답이 터미널로 새는 길을 막는 정적 시험입니다.
    // 서버의 글이 지나가는 파일이나 폴더가 새로 생기면 그 커밋이 아래 목록(watched)에 더합니다.
    // 글자를 그대로 찾으므로, 보는 곳의 시험 모듈 밖에는 주석에도 그 이름들을 적지 않습니다.
    #[test]
    fn server_answer_code_has_no_printing_macro() {
        // 보는 곳입니다. 저장소 뿌리에서 본 폴더나 파일을 적습니다.
        let watched = [
            "src/reach",
            "src/copy",
            "src/report/deploy.rs",
            "src/deploy",
            "src/rules/deploy.rs",
        ];

        // 1. 경계. 글자로 적은 본보기 셋에서 product_part는 경계 앞만 돌려줍니다.
        for sample in [
            "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn b() {}\n}\n",
            "fn a() {}\n#[cfg(test)]\npub(crate) mod tests {\n    fn b() {}\n}\n",
            "fn a() {}\n#[cfg(test)]\npub(super) mod tests {\n    fn b() {}\n}\n",
        ] {
            assert_eq!(product_part(sample), "fn a() {}\n", "{sample}");
        }
        // 경계가 아닌 꼴 셋은 글 전체가 제품 코드입니다: 들여 쓴 것, 다음 줄이 시험 모듈이 아닌 것, 모듈의 이름이 다른 것.
        for whole in [
            "mod a {\n    #[cfg(test)]\n    mod tests {}\n}\n",
            "#[cfg(test)]\nfn only_in_tests() {}\n",
            "#[cfg(test)]\npub(crate) mod testkit;\n",
        ] {
            assert_eq!(product_part(whole), whole);
        }

        // 2. 검사 함수. 지어낸 글에서 이름 다섯을 저마다 그 줄에서 한 번씩 잡고, 주석 줄의 이름도 잡습니다.
        for name in PRINTING {
            let made_up = format!("fn a() {{\n    {name}(\"x\");\n}}\n");
            assert_eq!(printing_lines("a.rs", &made_up), ["a.rs:2"], "{name}");
        }
        let commented = "fn a() {}\n// dbg!(x)를 지웠습니다\n";
        assert_eq!(printing_lines("a.rs", commented), ["a.rs:2"]);
        // 느낌표가 붙지 않은 같은 글자는 매크로가 아닙니다.
        assert!(printing_lines("a.rs", "fn println() {}\nlet print = 1;\n").is_empty());

        // 3. 파일. 보는 곳의 .rs 파일마다 시험 모듈 앞의 제품 코드에 그 이름이 없습니다.
        assert_eq!(rs_files("src/reach/script.rs").len(), 1);
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut found = Vec::new();
        let mut in_tests = 0;
        for place in watched {
            for file in rs_files(place) {
                let name = file.strip_prefix(root).unwrap().display().to_string();
                let text = std::fs::read_to_string(&file).unwrap();
                let product = product_part(&text);
                // 제품 코드가 빈 파일은 찾을 글이 없어 늘 지나갑니다. 경계를 잘못 잡아 파일을 통째로 시험으로 본 것도 여기서 걸립니다.
                assert!(
                    !product.trim().is_empty(),
                    "{name}: 제품 코드가 비어 있습니다"
                );
                // 그런 경계는 파일마다 많아야 하나입니다. 첫 경계의 줄을 떼고 남은 글을 다시 잘라도 그대로여야 합니다.
                let rest = &text[product.len()..];
                let rest = rest.strip_prefix("#[cfg(test)]\n").unwrap_or(rest);
                assert!(product_part(rest) == rest, "{name}: 경계가 둘입니다");
                found.extend(printing_lines(&name, product));
                in_tests += printing_lines(&name, rest).len();
            }
        }
        assert_eq!(found, Vec::<String>::new());
        // 있는 것: 같은 파일들의 시험 모듈에는 그 이름이 있습니다(바로 이 시험의 글도 그렇습니다).
        // 파일을 하나도 읽지 못했거나 검사 함수가 아무것도 잡지 못하면 여기서 걸립니다.
        assert!(in_tests > 0, "시험 모듈에서 그 이름을 찾지 못했습니다");
    }
}
