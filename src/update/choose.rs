//! 읽은 줄마다 올릴지와 그 까닭을 정합니다(설계 6.5의 2. 고르기). 순수 함수이고 나온 날 목록은 부르는 쪽이 넘깁니다.

use chrono::{DateTime, SubsecRound, Utc};

use crate::reach::ProgramOutcome;
use crate::reach::classify::MODULES;
use crate::report::Install;
use crate::rules::program::{
    CLAUDE_REPO, Method, ProgramSource, ProgramSources, Upgrade, install_row, is_daemon,
};
use crate::update::dates::DatesProblem;
use crate::update::line::{Blocked, Skip};
use crate::update::pick::{Picked, WAIT, pick};
use crate::update::version::{Candidate, Exact3};

/// 읽기에서 온 줄 하나.
pub struct Seen<'a> {
    /// 항목 이름.
    pub name: &'a str,
    pub outcome: &'a ProgramOutcome,
    /// 장비가 답한 실제 경로. UTF-8로 읽혔고 `--version`의 두 흐름이 함께 온 줄에만 `Some`.
    pub real: Option<&'a str>,
    /// 깔린 버전에 꼬리가 붙었는가. 붙었으면 ⑤에서 견줄 수 없다(설계가 맡긴 것 결정 19).
    pub tail: bool,
}

/// 올리는 줄이 장비로 보낼 값. Claude 설치 프로그램은 뒤의 셋이 빈 글이다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Go {
    pub from: String,
    pub to: Exact3,
    pub method: Method,
    pub package: String,
    pub prefix: String,
    pub before: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    Go(Go),
    Skip(Skip),
    Blocked(Blocked),
}

/// ②~④를 지난 줄의 값: 고른 읽는 곳, 올리는 방법, 꾸러미 이름과 꾸러미 폴더. Claude 설치 프로그램은 뒤의 둘이 빈 글이다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fitted {
    pub source: ProgramSource,
    pub method: Method,
    pub package: String,
    pub prefix: String,
}

/// ②~④에서 걸린 까닭. `choose`는 이것을 그대로 `Choice::Skip`과 `Choice::Blocked`로 돌려준다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unfit {
    Skip(Skip),
    Blocked(Blocked),
}

/// `choose`의 ②~④ 그대로다(데몬, 설치 방법 표, 읽는 곳, npm의 꾸러미 이름과 꾸러미 폴더). `install`은 읽기가 가른 설치 방법,
/// `real`은 장비가 답한 실제 경로다. 보고서의 "올릴 수 있는 줄"의 칸도 이 함수로 채워, 화면이 안내한 명령이 `update`에서 거절되지 않게 한다.
pub fn fit(
    name: &str,
    install: &Install,
    real: &str,
    homes: [&str; 2],
    sources: &ProgramSources,
) -> Result<Fitted, Unfit> {
    // ② 데몬, 표에서 올리는 줄인가.
    let kind = install.kind;
    let picked = sources.pick(name, Some(kind));
    if is_daemon(name, &picked) {
        return Err(Unfit::Skip(Skip::Daemon));
    }
    let row = install_row(kind);
    let Upgrade::Run(method) = row.upgrade else {
        return Err(Unfit::Skip(Skip::Method(row.name)));
    };
    // ③ 읽는 곳이 깔린 것의 배포처인가. 비공개 이름(Unknown)도 여기서 걸린다.
    let detail = install.detail.as_deref();
    let same_source = match (method, &picked) {
        (Method::ClaudeNative, ProgramSource::GithubRelease(repo)) => repo == CLAUDE_REPO,
        (Method::NpmGlobal, ProgramSource::Npm(package)) => Some(package.as_str()) == detail,
        _ => false,
    };
    if !same_source {
        return Err(Unfit::Skip(Skip::OtherSource));
    }
    // ④ (npm) 꾸러미 이름과 꾸러미 폴더.
    let (package, prefix) = match method {
        Method::ClaudeNative => (String::new(), String::new()),
        Method::NpmGlobal => {
            let package = detail.unwrap_or_default();
            if !npm_name_ok(package) {
                return Err(Unfit::Blocked(Blocked::BadValue));
            }
            let Some(prefix) = prefix_of(real).filter(|p| under_a_home(p, homes)) else {
                return Err(Unfit::Skip(Skip::OutsideHome));
            };
            (package.to_string(), prefix.to_string())
        }
    };
    Ok(Fitted {
        source: picked,
        method,
        package,
        prefix,
    })
}

/// 줄 하나를 차례대로 보고 처음 걸린 것을 답한다. 나온 날 목록은 ⑤까지 지난 줄에서만 꼭 한 번 묻는다.
pub fn choose(
    seen: &Seen,
    homes: [&str; 2],
    sources: &ProgramSources,
    dates: &mut dyn FnMut(&ProgramSource) -> Result<Vec<Candidate>, DatesProblem>,
    now: DateTime<Utc>,
) -> Choice {
    // npm의 `--before`는 초까지만 적으므로, 고르기와 `--before`가 같은 순간을 쓰게 처음에 초 아래를 버린다.
    let now = now.trunc_subsecs(0);
    // ① 읽혔는가.
    let (version, place) = match seen.outcome {
        ProgramOutcome::Absent => return Choice::Blocked(Blocked::NotFound),
        ProgramOutcome::Unread { .. } => return Choice::Blocked(Blocked::NoVersion),
        ProgramOutcome::Version { version, place } => (version, place),
    };
    let Some(real) = seen.real else {
        return Choice::Blocked(Blocked::NoVersion);
    };
    // ②~④ 데몬, 설치 방법 표, 읽는 곳, 꾸러미 이름과 꾸러미 폴더(fit).
    let fitted = match fit(seen.name, &place.install, real, homes, sources) {
        Ok(f) => f,
        Err(Unfit::Skip(s)) => return Choice::Skip(s),
        Err(Unfit::Blocked(b)) => return Choice::Blocked(b),
    };
    // ⑤ 깔린 버전을 견줄 수 있는가. 꼬리가 붙은 버전은 꼬리를 뗀 수로 견주지 않는다.
    if seen.tail {
        return Choice::Blocked(Blocked::Incomparable);
    }
    let Some(installed) = Exact3::parse(version) else {
        return Choice::Blocked(Blocked::Incomparable);
    };
    // ⑥ 나온 날 목록.
    let candidates = match dates(&fitted.source) {
        Ok(list) => list,
        Err(problem) => {
            return Choice::Blocked(Blocked::Dates {
                limited: problem == DatesProblem::Limited,
            });
        }
    };
    // ⑦ 고르기.
    match pick(&candidates, installed, now) {
        Picked::Go(to) => Choice::Go(Go {
            from: version.clone(),
            to,
            method: fitted.method,
            package: fitted.package,
            prefix: fitted.prefix,
            before: match fitted.method {
                Method::ClaudeNative => String::new(),
                Method::NpmGlobal => before_of(now),
            },
        }),
        Picked::Nothing { waiting } => Choice::Skip(Skip::NoNewer {
            waiting: waiting.map(|(version, at)| (version.to_string(), at)),
        }),
    }
}

/// npm의 `--before=<T>`에 넣을 때: 고를 때 쓴 순간에서 72시간 앞(UTC, `YYYY-MM-DDTHH:MM:SSZ`).
pub fn before_of(now: DateTime<Utc>) -> String {
    (now - WAIT).format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// 장비로 보내도 되는 npm 꾸러미 이름인가. 영문 소문자·숫자로 시작하는 이름이나 `@범위/이름`이고
/// 조각의 글자는 소문자·숫자·`.`·`_`·`-`, 모두 214자까지.
pub fn npm_name_ok(name: &str) -> bool {
    fn piece(text: &str) -> bool {
        text.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && text.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
            })
    }
    if name.len() > 214 {
        return false;
    }
    match name.strip_prefix('@') {
        Some(rest) => rest
            .split_once('/')
            .is_some_and(|(scope, base)| piece(scope) && piece(base)),
        None => piece(name),
    }
}

/// 꾸러미 폴더 `<P>`: 실제 경로에서 첫 `/lib/node_modules/`의 앞.
pub fn prefix_of(real: &str) -> Option<&str> {
    real.find(MODULES).map(|at| &real[..at])
}

/// `<P>`가 두 홈 가운데 하나와 같거나 그 아래인가. 견줌은 글자 그대로다. 홈이 빈 글이나 `/`이면 그 홈은 보지 않고,
/// `<P>`는 `/`로 시작하고 그 뒤의 조각에 빈 것·`.`·`..`이 없어야 한다.
pub fn under_a_home(prefix: &str, homes: [&str; 2]) -> bool {
    let Some(rest) = prefix.strip_prefix('/') else {
        return false;
    };
    if rest
        .split('/')
        .any(|piece| piece.is_empty() || piece == "." || piece == "..")
    {
        return false;
    }
    homes.iter().any(|home| {
        !home.is_empty()
            && *home != "/"
            && (prefix == *home
                || prefix
                    .strip_prefix(home)
                    .is_some_and(|tail| tail.starts_with('/')))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, DeviceEntry, ItemConfig, ItemKind};
    use crate::model::{DeviceKind, Scope};
    use crate::reach::Place;
    use crate::report::{Install, InstallKind as K, ProgramProblem};
    use crate::rules::program::INSTALL_TABLE;

    const HOMES: [&str; 2] = ["/opt/demo-home", "/data/opt/demo-home"];
    const CLAUDE: &str = "/opt/demo-home/.local/share/claude/versions/2.1.97";

    fn now() -> DateTime<Utc> {
        "2026-12-18T03:04:05Z".parse().unwrap()
    }

    fn old(version: &str) -> Candidate {
        Candidate {
            version: Exact3::parse(version).unwrap(),
            at: now() - chrono::Duration::days(5),
        }
    }

    // ProgramOutcome::Version { version, place: Place { file: real, real: Some(real), install: Install { kind, detail }, others: [] } }
    fn row(kind: K, detail: Option<&str>, version: &str, real: &str) -> ProgramOutcome {
        ProgramOutcome::Version {
            version: version.to_string(),
            place: Place {
                file: real.to_string(),
                real: Some(real.to_string()),
                install: Install {
                    kind,
                    detail: detail.map(String::from),
                },
                others: vec![],
            },
        }
    }

    // 장비 demo-book에 (이름, 읽는 곳) 항목을 둔 설정으로 지은 ProgramSources. private는 비공개 이름 패턴
    fn sources(listed: &[(&str, &str)], private: &[&str]) -> ProgramSources {
        let items = listed
            .iter()
            .map(|(name, source)| {
                let mut item = ItemConfig::new(ItemKind::Program, name);
                item.device = Some("demo-book".to_string());
                item.source = Some(source.to_string());
                item
            })
            .collect();
        let cfg = Config {
            devices: vec![DeviceEntry {
                name: "demo-book".to_string(),
                kind: DeviceKind::Pc,
                scope: Scope::Personal,
                ssh: None,
            }],
            this_device: Some("demo-book".to_string()),
            items,
            ..Config::default()
        };
        let private: Vec<String> = private.iter().map(|p| p.to_string()).collect();
        ProgramSources::from_items(&cfg, "demo-book", &private)
    }

    fn npm(pkg: &str, prefix: &str) -> (ProgramOutcome, String) {
        let real = format!("{prefix}/lib/node_modules/{pkg}/cli.js");
        (row(K::NpmGlobal, Some(pkg), "1.0.0", &real), real)
    }

    // choose를 부르고 (답, dates를 부른 수). dates는 answer를 돌려준다
    fn run(
        name: &str,
        outcome: &ProgramOutcome,
        real: Option<&str>,
        homes: [&str; 2],
        src: &ProgramSources,
        answer: Result<Vec<Candidate>, DatesProblem>,
    ) -> (Choice, usize) {
        let mut asked = 0;
        let mut dates = |_: &ProgramSource| {
            asked += 1;
            answer.clone()
        };
        let seen = Seen {
            name,
            outcome,
            real,
            tail: false,
        };
        let choice = choose(&seen, homes, src, &mut dates, now());
        (choice, asked)
    }

    fn ok(list: &[&str]) -> Result<Vec<Candidate>, DatesProblem> {
        Ok(list.iter().map(|v| old(v)).collect())
    }

    // row(kind, detail, version, real)의 자리에서 설치 방법을 꺼낸다.
    fn install_of(outcome: &ProgramOutcome) -> Install {
        match outcome {
            ProgramOutcome::Version { place, .. } => place.install.clone(),
            other => panic!("자리가 있는 줄이 아닙니다: {other:?}"),
        }
    }

    #[test]
    fn fit_passes_the_two_methods_under_a_home() {
        let claude = Install {
            kind: K::ClaudeNative,
            detail: None,
        };
        assert_eq!(
            fit("claude", &claude, CLAUDE, HOMES, &sources(&[], &[])),
            Ok(Fitted {
                source: ProgramSource::GithubRelease(CLAUDE_REPO.to_string()),
                method: Method::ClaudeNative,
                package: String::new(),
                prefix: String::new()
            })
        );
        let (pkg, real) = npm("@demo/pkg", "/opt/demo-home/.npm-global");
        assert_eq!(
            fit(
                "demo-pkg",
                &install_of(&pkg),
                &real,
                HOMES,
                &sources(&[("demo-pkg", "npm:@demo/pkg")], &[])
            ),
            Ok(Fitted {
                source: ProgramSource::Npm("@demo/pkg".into()),
                method: Method::NpmGlobal,
                package: "@demo/pkg".into(),
                prefix: "/opt/demo-home/.npm-global".into()
            })
        );
    }

    #[test]
    fn fit_says_why_for_every_row_it_refuses() {
        let none = sources(&[], &[]);
        for r in INSTALL_TABLE
            .iter()
            .filter(|r| !matches!(r.upgrade, Upgrade::Run(_)))
        {
            let install = Install {
                kind: r.kind,
                detail: None,
            };
            assert_eq!(
                fit("demo-tool", &install, "/opt/demo-home/x", HOMES, &none),
                Err(Unfit::Skip(Skip::Method(r.name)))
            );
        }
        let (pm2, real) = npm("pm2", "/opt/demo-home/.npm-global");
        assert_eq!(
            fit(
                "pm2",
                &install_of(&pm2),
                &real,
                HOMES,
                &sources(&[("pm2", "npm:pm2")], &[])
            ),
            Err(Unfit::Skip(Skip::Daemon))
        );
        let (other, real) = npm("demo-pkg", "/opt/demo-home/.npm-global");
        assert_eq!(
            fit(
                "demo-pkg",
                &install_of(&other),
                &real,
                HOMES,
                &sources(&[("demo-pkg", "npm:demo-other")], &[])
            ),
            Err(Unfit::Skip(Skip::OtherSource))
        );
        let (far, real) = npm("demo-pkg", "/usr/local");
        assert_eq!(
            fit(
                "demo-pkg",
                &install_of(&far),
                &real,
                HOMES,
                &sources(&[("demo-pkg", "npm:demo-pkg")], &[])
            ),
            Err(Unfit::Skip(Skip::OutsideHome))
        );
        let (bad, real) = npm("Demo", "/opt/demo-home/.npm-global");
        assert_eq!(
            fit(
                "Demo",
                &install_of(&bad),
                &real,
                HOMES,
                &sources(&[("Demo", "npm:Demo")], &[])
            ),
            Err(Unfit::Blocked(Blocked::BadValue))
        );
    }

    // 표의 열여섯 줄마다, choose가 ②~④에서 내는 답(날을 묻지 않은 답)이 fit의 답과 같고, 날을 물었으면 fit이 지나보낸다.
    #[test]
    fn choose_and_fit_agree_on_every_install_kind() {
        let src = sources(&[("demo-pkg", "npm:demo-pkg")], &[]);
        let mut asked_rows = 0;
        for r in INSTALL_TABLE.iter() {
            let (name, outcome, real) = match r.kind {
                K::NpmGlobal => {
                    let (out, real) = npm("demo-pkg", "/opt/demo-home/.npm-global");
                    ("demo-pkg", out, real)
                }
                K::ClaudeNative => (
                    "claude",
                    row(r.kind, None, "1.0.0", CLAUDE),
                    CLAUDE.to_string(),
                ),
                _ => (
                    "demo-tool",
                    row(r.kind, None, "1.0.0", "/opt/demo-home/x"),
                    "/opt/demo-home/x".to_string(),
                ),
            };
            let fitted = fit(name, &install_of(&outcome), &real, HOMES, &src);
            match run(name, &outcome, Some(&real), HOMES, &src, ok(&[])) {
                (Choice::Skip(s), 0) => {
                    assert_eq!(fitted, Err(Unfit::Skip(s)), "{}", r.name)
                }
                (Choice::Blocked(b), 0) => {
                    assert_eq!(fitted, Err(Unfit::Blocked(b)), "{}", r.name)
                }
                (choice, 1) => {
                    assert_eq!(
                        choice,
                        Choice::Skip(Skip::NoNewer { waiting: None }),
                        "{}",
                        r.name
                    );
                    assert!(fitted.is_ok(), "{}: {fitted:?}", r.name);
                    asked_rows += 1;
                }
                other => panic!("{}: {other:?}", r.name),
            }
        }
        // 날을 묻는 줄은 표에서 올리는 두 방법(Claude 설치 프로그램, npm 전역)뿐이다.
        assert_eq!(asked_rows, 2);
    }

    #[test]
    fn an_unread_row_stops_first() {
        let unread = ProgramOutcome::Unread {
            problem: ProgramProblem::Failed,
            exit_code: Some(1),
            place: None,
        };
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let src = sources(&[], &[]);
        assert_eq!(
            run(
                "claude",
                &ProgramOutcome::Absent,
                None,
                HOMES,
                &src,
                ok(&[])
            ),
            (Choice::Blocked(Blocked::NotFound), 0)
        );
        assert_eq!(
            run("claude", &unread, None, HOMES, &src, ok(&[])),
            (Choice::Blocked(Blocked::NoVersion), 0)
        );
        assert_eq!(
            run("claude", &claude, None, HOMES, &src, ok(&[])),
            (Choice::Blocked(Blocked::NoVersion), 0)
        );
    }

    // 꼬리가 붙은 깔린 버전은 ⑤에서 견줄 수 없음으로 끝나고 나온 날을 묻지 않는다.
    #[test]
    fn an_installed_version_with_a_tail_is_incomparable_before_any_date_is_asked() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let src = sources(&[], &[]);
        let mut never = |_: &ProgramSource| -> Result<Vec<Candidate>, DatesProblem> {
            panic!("나온 날을 물었다")
        };
        let tailed = Seen {
            name: "claude",
            outcome: &claude,
            real: Some(CLAUDE),
            tail: true,
        };
        assert_eq!(
            choose(&tailed, HOMES, &src, &mut never, now()),
            Choice::Blocked(Blocked::Incomparable)
        );
        // 꼬리가 없는 같은 줄은 지금과 같다(3일 지난 2.1.98로 올림).
        let plain = Seen {
            tail: false,
            ..tailed
        };
        let mut dates = |_: &ProgramSource| Ok::<_, DatesProblem>(vec![old("2.1.98")]);
        assert!(matches!(
            choose(&plain, HOMES, &src, &mut dates, now()),
            Choice::Go(_)
        ));
    }

    // ②~④가 ⑤보다 먼저다. 꼬리가 붙어도 Homebrew 줄은 설치 방법으로 거절된다.
    #[test]
    fn a_method_that_cannot_be_upgraded_still_says_so_with_a_tail() {
        let real = "/opt/homebrew/Cellar/gh/2.83.0-rc.1/bin/gh";
        let brew = row(K::BrewFormula, Some("gh"), "2.83.0", real);
        let src = sources(&[], &[]);
        let mut never = |_: &ProgramSource| -> Result<Vec<Candidate>, DatesProblem> {
            panic!("나온 날을 물었다")
        };
        let seen = Seen {
            name: "gh",
            outcome: &brew,
            real: Some(real),
            tail: true,
        };
        assert_eq!(
            choose(&seen, HOMES, &src, &mut never, now()),
            Choice::Skip(Skip::Method("Homebrew 포뮬러"))
        );
    }

    #[test]
    fn a_method_outside_the_table_is_skipped_with_its_name() {
        assert_eq!(
            run(
                "gh",
                &row(
                    K::BrewFormula,
                    Some("gh"),
                    "2.0.0",
                    "/opt/homebrew/Cellar/gh/2.0.0/bin/gh"
                ),
                Some("/x"),
                HOMES,
                &sources(&[], &[]),
                ok(&[])
            )
            .0,
            Choice::Skip(Skip::Method("Homebrew 포뮬러"))
        );
        for r in INSTALL_TABLE
            .iter()
            .filter(|r| !matches!(r.upgrade, Upgrade::Run(_)))
        {
            assert_eq!(
                run(
                    "demo-tool",
                    &row(r.kind, None, "1.0.0", "/opt/demo-home/x"),
                    Some("/opt/demo-home/x"),
                    HOMES,
                    &sources(&[], &[]),
                    ok(&[])
                ),
                (Choice::Skip(Skip::Method(r.name)), 0)
            );
        }
    }

    #[test]
    fn a_daemon_is_skipped_whatever_the_method() {
        let (pm2, real) = npm("pm2", "/opt/demo-home/.npm-global");
        assert_eq!(
            run(
                "pm2",
                &pm2,
                Some(&real),
                HOMES,
                &sources(&[("pm2", "npm:pm2")], &[]),
                ok(&["9.9.9"])
            ),
            (Choice::Skip(Skip::Daemon), 0)
        );
        // 표에서 올리지 않는 방법으로 깔렸어도 까닭은 데몬이다. 데몬은 표보다 먼저 본다.
        let brew = "/opt/homebrew/Cellar/pm2/5.0.0/bin/pm2";
        assert_eq!(
            run(
                "pm2",
                &row(K::BrewFormula, Some("pm2"), "5.0.0", brew),
                Some(brew),
                HOMES,
                &sources(&[], &[]),
                ok(&["9.9.9"])
            ),
            (Choice::Skip(Skip::Daemon), 0)
        );
        // 이름이 달라도 읽는 곳이 데몬의 것이면 데몬이다.
        let file = "/opt/demo-home/bin/demo-pm";
        assert_eq!(
            run(
                "demo-pm",
                &row(K::PlainFile, None, "5.0.0", file),
                Some(file),
                HOMES,
                &sources(&[("demo-pm", "npm:pm2")], &[]),
                ok(&["9.9.9"])
            ),
            (Choice::Skip(Skip::Daemon), 0)
        );
    }

    #[test]
    fn a_source_that_is_not_the_installed_one_is_skipped() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        assert_eq!(
            run(
                "claude",
                &claude,
                Some(CLAUDE),
                HOMES,
                &sources(&[("claude", "npm:demo")], &[]),
                ok(&[])
            )
            .0,
            Choice::Skip(Skip::OtherSource)
        );
        let (pkg, real) = npm("demo-pkg", "/opt/demo-home/.npm-global");
        assert_eq!(
            run(
                "demo-pkg",
                &pkg,
                Some(&real),
                HOMES,
                &sources(&[("demo-pkg", "npm:demo-other")], &[]),
                ok(&[])
            )
            .0,
            Choice::Skip(Skip::OtherSource)
        );
        assert_eq!(
            run(
                "demo-pkg",
                &pkg,
                Some(&real),
                HOMES,
                &sources(&[("demo-pkg", "npm:demo-pkg")], &["demo-"]),
                ok(&[])
            ),
            (Choice::Skip(Skip::OtherSource), 0)
        );
    }

    #[test]
    fn npm_outside_the_homes_is_skipped() {
        let src = sources(&[("demo-pkg", "npm:demo-pkg")], &[]);
        let at = |prefix: &str, homes: [&str; 2]| {
            let (pkg, real) = npm("demo-pkg", prefix);
            run("demo-pkg", &pkg, Some(&real), homes, &src, ok(&["1.0.1"])).0
        };
        for homes in [["", ""], ["/", "/"]] {
            assert_eq!(
                at("/opt/demo-home/.npm", homes),
                Choice::Skip(Skip::OutsideHome),
                "{homes:?}"
            );
        }
        for prefix in [
            "/opt/demo-home2/.npm",
            "/opt/demo-home/../x",
            "/opt/demo-home/./x",
            "/opt/demo-home//x",
            "",
            "/usr/local",
        ] {
            assert_eq!(
                at(prefix, HOMES),
                Choice::Skip(Skip::OutsideHome),
                "{prefix}"
            );
        }
        assert!(matches!(
            at("/data/opt/demo-home/.npm", HOMES),
            Choice::Go(_)
        ));
        assert!(matches!(at("/opt/demo-home", HOMES), Choice::Go(_)));
    }

    #[test]
    fn an_option_shaped_or_odd_package_name_never_goes() {
        let long = "a".repeat(215);
        // "demo pkg"는 항목의 읽는 곳 규칙(config::item::parse_source)이 받지 않아 ③에서 먼저 걸린다. 어느 쪽이든 조회 없이 가지 않는다.
        for (pkg, want) in [
            ("-x", Choice::Blocked(Blocked::BadValue)),
            ("Demo", Choice::Blocked(Blocked::BadValue)),
            ("demo pkg", Choice::Skip(Skip::OtherSource)),
            ("@demo", Choice::Blocked(Blocked::BadValue)),
            ("@demo/", Choice::Blocked(Blocked::BadValue)),
            (long.as_str(), Choice::Blocked(Blocked::BadValue)),
        ] {
            let real = format!("/opt/demo-home/.npm/lib/node_modules/{pkg}/cli.js");
            let out = row(K::NpmGlobal, Some(pkg), "1.0.0", &real);
            assert_eq!(
                run(
                    pkg,
                    &out,
                    Some(&real),
                    HOMES,
                    &sources(&[(pkg, &format!("npm:{pkg}"))], &[]),
                    ok(&["1.0.1"])
                ),
                (want, 0),
                "{pkg}"
            );
        }
        assert!(!npm_name_ok("demo pkg"));
        assert!(
            npm_name_ok("@demo/pkg")
                && npm_name_ok("demo.pkg_x-1")
                && npm_name_ok(&"a".repeat(214))
        );
    }

    #[test]
    fn an_installed_version_that_is_not_three_parts_cannot_be_compared() {
        let claude = row(K::ClaudeNative, None, "2.1", CLAUDE);
        assert_eq!(
            run(
                "claude",
                &claude,
                Some(CLAUDE),
                HOMES,
                &sources(&[], &[]),
                ok(&["2.1.98"])
            ),
            (Choice::Blocked(Blocked::Incomparable), 0)
        );
    }

    #[test]
    fn dates_are_asked_only_for_rows_that_could_go() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let src = sources(&[], &[]);
        let rows = [
            (ProgramOutcome::Absent, None),
            (row(K::BrewFormula, Some("gh"), "2.0.0", "/x"), Some("/x")),
            (row(K::ClaudeNative, None, "2.1", CLAUDE), Some(CLAUDE)),
            (claude.clone(), Some(CLAUDE)),
            (claude, Some(CLAUDE)),
        ];
        let asked: usize = rows
            .iter()
            .map(|(out, real)| run("claude", out, *real, HOMES, &src, ok(&["2.1.98"])).1)
            .sum();
        assert_eq!(asked, 2);
    }

    #[test]
    fn dates_that_fail_block_the_row() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        for (problem, limited) in [(DatesProblem::Limited, true), (DatesProblem::Failed, false)] {
            assert_eq!(
                run(
                    "claude",
                    &claude,
                    Some(CLAUDE),
                    HOMES,
                    &sources(&[], &[]),
                    Err(problem)
                ),
                (Choice::Blocked(Blocked::Dates { limited }), 1)
            );
        }
    }

    #[test]
    fn nothing_newer_is_a_skip_with_the_waiting_one() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let young = Candidate {
            version: Exact3::parse("2.1.98").unwrap(),
            at: now() - chrono::Duration::days(1),
        };
        let want = Choice::Skip(Skip::NoNewer {
            waiting: Some(("2.1.98".to_string(), young.at + WAIT)),
        });
        assert_eq!(
            run(
                "claude",
                &claude,
                Some(CLAUDE),
                HOMES,
                &sources(&[], &[]),
                Ok(vec![young, old("2.1.97")])
            )
            .0,
            want
        );
        assert_eq!(
            run(
                "claude",
                &claude,
                Some(CLAUDE),
                HOMES,
                &sources(&[], &[]),
                ok(&["2.1.96"])
            )
            .0,
            Choice::Skip(Skip::NoNewer { waiting: None })
        );
    }

    #[test]
    fn a_row_that_goes_carries_the_values_to_send() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let go = Go {
            from: "2.1.97".into(),
            to: Exact3::parse("2.1.98").unwrap(),
            method: Method::ClaudeNative,
            package: "".into(),
            prefix: "".into(),
            before: "".into(),
        };
        assert_eq!(
            run(
                "claude",
                &claude,
                Some(CLAUDE),
                HOMES,
                &sources(&[], &[]),
                ok(&["2.1.98"])
            )
            .0,
            Choice::Go(go)
        );
        let (pkg, real) = npm("@demo/pkg", "/opt/demo-home/.npm-global");
        let want = Go {
            from: "1.0.0".into(),
            to: Exact3::parse("1.0.1").unwrap(),
            method: Method::NpmGlobal,
            package: "@demo/pkg".into(),
            prefix: "/opt/demo-home/.npm-global".into(),
            before: before_of(now()),
        };
        assert_eq!(
            run(
                "demo-pkg",
                &pkg,
                Some(&real),
                HOMES,
                &sources(&[("demo-pkg", "npm:@demo/pkg")], &[]),
                ok(&["1.0.1"])
            )
            .0,
            Choice::Go(want)
        );
    }

    #[test]
    fn picking_and_before_use_the_same_whole_second() {
        let t: DateTime<Utc> = "2026-12-18T03:04:05Z".parse().unwrap();
        let (pkg, real) = npm("demo-pkg", "/opt/demo-home/.npm-global");
        let src = sources(&[("demo-pkg", "npm:demo-pkg")], &[]);
        // 고르는 순간이 t + 900ms일 때, at에 나온 1.0.1 하나만 있는 목록으로 고른다
        let released_at = |at: DateTime<Utc>| {
            let mut dates = |_: &ProgramSource| {
                Ok::<_, DatesProblem>(vec![Candidate {
                    version: Exact3::parse("1.0.1").unwrap(),
                    at,
                }])
            };
            let seen = Seen {
                name: "demo-pkg",
                outcome: &pkg,
                real: Some(&real),
                tail: false,
            };
            choose(
                &seen,
                HOMES,
                &src,
                &mut dates,
                t + chrono::Duration::milliseconds(900),
            )
        };
        let half = t - WAIT + chrono::Duration::milliseconds(500);
        assert_eq!(
            released_at(half),
            Choice::Skip(Skip::NoNewer {
                waiting: Some(("1.0.1".to_string(), half + WAIT)),
            })
        );
        assert_eq!(
            released_at(t - WAIT),
            Choice::Go(Go {
                from: "1.0.0".into(),
                to: Exact3::parse("1.0.1").unwrap(),
                method: Method::NpmGlobal,
                package: "demo-pkg".into(),
                prefix: "/opt/demo-home/.npm-global".into(),
                before: "2026-12-15T03:04:05Z".into(),
            })
        );
    }

    #[test]
    fn before_is_the_picking_instant_minus_72_hours() {
        assert_eq!(before_of(now()), "2026-12-15T03:04:05Z");
        assert_eq!(
            prefix_of("/p/lib/node_modules/a/lib/node_modules/b"),
            Some("/p")
        );
        assert_eq!(prefix_of("/p/bin/a"), None);
    }
}
