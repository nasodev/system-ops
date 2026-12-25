// 정해진 시각에 도는 에이전트가 쓰는 명령(system-ops agent …)입니다.

pub mod allow;
pub mod fixes;
pub mod fresh;
pub mod give;
pub mod guard;
pub mod handoffs;
pub mod init;
pub mod list;
pub mod log;
pub mod meaning;
pub mod model;
pub mod notice;
pub mod prompt;
pub mod quiet;
pub mod rows;
pub mod state;
pub mod told;
pub mod wake;

use std::io::Read;

use crate::cli::AgentCmd;

// 명령을 돌려 찍고 종료 코드를 돌려줍니다. 패닉이면 표준 출력은 빈 채이고 표준 오류는 훅이 쓴 한 줄뿐이며,
// 종료 코드는 검사(guard)가 2(막는 쪽), 나머지가 1입니다. agent wake는 패닉의 글을 agent-wake.log에 남깁니다.
pub fn run(cmd: AgentCmd) -> i32 {
    quiet::install();
    let on_panic = if matches!(cmd, AgentCmd::Guard) { 2 } else { 1 };
    let is_wake = matches!(cmd, AgentCmd::Wake);
    let done = quiet::caught(move || match cmd {
        AgentCmd::Guard => {
            // 표준 입력을 읽지 못하면 빈 입력으로 넘깁니다(그러면 input으로 거절합니다).
            let mut input = Vec::new();
            if std::io::stdin().read_to_end(&mut input).is_err() {
                input.clear();
            }
            guard::guard(
                &input,
                allow::current_exe().as_deref(),
                &crate::paths::data_dir(),
                chrono::Utc::now(),
                &mut std::io::stdout(),
                &mut std::io::stderr(),
            )
        }
        AgentCmd::Init { bot } => {
            let (home, config_dir, data_dir, exe) = (
                crate::paths::home_dir(),
                crate::paths::config_dir(),
                crate::paths::data_dir(),
                allow::current_exe(),
            );
            let places = init::Places {
                home: &home,
                config_dir: &config_dir,
                data_dir: &data_dir,
                exe: exe.as_deref(),
            };
            match init::init(&bot, &places) {
                Ok(done) => {
                    for line in init::done_lines(&done) {
                        println!("{line}");
                    }
                    0
                }
                Err(refused) => {
                    eprintln!("오류: {refused}");
                    1
                }
            }
        }
        AgentCmd::Prompt => prompt::run(
            allow::current_exe().as_deref(),
            &mut std::io::stdout(),
            &mut std::io::stderr(),
        ),
        AgentCmd::Wake => wake::run(),
        AgentCmd::List { json } => give::run(json),
        AgentCmd::Told => told::run(),
        AgentCmd::Fixes { json } => fixes::run(json),
        AgentCmd::Handoffs { json } => handoffs::run(json),
    });
    match done {
        Ok(code) => code,
        Err(text) => {
            // 표준 오류의 한 줄은 훅이 이미 썼습니다. 패닉의 글은 기록에만 남깁니다(쓰지 못하면 넘어갑니다).
            // HOME이 없으면 데이터 폴더를 정하다 다시 패닉하므로 그것도 받아 내어 종료 코드를 지킵니다.
            // quiet::caught는 시험의 패닉 스위치를 다시 당기므로 쓰지 않습니다.
            if is_wake {
                let _ = std::panic::catch_unwind(|| {
                    log::append(
                        &crate::paths::data_dir(),
                        log::WAKE_LOG,
                        chrono::Utc::now(),
                        &text,
                    )
                });
            }
            on_panic
        }
    }
}
