// 정해진 시각에 도는 에이전트가 쓰는 명령(system-ops agent …)입니다.

pub mod did;
pub mod fixes;
pub mod fresh;
pub mod give;
pub mod guard;
pub mod handoffs;
pub mod hands;
pub mod init;
pub mod items;
pub mod list;
pub mod log;
pub mod meaning;
pub mod model;
pub mod notice;
pub mod orders;
pub mod prompt;
pub mod quiet;
pub mod rows;
pub mod runs;
pub mod state;
pub mod told;
pub mod unattended;
pub mod wake;

use std::io::{Read, Write};
use std::path::Path;

use crate::cli::{AgentCmd, ItemKindArg};

// 명령을 돌려 찍고 종료 코드를 돌려줍니다. 패닉이면 표준 출력은 빈 채이고 표준 오류는 패닉 훅이 쓴 한 줄뿐이며,
// 종료 코드는 조회 봇의 실행 전 검사(guard)가 2(막는 쪽), 나머지가 1입니다. agent wake는 패닉의 글을 agent-wake.log에 남깁니다.
pub fn run(cmd: AgentCmd) -> i32 {
    quiet::install();
    let on_panic = if matches!(cmd, AgentCmd::Guard) { 2 } else { 1 };
    let is_wake = matches!(cmd, AgentCmd::Wake);
    let done = quiet::caught(move || match cmd {
        AgentCmd::Guard => {
            // 표준 입력을 끝까지 읽지 못하면 빈 입력으로 넘깁니다(그러면 거절합니다).
            let mut input = Vec::new();
            if std::io::stdin().read_to_end(&mut input).is_err() {
                input.clear();
            }
            guard::guard(
                &input,
                prompt::current_exe().as_deref(),
                &crate::paths::data_dir(),
                chrono::Utc::now(),
                &mut std::io::stdout(),
                &mut std::io::stderr(),
            )
        }
        AgentCmd::Init { role, bot } => run_init(role.map(Into::into), &bot),
        AgentCmd::Prompt { role } => prompt::run(
            role.map(Into::into),
            prompt::current_exe().as_deref(),
            &mut std::io::stdout(),
            &mut std::io::stderr(),
        ),
        AgentCmd::Wake => wake::run(),
        AgentCmd::List { json } => give::run(json),
        AgentCmd::Told => told::run(),
        AgentCmd::Did {
            kind,
            name,
            device,
            from,
            to,
            result,
        } => did::run(&did::Said {
            program: matches!(kind, ItemKindArg::Program),
            name,
            device,
            from,
            to,
            result: result.into(),
        }),
        AgentCmd::Order {
            kind,
            name,
            device,
            to,
            why,
        } => orders::run_order(&orders::Asked {
            program: matches!(kind, ItemKindArg::Program),
            name,
            device,
            to,
            why: why.into(),
        }),
        AgentCmd::Orders { json } => orders::run_orders(json),
        AgentCmd::Fixes { json } => fixes::run(json),
        AgentCmd::Handoffs { json } => handoffs::run(json),
    });
    match done {
        Ok(code) => code,
        Err(text) => {
            if is_wake {
                keep_panic(log::WAKE_LOG, &text);
            }
            on_panic
        }
    }
}

// 사람 없이 도는 점검(check --unattended)을 돌리고 종료 코드를 돌려줍니다. 패닉이면 표준 오류는 패닉 훅이 쓴 한 줄뿐이고,
// 글은 unattended.log에 남기며, 종료 코드는 1입니다.
pub fn check_alone() -> i32 {
    quiet::install();
    quiet::caught(unattended::run).unwrap_or_else(|text| {
        keep_panic(unattended::LOG, &text);
        1
    })
}

// 표준 오류의 한 줄은 훅이 이미 썼습니다. 패닉의 글은 그 기록에만 남깁니다(쓰지 못하면 넘어갑니다).
// HOME이 없으면 데이터 폴더를 정하다 다시 패닉하므로 그것도 받아 내어 종료 코드를 지킵니다.
// quiet::caught는 시험의 패닉 스위치를 다시 당기므로 쓰지 않습니다.
fn keep_panic(file: &str, text: &str) {
    let _ = std::panic::catch_unwind(|| {
        log::append(&crate::paths::data_dir(), file, chrono::Utc::now(), text)
    });
}

// 진짜 폴더로 봇 폴더의 설정을 쓰고 두 줄을 찍습니다. 종료 코드: 0 썼거나 이미 같음, 1 거절이나 쓰지 못함, 2 역할이 없음.
fn run_init(role: Option<init::Role>, bot: &Path) -> i32 {
    let mut err = std::io::stderr();
    let Some(role) = role else {
        let _ = writeln!(err, "오류: {}", init::NO_ROLE);
        return 2;
    };
    let exe = prompt::current_exe();
    let places = init::Places {
        home: &crate::paths::home_dir(),
        config_dir: &crate::paths::config_dir(),
        data_dir: &crate::paths::data_dir(),
        exe: exe.as_deref(),
    };
    match init::init(role, bot, &places) {
        Ok(done) => {
            for line in init::done_lines(role, &done) {
                let _ = writeln!(std::io::stdout(), "{line}");
            }
            0
        }
        Err(refused) => {
            let _ = writeln!(err, "오류: {refused}");
            1
        }
    }
}
