// 지난 설정의 옛 플러그인([[plugins]])이 장비 명령과 저장을 거치며 어떻게 되는지 실제 실행 파일로 봅니다.
// 옮기면 안 되는 옛 플러그인은 설정 파일에 그대로 남고, 장비 명령은 명령이 끝났을 때의 이 장비로 옮길지를 정합니다.

mod common;

use assert_cmd::cargo::cargo_bin;
use common::TestEnv;

// system-ops 실행 명령입니다. tests/cli.rs의 item_cmd와 같은 환경입니다.
// hermetic_env에 더해 CODEX_HOME(임시 홈 아래)과 PATH(<temp>/bin, 진짜 ssh를 막는 폴더, git이 있는 진짜 PATH의 폴더들)를 줍니다.
fn sysops(e: &TestEnv) -> assert_cmd::Command {
    let mut cmd = std::process::Command::new(cargo_bin("system-ops"));
    e.hermetic_env(&mut cmd);
    cmd.env("CODEX_HOME", e.path("home/.codex"))
        .env("PATH", e.child_path(&[e.path("bin")]));
    assert_cmd::Command::from_std(cmd)
}

// 명령을 돌려 성공을 확인하고 (stdout, stderr)를 돌려줍니다.
fn ok(e: &TestEnv, args: &[&str]) -> (String, String) {
    let out = sysops(e).args(args).assert().success();
    let output = out.get_output();
    (
        String::from_utf8(output.stdout.clone()).unwrap(),
        String::from_utf8(output.stderr.clone()).unwrap(),
    )
}

const DEVICES: &str = r#"
[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"

[[devices]]
name = "demo-home"
kind = "pc"
scope = "personal"
"#;

const CORP_CLI: &str = r#"
[[plugins]]
name = "corp-cli"
kind = "binary"
scope = "company"
command = "/opt/demo/bin/corp-cli"
github_repo = "demo-org/corp-cli"
"#;

// 장비를 적지 않은 항목 둘(프로그램과 도구)입니다. 항목에 장비를 적기 전의 설정에 있던 모양입니다.
const DEVICELESS_ITEMS: &str = r#"
[[items]]
kind = "program"
name = "demo-cli"

[[items]]
kind = "tool"
name = "demo-kit"
path = "~/tools/demo-kit"
"#;

// 그대로 둔 회사 실행 파일 플러그인의 안내(앞부분)와, 옮겼다는 안내입니다.
const KEPT_COMPANY: &str = "회사로 적어 둔 실행 파일 플러그인 1개는 옮기지 않고";
const MOVED: &str = "옛 플러그인 1개를 장비 항목으로 옮겼습니다";
// 그대로 둔 git 플러그인의 안내(앞부분)입니다.
const KEPT_SYNC: &str =
    "git 플러그인 1개는 견줄 원격이 다른 장비와 맞추는 원격(sync_remote)과 같아";

// 장비 둘과 회사 실행 파일 플러그인 하나가 적힌 설정입니다. marker가 있으면 이 장비 표시 파일을 쓰고 그 이름을 이 기계에 묶습니다.
fn fixture(marker: Option<&str>) -> TestEnv {
    let e = TestEnv::new();
    write_config(&e, &format!("{DEVICES}{CORP_CLI}"), marker);
    e
}

fn write_config(e: &TestEnv, text: &str, marker: Option<&str>) {
    std::fs::write(e.path("config/config.toml"), text).unwrap();
    if let Some(name) = marker {
        e.bind_this_device(name);
    }
}

fn config_text(e: &TestEnv) -> String {
    std::fs::read_to_string(e.path("config/config.toml")).unwrap()
}

// 저장된 설정에서 그 이름의 표 배열([[plugins]], [[items]])입니다.
fn tables(e: &TestEnv, key: &str) -> Vec<toml::Table> {
    let table: toml::Table = toml::from_str(&config_text(e)).unwrap();
    match table.get(key) {
        Some(toml::Value::Array(entries)) => entries
            .iter()
            .map(|entry| entry.as_table().unwrap().clone())
            .collect(),
        _ => Vec::new(),
    }
}

fn text_of(table: &toml::Table, key: &str) -> Option<String> {
    table.get(key).and_then(|v| v.as_str()).map(str::to_string)
}

// 저장된 설정에 회사 플러그인이 [[plugins]]로 그대로 있고(명령과 저장소까지), 프로그램 항목은 없습니다.
fn assert_kept(e: &TestEnv, context: &str) {
    let plugins = tables(e, "plugins");
    assert_eq!(plugins.len(), 1, "{context}: {}", config_text(e));
    assert_eq!(
        text_of(&plugins[0], "command").as_deref(),
        Some("/opt/demo/bin/corp-cli"),
        "{context}"
    );
    assert_eq!(
        text_of(&plugins[0], "github_repo").as_deref(),
        Some("demo-org/corp-cli"),
        "{context}"
    );
    assert!(
        !tables(e, "items")
            .iter()
            .any(|item| text_of(item, "kind").as_deref() == Some("program")
                && text_of(item, "name").as_deref() == Some("corp-cli")),
        "{context}: {}",
        config_text(e)
    );
}

// 저장된 설정에 회사 플러그인이 명령과 읽는 곳이 있는 프로그램 항목으로 옮겨졌고, [[plugins]]는 없습니다.
// 옮긴 항목에는 명령이 끝났을 때의 이 장비(device)가 적혀 있습니다.
fn assert_moved(e: &TestEnv, device: &str, context: &str) {
    assert!(
        tables(e, "plugins").is_empty(),
        "{context}: {}",
        config_text(e)
    );
    let items = tables(e, "items");
    let program = items
        .iter()
        .find(|item| {
            text_of(item, "kind").as_deref() == Some("program")
                && text_of(item, "name").as_deref() == Some("corp-cli")
        })
        .unwrap_or_else(|| panic!("{context}: {}", config_text(e)));
    assert_eq!(
        text_of(program, "device").as_deref(),
        Some(device),
        "{context}: {}",
        config_text(e)
    );
    assert_eq!(
        text_of(program, "command").as_deref(),
        Some("/opt/demo/bin/corp-cli"),
        "{context}"
    );
    assert_eq!(
        text_of(program, "source").as_deref(),
        Some("github:demo-org/corp-cli"),
        "{context}"
    );
}

fn marker(e: &TestEnv) -> String {
    std::fs::read_to_string(e.path("config/this-device")).unwrap()
}

// 두 보고서 파일의 글입니다. (없으면 빈 글)
fn report_texts(e: &TestEnv) -> String {
    ["personal.json", "local.json"]
        .iter()
        .map(|file| {
            std::fs::read_to_string(e.data().join("reports").join(file)).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// 이 장비를 개인 장비로 옮기는 명령은 회사 실행 파일 플러그인을 옮기지 않고 설정에 그대로 둡니다.
// 그 명령의 안내도 명령이 끝났을 때의 이 장비로 정한 것이고, 점검과 목록에도 나오지 않습니다.
#[test]
fn moving_this_device_to_a_personal_device_keeps_a_company_plugin_out() {
    let commands: [&[&str]; 3] = [
        &["device", "this", "demo-home"],
        &["device", "edit", "demo-mac", "--scope", "personal"],
        &[
            "device", "add", "demo-two", "--kind", "pc", "--scope", "personal", "--this",
        ],
    ];
    for args in commands {
        let context = format!("{args:?}");
        let e = fixture(Some("demo-mac"));
        let (_, stderr) = ok(&e, args);
        // 안내는 한 번만 찍습니다.
        assert_eq!(
            stderr.matches(KEPT_COMPANY).count(),
            1,
            "{context}: {stderr}"
        );
        assert!(!stderr.contains(MOVED), "{context}: {stderr}");
        assert_kept(&e, &context);

        let (listed, _) = ok(&e, &["item", "list"]);
        assert!(!listed.contains("corp-cli"), "{context}: {listed}");

        let (checked, _) = ok(&e, &["check", "--offline", "--json"]);
        assert!(!checked.contains("corp-cli"), "{context}: {checked}");
        let reports = report_texts(&e);
        assert!(!reports.trim().is_empty(), "{context}");
        assert!(!reports.contains("corp-cli"), "{context}: {reports}");
        // 점검도 그대로 둔 플러그인을 지우지 않습니다.
        assert_kept(&e, &context);
    }
}

// 이 장비를 회사 장비로 정하는 명령은 그대로 두었던 회사 실행 파일 플러그인을 그 저장에서 프로그램으로 옮깁니다.
#[test]
fn making_this_device_a_company_device_moves_a_kept_company_plugin() {
    // 셋째 칸은 명령이 끝났을 때의 이 장비입니다.
    let cases: [(Option<&str>, &[&str], &str); 3] = [
        (None, &["device", "this", "demo-mac"], "demo-mac"),
        (
            None,
            &[
                "device", "add", "demo-new", "--kind", "pc", "--scope", "company", "--this",
            ],
            "demo-new",
        ),
        (
            Some("demo-home"),
            &["device", "edit", "demo-home", "--scope", "company"],
            "demo-home",
        ),
    ];
    for (mark, args, this) in cases {
        let context = format!("{mark:?} {args:?}");
        let e = fixture(mark);
        let (_, stderr) = ok(&e, args);
        assert!(stderr.contains(MOVED), "{context}: {stderr}");
        assert!(!stderr.contains(KEPT_COMPANY), "{context}: {stderr}");
        assert_moved(&e, this, &context);
    }
}

// 이 장비 표시를 옮기는 명령은 장비를 적지 않은 항목을, 읽은 표시의 장비(demo-mac)가 아니라 그 명령이 이 장비로 정한 장비의
// 것으로 정해 저장하고, 안내도 그 장비를 말합니다. 읽은 표시의 장비로 정하면 항목이 다른 장비의 것으로 저장되어,
// 이 장비에서만 읽는 도구 같은 항목이 말없이 점검에서 빠집니다.
#[test]
fn a_command_that_moves_the_mark_fills_items_with_the_device_it_marks() {
    let cases: [(&str, &[&str]); 2] = [
        ("demo-home", &["device", "this", "demo-home"]),
        (
            "demo-new",
            &[
                "device", "add", "demo-new", "--kind", "pc", "--scope", "company", "--this",
            ],
        ),
    ];
    for (this, args) in cases {
        let context = format!("{args:?}");
        let e = TestEnv::new();
        write_config(
            &e,
            &format!("{DEVICES}{DEVICELESS_ITEMS}"),
            Some("demo-mac"),
        );
        let (_, stderr) = ok(&e, args);
        assert_eq!(
            stderr,
            format!(
                "항목 2개를 이 장비({this})의 것으로 정했습니다. 다음에 저장할 때 설정 파일에 장비 이름이 적히고, 그 전의 설정 파일은 config.toml.before-version-1 로 남습니다\n이 장비 표시를 이 기계에 묶었습니다\n"
            ),
            "{context}"
        );
        let saved = config_text(&e);
        assert_eq!(
            saved.lines().next(),
            Some("config_version = 1"),
            "{context}: {saved}"
        );
        let devices: Vec<Option<String>> = tables(&e, "items")
            .iter()
            .map(|item| text_of(item, "device"))
            .collect();
        assert_eq!(
            devices,
            [Some(this.to_string()), Some(this.to_string())],
            "{context}: {saved}"
        );
        assert_eq!(marker(&e), format!("{this}\n"), "{context}");
    }
}

// 거절된 장비 명령은 아무것도 바꾸지 않고, 바뀌지 않은 설정을 그냥 읽은 안내를 찍은 뒤 오류로 끝납니다.
#[test]
fn a_refused_device_command_prints_the_notices_of_the_unchanged_config() {
    let refused: [&[&str]; 3] = [
        &["device", "this", "demo-gone"],
        &[
            "device",
            "add",
            "demo-home",
            "--kind",
            "pc",
            "--scope",
            "personal",
        ],
        &["device", "edit", "demo-mac", "--name", "demo-home"],
    ];
    for args in refused {
        let context = format!("{args:?}");
        let e = fixture(Some("demo-mac"));
        let before = config_text(&e);
        let out = sysops(&e).args(args).assert().failure().code(1);
        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        // 이 장비(demo-mac, 회사)는 그대로라 그냥 읽으면 옮긴다는 안내입니다. 한 번만 찍고 오류 줄이 끝에 옵니다.
        assert_eq!(stderr.matches(MOVED).count(), 1, "{context}: {stderr}");
        assert!(!stderr.contains(KEPT_COMPANY), "{context}: {stderr}");
        assert!(
            stderr.lines().last().unwrap().starts_with("오류: "),
            "{context}: {stderr}"
        );
        assert_eq!(config_text(&e), before, "{context}");
        assert_eq!(marker(&e), "demo-mac\n", "{context}");
    }
}

// 이 장비의 이름을 바꿔도 옮길지는 그 장비(바뀐 이름)의 구분으로 정합니다.
#[test]
fn renaming_this_device_keeps_the_decision_with_the_device() {
    let e = fixture(Some("demo-mac"));
    let (_, stderr) = ok(&e, &["device", "edit", "demo-mac", "--name", "demo-mac-2"]);
    assert!(stderr.contains(MOVED), "{stderr}");
    assert_moved(&e, "demo-mac-2", "demo-mac");
    assert_eq!(marker(&e), "demo-mac-2\n");

    let e = fixture(Some("demo-home"));
    let (_, stderr) = ok(
        &e,
        &["device", "edit", "demo-home", "--name", "demo-home-2"],
    );
    assert!(stderr.contains(KEPT_COMPANY), "{stderr}");
    assert!(!stderr.contains(MOVED), "{stderr}");
    assert_kept(&e, "demo-home");
    assert_eq!(marker(&e), "demo-home-2\n");
}

// 장비와 상관없는 저장(훑을 폴더 더하기)도 그대로 둔 플러그인을 지우지 않습니다.
#[test]
fn an_unrelated_save_keeps_a_kept_plugin_in_the_file() {
    let e = fixture(None);
    let code = e.make_dir("home/code");
    let (_, stderr) = ok(&e, &["project", "root", "add", code.to_str().unwrap()]);
    assert!(stderr.contains(KEPT_COMPANY), "{stderr}");
    assert!(config_text(&e).contains("[suggest]"), "{}", config_text(&e));
    assert_kept(&e, "project root add");

    let tools = e.make_dir("home/tools");
    ok(&e, &["item", "root", "add", tools.to_str().unwrap()]);
    assert!(
        config_text(&e).contains("[item_suggest]"),
        "{}",
        config_text(&e)
    );
    assert_kept(&e, "item root add");

    let (_, stderr) = ok(&e, &["device", "this", "demo-mac"]);
    assert!(stderr.contains(MOVED), "{stderr}");
    assert_moved(&e, "demo-mac", "device this");
}

// 이 장비가 개인 장비(demo-home)일 때, 그대로 둔 회사 실행 파일 플러그인과 같은 이름의 프로그램은 등록을 거절하고 설정을 그대로 둡니다.
// (등록하면 옛 항목이 명령·github_repo와 함께 말없이 사라집니다) 읽을 때의 안내(그대로 두었다) 뒤에 오류 줄이 오고,
// 그 뒤 이 장비를 회사 장비로 정하면 옛 항목이 명령과 읽는 곳을 가진 프로그램으로 옮겨집니다.
#[test]
fn a_kept_company_plugin_blocks_item_add_program_of_its_name() {
    let kept = "회사로 적어 둔 실행 파일 플러그인 1개는 옮기지 않고 설정에 그대로 두었습니다: corp-cli. 이 장비가 회사 장비로 정해져 있지 않기 때문입니다. 이 장비를 회사 장비로 정하면 프로그램으로 옮겨집니다. 필요 없으면 설정 파일에서 그 [[plugins]] 항목을 지우세요";
    let refusal = "오류: 같은 이름의 옛 [[plugins]] 항목이 설정에 남아 있습니다: corp-cli. 이 장비를 회사 장비로 정하면 그 항목이 프로그램으로 옮겨집니다. 따로 등록하려면 먼저 설정 파일에서 그 [[plugins]] 항목을 지우세요";
    let e = fixture(Some("demo-home"));
    let before = config_text(&e);
    let commands: [&[&str]; 2] = [
        &["item", "add", "program", "corp-cli"],
        &[
            "item",
            "add",
            "program",
            "corp-cli",
            "--command",
            "corp-cli-bin",
            "--source",
            "github:demo/corp-cli",
        ],
    ];
    for args in commands {
        let context = format!("{args:?}");
        let out = sysops(&e).args(args).assert().failure().code(1);
        let output = out.get_output();
        assert!(output.stdout.is_empty(), "{context}: {output:?}");
        let stderr = String::from_utf8(output.stderr.clone()).unwrap();
        let lines: Vec<&str> = stderr.lines().collect();
        assert_eq!(lines, [kept, refusal], "{context}");
        assert_eq!(config_text(&e), before, "{context}");
        assert_kept(&e, &context);
    }

    let (_, stderr) = ok(&e, &["device", "this", "demo-mac"]);
    assert!(stderr.contains(MOVED), "{stderr}");
    assert!(!stderr.contains(KEPT_COMPANY), "{stderr}");
    assert_moved(&e, "demo-mac", "device this");
}

// 견줄 원격이 다른 장비와 맞추는 원격과 같은 git 플러그인은 저장을 거쳐도 남고, 목록과 점검에 나오지 않습니다.
#[test]
fn a_kept_git_plugin_survives_saves_and_is_never_checked() {
    let e = TestEnv::new();
    let repo = e.path("home/tools/demo-tools");
    e.init_repo_with_commit(&repo);
    let mini = e.path("demo-remote.git");
    e.git(
        e.dir.path(),
        &["init", "-q", "--bare", mini.to_str().unwrap()],
    );
    e.git(
        &repo,
        &["remote", "add", "demo-remote", mini.to_str().unwrap()],
    );
    let plugin = "\n[[plugins]]\nname = \"demo-tools\"\nkind = \"git\"\nscope = \"personal\"\npath = \"~/tools/demo-tools\"\nremote = \"demo-remote\"\nsync_remote = \"demo-remote\"\n";
    write_config(&e, &format!("{DEVICES}{plugin}"), Some("demo-home"));
    let written = tables(&e, "plugins");
    assert_eq!(written.len(), 1);

    let (listed, stderr) = ok(&e, &["item", "list"]);
    assert!(!listed.contains("demo-tools"), "{listed}");
    assert!(stderr.contains(KEPT_SYNC), "{stderr}");

    let code = e.make_dir("home/code");
    let (_, stderr) = ok(&e, &["project", "root", "add", code.to_str().unwrap()]);
    assert!(stderr.contains(KEPT_SYNC), "{stderr}");
    assert!(config_text(&e).contains("[suggest]"), "{}", config_text(&e));
    assert_eq!(tables(&e, "plugins"), written, "{}", config_text(&e));
    assert!(tables(&e, "items").is_empty(), "{}", config_text(&e));

    let (checked, stderr) = ok(&e, &["check", "--offline", "--json"]);
    assert!(stderr.contains(KEPT_SYNC), "{stderr}");
    let both: serde_json::Value = serde_json::from_str(&checked).unwrap();
    for file in ["personal", "local"] {
        let rows = both[file]["plugins"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            rows.iter().all(|row| row["name"] != "demo-tools"),
            "{file}: {checked}"
        );
    }
    assert!(!checked.contains("demo-tools"), "{checked}");
    assert!(!report_texts(&e).contains("demo-tools"));
    assert_eq!(tables(&e, "plugins"), written);
}

// 그대로 둔 git 플러그인의 안내가 알려 주는 명령(`item add tool <폴더> --name <이름> --remote <원격 이름>`, --scope 없음)으로
// 옛 항목 자신의 폴더(path의 ~/tools/demo-tools)를 같은 이름의 도구로 등록합니다. 옛 항목의 폴더라서 옛 항목에 적힌
// 구분(개인)을 잇고, 그 저장에서 옛 [[plugins]] 항목이 사라집니다.
#[test]
fn registering_a_kept_git_plugin_as_a_tool_keeps_its_scope() {
    let e = TestEnv::new();
    let repo = e.path("home/tools/demo-tools");
    e.init_repo_with_commit(&repo);
    for name in ["demo-remote", "origin"] {
        let bare = e.path(&format!("{name}.git"));
        e.git(
            e.dir.path(),
            &["init", "-q", "--bare", bare.to_str().unwrap()],
        );
        e.git(&repo, &["remote", "add", name, bare.to_str().unwrap()]);
    }
    let plugin = "\n[[plugins]]\nname = \"demo-tools\"\nkind = \"git\"\nscope = \"personal\"\npath = \"~/tools/demo-tools\"\nremote = \"demo-remote\"\nsync_remote = \"demo-remote\"\n";
    write_config(&e, &format!("{DEVICES}{plugin}"), Some("demo-home"));
    assert_eq!(tables(&e, "plugins").len(), 1);

    let (stdout, stderr) = ok(
        &e,
        &[
            "item",
            "add",
            "tool",
            repo.to_str().unwrap(),
            "--name",
            "demo-tools",
            "--remote",
            "origin",
        ],
    );
    assert!(stdout.is_empty(), "{stdout}");
    // 읽을 때의 안내(그대로 두었다)는 이 명령까지 나옵니다.
    assert!(stderr.contains(KEPT_SYNC), "{stderr}");

    let (listed, stderr) = ok(&e, &["item", "list", "--json"]);
    assert!(!stderr.contains(KEPT_SYNC), "{stderr}");
    let rows: serde_json::Value = serde_json::from_str(&listed).unwrap();
    assert_eq!(
        rows,
        serde_json::json!([{ "device": "demo-home", "kind": "tool", "name": "demo-tools", "scope": "personal",
            "path": "~/tools/demo-tools", "skills": 0 }]),
        "{listed}"
    );
    assert!(tables(&e, "plugins").is_empty(), "{}", config_text(&e));
    assert!(
        !config_text(&e).contains("[[plugins]]"),
        "{}",
        config_text(&e)
    );
    let items = tables(&e, "items");
    assert_eq!(items.len(), 1, "{}", config_text(&e));
    assert_eq!(text_of(&items[0], "scope").as_deref(), Some("personal"));
}
