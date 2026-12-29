// 예약 명령(system-ops schedule)을 진짜 실행 파일로 돌려 보는 시험입니다. 환경은 common::hermetic_env가 줍니다(임시 홈).
// 시험이 띄우는 실행 파일은 디버그 빌드라 launchctl에 닿기 전에 끝납니다. 실제로 켜는 길은 src/schedule.rs의 단위 시험이 봅니다.
mod common;
use common::TestEnv;
use std::process::Command;

// hermetic_env를 입힌 system-ops 명령입니다. 이 파일의 시험은 이것만 씁니다.
fn cmd(e: &TestEnv) -> Command {
    let mut cmd = Command::new(assert_cmd::cargo::cargo_bin("system-ops"));
    e.hermetic_env(&mut cmd);
    cmd
}

// 도움말의 글입니다. 줄이 어디서 꺾이든 견줄 수 있게 공백을 하나로 모읍니다.
fn help_of(e: &TestEnv, args: &[&str]) -> String {
    let o = cmd(e).args(args).output().unwrap();
    let text = String::from_utf8(o.stdout).unwrap();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn schedule_refuses_odd_arguments_before_anything() {
    let e = TestEnv::new();
    for args in [
        vec!["schedule"],
        vec!["schedule", "on", "--at", "25:00"],
        vec!["schedule", "on", "--at", "6:00"],
        vec!["schedule", "demo"],
    ] {
        let o = cmd(&e).args(&args).output().unwrap();
        assert_eq!((o.status.code(), o.stdout.len()), (Some(2), 0), "{args:?}");
    }
    assert!(!e.path("home/Library").exists());
}

#[test]
fn schedule_help_names_the_four_commands() {
    let e = TestEnv::new();
    let help = help_of(&e, &["schedule", "--help"]);
    for words in [
        "on 날마다 그 시각에 check --unattended를 돌리도록 launchd에 등록합니다",
        "run 예약한 점검을 지금 한 번",
        "status 켜져 있는지, 시각",
        "off 예약을 지웁니다",
    ] {
        assert!(help.contains(words), "{words}: {help}");
    }
    assert!(help_of(&e, &["schedule", "on", "--help"]).contains("[default: 06:00]"));
}

// 시험이 띄운 실행 파일은 진짜 launchctl에 닿기 전에 끝납니다.
#[test]
fn a_test_run_never_reaches_launchctl() {
    let e = TestEnv::new();
    let want = if cfg!(target_os = "macos") {
        "오류: launchctl을 부르지 못했습니다: 시험에서는 launchctl을 부르지 않습니다\n"
    } else {
        "오류: schedule은 macOS에서만 쓸 수 있습니다\n"
    };
    let o = cmd(&e).args(["schedule", "status"]).output().unwrap();
    assert_eq!(
        (
            o.status.code(),
            String::from_utf8(o.stderr).unwrap().as_str()
        ),
        (Some(1), want)
    );
}
