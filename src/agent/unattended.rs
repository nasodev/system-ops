// 사람 없이 도는 점검(check --unattended)입니다. 두 걸음(깨끗한 복사본 맞추기, 점검)과 그 진짜 부품은 agent wake와 함께 씁니다.
// 표준 출력과 표준 오류에는 이 파일의 고정된 글만 실립니다. 점검의 경고, 설정의 안내, 오류 글, 복사본을 맞춘 줄은 unattended.log에만 남깁니다.
// 실행 잠금(agent.lock)은 쥐지 않고 agent.json도 읽거나 쓰지 않습니다. 겹친 점검은 check.lock이 가릅니다.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use crate::agent::log;
use crate::agent::runs::{self, By, End, Row};
use crate::agent::state;
use crate::check::{CheckError, CheckFailure, CheckOptions, CheckOutcome, run_check_with};
use crate::config::{Config, Loaded};
use crate::copy::env::Outer;
use crate::copy::sync::{self, Rules, wake_stop_line};
use crate::devices::MarkState;
use crate::flock::SHORT_WAIT;
use crate::net::cache::create_private_dir;
use crate::update;

// check --unattended의 기록 파일 이름입니다. 끝 500줄만 남깁니다.
pub const LOG: &str = "unattended.log";
// 예약이 띄운 실행임을 알리는 환경 변수입니다. 값이 꼭 1일 때만 예약의 것으로 적습니다.
pub const SCHEDULED_ENV: &str = "SYSTEM_OPS_SCHEDULED";

// 찍는 글입니다. 자세한 것은 기록에만 있습니다.
const DONE: &str = "점검을 마쳤습니다";
const END_UNWRITTEN: &str =
    "점검은 마쳤지만 그 끝을 적지 못했습니다 (자세한 것은 데이터 폴더의 unattended.log)";
const NO_CONFIG: &str =
    "점검하지 못했습니다: 설정을 읽지 못했습니다 (자세한 것은 데이터 폴더의 unattended.log)";
const NO_MARKER: &str =
    "점검하지 못했습니다: 이 장비 표시가 맞지 않습니다 (자세한 것은 데이터 폴더의 unattended.log)";
const BUSY: &str =
    "점검하지 못했습니다: 다른 점검이 돌고 있습니다 (자세한 것은 데이터 폴더의 unattended.log)";
const FAILED: &str = "점검이 실패했습니다 (자세한 것은 데이터 폴더의 unattended.log)";

// 표시가 맞지 않아 돌지 않았을 때 기록에 남기는 글입니다.
const NO_MARKER_LOG: &str =
    "이 장비 표시가 이 기계에 묶인 등록 장비를 가리키지 않아 점검하지 않았습니다";

// 다른 점검이 돌고 있을 때 기다리는 윗값과, 다시 해 보는 간격입니다(다시 해 보기는 18번까지).
pub const BUSY_WAIT: Duration = Duration::from_secs(90);
pub const BUSY_RETRY: Duration = Duration::from_secs(5);

// 점검의 결과입니다. 글은 기록에만 보냅니다.
#[derive(Clone, Debug)]
pub enum Checked {
    Good {
        warnings: Vec<String>,
    },
    Busy,
    Failed {
        error: String,
        warnings: Vec<String>,
    },
}

// 설정과 이 장비 표시가 맞지 않아 돌지 않는 까닭입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotReady {
    Config,
    Marker,
}

// 설정을 읽고 검사한 뒤, 이 장비 표시가 이 기계에 묶였고 등록한 장비를 가리키는지 봅니다. 안내와 오류 글은 기록에만 보냅니다.
// 표시가 맞지 않은 것은 여기서 적지 않습니다(부르는 쪽이 저마다의 자리에 알립니다).
pub fn ready(
    load: &dyn Fn() -> anyhow::Result<Loaded>,
    log: &dyn Fn(&str),
) -> Result<Loaded, NotReady> {
    let loaded = match load() {
        Ok(loaded) => loaded,
        Err(e) => {
            log(&format!("설정을 읽지 못했습니다: {e:#}"));
            return Err(NotReady::Config);
        }
    };
    for line in &loaded.cfg.notices {
        log(line);
    }
    if !loaded.marker_unreadable
        && loaded.mark == MarkState::Bound
        && loaded.cfg.this_device().is_some()
    {
        Ok(loaded)
    } else {
        Err(NotReady::Marker)
    }
}

// 두 걸음(깨끗한 복사본 맞추기, 점검)의 부품입니다.
pub struct Steps<'a> {
    pub offline: bool,
    // 겹친 점검을 다시 해 보기 전의 기다림입니다.
    pub sleep: &'a dyn Fn(Duration),
    // 깨끗한 복사본을 맞추고 기록에 적을 줄들을 돌려줍니다. 받아 오지 못한 것도 줄로만 옵니다.
    pub sync: &'a dyn Fn() -> Vec<String>,
    pub check: &'a dyn Fn() -> Checked,
    pub log: &'a dyn Fn(&str),
}

// 두 걸음의 끝입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Went {
    Good,
    Busy,
    Failed,
}

// 깨끗한 복사본을 맞추고(오프라인이면 맞추지 않음) 점검합니다. 복사본을 받아 오지 못해도 점검은 그대로 합니다.
pub fn two_steps(steps: &Steps) -> Went {
    let log = |text: &str| (steps.log)(text);
    if !steps.offline {
        for line in (steps.sync)() {
            log(&line);
        }
    }
    // 다른 점검이 돌고 있으면 5초마다 다시 해 보되 18번(90초)까지입니다.
    // 기다림은 sleep을 부른 횟수로 셉니다(흐른 시간은 보지 않습니다).
    let retries = BUSY_WAIT.as_secs() / BUSY_RETRY.as_secs();
    let mut checked = (steps.check)();
    let mut tried = 0;
    while matches!(checked, Checked::Busy) && tried < retries {
        (steps.sleep)(BUSY_RETRY);
        tried += 1;
        checked = (steps.check)();
    }
    match checked {
        Checked::Good { warnings } => {
            for warning in &warnings {
                log(warning);
            }
            Went::Good
        }
        Checked::Busy => {
            log("다른 점검이 돌고 있어 이번 점검을 하지 못했습니다");
            Went::Busy
        }
        Checked::Failed { error, warnings } => {
            for warning in &warnings {
                log(warning);
            }
            log(&format!("점검이 실패했습니다: {error}"));
            Went::Failed
        }
    }
}

// 진짜 부품입니다. 두 걸음이 쓰는 환경 변수는 여기서만 읽습니다. wake::run도 이것을 씁니다.
pub struct Real {
    pub home: PathBuf,
    pub cfg_path: PathBuf,
    pub data_dir: PathBuf,
    pub offline: bool,
    outer: Outer,
}

impl Real {
    pub fn new() -> Real {
        Real {
            home: crate::paths::home_dir(),
            cfg_path: crate::paths::config_file(),
            data_dir: crate::paths::data_dir(),
            offline: update::offline_from(false, |key| std::env::var_os(key)),
            outer: crate::copy::env::outer(|name| std::env::var_os(name)),
        }
    }

    pub fn load(&self) -> anyhow::Result<Loaded> {
        Config::load_telling(&self.cfg_path)
    }

    // 사람 없는 실행의 규칙으로 한 바퀴 돌고 말한 줄을 모읍니다. 멈춘 까닭도 줄 하나로 더합니다.
    pub fn sync(&self) -> Vec<String> {
        let (lines, origin) = (std::cell::RefCell::new(Vec::new()), Instant::now());
        let ended = sync::sync(
            &sync::Run {
                data_dir: &self.data_dir,
                config_file: &self.cfg_path,
                home: &self.home,
                load: &|| self.load(),
                now: &Utc::now,
                clock: &|| origin.elapsed(),
                grace: crate::copy::run::GRACE,
                outer: &self.outer,
                resolve: &crate::copy::address::parse,
                say: &|line: &str| lines.borrow_mut().push(line.to_string()),
            },
            &[],
            &Rules::wake(),
        );
        if let Err(stop) = &ended {
            lines.borrow_mut().push(wake_stop_line(stop));
        }
        lines.into_inner()
    }

    // 점검은 check 명령과 같게 부르되, 조회 시한 180초와 원격을 견주지 않는 옵션입니다.
    pub fn check(&self) -> Checked {
        let options = CheckOptions {
            offline: self.offline,
            claude_config_env: std::env::var_os("CLAUDE_CONFIG_DIR"),
            ..CheckOptions::unattended()
        }
        .with_reach_env(std::env::var_os);
        let load = || {
            let cfg = Config::load(&self.cfg_path)?;
            cfg.validate()?;
            Ok(cfg)
        };
        checked_of(run_check_with(
            load,
            &self.cfg_path,
            &self.data_dir,
            &self.home,
            &options,
            Utc::now(),
        ))
    }
}

// 점검이 돌려준 것을 Checked로 바꿉니다. 다른 점검이 돌고 있었으면(CheckError::Busy) Busy, 그 밖의 오류는 Failed입니다.
fn checked_of(result: Result<CheckOutcome, CheckFailure>) -> Checked {
    match result {
        Ok(outcome) => Checked::Good {
            warnings: outcome.warnings,
        },
        Err(failure) => match failure.error.downcast_ref::<CheckError>() {
            Some(CheckError::Busy) => Checked::Busy,
            _ => Checked::Failed {
                error: format!("{:#}", failure.error),
                warnings: failure.warnings,
            },
        },
    }
}

// check --unattended의 부품입니다. run이 진짜 것을 짓고 시험은 지어낸 것을 넘깁니다.
pub struct Alone<'a> {
    pub data_dir: &'a Path,
    pub by: By,
    pub offline: bool,
    pub now: &'a dyn Fn() -> DateTime<Utc>,
    pub sleep: &'a dyn Fn(Duration),
    // 기록의 짧은 잠금을 기다리는 윗값입니다.
    pub lock_wait: Duration,
    pub load: &'a dyn Fn() -> anyhow::Result<Loaded>,
    pub sync: &'a dyn Fn() -> Vec<String>,
    pub check: &'a dyn Fn() -> Checked,
    // unattended.log로 가는 글입니다.
    pub log: &'a dyn Fn(&str),
}

// 실행 하나의 끝입니다. out은 표준 출력의, err는 표준 오류의 한 줄입니다.
#[derive(Debug, PartialEq, Eq)]
pub struct Said {
    pub code: i32,
    pub out: Option<&'static str>,
    pub err: Option<&'static str>,
}

// 시작을 적고, 설정과 표시를 보고, 두 걸음을 돌리고, 끝을 적습니다. 시작을 적지 못해도 점검은 합니다.
// 잘 끝났어도 그 끝을 적지 못했으면 1입니다(적히지 않은 점검은 agent wake가 쓰지 못합니다).
pub fn alone(parts: &Alone) -> Said {
    let now = || state::secs((parts.now)());
    let put = |row: &Row| runs::put(parts.data_dir, parts.by, row.clone(), parts.lock_wait);

    // 첫 실행에는 데이터 폴더가 아직 없을 수 있습니다(실패는 바로 아래의 쓰기에서 드러납니다).
    let _ = create_private_dir(parts.data_dir);
    let mut row = Row {
        started: now(),
        ended: None,
        end: None,
        offline: parts.offline,
        used: false,
    };
    if let Err(e) = put(&row) {
        (parts.log)(&format!("점검의 시작을 적지 못했습니다: {e:#}"));
    }

    // 잘 끝나지 못했으면 그 까닭의 글입니다.
    let ended = match ready(parts.load, parts.log) {
        Err(NotReady::Config) => Err(NO_CONFIG),
        Err(NotReady::Marker) => {
            (parts.log)(NO_MARKER_LOG);
            Err(NO_MARKER)
        }
        Ok(_) => match two_steps(&Steps {
            offline: parts.offline,
            sleep: parts.sleep,
            sync: parts.sync,
            check: parts.check,
            log: parts.log,
        }) {
            Went::Good => Ok(()),
            Went::Busy => Err(BUSY),
            Went::Failed => Err(FAILED),
        },
    };

    row.ended = Some(now());
    row.end = Some(match ended {
        Ok(()) => End::Good,
        Err(_) => End::Failed,
    });
    let written = put(&row);
    if let Err(e) = &written {
        (parts.log)(&format!("점검의 끝을 적지 못했습니다: {e:#}"));
    }
    log::trim(parts.data_dir, LOG, log::MAX_LINES);

    let failed = |text| Said {
        code: 1,
        out: None,
        err: Some(text),
    };
    match ended {
        Err(text) => failed(text),
        Ok(()) if written.is_err() => failed(END_UNWRITTEN),
        Ok(()) => Said {
            code: 0,
            out: Some(DONE),
            err: None,
        },
    }
}

// 진짜 부품을 지어 alone을 부르고, out은 표준 출력에 err는 표준 오류에 한 줄씩 씁니다.
pub fn run() -> i32 {
    let real = Real::new();
    let by = if std::env::var_os(SCHEDULED_ENV).is_some_and(|value| value == "1") {
        By::Schedule
    } else {
        By::Hand
    };
    let said = alone(&Alone {
        data_dir: &real.data_dir,
        by,
        offline: real.offline,
        now: &Utc::now,
        sleep: &std::thread::sleep,
        lock_wait: SHORT_WAIT,
        load: &|| real.load(),
        sync: &|| real.sync(),
        check: &|| real.check(),
        log: &|text| log::append(&real.data_dir, LOG, Utc::now(), text),
    });
    if let Some(out) = said.out {
        let _ = writeln!(std::io::stdout(), "{out}");
    }
    if let Some(err) = said.err {
        let _ = writeln!(std::io::stderr(), "{err}");
    }
    said.code
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices;
    use crate::flock::{Flock, lock_within};
    use crate::model::SCHEMA_VERSION;
    use crate::report::{Report, ReportFile};
    use std::cell::{Cell, RefCell};

    const CONFIG: &str = "config_version = 1\n\n[[devices]]\nname = \"demo-book\"\nkind = \"pc\"\nscope = \"personal\"\n";

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn failed() -> Checked {
        Checked::Failed {
            error: "demo-secret-error".into(),
            warnings: vec!["demo-secret-warning".into()],
        }
    }

    // 지어낸 부품입니다. 시계는 부를 때마다 1분씩 갑니다.
    struct Rig {
        root: tempfile::TempDir,
        by: By,
        offline: bool,
        clock: Cell<DateTime<Utc>>,
        checks: RefCell<Vec<Checked>>,
        calls: RefCell<Vec<&'static str>>,
        logged: RefCell<Vec<String>>,
        slept: RefCell<Vec<Duration>>,
        look: Cell<bool>,
        seen: RefCell<Option<Row>>,
        hold: Cell<bool>,
        held: RefCell<Option<Flock>>,
    }

    impl Rig {
        fn new(by: By, offline: bool) -> Rig {
            let root = tempfile::tempdir().unwrap();
            for sub in ["config", "data"] {
                std::fs::create_dir(root.path().join(sub)).unwrap();
            }
            let rig = Rig {
                root,
                by,
                offline,
                clock: Cell::new(at("2001-01-02T06:00:00Z")),
                checks: RefCell::new(vec![Checked::Good { warnings: vec![] }]),
                calls: RefCell::default(),
                logged: RefCell::default(),
                slept: RefCell::default(),
                look: Cell::new(false),
                seen: RefCell::default(),
                hold: Cell::new(false),
                held: RefCell::default(),
            };
            rig.write_config(CONFIG);
            devices::write_marker(&rig.cfg(), "demo-book").unwrap();
            rig
        }

        fn cfg(&self) -> PathBuf {
            self.root.path().join("config/config.toml")
        }

        fn data(&self) -> PathBuf {
            self.root.path().join("data")
        }

        fn write_config(&self, text: &str) {
            std::fs::write(self.cfg(), text).unwrap();
        }

        fn remove_marker(&self) {
            std::fs::remove_file(devices::marker_path(&self.cfg())).unwrap();
        }

        // 점검의 답입니다. 앞에서부터 하나씩 주고 끝의 것을 되풀이합니다.
        fn check_with(&self, answers: Vec<Checked>) {
            *self.checks.borrow_mut() = answers;
        }

        // check가 불릴 때 기록의 schedule 줄을 담아 둡니다.
        fn look_at_the_row_in_check(&self) {
            self.look.set(true);
        }

        fn seen_row(&self) -> Option<Row> {
            self.seen.borrow().clone()
        }

        // check가 불릴 때 기록의 잠금을 쥐어 둡니다.
        fn hold_the_record_in_check(&self) {
            self.hold.set(true);
        }

        fn alone(&self) -> Said {
            let (cfg, data) = (self.cfg(), self.data());
            let now = || {
                let now = self.clock.get();
                self.clock.set(now + chrono::Duration::minutes(1));
                now
            };
            let check = || {
                self.calls.borrow_mut().push("check");
                if self.look.get() {
                    *self.seen.borrow_mut() = runs::read(&data).schedule;
                }
                if self.hold.get() {
                    *self.held.borrow_mut() =
                        lock_within(&data.join(runs::LOCK), Duration::ZERO).unwrap();
                }
                let mut answers = self.checks.borrow_mut();
                if answers.len() > 1 {
                    answers.remove(0)
                } else {
                    answers[0].clone()
                }
            };
            alone(&Alone {
                data_dir: &data,
                by: self.by,
                offline: self.offline,
                now: &now,
                sleep: &|wait| self.slept.borrow_mut().push(wait),
                lock_wait: Duration::ZERO,
                load: &|| Config::load_telling(&cfg),
                sync: &|| {
                    self.calls.borrow_mut().push("sync");
                    vec![]
                },
                check: &check,
                log: &|text| self.logged.borrow_mut().push(text.to_string()),
            })
        }

        fn calls(&self) -> Vec<&'static str> {
            self.calls.borrow().clone()
        }

        fn logged(&self) -> Vec<String> {
            self.logged.borrow().clone()
        }

        fn slept(&self) -> Vec<Duration> {
            self.slept.borrow().clone()
        }
    }

    #[test]
    fn a_good_run_syncs_then_checks_and_records_its_end() {
        for (by, offline) in [(By::Schedule, false), (By::Hand, false), (By::Hand, true)] {
            let rig = Rig::new(by, offline);
            assert_eq!(
                rig.alone(),
                Said {
                    code: 0,
                    out: Some("점검을 마쳤습니다"),
                    err: None
                }
            );
            let want: &[&str] = if offline {
                &["check"]
            } else {
                &["sync", "check"]
            };
            assert_eq!(rig.calls(), want);
            let runs = runs::read(&rig.data());
            let (mine, other) = match by {
                By::Schedule => (runs.schedule, runs.hand),
                By::Hand => (runs.hand, runs.schedule),
            };
            let mine = mine.unwrap();
            assert_eq!(
                (mine.end, mine.offline, mine.used),
                (Some(End::Good), offline, false)
            );
            assert!(mine.ended.unwrap() > mine.started);
            assert_eq!(other, None);
        }
    }

    #[test]
    fn the_row_says_it_started_before_the_steps_run() {
        let rig = Rig::new(By::Schedule, false);
        rig.look_at_the_row_in_check();
        rig.alone();
        let seen = rig.seen_row().unwrap();
        assert_eq!((seen.ended, seen.end), (None, None));
    }

    // 갈래마다 Rig를 준비하는 함수입니다(clippy의 type_complexity를 피해 이름을 둡니다).
    type Prepare = fn(&Rig);

    #[test]
    fn every_other_end_is_1_with_one_fixed_line_and_a_failed_row() {
        const SEE: &str = " (자세한 것은 데이터 폴더의 unattended.log)";
        let cases: [(&str, Prepare, &str, usize); 4] = [
            (
                "설정",
                |r| r.write_config("demo = ["),
                "점검하지 못했습니다: 설정을 읽지 못했습니다",
                0,
            ),
            (
                "표시",
                |r| r.remove_marker(),
                "점검하지 못했습니다: 이 장비 표시가 맞지 않습니다",
                0,
            ),
            (
                "겹침",
                |r| r.check_with(vec![Checked::Busy]),
                "점검하지 못했습니다: 다른 점검이 돌고 있습니다",
                19,
            ),
            (
                "실패",
                |r| r.check_with(vec![failed()]),
                "점검이 실패했습니다",
                1,
            ),
        ];
        for (name, prepare, text, checks) in cases {
            let rig = Rig::new(By::Hand, false);
            prepare(&rig);
            let said = rig.alone();
            assert_eq!((said.code, said.out), (1, None), "{name}");
            assert_eq!(said.err.unwrap(), format!("{text}{SEE}"), "{name}");
            assert_eq!(
                rig.calls().iter().filter(|c| **c == "check").count(),
                checks,
                "{name}"
            );
            assert_eq!(rig.calls().contains(&"sync"), checks > 0, "{name}");
            assert_eq!(
                runs::read(&rig.data()).hand.unwrap().end,
                Some(End::Failed),
                "{name}"
            );
            assert!(!rig.logged().is_empty(), "{name}");
        }
    }

    #[test]
    fn a_busy_check_waits_5_seconds_18_times() {
        let rig = Rig::new(By::Hand, false);
        rig.check_with(vec![Checked::Busy]);
        rig.alone();
        assert_eq!(rig.slept(), vec![Duration::from_secs(5); 18]);
    }

    #[test]
    fn the_details_go_to_the_log_only() {
        let rig = Rig::new(By::Hand, false);
        rig.check_with(vec![failed()]);
        let said = format!("{:?}", rig.alone());
        assert!(!said.contains("demo-secret"), "{said}");
        assert_eq!(
            rig.logged(),
            [
                "demo-secret-warning",
                "점검이 실패했습니다: demo-secret-error"
            ]
        );
    }

    #[test]
    fn an_end_that_cannot_be_written_is_1() {
        let rig = Rig::new(By::Hand, false);
        rig.hold_the_record_in_check();
        let said = rig.alone();
        assert_eq!(
            (said.code, said.err),
            (
                1,
                Some(
                    "점검은 마쳤지만 그 끝을 적지 못했습니다 (자세한 것은 데이터 폴더의 unattended.log)"
                )
            )
        );
    }

    #[test]
    fn what_the_check_returned_becomes_good_busy_or_failed() {
        let empty = |file: ReportFile| Report {
            schema_version: SCHEMA_VERSION,
            file,
            generated_at: at("2001-01-02T06:00:00Z"),
            projects: vec![],
            devices: vec![],
            findings: vec![],
            plugins: vec![],
            lookups: vec![],
        };
        let good = checked_of(Ok(CheckOutcome {
            personal: empty(ReportFile::Personal),
            local: empty(ReportFile::Local),
            warnings: vec!["demo-warning".into()],
        }));
        assert!(
            matches!(&good, Checked::Good { warnings } if warnings == &["demo-warning"]),
            "{good:?}"
        );
        let busy = checked_of(Err(CheckFailure {
            error: CheckError::Busy.into(),
            warnings: vec!["demo-warning".into()],
        }));
        assert!(matches!(busy, Checked::Busy), "{busy:?}");
        let failed = checked_of(Err(CheckFailure {
            error: anyhow::anyhow!("demo-error"),
            warnings: vec!["demo-warning".into()],
        }));
        assert!(
            matches!(&failed, Checked::Failed { error, warnings }
                if error == "demo-error" && warnings == &["demo-warning"]),
            "{failed:?}"
        );
    }
}
