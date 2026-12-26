// agent wake: 오르카가 봇을 깨우기 전에 돌리는 먼저 확인입니다(설계 6.2). 실행 잠금 → 설정 → 표시 → 깨끗한 복사본 맞추기
// → 점검(원격을 견주지 않음) → 시도 기록 치우기 → 마른 고르기 → 알림의 표 → 새 것 → 상태 파일 저장의 차례로 돌고, 종료 코드 0·10·11로 깨울지를 알립니다.
// 아무것도 올리지 않습니다. 고르기는 지금의 update 함수의 마른 실행 그대로이고 여기서 다시 짓지 않습니다.
// 표준 출력과 표준 오류에는 고정된 글만 실립니다(이 파일의 글, quiet::UNEXPECTED, 수용 목록의 수를 세는 한 줄 accept::count_line). 점검의 경고, 설정의 안내, 오류 글, 맞지 않는 수용 항목의 id, 복사본을 맞춘 줄은 agent-wake.log에만 남깁니다.

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use crate::accept;
use crate::agent::fresh::{self, RunFacts};
use crate::agent::log::{self, WAKE_LOG};
use crate::agent::model::{Kind, NoteWord, SavedList};
use crate::agent::notice::{self, Inputs, Note};
use crate::agent::state::{self, Run, Was};
use crate::agent::{guard, list, quiet};
use crate::check::{self, CheckError, CheckFailure, CheckOptions, CheckOutcome, run_check_with};
use crate::config::{Config, ItemKind, Loaded, Opinion};
use crate::devices::MarkState;
use crate::flock::lock_within;
use crate::net::cache::create_private_dir;
use crate::net::token;
use crate::report::Report;
use crate::update::{self, attempts, line::Line};

// 데이터 폴더 안의 실행 잠금 파일입니다. agent wake만 쥡니다.
pub const LOCK: &str = "agent.lock";
// 실행 잠금을 기다리는 윗값입니다.
pub const LOCK_WAIT: Duration = Duration::from_secs(3);
// 다른 점검이 돌고 있을 때 기다리는 윗값과, 다시 해 보는 간격입니다(다시 해 보기는 18번까지).
pub const BUSY_WAIT: Duration = Duration::from_secs(90);
pub const BUSY_RETRY: Duration = Duration::from_secs(5);
// 시작한 지 이만큼 지났으면 고르지 않고 쪽지 late를 싣습니다.
pub const LATE_AFTER: Duration = Duration::from_secs(420);
// 저장하는 때에 시작한 지 이만큼 지났으면 "끝남"을 적지 않습니다(다음 실행이 wake-cut을 싣습니다).
pub const LONG_AFTER: Duration = Duration::from_secs(590);
// 실행 잠금을 쥐지 못했을 때 표준 오류에 쓰는 글입니다.
pub const BUSY_TEXT: &str = "다른 agent wake가 돌고 있습니다";
// 할 일이 없을 때의 한 줄입니다.
pub const NOTHING_LINE: &str = "건너뜀: 할 일이 없습니다";

// 상태 파일이 깨져 빈 것으로 시작할 때 기록에 남기는 글입니다.
const BROKEN_TEXT: &str = "상태 파일(agent.json)을 읽지 못해 빈 것으로 시작합니다";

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

// 마른 고르기의 결과입니다. error는 줄과 함께 온 안쪽 오류의 글입니다.
#[derive(Clone, Debug)]
pub struct Planned {
    pub lines: Vec<Line>,
    pub error: Option<String>,
}

// wake가 쓰는 부품입니다. run이 진짜 것을 짓고, 시험은 지어낸 것을 넘깁니다.
pub struct Parts<'a> {
    pub data_dir: &'a Path,
    // 설정 파일의 경로입니다. 복사본의 상태 파일을 읽는 곳들이 받습니다.
    pub config_file: &'a Path,
    // 시작한 때. 그 뒤의 "지금"은 now + elapsed()입니다.
    pub now: DateTime<Utc>,
    // 시작한 뒤 흐른 시간입니다.
    pub elapsed: &'a dyn Fn() -> Duration,
    // 겹친 점검을 다시 해 보기 전의 기다림입니다.
    pub sleep: &'a dyn Fn(Duration),
    // 실행 잠금과 짧은 잠금 둘을 기다리는 윗값입니다.
    pub lock_wait: Duration,
    pub offline: bool,
    pub load: &'a dyn Fn() -> anyhow::Result<Loaded>,
    pub check: &'a dyn Fn() -> Checked,
    // Err는 시작하지 못한 까닭(StartError)의 글입니다.
    pub plan: &'a dyn Fn() -> Result<Planned, String>,
    // 이 장비의 지역 시각 `M월 D일 HH:MM`입니다.
    pub stamp: &'a dyn Fn(DateTime<Utc>) -> String,
    // 이 장비의 지역 날짜입니다(주간 요약의 날을 세고, 수용 목록의 until을 이 날짜로 보고, 프로그램의 취약점 알림과 OSV 조회 실패의 알림이 다시 새 것이 되는 날을 셉니다).
    pub day: &'a dyn Fn(DateTime<Utc>) -> chrono::NaiveDate,
    // agent-wake.log로 가는 글입니다.
    pub log: &'a dyn Fn(&str),
    // 3번: 깨끗한 복사본을 맞추고 깨움 기록에 적을 줄들을 돌려줍니다. 받아 오지 못한 것도 줄로만 옵니다.
    pub sync: &'a dyn Fn() -> Vec<String>,
}

// 실행 하나의 끝입니다. out은 표준 출력의, err는 표준 오류의 한 줄입니다.
#[derive(Debug, PartialEq, Eq)]
pub struct Woke {
    pub code: i32,
    pub out: Option<String>,
    pub err: Option<String>,
}

// 코드 0의 줄입니다.
pub fn wake_line(upgrades: usize, fresh: usize, weekly: bool) -> String {
    let line = format!("깨움: 올릴 것 {upgrades}, 새 알림 {fresh}");
    if weekly {
        format!("{line}, 주간 요약")
    } else {
        line
    }
}

// 코드 11의 줄입니다. word는 쪽지의 낱말, since는 그 쪽지가 이어지기 시작한 때의 지역 시각입니다.
pub fn skip_line(word: &str, since: &str) -> String {
    format!("건너뜀: 알린 실패가 이어지는 중 ({word}, {since}부터)")
}

// 실행 하나를 돌립니다(설계 6.2의 0~10). 아무것도 올리지 않습니다.
pub fn wake(parts: &Parts) -> Woke {
    let now = || {
        state::secs(parts.now + chrono::Duration::from_std((parts.elapsed)()).unwrap_or_default())
    };
    let log = |text: &str| (parts.log)(text);

    // 0. 실행 잠금. 첫 실행에는 데이터 폴더가 아직 없을 수 있어 먼저 만듭니다(실패는 바로 아래의 잠금에서 드러납니다).
    let _ = create_private_dir(parts.data_dir);
    let _run_lock = match lock_within(&parts.data_dir.join(LOCK), parts.lock_wait) {
        Ok(Some(held)) => held,
        Ok(None) => {
            return Woke {
                code: 1,
                out: None,
                err: Some(BUSY_TEXT.to_string()),
            };
        }
        Err(e) => {
            log(&format!("실행 잠금 파일을 열지 못했습니다: {e}"));
            return Woke {
                code: 1,
                out: None,
                err: Some(quiet::UNEXPECTED.to_string()),
            };
        }
    };
    // 지난 목록, 지난번이 끊겼는지, 서 있는 "검사가 보이지 않은 때"를 꺼내고 "시작함"을 적습니다.
    let started = now();
    let opened = state::change(parts.data_dir, started, parts.lock_wait, |s, was| {
        let last = (s.list.clone(), s.run.cut(), s.guard_unseen, was);
        s.run = Run {
            started: Some(started),
            ended: None,
        };
        last
    });
    let (prev, cut, guard_unseen, was) = opened.out;
    if was == Was::Broken {
        log(BROKEN_TEXT);
    }
    if let Err(e) = opened.saved {
        log(&format!("상태 파일에 시작함을 적지 못했습니다: {e:#}"));
    }
    let mut notes = Vec::new();
    if cut {
        notes.push(Note {
            word: NoteWord::WakeCut,
            since: None,
        });
    }
    if let Some(since) = guard_unseen {
        notes.push(Note {
            word: NoteWord::Guard,
            since: Some(since),
        });
    }

    // 1. 설정을 읽고 검사합니다. 안내와 오류 글은 기록에만 보냅니다.
    let loaded = match (parts.load)() {
        Ok(loaded) => {
            for line in &loaded.cfg.notices {
                log(line);
            }
            Some(loaded)
        }
        Err(e) => {
            log(&format!("설정을 읽지 못했습니다: {e:#}"));
            notes.push(note(NoteWord::Config));
            None
        }
    };
    // 2. 이 장비 표시가 이 기계에 묶였고 등록한 장비를 가리켜야 합니다.
    let loaded = match loaded {
        Some(loaded)
            if !loaded.marker_unreadable
                && loaded.mark == MarkState::Bound
                && loaded.cfg.this_device().is_some() =>
        {
            Some(loaded)
        }
        Some(_) => {
            notes.push(note(NoteWord::Marker));
            None
        }
        None => None,
    };
    // 3. 깨끗한 복사본 맞추기(8.5). 설정과 표시가 맞고, 끊긴 실행을 잇는 길이 아니고, 오프라인이 아닐 때만 합니다.
    // 부품이 돌려준 줄은 깨움 기록에만 적습니다. 받아 오지 못해도 쪽지를 싣지 않고 아래의 흐름은 그대로입니다.
    if loaded.is_some() && !cut && !parts.offline {
        for line in (parts.sync)() {
            log(&line);
        }
    }

    let mut facts = RunFacts {
        good_check: false,
        planned: false,
    };
    let mut good_at = None;
    let mut unmatched = 0;
    let built = match &loaded {
        // 1·2번에서 멈춘 목록은 쪽지뿐입니다.
        None => notice::notes_only(&notes, prev.as_ref(), now()),
        Some(loaded) => {
            let cfg = &loaded.cfg;
            let mut plan_lines: Option<Vec<Line>> = None;
            // 지난번이 끊겼으면 4~6을 하지 않고 지난 보고서로 목록을 만듭니다.
            if !cut {
                // 4. 점검. 다른 점검이 돌고 있으면 5초마다 다시 해 보되 18번(90초)까지입니다.
                // 기다림은 sleep을 부른 횟수로 셉니다(흐른 시간은 보지 않습니다).
                let retries = BUSY_WAIT.as_secs() / BUSY_RETRY.as_secs();
                let mut checked = (parts.check)();
                let mut tried = 0;
                while matches!(checked, Checked::Busy) && tried < retries {
                    (parts.sleep)(BUSY_RETRY);
                    tried += 1;
                    checked = (parts.check)();
                }
                match checked {
                    Checked::Good { warnings } => {
                        for warning in &warnings {
                            log(warning);
                        }
                        facts.good_check = true;
                        good_at = Some(now());
                    }
                    Checked::Busy => {
                        log("다른 점검이 돌고 있어 이번 점검을 하지 못했습니다");
                        notes.push(note(NoteWord::Busy));
                    }
                    Checked::Failed { error, warnings } => {
                        for warning in &warnings {
                            log(warning);
                        }
                        log(&format!("점검이 실패했습니다: {error}"));
                        notes.push(note(NoteWord::Check));
                    }
                }
            }
            let (personal, local) = notice::read_reports(parts.data_dir, parts.config_file, cfg);
            if facts.good_check {
                // 5. 방금 읽은 버전으로 시도 기록을 치웁니다.
                sweep(parts, cfg, personal.as_ref(), local.as_ref());
                // 6. 마른 고르기.
                if guard_unseen.is_some() || parts.offline {
                    // 고르지 않은 실행입니다(쪽지는 guard가 이미 실렸고, 오프라인은 쪽지가 없습니다).
                } else if !has_allowed_program(cfg) {
                    facts.planned = true;
                } else if (parts.elapsed)() >= LATE_AFTER {
                    // 시작한 지 420초가 지났으면 고르지 않습니다(고르지 않은 실행입니다).
                    log("시작한 지 420초가 지나 이번에는 고르지 않았습니다");
                    notes.push(note(NoteWord::Late));
                } else {
                    match (parts.plan)() {
                        Ok(Planned { lines, error }) if lines.is_empty() && error.is_some() => {
                            log(&format!(
                                "고르기가 줄 없이 끝났습니다: {}",
                                error.unwrap_or_default()
                            ));
                            notes.push(note(NoteWord::PlanError));
                        }
                        Ok(Planned { lines, error }) => {
                            if let Some(error) = error {
                                log(&format!("고르기의 안쪽 오류: {error}"));
                            }
                            plan_lines = Some(lines);
                            facts.planned = true;
                        }
                        Err(error) => {
                            log(&format!("고르기를 시작하지 못했습니다: {error}"));
                            notes.push(note(NoteWord::PlanError));
                        }
                    }
                }
            }
            // 수용 목록의 맞지 않는 항목입니다. id는 기록에만 남기고, 수는 끝에서 표준 오류의 한 줄이 됩니다.
            // 설정과 표시를 지난 이 갈래의 실행만 셉니다(쪽지뿐인 실행과 실행 잠금을 쥐지 못한 실행은 세지 않습니다).
            let odd = accept::unmatched(cfg);
            for id in &odd {
                log(&accept::log_line(id));
            }
            unmatched = odd.len();
            // 수용의 until은 이 장비의 지역 날짜로 봅니다(그날까지 가립니다).
            let today = (parts.day)(now());
            // 7. 알림의 표.
            let tried = attempts::read(parts.data_dir).unwrap_or_else(|_| {
                log("시도 기록을 읽지 못해 빈 것으로 봅니다");
                Vec::new()
            });
            notice::build(&Inputs {
                cfg,
                personal: personal.as_ref(),
                local: local.as_ref(),
                plan: plan_lines.as_deref(),
                attempts: &tried,
                notes: &notes,
                prev: prev.as_ref(),
                accepted: &|id: &str| accept::accepts(&cfg.accepted, id, today),
                now: now(),
            })
        }
    };

    // 8·9. 새 것을 정하고 목록과 "끝남"을 짧은 잠금 아래에서 한 번에 저장합니다.
    // 시작한 지 590초가 지났으면 목록은 저장하되 "끝남"을 적지 않습니다(다음 실행이 짧은 길로 wake-cut을 싣습니다).
    let made = now();
    let long = (parts.elapsed)() >= LONG_AFTER;
    if long {
        log("시작한 지 590초가 지나 끝남을 적지 않습니다");
    }
    let saved = state::change(parts.data_dir, made, parts.lock_wait, |s, _| {
        let mut built = built;
        fresh::settle_fresh(
            &mut s.told,
            &mut built.notices,
            &facts,
            &built.uncompared,
            made,
            parts.day,
        );
        let weekly = fresh::weekly_due(s.last_weekly, made, parts.day);
        let list = list::saved(built, made, weekly);
        s.list = Some(list.clone());
        if let Some(at) = good_at {
            s.last_good_check = Some(at);
        }
        if !long {
            s.run.ended = Some(made);
        }
        list
    });
    if let Err(e) = saved.saved {
        log(&format!("상태 파일에 목록을 저장하지 못했습니다: {e:#}"));
    }
    // 10. 저장한 목록으로 정합니다(저장의 성패와 상관없습니다).
    let woke = decide(&saved.out, parts.stamp);
    // 실행 잠금을 놓기 전에 두 기록을 끝 500줄로 줄입니다. 줄이는 사이에 덧붙은 줄은 잃을 수 있습니다.
    log::trim(parts.data_dir, log::WAKE_LOG);
    log::trim(parts.data_dir, guard::LOG);
    if unmatched > 0 {
        return Woke {
            err: Some(accept::count_line(unmatched)),
            ..woke
        };
    }
    woke
}

// 쪽지 하나입니다. since는 지난 목록의 같은 낱말의 것이거나 지금입니다.
fn note(word: NoteWord) -> Note {
    Note { word, since: None }
}

// 의견이 올려도 됨인 프로그램 항목이 하나라도 있는지입니다.
fn has_allowed_program(cfg: &Config) -> bool {
    cfg.items
        .iter()
        .any(|item| item.kind == ItemKind::Program && item.opinion() == Opinion::Allow)
}

// 5번: 기록이 있을 때만 짧은 잠금 아래에서 치웁니다(사람 없는 실행마다 빈 기록 파일을 만들지 않게).
fn sweep(parts: &Parts, cfg: &Config, personal: Option<&Report>, local: Option<&Report>) {
    match attempts::read(parts.data_dir) {
        Ok(found) if found.is_empty() => {}
        Ok(_) => {
            let installed =
                |device: &str, name: &str| installed_version(cfg, personal, local, device, name);
            if let Err(e) = attempts::change(parts.data_dir, parts.lock_wait, |all| {
                attempts::sweep(all, cfg, &installed);
            }) {
                (parts.log)(&format!("시도 기록을 치우지 못했습니다: {e:#}"));
            }
        }
        Err(_) => (parts.log)("시도 기록을 읽지 못해 치우지 않았습니다"),
    }
}

// 그 장비의 구분인 보고서(notice::report_of)에서 그 장비의 구역과 이름이 같은 줄의 버전입니다.
// 보고서의 버전은 숫자와 점만 담으므로 꼬리가 붙은 버전(2.1.98-rc.1)도 여기서는 그 숫자(2.1.98)로 셉니다.
// update 명령은 자기 치우기에서 꼬리가 붙은 줄을 빼므로, 같은 기록이 이 치우기에서만 지워질 수 있습니다.
fn installed_version(
    cfg: &Config,
    personal: Option<&Report>,
    local: Option<&Report>,
    device: &str,
    name: &str,
) -> Option<String> {
    let entry = cfg.devices.iter().find(|d| d.name == device)?;
    notice::report_of(personal, local, entry)?
        .devices
        .iter()
        .find(|section| section.name == device)?
        .programs
        .iter()
        .find(|row| row.name == name)?
        .version
        .clone()
}

// 10번: 올릴 것이 있거나 새 알림(쪽지 포함)이 있거나 주간 차례이면 0, 아니고 쪽지가 있으면 11(가장 이른 쪽지), 그 밖은 10입니다.
fn decide(list: &SavedList, stamp: &dyn Fn(DateTime<Utc>) -> String) -> Woke {
    let fresh = list.notices.iter().filter(|n| n.fresh).count();
    if !list.upgrades.is_empty() || fresh > 0 || list.weekly {
        return Woke {
            code: 0,
            out: Some(wake_line(list.upgrades.len(), fresh, list.weekly)),
            err: None,
        };
    }
    let oldest = list
        .notices
        .iter()
        .filter(|n| n.kind == Kind::Note)
        .min_by_key(|n| n.since);
    match oldest {
        Some(note) => Woke {
            code: 11,
            out: Some(skip_line(note.word.as_str(), &stamp(note.since))),
            err: None,
        },
        None => Woke {
            code: 10,
            out: Some(NOTHING_LINE.to_string()),
            err: None,
        },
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

// 진짜 부품을 지어 wake를 부르고, out은 표준 출력에 err는 표준 오류에 한 줄씩 씁니다.
pub fn run() -> i32 {
    let clock = Instant::now();
    let (home, cfg_path, data_dir) = (
        crate::paths::home_dir(),
        crate::paths::config_file(),
        crate::paths::data_dir(),
    );
    let offline = update::offline_from(false, |key| std::env::var_os(key));
    let load = || Config::load_telling(&cfg_path);
    // 3번의 진짜 부품: 사람 없는 실행의 규칙으로 한 바퀴 돌고 말한 줄을 모읍니다. 멈춘 까닭도 줄 하나로 더합니다.
    let outer = crate::copy::env::outer(|name| std::env::var_os(name));
    let sync_copies = || {
        let (lines, origin) = (std::cell::RefCell::new(Vec::new()), Instant::now());
        let ended = crate::copy::sync::sync(
            &crate::copy::sync::Run {
                data_dir: &data_dir,
                config_file: &cfg_path,
                home: &home,
                load: &load,
                now: &Utc::now,
                clock: &|| origin.elapsed(),
                grace: crate::copy::run::GRACE,
                outer: &outer,
                resolve: &crate::copy::address::parse,
                say: &|line: &str| lines.borrow_mut().push(line.to_string()),
            },
            &[],
            &crate::copy::sync::Rules::wake(),
        );
        if let Err(stop) = &ended {
            lines
                .borrow_mut()
                .push(crate::copy::sync::wake_stop_line(stop));
        }
        lines.into_inner()
    };
    // 점검은 check 명령과 같게 부르되, 조회 시한 180초와 원격을 견주지 않는 옵션입니다.
    let run_check = || {
        let options = CheckOptions {
            offline,
            claude_config_env: std::env::var_os("CLAUDE_CONFIG_DIR"),
            ..CheckOptions::unattended()
        }
        .with_reach_env(std::env::var_os);
        let load = || {
            let cfg = Config::load(&cfg_path)?;
            cfg.validate()?;
            Ok(cfg)
        };
        checked_of(run_check_with(
            load,
            &cfg_path,
            &data_dir,
            &home,
            &options,
            Utc::now(),
        ))
    };
    // 고르기는 마른 실행 하나입니다. 장비에 올리는 글은 보내지 않습니다.
    let edge = check::edge_from_env(&home, std::env::var_os);
    let token_file = token::beside(&cfg_path);
    let plan = || {
        let env = update::Env {
            load: &load,
            edge: &edge,
            data_dir: &data_dir,
            token_file: &token_file,
            now: Utc::now(),
        };
        match update::start(update::Request::allowed(None, false, true), env) {
            Err(e) => Err(e.to_string()),
            Ok(started) => {
                let finished = started.finish();
                Ok(Planned {
                    lines: finished.lines,
                    error: finished.error.map(|e| format!("{e:#}")),
                })
            }
        }
    };
    let stamp = |t: DateTime<Utc>| list::stamp(t, &chrono::Local);
    let day = |t: DateTime<Utc>| t.with_timezone(&chrono::Local).date_naive();
    let write_log = |text: &str| log::append(&data_dir, WAKE_LOG, Utc::now(), text);
    let elapsed = || clock.elapsed();
    let sleep = std::thread::sleep;
    let woke = wake(&Parts {
        data_dir: &data_dir,
        config_file: &cfg_path,
        now: Utc::now(),
        elapsed: &elapsed,
        sleep: &sleep,
        lock_wait: LOCK_WAIT,
        offline,
        load: &load,
        check: &run_check,
        plan: &plan,
        stamp: &stamp,
        day: &day,
        log: &write_log,
        sync: &sync_copies,
    });
    if let Some(out) = &woke.out {
        let _ = writeln!(std::io::stdout(), "{out}");
    }
    if let Some(err) = &woke.err {
        let _ = writeln!(std::io::stderr(), "{err}");
    }
    woke.code
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::list;
    use crate::agent::model::{Kind, SavedList};
    use crate::agent::state::{self, Read, Run, State, ToldEntry};
    use crate::collect::device::{ProgramStatus, ProgramVersion};
    use crate::config::{Config, Loaded};
    use crate::devices;
    use crate::flock::{Flock, lock_within};
    use crate::machine;
    use crate::model::{Category, Finding, Menu, SCHEMA_VERSION, Scope, Severity};
    use crate::report::{DeviceSection, Report, ReportFile, write_report};
    use crate::update::attempts::{self, Attempt};
    use crate::update::line::{Line, What};
    use chrono::{DateTime, FixedOffset, Utc};
    use std::cell::{Cell, RefCell};
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::time::Duration;

    const ZERO: Duration = Duration::ZERO;
    // 갈래마다 Fake를 준비하는 함수입니다(clippy의 type_complexity를 피해 이름을 둡니다).
    type Prepare = fn(&Fake);
    const FAKE_CONFIG: &str = "config_version = 1\n\n[[devices]]\nname = \"demo-book\"\nkind = \"pc\"\nscope = \"personal\"\n\n[[items]]\ndevice = \"demo-book\"\nkind = \"program\"\nname = \"claude\"\nupdate = \"allow\"\n\n[[items]]\ndevice = \"demo-book\"\nkind = \"program\"\nname = \"gh\"\n";

    fn now() -> DateTime<Utc> {
        at("2026-12-21T07:00:00Z")
    }

    fn day() -> chrono::Duration {
        chrono::Duration::days(1)
    }

    // 고르기의 Planned 줄 하나입니다.
    fn planned(device: &str, name: &str, from: &str, to: &str) -> Line {
        Line {
            device: device.into(),
            name: Some(name.into()),
            what: What::Planned {
                from: from.into(),
                to: to.into(),
            },
            note: crate::update::line::Note::default(),
        }
    }

    // 지어낸 부품입니다. 시작한 때는 늘 now()이고(set_start로 옮길 수 있습니다) 기다림은 모두 0입니다.
    struct Fake {
        root: tempfile::TempDir,
        checks: RefCell<Vec<Checked>>,
        plan: RefCell<Result<Planned, String>>,
        hold: Cell<bool>,
        held: RefCell<Option<Flock>>,
        start: Cell<DateTime<Utc>>,
        elapsed: Cell<Duration>,
        offline: Cell<bool>,
        extra: RefCell<Vec<String>>,
        calls: RefCell<Vec<&'static str>>,
        logged: RefCell<Vec<String>>,
        slept: RefCell<Vec<Duration>>,
        synced: RefCell<Option<Vec<String>>>,
    }

    impl Fake {
        fn new() -> Fake {
            let root = tempfile::tempdir().unwrap();
            std::fs::create_dir(root.path().join("config")).unwrap();
            std::fs::create_dir(root.path().join("data")).unwrap();
            let fake = Fake {
                root,
                checks: RefCell::new(vec![Checked::Good { warnings: vec![] }]),
                plan: RefCell::new(Ok(Planned {
                    lines: vec![],
                    error: None,
                })),
                hold: Cell::new(false),
                held: RefCell::new(None),
                start: Cell::new(now()),
                elapsed: Cell::new(ZERO),
                offline: Cell::new(false),
                extra: RefCell::new(vec![]),
                calls: RefCell::new(vec![]),
                logged: RefCell::new(vec![]),
                slept: RefCell::new(vec![]),
                synced: RefCell::new(None),
            };
            fake.write_config(FAKE_CONFIG);
            devices::write_marker(&fake.cfg(), "demo-book").unwrap();
            fake
        }

        fn cfg(&self) -> PathBuf {
            self.root.path().join("config/config.toml")
        }

        fn data(&self) -> PathBuf {
            self.root.path().join("data")
        }

        // 점검의 답입니다. 앞에서부터 하나씩 주고 끝의 것을 되풀이합니다.
        fn check_with(&self, answers: Vec<Checked>) {
            *self.checks.borrow_mut() = answers;
        }

        fn plan_with(&self, answer: Result<Planned, String>) {
            *self.plan.borrow_mut() = answer;
        }

        // 맞추기(3번)가 돌려줄 줄들입니다. 부르지 않은 Fake는 맞추기의 부름을 적지 않습니다.
        fn sync_with(&self, lines: &[&str]) {
            *self.synced.borrow_mut() = Some(lines.iter().map(|line| line.to_string()).collect());
        }

        // 고르기가 불릴 때 상태 파일의 짧은 잠금을 쥐어 Fake 안에 둡니다.
        fn hold_on_plan(&self) {
            self.hold.set(true);
        }

        // 다음 wake가 시작하는 때입니다(Parts.now).
        fn set_start(&self, start: DateTime<Utc>) {
            self.start.set(start);
        }

        fn set_elapsed(&self, elapsed: Duration) {
            self.elapsed.set(elapsed);
        }

        fn set_offline(&self, offline: bool) {
            self.offline.set(offline);
        }

        // 읽은 설정의 안내(cfg.notices)에 더할 글입니다.
        fn extra_notice(&self, text: &str) {
            self.extra.borrow_mut().push(text.to_string());
        }

        fn write_config(&self, text: &str) {
            std::fs::write(self.cfg(), text).unwrap();
        }

        // 표시와 묶음 파일 둘을 지웁니다(없으면 넘어갑니다).
        fn remove_marker(&self) {
            let _ = std::fs::remove_file(devices::marker_path(&self.cfg()));
            let _ = std::fs::remove_file(devices::bound_path(&self.cfg()));
        }

        // (장비, 이름, 상태, 버전)의 줄로 개인 보고서를 씁니다. 뒤처진 줄에는 program.outdated 결과도 넣습니다.
        fn report(&self, rows: &[(&str, &str, ProgramStatus, &str)]) {
            let mut devices: Vec<DeviceSection> = vec![];
            let mut findings = vec![];
            for (device, name, status, version) in rows {
                let row = ProgramVersion {
                    version: Some(version.to_string()),
                    ..ProgramVersion::new(name, *status)
                };
                match devices.iter_mut().find(|s| s.name == *device) {
                    Some(section) => section.programs.push(row),
                    None => devices.push(DeviceSection::read(device, now(), None, vec![row])),
                }
                if *status == ProgramStatus::Behind {
                    findings.push(Finding {
                        host: Some(device.to_string()),
                        ..Finding::new(
                            &format!("program.outdated:{device}/{name}"),
                            Scope::Personal,
                            Menu::Program,
                            Severity::Low,
                            Category::Version,
                            "demo",
                            now() - day() * 2,
                        )
                    });
                }
            }
            let report = Report {
                schema_version: SCHEMA_VERSION,
                file: ReportFile::Personal,
                generated_at: now(),
                projects: vec![],
                devices,
                findings,
                plugins: vec![],
                lookups: vec![],
            };
            write_report(&self.data(), &report).unwrap();
        }

        fn seed(&self, work: impl FnOnce(&mut State)) {
            assert!(
                state::change(&self.data(), now(), ZERO, |s, _| work(s))
                    .saved
                    .is_ok()
            );
        }

        fn weekly_done(&self) {
            self.seed(|s| s.last_weekly = Some(now() - day()));
        }

        // 저장된 목록의 알림 키마다 알린 키의 표에 줄을 둡니다.
        fn tell_all(&self) {
            self.seed(|s| {
                let keys: Vec<String> = s
                    .list
                    .iter()
                    .flat_map(|list| &list.notices)
                    .map(|n| n.key.clone())
                    .collect();
                for key in keys {
                    s.told.insert(
                        key,
                        ToldEntry {
                            first: now(),
                            missed: 0,
                            last: None,
                        },
                    );
                }
            });
        }

        fn wake(&self) -> Woke {
            let (cfg, data) = (self.cfg(), self.data());
            let load = || -> anyhow::Result<Loaded> {
                let mut loaded = Config::load_telling(&cfg)?;
                loaded
                    .cfg
                    .notices
                    .extend(self.extra.borrow().iter().cloned());
                Ok(loaded)
            };
            let check = || {
                self.calls.borrow_mut().push("check");
                let mut answers = self.checks.borrow_mut();
                if answers.len() > 1 {
                    answers.remove(0)
                } else {
                    answers[0].clone()
                }
            };
            let plan = || {
                self.calls.borrow_mut().push("plan");
                if self.hold.get() {
                    *self.held.borrow_mut() = lock_within(&data.join(state::LOCK), ZERO).unwrap();
                }
                self.plan.borrow().clone()
            };
            let stamp =
                |t: DateTime<Utc>| list::stamp(t, &FixedOffset::east_opt(9 * 3600).unwrap());
            let day = |t: DateTime<Utc>| {
                t.with_timezone(&FixedOffset::east_opt(9 * 3600).unwrap())
                    .date_naive()
            };
            let log = |text: &str| self.logged.borrow_mut().push(text.to_string());
            let elapsed = || self.elapsed.get();
            let sleep = |wait: Duration| self.slept.borrow_mut().push(wait);
            let sync = || match self.synced.borrow().clone() {
                Some(lines) => {
                    self.calls.borrow_mut().push("sync");
                    lines
                }
                None => Vec::new(),
            };
            wake(&Parts {
                data_dir: &data,
                config_file: &cfg,
                now: self.start.get(),
                elapsed: &elapsed,
                sleep: &sleep,
                lock_wait: ZERO,
                offline: self.offline.get(),
                load: &load,
                check: &check,
                plan: &plan,
                stamp: &stamp,
                day: &day,
                log: &log,
                sync: &sync,
            })
        }

        fn calls(&self) -> Vec<&'static str> {
            self.calls.borrow().clone()
        }

        fn logged(&self) -> Vec<String> {
            self.logged.borrow().clone()
        }

        fn sleeps(&self) -> Vec<Duration> {
            self.slept.borrow().clone()
        }

        fn state(&self) -> State {
            match state::read(&self.data(), now() + chrono::Duration::hours(1)) {
                Read::Found(state) => *state,
                other => panic!("상태 파일이 읽히지 않았다: {other:?}"),
            }
        }

        fn list(&self) -> SavedList {
            self.state().list.expect("저장된 목록이 없다")
        }

        fn kinds(&self) -> Vec<(Kind, String)> {
            self.list()
                .notices
                .iter()
                .map(|n| (n.kind, n.word.as_str().to_string()))
                .collect()
        }

        fn notes(&self) -> Vec<String> {
            self.list()
                .notices
                .iter()
                .filter(|n| n.kind == Kind::Note)
                .map(|n| n.word.as_str().to_string())
                .collect()
        }

        // 시도 기록 하나를 적습니다.
        fn attempt(&self, device: &str, name: &str, to: &str) {
            let attempt = Attempt {
                device: device.into(),
                name: name.into(),
                to: to.into(),
                started: now(),
                end: None,
                exception: false,
            };
            attempts::change(&self.data(), ZERO, |all| attempts::put(all, attempt)).unwrap();
        }

        fn attempts_bytes(&self) -> Vec<u8> {
            std::fs::read(self.data().join(attempts::FILE)).unwrap()
        }
    }

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    // 고르기를 한 실행만 세는 알린 키 둘(plan:·unfit:)입니다. 목록에는 나오지 않습니다.
    const PLAN_KEYS: [&str; 2] = [
        "plan:demo-book/claude:dates",
        "unfit:demo-book/claude:method",
    ];

    fn plant_plan_keys(f: &Fake) {
        f.seed(|s| {
            for key in PLAN_KEYS {
                s.told.insert(
                    key.into(),
                    ToldEntry {
                        first: now(),
                        missed: 0,
                        last: None,
                    },
                );
            }
        });
    }

    fn plan_keys_missed(f: &Fake) -> [u8; 2] {
        let told = f.state().told;
        PLAN_KEYS.map(|key| told[key].missed)
    }

    fn failed() -> Checked {
        Checked::Failed {
            error: "demo-secret-error /opt/demo-home/x".into(),
            warnings: vec!["demo-secret-warning".into()],
        }
    }

    #[test]
    fn the_first_run_wakes_for_the_weekly_summary() {
        assert_eq!(
            Fake::new().wake(),
            Woke {
                code: 0,
                out: Some("깨움: 올릴 것 0, 새 알림 0, 주간 요약".into()),
                err: None
            }
        );
        // 데이터 폴더가 아직 없는 설치의 첫 실행도 같다(0번이 잠금을 쥐기 전에 폴더를 만든다).
        let f = Fake::new();
        let data = f.cfg().parent().unwrap().parent().unwrap().join("data");
        std::fs::remove_dir_all(&data).unwrap();
        assert_eq!(
            (f.wake().code, data.join("agent.json").is_file()),
            (0, true)
        );
    }

    #[test]
    fn wake_makes_a_missing_data_folder_private() {
        let f = Fake::new();
        let dir = f.data();
        std::fs::remove_dir_all(&dir).unwrap();
        f.wake();
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn an_upgrade_wakes() {
        let f = Fake::new();
        f.weekly_done();
        f.plan_with(Ok(Planned {
            lines: vec![planned("demo-book", "claude", "2.1.97", "2.1.98")],
            error: None,
        }));
        assert_eq!(f.wake().out.as_deref(), Some("깨움: 올릴 것 1, 새 알림 0"));
        let up = &f.state().list.unwrap().upgrades[0];
        assert_eq!(
            [
                up.device.as_str(),
                up.item.as_str(),
                up.from.as_str(),
                up.to.as_str()
            ],
            ["demo-book", "claude", "2.1.97", "2.1.98"]
        );
    }

    #[test]
    fn a_fresh_notice_wakes_and_a_told_one_does_not() {
        let f = Fake::new();
        f.weekly_done();
        // claude 줄도 둔다. 읽힌 구역에 등록한 프로그램의 줄이 없으면 그 항목의 unread(no-row) 알림이 하나 더 생긴다.
        f.report(&[
            ("demo-book", "gh", ProgramStatus::Behind, "2.0.0"),
            ("demo-book", "claude", ProgramStatus::Latest, "2.1.98"),
        ]);
        assert_eq!(f.wake().out.as_deref(), Some("깨움: 올릴 것 0, 새 알림 1"));
        f.tell_all();
        assert_eq!(f.wake().code, 10);
    }

    #[test]
    fn nothing_to_do_exits_10_with_the_fixed_line() {
        let f = Fake::new();
        f.weekly_done();
        assert_eq!(
            f.wake(),
            Woke {
                code: 10,
                out: Some("건너뜀: 할 일이 없습니다".into()),
                err: None
            }
        );
    }

    #[test]
    fn the_weekly_summary_comes_on_the_seventh_local_day() {
        // 지난 주간 요약은 12월 14일 07:03:10(+09:00)에 알렸습니다.
        let run = |start: &str| {
            let f = Fake::new();
            f.seed(|s| s.last_weekly = Some(at("2026-12-14T07:03:10+09:00")));
            f.set_start(at(start));
            (f.wake(), f.list().weekly)
        };
        assert_eq!(
            run("2026-12-21T07:00:00+09:00"),
            (
                Woke {
                    code: 0,
                    out: Some("깨움: 올릴 것 0, 새 알림 0, 주간 요약".into()),
                    err: None
                },
                true
            )
        );
        assert_eq!(
            run("2026-12-20T07:00:00+09:00"),
            (
                Woke {
                    code: 10,
                    out: Some("건너뜀: 할 일이 없습니다".into()),
                    err: None
                },
                false
            )
        );
        // UTC의 날로 세면 지난 요약을 알린 날에서 7일 뒤이고, 시험이 넘기는 날(+09:00)로 세면 6일 뒤입니다.
        assert_eq!(
            run("2026-12-20T23:30:00+09:00"),
            (
                Woke {
                    code: 10,
                    out: Some("건너뜀: 할 일이 없습니다".into()),
                    err: None
                },
                false
            )
        );
    }

    #[test]
    fn each_note_wakes_first_and_then_skips_with_11() {
        let cases: [(&str, Prepare); 7] = [
            ("config", |f| f.write_config("demo = [")),
            ("marker", |f| f.remove_marker()),
            ("check", |f| f.check_with(vec![failed()])),
            ("busy", |f| f.check_with(vec![Checked::Busy])),
            ("plan-error", |f| f.plan_with(Err("demo".into()))),
            ("wake-cut", |f| {
                f.seed(|s| {
                    s.run = Run {
                        started: Some(at("2026-12-21T06:00:00Z")),
                        ended: None,
                    }
                })
            }),
            ("guard", |f| {
                f.seed(|s| s.guard_unseen = Some(at("2026-12-19T07:00:00Z")))
            }),
        ];
        for (word, prepare) in cases {
            let f = Fake::new();
            f.weekly_done();
            prepare(&f);
            let first = f.wake();
            assert_eq!(
                (first.code, f.notes()),
                (0, vec![word.to_string()]),
                "{word}"
            );
            f.tell_all();
            prepare(&f);
            let again = f.wake();
            assert_eq!(again.code, 11, "{word}");
            assert!(
                again
                    .out
                    .unwrap()
                    .starts_with(&format!("건너뜀: 알린 실패가 이어지는 중 ({word}, ")),
                "{word}"
            );
        }
    }

    #[test]
    fn the_11_line_names_the_oldest_note_in_local_time() {
        let f = Fake::new();
        f.weekly_done();
        f.check_with(vec![failed()]);
        f.seed(|s| s.guard_unseen = Some(at("2026-12-19T07:00:00Z")));
        f.wake();
        f.tell_all();
        assert_eq!(
            f.wake().out.as_deref(),
            Some("건너뜀: 알린 실패가 이어지는 중 (guard, 12월 19일 16:00부터)")
        );
    }

    #[test]
    fn an_unreadable_or_invalid_config_lists_only_the_note() {
        let cases: [(String, bool); 2] = [
            ("demo = [".to_string(), true),
            (
                FAKE_CONFIG.replace("update = \"allow\"", "update = \"maybe\""),
                false,
            ),
        ];
        for (text, weekly_done) in cases {
            let f = Fake::new();
            f.report(&[("demo-book", "gh", ProgramStatus::Behind, "2.0.0")]);
            f.write_config(&text);
            if weekly_done {
                f.weekly_done();
            }
            // Loaded는 Debug가 아니어서 unwrap_err 대신 풀어 본다.
            let Err(error) = Config::load_telling(&f.cfg()) else {
                panic!("{text}: 설정이 읽혔다");
            };
            let error = format!("{error:#}");
            f.wake();
            let list = f.list();
            assert_eq!(f.kinds(), [(Kind::Note, "config".to_string())], "{text}");
            assert_eq!(list.weekly, !weekly_done, "{text}");
            assert!(list.upgrades.is_empty(), "{text}");
            assert_eq!(
                (list.withheld, list.others, list.cut),
                (Default::default(), Default::default(), 0),
                "{text}"
            );
            assert!(f.calls().is_empty(), "{text}");
            assert!(
                f.logged().iter().any(|line| line.contains(&error)),
                "{text}: {error}"
            );
        }
    }

    #[test]
    fn a_mark_that_is_not_bound_lists_only_the_note() {
        let cases: [fn(&Fake); 6] = [
            // 없음
            |f| f.remove_marker(),
            // 묶이지 않음
            |f| {
                f.remove_marker();
                devices::write_marker_only(&f.cfg(), "demo-book").unwrap()
            },
            // 어긋남
            |f| machine::testing::set(&f.cfg(), Some(machine::testing::OTHER)),
            // 확인 못 함
            |f| machine::testing::set(&f.cfg(), None),
            // 등록하지 않은 이름
            |f| devices::write_marker(&f.cfg(), "demo-none").unwrap(),
            // 읽지 못한 표시 파일
            |f| {
                f.remove_marker();
                std::fs::create_dir(devices::marker_path(&f.cfg())).unwrap()
            },
        ];
        for (i, prepare) in cases.into_iter().enumerate() {
            let f = Fake::new();
            f.weekly_done();
            f.report(&[("demo-book", "gh", ProgramStatus::Behind, "2.0.0")]);
            prepare(&f);
            assert_eq!(f.wake().code, 0, "{i}");
            let list = f.state().list.unwrap();
            assert_eq!(f.kinds(), [(Kind::Note, "marker".to_string())], "{i}");
            assert!(
                !list.weekly && list.upgrades.is_empty() && list.cut == 0 && f.calls().is_empty(),
                "{i}"
            );
        }
    }

    #[test]
    fn a_bound_mark_goes_on_to_the_check() {
        let f = Fake::new();
        f.wake();
        assert_eq!(f.calls(), ["check", "plan"]);
    }

    #[test]
    fn a_failed_or_busy_check_notes_it_and_neither_sweeps_nor_chooses() {
        for (answer, word) in [(failed(), "check"), (Checked::Busy, "busy")] {
            let f = Fake::new();
            f.weekly_done();
            f.seed(|s| s.last_good_check = Some(now() - day()));
            f.report(&[
                ("demo-book", "gh", ProgramStatus::Behind, "2.0.0"),
                ("demo-book", "claude", ProgramStatus::Latest, "2.1.98"),
            ]);
            f.attempt("demo-book", "claude", "2.1.98");
            let before = f.attempts_bytes();
            f.check_with(vec![answer]);
            f.wake();
            assert_eq!(f.notes(), [word.to_string()], "{word}");
            assert!(
                f.kinds().contains(&(Kind::Newer, "behind".to_string())),
                "{word}"
            );
            assert!(!f.calls().contains(&"plan"), "{word}");
            assert_eq!(f.attempts_bytes(), before, "{word}");
            assert_eq!(f.state().last_good_check, Some(now() - day()), "{word}");
        }
    }

    #[test]
    fn a_good_check_records_its_time() {
        let f = Fake::new();
        f.set_elapsed(Duration::from_secs(30));
        f.wake();
        assert_eq!(
            f.state().last_good_check,
            Some(now() + chrono::Duration::seconds(30))
        );
    }

    #[test]
    fn the_sweep_removes_attempts_whose_version_went_up() {
        let f = Fake::new();
        f.write_config(
            &FAKE_CONFIG.replace("name = \"gh\"\n", "name = \"gh\"\nupdate = \"allow\"\n"),
        );
        f.report(&[("demo-book", "claude", ProgramStatus::Latest, "2.1.98")]);
        f.attempt("demo-book", "claude", "2.1.98");
        f.attempt("demo-book", "gh", "9.0.0");
        f.wake();
        let left: Vec<(String, String)> = attempts::read(&f.data())
            .unwrap()
            .into_iter()
            .map(|a| (a.name, a.to))
            .collect();
        assert_eq!(left, [("gh".to_string(), "9.0.0".to_string())]);
    }

    #[test]
    fn the_installed_version_is_read_from_the_report_of_the_device_scope() {
        let f = Fake::new();
        f.write_config(&format!(
            "{FAKE_CONFIG}\n[[devices]]\nname = \"demo-server\"\nkind = \"server\"\nscope = \"company\"\n"
        ));
        let cfg = Config::load(&f.cfg()).unwrap();
        // 두 보고서 모두에 세 장비의 구역을 두고 버전을 달리 적어, 어느 보고서에서 읽었는지가 드러나게 한다.
        let report = |file: ReportFile, versions: [(&str, &str); 3]| Report {
            schema_version: SCHEMA_VERSION,
            file,
            generated_at: now(),
            projects: vec![],
            devices: versions
                .iter()
                .map(|(device, version)| {
                    let row = ProgramVersion {
                        version: Some(version.to_string()),
                        ..ProgramVersion::new("claude", ProgramStatus::Latest)
                    };
                    DeviceSection::read(device, now(), None, vec![row])
                })
                .collect(),
            findings: vec![],
            plugins: vec![],
            lookups: vec![],
        };
        let personal = report(
            ReportFile::Personal,
            [
                ("demo-book", "1.0.0"),
                ("demo-server", "1.1.0"),
                ("demo-none", "1.2.0"),
            ],
        );
        let local = report(
            ReportFile::Local,
            [
                ("demo-book", "2.0.0"),
                ("demo-server", "2.1.0"),
                ("demo-none", "2.2.0"),
            ],
        );
        let found =
            |device: &str| installed_version(&cfg, Some(&personal), Some(&local), device, "claude");
        assert_eq!(
            [found("demo-book"), found("demo-server"), found("demo-none")],
            [Some("1.0.0".to_string()), Some("2.1.0".to_string()), None]
        );
    }

    #[test]
    fn choosing_is_not_called_without_an_allow_item() {
        let f = Fake::new();
        f.write_config(&FAKE_CONFIG.replace("update = \"allow\"\n", ""));
        f.seed(|s| {
            s.told.insert(
                "plan:demo-book/claude:dates".to_string(),
                ToldEntry {
                    first: now(),
                    missed: 0,
                    last: None,
                },
            );
        });
        f.wake();
        assert_eq!(f.calls(), ["check"]);
        assert_eq!(f.state().told["plan:demo-book/claude:dates"].missed, 1);
    }

    #[test]
    fn a_start_error_or_an_error_without_lines_is_plan_error() {
        let answers = [
            (Err("demo-start-error".to_string()), "demo-start-error"),
            (
                Ok(Planned {
                    lines: vec![],
                    error: Some("demo-inner-error".to_string()),
                }),
                "demo-inner-error",
            ),
        ];
        for (answer, text) in answers {
            let f = Fake::new();
            plant_plan_keys(&f);
            f.plan_with(answer);
            let w = f.wake();
            assert_eq!(f.notes(), ["plan-error".to_string()], "{text}");
            assert!(f.logged().iter().any(|l| l.contains(text)), "{text}");
            assert!(!format!("{:?}{:?}", w.out, w.err).contains(text), "{text}");
            assert_eq!(plan_keys_missed(&f), [0, 0], "{text}");
        }
    }

    #[test]
    fn lines_with_an_error_keep_the_lines_and_add_no_note() {
        let f = Fake::new();
        f.plan_with(Ok(Planned {
            lines: vec![planned("demo-book", "claude", "2.1.97", "2.1.98")],
            error: Some("demo-inner-error".to_string()),
        }));
        f.wake();
        assert_eq!(f.list().upgrades.len(), 1);
        assert!(f.notes().is_empty());
        assert!(f.logged().iter().any(|l| l.contains("demo-inner-error")));
    }

    #[test]
    fn a_standing_guard_mark_stops_choosing_and_carries_the_note() {
        let f = Fake::new();
        f.seed(|s| s.guard_unseen = Some(at("2026-12-19T07:00:00Z")));
        plant_plan_keys(&f);
        f.wake();
        assert_eq!(f.calls(), ["check"]);
        assert_eq!(plan_keys_missed(&f), [0, 0]);
        let keys: Vec<String> = f
            .list()
            .notices
            .iter()
            .filter(|n| n.kind == Kind::Note)
            .map(|n| n.key.clone())
            .collect();
        assert_eq!(keys, ["note:guard@2026-12-19T07:00:00Z".to_string()]);
    }

    #[test]
    fn offline_does_not_choose_and_adds_no_note() {
        let f = Fake::new();
        f.set_offline(true);
        plant_plan_keys(&f);
        f.wake();
        assert_eq!(f.calls(), ["check"]);
        assert!(f.notes().is_empty());
        assert_eq!(plan_keys_missed(&f), [0, 0]);
    }

    #[test]
    fn a_cut_run_takes_the_short_way_once() {
        let f = Fake::new();
        f.report(&[("demo-book", "gh", ProgramStatus::Behind, "2.0.0")]);
        f.seed(|s| {
            s.run = Run {
                started: Some(now() - day()),
                ended: None,
            }
        });
        // 등록에 없는 항목의 기록이라 치우기가 돌면 지운다.
        f.attempt("demo-book", "demo-gone", "1.0.0");
        let before = f.attempts_bytes();
        f.wake();
        assert!(f.calls().is_empty());
        assert_eq!(f.notes(), ["wake-cut".to_string()]);
        assert!(f.kinds().contains(&(Kind::Newer, "behind".to_string())));
        assert_eq!(f.attempts_bytes(), before);
        f.wake();
        assert_eq!(f.calls(), ["check", "plan"]);
        assert!(f.notes().is_empty());
    }

    #[test]
    fn a_broken_state_file_starts_empty_and_logs_it() {
        let f = Fake::new();
        std::fs::write(f.data().join("agent.json"), "not json").unwrap();
        f.report(&[("demo-book", "gh", ProgramStatus::Behind, "2.0.0")]);
        assert_eq!(f.wake().code, 0);
        let list = f.list();
        assert!(!list.notices.is_empty() && list.notices.iter().all(|n| n.fresh));
        assert!(
            f.logged()
                .iter()
                .any(|l| l == "상태 파일(agent.json)을 읽지 못해 빈 것으로 시작합니다")
        );
    }

    #[test]
    fn an_unwritable_state_file_still_decides() {
        let make = || {
            let f = Fake::new();
            f.report(&[("demo-book", "gh", ProgramStatus::Behind, "2.0.0")]);
            f
        };
        let (writable, blocked) = (make(), make());
        std::fs::create_dir(blocked.data().join("agent.json")).unwrap();
        assert_eq!(writable.wake(), blocked.wake());
    }

    #[test]
    fn a_start_mark_that_cannot_be_written_goes_on() {
        let f = Fake::new();
        let _held = lock_within(&f.data().join(state::LOCK), ZERO)
            .unwrap()
            .unwrap();
        assert_eq!(f.wake().code, 0);
        assert_eq!(f.calls(), ["check", "plan"]);
        let logged = f.logged();
        assert!(
            logged
                .iter()
                .any(|l| l.starts_with("상태 파일에 시작함을 적지 못했습니다: ")),
            "{logged:?}"
        );
    }

    #[test]
    fn a_held_run_lock_exits_1_with_the_fixed_text() {
        let f = Fake::new();
        let _held = lock_within(&f.data().join("agent.lock"), ZERO)
            .unwrap()
            .unwrap();
        assert_eq!(
            f.wake(),
            Woke {
                code: 1,
                out: None,
                err: Some("다른 agent wake가 돌고 있습니다".into())
            }
        );
        assert!(f.calls().is_empty());
        assert!(!f.data().join("agent.json").exists());
        assert_eq!(LOCK_WAIT, Duration::from_secs(3));
    }

    #[test]
    fn a_run_lock_that_cannot_be_opened_exits_1_and_logs_why() {
        let f = Fake::new();
        // 잠금 파일 자리에 폴더가 있어 열지 못한다.
        std::fs::create_dir(f.data().join("agent.lock")).unwrap();
        assert_eq!(
            f.wake(),
            Woke {
                code: 1,
                out: None,
                err: Some("system-ops가 뜻밖에 끝났습니다".into())
            }
        );
        let logged = f.logged();
        assert!(
            logged.len() == 1 && logged[0].starts_with("실행 잠금 파일을 열지 못했습니다: "),
            "{logged:?}"
        );
        assert!(f.calls().is_empty());
        assert!(!f.data().join("agent.json").exists());
    }

    #[test]
    fn fresh_the_list_and_the_end_mark_are_saved_together() {
        let f = Fake::new();
        f.report(&[("demo-book", "gh", ProgramStatus::Behind, "2.0.0")]);
        // 목록에 없는 알린 키 하나입니다. 저장하는 실행마다 그 missed가 1 오릅니다.
        f.seed(|s| {
            s.told.insert(
                "lookup:npm".to_string(),
                ToldEntry {
                    first: now(),
                    missed: 0,
                    last: None,
                },
            );
        });
        f.wake();
        let first = f.state();
        assert!(first.list.is_some() && first.run.ended.is_some());
        assert_eq!(first.told["lookup:npm"].missed, 1);
        f.tell_all();
        let before = f.state();
        assert!(!before.told.is_empty());
        f.hold_on_plan();
        f.wake();
        let after = f.state();
        assert_eq!(after.told["lookup:npm"].missed, 1);
        assert_eq!((after.list, after.told), (before.list, before.told));
        assert_eq!(after.run.ended, None);
    }

    #[test]
    fn stdout_is_one_line_for_0_10_11_and_none_for_1() {
        let woke = Fake::new();
        let nothing = Fake::new();
        nothing.weekly_done();
        let skipped = Fake::new();
        skipped.weekly_done();
        skipped.check_with(vec![failed()]);
        skipped.wake();
        skipped.tell_all();
        let busy = Fake::new();
        let _held = lock_within(&busy.data().join("agent.lock"), ZERO)
            .unwrap()
            .unwrap();
        for (f, code) in [(&woke, 0), (&nothing, 10), (&skipped, 11)] {
            let w = f.wake();
            assert_eq!(w.code, code);
            assert!(!w.out.unwrap().contains('\n'), "{code}");
            assert_eq!(w.err, None, "{code}");
        }
        let w = busy.wake();
        assert_eq!((w.code, w.out), (1, None));
    }

    #[test]
    fn nothing_from_the_device_or_the_config_reaches_the_outputs() {
        let f = Fake::new();
        f.check_with(vec![failed()]);
        f.extra_notice("demo-secret-notice");
        f.write_config(&format!(
            "{FAKE_CONFIG}\n[[accepted]]\nid = \"program.eol:demo-book/demo-accepted\"\n"
        ));
        let w = f.wake();
        let shown = format!("{:?}{:?}", w.out, w.err);
        for text in [
            "demo-secret-error",
            "demo-secret-warning",
            "demo-secret-notice",
            "/opt/demo-home",
            "demo-book",
            "claude",
            "demo-accepted",
        ] {
            assert!(!shown.contains(text), "{text}");
        }
        for text in [
            "demo-secret-error",
            "demo-secret-warning",
            "demo-secret-notice",
        ] {
            assert!(f.logged().iter().any(|l| l.contains(text)), "{text}");
        }
    }

    #[test]
    fn the_real_parts_ask_for_the_unattended_check_and_the_dry_run_plan() {
        let own = |text: &str| text.split("mod tests {").next().unwrap().to_string();
        let wake = own(include_str!("wake.rs"));
        assert!(
            wake.contains("CheckOptions::unattended()")
                && wake.contains("Request::allowed(None, false, true)")
                && wake.contains("with_timezone(&chrono::Local).date_naive()")
        );
        for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/agent")).unwrap() {
            let text = own(&std::fs::read_to_string(entry.unwrap().path()).unwrap());
            for needle in [
                concat!("send_", "update"),
                concat!("Request::", "direct"),
                concat!("Request::", "screen"),
                concat!("build_update", "_script"),
                concat!("Up", "Item"),
            ] {
                assert!(!text.contains(needle), "{needle}");
            }
            // 고르기를 짓는 글은 모두 마른 고르기의 꼴이다(진짜로 올리는 --allowed 를 짓는 글이 끼어들면 떨어진다). 시험 밖의 주석에도 다른 꼴을 적지 않는다.
            assert_eq!(
                text.matches(concat!("Request::", "allowed(")).count(),
                text.matches(concat!("Request::", "allowed(None, false, true)"))
                    .count()
            );
        }
    }

    #[test]
    fn the_real_parts_build_the_wake_rules() {
        let own = include_str!("wake.rs").split("mod tests {").next().unwrap();
        assert!(
            own.contains(concat!("Rules::", "wake()"))
                && !own.contains(concat!("Rules::", "human"))
        ); // 사람이 돌릴 때의 규칙을 짓지 않는다
        for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/agent")).unwrap() {
            let entry = entry.unwrap();
            assert!(entry.file_type().unwrap().is_file(), "{:?}", entry.path());
        }
    } // src/agent 아래에 하위 폴더가 없다

    #[test]
    fn the_allowed_commands_do_not_include_project_sync() {
        let allow = include_str!("allow.rs"); // 고치지 않는 파일이다. 봇의 허용 목록에 맞추기 명령이 없음을 글로 본다
        for word in ["project sync", "project", "sync"] {
            assert!(!allow.contains(word), "{word}");
        }
    }

    #[test]
    fn a_busy_check_is_tried_again_every_5_seconds_up_to_90() {
        let f = Fake::new();
        f.check_with(vec![Checked::Busy]);
        f.wake();
        assert_eq!(f.sleeps(), vec![Duration::from_secs(5); 18]);
        assert_eq!(
            (
                f.calls().iter().filter(|c| **c == "check").count(),
                f.notes()
            ),
            (19, vec!["busy".to_string()])
        );
    }

    #[test]
    fn a_check_that_frees_up_in_time_goes_on() {
        let f = Fake::new();
        f.check_with(vec![
            Checked::Busy,
            Checked::Busy,
            Checked::Good { warnings: vec![] },
        ]);
        f.wake();
        assert_eq!(
            (f.sleeps().len(), f.calls(), f.notes()),
            (
                2,
                vec!["check", "check", "check", "plan"],
                Vec::<String>::new()
            )
        );
    }

    #[test]
    fn what_the_check_returned_becomes_good_busy_or_failed() {
        let empty = |file: ReportFile| Report {
            schema_version: SCHEMA_VERSION,
            file,
            generated_at: now(),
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

    #[test]
    fn choosing_is_skipped_at_420_seconds_with_late() {
        let late = Fake::new();
        late.set_elapsed(Duration::from_secs(420));
        late.wake();
        assert_eq!(
            (late.calls(), late.notes()),
            (vec!["check"], vec!["late".to_string()])
        );
        let early = Fake::new();
        early.set_elapsed(Duration::from_secs(419));
        early.wake();
        assert_eq!(
            (early.calls(), early.notes()),
            (vec!["check", "plan"], Vec::<String>::new())
        );
    }

    #[test]
    fn late_does_not_count_for_plan_and_unfit_keys() {
        let f = Fake::new();
        f.set_elapsed(Duration::from_secs(420));
        f.seed(|s| {
            for key in [
                "plan:demo-book/claude:dates",
                "unfit:demo-book/claude:method",
                "lookup:npm",
            ] {
                s.told.insert(
                    key.into(),
                    ToldEntry {
                        first: at("2026-12-20T07:00:00Z"),
                        missed: 0,
                        last: None,
                    },
                );
            }
        });
        f.wake();
        let told = f.state().told;
        assert_eq!(
            [
                told["plan:demo-book/claude:dates"].missed,
                told["unfit:demo-book/claude:method"].missed,
                told["lookup:npm"].missed
            ],
            [0, 0, 1]
        );
    }

    #[test]
    fn late_wakes_first_and_then_skips_with_11() {
        let f = Fake::new();
        f.weekly_done();
        f.set_elapsed(Duration::from_secs(420));
        assert_eq!(f.wake().out.as_deref(), Some("깨움: 올릴 것 0, 새 알림 1"));
        f.tell_all();
        let again = f.wake();
        assert!(
            again.code == 11
                && again
                    .out
                    .unwrap()
                    .starts_with("건너뜀: 알린 실패가 이어지는 중 (late, ")
        );
    }

    #[test]
    fn a_run_past_590_seconds_saves_the_list_without_the_end_mark() {
        let long = Fake::new();
        long.set_elapsed(Duration::from_secs(590));
        let short = Fake::new();
        short.set_elapsed(Duration::from_secs(589));
        assert_eq!(long.wake(), short.wake());
        assert!(long.state().list.is_some() && long.state().run.ended.is_none());
        assert!(short.state().run.ended.is_some());
    }

    #[test]
    fn the_run_after_a_long_one_notes_wake_cut() {
        let f = Fake::new();
        f.set_elapsed(Duration::from_secs(590));
        f.wake();
        // 다음 실행은 다음 날에 시작한다(지난 실행이 적은 시작함 07:09:50보다 앞이면 읽을 때 앞날의 때로 버려진다).
        f.set_start(now() + day());
        f.set_elapsed(Duration::ZERO);
        let before = f.calls().len();
        f.wake();
        assert_eq!(
            (f.calls().len(), f.notes()),
            (before, vec!["wake-cut".to_string()])
        );
    }

    #[test]
    fn the_time_constants_are_3_90_5_420_590() {
        let s = Duration::from_secs;
        assert_eq!(
            [LOCK_WAIT, BUSY_WAIT, BUSY_RETRY, LATE_AFTER, LONG_AFTER],
            [s(3), s(90), s(5), s(420), s(590)]
        );
        assert_eq!(crate::agent::log::MAX_LINES, 500);
    }

    #[test]
    fn wake_trims_both_logs_when_it_ends() {
        let f = Fake::new();
        let many: String = (0..600).map(|i| format!("demo line {i}\n")).collect();
        for file in [log::WAKE_LOG, guard::LOG] {
            std::fs::write(f.data().join(file), &many).unwrap();
        }
        f.wake();
        for file in [log::WAKE_LOG, guard::LOG] {
            let text = std::fs::read_to_string(f.data().join(file)).unwrap();
            assert_eq!(
                (text.lines().count(), text.lines().next()),
                (500, Some("demo line 100")),
                "{file}"
            );
        }
    }

    impl Fake {
        // FAKE_CONFIG 뒤에 글을 붙인 설정을 씁니다.
        fn config_plus(&self, more: &str) {
            self.write_config(&format!("{FAKE_CONFIG}{more}"));
        }

        // 써 둔 개인 보고서에 결과를 더합니다.
        fn more(&self, findings: Vec<Finding>) {
            let mut report = crate::report::read_report(&self.data(), ReportFile::Personal)
                .unwrap()
                .unwrap();
            report.findings.extend(findings);
            write_report(&self.data(), &report).unwrap();
        }

        // 구역 없이 결과만 든 회사 보고서를 씁니다.
        fn local(&self, findings: Vec<Finding>) {
            write_report(
                &self.data(),
                &Report {
                    schema_version: SCHEMA_VERSION,
                    file: ReportFile::Local,
                    generated_at: now(),
                    projects: vec![],
                    devices: vec![],
                    findings,
                    plugins: vec![],
                    lookups: vec![],
                },
            )
            .unwrap();
        }

        // 저장된 목록의 알림 키(글자 차례)
        fn keys(&self) -> Vec<String> {
            let mut keys: Vec<String> = self.list().notices.iter().map(|n| n.key.clone()).collect();
            keys.sort();
            keys
        }
    }

    fn found(id: &str, scope: Scope, menu: Menu, host: Option<&str>, of: Option<&str>) -> Finding {
        Finding {
            host: host.map(String::from),
            project: of.map(String::from),
            ..Finding::new(
                id,
                scope,
                menu,
                Severity::Low,
                Category::Version,
                "demo",
                now() - day(),
            )
        }
    }

    // 수용 목록의 항목 하나와, 이 장비 demo-book에 등록한 도구 하나의 설정 글
    fn accepted(id: &str) -> String {
        format!("\n[[accepted]]\nid = \"{id}\"\n")
    }

    fn tool(name: &str, scope: &str) -> String {
        format!(
            "\n[[items]]\ndevice = \"demo-book\"\nkind = \"tool\"\nname = \"{name}\"\nscope = \"{scope}\"\npath = \"~/tools/{name}\"\n"
        )
    }

    const TOOL_ID: &str = "plugin.behind:demo-book/tool/demo-tools";

    fn tool_result(scope: Scope) -> Finding {
        found(
            TOOL_ID,
            scope,
            Menu::Plugin,
            Some("demo-book"),
            Some("tool/demo-tools"),
        )
    }

    #[test]
    fn the_wake_list_hides_accepted_newer_ended_and_item() {
        let f = Fake::new();
        f.weekly_done();
        let base = format!(
            "\n[[items]]\ndevice = \"demo-book\"\nkind = \"program\"\nname = \"node\"\n{}",
            tool("demo-tools", "personal")
        );
        f.config_plus(&base);
        f.report(&[
            ("demo-book", "claude", ProgramStatus::Latest, "2.1.98"),
            ("demo-book", "gh", ProgramStatus::Behind, "2.60.0"),
            ("demo-book", "node", ProgramStatus::Eol, "18.0.0"),
        ]);
        f.more(vec![tool_result(Scope::Personal)]);
        f.wake();
        assert_eq!(
            f.keys(),
            ["ended:demo-book/node", "newer:demo-book/gh:behind", TOOL_ID]
        ); // 거울: 수용하지 않으면 셋이 실린다
        f.config_plus(&format!(
            "{base}{}{}{}",
            accepted("program.outdated:demo-book/gh"),
            accepted("program.eol:demo-book/node"),
            accepted(TOOL_ID)
        ));
        assert_eq!(
            f.wake(),
            Woke {
                code: 10,
                out: Some(NOTHING_LINE.into()),
                err: None
            }
        ); // 그것만으로는 깨우지 않는다
        let list = f.list();
        assert_eq!(
            (
                list.notices.len(),
                list.withheld.accepted,
                list.withheld.company
            ),
            (0, 3, 0)
        );
    }

    #[test]
    fn an_accepted_program_with_allow_is_still_an_upgrade() {
        let f = Fake::new();
        f.weekly_done();
        f.config_plus(&accepted("program.outdated:demo-book/claude"));
        f.report(&[
            ("demo-book", "claude", ProgramStatus::Behind, "2.1.97"),
            ("demo-book", "gh", ProgramStatus::Latest, "2.60.0"),
        ]);
        f.plan_with(Ok(Planned {
            lines: vec![planned("demo-book", "claude", "2.1.97", "2.1.98")],
            error: None,
        }));
        assert_eq!(
            f.wake(),
            Woke {
                code: 0,
                out: Some("깨움: 올릴 것 1, 새 알림 0".into()),
                err: None
            }
        );
        let list = f.list();
        assert_eq!(
            (
                list.upgrades.len(),
                list.withheld.accepted,
                list.notices.len()
            ),
            (1, 0, 0)
        );
    } // 가30: 수용은 올리기를 가리지 않는다

    #[test]
    fn an_accepted_company_item_counts_as_company_only() {
        let f = Fake::new();
        f.weekly_done();
        f.config_plus(&format!(
            "{}{}",
            tool("demo-tools", "company"),
            accepted(TOOL_ID)
        ));
        f.local(vec![tool_result(Scope::Company)]);
        assert_eq!(f.wake().err, None);
        let list = f.list();
        assert_eq!(
            (
                list.withheld.company,
                list.withheld.accepted,
                list.notices.len()
            ),
            (1, 0, 0)
        );
    } // 가32

    #[test]
    fn an_id_of_a_kind_that_cannot_be_accepted_hides_nothing_and_is_counted() {
        let f = Fake::new();
        f.weekly_done();
        f.config_plus(&format!(
            "{}{}{}",
            accepted("program.unread:demo-book/gh"),
            accepted("program.update-failed:demo-book/claude"),
            accepted("lookup.failed:npm")
        ));
        f.report(&[
            ("demo-book", "claude", ProgramStatus::Latest, "2.1.98"),
            ("demo-book", "gh", ProgramStatus::Unread, "2.60.0"),
        ]);
        f.more(vec![
            found(
                "program.update-failed:demo-book/claude",
                Scope::Personal,
                Menu::Program,
                Some("demo-book"),
                None,
            ),
            found(
                "lookup.failed:npm",
                Scope::Personal,
                Menu::Project,
                None,
                None,
            ),
        ]);
        assert_eq!(f.wake().err, Some(crate::accept::count_line(3)));
        assert_eq!(
            f.keys(),
            [
                "failed:demo-book/claude",
                "lookup:npm",
                "unread:demo-book/gh:unread"
            ]
        ); // 가29: 세 알림은 그대로 실린다
        assert_eq!(f.list().withheld.accepted, 0);
    }

    #[test]
    fn the_wake_list_takes_until_by_the_local_day() {
        let f = Fake::new();
        f.weekly_done();
        f.config_plus(
            "\n[[accepted]]\nid = \"program.outdated:demo-book/gh\"\nuntil = 2026-12-31\n",
        );
        f.report(&[
            ("demo-book", "claude", ProgramStatus::Latest, "2.1.98"),
            ("demo-book", "gh", ProgramStatus::Behind, "2.60.0"),
        ]);
        f.set_start(at("2026-12-30T16:00:00Z"));
        f.wake(); // 지역 12월 31일 01시: 그날까지는 가린다
        assert_eq!((f.keys(), f.list().withheld.accepted), (vec![], 1));
        f.set_start(at("2026-12-31T16:00:00Z"));
        f.wake(); // 지역 1월 1일 01시(UTC로는 아직 31일): 가리지 않는다
        assert_eq!(
            (f.keys(), f.list().withheld.accepted),
            (vec!["newer:demo-book/gh:behind".to_string()], 0)
        );
    }

    #[test]
    fn unmatched_items_go_to_stderr_as_a_count_and_to_the_log_as_ids() {
        let plain = {
            let f = Fake::new();
            f.weekly_done();
            f.wake()
        };
        let f = Fake::new();
        f.weekly_done(); // 맞는 항목 하나와 맞지 않는 둘(뒤의 것은 TOML의 \t로 탭을 넣는다)
        f.config_plus(&format!(
            "{}{}{}",
            accepted("program.outdated:demo-book/gh"),
            accepted("program.eol:demo-gone/gh"),
            accepted("vuln.package:demo-gone/npm/lo\\tdash@1.0.0")
        ));
        let woke = f.wake();
        assert_eq!(
            woke.err.as_deref(),
            Some("수용 목록에 지금의 결과 이름과 맞지 않는 항목 2개 (자세한 것은 agent-wake.log)")
        );
        assert_eq!((woke.code, woke.out), (plain.code, plain.out)); // code와 out은 그 항목이 없을 때와 같다
        for line in [
            "수용 목록의 맞지 않는 항목: program.eol:demo-gone/gh",
            "수용 목록의 맞지 않는 항목: vuln.package:demo-gone/npm/lo\\tdash@1.0.0",
        ] {
            assert!(
                f.logged().iter().any(|l| l == line),
                "{line}: {:?}",
                f.logged()
            );
        }
        assert!(
            !f.logged()
                .iter()
                .any(|l| l.contains("program.outdated:demo-book/gh"))
        ); // 맞는 항목은 기록에 없다
    }

    #[test]
    fn no_unmatched_items_means_no_stderr_line() {
        let odd = accepted("program.eol:demo-gone/gh");
        let f = Fake::new();
        assert_eq!(f.wake().err, None); // 수용 목록이 비었다
        f.config_plus(&accepted("program.outdated:demo-book/gh"));
        assert_eq!(f.wake().err, None); // 맞는 항목뿐이다
        f.config_plus(&odd);
        assert!(f.wake().err.is_some()); // 거울: 맞지 않는 항목은 센다
        f.remove_marker();
        assert_eq!(
            (f.wake().err, f.notes()),
            (None, vec!["marker".to_string()])
        ); // 표시에서 멈춘 실행은 세지 않는다(결정 22)
        f.write_config(&format!("config_version = 99\n{odd}"));
        assert_eq!(
            (f.wake().err, f.notes()),
            (None, vec!["config".to_string()])
        );
    } // 설정에서 멈춘 실행도

    #[test]
    fn the_wake_list_reads_the_visible_reports() {
        let f = Fake::new();
        f.weekly_done();
        // 보고서를 쓸 때의 설정: 개인 프로젝트 demo-blog, 개인 PC demo-mini와 그 프로그램 node, 이 장비의 개인 도구 demo-gone과 demo-moved
        f.config_plus(&format!(
            "\n[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"personal\"\nssh = \"demo-mini-alias\"\n\n[[projects]]\nname = \"demo-blog\"\nscope = \"personal\"\npath = \"~/code/demo-blog\"\n\n[[items]]\ndevice = \"demo-mini\"\nkind = \"program\"\nname = \"node\"\n{}{}",
            tool("demo-gone", "personal"),
            tool("demo-moved", "personal")
        ));
        f.report(&[
            ("demo-book", "claude", ProgramStatus::Latest, "2.1.98"),
            ("demo-book", "gh", ProgramStatus::Latest, "2.60.0"),
            ("demo-mini", "node", ProgramStatus::Behind, "20.0.0"),
        ]);
        let of = |name: &str| {
            found(
                &format!("plugin.behind:demo-book/tool/{name}"),
                Scope::Personal,
                Menu::Plugin,
                Some("demo-book"),
                Some(&format!("tool/{name}")),
            )
        };
        f.more(vec![
            found(
                "vuln.package:demo-blog/npm/lodash@4.17.20",
                Scope::Personal,
                Menu::Project,
                None,
                Some("demo-blog"),
            ),
            of("demo-gone"),
            of("demo-moved"),
        ]);
        f.wake(); // 거울: 그 설정에서는 모두 실리고 세어진다
        assert_eq!(
            (f.keys(), f.list().others.project),
            (
                vec![
                    "newer:demo-mini/node:behind".to_string(),
                    "plugin.behind:demo-book/tool/demo-gone".to_string(),
                    "plugin.behind:demo-book/tool/demo-moved".to_string()
                ],
                1
            )
        );
        // 프로젝트, 장비 demo-mini, 도구 demo-gone을 지우고 demo-moved를 회사로 바꾼다. 다음 실행은 지난번이 끊긴 실행이다(점검 없이 지난 보고서로 목록을 만든다).
        f.config_plus(&tool("demo-moved", "company"));
        f.seed(|s| {
            s.run = Run {
                started: Some(now() - day()),
                ended: None,
            }
        });
        f.wake();
        assert_eq!(f.kinds(), [(Kind::Note, "wake-cut".to_string())]); // 지운 장비, 지운 항목, 회사로 바꾼 항목의 결과는 알림이 아니다
        let list = f.list();
        assert_eq!(
            (
                list.others.project,
                list.withheld.company,
                list.withheld.accepted
            ),
            (0, 0, 0)
        );
    } // 지운 프로젝트의 결과도, 개인 보고서에 남은 회사 항목의 결과도 세지 않는다

    #[test]
    fn the_sync_step_runs_after_the_marker_and_before_the_check() {
        let f = Fake::new();
        f.sync_with(&[]);
        f.wake();
        assert_eq!(f.calls(), ["sync", "check", "plan"]);
    }

    #[test]
    fn the_sync_step_is_skipped_without_a_config_or_marker_and_after_a_cut() {
        let cases: [(&str, Prepare); 3] = [
            ("설정을 읽지 못함", |f| f.write_config("demo = [")),
            ("표시가 없음", |f| f.remove_marker()),
            ("지난번이 끊김", |f| {
                f.seed(|s| {
                    s.run = Run {
                        started: Some(now() - day()),
                        ended: None,
                    }
                })
            }),
        ];
        for (name, prepare) in cases {
            let f = Fake::new();
            f.sync_with(&["demo-line"]);
            prepare(&f);
            f.wake();
            assert!(
                f.calls().is_empty() && !f.logged().iter().any(|line| line == "demo-line"),
                "{name}: {:?}",
                f.calls()
            );
        }
    }

    #[test]
    fn the_sync_step_is_skipped_offline() {
        let f = Fake::new();
        f.sync_with(&["demo-line"]);
        f.set_offline(true);
        f.wake();
        assert_eq!(f.calls(), ["check"]);
        assert!(f.notes().is_empty() && !f.logged().iter().any(|line| line == "demo-line"));
    } // 오프라인의 흐름 그대로이고 쪽지도 기록도 없다(결정 24)

    #[test]
    fn a_failed_sync_does_not_stop_the_check_or_change_the_exit() {
        let (plain, f) = (Fake::new(), Fake::new());
        f.sync_with(&[
            "demo-blog: 받아 오지 못함 (시간 넘김)",
            "복사본을 맞추지 않음: 다른 점검이 이미 돌고 있습니다",
        ]);
        assert_eq!(f.wake(), plain.wake()); // 종료 코드와 두 줄이 맞추기 없는 실행과 같다
        assert_eq!(
            (f.calls(), f.kinds()),
            (vec!["sync", "check", "plan"], plain.kinds())
        );
    } // 점검과 고르기가 그대로 돌았고 알림과 쪽지도 같다

    #[test]
    fn the_sync_lines_go_to_the_wake_log_only() {
        let (f, lines) = (
            Fake::new(),
            [
                "demo-blog: 받아 옴 (main 0123abc)",
                "demo-site: 받아 오지 못함 (닿지 못함)",
            ],
        );
        f.sync_with(&lines);
        let (woke, logged) = (f.wake(), f.logged());
        let first = logged
            .iter()
            .position(|line| line == lines[0])
            .expect("첫 줄이 기록에 없다");
        assert_eq!(logged[first..first + 2], lines); // 받은 차례대로 이어 적혔다
        let shown = format!("{:?} {:?} {:?}", woke.out, woke.err, f.state());
        assert!(
            !shown.contains("demo-blog") && !shown.contains("demo-site"),
            "{shown}"
        );
    } // 표준 출력·오류의 줄과 저장된 상태(목록)에는 없다

    // program.vuln 결과 하나입니다(host는 장비, 메뉴는 프로그램).
    fn vuln_found(name: &str, severity: Severity) -> Finding {
        let vuln = crate::model::ProgramVuln {
            count: 1,
            unfixed: 0,
            fixed: Some("2.0.1".into()),
            mark: "0a1b2c3d".into(),
            malicious: false,
        };
        Finding {
            severity,
            category: Category::Security,
            program_vuln: Some(vuln),
            ..found(
                &format!("program.vuln:demo-book/{name}"),
                Scope::Personal,
                Menu::Program,
                Some("demo-book"),
                None,
            )
        }
    }

    impl Fake {
        // 진짜 짝으로 알립니다: 목록의 JSON 꼴이 내주고(give_json) 알렸음으로 적는 명령(told::told)이 적습니다. 둘 다 when에 돕니다.
        fn give_and_tell(&self, when: &str) {
            let (data, when) = (self.data(), at(when));
            crate::agent::give::give_json(&crate::agent::give::Env {
                data_dir: &data,
                now: when,
                claudecode: false,
                cwd: None,
                lock_wait: ZERO,
            });
            let told = crate::agent::told::told(&data, when, ZERO);
            assert!(
                matches!(told, Ok(crate::agent::told::Told::Marked { .. })),
                "{told:?}"
            );
        }

        // when에 깨워 (표준 출력의 줄, 저장된 목록의 vuln 알림이 새 것인지)를 돌려줍니다.
        fn wake_at(&self, when: &str) -> (Option<String>, Option<bool>) {
            self.set_start(at(when));
            let out = self.wake().out;
            let vuln = self
                .list()
                .notices
                .iter()
                .find(|n| n.kind == Kind::Vuln)
                .map(|n| n.fresh);
            (out, vuln)
        }
    }

    // L6, L12: 이어 온 결과의 긴급 알림도 다음 날짜에 다시 새 것이고, 봇이 알릴 때까지 새 것으로 남습니다.
    #[test]
    fn an_urgent_carried_vuln_comes_again_on_the_next_local_date_until_it_is_told() {
        let f = Fake::new();
        f.weekly_done(); // 주간 요약의 차례는 12월 27일입니다.
        // gh 줄은 이번에 읽지 못했고(Unread) 지난 점검의 program.vuln 결과가 보고서에 이어져 있습니다.
        f.report(&[
            ("demo-book", "gh", ProgramStatus::Unread, "2.0.0"),
            ("demo-book", "claude", ProgramStatus::Latest, "2.1.98"),
        ]);
        f.more(vec![vuln_found("gh", Severity::Urgent)]);
        let (woke, skipped) = (
            |fresh: usize| Some(wake_line(0, fresh, false)),
            Some(NOTHING_LINE.to_string()),
        );
        assert_eq!(
            f.wake_at("2026-12-22T23:58:00+09:00"),
            (woke(2), Some(true))
        ); // 알린 날: 새 것은 unread와 vuln 둘
        f.give_and_tell("2026-12-22T23:59:00+09:00");
        assert_eq!(
            f.wake_at("2026-12-22T23:59:50+09:00"),
            (skipped, Some(false))
        );
        // 알린 지 70초 뒤이지만 날짜가 바뀌었습니다. 점검이 실패해 지난 보고서로 목록을 만든 실행입니다: 새 것은 vuln과 쪽지 check입니다.
        f.check_with(vec![failed()]);
        assert_eq!(
            f.wake_at("2026-12-23T00:00:10+09:00"),
            (woke(2), Some(true))
        );
        // 봇이 알리지 않고 끝났으면 같은 날짜의 다음 깨움에서도 vuln과 쪽지 check가 새 것입니다.
        assert_eq!(
            f.wake_at("2026-12-23T12:00:00+09:00"),
            (woke(2), Some(true))
        );
        // 봇이 알리지 않고 끝났으면 다음 날에도 새 것입니다(새 것을 정하는 일은 last를 옮기지 않습니다).
        f.check_with(vec![Checked::Good { warnings: vec![] }]);
        assert_eq!(
            f.wake_at("2026-12-24T07:00:00+09:00"),
            (woke(1), Some(true))
        );
    }

    fn lookup_found(source: &str) -> Finding {
        found(
            &format!("lookup.failed:{source}"),
            Scope::Personal,
            Menu::Project,
            None,
            None,
        )
    }
    impl Fake {
        // when으로 읽은 알린 키의 표에서 vuln 키의 줄입니다. state()는 now()에 묶여 있어 뒤의 날의 줄을 읽지 못합니다.
        fn vuln_line(&self, when: &str) -> ToldEntry {
            self.told_line("vuln:", when)
        }

        // 앞머리가 head인 첫 키의 줄입니다.
        fn told_line(&self, head: &str, when: &str) -> ToldEntry {
            let Read::Found(state) = state::read(&self.data(), at(when)) else {
                panic!("상태 파일이 읽히지 않았다")
            };
            let line = state.told.iter().find(|(key, _)| key.starts_with(head));
            line.unwrap_or_else(|| panic!("{head} 키의 줄이 없다"))
                .1
                .clone()
        }

        // 저장된 목록의 알림마다 (키, 새 것인지)입니다. 키의 차례입니다.
        fn fresh_keys(&self) -> Vec<(String, bool)> {
            let notices = self.list().notices.into_iter();
            let mut keys: Vec<_> = notices.map(|n| (n.key, n.fresh)).collect();
            keys.sort();
            keys
        }
    }

    // OSV 조회의 실패가 이어지면 그 알림은 날마다 다시 새 것입니다. 그 사이 다른 알림 때문에 알려도 밀리지 않고, 조회가 다시 되면 사라집니다.
    #[test]
    fn a_failed_osv_lookup_comes_again_every_day_until_it_works() {
        let f = Fake::new();
        f.weekly_done(); // 주간 요약의 차례는 12월 27일입니다.
        let rows = [
            ("demo-book", "gh", ProgramStatus::Latest, "2.0.0"),
            ("demo-book", "claude", ProgramStatus::Latest, "2.1.98"),
        ];
        f.report(&rows);
        f.more(vec![lookup_found("osv"), lookup_found("kev")]);
        let (woke, skipped) = (
            |fresh: usize| Some(wake_line(0, fresh, false)),
            Some(NOTHING_LINE.to_string()),
        );
        let list = |keys: &[(&str, bool)]| -> Vec<(String, bool)> {
            keys.iter().map(|(k, new)| (k.to_string(), *new)).collect()
        };
        let osv_last = |when: &str| f.told_line("lookup:osv", when).last;
        // 알린 날: 둘 다 새 것
        assert_eq!(f.wake_at("2026-12-22T07:00:00+09:00").0, woke(2));
        f.give_and_tell("2026-12-22T07:03:10+09:00");
        let first = Some(at("2026-12-22T07:00:00+09:00"));
        assert_eq!(osv_last("2026-12-22T07:03:10+09:00"), first);
        assert_eq!(f.wake_at("2026-12-22T12:00:00+09:00").0, skipped);
        // 같은 날 다른 알림(npm)이 생겨 봇이 깨어나 알립니다. osv는 새 것이 아니고 그 last는 옮겨지지 않습니다.
        f.more(vec![lookup_found("npm")]);
        assert_eq!(f.wake_at("2026-12-22T20:00:00+09:00").0, woke(1));
        assert_eq!(
            f.fresh_keys(),
            list(&[
                ("lookup:kev", false),
                ("lookup:npm", true),
                ("lookup:osv", false)
            ])
        );
        f.give_and_tell("2026-12-22T20:03:10+09:00");
        assert_eq!(osv_last("2026-12-22T20:03:10+09:00"), first);
        // 다음 날과 그다음 날: osv만 다시 새 것이고, 새 것으로 내줬으므로 last가 옮겨집니다.
        for date in ["2026-12-23", "2026-12-24"] {
            let (made, told) = (
                format!("{date}T06:59:00+09:00"),
                format!("{date}T07:03:10+09:00"),
            );
            assert_eq!(f.wake_at(&made).0, woke(1), "{date}");
            assert_eq!(
                f.fresh_keys(),
                list(&[
                    ("lookup:kev", false),
                    ("lookup:npm", false),
                    ("lookup:osv", true)
                ]),
                "{date}"
            );
            f.give_and_tell(&told);
            assert_eq!(osv_last(&told), Some(at(&made)), "{date}");
        }
        // 조회가 다시 되면 알림이 없습니다.
        f.report(&rows);
        assert_eq!(f.wake_at("2026-12-25T07:00:00+09:00").0, skipped);
        assert_eq!(f.fresh_keys(), list(&[]));
    }

    // L12: 높음은 사흘 뒤의 날짜에 다시 새 것이고, 그 사이 다른 알림 때문에 알려도 밀리지 않습니다. 주간 요약으로 내준 날부터는 다시 셉니다.
    #[test]
    fn a_high_vuln_comes_again_on_the_third_local_date_counted_from_the_last_telling() {
        let f = Fake::new();
        f.seed(|s| s.last_weekly = Some(at("2026-12-19T07:03:10+09:00"))); // 주간 요약의 차례는 12월 26일입니다.
        f.report(&[
            ("demo-book", "gh", ProgramStatus::Latest, "2.0.0"),
            ("demo-book", "claude", ProgramStatus::Latest, "2.1.98"),
        ]);
        f.more(vec![vuln_found("gh", Severity::High)]);
        let (woke, skipped) = (
            |fresh: usize| Some(wake_line(0, fresh, false)),
            Some(NOTHING_LINE.to_string()),
        );
        let said = |when: &str| ToldEntry {
            first: at("2026-12-22T07:03:10+09:00"),
            missed: 0,
            last: Some(at(when)),
        };
        assert_eq!(
            f.wake_at("2026-12-22T07:00:00+09:00"),
            (woke(1), Some(true))
        ); // 알린 날
        f.give_and_tell("2026-12-22T07:03:10+09:00");
        assert_eq!(
            f.wake_at("2026-12-22T23:59:50+09:00"),
            (skipped.clone(), Some(false))
        ); // 그날의 끝
        // 다음 날과 이틀 뒤: 다른 알림이 새로 생겨 봇이 깨어나 알립니다. vuln은 새 것이 아니고 그 last는 밀리지 않습니다.
        for (date, source) in [("2026-12-23", "npm"), ("2026-12-24", "github")] {
            f.more(vec![lookup_found(source)]);
            assert_eq!(
                f.wake_at(&format!("{date}T07:00:00+09:00")),
                (woke(1), Some(false)),
                "{date}"
            );
            f.give_and_tell(&format!("{date}T07:03:10+09:00"));
            assert_eq!(
                f.vuln_line(&format!("{date}T07:03:10+09:00")),
                said("2026-12-22T07:00:00+09:00"),
                "{date}"
            );
        }
        // 사흘 뒤의 날짜: 72시간에서 1분 모자라지만 새 것입니다. 새 것으로 내줬으므로 last가 옮겨집니다.
        assert_eq!(
            f.wake_at("2026-12-25T06:59:00+09:00"),
            (woke(1), Some(true))
        );
        f.give_and_tell("2026-12-25T07:03:10+09:00");
        assert_eq!(
            f.vuln_line("2026-12-25T07:03:10+09:00"),
            said("2026-12-25T06:59:00+09:00")
        );
        // 주간 요약의 날: vuln은 새 것이 아니지만 주간 요약으로 내줬으므로 last가 옮겨집니다.
        assert_eq!(
            f.wake_at("2026-12-26T07:00:00+09:00"),
            (Some(wake_line(0, 0, true)), Some(false))
        );
        f.give_and_tell("2026-12-26T07:03:10+09:00");
        assert_eq!(
            f.vuln_line("2026-12-26T07:03:10+09:00"),
            said("2026-12-26T07:00:00+09:00")
        );
        // 25일에서 세면 28일이 차례이지만, 주간 요약으로 알린 26일에서 다시 세어 29일입니다(자정 바로 뒤).
        assert_eq!(
            f.wake_at("2026-12-28T07:00:00+09:00"),
            (skipped, Some(false))
        );
        assert_eq!(
            f.wake_at("2026-12-29T00:00:10+09:00"),
            (woke(1), Some(true))
        );
    }

    // 목록은 자정 앞에 만들고 알렸다고 적는 것은 자정 뒤인 실행이 날마다 이어져도 긴급은 날마다 새 것입니다.
    #[test]
    fn a_run_across_midnight_still_tells_urgent_every_day() {
        let f = Fake::new();
        f.weekly_done(); // 주간 요약의 차례는 12월 27일입니다.
        f.report(&[
            ("demo-book", "gh", ProgramStatus::Latest, "2.0.0"),
            ("demo-book", "claude", ProgramStatus::Latest, "2.1.98"),
        ]);
        f.more(vec![vuln_found("gh", Severity::Urgent)]);
        for (made, told) in [
            ("2026-12-22T23:58:00+09:00", "2026-12-23T00:03:10+09:00"),
            ("2026-12-23T23:58:00+09:00", "2026-12-24T00:03:10+09:00"),
            ("2026-12-24T23:58:00+09:00", "2026-12-25T00:03:10+09:00"),
        ] {
            assert_eq!(
                f.wake_at(made),
                (Some(wake_line(0, 1, false)), Some(true)),
                "{made}"
            );
            f.give_and_tell(told);
            assert_eq!(f.vuln_line(told).last, Some(at(made)), "{told}");
        }
    }
}
