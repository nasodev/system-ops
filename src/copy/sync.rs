// 복사본을 받아 오는 한 바퀴(`project sync`와, `agent wake`와 `check --unattended`의 맞추기)입니다. 지우는 판단(쓸기, git 오류 두 번, 등록을 고칠 때)이 여기 있습니다.
// 바깥의 PATH와 프록시 변수는 여기서 읽지 않고 값(Run.outer)으로 받습니다.
// 사용자가 돌리는 길(`human`)만 설정 파일, 데이터 폴더, 홈의 자리를 paths로 찾고, 그 함수들이 HOME, SYSTEM_OPS_CONFIG_DIR, SYSTEM_OPS_DATA_DIR을 읽습니다.
// 복사본, 지울 것을 옮겨 두는 폴더, 임시 HOME, 상태 파일을 고치는 일은 모두 점검 잠금을 쥔 `locked` 안에서 합니다.
// 등록을 고칠 때 지우는 `drop_copy`만 부르는 쪽이 쥔 점검 잠금 아래에서 돕니다.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use chrono::{DateTime, Utc};

use super::address::{self, Address};
use super::env::Outer;
use super::once::{self, Job, Outcome, Tools};
use super::place::{self, Removed, TempHome};
use super::reason::Reason;
use super::run::{self, Budget};
use super::status::{self, Line, Seen, Status};
use crate::check::{CheckError, with_check_lock};
use crate::config::{Config, Loaded};
use crate::paths;
use crate::update::line::shown_name;

// 사용자가 돌린 한 번 전체의 몫입니다(8.4).
pub const HUMAN_TOTAL: Duration = Duration::from_secs(900);
// 사람 없는 실행(agent wake, check --unattended) 안의 몫입니다(8.5). 프로젝트 하나의 명령을 모두 합친 것과, 한 바퀴 전체의 것입니다.
pub const WAKE_PROJECT: Duration = Duration::from_secs(60);
pub const WAKE_TOTAL: Duration = Duration::from_secs(120);
pub const FOREIGN_TEXT: &str = "이 데이터 폴더의 복사본은 다른 설정의 것입니다. 그 설정으로 돌리거나, 버리려면 copy-status.json 과 copies 폴더를 지웁니다";
pub const BROKEN_LINE: &str = "복사본의 상태 파일을 읽지 못해 새로 씁니다";

// 한 바퀴의 규칙입니다.
pub struct Rules {
    // 까닭 git이 두 번 이어지면 복사본을 지우고 새로 만듭니다.
    pub remake: bool,
    // copies-trash와 남은 임시 HOME을 시작할 때 치웁니다.
    pub tidy: bool,
    // 등록에서 빠진 복사본을 쓸어 냅니다.
    pub sweep: bool,
    // 프로젝트 하나의 몫입니다. 없으면 전체의 몫만 봅니다.
    pub per_project: Option<Duration>,
    pub total: Duration,
    // 한 번도 받아 온 적 없는 복사본도 받습니다. 거짓이면 받지 않고 first-sync를 적습니다.
    pub first_sync: bool,
    // 해 본 지 가장 오래된 프로젝트부터 합니다. 거짓이면 설정의 차례입니다.
    pub oldest_first: bool,
}

impl Rules {
    // 사용자가 돌린 `project sync`의 규칙입니다. 이름을 줬으면 쓸지 않습니다(결정 22).
    pub fn human(named: bool) -> Rules {
        Rules {
            remake: true,
            tidy: true,
            sweep: !named,
            per_project: None,
            total: HUMAN_TOTAL,
            first_sync: true,
            oldest_first: false,
        }
    }

    // agent wake와 check --unattended의 맞추기의 규칙입니다(8.5). 처음 받기, 새로 만들기, 남은 것 치우기는 하지 않습니다.
    pub fn wake() -> Rules {
        Rules {
            remake: false,
            tidy: false,
            sweep: true,
            per_project: Some(WAKE_PROJECT),
            total: WAKE_TOTAL,
            first_sync: false,
            oldest_first: true,
        }
    }
}

// 한 바퀴에 넘기는 부품입니다.
pub struct Run<'a> {
    pub data_dir: &'a Path,
    pub config_file: &'a Path,
    // 열쇠의 `~/`를 푸는 홈입니다. git 자식의 HOME은 따로 만드는 임시 폴더입니다.
    pub home: &'a Path,
    // 설정을 읽습니다. 부를 때마다 다시 읽고, 검사는 sync가 합니다.
    pub load: &'a dyn Fn() -> anyhow::Result<Loaded>,
    pub now: &'a dyn Fn() -> DateTime<Utc>,
    pub clock: &'a dyn Fn() -> Duration,
    pub grace: Duration,
    pub outer: &'a Outer,
    // 주소의 글을 주소로 바꿉니다. 제품은 address::parse입니다.
    pub resolve: &'a dyn Fn(&str) -> Option<Address>,
    // 줄 하나를 말합니다.
    pub say: &'a dyn Fn(&str),
}

// 한 바퀴를 끝까지 돌지 못하고 멈춘 까닭입니다. NotCopy는 복사본을 두는 프로젝트가 아닌 이름들입니다(준 차례).
#[derive(Debug)]
pub enum Stop {
    NotCopy(Vec<String>),
    Config(anyhow::Error),
    Busy,
    Foreign,
    Other(anyhow::Error),
}

// 끝까지 돈 한 바퀴입니다. failed는 받아 오지 못한 프로젝트의 수입니다.
#[derive(Debug)]
pub struct Done {
    pub failed: usize,
}

// 설정(검사) → 이름 → 점검 잠금 → 상태 파일 → 남은 것 치우기 → 프로젝트마다 → 쓸기의 차례입니다.
// names가 비었으면 복사본을 두는 프로젝트 모두입니다.
pub fn sync(run: &Run, names: &[String], rules: &Rules) -> Result<Done, Stop> {
    // 상대 경로의 데이터 폴더에서도 git 자식의 -C와 지금 폴더, 임시 HOME, 천장이 어긋나지 않게 합니다(결정 36).
    let data_dir = place::rooted(run.data_dir);
    let run = &Run {
        data_dir: &data_dir,
        ..*run
    };
    let loaded = load(run)?;
    let all: Vec<&str> = loaded
        .cfg
        .copy_projects()
        .iter()
        .map(|project| project.name.as_str())
        .collect();
    let odd: Vec<String> = names
        .iter()
        .filter(|name| !all.contains(&name.as_str()))
        .cloned()
        .collect();
    if !odd.is_empty() {
        return Err(Stop::NotCopy(odd));
    }
    let wanted: Vec<String> = all
        .into_iter()
        .filter(|name| names.is_empty() || names.iter().any(|given| given == name))
        .map(String::from)
        .collect();
    // 치울 것도(tidy) 받을 프로젝트도 상태 파일의 줄도 없으면 잠금을 쥐지 않습니다.
    // 다른 설정의 것이거나 깨진 상태 파일은 잠금 뒤의 길이 다룹니다.
    let idle = match status::read(run.data_dir, run.config_file) {
        Seen::Missing => true,
        Seen::Ours(found) => found.projects.is_empty(),
        Seen::Foreign | Seen::Broken => false,
    };
    if !rules.tidy && wanted.is_empty() && idle {
        return Ok(Done { failed: 0 });
    }
    match with_check_lock(run.data_dir, || Ok(locked(run, &wanted, rules))) {
        Ok(end) => end,
        Err(e) => match e.downcast_ref::<CheckError>() {
            Some(CheckError::Busy) => Err(Stop::Busy),
            _ => Err(Stop::Other(e)),
        },
    }
}

// 설정을 다시 읽어 검사합니다. 검사를 지난 설정으로만 받고 쓸기 때문입니다(다14).
fn load(run: &Run) -> Result<Loaded, Stop> {
    let loaded = (run.load)().map_err(Stop::Config)?;
    loaded.cfg.validate().map_err(|e| Stop::Config(e.into()))?;
    Ok(loaded)
}

fn write(run: &Run, status: &Status) -> Result<(), Stop> {
    status::write(run.data_dir, status).map_err(Stop::Other)
}

// 점검 잠금을 쥔 뒤의 일입니다.
fn locked(run: &Run, wanted: &[String], rules: &Rules) -> Result<Done, Stop> {
    let (mut status, ours) = match status::read(run.data_dir, run.config_file) {
        // 다른 설정의 것이면 아무것도 만지지 않습니다(다28).
        Seen::Foreign => return Err(Stop::Foreign),
        Seen::Ours(status) => (status, true),
        Seen::Missing => (Status::new(run.config_file), false),
        Seen::Broken => {
            (run.say)(BROKEN_LINE);
            let status = Status::new(run.config_file);
            write(run, &status)?;
            (status, false)
        }
    };
    let mut wanted = wanted.to_vec();
    if rules.oldest_first {
        // 줄이 없는 프로젝트가 먼저이고(None이 앞), 해 본 때가 같으면 이름의 차례입니다.
        wanted.sort_by_key(|name| (status.line(name).map(|line| line.tried_at), name.clone()));
    }
    // 임시 HOME을 만들기 전에 합니다. clear_stale_homes는 이번 실행의 것도 가리지 않고 지웁니다.
    if rules.tidy {
        place::empty_trash(run.data_dir).map_err(Stop::Other)?;
        place::clear_stale_homes(run.data_dir).map_err(Stop::Other)?;
    }
    let total_end = (run.clock)() + rules.total;
    let mut temp_home: Option<TempHome> = None;
    let mut failed = 0;
    for name in &wanted {
        // 손질 1번: 지금 설정에서 더는 복사본을 두는 프로젝트가 아니면 줄도 쓰지 않고 건너뜁니다.
        let loaded = load(run)?;
        let projects = loaded.cfg.copy_projects();
        let Some((project, url)) = projects
            .iter()
            .find(|project| project.name == *name)
            .and_then(|project| Some((project, project.remote.as_deref()?)))
        else {
            continue;
        };
        let now = (run.now)();
        // 사람 없는 실행에서 한 번도 받아 온 적 없는 프로젝트는 전체 몫과 상관없이 first-sync입니다.
        // 해 보지 않은 것을 시간 넘김으로 알리지 않습니다(8.5).
        let never = !rules.first_sync && status.line(name).is_none_or(|line| line.ok_at.is_none());
        let outcome = if !never && (run.clock)() >= total_end {
            out_of_time(&mut status, name, now)
        } else {
            let before = status.line(name).map_or(0, |line| line.git_failures);
            // 해 본 때만 적어 먼저 씁니다. 여기서 끊기면 이 줄이 남습니다(결정 18).
            status.start(name, now);
            write(run, &status)?;
            // 임시 HOME은 처음 쓸 때 한 번 만들고, 이 함수가 끝날 때(잠금을 쥔 채) 지웁니다.
            let home = match &temp_home {
                Some(home) => home,
                None => temp_home.insert(TempHome::create(run.data_dir).map_err(Stop::Other)?),
            };
            let budget = Budget {
                clock: run.clock,
                project_end: rules.per_project.map(|part| (run.clock)() + part),
                total_end,
            };
            let job = Job {
                data_dir: run.data_dir,
                home: run.home,
                name,
                url,
                key: project.key.as_deref(),
                base: project.base.as_deref(),
            };
            let attempt = |status: &mut Status| {
                fetch(run, status, &job, home, &budget, now, rules.first_sync)
            };
            // 새로 만드는 것은 한 실행에 프로젝트마다 한 번이고, 말하는 것은 새로 만든 뒤의 결과입니다(결정 21).
            if rules.remake && before >= 2 {
                make_anew(run, &mut status, name, url)?;
                attempt(&mut status)
            } else {
                let first = attempt(&mut status);
                let count = status.line(name).map_or(0, |line| line.git_failures);
                if rules.remake && first == Outcome::Failed(Reason::Git) && count >= 2 {
                    make_anew(run, &mut status, name, url)?;
                    attempt(&mut status)
                } else {
                    first
                }
            }
        };
        write(run, &status)?;
        (run.say)(&line_of(name, &outcome));
        if matches!(outcome, Outcome::Failed(_)) {
            failed += 1;
        }
    }
    // 처음 읽은 상태 파일이 우리 것이었을 때만 쓸어 냅니다. 깨졌던 실행의 쓸기는 아무것도 지우지 않습니다(다29).
    if rules.sweep && ours {
        sweep(run, &mut status)?;
    }
    Ok(Done { failed })
}

// 전체의 몫이 이미 다해 해 보지 못한 프로젝트입니다. 있던 줄의 해 본 때는 고치지 않습니다: 그래야 agent wake의
// 다음 실행이 이 프로젝트를 앞에 세웁니다(결정 18).
fn out_of_time(status: &mut Status, name: &str, now: DateTime<Utc>) -> Outcome {
    if status.line(name).is_none() {
        status.start(name, now);
    }
    if let Some(line) = status.line_mut(name) {
        line.reason = Some(Reason::Timeout);
        line.git_failures = 0;
    }
    Outcome::Failed(Reason::Timeout)
}

// 한 번 받아 오고 그 줄을 상태에 되돌려 놓습니다. 끝난 결과를 파일에 쓰는 것은 부르는 쪽입니다.
fn fetch(
    run: &Run,
    status: &mut Status,
    job: &Job,
    temp_home: &TempHome,
    budget: &Budget,
    now: DateTime<Utc>,
    first_sync: bool,
) -> Outcome {
    // 해 본 때는 부르는 쪽이 이미 같은 값으로 적었습니다.
    let mut line = status.start(job.name, now).clone();
    // 손질이 복사본을 지우기 앞에, 된 때를 비운 줄(주소도 비우되 설정의 주소와 다른 주소는 남긴 줄)을 끼운 상태가 파일에 먼저 쓰입니다(결정 35의 ③).
    let before = status.clone();
    let save = |line: &Line| {
        let mut all = before.clone();
        put(&mut all, line);
        status::write(run.data_dir, &all)
    };
    let outcome = once::sync_one(
        job,
        &mut line,
        &Tools {
            outer: run.outer,
            temp_home: temp_home.path(),
            budget,
            grace: run.grace,
            now,
            resolve: run.resolve,
            seen: &|_| (),
            save: &save,
            first_sync,
        },
    );
    put(status, &line);
    outcome
}

fn put(status: &mut Status, line: &Line) {
    if let Some(old) = status.line_mut(&line.name) {
        *old = line.clone();
    }
}

// 복사본을 지워 다음 받기가 새로 만들게 합니다. 된 때와 횟수를 비운 줄을 먼저 쓰는 것은, 지우는 사이에 끊기거나 지우기가 오류로
// 돌아와도 agent wake가 지운 복사본을 처음부터 받지 않게 하려는 것입니다(결정 21). 주소도 비우되, 설정의 주소와 다른 주소는
// 손질과 같이 복사본이 없어질 때까지 줄에 둡니다: 지우기가 떨어져 옛 복사본이 남아도 다음 맞추기가 새 주소를 그 복사본에 받지 않습니다.
fn make_anew(run: &Run, status: &mut Status, name: &str, url: &str) -> Result<(), Stop> {
    if let Some(line) = status.line_mut(name) {
        if line.url.as_deref().is_some_and(|old| old != url) {
            line.ok_at = None;
        } else {
            line.clear_fetch();
        }
        line.git_failures = 0;
    }
    write(run, status)?;
    let end = place::remove(run.data_dir, &place::folder_name(name)).map_err(Stop::Other)?;
    match end {
        Removed::Gone | Removed::Missing => {
            if let Some(line) = status.line_mut(name) {
                line.url = None;
            }
            (run.say)(&format!("{name}: 복사본을 새로 만듭니다"));
        }
        Removed::Odd => (run.say)(&odd_line(name)),
    }
    Ok(())
}

// 상태 파일의 줄 가운데 지금 복사본을 두는 프로젝트의 것이 아닌 것의 폴더와 줄을 지웁니다(다21).
// 상태 파일에 줄이 없는 폴더는 보지 않습니다. 설정 파일이 없으면 하지 않습니다(다14).
fn sweep(run: &Run, status: &mut Status) -> Result<(), Stop> {
    let loaded = load(run)?;
    if loaded.file_missing {
        return Ok(());
    }
    let kept = loaded.cfg.copy_projects();
    let gone: Vec<String> = status
        .projects
        .iter()
        .filter(|line| !kept.iter().any(|project| project.name == line.name))
        .map(|line| line.name.clone())
        .collect();
    for name in gone {
        // 폴더 이름은 줄의 글이 아니라 이름에서 다시 셈합니다. 이름도 상태 파일의 글이라 바꿔 적습니다.
        let end = place::remove(run.data_dir, &place::folder_name(&name)).map_err(Stop::Other)?;
        let shown = shown_name(&name);
        match end {
            Removed::Gone => (run.say)(&format!("{shown}: 복사본을 지웠습니다 (등록에 없음)")),
            Removed::Odd => (run.say)(&odd_line(&shown)),
            Removed::Missing => {}
        }
        status.drop_line(&name);
        write(run, status)?;
    }
    Ok(())
}

// 자리가 알 수 없는 꼴이라 지우지 않은 줄입니다(8.6). 등록을 고칠 때의 줄(manage::copy_line)도 이 글입니다.
pub fn odd_line(name: &str) -> String {
    format!("{name}: 복사본 폴더를 지우지 않았습니다 (알 수 없는 꼴)")
}

// 등록을 지우거나 고칠 때 그 복사본이 어떻게 됐는가입니다. Untouched는 지울 것이 없어 알릴 것도 없음, Removed는 지웠음,
// Odd는 자리가 알 수 없는 꼴이라 폴더는 두고 줄만 지웠음, Kept는 상태 파일이 다른 설정의 것이거나 깨져 아무것도 만지지 않았음입니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyEnd {
    Untouched,
    Removed,
    Odd,
    Kept,
}

// 등록을 지우거나 고칠 때 그 프로젝트의 복사본과 상태 파일의 줄을 지웁니다(다22). 부르는 쪽이 점검 잠금을 쥡니다.
// 지우는 것은 상태 파일에 그 프로젝트의 줄이 있을 때뿐입니다. 줄이 없으면 폴더가 있어도 둡니다.
// 상태 파일이 다른 설정의 것이거나 깨졌으면 아무것도 만지지 않습니다(다28, 다29). was_copy는 고치기 전에 복사본을 두는
// 프로젝트였는가입니다. 폴더를 지우다 오류가 나면 줄도 상태 파일도 그대로 두고 그 오류를 돌려줍니다(결정 15).
pub fn drop_copy(
    data_dir: &Path,
    config_file: &Path,
    name: &str,
    was_copy: bool,
) -> anyhow::Result<CopyEnd> {
    let mut status = match status::read(data_dir, config_file) {
        Seen::Ours(status) => status,
        Seen::Missing => return Ok(CopyEnd::Untouched),
        Seen::Foreign | Seen::Broken if was_copy => return Ok(CopyEnd::Kept),
        Seen::Foreign | Seen::Broken => return Ok(CopyEnd::Untouched),
    };
    if status.line(name).is_none() {
        return Ok(CopyEnd::Untouched);
    }
    let end = place::remove(data_dir, &place::folder_name(name))?;
    status.drop_line(name);
    status::write(data_dir, &status)?;
    Ok(match end {
        Removed::Gone => CopyEnd::Removed,
        Removed::Odd => CopyEnd::Odd,
        Removed::Missing => CopyEnd::Untouched,
    })
}

// 프로젝트의 결과 한 줄입니다(8.2). 가지는 원격이 고른 글일 수 있어 바꿔 적습니다.
fn line_of(name: &str, outcome: &Outcome) -> String {
    match outcome {
        Outcome::Fetched { branch, short } => {
            format!("{name}: 받아 옴 ({} {short})", shown_name(branch))
        }
        Outcome::Unchanged { branch, short } => {
            format!("{name}: 바뀐 것 없음 ({} {short})", shown_name(branch))
        }
        Outcome::Failed(reason) => format!("{name}: 받아 오지 못함 ({})", reason.text()),
    }
}

// 모두 됐으면 0, 하나라도 받아 오지 못했으면 3, 멈췄으면 1입니다(결정 23).
pub fn exit_code(end: &Result<Done, Stop>) -> i32 {
    match end {
        Ok(Done { failed: 0 }) => 0,
        Ok(_) => 3,
        Err(_) => 1,
    }
}

// 사람 없는 실행이 자기 기록(agent-wake.log, unattended.log)에 적을, 맞추지 않은 까닭의 한 줄입니다(결정 30).
// 설정의 오류 글은 싣지 않고, 다른 설정의 것이면 사람에게 하는 안내를 뺀 첫 문장만 싣습니다.
pub fn wake_stop_line(stop: &Stop) -> String {
    let why = match stop {
        Stop::Busy => CheckError::Busy.to_string(),
        Stop::Foreign => FOREIGN_TEXT
            .split(". ")
            .next()
            .unwrap_or(FOREIGN_TEXT)
            .to_string(),
        Stop::Config(_) => "설정을 읽지 못함".to_string(),
        // 이름을 주지 않는 사람 없는 실행에서는 나오지 않습니다.
        Stop::NotCopy(names) => {
            format!("{}: 복사본을 두는 프로젝트가 아닙니다", names.join(", "))
        }
        Stop::Other(e) => format!("{e:#}"),
    };
    format!("복사본을 맞추지 않음: {why}")
}

// `system-ops project sync [<이름>…]`입니다. 프로젝트의 줄은 say로, 복사본을 두는 프로젝트가 아닌 이름의 줄은 complain으로 내보냅니다.
// 두 부품은 main이 줍니다(표준 출력과 표준 오류). 이 폴더의 제품 코드는 터미널에 직접 쓰지 않습니다.
// 설정·잠금·다른 설정의 것은 오류로 돌려, main이 `오류: …` 줄과 종료 코드 1로 끝냅니다.
pub fn human(
    names: Vec<String>,
    outer: &Outer,
    say: &dyn Fn(&str),
    complain: &dyn Fn(&str),
) -> anyhow::Result<i32> {
    let (config_file, data_dir, home) =
        (paths::config_file(), paths::data_dir(), paths::home_dir());
    let origin = Instant::now();
    let run = Run {
        data_dir: &data_dir,
        config_file: &config_file,
        home: &home,
        load: &|| Config::load_telling(&config_file),
        now: &Utc::now,
        clock: &|| origin.elapsed(),
        grace: run::GRACE,
        outer,
        resolve: &address::parse,
        say,
    };
    let end = sync(&run, &names, &Rules::human(!names.is_empty()));
    let code = exit_code(&end);
    match end {
        Ok(_) => Ok(code),
        Err(Stop::NotCopy(names)) => {
            for name in names {
                complain(&format!("{name}: 복사본을 두는 프로젝트가 아닙니다"));
            }
            Ok(code)
        }
        Err(Stop::Config(e) | Stop::Other(e)) => Err(e),
        Err(Stop::Busy) => Err(CheckError::Busy.into()),
        Err(Stop::Foreign) => Err(anyhow!(FOREIGN_TEXT)),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::copy::once::tests::{BLOG, NOW, Rig, at, fresh, names, rig};
    use crate::testutil::{lock_soon, snapshot};
    use std::{
        cell::{Cell, RefCell},
        path::PathBuf,
    };
    const SITE: &str = "https://example.com/demo/demo-site.git";
    // 그 이름의 복사본 폴더(파일 marker 하나)와 상태 파일의 줄을 손으로 두고 폴더를 줍니다.
    pub(crate) fn put_copy(data_dir: &Path, config_file: &Path, name: &str) -> PathBuf {
        let folder = place::folder_name(name);
        assert_eq!(place::make(data_dir, &folder).unwrap(), place::Place::Dir);
        std::fs::write(place::copy_dir(data_dir, &folder).join("marker"), "old").unwrap();
        let mut s = match status::read(data_dir, config_file) {
            status::Seen::Ours(s) => s,
            _ => Status::new(config_file),
        };
        s.start(name, at(NOW));
        status::write(data_dir, &s).unwrap();
        place::copy_dir(data_dir, &folder)
    }
    // 상태 파일의 줄의 이름들입니다(우리 것이 아니면 panic).
    pub(crate) fn copy_names(data_dir: &Path, config_file: &Path) -> Vec<String> {
        match status::read(data_dir, config_file) {
            status::Seen::Ours(s) => s.projects.into_iter().map(|line| line.name).collect(),
            other => panic!("{other:?}"),
        }
    }
    struct Bench {
        r: Rig,
        cfg: PathBuf,
        said: RefCell<Vec<String>>,
        tick: Cell<Duration>,
        jump: Cell<Duration>,
        loads: Cell<u32>,
        later: RefCell<Option<String>>,
        peeked: RefCell<Vec<String>>,
        ticked: RefCell<Vec<String>>,
        slow: Cell<Duration>,
    }
    // [[projects]] 한 덩이입니다(extra는 remote, path, base의 줄들).
    fn proj(name: &str, scope: &str, extra: &str) -> String {
        format!("[[projects]]\nname = \"{name}\"\nscope = \"{scope}\"\n{extra}\n\n")
    }
    fn blog() -> String {
        proj("demo-blog", "personal", &format!("remote = \"{BLOG}\""))
    }
    fn site() -> String {
        proj("demo-site", "personal", &format!("remote = \"{SITE}\""))
    }
    fn bench(projects: &str) -> Bench {
        let r = rig();
        let cfg = r.root.join("config/config.toml");
        std::fs::create_dir(r.root.join("config")).unwrap();
        let b = Bench {
            r,
            cfg,
            said: RefCell::default(),
            tick: Cell::default(),
            jump: Cell::default(),
            loads: Cell::default(),
            later: RefCell::default(),
            peeked: RefCell::default(),
            ticked: RefCell::default(),
            slow: Cell::default(),
        };
        b.set(projects);
        b
    }
    impl Bench {
        fn set(&self, projects: &str) {
            std::fs::write(
                &self.cfg,
                format!("[identity]\npersonal_github_logins = [\"demo\"]\n\n{projects}"),
            )
            .unwrap();
        }
        fn human(&self) -> (Result<Done, Stop>, Vec<String>) {
            self.go(&[], &Rules::human(false))
        }
        fn ok(&self) {
            assert_eq!(self.human().0.unwrap().failed, 0);
        } // 준비에 쓴다: 이름 없이 한 번 돌려 모두 받았음을 본다
        // sync를 한 번 돌리고 그동안 말한 줄을 줍니다. 둘째 읽기에서 later의 설정으로 바꾸고, 줄을 말할 때마다 시계가 jump만큼 갑니다.
        // sync는 Tools.seen을 내주지 않아 r.seen은 늘 비어 있습니다. git을 띄웠는지는 peeked(주소 풀이는 git보다 앞)와 복사본 폴더로 봅니다.
        fn go(&self, names: &[&str], rules: &Rules) -> (Result<Done, Stop>, Vec<String>) {
            let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
            self.loads.set(0);
            let load = || {
                self.loads.set(self.loads.get() + 1);
                if self.loads.get() == 2
                    && let Some(text) = self.later.borrow().as_deref()
                {
                    self.set(text);
                }
                Config::load_telling(&self.cfg)
            };
            let origin = std::time::Instant::now();
            // 시계를 읽을 때(git을 띄우기 직전마다)의 상태 파일을 ticked에 적어 둔다. 바로 앞의 것과 같으면 적지 않는다.
            let clock = || {
                let text =
                    std::fs::read_to_string(self.r.data.join(status::FILE)).unwrap_or_default();
                if self.ticked.borrow().last() != Some(&text) {
                    self.ticked.borrow_mut().push(text);
                }
                origin.elapsed() + self.tick.get()
            };
            // 주소를 풀 때(받기 직전)의 상태 파일을 적어 둔다. demo-bad가 든 주소는 받지 않는 꼴로 친다.
            // demo-slow가 든 주소는 푸는 데 시계가 slow만큼 간다.
            let resolve = |text: &str| {
                if text.contains("demo-slow") {
                    self.tick.set(self.tick.get() + self.slow.get());
                }
                self.peeked.borrow_mut().push(
                    std::fs::read_to_string(self.r.data.join(status::FILE)).unwrap_or_default(),
                );
                (!text.contains("demo-bad")).then(|| Address::local(&self.r.remote))
            };
            let say = |line: &str| {
                self.said.borrow_mut().push(line.to_string());
                self.tick.set(self.tick.get() + self.jump.get());
            };
            let end = sync(
                &Run {
                    data_dir: &self.r.data,
                    config_file: &self.cfg,
                    home: &self.r.home,
                    load: &load,
                    now: &|| at(NOW),
                    clock: &clock,
                    grace: Duration::from_secs(1),
                    outer: &self.r.outer,
                    resolve: &resolve,
                    say: &say,
                },
                &names,
                rules,
            );
            (end, self.said.take())
        }
        fn line(&self, name: &str) -> Option<Line> {
            match status::read(&self.r.data, &self.cfg) {
                status::Seen::Ours(s) => s.line(name).cloned(),
                other => panic!("{other:?}"),
            }
        }
        fn file(&self) -> String {
            std::fs::read_to_string(self.r.data.join(status::FILE)).unwrap()
        }
        fn short(&self) -> String {
            self.r.remote_short("main")
        }
    }

    #[test]
    fn all_copy_projects_are_synced_and_each_prints_its_line() {
        let b = bench(&(blog() + &site()));
        let short = b.short();
        let (end, said) = b.human();
        assert_eq!(
            said,
            [
                format!("demo-blog: 받아 옴 (main {short})"),
                format!("demo-site: 받아 옴 (main {short})")
            ]
        );
        assert_eq!(end.unwrap().failed, 0);
        let (end, said) = b.human();
        assert_eq!(
            said,
            [
                format!("demo-blog: 바뀐 것 없음 (main {short})"),
                format!("demo-site: 바뀐 것 없음 (main {short})")
            ]
        );
        assert_eq!(end.unwrap().failed, 0);
        assert_eq!(
            b.line("demo-site"),
            Some(Line {
                url: Some(SITE.into()),
                ok_at: Some(at(NOW)),
                ..fresh("demo-site")
            })
        );
    }

    #[test]
    fn a_failure_prints_the_text_and_stores_the_word() {
        let b = bench(&proj(
            "demo-bad",
            "personal",
            "remote = \"git@example.com:demo/demo-bad.git\"",
        ));
        let (end, said) = b.human();
        assert_eq!(said, ["demo-bad: 받아 오지 못함 (받지 않는 주소 꼴)"]);
        assert_eq!(end.unwrap().failed, 1);
        assert!(b.file().contains("\"reason\":\"address\""), "{}", b.file());
        assert_eq!(
            b.line("demo-bad"),
            Some(Line {
                reason: Some(Reason::Address),
                ..fresh("demo-bad")
            })
        );
    }

    #[test]
    fn company_and_folder_projects_are_not_synced() {
        // 회사의 것, 복사본을 두는 것(demo-blog), 폴더가 있는 것, 주인이 개인 계정이 아니라 막힌 것
        let b = bench(
            &(proj("demo-work", "company", &format!("remote = \"{SITE}\""))
                + &blog()
                + &proj(
                    "demo-app",
                    "personal",
                    &format!("remote = \"{BLOG}\"\npath = \"~/code/demo-app\""),
                )
                + &proj(
                    "demo-wiki",
                    "personal",
                    "remote = \"git@example.com:demo-other/demo-wiki.git\"",
                )),
        );
        let (end, said) = b.human();
        assert_eq!(said, [format!("demo-blog: 받아 옴 (main {})", b.short())]);
        assert_eq!(end.unwrap().failed, 0);
        // 폴더도, 상태 파일의 줄도, 주소를 푼 횟수도 demo-blog의 하나뿐이다
        assert_eq!(
            (
                names(&place::copies_dir(&b.r.data)),
                copy_names(&b.r.data, &b.cfg),
                b.peeked.borrow().len()
            ),
            (
                vec![place::folder_name("demo-blog")],
                vec!["demo-blog".to_string()],
                1
            )
        );
    }

    #[test]
    fn a_name_that_is_not_a_copy_project_ends_with_1_and_syncs_nothing() {
        let b = bench(&(blog() + &proj("demo-work", "company", &format!("remote = \"{SITE}\""))));
        let (end, said) = b.go(
            &["demo-none", "demo-blog", "demo-work"],
            &Rules::human(true),
        ); // 모르는 이름, 되는 이름, 회사의 것
        assert!(
            matches!(&end, Err(Stop::NotCopy(names)) if *names == ["demo-none", "demo-work"]),
            "{end:?}"
        );
        assert_eq!((exit_code(&end), said.len()), (1, 0));
        assert!(
            !b.r.data.join("check.lock").exists()
                && !place::copies_dir(&b.r.data).exists()
                && !b.r.data.join(status::FILE).exists()
        );
    } // 잠금도 잡지 않았다

    #[test]
    fn a_project_that_stopped_being_a_copy_project_mid_run_is_skipped() {
        let b = bench(&(blog() + &site()));
        *b.later.borrow_mut() =
            Some(blog() + &proj("demo-site", "company", &format!("remote = \"{SITE}\""))); // 둘째 읽기부터 demo-site는 회사의 것이다
        let (end, said) = b.human();
        assert_eq!(said, [format!("demo-blog: 받아 옴 (main {})", b.short())]);
        assert_eq!(end.unwrap().failed, 0);
        assert!(
            !b.r.copy("demo-site").exists() && b.line("demo-site").is_none() && b.loads.get() >= 3
        );
    } // 프로젝트마다 다시 읽었다

    #[test]
    fn the_sweep_removes_folders_of_unregistered_lines_only() {
        let b = bench(&(blog() + &site()));
        b.ok();
        let stray = b.r.copy("demo-stray");
        std::fs::create_dir(&stray).unwrap(); // 상태 파일에 줄이 없는 폴더
        b.set(&blog()); // demo-site가 등록에서 빠졌다
        let (end, said) = b.human();
        assert_eq!(
            said,
            [
                format!("demo-blog: 바뀐 것 없음 (main {})", b.short()),
                "demo-site: 복사본을 지웠습니다 (등록에 없음)".to_string()
            ]
        );
        assert_eq!(end.unwrap().failed, 0);
        assert!(
            !b.r.copy("demo-site").exists()
                && b.line("demo-site").is_none()
                && b.r.copy("demo-blog").exists()
                && stray.exists()
        );
    }

    #[test]
    fn a_named_sync_does_not_sweep() {
        let b = bench(&(blog() + &site()));
        b.ok();
        // 둘 다 등록돼 있어도 준 이름 하나만 맞춘다
        let asked = b.peeked.borrow().len();
        let (end, said) = b.go(&["demo-blog"], &Rules::human(true));
        assert_eq!(
            said,
            [format!("demo-blog: 바뀐 것 없음 (main {})", b.short())]
        );
        assert_eq!(
            (end.unwrap().failed, b.peeked.borrow().len()),
            (0, asked + 1)
        );
        b.set(&blog());
        let (end, said) = b.go(&["demo-blog"], &Rules::human(true));
        assert_eq!((said.len(), end.unwrap().failed), (1, 0), "{said:?}");
        assert!(b.r.copy("demo-site").exists() && b.line("demo-site").is_some());
        assert_eq!(
            (Rules::human(true).sweep, Rules::human(false).sweep),
            (false, true)
        );
    }

    // 가지는 원격이 고른 글이고 쓸리는 이름은 상태 파일의 글입니다. 보이지 않는 글자(U+202E)는 여덟 글자로 바꿔 적습니다.
    #[test]
    fn a_branch_and_a_swept_name_are_shown_with_odd_characters_written_out() {
        let (branch, short) = ("ma\u{202e}in".to_string(), "0123abc".to_string());
        assert_eq!(
            line_of(
                "demo-blog",
                &Outcome::Fetched {
                    branch: branch.clone(),
                    short: short.clone()
                }
            ),
            r"demo-blog: 받아 옴 (ma\u{202e}in 0123abc)"
        );
        assert_eq!(
            line_of("demo-blog", &Outcome::Unchanged { branch, short }),
            r"demo-blog: 바뀐 것 없음 (ma\u{202e}in 0123abc)"
        );
        let b = bench("");
        let name = "demo-\u{202e}old";
        b.edit(name, NOW, |_| ());
        std::fs::create_dir_all(b.r.copy(name)).unwrap();
        let (end, said) = b.human();
        assert_eq!(
            said,
            [r"demo-\u{202e}old: 복사본을 지웠습니다 (등록에 없음)"]
        );
        assert_eq!(end.unwrap().failed, 0);
        assert!(!b.r.copy(name).exists() && b.line(name).is_none());
    }

    #[test]
    fn no_config_file_means_no_sweep() {
        let b = bench(&(blog() + &site()));
        b.ok();
        std::fs::remove_file(&b.cfg).unwrap();
        let before = snapshot(&b.r.data);
        let (end, said) = b.human();
        assert_eq!((exit_code(&end), said.len()), (0, 0));
        assert_eq!(snapshot(&b.r.data), before);
    } // 줄도 폴더도 그대로다

    #[test]
    fn a_foreign_status_stops_everything_with_the_text() {
        let b = bench(&blog());
        b.ok();
        let (ours, cfg) = (b.file(), b.cfg.to_str().unwrap().to_string());
        for text in [
            ours.replace(&cfg, "/opt/demo-home/other/config.toml"),
            ours.replace(&format!("\"config\":\"{cfg}\","), ""),
        ] {
            // 다른 경로의 것, 경로가 없는 것
            assert_ne!(text, ours);
            std::fs::write(b.r.data.join(status::FILE), &text).unwrap();
            b.r.push_to("main", "b.txt", &text); // 받았다면 복사본이 바뀐다
            let before = snapshot(&b.r.data);
            let (end, said) = b.human();
            assert!(
                matches!(end, Err(Stop::Foreign)) && said.is_empty(),
                "{said:?}"
            );
            assert_eq!(snapshot(&b.r.data), before);
        } // copies/도 상태 파일도 한 바이트도 바뀌지 않았다
        assert_eq!(
            FOREIGN_TEXT,
            "이 데이터 폴더의 복사본은 다른 설정의 것입니다. 그 설정으로 돌리거나, 버리려면 copy-status.json 과 copies 폴더를 지웁니다"
        );
    }

    #[test]
    fn a_broken_status_starts_empty_and_removes_nothing() {
        let b = bench(&(blog() + &site()));
        b.ok();
        let marker = b.r.copy("demo-blog").join(".git/marker");
        std::fs::write(&marker, "old").unwrap();
        b.set(&blog());
        std::fs::write(b.r.data.join(status::FILE), "not json").unwrap(); // demo-site는 등록에서 빠졌고 상태 파일은 깨졌다
        let (end, said) = b.human();
        assert_eq!(
            said,
            [
                BROKEN_LINE.to_string(),
                format!("demo-blog: 바뀐 것 없음 (main {})", b.short())
            ]
        );
        assert_eq!(end.unwrap().failed, 0);
        assert!(marker.exists() && b.r.copy("demo-site").exists()); // 있던 폴더를 손질해 그대로 쓰고, 줄을 잃은 폴더도 지우지 않는다
        assert!(b.line("demo-blog").is_some() && b.line("demo-site").is_none());
        assert_eq!(BROKEN_LINE, "복사본의 상태 파일을 읽지 못해 새로 씁니다");
    }

    #[test]
    fn two_git_failures_in_a_row_make_the_copy_anew() {
        let b = bench(&proj(
            "demo-blog",
            "personal",
            &format!("remote = \"{BLOG}\"\nbase = \"main\""),
        ));
        b.ok();
        let head = b.r.copy("demo-blog").join(".git/HEAD");
        std::fs::write(&head, "broken\n").unwrap(); // 저장소가 아니게 깨뜨린다
        let (end, said) = b.human();
        assert_eq!(said, ["demo-blog: 받아 오지 못함 (git 오류)"]);
        assert_eq!(
            (
                end.unwrap().failed,
                b.line("demo-blog").unwrap().git_failures
            ),
            (1, 1)
        );
        let (end, said) = b.human(); // 두 번째 git: 새로 만들고 한 번 더 받는다. 프로젝트의 줄은 둘째 결과다
        assert_eq!(
            said,
            [
                "demo-blog: 복사본을 새로 만듭니다".to_string(),
                format!("demo-blog: 받아 옴 (main {})", b.short())
            ]
        );
        assert_eq!(
            (
                end.unwrap().failed,
                b.line("demo-blog").unwrap().git_failures
            ),
            (0, 0)
        );
        std::fs::write(&head, "broken\n").unwrap(); // 시작할 때 이미 2인 줄(사람 없는 실행이 두 번 떨어진 꼴): 받기 전에 새로 만든다
        let mut s = Status::new(&b.cfg);
        s.start("demo-blog", at(NOW)).git_failures = 2;
        status::write(&b.r.data, &s).unwrap();
        let (end, said) = b.human();
        assert_eq!(
            (said.len(), said[0].as_str(), end.unwrap().failed),
            (2, "demo-blog: 복사본을 새로 만듭니다", 0),
            "{said:?}"
        );
        // 비운 줄을 먼저 쓰고 그다음에 지운다: 지우기가 오류로 끝나도 상태 파일의 줄은 이미 비어 있다(agent wake가 처음부터 받지 않는다)
        let mut s = match status::read(&b.r.data, &b.cfg) {
            status::Seen::Ours(s) => s,
            other => panic!("{other:?}"),
        };
        s.line_mut("demo-blog").unwrap().git_failures = 2;
        status::write(&b.r.data, &s).unwrap();
        let trash = b.r.data.join(place::TRASH);
        let _ = std::fs::remove_dir_all(&trash);
        std::fs::write(&trash, "x").unwrap(); // 옮겨 둘 자리가 폴더가 아니다: 지우기가 오류로 돌아온다
        let (end, said) = b.go(
            &[],
            &Rules {
                tidy: false,
                ..Rules::human(false)
            },
        );
        assert!(
            matches!(end, Err(Stop::Other(_))) && said.is_empty(),
            "{said:?}"
        );
        assert_eq!(b.line("demo-blog"), Some(fresh("demo-blog")));
        assert!(b.r.copy("demo-blog").join(".git/HEAD").exists());
    } // 주소와 된 때, 횟수가 비었고 복사본은 그대로다

    #[test]
    fn a_changed_address_is_not_fetched_into_a_copy_that_could_not_be_removed() {
        const MOVED: &str = "https://example.com/demo/demo-moved.git";
        let blog_at = |url: &str| {
            proj(
                "demo-blog",
                "personal",
                &format!("remote = \"{url}\"\nbase = \"main\""),
            )
        };
        let b = bench(&blog_at(BLOG));
        b.ok();
        let marker = b.r.copy("demo-blog").join(".git/marker");
        std::fs::write(&marker, "old").unwrap();
        b.set(&blog_at(MOVED)); // 설정의 주소가 바뀌었다
        let trash = b.r.data.join(place::TRASH);
        let _ = std::fs::remove_dir_all(&trash);
        std::fs::write(&trash, "x").unwrap(); // 옮겨 둘 자리가 폴더가 아니다: 지우기가 오류로 돌아온다
        // tidy가 켜져 있으면 실행이 시작에서 멈춘다
        let run = || {
            b.go(
                &[],
                &Rules {
                    tidy: false,
                    ..Rules::human(false)
                },
            )
        };
        // 옛 주소는 그대로이고 된 때는 없는 줄
        let kept = |git_failures: u32| {
            Some(Line {
                url: Some(BLOG.into()),
                reason: Some(Reason::Git),
                git_failures,
                ..fresh("demo-blog")
            })
        };
        let (end, said) = run(); // 첫 번째 git: 손질이 옛 복사본을 지우지 못했다
        assert_eq!(said, ["demo-blog: 받아 오지 못함 (git 오류)"]);
        assert_eq!(
            (end.unwrap().failed, b.line("demo-blog")),
            (1, kept(1)),
            "첫 번째"
        );
        let (end, said) = run(); // 두 번째 git: 새로 만들려다 그 지우기도 떨어진다
        assert!(
            matches!(end, Err(Stop::Other(_))) && said.is_empty(),
            "{said:?}"
        );
        assert_eq!(b.line("demo-blog"), kept(0), "두 번째");
        assert!(marker.exists());
        let (end, said) = run(); // 주소가 바뀐 것을 다시 알아본다: 새 주소를 옛 복사본에 받지 않는다
        assert_eq!(said, ["demo-blog: 받아 오지 못함 (git 오류)"]);
        assert_eq!(
            (end.unwrap().failed, b.line("demo-blog")),
            (1, kept(1)),
            "세 번째"
        );
        assert!(marker.exists());
        std::fs::remove_file(&trash).unwrap();
        std::fs::create_dir(&trash).unwrap(); // 옮겨 둘 자리가 다시 폴더가 됐다
        let (end, said) = b.human();
        assert_eq!(said, [format!("demo-blog: 받아 옴 (main {})", b.short())]);
        assert_eq!(
            (end.unwrap().failed, b.line("demo-blog")),
            (
                0,
                Some(Line {
                    url: Some(MOVED.into()),
                    ok_at: Some(at(NOW)),
                    ..fresh("demo-blog")
                })
            )
        );
        assert!(!marker.exists());
    } // 옛 복사본은 지워졌고 새 주소를 처음부터 받았다

    #[test]
    fn a_copy_made_anew_loses_a_changed_address_even_when_the_fetch_stops_early() {
        let b = bench(&proj(
            "demo-blog",
            "personal",
            &format!("remote = \"{BLOG}\"\nbase = \"main\""),
        ));
        b.ok();
        b.set(&proj(
            "demo-blog",
            "personal",
            "remote = \"https://example.com/demo/demo-bad.git\"\nbase = \"main\"",
        )); // 받지 않는 꼴의 주소로 바뀌었다: 이어진 받기는 손질에 닿지 않는다
        b.edit("demo-blog", NOW, |line| line.git_failures = 2);
        let (end, said) = b.human();
        assert_eq!(
            said,
            [
                "demo-blog: 복사본을 새로 만듭니다",
                "demo-blog: 받아 오지 못함 (받지 않는 주소 꼴)"
            ]
        );
        assert_eq!(end.unwrap().failed, 1);
        assert!(!b.r.copy("demo-blog").exists());
        // 주소를 풀 때(지운 뒤, 다음 쓰기 앞)의 상태 파일은 지우기 앞에 쓴 것이다: 옛 주소는 있고 된 때는 없다
        let peeked = b.peeked.borrow();
        let before = peeked.last().unwrap();
        assert!(
            before.contains(&format!("\"url\":\"{BLOG}\"")) && !before.contains("\"okAt\""),
            "{before}"
        );
        assert_eq!(
            b.line("demo-blog"),
            Some(Line {
                reason: Some(Reason::Address),
                ..fresh("demo-blog")
            })
        );
    } // 복사본이 없어졌으니 옛 주소도 남지 않는다

    #[test]
    fn the_whole_budget_turns_the_rest_into_timeout() {
        let b = bench(&(blog() + &site()));
        b.jump.set(HUMAN_TOTAL + Duration::from_secs(1)); // 첫 줄을 말하면 시계가 901초 간다
        let (end, said) = b.human();
        assert_eq!(
            said,
            [
                format!("demo-blog: 받아 옴 (main {})", b.short()),
                "demo-site: 받아 오지 못함 (시간 넘김)".to_string()
            ]
        );
        assert_eq!(end.unwrap().failed, 1);
        assert!(!b.r.copy("demo-site").exists() && b.peeked.borrow().len() == 1); // 둘째는 git도 주소 풀이도 없이 적혔다
        assert_eq!(
            b.line("demo-site"),
            Some(Line {
                reason: Some(Reason::Timeout),
                ..fresh("demo-site")
            })
        );
        assert_eq!(
            (
                HUMAN_TOTAL,
                crate::copy::once::LS_REMOTE,
                crate::copy::once::FETCH,
                crate::copy::once::LOCAL
            ),
            (
                Duration::from_secs(900),
                Duration::from_secs(30),
                Duration::from_secs(300),
                Duration::from_secs(30)
            )
        );
    }

    #[test]
    fn a_cut_run_leaves_only_the_tried_time() {
        let b = bench(&blog());
        b.ok();
        // 받기 직전(주소를 풀 때)의 상태 파일: 여기서 끊기면 이것이 남는다. reason도 url도 없다
        assert_eq!(
            b.peeked.borrow()[0],
            format!(
                "{{\"schema\":1,\"config\":\"{}\",\"projects\":[{{\"name\":\"demo-blog\",\"folder\":\"{}\",\"triedAt\":\"{NOW}\",\"gitFailures\":0}}]}}",
                b.cfg.display(),
                place::folder_name("demo-blog")
            )
        );
        let done = b.file();
        b.ok();
        assert_eq!(b.peeked.borrow()[1], done); // 앞의 결과(url, okAt)가 있는 줄은 시작에서 지워지지 않는다
        // 손질이 복사본을 지우는 때(여기서는 alternates)에는 주소와 된 때를 비운 줄을 지우기 전에 쓴다: 다시 받는 사이(시계를 읽을 때마다 본 상태 파일)에 끊겨도 agent wake가 처음부터 받지 않는다
        let info = b.r.copy("demo-blog").join(".git/objects/info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(
            info.join("alternates"),
            format!("{}\n", b.r.root.join("none").display()),
        )
        .unwrap();
        b.ticked.take();
        b.ok();
        assert!(
            b.ticked
                .borrow()
                .iter()
                .any(|text| text.contains("\"triedAt\"") && !text.contains("\"url\"")),
            "{:?}",
            b.ticked.borrow()
        );
        assert_eq!(b.file(), done);
    } // 다시 받은 뒤의 줄은 앞의 것과 같다

    #[test]
    fn the_trash_and_left_temp_homes_are_cleared_at_the_start() {
        let b = bench(&blog());
        let (hex, trash, homes) = (
            place::folder_name("demo-left"),
            b.r.data.join(place::TRASH),
            b.r.data.join(place::HOMES),
        );
        for dir in [&trash, &homes] {
            std::fs::create_dir_all(dir.join(&hex).join("sub")).unwrap();
        }
        let (end, _) = b.human();
        assert_eq!(end.unwrap().failed, 0);
        assert!(names(&trash).is_empty() && names(&homes).is_empty()); // 남은 것도, 이번에 쓴 임시 HOME도 없다
        std::fs::create_dir(trash.join(&hex)).unwrap();
        assert_eq!(
            b.go(
                &[],
                &Rules {
                    tidy: false,
                    ..Rules::human(false)
                }
            )
            .0
            .unwrap()
            .failed,
            0
        );
        assert_eq!(names(&trash), [hex]);
    } // tidy가 꺼진 규칙은 치우지 않는다

    #[test]
    fn a_held_check_lock_ends_with_the_busy_text() {
        let b = bench(&blog());
        let held = std::fs::File::create(b.r.data.join("check.lock")).unwrap();
        lock_soon(&held);
        let before = snapshot(&b.r.data);
        let (end, said) = b.human();
        assert!(
            matches!(end, Err(Stop::Busy)) && said.is_empty(),
            "{said:?}"
        );
        assert_eq!(snapshot(&b.r.data), before);
        assert_eq!(
            crate::check::CheckError::Busy.to_string(),
            "다른 점검이 이미 돌고 있습니다"
        );
    }

    #[test]
    fn an_unknown_shape_folder_is_reported_and_left() {
        let b = bench(&(blog() + &site()));
        b.ok();
        let (copy, outside) = (b.r.copy("demo-site"), b.r.root.join("outside"));
        std::fs::rename(&copy, &outside).unwrap();
        std::os::unix::fs::symlink(&outside, &copy).unwrap(); // 폴더 자리에 바깥을 가리키는 링크
        let before = snapshot(&outside);
        b.set(&blog());
        let (end, said) = b.human();
        assert_eq!(
            said[1..],
            ["demo-site: 복사본 폴더를 지우지 않았습니다 (알 수 없는 꼴)"]
        );
        assert_eq!(end.unwrap().failed, 0);
        assert!(copy.is_symlink() && b.line("demo-site").is_none());
        assert_eq!(snapshot(&outside), before); // 링크도 링크 너머도 그대로이고 줄만 지워졌다
        // git 두 번의 "새로"도 같다(결정 21): 자리가 링크이면 지우지 않고 8.6의 줄을 말하고, 이어진 받기는 odd-copy다
        b.set(&(blog() + &site()));
        let mut s = match status::read(&b.r.data, &b.cfg) {
            status::Seen::Ours(s) => s,
            other => panic!("{other:?}"),
        };
        s.start("demo-site", at(NOW)).git_failures = 2;
        status::write(&b.r.data, &s).unwrap();
        let (end, said) = b.human();
        assert_eq!(
            said[1..],
            [
                "demo-site: 복사본 폴더를 지우지 않았습니다 (알 수 없는 꼴)",
                "demo-site: 받아 오지 못함 (복사본의 자리가 폴더가 아님)"
            ]
        );
        assert_eq!(end.unwrap().failed, 1);
        assert_eq!(
            b.line("demo-site"),
            Some(Line {
                reason: Some(Reason::OddCopy),
                ..fresh("demo-site")
            })
        );
        assert!(copy.is_symlink());
        assert_eq!(snapshot(&outside), before);
    } // 지우지 않았고 링크 너머도 그대로다

    #[test]
    fn exit_codes_follow_the_table() {
        assert_eq!(exit_code(&Ok(Done { failed: 0 })), 0);
        for failed in [1, 7] {
            assert_eq!(exit_code(&Ok(Done { failed })), 3);
        }
        for stop in [
            Stop::NotCopy(vec!["demo-none".into()]),
            Stop::Config(anyhow::anyhow!("demo")),
            Stop::Busy,
            Stop::Foreign,
            Stop::Other(anyhow::anyhow!("demo")),
        ] {
            assert_eq!(exit_code(&Err(stop)), 1);
        }
    }

    impl Bench {
        fn wake(&self) -> (Result<Done, Stop>, Vec<String>) {
            self.go(&[], &Rules::wake())
        }
        // edit: 상태 파일의 그 줄을 고쳐 씁니다(없으면 만듭니다). tried는 해 본 때입니다.
        fn edit(&self, name: &str, tried: &str, change: impl FnOnce(&mut Line)) {
            let mut s = match status::read(&self.r.data, &self.cfg) {
                status::Seen::Ours(s) => s,
                _ => Status::new(&self.cfg),
            };
            change(s.start(name, at(tried)));
            status::write(&self.r.data, &s).unwrap();
        }
    }

    const FIRST: &str = "받아 오지 못함 (처음 받기는 사람이 합니다)";

    fn one(name: &str) -> String {
        proj(
            name,
            "personal",
            &format!("remote = \"git@example.com:demo/{name}.git\""),
        )
    } // 복사본을 두는 프로젝트 하나

    fn first_line(name: &str) -> Line {
        Line {
            reason: Some(Reason::FirstSync),
            ..fresh(name)
        }
    } // 받지 않고 first-sync만 적힌 줄

    #[test]
    fn wake_never_does_a_first_sync_and_writes_first_sync() {
        let b = bench(&blog());
        let (end, said) = b.wake(); // 상태 파일도 줄도 없다
        assert_eq!(said, [format!("demo-blog: {FIRST}")]);
        assert_eq!(
            (end.unwrap().failed, b.line("demo-blog")),
            (1, Some(first_line("demo-blog")))
        ); // 줄을 만들어 적었다
        assert!(b.peeked.borrow().is_empty() && !place::copies_dir(&b.r.data).exists()); // 주소도 풀지 않았고 복사본 폴더도 만들지 않았다
        // git이 한 번도 뜨지 않는다: Task 8의 받침이 모으는 seen으로 본다(고리는 seen을 내주지 않는다)
        let (mut line, job) = (fresh("demo-blog"), b.r.job("demo-blog", None));
        let end = b.r.with_tools(&|_| panic!("주소를 풀지 않는다"), |tools| {
            crate::copy::once::sync_one(
                &job,
                &mut line,
                &crate::copy::once::Tools {
                    first_sync: false,
                    ..*tools
                },
            )
        });
        assert_eq!(
            (end, line),
            (
                crate::copy::once::Outcome::Failed(Reason::FirstSync),
                first_line("demo-blog")
            )
        );
        assert!(b.r.seen.borrow().is_empty());
    }

    #[test]
    fn a_copy_cleared_by_a_person_is_first_sync_for_wake() {
        let b = bench(&blog());
        b.ok(); // 한 번 받아 온 복사본
        b.edit("demo-blog", NOW, |line| line.clear_fetch()); // 1. 복사본을 지우고 줄을 남긴 꼴(주소와 된 때가 빈 줄): 받지 않는다. 남아 있는 폴더에도 손대지 않는다
        let (before, asked) = (
            snapshot(&place::copies_dir(&b.r.data)),
            b.peeked.borrow().len(),
        );
        let (end, said) = b.wake();
        assert_eq!(said, [format!("demo-blog: {FIRST}")]);
        assert_eq!(
            (end.unwrap().failed, b.line("demo-blog")),
            (1, Some(first_line("demo-blog")))
        );
        assert!(
            snapshot(&place::copies_dir(&b.r.data)) == before && b.peeked.borrow().len() == asked
        );
        // 2. 줄에 적힌 주소가 설정의 것과 달라 손질(4번)이 복사본을 지운 때: 그 실행에서 다시 받지 않는다. 주소와 된 때는 빈다
        b.ok();
        b.edit("demo-blog", NOW, |line| {
            line.url = Some("git@example.com:demo/demo-old.git".into())
        });
        let (end, said) = b.wake();
        assert_eq!(said, [format!("demo-blog: {FIRST}")]);
        assert_eq!(
            (end.unwrap().failed, b.line("demo-blog")),
            (1, Some(first_line("demo-blog")))
        );
        assert!(!b.r.copy("demo-blog").exists()); // 지웠고 새로 만들지 않았다
        assert_eq!(
            b.human().1,
            [format!("demo-blog: 받아 옴 (main {})", b.short())]
        ); // 거울: 사람은 처음부터 받는다
        // 3. 받아 온 줄(주소와 된 때가 있다)인데 복사본이 없는 때(복사본 폴더를 손으로 지운 꼴): 사람 없는 실행은 init도 하지 않는다. 주소와 된 때를 비우고 first-sync다
        std::fs::remove_dir_all(b.r.copy("demo-blog")).unwrap();
        let (end, said) = b.wake();
        assert_eq!(said, [format!("demo-blog: {FIRST}")]);
        assert_eq!(
            (end.unwrap().failed, b.line("demo-blog")),
            (1, Some(first_line("demo-blog")))
        );
        assert!(names(&b.r.copy("demo-blog")).is_empty());
    } // 2번이 만든 빈 폴더뿐이다(.git이 없다: init이 돌지 않았다)

    #[test]
    fn wake_syncs_the_longest_untried_first() {
        let b = bench(&["demo-a", "demo-b", "demo-c", "demo-d"].map(one).concat()); // 설정의 차례는 a, b, c, d
        let seeds = [
            ("demo-a", "2026-12-21T02:00:00Z"),
            ("demo-b", "2026-12-21T01:00:00Z"),
            ("demo-d", "2026-12-21T01:00:00Z"),
        ];
        for (name, tried) in seeds {
            b.edit(name, tried, |_| ());
        } // demo-c는 줄이 없다
        let order = |said: Vec<String>| {
            said.iter()
                .map(|line| line.split(':').next().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(order(b.wake().1), ["demo-c", "demo-b", "demo-d", "demo-a"]); // 줄이 없는 것, 해 본 지 오래된 것, 같으면 이름의 차례
        // 거울: 사람이 돌리면 설정의 차례다. 앞의 실행이 해 본 때를 모두 같게 적었으니 다시 심어, 오래된 차례(b, d, a, c)가 설정의 차례와 갈리게 한다
        for (name, tried) in seeds {
            b.edit(name, tried, |_| ());
        }
        assert_eq!(order(b.human().1), ["demo-a", "demo-b", "demo-c", "demo-d"]);
    }

    #[test]
    fn wake_gives_60_seconds_a_project_and_120_in_all() {
        let b = bench(&["demo-blog", "demo-slow", "demo-zone"].map(one).concat());
        b.ok(); // 셋 다 한 번 받아 왔다
        let (old, asked, new) = (
            b.short(),
            b.peeked.borrow().len(),
            b.r.push_to("main", "b.txt", "two"),
        );
        b.slow.set(WAKE_PROJECT + Duration::from_secs(1));
        b.jump.set(Duration::from_secs(30));
        b.edit("demo-zone", NOW, |line| line.git_failures = 1); // 해 보지 못한 프로젝트도 이어진 git 오류의 수는 0으로 돌아간다
        let (end, said) = b.wake(); // demo-slow는 주소를 풀다 61초가 가고, 줄을 말할 때마다 30초가 간다
        // demo-blog는 받는다(30초). demo-slow는 제 몫 60초를 넘겨 git 없이 timeout(121초). demo-zone은 전체 120초가 지나 주소도 풀지 않고 timeout
        assert_eq!(
            said,
            [
                format!("demo-blog: 받아 옴 (main {new})"),
                "demo-slow: 받아 오지 못함 (시간 넘김)".to_string(),
                "demo-zone: 받아 오지 못함 (시간 넘김)".to_string()
            ]
        );
        assert_eq!(
            (end.unwrap().failed, b.peeked.borrow().len()),
            (2, asked + 2)
        );
        for name in ["demo-slow", "demo-zone"] {
            // 받아 둔 것과 줄의 주소·된 때는 그대로다
            assert_eq!(
                b.line(name),
                Some(Line {
                    url: Some(format!("git@example.com:demo/{name}.git")),
                    ok_at: Some(at(NOW)),
                    reason: Some(Reason::Timeout),
                    ..fresh(name)
                }),
                "{name}"
            );
            assert!(
                crate::testutil::git_out(
                    &b.r.copy(name),
                    &["rev-parse", "refs/remotes/origin/main"]
                )
                .starts_with(&old),
                "{name}"
            );
        }
        // 호출의 한도는 사람이 돌릴 때의 값, 프로젝트의 남은 몫, 전체의 남은 몫 가운데 가장 작은 값이다(다26)
        let left = |secs: u64, call: Duration| {
            crate::copy::run::Budget {
                clock: &|| Duration::from_secs(secs),
                project_end: Some(Duration::from_secs(secs) + WAKE_PROJECT),
                total_end: WAKE_TOTAL,
            }
            .allowed(call)
        };
        let (ls, fetch) = (crate::copy::once::LS_REMOTE, crate::copy::once::FETCH);
        assert_eq!(
            (
                left(0, ls),
                left(0, fetch),
                left(100, fetch),
                left(120, fetch)
            ),
            (
                Some(ls),
                Some(WAKE_PROJECT),
                Some(Duration::from_secs(20)),
                None
            )
        );
        assert_eq!(
            (
                WAKE_PROJECT,
                WAKE_TOTAL,
                Rules::wake().per_project,
                Rules::wake().total
            ),
            (
                Duration::from_secs(60),
                Duration::from_secs(120),
                Some(WAKE_PROJECT),
                WAKE_TOTAL
            )
        );
        // 전체 몫이 다해 해 보지 못한 프로젝트는 해 본 때가 그대로라 다음 실행에서 앞에 선다(8.5의 "해 본 지 가장 오래된 프로젝트부터". 같은 차례로 굳어 굶지 않는다)
        for (name, tried) in [
            ("demo-blog", "2026-12-21T01:00:00Z"),
            ("demo-slow", "2026-12-21T02:00:00Z"),
            ("demo-zone", "2026-12-21T02:30:00Z"),
        ] {
            b.edit(name, tried, |_| ());
        }
        let first = |said: Vec<String>| said[0].split(':').next().unwrap().to_string();
        assert_eq!(first(b.wake().1), "demo-blog");
        assert_eq!(
            b.line("demo-zone").unwrap().tried_at,
            at("2026-12-21T02:30:00Z")
        ); // blog, slow 뒤의 demo-zone은 또 전체 몫 뒤다. 해 보지 못했으니 해 본 때를 고치지 않는다
        assert_eq!(first(b.wake().1), "demo-zone"); // 그래서 다음 실행은 demo-zone부터다
        // 한 번도 받아 온 적 없는 줄은 전체 몫이 다한 뒤에 닿아도 시간 넘김이 아니라 first-sync다(8.5)
        b.edit("demo-zone", NOW, |line| line.clear_fetch());
        assert_eq!(b.wake().1.last().unwrap(), &format!("demo-zone: {FIRST}"));
    }

    #[test]
    fn wake_does_not_wait_for_the_check_lock() {
        let b = bench(&blog());
        let held = std::fs::File::create(b.r.data.join("check.lock")).unwrap();
        lock_soon(&held); // 점검이 잠금을 쥐고 있다
        let before = snapshot(&b.r.data);
        let (end, said) = b.wake(); // 기다리지 않고 바로 돌아온다
        assert!(
            matches!(&end, Err(Stop::Busy)) && said.is_empty() && snapshot(&b.r.data) == before,
            "{said:?}"
        );
        assert_eq!(
            wake_stop_line(&end.unwrap_err()),
            "복사본을 맞추지 않음: 다른 점검이 이미 돌고 있습니다"
        );
    }

    #[test]
    fn wake_never_remakes_a_copy_or_clears_leftovers() {
        let b = bench(&proj(
            "demo-blog",
            "personal",
            &format!("remote = \"{BLOG}\"\nbase = \"main\""),
        ));
        b.ok();
        let (head, hex) = (
            b.r.copy("demo-blog").join(".git/HEAD"),
            place::folder_name("demo-left"),
        );
        let left = [
            b.r.data.join(place::TRASH).join(&hex),
            b.r.data.join(place::HOMES).join(&hex),
        ];
        for dir in &left {
            std::fs::create_dir_all(dir.join("sub")).unwrap();
        } // 끊긴 실행이 남긴 것
        std::fs::write(&head, "broken\n").unwrap(); // 저장소가 아니게 깨뜨린다: 받을 때마다 git 오류
        for count in 1..=3 {
            let (end, said) = b.wake(); // gitFailures가 2를 넘겨도 새로 만들지 않는다
            assert_eq!(said, ["demo-blog: 받아 오지 못함 (git 오류)"], "{count}");
            assert_eq!(
                (
                    end.unwrap().failed,
                    b.line("demo-blog").unwrap().git_failures
                ),
                (1, count)
            );
        }
        assert!(
            std::fs::read_to_string(&head).unwrap() == "broken\n"
                && left.iter().all(|dir| dir.join("sub").exists())
        ); // 복사본도 남은 것도 그대로다
        assert_eq!(
            b.human().1,
            [
                "demo-blog: 복사본을 새로 만듭니다".to_string(),
                format!("demo-blog: 받아 옴 (main {})", b.short())
            ]
        );
        assert!(left.iter().all(|dir| !dir.exists()));
    } // 거울: 사람이 돌리면 새로 만들고 남은 것을 치운다

    #[test]
    fn wake_sweeps_listed_folders_even_without_copy_projects() {
        let b = bench(&blog());
        b.ok();
        let stray = b.r.copy("demo-stray");
        std::fs::create_dir(&stray).unwrap(); // 상태 파일에 줄이 없는 폴더
        b.set("");
        let (end, said) = b.wake(); // 복사본을 두는 프로젝트가 이제 없다. 상태 파일에는 demo-blog의 줄이 남아 있다
        assert_eq!(said, ["demo-blog: 복사본을 지웠습니다 (등록에 없음)"]);
        assert_eq!(end.unwrap().failed, 0);
        assert!(!b.r.copy("demo-blog").exists() && b.line("demo-blog").is_none() && stray.exists());
        // 프로젝트도 줄도 없으면 잠금조차 쥐지 않는다: 지운 잠금 파일이 다시 생기지 않는다
        std::fs::remove_file(b.r.data.join("check.lock")).unwrap();
        let before = snapshot(&b.r.data);
        let (end, said) = b.wake();
        assert!(
            matches!(end, Ok(Done { failed: 0 }))
                && said.is_empty()
                && snapshot(&b.r.data) == before
        );
        let b = bench("");
        let (end, said) = b.wake(); // 처음부터 아무것도 없는 설치: 데이터 폴더에 아무것도 생기지 않는다
        assert!(
            matches!(end, Ok(Done { failed: 0 })) && said.is_empty() && names(&b.r.data).is_empty()
        );
        b.ok();
        assert!(b.r.data.join("check.lock").exists());
    } // 거울: 사람이 돌리면 지금처럼 잠금을 쥔다(남은 것을 치우는 일이 있다)

    #[test]
    fn wake_leaves_a_foreign_status_alone_and_starts_empty_on_a_broken_one() {
        let b = bench(&blog());
        b.ok();
        b.r.push_to("main", "b.txt", "two"); // 받았다면 복사본이 바뀐다
        std::fs::write(
            b.r.data.join(status::FILE),
            b.file()
                .replace(b.cfg.to_str().unwrap(), "/opt/demo-home/other/config.toml"),
        )
        .unwrap(); // 다른 설정의 것: 아무것도 만지지 않고 그 까닭 한 줄
        let before = snapshot(&b.r.data);
        let (end, said) = b.wake();
        assert!(
            matches!(&end, Err(Stop::Foreign)) && said.is_empty() && snapshot(&b.r.data) == before,
            "{said:?}"
        );
        assert_eq!(
            wake_stop_line(&end.unwrap_err()),
            "복사본을 맞추지 않음: 이 데이터 폴더의 복사본은 다른 설정의 것입니다"
        );
        // 깨진 것: 빈 상태로 새로 쓴다. 줄이 없으니 받지 않고(first-sync) 있던 복사본도 지우지 않는다
        std::fs::write(b.r.data.join(status::FILE), "not json").unwrap();
        let copies = snapshot(&place::copies_dir(&b.r.data));
        let (end, said) = b.wake();
        assert_eq!(
            said,
            [BROKEN_LINE.to_string(), format!("demo-blog: {FIRST}")]
        );
        assert_eq!(
            (end.unwrap().failed, b.line("demo-blog")),
            (1, Some(first_line("demo-blog")))
        );
        assert!(snapshot(&place::copies_dir(&b.r.data)) == copies);
        // 나머지 글: 설정을 읽지 못함은 정한 글, 그 밖의 오류는 그 오류의 글
        assert_eq!(
            wake_stop_line(&Stop::Config(anyhow::anyhow!("demo"))),
            "복사본을 맞추지 않음: 설정을 읽지 못함"
        );
        assert_eq!(
            wake_stop_line(&Stop::Other(anyhow::anyhow!("demo-error"))),
            "복사본을 맞추지 않음: demo-error"
        );
    }
}
