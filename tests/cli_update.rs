// update 명령을 진짜 실행 파일로 돌려 보는 시험입니다. 명령은 모두 common::UpdateRig::cmd로 짓습니다.
// 홈은 임시 폴더이고, 올리는 것은 그 홈의 가짜 Claude뿐입니다. 조회는 mockito나 닫힌 포트로만 가고, ssh는 가짜입니다.

mod common;

use common::{UpdateRig, online};
use std::path::Path;
use std::process::Output;

fn run(rig: &UpdateRig, args: &[&str]) -> Output {
    rig.cmd().args(args).output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn err(o: &Output) -> String {
    String::from_utf8(o.stderr.clone()).unwrap()
}

// 50ms마다 600번까지. 넘으면 panic
fn wait_until(done: impl Fn() -> bool) {
    for _ in 0..600 {
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("기다리던 일이 일어나지 않았습니다");
}

fn route(rig: &UpdateRig) -> String {
    rig.log()[0].split(' ').nth(4).unwrap().to_string()
}

// tests 아래 모든 .rs의 (tests에서 본 길, 글)
fn rs_files() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut found = Vec::new();
    let mut folders = vec![root.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let name = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            found.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
    found.sort();
    assert!(
        found.iter().any(|(name, _)| name == "common/mod.rs"),
        "{:?}",
        found.iter().map(|(name, _)| name).collect::<Vec<_>>()
    );
    found
}

#[test]
fn update_needs_exactly_one_of_the_two_forms() {
    let rig = UpdateRig::new();
    for args in [
        &[][..],
        &["program", "demo", "--allowed"],
        &["program"],
        &["--allowed", "demo"],
        &["--version", "1.2.3"],
        &["--yes"],
    ] {
        assert_eq!(
            run(&rig, &[&["update"][..], args].concat()).status.code(),
            Some(2),
            "{args:?}"
        );
    }
    assert!(rig.args().is_empty());
}

// 표준 출력이 터미널이 아닐 때의 뜻밖의 끝은 한 줄뿐이다(9단계 설계 6.2, 가74). 시험이 띄운 실행 파일의 표준 출력은 파이프다.
#[test]
fn a_panic_in_update_off_a_terminal_prints_the_one_line() {
    let rig = UpdateRig::new();
    let o = rig
        .cmd()
        .args(["update", "--allowed"])
        .env("SYSTEM_OPS_TEST_PANIC", "1")
        .output()
        .unwrap();
    // 패닉의 글과 경로가 없다
    assert_eq!(
        (o.status.code(), out(&o), err(&o)),
        (
            Some(101),
            String::new(),
            "system-ops가 뜻밖에 끝났습니다\n".to_string()
        )
    );
    assert!(rig.args().is_empty() && rig.ssh_calls() == 0);
}

// 도움말이 고친 동작(읽을 수 없는 장비의 올려도 됨 항목은 접속하지 않고 올리지 않음 줄로 알림)을 말한다. 설계 6.1.
#[test]
fn update_help_says_what_happens_on_devices_it_cannot_read() {
    let rig = UpdateRig::new();
    let o = run(&rig, &["update", "--help"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let help = out(&o);
    assert!(help.contains("읽을 수 있는 다른 장비 모두"), "{help}");
    assert!(
        help.contains(
            "읽을 수 없는 장비의 올려도 됨 항목은 접속하지 않고 올리지 않음 줄로 알립니다"
        ),
        "{help}"
    );
    assert!(rig.args().is_empty());
}

#[test]
fn offline_ends_with_1_before_touching_anything() {
    let rig = UpdateRig::new();
    let flag = run(&rig, &["update", "--allowed", "--offline"]);
    let var = rig
        .cmd()
        .args(["update", "--allowed"])
        .env("SYSTEM_OPS_OFFLINE", "1")
        .output()
        .unwrap();
    for o in [flag, var] {
        assert_eq!(
            (o.status.code(), out(&o), err(&o)),
            (
                Some(1),
                String::new(),
                "오류: 오프라인에서는 올리지 않습니다\n".to_string()
            )
        );
    }
    assert!(rig.args().is_empty());
}

#[test]
fn an_unreadable_marker_ends_with_1_and_no_first_line() {
    let rig = UpdateRig::new();
    let marker = rig.env.path("config/this-device");
    std::fs::remove_file(&marker).unwrap();
    std::fs::create_dir(&marker).unwrap();
    for args in [
        &["update", "--allowed"][..],
        &["update", "program", "claude"],
        &["update", "--allowed", "--dry-run"],
    ] {
        let o = run(&rig, args);
        assert_eq!(
            (o.status.code(), out(&o), err(&o)),
            (
                Some(1),
                String::new(),
                "오류: 이 장비 표시 파일을 읽지 못했습니다\n".to_string()
            ),
            "{args:?}"
        );
    }
    assert!(rig.args().is_empty() && rig.ssh_calls() == 0);
}

// 끝난 꼴(종료 코드, 표준 출력, 표준 오류)
fn ended(o: &Output) -> (Option<i32>, String, String) {
    (o.status.code(), out(o), err(o))
}

// 그 글로 거절된 끝
fn refused(text: &str) -> (Option<i32>, String, String) {
    (Some(1), String::new(), format!("오류: {text}\n"))
}

// 가짜 프로그램도 가짜 ssh도 불리지 않았는가
fn untouched(rig: &UpdateRig) -> bool {
    rig.args().is_empty() && rig.ssh_calls() == 0
}

#[test]
fn the_update_rig_starts_bound() {
    let (rig, _server) = online();
    assert_eq!(
        std::fs::read_to_string(rig.env.path("config/this-device.bound")).unwrap(),
        common::bound_line(common::TEST_MACHINE, "demo-book")
    );
    let o = run(&rig, &["update", "--allowed", "--dry-run"]);
    assert!(
        o.status.code() == Some(0)
            && out(&o)
                .starts_with("이 장비: demo-book\ndemo-book claude: 2.1.97 → 2.1.98 올릴 것 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)\n"),
        "{}\n{}",
        out(&o),
        err(&o)
    );
}

#[test]
fn update_prints_the_fixed_text_and_exits_1_when_unbound() {
    let rig = UpdateRig::new();
    std::fs::remove_file(rig.env.path("config/this-device.bound")).unwrap();
    for args in [
        &["update", "--allowed"][..],
        &["update", "program", "claude"],
        &["update", "program", "claude", "--device", "demo-book"],
        &["update", "--allowed", "--device", "demo-corp"],
    ] {
        assert_eq!(
            ended(&run(&rig, args)),
            refused(common::UNBOUND_TEXT),
            "{args:?}"
        );
    }
    assert!(untouched(&rig));
}

#[test]
fn update_exits_1_on_a_mismatch_and_when_unverified() {
    let rig = UpdateRig::new();
    // 확인 못 함: 기계의 값을 읽지 못하는 실행(빈 값)
    let o = rig
        .cmd()
        .args(["update", "--allowed"])
        .env("SYSTEM_OPS_TEST_MACHINE", "")
        .output()
        .unwrap();
    assert_eq!(ended(&o), refused(common::UNVERIFIED_TEXT));
    // 어긋남: 다른 기계의 값으로 묶은 파일, 이 기계에서 다른 이름으로 묶은 파일
    for line in [
        common::bound_line(common::OTHER_MACHINE, "demo-book"),
        common::bound_line(common::TEST_MACHINE, "demo-corp"),
    ] {
        std::fs::write(rig.env.path("config/this-device.bound"), &line).unwrap();
        for args in [
            &["update", "--allowed"][..],
            &["update", "program", "claude"],
        ] {
            assert_eq!(
                ended(&run(&rig, args)),
                refused(common::MISMATCH_TEXT),
                "{line}{args:?}"
            );
        }
    }
    assert!(untouched(&rig));
}

#[test]
fn update_dry_run_is_refused_too() {
    let rig = UpdateRig::new();
    std::fs::remove_file(rig.env.path("config/this-device.bound")).unwrap();
    for args in [
        &["update", "--allowed", "--dry-run"][..],
        &["update", "program", "claude", "--dry-run"],
    ] {
        assert_eq!(
            ended(&run(&rig, args)),
            refused(common::UNBOUND_TEXT),
            "{args:?}"
        );
    }
    assert!(untouched(&rig));
}

#[test]
fn a_broken_bound_file_reads_as_unbound_in_the_commands() {
    let rig = UpdateRig::new();
    let good = common::bound_line(common::TEST_MACHINE, "demo-book");
    // 빈 파일, 대문자, 다른 낱말, 두 줄, 한 글자 모자람
    for broken in [
        String::new(),
        good.to_uppercase(),
        good.replace("machine ", "device "),
        format!("{good}{good}"),
        good[..good.len() - 2].to_string(),
    ] {
        std::fs::write(rig.env.path("config/this-device.bound"), &broken).unwrap();
        // 읽는 명령은 그대로 돈다: 이 장비는 demo-book이고 안내가 한 줄이다.
        let o = run(&rig, &["device", "list", "--json"]);
        let list: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
        assert_eq!(
            (
                o.status.code(),
                &list[0]["name"],
                &list[0]["isThis"],
                err(&o)
                    .lines()
                    .filter(|line| line.contains(common::UNBOUND_TEXT))
                    .count()
            ),
            (
                Some(0),
                &serde_json::json!("demo-book"),
                &serde_json::json!(true),
                1
            ),
            "{broken:?}"
        );
        assert_eq!(
            ended(&run(&rig, &["update", "--allowed"])),
            refused(common::UNBOUND_TEXT),
            "{broken:?}"
        );
    }
    assert!(untouched(&rig));
}

#[test]
fn the_first_line_names_this_device_or_none() {
    let rig = UpdateRig::new();
    assert!(
        out(&run(&rig, &["update", "--allowed", "--dry-run"])).starts_with("이 장비: demo-book\n")
    );
    std::fs::remove_file(rig.env.path("config/this-device")).unwrap();
    assert!(out(&run(&rig, &["update", "--allowed", "--dry-run"])).starts_with("이 장비: 없음\n"));
}

#[test]
fn the_first_line_writes_a_hidden_character_of_the_name_escaped() {
    let rig = UpdateRig::new();
    let named = "de\u{200b}mo-book";
    let cfg = rig.env.path("config/config.toml");
    std::fs::write(
        &cfg,
        std::fs::read_to_string(&cfg)
            .unwrap()
            .replace("\"demo-book\"", &format!("\"{named}\"")),
    )
    .unwrap();
    rig.env.bind_this_device(named);
    let o = run(&rig, &["update", "--allowed", "--dry-run"]);
    assert!(
        out(&o).starts_with("이 장비: de\\u{200b}mo-book\n") && !out(&o).contains('\u{200b}'),
        "{}\n{}",
        out(&o),
        err(&o)
    );
}

#[test]
fn direct_without_this_device_and_without_device_is_refused_with_1() {
    let rig = UpdateRig::new();
    std::fs::remove_file(rig.env.path("config/this-device")).unwrap();
    let o = run(&rig, &["update", "program", "claude"]);
    assert_eq!((o.status.code(), out(&o)), (Some(1), String::new()));
    assert_eq!(
        err(&o),
        "오류: 이 장비를 등록하지 않았습니다. 이 장비를 먼저 등록하세요. 다른 장비의 프로그램이면 --device <장비 이름>을 붙이세요\n"
    );
}

#[test]
fn a_missing_item_or_device_ends_with_1() {
    let rig = UpdateRig::new();
    let item = run(&rig, &["update", "program", "demo-x"]);
    assert!(
        item.status.code() == Some(1)
            && err(&item).starts_with("오류: 장비 항목을 찾을 수 없습니다: "),
        "{}",
        err(&item)
    );
    let device = run(
        &rig,
        &["update", "program", "claude", "--device", "demo-none"],
    );
    assert_eq!(
        (device.status.code(), err(&device)),
        (
            Some(1),
            "오류: 장비를 찾을 수 없습니다: demo-none\n".to_string()
        )
    );
}

#[test]
fn allowed_with_an_empty_device_ends_with_1_and_calls_nothing() {
    let (rig, _server) = online();
    let o = run(&rig, &["update", "--allowed", "--device", ""]);
    assert_eq!(
        (o.status.code(), out(&o), err(&o)),
        (
            Some(1),
            String::new(),
            "오류: 장비를 찾을 수 없습니다: \n".to_string()
        )
    );
    assert!(rig.args().is_empty() && rig.ssh_calls() == 0);
}

#[test]
fn a_direct_upgrade_prints_the_line_and_ends_with_0() {
    let (rig, _server) = online();
    let o = run(&rig, &["update", "program", "claude"]);
    assert_eq!(
        (o.status.code(), out(&o)),
        (
            Some(0),
            "이 장비: demo-book\ndemo-book claude: 2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)\n".to_string()
        ),
        "{}",
        err(&o)
    );
    assert!(rig.args().contains(&"install 2.1.98".to_string()));
    assert_eq!((rig.log().len(), route(&rig)), (2, "d".to_string()));
}

#[test]
fn allowed_upgrades_allow_items_and_prints_the_count_of_notify() {
    let (rig, _server) = online();
    let o = run(&rig, &["update", "--allowed"]);
    assert_eq!(
        out(&o),
        "이 장비: demo-book\ndemo-book claude: 2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)\n의견이 알리기만인 프로그램 1개는 올리지 않았습니다\n"
    );
    assert_eq!(
        (o.status.code(), route(&rig), rig.ssh_calls()),
        (Some(0), "a".to_string(), 0)
    );
}

#[test]
fn allowed_without_any_allow_item_says_so_and_calls_nothing() {
    let (rig, _server) = online();
    let cfg = rig.env.path("config/config.toml");
    std::fs::write(
        &cfg,
        std::fs::read_to_string(&cfg)
            .unwrap()
            .replace("update = \"allow\"\n", ""),
    )
    .unwrap();
    let o = run(&rig, &["update", "--allowed"]);
    assert_eq!(
        out(&o),
        "이 장비: demo-book\n올려도 됨인 프로그램이 없습니다\n의견이 알리기만인 프로그램 2개는 올리지 않았습니다\n"
    );
    assert!(o.status.code() == Some(0) && rig.args().is_empty() && rig.ssh_calls() == 0);
}

#[test]
fn a_refusal_of_a_direct_item_ends_with_4_and_nothing_newer_with_0() {
    let (rig, _server) = online();
    let corp = run(
        &rig,
        &["update", "program", "node", "--device", "demo-corp"],
    );
    assert_eq!(
        (corp.status.code(), out(&corp), rig.ssh_calls()),
        (
            Some(4),
            "이 장비: demo-book\ndemo-corp node: 올리지 않음 (회사 서버)\n".to_string(),
            0
        )
    );
    let tool = run(&rig, &["update", "tool", "demo-tool"]);
    assert_eq!(
        (tool.status.code(), out(&tool)),
        (
            Some(4),
            "이 장비: demo-book\ndemo-book demo-tool: 올리지 않음 (아직 올리지 못하는 종류)\n"
                .to_string()
        )
    );
    assert_eq!(
        run(&rig, &["update", "program", "claude"]).status.code(),
        Some(0)
    ); // 2.1.98로 올림
    let again = run(&rig, &["update", "program", "claude"]);
    assert_eq!(
        (again.status.code(), out(&again)),
        (
            Some(0),
            "이 장비: demo-book\ndemo-book claude: 올리지 않음 (올릴 버전 없음)\n".to_string()
        )
    );
}

// 꼬리가 붙은 깔린 버전은 하지 못함으로 끝나고 올리는 글이 가지 않는다(나온 날은 3일 지난 2.1.98이 있다).
#[test]
fn update_refuses_an_installed_version_with_a_tail() {
    let (rig, _server) = online();
    let home = rig.env.path("home");
    let versions = home.join(".local/share/claude/versions");
    // 가짜는 제 파일 이름을 버전으로 찍는다: `2.1.97-rc.1 (Claude Code)`.
    std::fs::copy(versions.join("2.1.97"), versions.join("2.1.97-rc.1")).unwrap();
    std::fs::remove_file(home.join(".local/bin/claude")).unwrap();
    std::os::unix::fs::symlink(versions.join("2.1.97-rc.1"), home.join(".local/bin/claude"))
        .unwrap();
    let o = run(&rig, &["update", "program", "claude"]);
    assert_eq!(
        (o.status.code(), out(&o)),
        (
            Some(3),
            "이 장비: demo-book\ndemo-book claude: 하지 못함 (깔린 버전과 견줄 수 없음)\n"
                .to_string()
        ),
        "{}",
        err(&o)
    );
    assert!(
        rig.args().iter().all(|line| !line.starts_with("install")),
        "{:?}",
        rig.args()
    );
    assert!(rig.log().is_empty());
}

#[test]
fn a_failed_upgrade_ends_with_3_and_prints_no_program_text() {
    let (rig, _server) = online();
    rig.knob("fq-fail");
    let o = run(&rig, &["update", "program", "claude"]);
    assert_eq!(
        (o.status.code(), out(&o)),
        (
            Some(3),
            "이 장비: demo-book\ndemo-book claude: 실패 (종료 코드 7)\n".to_string()
        )
    );
    for text in ["demo failure text", "demo error line"] {
        assert!(!out(&o).contains(text) && !err(&o).contains(text));
    }
}

#[test]
fn dry_run_changes_nothing_and_prints_what_would_go() {
    let (rig, _server) = online();
    let o = run(&rig, &["update", "program", "claude", "--dry-run"]);
    assert_eq!(
        (o.status.code(), out(&o)),
        (
            Some(0),
            "이 장비: demo-book\ndemo-book claude: 2.1.97 → 2.1.98 올릴 것 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)\n".to_string()
        )
    );
    assert_eq!(rig.args(), ["--version"]);
    assert!(!rig.env.path("home/.local/state/system-ops").exists());
}

#[test]
fn a_config_changed_or_broken_before_sending() {
    let cases = [
        (
            "fq-cfg-break",
            "update program claude",
            "하지 못함 (설정을 다시 읽지 못함)",
            3,
        ),
        (
            "fq-cfg-remove",
            "update program claude",
            "하지 못함 (설정을 다시 읽지 못함)",
            3,
        ),
        (
            "fq-cfg-marker-dir",
            "update program claude",
            "하지 못함 (설정을 다시 읽지 못함)",
            3,
        ),
        (
            "fq-cfg-marker-gone",
            "update program claude",
            "올리지 않음 (설정이 바뀜)",
            4,
        ),
        (
            "fq-cfg-allow-off",
            "update --allowed",
            "올리지 않음 (설정이 바뀜)",
            0,
        ),
    ];
    for (knob, args, why, code) in cases {
        let (rig, _server) = online();
        rig.knob(knob);
        let o = run(&rig, &args.split(' ').collect::<Vec<_>>());
        assert!(
            out(&o).contains(&format!("demo-book claude: {why}\n")),
            "{knob}: {}",
            out(&o)
        );
        assert_eq!(o.status.code(), Some(code), "{knob}");
        assert!(
            !rig.args().iter().any(|a| a.starts_with("install")),
            "{knob}"
        );
    }
}

#[test]
fn ctrl_c_ends_the_wait_with_130_and_the_device_goes_on() {
    let (rig, _server) = online();
    rig.knob("fq-hold");
    let child = rig
        .cmd()
        .args(["update", "program", "claude"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    wait_until(|| rig.env.path("home/fq-started").exists());
    assert!(
        std::process::Command::new("/bin/kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(130));
    assert!(
        err(&o).contains("기다리기를 그만둡니다. 장비에서는 올리기가 계속 돌 수 있습니다"),
        "{}",
        err(&o)
    );
    let_the_device_finish(&rig);
}

// 막아 둔 가짜 프로그램을 풀고, 장비의 기록 두 줄과 장비의 잠금이 풀리기를 기다린다.
fn let_the_device_finish(rig: &UpdateRig) {
    std::fs::remove_file(rig.env.path("home/fq-hold")).unwrap();
    wait_until(|| rig.log().len() == 2);
    let lock = rig.env.path("home/.local/state/system-ops/lock");
    wait_until(|| {
        std::process::Command::new("/usr/bin/perl")
            .args([
                "-e",
                r#"use Fcntl ":flock"; open(F, ">>", $ARGV[0]) or exit 1; flock(F, LOCK_EX | LOCK_NB) or exit 1"#,
            ])
            .arg(&lock)
            .status()
            .unwrap()
            .success()
    });
}

// 데이터 폴더의 시도 기록을 JSON으로
fn attempts_of(rig: &UpdateRig) -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(rig.env.data().join("allowed-attempts.json")).unwrap(),
    )
    .unwrap()
}

#[test]
fn an_update_killed_midway_leaves_a_cut_attempt() {
    let (rig, _server) = online();
    rig.knob("fq-hold");
    let child = rig
        .cmd()
        .args(["update", "--allowed"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    wait_until(|| rig.env.path("home/fq-started").exists());
    // 시험이 띄운 그 프로세스에만 보낸다.
    assert!(
        std::process::Command::new("/bin/kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(child.wait_with_output().unwrap().status.code(), Some(130));
    // 끝의 낱말 없는 기록 하나가 남았다.
    let record = attempts_of(&rig);
    let one = &record["attempts"][0];
    assert_eq!(
        (
            &record["schema"],
            record["attempts"].as_array().map(Vec::len),
            &one["device"],
            &one["name"],
            &one["to"],
            one.get("end")
        ),
        (
            &serde_json::json!(1),
            Some(1),
            &serde_json::json!("demo-book"),
            &serde_json::json!("claude"),
            &serde_json::json!("2.1.98"),
            None
        )
    );
    let_the_device_finish(&rig);
}

#[test]
fn update_allowed_rests_after_a_failure() {
    let (rig, _server) = online();
    rig.knob("fq-fail");
    let first = run(&rig, &["update", "--allowed"]);
    assert!(
        first.status.code() == Some(3)
            && out(&first).contains("demo-book claude: 실패 (종료 코드 7)\n"),
        "{}\n{}",
        out(&first),
        err(&first)
    );
    // 다음에는 될 것이어도 쉰다.
    std::fs::remove_file(rig.env.path("home/fq-fail")).unwrap();
    let second = run(&rig, &["update", "--allowed"]);
    let text = out(&second);
    // 터미널이 아니므로 꼬리가 없다.
    assert_eq!(
        (second.status.code(), text.lines().nth(1)),
        (
            Some(0),
            Some("demo-book claude: 올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼)")
        ),
        "{text}{}",
        err(&second)
    );
    assert_eq!(
        (
            rig.args()
                .iter()
                .filter(|a| a.starts_with("install"))
                .count(),
            &attempts_of(&rig)["attempts"][0]["end"]
        ),
        (1, &serde_json::json!("failed"))
    );
}

// demo-book의 claude를 그 버전으로 한 시간 전에 넘긴 줄 하나를 데이터 폴더에 두고, 그 글을 돌려준다.
fn hand(rig: &UpdateRig, to: &str) -> String {
    let at = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    let text = serde_json::json!({"schema": 1, "orders": [{
        "device": "demo-book", "name": "claude", "to": to, "why": "urgent", "early": null, "at": at,
        "version": "2.1.97", "install": "claude-native", "method": "run", "daemon": false
    }]})
    .to_string();
    std::fs::write(orders_file(rig), &text).unwrap();
    text
}

fn orders_file(rig: &UpdateRig) -> std::path::PathBuf {
    rig.env.data().join("agent-orders.json")
}

// online()에 취약점 조회의 답(알려진 것 없음)을 더한다.
fn online_with_osv() -> (UpdateRig, mockito::ServerGuard) {
    let (rig, mut server) = online();
    server
        .mock("POST", "/v1/querybatch")
        .with_body(r#"{"results":[{}]}"#)
        .create();
    let cfg = rig.env.path("config/config.toml");
    let text = std::fs::read_to_string(&cfg).unwrap();
    let line = "osv = \"http://127.0.0.1:9\"";
    assert!(text.contains(line), "osv 줄이 없습니다");
    std::fs::write(
        &cfg,
        text.replace(line, &format!("osv = \"{}\"", server.url())),
    )
    .unwrap();
    (rig, server)
}

// 버전을 적은 올리기가 끝나면 넘긴 줄에 끝이 적힌다. 시작하지 않은 끝이면 넘긴 줄은 처음 그대로다.
#[test]
fn a_named_upgrade_closes_the_matching_order() {
    let to = &["update", "program", "claude", "--to", "2.1.98"][..];
    let on = [to, &["--device", "demo-book"]].concat();
    let went = "2.1.97 → 2.1.98 올림";
    let cases = [
        // (인자, 취약점 조회가 답하는가, 손잡이, 줄, 코드, 끝)
        (on.as_slice(), true, None, went, 0, Some("ok")),
        (to, true, None, went, 0, Some("ok")),
        (
            on.as_slice(),
            true,
            Some("fq-fail"),
            "실패 (종료 코드 7)",
            3,
            Some("failed"),
        ),
        (
            on.as_slice(),
            false,
            None,
            "하지 못함 (악성 여부를 확인하지 못함)",
            3,
            None,
        ),
    ];
    for (args, answers, knob, line, code, end) in cases {
        let (rig, _server) = if answers { online_with_osv() } else { online() };
        if let Some(knob) = knob {
            rig.knob(knob);
        }
        let handed: serde_json::Value = serde_json::from_str(&hand(&rig, "2.1.98")).unwrap();
        let o = run(&rig, args);
        assert_eq!(
            ended(&o),
            (
                Some(code),
                format!("이 장비: demo-book\ndemo-book claude: {line}\n"),
                String::new()
            ),
            "{args:?}"
        );
        let text = std::fs::read_to_string(orders_file(&rig)).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
        let (row, before) = (&saved["orders"][0], &handed["orders"][0]);
        assert_eq!(
            (
                row.get("end").and_then(|end| end.as_str()),
                row.get("started").is_some()
            ),
            (end, end.is_some()),
            "{text}"
        );
        for column in ["device", "name", "to", "why", "version", "method"] {
            assert_eq!(row[column], before[column], "{column}");
        }
    }
}

// 나온 날을 읽지 못한 날에도 적은 버전이 악성으로 알려졌으면 그렇게 답한다(처리 봇이 어떤 방법으로도 깔지 않는 끝).
#[test]
fn a_named_upgrade_says_malicious_even_when_the_dates_cannot_be_read() {
    // 나온 날의 주소는 닫힌 포트 그대로이고 취약점 조회만 답한다
    let mut server = mockito::Server::new();
    let rig = UpdateRig::new();
    let cfg = rig.env.path("config/config.toml");
    let text = std::fs::read_to_string(&cfg).unwrap();
    let osv = format!("osv = \"{}\"", server.url());
    std::fs::write(&cfg, text.replace("osv = \"http://127.0.0.1:9\"", &osv)).unwrap();
    server
        .mock("POST", "/v1/querybatch")
        .with_body(r#"{"results":[{"vulns":[{"id":"MAL-2099-0001"}]}]}"#)
        .create();
    server
        .mock("GET", "/v1/vulns/MAL-2099-0001")
        .with_body(r#"{"id":"MAL-2099-0001"}"#)
        .create();
    hand(&rig, "2.1.98");
    let o = run(&rig, &["update", "program", "claude", "--to", "2.1.98"]);
    assert_eq!(
        ended(&o),
        (
            Some(4),
            "이 장비: demo-book\ndemo-book claude: 올리지 않음 (올릴 버전이 악성으로 알려짐)\n"
                .to_string(),
            String::new()
        )
    );
    // 시작하지 않은 끝이라 넘긴 줄은 닫히지 않는다
    let text = std::fs::read_to_string(orders_file(&rig)).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
    let row = &saved["orders"][0];
    assert_eq!(row["to"], "2.1.98");
    assert!(
        row.get("started").is_none() && row.get("end").is_none(),
        "{text}"
    );
}

// --device의 빈 글은 이 장비이고 앞뒤 빈칸은 떼고 본다. 넘긴 것의 짝도 그렇게 찾아 닫는다.
#[test]
fn a_named_upgrade_closes_the_order_of_a_blank_or_padded_device() {
    for device in ["", "  ", " demo-book "] {
        let (rig, _server) = online_with_osv();
        hand(&rig, "2.1.98");
        let to = ["--device", device, "--to", "2.1.98"];
        let o = run(&rig, &[&["update", "program", "claude"][..], &to].concat());
        assert_eq!(
            ended(&o),
            (
                Some(0),
                "이 장비: demo-book\ndemo-book claude: 2.1.97 → 2.1.98 올림\n".to_string(),
                String::new()
            ),
            "{device:?}"
        );
        let text = std::fs::read_to_string(orders_file(&rig)).unwrap();
        assert!(text.contains("\"end\":\"ok\""), "{device:?}: {text}");
    }
}

// 짝이 없는 꼴은 넘긴 것의 파일이 있어도 없어도 줄과 코드가 같고, 그 파일도 잠금 파일도 건드리지 않는다.
#[test]
fn the_other_forms_never_touch_the_orders() {
    let forms: [(&[&str], &str); 4] = [
        (&["update", "program", "claude"], "2.1.98"),
        (&["update", "--allowed"], "2.1.98"),
        (
            &["update", "program", "claude", "--to", "2.1.98", "--dry-run"],
            "2.1.98",
        ),
        // 파일에는 다른 버전의 줄만 있다
        (&["update", "program", "claude", "--to", "2.1.98"], "2.1.99"),
    ];
    for (args, handed) in forms {
        let (rig, _server) = online_with_osv();
        let without = ended(&run(&rig, args));
        assert_eq!(without.0, Some(0), "{args:?}: {without:?}");
        assert!(without.1.contains("2.1.97 → 2.1.98"), "{without:?}");
        assert!(!orders_file(&rig).exists(), "{args:?}");
        let lock = |rig: &UpdateRig| rig.env.data().join("agent-orders.lock");
        assert!(!lock(&rig).exists(), "{args:?}");

        let (rig, _server) = online_with_osv();
        let text = hand(&rig, handed);
        assert_eq!(ended(&run(&rig, args)), without, "{args:?}");
        assert_eq!(std::fs::read_to_string(orders_file(&rig)).unwrap(), text);
        assert!(!lock(&rig).exists(), "{args:?}");
    }
}

#[test]
fn only_the_helper_turns_updates_on() {
    // 바늘 글을 concat!으로 쪼개 이 시험의 글이 걸리지 않게 한다. rs_files는 tests 아래 모든 .rs의 (tests에서 본 길, 글)
    let removes = concat!("env_", "remove(\"SYSTEM_OPS_OFFLINE\")");
    for (name, text) in rs_files() {
        let calls = [
            concat!("args([\"", "update\""),
            concat!("arg(\"", "update\")"),
            concat!("&[\"", "update\""),
        ]
        .iter()
        .any(|w| text.contains(w));
        assert_eq!(calls, name == "cli_update.rs", "{name}");
        // 실행 파일로 올리는 둘째 길(화면 서버)을 띄우는 인자 목록은 ui.rs에만 있고, ui.rs는 오프라인 값을 빼거나 바꾸지 않는다.
        let serves = text.contains(concat!("[\"", "ui\""));
        assert_eq!(serves, name == "ui.rs", "{name}");
        if name == "ui.rs" {
            assert!(
                !text.contains(removes)
                    && !text.contains(concat!("env(\"", "SYSTEM_OPS_OFFLINE\"")),
                "{name}"
            );
        }
        if name == "cli_update.rs" {
            assert!(
                !text.contains(concat!("cmd_", "online("))
                    && !text.contains(concat!("env_", "remove("))
            );
        }
        if name == "common/mod.rs" {
            let at = text.find("impl UpdateRig").unwrap();
            assert_eq!(
                (
                    text[..at].matches(removes).count(),
                    text[at..].matches(removes).count()
                ),
                (0, 1)
            );
        }
    }
}
