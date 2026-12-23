// 스크립트의 답을 프로그램 줄마다 결과 하나로 바꿉니다. 프로세스와 파일 시스템을 보지 않습니다.

use super::answer::{Answer, Hello, ItemRecord, Mix};
use super::classify::classify;
use super::deploy::interpret_deploy;
use super::script::item_line;
use super::uplog::interpret_uplog;
use super::{
    DeviceAnswer, DeviceAsks, Place, ProgramAsk, ProgramOutcome, ProgramRead, unsafe_to_show,
};
use crate::collect::device::parse_version;
use crate::report::{Install, OtherCopy, ProgramProblem, ShellPath};

// 줄마다 담는 다른 사본의 수입니다.
pub const MAX_OTHERS: usize = 8;
// 이보다 긴 경로 값은 모름으로 봅니다.
const MAX_PATH_BYTES: usize = 512;
// 스크립트가 담는 stdout의 끝입니다. 다 찼으면 출력을 끊어 생긴 상태 코드일 수 있어 보지 않습니다.
const STDOUT_CAP: usize = 4096;
// 스크립트가 담는 stderr의 끝입니다. 다 찬 뒤에 프로그램이 stderr에 더 쓰면 받는 쪽이 없어 SIGPIPE(141)로 끝납니다.
const STDERR_CAP: usize = 1024;

// 답을 풀이한 끝입니다. 장비를 읽지 못한 셋을 먼저 가리고, 그 밖은 줄마다 결과가 있는 읽음입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Interpreted {
    // hello가 없습니다.
    NoHello,
    // hello ok=0입니다.
    NotOk,
    // 보낸 줄이 하나 이상인데 item이 하나도 없습니다.
    NoItems,
    // 그 밖입니다. 보낸 줄이 0이어도 읽음입니다. 답은 담는 것이 없는 다른 갈래보다 훨씬 커서 상자에 담습니다.
    Read(Box<DeviceAnswer>),
}

// 답을 asks.programs의 줄마다 결과 하나로 바꿉니다. 답의 item 번호는 asks.programs 안의 차례입니다.
// 떠 있는 것을 물었으면(asks.deploy) 장비를 읽은 답에 그 답을 담습니다. 장비를 읽지 못한 세 갈래에는 담지 않습니다.
// 올리기의 기록도 같습니다. 물었으면(asks.uplog) 장비를 읽은 답에 그 답을 담습니다.
pub fn interpret(asks: &DeviceAsks, answer: &Answer) -> Interpreted {
    let (limiter, os, home, real_home) = match &answer.hello {
        None => return Interpreted::NoHello,
        Some(Hello::NotOk) => return Interpreted::NotOk,
        Some(Hello::Ok {
            limiter,
            os,
            home,
            real_home,
        }) => (*limiter, os, home, real_home),
    };
    // 스크립트를 만들 때와 같은 함수로 보낸 줄을 가립니다. 보내지 않은 번호에 온 item은 보지 않습니다.
    let sent: Vec<bool> = asks
        .programs
        .iter()
        .enumerate()
        .map(|(index, ask)| item_line(index, &ask.command).is_some())
        .collect();
    // 물었는데 item이 하나도 없으면 장비가 답하지 않은 것이라, 줄마다 끊김으로 적지 않고 장비째 가립니다.
    if sent.contains(&true) && answer.items.is_empty() {
        return Interpreted::NoItems;
    }
    // os는 경로가 아니라 다듬지 않습니다. 설치 방법을 가를 때 Darwin·Linux와 같은지만 봅니다.
    let os = String::from_utf8(os.clone()).unwrap_or_default();
    let home = clean_path(home);
    let real_home = clean_path(real_home);
    // path 레코드가 없으면 PATH를 읽었는지 모르므로 읽지 못한 것으로 봅니다.
    let shell_path = answer.path.unwrap_or(ShellPath::Failed);
    let lines = Lines {
        answer,
        os: &os,
        home: &home,
        real_home: &real_home,
        shell_path,
    };
    let programs = asks
        .programs
        .iter()
        .zip(sent)
        .enumerate()
        .map(|(index, (ask, sent))| ProgramRead {
            name: ask.name.clone(),
            outcome: lines.outcome(index, ask, sent),
        })
        .collect();
    Interpreted::Read(Box::new(DeviceAnswer {
        os,
        home,
        real_home,
        shell_path,
        limiter,
        programs,
        deploy: interpret_deploy(asks.deploy, &answer.deploy),
        uplog: interpret_uplog(asks.uplog, &answer.uplog),
    }))
}

// 답의 경로 값을 글로 바꿉니다. 잘못된 UTF-8, 그대로 보이면 안 되는 글자(unsafe_to_show), 512바이트 초과, `/`로 시작하지 않음이면 ""입니다.
// 경로는 보고서와 화면, 글 출력에 적히므로, 출력을 어지럽힐 수 있는 글자가 들었거나 그 장비의 절대 경로가 아닌 값은 모름으로 둡니다.
pub fn clean_path(raw: &[u8]) -> String {
    let Ok(text) = std::str::from_utf8(raw) else {
        return String::new();
    };
    if !text.starts_with('/') || text.len() > MAX_PATH_BYTES || text.chars().any(unsafe_to_show) {
        return String::new();
    }
    text.to_string()
}

// 줄의 결과를 정할 때 함께 보는 답과, 장비마다 한 번 다듬어 둔 값입니다.
struct Lines<'a> {
    answer: &'a Answer,
    os: &'a str,
    home: &'a str,
    real_home: &'a str,
    shell_path: ShellPath,
}

impl Lines<'_> {
    // 줄 하나의 결과입니다. 위부터 처음 맞는 갈래입니다.
    fn outcome(&self, index: usize, ask: &ProgramAsk, sent: bool) -> ProgramOutcome {
        if !sent {
            return not_read(ProgramProblem::BadCommand, None);
        }
        let Some(item) = self.answer.items.get(&index) else {
            return not_read(ProgramProblem::Cut, None);
        };
        match item {
            // 이름만 적은 명령은 셸의 PATH에서 찾습니다. PATH를 읽지 못했으면 찾지 못했다고 해서 없다고 할 수 없습니다.
            ItemRecord::Absent
                if !ask.command.contains('/') && self.shell_path != ShellPath::Ok =>
            {
                not_read(ProgramProblem::NoPath, None)
            }
            ItemRecord::Absent => ProgramOutcome::Absent,
            ItemRecord::NoAccess => not_read(ProgramProblem::NoAccess, None),
            ItemRecord::NoPath => not_read(ProgramProblem::NoPath, None),
            ItemRecord::NotExec { file, real } => not_read(
                ProgramProblem::NotExecutable,
                Some(self.place(index, file, real)),
            ),
            ItemRecord::Ran { file, real, mix } => {
                ran_outcome(mix.as_ref(), self.place(index, file, real))
            }
        }
    }

    // 찾은 파일의 자리입니다. 경로를 다듬고 설치 방법을 가른 뒤 그 줄의 다른 사본을 붙입니다.
    fn place(&self, index: usize, file: &[u8], real: &[u8]) -> Place {
        let (file, real) = clean_pair(file, real);
        let install = self.install(&file, real.as_deref());
        let others = self.others(index, real.as_deref().unwrap_or(file.as_str()));
        Place {
            file,
            real,
            install,
            others,
        }
    }

    // 그 줄의 다른 사본을 받은 차례대로 MAX_OTHERS개까지 담습니다.
    // 열쇠(실제 경로, 모르면 파일)가 고른 파일이나 앞의 사본과 같으면 같은 파일을 두 번 보이지 않게 버립니다.
    fn others(&self, index: usize, chosen: &str) -> Vec<OtherCopy> {
        let mut seen = vec![chosen.to_string()];
        let mut copies = Vec::new();
        for record in self.answer.others.get(&index).into_iter().flatten() {
            let (file, real) = clean_pair(&record.file, &record.real);
            // 화면이 다른 사본을 파일 경로로 보이므로, 파일을 모르는 사본은 버립니다.
            if file.is_empty() {
                continue;
            }
            let key = real.clone().unwrap_or_else(|| file.clone());
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            let install = self.install(&file, real.as_deref());
            copies.push(OtherCopy {
                file,
                real,
                install,
            });
            if copies.len() == MAX_OTHERS {
                break;
            }
        }
        copies
    }

    // 그 장비의 os와 홈 둘로 설치 방법을 가립니다.
    fn install(&self, file: &str, real: Option<&str>) -> Install {
        classify(self.os, self.home, self.real_home, file, real)
    }
}

// 실행한 줄의 결과입니다. 끝 상태(N)와 두 흐름으로 정합니다.
fn ran_outcome(mix: Option<&Mix>, place: Place) -> ProgramOutcome {
    // mix가 없거나 나뉘지 않으면 그 줄의 답이 끝까지 오지 않은 것입니다.
    let Some(mix) = mix else {
        return not_read(ProgramProblem::Cut, Some(place));
    };
    let Some(text) = version_text(mix) else {
        let (problem, exit_code) = match mix.code {
            124 => (ProgramProblem::Timeout, None),
            126 | 127 => (ProgramProblem::NotStarted, None),
            code => (ProgramProblem::Failed, Some(i32::from(code))),
        };
        return ProgramOutcome::Unread {
            problem,
            exit_code,
            place: Some(place),
        };
    };
    match parse_version(&text) {
        Some(version) => ProgramOutcome::Version { version, place },
        None => not_read(ProgramProblem::NoVersion, Some(place)),
    }
}

// 실행한 줄의 두 흐름에서 버전을 찾을 글입니다. 버전을 찾지 않는 끝(0이 아니고 윗값에 잘리지도 않음)이면 None입니다.
// 꼬리(collect::device::has_version_tail)도 이 글에서 봅니다.
pub(crate) fn version_text(mix: &Mix) -> Option<String> {
    // 출력을 끊어 생겼을 수 있는 상태는 보지 않고 stdout에서만 버전을 찾습니다. stdout이 다 찼으면 어느 상태든 그렇고,
    // stderr가 다 찼으면 SIGPIPE로 끝난 상태(141)만 그렇습니다.
    // 124는 출력을 끊어 생기는 상태가 아니라 제한 시간에 걸린 것이라 이 갈래에 넣지 않습니다.
    let cut_by_cap = (mix.stdout.len() >= STDOUT_CAP && mix.code != 124)
        || (mix.stderr.len() >= STDERR_CAP && mix.code == 141);
    if cut_by_cap {
        Some(String::from_utf8_lossy(&mix.stdout).into_owned())
    } else if mix.code == 0 {
        // 버전을 stderr에 찍는 프로그램도 있어 둘을 이어 봅니다.
        Some(format!(
            "{}\n{}",
            String::from_utf8_lossy(&mix.stdout),
            String::from_utf8_lossy(&mix.stderr)
        ))
    } else {
        None
    }
}

// 종료 코드 없이 읽지 못함입니다. 종료 코드는 Failed에만 붙습니다.
fn not_read(problem: ProgramProblem, place: Option<Place>) -> ProgramOutcome {
    ProgramOutcome::Unread {
        problem,
        exit_code: None,
        place,
    }
}

// 파일과 실제 경로를 다듬습니다. 실제 경로는 다듬어 빈 글이면 모름(None)입니다.
fn clean_pair(file: &[u8], real: &[u8]) -> (String, Option<String>) {
    let real = clean_path(real);
    (clean_path(file), (!real.is_empty()).then_some(real))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::device::has_version_tail;
    use crate::reach::Limiter;
    use crate::reach::answer::{OtherRecord, parse_answer};
    use crate::reach::deploy::DeployRead;
    use crate::reach::tests::only_programs;
    use crate::reach::uplog::{LogEnd, LogLine, LogRead};
    use crate::report::DeployState;
    use crate::report::InstallKind;
    use std::collections::BTreeMap;

    const NONCE: &str = "0123456789abcdef0123456789abcdef";
    // 가짜 홈입니다. 계정 홈 꼴의 경로는 금지 문자열 검사에 걸려 /opt 아래에 둡니다.
    const HOME: &str = "/opt/demo-home";

    fn ask(name: &str, command: &str) -> ProgramAsk {
        ProgramAsk {
            name: name.into(),
            command: command.into(),
        }
    }
    // 맥에서 perl로 읽은 답입니다. 다른 사본은 시험이 따로 넣습니다.
    fn answer(path: Option<ShellPath>, items: Vec<(usize, ItemRecord)>) -> Answer {
        Answer {
            hello: Some(Hello::Ok {
                limiter: Limiter::Perl,
                os: "Darwin".into(),
                home: HOME.into(),
                real_home: HOME.into(),
            }),
            path,
            items: items.into_iter().collect(),
            others: BTreeMap::new(),
            deploy: Default::default(),
            uplog: Default::default(),
        }
    }
    fn ran(file: &str, stdout: &str, stderr: &str, code: u16) -> ItemRecord {
        ItemRecord::Ran {
            file: file.into(),
            real: file.into(),
            mix: Some(Mix {
                stdout: stdout.into(),
                stderr: stderr.into(),
                code,
            }),
        }
    }
    fn mix(stdout: &str, code: u16) -> Option<Mix> {
        Some(Mix {
            stdout: stdout.into(),
            stderr: vec![],
            code,
        })
    }

    // 꼬리는 버전을 뽑은 바로 그 글에서 본다. 두 흐름을 이으면 사이에 줄바꿈이 들어 꼬리가 아니다.
    #[test]
    fn the_tail_is_judged_on_the_text_the_version_came_from() {
        let two = |stdout: &[u8], stderr: &[u8], code: u16| Mix {
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
            code,
        };
        assert_eq!(
            version_text(&two(b"2.0.0", b"-rc", 0)).as_deref(),
            Some("2.0.0\n-rc")
        );
        assert!(!has_version_tail(
            &version_text(&two(b"2.0.0", b"-rc", 0)).unwrap()
        ));
        assert!(has_version_tail(
            &version_text(&two(b"2.0.0-rc", b"", 0)).unwrap()
        ));
        // 윗값에 잘린 답은 표준 출력만 본다(141은 표준 오류가 찼을 때만 잘린 것으로 본다).
        let full = format!("2.0.0{}", " ".repeat(STDOUT_CAP - 5));
        assert_eq!(
            version_text(&two(full.as_bytes(), b"-rc", 1)).as_deref(),
            Some(full.as_str())
        );
        // 그 밖의 0이 아닌 끝은 버전을 찾지 않는다.
        assert_eq!(version_text(&two(b"2.0.0-rc", b"", 1)), None);
    }

    fn oth(file: &str, real: &str) -> OtherRecord {
        OtherRecord {
            file: file.into(),
            real: real.into(),
        }
    }
    fn unknown() -> Install {
        Install {
            kind: InstallKind::Unknown,
            detail: None,
        }
    }
    fn place(file: &str) -> Place {
        Place {
            file: file.into(),
            real: Some(file.into()),
            install: unknown(),
            others: vec![],
        }
    }
    fn version(version: &str, place: Place) -> ProgramOutcome {
        ProgramOutcome::Version {
            version: version.into(),
            place,
        }
    }
    fn unread(problem: ProgramProblem, place: Option<Place>) -> ProgramOutcome {
        ProgramOutcome::Unread {
            problem,
            exit_code: None,
            place,
        }
    }
    fn read(got: Interpreted) -> DeviceAnswer {
        match got {
            Interpreted::Read(d) => *d,
            other => panic!("읽음이 아님: {other:?}"),
        }
    }
    fn outcomes(got: Interpreted) -> Vec<ProgramOutcome> {
        read(got).programs.into_iter().map(|p| p.outcome).collect()
    }
    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
    fn line(body: &str) -> String {
        format!("FQ1 {NONCE} {body}\n")
    }
    // 몸마다 이번 nonce를 붙인 줄로 이어 읽은 답입니다.
    fn answer_of(bodies: &[String]) -> Answer {
        let text: String = bodies.iter().map(|body| line(body.as_str())).collect();
        parse_answer(text.as_bytes(), NONCE)
    }
    // 라벨이 모두 빈 컨테이너 하나의 ctr 줄 몸입니다.
    fn ctr_body() -> String {
        format!(
            "ctr id={} nm={} im= st={} hl= rc=0 ec=0 pj= sv= wd= rv= so=",
            "a".repeat(64),
            hex(b"/demo-web"),
            hex(b"running")
        )
    }

    #[test]
    fn each_record_gives_one_outcome() {
        const CELLAR: &str = "/opt/homebrew/Cellar/gh/2.85.0/bin/gh";
        let names = [
            "demo-cut",
            "demo-half",
            "demo-nopath",
            "demo-locked",
            "demo-dir",
            "demo-slow",
            "demo-noexec",
            "demo-nofile",
            "demo-fail",
            "demo-quiet",
            "demo-err",
            "gh",
            "demo-gone",
        ];
        let at: Vec<String> = names
            .iter()
            .map(|name| format!("/opt/demo/bin/{name}"))
            .collect();
        let found = |i: usize| Some(place(&at[i]));
        // 2번과 11번만 명령이 이름 그대로입니다.
        let asks: Vec<ProgramAsk> = names
            .iter()
            .zip(&at)
            .enumerate()
            .map(|(i, (name, at))| {
                let command: &str = if i == 2 || i == 11 { name } else { at };
                ask(name, command)
            })
            .collect();
        let a = answer(
            Some(ShellPath::Ok),
            vec![
                (
                    1,
                    ItemRecord::Ran {
                        file: at[1].as_str().into(),
                        real: at[1].as_str().into(),
                        mix: None,
                    },
                ),
                (2, ItemRecord::NoPath),
                (3, ItemRecord::NoAccess),
                (
                    4,
                    ItemRecord::NotExec {
                        file: at[4].as_str().into(),
                        real: at[4].as_str().into(),
                    },
                ),
                (5, ran(&at[5], "", "", 124)),
                (6, ran(&at[6], "", "", 126)),
                (7, ran(&at[7], "", "", 127)),
                (8, ran(&at[8], "demo-fail 9.9.9\n", "", 3)),
                (9, ran(&at[9], "no digits here\n", "", 0)),
                (10, ran(&at[10], "", "demo-err v4.5.6\n", 0)),
                (
                    11,
                    ItemRecord::Ran {
                        file: "/opt/homebrew/bin/gh".into(),
                        real: CELLAR.into(),
                        mix: mix("gh version 2.85.0 (2026-01-01)\n", 0),
                    },
                ),
                (12, ItemRecord::Absent),
            ],
        );
        let want = [
            unread(ProgramProblem::Cut, None),
            unread(ProgramProblem::Cut, found(1)),
            unread(ProgramProblem::NoPath, None),
            unread(ProgramProblem::NoAccess, None),
            unread(ProgramProblem::NotExecutable, found(4)),
            unread(ProgramProblem::Timeout, found(5)),
            unread(ProgramProblem::NotStarted, found(6)),
            unread(ProgramProblem::NotStarted, found(7)),
            ProgramOutcome::Unread {
                problem: ProgramProblem::Failed,
                exit_code: Some(3),
                place: found(8),
            },
            unread(ProgramProblem::NoVersion, found(9)),
            version("4.5.6", place(&at[10])),
            version(
                "2.85.0",
                Place {
                    file: "/opt/homebrew/bin/gh".into(),
                    real: Some(CELLAR.into()),
                    install: Install {
                        kind: InstallKind::BrewFormula,
                        detail: Some("gh".into()),
                    },
                    others: vec![],
                },
            ),
            ProgramOutcome::Absent,
        ];
        let d = read(interpret(&only_programs(&asks), &a));
        assert_eq!(
            (d.os.as_str(), d.home.as_str(), d.real_home.as_str()),
            ("Darwin", HOME, HOME)
        );
        assert_eq!(d.shell_path, ShellPath::Ok);
        assert_eq!(d.limiter, Limiter::Perl);
        let got_names: Vec<&str> = d.programs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(got_names, names);
        for (program, want) in d.programs.iter().zip(want) {
            assert_eq!(program.outcome, want, "{}", program.name);
        }

        // hello의 os(Darwin)가 설치 방법을 가릅니다. 맥의 시스템 자리 아래 파일은 system입니다.
        let sys = read(interpret(
            &only_programs(&[ask("demo-sys", "/usr/bin/demo-sys")]),
            &answer(
                Some(ShellPath::Ok),
                vec![(0, ran("/usr/bin/demo-sys", "demo-sys 1.0.0\n", "", 0))],
            ),
        ));
        let ProgramOutcome::Version { place, .. } = &sys.programs[0].outcome else {
            panic!("{:?}", sys.programs[0])
        };
        assert_eq!(place.install.kind, InstallKind::System);
    }

    #[test]
    fn a_full_stdout_is_read_whatever_the_status() {
        const FILE: &str = "/opt/demo/bin/demo";
        let full = "demo 4.5.6\n".to_string() + &"x".repeat(4085);
        assert_eq!(full.len(), 4096);
        let filler = "x".repeat(4096);
        let cases = [
            (full.as_str(), "", 141, version("4.5.6", place(FILE))),
            (full.as_str(), "", 0, version("4.5.6", place(FILE))),
            (
                full.as_str(),
                "",
                124,
                unread(ProgramProblem::Timeout, Some(place(FILE))),
            ),
            (
                &full[..4095],
                "",
                141,
                ProgramOutcome::Unread {
                    problem: ProgramProblem::Failed,
                    exit_code: Some(141),
                    place: Some(place(FILE)),
                },
            ),
            (
                filler.as_str(),
                "",
                141,
                unread(ProgramProblem::NoVersion, Some(place(FILE))),
            ),
            // 채운 stdout만 보고 stderr의 버전은 보지 않습니다.
            (
                filler.as_str(),
                "demo 7.8.9\n",
                0,
                unread(ProgramProblem::NoVersion, Some(place(FILE))),
            ),
        ];
        for (stdout, stderr, code, want) in cases {
            let got = outcomes(interpret(
                &only_programs(&[ask("demo", FILE)]),
                &answer(
                    Some(ShellPath::Ok),
                    vec![(0, ran(FILE, stdout, stderr, code))],
                ),
            ));
            assert_eq!(got, vec![want], "{} {code}", stdout.len());
        }
    }

    // stderr가 1024바이트를 채운 뒤에 프로그램이 stderr에 더 쓰면 SIGPIPE(141)로 끝납니다. 출력을 끊어 생긴 상태라
    // stdout에 이미 찍힌 버전을 읽습니다.
    #[test]
    fn a_full_stderr_with_status_141_is_read_from_stdout() {
        const FILE: &str = "/opt/demo/bin/demo";
        let noise = "w".repeat(1024);
        let noise_with_version = "demo 7.8.9\n".to_string() + &"w".repeat(1013);
        assert_eq!(noise_with_version.len(), 1024);
        let failed = |code: i32| ProgramOutcome::Unread {
            problem: ProgramProblem::Failed,
            exit_code: Some(code),
            place: Some(place(FILE)),
        };
        let cases = [
            (
                "demo 4.5.6\n",
                noise.as_str(),
                141,
                version("4.5.6", place(FILE)),
            ),
            // stdout에 버전이 없으면 찾지 못한 것입니다. 다 찬 stderr의 버전은 보지 않습니다.
            (
                "",
                noise_with_version.as_str(),
                141,
                unread(ProgramProblem::NoVersion, Some(place(FILE))),
            ),
            // 한 바이트라도 모자라면 프로그램이 스스로 낸 상태입니다.
            ("demo 4.5.6\n", &noise[..1023], 141, failed(141)),
            // stderr가 다 찼어도 141이 아니면 그대로입니다.
            ("demo 4.5.6\n", noise.as_str(), 3, failed(3)),
            (
                "demo 4.5.6\n",
                noise.as_str(),
                124,
                unread(ProgramProblem::Timeout, Some(place(FILE))),
            ),
            // 0으로 끝났으면 stderr가 다 찼어도 stderr의 버전도 봅니다.
            (
                "",
                noise_with_version.as_str(),
                0,
                version("7.8.9", place(FILE)),
            ),
        ];
        for (stdout, stderr, code, want) in cases {
            let got = outcomes(interpret(
                &only_programs(&[ask("demo", FILE)]),
                &answer(
                    Some(ShellPath::Ok),
                    vec![(0, ran(FILE, stdout, stderr, code))],
                ),
            ));
            assert_eq!(got, vec![want], "{} {code}", stderr.len());
        }
    }

    #[test]
    fn a_cut_at_any_byte_never_makes_a_version() {
        let hello = format!(
            "hello v=1 ok=1 lim=perl os={} home={} realhome={} shell={}",
            hex(b"Darwin"),
            hex(HOME.as_bytes()),
            hex(HOME.as_bytes()),
            hex(b"/bin/sh"),
        );
        let file = hex(b"/opt/demo-home/bin/demo");
        let item = format!(
            "item i=0 st=ran file={file} real={file} mix={}:0:",
            hex(b"demo 12.34.5\n")
        );
        let head = line(&hello) + &line("path src=interactive i=ok") + &line(&item);
        let full = head.clone() + &line("end n=1");
        for cut in 0..=full.len() {
            let got = interpret(
                &only_programs(&[ask("demo", "demo")]),
                &parse_answer(&full.as_bytes()[..cut], NONCE),
            );
            let version = match &got {
                Interpreted::Read(d) => match &d.programs[0].outcome {
                    ProgramOutcome::Version { version, .. } => Some(version.as_str()),
                    _ => None,
                },
                _ => None,
            };
            // item 줄이 줄바꿈까지 다 왔을 때만 버전입니다.
            assert_eq!(
                version,
                (cut >= head.len()).then_some("12.34.5"),
                "{cut}바이트에서 끊음: {got:?}"
            );
        }
    }

    #[test]
    fn others_with_the_same_real_path_count_once() {
        const DOCKER: &str = "/Applications/Docker.app/Contents/Resources/bin/docker";
        let mut a = answer(
            Some(ShellPath::Ok),
            vec![
                (
                    0,
                    ItemRecord::Ran {
                        file: "/opt/homebrew/bin/docker".into(),
                        real: DOCKER.into(),
                        mix: mix("Docker version 29.1.2, build 890dcca\n", 0),
                    },
                ),
                (1, ItemRecord::Absent),
            ],
        );
        a.others.insert(
            0,
            vec![
                oth("/opt/demo-link/docker", DOCKER),
                oth("/opt/demo-a/docker", "/opt/demo-tools/docker"),
                oth("/opt/demo-b/docker", "/opt/demo-tools/docker"),
                oth("/opt/demo-c/docker", ""),
            ],
        );
        // 다른 줄의 사본은 그 줄에만 붙습니다.
        a.others
            .insert(1, vec![oth("/opt/demo-d/docker", "/opt/demo-d/docker")]);
        let asks = [
            ask("docker", "docker"),
            ask("demo-gone", "/opt/demo/bin/demo-gone"),
        ];
        let docker = Place {
            file: "/opt/homebrew/bin/docker".into(),
            real: Some(DOCKER.into()),
            install: Install {
                kind: InstallKind::App,
                detail: Some("Docker".into()),
            },
            others: vec![
                OtherCopy {
                    file: "/opt/demo-a/docker".into(),
                    real: Some("/opt/demo-tools/docker".into()),
                    install: unknown(),
                },
                OtherCopy {
                    file: "/opt/demo-c/docker".into(),
                    real: None,
                    install: unknown(),
                },
            ],
        };
        assert_eq!(
            outcomes(interpret(&only_programs(&asks), &a)),
            vec![version("29.1.2", docker), ProgramOutcome::Absent]
        );
    }

    #[test]
    fn others_stop_at_eight() {
        let mut a = answer(
            Some(ShellPath::Ok),
            vec![(0, ran("/opt/demo-0/demo", "demo 1.0.0\n", "", 0))],
        );
        // 버리는 사본은 여덟에 세지 않습니다.
        let mut others = vec![oth("/opt/demo-link/demo", "/opt/demo-0/demo")];
        for n in 1..=10 {
            let path = format!("/opt/demo-{n}/demo");
            others.push(oth(&path, &path));
        }
        a.others.insert(0, others);
        let d = read(interpret(&only_programs(&[ask("demo", "demo")]), &a));
        let ProgramOutcome::Version { place, .. } = &d.programs[0].outcome else {
            panic!("버전이 아님: {:?}", d.programs[0].outcome)
        };
        let files: Vec<&str> = place.others.iter().map(|copy| copy.file.as_str()).collect();
        let want: Vec<String> = (1..=8).map(|n| format!("/opt/demo-{n}/demo")).collect();
        assert_eq!(files, want);
    }

    #[test]
    fn a_bare_name_is_absent_only_when_the_path_was_read() {
        let asks = [
            ask("demo-gone", "demo-gone"),
            ask("demo-far", "/opt/demo/bin/demo-far"),
            ask("demo-mine", "~/bin/demo-mine"),
        ];
        let items = || {
            vec![
                (0, ItemRecord::Absent),
                (1, ItemRecord::Absent),
                (2, ItemRecord::Absent),
            ]
        };
        assert_eq!(
            outcomes(interpret(
                &only_programs(&asks),
                &answer(Some(ShellPath::Ok), items())
            )),
            vec![
                ProgramOutcome::Absent,
                ProgramOutcome::Absent,
                ProgramOutcome::Absent
            ]
        );
        // PATH를 읽지 못했으면 이름만 적은 줄의 absent는 확인한 없음이 아닙니다.
        for (path, shell_path) in [
            (Some(ShellPath::Failed), ShellPath::Failed),
            (Some(ShellPath::Unsupported), ShellPath::Unsupported),
            (None, ShellPath::Failed),
        ] {
            let d = read(interpret(&only_programs(&asks), &answer(path, items())));
            assert_eq!(d.shell_path, shell_path, "{path:?}");
            let got: Vec<ProgramOutcome> = d.programs.into_iter().map(|p| p.outcome).collect();
            assert_eq!(
                got,
                vec![
                    unread(ProgramProblem::NoPath, None),
                    ProgramOutcome::Absent,
                    ProgramOutcome::Absent
                ],
                "{path:?}"
            );
        }
    }

    #[test]
    fn paths_with_control_characters_or_over_512_bytes_are_emptied() {
        let long_ok = format!("/opt/{}", "a".repeat(507));
        let long_bad = format!("/opt/{}", "a".repeat(508));
        assert_eq!((long_ok.len(), long_bad.len()), (512, 513));
        for path in [
            "/opt/demo-home/bin/demo",
            "/opt/데모/bin/demo",
            "/Applications/Rancher Desktop.app/Contents/demo",
            "/opt/demo's/demo",
            long_ok.as_str(),
        ] {
            assert_eq!(clean_path(path.as_bytes()), path);
        }
        let raws: [&[u8]; 9] = [
            b"",
            b"bin/demo",
            b"~/bin/demo",
            b"/opt/demo\nx",
            b"/opt/demo\x1b[0m",
            b"/opt/demo\x7f",
            "/opt/demo\u{85}".as_bytes(),
            b"/opt/\xff\xfe",
            long_bad.as_bytes(),
        ];
        for raw in raws {
            assert_eq!(clean_path(raw), "", "{raw:?}");
        }
        // 글의 방향을 바꾸는 문자, unsafe_to_show의 목록에 든 보이지 않는 서식 문자, 줄·문단 나눔 문자가 든 경로도 모름입니다. 구간마다 양 끝을 봅니다.
        for c in [
            '\u{61c}', '\u{200b}', '\u{200f}', '\u{2028}', '\u{2029}', '\u{202a}', '\u{202e}',
            '\u{2060}', '\u{2069}', '\u{feff}',
        ] {
            let path = format!("/opt/demo/bin/x{c}gnp.exe");
            assert_eq!(clean_path(path.as_bytes()), "", "{c:?}");
        }
        // 구간 바로 바깥의 글자는 그대로 둡니다.
        for c in [
            '\u{61b}', '\u{61d}', '\u{200a}', '\u{2010}', '\u{2027}', '\u{202f}', '\u{205f}',
            '\u{fefc}', '\u{ff01}',
        ] {
            let path = format!("/opt/demo/bin/x{c}y");
            assert_eq!(clean_path(path.as_bytes()), path, "{c:?}");
        }

        // 답 안에서도 같습니다. 파일을 모르는 사본은 버립니다.
        let mut a = answer(
            Some(ShellPath::Ok),
            vec![
                (
                    0,
                    ItemRecord::Ran {
                        file: "/opt/demo/bin/demo".into(),
                        real: vec![],
                        mix: mix("demo 1.2.3\n", 0),
                    },
                ),
                (
                    1,
                    ItemRecord::NotExec {
                        file: "/opt/demo/bin/demo\tx".into(),
                        real: "/opt/demo/bin/demo-x".into(),
                    },
                ),
            ],
        );
        a.hello = Some(Hello::Ok {
            limiter: Limiter::Sh,
            os: "Darwin".into(),
            home: "/opt/demo\x1bhome".into(),
            real_home: HOME.into(),
        });
        a.others.insert(
            0,
            vec![
                oth("/opt/demo-a/demo\n", ""),
                oth(&long_bad, ""),
                oth("/opt/demo-b/demo", "/opt/demo\x1b/demo"),
            ],
        );
        let d = read(interpret(
            &only_programs(&[ask("demo", "demo"), ask("demo-x", "/opt/demo/bin/demo-x")]),
            &a,
        ));
        assert_eq!((d.home.as_str(), d.real_home.as_str()), ("", HOME));
        assert_eq!(d.limiter, Limiter::Sh);
        let got: Vec<ProgramOutcome> = d.programs.into_iter().map(|p| p.outcome).collect();
        assert_eq!(
            got,
            vec![
                version(
                    "1.2.3",
                    Place {
                        file: "/opt/demo/bin/demo".into(),
                        real: None,
                        install: unknown(),
                        others: vec![OtherCopy {
                            file: "/opt/demo-b/demo".into(),
                            real: None,
                            install: unknown(),
                        }],
                    },
                ),
                unread(
                    ProgramProblem::NotExecutable,
                    Some(Place {
                        file: String::new(),
                        real: Some("/opt/demo/bin/demo-x".into()),
                        install: unknown(),
                        others: vec![],
                    }),
                ),
            ]
        );
    }

    #[test]
    fn a_refused_ask_is_bad_command_and_others_still_read() {
        let asks = [
            ask("demo-args", "demo --version"),
            ask("demo", "demo"),
            ask("demo-dash", "-demo"),
        ];
        // 보내지 않은 번호에 온 item은 보지 않습니다.
        let a = answer(
            Some(ShellPath::Ok),
            vec![
                (0, ran("/opt/demo/bin/demo", "demo 9.9.9\n", "", 0)),
                (1, ran("/opt/demo/bin/demo", "demo 1.2.3\n", "", 0)),
            ],
        );
        let d = read(interpret(&only_programs(&asks), &a));
        let names: Vec<&str> = d.programs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["demo-args", "demo", "demo-dash"]);
        let got: Vec<ProgramOutcome> = d.programs.into_iter().map(|p| p.outcome).collect();
        assert_eq!(
            got,
            vec![
                unread(ProgramProblem::BadCommand, None),
                version("1.2.3", place("/opt/demo/bin/demo")),
                unread(ProgramProblem::BadCommand, None),
            ]
        );

        // 보낸 줄이 없으면 item이 없어도 읽음입니다.
        assert_eq!(
            outcomes(interpret(
                &only_programs(&[ask("demo-empty", ""), ask("demo-line", "demo\nx")]),
                &answer(Some(ShellPath::Ok), vec![]),
            )),
            vec![
                unread(ProgramProblem::BadCommand, None),
                unread(ProgramProblem::BadCommand, None),
            ]
        );
    }

    #[test]
    fn no_hello_ok_0_and_no_items_are_told_apart() {
        let asks = [
            ask("demo", "demo"),
            ask("demo-gone", "/opt/demo/bin/demo-gone"),
        ];
        let nothing = Answer {
            hello: None,
            path: None,
            items: BTreeMap::new(),
            others: BTreeMap::new(),
            deploy: Default::default(),
            uplog: Default::default(),
        };
        assert_eq!(
            interpret(&only_programs(&asks), &nothing),
            Interpreted::NoHello
        );
        let mut a = answer(Some(ShellPath::Ok), vec![(1, ItemRecord::Absent)]);
        a.hello = None;
        assert_eq!(interpret(&only_programs(&asks), &a), Interpreted::NoHello);
        a.hello = Some(Hello::NotOk);
        assert_eq!(interpret(&only_programs(&asks), &a), Interpreted::NotOk);
        assert_eq!(
            interpret(&only_programs(&asks), &answer(Some(ShellPath::Ok), vec![])),
            Interpreted::NoItems
        );
        // item이 하나라도 오면 읽음이고 오지 않은 줄만 cut입니다.
        assert_eq!(
            outcomes(interpret(
                &only_programs(&asks),
                &answer(Some(ShellPath::Ok), vec![(1, ItemRecord::Absent)]),
            )),
            vec![unread(ProgramProblem::Cut, None), ProgramOutcome::Absent]
        );
        // 물은 것이 없으면 빈 읽음입니다.
        assert_eq!(
            read(interpret(
                &only_programs(&[]),
                &answer(Some(ShellPath::Ok), vec![])
            ))
            .programs,
            Vec::<ProgramRead>::new()
        );
    }

    // 떠 있는 것을 묻지 않은 답의 deploy는 None입니다. 같은 답의 프로그램 줄은 그대로 읽힙니다.
    #[test]
    fn an_unasked_answer_has_no_deploy() {
        let asks = only_programs(&[ask("demo", "demo")]);
        let a = answer(
            Some(ShellPath::Ok),
            vec![(0, ran("/opt/demo/bin/demo", "demo 1.2.3\n", "", 0))],
        );
        let d = read(interpret(&asks, &a));
        assert_eq!(d.deploy, None);
        assert_eq!(
            d.programs[0].outcome,
            version("1.2.3", place("/opt/demo/bin/demo"))
        );
        // 물은 프로그램이 없는 빈 읽음도 같습니다.
        let empty = read(interpret(
            &only_programs(&[]),
            &answer(Some(ShellPath::Ok), vec![]),
        ));
        assert_eq!(empty.deploy, None);
        assert_eq!(empty.home, HOME);
    }

    // 걸음의 새 종류(ctr, dend)가 프로그램 줄 사이에 끼어도 프로그램 줄은 같게 읽힙니다.
    #[test]
    fn program_rows_read_the_same_with_the_new_kinds() {
        let hello = "hello v=1 ok=1 lim=sh".to_string();
        let file = hex(b"/opt/demo-home/bin/demo");
        let item = format!(
            "item i=0 st=ran file={file} real={file} mix={}:0:",
            hex(b"demo 12.34.5\n")
        );
        let path = "path src=interactive i=ok".to_string();
        let plain = answer_of(&[hello.clone(), path.clone(), item.clone()]);
        let mixed = answer_of(&[
            hello,
            ctr_body(),
            path,
            format!("dend st={} c={} r=0", "ok", 1),
            item,
        ]);
        let want = read(interpret(&only_programs(&[ask("demo", "demo")]), &plain));
        assert!(matches!(
            &want.programs[0].outcome,
            ProgramOutcome::Version { version, .. } if version == "12.34.5"
        ));
        for deploy in [false, true] {
            let asks = DeviceAsks {
                programs: vec![ask("demo", "demo")],
                deploy,
                uplog: false,
            };
            let got = read(interpret(&asks, &mixed));
            assert_eq!(got.programs, want.programs, "{deploy}");
            assert_eq!(
                got.deploy.map(|d| (d.state, d.containers.len())),
                deploy.then_some((DeployState::Read, 1)),
                "{deploy}"
            );
        }
    }

    // 떠 있는 것을 물은 묶음은 장비를 읽었으면 답이 어떻든 deploy가 있습니다.
    #[test]
    fn an_asked_answer_always_has_a_deploy() {
        let hello = "hello v=1 ok=1 lim=sh".to_string();
        let cases = [
            (
                vec![],
                answer(Some(ShellPath::Ok), vec![]),
                (DeployState::Cut, 0),
            ),
            (
                vec![ask("demo", "demo")],
                answer(
                    Some(ShellPath::Ok),
                    vec![(0, ran("/opt/demo/bin/demo", "demo 1.2.3\n", "", 0))],
                ),
                (DeployState::Cut, 0),
            ),
            (
                vec![],
                answer_of(&[hello.clone(), ctr_body()]),
                (DeployState::Cut, 0),
            ),
            (
                vec![],
                answer_of(&[
                    hello.clone(),
                    ctr_body(),
                    format!("dend st={} c={} r=0", "ok", 1),
                ]),
                (DeployState::Read, 1),
            ),
            (
                vec![],
                answer_of(&[hello, format!("dend st={} c={} r=0", "nodocker", 0)]),
                (DeployState::NoDocker, 0),
            ),
        ];
        for (i, (programs, a, want)) in cases.into_iter().enumerate() {
            let asks = DeviceAsks {
                programs,
                deploy: true,
                uplog: false,
            };
            let got = read(interpret(&asks, &a))
                .deploy
                .map(|d| (d.state, d.containers.len()));
            assert_eq!(got, Some(want), "{i}");
        }
    }

    // hello만 온 답은 물은 프로그램이 없으면 deploy가 cut인 읽음이고, 물은 프로그램이 있으면 장비째 no-items입니다.
    #[test]
    fn hello_alone_is_cut_without_programs_and_no_items_with_them() {
        let alone = answer_of(&["hello v=1 ok=1 lim=sh".to_string()]);
        let asks = DeviceAsks {
            programs: vec![],
            deploy: true,
            uplog: false,
        };
        assert_eq!(
            read(interpret(&asks, &alone)).deploy,
            Some(DeployRead {
                state: DeployState::Cut,
                containers: vec![],
                repos: vec![],
            })
        );
        let asks = DeviceAsks {
            programs: vec![ask("demo", "demo")],
            deploy: true,
            uplog: false,
        };
        assert_eq!(interpret(&asks, &alone), Interpreted::NoItems);
    }

    // hello가 없거나 ok=0이면 걸음의 줄이 와도 장비를 읽지 못한 것이라 deploy를 싣지 않습니다.
    #[test]
    fn no_hello_or_ok_0_carries_no_deploy() {
        let asks = DeviceAsks {
            programs: vec![],
            deploy: true,
            uplog: false,
        };
        let step = || [ctr_body(), format!("dend st={} c={} r=0", "ok", 1)];
        assert_eq!(interpret(&asks, &answer_of(&step())), Interpreted::NoHello);
        let not_ok: Vec<String> = std::iter::once("hello v=1 ok=0".to_string())
            .chain(step())
            .collect();
        assert_eq!(interpret(&asks, &answer_of(&not_ok)), Interpreted::NotOk);
        // 같은 걸음의 줄이 hello가 있으면 읽힙니다.
        let with_hello: Vec<String> = std::iter::once("hello v=1 ok=1 lim=sh".to_string())
            .chain(step())
            .collect();
        assert_eq!(
            read(interpret(&asks, &answer_of(&with_hello)))
                .deploy
                .map(|d| (d.state, d.containers.len())),
            Some((DeployState::Read, 1))
        );
    }

    // 올리기의 기록을 물은 묶음만 읽은 답에 기록을 싣습니다. 묻지 않았으면 답에 ulog 줄이 있어도 None입니다.
    #[test]
    fn the_answer_carries_the_log_read_only_when_asked() {
        // 떠 있는 것의 줄(ctr, dend)을 사이에 섞은 답입니다. 두 걸음의 줄은 서로의 수에 들지 않습니다.
        let bodies = [
            "hello v=1 ok=1 lim=sh".to_string(),
            ctr_body(),
            format!("ulog i=0 l={}", hex(b"demo line")),
            format!("dend st={} c={} r=0", "ok", 1),
            "ulog i=1 skip=1".to_string(),
            "lend st=ok n=2 t=1700000300".to_string(),
        ];
        let a = answer_of(&bodies);
        for deploy in [false, true] {
            let asked = DeviceAsks {
                programs: vec![],
                deploy,
                uplog: true,
            };
            let got = read(interpret(&asked, &a));
            assert_eq!(
                got.uplog,
                Some(LogRead {
                    end: LogEnd::Read,
                    clock: Some(1_700_000_300),
                    lines: vec![LogLine::Text(b"demo line".to_vec()), LogLine::Skipped],
                }),
                "{deploy}"
            );
            assert_eq!(
                got.deploy.map(|d| (d.state, d.containers.len())),
                deploy.then_some((DeployState::Read, 1)),
                "{deploy}"
            );
            let unasked = DeviceAsks {
                programs: vec![],
                deploy,
                uplog: false,
            };
            assert_eq!(read(interpret(&unasked, &a)).uplog, None, "{deploy}");
        }
        // 물었으면 걸음의 줄이 하나도 오지 않은 답에도 읽지 못함으로 실립니다. 묻지 않은 것과 가릅니다.
        let asked = DeviceAsks {
            programs: vec![],
            deploy: false,
            uplog: true,
        };
        let alone = answer_of(&["hello v=1 ok=1 lim=sh".to_string()]);
        assert_eq!(
            read(interpret(&asked, &alone)).uplog,
            Some(LogRead {
                end: LogEnd::Unread,
                clock: None,
                lines: vec![],
            })
        );
        // hello가 없으면 걸음의 줄이 와도 장비를 읽지 못한 것이라 기록을 싣지 않습니다.
        assert_eq!(
            interpret(&asked, &answer_of(&bodies[1..])),
            Interpreted::NoHello
        );
    }
}
