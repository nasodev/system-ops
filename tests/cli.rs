// 실제 system-ops 실행 파일을 돌려 보는 통합 테스트입니다.
// 점검은 이 장비의 등록한 프로그램을 /bin/sh(SYSTEM_OPS_USER_SHELL)와 셸 시작 파일(시스템의 것과 임시 홈의 .profile)이 정한 PATH에서 읽습니다.
// 이름만 적은 git 같은 항목은 진짜 프로그램을 실행하고, 가짜 프로그램은 진짜와 겹치지 않는 이름을 씁니다. 조사 시험은 조사가 아는 이름이 있어야 해서 node 같은 이름을 씁니다.

mod common;

use std::path::{Path, PathBuf};

use assert_cmd::cargo::cargo_bin;
use common::TestEnv;
use predicates::prelude::*;

fn env() -> TestEnv {
    TestEnv::new()
}

impl TestEnv {
    fn write_config(&self, text: &str) {
        std::fs::write(self.path("config/config.toml"), text).unwrap();
    }

    // system-ops 실행 명령입니다. 환경 지정은 common::hermetic_env가 합니다.
    fn cmd(&self) -> assert_cmd::Command {
        let mut std_cmd = std::process::Command::new(cargo_bin("system-ops"));
        self.hermetic_env(&mut std_cmd);
        assert_cmd::Command::from_std(std_cmd)
    }

    // 조회 테스트용 명령입니다. 오프라인 환경변수만 뺍니다. (조회 주소는 설정의 가짜 서버로 보냅니다)
    fn cmd_online(&self) -> assert_cmd::Command {
        let mut cmd = self.cmd();
        cmd.env_remove("SYSTEM_OPS_OFFLINE");
        cmd
    }

    fn init_repo_with_remote(&self, dir: &Path, url: &str) {
        self.init_repo_with_commit(dir);
        self.git(dir, &["remote", "add", "origin", url]);
    }

    // 홈 폴더(<temp>/home)입니다. 이 안의 폴더는 설정에 `~/…`로 저장됩니다.
    fn home(&self) -> PathBuf {
        self.path("home")
    }

    // 폴더를 프로젝트로 등록합니다. (`project add <폴더> --scope <구분>`)
    fn register(&self, dir: &Path, scope: &str) {
        self.cmd()
            .args(["project", "add", dir.to_str().unwrap(), "--scope", scope])
            .assert()
            .success();
    }

    // 개인 계정 목록에 더합니다. 원격이 있는 저장소를 개인으로 등록하려면 그 주인이 목록에 있어야 합니다.
    fn add_login(&self, login: &str) {
        self.cmd()
            .args(["identity", "add", login])
            .assert()
            .success();
    }

    fn config_text(&self) -> String {
        std::fs::read_to_string(self.path("config/config.toml")).unwrap_or_default()
    }

    // 이 장비를 등록합니다. 설정 파일 끝에 [[devices]]를 붙이고 이 기계에 묶은 표시를 씁니다.
    // (write_config로 설정을 통째로 쓰는 시험에서는 그 뒤에 부릅니다)
    fn register_this_device(&self, name: &str, kind: &str, scope: &str) {
        use std::io::Write;
        let mut config = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path("config/config.toml"))
            .unwrap();
        write!(
            config,
            "\n[[devices]]\nname = \"{name}\"\nkind = \"{kind}\"\nscope = \"{scope}\"\n"
        )
        .unwrap();
        self.bind_this_device(name);
    }

    // 보고서 파일(personal.json, local.json)의 글입니다.
    fn report_text(&self, file: &str) -> String {
        std::fs::read_to_string(self.data().join("reports").join(file)).unwrap()
    }

    fn project_list_json(&self) -> serde_json::Value {
        let out = self
            .cmd()
            .args(["project", "list", "--json"])
            .assert()
            .success();
        serde_json::from_slice(&out.get_output().stdout).unwrap()
    }
}

// 보고서의 프로젝트 줄 하나입니다. 없으면 panic합니다.
fn row(report: &serde_json::Value, name: &str) -> serde_json::Value {
    report["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .cloned()
        .unwrap_or_else(|| panic!("{name} 줄이 없습니다: {report}"))
}

fn names(report: &serde_json::Value) -> Vec<String> {
    report["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_string())
        .collect()
}

// scripts/build-linux.sh가 지은 파일이 도는지 `--version`으로 확인합니다.
#[test]
fn version_flag_prints_name_and_version() {
    let e = env();
    e.cmd()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicates::str::contains(format!(
            "system-ops {}",
            env!("CARGO_PKG_VERSION")
        )));
}

#[test]
fn check_no_longer_reports_working_tree_or_account_findings() {
    let e = env();
    let app = e.home().join("code/app");
    e.init_repo_with_commit(&app); // 저장소 user.email 없음 → 전역 dev@corp.example, 원격 없음
    std::fs::write(app.join("a.txt"), "changed").unwrap(); // 고치던 파일
    std::fs::write(app.join("new.txt"), "new").unwrap(); // 추적 안 하는 파일
    e.register(&app, "personal");
    e.cmd().args(["check", "--json"]).assert().success();
    let personal = e.report_text("personal.json");
    for removed in [
        "git.dirty",
        "git.identity",
        "git.unpushed",
        "git.history-identity",
        "git.push-auth",
        "git.no-remote",
    ] {
        assert!(!personal.contains(removed), "{removed}");
    }
}

#[test]
fn company_findings_stay_in_local_report() {
    let e = env();
    let svc = e.home().join("work/svc");
    e.init_repo_with_remote(&svc, "https://ghp_tok999@github.com/o/r.git");
    e.register(&svc, "company");
    e.cmd().arg("check").assert().success();
    let local = e.report_text("local.json");
    let personal = e.report_text("personal.json");
    assert!(local.contains("git.token-in-remote:svc"));
    assert!(
        !personal.contains(":svc") && !personal.contains("\"svc\""),
        "{personal}"
    );
}

#[test]
fn token_never_leaks_to_output_or_reports() {
    let e = env();
    let app = e.home().join("code/app");
    e.init_repo_with_remote(&app, "https://ghp_tok999@github.com/o/r.git");
    e.add_login("o");
    e.register(&app, "personal");
    let out = e
        .cmd()
        .args(["check", "--json"])
        .assert()
        .success()
        .get_output()
        .clone();
    for text in [
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
        e.report_text("personal.json"),
        e.report_text("local.json"),
        // 등록 정보에는 사용자 정보를 가린 주소만 들어갑니다.
        e.config_text(),
    ] {
        assert!(!text.contains("ghp_tok999"));
    }
}

#[test]
fn personal_report_has_no_local_paths() {
    let e = env();
    let app = e.home().join("code/app");
    // origin은 개인 저장소이고, 다른 임시 저장소의 절대 경로를 원격으로 더 둡니다(경로 그대로, file:// 두 가지).
    let upstream = e.path("upstream.git");
    e.git(
        e.dir.path(),
        &["init", "-q", "--bare", upstream.to_str().unwrap()],
    );
    e.init_repo_with_remote(&app, "https://github.com/demo/app.git");
    e.git(
        &app,
        &["remote", "add", "local-copy", upstream.to_str().unwrap()],
    );
    e.git(
        &app,
        &[
            "remote",
            "add",
            "mirror",
            &format!("file://{}", upstream.display()),
        ],
    );
    // 의존성 버전 자리에 로컬 폴더 경로를 적은 package.json입니다.
    let vendor = e.path("vendor/react");
    std::fs::write(
        app.join("package.json"),
        format!(r#"{{"dependencies":{{"react":"{}"}}}}"#, vendor.display()),
    )
    .unwrap();
    e.add_login("demo");
    e.register(&app, "personal");
    e.cmd().arg("check").assert().success();
    let personal = e.report_text("personal.json");
    assert_eq!(
        row(&read_json(&e.data().join("reports/personal.json")), "app")["skipped"],
        serde_json::Value::Null
    );
    // 값이 `/`로 시작하는 문자열(절대 경로)이 없어야 합니다.
    assert!(!personal.contains("\"/"), "personal.json: {personal}");
    let tmp = std::fs::canonicalize(e.dir.path()).unwrap();
    for tmp in [e.dir.path(), tmp.as_path()] {
        assert!(
            !personal.contains(tmp.to_str().unwrap()),
            "personal.json: {personal}"
        );
    }
    // `@`는 토큰을 가린 `***@`에만 있어야 합니다(메일이 없음).
    assert!(
        !personal.replace("***@", "").contains('@'),
        "personal.json: {personal}"
    );
}

#[test]
fn inherited_git_dir_does_not_redirect_checks() {
    let e = env();
    let app = e.home().join("code/app");
    e.init_repo_with_remote(&app, "https://github.com/demo/app.git");
    // 등록하지 않은 다른 저장소입니다. git 훅 안에서 실행된 것처럼 GIT_DIR이 이쪽을 가리키게 합니다.
    let other = e.path("other");
    e.init_repo_with_remote(&other, "https://github.com/demo/other.git");
    e.add_login("demo");
    e.register(&app, "personal");
    e.cmd()
        .env("GIT_DIR", other.join(".git"))
        .env("GIT_WORK_TREE", &other)
        .arg("check")
        .assert()
        .success();
    let personal = e.report_text("personal.json");
    assert!(
        personal.contains("demo/app.git"),
        "personal.json: {personal}"
    );
    assert!(
        !personal.contains("demo/other.git"),
        "personal.json: {personal}"
    );
}

// 홈 폴더가 저장소(dotfiles, 모든 파일을 무시)이고 그 아래에 저장소가 아닌 폴더가 있습니다.
// 그 폴더는 dotfiles의 원격을 받지 않습니다. 개인으로 등록하면 "원격 없음"으로 받아들여지고,
// 설정에도 개인 보고서의 줄에도 dotfiles의 원격이 들어가지 않습니다.
#[test]
fn a_folder_under_a_dotfiles_home_is_registered_without_its_remote() {
    let e = env();
    let home = e.home();
    e.git(&home, &["init", "-q", "-b", "main"]);
    e.git(
        &home,
        &[
            "remote",
            "add",
            "origin",
            "git@example.com:demo/dotfiles.git",
        ],
    );
    std::fs::write(home.join(".gitignore"), "*\n").unwrap();
    let tool = home.join("work/acme-tool");
    std::fs::create_dir_all(&tool).unwrap();
    std::fs::write(tool.join("package.json"), "{}").unwrap();
    e.add_login("demo");
    e.register(&tool, "personal");
    let listed = e.project_list_json();
    let registered = listed
        .as_array()
        .and_then(|list| list.iter().find(|p| p["name"] == "acme-tool"))
        .unwrap_or_else(|| panic!("acme-tool이 등록되지 않았습니다: {listed}"));
    assert!(registered.get("remote").is_none(), "{registered}");
    assert!(!e.config_text().contains("dotfiles"), "{}", e.config_text());

    e.cmd().arg("check").assert().success();
    let personal = e.report_text("personal.json");
    assert!(!personal.contains("dotfiles"), "personal.json: {personal}");
    let acme = row(
        &read_json(&e.data().join("reports/personal.json")),
        "acme-tool",
    );
    assert_eq!(acme["skipped"], serde_json::Value::Null, "{acme}");
    assert_eq!(acme["isGit"], false, "{acme}");
    assert_eq!(acme["git"], serde_json::Value::Null, "{acme}");
}

// 등록한 프로젝트가 없어도 점검은 돌고(종료 코드 0), 회사 장비인 이 장비의 정보를 회사 보고서에 씁니다.
#[test]
fn check_without_projects_checks_the_device_only() {
    let e = env();
    e.register_this_device("demo-mac", "pc", "company");
    e.cmd().arg("check").assert().success().code(0);
    let local = read_json(&e.data().join("reports/local.json"));
    let personal = read_json(&e.data().join("reports/personal.json"));
    let section = &local["devices"][0];
    assert_eq!(section["name"], "demo-mac", "{local}");
    assert_eq!(section["state"], "read", "{local}");
    assert!(section["triedAt"].is_string(), "{local}");
    assert_eq!(section["checkedAt"], section["triedAt"], "{local}");
    assert_eq!(section["programs"], serde_json::json!([]), "{local}");
    assert_eq!(personal["devices"], serde_json::json!([]), "{personal}");
    assert_eq!(local["projects"], serde_json::json!([]));
    assert_eq!(personal["projects"], serde_json::json!([]));
}

// 그 글이 든 표준 오류의 줄 수
fn told(stderr: &str, text: &str) -> usize {
    stderr.lines().filter(|line| line.contains(text)).count()
}

#[test]
fn check_reads_this_device_and_tells_once_when_unbound_or_unverified() {
    for (text, machine) in [
        (common::UNBOUND_TEXT, None),
        (common::UNVERIFIED_TEXT, Some("")),
    ] {
        let e = env();
        e.register_this_device("demo-mac", "pc", "company");
        let mut cmd = e.cmd();
        cmd.arg("check");
        match machine {
            Some(value) => {
                cmd.env("SYSTEM_OPS_TEST_MACHINE", value);
            }
            None => std::fs::remove_file(e.path("config/this-device.bound")).unwrap(),
        }
        let o = cmd.output().unwrap();
        let local = read_json(&e.data().join("reports/local.json"));
        assert_eq!(
            (
                o.status.code(),
                told(&String::from_utf8_lossy(&o.stderr), text),
                &local["devices"][0]["name"],
                &local["devices"][0]["state"]
            ),
            (
                Some(0),
                1,
                &serde_json::json!("demo-mac"),
                &serde_json::json!("read")
            ),
            "{text}"
        );
    }
}

#[test]
fn check_has_no_this_device_on_a_mismatch() {
    let e = env();
    e.register_this_device("demo-mac", "pc", "company");
    std::fs::write(
        e.path("config/this-device.bound"),
        common::bound_line(common::OTHER_MACHINE, "demo-mac"),
    )
    .unwrap();
    let o = e.cmd().arg("check").output().unwrap();
    let (local, personal) = (
        read_json(&e.data().join("reports/local.json")),
        read_json(&e.data().join("reports/personal.json")),
    );
    assert_eq!(
        (
            o.status.code(),
            told(&String::from_utf8_lossy(&o.stderr), common::MISMATCH_TEXT),
            &local["devices"],
            &personal["devices"]
        ),
        (Some(0), 1, &serde_json::json!([]), &serde_json::json!([]))
    );
}

#[test]
fn every_command_sees_no_this_device_on_a_mismatch() {
    let e = env();
    e.write_config(
        "[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n\n[[items]]\nkind = \"program\"\nname = \"node\"\n",
    );
    e.bind_this_device("demo-mac");
    // 거울: 묶임이면 이 장비이고 장비를 적지 않은 항목은 그 장비의 것이다.
    assert_eq!(
        (
            &e.device_list_json()[0]["isThis"],
            &e.item_list_json()[0]["device"]
        ),
        (&serde_json::json!(true), &serde_json::json!("demo-mac"))
    );
    std::fs::write(
        e.path("config/this-device.bound"),
        common::bound_line(common::OTHER_MACHINE, "demo-mac"),
    )
    .unwrap();
    // 장비 목록에서는 거짓, 항목에는 장비 칸이 없다.
    for (args, key, want) in [
        (
            &["device", "list", "--json"][..],
            "isThis",
            serde_json::json!(false),
        ),
        (
            &["item", "list", "--json"][..],
            "device",
            serde_json::Value::Null,
        ),
    ] {
        let o = e.item_cmd().args(args).output().unwrap();
        let json: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        assert_eq!(
            (
                o.status.code(),
                &json[0][key],
                told(&String::from_utf8_lossy(&o.stderr), common::MISMATCH_TEXT)
            ),
            (Some(0), &want, 1),
            "{args:?}"
        );
    }
}

#[test]
fn report_prints_the_marker_line_once() {
    let e = env();
    e.register_this_device("demo-mac", "pc", "company");
    e.cmd().arg("check").assert().success();
    std::fs::remove_file(e.path("config/this-device.bound")).unwrap();
    // 설정을 읽는 명령은 한 줄을 찍는다.
    assert_eq!(
        told(&run_out(&e, &["device", "list"]).2, common::UNBOUND_TEXT),
        1
    );
    for args in [
        &["report"][..],
        &["report", "--file", "local"],
        &["report", "--file", "personal", "--json"],
    ] {
        let (code, _, stderr) = run_out(&e, args);
        assert_eq!(
            (code, told(&stderr, common::UNBOUND_TEXT)),
            (Some(0), 1),
            "{args:?}: {stderr}"
        );
    }
}

// 등록한 프로젝트도 이 장비도 없으면 점검은 돌고(종료 코드 0), 이 장비의 프로그램 점검을 건너뛰었다고 알립니다. (항목이 없어 장비가 정해지지 않은 항목의 수는 말하지 않습니다)
#[test]
fn check_without_this_device_skips_programs_and_says_so() {
    let e = env();
    e.cmd()
        .arg("check")
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "이 장비를 등록하지 않아 이 장비의 프로그램 점검을 건너뜁니다",
        ))
        // 종류와 구분을 정해 두지 않고, 이미 등록한 장비면 표시만 하는 길도 알립니다.
        .stderr(predicate::str::contains(
            "경고: 이 장비를 등록하지 않아 이 장비의 프로그램 점검을 건너뜁니다. `system-ops device add <이름> --kind <pc|server> --scope <personal|company> --this`로 등록하거나, 이미 등록한 장비면 `system-ops device this <이름>`으로 정하세요",
        ));
    let local = read_json(&e.data().join("reports/local.json"));
    assert_eq!(local["devices"], serde_json::json!([]), "{local}");
}

// 옛 버전이 남긴 맥북 이름의 프로그램 결과는, 이 장비를 등록하지 않은 채 점검하면 사라집니다.
#[test]
fn old_macbook_results_are_cleared_when_this_device_is_not_registered() {
    let e = env();
    let reports = e.data().join("reports");
    std::fs::create_dir_all(&reports).unwrap();
    std::fs::write(
        reports.join("local.json"),
        r#"{"schemaVersion":7,"file":"local","generatedAt":"2026-11-02T00:00:00Z",
            "projects":[],
            "devices":[{"name":"macbook","state":"read","reason":null,"triedAt":"2026-11-02T00:00:00Z","checkedAt":"2026-11-02T00:00:00Z","shellPath":null,
              "programs":[{"name":"node","status":"major","problem":null,"version":"22.1.0","latest":"24.0.0","readAt":null,"file":null,"real":null,"install":null,"others":[]}]}],
            "findings":[{"id":"program.outdated:macbook/node","scope":"company","menu":"program",
              "severity":"medium","category":"version","project":null,"host":"macbook",
              "title":"맥북 프로그램이 뒤처짐 (안내)","detail":"","evidence":[],"suggestion":null,
              "firstSeen":"2026-11-02T00:00:00Z","lastSeen":"2026-11-02T00:00:00Z"}]}"#,
    )
    .unwrap();
    // 손으로 쓴 보고서가 이 실행 파일에서 읽히는지 먼저 봅니다(읽히지 않으면 report가 "저장된 보고서가 없습니다"로 끝납니다). 등록하지 않은 장비의 줄이라 report에는 보이지 않고 파일에는 남아 있습니다.
    e.cmd()
        .args(["report", "--file", "local"])
        .assert()
        .success()
        .stdout(predicate::str::contains("macbook/node").not());
    assert!(
        e.report_text("local.json")
            .contains("program.outdated:macbook/node")
    );

    e.cmd().arg("check").assert().success();
    let local = read_json(&reports.join("local.json"));
    assert_eq!(local["devices"], serde_json::json!([]), "{local}");
    assert!(
        finding(&local, "program.outdated:macbook/node").is_none(),
        "{local}"
    );
}

// 개인 장비의 프로그램은 개인 보고서에만 들어갑니다. (회사 장비일 때의 시험과 짝입니다)
#[test]
fn a_personal_device_puts_programs_in_the_personal_report_only() {
    let e = env();
    e.write_config("[claude]\nenabled = false\n[[items]]\nkind = \"program\"\nname = \"git\"\n");
    e.register_this_device("demo-home", "server", "personal");
    e.cmd().arg("check").assert().success();
    let personal = read_json(&e.data().join("reports/personal.json"));
    let local = read_json(&e.data().join("reports/local.json"));
    assert_eq!(
        personal["devices"][0]["programs"][0]["name"], "git",
        "{personal}"
    );
    assert!(personal["devices"][0]["triedAt"].is_string(), "{personal}");
    assert_eq!(local["devices"], serde_json::json!([]), "{local}");
}

// 이 장비가 개인 서버여도 점검은 이 장비에 떠 있는 것을 묻지 않습니다. 구역에 deploy 키가 없고 docker를 부르지 않습니다.
// 임시 bin(fixture_login_bin)에 둔 가짜 docker는 불리면 ran 폴더에 표시 파일을 남깁니다. 같은 폴더에 둔 demo-prog의 줄이 읽힌 것으로,
// 그 폴더가 사용자 셸의 PATH에 잡혀 있었음을 함께 봅니다. (잡혀 있지 않았다면 표시 파일이 없다는 것이 아무 뜻도 없습니다)
#[test]
fn check_on_this_personal_server_writes_no_deploy_key_and_runs_no_docker() {
    let e = env();
    let ran = e.make_dir("ran");
    e.marker_program("docker", &ran);
    e.fake_program("demo-prog", "1.2.3");
    e.write_config(
        "[claude]\nenabled = false\n[[items]]\nkind = \"program\"\nname = \"demo-prog\"\n",
    );
    e.register_this_device("demo-server", "server", "personal");
    e.cmd().arg("check").assert().success();

    let personal = read_json(&e.data().join("reports/personal.json"));
    let section = &personal["devices"][0];
    // 있는 것: 가짜 docker와 같은 폴더에 둔 프로그램을 읽었습니다.
    assert_eq!(section["name"], "demo-server", "{personal}");
    assert_eq!(section["programs"][0]["name"], "demo-prog", "{personal}");
    assert_eq!(section["programs"][0]["version"], "1.2.3", "{personal}");
    // 없는 것 둘: 구역에 deploy 키가 없고, 가짜 docker가 남긴 표시 파일이 없습니다.
    assert!(section.get("deploy").is_none(), "{personal}");
    let marks: Vec<String> = std::fs::read_dir(&ran)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(marks, Vec::<String>::new());
}

#[test]
fn check_single_project_keeps_other_project_results() {
    let e = env();
    let x = e.home().join("a/x");
    let y = e.home().join("b/y");
    e.init_repo_with_commit(&x);
    e.init_repo_with_commit(&y);
    e.register(&x, "personal");
    e.register(&y, "personal");
    e.cmd().arg("check").assert().success();
    let before = read_json(&e.data().join("reports/personal.json"));
    e.cmd().args(["check", "--project", "x"]).assert().success();
    let after = read_json(&e.data().join("reports/personal.json"));
    // 점검하지 않은 y의 줄은 점검 시각까지 그대로 남습니다.
    assert_eq!(row(&after, "y"), row(&before, "y"));
    assert!(row(&after, "x")["checkedAt"].is_string());
}

// 개인 프로젝트 app(~/mine/app)과 회사 프로젝트 svc(~/work/svc)를 등록합니다.
fn env_with_personal_and_company() -> TestEnv {
    let e = env();
    let app = e.home().join("mine/app");
    let svc = e.home().join("work/svc");
    e.init_repo_with_commit(&app);
    e.init_repo_with_commit(&svc);
    e.register(&app, "personal");
    e.register(&svc, "company");
    e
}

#[test]
fn checking_only_company_project_leaves_personal_report_untouched() {
    let e = env_with_personal_and_company();
    let personal = e.data().join("reports/personal.json");
    e.cmd().arg("check").assert().success();
    let before = std::fs::read_to_string(&personal).unwrap();
    e.cmd()
        .args(["check", "--project", "svc"])
        .assert()
        .success();
    // 개인 프로젝트를 점검하지 않았으니 generatedAt까지 글자 하나 다르지 않아야 합니다.
    assert_eq!(std::fs::read_to_string(&personal).unwrap(), before);
}

#[test]
fn checking_only_personal_project_still_refreshes_device_info_in_local_report() {
    let e = env_with_personal_and_company();
    e.register_this_device("demo-mac", "pc", "company");
    let local_path = e.data().join("reports/local.json");
    e.cmd().arg("check").assert().success();
    let before = read_json(&local_path);
    let svc_checked_at = before["projects"][0]["checkedAt"].clone();
    assert!(svc_checked_at.is_string(), "{before}");
    assert!(before["devices"][0]["triedAt"].is_string(), "{before}");

    e.cmd()
        .args(["check", "--project", "app"])
        .assert()
        .success();
    // 회사 프로젝트는 점검하지 않았지만 장비 정보는 새로 모았으니 local.json을 다시 씁니다.
    let after = read_json(&local_path);
    assert_ne!(
        after["devices"][0]["triedAt"],
        before["devices"][0]["triedAt"]
    );
    assert_eq!(after["generatedAt"], after["devices"][0]["triedAt"]);
    // 회사 프로젝트의 줄과 점검 시각은 그대로입니다.
    assert_eq!(after["projects"][0]["checkedAt"], svc_checked_at);
    assert_eq!(after["projects"], before["projects"]);
    // 개인 보고서에는 장비 구역이 없습니다.
    let personal = read_json(&e.data().join("reports/personal.json"));
    assert_eq!(personal["devices"], serde_json::json!([]));
    assert!(personal["projects"][0]["checkedAt"].is_string());
}

// 아래는 브리핑·판정(R5, R6, R15)에 따라 더한 테스트입니다.

#[test]
fn check_unknown_project_name_errors() {
    let e = env();
    let app = e.home().join("code/app");
    e.init_repo_with_commit(&app);
    e.register(&app, "personal");
    e.cmd()
        .args(["check", "--project", "nope"])
        .assert()
        .failure()
        .code(1)
        .stderr(predicates::str::contains(
            "오류: 프로젝트를 찾을 수 없습니다: nope",
        ));
    // 아무것도 쓰지 않았습니다.
    assert!(!e.data().join("reports").exists());
}

#[test]
fn report_without_saved_report_errors() {
    let e = env();
    e.cmd()
        .arg("report")
        .assert()
        .failure()
        .code(1)
        .stderr(predicates::str::contains("저장된 보고서가 없습니다"));
}

#[test]
fn report_prints_saved_reports_and_honors_file_option() {
    let e = env();
    let app = e.home().join("code/app");
    e.init_repo_with_commit(&app);
    e.register(&app, "personal");
    e.cmd().arg("check").assert().success();
    e.cmd()
        .arg("report")
        .assert()
        .success()
        .stdout(predicates::str::contains("== 개인 (personal.json) =="))
        .stdout(predicates::str::contains("== 회사 (local.json) =="))
        // 개인 장비의 결과는 personal.json에 들어가므로 회사 보고서의 제목은 장비를 말하지 않습니다.
        .stdout(predicates::str::contains("회사·장비").not());
    e.cmd()
        .args(["report", "--file", "personal", "--json"])
        .assert()
        .success()
        .stdout(predicates::str::contains("\"file\":\"personal\""));
}

#[test]
fn report_file_option_errors_when_that_file_is_missing() {
    let e = env();
    // personal.json만 있는 상황을 만듭니다.
    let reports = e.data().join("reports");
    std::fs::create_dir_all(&reports).unwrap();
    let personal = r#"{"schemaVersion":7,"file":"personal","generatedAt":"2026-11-03T00:00:00Z","projects":[],"devices":[],"findings":[]}"#;
    std::fs::write(reports.join("personal.json"), personal).unwrap();
    e.cmd()
        .args(["report", "--file", "personal"])
        .assert()
        .success();
    e.cmd()
        .args(["report", "--file", "local"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("저장된 보고서가 없습니다"));
}

// 이 장비 demo-mac(개인 PC)과 ~/code/<이름>의 프로젝트들(이름, 구분), 프로그램 항목들을 손으로 적은 설정 글입니다. extra는 끝에 그대로 붙습니다.
fn filter_config(projects: &[(&str, &str)], programs: &[&str], extra: &str) -> String {
    let mut text = "[claude]\nenabled = false\n\n[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"personal\"\n".to_string();
    for (name, scope) in projects {
        text.push_str(&format!(
            "\n[[projects]]\nname = \"{name}\"\nscope = \"{scope}\"\npath = \"~/code/{name}\"\n"
        ));
    }
    for name in programs {
        text.push_str(&format!(
            "\n[[items]]\nkind = \"program\"\nname = \"{name}\"\n"
        ));
    }
    text + extra
}

// 그 설정으로 점검까지 마친 환경입니다. 프로젝트마다 커밋 하나가 있는 저장소를, 프로그램마다 가짜 프로그램을 둡니다.
fn checked_env(projects: &[(&str, &str)], programs: &[&str]) -> TestEnv {
    let e = env();
    for (name, _) in projects {
        e.init_repo_with_commit(&e.home().join("code").join(name));
    }
    for name in programs {
        e.fake_program(name, "1.2.3");
    }
    e.write_config(&filter_config(projects, programs, ""));
    e.bind_this_device("demo-mac");
    e.cmd().arg("check").assert().success();
    e
}

// demo-mac의 프로그램 demo-prog 줄 하나와 그 결과 하나가 든 개인 보고서를 손으로 써 둔 환경입니다. 설정은 그 항목과 accepted(수용 목록의 글)입니다.
fn accepted_env(accepted: &str) -> TestEnv {
    let e = env();
    e.write_config(&filter_config(&[], &["demo-prog"], accepted));
    e.bind_this_device("demo-mac");
    let at = "2026-12-21T07:00:00Z";
    let report = serde_json::json!({ "schemaVersion": 7, "file": "personal", "generatedAt": at, "projects": [],
        "devices": [{ "name": "demo-mac", "state": "read", "reason": null, "triedAt": at, "checkedAt": at, "shellPath": null,
            "programs": [{ "name": "demo-prog", "status": "major", "problem": null, "version": "1.2.3", "latest": "2.0.0", "readAt": null, "file": null, "real": null, "install": null, "others": [] }] }],
        "findings": [{ "id": "program.outdated:demo-mac/demo-prog", "scope": "personal", "menu": "program", "severity": "medium", "category": "version", "project": null, "host": "demo-mac",
            "title": "demo-mac 프로그램이 뒤처짐 (안내)", "detail": "", "evidence": [], "suggestion": null, "firstSeen": at, "lastSeen": at }] });
    std::fs::create_dir_all(e.data().join("reports")).unwrap();
    std::fs::write(e.data().join("reports/personal.json"), report.to_string()).unwrap();
    e
}

const NO_CONFIG_LINE: &str = "오류: 설정을 읽지 못해 보고서를 보이지 않습니다\n";

// 점검 뒤 설정을 손으로 고치면 report는 지금 설정에 맞는 것만 보입니다. 보고서 파일은 고치지 않습니다.
#[test]
fn report_hides_what_the_config_no_longer_has() {
    let e = checked_env(
        &[
            ("demo-gone", "personal"),
            ("demo-moved", "personal"),
            ("demo-stays", "personal"),
        ],
        &["demo-prog", "demo-kept"],
    );
    let saved = [e.report_text("personal.json"), e.report_text("local.json")];
    // 거울: 고치기 전에는 모두 보입니다.
    let (code, text, stderr) = run_out(&e, &["report"]);
    assert_eq!(code, Some(0), "{stderr}");
    for word in [
        "demo-gone: ",
        "demo-moved: ",
        "demo-stays: ",
        "장비 demo-mac: 프로그램 2개 읽음",
    ] {
        assert!(text.contains(word), "{word}: {text}");
    }
    assert!(
        run_out(&e, &["report", "--json"])
            .1
            .contains("\"name\":\"demo-prog\"")
    );
    // 프로젝트 하나를 지우고, 하나를 회사로 바꾸고, 프로그램 항목 하나를 지웁니다.
    e.write_config(&filter_config(
        &[("demo-moved", "company"), ("demo-stays", "personal")],
        &["demo-kept"],
        "",
    ));
    let (code, text, stderr) = run_out(&e, &["report"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        text.contains("demo-stays: ") && text.contains("장비 demo-mac: 프로그램 1개 읽음"),
        "{text}"
    );
    let (_, json, _) = run_out(&e, &["report", "--json"]);
    for gone in ["demo-gone", "demo-moved", "demo-prog"] {
        assert!(
            !text.contains(gone) && !json.contains(gone),
            "{gone}: {text} {json}"
        );
    }
    let both: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        (names(&both["personal"]), names(&both["local"])),
        (vec!["demo-stays".to_string()], vec![])
    );
    assert_eq!(
        [e.report_text("personal.json"), e.report_text("local.json")],
        saved
    );
}

// 검사에만 걸리는 설정은 읽히는 설정입니다. report는 그 설정으로 걸러 보이고 0으로 끝납니다(나17).
#[test]
fn report_filters_with_a_config_that_only_fails_the_check() {
    let e = checked_env(
        &[("demo-gone", "personal"), ("demo-stays", "personal")],
        &[],
    );
    e.write_config(&filter_config(
        &[("demo-stays", "personal")],
        &[],
        "auto_fix = \"merge\"\n",
    )); // 끝 줄은 demo-stays의 칸이 된다
    let (code, _, stderr) = run_out(&e, &["check"]); // 거울: 이 설정은 검사에 걸린다
    assert!(
        code == Some(1) && stderr.contains("이 값은 아직 쓸 수 없습니다: auto_fix = \"merge\""),
        "{stderr}"
    );
    let (code, text, stderr) = run_out(&e, &["report"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        text.contains("demo-stays: ") && !text.contains("demo-gone"),
        "{text}"
    );
}

// 깨진 설정에서는 보고서가 있어도 없어도, 어느 꼴이어도 한 줄뿐입니다. 설정 파일의 글(demo-secret)은 어디에도 찍히지 않습니다.
#[test]
fn report_says_one_line_when_the_config_is_broken() {
    let e = env();
    e.cmd().arg("check").assert().success();
    assert_eq!(run_out(&e, &["report"]).0, Some(0)); // 거울: 읽히는 설정에서는 보인다
    e.write_config("[[projects]\nname = \"demo-secret\"\n");
    let one_line = (Some(1), String::new(), NO_CONFIG_LINE.to_string());
    for args in [
        &["report"][..],
        &["report", "--json"],
        &["report", "--file", "personal"],
    ] {
        assert_eq!(run_out(&e, args), one_line, "{args:?}");
    }
    std::fs::remove_dir_all(e.data().join("reports")).unwrap(); // 설정을 보고서보다 먼저 본다
    assert_eq!(run_out(&e, &["report"]), one_line);
}

// 더 새 판이 저장한 설정(멈춤)에서도 같은 한 줄뿐이고 멈춤의 글은 없습니다(Review Focus 4).
#[test]
fn report_says_one_line_when_the_config_is_a_newer_version() {
    let e = env();
    e.cmd().arg("check").assert().success();
    e.write_config("config_version = 99\n");
    assert!(
        run_out(&e, &["project", "list"])
            .2
            .contains("설정 파일을 더 새로운 system-ops가 저장했습니다")
    ); // 거울: 다른 명령은 멈춤의 글을 찍는다
    for args in [&["report"][..], &["report", "--json"]] {
        assert_eq!(
            run_out(&e, args),
            (Some(1), String::new(), NO_CONFIG_LINE.to_string()),
            "{args:?}"
        );
    }
}

// 설정 파일이 없으면 빈 설정이라, report는 저장된 보고서의 프로젝트와 장비를 하나도 보이지 않고 0으로 끝납니다. 보고서 파일은 고치지 않습니다.
#[test]
fn report_shows_nothing_of_the_saved_reports_without_a_config_file() {
    let e = checked_env(
        &[("demo-blog", "personal"), ("demo-svc", "company")],
        &["demo-prog"],
    );
    let names = ["demo-blog", "demo-svc", "demo-mac", "demo-prog"];
    let saved = [e.report_text("personal.json"), e.report_text("local.json")];
    // 거울: 저장된 보고서에 두 프로젝트의 줄, demo-mac의 구역, 프로그램 demo-prog의 줄이 있습니다.
    assert!(
        saved[0].contains("\"name\":\"demo-blog\"")
            && saved[0].contains("\"name\":\"demo-mac\"")
            && saved[0].contains("\"name\":\"demo-prog\"")
            && saved[1].contains("\"name\":\"demo-svc\""),
        "{saved:?}"
    );
    std::fs::remove_file(e.path("config/config.toml")).unwrap();
    for args in [&["report"][..], &["report", "--json"]] {
        let (code, text, stderr) = run_out(&e, args);
        assert_eq!(code, Some(0), "{args:?}: {stderr}");
        assert!(
            !text
                .lines()
                .chain(stderr.lines())
                .any(|line| line.starts_with("오류:")),
            "{args:?}: {text} {stderr}"
        );
        for name in names {
            assert!(!text.contains(name), "{args:?} {name}: {text}");
        }
    }
    assert_eq!(
        [e.report_text("personal.json"), e.report_text("local.json")],
        saved
    );
}

// 수용 목록은 report가 보이는 것을 바꾸지 않습니다(나11).
#[test]
fn report_still_shows_accepted_results() {
    let e = accepted_env(
        "\n[[accepted]]\nid = \"program.outdated:demo-mac/demo-prog\"\nreason = \"demo\"\n",
    );
    let (code, text, stderr) = run_out(&e, &["report"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        text.contains("] demo-mac/demo-prog  ") && !text.contains("수용 목록"),
        "{text}"
    );
    assert!(
        run_out(&e, &["report", "--file", "personal", "--json"])
            .1
            .contains("\"id\":\"program.outdated:demo-mac/demo-prog\"")
    );
}

// 맞지 않는 수용 항목은 글 꼴의 맨 끝에만 찍습니다(결정 11). 맞지 않는 둘은 등록하지 않은 장비의 id와 수용할 수 없는 종류의 id(줄바꿈과 ESC가 들었다)입니다.
#[test]
fn report_lists_unmatched_accepted_ids_at_the_end_of_the_text_form() {
    let matched = "\n[[accepted]]\nid = \"program.outdated:demo-mac/demo-prog\"\n";
    let e = accepted_env(&format!(
        "{matched}\n[[accepted]]\nid = \"program.eol:demo-gone/demo-prog\"\n\n[[accepted]]\nid = \"lookup.failed:de\\nmo\\u001b[2J\"\n"
    ));
    let end = "\n\n수용 목록에 지금의 결과 이름과 맞지 않는 항목 2개\n  program.eol:demo-gone/demo-prog\n  lookup.failed:de\\nmo\\u{1b}[2J\n";
    for args in [&["report"][..], &["report", "--file", "personal"]] {
        let (code, text, stderr) = run_out(&e, args);
        assert!(
            code == Some(0) && text.ends_with(end),
            "{args:?}: {text} {stderr}"
        );
    }
    let (_, json, _) = run_out(&e, &["report", "--json"]);
    assert!(
        json.lines().count() == 1 && !json.contains("demo-gone") && !json.contains("수용 목록"),
        "{json}"
    );
    // 맞지 않는 항목이 없으면 빈 줄도 머리 줄도 id 줄도 없습니다.
    let (_, text, _) = run_out(&accepted_env(matched), &["report"]);
    assert!(
        !text.contains("수용 목록") && text.ends_with('\n') && !text.ends_with("\n\n"),
        "{text}"
    );
}

#[test]
fn check_with_corrupt_previous_report_warns_and_rewrites() {
    let e = env();
    let app = e.home().join("code/app");
    e.init_repo_with_commit(&app);
    e.register(&app, "personal");
    let reports = e.data().join("reports");
    std::fs::create_dir_all(&reports).unwrap();
    std::fs::write(reports.join("personal.json"), "{ not json").unwrap();
    e.cmd()
        .arg("check")
        .assert()
        .success()
        .stderr(predicates::str::contains(
            "경고: 이전 보고서를 읽지 못해 새로 씁니다 (personal.json)",
        ));
    // 새로 쓴 파일은 이제 읽을 수 있어야 합니다.
    e.cmd()
        .args(["report", "--file", "personal"])
        .assert()
        .success();
}

// 예전 실행 파일이 데이터 폴더에 남긴 파일 넷은 점검이 읽지도 고치지도 지우지도 않습니다. 글과 고친 시각이 그대로입니다.
// 점검이 찍는 글(표준 출력과 stderr)에도 그 파일들의 이름과 글이 없습니다.
#[test]
fn check_leaves_the_old_server_files_in_the_data_folder_untouched() {
    let e = env();
    // 넷 모두 풀 수 없는 글입니다. 점검은 이 파일들을 열지 않으므로 그대로 끝납니다.
    let old = [
        ("reports/server.json", "{ demo-old-report"),
        ("status.json", "{ demo-old-status"),
        ("run.lock", "demo-old-lock"),
        ("inbox/macbook.json", "{ demo-old-inbox"),
    ];
    let mut before = Vec::new();
    for (name, text) in old {
        let path = e.data().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        before.push(std::fs::metadata(&path).unwrap().modified().unwrap());
    }

    let (code, stdout, stderr) = run_out(&e, &["check"]);
    assert_eq!(code, Some(0), "{stderr}");
    let printed = format!("{stdout}{stderr}");

    // 점검은 돌았습니다. (돌지 않았다면 아래 확인이 뜻이 없습니다)
    assert!(e.data().join("reports/local.json").exists());
    for ((name, text), modified) in old.into_iter().zip(before) {
        let path = e.data().join(name);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "{name}");
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            modified,
            "{name}"
        );
        // 찍힌 글에는 그 파일의 이름(경로의 끝 토막)도 넣어 둔 글도 없습니다.
        let file_name = name.rsplit('/').next().unwrap();
        assert!(
            !printed.contains(file_name) && !printed.contains(text),
            "{name}: {printed}"
        );
    }
}

// 옛 plugin 명령은 숨긴 명령으로 남아, 어떤 인자를 받아도 item 명령을 보라는 오류로 끝납니다.
// 설정을 읽지도 쓰지도 않습니다. (옛 모양의 설정을 읽었다면 옮긴 안내가 stderr에 함께 나옵니다)
#[test]
fn the_old_plugin_command_points_to_item() {
    let e = env();
    let config = "[[plugins]]\nname = \"demo\"\nkind = \"binary\"\nscope = \"personal\"\ncommand = \"demo\"\n";
    e.write_config(config);
    let calls: [&[&str]; 5] = [
        &["plugin", "--help"],
        &["plugin", "list"],
        &[
            "plugin", "add", "x", "--kind", "git", "--path", "y", "--scope", "personal",
        ],
        &["plugin"],
        &["plugin", "remove", "demo", "--help"],
    ];
    for args in calls {
        e.cmd()
            .args(args)
            .assert()
            .failure()
            .code(1)
            .stdout("")
            .stderr(
                "오류: plugin 명령은 item 명령으로 바뀌었습니다. system-ops item --help 를 보세요\n",
            );
    }
    assert_eq!(e.config_text(), config);
    // 도움말의 명령 목록에는 보이지 않습니다.
    assert!(!listed_commands(&e).iter().any(|c| c == "plugin"));
}

// ---- M2: 조회·규칙·보고서 v2 ----

// 모든 [sources]를 가짜 서버로 돌리고, Claude 점검은 끈 설정입니다. (장비 프로그램은 등록한 것만 점검합니다)
// kev와 epss는 전체 주소입니다. 개인 계정 목록에는 demo가 있습니다. (프로젝트는 이 설정을 쓴 뒤 등록합니다)
fn lookup_config(server: &mockito::Server, extra: &str) -> String {
    let url = server.url();
    format!(
        "[identity]\npersonal_github_logins = [\"demo\"]\n\
         [sources]\n\
         osv = \"{url}\"\n\
         endoflife = \"{url}\"\n\
         kev = \"{url}/kev.json\"\n\
         epss = \"{url}/epss\"\n\
         npm = \"{url}\"\n\
         pypi = \"{url}\"\n\
         packagist = \"{url}\"\n\
         github_api = \"{url}\"\n\
         [claude]\nenabled = false\n\
         {extra}\n"
    )
}

// package-lock.json (v3)에 패키지 (이름, 버전)을 적습니다.
fn write_package_lock(dir: &Path, packages: &[(&str, &str)]) {
    std::fs::write(dir.join("package-lock.json"), package_lock_text(packages)).unwrap();
}

// 패키지 (이름, 버전)을 적은 package-lock.json (v3)의 글입니다.
// resolved가 없으면 비공개로 읽히므로, 모두 공개 레지스트리 주소를 붙입니다.
fn package_lock_text(packages: &[(&str, &str)]) -> String {
    let entries: Vec<String> = packages
        .iter()
        .map(|(name, version)| {
            // `@scope/name`의 파일 이름은 `/` 뒤 부분입니다.
            let base = name.rsplit('/').next().unwrap();
            format!(
                r#""node_modules/{name}":{{"version":"{version}","resolved":"https://registry.npmjs.org/{name}/-/{base}-{version}.tgz"}}"#
            )
        })
        .collect();
    format!(
        r#"{{"lockfileVersion":3,"packages":{{"":{{}},{}}}}}"#,
        entries.join(",")
    )
}

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn finding<'a>(report: &'a serde_json::Value, id: &str) -> Option<&'a serde_json::Value> {
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == id)
}

fn lookup_status<'a>(report: &'a serde_json::Value, source: &str) -> Option<&'a serde_json::Value> {
    report["lookups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["source"] == source)
}

// 정상 응답을 주는 가짜 서버의 mock 모음입니다. 각 mock은 몇 번 불렸는지 확인할 수 있습니다.
struct FakeSources {
    querybatch: mockito::Mock,
}

// endoflife nodejs(20은 이미 종료), osv(lodash 4.17.20에 GHSA-test-1), kev(빈 목록), epss(0.01), npm react 최신.
fn mock_healthy_sources(server: &mut mockito::Server) -> FakeSources {
    server
        .mock("GET", "/api/nodejs.json")
        .with_body(
            r#"[{"cycle":"22","eol":false,"latest":"22.1.0","lts":true},
                {"cycle":"20","eol":"2025-01-01","latest":"20.19.5","lts":"2023-10-24"}]"#,
        )
        .create();
    let querybatch = server
        .mock("POST", "/v1/querybatch")
        .with_body(r#"{"results":[{"vulns":[{"id":"GHSA-test-1"}]}]}"#)
        .create();
    server
        .mock("GET", "/v1/vulns/GHSA-test-1")
        .with_body(
            r#"{"id":"GHSA-test-1","aliases":["CVE-2099-0001"],
                "database_specific":{"severity":"HIGH"},
                "affected":[{"package":{"ecosystem":"npm","name":"lodash"},
                  "ranges":[{"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"4.17.21"}]}]}]}"#,
        )
        .create();
    server
        .mock("GET", "/kev.json")
        .with_body(r#"{"vulnerabilities":[]}"#)
        .create();
    server
        .mock("GET", "/epss")
        .match_query(mockito::Matcher::Any)
        .with_body(r#"{"data":[{"cve":"CVE-2099-0001","epss":"0.01"}]}"#)
        .create();
    server
        .mock("GET", "/react/latest")
        .with_body(r#"{"version":"19.0.0"}"#)
        .create();
    FakeSources { querybatch }
}

// 프로젝트 app: Dockerfile(node 20), package.json(react), package-lock.json(lodash). 돌려주는 값은 그 폴더입니다.
// 등록은 하지 않습니다. (설정을 먼저 쓴 뒤 등록합니다)
fn make_vulnerable_app(e: &TestEnv, root: &Path) -> PathBuf {
    let app = root.join("app");
    e.init_repo_with_commit(&app);
    std::fs::write(app.join("Dockerfile"), "FROM node:20-alpine\n").unwrap();
    std::fs::write(
        app.join("package.json"),
        r#"{"dependencies":{"react":"18.2.0"}}"#,
    )
    .unwrap();
    write_package_lock(&app, &[("lodash", "4.17.20")]);
    app
}

#[test]
fn check_reports_eol_runtime_and_vulnerable_package() {
    let e = env();
    let root = e.make_dir("projects");
    let app = make_vulnerable_app(&e, &root);
    let mut server = mockito::Server::new();
    let fake = mock_healthy_sources(&mut server);
    e.write_config(&lookup_config(&server, ""));
    e.register(&app, "personal");

    e.cmd_online()
        .arg("check")
        .assert()
        .success()
        // 머리줄 다음에 조회 줄이 나옵니다. 출처는 처음 쓴 순서입니다.
        .stdout(predicates::str::contains(
            "조회: endoflife ok · osv ok · kev ok · epss ok · npm ok",
        ));
    fake.querybatch.assert();

    let personal = read_json(&e.data().join("reports/personal.json"));
    assert_eq!(personal["schemaVersion"], 7);
    // 업그레이드·보안 칸의 판정은 Rust가 정해 보고서에 넣습니다.
    assert_eq!(
        personal["projects"][0]["verdict"],
        serde_json::json!({"upgrade": "eol", "security": "vulns", "unverifiedSources": []})
    );
    let eol = finding(&personal, "runtime.eol:app/nodejs-20").expect("runtime.eol");
    assert_eq!(eol["severity"], "high");
    let vuln = finding(&personal, "vuln.package:app/npm/lodash@4.17.20").expect("vuln");
    assert_eq!(vuln["severity"], "high");
    let evidence = vuln["evidence"].as_array().unwrap();
    assert!(
        evidence.iter().any(|v| v == "고칠 버전: 4.17.21"),
        "{evidence:?}"
    );
    // 프레임워크 최신 버전 조회도 연결돼 있습니다.
    assert!(finding(&personal, "framework.outdated:app/react").is_some());
    // 조회 기록은 모두 ok입니다.
    for source in ["osv", "endoflife", "kev", "epss", "npm"] {
        let status = lookup_status(&personal, source).unwrap_or_else(|| panic!("{source}"));
        assert_eq!(status["ok"], true, "{source}");
    }
    // 패키지는 개수만 남깁니다.
    assert_eq!(
        personal["projects"][0]["packages"],
        serde_json::json!({"total": 1, "private": 0})
    );
    let text = std::fs::read_to_string(e.data().join("reports/personal.json")).unwrap();
    assert!(!text.contains("\"packages\":[") && !text.contains("\"name\":\"lodash\""));
}

// 점검이 지은 취약점 결과가 저장된 보고서와 거르기를 지나 agent fixes의 줄이 되기까지를 한 번에 봅니다.
#[test]
fn a_checked_vulnerable_package_becomes_a_row_of_agent_fixes() {
    let e = env();
    let root = e.make_dir("projects");
    let app = make_vulnerable_app(&e, &root);
    e.git(
        &app,
        &["remote", "add", "origin", "git@example.com:demo/app.git"],
    );
    let mut server = mockito::Server::new();
    let fake = mock_healthy_sources(&mut server);
    e.write_config(&lookup_config(&server, ""));
    e.register(&app, "personal");
    e.cmd_online().arg("check").assert().success();
    fake.querybatch.assert();
    let out = e
        .cmd()
        .args(["agent", "fixes", "--json"])
        .assert()
        .success()
        .stderr("");
    let list: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    // 가짜 조회의 답: lodash 4.17.20에 GHSA-test-1(별칭 CVE-2099-0001, HIGH, 4.17.21에서 고침). 번호는 CVE 별칭으로 싣습니다.
    assert_eq!(
        list["fixes"],
        serde_json::json!([{
            "key": "fix:app/npm/lodash", "project": "app", "ecosystem": "npm", "package": "lodash",
            "version": "4.17.20", "fixed": "4.17.21", "size": "patch", "severity": "high",
            "partial": false, "ids": ["CVE-2099-0001"], "moreIds": 0, "source": "package-lock.json",
            "autoFix": "pr"
        }]),
        "{list}"
    );
    // 그 밖의 결과 둘은 runtime.eol:app/nodejs-20과 framework.outdated:app/react입니다.
    assert_eq!(
        (
            &list["manual"],
            &list["notes"],
            &list["others"],
            &list["withheld"],
            &list["cut"]
        ),
        (
            &serde_json::json!([]),
            &serde_json::json!([]),
            &serde_json::json!(2),
            &serde_json::json!({"accepted": 0}),
            &serde_json::json!(0)
        ),
        "{list}"
    );
    assert!(list["reportAt"].is_string(), "{list}");
}

#[test]
fn check_survives_lookup_failures() {
    let e = env();
    let root = e.make_dir("projects");
    let app = make_vulnerable_app(&e, &root);
    e.git(
        &app,
        &[
            "remote",
            "add",
            "origin",
            "https://demo:fake-token@example.com/demo/app.git",
        ],
    );
    let mut server = mockito::Server::new();
    server
        .mock("GET", mockito::Matcher::Any)
        .with_status(500)
        .create();
    server
        .mock("POST", mockito::Matcher::Any)
        .with_status(500)
        .create();
    e.write_config(&lookup_config(&server, ""));
    e.register(&app, "personal");

    e.cmd_online()
        .arg("check")
        .assert()
        .success()
        .stdout(predicates::str::contains("osv 실패"))
        .stderr(predicates::str::contains("osv"));

    let personal = read_json(&e.data().join("reports/personal.json"));
    for source in ["osv", "endoflife", "npm"] {
        let f = finding(&personal, &format!("lookup.failed:{source}"))
            .unwrap_or_else(|| panic!("lookup.failed:{source} 없음"));
        assert_eq!(f["severity"], "medium");
        assert_eq!(f["category"], "ops");
        assert_eq!(f["title"], "공개 정보 조회 실패");
        assert_eq!(f["scope"], "personal");
        assert!(f.get("group").is_none() && f["project"].is_null());
        let evidence = f["evidence"][0].as_str().unwrap();
        assert!(evidence.starts_with(&format!("{source}: ")), "{evidence}");
        assert_eq!(lookup_status(&personal, source).unwrap()["ok"], false);
    }
    // git 점검 결과(토큰)는 그대로 나옵니다.
    assert!(finding(&personal, "git.token-in-remote:app").is_some());
    // 회사 프로젝트도 장비 프로그램도 없으니 회사 보고서는 어떤 출처도 쓰지 않았습니다.
    // 조회 기록과 조회 실패는 그 출처를 쓴 범위의 보고서에만 들어갑니다.
    let local = read_json(&e.data().join("reports/local.json"));
    assert!(finding(&local, "lookup.failed:osv").is_none());
    assert_eq!(local["lookups"], serde_json::json!([]));
}

// 어떤 요청이 와도 안 되는 가짜 서버입니다. 불린 횟수가 0이어야 합니다.
fn forbid_all_requests(server: &mut mockito::Server) -> (mockito::Mock, mockito::Mock) {
    let get = server
        .mock("GET", mockito::Matcher::Any)
        .match_query(mockito::Matcher::Any)
        .expect(0)
        .create();
    let post = server
        .mock("POST", mockito::Matcher::Any)
        .expect(0)
        .create();
    (get, post)
}

#[test]
fn offline_check_makes_no_requests() {
    let e = env();
    let root = e.make_dir("projects");
    let app = make_vulnerable_app(&e, &root);
    e.git(
        &app,
        &[
            "remote",
            "add",
            "origin",
            "https://demo:fake-token@example.com/demo/app.git",
        ],
    );
    let mut server = mockito::Server::new();
    let (get, post) = forbid_all_requests(&mut server);
    e.write_config(&lookup_config(&server, ""));
    e.register(&app, "personal");

    e.cmd_online()
        .args(["check", "--offline"])
        .assert()
        .success()
        .stdout(predicates::str::contains("endoflife 오프라인"));
    get.assert();
    post.assert();

    // 오프라인 기록은 조회 기록에는 남고, 조회 실패 finding은 만들지 않습니다.
    let personal = read_json(&e.data().join("reports/personal.json"));
    let status = lookup_status(&personal, "endoflife").expect("endoflife 기록");
    assert_eq!(status["ok"], false);
    assert_eq!(status["error"], "오프라인이라 조회하지 않음");
    assert!(
        personal["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| !f["id"].as_str().unwrap().starts_with("lookup.failed"))
    );
    assert!(finding(&personal, "git.token-in-remote:app").is_some());
}

#[test]
fn offline_env_var_works_like_the_flag() {
    let e = env();
    let root = e.make_dir("projects");
    let app = make_vulnerable_app(&e, &root);
    let mut server = mockito::Server::new();
    let (get, post) = forbid_all_requests(&mut server);
    e.write_config(&lookup_config(&server, ""));
    e.register(&app, "personal");
    // cmd()는 SYSTEM_OPS_OFFLINE=1이 들어 있는 기본 환경입니다. 옵션은 주지 않습니다.
    e.cmd().arg("check").assert().success();
    get.assert();
    post.assert();
}

// check의 --offline 도움말은 다른 장비도 읽지 않는다고 말합니다.
#[test]
fn check_help_says_offline_reads_no_other_device() {
    let e = env();
    let out = e.cmd().args(["check", "--help"]).assert().success();
    let help = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(
        help.contains(
            "네트워크를 쓰지 않습니다 (캐시만 쓰고, git ls-remote도 다른 장비 읽기도 하지 않습니다)"
        ),
        "{help}"
    );
}

#[test]
fn second_check_uses_cache() {
    let e = env();
    let root = e.make_dir("projects");
    let app = make_vulnerable_app(&e, &root);
    let mut server = mockito::Server::new();
    let fake = mock_healthy_sources(&mut server);
    e.write_config(&lookup_config(&server, ""));
    e.register(&app, "personal");

    e.cmd_online().arg("check").assert().success();
    e.cmd_online().arg("check").assert().success();
    // 두 번 점검했지만 osv에는 한 번만 물었습니다.
    fake.querybatch.expect(1).assert();
    // 캐시 폴더는 데이터 폴더 아래에 있습니다.
    assert!(e.data().join("cache").is_dir());
}

// 마지막 요청 본문을 기록하는 querybatch mock입니다. (본문 목록, mock)
fn recording_querybatch(
    server: &mut mockito::Server,
) -> (std::sync::Arc<std::sync::Mutex<Vec<String>>>, mockito::Mock) {
    let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let mock = server
        .mock("POST", "/v1/querybatch")
        .with_body_from_request(move |request| {
            let body = String::from_utf8_lossy(request.body().unwrap()).to_string();
            seen.lock().unwrap().push(body);
            br#"{"results":[{}]}"#.to_vec()
        })
        .create();
    (bodies, mock)
}

// 폴더 아래 모든 파일의 내용에 text가 들어 있는지 봅니다.
fn dir_contains(dir: &Path, text: &str) -> bool {
    std::fs::read_dir(dir).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        if path.is_dir() {
            dir_contains(&path, text)
        } else {
            String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains(text)
        }
    })
}

#[test]
fn company_private_package_never_requested() {
    let e = env();
    let root = e.make_dir("work");
    let svc = root.join("svc");
    e.init_repo_with_commit(&svc);
    write_package_lock(&svc, &[("lodash", "4.17.20"), ("@corp/ui", "1.0.0")]);
    let mut server = mockito::Server::new();
    // 공개 패키지 lodash 하나만 물어야 하므로 결과도 하나입니다.
    let (bodies, querybatch) = recording_querybatch(&mut server);
    e.write_config(&lookup_config(
        &server,
        "[security]\nprivate_name_patterns = [\"@corp/\"]\n",
    ));
    e.register(&svc, "company");

    e.cmd_online().arg("check").assert().success();
    querybatch.assert();
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].contains("lodash"), "{}", bodies[0]);
    assert!(!bodies[0].contains("@corp"), "{}", bodies[0]);

    let local = read_json(&e.data().join("reports/local.json"));
    let unverifiable = finding(&local, "vuln.unverifiable:svc").expect("unverifiable");
    assert_eq!(unverifiable["severity"], "low");
    assert_eq!(unverifiable["evidence"][0], "비공개 패키지 1개");
    assert_eq!(
        local["projects"][0]["packages"],
        serde_json::json!({"total": 2, "private": 1})
    );
    // 이름은 보고서와 캐시 어디에도 남지 않습니다.
    let local_text = std::fs::read_to_string(e.data().join("reports/local.json")).unwrap();
    assert!(!local_text.contains("@corp"));
    assert!(!dir_contains(&e.data(), "@corp"));
}

// 옛 판(3) 보고서는 없는 것으로 보고, 점검이 경고 없이 새 판으로 다시 씁니다. 옛 내용은 이어 가지 않습니다.
#[test]
fn old_report_is_ignored_and_rewritten() {
    let e = env();
    let app = e.make_dir("one").join("app");
    let old = e.make_dir("two").join("old");
    e.init_repo_with_commit(&app);
    e.init_repo_with_commit(&old);
    e.write_config("[claude]\nenabled = false\n");
    // 이 장비가 없으면 프로그램 점검을 건너뛴다는 경고가 나므로 등록해 둡니다. (아래는 다른 경고가 없음을 봅니다)
    e.register_this_device("demo-mac", "pc", "company");
    e.register(&app, "personal");
    e.register(&old, "personal");
    // 판 3이 쓰던 모양입니다. 그룹 칸이 있고 프로젝트 줄에 점검 시각이 없습니다.
    let reports = e.data().join("reports");
    std::fs::create_dir_all(&reports).unwrap();
    std::fs::write(
        reports.join("personal.json"),
        r#"{"schemaVersion":3,"file":"personal","generatedAt":"2026-11-02T00:00:00Z",
            "checkedGroups":["two"],"groupCheckedAt":{"two":"2026-11-02T00:00:00Z"},
            "projects":[{"group":"two","scope":"personal","name":"old","relPath":"old",
              "kind":"internal","isGit":true,
              "stack":{"runtimes":[],"frameworks":[],"lockfiles":[]},"git":null}],
            "programs":[],
            "findings":[{"id":"git.token-in-remote:two/old","scope":"personal","menu":"project",
              "severity":"urgent","category":"secrets","group":"two","project":"old","host":null,
              "title":"원격 주소에 토큰이 들어 있음","detail":"","evidence":[],"suggestion":null,
              "firstSeen":"2026-11-02T00:00:00Z","lastSeen":"2026-11-02T00:00:00Z"}]}"#,
    )
    .unwrap();
    // 읽기 명령에는 옛 판 보고서가 없는 것과 같습니다.
    e.cmd()
        .args(["report", "--file", "personal"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("저장된 보고서가 없습니다"));

    // app 하나만 점검합니다. 옛 보고서를 읽지 못했다는 경고는 없습니다.
    e.cmd()
        .args(["check", "--project", "app"])
        .assert()
        .success()
        .stderr(predicates::str::contains("경고").not());
    let personal = read_json(&reports.join("personal.json"));
    assert_eq!(personal["schemaVersion"], 7);
    // 옛 판의 old 줄과 결과는 이어 가지 않습니다.
    let names: Vec<&str> = personal["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["app"]);
    let text = std::fs::read_to_string(reports.join("personal.json")).unwrap();
    for old in ["two/old", "checkedGroups", "groupCheckedAt", "relPath"] {
        assert!(!text.contains(old), "{old}: {text}");
    }
    // report는 새 결과를 보입니다.
    e.cmd()
        .args(["report", "--file", "personal", "--json"])
        .assert()
        .success()
        .stdout(predicates::str::contains("\"schemaVersion\":7"))
        .stdout(predicates::str::contains("\"name\":\"app\""));
}

#[test]
fn personal_report_has_no_plugin_paths_or_device_programs() {
    let e = env();
    let app = e.make_dir("projects").join("app");
    e.init_repo_with_commit(&app);
    let plugin_dir = e.make_dir("plugins/tool-a");
    e.init_repo_with_commit(&plugin_dir);
    // 회사 도구 tool-b의 폴더는 없습니다. (찾을 수 없음 결과가 생깁니다)
    let missing_dir = e.path("plugins/tool-b");
    let mut server = mockito::Server::new();
    let (get, post) = forbid_all_requests(&mut server);
    let plugins = format!(
        "[[items]]\nkind = \"tool\"\nname = \"tool-a\"\nscope = \"personal\"\npath = \"{}\"\n\
         [[items]]\nkind = \"tool\"\nname = \"tool-b\"\nscope = \"company\"\npath = \"{}\"\n\
         [[items]]\nkind = \"program\"\nname = \"git\"\n",
        plugin_dir.display(),
        missing_dir.display()
    );
    // 장비 프로그램은 등록한 git 하나만 봅니다. 개인 보고서에는 들어가면 안 됩니다.
    let config = lookup_config(&server, &plugins);
    e.write_config(&config);
    e.register_this_device("demo-mac", "pc", "company");
    e.register(&app, "personal");

    e.cmd().arg("check").assert().success();
    get.assert();
    post.assert();

    let personal_text = std::fs::read_to_string(e.data().join("reports/personal.json")).unwrap();
    let personal: serde_json::Value = serde_json::from_str(&personal_text).unwrap();
    // 개인 플러그인만, 경로 없이 들어갑니다.
    let names: Vec<&str> = personal["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["tool-a"]);
    assert_eq!(personal["plugins"][0]["kind"], "tool");
    // 줄에는 그 항목이 있는 장비의 이름이 붙습니다. (회사 장비의 개인 도구라도 붙습니다)
    assert_eq!(personal["plugins"][0]["device"], "demo-mac");
    for text in [plugin_dir.to_str().unwrap(), "tool-b"] {
        assert!(!personal_text.contains(text), "{text}");
    }
    assert_eq!(personal["devices"], serde_json::json!([]), "{personal}");
    // 회사 보고서에는 회사 도구, 못 찾았다는 finding, 장비 프로그램이 있습니다.
    let local = read_json(&e.data().join("reports/local.json"));
    assert_eq!(local["plugins"][0]["name"], "tool-b");
    assert_eq!(local["plugins"][0]["device"], "demo-mac");
    let missing =
        finding(&local, "plugin.missing:demo-mac/tool/tool-b").expect("찾을 수 없음 결과");
    assert_eq!(missing["host"], "demo-mac", "{missing}");
    assert_eq!(local["devices"][0]["programs"][0]["name"], "git");
    // git은 최신 버전을 묻는 곳이 없어 상태가 unknown(최신 확인 안 함)입니다.
    assert_eq!(local["devices"][0]["programs"][0]["status"], "unknown");
    let local_text = std::fs::read_to_string(e.data().join("reports/local.json")).unwrap();
    assert!(!local_text.contains(plugin_dir.to_str().unwrap()));
    assert!(!local_text.contains(missing_dir.to_str().unwrap()));
}

// 동기화 확인은 없어졌습니다. `--sync`는 모르는 옵션이라 점검하지 않고 실패합니다.
#[test]
fn check_has_no_sync_option() {
    let e = env();
    e.cmd()
        .args(["check", "--sync"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--sync"));
    assert!(!e.data().join("reports").exists());
}

// 점검은 등록한 장비를 모두 봅니다. 장비 하나만 고르는 `--device`는 모르는 옵션이라 점검하지 않고 실패합니다.
#[test]
fn check_has_no_device_option() {
    let e = env();
    e.cmd()
        .args(["check", "--device", "demo-mini"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--device"));
    assert!(!e.data().join("reports").exists());
}

// CLI는 사용자 터미널에 쓰므로 오류 글에 실제 폴더 경로가 그대로 있어야 합니다. (경로 가리기는 화면 API에서만)
#[test]
fn cli_check_errors_show_real_path() {
    let e = env();
    let app = e.home().join("code/app");
    e.init_repo_with_commit(&app);
    e.register(&app, "personal");
    // 보고서 폴더 자리에 파일이 있어 보고서를 쓰지 못합니다.
    std::fs::write(e.data().join("reports"), "x").unwrap();
    e.cmd()
        .args(["check"])
        .assert()
        .failure()
        .code(1)
        .stderr(predicates::str::contains(format!(
            "오류: 폴더를 만들 수 없습니다: {}",
            e.data().join("reports").display()
        )));
}

// --help 의 명령 목록에 있는 이름들입니다. ("  이름  설명" 모양의 줄에서 이름만 읽고, 이어지는 설명 줄은 건너뜁니다)
fn listed_commands(e: &TestEnv) -> Vec<String> {
    let out = e.cmd().arg("--help").assert().success();
    let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    text.lines()
        .skip_while(|l| !l.starts_with("Commands:"))
        .skip(1)
        .take_while(|l| l.starts_with("  "))
        .filter(|l| !l.starts_with("   "))
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .collect()
}

#[test]
fn help_lists_only_the_remaining_commands() {
    let e = env();
    assert_eq!(
        listed_commands(&e),
        [
            "check", "report", "project", "handoff", "device", "item", "update", "agent",
            "schedule", "identity", "ui", "help"
        ]
    );
}

// 뺀 명령과 옵션은 목록에 없고, 불러도 조용히 성공하지 않습니다.
#[test]
fn removed_commands_are_rejected() {
    let e = env();
    let listed = listed_commands(&e);
    for name in [
        "launchd", "cron", "sync", "remote", "gate", "issues", "group", "run",
    ] {
        assert!(!listed.iter().any(|c| c == name), "{name}: {listed:?}");
        e.cmd()
            .arg(name)
            .assert()
            .code(2)
            .stderr(predicate::str::contains("unrecognized subcommand"));
    }
    e.cmd()
        .args(["check", "--group", "x"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--group"));
    // 아무것도 점검하지 않았습니다.
    assert!(!e.data().join("reports").exists());

    // 인자를 붙여 부르거나 도움말로 찾아도 같습니다. 설정을 읽기 전에 끝나므로 풀 수 없는 설정 파일이 있어도 답이 같고,
    // 설정 파일의 글은 그대로이며 데이터 폴더에는 아무것도 생기지 않습니다.
    let config = "demo = [";
    e.write_config(config);
    let calls: [&[&str]; 4] = [
        &["run"],
        &["run", "--offline"],
        &["run", "--help"],
        &["help", "run"],
    ];
    for args in calls {
        e.cmd()
            .args(args)
            .assert()
            .code(2)
            .stdout("")
            .stderr(predicate::str::contains("unrecognized subcommand"));
    }
    assert_eq!(e.config_text(), config);
    let left: Vec<_> = std::fs::read_dir(e.data())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

// ---- 프로젝트 등록 ----

// project add <폴더>는 원격과 하위 폴더를 폴더에서 읽습니다. 이름은 폴더 이름이고 폴더는 `~/…`로 저장합니다.
#[test]
fn project_add_reads_the_remote_from_the_folder_and_lists_it() {
    let e = env();
    let blog = e.home().join("code/demo-blog");
    e.init_repo_with_remote(&blog, "git@example.com:demo/demo-blog.git");
    e.add_login("demo");
    e.register(&blog, "personal");
    assert_eq!(
        e.project_list_json(),
        serde_json::json!([{
            "name": "demo-blog",
            "scope": "personal",
            "remote": "git@example.com:demo/demo-blog.git",
            "path": "~/code/demo-blog",
        }])
    );
    // 상대 경로는 실행한 폴더 기준입니다. 이름과 종류를 줄 수 있습니다.
    // current_dir()는 심볼릭 링크가 풀린 경로(macOS의 /private/var/…)를 돌려주므로 HOME도 링크를 푼 경로로 맞춥니다.
    let home = std::fs::canonicalize(e.home()).unwrap();
    let notes = home.join("code/notes");
    std::fs::create_dir_all(&notes).unwrap();
    e.cmd()
        .current_dir(&notes)
        .env("HOME", &home)
        .args(["project", "add", ".", "--scope", "company"])
        .args(["--name", "데모 노트", "--kind", "service"])
        .assert()
        .success();
    e.cmd().args(["project", "list"]).assert().success().stdout(
        "demo-blog\t개인\tgit@example.com:demo/demo-blog.git\t~/code/demo-blog\tauto_fix pr\n\
             데모 노트\t회사\t원격 없음\t~/code/notes\t종류 service\n",
    );
}

// 빈 폴더나 공백뿐인 폴더는 실행한 폴더로 읽지 않고 거절합니다. (project add "", project edit --path "")
// 실행한 폴더는 시험의 임시 홈 안에 둡니다. 빈 글이 그 폴더로 읽히면 그 저장소가 등록되거나 프로젝트의 폴더가 바뀝니다.
#[test]
fn project_add_and_edit_refuse_a_blank_folder() {
    let e = env();
    // current_dir()는 심볼릭 링크가 풀린 경로(macOS의 /private/var/…)를 돌려주므로 HOME도 링크를 푼 경로로 맞춥니다.
    let home = std::fs::canonicalize(e.home()).unwrap();
    let notes = home.join("code/demo-notes");
    let other = home.join("code/demo-other");
    e.init_repo_with_remote(&notes, "https://example.com/demo/demo-notes.git");
    e.init_repo_with_remote(&other, "https://example.com/demo/demo-other.git");
    let cmd = |cwd: &Path| {
        let mut cmd = e.cmd();
        cmd.current_dir(cwd).env("HOME", &home);
        cmd
    };
    for blank in ["", "  "] {
        cmd(&notes)
            .args(["project", "add", blank, "--scope", "company"])
            .assert()
            .failure()
            .code(1)
            .stdout("")
            .stderr("오류: 폴더를 입력하세요\n");
    }
    assert_eq!(e.config_text(), "");

    cmd(&notes)
        .args(["project", "add", ".", "--scope", "company"])
        .assert()
        .success();
    let saved = e.config_text();
    assert!(saved.contains("path = \"~/code/demo-notes\""), "{saved}");
    for blank in ["", "  "] {
        cmd(&other)
            .args(["project", "edit", "demo-notes", "--path", blank])
            .assert()
            .failure()
            .code(1)
            .stdout("")
            .stderr("오류: 폴더를 입력하세요\n");
    }
    assert_eq!(e.config_text(), saved);
}

#[test]
fn project_add_refuses_a_personal_scope_for_a_foreign_owner() {
    let e = env();
    let lib = e.home().join("code/acme-lib");
    e.init_repo_with_remote(&lib, "git@example.com:acme/acme-lib.git");
    e.add_login("demo");
    let before = e.config_text();
    e.cmd()
        .args([
            "project",
            "add",
            lib.to_str().unwrap(),
            "--scope",
            "personal",
        ])
        .assert()
        .failure()
        .code(1)
        .stderr(predicates::str::contains(
            "오류: 원격 주소의 주인(acme)이 개인 계정 목록에 없습니다",
        ));
    assert_eq!(e.config_text(), before);
    // 회사로는 등록할 수 있습니다.
    e.register(&lib, "company");
}

#[test]
fn project_add_refuses_a_folder_with_remotes_but_no_origin_until_one_is_named() {
    let e = env();
    let two = e.home().join("code/two");
    e.init_repo_with_commit(&two);
    e.git(
        &two,
        &["remote", "add", "up", "https://example.com/acme/up.git"],
    );
    e.git(
        &two,
        &["remote", "add", "down", "https://example.com/acme/down.git"],
    );
    let add = || {
        let mut cmd = e.cmd();
        cmd.args([
            "project",
            "add",
            two.to_str().unwrap(),
            "--scope",
            "company",
        ]);
        cmd
    };
    add()
        .assert()
        .failure()
        .code(1)
        .stderr(predicates::str::contains("쓸 원격을 고르세요: down, up"));
    assert!(e.config_text().is_empty());
    add().args(["--remote-name", "up"]).assert().success();
    assert_eq!(
        e.project_list_json()[0]["remote"],
        "https://example.com/acme/up.git"
    );
    // 이렇게 등록한 폴더도 점검에서 건너뛰지 않습니다.
    e.cmd().arg("check").assert().success();
    let local = read_json(&e.data().join("reports/local.json"));
    assert_eq!(row(&local, "two")["skipped"], serde_json::Value::Null);
}

// 훑을 폴더에 폴더가 셋 있어도 등록한 하나만 점검합니다. 나머지 폴더 이름은 보고서 어디에도 없습니다.
#[test]
fn only_registered_projects_are_checked() {
    let e = env();
    let code = e.home().join("code");
    for name in ["alpha-registered", "beta-unlisted", "gamma-unlisted"] {
        e.init_repo_with_commit(&code.join(name));
    }
    e.cmd()
        .args(["project", "root", "add", code.to_str().unwrap()])
        .assert()
        .success();
    e.register(&code.join("alpha-registered"), "personal");
    e.cmd().arg("check").assert().success();
    let personal = read_json(&e.data().join("reports/personal.json"));
    let local = read_json(&e.data().join("reports/local.json"));
    assert_eq!(names(&personal), ["alpha-registered"]);
    assert!(names(&local).is_empty());
    for file in ["personal.json", "local.json"] {
        let text = e.report_text(file);
        for other in ["beta-unlisted", "gamma-unlisted"] {
            assert!(!text.contains(other), "{other}: {text}");
        }
    }
}

// 설정 파일을 손으로 고쳐 개인 계정 목록에 없는 주인의 저장소를 개인으로 적으면, 그 프로젝트만 막히고 나머지는 돕니다.
#[test]
fn a_blocked_project_is_left_out_of_both_reports_and_the_rest_are_checked() {
    let e = env();
    let ok = e.home().join("code/ok-app");
    e.init_repo_with_commit(&ok);
    let foreign = e.home().join("code/foreign-app");
    e.init_repo_with_remote(&foreign, "git@example.com:acme/foreign-app.git");
    e.write_config(
        "[identity]\npersonal_github_logins = [\"demo\"]\n\n\
         [[projects]]\nname = \"ok-app\"\nscope = \"personal\"\npath = \"~/code/ok-app\"\n\n\
         [[projects]]\nname = \"foreign-app\"\nscope = \"personal\"\n\
         remote = \"git@example.com:acme/foreign-app.git\"\npath = \"~/code/foreign-app\"\n",
    );
    e.cmd()
        .arg("check")
        .assert()
        .success()
        .code(0)
        .stderr(predicates::str::contains(
            "경고: 막힌 프로젝트라 점검하지 않습니다: foreign-app",
        ));
    assert_eq!(
        names(&read_json(&e.data().join("reports/personal.json"))),
        ["ok-app"]
    );
    for file in ["personal.json", "local.json"] {
        assert!(!e.report_text(file).contains("foreign-app"), "{file}");
    }
    e.cmd()
        .args(["project", "list"])
        .assert()
        .success()
        .stdout(predicates::str::contains(
            "foreign-app\t개인\tgit@example.com:acme/foreign-app.git\t~/code/foreign-app\t\
             auto_fix pr\t막힘: 원격 주소의 주인(acme)이 개인 계정 목록에 없습니다",
        ));
    let list = e.project_list_json();
    assert_eq!(
        list[1]["blocked"],
        "원격 주소의 주인(acme)이 개인 계정 목록에 없습니다"
    );
    assert!(list[0].get("blocked").is_none(), "{list}");
}

#[test]
fn a_folder_whose_remote_changed_is_skipped_without_naming_the_new_address() {
    let e = env();
    let app = e.home().join("code/app");
    e.init_repo_with_remote(&app, "git@example.com:demo/app.git");
    e.add_login("demo");
    e.register(&app, "personal");
    e.cmd().arg("check").assert().success();
    e.git(
        &app,
        &[
            "remote",
            "set-url",
            "origin",
            "git@example.com:acme/secret-new.git",
        ],
    );
    let out = e.cmd().args(["check", "--json"]).assert().success();
    let personal = read_json(&e.data().join("reports/personal.json"));
    assert_eq!(row(&personal, "app")["skipped"], "remoteChanged");
    assert!(finding(&personal, "project.remote-changed:app").is_some());
    let output = out.get_output();
    for text in [
        e.report_text("personal.json"),
        e.report_text("local.json"),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    ] {
        assert!(
            !text.contains("secret-new") && !text.contains("acme"),
            "{text}"
        );
    }
}

#[test]
fn a_folder_that_gained_a_remote_is_skipped_too() {
    let e = env();
    let app = e.home().join("code/app");
    e.init_repo_with_commit(&app);
    e.register(&app, "personal");
    e.git(
        &app,
        &["remote", "add", "origin", "git@example.com:acme/new.git"],
    );
    e.cmd().arg("check").assert().success();
    let personal = read_json(&e.data().join("reports/personal.json"));
    assert_eq!(row(&personal, "app")["skipped"], "remoteChanged");
}

#[test]
fn project_add_without_a_remote_is_registered_and_says_so() {
    let e = env();
    let app = e.home().join("code/app");
    e.init_repo_with_commit(&app);
    e.cmd()
        .args([
            "project",
            "add",
            app.to_str().unwrap(),
            "--scope",
            "personal",
        ])
        .assert()
        .success()
        .code(0)
        .stderr("원격이 없는 저장소입니다\n");
    e.cmd()
        .args(["project", "list"])
        .assert()
        .success()
        .stdout("app\t개인\t원격 없음\t~/code/app\tauto_fix pr\n");
}

// 손으로 쓴 설정: 개인 demo-blog(auto_fix를 적음)·demo-notes, 회사 demo-api(넘길 곳을 적음)·demo-lib, 넘길 곳 demo-service.
const KEYED: &str = "[[projects]]\nname = \"demo-blog\"\nscope = \"personal\"\npath = \"~/code/demo-blog\"\nauto_fix = \"pr\"\n\n[[projects]]\nname = \"demo-notes\"\nscope = \"personal\"\npath = \"~/code/demo-notes\"\n\n[[projects]]\nname = \"demo-api\"\nscope = \"company\"\npath = \"~/work/demo-api\"\nhandoff = \"demo-service\"\n\n[[projects]]\nname = \"demo-lib\"\nscope = \"company\"\npath = \"~/work/demo-lib\"\n\n[[handoffs]]\nname = \"demo-service\"\n";

fn add_by_remote(e: &TestEnv, name: &str, url: &str, scope: &str, extra: &[&str]) {
    e.cmd()
        .args([
            "project", "add", "--remote", url, "--name", name, "--scope", scope,
        ])
        .args(extra)
        .assert()
        .success();
}

#[test]
fn project_add_and_edit_take_auto_fix_and_handoff() {
    let e = env();
    e.add_login("demo");
    add_by_remote(
        &e,
        "demo-blog",
        "git@example.com:demo/demo-blog.git",
        "personal",
        &["--auto-fix", "pr"],
    );
    add_by_remote(
        &e,
        "demo-api",
        "https://example.com/demo-corp/demo-api.git",
        "company",
        &[],
    );
    assert!(
        e.config_text().contains("auto_fix = \"pr\""),
        "{}",
        e.config_text()
    );
    e.cmd()
        .args(["handoff", "add", "demo-service"])
        .assert()
        .success();
    e.cmd()
        .args(["project", "edit", "demo-api", "--handoff", "demo-service"])
        .assert()
        .success();
    assert!(
        e.config_text().contains("handoff = \"demo-service\""),
        "{}",
        e.config_text()
    );
    e.cmd()
        .args(["project", "edit", "demo-blog", "--no-auto-fix"])
        .assert()
        .success();
    e.cmd()
        .args(["project", "edit", "demo-api", "--no-handoff"])
        .assert()
        .success();
    let text = e.config_text();
    assert!(
        !text.contains("auto_fix") && !text.contains("handoff = ") && text.contains("[[handoffs]]"),
        "{text}"
    );
}

#[test]
fn project_edit_refuses_both_forms_of_one_key() {
    let e = env();
    e.write_config(KEYED);
    for both in [
        ["--auto-fix", "pr", "--no-auto-fix"],
        ["--handoff", "demo-service", "--no-handoff"],
    ] {
        // 모르는 옵션의 끝남(2)이 아니라 두 옵션이 함께 쓰일 수 없다는 글로 끝남을 본다.
        e.cmd()
            .args(["project", "edit", "demo-blog"])
            .args(both)
            .assert()
            .code(2)
            .stdout("")
            .stderr(
                predicate::str::contains("cannot be used with")
                    .and(predicate::str::contains(both[0]))
                    .and(predicate::str::contains(both[2])),
            );
    }
    assert_eq!(e.config_text(), KEYED);
}

#[test]
fn project_edit_with_a_bad_auto_fix_ends_with_the_table_text() {
    let e = env();
    e.write_config(KEYED);
    e.cmd()
        .args(["project", "edit", "demo-notes", "--auto-fix", "merge"])
        .assert()
        .code(1)
        .stdout("")
        .stderr("오류: 이 값은 아직 쓸 수 없습니다: auto_fix = \"merge\" (머지와 반영은 뒤 단계에서 만듭니다)\n");
    assert_eq!(e.config_text(), KEYED);
}

#[test]
fn project_list_shows_auto_fix_and_handoff() {
    let e = env();
    e.write_config(KEYED);
    assert_eq!(
        stdout_lines(&e.cmd().args(["project", "list"]).assert().success()),
        [
            "demo-blog\t개인\t원격 없음\t~/code/demo-blog\tauto_fix pr",
            "demo-notes\t개인\t원격 없음\t~/code/demo-notes\tauto_fix pr",
            "demo-api\t회사\t원격 없음\t~/work/demo-api\t넘길 곳 demo-service",
            "demo-lib\t회사\t원격 없음\t~/work/demo-lib"
        ]
    );
    let json = e.project_list_json(); // 적은 키만, 적힌 그대로
    assert_eq!(
        (
            json[0]["auto_fix"].as_str(),
            json[1].get("auto_fix"),
            json[2]["handoff"].as_str(),
            json[3].get("handoff")
        ),
        (Some("pr"), None, Some("demo-service"), None)
    );
    // 구분에 맞지 않게 손으로 적은 칸은 글 꼴에 없고 --json에는 있다(검사에 걸린 설정도 목록은 보인다).
    e.write_config(
        "[[projects]]\nname = \"demo-lib\"\nscope = \"company\"\npath = \"~/work/demo-lib\"\nauto_fix = \"merge\"\n",
    );
    assert_eq!(
        stdout_lines(&e.cmd().args(["project", "list"]).assert().success()),
        ["demo-lib\t회사\t원격 없음\t~/work/demo-lib"]
    );
    assert_eq!(e.project_list_json()[0]["auto_fix"], "merge");
}

#[test]
fn project_edit_scope_prints_the_cleared_line_on_stderr() {
    let e = env();
    e.add_login("demo");
    add_by_remote(
        &e,
        "demo-blog",
        "git@example.com:demo/demo-blog.git",
        "personal",
        &["--auto-fix", "pr"],
    );
    e.cmd()
        .args(["project", "edit", "demo-blog", "--scope", "company"])
        .assert()
        .success()
        .stdout("")
        .stderr("구분을 바꿔 지운 칸: auto_fix\n");
    e.cmd()
        .args(["project", "edit", "demo-blog", "--scope", "personal"])
        .assert()
        .success()
        .stdout("")
        .stderr(""); // 지울 것이 없다
}

const BLOG_SSH: &str = "git@example.com:demo/demo-blog.git";

#[test]
fn project_add_and_edit_take_a_key_and_list_shows_it() {
    let e = env();
    e.add_login("demo");
    add_by_remote(
        &e,
        "demo-blog",
        BLOG_SSH,
        "personal",
        &["--key", "~/.ssh/demo-blog-read"],
    );
    let line =
        "demo-blog\t개인\tgit@example.com:demo/demo-blog.git\t이 장비에 폴더 없음\tauto_fix pr";
    let list = || stdout_lines(&e.cmd().args(["project", "list"]).assert().success());
    assert_eq!(list(), [format!("{line}\t열쇠 ~/.ssh/demo-blog-read")]);
    assert_eq!(e.project_list_json()[0]["key"], "~/.ssh/demo-blog-read");
    e.cmd()
        .args([
            "project",
            "edit",
            "demo-blog",
            "--key",
            "~/.ssh/demo-blog-2",
        ])
        .assert()
        .success()
        .stdout("")
        .stderr("");
    assert_eq!(e.project_list_json()[0]["key"], "~/.ssh/demo-blog-2");
    e.cmd()
        .args(["project", "edit", "demo-blog", "--no-key"])
        .assert()
        .success()
        .stderr("");
    assert_eq!(
        (list(), e.project_list_json()[0].get("key").cloned()),
        (vec![line.to_string()], None)
    );
}

#[test]
fn project_edit_tells_the_cleared_key_lines_on_stderr() {
    let e = env();
    e.add_login("demo");
    add_by_remote(
        &e,
        "demo-blog",
        BLOG_SSH,
        "personal",
        &["--auto-fix", "pr", "--key", "~/.ssh/demo-blog-read"],
    );
    e.cmd()
        .args(["project", "edit", "demo-blog", "--scope", "company"])
        .assert()
        .code(0)
        .stdout("")
        .stderr("구분을 바꿔 지운 칸: auto_fix, key\n");
    e.cmd()
        .args(["project", "edit", "demo-blog", "--scope", "personal"])
        .assert()
        .success()
        .stderr("");
    e.cmd()
        .args([
            "project",
            "edit",
            "demo-blog",
            "--key",
            "~/.ssh/demo-blog-read",
        ])
        .assert()
        .success()
        .stderr("");
    let dir = e.home().join("code/demo-blog");
    e.init_repo_with_remote(&dir, BLOG_SSH);
    e.cmd()
        .args([
            "project",
            "edit",
            "demo-blog",
            "--path",
            dir.to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout("")
        .stderr("폴더를 적어 지운 칸: key\n");
    assert!(!e.config_text().contains("key ="), "{}", e.config_text());
}

#[test]
fn project_add_with_a_bad_key_exits_1_with_the_check_text() {
    let e = env();
    e.add_login("demo");
    let before = e.config_text();
    e.cmd()
        .args([
            "project",
            "add",
            "--remote",
            BLOG_SSH,
            "--name",
            "demo-blog",
            "--scope",
            "personal",
            "--key",
            "~/.ssh/id_ed25519",
        ])
        .assert()
        .code(1)
        .stdout("")
        .stderr("오류: 기본 이름의 열쇠 파일은 적을 수 없습니다: demo-blog (이 프로젝트만 읽는 열쇠를 따로 만듭니다)\n");
    e.cmd()
        .args([
            "project",
            "add",
            "--remote",
            "https://example.com/demo/demo-site.git",
            "--name",
            "demo-site",
            "--scope",
            "personal",
            "--key",
            "~/.ssh/demo-site-read",
        ])
        .assert()
        .code(1)
        .stdout("")
        .stderr("오류: https 주소에는 열쇠 파일을 적지 않습니다: demo-site\n");
    assert_eq!(e.config_text(), before);
}

#[test]
fn handoff_add_list_remove_round_trip() {
    let e = env();
    let list = |extra: &[&str]| {
        String::from_utf8(
            e.cmd()
                .args(["handoff", "list"])
                .args(extra)
                .assert()
                .success()
                .get_output()
                .stdout
                .clone(),
        )
        .unwrap()
    };
    assert_eq!(list(&[]), "");
    for name in ["demo-a", "demo-b"] {
        e.cmd()
            .args(["handoff", "add", name])
            .assert()
            .success()
            .stdout("")
            .stderr("");
    }
    assert_eq!(
        (list(&[]), list(&["--json"])),
        (
            "demo-a\ndemo-b\n".to_string(),
            "[\"demo-a\",\"demo-b\"]\n".to_string()
        )
    );
    e.cmd()
        .args(["handoff", "remove", "demo-a"])
        .assert()
        .success();
    assert_eq!(list(&[]), "demo-b\n");
    e.cmd()
        .args(["handoff", "remove", "demo-b"])
        .assert()
        .success();
    assert_eq!(
        (list(&[]), list(&["--json"])),
        (String::new(), "[]\n".to_string())
    );
}

#[test]
fn handoff_list_shows_names_even_when_the_config_fails_the_check() {
    // 나41
    let e = env();
    e.write_config(&format!("{KEYED}\n[defaults]\nauto_fix = \"merge\"\n"));
    e.cmd()
        .args(["handoff", "list"])
        .assert()
        .code(0)
        .stdout("demo-service\n");
}

#[test]
fn handoff_remove_is_refused_while_a_project_uses_it() {
    let e = env();
    e.write_config(KEYED);
    e.cmd()
        .args(["handoff", "remove", "demo-service"])
        .assert()
        .code(1)
        .stdout("")
        .stderr("오류: 이 넘길 곳을 쓰는 프로젝트가 있습니다: demo-api\n");
    assert_eq!(e.config_text(), KEYED);
}

#[test]
fn a_missing_folder_is_skipped_and_the_rest_are_checked() {
    let e = env();
    let keep = e.home().join("code/keep");
    let gone = e.home().join("code/gone");
    e.init_repo_with_commit(&keep);
    e.init_repo_with_commit(&gone);
    e.register(&keep, "personal");
    e.register(&gone, "personal");
    std::fs::remove_dir_all(&gone).unwrap();
    e.cmd().arg("check").assert().success().code(0);
    let personal = read_json(&e.data().join("reports/personal.json"));
    assert_eq!(row(&personal, "gone")["skipped"], "folderMissing");
    assert_eq!(row(&personal, "keep")["skipped"], serde_json::Value::Null);
    assert!(finding(&personal, "project.folder-missing:gone").is_some());
    assert!(!e.report_text("personal.json").contains("code/gone"));
}

#[test]
fn editing_scope_to_company_removes_the_results_from_the_personal_report_at_once() {
    let e = env();
    let app = e.home().join("code/secret-app");
    // 원격 주소의 토큰 결과가 하나 생기는 저장소입니다.
    e.init_repo_with_remote(&app, "https://ghp_tok999@github.com/demo/secret-app.git");
    e.add_login("demo");
    e.register(&app, "personal");
    e.cmd().arg("check").assert().success();
    let personal = e.report_text("personal.json");
    assert!(
        personal.contains("git.token-in-remote:secret-app"),
        "{personal}"
    );

    e.cmd()
        .args(["project", "edit", "secret-app", "--scope", "company"])
        .assert()
        .success();
    // 점검을 다시 돌리기 전인데 개인 보고서에 그 이름이 없습니다.
    let personal = e.report_text("personal.json");
    assert!(!personal.contains("secret-app"), "{personal}");
    assert_eq!(e.project_list_json()[0]["scope"], "company");
    // 다음 점검부터는 회사 보고서에 들어갑니다.
    e.cmd().arg("check").assert().success();
    assert!(
        e.report_text("local.json")
            .contains("git.token-in-remote:secret-app")
    );
    assert!(!e.report_text("personal.json").contains("secret-app"));
}

#[test]
fn removing_a_project_removes_its_results_at_once() {
    let e = env();
    let leaving = e.home().join("code/leaving-app");
    let staying = e.home().join("code/staying-app");
    e.init_repo_with_remote(
        &leaving,
        "https://ghp_tok999@github.com/demo/leaving-app.git",
    );
    e.init_repo_with_commit(&staying);
    e.add_login("demo");
    e.register(&leaving, "personal");
    e.register(&staying, "personal");
    e.cmd().arg("check").assert().success();
    assert!(e.report_text("personal.json").contains("leaving-app"));

    e.cmd()
        .args(["project", "remove", "leaving-app"])
        .assert()
        .success();
    let personal = read_json(&e.data().join("reports/personal.json"));
    assert_eq!(names(&personal), ["staying-app"]);
    assert!(!e.report_text("personal.json").contains("leaving-app"));
    assert!(!e.config_text().contains("leaving-app"));
    // 폴더는 그대로입니다. 이미 지운 이름은 찾을 수 없습니다.
    assert!(leaving.is_dir());
    e.cmd()
        .args(["project", "remove", "leaving-app"])
        .assert()
        .failure()
        .code(1)
        .stderr(predicates::str::contains(
            "프로젝트를 찾을 수 없습니다: leaving-app",
        ));
}

#[test]
fn renaming_a_project_drops_the_old_results() {
    let e = env();
    let app = e.home().join("code/app");
    e.init_repo_with_remote(&app, "https://ghp_tok999@github.com/demo/app.git");
    e.add_login("demo");
    e.register(&app, "personal");
    e.cmd().arg("check").assert().success();
    assert!(
        e.report_text("personal.json")
            .contains("git.token-in-remote:app")
    );

    e.cmd()
        .args(["project", "edit", "app", "--name", "renamed-app"])
        .assert()
        .success();
    let personal = read_json(&e.data().join("reports/personal.json"));
    assert!(names(&personal).is_empty());
    assert!(finding(&personal, "git.token-in-remote:app").is_none());
    // 다음 점검은 새 이름으로 씁니다.
    e.cmd().arg("check").assert().success();
    let personal = read_json(&e.data().join("reports/personal.json"));
    assert_eq!(names(&personal), ["renamed-app"]);
    assert!(finding(&personal, "git.token-in-remote:renamed-app").is_some());
}

// 점검이 check.lock을 쥐고 있는 동안에는 등록을 고치거나 지우지 못합니다. 설정과 보고서는 그대로입니다.
#[test]
fn registration_changes_are_refused_while_a_check_is_running() {
    let e = env();
    let app = e.home().join("code/app");
    e.init_repo_with_commit(&app);
    e.register(&app, "personal");
    e.cmd().arg("check").assert().success();
    let (config, personal) = (e.config_text(), e.report_text("personal.json"));

    // 다른 점검(다른 프로세스)이 잠금을 잡은 상황입니다.
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(e.data().join("check.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    for args in [
        vec!["project", "remove", "app"],
        vec!["project", "edit", "app", "--scope", "company"],
    ] {
        e.cmd()
            .args(&args)
            .assert()
            .failure()
            .code(1)
            .stderr(predicates::str::contains(
                "오류: 다른 점검이 이미 돌고 있습니다",
            ));
    }
    assert_eq!(e.config_text(), config);
    assert_eq!(e.report_text("personal.json"), personal);

    // 잠금이 풀리면 지울 수 있습니다. 다른 시험이 같은 순간에 띄운 자식 프로세스가 exec 직전까지
    // 서술자의 사본을 쥐고 있을 수 있어서, 닫기 전에 먼저 풉니다.
    lock.unlock().unwrap();
    drop(lock);
    e.cmd()
        .args(["project", "remove", "app"])
        .assert()
        .success();
    assert!(e.project_list_json().as_array().unwrap().is_empty());
}

#[test]
fn identity_remove_is_refused_while_a_personal_project_uses_the_login() {
    let e = env();
    let blog = e.home().join("code/blog");
    e.init_repo_with_remote(&blog, "git@example.com:demo/blog.git");
    e.add_login("demo");
    e.register(&blog, "personal");
    let before = e.config_text();
    e.cmd()
        .args(["identity", "remove", "demo"])
        .assert()
        .failure()
        .code(1)
        .stderr(predicates::str::contains(
            "오류: 개인 프로젝트 blog이(가) 쓰고 있는 계정입니다",
        ));
    assert_eq!(e.config_text(), before);
    e.cmd()
        .args(["identity", "list"])
        .assert()
        .success()
        .stdout("demo\n");
    // 회사로 바꾸면 그 계정을 뺄 수 있습니다.
    e.cmd()
        .args(["project", "edit", "blog", "--scope", "company"])
        .assert()
        .success();
    e.cmd()
        .args(["identity", "remove", "demo"])
        .assert()
        .success();
    e.cmd()
        .args(["identity", "list", "--json"])
        .assert()
        .success()
        .stdout("[]\n");
}

// 다른 프로세스가 설정 저장의 잠금을 쥐고 있으면 저장하는 명령은 윗값(3초)까지 기다린 뒤 아무것도 쓰지 않고 1로 끝난다.
#[test]
fn a_save_that_cannot_take_the_save_lock_ends_with_1_and_changes_nothing() {
    let e = env();
    e.add_login("demo-first");
    let before = e.config_text();
    let lock_file = e.path("config").join("save.lock");
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_file)
        .unwrap();
    lock.try_lock().unwrap();
    let busy = "오류: 저장하지 않았습니다. 다른 명령이나 화면 서버가 설정을 저장하고 있습니다. 잠시 뒤에 다시 하세요\n";
    let add = ["identity", "add", "demo-second"];
    e.cmd()
        .args(add)
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains(busy));
    assert_eq!(e.config_text(), before);
    lock.unlock().unwrap();
    drop(lock);
    // 풀린 뒤에는 저장된다. (기다려서 쥐므로 다시 해 볼 것이 없다)
    e.cmd().args(add).assert().success();
    assert!(e.config_text().contains("demo-second"));
}

// 그룹을 쓰던 옛 설정입니다. (가짜 값)
const OLD_CONFIG: &str = r#"
[[groups]]
name = "mine"
path = "~/code"
scope = "personal"
exclude = ["archive"]
tracker = "linear"

[[groups]]
name = "work"
path = "~/work"
scope = "company"

[[projects]]
group = "mine"
project = "demo-api"
kind = "service"

[[accepted]]
id = "vuln.package:mine/demo-api/npm/lodash"
reason = "demo"
"#;

// 옛 설정으로 처음 실행하면 멈추지 않고, 등록한 프로젝트는 0개이며, 안내 셋을 stderr에 찍습니다.
// 옛 그룹 폴더의 저장소는 추천에 나오고, 제외 목록에 있던 것은 숨긴 후보입니다. 읽기만 해서는 설정 파일이 바뀌지 않습니다.
#[test]
fn old_config_starts_with_no_projects_and_prints_the_notices() {
    let e = env();
    e.init_repo_with_commit(&e.home().join("code/demo-api"));
    e.init_repo_with_commit(&e.home().join("code/archive"));
    // 저장소도 아니고 스택도 없는 폴더는 추천에 나오지 않습니다.
    std::fs::create_dir_all(e.home().join("code/photos")).unwrap();
    std::fs::create_dir_all(e.home().join("work")).unwrap();
    e.write_config(OLD_CONFIG);

    e.cmd()
        .args(["project", "list", "--json"])
        .assert()
        .success()
        .stdout("[]\n")
        .stderr(
            "옛 그룹 2개의 폴더를 훑을 폴더로 옮겼습니다. 등록한 프로젝트는 0개에서 시작합니다. 추천에서 골라 등록하세요\n\
             옛 종류 지정 1개는 옮기지 않았습니다. 등록할 때 종류를 다시 적으세요\n\
             수용 항목 1개가 옛 모양입니다. 새 결과 이름과 맞지 않습니다\n",
        );
    let suggested = e.cmd().args(["project", "suggest"]).assert().success();
    let text = String::from_utf8_lossy(&suggested.get_output().stdout).to_string();
    assert!(text.contains("demo-api\t~/code/demo-api"), "{text}");
    assert!(
        !text.contains("archive") && !text.contains("photos"),
        "{text}"
    );
    e.cmd()
        .args(["project", "suggest", "--hidden"])
        .assert()
        .success()
        .stdout(predicates::str::contains("archive\t~/code/archive"))
        .stdout(predicates::str::contains("\t숨김"));
    // 읽기만 했으므로 옛 설정 그대로입니다. 점검도 멈추지 않습니다.
    assert_eq!(e.config_text(), OLD_CONFIG);
    e.cmd().arg("check").assert().success();
    assert!(names(&read_json(&e.data().join("reports/personal.json"))).is_empty());
}

// 더 쓰지 않는 [server]·[github]의 글입니다. 예전에 검사에서 멈추던 값(홈 밖의 path, owner/name 꼴이 아닌 repos,
// 상대 경로의 token_file)이 들어 있고, [[server.projects]]의 이름은 등록한 프로젝트의 이름입니다.
fn old_tables(project: &str) -> String {
    format!(
        "\n[server]\nscan_dirs = [\"~/demo-apps\"]\n\n[[server.projects]]\nname = \"{project}\"\npath = \"/srv/{project}\"\nrepos = [\"demo owner/{project}\"]\n\n[github]\ntoken_file = \"demo-token\"\n"
    )
}

// 명령 하나를 돌려 (종료 코드, 표준 출력, stderr)를 돌려줍니다.
fn run_out(e: &TestEnv, args: &[&str]) -> (Option<i32>, String, String) {
    let out = e.cmd().args(args).output().unwrap();
    (
        out.status.code(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

// stderr의 줄 가운데 더 쓰지 않는다는 안내만 고릅니다.
fn retired_lines(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|line| line.contains("더 쓰지 않습니다"))
        .collect()
}

// 설정 폴더의 파일(폴더는 건너뜁니다) 가운데 글에 [server나 [github가 든 것의 이름을 이름 차례로 돌려줍니다.
fn config_files_with_old_tables(e: &TestEnv) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(e.path("config"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .filter(|path| {
            let bytes = std::fs::read(path).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            text.contains("[server") || text.contains("[github")
        })
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

// 더 쓰지 않는 [server]·[github]가 남은 설정에서도 명령이 멈추지 않습니다. 설정을 읽는 명령은 stderr에 안내 한 줄을
// 먼저 찍고, 표준 출력과 종료 코드는 두 표가 없을 때와 같습니다. 읽기만 하는 명령과 점검은 설정 파일을 고치지 않고,
// report도 안내를 한 번 찍습니다. 저장하는 명령 뒤에는 두 표도 안내도 없습니다.
// 저장하는 명령은 두 표가 든 글을 설정 폴더의 다른 파일로도 남기지 않습니다.
// [[server.projects]]에 이름이 적힌 프로젝트도 이름을 바꾸고 지울 수 있습니다.
#[test]
fn old_server_and_github_tables_print_one_notice_and_do_not_stop_commands() {
    let both = "[server]·[github]는 더 쓰지 않습니다. 다음에 저장할 때 지워집니다";
    let server_only = "[server]는 더 쓰지 않습니다. 다음에 저장할 때 지워집니다";
    let e = env();
    let blog = e.home().join("code/demo-blog");
    e.init_repo_with_commit(&blog);
    e.register(&blog, "personal");

    // 두 표가 없을 때의 결과를 먼저 적어 둡니다.
    let reads: [&[&str]; 5] = [
        &["project", "list", "--json"],
        &["project", "list"],
        &["device", "list"],
        &["item", "list"],
        &["identity", "list"],
    ];
    let plain: Vec<_> = reads.iter().map(|args| run_out(&e, args)).collect();

    let tables = format!("{}{}", e.config_text(), old_tables("demo-blog"));
    e.write_config(&tables);
    for (args, (code, stdout, stderr)) in reads.iter().zip(&plain) {
        assert_eq!(*code, Some(0), "{args:?}: {stderr}");
        assert_eq!(
            run_out(&e, args),
            (*code, stdout.clone(), format!("{both}\n{stderr}")),
            "{args:?}"
        );
    }
    assert_eq!(e.config_text(), tables);

    // 점검은 예전에 검사에서 멈추던 값에서 멈추지 않고, 안내는 한 번만 찍습니다. 설정 파일은 그대로입니다.
    let (code, _, stderr) = run_out(&e, &["check"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(retired_lines(&stderr), [both], "{stderr}");
    assert_eq!(e.config_text(), tables);
    // report도 설정을 읽어 안내를 한 번 찍습니다.
    let (code, _, stderr) = run_out(&e, &["report"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(retired_lines(&stderr), [both], "{stderr}");

    // 이름 바꾸기는 저장하는 명령입니다. 안내를 한 번 찍고, 저장한 글에는 두 표가 없습니다.
    // 저장하기 전에 두 표가 든 파일은 손으로 붙여 쓴 설정 파일 하나이고, 저장한 뒤에는 설정 폴더의 어느 파일에도 없습니다.
    assert_eq!(config_files_with_old_tables(&e), ["config.toml"]);
    let rename = ["project", "edit", "demo-blog", "--name", "demo-site"];
    assert_eq!(
        run_out(&e, &rename),
        (Some(0), String::new(), format!("{both}\n"))
    );
    let saved = e.config_text();
    assert!(saved.contains("name = \"demo-site\""), "{saved}");
    assert!(
        !saved.contains("[server") && !saved.contains("[github"),
        "{saved}"
    );
    assert_eq!(config_files_with_old_tables(&e), Vec::<String>::new());
    assert_eq!(run_out(&e, &["project", "list", "--json"]).2, "");

    // 지우기도 같습니다.
    e.write_config(&format!("{}{}", e.config_text(), old_tables("demo-site")));
    assert_eq!(
        run_out(&e, &["project", "remove", "demo-site"]),
        (Some(0), String::new(), format!("{both}\n"))
    );
    let saved = e.config_text();
    assert!(
        !saved.contains("[server") && !saved.contains("[github"),
        "{saved}"
    );
    assert_eq!(config_files_with_old_tables(&e), Vec::<String>::new());
    assert_eq!(
        run_out(&e, &["project", "list", "--json"]),
        (Some(0), "[]\n".to_string(), String::new())
    );

    // 표가 아닌 값도 맨 위에 키가 있는 것입니다. 명령이 멈추지 않고, 저장하면 그 줄이 사라집니다.
    e.write_config(&format!("server = 3\n{}", e.config_text()));
    assert_eq!(
        run_out(&e, &["project", "list", "--json"]),
        (Some(0), "[]\n".to_string(), format!("{server_only}\n"))
    );
    let (code, _, stderr) = run_out(&e, &["check"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(retired_lines(&stderr), [server_only], "{stderr}");
    e.add_login("demo");
    let saved = e.config_text();
    assert!(
        !saved.lines().any(|line| line.starts_with("server")),
        "{saved}"
    );
    assert_eq!(run_out(&e, &["project", "list", "--json"]).2, "");
}

// 훑을 폴더와 숨긴 후보를 명령으로 고칩니다. 추천은 아무것도 쓰지 않습니다.
#[test]
fn scan_folders_and_hidden_candidates_from_the_command_line() {
    let e = env();
    let code = e.home().join("code");
    e.init_repo_with_remote(
        &code.join("demo-notes"),
        "git@example.com:demo/demo-notes.git",
    );
    e.add_login("demo");
    let project = |args: &[&str]| {
        let mut cmd = e.cmd();
        cmd.arg("project").args(args);
        cmd
    };
    project(&["root", "add", "~/nope"])
        .assert()
        .failure()
        .code(1)
        .stderr(predicates::str::contains("폴더를 찾을 수 없습니다: ~/nope"));
    project(&["root", "add", code.to_str().unwrap()])
        .assert()
        .success();
    let config = e.config_text();
    let out = project(&["suggest", "--json"]).assert().success();
    let found: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(found["missingRoots"], serde_json::json!([]));
    let candidate = &found["candidates"][0];
    assert_eq!(candidate["name"], "demo-notes");
    assert_eq!(candidate["path"], "~/code/demo-notes");
    assert_eq!(candidate["guessedScope"], "personal");
    assert_eq!(e.config_text(), config);

    project(&["hide", "~/code/demo-notes"]).assert().success();
    project(&["suggest"]).assert().success().stdout("");
    project(&["unhide", "~/code/demo-notes"]).assert().success();
    project(&["suggest"])
        .assert()
        .success()
        .stdout(predicates::str::contains("demo-notes\t~/code/demo-notes"));

    // 훑을 폴더 아래의 저장소를 도구로 등록하면 프로젝트 추천에서 빠집니다. (한 폴더는 프로젝트나 도구 하나로만)
    let kit = code.join("demo-kit");
    e.init_repo_with_remote(&kit, "git@example.com:demo/demo-kit.git");
    project(&["suggest"])
        .assert()
        .success()
        .stdout(predicates::str::contains("demo-kit\t~/code/demo-kit"));
    e.register_this_device("demo-mac", "pc", "company");
    e.cmd()
        .args(["item", "add", "tool", kit.to_str().unwrap()])
        .assert()
        .success();
    let out = project(&["suggest"]).assert().success();
    let lines = stdout_lines(&out);
    assert!(!lines.iter().any(|l| l.contains("demo-kit")), "{lines:#?}");
    assert!(
        lines.iter().any(|l| l.starts_with("demo-notes\t")),
        "{lines:#?}"
    );
    project(&["root", "remove", "~/code"]).assert().success();
    project(&["suggest", "--json"])
        .assert()
        .success()
        .stdout("{\"candidates\":[],\"missingRoots\":[]}\n");
}

// 프로젝트의 글 목록과 글 추천도 칸의 제어 문자를 그대로 찍지 않고 풀어 씁니다. (탭은 `\t`, 줄바꿈은 `\n`, ESC는 `\u{1b}`)
// 손으로 적은 프로젝트의 폴더와 기준 가지, 훑을 폴더 아래 폴더의 이름이 그런 경우입니다. JSON에는 값이 그대로 있습니다.
#[test]
fn project_list_and_suggest_text_escape_control_characters() {
    let e = env();
    let odd = "demo\tkit\u{1b}[2J";
    e.init_repo_with_commit(&e.home().join("code").join(odd));
    e.write_config(
        "[[projects]]\nname = \"demo-app\"\nscope = \"company\"\npath = \"~/apps/demo\\napp\"\nbase = \"ma\\u001bin\"\n\n[suggest]\nroots = [\"~/code\"]\n",
    );

    let listed = e.cmd().args(["project", "list"]).assert().success();
    assert!(!listed.get_output().stdout.contains(&0x1b));
    assert_eq!(
        stdout_lines(&listed),
        ["demo-app\t회사\t원격 없음\t~/apps/demo\\napp\t기준 ma\\u{1b}in"]
    );
    assert_eq!(e.project_list_json()[0]["path"], "~/apps/demo\napp");

    let suggested = e.cmd().args(["project", "suggest"]).assert().success();
    assert!(!suggested.get_output().stdout.contains(&0x1b));
    assert_eq!(
        stdout_lines(&suggested),
        ["demo\\tkit\\u{1b}[2J\t~/code/demo\\tkit\\u{1b}[2J\t원격 없음\t-\t추정 회사"]
    );
    let out = e
        .cmd()
        .args(["project", "suggest", "--json"])
        .assert()
        .success();
    let found: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(found["candidates"][0]["name"], odd);
    assert_eq!(found["candidates"][0]["path"], format!("~/code/{odd}"));
}

// origin이 있는 폴더는 origin으로 등록하고 점검합니다. 다른 원격을 --remote-name 으로 고르면 거절합니다.
#[test]
fn a_folder_with_origin_is_registered_and_checked_with_origin() {
    let e = env();
    let forked = e.home().join("code/forked");
    e.init_repo_with_remote(&forked, "https://example.com/acme/forked.git");
    e.git(
        &forked,
        &[
            "remote",
            "add",
            "up",
            "https://example.com/acme/upstream.git",
        ],
    );
    let add = || {
        let mut cmd = e.cmd();
        cmd.args([
            "project",
            "add",
            forked.to_str().unwrap(),
            "--scope",
            "company",
        ]);
        cmd
    };
    add()
        .args(["--remote-name", "up"])
        .assert()
        .failure()
        .code(1)
        .stderr(predicates::str::contains(
            "오류: 이 폴더에는 origin이 있어 다른 원격을 고를 수 없습니다",
        ));
    assert!(e.config_text().is_empty());
    add().assert().success();
    assert_eq!(
        e.project_list_json()[0]["remote"],
        "https://example.com/acme/forked.git"
    );
    e.cmd().arg("check").assert().success();
    let local = read_json(&e.data().join("reports/local.json"));
    assert_eq!(row(&local, "forked")["skipped"], serde_json::Value::Null);
}

// ---- 장비 등록 ----

impl TestEnv {
    fn device_list_json(&self) -> serde_json::Value {
        let out = self
            .cmd()
            .args(["device", "list", "--json"])
            .assert()
            .success();
        serde_json::from_slice(&out.get_output().stdout).unwrap()
    }
}

// 장비 둘과 다른 장비의 올려도 됨 하나입니다.
const BIND_CONFIG: &str = "config_version = 1\n\n[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"personal\"\n\n[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"personal\"\n\n[[items]]\ndevice = \"demo-mini\"\nkind = \"program\"\nname = \"demo-cli\"\nupdate = \"allow\"\n";

#[test]
fn device_this_prints_the_bind_line_on_stderr() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    e.write_config(BIND_CONFIG);
    assert_eq!(
        run_out(&e, &["device", "this", "demo-mac"]),
        (
            Some(0),
            String::new(),
            "이 장비 표시를 이 기계에 묶었습니다 올려도 됨 1개를 껐습니다\n".to_string()
        )
    );
    for file in ["config/this-device", "config/this-device.bound"] {
        assert_eq!(
            std::fs::metadata(e.path(file))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600,
            "{file}"
        );
    }
    assert_eq!(
        (
            std::fs::read_to_string(e.path("config/this-device")).unwrap(),
            std::fs::read_to_string(e.path("config/this-device.bound")).unwrap()
        ),
        (
            "demo-mac\n".to_string(),
            common::bound_line(common::TEST_MACHINE, "demo-mac")
        )
    );
    assert!(!e.config_text().contains("update"), "{}", e.config_text());
}

#[test]
fn device_this_twice_says_nothing_the_second_time() {
    let e = env();
    e.write_config(BIND_CONFIG);
    assert_eq!(run_out(&e, &["device", "this", "demo-mac"]).0, Some(0));
    let before = files_in(&e.path("config"));
    assert_eq!(
        (
            run_out(&e, &["device", "this", "demo-mac"]),
            files_in(&e.path("config"))
        ),
        ((Some(0), String::new(), String::new()), before)
    );
}

#[test]
fn device_add_list_edit_remove_round_trip() {
    let e = env();
    e.cmd()
        .args([
            "device", "add", "demo-mac", "--kind", "pc", "--scope", "company", "--this",
        ])
        .assert()
        .success();
    e.cmd()
        .args([
            "device",
            "add",
            "demo home",
            "--kind",
            "server",
            "--scope",
            "personal",
        ])
        .assert()
        .success();
    e.cmd()
        .args(["device", "list"])
        .assert()
        .success()
        .stdout("demo-mac\t개발 PC\t회사\t이 장비\ndemo home\t서버\t개인\tssh 별칭 없음\n");
    e.cmd()
        .args(["device", "edit", "demo home", "--name", "demo-home"])
        .assert()
        .success();
    e.cmd()
        .args(["device", "this", "demo-home"])
        .assert()
        .success();
    let list = e.device_list_json();
    assert_eq!(list[0]["isThis"], false, "{list}");
    assert_eq!(
        list[1],
        serde_json::json!({"name": "demo-home", "kind": "server", "scope": "personal", "isThis": true, "projects": [], "items": 0})
    );
    // 이 장비는 지울 수 없고, 아닌 장비는 지워집니다.
    e.cmd()
        .args(["device", "remove", "demo-home"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "이 장비로 정한 장비는 지울 수 없습니다",
        ));
    e.cmd()
        .args(["device", "remove", "demo-mac"])
        .assert()
        .success();
    let list = e.device_list_json();
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list[0]["name"], "demo-home");
}

#[test]
fn programs_follow_this_device_and_a_scope_change_clears_them_at_once() {
    let e = env();
    e.write_config("[claude]\nenabled = false\n[[items]]\nkind = \"program\"\nname = \"git\"\n");
    e.cmd()
        .args([
            "device", "add", "demo-mac", "--kind", "pc", "--scope", "company", "--this",
        ])
        .assert()
        .success();
    e.cmd().arg("check").assert().success();
    let local = read_json(&e.data().join("reports/local.json"));
    let personal = read_json(&e.data().join("reports/personal.json"));
    assert_eq!(local["devices"][0]["programs"][0]["name"], "git", "{local}");
    assert_eq!(personal["devices"], serde_json::json!([]), "{personal}");

    // 구분을 바꾸면 점검 없이도 지난 결과가 바로 사라집니다.
    e.cmd()
        .args(["device", "edit", "demo-mac", "--scope", "personal"])
        .assert()
        .success();
    let local = read_json(&e.data().join("reports/local.json"));
    assert_eq!(local["devices"], serde_json::json!([]), "{local}");

    // 다음 점검은 개인 보고서에 넣습니다.
    e.cmd().arg("check").assert().success();
    let local = read_json(&e.data().join("reports/local.json"));
    let personal = read_json(&e.data().join("reports/personal.json"));
    assert_eq!(
        personal["devices"][0]["programs"][0]["name"], "git",
        "{personal}"
    );
    assert_eq!(local["devices"], serde_json::json!([]), "{local}");
}

#[test]
fn a_company_project_cannot_be_registered_on_a_personal_server() {
    let e = env();
    let app = e.make_dir("projects").join("app");
    e.init_repo_with_commit(&app);
    let app = app.to_str().unwrap();
    e.cmd()
        .args([
            "device",
            "add",
            "demo-home",
            "--kind",
            "server",
            "--scope",
            "personal",
        ])
        .assert()
        .success();
    e.cmd()
        .args([
            "project",
            "add",
            app,
            "--scope",
            "company",
            "--deployed",
            "demo-home",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "구분이 다른 서버입니다: demo-home",
        ));
    assert!(e.project_list_json().as_array().unwrap().is_empty());

    e.cmd()
        .args([
            "project",
            "add",
            app,
            "--scope",
            "company",
            "--deployed",
            "container",
        ])
        .assert()
        .success();
    let out = e.cmd().args(["project", "list"]).assert().success();
    let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(
        text.trim_end().ends_with("\t떠 있는 곳 클라우드 컨테이너"),
        "{text}"
    );
    let listed = e.project_list_json();
    assert_eq!(listed[0]["deployed"], "container", "{listed}");

    e.cmd()
        .args(["project", "edit", "app", "--no-deployed"])
        .assert()
        .success();
    let listed = e.project_list_json();
    assert!(listed[0].get("deployed").is_none(), "{listed}");
    assert!(!e.config_text().contains("deployed"), "{}", e.config_text());

    // --deployed와 --no-deployed는 함께 쓸 수 없습니다.
    e.cmd()
        .args([
            "project",
            "edit",
            "app",
            "--deployed",
            "container",
            "--no-deployed",
        ])
        .assert()
        .code(2);
}

#[test]
fn a_hand_edited_deployed_on_a_missing_device_stops_the_check_with_the_reason() {
    let e = env();
    e.write_config(
        "[[projects]]\nname = \"app\"\nscope = \"company\"\ndeployed = \"gone\"\n\
         [claude]\nenabled = false\n",
    );
    e.cmd()
        .arg("check")
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "떠 있는 곳: 등록하지 않은 장비입니다: gone",
        ));
    e.cmd().args(["device", "list"]).assert().success();
    let out = e.cmd().args(["project", "list"]).assert().success();
    let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(text.contains("\t떠 있는 곳 gone"), "{text}");
}

// 떠 있다고 적은 프로젝트가 있는 장비는 목록에 개수가 붙고, 지울 수 없습니다.
#[test]
fn a_device_with_deployed_projects_shows_the_count_and_cannot_be_removed() {
    let e = env();
    let app = e.make_dir("projects").join("app");
    e.init_repo_with_commit(&app);
    e.cmd()
        .args([
            "device",
            "add",
            "demo-home",
            "--kind",
            "server",
            "--scope",
            "personal",
        ])
        .assert()
        .success();
    e.cmd()
        .args([
            "project",
            "add",
            app.to_str().unwrap(),
            "--scope",
            "personal",
            "--deployed",
            "demo-home",
        ])
        .assert()
        .success();
    e.cmd()
        .args(["device", "list"])
        .assert()
        .success()
        .stdout("demo-home\t서버\t개인\tssh 별칭 없음\t프로젝트 1개\n");
    let list = e.device_list_json();
    assert_eq!(list[0]["projects"], serde_json::json!(["app"]), "{list}");
    e.cmd()
        .args(["device", "remove", "demo-home"])
        .assert()
        .failure();
}

// 장비 셋과 떠 있는 프로젝트 하나, 장비를 적은 프로그램 셋입니다. 이 장비가 될 demo-mac에도 별칭이 적혀 있습니다.
const DEVICES_WITH_SSH: &str = r#"config_version = 1

[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"
ssh = "demo-alias"

[[devices]]
name = "demo-mini"
kind = "pc"
scope = "company"
ssh = "demo-mini"

[[devices]]
name = "demo-server"
kind = "server"
scope = "personal"

[[projects]]
name = "demo-blog"
scope = "personal"
path = "~/code/demo-blog"
deployed = "demo-server"

[[items]]
device = "demo-mac"
kind = "program"
name = "node"

[[items]]
device = "demo-mac"
kind = "program"
name = "git"

[[items]]
device = "demo-mini"
kind = "program"
name = "node"
"#;

// --ssh로 별칭을 적고(앞뒤 공백은 떼고, 빈 글은 적지 않은 것) --no-ssh로 지웁니다.
// 이 장비가 될 장비에 적는 별칭과 규칙에 맞지 않는 별칭은 거절하고 설정을 그대로 둡니다. --no-ssh는 이 장비에도 됩니다.
#[test]
fn device_add_and_edit_take_an_ssh_alias_and_no_ssh_removes_it() {
    let e = env();
    let device = |args: &[&str]| e.cmd().arg("device").args(args).assert();
    device(&[
        "add", "demo-mac", "--kind", "pc", "--scope", "company", "--this",
    ])
    .success();
    device(&[
        "add",
        "demo-mini",
        "--kind",
        "pc",
        "--scope",
        "company",
        "--ssh",
        "demo-mini",
    ])
    .success();
    let text = e.config_text();
    assert!(
        text.contains(
            "name = \"demo-mini\"\nkind = \"pc\"\nscope = \"company\"\nssh = \"demo-mini\"\n"
        ),
        "{text}"
    );
    device(&[
        "add",
        "demo-server",
        "--kind",
        "server",
        "--scope",
        "personal",
        "--ssh",
        "",
    ])
    .success();
    let text = e.config_text();
    assert_eq!(text.matches("ssh = ").count(), 1, "{text}");
    for alias in [" demo-server ", ""] {
        device(&["edit", "demo-server", "--ssh", alias]).success();
        let text = e.config_text();
        assert!(
            text.contains(
                "name = \"demo-server\"\nkind = \"server\"\nscope = \"personal\"\nssh = \"demo-server\"\n"
            ),
            "{alias:?}: {text}"
        );
    }
    device(&["edit", "demo-server", "--no-ssh"]).success();
    let text = e.config_text();
    assert!(!text.contains("ssh = \"demo-server\""), "{text}");

    let before = e.config_text();
    let refusals: [(&[&str], &str); 4] = [
        (
            &["edit", "demo-mac", "--ssh", "demo-alias"],
            "이 장비에는 ssh 별칭을 적지 않습니다",
        ),
        (
            &[
                "add", "demo-new", "--kind", "pc", "--scope", "company", "--this", "--ssh",
                "demo-new",
            ],
            "이 장비에는 ssh 별칭을 적지 않습니다",
        ),
        (
            &["edit", "demo-mini", "--ssh", "demo mini"],
            "장비 demo-mini의 ssh 별칭이 올바르지 않습니다: 영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다.",
        ),
        (
            &["edit", "demo-mini", "--ssh=-demo"],
            "장비 demo-mini의 ssh 별칭이 올바르지 않습니다: 영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다.",
        ),
    ];
    for (args, refusal) in refusals {
        device(args).code(1).stderr(format!("오류: {refusal}\n"));
        assert_eq!(e.config_text(), before, "{args:?}");
    }
    device(&["edit", "demo-mac", "--no-ssh"]).success();
    assert_eq!(e.config_text(), before);
}

// --ssh와 --no-ssh는 함께 쓸 수 없고, device add에는 --no-ssh가 없습니다. 둘 다 clap이 거절합니다.
#[test]
fn device_edit_refuses_ssh_together_with_no_ssh() {
    let e = env();
    let device = |args: &[&str]| e.cmd().arg("device").args(args).assert();
    device(&[
        "add", "demo-mac", "--kind", "pc", "--scope", "company", "--this",
    ])
    .success();
    device(&[
        "add",
        "demo-mini",
        "--kind",
        "pc",
        "--scope",
        "company",
        "--ssh",
        "demo-mini",
    ])
    .success();
    let before = e.config_text();
    device(&["edit", "demo-mini", "--ssh", "demo-alias", "--no-ssh"]).code(2);
    device(&[
        "add",
        "demo-server",
        "--kind",
        "server",
        "--scope",
        "personal",
        "--no-ssh",
    ])
    .code(2);
    assert_eq!(e.config_text(), before);
    device(&["edit", "demo-mini", "--no-ssh"]).success();
    let text = e.config_text();
    assert!(!text.contains("ssh = "), "{text}");
}

// 목록은 구분 다음에 이 장비면 `이 장비`, 아니면 `ssh <별칭>`이나 `ssh 별칭 없음`을 보이고, 항목이 있으면 그 수를 보입니다.
// 목록은 설정 검사를 거치지 않으므로 규칙에 맞지 않는 별칭도 보이고, 그 안의 제어 문자는 풀어 씁니다.
#[test]
fn device_list_shows_this_device_or_the_ssh_alias_then_the_item_count() {
    let e = env();
    e.bind_this_device("demo-mac");
    let list = |config: &str| {
        e.write_config(config);
        let out = e.cmd().args(["device", "list"]).assert().success();
        String::from_utf8(out.get_output().stdout.clone()).unwrap()
    };
    assert_eq!(
        list(DEVICES_WITH_SSH),
        "demo-mac\t개발 PC\t회사\t이 장비\t항목 2개\ndemo-mini\t개발 PC\t회사\tssh demo-mini\t항목 1개\ndemo-server\t서버\t개인\tssh 별칭 없음\t프로젝트 1개\n"
    );
    let text = list(&format!(
        "{DEVICES_WITH_SSH}\n[[items]]\ndevice = \"demo-server\"\nkind = \"program\"\nname = \"node\"\n"
    ));
    assert!(
        text.ends_with("demo-server\t서버\t개인\tssh 별칭 없음\t항목 1개\t프로젝트 1개\n"),
        "{text}"
    );
    let text = list(&DEVICES_WITH_SSH.replace("ssh = \"demo-mini\"", "ssh = \"demo\\tmini\""));
    assert!(
        text.contains("demo-mini\t개발 PC\t회사\tssh demo\\tmini\t항목 1개\n"),
        "{text}"
    );
}

// --json의 장비마다 ssh는 적혀 있을 때만(이 장비여도 적힌 그대로) 있고, items는 0이어도 있습니다. 칸의 차례도 정해져 있습니다.
#[test]
fn device_list_json_has_ssh_only_when_set_and_always_items() {
    let e = env();
    e.write_config(DEVICES_WITH_SSH);
    e.bind_this_device("demo-mac");
    assert_eq!(
        e.device_list_json(),
        serde_json::json!([
            {"name": "demo-mac", "kind": "pc", "scope": "company", "isThis": true, "projects": [], "ssh": "demo-alias", "items": 2},
            {"name": "demo-mini", "kind": "pc", "scope": "company", "isThis": false, "projects": [], "ssh": "demo-mini", "items": 1},
            {"name": "demo-server", "kind": "server", "scope": "personal", "isThis": false, "projects": ["demo-blog"], "items": 0}
        ])
    );
    let out = e
        .cmd()
        .args(["device", "list", "--json"])
        .assert()
        .success();
    let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(
        text.contains(r#"{"name":"demo-mini","kind":"pc","scope":"company","isThis":false,"projects":[],"ssh":"demo-mini","items":1}"#),
        "{text}"
    );
}

// 장비 명령의 도움말은 --ssh와 (고치기에만) --no-ssh를 설명하고, 목록·고치기·지우기와 프로그램 등록의 설명 줄은 새 뜻을 말합니다.
#[test]
fn device_help_explains_the_ssh_options() {
    let e = env();
    // clap이 긴 줄을 접으므로 공백을 하나씩으로 모아 견줍니다.
    let help = |args: &[&str]| {
        let out = e.cmd().args(args).arg("--help").assert().success();
        let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let ssh = "--ssh <SSH> 그 장비에 ssh로 들어갈 때 쓰는 별칭입니다 (~/.ssh/config의 Host 이름)";
    let add = help(&["device", "add"]);
    assert!(add.contains(ssh), "{add}");
    assert!(!add.contains("--no-ssh"), "{add}");
    let edit = help(&["device", "edit"]);
    assert!(edit.contains(ssh), "{edit}");
    assert!(
        edit.contains("--no-ssh ssh 별칭을 지웁니다 (그 장비를 읽지 않습니다)"),
        "{edit}"
    );
    let device = help(&["device"]);
    for line in [
        "등록한 장비를 보여 줍니다 (이 장비 표시나 ssh 별칭, 항목 수, 떠 있는 프로젝트 수도 함께)",
        "등록한 장비를 고칩니다 (이름, 구분, ssh 별칭을 바꾸면 그 장비의 지난 결과를 바로 지웁니다)",
        "등록을 지웁니다 (이 장비, 항목을 등록한 장비, 프로젝트가 떠 있는 장비는 지울 수 없습니다)",
    ] {
        assert!(device.contains(line), "{line}: {device}");
    }
    let item_add = help(&["item", "add"]);
    assert!(
        item_add.contains("프로그램을 등록합니다 (구분은 항목이 있는 장비를 따릅니다)"),
        "{item_add}"
    );
}

// ---- 기준 가지 ----

impl TestEnv {
    // 파일들을 쓰고(없는 부모 폴더는 만듭니다) 모두 커밋합니다.
    fn commit_files(&self, dir: &Path, files: &[(&str, &str)]) {
        for (rel, body) in files {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        self.git(dir, &["add", "-A"]);
        self.commit_index(dir);
    }

    // 색인(index)에 올린 것만 커밋합니다. 이름과 메일은 커밋할 때만 줍니다.
    fn commit_index(&self, dir: &Path) {
        self.git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "demo",
            ],
        );
    }

    // 원격으로 쓰는 bare 저장소(<temp>/origin.git)의 경로 글입니다.
    fn origin(&self) -> String {
        self.path("origin.git").to_str().unwrap().to_string()
    }

    // <temp>/origin.git(bare)을 만들고 main에 files를 커밋해 보냅니다.
    // 보낸 씨앗 저장소(<temp>/seed)는 남겨, 원격에 가지를 더 보낼 때 씁니다(push_branch).
    fn make_origin(&self, files: &[(&str, &str)]) {
        self.git(
            self.dir.path(),
            &["init", "-q", "--bare", "-b", "main", &self.origin()],
        );
        let seed = self.make_dir("seed");
        self.git(&seed, &["init", "-q", "-b", "main"]);
        self.commit_files(&seed, files);
        self.git(&seed, &["push", "-q", &self.origin(), "main"]);
    }

    // 원격에 가지 branch를 main에서 만들어 files를 커밋해 보냅니다.
    fn push_branch(&self, branch: &str, files: &[(&str, &str)]) {
        let seed = self.path("seed");
        self.git(&seed, &["checkout", "-q", "-b", branch, "main"]);
        self.commit_files(&seed, files);
        self.git(&seed, &["push", "-q", &self.origin(), branch]);
    }

    // <temp>/origin.git(bare, main에 files)을 만들고 <home>/code/<name>으로 복제합니다. 복제한 폴더를 돌려줍니다.
    fn clone_with(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        self.make_origin(files);
        let dir = self.home().join("code").join(name);
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        self.git(
            self.dir.path(),
            &["clone", "-q", &self.origin(), dir.to_str().unwrap()],
        );
        dir
    }

    // 설정 파일의 프로젝트 name에 기준 가지를 손으로 적습니다.
    fn set_base(&self, name: &str, base: &str) {
        let text = self.config_text();
        let line = format!("name = \"{name}\"\n");
        assert!(text.contains(&line), "{text}");
        self.write_config(&text.replacen(&line, &format!("{line}base = \"{base}\"\n"), 1));
    }

    // 그 저장소의 상태를 한 글로 모읍니다: HEAD, status --porcelain, branch -a, .git 아래 파일 목록, FETCH_HEAD가 있는지와 수정 시각
    // 더해서 모든 ref와 그 커밋, 작업 폴더(worktree) 목록, .git 아래 항목마다 크기와 수정 시각도 적습니다.
    // .git을 먼저 훑고, 상태를 읽는 git 명령은 색인을 다시 쓰지 않게(--no-optional-locks) 돌립니다.
    fn repo_state(&self, dir: &Path) -> String {
        let git_dir = dir.join(".git");
        let mut entries = Vec::new();
        list_entries(&git_dir, &git_dir, &mut entries);
        entries.sort();
        let fetch_head = match std::fs::symlink_metadata(git_dir.join("FETCH_HEAD")) {
            Ok(meta) => format!("있음, 수정 시각 {:?}", meta.modified().unwrap()),
            Err(_) => "없음".to_string(),
        };
        let git = |args: &[&str]| {
            let mut all = vec!["--no-optional-locks"];
            all.extend_from_slice(args);
            self.git_out(dir, &all)
        };
        [
            format!(
                "HEAD: {}{}",
                git(&["rev-parse", "--symbolic-full-name", "HEAD"]),
                git(&["rev-parse", "HEAD"])
            ),
            format!(
                "status:\n{}",
                git(&[
                    "status",
                    "--porcelain",
                    "--untracked-files=all",
                    "--ignored"
                ])
            ),
            format!("branch -a:\n{}", git(&["branch", "-a"])),
            format!(
                "refs:\n{}",
                git(&["for-each-ref", "--format=%(refname) %(objectname)"])
            ),
            format!("worktree:\n{}", git(&["worktree", "list", "--porcelain"])),
            format!("FETCH_HEAD: {fetch_head}"),
            format!(".git:\n{}", entries.join("\n")),
        ]
        .join("\n")
    }
}

// 폴더 아래 항목(폴더와 파일)마다 `<종류> <root 기준 경로> <크기> <수정 시각>` 한 줄을 모읍니다. 링크는 따라가지 않습니다.
fn list_entries(root: &Path, dir: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = std::fs::symlink_metadata(&path).unwrap();
        let kind = if meta.is_dir() { "d" } else { "f" };
        out.push(format!(
            "{kind} {} {} {:?}",
            path.strip_prefix(root).unwrap().display(),
            meta.len(),
            meta.modified().unwrap()
        ));
        if meta.is_dir() {
            list_entries(root, &path, out);
        }
    }
}

// 보고서 줄의 프레임워크 이름들입니다.
fn frameworks(row: &serde_json::Value) -> Vec<String> {
    row["stack"]["frameworks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap().to_string())
        .collect()
}

// 점검은 꺼내 둔 작업 가지(work)와 고치던 파일이 아니라 받아 둔 원격의 기본 가지(origin/main)를 읽습니다.
// 그러면서 저장소는 하나도 바꾸지 않습니다. (가지, 작업 폴더, ref, .git 안의 파일, FETCH_HEAD)
// 임시 폴더에 파일을 풀지도 않습니다. (점검에만 빈 임시 폴더를 TMPDIR로 주고, 끝난 뒤에도 비어 있는지 봅니다)
#[test]
fn check_reads_the_base_branch_and_leaves_the_repository_alone() {
    let e = env();
    let app = e.clone_with("app", &[("requirements.txt", "flask==3.0.0\n")]);
    e.git(&app, &["checkout", "-q", "-b", "work"]);
    e.commit_files(&app, &[("requirements.txt", "flask==3.0.0\ndjango==5.0\n")]);
    std::fs::write(
        app.join("requirements.txt"),
        "flask==3.0.0\ndjango==5.0\nfastapi==0.100.0\n",
    )
    .unwrap();
    // 받아 온 때를 알 수 있게 한 번 받아 옵니다. (FETCH_HEAD가 생깁니다)
    e.git(&app, &["fetch", "-q", "origin"]);
    e.register(&app, "company");

    let tmp = e.make_dir("tmp");
    let before = e.repo_state(&app);
    let out = e.cmd().env("TMPDIR", &tmp).arg("check").assert().success();
    let after = e.repo_state(&app);
    // 상태에는 꺼낸 가지(work), 고치던 파일, 받아 온 기록이 들어 있습니다.
    assert!(
        before.contains("refs/heads/work")
            && before.contains(" M requirements.txt")
            && before.contains("FETCH_HEAD: 있음"),
        "{before}"
    );
    assert_eq!(before, after);
    let left: Vec<_> = std::fs::read_dir(&tmp)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "임시 폴더에 남은 것: {left:?}");

    let local = read_json(&e.data().join("reports/local.json"));
    let row = row(&local, "app");
    assert_eq!(frameworks(&row), ["flask"], "{row}");
    assert_eq!(row["git"]["from"], "remoteBase");
    assert_eq!(row["git"]["branch"], "main");
    let short = e.git_out(&app, &["rev-parse", "--short", "origin/main"]);
    assert_eq!(row["git"]["head"], short.trim());
    let stdout = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        stdout.contains(&format!("\napp: 기준 main · {}\n", short.trim())),
        "{stdout}"
    );
}

// project add·edit의 --base와 --no-base: 등록하고, 목록에서 보고, 점검이 그 가지를 읽고, 지우면 지난 결과가 바로 사라집니다.
#[test]
fn project_add_and_edit_take_a_base_branch() {
    let e = env();
    let app = e.clone_with("app", &[("requirements.txt", "flask==3.0.0\n")]);
    e.push_branch("release", &[("requirements.txt", "django==5.0\n")]);
    e.git(&app, &["fetch", "-q", "origin"]);

    e.cmd()
        .args([
            "project",
            "add",
            app.to_str().unwrap(),
            "--scope",
            "company",
        ])
        .args(["--base", "release"])
        .assert()
        .success();
    // 목록의 그 줄이 기준 가지로 끝나고, JSON에는 base 칸이 실립니다.
    let listed = e.cmd().args(["project", "list"]).assert().success();
    let stdout = String::from_utf8_lossy(&listed.get_output().stdout).to_string();
    assert!(
        stdout.starts_with("app\t회사\t") && stdout.ends_with("\t기준 release\n"),
        "{stdout}"
    );
    assert_eq!(e.project_list_json()[0]["base"], "release");

    // 점검은 적어 둔 가지를 읽습니다.
    e.cmd().arg("check").assert().success();
    let local = read_json(&e.data().join("reports/local.json"));
    assert_eq!(row(&local, "app")["git"]["branch"], "release");

    // --no-base는 칸을 지우고, 점검하지 않아도 보고서의 그 줄이 바로 사라집니다.
    e.cmd()
        .args(["project", "edit", "app", "--no-base"])
        .assert()
        .success();
    assert!(e.project_list_json()[0].get("base").is_none());
    let local = read_json(&e.data().join("reports/local.json"));
    assert!(!names(&local).contains(&"app".to_string()), "{local}");
    let listed = e.cmd().args(["project", "list"]).assert().success();
    let stdout = String::from_utf8_lossy(&listed.get_output().stdout).to_string();
    assert!(!stdout.contains("기준"), "{stdout}");

    // 받아 둔 적 없는 가지는 거절하고, 설정은 그대로입니다.
    e.cmd()
        .args(["project", "edit", "app", "--base", "nope"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("받아 둔 가지가 없습니다: nope"));
    assert!(e.project_list_json()[0].get("base").is_none());

    // 둘은 함께 쓸 수 없습니다. (clap 오류, 종료 코드 2)
    e.cmd()
        .args(["project", "edit", "app", "--base", "main", "--no-base"])
        .assert()
        .failure()
        .code(2);
    assert!(e.project_list_json()[0].get("base").is_none());
}

#[test]
fn a_written_base_is_read_instead_of_the_default() {
    let e = env();
    let app = e.clone_with("app", &[("requirements.txt", "flask==3.0.0\n")]);
    e.push_branch("release", &[("requirements.txt", "django==5.0\n")]);
    e.git(&app, &["fetch", "-q", "origin"]);
    e.register(&app, "company");
    e.set_base("app", "release");

    e.cmd().arg("check").assert().success();
    let local = read_json(&e.data().join("reports/local.json"));
    let row = row(&local, "app");
    assert_eq!(frameworks(&row), ["django"], "{row}");
    assert_eq!(row["git"]["branch"], "release");
}

// 적어 둔 기준 가지를 받아 둔 적이 없으면 폴더(flask가 있음)로 물러나지 않고 점검하지 못한 줄이 됩니다.
#[test]
fn a_written_base_that_is_not_there_skips_the_project_without_reading_the_folder() {
    let e = env();
    let app = e.clone_with("app", &[("requirements.txt", "flask==3.0.0\n")]);
    e.register(&app, "company");
    e.set_base("app", "nope");

    e.cmd().arg("check").assert().success().code(0);
    let local = read_json(&e.data().join("reports/local.json"));
    let row = row(&local, "app");
    assert_eq!(row["skipped"], "baseNotFetched");
    assert_eq!(row["stack"]["frameworks"], serde_json::json!([]));
    let f = finding(&local, "project.base-missing:app").expect("project.base-missing:app");
    assert_eq!(f["evidence"], serde_json::json!(["기준 가지: nope"]));
}

// 원격의 기본 가지를 모르는 저장소(origin/HEAD 없음)는 폴더 그대로 읽고, 글 출력에서 기준 가지를 적으라고 알립니다.
#[test]
fn a_repository_whose_default_branch_is_unknown_is_read_as_the_folder() {
    let e = env();
    e.make_origin(&[("requirements.txt", "flask==3.0.0\n")]);
    let app = e.home().join("code/app");
    std::fs::create_dir_all(&app).unwrap();
    e.git(&app, &["init", "-q", "-b", "main"]);
    e.git(&app, &["remote", "add", "origin", &e.origin()]);
    // 새 git은 받아 올 때 origin/HEAD를 만들기도 해서, 만들지 않게 하고 받아 옵니다.
    e.git(
        &app,
        &[
            "-c",
            "remote.origin.followRemoteHEAD=never",
            "fetch",
            "-q",
            "origin",
        ],
    );
    std::fs::write(app.join("requirements.txt"), "django==5.0\n").unwrap();
    e.register(&app, "company");

    let out = e.cmd().arg("check").assert().success();
    let local = read_json(&e.data().join("reports/local.json"));
    let row = row(&local, "app");
    assert_eq!(row["git"]["from"], "folder");
    assert_eq!(frameworks(&row), ["django"], "{row}");
    let stdout = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        stdout.contains("\napp: 폴더 그대로 (기준 가지를 알 수 없습니다. 기준 가지를 적으세요)\n"),
        "{stdout}"
    );
}

// 기준 가지를 읽을 때도 작업 폴더에만 있는 레지스트리 설정(.npmrc)이 비공개 scope를 정합니다.
// 그 scope의 패키지 이름은 조회 서버로 가지 않습니다.
#[test]
fn an_untracked_npmrc_in_the_working_folder_still_hides_private_packages() {
    let e = env();
    let lock = package_lock_text(&[("@corp/ui", "1.0.0"), ("left-pad", "1.3.0")]);
    let app = e.clone_with("app", &[("package-lock.json", &lock)]);
    std::fs::write(
        app.join(".npmrc"),
        "@corp:registry=https://npm.example.com/\n",
    )
    .unwrap();
    let mut server = mockito::Server::new();
    let (bodies, querybatch) = recording_querybatch(&mut server);
    e.write_config(&lookup_config(&server, ""));
    e.register(&app, "company");

    e.cmd_online().arg("check").assert().success();
    querybatch.assert();
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].contains("left-pad"), "{}", bodies[0]);
    assert!(!bodies[0].contains("@corp/ui"), "{}", bodies[0]);

    let local = read_json(&e.data().join("reports/local.json"));
    let row = row(&local, "app");
    assert_eq!(row["git"]["from"], "remoteBase");
    assert_eq!(row["packages"]["private"], 1);
}

// 공개 레지스트리에서 받은 @corp/ui와 left-pad가 든 pnpm-lock.yaml입니다. (tarball 주소가 없으면 공개로 읽힙니다)
const PNPM_CORP_AND_LEFT_PAD: &str = "\
lockfileVersion: '9.0'

packages:

  '@corp/ui@1.0.0':
    resolution: {integrity: sha512-demo}

  left-pad@1.3.0:
    resolution: {integrity: sha512-demo}
";

// 작업 가지에서 폴더를 옮겨 기준 가지와 배치가 달라도, 작업 폴더에만 있는 설정(.npmrc)이 비공개 scope를 정합니다.
// 기준 가지의 lock 파일 옆(apps/web)에는 작업 폴더의 설정이 없지만, 그 scope의 패키지 이름은 조회 서버로 가지 않습니다.
#[test]
fn an_untracked_npmrc_in_a_moved_working_folder_still_hides_private_packages() {
    let e = env();
    let app = e.clone_with(
        "app",
        &[("apps/web/pnpm-lock.yaml", PNPM_CORP_AND_LEFT_PAD)],
    );
    let mut server = mockito::Server::new();
    let (bodies, querybatch) = recording_querybatch(&mut server);
    e.write_config(&lookup_config(&server, ""));
    e.register(&app, "company");
    // 작업 가지에서 apps/web을 apps/frontend로 옮겨 커밋하고, 그 폴더에 추적하지 않는 설정을 둡니다.
    e.git(&app, &["checkout", "-q", "-b", "work"]);
    e.git(&app, &["mv", "apps/web", "apps/frontend"]);
    e.commit_index(&app);
    std::fs::write(
        app.join("apps/frontend/.npmrc"),
        "@corp:registry=https://npm.corp.example/\n",
    )
    .unwrap();
    assert!(!app.join("apps/web").exists());

    e.cmd_online().arg("check").assert().success();
    querybatch.assert();
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].contains("left-pad"), "{}", bodies[0]);
    assert!(!bodies[0].contains("@corp/ui"), "{}", bodies[0]);

    let local = read_json(&e.data().join("reports/local.json"));
    let row = row(&local, "app");
    assert_eq!(row["git"]["from"], "remoteBase");
    assert_eq!(row["packages"]["private"], 1);
}

// 저장소의 하위 폴더에 등록한 프로젝트는 기준 가지의 그 폴더를 읽습니다. 작업 가지가 그 폴더를 추적하지 않아도 됩니다.
// 작업 폴더의 그 하위 폴더에만 있는 설정(.npmrc)이 비공개 scope를 정하고, 그 이름은 조회 서버로 가지 않습니다.
#[test]
fn a_sub_folder_project_reads_its_folder_on_the_base_and_keeps_private_packages_private() {
    let e = env();
    let app = e.clone_with(
        "app",
        &[
            (
                "apps/web/package.json",
                r#"{"dependencies":{"vue":"3.4.0"}}"#,
            ),
            ("apps/web/pnpm-lock.yaml", PNPM_CORP_AND_LEFT_PAD),
        ],
    );
    let web = app.join("apps/web");
    let mut server = mockito::Server::new();
    let (bodies, querybatch) = recording_querybatch(&mut server);
    e.write_config(&lookup_config(&server, ""));
    e.register(&web, "company");
    assert!(
        e.config_text().contains("subdir = \"apps/web\"\n"),
        "{}",
        e.config_text()
    );
    // 작업 가지에서는 그 폴더를 색인에서 빼고(파일은 폴더에 남습니다) 커밋한 뒤, 다른 프레임워크로 고치고 설정을 둡니다.
    e.git(&app, &["checkout", "-q", "-b", "work"]);
    e.git(&app, &["rm", "-r", "-q", "--cached", "apps/web"]);
    e.commit_index(&app);
    std::fs::write(
        web.join("package.json"),
        r#"{"dependencies":{"svelte":"4.2.0"}}"#,
    )
    .unwrap();
    std::fs::write(
        web.join(".npmrc"),
        "@corp:registry=https://npm.corp.example/\n",
    )
    .unwrap();
    assert!(
        e.git_out(&app, &["ls-files", "apps/web"]).is_empty(),
        "작업 가지가 그 폴더를 추적하지 않아야 합니다"
    );

    e.cmd_online().arg("check").assert().success();
    querybatch.assert();
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].contains("left-pad"), "{}", bodies[0]);
    assert!(!bodies[0].contains("@corp/ui"), "{}", bodies[0]);

    let local = read_json(&e.data().join("reports/local.json"));
    let row = row(&local, "web");
    assert_eq!(row["git"]["from"], "remoteBase");
    assert_eq!(row["git"]["branch"], "main");
    assert_eq!(frameworks(&row), ["vue"], "{row}");
    assert_eq!(row["packages"]["private"], 1);
    assert!(finding(&local, "project.remote-changed:web").is_none());
}

// 기준 가지의 파일 내용이 저장소에 없으면(내용 없이 받아 온 부분 복제) 빈 결과가 아니라 읽지 못한 프로젝트가 되고,
// 까닭은 경고로 보입니다. 빠진 내용을 받아 오지 않습니다.
#[test]
fn a_partial_clone_without_the_file_contents_is_unreadable_not_empty() {
    let e = env();
    e.make_origin(&[("requirements.txt", "flask==3.0.0\n")]);
    e.git(
        &e.path("origin.git"),
        &["config", "uploadpack.allowFilter", "true"],
    );
    let app = e.home().join("code/app");
    std::fs::create_dir_all(app.parent().unwrap()).unwrap();
    // file:// 주소여야 git이 로컬 복사 대신 필터를 지키며 받아 옵니다.
    e.git(
        e.dir.path(),
        &[
            "clone",
            "-q",
            "--filter=blob:none",
            "--no-checkout",
            &format!("file://{}", e.origin()),
            app.to_str().unwrap(),
        ],
    );
    e.register(&app, "company");
    let objects_before = e.git_out(&app, &["count-objects", "-v"]);

    e.cmd()
        .arg("check")
        .assert()
        .success()
        .stderr(predicates::str::contains(
            "경고: app: 커밋의 파일 내용이 이 저장소에 없습니다 (부분 복제일 수 있습니다): requirements.txt",
        ));
    assert_eq!(e.git_out(&app, &["count-objects", "-v"]), objects_before);
    let local = read_json(&e.data().join("reports/local.json"));
    assert_eq!(row(&local, "app")["skipped"], "unreadable");
    assert!(finding(&local, "collect.failed:app").is_some());
}

// 판 4 보고서는 없는 것으로 보고, 점검이 경고 없이 이 실행 파일이 쓰는 판(src/model.rs의 SCHEMA_VERSION)으로 다시 씁니다. 지난 줄은 이어 가지 않습니다.
#[test]
fn a_version_4_report_is_ignored_and_rewritten_as_the_current_version() {
    let e = env();
    let svc = e.home().join("work/svc");
    e.init_repo_with_commit(&svc);
    e.write_config("[claude]\nenabled = false\n");
    // 이 장비가 없으면 프로그램 점검을 건너뛴다는 경고가 나므로 등록해 둡니다. (아래는 경고가 없음을 봅니다)
    e.register_this_device("demo-mac", "pc", "company");
    e.register(&svc, "company");
    let reports = e.data().join("reports");
    std::fs::create_dir_all(&reports).unwrap();
    // 판 4가 쓰던 모양입니다. git 요약에 from·fetchedAt이 없습니다.
    std::fs::write(
        reports.join("local.json"),
        r#"{"schemaVersion":4,"file":"local","generatedAt":"2026-11-02T00:00:00Z",
            "projects":[{"scope":"company","name":"old-svc","kind":"service","isGit":true,
              "stack":{"runtimes":[],"frameworks":[],"lockfiles":[]},
              "git":{"branch":"main","head":"abc1234","remotes":[],"lastCommitAt":null},
              "packages":{"total":0,"private":0},
              "verdict":{"upgrade":"current","security":"clean","unverifiedSources":[]},
              "checkedAt":"2026-11-02T00:00:00Z","skipped":null}],
            "programs":[],
            "findings":[{"id":"git.token-in-remote:old-svc","scope":"company","menu":"project",
              "severity":"urgent","category":"secrets","project":"old-svc","host":null,
              "title":"원격 주소에 토큰이 들어 있음","detail":"","evidence":[],"suggestion":null,
              "firstSeen":"2026-11-02T00:00:00Z","lastSeen":"2026-11-02T00:00:00Z"}]}"#,
    )
    .unwrap();
    // 읽기 명령에는 판 4 보고서가 없는 것과 같습니다.
    e.cmd()
        .args(["report", "--file", "local"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("저장된 보고서가 없습니다"));

    e.cmd()
        .arg("check")
        .assert()
        .success()
        .stderr(predicates::str::contains("경고").not());
    let local = read_json(&reports.join("local.json"));
    assert_eq!(local["schemaVersion"], 7);
    assert_eq!(names(&local), ["svc"]);
    assert!(!e.report_text("local.json").contains("old-svc"));
}

// ---- 장비 항목 명령(item) ----

impl TestEnv {
    // item 시험에서 쓰는 명령입니다. 조사가 개발자의 Claude·Codex 폴더와 PATH를 읽지 못하게,
    // CODEX_HOME은 임시 홈 아래로, PATH는 가짜 프로그램 폴더(<temp>/bin), 진짜 ssh를 막는 폴더, git이 있는 폴더들만 줍니다.
    fn item_cmd(&self) -> assert_cmd::Command {
        let mut cmd = self.cmd();
        cmd.env("CODEX_HOME", self.path("home/.codex"))
            .env("PATH", self.item_path());
        cmd
    }

    // 가짜 프로그램 폴더가 앞에 오고, 그 뒤에 진짜 ssh를 막는 폴더와 git이 있는 폴더들이 옵니다. (child_path)
    fn item_path(&self) -> std::ffi::OsString {
        self.child_path(&[self.path("bin")])
    }

    // 가짜 프로그램입니다. 무슨 인자를 받아도 이름과 버전 글을 찍는 스크립트입니다.
    // 임시 bin에 두고, 점검이 이름만으로 찾게 임시 홈의 .profile도 씁니다(fixture_login_bin).
    fn fake_program(&self, name: &str, version: &str) {
        use std::os::unix::fs::PermissionsExt;
        let dir = self.fixture_login_bin();
        let file = dir.join(name);
        std::fs::write(&file, format!("#!/bin/sh\necho \"{name} {version}\"\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // 표시를 남기는 가짜 프로그램입니다. 실행되면 ran 폴더에 `ran-<이름>` 파일을 만들 뿐입니다.
    // 조사(item suggest)는 자식의 PATH 맨 앞 폴더(<temp>/bin, item_path)에서, 점검은 임시 홈의 .profile이 셸의 PATH 맨 앞에
    // 붙인 같은 폴더에서(fixture_login_bin) 찾으므로, 이름만으로 실행해도 이 스크립트가 돕니다.
    fn marker_program(&self, name: &str, ran: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let file = self.fixture_login_bin().join(name);
        let script = format!("#!/bin/sh\ntouch '{}/ran-{name}'\n", ran.display());
        std::fs::write(&file, script).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // 홈 아래에 파일을 만듭니다. 위 폴더도 함께 만듭니다.
    fn write_home_file(&self, rel: &str, text: &str) {
        let file = self.home().join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    // `item list --json`의 결과입니다.
    fn item_list_json(&self) -> serde_json::Value {
        let out = self
            .item_cmd()
            .args(["item", "list", "--json"])
            .assert()
            .success();
        serde_json::from_slice(&out.get_output().stdout).unwrap()
    }

    // item suggest의 표준 출력 줄들입니다. extra는 `--hidden` 같은 옵션입니다.
    fn suggest_lines(&self, extra: &[&str]) -> Vec<String> {
        let out = self
            .item_cmd()
            .args(["item", "suggest"])
            .args(extra)
            .assert()
            .success();
        stdout_lines(&out)
    }
}

fn stdout_lines(assert: &assert_cmd::assert::Assert) -> Vec<String> {
    String::from_utf8(assert.get_output().stdout.clone())
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn item_add_list_edit_remove() {
    let e = env();
    let tool = e.home().join("tools/demo-tools");
    e.init_repo_with_remote(&tool, "https://example.com/demo/demo-tools.git");
    // 이 장비를 먼저 등록합니다. 아래의 목록과 JSON은 이 장비가 있을 때의 것입니다.
    e.item_cmd()
        .args([
            "device", "add", "demo-mac", "--kind", "pc", "--scope", "personal", "--this",
        ])
        .assert()
        .success();
    e.item_cmd()
        .args(["item", "add", "tool", tool.to_str().unwrap()])
        .assert()
        .success();
    e.item_cmd()
        .args([
            "item",
            "add",
            "program",
            "demo-cli",
            "--source",
            "github:demo/demo-cli",
        ])
        .assert()
        .success();

    // 설정에는 [[items]]가 있고 [[plugins]]는 없습니다. 도구의 폴더는 `~/…`로 저장됩니다.
    let saved = e.config_text();
    assert!(saved.contains("[[items]]"), "{saved}");
    assert!(!saved.contains("[[plugins]]"), "{saved}");
    assert!(saved.contains("path = \"~/tools/demo-tools\""), "{saved}");

    // 글 목록: 장비, 종류, 이름, 구분(이 장비가 있어도 프로그램에는 구분이 없어 —). 도구는 폴더, 프로그램은 읽는 곳이 붙습니다.
    let listed = e.item_cmd().args(["item", "list"]).assert().success();
    assert_eq!(
        stdout_lines(&listed),
        [
            "demo-mac\t도구\tdemo-tools\t회사\t~/tools/demo-tools",
            "demo-mac\t프로그램\tdemo-cli\t—\tgithub:demo/demo-cli\t자동 업데이트"
        ]
    );

    // JSON: 값이 없는 칸은 없고, 이 장비가 있어도 프로그램 줄에는 scope가 없습니다. 딸린 스킬은 0입니다.
    assert_eq!(
        e.item_list_json(),
        serde_json::json!([
            {"device": "demo-mac", "kind": "tool", "name": "demo-tools", "scope": "company",
             "path": "~/tools/demo-tools", "skills": 0},
            {"device": "demo-mac", "kind": "program", "name": "demo-cli",
             "source": "github:demo/demo-cli", "update": "notify", "updateText": "자동 업데이트", "skills": 0},
        ])
    );

    // 고치기: 도구의 구분, 프로그램의 읽는 곳과 명령.
    e.item_cmd()
        .args(["item", "edit", "tool", "demo-tools", "--scope", "personal"])
        .assert()
        .success();
    e.item_cmd()
        .args([
            "item",
            "edit",
            "program",
            "demo-cli",
            "--no-source",
            "--command",
            "demo-cli-bin",
        ])
        .assert()
        .success();
    assert_eq!(
        e.item_list_json(),
        serde_json::json!([
            {"device": "demo-mac", "kind": "tool", "name": "demo-tools", "scope": "personal",
             "path": "~/tools/demo-tools", "skills": 0},
            {"device": "demo-mac", "kind": "program", "name": "demo-cli",
             "command": "demo-cli-bin", "update": "notify", "updateText": "자동 업데이트", "skills": 0},
        ])
    );
    let listed = e.item_cmd().args(["item", "list"]).assert().success();
    assert_eq!(
        stdout_lines(&listed),
        [
            "demo-mac\t도구\tdemo-tools\t개인\t~/tools/demo-tools",
            "demo-mac\t프로그램\tdemo-cli\t—\t명령 demo-cli-bin\t자동 업데이트"
        ]
    );
    e.item_cmd()
        .args(["item", "edit", "program", "demo-cli", "--no-command"])
        .assert()
        .success();
    assert!(e.item_list_json()[1].get("command").is_none());

    // 다른 장비: 같은 이름의 프로그램을 --device로 등록하고 고치고 지웁니다. 이 장비의 것은 그대로입니다.
    e.item_cmd()
        .args([
            "device",
            "add",
            "demo-mini",
            "--kind",
            "pc",
            "--scope",
            "personal",
        ])
        .assert()
        .success();
    e.item_cmd()
        .args([
            "item",
            "add",
            "program",
            "demo-cli",
            "--device",
            "demo-mini",
        ])
        .assert()
        .success();
    e.item_cmd()
        .args([
            "item",
            "edit",
            "program",
            "demo-cli",
            "--device",
            "demo-mini",
            "--source",
            "npm:demo-cli",
        ])
        .assert()
        .success();
    let json = e.item_list_json();
    assert_eq!(
        json[2],
        serde_json::json!({"device": "demo-mini", "kind": "program", "name": "demo-cli",
                           "source": "npm:demo-cli", "update": "notify", "updateText": "안내만 (ssh 별칭 없음)", "skills": 0})
    );
    assert!(json[1].get("source").is_none(), "{json}");
    e.item_cmd()
        .args([
            "item",
            "remove",
            "program",
            "demo-cli",
            "--device",
            "demo-server",
        ])
        .assert()
        .failure()
        .code(1)
        .stderr(predicate::str::contains(
            "오류: 장비를 찾을 수 없습니다: demo-server",
        ));
    e.item_cmd()
        .args([
            "item",
            "remove",
            "program",
            "demo-cli",
            "--device",
            "demo-mini",
        ])
        .assert()
        .success();
    assert_eq!(e.item_list_json().as_array().unwrap().len(), 2);

    // 지우기: 둘 다 지우면 목록이 빕니다. 없는 항목은 오류입니다.
    e.item_cmd()
        .args(["item", "remove", "tool", "demo-tools"])
        .assert()
        .success();
    e.item_cmd()
        .args(["item", "remove", "program", "demo-cli"])
        .assert()
        .success();
    assert_eq!(e.item_list_json(), serde_json::json!([]));
    let listed = e.item_cmd().args(["item", "list"]).assert().success();
    assert!(stdout_lines(&listed).is_empty());
    e.item_cmd()
        .args(["item", "remove", "program", "demo-cli"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("오류:"));
}

// 스킬 수는 이 장비의 도구에만 붙고, 다른 장비에 남은 같은 이름의 도구에는 글에도 JSON에도 보이지 않습니다.
// 스킬 폴더의 링크는 명령 시험의 Claude 설정 폴더(CLAUDE_CONFIG_DIR = <임시>/claude) 아래에 둡니다.
#[test]
fn item_list_counts_skills_only_for_this_devices_tools() {
    let e = env();
    let kit = e.home().join("tools/demo-kit");
    e.init_repo_with_commit(&kit);
    e.write_home_file("tools/demo-kit/skills/a/SKILL.md", "demo");
    std::fs::create_dir_all(e.path("claude/skills")).unwrap();
    std::os::unix::fs::symlink(kit.join("skills/a"), e.path("claude/skills/a")).unwrap();
    e.write_config(
        r#"config_version = 1

[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"

[[devices]]
name = "demo-mini"
kind = "pc"
scope = "company"

[[items]]
device = "demo-mac"
kind = "tool"
name = "demo-kit"
path = "~/tools/demo-kit"

[[items]]
device = "demo-mini"
kind = "tool"
name = "demo-kit"
path = "~/tools/demo-kit"
"#,
    );
    e.bind_this_device("demo-mac");

    // item list는 설정 검사도 저장도 하지 않습니다. JSON은 설정 순서이고, 글의 첫 줄은 demo-mac의 것입니다.
    let json = e.item_list_json();
    assert_eq!(
        [json[0]["skills"].as_u64(), json[1]["skills"].as_u64()],
        [Some(1), Some(0)],
        "{json}"
    );
    let lines = stdout_lines(&e.item_cmd().args(["item", "list"]).assert().success());
    assert!(
        lines[0].ends_with("\t스킬 1개") && !lines[1].contains("스킬"),
        "{lines:?}"
    );
}

// 손으로 적은 항목의 칸(폴더, 원격 이름, 명령)에 제어 문자가 있어도 글 목록은 그 문자를 풀어 씁니다. (ESC는 `\u{1b}`)
// ASCII 밖의 C1 제어 문자도 같습니다. (CSI U+009B는 `\u{9b}`)
// ESC 열이 터미널에 닿지 않고, 탭이 칸을 늘리지 않습니다. 제어 문자가 아닌 문자는 그대로입니다(한글, 따옴표, 역슬래시).
// JSON에는 적힌 값이 그대로 있습니다.
#[test]
fn item_list_text_escapes_control_characters() {
    let e = env();
    e.write_config(
        "[[items]]\nkind = \"tool\"\nname = \"demo-tools\"\nscope = \"company\"\npath = \"~/tools/demo\\u001b[2J\\\"도구\\\\x\"\nremote = \"up\\tstream\"\n\n[[items]]\nkind = \"program\"\nname = \"demo-cli\"\ncommand = \"demo\\rcli\\u009B2J\"\n",
    );
    let listed = e.item_cmd().args(["item", "list"]).assert().success();
    assert!(
        !listed.get_output().stdout.contains(&0x1b),
        "{}",
        String::from_utf8_lossy(&listed.get_output().stdout).escape_debug()
    );
    assert_eq!(
        stdout_lines(&listed),
        [
            "—\t도구\tdemo-tools\t회사\t~/tools/demo\\u{1b}[2J\"도구\\x\t원격 up\\tstream",
            "—\t프로그램\tdemo-cli\t—\t명령 demo\\rcli\\u{9b}2J\t안내만 (장비가 정해지지 않음)"
        ]
    );
    let json = e.item_list_json();
    assert_eq!(json[0]["path"], "~/tools/demo\u{1b}[2J\"도구\\x");
    assert_eq!(json[0]["remote"], "up\tstream");
    assert_eq!(json[1]["command"], "demo\rcli\u{9b}2J");
}

// 다른 장비(demo-mini)를 더합니다. ssh 별칭은 적지 않습니다.
fn add_demo_mini(e: &TestEnv) {
    e.item_cmd()
        .args([
            "device",
            "add",
            "demo-mini",
            "--kind",
            "pc",
            "--scope",
            "personal",
        ])
        .assert()
        .success();
}

// 글 목록의 첫 칸은 그 항목이 있는 장비입니다. 이 장비의 항목이 앞에 오고, 그 안과 나머지는 설정 순서입니다.
#[test]
fn item_list_puts_the_device_first_and_this_device_on_top() {
    let e = env();
    e.register_this_device("demo-mac", "pc", "company");
    add_demo_mini(&e);
    // 설정에서는 다른 장비의 프로그램이 먼저 옵니다.
    for args in [
        &[
            "item",
            "add",
            "program",
            "node",
            "--device",
            "demo-mini",
            "--source",
            "endoflife:nodejs",
        ][..],
        &["item", "add", "program", "node"],
        &["item", "add", "skill", "demo-skill"],
    ] {
        e.item_cmd().args(args).assert().success();
    }
    let listed = e.item_cmd().args(["item", "list"]).assert().success();
    assert_eq!(
        stdout_lines(&listed),
        [
            "demo-mac\t프로그램\tnode\t—\t안내만 (런타임 기본)",
            "demo-mac\t스킬\tdemo-skill\t회사",
            "demo-mini\t프로그램\tnode\t—\tendoflife:nodejs\t안내만 (ssh 별칭 없음)"
        ]
    );
}

// `item list --device`는 그 장비의 항목만 보입니다(글과 JSON 모두). 앞뒤 공백은 떼고, 빈 글은 적지 않은 것(모든 장비)입니다.
// 등록하지 않은 장비는 아무것도 찍기 전에 거절합니다.
#[test]
fn item_list_device_option_filters_and_refuses_an_unknown_device() {
    let e = env();
    e.register_this_device("demo-mac", "pc", "company");
    add_demo_mini(&e);
    for args in [
        &["item", "add", "program", "node"][..],
        &["item", "add", "program", "node", "--device", "demo-mini"],
    ] {
        e.item_cmd().args(args).assert().success();
    }
    let list = |extra: &[&str]| {
        stdout_lines(
            &e.item_cmd()
                .args(["item", "list"])
                .args(extra)
                .assert()
                .success(),
        )
    };
    assert_eq!(
        list(&["--device", "demo-mini"]),
        ["demo-mini\t프로그램\tnode\t—\t안내만 (ssh 별칭 없음)"]
    );
    assert_eq!(
        list(&["--device", " demo-mac "]),
        ["demo-mac\t프로그램\tnode\t—\t안내만 (런타임 기본)"]
    );
    assert_eq!(
        list(&["--device", ""]),
        [
            "demo-mac\t프로그램\tnode\t—\t안내만 (런타임 기본)",
            "demo-mini\t프로그램\tnode\t—\t안내만 (ssh 별칭 없음)"
        ]
    );
    assert_eq!(
        list(&["--device", "demo-mini", "--json"]),
        [
            r#"[{"device":"demo-mini","kind":"program","name":"node","update":"notify","updateText":"안내만 (ssh 별칭 없음)","skills":0}]"#
        ]
    );
    e.item_cmd()
        .args(["item", "list", "--device", "demo-server"])
        .assert()
        .failure()
        .code(1)
        .stdout("")
        .stderr("오류: 장비를 찾을 수 없습니다: demo-server\n");
}

// `item list --json`은 설정 순서이고 칸마다 그 항목이 있는 장비(device)가 첫 칸입니다. 장비를 적지 않은 항목은 이 장비의 것이고,
// 이 장비도 없으면 장비가 정해지지 않아 device 칸이 없습니다.
#[test]
fn item_list_json_keeps_config_order_and_adds_device() {
    let e = env();
    e.write_config(
        "[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n\n[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"personal\"\n\n[[items]]\ndevice = \"demo-mini\"\nkind = \"program\"\nname = \"node\"\nsource = \"endoflife:nodejs\"\n\n[[items]]\nkind = \"program\"\nname = \"node\"\n",
    );
    e.bind_this_device("demo-mac");
    e.item_cmd()
        .args(["item", "list", "--json"])
        .assert()
        .success()
        .stdout(concat!(
            r#"[{"device":"demo-mini","kind":"program","name":"node","source":"endoflife:nodejs","update":"notify","updateText":"안내만 (ssh 별칭 없음)","skills":0},"#,
            r#"{"device":"demo-mac","kind":"program","name":"node","update":"notify","updateText":"안내만 (런타임 기본)","skills":0}]"#,
            "\n"
        ));
    std::fs::remove_file(e.path("config/this-device")).unwrap();
    assert_eq!(
        e.item_list_json()[1],
        serde_json::json!({"kind": "program", "name": "node", "update": "notify",
                           "updateText": "안내만 (장비가 정해지지 않음)", "skills": 0})
    );
}

#[test]
fn item_list_shows_the_opinion_of_programs() {
    let e = env();
    e.write_config("[[items]]\nkind = \"program\"\nname = \"demo-on\"\nupdate = \"allow\"\n\n[[items]]\nkind = \"program\"\nname = \"demo-off\"\n");
    let lines = stdout_lines(&e.item_cmd().args(["item", "list"]).assert().success());
    assert_eq!(
        lines,
        [
            "—\t프로그램\tdemo-on\t—\t안내만 (장비가 정해지지 않음, 올려도 됨 켜짐)",
            "—\t프로그램\tdemo-off\t—\t안내만 (장비가 정해지지 않음)"
        ]
    );
    let json = e.item_list_json();
    assert_eq!(
        [json[0]["update"].as_str(), json[1]["update"].as_str()],
        [Some("allow"), Some("notify")]
    );
}

// --update never는 터미널이 아니어도 묻지 않고 저장하고(--yes가 함께 와도 같음), 목록에 안내만 (잠금)으로 보인다.
#[test]
fn update_never_saves_without_asking_and_shows_in_the_list() {
    let e = env();
    e.register_this_device("demo-mac", "pc", "personal");
    let quiet = |args: &[&str]| {
        e.item_cmd()
            .args(args)
            .assert()
            .success()
            .stdout("")
            .stderr("");
    };
    quiet(&["item", "add", "program", "demo-a", "--update", "never"]);
    quiet(&["item", "add", "program", "demo-b"]);
    quiet(&[
        "item", "edit", "program", "demo-b", "--update", "never", "--yes",
    ]);
    assert_eq!(e.config_text().matches("update = \"never\"").count(), 2);
    let lines = stdout_lines(&e.item_cmd().args(["item", "list"]).assert().success());
    assert_eq!(
        lines,
        [
            "demo-mac\t프로그램\tdemo-a\t—\t안내만 (잠금)",
            "demo-mac\t프로그램\tdemo-b\t—\t안내만 (잠금)"
        ]
    );
    let json = e.item_list_json();
    assert_eq!(
        [json[0]["update"].as_str(), json[1]["update"].as_str()],
        [Some("never"), Some("never")]
    );
    assert!(json[0].get("unfit").is_none(), "{json}");
}

// 터미널의 고치기는 런타임 기본에서 벗어나는 것을 막지 않고 저장한 뒤 한 줄로 알린다. 그 바뀜이 아닌 고치기는 말이 없다.
#[test]
fn item_edit_tells_when_an_item_leaves_the_runtime_default() {
    const LINE: &str = "언어 런타임이 아니게 되어 업데이트 방식이 안내만 (런타임 기본)에서 자동 업데이트로 바뀌었습니다. 봇이 올리지 않게 하려면 system-ops item edit program <이름> --device <장비> --update never를 쓰세요";
    let e = env();
    e.register_this_device("demo-mac", "pc", "personal");
    e.item_cmd()
        .args(["item", "add", "program", "docker"])
        .assert()
        .success();
    let listed = || stdout_lines(&e.item_cmd().args(["item", "list"]).assert().success());
    assert_eq!(
        listed(),
        ["demo-mac\t프로그램\tdocker\t—\t안내만 (런타임 기본)"]
    );
    let edit = |source: &str| {
        e.item_cmd()
            .args(["item", "edit", "program", "docker", "--source", source])
            .assert()
            .success()
            .code(0)
            .stdout("")
    };
    edit("github:demo/docker").stderr(format!("{LINE}\n"));
    assert_eq!(
        listed(),
        ["demo-mac\t프로그램\tdocker\t—\tgithub:demo/docker\t자동 업데이트"]
    );
    edit("npm:demo-docker").stderr("");
}

// 회사 서버, 회사 서버와 별칭이 같은 장비, 별칭이 없는 장비, 보통 장비의 프로그램 항목입니다. 끝의 항목만 업데이트 방식을 적지 않았습니다.
const UNFIT_CONFIG: &str = r#"config_version = 1

[[devices]]
name = "demo-corp"
kind = "server"
scope = "company"
ssh = "demo-corp-alias"

[[devices]]
name = "demo-old"
kind = "pc"
scope = "personal"
ssh = "demo-corp-alias"

[[devices]]
name = "demo-bare"
kind = "pc"
scope = "personal"

[[devices]]
name = "demo-mini"
kind = "pc"
scope = "personal"
ssh = "demo-mini"

[[items]]
device = "demo-corp"
kind = "program"
name = "node"
update = "allow"

[[items]]
device = "demo-old"
kind = "program"
name = "claude"
update = "allow"

[[items]]
device = "demo-bare"
kind = "program"
name = "claude"
update = "allow"

[[items]]
device = "demo-mini"
kind = "program"
name = "claude"
update = "allow"

[[items]]
device = "demo-corp"
kind = "program"
name = "gh"
"#;

// item list는 설정만 읽고, 올려도 됨인 항목이 장비 탓에 올라가지 않으면 안내만으로 보이며 그 까닭을 함께 적는다.
#[test]
fn item_list_says_why_an_allowed_item_will_not_be_updated() {
    let e = env();
    e.write_config(UNFIT_CONFIG);
    e.register_this_device("demo-book", "pc", "personal");
    let lines = stdout_lines(&e.item_cmd().args(["item", "list"]).assert().success());
    let ends = [
        "\t안내만 (회사 서버, 올려도 됨 켜짐)",
        "\t안내만 (회사 서버와 같은 ssh 별칭, 올려도 됨 켜짐)",
        "\t안내만 (ssh 별칭 없음, 올려도 됨 켜짐)",
        "\t자동 업데이트 (올려도 됨)",
        "\t안내만 (회사 서버)",
    ];
    assert_eq!(lines.len(), ends.len(), "{lines:?}");
    for (line, end) in lines.iter().zip(ends) {
        assert!(line.ends_with(end), "{line:?}");
    }
    let json = e.item_list_json();
    let unfit: Vec<Option<&str>> = (0..5).map(|i| json[i]["unfit"].as_str()).collect();
    assert_eq!(
        unfit,
        [
            Some("company-server"),
            Some("company-alias"),
            Some("no-alias"),
            None,
            None
        ]
    );
}

// 회사 서버와 ssh 별칭이 같은 장비는 봇이 까지 않으므로, 그 장비의 항목은 올려도 됨이 아니어도 `안내만`이고 까닭이 붙는다.
#[test]
fn item_list_keeps_notify_for_a_device_sharing_a_company_alias() {
    let e = env();
    e.write_config(&format!(
        "{UNFIT_CONFIG}\n[[items]]\ndevice = \"demo-old\"\nkind = \"program\"\nname = \"gh\"\n"
    ));
    e.register_this_device("demo-book", "pc", "personal");
    let lines = stdout_lines(&e.item_cmd().args(["item", "list"]).assert().success());
    let line = lines
        .iter()
        .find(|line| line.starts_with("demo-old\t프로그램\tgh\t"))
        .unwrap();
    assert!(
        line.ends_with("\t안내만 (회사 서버와 같은 ssh 별칭)"),
        "{line:?}"
    );
}

// ssh 별칭이 없는 다른 장비에 프로그램을 등록하면 저장하고, 아직 읽지 않는다는 알림 한 줄을 stderr에 찍습니다.
// 이 장비에 등록할 때는 알림이 없습니다.
#[test]
fn item_add_to_a_device_without_an_ssh_alias_says_it_is_not_read_yet() {
    let e = env();
    e.register_this_device("demo-mac", "pc", "company");
    add_demo_mini(&e);
    e.item_cmd()
        .args(["item", "add", "program", "node", "--device", "demo-mini"])
        .assert()
        .success()
        .stdout("")
        .stderr("demo-mini에는 ssh 별칭이 없어 아직 읽지 않습니다. `system-ops device edit demo-mini --ssh <별칭>`으로 정하세요\n");
    assert!(
        e.config_text().contains("device = \"demo-mini\""),
        "{}",
        e.config_text()
    );
    e.item_cmd()
        .args(["item", "add", "program", "node"])
        .assert()
        .success()
        .stderr("");
}

// 추천은 이 장비만 조사하므로 `item suggest`에는 `--device`가 없습니다.
#[test]
fn item_suggest_has_no_device_option() {
    let e = env();
    e.item_cmd()
        .args(["item", "suggest", "--device", "demo-mini"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--device"));
}

// 등록·고치기·지우기와 목록의 도움말은 `--device`를 설명합니다. 추천의 도움말에는 없습니다.
#[test]
fn item_help_explains_the_device_option() {
    let e = env();
    let help = |sub: &[&str]| {
        let out = e
            .item_cmd()
            .arg("item")
            .args(sub)
            .arg("--help")
            .assert()
            .success();
        String::from_utf8(out.get_output().stdout.clone()).unwrap()
    };
    for sub in [
        &["add", "tool"][..],
        &["add", "program"],
        &["add", "claude-plugin"],
        &["add", "marketplace"],
        &["add", "skill"],
        &["edit"],
        &["remove"],
    ] {
        let text = help(sub);
        assert!(text.contains("--device <DEVICE>"), "{sub:?}: {text}");
        assert!(
            text.contains("항목이 있는 장비입니다 (적지 않으면 이 장비)"),
            "{sub:?}: {text}"
        );
    }
    let list = help(&["list"]);
    assert!(
        list.contains("그 장비의 항목만 보여 줍니다 (적지 않으면 모든 장비)"),
        "{list}"
    );
    let suggest = help(&["suggest"]);
    assert!(!suggest.contains("--device"), "{suggest}");
}

// 프로그램 등록과 고치기의 도움말은 읽는 곳을 적지 않으면 어디서 읽는지 말합니다.
#[test]
fn item_help_says_where_the_latest_is_read_without_a_source() {
    let e = env();
    let help = |args: &[&str]| {
        let out = e.item_cmd().args(args).arg("--help").assert().success();
        let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let add = help(&["item", "add", "program"]);
    assert!(
        add.contains("최신을 읽는 곳 (npm:<패키지>, github:<주인>/<저장소>, endoflife:<제품>). 적지 않으면 이름으로 정해진 곳에서 읽고, 그런 곳이 없으면 깔린 버전만 보입니다"),
        "{add}"
    );
    let edit = help(&["item", "edit"]);
    assert!(
        edit.contains("프로그램의 최신을 읽는 곳을 지웁니다 (이름으로 정해진 곳에서 읽고, 그런 곳이 없으면 깔린 버전만 보입니다)"),
        "{edit}"
    );
    // 고칠 때는 적지 않으면 적어 둔 곳이 그대로 남으므로, --source 줄은 "적지 않으면"을 말하지 않습니다.
    let source =
        "프로그램의 최신을 읽는 곳 (npm:<패키지>, github:<주인>/<저장소>, endoflife:<제품>)";
    assert!(edit.contains(&format!("{source} --no-source")), "{edit}");
}

#[test]
fn item_add_refusals_exit_nonzero_with_the_reason() {
    let e = env();
    let tool = e.home().join("tools/demo-tools");
    e.init_repo_with_remote(&tool, "https://example.com/demo/demo-tools.git");
    let tool = tool.to_str().unwrap();
    e.register_this_device("demo-mac", "pc", "company");
    e.item_cmd()
        .args(["item", "add", "tool", tool])
        .assert()
        .success();
    add_demo_mini(&e);
    let before = e.config_text();

    // 같은 이름(폴더는 다르게)
    let other = e.home().join("tools/other");
    e.init_repo_with_remote(&other, "https://example.com/demo/other.git");
    e.item_cmd()
        .args([
            "item",
            "add",
            "tool",
            other.to_str().unwrap(),
            "--name",
            "demo-tools",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "오류: 같은 이름의 도구이(가) 이미 있습니다",
        ));
    // 같은 폴더
    e.item_cmd()
        .args(["item", "add", "tool", tool, "--name", "again"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "오류: 이미 도구로 등록한 폴더입니다: demo-tools",
        ));
    // git이 아닌 폴더
    let plain = e.make_dir("home/tools/plain");
    e.item_cmd()
        .args(["item", "add", "tool", plain.to_str().unwrap()])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "오류: git 저장소가 아닌 폴더는 도구로 등록할 수 없습니다",
        ));
    // 저장소에 없는 원격 이름
    e.item_cmd()
        .args([
            "item",
            "add",
            "tool",
            other.to_str().unwrap(),
            "--remote",
            "nope",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("오류:"));
    // 틀린 읽는 곳
    e.item_cmd()
        .args(["item", "add", "program", "demo-cli", "--source", "demo"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("오류:"));
    // 프로그램에는 구분이 없습니다. (clap이 거절합니다)
    e.item_cmd()
        .args(["item", "add", "program", "demo-cli", "--scope", "personal"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--scope"));
    // 도구에는 명령이 없고, 고칠 때 "지우기"도 거절합니다. (manage의 까닭)
    e.item_cmd()
        .args(["item", "edit", "tool", "demo-tools", "--no-command"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "오류: 도구에는 명령을(를) 쓸 수 없습니다",
        ));
    // 다른 장비에는 프로그램만 등록합니다. (다섯 종류 모두 --device를 받습니다)
    for args in [
        &["item", "add", "tool", tool, "--device", "demo-mini"][..],
        &[
            "item",
            "add",
            "claude-plugin",
            "demo@demo-market",
            "--device",
            "demo-mini",
        ],
        &[
            "item",
            "add",
            "marketplace",
            "demo-market",
            "--device",
            "demo-mini",
        ],
        &[
            "item",
            "add",
            "skill",
            "demo-skill",
            "--device",
            "demo-mini",
        ],
    ] {
        e.item_cmd()
            .args(args)
            .assert()
            .failure()
            .code(1)
            .stderr(predicate::str::contains(
                "오류: 다른 장비에는 아직 프로그램만 등록할 수 있습니다. 도구, Claude 플러그인, 마켓플레이스, 스킬은 이 장비 것만 등록합니다",
            ));
    }
    // 등록하지 않은 장비
    e.item_cmd()
        .args(["item", "add", "program", "node", "--device", "demo-server"])
        .assert()
        .failure()
        .code(1)
        .stderr(predicate::str::contains(
            "오류: 장비를 찾을 수 없습니다: demo-server",
        ));
    // 인자를 함께 적은 명령
    e.item_cmd()
        .args([
            "item",
            "add",
            "program",
            "node",
            "--command",
            "node --version",
        ])
        .assert()
        .failure()
        .code(1)
        .stderr(predicate::str::contains(
            "오류: 명령에는 프로그램 이름이나 경로 하나만 적습니다. 인자는 적을 수 없습니다.",
        ));
    // 거절한 요청은 아무것도 저장하지 않습니다.
    assert_eq!(e.config_text(), before);
}

// 가짜 홈을 만듭니다: 설치 기록의 플러그인과 스킬, 도구를 찾을 폴더의 저장소들, 직접 만든 스킬, PATH의 가짜 node.
fn survey_fixture(e: &TestEnv) {
    e.fake_program("node", "22.1.0");
    // Claude 설치 기록 (CLAUDE_CONFIG_DIR은 <temp>/claude)
    std::fs::create_dir_all(e.path("claude/plugins")).unwrap();
    std::fs::write(
        e.path("claude/plugins/installed_plugins.json"),
        r#"{"version":2,"plugins":{"demo-plugin@demo-market":[{"version":"1.0.0"}]}}"#,
    )
    .unwrap();
    // 스킬 설치 기록과, 그 스킬을 Claude 스킬 폴더에 연결한 링크
    e.write_home_file(
        ".agents/.skill-lock.json",
        r#"{"version":3,"skills":{"demo-skill":{"source":"demo/demo-skills","sourceType":"github",
 "skillPath":"skills/demo-skill/SKILL.md","skillFolderHash":"0123456789abcdef0123456789abcdef01234567"}}}"#,
    );
    e.write_home_file(".agents/skills/demo-skill/SKILL.md", "demo");
    std::fs::create_dir_all(e.path("claude/skills")).unwrap();
    std::os::unix::fs::symlink(
        e.home().join(".agents/skills/demo-skill"),
        e.path("claude/skills/demo-skill"),
    )
    .unwrap();
    // 직접 만든 스킬 (원본이 없습니다)
    std::fs::create_dir_all(e.path("claude/skills/own-skill")).unwrap();
    std::fs::write(e.path("claude/skills/own-skill/SKILL.md"), "own").unwrap();
    // 도구를 찾을 폴더
    e.init_repo_with_remote(
        &e.home().join("tools/has-remote"),
        "https://example.com/demo/has-remote.git",
    );
    e.init_repo_with_commit(&e.home().join("tools/no-remote"));
    e.make_dir("home/tools/plain");
}

fn line_with<'a>(lines: &'a [String], prefix: &str) -> &'a str {
    lines
        .iter()
        .find(|l| l.starts_with(prefix))
        .unwrap_or_else(|| panic!("{prefix} 줄이 없습니다: {lines:#?}"))
}

#[test]
fn item_suggest_shows_three_groups() {
    let e = env();
    survey_fixture(&e);
    // 원격이 backup 하나뿐인 저장소입니다. 후보는 그 원격과 견주므로 원격 이름을 함께 보입니다.
    let backup_only = e.home().join("tools/backup-only");
    e.init_repo_with_commit(&backup_only);
    e.git(
        &backup_only,
        &[
            "remote",
            "add",
            "backup",
            "https://example.com/demo/backup-only.git",
        ],
    );
    let tools = e.home().join("tools");
    e.item_cmd()
        .args(["item", "root", "add", tools.to_str().unwrap()])
        .assert()
        .success();

    let lines = e.suggest_lines(&[]);
    assert_eq!(
        line_with(&lines, "올릴 수 있음\t도구\tbackup-only"),
        "올릴 수 있음\t도구\tbackup-only\t~/tools/backup-only\thttps://example.com/demo/backup-only.git\t원격 backup\t구분 회사"
    );
    // 올릴 수 있음: 프로그램, 플러그인, 스킬, 원격이 있는 저장소
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("올릴 수 있음\t프로그램\tnode"))
    );
    assert_eq!(
        line_with(
            &lines,
            "올릴 수 있음\tClaude 플러그인\tdemo-plugin@demo-market"
        ),
        "올릴 수 있음\tClaude 플러그인\tdemo-plugin@demo-market\t구분 회사"
    );
    assert!(line_with(&lines, "올릴 수 있음\t스킬\tdemo-skill").contains("구분 회사"));
    assert_eq!(
        line_with(&lines, "올릴 수 있음\t도구\thas-remote"),
        "올릴 수 있음\t도구\thas-remote\t~/tools/has-remote\thttps://example.com/demo/has-remote.git\t구분 회사"
    );
    // 원격이 없음
    assert_eq!(
        line_with(&lines, "원격이 없음\t도구\tno-remote"),
        "원격이 없음\t도구\tno-remote\t~/tools/no-remote\t원격 없음\t구분 회사"
    );
    // 대상 아님: git이 아닌 폴더와 직접 만든 스킬 (까닭이 붙습니다)
    assert!(
        line_with(&lines, "대상 아님\t도구\tplain\t~/tools/plain\t원격 없음")
            .contains("git 저장소가 아니라")
    );
    assert!(line_with(&lines, "대상 아님\t스킬\town-skill").contains("직접 만든 폴더"));

    let out = e
        .item_cmd()
        .args(["item", "suggest", "--json"])
        .assert()
        .success();
    let survey: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let groups: std::collections::BTreeSet<&str> = survey["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["group"].as_str().unwrap())
        .collect();
    assert_eq!(
        groups,
        ["noRemote", "notTarget", "upgradable"]
            .into_iter()
            .collect()
    );
    assert_eq!(survey["missingRoots"], serde_json::json!([]));

    // 숨기면 기본 출력에서 빠지고 --hidden에서 `숨김`과 함께 보입니다. 되돌리면 다시 보입니다.
    e.item_cmd()
        .args(["item", "hide", "tool", "~/tools/has-remote"])
        .assert()
        .success();
    e.item_cmd()
        .args(["item", "hide", "claude-plugin", "demo-plugin@demo-market"])
        .assert()
        .success();
    let shown = e.suggest_lines(&[]);
    assert!(
        !shown.iter().any(|l| l.contains("has-remote")),
        "{shown:#?}"
    );
    assert!(
        !shown.iter().any(|l| l.contains("demo-plugin")),
        "{shown:#?}"
    );
    assert!(shown.iter().any(|l| l.contains("no-remote")));
    let all = e.suggest_lines(&["--hidden"]);
    assert!(line_with(&all, "올릴 수 있음\t도구\thas-remote").ends_with("\t숨김"));
    assert!(line_with(&all, "올릴 수 있음\tClaude 플러그인\tdemo-plugin").ends_with("\t숨김"));
    let out = e
        .item_cmd()
        .args(["item", "suggest", "--json"])
        .assert()
        .success();
    let json: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert!(
        !json["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "has-remote"),
        "{json}"
    );

    e.item_cmd()
        .args(["item", "unhide", "tool", "~/tools/has-remote"])
        .assert()
        .success();
    e.item_cmd()
        .args(["item", "unhide", "claude-plugin", "demo-plugin@demo-market"])
        .assert()
        .success();
    let back = e.suggest_lines(&[]);
    assert!(!line_with(&back, "올릴 수 있음\t도구\thas-remote").ends_with("숨김"));
    assert!(back.iter().any(|l| l.contains("demo-plugin")));
    // 숨기지 않은 후보를 다시 보이게 하면 오류입니다.
    e.item_cmd()
        .args(["item", "unhide", "tool", "~/tools/has-remote"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("오류: 숨긴 후보가 아닙니다"));

    // 찾을 수 없는 폴더는 stderr에 알립니다.
    let gone = e.make_dir("home/gone");
    e.item_cmd()
        .args(["item", "root", "add", gone.to_str().unwrap()])
        .assert()
        .success();
    std::fs::remove_dir(&gone).unwrap();
    e.item_cmd()
        .args(["item", "suggest"])
        .assert()
        .success()
        .stderr(predicate::str::contains("폴더를 찾을 수 없습니다: ~/gone"));
}

// 글 목록은 칸의 제어 문자를 그대로 찍지 않습니다. 도구를 찾을 폴더의 이름에 줄바꿈과 탭이 있으면, 그대로 찍을 때
// 그 아래 저장소의 폴더 칸이 줄을 나눠 다른 후보처럼 보이는 줄을 만듭니다. 글 출력은 그 문자들을 `\n`, `\t`로 풀어 쓰고,
// JSON에는 진짜 폴더 이름이 그대로 있습니다.
#[test]
fn item_suggest_text_escapes_control_characters_of_a_folder() {
    let e = env();
    // 그대로 찍으면 둘째 줄이 `올릴 수 있음<탭>도구<탭>forged/demo-kit…`이 되는 폴더 이름입니다.
    let odd = "a\n올릴 수 있음\t도구\tforged";
    let kit = e.home().join("tools").join(odd).join("demo-kit");
    e.init_repo_with_remote(&kit, "https://example.com/demo/demo-kit.git");
    e.write_config("[item_suggest]\nroots = [\"~/tools/a\\n올릴 수 있음\\t도구\\tforged\"]\n");

    let lines = e.suggest_lines(&[]);
    let kits: Vec<&String> = lines.iter().filter(|l| l.contains("demo-kit")).collect();
    assert_eq!(
        kits,
        [
            "올릴 수 있음\t도구\tdemo-kit\t~/tools/a\\n올릴 수 있음\\t도구\\tforged/demo-kit\thttps://example.com/demo/demo-kit.git\t구분 회사"
        ],
        "{lines:#?}"
    );
    assert!(
        !lines
            .iter()
            .any(|l| l.starts_with("올릴 수 있음\t도구\tforged")),
        "{lines:#?}"
    );

    let out = e
        .item_cmd()
        .args(["item", "suggest", "--json"])
        .assert()
        .success();
    let survey: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let candidate = survey["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "demo-kit")
        .unwrap_or_else(|| panic!("{survey}"));
    assert_eq!(candidate["path"], format!("~/tools/{odd}/demo-kit"));
    assert_eq!(candidate["key"], format!("~/tools/{odd}/demo-kit"));
}

// 같은 폴더를 `..`나 링크로 달리 적어 숨겨도 그 후보가 숨겨집니다. 기본 출력에서 빠지고 --hidden에서 `숨김`과 함께 보입니다.
#[test]
fn item_hide_tool_with_a_respelled_folder_hides_the_candidate() {
    let e = env();
    survey_fixture(&e);
    e.item_cmd()
        .args(["item", "root", "add", "~/tools"])
        .assert()
        .success();
    std::os::unix::fs::symlink(e.home().join("tools"), e.home().join("tools-link")).unwrap();
    for (key, prefix) in [
        (
            "~/tools/plain/../has-remote",
            "올릴 수 있음\t도구\thas-remote",
        ),
        ("~/tools-link//no-remote", "원격이 없음\t도구\tno-remote"),
    ] {
        e.item_cmd()
            .args(["item", "hide", "tool", key])
            .assert()
            .success();
        let shown = e.suggest_lines(&[]);
        assert!(!shown.iter().any(|l| l.starts_with(prefix)), "{shown:#?}");
        let all = e.suggest_lines(&["--hidden"]);
        assert!(line_with(&all, prefix).ends_with("\t숨김"), "{all:#?}");
    }
    // 없는 폴더(도구 이름을 적은 경우 등)는 숨기지 않고 까닭을 알립니다.
    let before = e.config_text();
    e.item_cmd()
        .args([
            "item",
            "hide",
            "tool",
            e.home().join("tools/demo-kit").to_str().unwrap(),
        ])
        .assert()
        .failure()
        .code(1)
        .stderr(predicate::str::contains(
            "오류: 도구 후보는 폴더로 숨깁니다. 폴더를 찾을 수 없습니다: ~/tools/demo-kit",
        ));
    assert_eq!(e.config_text(), before);
}

// 상대 경로로 등록한 도구는 그것이 가리키는 폴더로(`..` 없이) 저장합니다.
// 같은 폴더를 `..`, 겹친 `/`, 링크로 달리 적은 프로젝트와 도구는 거절합니다.
#[test]
fn respelled_tool_folders_are_one_folder_at_the_command_line() {
    let e = env();
    // current_dir()는 심볼릭 링크가 풀린 경로(macOS의 /private/var/…)를 돌려주므로 HOME도 링크를 푼 경로로 맞춥니다.
    let home = std::fs::canonicalize(e.home()).unwrap();
    let kit = home.join("tools/demo-kit");
    e.init_repo_with_remote(&kit, "https://example.com/demo/demo-kit.git");
    let code = home.join("code");
    let work = code.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let cmd = |cwd: &Path| {
        let mut cmd = e.item_cmd();
        cmd.current_dir(cwd).env("HOME", &home);
        cmd
    };
    e.register_this_device("demo-mac", "pc", "company");
    cmd(&code)
        .args(["item", "add", "tool", "../tools/demo-kit"])
        .assert()
        .success();
    let saved = e.config_text();
    assert!(saved.contains("path = \"~/tools/demo-kit\""), "{saved}");
    assert!(!saved.contains(".."), "{saved}");
    std::os::unix::fs::symlink(&kit, home.join("kit-link")).unwrap();

    for path in ["~/tools/demo-kit", "~/kit-link"] {
        cmd(&home)
            .args([
                "project", "add", path, "--scope", "company", "--name", "other",
            ])
            .assert()
            .failure()
            .code(1)
            .stderr(predicate::str::contains(
                "오류: 도구로 등록한 폴더입니다: demo-kit",
            ));
    }
    for (cwd, path) in [
        (&home, "~/tools//demo-kit"),
        (&work, "../../tools/demo-kit"),
        (&home, "~/kit-link"),
    ] {
        cmd(cwd)
            .args(["item", "add", "tool", path, "--name", "demo-kit-2"])
            .assert()
            .failure()
            .code(1)
            .stderr(predicate::str::contains(
                "오류: 이미 도구로 등록한 폴더입니다: demo-kit",
            ));
    }
    assert_eq!(e.config_text(), saved);
}

// 손으로 `..`를 넣어 적은 도구 폴더도 그 폴더입니다. 프로젝트 추천에서도, 도구 후보에서도 빠집니다.
#[test]
fn a_hand_written_tool_path_with_dots_leaves_both_suggestions() {
    let e = env();
    for name in ["demo-kit", "demo-other"] {
        e.init_repo_with_remote(
            &e.home().join("tools").join(name),
            &format!("https://example.com/demo/{name}.git"),
        );
    }
    e.write_config(
        "[suggest]\nroots = [\"~/tools\"]\n\n[item_suggest]\nroots = [\"~/tools\"]\n\n\
         [[items]]\nkind = \"tool\"\nname = \"demo-kit\"\nscope = \"company\"\npath = \"~/tools/nope/../demo-kit\"\n",
    );
    let out = e.item_cmd().args(["project", "suggest"]).assert().success();
    let projects = stdout_lines(&out);
    assert!(
        projects.iter().any(|l| l.starts_with("demo-other\t")),
        "{projects:#?}"
    );
    assert!(
        !projects.iter().any(|l| l.contains("demo-kit")),
        "{projects:#?}"
    );
    let tools = e.suggest_lines(&[]);
    assert!(
        tools.iter().any(|l| l.contains("\tdemo-other\t")),
        "{tools:#?}"
    );
    assert!(!tools.iter().any(|l| l.contains("demo-kit")), "{tools:#?}");
}

#[test]
fn item_suggest_changes_nothing_and_needs_no_network() {
    let e = env();
    survey_fixture(&e);
    // 조사가 접속하면 알 수 있게 이 시험의 열린 포트를 둡니다. 조사가 보는 저장소의 원격과 모든 조회 주소가 그 포트를
    // 가리킵니다. (연결이 실패해도 조사는 멈추지 않으므로 성공만으로는 증거가 되지 않습니다)
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let local = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let remote = format!("{local}/demo.git");
    e.git(
        &e.home().join("tools/has-remote"),
        &["remote", "set-url", "origin", &remote],
    );
    e.write_config(&format!(
        "[sources]\nosv = \"{local}\"\nendoflife = \"{local}\"\nkev = \"{local}\"\n\
         epss = \"{local}\"\nnpm = \"{local}\"\npypi = \"{local}\"\npackagist = \"{local}\"\n\
         github_api = \"{local}\"\n[item_suggest]\nroots = [\"~/tools\"]\n"
    ));
    let before = e.config_text();
    for extra in [&[][..], &["--json"][..]] {
        let mut cmd = e.item_cmd();
        cmd.env_remove("SYSTEM_OPS_OFFLINE");
        let out = cmd.args(["item", "suggest"]).args(extra).assert().success();
        assert!(!out.get_output().stdout.is_empty());
        let text = String::from_utf8_lossy(&out.get_output().stdout).into_owned();
        assert!(text.contains(&remote), "{text}");
    }
    assert_eq!(e.config_text(), before);
    // 데이터 폴더에도 아무것도 쓰지 않습니다. (보고서도 캐시도 없음)
    assert_eq!(std::fs::read_dir(e.data()).unwrap().count(), 0);
    // 원격과 조회 주소가 가리킨 포트에 온 연결이 없습니다. (조회도, git ls-remote도 하지 않았습니다)
    match listener.accept() {
        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("조사가 네트워크에 접속했습니다: {other:?}"),
    }
}

// 조사는 프로그램을 실행하지 않습니다. 찾은 파일을 그 경로로도, 이름만으로도(실행한 쪽의 PATH에서 찾아) 실행하지 않습니다.
// 자식의 PATH 맨 앞 폴더에 조사가 아는 프로그램의 이름으로 된 스크립트를 둡니다. (git은 뺍니다. 조사가 저장소를 git으로 읽습니다)
// 스크립트는 실행되면 표시 파일(ran-<이름>)을 남길 뿐입니다. item suggest는 글로도 JSON으로도 그 프로그램들을 후보로 내면서
// 표시를 하나도 남기지 않습니다. 이 장비를 정하고 그 가운데 하나를 등록해 점검하면 그 프로그램의 표시가 생깁니다.
// (스크립트가 실행되면 표시가 남는다는 증거입니다)
#[test]
fn item_suggest_runs_no_program_even_by_its_name() {
    let e = env();
    let ran = e.make_dir("ran");
    let known = [
        "claude", "codex", "node", "python3", "docker", "rustc", "gh", "pm2",
    ];
    for name in known {
        e.marker_program(name, &ran);
    }
    // 조사가 git을 부르는 길도 지나도록 도구를 찾을 폴더에 저장소를 둡니다.
    e.init_repo_with_remote(
        &e.home().join("tools/demo-kit"),
        "https://example.com/demo/demo-kit.git",
    );
    e.write_config("[item_suggest]\nroots = [\"~/tools\"]\n");
    let markers = || -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&ran)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };

    let lines = e.suggest_lines(&[]);
    for name in known {
        let listed = lines.iter().any(|line| {
            let cells: Vec<&str> = line.split('\t').collect();
            cells.get(1) == Some(&"프로그램") && cells.get(2) == Some(&name)
        });
        assert!(listed, "{name}: {lines:#?}");
    }
    assert!(
        lines.iter().any(|line| line.contains("\tdemo-kit\t")),
        "{lines:#?}"
    );
    assert_eq!(markers(), Vec::<String>::new());

    let out = e
        .item_cmd()
        .args(["item", "suggest", "--json"])
        .assert()
        .success();
    let survey: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let programs: Vec<&str> = survey["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["kind"] == "program")
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    for name in known {
        assert!(programs.contains(&name), "{name}: {programs:?}");
    }
    assert_eq!(markers(), Vec::<String>::new());

    // 이 장비 정하기와 등록도 프로그램을 실행하지 않고, 점검이 등록한 프로그램을 실행합니다.
    e.register_this_device("demo-mac", "pc", "company");
    e.item_cmd()
        .args(["item", "add", "program", "node"])
        .assert()
        .success();
    assert_eq!(markers(), Vec::<String>::new());
    e.item_cmd().args(["check", "--offline"]).assert().success();
    assert!(
        markers().contains(&"ran-node".to_string()),
        "{:?}",
        markers()
    );
}

#[test]
fn item_root_add_and_remove() {
    let e = env();
    let tools = e.make_dir("home/tools");
    e.item_cmd()
        .args(["item", "root", "add", tools.to_str().unwrap()])
        .assert()
        .success();
    let saved = e.config_text();
    assert!(saved.contains("roots = [\"~/tools\"]"), "{saved}");
    // 프로젝트의 훑을 폴더와는 따로입니다.
    assert!(!saved.contains("[suggest]"), "{saved}");
    // 같은 폴더를 또 더해도 하나뿐입니다.
    e.item_cmd()
        .args(["item", "root", "add", tools.to_str().unwrap()])
        .assert()
        .success();
    assert_eq!(e.config_text().matches("~/tools").count(), 1);
    // 없는 폴더는 더할 수 없습니다.
    e.item_cmd()
        .args(["item", "root", "add", e.path("home/none").to_str().unwrap()])
        .assert()
        .failure()
        .stderr(predicate::str::contains("오류:"));
    e.item_cmd()
        .args(["item", "root", "remove", tools.to_str().unwrap()])
        .assert()
        .success();
    assert!(!e.config_text().contains("~/tools"), "{}", e.config_text());
    e.item_cmd()
        .args(["item", "root", "remove", tools.to_str().unwrap()])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "오류: 도구를 찾을 폴더가 아닙니다",
        ));
}

// item root의 도움말은 도구를 찾을 폴더를 말합니다. 프로젝트의 "훑을 폴더"라는 말은 나오지 않습니다.
#[test]
fn item_root_help_talks_about_tool_folders() {
    let e = env();
    let out = e
        .item_cmd()
        .args(["item", "root", "--help"])
        .assert()
        .success();
    let help = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(help.contains("도구를 찾을 폴더"), "{help}");
    assert!(!help.contains("훑을 폴더"), "{help}");
}

// 도구를 등록할 때 원격 이름을 적지 않으면 origin과 견줍니다. 도움말도 그렇게 말합니다.
#[test]
fn item_add_tool_help_says_a_missing_remote_means_origin() {
    let e = env();
    let out = e
        .item_cmd()
        .args(["item", "add", "tool", "--help"])
        .assert()
        .success();
    let help = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(help.contains("견줄 원격 이름 (없으면 origin)"), "{help}");
    assert!(!help.contains("하나뿐인"), "{help}");
}

#[test]
fn item_names_with_at_and_slash() {
    let e = env();
    let items = [
        ("claude-plugin", "a b@demo-market"),
        ("skill", "demo/skill name"),
        ("marketplace", "demo market"),
    ];
    e.register_this_device("demo-mac", "pc", "company");
    for (kind, name) in items {
        e.item_cmd()
            .args(["item", "add", kind, name, "--scope", "personal"])
            .assert()
            .success();
    }
    let json = e.item_list_json();
    let names: Vec<&str> = json
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["a b@demo-market", "demo/skill name", "demo market"]);
    let listed = e.item_cmd().args(["item", "list"]).assert().success();
    assert_eq!(
        stdout_lines(&listed)[0],
        "demo-mac\tClaude 플러그인\ta b@demo-market\t개인"
    );

    // 고치고, 숨기고 되돌리고, 지웁니다.
    for (kind, name) in items {
        e.item_cmd()
            .args(["item", "edit", kind, name, "--scope", "company"])
            .assert()
            .success();
    }
    assert!(
        e.item_list_json()
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["scope"] == "company")
    );
    e.item_cmd()
        .args(["item", "hide", "skill", "demo/skill name"])
        .assert()
        .success();
    e.item_cmd()
        .args(["item", "unhide", "skill", "demo/skill name"])
        .assert()
        .success();
    for (kind, name) in items {
        e.item_cmd()
            .args(["item", "remove", kind, name])
            .assert()
            .success();
    }
    assert_eq!(e.item_list_json(), serde_json::json!([]));
}

#[test]
fn registered_items_appear_in_the_next_check() {
    let e = env();
    e.fake_program("demo-prog", "1.2.3");
    let tool = e.home().join("tools/demo-tools");
    e.init_repo_with_remote(&tool, "https://example.com/demo/demo-tools.git");
    e.register_this_device("demo-mac", "pc", "company");
    e.item_cmd()
        .args(["item", "add", "tool", tool.to_str().unwrap()])
        .assert()
        .success();
    e.item_cmd()
        .args(["item", "add", "program", "demo-prog"])
        .assert()
        .success();
    // 등록하지 않은 프로그램(셸의 PATH에 둔 가짜 demo-other)은 점검하지 않습니다.
    e.fake_program("demo-other", "22.1.0");

    let out = e
        .item_cmd()
        .args(["check", "--offline", "--json"])
        .assert()
        .success();
    let both: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let local = &both["local"];
    let programs: Vec<&str> = local["devices"][0]["programs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(programs, ["demo-prog"], "{local}");
    assert_eq!(
        local["devices"][0]["programs"][0]["version"], "1.2.3",
        "{local}"
    );
    let plugins: Vec<(&str, &str)> = local["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["kind"].as_str().unwrap(), p["name"].as_str().unwrap()))
        .collect();
    assert_eq!(plugins, [("tool", "demo-tools")], "{local}");
    // 회사 장비와 회사 도구라 개인 보고서는 비어 있습니다.
    assert_eq!(both["personal"]["devices"], serde_json::json!([]), "{both}");
    assert_eq!(both["personal"]["plugins"], serde_json::json!([]));
}

// system-ops의 PATH 앞에 같은 이름의 다른 프로그램(9.9.9)을 두어도, PATH에 진짜 ssh를 막는 폴더와 git 폴더만 있어도, 점검은 셸 시작 파일이 정한
// PATH에서 임시 bin의 프로그램(1.2.3)을 읽습니다. 이 장비의 줄은 system-ops를 띄운 PATH와 상관없이 같습니다.
#[test]
fn this_device_rows_are_the_same_whatever_path_system_ops_was_started_with() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    e.register_this_device("demo-mac", "pc", "company");
    e.fake_program("demo-tool", "1.2.3");
    e.item_cmd()
        .args(["item", "add", "program", "demo-tool"])
        .assert()
        .success();
    let decoy = e.make_dir("other-bin").join("demo-tool");
    std::fs::write(&decoy, "#!/bin/sh\necho \"demo-tool 9.9.9\"\n").unwrap();
    std::fs::set_permissions(&decoy, std::fs::Permissions::from_mode(0o755)).unwrap();
    let with_decoy = e.child_path(&[e.path("other-bin")]);
    let guard_and_git = e.child_path(&[]);
    // 점검 한 번의 이 장비 줄을 통째로 꺼냅니다. 읽은 때(readAt)만 뺍니다. 점검마다 다른 시각이기 때문입니다.
    let rows = |path: &std::ffi::OsStr| -> Vec<serde_json::Value> {
        let out = e
            .cmd()
            .env("PATH", path)
            .args(["check", "--json"])
            .assert()
            .success();
        let both: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        both["local"]["devices"][0]["programs"]
            .as_array()
            .unwrap_or_else(|| panic!("장비 구역이 없습니다: {both}"))
            .iter()
            .map(|p| {
                let mut row = p.clone();
                row.as_object_mut()
                    .unwrap_or_else(|| panic!("줄이 객체가 아닙니다: {p}"))
                    .remove("readAt");
                row
            })
            .collect()
    };
    let first = rows(with_decoy.as_os_str());
    // 두 번째 점검이 첫 번째 결과를 이어받지 않게 보고서를 지웁니다.
    std::fs::remove_dir_all(e.data().join("reports")).unwrap();
    let second = rows(guard_and_git.as_os_str());
    // system-ops를 띄운 PATH의 폴더는 다른 사본(others)으로도 보이지 않습니다. 셸에 그 PATH가 닿으면 임시 bin이 앞이라
    // 읽은 파일은 같고, 미끼가 다른 사본으로만 나타납니다.
    for (run, rows) in [("첫 번째", &first), ("두 번째", &second)] {
        assert_eq!(rows.len(), 1, "{run}: {rows:?}");
        assert_eq!(rows[0]["others"], serde_json::json!([]), "{run}: {rows:?}");
    }
    assert_eq!(first, second);
    assert_eq!(first[0]["name"], "demo-tool");
    assert_eq!(first[0]["version"], "1.2.3");
    let file = first[0]["file"].as_str().unwrap_or_default();
    assert!(file.ends_with("/bin/demo-tool"), "{file}");
    assert!(!file.contains("other-bin"), "{file}");
}

// 점검이 쓴 결과가 있을 때, 명령으로 항목의 구분을 고치거나 항목을 지우면 그 항목의 줄과 결과가 보고서에서 바로 사라집니다.
// 다른 점검이 check.lock을 쥐고 있는 동안에는 고치기·지우기를 거절하고 설정도 보고서도 그대로 둡니다.
#[test]
fn item_edit_and_remove_purge_reports_and_respect_a_running_check() {
    let e = env();
    e.fake_program("demo-prog", "1.2.3");
    let tool = e.home().join("tools/demo-tools");
    e.init_repo_with_remote(&tool, "https://example.com/demo/demo-tools.git");
    // 손댄 파일이 있어 도구에 결과(plugin.dirty)가 생깁니다.
    std::fs::write(tool.join("new.txt"), "demo").unwrap();
    e.register_this_device("demo-mac", "pc", "personal");
    e.item_cmd()
        .args(["item", "add", "tool", tool.to_str().unwrap()])
        .args(["--scope", "personal"])
        .assert()
        .success();
    e.item_cmd()
        .args(["item", "add", "program", "demo-prog"])
        .assert()
        .success();
    e.item_cmd().args(["check", "--offline"]).assert().success();
    let personal_json = || read_json(&e.data().join("reports/personal.json"));
    let tool_rows = |report: &serde_json::Value| -> usize {
        report["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["kind"] == "tool" && p["name"] == "demo-tools")
            .count()
    };
    let tool_findings = |report: &serde_json::Value| -> usize {
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| {
                f["id"]
                    .as_str()
                    .unwrap()
                    .ends_with(":demo-mac/tool/demo-tools")
            })
            .count()
    };
    let program_rows = |report: &serde_json::Value| -> usize {
        report["devices"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|d| d["programs"].as_array().unwrap())
            .filter(|p| p["name"] == "demo-prog")
            .count()
    };
    let personal = personal_json();
    assert_eq!(tool_rows(&personal), 1, "{personal}");
    assert!(tool_findings(&personal) > 0, "{personal}");
    assert_eq!(program_rows(&personal), 1, "{personal}");

    // 다른 점검(다른 프로세스)이 잠금을 잡은 동안에는 고치지도 지우지도 못합니다.
    let (config, personal_text, local_text) = (
        e.config_text(),
        e.report_text("personal.json"),
        e.report_text("local.json"),
    );
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(e.data().join("check.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let edit = ["item", "edit", "tool", "demo-tools", "--scope", "company"];
    let remove = ["item", "remove", "program", "demo-prog"];
    for args in [&edit[..], &remove[..]] {
        e.item_cmd()
            .args(args)
            .assert()
            .failure()
            .code(1)
            .stderr(predicate::str::contains(
                "오류: 다른 점검이 이미 돌고 있습니다",
            ));
    }
    assert_eq!(e.config_text(), config);
    assert_eq!(e.report_text("personal.json"), personal_text);
    assert_eq!(e.report_text("local.json"), local_text);

    // 잠금이 풀리면 됩니다. 다른 시험이 같은 순간에 띄운 자식 프로세스가 exec 직전까지 서술자의 사본을
    // 쥐고 있을 수 있어서, 닫기 전에 먼저 풉니다.
    lock.unlock().unwrap();
    drop(lock);
    let when_free = |args: &[&str]| {
        e.item_cmd().args(args).assert().success();
    };
    // 도구를 회사로 고치면 그 줄과 결과가 개인 보고서에서 사라집니다. 프로그램 줄은 남습니다.
    when_free(&edit);
    let personal = personal_json();
    assert_eq!(tool_rows(&personal), 0, "{personal}");
    assert_eq!(tool_findings(&personal), 0, "{personal}");
    assert_eq!(program_rows(&personal), 1, "{personal}");
    // 프로그램을 지우면 이 장비의 보고서(개인)에서 그 줄이 사라집니다.
    when_free(&remove);
    assert_eq!(program_rows(&personal_json()), 0);
    assert!(!e.config_text().contains("demo-prog"));
}

// 프로그램의 읽는 곳이 비공개 이름 패턴에 걸리는 npm 패키지면 묻지 않습니다.
// 가짜 서버에 요청이 하나도 없고, 최신은 없고 상태는 "최신 확인 안 함"(unknown)이고, npm 조회 기록도 없습니다.
#[test]
fn a_private_npm_program_source_is_never_requested() {
    let e = env();
    e.fake_program("demo-cli", "1.2.3");
    let mut server = mockito::Server::new();
    let any = server.mock("GET", mockito::Matcher::Any).expect(0).create();
    e.write_config(&lookup_config(
        &server,
        "[security]\nprivate_name_patterns = [\"@demo/\"]\n\n\
         [[items]]\nkind = \"program\"\nname = \"demo-cli\"\nsource = \"npm:@demo/cli\"\n",
    ));
    e.register_this_device("demo-mac", "pc", "company");

    let mut cmd = e.item_cmd();
    cmd.env_remove("SYSTEM_OPS_OFFLINE");
    let out = cmd.args(["check", "--json"]).assert().success();
    any.assert();
    let both: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let local = &both["local"];
    assert_eq!(
        local["devices"][0]["programs"][0]["name"], "demo-cli",
        "{local}"
    );
    assert_eq!(
        local["devices"][0]["programs"][0]["version"], "1.2.3",
        "{local}"
    );
    assert!(
        local["devices"][0]["programs"][0]
            .get("latest")
            .is_none_or(|v| v.is_null()),
        "{local}"
    );
    assert_eq!(
        local["devices"][0]["programs"][0]["status"], "unknown",
        "{local}"
    );
    let text = local.to_string();
    assert!(!text.contains("\"npm\""), "{text}");
}

// 취약점이 있는 프로그램은 터미널과 보고서에 알리고, OSV만 닫힌 다음 점검에서도 지난 캐시로 같은 결과를 냅니다.
// 그때 줄에는 확인하지 못했다는 표시(vulnMissed)가, 보고서에는 조회 실패가 있습니다. 보고서에 npm 꾸러미 이름은 없습니다.
#[test]
fn a_vulnerable_program_is_told_and_stays_from_the_cache_when_osv_is_closed() {
    const LINE: &str =
        "[high] demo-mac/demo-cli  demo-cli 1.2.3에 알려진 취약점 1개 (고친 버전 1.2.4)";
    const ID: &str = "program.vuln:demo-mac/demo-cli";
    let e = env();
    e.fake_program("demo-cli", "1.2.3");
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/demo-pkg/latest")
        .with_body(r#"{"version":"1.2.4"}"#)
        .create();
    let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = bodies.clone();
    server
        .mock("POST", "/v1/querybatch")
        .with_body_from_request(move |request| {
            let body = String::from_utf8_lossy(request.body().unwrap()).to_string();
            seen.lock().unwrap().push(body);
            br#"{"results":[{"vulns":[{"id":"GHSA-demo-0001"}]}]}"#.to_vec()
        })
        .create();
    server
        .mock("GET", "/v1/vulns/GHSA-demo-0001")
        .with_body(
            r#"{"id":"GHSA-demo-0001",
                "database_specific":{"severity":"HIGH"},
                "affected":[{"package":{"ecosystem":"npm","name":"demo-pkg"},
                  "ranges":[{"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"1.2.4"}]}]}]}"#,
        )
        .create();
    e.write_config(&lookup_config(
        &server,
        "[[items]]\nkind = \"program\"\nname = \"demo-cli\"\nsource = \"npm:demo-pkg\"\n",
    ));
    e.register_this_device("demo-mac", "pc", "company");
    let check = || {
        let mut cmd = e.item_cmd();
        cmd.env_remove("SYSTEM_OPS_OFFLINE");
        cmd.arg("check").assert().success()
    };

    let out = check();
    let local = read_json(&e.data().join("reports/local.json"));
    assert!(stdout_lines(&out).iter().any(|line| line == LINE), "{out}");
    assert_eq!(bodies.lock().unwrap().len(), 1);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&bodies.lock().unwrap()[0]).unwrap(),
        serde_json::json!({"queries": [{"package": {"name": "demo-pkg", "ecosystem": "npm"}, "version": "1.2.3"}]})
    );
    let vuln = finding(&local, ID).expect("program.vuln");
    assert_eq!(vuln["severity"], "high");
    assert_eq!(
        vuln["title"],
        "demo-cli 1.2.3에 알려진 취약점 1개 (고친 버전 1.2.4)"
    );
    assert_eq!(vuln["programVuln"]["count"], 1);
    assert_eq!(vuln["programVuln"]["unfixed"], 0);
    assert_eq!(vuln["programVuln"]["fixed"], "1.2.4");
    assert_eq!(vuln["programVuln"]["malicious"], false);
    assert!(
        local["devices"][0]["programs"][0]
            .get("vulnMissed")
            .is_none()
    );
    assert_eq!(lookup_status(&local, "osv").unwrap()["ok"], true);
    assert!(!e.report_text("local.json").contains("demo-pkg"));

    // OSV의 주소만 닫힌 포트로 바꿉니다. 나머지 출처는 가짜 서버에 그대로 닿습니다.
    let closed = "osv = \"http://127.0.0.1:9\"";
    let config = e
        .config_text()
        .replace(&format!("osv = \"{}\"", server.url()), closed);
    assert!(config.lines().any(|line| line == closed), "{config}");
    e.write_config(&config);

    let out = check();
    assert!(stdout_lines(&out).iter().any(|line| line == LINE), "{out}");
    let stderr = String::from_utf8_lossy(&out.get_output().stderr).into_owned();
    assert!(
        stderr.contains("경고: 공개 정보 조회 실패 (osv)"),
        "{stderr}"
    );
    let again = read_json(&e.data().join("reports/local.json"));
    let kept = finding(&again, ID).expect("program.vuln");
    assert_eq!(kept["severity"], vuln["severity"]);
    assert_eq!(kept["title"], vuln["title"]);
    assert_eq!(again["devices"][0]["programs"][0]["vulnMissed"], true);
    assert!(finding(&again, "lookup.failed:osv").is_some());
    assert_eq!(lookup_status(&again, "osv").unwrap()["ok"], false);
    assert_eq!(bodies.lock().unwrap().len(), 1);
    assert!(!e.report_text("local.json").contains("demo-pkg"));
}

// 4단계 모양의 설정입니다. 장비 둘, 프로젝트 하나, git 플러그인 둘, 개인 실행 파일 플러그인 하나, [claude]의 목록이 있습니다.
const STAGE4_CONFIG: &str = r#"[[devices]]
name = "demo-mac"
kind = "pc"
scope = "personal"

[[devices]]
name = "demo-home"
kind = "server"
scope = "personal"

[[projects]]
name = "demo-app"
scope = "personal"
path = "~/code/demo-app"

[[plugins]]
name = "demo-tools"
kind = "git"
scope = "personal"
path = "~/tools/demo-tools"

[[plugins]]
name = "demo-kit"
kind = "git"
scope = "personal"
path = "~/tools/demo-kit"
remote = "upstream"

[[plugins]]
name = "demo-cli"
kind = "binary"
scope = "personal"
command = "demo-cli"
github_repo = "demo/demo-cli"

[claude]
company_marketplaces = ["corp-market"]
personal_marketplaces = ["demo-market"]
"#;

// 4단계 모양의 설정도 멈추지 않고 읽힙니다. 읽을 때 장비 항목으로 옮기고 안내를 stderr에 남기며(옮긴 항목을 이 장비의 것으로
// 정했다는 안내까지), 설정 파일은 바꾸지 않습니다.
// 옮긴 항목은 점검에도 그대로 쓰입니다. (이 장비가 개인 장비라 모두 개인 보고서에 들어갑니다)
#[test]
fn stage4_config_runs_and_reports_the_move() {
    let e = env();
    e.fake_program("demo-cli", "1.2.3");
    e.init_repo_with_commit(&e.home().join("code/demo-app"));
    for name in ["demo-tools", "demo-kit"] {
        e.init_repo_with_commit(&e.home().join("tools").join(name));
    }
    e.write_config(STAGE4_CONFIG);
    e.bind_this_device("demo-mac");

    let listed = e.item_cmd().args(["item", "list"]).assert().success();
    assert_eq!(
        stdout_lines(&listed),
        [
            "demo-mac\t도구\tdemo-tools\t개인\t~/tools/demo-tools",
            "demo-mac\t도구\tdemo-kit\t개인\t~/tools/demo-kit\t원격 upstream",
            "demo-mac\t프로그램\tdemo-cli\t—\tgithub:demo/demo-cli\t자동 업데이트",
        ]
    );
    let stderr = String::from_utf8(listed.get_output().stderr.clone()).unwrap();
    assert_eq!(
        stderr.lines().collect::<Vec<_>>(),
        [
            "옛 플러그인 3개를 장비 항목으로 옮겼습니다 (도구 2개, 프로그램 1개). 다음에 저장할 때 설정 파일이 새 모양이 됩니다",
            "실행 파일 플러그인은 프로그램이 됐습니다. 결과는 이 장비의 구분인 보고서에 program.… 이름으로 들어가고, 이 장비를 등록해야 점검되며, 명령이 없을 때는 결과 없이 상태만 보입니다",
            "프로그램과 Claude 플러그인은 등록한 것만 점검합니다. 등록 화면의 항목 추천이나 system-ops item suggest 에서 골라 등록하세요",
            FILLED_THREE,
        ]
    );
    assert_eq!(e.config_text(), STAGE4_CONFIG);

    let out = e
        .item_cmd()
        .args(["check", "--offline", "--json"])
        .assert()
        .success();
    let both: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let personal = &both["personal"];
    let plugins: Vec<(&str, &str)> = personal["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["kind"].as_str().unwrap(), p["name"].as_str().unwrap()))
        .collect();
    assert_eq!(
        plugins,
        [("tool", "demo-kit"), ("tool", "demo-tools")],
        "{personal}"
    );
    let programs: Vec<&str> = personal["devices"][0]["programs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(programs, ["demo-cli"], "{personal}");
    assert_eq!(
        personal["devices"][0]["programs"][0]["version"], "1.2.3",
        "{personal}"
    );
    assert_eq!(both["local"]["plugins"], serde_json::json!([]));
    assert_eq!(both["local"]["devices"], serde_json::json!([]), "{both}");
    // 점검도 설정 파일을 바꾸지 않습니다.
    assert_eq!(e.config_text(), STAGE4_CONFIG);
}

// ---- 설정의 모양 번호와 멈춤 ----

impl TestEnv {
    // 가짜 홈 아래의 설정 폴더(~/.config/system-ops)입니다. 없으면 만듭니다.
    fn home_config_dir(&self) -> PathBuf {
        let dir = self.home().join(".config/system-ops");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // item_cmd에 설정 폴더만 가짜 홈 아래(home_config_dir)로 바꾼 명령입니다. 경로가 든 글이 `~/…` 꼴로 나옵니다.
    fn home_config_cmd(&self) -> assert_cmd::Command {
        let mut cmd = self.item_cmd();
        cmd.env("SYSTEM_OPS_CONFIG_DIR", self.home_config_dir());
        cmd
    }
}

// 설정 폴더가 홈 아래일 때, 예전 실행 파일이 저장한 설정에서 멈추며 사용자에게 보이는 글입니다.
const OLDER_STOP: &str = concat!(
    "설정 파일을 예전 system-ops가 저장했습니다 (config_version 줄이 없습니다). 새 판이 적어 둔 ssh 별칭과 항목의 장비 이름이 지워졌을 수 있어 이 파일을 읽지 않습니다.\n",
    "켜 둔 예전 system-ops(화면 포함)를 먼저 끄고, 둘 가운데 하나를 하세요.\n",
    "1) 새 판이 마지막으로 저장한 설정으로 되돌립니다. 예전 system-ops가 그 뒤에 바꾼 것은 사라집니다.\n",
    "   cp ~/.config/system-ops/config.toml.last-saved ~/.config/system-ops/config.toml\n",
    "2) 지금 파일 그대로 다시 시작합니다. 모든 항목이 이 장비의 것이 되고 ssh 별칭은 없어집니다.\n",
    "   rm ~/.config/system-ops/config.toml.last-saved",
);

// 폴더 안 파일의 (이름, 내용)입니다. 이름 차례로 늘어놓아, 명령 앞뒤의 폴더를 그대로 견줄 수 있습니다.
fn files_in(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            (name, std::fs::read(entry.path()).unwrap())
        })
        // 설정 저장의 잠금 파일은 빈 파일이고 설정이 아니다.
        .filter(|(name, _)| name != "save.lock")
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

// 예전 실행 파일이 저장한 설정(번호 줄이 없고 새 판의 사본이 옆에 있음)이면, 설정을 읽는 명령은 모두
// 멈춤 글만 찍고 1로 끝나며 설정 폴더의 파일을 하나도 바꾸지 않습니다. report는 멈춤 글 대신 보고서를 보이지 않는다는 한 줄만 찍고 1로 끝납니다.
#[test]
fn every_config_command_prints_only_the_stop_text() {
    let e = env();
    let dir = e.home_config_dir();
    let config = "[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n\n\
                  [[items]]\nkind = \"program\"\nname = \"demo-cli\"\n";
    std::fs::write(dir.join("config.toml"), config).unwrap();
    std::fs::write(
        dir.join("config.toml.last-saved"),
        format!("config_version = 1\n{config}"),
    )
    .unwrap();
    std::fs::write(dir.join("this-device"), "demo-mac\n").unwrap();
    std::fs::write(
        dir.join("this-device.bound"),
        common::bound_line(common::TEST_MACHINE, "demo-mac"),
    )
    .unwrap();
    let before = files_in(&dir);

    let commands: [&[&str]; 9] = [
        &["check"],
        &["project", "list"],
        &["device", "list"],
        &[
            "device",
            "add",
            "demo-mini",
            "--kind",
            "pc",
            "--scope",
            "company",
        ],
        &["device", "this", "demo-mac"],
        &["item", "list"],
        &["item", "add", "program", "demo-tool"],
        &["identity", "list"],
        &["identity", "add", "demo"],
    ];
    for args in commands {
        e.home_config_cmd()
            .args(args)
            .assert()
            .failure()
            .code(1)
            .stdout("")
            .stderr(format!("오류: {OLDER_STOP}\n"));
    }
    e.home_config_cmd()
        .args(["report"])
        .assert()
        .failure()
        .code(1)
        .stdout("")
        .stderr("오류: 설정을 읽지 못해 보고서를 보이지 않습니다\n");
    assert_eq!(files_in(&dir), before);
}

// ---- 지난 설정을 이 장비로 채우기와 멈춤에서 나오기 ----

// 5단계 모양의 설정입니다. 장비 둘과 장비를 적지 않은 항목 셋(프로그램 node, 스킬 demo-skill, 마켓플레이스 demo-market)이 있고
// 번호 줄이 없습니다.
const STAGE5_CONFIG: &str = "[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n\n[[devices]]\nname = \"demo-server\"\nkind = \"server\"\nscope = \"personal\"\n\n[[items]]\nkind = \"program\"\nname = \"node\"\n\n[[items]]\nkind = \"skill\"\nname = \"demo-skill\"\n\n[[items]]\nkind = \"marketplace\"\nname = \"demo-market\"\n";
// 장비를 적지 않은 항목 셋을 이 장비(demo-mac)의 것으로 정했다는 안내입니다. 앞은 넘어오기 전 사본이 아직 없을 때, 뒤는 있을 때입니다.
const FILLED_THREE: &str = "항목 3개를 이 장비(demo-mac)의 것으로 정했습니다. 다음에 저장할 때 설정 파일에 장비 이름이 적히고, 그 전의 설정 파일은 config.toml.before-version-1 로 남습니다";
const FILLED_THREE_SHORT: &str = "항목 3개를 이 장비(demo-mac)의 것으로 정했습니다. 다음에 저장할 때 설정 파일에 장비 이름이 적힙니다";

// 가짜 홈 아래 설정 폴더에 STAGE5_CONFIG와 이 기계에 묶은 이 장비 표시(demo-mac)를 쓰고 그 폴더를 돌려줍니다.
fn stage5_config_dir(e: &TestEnv) -> PathBuf {
    let dir = e.home_config_dir();
    std::fs::write(dir.join("config.toml"), STAGE5_CONFIG).unwrap();
    std::fs::write(dir.join("this-device"), "demo-mac\n").unwrap();
    std::fs::write(
        dir.join("this-device.bound"),
        common::bound_line(common::TEST_MACHINE, "demo-mac"),
    )
    .unwrap();
    dir
}

// 새 판이 한 번 저장한(`identity add demo`) 뒤, 예전 실행 파일이 번호 줄과 장비 이름 없이 다시 저장한 설정 폴더입니다.
// 예전 실행 파일은 개인 계정 demo-old를 더했습니다. (STAGE5_CONFIG 뒤에 [identity]의 demo, demo-old)
fn stopped_by_an_older_save(e: &TestEnv) -> PathBuf {
    let dir = stage5_config_dir(e);
    e.home_config_cmd()
        .args(["identity", "add", "demo"])
        .assert()
        .success();
    std::fs::write(
        dir.join("config.toml"),
        format!("{STAGE5_CONFIG}\n[identity]\npersonal_github_logins = [\"demo\", \"demo-old\"]\n"),
    )
    .unwrap();
    dir
}

// 5단계 모양의 설정은 읽을 때 장비를 적지 않은 항목을 이 장비의 것으로 정하고 명령마다 알립니다. 읽기만 하는 명령은 파일을
// 바꾸지 않습니다. 처음 저장하면 번호 줄과 장비 이름이 적히고 그 전의 글이 넘어오기 전 사본으로 남으며, 그 뒤로는 알리지 않습니다.
#[test]
fn a_stage5_config_moves_to_this_device_and_the_first_save_writes_version_and_copies() {
    let e = env();
    let dir = stage5_config_dir(&e);
    // 설정 폴더 안 파일의 이름입니다(이름 차례).
    let names =
        |dir: &Path| -> Vec<String> { files_in(dir).into_iter().map(|(name, _)| name).collect() };

    e.home_config_cmd()
        .args(["item", "list"])
        .assert()
        .success()
        .stderr(format!("{FILLED_THREE}\n"));
    assert_eq!(
        std::fs::read_to_string(dir.join("config.toml")).unwrap(),
        STAGE5_CONFIG
    );
    assert_eq!(
        names(&dir),
        ["config.toml", "this-device", "this-device.bound"]
    );

    e.home_config_cmd()
        .args(["identity", "add", "demo"])
        .assert()
        .success()
        .stderr(format!("{FILLED_THREE}\n"));
    let saved = std::fs::read_to_string(dir.join("config.toml")).unwrap();
    assert_eq!(saved.lines().next(), Some("config_version = 1"), "{saved}");
    assert_eq!(saved.matches("device = \"demo-mac\"").count(), 3, "{saved}");
    assert_eq!(
        std::fs::read_to_string(dir.join("config.toml.before-version-1")).unwrap(),
        STAGE5_CONFIG
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("config.toml.last-saved")).unwrap(),
        saved
    );
    assert_eq!(
        names(&dir),
        [
            "config.toml",
            "config.toml.before-version-1",
            "config.toml.last-saved",
            "this-device",
            "this-device.bound"
        ]
    );

    e.home_config_cmd()
        .args(["item", "list"])
        .assert()
        .success()
        .stderr("");
}

// 새 판이 저장한 뒤 예전 실행 파일이 다시 저장한 설정이면, 읽기만 하는 명령도 이 장비를 정하는 명령도 저장하는 명령도
// 멈춤 글만 찍고 1로 끝나며 설정 폴더의 파일을 하나도 바꾸지 않습니다.
#[test]
fn a_config_saved_by_an_older_binary_stops_every_command_and_changes_nothing() {
    let e = env();
    let dir = stopped_by_an_older_save(&e);
    let before = files_in(&dir);
    let commands: [&[&str]; 3] = [
        &["item", "list"],
        &["device", "this", "demo-mac"],
        &["identity", "add", "demo-new"],
    ];
    for args in commands {
        e.home_config_cmd()
            .args(args)
            .assert()
            .failure()
            .code(1)
            .stdout("")
            .stderr(format!("오류: {OLDER_STOP}\n"));
    }
    assert_eq!(files_in(&dir), before);
}

// 멈춤 글이 말하는 두 길이 모두 됩니다.
// 1) 마지막 저장 사본으로 되돌리면 새 판이 저장한 설정(번호 줄과 장비 이름이 있음)으로 읽혀 알릴 것이 없고,
//    예전 실행 파일이 그 뒤에 더한 계정은 사라집니다.
// 2) 사본을 지우면 지금 파일 그대로 지난 설정으로 읽혀 항목이 다시 이 장비의 것이 됩니다. 넘어오기 전 사본이 이미 있어
//    짧은 안내입니다.
#[test]
fn both_ways_out_of_the_stop_work() {
    let e = env();
    let dir = stopped_by_an_older_save(&e);
    std::fs::copy(dir.join("config.toml.last-saved"), dir.join("config.toml")).unwrap();
    e.home_config_cmd()
        .args(["item", "list"])
        .assert()
        .success()
        .stderr("");
    e.home_config_cmd()
        .args(["identity", "list"])
        .assert()
        .success()
        .stdout("demo\n");

    let e = env();
    let dir = stopped_by_an_older_save(&e);
    std::fs::remove_file(dir.join("config.toml.last-saved")).unwrap();
    e.home_config_cmd()
        .args(["identity", "list"])
        .assert()
        .success()
        .stdout("demo\ndemo-old\n")
        .stderr(format!("{FILLED_THREE_SHORT}\n"));
}

#[test]
fn a_device_edit_prints_how_many_opinions_went_back() {
    let e = env();
    let item = |name: &str| {
        format!(
            "\n[[items]]\ndevice = \"demo-mini\"\nkind = \"program\"\nname = \"{name}\"\nupdate = \"allow\"\n"
        )
    };
    let devices = "[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"personal\"\nssh = \"demo-mini-alias\"\n";
    e.write_config(&format!("{devices}{}{}", item("demo-a"), item("demo-b")));
    e.register_this_device("demo-mac", "pc", "company");
    let out = e
        .cmd()
        .args(["device", "edit", "demo-mini", "--scope", "company"])
        .assert()
        .success();
    let err = String::from_utf8_lossy(&out.get_output().stderr).into_owned();
    assert!(
        err.lines()
            .any(|line| line.starts_with("올려도 됨 2개가 꺼졌습니다.")),
        "{err}"
    );
    assert!(!e.config_text().contains("update"), "{}", e.config_text());
}

#[test]
fn an_item_edit_prints_how_many_opinions_went_back() {
    let e = env();
    let devices = "[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"personal\"\nssh = \"demo-mini-alias\"\n";
    let item = "\n[[items]]\ndevice = \"demo-mini\"\nkind = \"program\"\nname = \"demo-cli\"\nupdate = \"allow\"\n";
    e.write_config(&format!("{devices}{item}"));
    e.register_this_device("demo-mac", "pc", "company");
    let out = e
        .cmd()
        .args([
            "item",
            "edit",
            "program",
            "demo-cli",
            "--device",
            "demo-mini",
            "--command",
            "demo2",
        ])
        .assert()
        .success();
    let err = String::from_utf8_lossy(&out.get_output().stderr).into_owned();
    let line = "올려도 됨 1개가 꺼졌습니다. 다시 켜려면 system-ops item edit program <이름> --device <장비> --update allow를 쓰세요";
    assert!(err.lines().any(|l| l == line), "{err}");
    let text = e.config_text();
    assert!(!text.contains("update"), "{text}");
    assert!(text.contains("demo2"), "{text}");
}

const ALLOW_VALUES: &str = "올려도 됨으로 둘 항목\n  장비: demo-mini (개발 PC · 개인)\n  들어가는 길: ssh 별칭 demo-mini-alias\n  프로그램: demo-cli\n  명령 낱말: demo\n  읽는 곳: github:demo/demo-cli\n";
const NO_TERMINAL: &str = "오류: 저장하지 않았습니다. 표준 입력이나 표준 오류가 터미널이 아니면 --yes가 있어야 저장합니다\n";

#[test]
fn update_allow_prints_the_values_and_needs_yes_without_a_terminal() {
    let e = env();
    let run = |args: &[&str]| e.cmd().args(args).assert();
    run(&[
        "device",
        "add",
        "demo-book",
        "--kind",
        "pc",
        "--scope",
        "personal",
        "--this",
    ])
    .success();
    run(&[
        "device",
        "add",
        "demo-mini",
        "--kind",
        "pc",
        "--scope",
        "personal",
        "--ssh",
        "demo-mini-alias",
    ])
    .success();
    run(&[
        "item",
        "add",
        "program",
        "demo-cli",
        "--device",
        "demo-mini",
        "--command",
        "demo",
        "--source",
        "github:demo/demo-cli",
    ])
    .success();
    let edit = |more: &[&str]| {
        run(&[
            &[
                "item",
                "edit",
                "program",
                "demo-cli",
                "--device",
                "demo-mini",
            ][..],
            more,
        ]
        .concat())
    };
    let before = e.config_text();
    // --yes가 없으면 값을 찍기만 하고 1로 끝난다.
    edit(&["--update", "allow"])
        .code(1)
        .stdout("")
        .stderr(format!("{ALLOW_VALUES}{NO_TERMINAL}"));
    assert_eq!(e.config_text(), before);
    // --yes가 있으면 값을 찍고 묻지 않고 저장한다. 더 찍는 것은 없다.
    edit(&["--update", "allow", "--yes"])
        .success()
        .stdout("")
        .stderr(ALLOW_VALUES);
    assert!(
        e.config_text().contains("update = \"allow\""),
        "{}",
        e.config_text()
    );
    // 이미 올려도 됨인 항목: 저장하지 않은 끝에 한 줄이 더 붙는다.
    let still = "이 항목은 올려도 됨 그대로입니다. 끄려면 --update auto를 쓰세요\n";
    edit(&["--update", "allow"])
        .code(1)
        .stderr(format!("{ALLOW_VALUES}{NO_TERMINAL}{still}"));
    // 끄는 것과 업데이트 방식을 적지 않은 고치기는 찍지도 묻지도 않는다. --update auto의 --yes는 뜻이 없다.
    edit(&["--update", "auto", "--yes"]).success().stderr("");
    assert!(
        !e.config_text().contains("update = \"allow\""),
        "{}",
        e.config_text()
    );
    edit(&["--command", "demo2"]).success().stderr("");
    // item add도 같다. 저장하지 않으면 항목을 더하지 않고, 새 항목이라 덧붙는 줄이 없다.
    let add = |more: &[&str]| {
        run(&[
            &[
                "item",
                "add",
                "program",
                "demo-new",
                "--device",
                "demo-mini",
            ][..],
            more,
        ]
        .concat())
    };
    add(&["--update", "allow"])
        .code(1)
        .stderr(predicate::str::ends_with(NO_TERMINAL));
    assert!(!e.config_text().contains("demo-new"));
    add(&["--update", "allow", "--yes"]).success();
    assert!(
        e.config_text().contains("update = \"allow\""),
        "{}",
        e.config_text()
    );
}

#[test]
fn yes_without_update_is_an_argument_error() {
    let e = env();
    for args in [
        ["item", "edit", "program", "demo-cli", "--yes"],
        ["item", "add", "program", "demo-cli", "--yes"],
    ] {
        e.cmd().args(args).assert().code(2);
    }
    assert_eq!(e.config_text(), "");
}

const NO_WAIT_LINE: &str = "기다리지 않음을 켤 항목: demo-mac demo-cli. 새 버전이 나오면 72시간을 기다리지 않고 봇이 바로 올립니다\n";

#[test]
fn no_wait_asks_saves_and_shows_in_the_list() {
    let e = env();
    e.register_this_device("demo-mac", "pc", "personal");
    e.item_cmd()
        .args(["item", "add", "program", "demo-cli"])
        .assert()
        .success();
    let plain = e.config_text();
    let on = ["item", "edit", "program", "demo-cli", "--no-wait"];
    // 터미널이 아니면 --yes 없이는 저장하지 않는다
    e.item_cmd()
        .args(on)
        .assert()
        .failure()
        .stdout("")
        .stderr(format!("{NO_WAIT_LINE}{NO_TERMINAL}"));
    assert_eq!(e.config_text(), plain);
    e.item_cmd()
        .args(on)
        .arg("--yes")
        .assert()
        .success()
        .stdout("")
        .stderr(NO_WAIT_LINE);
    assert_eq!(e.config_text().matches("no_wait = true").count(), 1);
    e.item_cmd()
        .args(["item", "add", "program", "demo-b"])
        .assert()
        .success();
    let lines = stdout_lines(&e.item_cmd().args(["item", "list"]).assert().success());
    assert_eq!(
        lines,
        [
            "demo-mac\t프로그램\tdemo-cli\t—\t자동 업데이트\t기다리지 않음",
            "demo-mac\t프로그램\tdemo-b\t—\t자동 업데이트",
        ]
    );
    let json = e.item_list_json();
    assert_eq!(json[0]["noWait"], serde_json::json!(true));
    assert!(json[1].get("noWait").is_none(), "{json}");
    // 끌 때는 묻지 않는다
    e.item_cmd()
        .args(["item", "edit", "program", "demo-cli", "--wait"])
        .assert()
        .success()
        .stdout("")
        .stderr("");
    assert!(!e.config_text().contains("no_wait"));
}

#[test]
fn no_wait_on_add_is_saved_once_and_nothing_is_added_when_not_agreed() {
    // 이 장비 demo-mac만 있는 새 환경에서 `item add program demo-cli --no-wait <more>`를 부릅니다. (설정의 글, 표준 오류, 성공했는지)
    let add = |more: &[&str]| {
        let e = env();
        e.register_this_device("demo-mac", "pc", "personal");
        let out = e
            .item_cmd()
            .args(["item", "add", "program", "demo-cli", "--no-wait"])
            .args(more)
            .assert()
            .stdout("");
        let out = out.get_output();
        (
            e.config_text(),
            String::from_utf8(out.stderr.clone()).unwrap(),
            out.status.success(),
        )
    };
    let count = |text: &str, line: &str| text.lines().filter(|l| *l == line).count();
    let (text, err, ok) = add(&[]);
    assert!(!ok && !text.contains("demo-cli"), "{text}");
    assert_eq!(err, format!("{NO_WAIT_LINE}{NO_TERMINAL}"));
    let (text, err, ok) = add(&["--yes"]);
    assert!(ok, "{err}");
    assert_eq!(err, NO_WAIT_LINE);
    assert_eq!(
        (
            count(&text, "[[items]]"),
            count(&text, "name = \"demo-cli\""),
            count(&text, "no_wait = true")
        ),
        (1, 1, 1),
        "{text}"
    );
    // 업데이트 방식과 함께 주면 한 항목에 둘이 함께 적힌다.
    for (opinion, line, told) in [
        (
            "never",
            "update = \"never\"",
            "지금은 켜 두어도 올라가지 않습니다\n",
        ),
        ("allow", "update = \"allow\"", "올려도 됨으로 둘 항목\n"),
    ] {
        let (text, err, ok) = add(&["--update", opinion, "--yes"]);
        assert!(ok, "{err}");
        assert_eq!(
            (
                count(&text, "[[items]]"),
                count(&text, "no_wait = true"),
                count(&text, line)
            ),
            (1, 1, 1),
            "{text}"
        );
        let rest = err.strip_prefix(NO_WAIT_LINE).unwrap_or_default();
        assert!(rest.contains(told), "{err}");
    }
}

// 도움말은 줄이 접힐 수 있어 공백을 하나로 모아 본다.
#[test]
fn item_edit_help_names_programs_and_item_add_help_stays() {
    let e = env();
    let help = |args: &[&str]| {
        let out = e.cmd().args(args).arg("--help").assert().success();
        String::from_utf8(out.get_output().stdout.clone())
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let edit = help(&["item", "edit"]);
    let modes = "업데이트 방식을 정합니다: auto(봇이 올립니다)나 never(알리기만 하고, 어떤 꼴의 update도 올리지 않게 잠급니다)는 묻지 않고 저장합니다. allow(봇에 더해 update --allowed와 화면의 단추도 올립니다)는 무엇에 주는지 찍고 y나 --yes를 받아야 저장합니다";
    assert!(edit.contains(&format!("프로그램의 {modes}")), "{edit}");
    let add = help(&["item", "add", "program"]);
    assert!(
        add.contains(&format!(
            "{modes}. 적지 않으면 자동 업데이트이고, 언어 런타임은 안내만입니다"
        )) && !add.contains("프로그램의 업데이트 방식을"),
        "{add}"
    );
    for text in [&edit, &add] {
        assert!(!text.contains("notify"), "{text}");
    }
}

// --update auto는 묻지 않고, 런타임 꼴에만 값을 적는다. --update notify는 어느 종류에서든 아무것도 쓰지 않고 1로 끝난다.
#[test]
fn update_auto_saves_without_asking_and_notify_is_refused() {
    let e = env();
    e.register_this_device("demo-mac", "pc", "personal");
    let quiet = |args: &[&str]| {
        e.item_cmd()
            .args(args)
            .assert()
            .success()
            .stdout("")
            .stderr("");
    };
    quiet(&["item", "add", "program", "node", "--update", "auto"]);
    quiet(&[
        "item", "add", "program", "demo-cli", "--update", "auto", "--yes",
    ]);
    quiet(&["item", "add", "program", "python3"]);
    let text = e.config_text();
    assert_eq!(text.matches("update = ").count(), 1, "{text}");
    assert!(
        text.contains("name = \"node\"\nupdate = \"auto\""),
        "{text}"
    );
    for args in [
        &["item", "add", "program", "demo-b", "--update", "notify"][..],
        &[
            "item", "edit", "program", "node", "--update", "notify", "--yes",
        ],
        &["item", "edit", "skill", "demo-skill", "--update", "notify"],
    ] {
        e.item_cmd().args(args).assert().code(1).stdout("").stderr(
            "오류: --update notify는 더 받지 않습니다. 봇이 올리게 하려면 --update auto, 알리기만 하려면 --update never를 쓰세요\n",
        );
    }
    assert_eq!(e.config_text(), text);
    let lines = stdout_lines(&e.item_cmd().args(["item", "list"]).assert().success());
    assert_eq!(
        lines,
        [
            "demo-mac\t프로그램\tnode\t—\t자동 업데이트",
            "demo-mac\t프로그램\tdemo-cli\t—\t자동 업데이트",
            "demo-mac\t프로그램\tpython3\t—\t안내만 (런타임 기본)"
        ]
    );
    // JSON의 낱말은 그대로이고, auto를 적은 런타임과 적지 않은 런타임은 updateText로 갈린다
    let json = e.item_list_json();
    assert_eq!(
        [0, 1, 2].map(|at| json[at]["update"].as_str().unwrap()),
        ["notify"; 3]
    );
    assert_eq!(
        [0, 1, 2].map(|at| json[at]["updateText"].as_str().unwrap()),
        ["자동 업데이트", "자동 업데이트", "안내만 (런타임 기본)"]
    );
}

// 복사본을 두는 프로젝트 demo-blog(ssh 주소, 폴더 없음)와 임시 맨몸 원격, 열쇠 파일을 둡니다. (원격의 경로, 가지 끝의 앞 7자, 가짜 ssh를 앞에 둔 PATH)
fn copy_env(e: &TestEnv, key: bool) -> (PathBuf, String, std::ffi::OsString) {
    let (seed, remote) = (e.path("seed"), e.path("remote.git"));
    e.init_repo_with_commit(&seed);
    e.git(
        e.dir.path(),
        &["init", "-q", "--bare", "-b", "main", "remote.git"],
    );
    e.git(
        &seed,
        &[
            "push",
            "-q",
            remote.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
    );
    let owner = remote
        .components()
        .nth(1)
        .unwrap()
        .as_os_str()
        .to_str()
        .unwrap()
        .to_lowercase(); // 주소의 경로 첫 마디가 (소문자로) 주인으로 읽힌다
    let key = if key {
        "key = \"~/.ssh/demo-blog-read\"\n"
    } else {
        ""
    };
    e.write_config(&format!("[identity]\npersonal_github_logins = [\"{owner}\"]\n\n[[projects]]\nname = \"demo-blog\"\nscope = \"personal\"\nremote = \"git@example.com:{}\"\n{key}", remote.display()));
    std::fs::create_dir_all(e.home().join(".ssh")).unwrap();
    std::fs::write(e.home().join(".ssh/demo-blog-read"), "demo\n").unwrap();
    (
        remote,
        e.git_out(&seed, &["rev-parse", "HEAD"])[..7].to_string(),
        e.child_path(&[e.put_copy_ssh()]),
    )
}

#[test]
fn project_sync_fetches_through_the_given_key_only() {
    let e = env();
    let (remote, short, path) = copy_env(&e, true);
    e.cmd()
        .env("PATH", &path)
        .args(["project", "sync"])
        .assert()
        .code(0)
        .stdout(format!("demo-blog: 받아 옴 (main {short})\n"));
    // 8.4의 글(맨 앞의 ssh를 뺀 것)에 git이 붙인 셋뿐이다
    let want = format!(
        "-F /dev/null -o BatchMode=yes -o IdentitiesOnly=yes -o IdentityFile={0}/.ssh/demo-blog-read -o IdentityAgent=none -o PreferredAuthentications=publickey -o StrictHostKeyChecking=yes -o UserKnownHostsFile={0}/.ssh/known_hosts -o ForwardAgent=no -o ClearAllForwardings=yes -o ControlMaster=no -o ControlPath=none -o PermitLocalCommand=no -o CheckHostIP=no -o UpdateHostKeys=no -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -o LogLevel=ERROR -o SendEnv=GIT_PROTOCOL git@example.com git-upload-pack '{1}'",
        e.home().display(),
        remote.display()
    );
    let calls = e.copy_ssh_calls();
    assert!(
        !calls.is_empty() && calls.iter().all(|call| *call == want),
        "{calls:#?}"
    );
    e.cmd()
        .env("PATH", &path)
        .args(["project", "sync", "demo-blog"])
        .assert()
        .code(0)
        .stdout(format!("demo-blog: 바뀐 것 없음 (main {short})\n"));
    // 상대 경로의 데이터 폴더(결정 36): sync가 맨 앞에서 지금 폴더를 앞에 붙여, git 자식의 -C와 지금 폴더가 어긋나지 않는다
    e.cmd()
        .current_dir(e.dir.path())
        .env("SYSTEM_OPS_DATA_DIR", "data")
        .env("PATH", &path)
        .args(["project", "sync", "demo-blog"])
        .assert()
        .code(0)
        .stdout(format!("demo-blog: 바뀐 것 없음 (main {short})\n"));
}

// 이름을 준 project sync는 그 이름만 맞추고, 등록에서 빠진 복사본을 쓸지 않습니다. 쓸어 내는 것은 이름 없이 돌릴 때뿐입니다.
#[test]
fn project_sync_with_a_name_syncs_only_it_and_never_sweeps() {
    let e = env();
    let (_, short, path) = copy_env(&e, true);
    let blog_only = e.config_text();
    let blog = &blog_only[blog_only.find("[[projects]]").unwrap()..];
    let site = blog.replace("name = \"demo-blog\"", "name = \"demo-site\""); // 이름만 다르고 원격과 열쇠는 같다
    e.write_config(&format!("{blog_only}\n{site}"));
    let copies = || std::fs::read_dir(e.data().join("copies")).unwrap().count();
    let sync = |names: &[&str], want: String| {
        e.cmd()
            .env("PATH", &path)
            .args(["project", "sync"])
            .args(names)
            .assert()
            .code(0)
            .stdout(want)
            .stderr("");
    };
    sync(
        &[],
        format!("demo-blog: 받아 옴 (main {short})\ndemo-site: 받아 옴 (main {short})\n"),
    );
    sync(
        &["demo-site"],
        format!("demo-site: 바뀐 것 없음 (main {short})\n"),
    );
    e.write_config(&blog_only); // demo-site가 등록에서 빠졌다(project remove는 복사본을 지우므로 쓰지 않는다)
    let blog_line = format!("demo-blog: 바뀐 것 없음 (main {short})\n");
    sync(&["demo-blog"], blog_line.clone());
    assert_eq!(copies(), 2);
    sync(
        &[],
        format!("{blog_line}demo-site: 복사본을 지웠습니다 (등록에 없음)\n"),
    );
    assert_eq!(copies(), 1);
}

#[test]
fn project_sync_while_a_check_runs_exits_1_and_fetches_nothing() {
    let e = env();
    let (_, _, path) = copy_env(&e, true);
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(e.data().join("check.lock"))
        .unwrap();
    lock.try_lock().unwrap(); // 다른 점검(다른 프로세스)이 잠금을 쥐고 있다
    e.cmd()
        .env("PATH", &path)
        .args(["project", "sync"])
        .assert()
        .code(1)
        .stdout("")
        .stderr("오류: 다른 점검이 이미 돌고 있습니다\n");
    assert!(
        e.copy_ssh_calls().is_empty()
            && ["copies", "copy-status.json"]
                .iter()
                .all(|name| !e.data().join(name).exists())
    );
}

#[test]
fn project_sync_stops_when_the_trash_is_a_file() {
    let e = env();
    let (_, _, path) = copy_env(&e, true);
    let trash = e.data().join("copies-trash");
    std::fs::write(&trash, "demo").unwrap(); // 지울 것을 옮겨 둘 자리에 보통 파일이 있다
    e.cmd()
        .env("PATH", &path)
        .args(["project", "sync"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(format!(
            "오류: 지울 것을 옮겨 둘 자리가 폴더가 아닙니다: {}\n",
            trash.display()
        ));
    assert_eq!(std::fs::read_to_string(&trash).unwrap(), "demo");
    assert!(
        e.copy_ssh_calls().is_empty()
            && ["copies", "copy-status.json"]
                .iter()
                .all(|name| !e.data().join(name).exists())
    );
}

#[test]
fn project_sync_exits_3_with_no_key_and_runs_no_ssh() {
    let e = env();
    let (_, _, path) = copy_env(&e, false);
    e.cmd()
        .env("PATH", &path)
        .args(["project", "sync"])
        .assert()
        .code(3)
        .stdout("demo-blog: 받아 오지 못함 (열쇠 파일이 없음)\n");
    assert!(e.copy_ssh_calls().is_empty() && !e.data().join("copies").exists());
    assert!(
        std::fs::read_to_string(e.data().join("copy-status.json"))
            .unwrap()
            .contains("\"reason\":\"no-key\"")
    );
}

#[test]
fn project_sync_with_an_invalid_config_touches_nothing_and_exits_1() {
    let e = env();
    let (_, _, path) = copy_env(&e, true);
    e.write_config(&format!("{}\n[[projects]]\nname = \"demo-blog\"\nscope = \"company\"\npath = \"~/code/demo-blog\"\n", e.config_text())); // 같은 이름이 둘
    e.cmd()
        .env("PATH", &path)
        .args(["project", "sync"])
        .assert()
        .code(1)
        .stdout("")
        .stderr("오류: 프로젝트 이름이 중복됩니다: demo-blog\n");
    assert!(
        e.copy_ssh_calls().is_empty()
            && ["copies", "copy-status.json", "check.lock"]
                .iter()
                .all(|name| !e.data().join(name).exists())
    );
}

#[test]
fn project_sync_refuses_a_name_that_is_not_a_copy_project() {
    let e = env();
    let (_, _, path) = copy_env(&e, true);
    e.cmd().env("PATH", &path).args(["project", "sync", "demo-none", "demo-blog", "demo-other"]).assert().code(1).stdout("")
        .stderr("demo-none: 복사본을 두는 프로젝트가 아닙니다\ndemo-other: 복사본을 두는 프로젝트가 아닙니다\n");
    assert!(
        e.copy_ssh_calls().is_empty()
            && ["copies", "copy-status.json", "check.lock"]
                .iter()
                .all(|name| !e.data().join(name).exists())
    );
}

#[test]
fn project_sync_under_another_config_exits_1_with_the_text() {
    let e = env();
    let (_, _, path) = copy_env(&e, true);
    e.cmd()
        .env("PATH", &path)
        .args(["project", "sync"])
        .assert()
        .code(0);
    let other = e.make_dir("config2");
    std::fs::write(other.join("config.toml"), e.config_text()).unwrap(); // 같은 글의 설정을 다른 폴더에 둔다
    let seen = || {
        (
            std::fs::read(e.data().join("copy-status.json")).unwrap(),
            e.copy_ssh_calls().len(),
            std::fs::read_dir(e.data().join("copies")).unwrap().count(),
        )
    };
    let before = seen();
    e.cmd().env("PATH", &path).env("SYSTEM_OPS_CONFIG_DIR", &other).args(["project", "sync"]).assert().code(1).stdout("")
        .stderr("오류: 이 데이터 폴더의 복사본은 다른 설정의 것입니다. 그 설정으로 돌리거나, 버리려면 copy-status.json 과 copies 폴더를 지웁니다\n");
    assert_eq!(seen(), before);
}

#[test]
fn project_remove_and_edit_tell_the_copy_lines() {
    let e = env();
    let (_, _, path) = copy_env(&e, true);
    let copies = || std::fs::read_dir(e.data().join("copies")).unwrap().count();
    e.cmd()
        .env("PATH", &path)
        .args(["project", "sync"])
        .assert()
        .code(0);
    assert_eq!(copies(), 1);
    e.cmd()
        .args(["project", "edit", "demo-blog", "--name", "demo-site"])
        .assert()
        .code(0)
        .stdout("")
        .stderr("복사본을 지웠습니다. system-ops project sync demo-site 으로 다시 받습니다\n");
    assert_eq!(copies(), 0);
    e.cmd()
        .env("PATH", &path)
        .args(["project", "sync", "demo-site"])
        .assert()
        .code(0);
    assert_eq!(copies(), 1);
    e.cmd()
        .args(["project", "remove", "demo-site"])
        .assert()
        .code(0)
        .stdout("")
        .stderr("복사본을 지웠습니다\n");
    assert_eq!(copies(), 0);
}
