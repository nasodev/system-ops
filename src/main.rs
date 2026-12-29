mod accept;
mod agent;
mod check;
mod cli;
mod collect;
mod config;
mod copy;
mod deploy;
mod devices;
mod discover;
mod evaluate;
mod exec;
mod flock;
mod folder;
mod guide;
mod lookup;
mod machine;
mod manage;
mod mode;
mod model;
mod net;
mod opinion;
mod output;
mod paths;
mod plugins;
mod reach;
mod redact;
mod registry;
mod repo_key;
mod repo_ref;
mod report;
mod rules;
mod save_lock;
mod schedule;
mod suggest;
mod survey;
#[cfg(test)]
mod testutil;
mod turn_on;
mod ui;
mod update;
mod verdict;
mod versions;
mod visible;

use anyhow::{Context, bail};
use chrono::{DateTime, Utc};
use clap::Parser;

use check::{CheckOptions, run_check_with};
use cli::{
    Cli, Commands, DeviceCmd, HandoffCmd, IdentityCmd, ItemAddCmd, ItemCmd, ItemRootCmd,
    NOTIFY_GONE, ProjectCmd, RootCmd, UpdateArg,
};
use config::{Config, ConfigStop, ItemConfig, ItemKind, Opinion, ProjectConfig, Way};
use manage::{
    AddDevice, AddItem, AddProject, EditDevice, EditItem, EditProject, ItemRef, NewMode,
    SetOpinion, SetWait,
};
use report::{Report, ReportFile};
use survey::{CandidateGroup, SurveyEnv};

fn main() {
    // 오류는 `오류: …`(원인까지 한 줄로 이어서)를 stderr에 쓰고 종료 코드 1로 끝냅니다.
    // 멈춘 설정(ConfigStop)의 글만은 사용자가 할 일을 적은 여러 줄이고, 붙여 넣을 경로의 홈을 `~`로 줄여 씁니다.
    // 오류 없이 끝난 명령이 0이 아닌 종료 코드를 돌려주면(update, agent, schedule, project sync, check --unattended) 그 코드로 끝냅니다.
    match run(Cli::parse()) {
        Ok(0) => {}
        Ok(code) => std::process::exit(code),
        Err(e) => {
            match e.downcast_ref::<ConfigStop>() {
                Some(stop) => eprintln!("오류: {}", stop.message(&paths::home_dir())),
                None => eprintln!("오류: {e:#}"),
            }
            // 켜는 걸음이 저장하지 않고 끝났는데 그 항목이 이미 올려도 됨이었으면, 올려도 됨이 꺼졌다고 여기지 않게 한 줄을 더 찍습니다.
            if opinion::still_allowed(&e) {
                eprintln!("{}", opinion::STILL_ALLOWED_LINE);
            }
            std::process::exit(1);
        }
    }
}

// 명령을 돌리고 종료 코드를 돌려줍니다. update, agent, schedule, project sync, check --unattended 밖의 명령은 성공이면 0입니다.
fn run(cli: Cli) -> anyhow::Result<i32> {
    match cli.command {
        Commands::Update {
            kind,
            name,
            allowed,
            device,
            to,
            dry_run,
            offline,
        } => return cmd_update(allowed, kind, name, device, to, dry_run, offline),
        Commands::Agent(cmd) => return Ok(agent::run(cmd)),
        Commands::Schedule(cmd) => return Ok(schedule::run(cmd)),
        Commands::Check {
            unattended: true, ..
        } => return Ok(agent::check_alone()),
        Commands::Check {
            projects,
            json,
            offline,
            ..
        } => {
            // 환경변수 SYSTEM_OPS_OFFLINE=1도 --offline과 같습니다. (테스트와 무인 실행용) 읽는 법은 update와 한 함수입니다.
            let offline = update::offline_from(offline, |key| std::env::var_os(key));
            let options = CheckOptions {
                projects,
                offline,
                claude_config_env: std::env::var_os("CLAUDE_CONFIG_DIR"),
                ..CheckOptions::new()
            }
            .with_reach_env(std::env::var_os);
            cmd_check(json, &options)
        }
        Commands::Report { file, json } => cmd_report(file.map(ReportFile::from), json),
        // 종료 코드를 돌려줍니다(0, 3, 1). 환경은 여기서만 읽어 값으로 넘기고, `SYSTEM_OPS_OFFLINE`은 보지 않습니다:
        // 사용자가 받으라고 한 명령입니다. 줄을 터미널에 쓰는 부품 둘도 여기서 줍니다(프로젝트의 줄은 표준 출력, 거절한 이름의 줄은 표준 오류).
        Commands::Project(ProjectCmd::Sync { names }) => {
            return copy::sync::human(
                names,
                &copy::env::outer(|name| std::env::var_os(name)),
                &|line| println!("{line}"),
                &|line| eprintln!("{line}"),
            );
        }
        Commands::Project(cmd) => cmd_project(cmd),
        Commands::Handoff(cmd) => cmd_handoff(cmd),
        Commands::Device(cmd) => cmd_device(cmd),
        Commands::Item(cmd) => cmd_item(cmd),
        Commands::Identity(cmd) => cmd_identity(cmd),
        // 옛 명령입니다. 설정을 읽지도 쓰지도 않고 끝납니다.
        Commands::Plugin { .. } => {
            bail!("plugin 명령은 item 명령으로 바뀌었습니다. system-ops item --help 를 보세요")
        }
        // 화면 서버만 tokio(비동기 런타임)를 씁니다. 나머지 명령은 지금처럼 동기로 돕니다.
        Commands::Ui { port, no_open } => {
            // 화면 서버는 요청마다 설정을 읽으므로, 옛 설정의 안내는 시작할 때 한 번만 찍습니다.
            // 설정을 읽지 못해도 화면은 열고, 그 오류는 화면이 보입니다.
            let _ = read_config();
            ui::run(port, no_open)
        }
    }
    .map(|()| 0)
}

// 올리는 명령입니다. 오프라인이면 아무것도 하기 전에 끝냅니다(종료 코드 1).
// 일하는 스레드 하나가 update::start와 Started::finish를 차례로 부르고, 이 스레드는 그 두 끝과 Ctrl-C를 함께 기다립니다.
// Started는 빌린 값을 지녀 스레드를 건너가지 않으므로 두 끝을 채널 둘로 받습니다.
// start의 오류는 첫 줄(`이 장비: …`)을 찍지 않고 `오류: …`와 1로 끝납니다. Ctrl-C면 기다리기만 그만두고 130으로 끝냅니다.
// 찍을 줄과 종료 코드는 update::outcome이 정하고 여기서는 그대로 찍습니다.
fn cmd_update(
    allowed: bool,
    kind: Option<cli::ItemKindArg>,
    name: Option<String>,
    device: Option<String>,
    to: Option<String>,
    dry_run: bool,
    offline: bool,
) -> anyhow::Result<i32> {
    use std::io::IsTerminal;
    use tokio::signal::unix::{SignalKind, signal};

    use agent::orders;
    use flock::SHORT_WAIT;
    use update::{Request, StartError};

    if update::offline_from(offline, |key| std::env::var_os(key)) {
        bail!("오프라인에서는 올리지 않습니다");
    }
    // 표준 출력이 터미널인지는 여기 한 곳에서만 보고 값으로 넘깁니다.
    let tty = std::io::stdout().is_terminal();
    // 표준 출력이 터미널이 아니면 뜻밖의 끝을 한 줄로 줄입니다. 터미널에서는 패닉의 글이 그대로 보입니다.
    if !tty {
        agent::quiet::install();
        agent::quiet::trip();
    }
    // 처리 봇에게 넘긴 것을 닫을 때 짝을 찾는 (장비, 이름, 버전)입니다. 버전을 적은 진짜 실행에만 있습니다.
    // 장비는 올릴 대상을 찾을 때와 같게 다듬습니다(빈 글은 적지 않은 것).
    let handed = match (kind, &name, &to) {
        (Some(cli::ItemKindArg::Program), Some(name), Some(to)) if !dry_run => {
            Some((manage::filled(device.as_deref()), name.clone(), to.clone()))
        }
        _ => None,
    };
    // --allowed 없이 종류와 이름이 함께 오면 직접 시킨 꼴(--to가 있으면 그 버전만), --allowed만 오면 --allowed입니다.
    // clap이 두 꼴 가운데 꼭 하나만 받으므로 다른 짝은 오지 않습니다. 오면 무엇도 올리지 않고 멈춥니다.
    let (req, direct) = match (allowed, kind, name, to) {
        (false, Some(kind), Some(name), None) => (
            Request::direct(device, kind.into(), name, tty, dry_run),
            true,
        ),
        (false, Some(kind), Some(name), Some(to)) => (
            Request::named(device, kind.into(), name, to, tty, dry_run),
            true,
        ),
        (true, None, None, None) => (Request::allowed(device, tty, dry_run), false),
        _ => unreachable!("clap이 두 꼴 가운데 꼭 하나만 받습니다"),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("비동기 실행 환경을 만들 수 없습니다")?;
    // 일하는 스레드를 띄우기 전에 SIGINT의 처리기를 겁니다. 그 뒤에 온 Ctrl-C는 기다리기 전에 왔어도 놓치지 않습니다.
    let mut interrupts = {
        let _entered = runtime.enter();
        signal(SignalKind::interrupt()).context("비동기 실행 환경을 만들 수 없습니다")?
    };
    let (started_tx, started_rx) =
        tokio::sync::oneshot::channel::<Result<Option<String>, StartError>>();
    let (finished_tx, finished_rx) = tokio::sync::oneshot::channel::<update::Finished>();
    let worker = std::thread::spawn(move || {
        let (home, cfg_path, data_dir) =
            (paths::home_dir(), paths::config_file(), paths::data_dir());
        let edge = check::edge_from_env(&home, std::env::var_os);
        let token_file = net::token::beside(&cfg_path);
        let load = || Config::load_telling(&cfg_path);
        let env = update::Env {
            load: &load,
            edge: &edge,
            data_dir: &data_dir,
            token_file: &token_file,
            now: Utc::now(),
        };
        match update::start(req, env) {
            Err(e) => {
                let _ = started_tx.send(Err(e));
            }
            Ok(started) => {
                let this = started.this_device().map(str::to_string);
                if started_tx.send(Ok(this.clone())).is_ok() {
                    // 보내기 전에 시작을 적어, 도중에 끊겨도 처리 봇이 같은 것을 다시 받지 않게 합니다. 짝이 없으면 아무것도 쓰지 않습니다.
                    let ticket = handed.and_then(|(device, name, to)| {
                        let device = device.or(this)?;
                        orders::begin(&data_dir, SHORT_WAIT, &device, &name, &to, Utc::now())
                    });
                    let finished = started.finish();
                    if let Some(ticket) = &ticket {
                        orders::close(&data_dir, SHORT_WAIT, ticket, orders::end_of(&finished));
                    }
                    let _ = finished_tx.send(finished);
                }
            }
        }
    });
    let started = runtime.block_on(async {
        tokio::select! {
            got = started_rx => Some(got),
            _ = interrupts.recv() => None,
        }
    });
    let this = match started {
        None => interrupted(),
        Some(Ok(Ok(this))) => this,
        // 설정의 오류는 그대로 돌려줍니다(멈춘 설정의 글이 main에서 그대로 나오게).
        Some(Ok(Err(StartError::Config(e)))) => return Err(e),
        Some(Ok(Err(e))) => return Err(e.into()),
        // 일하는 스레드가 끝을 알리지 못하고 끝났습니다(panic). 그 panic을 이어 받습니다.
        Some(Err(_)) => resume_panic(worker),
    };
    println!(
        "이 장비: {}",
        this.as_deref()
            .map_or_else(|| "없음".to_string(), update::line::shown_name)
    );
    let finished = runtime.block_on(async {
        tokio::select! {
            got = finished_rx => Some(got),
            _ = interrupts.recv() => None,
        }
    });
    let finished = match finished {
        None => interrupted(),
        Some(Ok(finished)) => finished,
        Some(Err(_)) => resume_panic(worker),
    };
    let (lines, error, code) = update::outcome(&finished, direct);
    for line in &lines {
        println!("{line}");
    }
    if let Some(error) = error {
        eprintln!("{error}");
    }
    Ok(code)
}

// update를 기다리는 동안 Ctrl-C가 왔습니다. 기다리기만 그만둡니다. 장비에 보낸 글은 제 프로세스 묶음에서 계속 돕니다.
fn interrupted() -> ! {
    eprintln!("기다리기를 그만둡니다. 장비에서는 올리기가 계속 돌 수 있습니다");
    std::process::exit(130)
}

// 끝을 알리지 못하고 끝난 일하는 스레드의 panic을 이 스레드에서 다시 일으킵니다.
fn resume_panic(worker: std::thread::JoinHandle<()>) -> ! {
    match worker.join() {
        Err(payload) => std::panic::resume_unwind(payload),
        Ok(()) => unreachable!("일하는 스레드는 끝을 알리고 끝납니다"),
    }
}

// 설정을 읽고, 옛 모양을 옮긴 안내(notices)를 stderr에 한 줄씩 찍습니다. 검사는 하지 않습니다.
// 설정을 쓰는 명령은 처음에 이 함수를 한 번만 부릅니다. (manage의 함수가 설정을 다시 읽어도 안내는 여기서만 찍습니다)
fn read_config() -> anyhow::Result<Config> {
    let cfg = Config::load(&paths::config_file())?;
    for notice in &cfg.notices {
        eprintln!("{notice}");
    }
    Ok(cfg)
}

// 설정을 읽고(안내를 찍고) 검사합니다.
fn load_config() -> anyhow::Result<Config> {
    let cfg = read_config()?;
    cfg.validate()?;
    Ok(cfg)
}

fn current_dir() -> anyhow::Result<std::path::PathBuf> {
    std::env::current_dir().context("지금 폴더를 알 수 없습니다")
}

fn cmd_check(json: bool, options: &CheckOptions) -> anyhow::Result<()> {
    // 안내를 한 번 찍고 설정을 검사합니다. 점검은 아래의 load로 설정을 다시 읽습니다. (점검 잠금을 잡은 뒤에도 읽습니다)
    load_config()?;
    let cfg_path = paths::config_file();
    let load = || {
        let cfg = Config::load(&cfg_path)?;
        cfg.validate()?;
        Ok(cfg)
    };
    // 프로젝트 고르기 → 잠금 → 수집·조회·규칙 → 보고서 쓰기는 check.rs가 맡습니다.
    let now = Utc::now();
    let result = run_check_with(
        load,
        &cfg_path,
        &paths::data_dir(),
        &paths::home_dir(),
        options,
        now,
    );
    // run_check_with는 출력하지 않으므로, 모아 온 경고를 여기서 stderr에 씁니다. 실패했을 때도 씁니다.
    let (warnings, outcome) = match result {
        Ok(out) => (out.warnings.clone(), Ok(out)),
        Err(failure) => (failure.warnings, Err(failure.error)),
    };
    for warning in &warnings {
        eprintln!("{warning}");
    }
    let out = outcome?;

    if json {
        print_json_pair(Some(&out.personal), Some(&out.local))
    } else {
        print_text(&[&out.personal, &out.local], now);
        Ok(())
    }
}

fn cmd_report(file: Option<ReportFile>, json: bool) -> anyhow::Result<()> {
    // 설정을 읽지 못하면(멈춘 설정도) 보고서를 보이지 않습니다. 원인을 잇지 않은 새 오류라 표준 오류에는 이 한 줄뿐입니다
    // (원인의 글은 설정 파일의 줄을 인용하거나 멈춤의 글입니다). 보고서가 있는지보다 먼저 봅니다.
    let cfg = read_config().map_err(|_| anyhow::anyhow!(visible::NO_CONFIG_TEXT))?;
    let data_dir = paths::data_dir();
    let cfg_file = paths::config_file();
    let personal = match file {
        Some(ReportFile::Local) => None,
        _ => visible::read_visible(&data_dir, &cfg_file, ReportFile::Personal, &cfg)?,
    };
    let local = match file {
        Some(ReportFile::Personal) => None,
        _ => visible::read_visible(&data_dir, &cfg_file, ReportFile::Local, &cfg)?,
    };
    if personal.is_none() && local.is_none() {
        bail!("저장된 보고서가 없습니다. system-ops check 로 먼저 점검하세요");
    }

    if json {
        // 파일을 하나만 골랐으면 그 보고서만, 아니면 점검 때와 같은 묶음으로 냅니다.
        match (file, &personal, &local) {
            (Some(_), Some(report), _) | (Some(_), _, Some(report)) => print_json(report),
            _ => print_json_pair(personal.as_ref(), local.as_ref()),
        }
    } else {
        // flatten: Option 안의 값만 꺼내 한 줄로 이어 줍니다(None은 건너뜀).
        let reports: Vec<&Report> = [&personal, &local].into_iter().flatten().collect();
        print_text(&reports, Utc::now());
        // 수용 목록의 맞지 않는 항목입니다. 글 꼴의 맨 끝에만 찍습니다(--file과 상관없이. --json에는 없습니다).
        for line in accept::report_lines(&accept::unmatched(&cfg)) {
            println!("{line}");
        }
        Ok(())
    }
}

// 등록 명령입니다. 목록과 추천은 설정 검사에 걸려도 보여 줍니다. (고치는 도구가 멈추지 않게)
fn cmd_project(cmd: ProjectCmd) -> anyhow::Result<()> {
    let cfg = read_config()?;
    let (cfg_path, home) = (paths::config_file(), paths::home_dir());
    match cmd {
        ProjectCmd::List { json } => project_list(&cfg, json),
        ProjectCmd::Add {
            path,
            scope,
            name,
            kind,
            remote_name,
            remote,
            deployed,
            base,
            auto_fix,
            handoff,
            key,
        } => {
            let req = AddProject {
                path,
                remote,
                remote_name,
                name,
                scope: scope.into(),
                kind: kind.map(Into::into),
                deployed,
                base,
                auto_fix,
                handoff,
                key,
            };
            let added = manage::add_project(&cfg_path, &home, &current_dir()?, req)?;
            // 원격이 없는 폴더도 등록합니다. 알기만 하도록 stderr에 씁니다.
            if added.path.is_some() && added.remote.is_none() {
                eprintln!("원격이 없는 저장소입니다");
            }
            Ok(())
        }
        ProjectCmd::Edit {
            name,
            new_name,
            scope,
            path,
            kind,
            reread,
            deployed,
            no_deployed,
            base,
            no_base,
            auto_fix,
            no_auto_fix,
            handoff,
            no_handoff,
            key,
            no_key,
        } => {
            let req = EditProject {
                name: new_name,
                scope: scope.map(Into::into),
                path,
                kind: kind.map(Into::into),
                reread,
                // --no-deployed는 지우고(Some(None)), --deployed는 바꾸고, 둘 다 없으면 그대로 둡니다.
                deployed: if no_deployed {
                    Some(None)
                } else {
                    deployed.map(Some)
                },
                // --no-base는 지우고(Some(None)), --base는 바꾸고, 둘 다 없으면 그대로 둡니다.
                base: if no_base { Some(None) } else { base.map(Some) },
                // --no-auto-fix는 지우고(Some(None)), --auto-fix는 바꾸고, 둘 다 없으면 그대로 둡니다. handoff와 key도 같습니다.
                auto_fix: if no_auto_fix {
                    Some(None)
                } else {
                    auto_fix.map(Some)
                },
                handoff: if no_handoff {
                    Some(None)
                } else {
                    handoff.map(Some)
                },
                key: if no_key { Some(None) } else { key.map(Some) },
            };
            let data_dir = paths::data_dir();
            let edited =
                manage::edit_project(&cfg_path, &data_dir, &home, &current_dir()?, &name, req)?;
            // 지운 복사본과 칸은 알기만 하도록 저장이 끝난 뒤 줄마다 stderr에 씁니다.
            for line in manage::saved_lines(&edited) {
                eprintln!("{line}");
            }
            Ok(())
        }
        ProjectCmd::Remove { name } => {
            // 복사본의 줄은 저장이 끝난 뒤 stderr에 씁니다.
            if let Some(line) = manage::remove_project(&cfg_path, &paths::data_dir(), &name)? {
                eprintln!("{line}");
            }
            Ok(())
        }
        ProjectCmd::Sync { .. } => unreachable!("run이 먼저 가른다"),
        ProjectCmd::Suggest { json, hidden } => project_suggest(&cfg, json, hidden),
        ProjectCmd::Root(RootCmd::Add { path }) => {
            manage::add_root(&cfg_path, &home, &current_dir()?, &path)
        }
        ProjectCmd::Root(RootCmd::Remove { path }) => {
            manage::remove_root(&cfg_path, &home, &current_dir()?, &path)
        }
        ProjectCmd::Hide { path } => manage::hide(&cfg_path, &home, &current_dir()?, &path),
        ProjectCmd::Unhide { path } => manage::unhide(&cfg_path, &home, &current_dir()?, &path),
    }
}

// 등록한 프로젝트를 한 줄씩 보여 줍니다: 이름, 구분, 원격(없으면 "원격 없음"), 폴더(없으면 "이 장비에 폴더 없음"),
// 종류를 정했으면 종류, 기준 가지를 적었으면 기준 가지, 개인 프로젝트는 늘 auto_fix의 값(적은 값, 없으면 [defaults]의 값, 그것도 없으면 pr),
// 회사 프로젝트는 넘길 곳을 적었으면 넘길 곳. 그 뒤에 열쇠를 적었으면 `열쇠 <적힌 글>`, 막혔으면 그 까닭.
// 구분에 맞지 않게 손으로 적은 칸(auto_fix, handoff)은 글 꼴에 보이지 않습니다.
// JSON은 [{name, scope, remote?, subdir?, path?, kind?, base?, auto_fix?, handoff?, key?, blocked?}]입니다.
fn project_list(cfg: &Config, json: bool) -> anyhow::Result<()> {
    let blocked = cfg.blocked();
    let reason = |p: &ProjectConfig| {
        blocked
            .iter()
            .find(|(b, _)| b.name == p.name)
            .map(|(_, block)| block.message())
    };
    if json {
        let mut items: Vec<serde_json::Value> = Vec::new();
        for p in &cfg.projects {
            // 등록 정보의 칸 그대로이고, 값이 없는 칸은 넣지 않습니다. 막혔으면 blocked에 까닭을 더합니다.
            let mut item = serde_json::to_value(p).context("JSON으로 바꿀 수 없습니다")?;
            if let (Some(map), Some(reason)) = (item.as_object_mut(), reason(p)) {
                map.insert("blocked".to_string(), reason.into());
            }
            items.push(item);
        }
        return print_json(&items);
    }
    for p in &cfg.projects {
        let mut cells = vec![
            p.name.clone(),
            config::scope_ko(&p.scope).to_string(),
            p.remote.as_deref().unwrap_or("원격 없음").to_string(),
            p.path
                .as_deref()
                .unwrap_or("이 장비에 폴더 없음")
                .to_string(),
        ];
        if let Some(kind) = p.kind {
            cells.push(format!("종류 {}", kind_name(kind)));
        }
        if let Some(deployed) = &p.deployed {
            let place = if deployed == devices::CONTAINER {
                "클라우드 컨테이너"
            } else {
                deployed
            };
            cells.push(format!("떠 있는 곳 {place}"));
        }
        if let Some(base) = &p.base {
            cells.push(format!("기준 {base}"));
        }
        match p.scope {
            model::Scope::Personal => cells.push(format!("auto_fix {}", cfg.auto_fix_of(p))),
            model::Scope::Company => {
                if let Some(h) = &p.handoff {
                    cells.push(format!("넘길 곳 {h}"));
                }
            }
        }
        if let Some(key) = &p.key {
            cells.push(format!("열쇠 {key}"));
        }
        if let Some(reason) = reason(p) {
            cells.push(format!("막힘: {reason}"));
        }
        print_row(&cells);
    }
    Ok(())
}

// 명령줄의 --kind 값과 같은 이름입니다.
fn kind_name(kind: model::ProjectKind) -> &'static str {
    match kind {
        model::ProjectKind::Service => "service",
        model::ProjectKind::Internal => "internal",
    }
}

// 훑을 폴더에서 찾은 후보를 보여 줍니다. 숨긴 후보는 hidden일 때만 보입니다(숨김 표시와 함께).
// 찾을 수 없는 훑을 폴더는 stderr에 알립니다. 네트워크를 쓰지 않고 아무것도 쓰지 않습니다.
fn project_suggest(cfg: &Config, json: bool, hidden: bool) -> anyhow::Result<()> {
    let mut found = suggest::suggest(
        &cfg.suggest.roots,
        &cfg.suggest.hidden,
        &cfg.projects,
        &suggest::tool_folders(cfg),
        &cfg.identity,
        &paths::home_dir(),
    );
    if !hidden {
        found.candidates.retain(|c| !c.hidden);
    }
    for root in &found.missing_roots {
        eprintln!("폴더를 찾을 수 없습니다: {root}");
    }
    if json {
        return print_json(&found);
    }
    for c in &found.candidates {
        let remote = match (&c.remote, c.remote_choices.as_slice()) {
            (Some(remote), _) => remote.clone(),
            (None, []) => "원격 없음".to_string(),
            (None, choices) => {
                let names: Vec<&str> = choices.iter().map(|r| r.name.as_str()).collect();
                format!("원격을 골라야 함: {}", names.join(", "))
            }
        };
        let stack = if c.stack.is_empty() {
            "-".to_string()
        } else {
            c.stack.join(", ")
        };
        let mut cells = vec![
            c.name.clone(),
            c.path.clone(),
            remote,
            stack,
            format!("추정 {}", config::scope_ko(&c.guessed_scope)),
        ];
        if let Some(same) = &c.same_repo_as {
            cells.push(format!("같은 저장소가 이미 등록돼 있습니다: {same}"));
        }
        if let Some(reason) = &c.cannot_register {
            cells.push(format!("등록할 수 없음: {reason}"));
        }
        if c.hidden {
            cells.push("숨김".to_string());
        }
        print_row(&cells);
    }
    Ok(())
}

// 장비 명령입니다. 목록은 설정 검사에 걸려도 보여 줍니다. (고치는 도구가 멈추지 않게)
// 더하기·고치기·이 장비로 정하기는 이 장비를 바꿀 수 있어서, 처음에 안내를 찍지 않습니다.
// 성공하면 명령이 끝났을 때의 이 장비로 정한 안내를 한 번 찍고, 거절되면(바뀐 것 없음) 그냥 읽은 안내를 찍습니다.
// 꺼진 올려도 됨이 있으면 안내 줄들 뒤에 그 수의 줄을 찍습니다(opinion::reverted_line).
fn cmd_device(cmd: DeviceCmd) -> anyhow::Result<()> {
    let (cfg_path, data_dir) = (paths::config_file(), paths::data_dir());
    let changed = match cmd {
        DeviceCmd::List { json } => return device_list(&read_config()?, json),
        DeviceCmd::Remove { name } => {
            read_config()?;
            return manage::remove_device(&cfg_path, &data_dir, &name);
        }
        DeviceCmd::Add {
            name,
            kind,
            scope,
            this,
            ssh,
        } => {
            let req = AddDevice {
                name,
                kind: kind.into(),
                scope: scope.into(),
                this,
                ssh,
            };
            manage::add_device_noted(&cfg_path, &data_dir, req)
        }
        DeviceCmd::Edit {
            name,
            new_name,
            kind,
            scope,
            ssh,
            no_ssh,
        } => {
            let req = EditDevice {
                name: new_name,
                kind: kind.map(Into::into),
                scope: scope.map(Into::into),
                this: false,
                ssh: if no_ssh { Some(None) } else { ssh.map(Some) },
            };
            manage::edit_device_noted(&cfg_path, &data_dir, &name, req)
        }
        DeviceCmd::This { name } => {
            let req = EditDevice {
                name: None,
                kind: None,
                scope: None,
                this: true,
                ssh: None,
            };
            manage::edit_device_noted(&cfg_path, &data_dir, &name, req)
        }
    };
    match changed {
        Ok((_, notices, reverted)) => {
            for notice in &notices {
                eprintln!("{notice}");
            }
            if let Some(line) = opinion::reverted_line(reverted) {
                eprintln!("{line}");
            }
            Ok(())
        }
        Err(e) => {
            // 설정을 읽지 못한 것이면 이것도 실패하고 아무것도 찍지 않습니다. 오류는 명령의 것을 돌려줍니다.
            let _ = read_config();
            Err(e)
        }
    }
}

// 등록한 장비를 한 줄씩 보여 줍니다: 이름, 종류, 구분, 이 장비면 "이 장비"이고 아니면 "ssh <별칭>"이나 "ssh 별칭 없음",
// 항목이 있으면 "항목 N개", 떠 있는 프로젝트가 있으면 "프로젝트 N개". 칸마다 print_row를 거칩니다.
// JSON은 설정 순서의 [{name, kind, scope, isThis, projects: [이름…], ssh?, items}]이고, ssh는 이 장비여도 적힌 그대로입니다.
fn device_list(cfg: &Config, json: bool) -> anyhow::Result<()> {
    let is_this = |name: &str| cfg.this_device.as_deref() == Some(name);
    // 화면의 DeviceView와 같이 item_device가 그 장비인 항목만 셉니다. 장비가 정해지지 않은 항목은 어느 장비에도 세지 않습니다.
    let items_of = |name: &str| {
        cfg.items
            .iter()
            .filter(|i| cfg.item_device(i) == Some(name))
            .count() as u32
    };
    if json {
        let rows: Vec<DeviceRow> = cfg
            .devices
            .iter()
            .map(|d| DeviceRow {
                name: &d.name,
                kind: d.kind,
                scope: d.scope,
                is_this: is_this(&d.name),
                projects: devices::deployed_on(&cfg.projects, &d.name),
                ssh: d.ssh.as_deref(),
                items: items_of(&d.name),
            })
            .collect();
        return print_json(&rows);
    }
    for d in &cfg.devices {
        let reach = match cfg.way_to(d) {
            Way::This => "이 장비".to_string(),
            Way::Ssh(alias) => format!("ssh {alias}"),
            Way::NoAlias => "ssh 별칭 없음".to_string(),
        };
        let mut cells = vec![
            d.name.clone(),
            config::kind_ko(d.kind).to_string(),
            config::scope_ko(&d.scope).to_string(),
            reach,
        ];
        let items = items_of(&d.name);
        if items > 0 {
            cells.push(format!("항목 {items}개"));
        }
        let projects = devices::deployed_on(&cfg.projects, &d.name);
        if !projects.is_empty() {
            cells.push(format!("프로젝트 {}개", projects.len()));
        }
        print_row(&cells);
    }
    Ok(())
}

// 장비 항목 명령입니다. 목록과 추천은 설정 검사에 걸려도 보여 줍니다. (고치는 도구가 멈추지 않게)
fn cmd_item(cmd: ItemCmd) -> anyhow::Result<()> {
    // 옛 낱말 --update notify는 더하기든 고치기든, 종류와 상관없이 설정을 읽기 전에 끝납니다.
    if let ItemCmd::Add(ItemAddCmd::Program { update, .. }) | ItemCmd::Edit { update, .. } = &cmd
        && matches!(update, Some(UpdateArg::Notify))
    {
        bail!(NOTIFY_GONE);
    }
    let cfg = read_config()?;
    let (cfg_path, home) = (paths::config_file(), paths::home_dir());
    match cmd {
        ItemCmd::List { json, device } => item_list(&cfg, &home, device.as_deref(), json),
        ItemCmd::Suggest { json, hidden } => item_suggest(&cfg, &home, json, hidden),
        ItemCmd::Add(add) => {
            // 프로그램의 --update allow는 켜는 걸음(값을 찍고 y나 --yes를 받음)을 거칩니다. auto와 never는 묻지 않고(--yes가 함께
            // 와도 같음) 한 번의 저장으로 더합니다. auto는 런타임 꼴에만 값을 적고, never는 안내만으로 잠급니다.
            // 적지 않으면 칸 없이 더합니다.
            // --no-wait는 업데이트 방식과 상관없이 먼저 묻고, 받은 값을 요청에 넣어 그 한 번의 저장에 함께 적습니다.
            let mut mode = NewMode::Unset;
            let (mut asks_no_wait, mut said_yes) = (false, false);
            let mut req = match add {
                ItemAddCmd::Tool {
                    path,
                    name,
                    scope,
                    remote,
                    device,
                } => AddItem {
                    kind: ItemKind::Tool,
                    name,
                    scope: scope.map(Into::into),
                    path: Some(path),
                    remote,
                    command: None,
                    source: None,
                    device,
                    allow: None,
                    no_wait: None,
                },
                ItemAddCmd::Program {
                    name,
                    command,
                    source,
                    device,
                    update,
                    no_wait,
                    yes,
                } => {
                    mode = match update {
                        Some(UpdateArg::Auto) => NewMode::Auto,
                        Some(UpdateArg::Never) => NewMode::Never,
                        Some(UpdateArg::Allow) => NewMode::Allow,
                        // Notify는 위에서 이미 끝났습니다.
                        Some(UpdateArg::Notify) | None => NewMode::Unset,
                    };
                    (asks_no_wait, said_yes) = (no_wait, yes);
                    AddItem {
                        kind: ItemKind::Program,
                        name: Some(name),
                        scope: None,
                        path: None,
                        remote: None,
                        command,
                        source,
                        device,
                        allow: None,
                        no_wait: None,
                    }
                }
                ItemAddCmd::ClaudePlugin {
                    name,
                    scope,
                    device,
                } => named_item(ItemKind::ClaudePlugin, name, scope, device),
                ItemAddCmd::Marketplace {
                    name,
                    scope,
                    device,
                } => named_item(ItemKind::Marketplace, name, scope, device),
                ItemAddCmd::Skill {
                    name,
                    scope,
                    device,
                } => named_item(ItemKind::Skill, name, scope, device),
            };
            let cwd = current_dir()?;
            // 표준 입력은 한 번만 쥘 수 있어, 두 물음(기다리지 않음, 올려도 됨)이 이 터미널 하나를 같이 씁니다.
            let (mut err, mut answer) = (std::io::stderr(), std::io::stdin().lock());
            let mut term = terminal(said_yes, &mut err, &mut answer);
            if asks_no_wait {
                let look = manage::look_no_wait_add(&cfg_path, &home, &cwd, &req, mode)?;
                req.no_wait = Some(turn_on::agree_no_wait(&look, &mut term)?);
            }
            // 알림(ssh 별칭이 없는 장비에 등록함 같은 것)은 저장한 뒤에 한 줄씩 stderr에 찍습니다.
            let (_, notices) = match mode {
                NewMode::Unset => manage::add_item_noted(&cfg_path, &home, &cwd, req)?,
                NewMode::Auto => manage::add_item_auto(&cfg_path, &home, &cwd, req)?,
                NewMode::Allow => turn_on::add(&cfg_path, &home, &cwd, req, &mut term)?,
                NewMode::Never => manage::add_item_never(&cfg_path, &home, &cwd, req)?,
            };
            for notice in notices {
                eprintln!("{notice}");
            }
            Ok(())
        }
        ItemCmd::Edit {
            kind,
            name,
            device,
            scope,
            path,
            remote,
            command,
            no_command,
            source,
            no_source,
            update,
            no_wait,
            wait,
            yes,
        } => {
            let mut req = EditItem {
                scope: scope.map(Into::into),
                path,
                remote,
                // --no-command는 지우고(Some(None)), --command는 바꾸고, 둘 다 없으면 그대로 둡니다.
                command: if no_command {
                    Some(None)
                } else {
                    command.map(Some)
                },
                // --no-source도 같습니다.
                source: if no_source {
                    Some(None)
                } else {
                    source.map(Some)
                },
                // --update auto는 런타임 꼴에 "auto"를 적고 그 밖에는 키를 지웁니다. never는 그 값을 적습니다. allow는 켜는
                // 걸음이 찍은 값과 함께 넣습니다. Notify는 위에서 이미 끝났습니다.
                update: match update {
                    Some(UpdateArg::Auto) => Some(SetOpinion::Notify),
                    Some(UpdateArg::Never) => Some(SetOpinion::Never),
                    Some(UpdateArg::Allow | UpdateArg::Notify) | None => None,
                },
                // --wait는 묻지 않고 끕니다. --no-wait는 아래에서 받은 값과 함께 넣습니다.
                no_wait: wait.then_some(SetWait::Wait),
            };
            let data_dir = paths::data_dir();
            let item = ItemRef {
                device,
                kind: kind.into(),
                name,
            };
            let cwd = current_dir()?;
            let allow = matches!(update, Some(UpdateArg::Allow));
            // 표준 입력은 한 번만 쥘 수 있어, 두 물음(기다리지 않음, 올려도 됨)이 이 터미널 하나를 같이 씁니다.
            let (mut err, mut answer) = (std::io::stderr(), std::io::stdin().lock());
            let mut term = terminal(yes, &mut err, &mut answer);
            if no_wait {
                let look = manage::look_no_wait_edit(
                    &cfg_path, &data_dir, &home, &cwd, &item, &req, allow,
                )?;
                let agreed = turn_on::agree_no_wait(&look, &mut term)?;
                req.no_wait = Some(SetWait::NoWait(agreed));
            }
            // 올려도 됨으로 켜는 고치기는 업데이트 방식을 적은 것이라, 런타임 기본에서 벗어났다고 알릴 것이 없습니다.
            let (reverted, left_runtime) = if allow {
                let (_, reverted) =
                    turn_on::edit(&cfg_path, &data_dir, &home, &cwd, item, req, &mut term)?;
                (reverted, false)
            } else {
                let (_, reverted, left_runtime) =
                    manage::edit_item_telling(&cfg_path, &data_dir, &home, &cwd, item, req)?;
                (reverted, left_runtime)
            };
            if let Some(line) = opinion::reverted_line(reverted) {
                eprintln!("{line}");
            }
            if left_runtime {
                eprintln!("{}", manage::LEFT_RUNTIME_LINE);
            }
            Ok(())
        }
        ItemCmd::Remove { kind, name, device } => {
            let item = ItemRef {
                device,
                kind: kind.into(),
                name,
            };
            manage::remove_item(&cfg_path, &paths::data_dir(), item)
        }
        ItemCmd::Hide { kind, key } => {
            manage::hide_item(&cfg_path, &home, &current_dir()?, kind.into(), &key)
        }
        ItemCmd::Unhide { kind, key } => {
            manage::unhide_item(&cfg_path, &home, &current_dir()?, kind.into(), &key)
        }
        ItemCmd::Root(ItemRootCmd::Add { path }) => {
            manage::add_tool_root(&cfg_path, &home, &current_dir()?, &path)
        }
        ItemCmd::Root(ItemRootCmd::Remove { path }) => {
            manage::remove_tool_root(&cfg_path, &home, &current_dir()?, &path)
        }
    }
}

// 켜는 걸음이 쓰는 터미널입니다. 표준 입력과 표준 오류가 터미널인지는 여기서만 봅니다.
fn terminal<'a>(
    yes: bool,
    err: &'a mut std::io::Stderr,
    answer: &'a mut std::io::StdinLock<'static>,
) -> turn_on::Terminal<'a> {
    use std::io::IsTerminal;
    turn_on::Terminal {
        stdin_tty: std::io::stdin().is_terminal(),
        stderr_tty: std::io::stderr().is_terminal(),
        yes,
        err,
        answer,
    }
}

// 이름과 구분, 장비(--device)만 받는 종류(Claude 플러그인, 마켓플레이스, 스킬)의 등록 요청입니다.
fn named_item(
    kind: ItemKind,
    name: String,
    scope: Option<cli::ScopeArg>,
    device: Option<String>,
) -> AddItem {
    AddItem {
        kind,
        name: Some(name),
        scope: scope.map(Into::into),
        path: None,
        remote: None,
        command: None,
        source: None,
        device,
        allow: None,
        no_wait: None,
    }
}

// 조사가 읽는 홈 폴더와 환경 변수 값입니다. 환경 변수는 여기서만 읽습니다.
fn survey_env(home: &std::path::Path) -> SurveyEnv<'_> {
    SurveyEnv {
        home,
        claude_env: std::env::var_os("CLAUDE_CONFIG_DIR"),
        codex_env: std::env::var_os("CODEX_HOME"),
        path_env: std::env::var_os("PATH"),
    }
}

// 등록한 장비 하나의 JSON 줄입니다. ssh 별칭이 없으면 그 칸을 넣지 않고, 항목 수는 0이어도 넣습니다.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceRow<'a> {
    name: &'a str,
    kind: model::DeviceKind,
    scope: model::Scope,
    is_this: bool,
    projects: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ssh: Option<&'a str>,
    items: u32,
}

// 등록한 항목 하나의 JSON 줄입니다. 값이 없는 칸은 넣지 않습니다.
#[derive(serde::Serialize)]
struct ItemRow<'a> {
    // 그 항목이 있는 장비입니다. (Config::item_device) 장비가 정해지지 않은 항목에는 칸이 없습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    device: Option<&'a str>,
    kind: ItemKind,
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<model::Scope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<&'a str>,
    // 프로그램에 적힌 업데이트 방식의 값입니다. 프로그램 줄에만 있습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    update: Option<Opinion>,
    // 보이는 업데이트 방식의 글입니다(mode::mode_text). 프로그램 줄에만 있고, 화면 서버의 ItemView.updateText와 같습니다.
    #[serde(rename = "updateText", skip_serializing_if = "Option::is_none")]
    update_text: Option<String>,
    // 봇이 72시간을 기다리지 않는 프로그램이면 true입니다(ItemConfig::skips_wait). 그런 프로그램 줄에만 있습니다.
    #[serde(rename = "noWait", skip_serializing_if = "Option::is_none")]
    no_wait: Option<bool>,
    // 올려도 됨인데 장비 탓에 올리지 않는 까닭입니다(item_unfit). 그런 프로그램 줄에만 있습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    unfit: Option<report::NoUpdateReason>,
    skills: u32,
}

// 올려도 됨인 프로그램 항목을 그 장비 탓에 올리지 않으면 그 까닭입니다(update::target::refuse_device).
// 올려도 됨이 아닌 항목, 장비를 정할 수 없거나 등록하지 않은 장비의 항목은 None입니다. 설정만 보고 장비에 닿지 않습니다.
fn item_unfit(cfg: &Config, item: &ItemConfig) -> Option<update::line::Skip> {
    if item.kind != ItemKind::Program || item.opinion() != Opinion::Allow {
        return None;
    }
    let name = cfg.item_device(item)?;
    let device = cfg.devices.iter().find(|device| device.name == name)?;
    update::target::refuse_device(cfg, device)
}

// 등록한 항목을 한 줄씩 보여 줍니다: 장비(정해지지 않았으면 "—"), 종류, 이름, 구분(프로그램에는 구분이 없어 언제나 "—"),
// 도구는 폴더·(origin이 아니면) 원격 이름·딸린 스킬 수, 프로그램은 (적었으면) 명령과 읽는 곳, 그리고 업데이트 방식의 글
// (mode::mode_text. `자동 업데이트`나 `안내만 (<까닭>)` 꼴이고 칸 이름은 붙이지 않습니다). 기다리지 않음을 켠 프로그램에는 그 뒤에 `기다리지 않음` 칸이 하나 더 있습니다.
// 글 줄은 이 장비의 항목이 먼저이고, --device를 주면 그 장비의 항목만 보입니다.
// JSON은 설정 순서의 [{device?, kind, name, scope?, path?, remote?, command?, source?, update?, updateText?, noWait?, unfit?, skills}]이고, 프로그램 줄에는 scope가 없고
// update("allow", "notify", "never")와 updateText(글 줄에 보이는 것과 같은 글)가 있으며, 기다리지 않음을 켠 줄에만 noWait(true)가, 올려도 됨인데 장비 탓에 올리지 않는 줄에만 unfit("company-server", "company-alias", "no-alias")이 있습니다.
fn item_list(
    cfg: &Config,
    home: &std::path::Path,
    device: Option<&str>,
    json: bool,
) -> anyhow::Result<()> {
    // 빈 글이나 공백뿐인 글은 적지 않은 것(모든 장비)입니다. 등록하지 않은 장비는 아무것도 찍기 전에 거절합니다.
    let only = match device.map(str::trim).filter(|d| !d.is_empty()) {
        Some(wanted) => manage::target_device(cfg, Some(wanted))?,
        None => None,
    };
    let mut items: Vec<&ItemConfig> = cfg
        .items
        .iter()
        .filter(|item| {
            only.as_deref()
                .is_none_or(|only| cfg.item_device(item) == Some(only))
        })
        .collect();
    let skills = survey::linked_skill_counts(cfg, &survey_env(home));
    // 수는 도구 이름으로 찾지만 스킬 폴더의 링크는 이 장비의 것입니다. 그래서 이 장비의 도구에만 붙이고,
    // 다른 장비에 남은 같은 이름의 도구는 0입니다.
    let skills_of = |item: &ItemConfig| {
        if item.kind == ItemKind::Tool && cfg.is_local_item(item) {
            skills.get(&item.name).copied().unwrap_or(0)
        } else {
            0
        }
    };
    // 프로그램은 그 항목이 있는 장비의 구분을 따를 뿐 제 구분이 없으므로 보여 주지 않습니다(API의 ItemView와 같습니다).
    let scope_of = |item: &ItemConfig| {
        if item.kind == ItemKind::Program {
            None
        } else {
            cfg.item_scope(item)
        }
    };
    if json {
        let rows: Vec<ItemRow> = items
            .iter()
            .map(|item| ItemRow {
                device: cfg.item_device(item),
                kind: item.kind,
                name: &item.name,
                scope: scope_of(item),
                path: item.path.as_deref(),
                remote: item.remote.as_deref(),
                command: item.command.as_deref(),
                source: item.source.as_deref(),
                update: (item.kind == ItemKind::Program).then(|| item.opinion()),
                update_text: mode::mode_text(cfg, item),
                no_wait: item.skips_wait().then_some(true),
                unfit: item_unfit(cfg, item)
                    .as_ref()
                    .and_then(update::able::reason_of),
                skills: skills_of(item),
            })
            .collect();
        return print_json(&rows);
    }
    // 이 장비의 항목을 앞으로 모읍니다. 안정 정렬이라 그 안과 나머지는 설정 순서 그대로입니다.
    items.sort_by_key(|item| !cfg.is_local_item(item));
    for item in items {
        let scope = scope_of(item).map_or("—", |s| config::scope_ko(&s));
        let mut cells = vec![
            cfg.item_device(item).unwrap_or("—").to_string(),
            item.kind.ko().to_string(),
            item.name.clone(),
            scope.to_string(),
        ];
        if let Some(path) = &item.path {
            cells.push(path.clone());
        }
        if item.kind == ItemKind::Tool && item.remote_name() != "origin" {
            cells.push(format!("원격 {}", item.remote_name()));
        }
        let count = skills_of(item);
        if count > 0 {
            cells.push(format!("스킬 {count}개"));
        }
        if let Some(command) = &item.command {
            cells.push(format!("명령 {command}"));
        }
        if let Some(source) = &item.source {
            cells.push(source.clone());
        }
        if let Some(text) = mode::mode_text(cfg, item) {
            cells.push(text);
        }
        if item.skips_wait() {
            cells.push("기다리지 않음".to_string());
        }
        print_row(&cells);
    }
    Ok(())
}

fn group_ko(group: CandidateGroup) -> &'static str {
    match group {
        CandidateGroup::Upgradable => "올릴 수 있음",
        CandidateGroup::NoRemote => "원격이 없음",
        CandidateGroup::NotTarget => "대상 아님",
    }
}

// 이 장비를 조사해 등록할 만한 항목을 보여 줍니다. 숨긴 후보는 hidden일 때만 보입니다(숨김 표시와 함께).
// 찾을 수 없는 폴더와 조사의 경고는 stderr에 씁니다. 네트워크를 쓰지 않고 아무것도 쓰지 않습니다.
fn item_suggest(
    cfg: &Config,
    home: &std::path::Path,
    json: bool,
    hidden: bool,
) -> anyhow::Result<()> {
    let mut found = survey::survey(cfg, &survey_env(home));
    if !hidden {
        found.candidates.retain(|c| !c.hidden);
    }
    for root in &found.missing_roots {
        eprintln!("폴더를 찾을 수 없습니다: {root}");
    }
    for warning in &found.warnings {
        eprintln!("{warning}");
    }
    if json {
        return print_json(&found);
    }
    for c in &found.candidates {
        let mut cells = vec![
            group_ko(c.group).to_string(),
            c.kind.ko().to_string(),
            c.name.clone(),
        ];
        if c.kind == ItemKind::Tool {
            cells.push(c.path.clone().unwrap_or_default());
            cells.push(c.remote.as_deref().unwrap_or("원격 없음").to_string());
            // origin이 아닌 원격과 견주는 후보는 그 이름을 보입니다. (등록할 때 --remote로 적을 이름)
            if let Some(name) = c.remote_name.as_deref().filter(|name| *name != "origin") {
                cells.push(format!("원격 {name}"));
            }
        }
        if let Some(scope) = &c.scope {
            cells.push(format!("구분 {}", config::scope_ko(scope)));
        }
        if c.skills > 0 {
            cells.push(format!("스킬 {}개", c.skills));
        }
        if let Some(note) = &c.note {
            cells.push(note.clone());
        }
        if let Some(reason) = &c.cannot_register {
            cells.push(format!("등록할 수 없음: {reason}"));
        }
        if c.hidden {
            cells.push("숨김".to_string());
        }
        print_row(&cells);
    }
    Ok(())
}

// 넘길 곳 명령입니다. 목록은 설정 검사에 걸려도 보여 줍니다. (검사하지 않습니다)
fn cmd_handoff(cmd: HandoffCmd) -> anyhow::Result<()> {
    let cfg = read_config()?;
    let cfg_path = paths::config_file();
    match cmd {
        HandoffCmd::List { json } => {
            if json {
                let names: Vec<&str> = cfg.handoffs.iter().map(|h| h.name.as_str()).collect();
                return print_json(&names);
            }
            for handoff in &cfg.handoffs {
                print_row(std::slice::from_ref(&handoff.name));
            }
            Ok(())
        }
        HandoffCmd::Add { name } => manage::add_handoff(&cfg_path, &name),
        HandoffCmd::Remove { name } => manage::remove_handoff(&cfg_path, &name),
    }
}

fn cmd_identity(cmd: IdentityCmd) -> anyhow::Result<()> {
    let cfg = read_config()?;
    let cfg_path = paths::config_file();
    match cmd {
        IdentityCmd::List { json } => {
            let logins = &cfg.identity.personal_github_logins;
            if json {
                return print_json(logins);
            }
            for login in logins {
                println!("{login}");
            }
            Ok(())
        }
        IdentityCmd::Add { login } => manage::add_login(&cfg_path, &login),
        IdentityCmd::Remove { login } => manage::remove_login(&cfg_path, &login),
    }
}

fn heading(file: ReportFile) -> &'static str {
    match file {
        ReportFile::Personal => "== 개인 (personal.json) ==",
        ReportFile::Local => "== 회사 (local.json) ==",
    }
}

// 보고서마다 제목과 본문을 찍고, 사이에 빈 줄을 둡니다. now는 받아 온 지 며칠인지와 장비 줄의 때를 셀 때 씁니다.
fn print_text(reports: &[&Report], now: DateTime<Utc>) {
    for (i, report) in reports.iter().enumerate() {
        if i > 0 {
            println!();
        }
        println!("{}", heading(report.file));
        println!("{}", output::render_text(report, now));
    }
}

// 글 목록(project list·suggest, item list·suggest, device list)의 한 줄을 찍습니다. 칸마다 cell을 거치고 칸 사이에는 탭을 둡니다.
// 칸의 값은 손으로 적은 설정이나 이 장비의 폴더 이름에서 옵니다. 그대로 찍으면 값 안의 줄바꿈과 탭이 실제로는 없는 줄과 칸을 만듭니다.
fn print_row(cells: &[String]) {
    let cells: Vec<String> = cells.iter().map(|text| cell(text)).collect();
    println!("{}", cells.join("\t"));
}

// 글 목록의 칸 하나입니다. 제어 문자(char::is_control: 탭, 줄바꿈, ESC 같은 것)만 char::escape_default로 풀어 씁니다.
// (`\t`, `\n`, `\u{1b}`) 다른 문자는 그대로입니다(한글, 따옴표, 역슬래시도). JSON 출력은 이 함수를 거치지 않습니다.
fn cell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

// 값 하나를 JSON 한 줄로 찍습니다. (T: Serialize — JSON으로 바꿀 수 있는 타입이면 됩니다)
fn print_json<T: serde::Serialize>(value: &T) -> anyhow::Result<()> {
    let text = serde_json::to_string(value).context("JSON으로 바꿀 수 없습니다")?;
    println!("{text}");
    Ok(())
}

// {"personal": …, "local": …} 한 덩어리로 찍습니다. 없는 보고서는 null입니다.
fn print_json_pair(personal: Option<&Report>, local: Option<&Report>) -> anyhow::Result<()> {
    print_json(&serde_json::json!({ "personal": personal, "local": local }))
}
