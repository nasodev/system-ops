// scripts/check-secrets.sh, .githooks/pre-commit, .gitignore의 시험입니다. 임시 저장소에서만 돕니다.
// 꼴에 맞는 글자는 이 파일에 적지 않고 실행 중에 이어 붙입니다.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PREFIXES: [(&str, &str); 6] = [
    ("gh", "p_"),
    ("gh", "o_"),
    ("gh", "u_"),
    ("gh", "s_"),
    ("gh", "r_"),
    ("github", "_pat_"),
];

/// 검사가 끝에 찍는 글 둘입니다. 찾았을 때(코드 1)와 읽지 못했을 때(코드 2)입니다.
const FOUND: &str = "GitHub 토큰의 꼴이 든 줄이 있어 커밋을 막습니다. 위의 파일과 줄을 보세요 (맞은 글자는 찍지 않습니다)";
const UNREADABLE: &str = "스테이징된 줄을 읽지 못해 커밋을 막습니다";

/// seed를 되풀이해 len글자로 만든 꼬리입니다.
fn tail(seed: &str, len: usize) -> String {
    seed.chars().cycle().take(len).collect()
}

/// 접두사 하나와 "demo7"을 되풀이한 len글자의 꼬리를 이은 글입니다.
fn shaped(prefix: (&str, &str), len: usize) -> String {
    format!("{}{}{}", prefix.0, prefix.1, tail("demo7", len))
}

/// 이 저장소의 파일입니다.
fn ours(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(name)
}

/// 임시 저장소 하나입니다. 아래에 home/(git이 볼 홈)과 repo/(저장소)를 둡니다.
struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    fn new() -> Repo {
        let repo = Repo {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir(repo.home()).unwrap();
        std::fs::create_dir(repo.root()).unwrap();
        repo.git(&["init", "-q", "-b", "main"]);
        repo
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    /// cwd에서 program을 부릅니다. 물려받은 환경은 PATH만 남깁니다.
    /// (훅 안에서 시험을 돌려도 GIT_DIR 같은 변수가 섞이지 않습니다)
    /// git은 임시 폴더 위로 올라가 저장소를 찾지 않습니다. 임시 폴더가 어떤 git 작업 폴더 안이어도 답이 같습니다.
    fn run(&self, cwd: &Path, program: &str, args: &[&str]) -> Output {
        self.run_in_locale("C", cwd, program, args)
    }

    /// run과 같지만 LC_ALL의 값을 받습니다.
    fn run_in_locale(&self, locale: &str, cwd: &Path, program: &str, args: &[&str]) -> Output {
        Command::new(program)
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", self.home())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CEILING_DIRECTORIES", self.dir.path())
            .env("LC_ALL", locale)
            .output()
            .unwrap()
    }

    fn git(&self, args: &[&str]) {
        let output = self.run(&self.root(), "git", args);
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        let path = self.root().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn stage(&self, name: &str, bytes: &[u8]) {
        self.write(name, bytes);
        self.git(&["add", "--", name]);
    }

    fn commit(&self) {
        self.git(&[
            "-c",
            "user.name=demo",
            "-c",
            "user.email=demo@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "demo",
        ]);
    }

    /// cwd에서 검사를 돌립니다. (종료 코드, 표준 출력 + 표준 오류)입니다.
    fn check_in(&self, cwd: &Path) -> (i32, String) {
        self.check_in_locale("C", cwd)
    }

    /// check_in과 같지만 LC_ALL의 값을 받습니다.
    fn check_in_locale(&self, locale: &str, cwd: &Path) -> (i32, String) {
        let script = ours("scripts/check-secrets.sh");
        let output = self.run_in_locale(locale, cwd, "/bin/bash", &[script.to_str().unwrap()]);
        let shown = [output.stdout, output.stderr].concat();
        (
            output.status.code().unwrap(),
            String::from_utf8_lossy(&shown).into_owned(),
        )
    }

    fn check(&self) -> (i32, String) {
        self.check_in(&self.root())
    }

    /// 코드 0으로, 아무 글 없이 지나갑니다.
    fn assert_passes(&self) {
        assert_eq!(self.check(), (0, String::new()));
    }

    /// 코드 1로 막고, 끝의 글 한 줄(FOUND) 앞에 찍은 `파일:줄`이 places와 똑같습니다.
    fn assert_blocks(&self, places: &[&str]) {
        let (code, shown) = self.check();
        assert_eq!(code, 1, "{shown}");
        let lines: Vec<&str> = shown.lines().collect();
        assert_eq!(lines.last(), Some(&FOUND), "{shown}");
        assert_eq!(&lines[..lines.len() - 1], places, "{shown}");
    }
}

/// 꼴에 맞는 글자가 든 한 줄입니다(줄바꿈까지).
fn shaped_line() -> String {
    format!("{}\n", shaped(PREFIXES[0], 20))
}

#[test]
fn gitignore_keeps_the_token_file_out() {
    let repo = Repo::new();
    std::fs::copy(ours(".gitignore"), repo.root().join(".gitignore")).unwrap();
    let ignored = |name: &str| {
        repo.run(&repo.root(), "git", &["check-ignore", "-q", name])
            .status
            .code()
    };
    assert_eq!(ignored("github-token"), Some(0));
    assert_eq!(ignored("sub/github-token"), Some(0));
    assert_eq!(ignored("github-token.md"), Some(1));
}

#[test]
fn every_prefix_is_blocked_without_showing_the_match() {
    for prefix in PREFIXES {
        // 둘째는 꼬리에 _ 가 섞인 것입니다.
        for seed in ["demo7", "de_7_"] {
            let repo = Repo::new();
            let end = tail(seed, 20);
            let text = format!("one\nkey = \"{}{}{end}\"\n", prefix.0, prefix.1);
            repo.stage("src/demo.txt", text.as_bytes());
            let (code, shown) = repo.check();
            assert_eq!(code, 1, "{prefix:?} {seed}: {shown}");
            assert!(
                shown.lines().any(|line| line == "src/demo.txt:2"),
                "{shown}"
            );
            assert!(!shown.contains(&end), "맞은 글자가 찍혔습니다");
        }
    }
}

/// 새 저장소에 settings를 켜고, 꼴에 맞는 글자를 8번째 줄에 스테이징해 두 폴더에서 검사를 돌립니다.
fn assert_blocked_under(settings: &[(&str, &str)]) {
    let repo = Repo::new();
    // 5번째 줄은 빈 줄입니다. 묶음을 합치는 설정이 그 줄을 바뀌지 않은 줄로 보이게 합니다.
    repo.stage("demo.txt", b"1\n2\n3\n4\n\n6\n7\n8\n");
    repo.stage(".gitattributes", b"*.txt -diff\n");
    repo.stage("sub/keep.txt", b"keep\n");
    repo.commit();
    for (key, value) in settings {
        repo.git(&["config", key, value]);
    }
    let text = format!("1\n2\nthree\n4\n\n6\n7\n{}\n", shaped(PREFIXES[0], 20));
    repo.stage("demo.txt", text.as_bytes());
    for cwd in [repo.root(), repo.root().join("sub")] {
        let (code, shown) = repo.check_in(&cwd);
        assert_eq!(code, 1, "{settings:?}: {shown}");
        assert!(
            shown.lines().any(|line| line == "demo.txt:8"),
            "{settings:?}: {shown}"
        );
    }
}

#[test]
fn hostile_git_settings_do_not_change_the_answer() {
    let settings = [
        ("color.ui", "always"),
        ("color.diff", "always"),
        ("diff.noprefix", "true"),
        ("diff.mnemonicPrefix", "true"),
        ("diff.external", "false"),
        ("diff.relative", "true"),
        ("diff.interHunkContext", "5"),
        ("diff.suppressBlankEmpty", "true"),
    ];
    assert_blocked_under(&settings);
    // 한 설정이 다른 설정을 이겨 가릴 수 있어(noprefix가 mnemonicPrefix를 이깁니다) 하나씩만 켠 것도 봅니다.
    for one in &settings {
        assert_blocked_under(std::slice::from_ref(one));
    }
}

/// 글로 바꿔 보여 주는 설정(textconv)이 있어도 스테이징된 글자 그대로를 봅니다.
#[test]
fn a_textconv_filter_does_not_hide_the_added_line() {
    let repo = Repo::new();
    repo.stage(".gitattributes", b"*.txt diff=demo\n");
    repo.commit();
    repo.git(&["config", "diff.demo.textconv", "echo clean"]);
    repo.stage("demo.txt", shaped_line().as_bytes());
    repo.assert_blocks(&["demo.txt:1"]);
}

/// 스크립트가 로캘을 C로 바꾸므로, 사용자의 로캘이 UTF-8이고 줄에 UTF-8이 아닌 바이트가 있어도 답이 같습니다.
/// 그 로캘이 없는 장비에서는 C로 떨어져 통과만 합니다.
#[test]
fn a_utf8_locale_of_the_user_does_not_change_the_answer() {
    let repo = Repo::new();
    let text = [b"one\n\xFF\xFE ", shaped_line().as_bytes()].concat();
    repo.stage("demo.bin", &text);
    let (code, shown) = repo.check_in_locale("en_US.UTF-8", &repo.root());
    assert_eq!(code, 1, "{shown}");
    assert!(shown.lines().any(|line| line == "demo.bin:2"), "{shown}");
    assert!(
        !shown.contains(&tail("demo7", 20)),
        "맞은 글자가 찍혔습니다"
    );
}

#[test]
fn short_tails_and_bare_prefixes_pass() {
    let repo = Repo::new();
    let mut text = String::new();
    for prefix in PREFIXES {
        text += &format!("{}{}\n{}-\n", prefix.0, prefix.1, shaped(prefix, 19));
    }
    repo.stage("demo.txt", text.as_bytes());
    repo.assert_passes();
}

#[test]
fn an_empty_stage_passes() {
    Repo::new().assert_passes();
}

#[test]
fn a_removed_line_passes() {
    let repo = Repo::new();
    repo.stage("demo.txt", format!("one\n{}", shaped_line()).as_bytes());
    repo.commit();
    repo.stage("demo.txt", b"one\n");
    repo.assert_passes();
}

#[test]
fn only_the_staged_text_counts() {
    let repo = Repo::new();
    repo.stage("demo.txt", b"clean\n");
    repo.write("demo.txt", shaped_line().as_bytes());
    repo.assert_passes();

    let repo = Repo::new();
    repo.stage("demo.txt", shaped_line().as_bytes());
    repo.write("demo.txt", b"clean\n");
    repo.assert_blocks(&["demo.txt:1"]);
}

#[test]
fn line_numbers_follow_every_hunk() {
    let repo = Repo::new();
    repo.stage("demo.txt", b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n");
    repo.commit();
    let text = format!("1\n3\n4\n5\n6\n7\n8\n{}10\n", shaped_line());
    repo.stage("demo.txt", text.as_bytes());
    repo.assert_blocks(&["demo.txt:8"]);
}

#[test]
fn every_file_and_line_is_listed() {
    let repo = Repo::new();
    let line = shaped_line();
    repo.stage("a.txt", format!("{line}two\n{line}").as_bytes());
    repo.stage("b.txt", format!("one\n{line}").as_bytes());
    repo.assert_blocks(&["a.txt:1", "a.txt:3", "b.txt:2"]);
}

#[test]
fn added_lines_that_look_like_headers_do_not_confuse_it() {
    let repo = Repo::new();
    let text = format!("++ b/wrong.txt\n@@ -1 +90 @@\n{}", shaped_line());
    repo.stage("demo.txt", text.as_bytes());
    repo.assert_blocks(&["demo.txt:3"]);
}

#[test]
fn odd_file_names_are_shown_as_they_are() {
    let repo = Repo::new();
    repo.stage("demo 이름.txt", shaped_line().as_bytes());
    repo.assert_blocks(&["demo 이름.txt:1"]);
}

#[test]
fn quoted_file_names_keep_the_quotes() {
    let repo = Repo::new();
    repo.stage("demo\"q.txt", shaped_line().as_bytes());
    repo.assert_blocks(&[r#""demo\"q.txt":1"#]);
}

#[test]
fn a_line_with_a_nul_byte_is_read_to_the_end() {
    let repo = Repo::new();
    repo.stage(
        "demo.bin",
        format!("one\na\0b {}", shaped_line()).as_bytes(),
    );
    repo.assert_blocks(&["demo.bin:2"]);
}

#[test]
fn a_moved_file_is_read_again() {
    let repo = Repo::new();
    repo.stage("old.txt", shaped_line().as_bytes());
    repo.commit();
    repo.git(&["mv", "old.txt", "new.txt"]);
    repo.assert_blocks(&["new.txt:1"]);
}

#[test]
fn the_repo_files_of_this_check_pass() {
    let repo = Repo::new();
    for name in [
        "scripts/check-secrets.sh",
        ".githooks/pre-commit",
        ".gitignore",
        "tests/check_secrets.rs",
    ] {
        repo.stage(name, &std::fs::read(ours(name)).unwrap());
    }
    repo.assert_passes();
}

#[test]
fn a_broken_index_is_not_a_pass() {
    let repo = Repo::new();
    repo.stage("demo.txt", b"clean\n");
    repo.commit();
    repo.write(".git/index", b"demo");
    let (code, shown) = repo.check();
    assert_eq!(code, 2, "{shown}");
    // 앞에는 git 자신의 오류 줄이 올 수 있습니다.
    assert_eq!(shown.lines().last(), Some(UNREADABLE), "{shown}");
}

#[test]
fn outside_a_repository_is_not_a_pass() {
    let repo = Repo::new();
    let (code, shown) = repo.check_in(&repo.home());
    assert_eq!(code, 2, "{shown}");
    assert_eq!(shown.lines().last(), Some(UNREADABLE), "{shown}");
}

#[test]
fn the_script_can_be_run_directly() {
    for name in ["scripts/check-secrets.sh", ".githooks/pre-commit"] {
        let mode = std::fs::metadata(ours(name)).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "{name}");
    }
}

/// 검사를 대신할 짧은 스크립트입니다. 돌린 저장소의 order.txt에 word를 적고 code로 끝납니다.
fn stand_in(word: &str, code: i32) -> String {
    format!(
        "#!/usr/bin/env bash\necho {word} >> \"$(git rev-parse --show-toplevel)/order.txt\"\nexit {code}\n"
    )
}

/// 훅과 두 검사를 둔 임시 저장소입니다. 금지 낱말 검사는 대신할 짧은 스크립트이고 forbidden으로 끝납니다.
/// 토큰 꼴 검사는 secrets가 Some(code)면 같은 꼴의 짧은 스크립트, None이면 이 저장소의 진짜 검사입니다.
fn hook_repo(forbidden: i32, secrets: Option<i32>) -> Repo {
    let repo = Repo::new();
    let put = |name: &str, bytes: &[u8]| {
        repo.write(name, bytes);
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(repo.root().join(name), mode).unwrap();
    };
    let copy = |name: &str| std::fs::read(ours(name)).unwrap();
    put(".githooks/pre-commit", &copy(".githooks/pre-commit"));
    put(
        "scripts/check-forbidden.sh",
        stand_in("forbidden", forbidden).as_bytes(),
    );
    let name = "scripts/check-secrets.sh";
    match secrets {
        Some(code) => put(name, stand_in("secrets", code).as_bytes()),
        None => put(name, &copy(name)),
    }
    repo
}

#[test]
fn the_hook_runs_both_checks_in_order_and_keeps_the_failing_code() {
    for (secrets, forbidden, code, order) in [
        (0, 0, 0, "secrets\nforbidden\n"),
        (3, 0, 3, "secrets\n"),
        (0, 4, 4, "secrets\nforbidden\n"),
    ] {
        let repo = hook_repo(forbidden, Some(secrets));
        let output = repo.run(&repo.root(), "/bin/bash", &[".githooks/pre-commit"]);
        assert_eq!(output.status.code(), Some(code), "{secrets} {forbidden}");
        assert_eq!(
            std::fs::read_to_string(repo.root().join("order.txt")).unwrap(),
            order
        );
    }
}

/// 금지 낱말 검사는 걸린 줄을 통째로 찍습니다. 토큰 꼴 검사가 걸리면 그 검사는 돌지 않아야 합니다.
#[test]
fn a_token_shaped_line_never_reaches_the_forbidden_word_check() {
    let repo = hook_repo(0, None);
    repo.stage("demo.txt", shaped_line().as_bytes());
    let output = repo.run(&repo.root(), "/bin/bash", &[".githooks/pre-commit"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(!repo.root().join("order.txt").exists());
}

#[test]
fn a_real_commit_is_stopped_by_the_hook() {
    let repo = hook_repo(0, None);
    let commit = [
        "-c",
        "core.hooksPath=.githooks",
        "-c",
        "user.name=demo",
        "-c",
        "user.email=demo@example.com",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "-m",
        "demo",
    ];
    repo.stage(
        "demo.txt",
        format!("{}\n", shaped(PREFIXES[5], 20)).as_bytes(),
    );
    assert!(!repo.run(&repo.root(), "git", &commit).status.success());
    let head = ["rev-parse", "-q", "--verify", "HEAD"];
    assert!(!repo.run(&repo.root(), "git", &head).status.success());
    repo.stage("demo.txt", b"clean\n");
    assert!(repo.run(&repo.root(), "git", &commit).status.success());
    assert!(repo.run(&repo.root(), "git", &head).status.success());
}

/// 깨끗한 커밋 하나 뒤에 작업 폴더에서만 3번째 줄에 꼴에 맞는 글자를 넣고, 스테이징하지 않은 채 커밋합니다.
/// args는 "commit"부터의 인자입니다. git은 임시 색인을 만들어 GIT_INDEX_FILE로 훅에 넘깁니다.
fn assert_unstaged_commit_is_stopped(args: &[&str]) {
    let repo = hook_repo(0, None);
    repo.stage("demo.txt", b"one\ntwo\n");
    repo.commit(); // core.hooksPath를 주지 않아 훅이 돌지 않습니다
    let text = format!("one\ntwo\n{}\n", shaped(PREFIXES[0], 20));
    repo.write("demo.txt", text.as_bytes());
    repo.git(&["diff", "--cached", "--quiet"]); // 보통의 색인에는 바뀐 것이 없습니다
    let head = || {
        repo.run(
            &repo.root(),
            "git",
            &["rev-parse", "-q", "--verify", "HEAD"],
        )
        .stdout
    };
    let before = head();

    let mut commit = vec![
        "-c",
        "core.hooksPath=.githooks",
        "-c",
        "user.name=demo",
        "-c",
        "user.email=demo@example.com",
        "-c",
        "commit.gpgsign=false",
    ];
    commit.extend_from_slice(args);
    let output = repo.run(&repo.root(), "git", &commit);
    let shown = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "막혀야 할 커밋이 되었습니다: {shown}"
    );
    assert_eq!(head(), before);
    assert!(shown.lines().any(|line| line == "demo.txt:3"), "{shown}");
    assert!(
        !shown.contains(&tail("demo7", 20)),
        "맞은 글자가 찍혔습니다"
    );
}

#[test]
fn the_hook_stops_a_commit_all_without_staging() {
    assert_unstaged_commit_is_stopped(&["commit", "-q", "-am", "demo"]);
}

#[test]
fn the_hook_stops_a_commit_of_a_path_without_staging() {
    assert_unstaged_commit_is_stopped(&["commit", "-q", "-m", "demo", "--", "demo.txt"]);
}

/// 훅은 다른 작업 폴더의 것(절대 경로)이고, 커밋하는 저장소에는 토큰 꼴 검사 스크립트가 없습니다.
/// 이 검사가 들어오기 전의 가지를 꺼내 둔 작업 폴더의 모습입니다. 훅 곁의 스크립트가 대신 돕니다.
#[test]
fn a_work_folder_without_the_script_is_checked_by_the_one_beside_the_hook() {
    let with_hook = hook_repo(0, None);
    let old = Repo::new();
    // 훅이 있는 저장소의 대역은 같은 파일에 forbidden이라고 적습니다. 어느 쪽이 돌았는지 낱말로 가릅니다.
    old.write(
        "scripts/check-forbidden.sh",
        stand_in("own-forbidden", 0).as_bytes(),
    );
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(old.root().join("scripts/check-forbidden.sh"), mode).unwrap();
    let hooks = format!(
        "core.hooksPath={}",
        with_hook.root().join(".githooks").display()
    );
    let commit = [
        "-c",
        hooks.as_str(),
        "-c",
        "user.name=demo",
        "-c",
        "user.email=demo@example.com",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "-m",
        "demo",
    ];
    let head = ["rev-parse", "-q", "--verify", "HEAD"];

    old.stage(
        "demo.txt",
        format!("{}\n", shaped(PREFIXES[1], 20)).as_bytes(),
    );
    let output = old.run(&old.root(), "git", &commit);
    let shown = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "막혀야 할 커밋이 되었습니다: {shown}"
    );
    assert!(shown.lines().any(|line| line == "demo.txt:1"), "{shown}");
    assert!(!old.run(&old.root(), "git", &head).status.success());

    old.stage("demo.txt", b"clean\n");
    let output = old.run(&old.root(), "git", &commit);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(old.run(&old.root(), "git", &head).status.success());
    // 금지 낱말 검사는 커밋하는 저장소의 것이 돌았습니다(지나간 커밋에서 한 번). 훅이 있는 저장소의 것은 돌지 않았습니다.
    assert_eq!(
        std::fs::read_to_string(old.root().join("order.txt")).unwrap(),
        "own-forbidden\n"
    );
}

/// 훅은 다른 작업 폴더의 것(절대 경로)이고, 커밋하는 저장소에도 토큰 꼴 검사 스크립트가 있습니다. 그 저장소의 것이 돕니다.
#[test]
fn the_committing_folders_own_script_is_the_one_that_runs() {
    let with_hook = hook_repo(0, None);
    let own = Repo::new();
    for (name, text) in [
        (
            "scripts/check-forbidden.sh",
            "#!/usr/bin/env bash\nexit 0\n".to_string(),
        ),
        ("scripts/check-secrets.sh", stand_in("secrets", 4)),
    ] {
        own.write(name, text.as_bytes());
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(own.root().join(name), mode).unwrap();
    }
    let hooks = format!(
        "core.hooksPath={}",
        with_hook.root().join(".githooks").display()
    );
    let commit = [
        "-c",
        hooks.as_str(),
        "-c",
        "user.name=demo",
        "-c",
        "user.email=demo@example.com",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "-m",
        "demo",
    ];
    // 훅 곁의 진짜 검사가 돌았다면 지나갔을 내용입니다.
    own.stage("demo.txt", b"clean\n");
    let output = own.run(&own.root(), "git", &commit);
    assert!(
        !output.status.success(),
        "막혀야 할 커밋이 되었습니다: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(own.root().join("order.txt")).unwrap(),
        "secrets\n"
    );
    let head = ["rev-parse", "-q", "--verify", "HEAD"];
    assert!(!own.run(&own.root(), "git", &head).status.success());
}
