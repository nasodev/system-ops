// 사람 없이 도는 점검(system-ops check --unattended)을 진짜 실행 파일로 돌려 보는 시험입니다. 환경은 common::hermetic_env가 줍니다
// (오프라인, 임시 홈과 설정·데이터 폴더).
mod common;
use chrono::{DateTime, Utc};
use common::TestEnv;
use serde_json::json;
use std::process::{Command, Output};

// 조회 주소를 모두 닫힌 포트로 돌린 설정 앞부분입니다(tests/cli_agent.rs의 CLOSED_SOURCES와 같은 글).
const CLOSED_SOURCES: &str = "[sources]\nosv = \"http://127.0.0.1:9\"\n\
     endoflife = \"http://127.0.0.1:9\"\nkev = \"http://127.0.0.1:9/kev.json\"\n\
     epss = \"http://127.0.0.1:9/epss\"\nnpm = \"http://127.0.0.1:9\"\n\
     pypi = \"http://127.0.0.1:9\"\npackagist = \"http://127.0.0.1:9\"\n\
     github_api = \"http://127.0.0.1:9\"\n";

// 닫힌 조회 주소와 장비 demo-mac 하나의 설정을 쓰고, demo-mac을 이 기계에 묶은 이 장비로 둔 환경입니다.
fn bound_env() -> TestEnv {
    let e = TestEnv::new();
    std::fs::write(
        e.path("config/config.toml"),
        format!(
            "config_version = 1\n\n{CLOSED_SOURCES}\n[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"personal\"\n"
        ),
    )
    .unwrap();
    e.bind_this_device("demo-mac");
    e
}

// hermetic_env를 입히고 누가 띄웠는지의 변수를 지운 system-ops 명령입니다.
fn command(e: &TestEnv) -> Command {
    let mut cmd = Command::new(assert_cmd::cargo::cargo_bin("system-ops"));
    e.hermetic_env(&mut cmd);
    cmd.env_remove("SYSTEM_OPS_SCHEDULED");
    cmd
}

// `check --unattended`까지 넣은 명령입니다.
fn check_cmd(e: &TestEnv) -> Command {
    let mut cmd = command(e);
    cmd.args(["check", "--unattended"]);
    cmd
}

// (종료 코드, 표준 출력, 표준 오류)
fn triple(o: Output) -> (Option<i32>, String, String) {
    (
        o.status.code(),
        String::from_utf8(o.stdout).unwrap(),
        String::from_utf8(o.stderr).unwrap(),
    )
}

// 데이터 폴더의 기록(unattended.json)입니다.
fn record(e: &TestEnv) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(e.data().join("unattended.json")).unwrap()).unwrap()
}

// 데이터 폴더의 상태 파일(agent.json)입니다.
fn state_json(e: &TestEnv) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(e.data().join("agent.json")).unwrap()).unwrap()
}

// 도움말의 글입니다. 줄이 어디서 꺾이든 견줄 수 있게 공백을 하나로 모읍니다.
fn help_of(e: &TestEnv, args: &[&str]) -> String {
    let (_, text, _) = triple(command(e).args(args).output().unwrap());
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn check_unattended_prints_one_line_and_records_who_started_it() {
    for (value, mine, other) in [
        (None, "hand", "schedule"),
        (Some("1"), "schedule", "hand"),
        (Some("yes"), "hand", "schedule"),
    ] {
        let e = bound_env();
        let mut cmd = check_cmd(&e);
        if let Some(value) = value {
            cmd.env("SYSTEM_OPS_SCHEDULED", value);
        }
        assert_eq!(
            triple(cmd.output().unwrap()),
            (Some(0), "점검을 마쳤습니다\n".into(), String::new())
        );
        let runs = record(&e);
        assert_eq!(
            (
                &runs[mine]["end"],
                &runs[mine]["offline"],
                &runs[mine]["used"]
            ),
            (&json!("good"), &json!(true), &json!(false))
        );
        assert!(runs[other].is_null());
    }
}

#[test]
fn check_unattended_takes_no_other_option() {
    let e = bound_env();
    for more in [
        vec!["--project", "demo-blog"],
        vec!["--json"],
        vec!["--offline"],
    ] {
        let o = check_cmd(&e).args(&more).output().unwrap();
        assert_eq!(o.status.code(), Some(2), "{more:?}");
        assert!(o.stdout.is_empty());
    }
    assert_eq!(std::fs::read_dir(e.data()).unwrap().count(), 0); // 아무것도 하지 않았습니다
}

#[test]
fn check_unattended_without_a_marker_is_1() {
    let e = bound_env();
    std::fs::remove_file(e.path("config/this-device")).unwrap();
    assert_eq!(
        triple(check_cmd(&e).output().unwrap()),
        (
            Some(1),
            String::new(),
            "점검하지 못했습니다: 이 장비 표시가 맞지 않습니다 (자세한 것은 데이터 폴더의 unattended.log)\n"
                .into()
        )
    );
    assert!(!e.data().join("reports").exists());
}

#[test]
fn a_panic_in_check_unattended_logs_its_text_and_exits_1() {
    let e = bound_env();
    let o = check_cmd(&e)
        .env("SYSTEM_OPS_TEST_PANIC", "1")
        .output()
        .unwrap();
    assert_eq!(
        triple(o),
        (
            Some(1),
            String::new(),
            "system-ops가 뜻밖에 끝났습니다\n".into()
        )
    );
    let log = std::fs::read_to_string(e.data().join("unattended.log")).unwrap();
    assert!(log.contains("system-ops-demo-panic"), "{log}");
}

// 초 단위의 시계에 기대지 않으려고 기록의 때를 1시간 앞으로 옮긴 뒤 깨웁니다. 조회 주소는 닫힌 포트입니다.
#[test]
fn agent_wake_uses_a_hand_run_once_and_then_checks_itself() {
    let e = bound_env();
    let online = |args: &[&str]| {
        triple(
            command(&e)
                .env_remove("SYSTEM_OPS_OFFLINE")
                .args(args)
                .output()
                .unwrap(),
        )
    };
    assert_eq!(online(&["check", "--unattended"]).0, Some(0));
    let mut runs = record(&e);
    assert_eq!(runs["hand"]["offline"], json!(false));
    let ended: DateTime<Utc> = serde_json::from_value(runs["hand"]["ended"].clone()).unwrap();
    let earlier = ended - chrono::Duration::hours(1);
    runs["hand"]["started"] = json!(earlier);
    runs["hand"]["ended"] = json!(earlier);
    std::fs::write(e.data().join("unattended.json"), runs.to_string()).unwrap();
    // 그 점검이 남긴 보고서의 때도 함께 옮깁니다. 그대로 두면 점검 뒤에 바뀐 보고서가 됩니다.
    for name in ["personal.json", "local.json"] {
        let path = e.data().join("reports").join(name);
        let mut report: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        report["generatedAt"] = json!(earlier);
        std::fs::write(&path, report.to_string()).unwrap();
    }

    assert_eq!(online(&["agent", "wake"]).0, Some(0));
    let last = |e: &TestEnv| -> DateTime<Utc> {
        serde_json::from_value(state_json(e)["lastGoodCheck"].clone()).unwrap()
    };
    assert_eq!(last(&e), earlier);
    assert_eq!(record(&e)["hand"]["used"], json!(true));

    online(&["agent", "wake"]);
    assert!(last(&e) >= ended); // 스스로 점검했습니다
}

#[test]
fn check_help_names_the_unattended_run() {
    let e = TestEnv::new();
    let help = help_of(&e, &["check", "--help"]);
    assert!(
        help.contains("사람 없이 돌립니다: 깨끗한 복사본을 맞추고 점검합니다. 경고와 자세한 오류 글은 데이터 폴더의 unattended.log에만 남깁니다"),
        "{help}"
    );
}
