// 실제 system-ops 실행 파일로 돌려 보는 통합 테스트입니다. 등록한 장비 항목(도구, 마켓플레이스)의 점검과,
// 단위 시험의 git은 보지 못하는 것(전역 git 설정, 프록시 환경변수)에 걸린 규칙을 봅니다.
// 접속하는 원격은 모두 임시 폴더의 bare 저장소이고, 조회 주소는 모두 닫힌 포트라서 진짜 호스트에는 닿지 않습니다.
// 가짜 주소의 원격은 오프라인으로만 읽어서 접속하지 않습니다.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use assert_cmd::cargo::cargo_bin;
use common::TestEnv;

// 조회 주소를 모두 닫힌 포트로 돌린 설정 앞부분입니다. 점검이 조회를 시도해도 밖으로 나가지 않습니다.
const CLOSED_SOURCES: &str = "[sources]\nosv = \"http://127.0.0.1:9\"\n\
     endoflife = \"http://127.0.0.1:9\"\nkev = \"http://127.0.0.1:9/kev.json\"\n\
     epss = \"http://127.0.0.1:9/epss\"\nnpm = \"http://127.0.0.1:9\"\n\
     pypi = \"http://127.0.0.1:9\"\npackagist = \"http://127.0.0.1:9\"\n\
     github_api = \"http://127.0.0.1:9\"\n";

// system-ops 실행 명령입니다. 시험 도구의 환경(hermetic_env)에 더해, Codex 폴더는 임시 홈 아래로,
// PATH는 임시 bin 폴더, 진짜 ssh를 막는 폴더, git이 있는 진짜 폴더들만 줍니다(child_path). online이면 오프라인 환경변수를 뺍니다.
// 임시 bin 폴더는 임시 홈의 .profile로 점검이 읽는 셸의 PATH 앞에도 붙습니다(fixture_login_bin).
fn sysops(e: &TestEnv, online: bool) -> assert_cmd::Command {
    let mut cmd = Command::new(cargo_bin("system-ops"));
    e.hermetic_env(&mut cmd);
    cmd.env("CODEX_HOME", e.path("home/.codex"))
        .env("PATH", e.child_path(&[e.fixture_login_bin()]));
    if online {
        cmd.env_remove("SYSTEM_OPS_OFFLINE");
    }
    assert_cmd::Command::from_std(cmd)
}

// 이 장비(회사 PC demo-mac)를 등록한 설정을 씁니다. 항목은 이 장비가 있어야 점검되므로
// 설정 끝에 [[devices]]를 붙이고 설정 옆에 이 기계에 묶은 이 장비 표시(this-device와 this-device.bound)를 둡니다.
fn write_config_with_this_device(e: &TestEnv, text: &str) {
    std::fs::write(
        e.path("config/config.toml"),
        format!("{text}\n[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n"),
    )
    .unwrap();
    e.bind_this_device("demo-mac");
}

// 커밋 하나가 있는 저장소를 만들고, 그것을 복제한 bare 저장소(<이름>.git)의 경로를 돌려줍니다.
fn bare_repository(e: &TestEnv, name: &str) -> PathBuf {
    let source = e.path(&format!("{name}-source"));
    e.init_repo_with_commit(&source);
    let bare = e.path(&format!("{name}.git"));
    e.git(
        e.dir.path(),
        &[
            "clone",
            "-q",
            "--bare",
            source.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    bare
}

// bare 저장소를 dir에 복제합니다. 꺼낸 가지(main)는 origin/main을 따릅니다.
fn clone_into(e: &TestEnv, bare: &Path, dir: &Path) {
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    e.git(
        e.dir.path(),
        &["clone", "-q", bare.to_str().unwrap(), dir.to_str().unwrap()],
    );
}

// 다른 작업 폴더에서 커밋을 하나 더 해 bare 저장소에 올립니다. 등록한 복제본은 받지 않습니다.
fn push_one_more_commit(e: &TestEnv, bare: &Path, name: &str) {
    let work = e.path(&format!("{name}-second"));
    clone_into(e, bare, &work);
    std::fs::write(work.join("two.txt"), "two").unwrap();
    e.git(&work, &["add", "two.txt"]);
    e.git(
        &work,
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
            "two",
        ],
    );
    e.git(&work, &["push", "-q", "origin", "main"]);
}

// sysops와 같고, git이 전역 설정을 임시 홈의 `~/.gitconfig`에서 읽게 합니다.
// hermetic_env는 전역 설정 파일을 GIT_CONFIG_GLOBAL로 따로 주는데, 그 값을 빼면 git은 `$HOME/.gitconfig`를 읽습니다.
// HOME은 임시 홈이고 XDG_CONFIG_HOME은 없고 시스템 설정은 막혀 있어서, 개발자의 git 설정은 여전히 읽지 않습니다.
fn sysops_with_home_gitconfig(e: &TestEnv, online: bool) -> assert_cmd::Command {
    let mut cmd = sysops(e, online);
    cmd.env_remove("GIT_CONFIG_GLOBAL");
    cmd
}

// 준비가 맞는지 봅니다: sysops_with_home_gitconfig가 띄우는 git과 같은 환경(HOME은 임시 홈, GIT_CONFIG_GLOBAL 없음)에서
// git은 key를 전역 설정 파일(`~/.gitconfig`)에서 읽고, 저장소 자신의 설정에는 원격이 하나도 없습니다.
fn assert_remote_only_in_the_home_gitconfig(e: &TestEnv, repo: &Path, key: &str) {
    let seen = e
        .fixture_git_command(repo)
        .env("HOME", e.path("home"))
        .env_remove("GIT_CONFIG_GLOBAL")
        .env_remove("XDG_CONFIG_HOME")
        .args(["config", "--show-origin", "--get", key])
        .output()
        .unwrap();
    let seen = String::from_utf8_lossy(&seen.stdout).into_owned();
    assert!(
        seen.starts_with("file:") && seen.contains(".gitconfig\t"),
        "{seen:?}"
    );
    // (맞는 것이 없으면 git은 아무것도 찍지 않고 1로 끝납니다)
    let own = e
        .fixture_git_command(repo)
        .args(["config", "--local", "--get-regexp", r"^remote\."])
        .output()
        .unwrap();
    assert!(
        !own.status.success() && own.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&own.stdout)
    );
}

// `check --json`(오프라인이면 `--offline`도)을 돌려 개인 보고서의 (가리킴, upstream) 목록을 돌려줍니다.
fn upstreams(e: &TestEnv, online: bool) -> Vec<(String, String)> {
    upstreams_with(sysops(e, online), online)
}

// upstreams와 같고, 실행할 명령(sysops로 만든 것)을 받습니다.
fn upstreams_with(mut cmd: assert_cmd::Command, online: bool) -> Vec<(String, String)> {
    cmd.args(["check", "--json"]);
    if !online {
        cmd.arg("--offline");
    }
    let out = cmd.assert().success();
    plugin_rows(&out.get_output().stdout)
}

// `report --json`을 돌려(보고서를 다시 쓰지 않게 점검은 돌리지 않습니다) 개인 보고서의 (가리킴, upstream) 목록을 돌려줍니다.
fn upstreams_after_wake(e: &TestEnv) -> Vec<(String, String)> {
    let out = sysops(e, false)
        .args(["report", "--json"])
        .assert()
        .success();
    plugin_rows(&out.get_output().stdout)
}

// 두 보고서를 담은 JSON(`{"personal":…,"local":…}`)에서 개인 보고서의 (가리킴, upstream) 목록을 꺼냅니다.
fn plugin_rows(stdout: &[u8]) -> Vec<(String, String)> {
    let both: serde_json::Value = serde_json::from_slice(stdout).unwrap();
    both["personal"]["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                format!(
                    "{}/{}",
                    row["kind"].as_str().unwrap(),
                    row["name"].as_str().unwrap()
                ),
                row["upstream"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

// 프록시 시험 둘이 실행 파일에 주는 여덟 변수와 값입니다.
// 주소는 닫힌 포트이고 NO_PROXY의 이름은 가짜라서, 이 값으로 어디에 연결하는 일은 없습니다.
#[cfg(unix)]
const PROXY_VALUES: [(&str, &str); 8] = [
    ("HTTP_PROXY", "http://127.0.0.1:9"),
    ("HTTPS_PROXY", "http://127.0.0.1:9"),
    ("ALL_PROXY", "http://127.0.0.1:9"),
    ("NO_PROXY", "demo.example"),
    ("http_proxy", "http://127.0.0.1:9"),
    ("https_proxy", "http://127.0.0.1:9"),
    ("all_proxy", "http://127.0.0.1:9"),
    ("no_proxy", "demo.example"),
];

// 프록시 시험 둘이 함께 쓰는 준비입니다. 임시 bin 폴더에 가짜 git을 두고, PROXY_VALUES를 준 sysops 명령과
// 가짜 git이 적는 두 파일(받은 변수, 받은 인자)의 경로를 돌려줍니다.
// 가짜 git: 실행될 때마다 여덟 변수를 "이름=값" 한 줄씩(변수가 없으면 값이 비어 있습니다), 받은 인자를 한 줄로 적고
// 진짜 git을 그대로 실행합니다. 셸에 들어 있는 명령(printf, exec)만 씁니다. PATH에 다른 프로그램이 없을 수 있어서입니다.
#[cfg(unix)]
fn sysops_with_a_recording_git(
    e: &TestEnv,
    online: bool,
) -> (assert_cmd::Command, PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let real_git = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .expect("PATH에 git이 없습니다");
    let seen = e.path("seen-by-git.txt");
    let args = e.path("args-seen-by-git.txt");
    let lines: String = PROXY_VALUES
        .iter()
        .map(|(name, _)| format!(" \"{name}=${{{name}-}}\""))
        .collect();
    let fake = e.make_dir("bin").join("git");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\nprintf '%s\\n'{lines} >> '{}'\nprintf '%s\\n' \"$*\" >> '{}'\n\
             exec '{}' \"$@\"\n",
            seen.display(),
            args.display(),
            real_git.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cmd = sysops(e, online);
    for (name, value) in PROXY_VALUES {
        cmd.env(name, value);
    }
    (cmd, seen, args)
}

// 가짜 git이 적은 변수를 봅니다. 실행된 git마다 여덟 변수를 준 값 그대로 받았어야 합니다.
// git이 한 번이라도 변수 하나를 받지 못했다면 "이름=" 줄이 섞여 있습니다.
#[cfg(unix)]
fn assert_every_git_got_the_proxy_values(seen: &Path) {
    let seen = std::fs::read_to_string(seen).expect("가짜 git이 실행되지 않았습니다");
    let mut seen: Vec<&str> = seen.lines().collect();
    seen.sort();
    seen.dedup();
    let mut expected: Vec<String> = PROXY_VALUES
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    expected.sort();
    assert_eq!(seen, expected);
}

// 온라인 점검은 도구와 마켓플레이스를 origin과 견주고, `--offline`은 접속하지 않아 "확인 안 함"입니다.
// 원본에 새 커밋이 생기면 온라인 점검은 뒤처졌다고 압니다.
#[test]
fn online_check_compares_tools_and_marketplaces_and_offline_does_not() {
    let e = TestEnv::new();
    let tool_bare = bare_repository(&e, "demo-tools");
    let market_bare = bare_repository(&e, "demo-market");
    clone_into(&e, &tool_bare, &e.path("home/tools/demo-tools"));
    // hermetic_env가 CLAUDE_CONFIG_DIR을 <임시>/claude로 둡니다.
    clone_into(
        &e,
        &market_bare,
        &e.path("claude/plugins/marketplaces/demo-market"),
    );
    write_config_with_this_device(
        &e,
        &format!(
            "{CLOSED_SOURCES}\n[[items]]\nkind = \"tool\"\nname = \"demo-tools\"\nscope = \"personal\"\n\
             path = \"~/tools/demo-tools\"\n\n[[items]]\nkind = \"marketplace\"\nname = \"demo-market\"\n\
             scope = \"personal\"\n"
        ),
    );
    let rows = |state: &str| {
        vec![
            ("tool/demo-tools".to_string(), state.to_string()),
            ("marketplace/demo-market".to_string(), state.to_string()),
        ]
    };

    assert_eq!(upstreams(&e, true), rows("up-to-date"));

    push_one_more_commit(&e, &tool_bare, "demo-tools");
    push_one_more_commit(&e, &market_bare, "demo-market");
    assert_eq!(upstreams(&e, false), rows("not-checked"));
    assert_eq!(upstreams(&e, true), rows("behind"));
}

// 사람 없이 도는 점검(agent wake)은 온라인이어도 도구와 마켓플레이스의 원격을 견주지 않습니다(git ls-remote를 부르지 않음).
// 로컬 git은 그대로 부르고, 보고서의 그 줄은 "확인 안 함"입니다.
#[cfg(unix)]
#[test]
fn agent_wake_never_runs_git_ls_remote() {
    let e = TestEnv::new();
    // 도구와 마켓플레이스의 준비는 online_check_compares_tools_and_marketplaces_and_offline_does_not의 앞쪽 그대로
    let tool_bare = bare_repository(&e, "demo-tools");
    let market_bare = bare_repository(&e, "demo-market");
    clone_into(&e, &tool_bare, &e.path("home/tools/demo-tools"));
    clone_into(
        &e,
        &market_bare,
        &e.path("claude/plugins/marketplaces/demo-market"),
    );
    write_config_with_this_device(
        &e,
        &format!(
            "{CLOSED_SOURCES}\n[[items]]\nkind = \"tool\"\nname = \"demo-tools\"\nscope = \"personal\"\n\
             path = \"~/tools/demo-tools\"\n\n[[items]]\nkind = \"marketplace\"\nname = \"demo-market\"\n\
             scope = \"personal\"\n"
        ),
    );
    e.bind_this_device("demo-mac");
    let (mut cmd, _seen, args) = sysops_with_a_recording_git(&e, true);
    cmd.args(["agent", "wake"]).assert().code(0);
    let args = std::fs::read_to_string(&args).expect("로컬 git이 불리지 않았습니다");
    assert!(
        !args.is_empty() && !args.lines().any(|line| line.contains("ls-remote")),
        "{args}"
    );
    assert_eq!(
        upstreams_after_wake(&e),
        [
            ("tool/demo-tools".to_string(), "not-checked".to_string()),
            (
                "marketplace/demo-market".to_string(),
                "not-checked".to_string()
            )
        ]
    );
}

// 사용자의 전역 git 설정(`~/.gitconfig`)에만 주소가 적힌 원격은 그 저장소의 원격이 아닙니다.
// 조사·등록·점검이 모두 저장소 자신의 설정만 읽습니다. 자기 원격이 없는 저장소는 조사에서 "원격이 없음"이고,
// 원격 없이 등록되고, 그 이름을 설정에 손으로 적어도 점검은 접속하지 않습니다.
#[test]
fn a_remote_named_only_in_the_global_git_config_does_not_exist() {
    let e = TestEnv::new();
    // 전역 설정의 원격 gurl이 가리키는 원본입니다. 도구 저장소는 그것을 복제한 뒤 자기 원격을 지운 것이고,
    // 원본에는 도구 저장소가 모르는 커밋이 하나 더 있습니다. (접속해 견줬다면 뒤처짐입니다)
    let bare = bare_repository(&e, "demo-kit");
    let tool = e.path("home/tools/demo-kit");
    clone_into(&e, &bare, &tool);
    e.git(&tool, &["remote", "remove", "origin"]);
    push_one_more_commit(&e, &bare, "demo-kit");
    std::fs::write(
        e.path("home/.gitconfig"),
        format!("[remote \"gurl\"]\n\turl = {}\n", bare.display()),
    )
    .unwrap();
    // 준비가 맞는지 봅니다: system-ops가 띄우는 git과 같은 환경(HOME은 임시 홈, GIT_CONFIG_GLOBAL 없음)에서
    // git은 그 원격을 전역 설정 파일에서 읽고, 저장소 자신의 설정에는 원격이 하나도 없습니다.
    let seen = e
        .fixture_git_command(&tool)
        .env("HOME", e.path("home"))
        .env_remove("GIT_CONFIG_GLOBAL")
        .env_remove("XDG_CONFIG_HOME")
        .args(["config", "--show-origin", "--get", "remote.gurl.url"])
        .output()
        .unwrap();
    let seen = String::from_utf8_lossy(&seen.stdout).into_owned();
    assert!(
        seen.starts_with("file:") && seen.contains(".gitconfig\t"),
        "{seen:?}"
    );
    // (맞는 것이 없으면 git은 아무것도 찍지 않고 1로 끝납니다)
    let own = e
        .fixture_git_command(&tool)
        .args(["config", "--local", "--get-regexp", r"^remote\."])
        .output()
        .unwrap();
    assert!(
        !own.status.success() && own.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&own.stdout)
    );
    let tool_text = tool.to_str().unwrap();
    let config = e.path("config/config.toml");
    write_config_with_this_device(
        &e,
        &format!("{CLOSED_SOURCES}\n[item_suggest]\nroots = [\"~/tools\"]\n"),
    );

    // 조사: "원격이 없음" 무리에 나오고, 전역 설정의 원격 이름과 주소는 보이지 않습니다.
    let out = sysops_with_home_gitconfig(&e, false)
        .args(["item", "suggest"])
        .assert()
        .success();
    let listed = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    let no_remote_line = "원격이 없음\t도구\tdemo-kit\t~/tools/demo-kit\t원격 없음";
    assert!(
        listed.lines().any(|line| line.starts_with(no_remote_line)),
        "{listed}"
    );
    assert!(!listed.contains("올릴 수 있음\t도구\tdemo-kit"), "{listed}");
    assert!(!listed.contains("원격 gurl"), "{listed}");

    // 등록: 원격이 없는 저장소라 원격 이름을 적으라고 거절하지 않고, 원격을 저장하지 않습니다.
    sysops_with_home_gitconfig(&e, false)
        .args(["item", "add", "tool", tool_text])
        .assert()
        .success();
    let saved = std::fs::read_to_string(&config).unwrap();
    assert!(saved.contains("path = \"~/tools/demo-kit\""), "{saved}");
    assert!(!saved.contains("remote"), "{saved}");

    // 점검: 그 이름을 손으로 적은 항목도 접속하지 않아 "확인 안 함"입니다.
    // 명령이 저장한 뒤에 다시 쓰는 글이라 번호 줄을 적습니다. 없으면 예전 실행 파일이 저장한 것으로 보고 멈춥니다.
    write_config_with_this_device(
        &e,
        &format!(
            "config_version = 1\n{CLOSED_SOURCES}\n[[items]]\nkind = \"tool\"\nname = \"demo-kit\"\nscope = \"personal\"\n\
             path = \"~/tools/demo-kit\"\nremote = \"gurl\"\n"
        ),
    );
    let row = |state: &str| vec![("tool/demo-kit".to_string(), state.to_string())];
    assert_eq!(
        upstreams_with(sysops_with_home_gitconfig(&e, true), true),
        row("not-checked")
    );
    // 같은 이름과 주소를 저장소 자신의 설정에 적으면 견줍니다.
    e.git(&tool, &["remote", "add", "gurl", bare.to_str().unwrap()]);
    assert_eq!(
        upstreams_with(sysops_with_home_gitconfig(&e, true), true),
        row("behind")
    );
}

// 프로젝트 점검도 저장소 자신의 설정(.git/config)에 주소가 적힌 원격만 읽습니다.
// (도구는 a_remote_named_only_in_the_global_git_config_does_not_exist가 봅니다)
// 전역 git 설정(`~/.gitconfig`)에만 적힌 원격은 그 프로젝트의 원격이 아니라서, 폴더를 읽은 줄의 git 요약에 원격이 없고
// 그 주소의 토큰 결과(git.token-in-remote)도 없습니다. 점검은 오프라인이라 그 주소로 연결하지 않습니다.
#[test]
fn the_project_check_does_not_read_a_remote_written_only_in_the_global_git_config() {
    let e = TestEnv::new();
    let app = e.path("home/code/demo-app");
    e.init_repo_with_commit(&app);
    std::fs::write(
        e.path("home/.gitconfig"),
        "[remote \"origin\"]\n\turl = https://demo:example-token@example.com/demo/demo-app.git\n",
    )
    .unwrap();
    assert_remote_only_in_the_home_gitconfig(&e, &app, "remote.origin.url");
    // 자기 원격이 없는 저장소라 원격 없이 등록한 프로젝트입니다.
    // 원격의 주인(demo)은 개인 계정 목록에 둡니다. 개인 보고서는 주인이 목록에 없는 원격을 줄에서 빼므로,
    // 그래야 원격을 읽었을 때 개인 보고서의 줄에도 남아 보입니다.
    std::fs::write(
        e.path("config/config.toml"),
        format!(
            "{CLOSED_SOURCES}\n[identity]\npersonal_github_logins = [\"demo\"]\n\n\
             [[projects]]\nname = \"demo-app\"\nscope = \"personal\"\npath = \"~/code/demo-app\"\n"
        ),
    )
    .unwrap();

    let out = sysops_with_home_gitconfig(&e, false)
        .args(["check", "--json", "--offline"])
        .assert()
        .success();
    let both: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let row = both["personal"]["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "demo-app")
        .unwrap_or_else(|| panic!("demo-app 줄이 없습니다: {both}"));
    // 기준 가지도 원격도 없어 폴더 그대로 읽은 줄이고, 그 git 요약에 원격이 없습니다.
    assert!(row["skipped"].is_null(), "{row}");
    assert_eq!(row["git"]["from"], "folder", "{row}");
    assert_eq!(row["git"]["remotes"], serde_json::json!([]), "{row}");
    // 원격 주소의 토큰 결과(git.token-in-remote:demo-app)는 어느 보고서에도 없습니다.
    for report in ["personal", "local"] {
        let ids: Vec<&str> = both[report]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap())
            .collect();
        assert!(
            !ids.contains(&"git.token-in-remote:demo-app"),
            "{report}: {ids:?}"
        );
    }
    // 토큰은 출력 어디에도 없습니다.
    let output = out.get_output();
    for printed in [&output.stdout, &output.stderr] {
        let printed = String::from_utf8_lossy(printed);
        assert!(!printed.contains("example-token"), "{printed}");
    }
}

// 실행 파일이 띄우는 git은 프록시 환경변수를 그대로 물려받습니다. (프록시 뒤에서 쓰는 사람의 git은 프록시를 거쳐야 합니다)
// 프록시 변수를 지우는 것은 단위 시험의 git뿐입니다(src/exec.rs의 git_base_command).
// 임시 bin 폴더에 둔 가짜 git이 받은 값을 파일에 적고 진짜 git을 그대로 실행합니다.
// 값은 닫힌 포트의 주소이고 점검은 오프라인이라, 아무도 그 주소로 연결하지 않습니다.
#[cfg(unix)]
#[test]
fn the_program_hands_the_proxy_variables_on_to_its_git() {
    let e = TestEnv::new();
    e.init_repo_with_commit(&e.path("home/tools/demo-kit"));
    write_config_with_this_device(
        &e,
        &format!(
            "{CLOSED_SOURCES}\n[[items]]\nkind = \"tool\"\nname = \"demo-kit\"\nscope = \"personal\"\n\
             path = \"~/tools/demo-kit\"\n"
        ),
    );
    let (cmd, seen, _) = sysops_with_a_recording_git(&e, false);
    // 가짜 git을 거쳐도 점검은 그대로 됩니다.
    assert_eq!(
        upstreams_with(cmd, false),
        vec![("tool/demo-kit".to_string(), "not-checked".to_string())]
    );
    assert_every_git_got_the_proxy_values(&seen);
}

// 네트워크를 쓰는 git(도구를 origin과 견주는 ls-remote, src/exec.rs의 git_remote)도 프록시 환경변수를 그대로 물려받습니다.
// 위 시험과 같지만 온라인이라, 실행 파일이 로컬 git에 더해 ls-remote도 띄웁니다. (오프라인 점검은 ls-remote를 띄우지 않습니다)
// origin은 임시 폴더의 bare 저장소라서 git은 프록시를 거치지 않고, 조회 주소도 닫힌 포트라서 진짜 호스트에는 닿지 않습니다.
#[cfg(unix)]
#[test]
fn the_program_hands_the_proxy_variables_on_to_its_network_git_too() {
    let e = TestEnv::new();
    let bare = bare_repository(&e, "demo-kit");
    clone_into(&e, &bare, &e.path("home/tools/demo-kit"));
    write_config_with_this_device(
        &e,
        &format!(
            "{CLOSED_SOURCES}\n[[items]]\nkind = \"tool\"\nname = \"demo-kit\"\nscope = \"personal\"\n\
             path = \"~/tools/demo-kit\"\n"
        ),
    );
    let (cmd, seen, args) = sysops_with_a_recording_git(&e, true);
    // 가짜 git을 거쳐도 견주기는 그대로 됩니다.
    assert_eq!(
        upstreams_with(cmd, true),
        vec![("tool/demo-kit".to_string(), "up-to-date".to_string())]
    );
    let args = std::fs::read_to_string(&args).expect("가짜 git이 실행되지 않았습니다");
    assert!(
        args.lines().any(|line| line.contains("ls-remote")),
        "{args}"
    );
    assert_every_git_got_the_proxy_values(&seen);
}
