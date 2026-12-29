// agent wake: 오르카가 봇을 깨우기 전에 돌리는 먼저 확인입니다(설계 6.2). 실행 잠금 → 설정 → 표시 → 깨끗한 복사본 맞추기
// → 점검(원격을 견주지 않음) (이 둘은 잘 끝난 check --unattended를 처음 쓰는 실행이면 건너뜀) → 시도 기록 치우기 → 항목마다의 사실 모으기와 마른 고르기 → 알림의 표 → 새 것 → 상태 파일 저장의 차례로 돌고, 종료 코드 0·10·11로 깨울지를 알립니다.
// 아무것도 올리지 않습니다. 고르기는 지금의 update 함수의 마른 실행 그대로이고 여기서 다시 짓지 않습니다.
// 표준 출력과 표준 오류에는 고정된 글만 실립니다(이 파일의 글, quiet::UNEXPECTED, 수용 목록의 수를 세는 한 줄 accept::count_line). 점검의 경고, 설정의 안내, 오류 글, 맞지 않는 수용 항목의 id, 복사본을 맞춘 줄은 agent-wake.log에만 남깁니다.

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use crate::accept;
use crate::agent::did::{self, Did};
use crate::agent::fresh::{self, RunFacts};
use crate::agent::items::{self, Draft, Tries};
use crate::agent::log::{self, WAKE_LOG};
use crate::agent::model::{Handed, Kind, NoteWord, SavedList, Word};
use crate::agent::notice::{self, Inputs, Note};
use crate::agent::orders::{self, Look};
use crate::agent::runs;
use crate::agent::state::{self, Run, Was};
use crate::agent::unattended::{Checked, NotReady, Real, Steps, Went, ready, two_steps};
use crate::agent::{guard, list, quiet};
use crate::check;
use crate::config::{Config, ItemKind, Loaded, Opinion};
use crate::flock::lock_within;
use crate::net::cache::create_private_dir;
use crate::net::token;
use crate::report::{DeviceSection, Report};
use crate::update::attempts::{self, Attempt};
use crate::update::gather::{Answer, Ask};
use crate::update::{self, line::Line};

// 데이터 폴더 안의 실행 잠금 파일입니다. agent wake만 쥡니다.
pub const LOCK: &str = "agent.lock";
// 실행 잠금을 기다리는 윗값입니다.
pub const LOCK_WAIT: Duration = Duration::from_secs(3);
// 시작한 지 이만큼 지났으면 더 묻지도 고르지도 않고 쪽지 late를 싣습니다.
pub const LATE_AFTER: Duration = Duration::from_secs(420);
// 저장하는 때에 시작한 지 이만큼 지났으면 "끝남"을 적지 않습니다(다음 실행이 wake-cut을 싣습니다).
pub const LONG_AFTER: Duration = Duration::from_secs(590);
// 처리 봇에게 넘긴 것이 이만큼이 되도록 기다리면 쪽지 orders-waiting을 싣습니다.
const ORDER_WAIT: chrono::Duration = chrono::Duration::hours(24);
// 실행 잠금을 쥐지 못했을 때 표준 오류에 쓰는 글입니다.
pub const BUSY_TEXT: &str = "다른 agent wake가 돌고 있습니다";
// 할 일이 없을 때의 한 줄입니다.
pub const NOTHING_LINE: &str = "건너뜀: 할 일이 없습니다";

// 상태 파일이 깨져 빈 것으로 시작할 때 기록에 남기는 글입니다.
const BROKEN_TEXT: &str = "상태 파일(agent.json)을 읽지 못해 빈 것으로 시작합니다";

// 사실 모으기와 마른 고르기의 결과입니다. lines가 None이면 시간이 지나 고르지 않은 것이고, error는 줄과 함께 온 안쪽 오류의 글입니다.
// answers는 물은 차례의 답입니다.
#[derive(Clone, Debug)]
pub struct Planned {
    pub lines: Option<Vec<Line>>,
    pub error: Option<String>,
    pub answers: Vec<Answer>,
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
    // 실행 잠금과 짧은 잠금 셋(상태 파일, 시도 기록, 사람 없이 돈 점검의 기록)을 기다리는 윗값입니다.
    pub lock_wait: Duration,
    pub offline: bool,
    pub load: &'a dyn Fn() -> anyhow::Result<Loaded>,
    pub check: &'a dyn Fn() -> Checked,
    // 물음마다의 사실을 모으고, 올려도 됨인 항목을 마른 실행으로 고릅니다. Err는 시작하지 못한 까닭(StartError)의 글입니다.
    pub plan: &'a dyn Fn(&[Ask]) -> Result<Planned, String>,
    // 바깥에 묻지 않을 이름의 무늬입니다. 점검이 쓰는 것과 같아야 합니다(설정의 무늬만이면 사설 꾸러미의 이름이 조회로 나갑니다).
    pub private: &'a dyn Fn(&Config) -> Vec<String>,
    // 이 장비의 지역 시각 `M월 D일 HH:MM`입니다.
    pub stamp: &'a dyn Fn(DateTime<Utc>) -> String,
    // 이 장비의 지역 날짜입니다(주간 요약의 날을 세고, 수용 목록의 until을 이 날짜로 보고, 프로그램의 취약점 알림과 취약점·최신 조회 실패의 알림이 다시 새 것이 되는 날을 셉니다).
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

// 코드 0의 줄입니다. settled는 봇이 깔 때가 된 항목의 수입니다.
pub fn wake_line(settled: usize, fresh: usize, weekly: bool) -> String {
    let line = format!("깨움: 올릴 것 {settled}, 새 알림 {fresh}");
    if weekly {
        format!("{line}, 주간 요약")
    } else {
        line
    }
}

// 코드 11의 줄입니다. word는 쪽지의 낱말, since는 그 쪽지가 이어지기 시작한 때의 지역 시각입니다.
// 쪽지 orders-waiting의 since는 넘긴 것들이 하루를 넘긴 때 가운데 가장 늦은 것입니다.
pub fn skip_line(word: &str, since: &str) -> String {
    format!("건너뜀: 알린 실패가 이어지는 중 ({word}, {since}부터)")
}

// 실행 하나를 돌립니다(설계 6.2의 0~10). 아무것도 올리지 않습니다.
pub fn wake(parts: &Parts) -> Woke {
    let exact = || parts.now + chrono::Duration::from_std((parts.elapsed)()).unwrap_or_default();
    let now = || state::secs(exact());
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
    // 지난 목록과 지난번이 끊겼는지를 꺼내고 "시작함"을 적습니다.
    let started = now();
    let opened = state::change(parts.data_dir, started, parts.lock_wait, |s, was| {
        let last = (s.list.clone(), s.run.cut(), was);
        s.run = Run {
            started: Some(started),
            ended: None,
        };
        last
    });
    let (prev, cut, was) = opened.out;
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

    // 1·2. 설정을 읽고 검사합니다. 이 장비 표시는 이 기계에 묶였고 등록한 장비를 가리켜야 합니다.
    // 안내와 오류 글은 기록에만 보냅니다.
    let loaded = match ready(parts.load, parts.log) {
        Ok(loaded) => Some(loaded),
        Err(why) => {
            notes.push(note(match why {
                NotReady::Config => NoteWord::Config,
                NotReady::Marker => NoteWord::Marker,
            }));
            None
        }
    };

    let mut facts = RunFacts {
        good_check: false,
        planned: false,
    };
    let mut good_at = None;
    let mut unmatched = 0;
    // 항목의 초안과 그 답입니다. 좋은 점검이 아니거나 오프라인이면 None이고, 그때는 항목이 비고 처음 본 때의 표도 그대로입니다.
    let mut gathered: Option<(Vec<Draft>, Vec<Answer>)> = None;
    // 표를 지은 보고서 둘(personal, local)입니다. 저장할 때 새로 읽은 최신을 알림에 맞추는 데 다시 봅니다.
    let mut reports: (Option<Report>, Option<Report>) = (None, None);
    let built = match &loaded {
        // 1·2번에서 멈춘 목록은 쪽지뿐입니다.
        None => notice::notes_only(&notes, prev.as_ref(), now()),
        Some(loaded) => {
            let cfg = &loaded.cfg;
            let mut plan_lines: Option<Vec<Line>> = None;
            // 지난번이 끊겼으면 3~6을 하지 않고 지난 보고서로 목록을 만듭니다.
            if !cut {
                // 3·4. 깨끗한 복사본 맞추기(8.5, 오프라인이면 하지 않음)와 점검. 줄과 경고와 오류 글은 깨움 기록에만 적습니다.
                // 복사본을 받아 오지 못해도 쪽지를 싣지 않고 아래의 흐름은 그대로입니다.
                // 잘 끝난 check --unattended를 처음 쓰는 실행이면(보고서와 봇의 기록이 그 뒤로 바뀌지 않았을 때만) 둘 다 하지 않고,
                // 그 점검이 끝난 때를 잘 끝난 점검의 때로 남깁니다.
                if let Some(ended) = take_run(parts, cfg, now()) {
                    facts.good_check = true;
                    good_at = Some(ended);
                } else {
                    match two_steps(&Steps {
                        offline: parts.offline,
                        sleep: parts.sleep,
                        sync: parts.sync,
                        check: parts.check,
                        log: parts.log,
                    }) {
                        Went::Good => {
                            facts.good_check = true;
                            good_at = Some(now());
                        }
                        Went::Busy => notes.push(note(NoteWord::Busy)),
                        Went::Failed => notes.push(note(NoteWord::Check)),
                    }
                }
            }
            let (personal, local) = notice::read_reports(parts.data_dir, parts.config_file, cfg);
            if facts.good_check {
                // 5. 방금 읽은 버전으로 시도 기록을 치웁니다.
                sweep(parts, cfg, personal.as_ref(), local.as_ref());
                // 6. 항목마다의 사실 모으기와 마른 고르기. 조회 하나를 함께 씁니다. 오프라인은 묻지도 고르지도 않고 쪽지도 없습니다.
                if !parts.offline {
                    let private = (parts.private)(cfg);
                    let drafts = items::drafts(cfg, personal.as_ref(), local.as_ref(), &private);
                    let asks: Vec<Ask> = drafts.iter().map(|draft| draft.ask.clone()).collect();
                    // 모자라는 답은 아무것도 읽지 못한 것이 됩니다(items::settle).
                    let mut answers = Vec::new();
                    let is_late = || (parts.elapsed)() >= LATE_AFTER;
                    let allowed = has_allowed_program(cfg);
                    // 고를 항목이 없으면 고르기를 한 실행과 같습니다.
                    facts.planned = !allowed;
                    if asks.is_empty() && !allowed {
                        // 물을 것도 고를 것도 없습니다.
                    } else if is_late() {
                        log("시작한 지 420초가 지나 이번에는 묻지도 고르지도 않았습니다");
                        notes.push(note(NoteWord::Late));
                    } else {
                        match (parts.plan)(&asks) {
                            Ok(planned) => {
                                answers = planned.answers;
                                // 고르지 않았거나, 물은 것이 있는데 끝났을 때 늦었으면 묻지 못한 칸이 있을 수 있습니다.
                                if planned.lines.is_none() || (!asks.is_empty() && is_late()) {
                                    log(
                                        "시작한 지 420초가 지나 남은 물음이나 고르기를 하지 않았을 수 있습니다",
                                    );
                                    notes.push(note(NoteWord::Late));
                                }
                                match (planned.lines, planned.error) {
                                    (Some(lines), Some(error)) if lines.is_empty() => {
                                        log(&format!("고르기가 줄 없이 끝났습니다: {error}"));
                                        notes.push(note(NoteWord::PlanError));
                                    }
                                    (lines, error) => {
                                        if let Some(error) = error {
                                            log(&format!("고르기의 안쪽 오류: {error}"));
                                        }
                                        facts.planned |= lines.is_some();
                                        plan_lines = lines;
                                    }
                                }
                            }
                            Err(error) => {
                                log(&format!("고르기를 시작하지 못했습니다: {error}"));
                                notes.push(note(NoteWord::PlanError));
                            }
                        }
                    }
                    gathered = Some((drafts, answers));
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
            // 처리 봇에게 넘긴 것은 한 번만 봅니다. 점검을 하지 못한 실행도 쪽지는 정합니다. 넘긴 때는 초 아래까지 적혀 있어
            // 자르지 않은 지금으로 봅니다(자르면 방금 넘긴 것이 앞날의 것이 되어 버린 것으로 보입니다).
            let looked = exact();
            let mut orders = orders::look(cfg, parts.data_dir, parts.config_file, looked)
                .unwrap_or_else(|orders::Unreadable| {
                    log("넘긴 것(agent-orders.json)이나 봇의 기록을 읽지 못했습니다");
                    notes.push(note(NoteWord::State));
                    Vec::new()
                });
            // 지운 항목이나 봇이 깔지 않게 된 항목은 보지 않습니다. 그것 때문에 쪽지가 끝없이 남지 않게 합니다.
            orders.retain(|look| look.yours);
            notes.extend(order_notes(&orders, looked));
            if let Some((drafts, answers)) = &mut gathered {
                let did = did::read(parts.data_dir).unwrap_or_else(|_| {
                    log("봇의 기록(agent-did.json)을 읽지 못해 빈 것으로 봅니다");
                    // 넘긴 것이 없으면 위의 look이 이 파일을 읽지 않아 여기서도 싣습니다. 둘 다 실어도 키가 같아 목록에는 하나입니다.
                    notes.push(note(NoteWord::State));
                    Vec::new()
                });
                let (personal, local) = (personal.as_ref(), local.as_ref());
                fill_last(cfg, personal, local, (&did, &tried), drafts, answers, now());
                fill_order(drafts, &orders);
            }
            let built = notice::build(&Inputs {
                cfg,
                personal: personal.as_ref(),
                local: local.as_ref(),
                plan: plan_lines.as_deref(),
                attempts: &tried,
                notes: &notes,
                prev: prev.as_ref(),
                accepted: &|id: &str| accept::accepts(&cfg.accepted, id, today),
                now: now(),
            });
            reports = (personal, local);
            built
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
        // 항목을 먼저 마칩니다: 새 것은 새로 읽은 최신으로 정합니다.
        let mut items = match (gathered, &loaded) {
            (Some((drafts, answers)), Some(loaded)) => {
                let cfg = &loaded.cfg;
                let items = items::settle(drafts, &answers, &mut s.seen, cfg, made);
                let today = (parts.day)(made);
                let inputs = Inputs {
                    cfg,
                    personal: reports.0.as_ref(),
                    local: reports.1.as_ref(),
                    plan: None,
                    attempts: &[],
                    notes: &[],
                    prev: prev.as_ref(),
                    accepted: &|id: &str| accept::accepts(&cfg.accepted, id, today),
                    now: made,
                };
                notice::follow_items(&mut built, &items, &inputs);
                items
            }
            _ => Vec::new(),
        };
        fresh::settle_fresh(
            &mut s.told,
            &mut built.notices,
            &facts,
            &built.uncompared,
            made,
            parts.day,
        );
        let weekly = fresh::weekly_due(s.last_weekly, made, parts.day);
        items::fill_told(&mut items, &s.told);
        let list = list::saved(built, items, made, weekly);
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
    // 실행 잠금을 놓기 전에 두 기록을 끝 500줄과 5,000줄로 줄입니다. 줄이는 사이에 덧붙은 줄은 잃을 수 있습니다.
    log::trim(parts.data_dir, log::WAKE_LOG, log::MAX_LINES);
    log::trim(parts.data_dir, guard::LOG, log::GUARD_LINES);
    if unmatched > 0 {
        return Woke {
            err: Some(accept::count_line(unmatched)),
            ..woke
        };
    }
    woke
}

// 사람 없이 돈 점검의 결과를 이번에 쓰면 그 점검이 끝난 때입니다. None이면 스스로 맞추고 점검합니다.
// 쓸 것이 없으면 기록에 아무것도 적지 않습니다. 오프라인이면 보지 않습니다.
// 쓸 만한 줄이 있어도 보고서나 봇의 기록이 그 점검이 끝난 뒤에 바뀌었거나 읽히지 않으면, 줄은 그대로 두고 그렇다고 기록에 적습니다.
fn take_run(parts: &Parts, cfg: &Config, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    if parts.offline {
        return None;
    }
    let unchanged = |ended: DateTime<Utc>| {
        let same = reports_unchanged_since(parts, cfg, ended) && bot_idle_since(parts, ended);
        if !same {
            let stamp = (parts.stamp)(ended);
            (parts.log)(&format!(
                "사람 없이 돈 점검({stamp}에 끝남) 뒤에 보고서나 봇의 기록이 바뀌었거나 읽히지 않아 스스로 점검합니다"
            ));
        }
        same
    };
    match runs::take(parts.data_dir, now, parts.lock_wait, &unchanged) {
        Ok(Some(ended)) => {
            let stamp = (parts.stamp)(ended);
            (parts.log)(&format!(
                "사람 없이 돈 점검({stamp}에 끝남)의 결과를 씁니다"
            ));
            Some(ended)
        }
        Ok(None) => None,
        Err(e) => {
            (parts.log)(&format!(
                "사람 없이 돈 점검을 쓴 것으로 적지 못해 스스로 점검합니다: {e:#}"
            ));
            None
        }
    }
}

// 읽힌 보고서가 하나는 있고, 그 가운데 ended보다 뒤에 바뀐 것이 없는지입니다. 두 때를 초까지로 잘라 견줍니다.
fn reports_unchanged_since(parts: &Parts, cfg: &Config, ended: DateTime<Utc>) -> bool {
    let (personal, local) = notice::read_reports(parts.data_dir, parts.config_file, cfg);
    let last = [personal, local]
        .iter()
        .flatten()
        .map(|report| state::secs(report.generated_at))
        .max();
    last.is_some_and(|last| last <= state::secs(ended))
}

// 봇의 기록에 ended보다 뒤의 줄이 없는지입니다(결과는 가리지 않음). 깔기는 보고서를 다시 쓰지 않아 보고서의 때로는 가려지지 않습니다.
// 두 때를 초까지로 잘라 견줍니다. 파일이 없으면 참이고, 있는데 읽지 못하면 거짓입니다.
fn bot_idle_since(parts: &Parts, ended: DateTime<Utc>) -> bool {
    did::read(parts.data_dir).is_ok_and(|all| {
        all.iter()
            .all(|did| state::secs(did.at) <= state::secs(ended))
    })
}

// 쪽지 하나입니다. since는 지난 목록의 같은 낱말의 것이거나 지금입니다.
fn note(word: NoteWord) -> Note {
    Note { word, since: None }
}

// 올려도 됨인 프로그램 항목이 하나라도 있는지입니다.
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
    section_of(cfg, personal, local, device)?
        .programs
        .iter()
        .find(|row| row.name == name)?
        .version
        .clone()
}

// 그 장비의 구분인 보고서(notice::report_of)에서 그 장비의 구역입니다.
fn section_of<'a>(
    cfg: &Config,
    personal: Option<&'a Report>,
    local: Option<&'a Report>,
    device: &str,
) -> Option<&'a DeviceSection> {
    let entry = cfg.devices.iter().find(|d| d.name == device)?;
    notice::report_of(personal, local, entry)?
        .devices
        .iter()
        .find(|section| section.name == device)
}

// 초안마다 지난 시도(last)를 채웁니다. 장비의 올리기 기록은 이번 보고서의 구역에서 읽고, 장비에 다시 들어가지 않습니다.
fn fill_last(
    cfg: &Config,
    personal: Option<&Report>,
    local: Option<&Report>,
    (did, attempts): (&[Did], &[Attempt]),
    drafts: &mut [Draft],
    answers: &[Answer],
    now: DateTime<Utc>,
) {
    for (at, draft) in drafts.iter_mut().enumerate() {
        let device = draft.device.as_str();
        let did: Vec<Did> = did.iter().filter(|d| d.device == device).cloned().collect();
        let attempts: Vec<Attempt> = attempts
            .iter()
            .filter(|attempt| attempt.device == device)
            .cloned()
            .collect();
        let tries = Tries {
            did: &did,
            log: section_of(cfg, personal, local, device).and_then(|s| s.update_log.as_ref()),
            attempts: &attempts,
        };
        let dates = answers.get(at).and_then(|answer| answer.dates.as_deref());
        let ask = &draft.ask;
        draft.item.last = items::last_of(&draft.name, &ask.installed, &tries, dates, ask.wait, now);
    }
}

// 초안마다 처리 봇에게 넘겨 기다리는 것(order)을 채웁니다. orders는 봇이 깔 수 있는 항목의 것만입니다.
fn fill_order(drafts: &mut [Draft], orders: &[Look]) {
    for draft in drafts {
        // 한 항목에 기다리는 것은 하나입니다.
        let waiting = orders.iter().find(|look| {
            look.state == orders::State::Waiting
                && look.order.device == draft.device
                && look.order.name == draft.name
        });
        draft.item.order = waiting.map(|look| Handed {
            to: look.order.to.clone(),
            why: Word::fixed(look.order.why.word()),
            at: state::secs(look.order.at),
        });
    }
}

// 넘긴 것의 쪽지입니다: 하루가 지나도록 기다리는 것이 있음, 7일이 지나 버린 것이 있음.
// 올리기가 도중에 끊긴 것(cut)은 다시 내주지 않지만, 시작에서 하루가 지나면 기다리는 것과 함께 셉니다.
// 기다리는 것의 쪽지의 때는 하루를 넘긴 때 가운데 가장 늦은 것입니다. 새로 하루를 넘긴 것마다 키가 바뀌어 한 번씩 깨웁니다.
fn order_notes(orders: &[Look], now: DateTime<Utc>) -> Vec<Note> {
    let waiting = orders
        .iter()
        .filter_map(|look| match look.state {
            orders::State::Waiting => Some(look.order.at),
            _ if look.cut => look.order.started,
            _ => None,
        })
        .filter(|from| now - *from >= ORDER_WAIT)
        .max();
    let dropped = orders
        .iter()
        .any(|look| look.state == orders::State::Dropped);
    [
        waiting.map(|from| Note {
            word: NoteWord::OrdersWaiting,
            since: Some(from + ORDER_WAIT),
        }),
        dropped.then(|| note(NoteWord::OrdersDropped)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

// 10번: 봇이 깔 때가 된 항목(items::settled_ready)이 있거나 새 알림(쪽지 포함)이 있거나 주간 차례이면 0, 아니고 쪽지가 있으면
// 11(가장 이른 쪽지), 그 밖은 10입니다. 고르기가 고른 것(upgrades)만으로는 깨우지 않고, 잘려서 싣지 못한 항목은 세지 않습니다.
fn decide(list: &SavedList, stamp: &dyn Fn(DateTime<Utc>) -> String) -> Woke {
    let fresh = list.notices.iter().filter(|n| n.fresh).count();
    let settled = list.items.iter().filter(|i| items::settled_ready(i));
    let settled = settled.count();
    if settled > 0 || fresh > 0 || list.weekly {
        return Woke {
            code: 0,
            out: Some(wake_line(settled, fresh, list.weekly)),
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

// 진짜 부품을 지어 wake를 부르고, out은 표준 출력에 err는 표준 오류에 한 줄씩 씁니다.
pub fn run() -> i32 {
    let clock = Instant::now();
    // 1~4의 진짜 부품은 check --unattended와 같은 것입니다.
    let real = Real::new();
    let (home, cfg_path, data_dir) = (
        real.home.clone(),
        real.cfg_path.clone(),
        real.data_dir.clone(),
    );
    let load = || real.load();
    // 사실 모으기와 고르기는 마른 실행 하나입니다. 장비에 올리는 글은 보내지 않습니다.
    let edge = check::edge_from_env(&home, std::env::var_os);
    let token_file = token::beside(&cfg_path);
    let plan = |asks: &[Ask]| {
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
                let got = started.gather_and_finish(asks, &|| clock.elapsed() >= LATE_AFTER);
                let (lines, error) = match got.finished {
                    Some(finished) => (Some(finished.lines), finished.error),
                    None => (None, None),
                };
                Ok(Planned {
                    lines,
                    error: error.map(|e| format!("{e:#}")),
                    answers: got.answers,
                })
            }
        }
    };
    let private = |cfg: &Config| check::private_patterns(cfg, &home);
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
        offline: real.offline,
        load: &load,
        check: &|| real.check(),
        plan: &plan,
        private: &private,
        stamp: &stamp,
        day: &day,
        log: &write_log,
        sync: &|| real.sync(),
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
    use crate::agent::did::DidResult;
    use crate::agent::items::{SeenTable, SeenVersion};
    use crate::agent::list;
    use crate::agent::model::{Kind, Notice, SavedList, Ver};
    use crate::agent::orders::{Order, Why};
    use crate::agent::runs::{By, End, Row};
    use crate::agent::state::{self, Read, Run, State, ToldEntry};
    use crate::collect::device::{ProgramStatus, ProgramVersion};
    use crate::config::{Config, Loaded};
    use crate::devices;
    use crate::flock::{Flock, lock_within};
    use crate::machine;
    use crate::model::{Category, Finding, Menu, SCHEMA_VERSION, Scope, Severity};
    use crate::report::{
        DeviceSection, Install, InstallKind, Report, ReportFile, UpdateKind, UpdateLog,
        UpdateLogState, UpdateRecord, UpdateResult, UpdateRoute, write_report,
    };
    use crate::rules::program::ProgramSource;
    use crate::update::attempts::{self, Attempt};
    use crate::update::gather::Malice;
    use crate::update::line::{Line, What};
    use crate::update::version::{Candidate, Exact3};
    use chrono::{DateTime, FixedOffset, Utc};
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;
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

    // 고르기까지 끝난 답입니다. 사실의 답은 Fake의 answers가 채웁니다.
    fn chosen(lines: Vec<Line>, error: Option<&str>) -> Result<Planned, String> {
        Ok(Planned {
            lines: Some(lines),
            error: error.map(String::from),
            answers: vec![],
        })
    }

    // 시간이 지나 고르지 않은 답입니다.
    fn not_chosen() -> Result<Planned, String> {
        Ok(Planned {
            lines: None,
            error: None,
            answers: vec![],
        })
    }

    // 지어낸 부품입니다. 시작한 때는 늘 now()이고(set_start로 옮길 수 있습니다) 기다림은 모두 0입니다.
    struct Fake {
        root: tempfile::TempDir,
        checks: RefCell<Vec<Checked>>,
        plan: RefCell<Result<Planned, String>>,
        answers: RefCell<Vec<Answer>>,
        asked: RefCell<Vec<Vec<Ask>>>,
        plan_ends: Cell<Option<Duration>>,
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
            std::fs::create_dir(root.path().join("home")).unwrap();
            let fake = Fake {
                root,
                checks: RefCell::new(vec![Checked::Good { warnings: vec![] }]),
                plan: RefCell::new(chosen(vec![], None)),
                answers: RefCell::new(vec![]),
                asked: RefCell::new(vec![]),
                plan_ends: Cell::new(None),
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

        // plan이 돌려줄 사실의 답입니다(물은 차례).
        fn answer_with(&self, answers: Vec<Answer>) {
            *self.answers.borrow_mut() = answers;
        }

        // plan이 도는 사이에 시계가 여기까지 갑니다(시작한 뒤의 시간).
        fn plan_ends_at(&self, secs: u64) {
            self.plan_ends.set(Some(Duration::from_secs(secs)));
        }

        // plan이 받은 물음들입니다(부른 차례).
        fn asked(&self) -> Vec<Vec<Ask>> {
            self.asked.borrow().clone()
        }

        // 이 장비의 홈입니다. 사설 무늬는 진짜 함수가 설정과 이 홈의 .npmrc에서 읽습니다.
        fn home(&self) -> PathBuf {
            self.root.path().join("home")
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
                            version: None,
                            version_at: None,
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
            let plan = |asks: &[Ask]| {
                self.calls.borrow_mut().push("plan");
                self.asked.borrow_mut().push(asks.to_vec());
                if self.hold.get() {
                    *self.held.borrow_mut() = lock_within(&data.join(state::LOCK), ZERO).unwrap();
                }
                if let Some(end) = self.plan_ends.get() {
                    self.elapsed.set(end);
                }
                self.plan.borrow().clone().map(|planned| Planned {
                    answers: self.answers.borrow().clone(),
                    ..planned
                })
            };
            let home = self.home();
            let private = |cfg: &Config| check::private_patterns(cfg, &home);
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
                private: &private,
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
                        version: None,
                        version_at: None,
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
    fn an_upgrade_alone_does_not_wake() {
        let f = Fake::new();
        f.weekly_done();
        f.plan_with(chosen(
            vec![planned("demo-book", "claude", "2.1.97", "2.1.98")],
            None,
        ));
        let woke = f.wake();
        assert_eq!((woke.code, woke.out.as_deref()), (10, Some(NOTHING_LINE)));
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
        let cases: [(&str, Prepare); 6] = [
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
        // 저장된 목록은 키의 차례라 config가 맨 앞이고, 가장 오래된 것은 그 뒤의 wake-cut(이틀 전부터)이다
        let cut = |started: &str| {
            f.seed(|s| {
                s.run = Run {
                    started: Some(at(started)),
                    ended: None,
                }
            })
        };
        cut("2026-12-19T06:00:00Z");
        f.set_start(at("2026-12-19T07:00:00Z"));
        f.wake();
        f.set_start(now());
        f.weekly_done();
        f.write_config("demo = [");
        cut("2026-12-21T06:00:00Z");
        f.wake();
        assert_eq!(f.notes().len(), 2);
        f.tell_all();
        cut("2026-12-21T06:00:00Z");
        assert_eq!(
            f.wake().out.as_deref(),
            Some("건너뜀: 알린 실패가 이어지는 중 (wake-cut, 12월 19일 16:00부터)")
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

    // 올려도 됨인 항목도, 물을 것이 있는 줄도 없을 때입니다. 지원 기간 정보로 읽는 node가 최신이면 물을 것이 없습니다.
    #[test]
    fn choosing_is_not_called_without_an_allow_item() {
        let f = Fake::new();
        f.write_config(&format!(
            "{}\n[[items]]\ndevice = \"demo-book\"\nkind = \"program\"\nname = \"node\"\n",
            FAKE_CONFIG.replace("update = \"allow\"\n", "")
        ));
        f.report(&[("demo-book", "node", ProgramStatus::Latest, "22.1.0")]);
        f.seed(|s| {
            s.told.insert(
                "plan:demo-book/claude:dates".to_string(),
                ToldEntry {
                    first: now(),
                    missed: 0,
                    last: None,
                    version: None,
                    version_at: None,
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
            (chosen(vec![], Some("demo-inner-error")), "demo-inner-error"),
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
        f.plan_with(chosen(
            vec![planned("demo-book", "claude", "2.1.97", "2.1.98")],
            Some("demo-inner-error"),
        ));
        f.wake();
        assert_eq!(f.list().upgrades.len(), 1);
        assert!(f.notes().is_empty());
        assert!(f.logged().iter().any(|l| l.contains("demo-inner-error")));
    }

    // 없어진 실행 전 검사가 적던 칸(guardUnseen)이 남은 상태 파일로 시작해도 고르고, 쪽지를 싣지 않습니다.
    #[test]
    fn an_old_guard_mark_does_not_stop_choosing() {
        let f = Fake::new();
        plant_plan_keys(&f);
        let file = f.data().join(state::FILE);
        let mut old: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        old["guardUnseen"] = serde_json::json!("2026-12-19T07:00:00Z");
        std::fs::write(&file, old.to_string()).unwrap();
        f.plan_with(chosen(
            vec![planned("demo-book", "claude", "2.1.97", "2.1.98")],
            None,
        ));
        f.wake();
        assert_eq!(f.calls(), ["check", "plan"]);
        assert_eq!(f.list().upgrades.len(), 1);
        assert!(f.notes().is_empty(), "{:?}", f.notes());
        assert_eq!(plan_keys_missed(&f), [1, 1]);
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
                    version: None,
                    version_at: None,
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
        assert!(own(include_str!("unattended.rs")).contains("CheckOptions::unattended()"));
        assert!(
            wake.contains("Request::allowed(None, false, true)")
                && wake.contains("gather_and_finish(asks, &|| clock.elapsed() >= LATE_AFTER)")
                // 사설 무늬는 점검과 같은 것(설정의 무늬와 홈의 .npmrc)이다. 설정의 무늬만 넘기면 사설 꾸러미의 이름이 바깥으로 나간다.
                && wake.contains("|cfg: &Config| check::private_patterns(cfg, &home)")
                && !wake.contains("private_name_patterns")
                && wake.contains("with_timezone(&chrono::Local).date_naive()")
        );
        for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/agent")).unwrap() {
            let text = own(&std::fs::read_to_string(entry.unwrap().path()).unwrap());
            for needle in [
                concat!("send_", "update"),
                concat!("Request::", "direct"),
                concat!("Request::", "screen"),
                concat!("Request::", "named"),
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
        let own = |text: &'static str| text.split("mod tests {").next().unwrap();
        let (wake, unattended) = (
            own(include_str!("wake.rs")),
            own(include_str!("unattended.rs")),
        );
        assert!(
            unattended.contains(concat!("Rules::", "wake()"))
                && !wake.contains(concat!("Rules::", "human"))
                && !unattended.contains(concat!("Rules::", "human"))
        ); // 사람이 돌릴 때의 규칙을 짓지 않는다
        for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/agent")).unwrap() {
            let entry = entry.unwrap();
            assert!(entry.file_type().unwrap().is_file(), "{:?}", entry.path());
        }
    } // src/agent 아래에 하위 폴더가 없다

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

    // demo-book에 등록한 프로그램 하나의 설정 글입니다. source가 빈 글이면 적지 않습니다.
    fn program(name: &str, source: &str, allow: bool) -> String {
        let source = if source.is_empty() {
            String::new()
        } else {
            format!("source = \"{source}\"\n")
        };
        let update = if allow { "update = \"allow\"\n" } else { "" };
        format!(
            "\n[[items]]\ndevice = \"demo-book\"\nkind = \"program\"\nname = \"{name}\"\n{source}{update}"
        )
    }

    // npm 전역으로 깐 줄입니다(꾸러미의 이름은 줄의 이름).
    fn npm_row(name: &str, version: &str, latest: Option<&str>) -> ProgramVersion {
        ProgramVersion {
            version: Some(version.into()),
            latest: latest.map(String::from),
            install: Some(Install {
                kind: InstallKind::NpmGlobal,
                detail: Some(name.into()),
            }),
            ..ProgramVersion::new(name, ProgramStatus::Behind)
        }
    }

    // demo-cli 1.3.0(5시간 전)과 1.2.9(80시간 전)를 읽은 답입니다.
    fn cli_answer() -> Answer {
        let candidate = |version: &str, hours: i64| Candidate {
            version: Exact3::parse(version).unwrap(),
            at: now() - chrono::Duration::hours(hours),
        };
        Answer {
            dates: Some(vec![candidate("1.3.0", 5), candidate("1.2.9", 80)]),
            latest: Some("1.3.0".into()),
            settled: Some("1.2.9".into()),
            malice: BTreeMap::from([
                ("1.3.0".to_string(), Malice::Clean),
                ("1.2.9".to_string(), Malice::Clean),
            ]),
            exploited: None,
        }
    }

    // 버전 칸의 (버전, 시간, 악성 여부)입니다.
    fn cell(cell: &Option<crate::agent::model::Cell>) -> Option<(&str, Option<u32>, &str)> {
        cell.as_ref()
            .map(|c| (c.version.as_str(), c.age_hours, c.malicious.as_str()))
    }

    impl Fake {
        // 장비 등록만 있는 설정에 프로그램 항목들을 붙입니다.
        fn programs(&self, items: &[String]) {
            let head = FAKE_CONFIG.split("\n[[items]]").next().unwrap();
            self.write_config(&format!("{head}{}", items.concat()));
        }

        // demo-book의 줄들로 개인 보고서를 씁니다.
        fn rows(&self, programs: Vec<ProgramVersion>) {
            self.section(DeviceSection::read("demo-book", now(), None, programs));
        }

        fn section(&self, section: DeviceSection) {
            let report = Report {
                schema_version: SCHEMA_VERSION,
                file: ReportFile::Personal,
                generated_at: now(),
                projects: vec![],
                devices: vec![section],
                findings: vec![],
                plugins: vec![],
                lookups: vec![],
            };
            write_report(&self.data(), &report).unwrap();
        }

        // demo-cli 1.2.3(보고서의 최신 1.3.0) 하나를 둡니다. 답은 cli_answer입니다.
        fn one_cli(&self, allow: bool) {
            self.programs(&[program("demo-cli", "npm:demo-cli", allow)]);
            self.rows(vec![npm_row("demo-cli", "1.2.3", Some("1.3.0"))]);
            self.answer_with(vec![cli_answer()]);
        }

        // 처음 본 때의 줄 하나를 심습니다. 등록에 없는 이름이라, 항목의 줄을 짓는 실행이면 지웁니다.
        fn plant_seen(&self) -> SeenTable {
            let seen = SeenTable::from([(
                "demo-book/demo-gone".to_string(),
                vec![SeenVersion {
                    version: "9.9.9".into(),
                    at: now() - day(),
                }],
            )]);
            self.seed(|s| s.seen = seen.clone());
            seen
        }
    }

    #[test]
    fn a_program_that_is_only_told_is_still_gathered_and_listed() {
        let f = Fake::new();
        f.one_cli(false);
        plant_plan_keys(&f);
        f.wake();
        assert_eq!(f.calls(), ["check", "plan"]);
        let asked = f.asked();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].len(), 1);
        let ask = &asked[0][0];
        assert_eq!(ask.source, ProgramSource::Npm("demo-cli".into()));
        assert_eq!(
            (ask.installed.as_str(), ask.latest.as_deref()),
            ("1.2.3", Some("1.3.0"))
        );
        assert_eq!(f.list().items.len(), 1);
        let item = &f.list().items[0];
        assert_eq!(
            (item.item.as_str(), item.version.as_str()),
            ("demo-cli", "1.2.3")
        );
        assert_eq!(cell(&item.latest), Some(("1.3.0", Some(5), "clean")));
        assert_eq!(cell(&item.settled), Some(("1.2.9", Some(80), "clean")));
        assert_eq!(item.last, None);
        assert!(f.notes().is_empty() && f.list().upgrades.is_empty());
        // 고를 것이 없는 실행이라 고르기의 키를 센다
        assert_eq!(plan_keys_missed(&f), [1, 1]);
    }

    #[test]
    fn runs_without_a_good_check_list_no_items() {
        let cases: [(&str, Prepare, &[&str]); 6] = [
            (
                "잘림",
                |f| {
                    f.seed(|s| {
                        s.run = Run {
                            started: Some(now() - day()),
                            ended: None,
                        }
                    })
                },
                &["wake-cut"],
            ),
            ("겹침", |f| f.check_with(vec![Checked::Busy]), &["busy"]),
            ("점검 실패", |f| f.check_with(vec![failed()]), &["check"]),
            ("오프라인", |f| f.set_offline(true), &[]),
            ("설정 오류", |f| f.write_config("demo = ["), &["config"]),
            ("표시 없음", |f| f.remove_marker(), &["marker"]),
        ];
        for (name, prepare, notes) in cases {
            let f = Fake::new();
            f.one_cli(true);
            let seen = f.plant_seen();
            prepare(&f);
            f.wake();
            assert!(!f.calls().contains(&"plan"), "{name}");
            assert!(f.list().items.is_empty(), "{name}");
            assert_eq!(f.state().seen, seen, "{name}");
            assert_eq!(f.notes(), notes, "{name}");
        }
        // 거울: 좋은 점검이면 줄이 실리고, 등록에 없는 처음 본 때의 줄은 지운다
        let f = Fake::new();
        f.one_cli(true);
        f.plant_seen();
        f.wake();
        assert_eq!((f.list().items.len(), f.state().seen.len()), (1, 0));
    }

    #[test]
    fn a_late_run_lists_the_rows_with_unread_cells() {
        for allow in [false, true] {
            let f = Fake::new();
            f.programs(&[
                program("demo-cli", "npm:demo-cli", allow),
                program("node", "", false),
            ]);
            f.rows(vec![
                npm_row("demo-cli", "1.2.3", Some("1.3.0")),
                ProgramVersion {
                    install: None,
                    ..npm_row("node", "22.1.0", Some("22.9.0"))
                },
            ]);
            f.answer_with(vec![cli_answer()]);
            plant_plan_keys(&f);
            f.set_elapsed(LATE_AFTER);
            f.wake();
            assert_eq!(f.calls(), ["check"], "{allow}");
            assert_eq!(f.notes(), ["late"], "{allow}");
            let items = f.list().items;
            assert_eq!(items.len(), 2, "{allow}");
            // 물을 열쇠가 있는 칸은 읽지 못함이고, 없는 칸은 묻지 않음이다
            assert_eq!(cell(&items[0].latest), Some(("1.3.0", None, "unread")));
            assert_eq!(cell(&items[1].latest), Some(("22.9.0", None, "unasked")));
            assert_eq!((&items[0].settled, &items[1].settled), (&None, &None));
            // 올려도 됨이 없으면 고르지 않은 실행이 아니다
            let missed = if allow { [0, 0] } else { [1, 1] };
            assert_eq!(plan_keys_missed(&f), missed, "{allow}");
        }
    }

    // 올려도 됨인 항목이 있고 사실을 모으는 도중에 늦었다: 고르지 않았고(lines가 None) 그때까지의 답은 남는다.
    #[test]
    fn late_inside_the_plan_notes_late_and_keeps_the_answers() {
        let f = Fake::new();
        f.one_cli(true);
        plant_plan_keys(&f);
        f.plan_with(not_chosen());
        f.plan_ends_at(420);
        f.wake();
        assert_eq!(f.calls(), ["check", "plan"]);
        assert_eq!(f.notes(), ["late"]);
        let list = f.list();
        assert!(list.upgrades.is_empty());
        assert_eq!(list.items.len(), 1);
        assert_eq!(
            cell(&list.items[0].settled),
            Some(("1.2.9", Some(80), "clean"))
        );
        assert_eq!(plan_keys_missed(&f), [0, 0]);
    }

    // 고른 줄이 왔어도 끝났을 때 420초가 지났으면 묻지 못한 칸이 있을 수 있다고 알린다. 고른 것은 그대로다.
    #[test]
    fn late_with_lines_keeps_the_upgrades_and_notes_late() {
        for (ends, notes) in [(419, vec![]), (420, vec!["late".to_string()])] {
            let f = Fake::new();
            f.one_cli(true);
            plant_plan_keys(&f);
            f.plan_with(chosen(
                vec![planned("demo-book", "demo-cli", "1.2.3", "1.2.9")],
                None,
            ));
            f.plan_ends_at(ends);
            f.wake();
            assert_eq!(f.notes(), notes, "{ends}");
            assert_eq!(f.list().upgrades.len(), 1, "{ends}");
            assert_eq!(plan_keys_missed(&f), [1, 1], "{ends}");
        }
        // 물은 것이 없던 실행에는 싣지 않는다
        let f = Fake::new();
        f.plan_ends_at(420);
        f.wake();
        assert_eq!(f.asked(), [vec![]]);
        assert!(f.notes().is_empty());
    }

    #[test]
    fn late_while_gathering_without_an_allowed_item_still_notes_late() {
        let f = Fake::new();
        f.one_cli(false);
        plant_plan_keys(&f);
        f.answer_with(vec![Answer::default()]);
        f.plan_ends_at(420);
        f.wake();
        assert_eq!(f.calls(), ["check", "plan"]);
        assert_eq!(f.notes(), ["late"]);
        assert_eq!(
            cell(&f.list().items[0].latest),
            Some(("1.3.0", None, "unread"))
        );
        assert_eq!(plan_keys_missed(&f), [1, 1]);
    }

    // 시작하지 못함, 조회용 클라이언트를 만들지 못함(줄 없이 온 안쪽 오류, 답은 모두 기본값): 쪽지가 실리고 새 버전이 있는 줄도 남는다.
    #[test]
    fn a_plan_error_still_lists_the_items() {
        for allow in [false, true] {
            for answer in [
                Err("demo-start-error".to_string()),
                chosen(vec![], Some("demo-inner-error")),
            ] {
                let f = Fake::new();
                f.one_cli(allow);
                f.plan_with(answer);
                f.answer_with(vec![Answer::default()]);
                f.wake();
                assert_eq!(f.notes(), ["plan-error"], "{allow}");
                let items = f.list().items;
                assert_eq!(items.len(), 1, "{allow}");
                assert_eq!(cell(&items[0].latest), Some(("1.3.0", None, "unread")));
            }
        }
    }

    #[test]
    fn the_first_seen_time_is_kept_between_runs() {
        let f = Fake::new();
        f.programs(&[program("node", "", false)]);
        f.rows(vec![npm_row("node", "22.1.0", Some("22.9.0"))]);
        let first = at("2026-12-22T07:00:00+09:00");
        for (when, settled) in [
            ("2026-12-22T07:00:00+09:00", None),
            ("2026-12-23T07:00:00+09:00", None),
            ("2026-12-25T06:59:59+09:00", None),
            (
                "2026-12-25T07:00:00+09:00",
                Some(("22.9.0", None, "unasked")),
            ),
        ] {
            f.set_start(at(when));
            f.wake();
            let state = f.state();
            assert_eq!(cell(&f.list().items[0].settled), settled, "{when}");
            assert_eq!(
                state.seen["demo-book/node"],
                [SeenVersion {
                    version: "22.9.0".into(),
                    at: first,
                }],
                "{when}"
            );
        }
        // 깨진 상태 파일이면 빈 표에서 다시 시작한다
        std::fs::write(f.data().join(state::FILE), "not json").unwrap();
        f.wake();
        assert_eq!(f.list().items[0].settled, None);
        assert_eq!(f.state().seen["demo-book/node"][0].at, f.start.get());
    }

    // 홈의 .npmrc로만 사설인 범위의 이름은 물음이 되지 않는다(나온 날도 악성 여부도 바깥에 묻지 않는다). 설정의 무늬는 비어 있다.
    #[test]
    fn a_name_private_only_by_the_npmrc_is_never_asked() {
        let asked = |npmrc: Option<&str>| {
            let f = Fake::new();
            f.programs(&[
                program("demo-cli", "npm:demo-cli", true),
                program("demo-tool", "npm:@demo/tool", false),
            ]);
            // 사설 이름은 점검도 최신을 묻지 않아 보고서에 최신이 없다
            f.rows(vec![
                npm_row("demo-cli", "1.2.3", Some("1.3.0")),
                ProgramVersion {
                    install: Some(Install {
                        kind: InstallKind::NpmGlobal,
                        detail: Some("@demo/tool".into()),
                    }),
                    ..npm_row("demo-tool", "2.0.0", None)
                },
            ]);
            if let Some(text) = npmrc {
                std::fs::write(f.home().join(".npmrc"), text).unwrap();
            }
            f.wake();
            assert_eq!(f.calls(), ["check", "plan"]);
            f.asked().concat()
        };
        let private = asked(Some("@demo:registry=https://npm.demo.example/\n"));
        assert_eq!(private.len(), 1);
        assert_eq!(private[0].source, ProgramSource::Npm("demo-cli".into()));
        assert!(!format!("{private:?}").contains("@demo/"));
        // 거울: 사설이 아니면 묻는다
        assert_eq!(asked(None).len(), 2);
    }

    // 지난 시도는 그 장비의 세 기록에서 나온다. 봇의 기록을 읽지 못하면 한 줄 남기고 나머지로 정한다.
    #[test]
    fn the_last_try_comes_from_the_records_of_that_device() {
        let hours = chrono::Duration::hours;
        let f = Fake::new();
        f.one_cli(true);
        let mut section = DeviceSection::read(
            "demo-book",
            now(),
            None,
            vec![npm_row("demo-cli", "1.2.3", Some("1.3.0"))],
        );
        section.update_log = Some(UpdateLog {
            state: UpdateLogState::Read,
            tried_at: now(),
            read_at: Some(now()),
            dropped: 0,
            records: vec![UpdateRecord {
                at: now() - hours(3),
                route: UpdateRoute::Direct,
                kind: UpdateKind::Program,
                name: "demo-cli".into(),
                from: "1.2.3".into(),
                to: "1.3.0".into(),
                after: None,
                code: Some(1),
                timed_out: false,
                result: UpdateResult::Failed,
            }],
        });
        f.section(section);
        let did = |device: &str, ago: i64| {
            let did = Did {
                device: device.into(),
                name: "demo-cli".into(),
                from: None,
                to: "1.3.0".into(),
                result: DidResult::Ok,
                at: now() - hours(ago),
                early: true,
            };
            did::add(&f.data(), ZERO, did).unwrap();
        };
        did("demo-book", 2);
        did("demo-mini", 1);
        f.wake();
        let last = |f: &Fake| {
            let last = f.list().items[0].last.clone().unwrap();
            let words = (last.result.into(), last.by.into());
            (words, last.at, last.early)
        };
        let words = |result: &str, by: &str| -> (String, String) { (result.into(), by.into()) };
        // 봇은 깔았다고 적었지만 점검이 읽은 버전이 낮다
        assert_eq!(last(&f), (words("failed", "bot"), now() - hours(2), true));

        std::fs::write(f.data().join(did::FILE), "not json").unwrap();
        f.wake();
        // 1.3.0은 5시간 전에 나왔으므로 3시간 전의 시도는 72시간 앞이다
        assert_eq!(
            last(&f),
            (words("failed", "program"), now() - hours(3), true)
        );
        let told = f.logged();
        let lines = told.iter().filter(|l| l.contains("봇의 기록")).count();
        assert_eq!(lines, 1, "{told:?}");

        // `--allowed`의 시도가 가장 늦으면 그것이다(끝의 낱말이 없으니 끝을 모른다)
        f.attempt("demo-book", "demo-cli", "1.3.0");
        f.wake();
        assert_eq!(last(&f), (words("unknown", "program"), now(), true));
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
                        version: None,
                        version_at: None,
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
        use crate::agent::unattended::{BUSY_RETRY, BUSY_WAIT};
        let s = Duration::from_secs;
        assert_eq!(
            [LOCK_WAIT, BUSY_WAIT, BUSY_RETRY, LATE_AFTER, LONG_AFTER],
            [s(3), s(90), s(5), s(420), s(590)]
        );
        assert_eq!(crate::agent::log::MAX_LINES, 500);
    }

    // 봇이 밖으로 보낸 것의 기록(agent-guard.log)은 더 길게 남긴다.
    #[test]
    fn wake_trims_both_logs_when_it_ends() {
        let f = Fake::new();
        let many: String = (0..5_001).map(|i| format!("demo line {i}\n")).collect();
        for file in [log::WAKE_LOG, guard::LOG] {
            std::fs::write(f.data().join(file), &many).unwrap();
        }
        f.wake();
        for (file, count, first) in [
            (log::WAKE_LOG, 500, "demo line 4501"),
            (guard::LOG, 5_000, "demo line 1"),
        ] {
            let text = std::fs::read_to_string(f.data().join(file)).unwrap();
            assert_eq!(
                (text.lines().count(), text.lines().next()),
                (count, Some(first)),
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
        f.plan_with(chosen(
            vec![planned("demo-book", "claude", "2.1.97", "2.1.98")],
            None,
        ));
        assert_eq!(
            f.wake(),
            Woke {
                code: 10,
                out: Some(NOTHING_LINE.into()),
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
            (1, 1, 0)
        );
    } // 가30: 수용은 올리기를 가리지 않는다(새 버전 알림은 가리고 수로 센다). 고른 것만으로는 깨우지 않는다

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
        // 다음 날과 그다음 날: osv와 npm이 다시 새 것이고(kev는 아님), 새 것으로 내줬으므로 last가 옮겨집니다.
        for date in ["2026-12-23", "2026-12-24"] {
            let (made, told) = (
                format!("{date}T06:59:00+09:00"),
                format!("{date}T07:03:10+09:00"),
            );
            assert_eq!(f.wake_at(&made).0, woke(2), "{date}");
            assert_eq!(
                f.fresh_keys(),
                list(&[
                    ("lookup:kev", false),
                    ("lookup:npm", true),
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
            version: None,
            version_at: None,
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
        for (date, source) in [("2026-12-23", "kev"), ("2026-12-24", "epss")] {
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

    // 판 하나의 (버전, 나온 때)입니다. 낮은 버전부터 적습니다.
    type Release = (&'static str, &'static str);
    const V130: Release = ("1.3.0", "2026-12-21T02:00:00Z");
    const V131: Release = ("1.3.1", "2026-12-22T02:00:00Z");

    // 12월의 그날 07:00에 돌고, 봇은 3분 10초 뒤에 알립니다.
    fn on(day: u32) -> String {
        format!("2026-12-{day}T07:00:00Z")
    }
    fn said_on(day: u32) -> String {
        format!("2026-12-{day}T07:03:10Z")
    }

    // when에 읽은 답입니다: 최신은 그때까지 나온 가장 높은 것, settled는 나온 지 hours시간이 지난 가장 높은 것입니다.
    // 기다리는 항목은 72, 기다리지 않는 항목은 0입니다.
    fn read_at(when: DateTime<Utc>, releases: &[Release], hours: i64) -> Answer {
        let best = |wait: i64| {
            let old = |(_, out): &&Release| at(out) + chrono::Duration::hours(wait) <= when;
            let found = releases.iter().rev().find(old);
            found.map(|(version, _)| version.to_string())
        };
        let dates = releases.iter().map(|(version, out)| Candidate {
            version: Exact3::parse(version).unwrap(),
            at: at(out),
        });
        Answer {
            dates: Some(dates.filter(|c| c.at <= when).collect()),
            latest: best(0),
            settled: best(hours),
            ..Answer::default()
        }
    }

    // 점검이 그 장비에서 읽은 것입니다. 깔린 demo-cli는 늘 1.2.3입니다.
    #[derive(Clone, Default)]
    struct Day {
        releases: Vec<Release>,
        findings: Vec<Finding>,
        records: Vec<UpdateRecord>,
        // 설정에서 기다리지 않음을 켠 날입니다.
        no_wait: bool,
    }

    fn released(releases: &[Release]) -> Day {
        Day {
            releases: releases.to_vec(),
            ..Day::default()
        }
    }

    impl Fake {
        // demo-cli 하나(이 장비, 봇이 깔 수 있음)를 등록하고 주간 요약을 방금 알린 것으로 둡니다(다음 차례는 12월 28일).
        fn cli_only(opinion: &str) -> Fake {
            let f = Fake::new();
            f.programs(&[program("demo-cli", "npm:demo-cli", false), opinion.into()]);
            f.seed(|s| s.last_weekly = Some(now()));
            f
        }

        // when에 그 하루를 돌립니다.
        fn run_on(&self, when: u32, day: &Day) -> Option<String> {
            self.run_at(at(&on(when)), day)
        }

        fn run_at(&self, when: DateTime<Utc>, day: &Day) -> Option<String> {
            let answer = read_at(when, &day.releases, if day.no_wait { 0 } else { 72 });
            let row = npm_row("demo-cli", "1.2.3", answer.latest.as_deref());
            let mut section = DeviceSection::read("demo-book", when, None, vec![row]);
            section.update_log = Some(UpdateLog {
                state: UpdateLogState::Read,
                tried_at: when,
                read_at: Some(when),
                dropped: 0,
                records: day.records.clone(),
            });
            self.section(section);
            self.more(day.findings.clone());
            self.answer_with(vec![answer]);
            self.set_start(when);
            self.wake().out
        }

        // 봇이 자기 명령으로 1.3.0을 해 본 기록을 그날 07:10에 적습니다.
        fn did_on(&self, day: u32, result: DidResult, early: bool) {
            let did = Did {
                device: "demo-book".into(),
                name: "demo-cli".into(),
                from: Some("1.2.3".into()),
                to: "1.3.0".into(),
                result,
                at: at(&format!("2026-12-{day}T07:10:00Z")),
                early,
            };
            did::add(&self.data(), ZERO, did).unwrap();
        }

        fn item(&self) -> crate::agent::model::Item {
            let mut items = self.list().items;
            assert_eq!(items.len(), 1);
            items.remove(0)
        }
    }

    // 프로그램의 올리기 명령이 24일에 1.3.0을 올려 본 기록입니다.
    fn tried(result: UpdateResult) -> UpdateRecord {
        UpdateRecord {
            at: at("2026-12-24T07:10:00Z"),
            route: UpdateRoute::Direct,
            kind: UpdateKind::Program,
            name: "demo-cli".into(),
            from: "1.2.3".into(),
            to: "1.3.0".into(),
            after: None,
            code: None,
            timed_out: false,
            result,
        }
    }

    // 점검이 깔리지 않은 올리기마다 내는 결과입니다.
    fn not_up() -> Finding {
        found(
            "program.update-failed:demo-book/demo-cli",
            Scope::Personal,
            Menu::Program,
            Some("demo-book"),
            None,
        )
    }

    fn woke(settled: usize, fresh: usize) -> Option<String> {
        Some(format!("깨움: 올릴 것 {settled}, 새 알림 {fresh}"))
    }
    fn nothing() -> Option<String> {
        Some(NOTHING_LINE.to_string())
    }

    // 설계 4.5절의 표입니다.
    #[test]
    fn a_version_is_told_on_day_one_and_installed_on_day_four() {
        let f = Fake::cli_only("");
        let day = released(&[V130]);
        assert_eq!(f.run_on(21, &day), woke(0, 1));
        assert_eq!(
            f.fresh_keys(),
            [("newer:demo-book/demo-cli:behind".to_string(), true)]
        );
        let item = f.item();
        assert_eq!(cell(&item.latest), Some(("1.3.0", Some(5), "unread")));
        assert_eq!((item.settled, item.told), (None, None));
        f.give_and_tell(&said_on(21));
        for (when, hours) in [(22, 29), (23, 53)] {
            assert_eq!(f.run_on(when, &day), nothing(), "{when}");
            let item = f.item();
            assert_eq!(cell(&item.latest), Some(("1.3.0", Some(hours), "unread")));
            assert_eq!(item.settled, None);
            assert_eq!(item.told, Some(at(&said_on(21))), "{when}");
        }
        assert_eq!(f.run_on(24, &day), woke(1, 0));
        let item = f.item();
        assert_eq!(cell(&item.settled), Some(("1.3.0", Some(77), "unread")));
        assert_eq!(item.told, Some(at(&said_on(21))));
    }

    // 1.3.0을 21일에 알리고, 24일에 72시간이 지나 깨어난 봇이 요약까지 마친 데입니다.
    fn settled_and_told() -> Fake {
        let f = Fake::cli_only("");
        let day = released(&[V130]);
        assert_eq!(f.run_on(21, &day), woke(0, 1));
        f.give_and_tell(&said_on(21));
        assert_eq!(f.run_on(24, &day), woke(1, 0));
        f.give_and_tell(&said_on(24));
        f
    }

    #[test]
    fn a_version_that_did_not_go_up_wakes_once_and_not_daily() {
        // (이름, 봇의 기록, 프로그램의 기록, 점검이 실패의 결과를 내는가, 목록의 last)
        type Case = (
            &'static str,
            Option<DidResult>,
            Option<UpdateResult>,
            bool,
            &'static str,
        );
        let cases: [Case; 7] = [
            ("봇이 실패", Some(DidResult::Failed), None, true, "failed"),
            // 깔았다고 적었는데 점검이 1.2.3을 읽었다
            ("봇이 깔았다 함", Some(DidResult::Ok), None, true, "failed"),
            (
                "프로그램이 실패",
                None,
                Some(UpdateResult::Failed),
                true,
                "failed",
            ),
            (
                "봇이 하지 않음",
                Some(DidResult::Skipped),
                None,
                false,
                "skipped",
            ),
            (
                "봇의 모르는 낱말",
                Some(DidResult::Unknown),
                None,
                false,
                "unknown",
            ),
            (
                "프로그램의 끝을 모름",
                None,
                Some(UpdateResult::Running),
                false,
                "unknown",
            ),
            // 장비의 기록은 올림인데 읽은 버전이 낮다. 점검은 이것으로 결과를 내지 않는다
            (
                "프로그램이 올렸다 함",
                None,
                Some(UpdateResult::Done),
                false,
                "failed",
            ),
        ];
        for (name, bot, program, noticed, last) in cases {
            let f = settled_and_told();
            if let Some(result) = bot {
                f.did_on(24, result, false);
            }
            let day = Day {
                findings: if noticed { vec![not_up()] } else { vec![] },
                records: program.map(tried).into_iter().collect(),
                ..released(&[V130])
            };
            if noticed {
                assert_eq!(f.run_on(25, &day), woke(0, 1), "{name}");
                f.give_and_tell(&said_on(25));
            } else {
                assert_eq!(f.run_on(25, &day), nothing(), "{name}");
            }
            let item = f.item();
            let tried = item.last.unwrap();
            assert_eq!((tried.to.as_str(), tried.result.as_str()), ("1.3.0", last));
            // 72시간이 지난 버전은 목록에 그대로 있다
            assert!(item.settled.is_some(), "{name}");
            for when in [26, 27] {
                assert_eq!(f.run_on(when, &day), nothing(), "{name} {when}");
            }
        }
    }

    #[test]
    fn a_newer_version_after_telling_wakes_again() {
        let (first, both) = (released(&[V130]), released(&[V130, V131]));
        let f = Fake::cli_only("");
        assert_eq!(f.run_on(21, &first), woke(0, 1));
        f.give_and_tell(&said_on(21));
        assert_eq!(f.run_on(22, &both), woke(0, 1));
        // 새 버전은 아직 알린 적이 없다
        assert_eq!(f.item().told, None);
        // 알리지 않고 끝났으면 다시 깨운다
        assert_eq!(f.run_on(22, &both), woke(0, 1));
        f.give_and_tell(&said_on(22));
        assert_eq!(f.run_on(23, &both), nothing());
        assert_eq!(f.item().told, Some(at(&said_on(22))));
        // 앞 버전을 깔지 않고 넘겼어도 뒤의 버전이 72시간을 지나면 깨운다
        assert_eq!(f.run_on(24, &both), woke(1, 0));
        f.did_on(24, DidResult::Skipped, false);
        assert_eq!(f.run_on(25, &both), woke(1, 0));
        assert_eq!(
            f.item().settled.unwrap().version.as_str(),
            "1.3.1",
            "넘긴 것은 1.3.0뿐이다"
        );

        // 봇이 깔지 않는 항목은 처음 한 번만 깨운다
        let f = Fake::cli_only("update = \"never\"\n");
        assert_eq!(f.run_on(21, &first), woke(0, 1));
        f.give_and_tell(&said_on(21));
        assert_eq!(f.run_on(22, &both), nothing());
        assert_eq!(f.item().hands.as_str(), "notify");
    }

    // 버전을 적지 않던 옛 판이 남긴 줄입니다.
    #[test]
    fn old_told_lines_do_not_turn_fresh_at_once() {
        let names = ["demo-cli", "demo-tool", "demo-old"];
        let f = Fake::new();
        f.programs(&names.map(|name| program(name, &format!("npm:{name}"), false)));
        let key = |name: &str| format!("newer:demo-book/{name}:behind");
        f.seed(|s| {
            s.last_weekly = Some(now());
            for name in names {
                s.told.insert(
                    key(name),
                    ToldEntry {
                        first: now() - day(),
                        missed: 0,
                        last: Some(now() - day()),
                        version: None,
                        version_at: None,
                    },
                );
            }
        });
        let wake = |when: u32, first: &[Release]| {
            let when = at(&on(when));
            let answers = [first, &[V130], &[V130]].map(|all| read_at(when, all, 72));
            let rows = names.iter().zip(&answers);
            f.rows(
                rows.map(|(name, a)| npm_row(name, "1.2.3", a.latest.as_deref()))
                    .collect(),
            );
            f.answer_with(answers.to_vec());
            f.set_start(when);
            f.wake().out
        };
        assert_eq!(wake(21, &[V130]), nothing());
        let told = f.state().told;
        for name in names {
            let entry = &told[&key(name)];
            let version = entry.version.as_ref().map(|version| version.as_str());
            assert_eq!((version, entry.version_at), (Some("1.3.0"), None), "{name}");
        }
        // 언제 알렸는지는 모른다
        assert!(f.list().items.iter().all(|item| item.told.is_none()));
        // 다음 새 버전은 그 항목만 새 것이다
        assert_eq!(wake(22, &[V130, V131]), woke(0, 1));
        assert!(f.fresh_keys().contains(&(key("demo-cli"), true)));
    }

    #[test]
    fn an_early_failure_is_tried_once_more_when_it_settles() {
        let f = Fake::cli_only("");
        let day = released(&[V130]);
        assert_eq!(f.run_on(21, &day), woke(0, 1));
        f.give_and_tell(&said_on(21));
        // 급하다고 보고 72시간 앞에 해 보다 실패했다
        f.did_on(21, DidResult::Failed, true);
        let day = Day {
            findings: vec![not_up()],
            ..day
        };
        assert_eq!(f.run_on(22, &day), woke(0, 1));
        f.give_and_tell(&said_on(22));
        assert_eq!(f.run_on(23, &day), nothing());
        assert_eq!(f.run_on(24, &day), woke(1, 0));
        f.give_and_tell(&said_on(24));
        // 한 번 더 한 뒤의 실패는 72시간 뒤의 것이라 멈춘다
        f.did_on(24, DidResult::Failed, false);
        for when in [25, 26] {
            assert_eq!(f.run_on(when, &day), nothing(), "{when}");
        }
    }

    #[test]
    fn a_no_wait_program_wakes_on_day_one_and_a_failure_is_not_retried() {
        let f = Fake::cli_only("no_wait = true\n");
        let day = Day {
            no_wait: true,
            ..released(&[V130])
        };
        assert_eq!(f.run_on(21, &day), woke(1, 1));
        let item = f.item();
        assert_eq!(cell(&item.settled), Some(("1.3.0", Some(5), "unread")));
        assert_eq!(item.wait_hours, Some(0));
        f.give_and_tell(&said_on(21));
        f.did_on(21, DidResult::Failed, true);
        let day = Day {
            findings: vec![not_up()],
            ..day
        };
        assert_eq!(f.run_on(22, &day), woke(0, 1));
        f.give_and_tell(&said_on(22));
        // 기다리는 항목이면 24일에 한 번 더 깨운다(an_early_failure_is_tried_once_more_when_it_settles)
        for when in [23, 24, 25] {
            assert_eq!(f.run_on(when, &day), nothing(), "{when}");
        }
    }

    #[test]
    fn an_accepted_item_wakes_only_when_it_settles() {
        let f = Fake::cli_only(&accepted("program.outdated:demo-book/demo-cli"));
        let day = released(&[V130]);
        for when in [21, 23] {
            assert_eq!(f.run_on(when, &day), nothing(), "{when}");
            let list = f.list();
            assert_eq!((list.items.len(), list.withheld.accepted), (1, 1));
            assert!(list.notices.is_empty(), "{when}");
        }
        assert_eq!(f.run_on(24, &day), woke(1, 0));
    }

    #[test]
    fn a_held_or_company_item_does_not_wake_by_settling() {
        let day = released(&[V130]);
        let f = Fake::cli_only("update = \"never\"\n");
        assert_eq!(f.run_on(21, &day), woke(0, 1));
        f.give_and_tell(&said_on(21));
        assert_eq!(f.run_on(24, &day), nothing());
        let item = f.item();
        assert!(item.settled.is_some());
        assert_eq!(item.why.unwrap().as_str(), "held");
        assert_eq!(item.told, Some(at(&said_on(21))));

        // 회사 서버의 항목은 올려도 됨이어도 같다
        let f = Fake::new();
        f.programs(&[
            "\n[[devices]]\nname = \"demo-server\"\nkind = \"server\"\nscope = \"company\"\nssh = \"demo-work-alias\"\n".to_string(),
            program("demo-cli", "npm:demo-cli", true).replace("demo-book", "demo-server"),
        ]);
        f.seed(|s| s.last_weekly = Some(now()));
        let wake = |when: u32| {
            let when = at(&on(when));
            let row = npm_row("demo-cli", "1.2.3", Some("1.3.0"));
            let report = Report {
                schema_version: SCHEMA_VERSION,
                file: ReportFile::Local,
                generated_at: when,
                projects: vec![],
                devices: vec![DeviceSection::read("demo-server", when, None, vec![row])],
                findings: vec![],
                plugins: vec![],
                lookups: vec![],
            };
            write_report(&f.data(), &report).unwrap();
            f.answer_with(vec![read_at(when, &[V130], 72)]);
            f.set_start(when);
            f.wake().out
        };
        assert_eq!(wake(21), woke(0, 1));
        f.give_and_tell(&said_on(21));
        assert_eq!(wake(24), nothing());
        let item = f.item();
        assert!(item.settled.is_some());
        assert_eq!(item.why.unwrap().as_str(), "company-server");
    }

    #[test]
    fn a_new_vuln_between_the_days_wakes() {
        let f = Fake::cli_only("");
        let day = released(&[V130]);
        assert_eq!(f.run_on(21, &day), woke(0, 1));
        f.give_and_tell(&said_on(21));
        let day = Day {
            findings: vec![vuln_found("demo-cli", Severity::High)],
            ..day
        };
        assert_eq!(f.run_on(22, &day), woke(0, 1));
        let fresh: Vec<Kind> = f
            .list()
            .notices
            .iter()
            .filter(|n| n.fresh)
            .map(|n| n.kind)
            .collect();
        assert_eq!(fresh, [Kind::Vuln]);
        f.give_and_tell(&said_on(22));
        assert_eq!(f.run_on(23, &day), nothing());
    }

    impl Fake {
        // 조회 봇이 when에 demo-cli의 그 버전을 넘긴 것으로 둡니다. 앞에 넘긴 것은 지워집니다.
        fn hand(&self, to: &str, when: DateTime<Utc>) {
            let order = Order {
                device: "demo-book".into(),
                name: "demo-cli".into(),
                to: Ver::of(Some(to)),
                why: Why::Settled,
                early: Some(false),
                at: when,
                version: Ver::of(Some("1.2.3")),
                install: Word::fixed("npm-global"),
                method: Word::fixed("run"),
                daemon: false,
                started: None,
                end: None,
            };
            orders::change(&self.data(), ZERO, |all| {
                *all = vec![order];
                ((), true)
            })
            .unwrap();
        }

        // 목록의 demo-cli 줄에 실린 넘긴 것입니다.
        fn handed(&self) -> Option<(String, String, DateTime<Utc>)> {
            let order = self.item().order?;
            Some((order.to.into(), order.why.into(), order.at))
        }
    }

    #[test]
    fn a_handed_version_does_not_wake_again_but_a_higher_one_does() {
        let both = released(&[V130, V131]);
        let f = Fake::cli_only("");
        assert_eq!(f.run_on(22, &both), woke(0, 1));
        f.give_and_tell(&said_on(22));
        assert_eq!(f.run_on(24, &both), woke(1, 0));
        assert_eq!(f.handed(), None);

        // 넘긴 뒤의 실행은 건너뛰고, 줄에는 넘긴 것이 초까지의 때로 실린다
        f.hand("1.3.0", at("2026-12-24T07:02:00.987Z"));
        assert_eq!(f.run_at(at("2026-12-24T08:00:00Z"), &both), nothing());
        let first = ("1.3.0", "settled", at("2026-12-24T07:02:00Z"));
        let (to, why, when) = f.handed().unwrap();
        assert_eq!((to.as_str(), why.as_str(), when), first);
        assert!(f.item().settled.is_some());

        // 더 높은 버전이 72시간을 지나면 깨운다. 그것도 넘기면 다시 조용하다
        assert_eq!(f.run_on(25, &both), woke(1, 0));
        assert_eq!(f.item().settled.unwrap().version.as_str(), "1.3.1");
        assert_eq!(f.handed().unwrap().0, "1.3.0");
        f.hand("1.3.1", at("2026-12-25T07:02:00Z"));
        assert_eq!(f.run_at(at("2026-12-25T08:00:00Z"), &both), nothing());

        // 처리 봇이 해 본 것은 기다리는 것이 아니라 싣지 않는다
        orders::change(&f.data(), ZERO, |all| {
            all[0].end = Some(orders::End::Failed);
            ((), true)
        })
        .unwrap();
        f.run_at(at("2026-12-25T08:10:00Z"), &both);
        assert_eq!(f.handed(), None);
    }

    // 이름이 같은 항목이 두 장비에 있으면 넘긴 장비의 줄에만 실린다.
    #[test]
    fn an_order_fills_only_the_row_of_its_device() {
        let f = Fake::new();
        let cli = program("demo-cli", "npm:demo-cli", false);
        f.programs(&[
            "\n[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"personal\"\nssh = \"demo-mini\"\n".to_string(),
            cli.replace("demo-book", "demo-mini"),
            cli,
        ]);
        let devices = ["demo-mini", "demo-book"];
        let row = || npm_row("demo-cli", "1.2.3", Some("1.3.0"));
        let report = Report {
            schema_version: SCHEMA_VERSION,
            file: ReportFile::Personal,
            generated_at: now(),
            projects: vec![],
            devices: devices
                .map(|device| DeviceSection::read(device, now(), None, vec![row()]))
                .to_vec(),
            findings: vec![],
            plugins: vec![],
            lookups: vec![],
        };
        write_report(&f.data(), &report).unwrap();
        f.answer_with(vec![cli_answer(), cli_answer()]);
        f.hand("1.3.0", now() - chrono::Duration::hours(1));
        f.wake();
        let items = f.list().items;
        let mut filled: Vec<_> = items
            .iter()
            .map(|item| (item.device.as_str(), item.order.is_some()))
            .collect();
        filled.sort();
        assert_eq!(filled, [("demo-book", true), ("demo-mini", false)]);
        assert!(items.iter().all(|item| item.hands.as_str() == "install"));
    }

    // 24일에 나온 1.3.0을 그날 알린 데입니다. 72시간은 27일에야 지나므로 그 앞의 실행은 쪽지로만 깨어납니다.
    fn told_not_settled() -> (Fake, Day) {
        let day = released(&[("1.3.0", "2026-12-24T02:00:00Z")]);
        let f = Fake::cli_only("");
        assert_eq!(f.run_on(24, &day), woke(0, 1));
        f.give_and_tell(&said_on(24));
        (f, day)
    }

    #[test]
    fn a_waiting_order_is_noted_after_24_hours_and_a_dropped_one_after_7_days() {
        let opinion = |f: &Fake, line: &str| {
            f.programs(&[program("demo-cli", "npm:demo-cli", false), line.into()]);
        };
        let skipped = |word: &str, since: &str| Some(skip_line(word, since));
        let second = chrono::Duration::seconds(1);
        // (넘긴 때, 쪽지가 생기는 때, 바로 앞에서 깨우는 쪽지, 생기는 쪽지, 그때의 지역 시각)
        for (handed, due, before, word, since) in [
            (
                "2026-12-24T08:00:00Z",
                "2026-12-25T08:00:00Z",
                None,
                "orders-waiting",
                "12월 25일 17:00",
            ),
            (
                "2026-12-18T08:00:00Z",
                "2026-12-25T08:00:00Z",
                Some("orders-waiting"),
                "orders-dropped",
                "12월 25일 17:00",
            ),
        ] {
            let (f, day) = told_not_settled();
            let due = at(due);
            f.hand("1.3.0", at(handed));
            // 1초 앞
            let early = f.run_at(due - second, &day);
            match before {
                None => assert_eq!(early, nothing(), "{word}"),
                Some(_) => {
                    assert_eq!(early, woke(0, 1), "{word}");
                    f.give_and_tell("2026-12-25T07:59:59Z");
                }
            }
            assert_eq!(f.notes(), Vec::from_iter(before), "{word}");
            assert!(f.handed().is_some(), "{word}");
            // 그때: 처음 한 번 깨운다
            assert_eq!(f.run_at(due, &day), woke(0, 1), "{word}");
            assert_eq!(f.notes(), [word]);
            assert_eq!(f.handed().is_some(), before.is_none(), "{word}");
            f.give_and_tell("2026-12-25T08:03:10Z");
            // 다음 날은 깨우지 않는다. 점검을 하지 못한 실행에도 쪽지는 있다
            let next = at("2026-12-26T08:00:00Z");
            assert_eq!(f.run_at(next, &day), skipped(word, since));
            f.check_with(vec![failed()]);
            f.run_at(next + second, &day);
            let mut notes = f.notes();
            notes.sort();
            assert_eq!(notes, ["check", word]);
            f.check_with(vec![Checked::Good { warnings: vec![] }]);

            // 잠그면 없다
            opinion(&f, "update = \"never\"\n");
            assert_eq!(f.run_at(next + second * 2, &day), nothing(), "{word}");
            assert_eq!(f.notes(), Vec::<String>::new());
            // 다시 넘기면 없다. 넘긴 때가 실행과 같은 초여도 앞날로 보지 않는다
            opinion(&f, "");
            f.hand("1.3.0", at("2026-12-26T08:10:00.500Z"));
            let same_second = at("2026-12-26T08:10:00.900Z");
            assert_eq!(f.run_at(same_second, &day), nothing(), "{word}");
            assert_eq!(f.notes(), Vec::<String>::new());
            assert!(f.handed().is_some(), "{word}");
        }
    }

    impl Fake {
        // demo-book의 프로그램마다 1.3.0을 넘긴 줄을 둡니다: (이름, 넘긴 때, 올리기를 시작한 때)
        fn hand_rows(&self, rows: &[(&str, &str, Option<&str>)]) {
            let rows = rows.iter().map(|(name, handed, started)| Order {
                device: "demo-book".into(),
                name: name.to_string(),
                to: Ver::of(Some("1.3.0")),
                why: Why::Urgent,
                early: None,
                at: at(handed),
                version: Ver::of(Some("1.2.3")),
                install: Word::fixed("npm-global"),
                method: Word::fixed("run"),
                daemon: false,
                started: started.map(at),
                end: None,
            });
            orders::change(&self.data(), ZERO, |all| {
                *all = rows.collect();
                ((), true)
            })
            .unwrap();
        }

        // 목록의 쪽지의 키들입니다.
        fn note_keys(&self) -> Vec<String> {
            let notices = self.list().notices.into_iter();
            let notes = notices.filter(|n| n.kind == Kind::Note);
            notes.map(|n| n.key).collect()
        }
    }

    // 올리기가 도중에 끊겨 시작만 남은 줄은 다시 내주지 않지만, 시작에서 하루가 지나면 알린다.
    #[test]
    fn an_order_cut_midway_is_noted_a_day_after_it_started() {
        let (f, day) = told_not_settled();
        let rows = [(
            "demo-cli",
            "2026-12-24T07:30:00Z",
            Some("2026-12-24T08:10:00.700Z"),
        )];
        f.hand_rows(&rows);
        // 23시간, 하루의 0.1초 앞
        for early in ["2026-12-25T07:10:00Z", "2026-12-25T08:10:00.600Z"] {
            assert_eq!(f.run_at(at(early), &day), nothing(), "{early}");
            assert!(f.note_keys().is_empty(), "{early}");
        }
        // 25시간. 때는 다른 쪽지처럼 초까지다
        assert_eq!(f.run_at(at("2026-12-25T09:10:00Z"), &day), woke(0, 1));
        assert_eq!(f.note_keys(), ["note:orders-waiting@2026-12-25T08:10:00Z"]);
        // 목록의 줄에는 넘긴 것으로 싣지 않는다
        assert_eq!(f.handed(), None);
        f.give_and_tell("2026-12-25T09:13:10Z");
        assert_eq!(
            f.run_at(at("2026-12-25T10:00:00Z"), &day),
            Some(skip_line("orders-waiting", "12월 25일 17:10"))
        );
        // 끝이 적히면 없다
        orders::change(&f.data(), ZERO, |all| {
            all[0].end = Some(orders::End::Failed);
            ((), true)
        })
        .unwrap();
        assert_eq!(f.run_at(at("2026-12-25T10:10:00Z"), &day), nothing());
        // 봇이 적은 것도 끝이다(넘긴 때 이후의 기록)
        f.hand_rows(&[(
            "demo-cli",
            "2026-12-24T07:05:00Z",
            Some("2026-12-24T07:06:00Z"),
        )]);
        f.did_on(24, DidResult::Skipped, true);
        assert_eq!(f.run_at(at("2026-12-25T10:20:00Z"), &day), nothing());
        assert!(f.note_keys().is_empty());
    }

    // 하루를 넘긴 것이 새로 생길 때마다 한 번씩 깨운다. 하나가 처리되어 앞의 때로 돌아간 것은 이미 알린 것이다.
    #[test]
    fn each_order_that_passes_a_day_wakes_once() {
        let first = "note:orders-waiting@2026-12-25T08:00:00Z";
        let second = "note:orders-waiting@2026-12-26T10:00:00Z";
        let cli = ("demo-cli", "2026-12-24T08:00:00Z", None);
        // 뒤에 넘긴 것은 기다리는 줄이거나, 하루 앞에 시작하고 끊긴 줄이다
        for tool in [
            ("demo-tool", "2026-12-25T10:00:00Z", None),
            (
                "demo-tool",
                "2026-12-24T09:00:00Z",
                Some("2026-12-25T10:00:00Z"),
            ),
        ] {
            let (f, day) = told_not_settled();
            let both = ["demo-cli", "demo-tool"];
            f.programs(&both.map(|name| program(name, &format!("npm:{name}"), false)));
            let run = |when: &str| f.run_at(at(when), &day);
            // 보고서에 줄이 없는 demo-tool의 알림은 먼저 알려 둔다. 아래에서 깨우는 것은 쪽지뿐이다
            assert_eq!(run("2026-12-24T07:30:00Z"), woke(0, 1));
            f.give_and_tell("2026-12-24T07:33:10Z");
            assert_eq!(run("2026-12-24T07:40:00Z"), nothing());
            f.hand_rows(&[cli, tool]);
            assert_eq!(run("2026-12-25T10:30:00Z"), woke(0, 1));
            assert_eq!(f.note_keys(), [first]);
            f.give_and_tell("2026-12-25T10:33:10Z");
            let skipped = Some(skip_line("orders-waiting", "12월 25일 17:00"));
            assert_eq!(run("2026-12-26T09:59:59Z"), skipped);
            assert_eq!(f.note_keys(), [first]);

            // 둘째 것이 하루를 넘겼다
            assert_eq!(run("2026-12-26T10:00:00Z"), woke(0, 1));
            assert_eq!(f.note_keys(), [second]);
            f.give_and_tell("2026-12-26T10:03:10Z");
            let later = Some(skip_line("orders-waiting", "12월 26일 19:00"));
            assert_eq!(run("2026-12-26T11:00:00Z"), later);

            // 둘째 것이 처리됐다
            f.hand_rows(&[cli]);
            assert_eq!(run("2026-12-26T12:00:00Z"), skipped);
            assert_eq!(f.note_keys(), [first]);
        }
    }

    #[test]
    fn unreadable_orders_give_the_state_note() {
        const TEXT: &str = "넘긴 것(agent-orders.json)이나 봇의 기록을 읽지 못했습니다";
        let when = at("2026-12-24T08:00:00Z");
        let broken = |f: &Fake, file: &str| std::fs::write(f.data().join(file), "not json");
        // 깨진 넘긴 것의 파일, 그리고 넘긴 것이 있는데 깨진 봇의 기록
        for (handed, file) in [(false, orders::FILE), (true, did::FILE)] {
            let (f, day) = told_not_settled();
            if handed {
                f.hand("1.3.0", at("2026-12-24T07:30:00Z"));
            }
            broken(&f, file).unwrap();
            assert_eq!(f.run_at(when, &day), woke(0, 1), "{file}");
            assert_eq!(f.notes(), ["state"], "{file}");
            assert_eq!(f.handed(), None, "{file}");
            assert!(f.logged().iter().any(|line| line == TEXT), "{file}");
        }
        // 넘긴 것이 없어도 봇의 기록을 읽지 못하면 알린다. 처음 한 번 깨우고 그 뒤는 조용하다
        let (f, day) = told_not_settled();
        broken(&f, did::FILE).unwrap();
        assert_eq!(f.run_at(when, &day), woke(0, 1));
        assert_eq!(f.notes(), ["state"]);
        assert!(!f.logged().iter().any(|line| line == TEXT));
        f.give_and_tell("2026-12-24T08:03:10Z");
        assert_eq!(
            f.run_at(at("2026-12-24T09:00:00Z"), &day),
            Some(skip_line("state", "12월 24일 17:00"))
        );
        // 다시 읽히면 없다
        std::fs::remove_file(f.data().join(did::FILE)).unwrap();
        assert_eq!(f.run_at(at("2026-12-24T09:10:00Z"), &day), nothing());
        assert_eq!(f.notes(), Vec::<String>::new());
    }

    impl Fake {
        // 보고서의 줄이 새로 읽은 답보다 묵은 날을 돌립니다.
        fn run_row(&self, when: u32, row: ProgramVersion, releases: &[Release]) -> Option<String> {
            let when = at(&on(when));
            self.rows(vec![row]);
            self.answer_with(vec![read_at(when, releases, 72)]);
            self.set_start(when);
            self.wake().out
        }

        // 목록의 새 버전 알림들입니다.
        fn newer(&self) -> Vec<Notice> {
            let all = self.list().notices.into_iter();
            all.filter(|n| n.kind == Kind::Newer).collect()
        }
    }

    // demo-cli 1.2.3의 줄입니다. latest는 보고서가 아는 최신입니다.
    fn reported(status: ProgramStatus, latest: &str) -> ProgramVersion {
        ProgramVersion {
            status,
            ..npm_row("demo-cli", "1.2.3", Some(latest))
        }
    }

    // 보고서의 최신은 하루 묵을 수 있다. 새로 읽은 답의 버전으로 새 것을 정하고 그 버전을 적는다.
    #[test]
    fn a_version_only_the_fresh_answer_has_wakes_and_is_told() {
        let stale = || reported(ProgramStatus::Behind, "1.3.0");
        let key = "newer:demo-book/demo-cli:behind";
        let f = Fake::cli_only("");
        assert_eq!(f.run_row(21, stale(), &[V130]), woke(0, 1));
        f.give_and_tell(&said_on(21));
        assert_eq!(f.run_row(22, stale(), &[V130, V131]), woke(0, 1));
        assert_eq!(f.newer()[0].latest.as_str(), "1.3.1");
        f.give_and_tell(&said_on(22));
        let version = f.state().told[key].version.clone();
        assert_eq!(version.unwrap().as_str(), "1.3.1");
        // 알린 뒤에는 보고서가 아직 묵었어도 조용하고, 목록의 told는 그 버전을 알린 때다
        assert_eq!(f.run_row(23, stale(), &[V130, V131]), nothing());
        assert_eq!(f.item().told, Some(at(&said_on(22))));

        // 알리기만 하는 항목은 보고서의 버전 그대로다
        let f = Fake::cli_only("update = \"never\"\n");
        assert_eq!(f.run_row(22, stale(), &[V130, V131]), woke(0, 1));
        assert_eq!(f.newer()[0].latest.as_str(), "1.3.0");
    }

    // 보고서의 줄이 최신으로 보여 알림이 없던 날에도, 새로 읽은 답이 더 높으면 그날 알린다.
    #[test]
    fn a_row_that_looks_latest_wakes_by_the_fresh_answer() {
        const V200: Release = ("2.0.0", "2026-12-21T02:00:00Z");
        for (release, word, severity, after) in [
            (V130, "behind", Severity::Low, ProgramStatus::Behind),
            (V200, "major", Severity::Medium, ProgramStatus::Major),
        ] {
            let f = Fake::cli_only("");
            let row = || reported(ProgramStatus::Latest, "1.2.3");
            assert_eq!(f.run_row(21, row(), &[release]), woke(0, 1), "{word}");
            let made = f.newer();
            assert_eq!(made.len(), 1);
            assert_eq!(made[0].key, format!("newer:demo-book/demo-cli:{word}"));
            assert_eq!(made[0].since, at(&on(21)));
            f.give_and_tell(&said_on(21));

            // 다음 날의 보고서는 뒤처짐이다. 보고서의 줄로 지은 알림은 어제 지은 것과 글자 그대로 같고 새 것이 아니다
            let id = "program.outdated:demo-book/demo-cli";
            let finding = Finding {
                severity,
                ..found(id, Scope::Personal, Menu::Program, Some("demo-book"), None)
            };
            let when = at(&on(22));
            f.rows(vec![reported(after, release.0)]);
            f.more(vec![finding]);
            f.answer_with(vec![read_at(when, &[release], 72)]);
            f.set_start(when);
            assert_eq!(f.wake().out, nothing(), "{word}");
            let by_row = f.newer();
            let same = Notice {
                fresh: false,
                since: by_row[0].since,
                ..made[0].clone()
            };
            assert_eq!(by_row, [same], "{word}");
        }
    }

    // 보고서가 이틀째 묵어도 처음 본 때가 이어지고 다시 깨우지 않는다.
    #[test]
    fn a_notice_made_from_the_answer_carries_on_while_the_row_is_stale() {
        let f = Fake::cli_only("");
        let row = || reported(ProgramStatus::Latest, "1.2.3");
        assert_eq!(f.run_row(21, row(), &[V130]), woke(0, 1));
        f.give_and_tell(&said_on(21));
        assert_eq!(f.run_row(22, row(), &[V130]), nothing());
        assert_eq!(f.newer()[0].since, at(&on(21)));
        assert_eq!(f.run_row(23, row(), &[V130, V131]), woke(0, 1));
    }

    // 점검이 최신을 읽지 못한 줄도 같다: 새로 읽은 버전으로 한 번 깨우고, 알린 뒤에는 조용하다.
    #[test]
    fn a_row_without_a_known_latest_wakes_once_by_the_fresh_answer() {
        let f = Fake::cli_only("");
        let row = || ProgramVersion {
            status: ProgramStatus::Unknown,
            ..npm_row("demo-cli", "1.2.3", None)
        };
        assert_eq!(f.run_row(21, row(), &[V130]), woke(0, 1));
        let key = "newer:demo-book/demo-cli:behind".to_string();
        assert_eq!(f.fresh_keys(), [(key, true)]);
        f.give_and_tell(&said_on(21));
        assert_eq!(f.run_row(22, row(), &[V130]), nothing());
        assert_eq!(f.item().told, Some(at(&said_on(21))));
    }

    // 답에서 지은 알림도 보고서의 줄로 짓는 알림과 같은 거름을 지난다.
    #[test]
    fn a_notice_made_from_the_answer_passes_the_same_filters() {
        let latest = || reported(ProgramStatus::Latest, "1.2.3");
        // 수용한 항목은 줄이 목록에 있어도 알리지 않고 센다
        let f = Fake::cli_only(&accepted("program.outdated:demo-book/demo-cli"));
        assert_eq!(f.run_row(21, latest(), &[V130]), nothing());
        assert_eq!((f.newer().len(), f.list().withheld.accepted), (0, 1));
        assert_eq!(f.list().items.len(), 1);
        // 봇이 깔지 않는 항목에는 짓지 않는다
        let f = Fake::cli_only("update = \"never\"\n");
        assert_eq!(f.run_row(21, latest(), &[V130]), nothing());
        assert_eq!((f.newer().len(), f.list().items.len()), (0, 1));
        // 지원이 끝난 줄은 ended로만 알린다
        let f = Fake::cli_only("");
        let ended = reported(ProgramStatus::Eol, "1.2.3");
        assert_eq!(f.run_row(21, ended, &[V130]), woke(0, 1));
        assert!(f.newer().is_empty());
        // 답에도 더 높은 버전이 없으면 없다
        let f = Fake::cli_only("");
        assert_eq!(f.run_row(21, latest(), &[]), nothing());
    }

    // 여기부터 사람 없이 돈 점검(check --unattended)의 결과를 쓰는 실행입니다.

    // 그만큼 전에 잘 끝난 줄입니다. 시작은 그 2분 전입니다.
    fn ran(ago: chrono::Duration) -> Row {
        let ended = now() - ago;
        Row {
            started: ended - chrono::Duration::minutes(2),
            ended: Some(ended),
            end: Some(End::Good),
            offline: false,
            used: false,
        }
    }

    // 쓸 만한 줄이지만 보고서나 봇의 기록 때문에 쓰지 않을 때 깨움 기록에 남는 글입니다(1시간 전에 끝난 줄).
    const CHANGED_AFTER: &str = "사람 없이 돈 점검(12월 21일 15:00에 끝남) 뒤에 보고서나 봇의 기록이 바뀌었거나 읽히지 않아 스스로 점검합니다";

    impl Fake {
        // 줄과 그 점검이 남긴 개인 보고서입니다. 보고서의 때는 진짜 점검처럼 시작한 때입니다.
        fn ran(&self, by: By, row: Row) {
            self.report_at(ReportFile::Personal, row.started);
            runs::put(&self.data(), by, row, ZERO).unwrap();
        }

        // 써 둔 보고서(없으면 빈 것)의 바뀐 때만 옮깁니다.
        fn report_at(&self, file: ReportFile, when: DateTime<Utc>) {
            let old = crate::report::read_report(&self.data(), file).unwrap();
            let report = Report {
                generated_at: when,
                ..old.unwrap_or(Report {
                    schema_version: SCHEMA_VERSION,
                    file,
                    generated_at: when,
                    projects: vec![],
                    devices: vec![],
                    findings: vec![],
                    plugins: vec![],
                    lookups: vec![],
                })
            };
            write_report(&self.data(), &report).unwrap();
        }

        fn personal_path(&self) -> PathBuf {
            self.data().join("reports/personal.json")
        }

        fn ran_bytes(&self) -> Vec<u8> {
            std::fs::read(self.data().join(runs::FILE)).unwrap()
        }
    }

    #[test]
    fn without_a_record_the_wake_syncs_and_checks_itself_and_makes_no_record() {
        let f = Fake::new();
        f.sync_with(&[]);
        f.wake();
        assert_eq!(f.calls(), ["sync", "check", "plan"]);
        assert_eq!(f.state().last_good_check, Some(now()));
        assert!(
            !f.logged()
                .iter()
                .any(|line| line.contains("사람 없이 돈 점검"))
        );
        for file in [runs::FILE, runs::LOCK] {
            assert!(!f.data().join(file).exists(), "{file}");
        }
    }

    #[test]
    fn a_good_record_is_used_once_and_the_items_are_still_there() {
        for by in [By::Schedule, By::Hand] {
            let ended = now() - chrono::Duration::hours(1);
            let (own, f) = (Fake::new(), Fake::new());
            for one in [&own, &f] {
                one.sync_with(&[]);
                one.one_cli(true); // demo-cli 1.2.3과 그 답
            }
            f.ran(by, ran(chrono::Duration::hours(1)));
            assert_eq!(f.wake(), own.wake());
            assert_eq!(
                (f.calls(), own.calls()),
                (vec!["plan"], vec!["sync", "check", "plan"])
            );
            assert_eq!(f.list().items.len(), 1);
            assert_eq!(
                (f.list().items, f.list().notices),
                (own.list().items, own.list().notices)
            );
            assert_eq!(f.state().last_good_check, Some(ended));
            assert!(f.notes().is_empty());
            // 도우미의 stamp는 +9시간입니다(now는 07:00Z)
            assert!(f.logged().contains(
                &"사람 없이 돈 점검(12월 21일 15:00에 끝남)의 결과를 씁니다".to_string()
            ));
            // 둘째 wake는 스스로 점검합니다
            f.wake();
            assert_eq!(f.calls(), ["plan", "sync", "check", "plan"]);
            assert_eq!(f.state().last_good_check, Some(now()));
        }
    }

    #[test]
    fn a_record_that_does_not_count_is_left_as_it_was() {
        let hour = chrono::Duration::hours(1);
        let second = chrono::Duration::seconds(1);
        let cases = [
            (
                "실패",
                Row {
                    end: Some(End::Failed),
                    ..ran(hour)
                },
            ),
            (
                "이미 씀",
                Row {
                    used: true,
                    ..ran(hour)
                },
            ),
            ("3시간이 넘음", ran(hour * 3 + second)),
            ("끝난 때가 앞날", ran(-second)),
            (
                "오프라인으로 돎",
                Row {
                    offline: true,
                    ..ran(hour)
                },
            ),
            (
                "끝이 없음",
                Row {
                    ended: None,
                    end: None,
                    ..ran(hour)
                },
            ),
        ];
        for (name, row) in cases {
            let f = Fake::new();
            f.sync_with(&[]);
            f.ran(By::Schedule, row);
            let before = f.ran_bytes();
            f.wake();
            assert_eq!(f.calls(), ["sync", "check", "plan"], "{name}");
            assert_eq!(f.ran_bytes(), before, "{name}");
            assert_eq!(f.state().last_good_check, Some(now()), "{name}");
        }
    }

    #[test]
    fn an_offline_wake_checks_itself_and_leaves_the_record() {
        let f = Fake::new();
        f.sync_with(&[]);
        f.ran(By::Schedule, ran(chrono::Duration::hours(1)));
        let before = f.ran_bytes();
        f.set_offline(true);
        f.wake();
        assert_eq!((f.calls(), f.ran_bytes()), (vec!["check"], before));
    }

    #[test]
    fn a_wake_after_a_cut_one_leaves_the_record_for_the_next() {
        let f = Fake::new();
        f.sync_with(&[]);
        f.ran(By::Schedule, ran(chrono::Duration::hours(1)));
        f.seed(|s| {
            s.run = Run {
                started: Some(now() - day()),
                ended: None,
            }
        });
        let before = f.ran_bytes();
        f.wake();
        assert_eq!((f.calls(), f.ran_bytes()), (vec![], before));
        f.wake();
        assert_eq!(f.calls(), ["plan"]);
    }

    #[test]
    fn a_wake_that_cannot_mark_the_record_checks_itself() {
        let f = Fake::new();
        f.sync_with(&[]);
        f.ran(By::Schedule, ran(chrono::Duration::hours(1)));
        let _held = lock_within(&f.data().join(runs::LOCK), ZERO)
            .unwrap()
            .unwrap();
        f.wake();
        assert_eq!(f.calls(), ["sync", "check", "plan"]);
        assert_eq!(f.state().last_good_check, Some(now()));
        assert!(f.logged().iter().any(|line| {
            line.starts_with("사람 없이 돈 점검을 쓴 것으로 적지 못해 스스로 점검합니다: ")
        }));
    }

    #[test]
    fn the_record_is_marked_before_the_list_is_saved() {
        let f = Fake::new();
        f.ran(By::Schedule, ran(chrono::Duration::hours(1)));
        f.hold_on_plan(); // 고르기 뒤로 목록을 저장하지 못합니다
        f.wake();
        assert!(runs::read(&f.data()).schedule.unwrap().used);
    }

    #[test]
    fn a_wrong_config_or_marker_leaves_the_record() {
        let cases: [Prepare; 2] = [|f| f.write_config("demo = ["), |f| f.remove_marker()];
        for prepare in cases {
            let f = Fake::new();
            f.ran(By::Schedule, ran(chrono::Duration::hours(1)));
            prepare(&f);
            let before = f.ran_bytes();
            f.wake();
            assert_eq!((f.calls(), f.ran_bytes()), (vec![], before));
        }
    }

    // 쓸 만한 줄을 두고 한 번 깨웠을 때, 줄을 쓰지 않고 스스로 점검했는지 봅니다.
    fn assert_checked_itself(f: &Fake, name: &str) {
        let before = f.ran_bytes();
        f.wake();
        assert_eq!(f.calls(), ["sync", "check", "plan"], "{name}");
        assert_eq!(f.ran_bytes(), before, "{name}");
        assert!(!runs::read(&f.data()).schedule.unwrap().used, "{name}");
        assert_eq!(f.logged(), [CHANGED_AFTER], "{name}");
        assert_eq!(f.state().last_good_check, Some(now()), "{name}");
    }

    #[test]
    fn a_record_is_not_used_when_the_reports_changed_after_the_run() {
        let ended = now() - chrono::Duration::hours(1);
        for file in [ReportFile::Personal, ReportFile::Local] {
            for later in [chrono::Duration::seconds(1), chrono::Duration::minutes(30)] {
                let f = Fake::new();
                f.sync_with(&[]);
                f.ran(By::Schedule, ran(chrono::Duration::hours(1)));
                f.report_at(file, ended + later); // 다른 쪽 보고서는 그 점검의 것 그대로입니다
                assert_checked_itself(&f, &format!("{file:?} {later}"));
            }
        }
    }

    #[test]
    fn a_record_is_not_used_when_no_report_is_read() {
        let cases: [(&str, Prepare); 2] = [
            ("없음", |f| {
                std::fs::remove_file(f.personal_path()).unwrap()
            }),
            ("깨짐", |f| {
                std::fs::write(f.personal_path(), "demo {").unwrap()
            }),
        ];
        for (name, spoil) in cases {
            let f = Fake::new();
            f.sync_with(&[]);
            f.ran(By::Schedule, ran(chrono::Duration::hours(1)));
            spoil(&f);
            assert_checked_itself(&f, name);
        }
    }

    #[test]
    fn times_within_the_same_second_still_use_the_record() {
        let ended = now() - chrono::Duration::hours(1);
        let f = Fake::new();
        f.sync_with(&[]);
        f.ran(By::Schedule, ran(chrono::Duration::hours(1)));
        for file in [ReportFile::Personal, ReportFile::Local] {
            f.report_at(file, ended + chrono::Duration::milliseconds(400));
        }
        f.wake();
        assert_eq!(f.calls(), ["plan"]);
        assert!(runs::read(&f.data()).schedule.unwrap().used);
        assert_eq!(f.state().last_good_check, Some(ended));
    }

    // 봇의 기록에 그때의 줄 하나를 적습니다.
    fn bot_did(f: &Fake, result: DidResult, at: DateTime<Utc>) {
        let did = Did {
            device: "demo-book".into(),
            name: "claude".into(),
            from: None,
            to: "1.2.4".into(),
            result,
            at,
            early: false,
        };
        did::add(&f.data(), ZERO, did).unwrap();
    }

    // 깔기는 보고서를 다시 쓰지 않으므로 봇의 기록으로 가립니다. 결과의 낱말과 적힌 차례는 가리지 않습니다.
    #[test]
    fn a_record_is_not_used_when_the_bot_installed_after_the_run() {
        let ended = now() - chrono::Duration::hours(1);
        for result in [
            DidResult::Ok,
            DidResult::Failed,
            DidResult::Skipped,
            DidResult::Unknown,
        ] {
            let f = Fake::new();
            f.sync_with(&[]);
            f.ran(By::Schedule, ran(chrono::Duration::hours(1)));
            bot_did(&f, result, ended + chrono::Duration::seconds(1));
            bot_did(&f, DidResult::Ok, ended - day());
            assert_checked_itself(&f, &format!("{result:?}"));
        }
    }

    #[test]
    fn a_bot_row_from_before_the_run_does_not_block_the_use() {
        let ended = now() - chrono::Duration::hours(1);
        let f = Fake::new();
        f.sync_with(&[]);
        f.ran(By::Schedule, ran(chrono::Duration::hours(1)));
        bot_did(&f, DidResult::Ok, ended - day());
        bot_did(&f, DidResult::Ok, ended);
        // 같은 초는 뒤가 아닙니다
        let same_second = ended + chrono::Duration::milliseconds(400);
        bot_did(&f, DidResult::Ok, same_second);
        f.wake();
        assert_eq!(f.calls(), ["plan"]);
        assert!(runs::read(&f.data()).schedule.unwrap().used);
        assert_eq!(f.state().last_good_check, Some(ended));
    }

    // 뒤의 걸음도 읽지 못한 것을 적으므로 깨움 기록의 줄은 첫 줄만 봅니다.
    #[test]
    fn an_unreadable_bot_record_blocks_the_use() {
        let f = Fake::new();
        f.sync_with(&[]);
        f.ran(By::Schedule, ran(chrono::Duration::hours(1)));
        std::fs::write(f.data().join(did::FILE), "demo {").unwrap();
        let before = f.ran_bytes();
        f.wake();
        assert_eq!(f.calls(), ["sync", "check", "plan"]);
        assert_eq!(f.ran_bytes(), before);
        assert_eq!(f.logged()[0], CHANGED_AFTER);
        assert_eq!(f.state().last_good_check, Some(now()));
    }

    // 보고서를 읽은 횟수는 runs.rs의 take_asks_about_the_reports_only_for_a_usable_row가 붙잡습니다.
    #[test]
    fn an_install_without_a_record_reads_the_reports_as_before() {
        for with_report in [true, false] {
            let f = Fake::new();
            f.sync_with(&[]);
            if with_report {
                f.report_at(ReportFile::Personal, now());
            }
            f.wake();
            assert_eq!(f.calls(), ["sync", "check", "plan"]);
            assert_eq!(f.state().last_good_check, Some(now()));
            assert!(f.logged().is_empty(), "{:?}", f.logged());
            for file in [runs::FILE, runs::LOCK] {
                assert!(!f.data().join(file).exists(), "{file}");
            }
        }
    }
}
