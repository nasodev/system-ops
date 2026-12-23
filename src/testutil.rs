// 테스트에서만 쓰는 도우미입니다. (main.rs에서 #[cfg(test)]로 불러옵니다)
// 개발자 장비의 전역 git 설정과 상관없이 같은 결과가 나오도록 git을 격리해서 실행합니다.

use std::path::Path;
use std::process::Command;

// `git -C <dir> <고정 설정> <args…>`를 실행하고, 실패하면 panic합니다.
pub fn git_cmd(dir: &Path, args: &[&str]) {
    git_out(dir, args);
}

// git이 자기 저장소를 가리키려고 내보내는 변수입니다. 훅·별칭·`git rebase -x`가 띄운 곳에서 시험을 돌리면 이것들이 넘어와,
// 임시 저장소가 아니라 개발자의 저장소에 init·add·commit이 가 버립니다.
// (제품은 이 가운데 넷만 지웁니다. src/exec.rs의 REDIRECTING_GIT_ENV: GIT_DIR, GIT_WORK_TREE, GIT_INDEX_FILE, GIT_CONFIG_PARAMETERS)
pub const GIT_LOCAL_ENV: [&str; 11] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_CEILING_DIRECTORIES",
];

// fetch·commit·push 뒤에 git이 몰래 띄우는 자동 정리(maintenance)가 .git 안에 잠금 파일을 잠깐 남깁니다.
// "앞뒤로 .git을 견주는" 시험이 그 파일을 보고 흔들리지 않게 끕니다.
// `-c`로 주면 push를 받는 쪽(git-receive-pack)에는 닿지 않으므로, 자식이 물려받는 환경(GIT_CONFIG_GLOBAL)의
// 작은 설정 파일에 둡니다. 개발자의 전역 설정은 읽지 않습니다. 파일은 프로세스마다 처음 쓸 때 한 번,
// 운영체제 임시 폴더에 새로 씁니다(fixture_git_config_in).
fn fixture_git_config() -> &'static Path {
    static PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    PATH.get_or_init(|| fixture_git_config_in(&std::env::temp_dir()))
}

// 시험에서 쓰는 git의 전역 설정 파일에 적는 글입니다.
const FIXTURE_GIT_CONFIG: &str = "[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n";
// 그 파일의 고정 이름입니다.
const FIXTURE_GIT_CONFIG_NAME: &str = "system-ops-test-gitconfig";

// 이 프로세스가 새로 만드는 파일의 이름입니다. (고정 이름 뒤에 프로세스 번호와 시도 번호를 붙입니다)
fn fixture_git_config_own_name(attempt: u32) -> String {
    format!("{FIXTURE_GIT_CONFIG_NAME}.{}.{attempt}", std::process::id())
}

// dir(운영체제 임시 폴더) 안에 설정 파일을 두고 그 경로를 돌려줍니다. (시험이 다른 폴더로 부를 수 있게 폴더를 받습니다)
// 고정 이름 자리에 이미 있는 것은 내용이 같아도 믿지 않습니다. 임시 폴더는 다른 사용자와 함께 쓸 수 있어서,
// 남이 둔 파일이나 링크를 받아들이면 그 사람이 나중에 고친 설정(훅 폴더 등)을 시험의 git이 읽게 됩니다.
// 그래서 새 이름으로 새로 만든 파일(create_new: 이미 있는 것은 열지 않고 링크도 따라가지 않습니다)에 쓰고,
// 그 파일을 고정 이름으로 바꿔치기합니다(링크면 링크 자체가 바뀝니다). 그래서 git에 넘기는 파일은 이 프로세스가 쓴 것입니다.
// 바꿔치기가 안 되면(그 자리가 폴더이거나 남의 것이라 바꿀 수 없음) 멈추지 않고 새로 만든 파일을 그대로 씁니다.
// 고정 이름으로 모으는 까닭은 시험 프로그램을 돌릴 때마다 임시 폴더에 파일이 하나씩 쌓이지 않게 하려는 것입니다.
// (같은 사용자의 다른 시험 프로세스도 같은 방법으로 고정 이름을 자기 파일로 바꿉니다. 내용은 같습니다)
fn fixture_git_config_in(dir: &Path) -> std::path::PathBuf {
    use std::io::Write;
    for attempt in 0..100 {
        let own = dir.join(fixture_git_config_own_name(attempt));
        let mut file = match std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&own)
        {
            Ok(file) => file,
            // 그 이름 자리에 이미 무엇이 있으면(지난 실행이 남긴 파일 등) 다음 이름으로 넘어갑니다.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("git 설정 파일을 만들지 못했습니다: {e}"),
        };
        file.write_all(FIXTURE_GIT_CONFIG.as_bytes())
            .expect("git 설정 파일을 쓰지 못했습니다");
        drop(file);
        let fixed = dir.join(FIXTURE_GIT_CONFIG_NAME);
        return match std::fs::rename(&own, &fixed) {
            Ok(()) => fixed,
            Err(_) => own,
        };
    }
    panic!("git 설정 파일을 만들 이름을 찾지 못했습니다");
}

// `git -C <dir> <고정 설정>` 명령을 만듭니다. 실행하지는 않습니다. (뒤에 인자와 환경을 더 줄 수 있습니다)
// 환경변수는 자식 프로세스에만 줍니다(.env). 이 프로세스의 환경은 바꾸지 않습니다.
pub fn git_command(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args([
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "-c",
        "init.defaultBranch=main",
        "-c",
        "commit.gpgsign=false",
    ]);
    for name in GIT_LOCAL_ENV {
        cmd.env_remove(name);
    }
    cmd.env("GIT_CONFIG_GLOBAL", fixture_git_config())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("LC_ALL", "C");
    cmd
}

// git_cmd와 같고, 표준 출력을 돌려줍니다.
pub fn git_out(dir: &Path, args: &[&str]) -> String {
    let output = git_command(dir)
        .args(args)
        .output()
        .expect("git을 실행하지 못했습니다");
    assert!(
        output.status.success(),
        "git {args:?} 실패: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

// 파일을 쓰고 커밋합니다. 작성자는 항상 test@example.com입니다.
pub fn commit_file(dir: &Path, name: &str, body: &str) {
    std::fs::write(dir.join(name), body).expect("파일을 쓰지 못했습니다");
    git_cmd(dir, &["add", name]);
    git_cmd(dir, &["commit", "-q", "-m", &format!("add {name}")]);
}

// 저장소 자신의 설정 파일(.git/config) 밖에만 주소가 적힌 원격을 만듭니다.
// .git/config에는 `[include] path = extra.cfg`만 더하고, 원격은 .git/extra.cfg에 적습니다.
// (단위 시험의 제품 git은 전역 설정을 읽지 않으므로(src/exec.rs), 저장소 밖의 설정을 흉내 내는 길은 include입니다)
// 준비가 맞는지도 확인합니다: git이 설정 전체에서는 그 원격을 읽고, 저장소 자신의 설정(--local)에서는 읽지 못합니다.
pub fn include_remote(repo: &Path, name: &str, url: &str) {
    use std::io::Write;
    let git_dir = repo.join(".git");
    std::fs::write(
        git_dir.join("extra.cfg"),
        format!("[remote \"{name}\"]\n\turl = {url}\n"),
    )
    .expect("끌어올 설정 파일을 쓰지 못했습니다");
    let mut config = std::fs::OpenOptions::new()
        .append(true)
        .open(git_dir.join("config"))
        .expect("저장소 설정 파일을 열지 못했습니다");
    config
        .write_all(b"[include]\n\tpath = extra.cfg\n")
        .expect("저장소 설정 파일에 쓰지 못했습니다");
    let key = format!("remote.{name}.url");
    assert_eq!(git_out(repo, &["config", "--get", &key]).trim(), url);
    let own = git_command(repo)
        .args(["config", "--local", "--get", &key])
        .output()
        .expect("git을 실행하지 못했습니다");
    assert!(
        !own.status.success(),
        "저장소 자신의 설정에 {name}이 있습니다"
    );
}

// 임시 저장소에 파일들을 쓰고(부모 폴더도 만듭니다) 작업 폴더의 모든 변경을 커밋한 뒤,
// 그 커밋의 전체 해시를 돌려줍니다. 저장소는 미리 만들어 둡니다(`git init`).
pub fn commit_all(dir: &Path, files: &[(&str, &str)]) -> String {
    for (rel, body) in files {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().expect("부모 폴더"))
            .expect("폴더를 만들지 못했습니다");
        std::fs::write(path, body).expect("파일을 쓰지 못했습니다");
    }
    git_cmd(dir, &["add", "-A"]);
    git_cmd(dir, &["commit", "-q", "-m", "commit all"]);
    git_out(dir, &["rev-parse", "HEAD"]).trim().to_string()
}

// 파일에 배타 잠금을 겁니다. 잠깐 막히면 조금 기다렸다 다시 해 봅니다. (안 되면 panic)
// 제품의 잠금(crate::flock의 가드와 check_running)은 닫기 전에 먼저 풀지만, 시험이 손으로 잠그고 버린 File은
// 닫는 것으로만 풀립니다. 다른 시험이 자식 프로세스를 띄우는 순간 그런 File이 열려 있었다면,
// 그 자식이 exec하기 전까지 잠금을 함께 쥐고 있을 수 있어서입니다.
pub fn lock_soon(file: &std::fs::File) {
    for _ in 0..50 {
        if file.try_lock().is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("잠금을 걸지 못했습니다");
}

// 폴더 아래의 모든 것(.git 안 포함)을 (상대 경로, 크기, 내용)으로 모읍니다. 링크는 따라가지 않습니다.
pub fn snapshot(root: &Path) -> Vec<(String, u64, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, u64, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            let rel = path.strip_prefix(root).unwrap().display().to_string();
            if meta.is_dir() {
                out.push((format!("{rel}/"), 0, Vec::new()));
                walk(root, &path, out);
            } else if meta.is_file() {
                out.push((rel, meta.len(), std::fs::read(&path).unwrap()));
            } else {
                out.push((rel, meta.len(), Vec::new()));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    // 명령이 이 이름의 환경변수를 지우도록 되어 있는지 봅니다. (값이 None = 지움)
    fn removes(cmd: &Command, name: &str) -> bool {
        cmd.get_envs()
            .any(|(k, v)| k == OsStr::new(name) && v.is_none())
    }

    #[test]
    fn fixture_git_does_not_follow_the_callers_repository() {
        let cmd = git_command(Path::new("/nonexistent"));
        // 이름은 GIT_LOCAL_ENV에서 가져오지 않고 여기에 그대로 적습니다.
        // (그 목록을 돌면 목록의 이름 하나가 틀리거나 다른 이름으로 바뀌어도 통과합니다)
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_NAMESPACE",
            "GIT_PREFIX",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
            "GIT_CEILING_DIRECTORIES",
        ] {
            assert!(removes(&cmd, name), "{name}을 지우지 않았습니다");
        }
        // 목록에 이 열한 개 말고 다른 이름이 없는지도 못 박아 둡니다.
        assert_eq!(GIT_LOCAL_ENV.len(), 11);
    }

    // `git config --show-origin --get <키>`의 한 줄이 "file:…<탭>값"인지 봅니다. (-c로 준 값이면 "command line:"으로 나옵니다)
    fn assert_from_file(line: &str, key: &str, value: &str) {
        assert!(
            line.starts_with("file:"),
            "{key}의 출처가 파일이 아닙니다: {line:?}"
        );
        assert!(
            line.trim_end().ends_with(&format!("\t{value}")),
            "{key}의 값이 {value}가 아닙니다: {line:?}"
        );
    }

    #[test]
    fn fixture_git_turns_off_background_maintenance_through_a_config_file() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        for (key, value) in [("maintenance.auto", "false"), ("gc.auto", "0")] {
            let line = git_out(t.path(), &["config", "--show-origin", "--get", key]);
            assert_from_file(&line, key, value);
        }
    }

    // 그 파일을 전역 설정으로 준 시험의 git 명령이 돌고, 두 설정을 바로 그 파일에서 읽는지 봅니다.
    fn assert_fixture_git_reads_the_settings_from(config: &Path) {
        let repo = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let output = git_command(repo.path())
                .env("GIT_CONFIG_GLOBAL", config)
                .args(args)
                .output()
                .expect("git을 실행하지 못했습니다");
            assert!(
                output.status.success(),
                "git {args:?} 실패: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        run(&["init", "-q"]);
        for (key, value) in [("maintenance.auto", "false"), ("gc.auto", "0")] {
            let line = run(&["config", "--show-origin", "--get", key]);
            assert_from_file(&line, key, value);
            assert!(
                line.starts_with(&format!("file:{}\t", config.display())),
                "{key}의 출처가 그 파일이 아닙니다: {line:?}"
            );
        }
    }

    // 고정 이름 자리에 다른 내용의 파일이 있으면 이 프로세스가 새로 쓴 파일로 바꿉니다.
    #[test]
    fn fixture_git_config_replaces_a_file_with_other_content() {
        let temp = tempfile::tempdir().unwrap();
        let fixed = temp.path().join(FIXTURE_GIT_CONFIG_NAME);
        std::fs::write(&fixed, "[core]\n\thooksPath = /nonexistent-demo\n").unwrap();
        let config = fixture_git_config_in(temp.path());
        assert_eq!(config, fixed);
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            FIXTURE_GIT_CONFIG
        );
        assert_fixture_git_reads_the_settings_from(&config);
        // 임시 폴더에는 그 파일 하나만 남습니다. (새로 만든 이름은 바꿔치기로 없어집니다)
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    // 고정 이름 자리에 있는 것이 내용까지 같아도 믿지 않습니다. 다른 파일을 가리키는 링크면 링크를 따라가 쓰지 않고,
    // 링크 자체를 이 프로세스가 새로 쓴 보통 파일로 바꿉니다. (링크가 가리키던 파일은 나중에 남이 고칠 수 있습니다)
    #[test]
    fn fixture_git_config_replaces_a_link_without_writing_to_its_target() {
        for target_body in [FIXTURE_GIT_CONFIG, "# demo target\n"] {
            let temp = tempfile::tempdir().unwrap();
            let elsewhere = tempfile::tempdir().unwrap();
            let target = elsewhere.path().join("other.cfg");
            std::fs::write(&target, target_body).unwrap();
            let fixed = temp.path().join(FIXTURE_GIT_CONFIG_NAME);
            std::os::unix::fs::symlink(&target, &fixed).unwrap();

            let config = fixture_git_config_in(temp.path());
            assert_eq!(config, fixed);
            let kind = std::fs::symlink_metadata(&config).unwrap().file_type();
            assert!(kind.is_file(), "링크가 그대로입니다: {target_body:?}");
            assert_eq!(
                std::fs::read_to_string(&config).unwrap(),
                FIXTURE_GIT_CONFIG
            );
            // 링크가 가리키던 파일은 그대로입니다.
            assert_eq!(std::fs::read_to_string(&target).unwrap(), target_body);
            assert_fixture_git_reads_the_settings_from(&config);
        }
    }

    // 고정 이름 자리가 폴더라서 바꿀 수 없으면 멈추지 않고, 새 이름으로 만든 파일을 그대로 씁니다.
    #[test]
    fn fixture_git_config_uses_its_own_file_when_the_fixed_name_is_a_folder() {
        let temp = tempfile::tempdir().unwrap();
        let fixed = temp.path().join(FIXTURE_GIT_CONFIG_NAME);
        std::fs::create_dir(&fixed).unwrap();
        std::fs::write(fixed.join("keep.txt"), "demo").unwrap();

        let config = fixture_git_config_in(temp.path());
        assert_ne!(config, fixed);
        assert_eq!(config.parent(), Some(temp.path()));
        let name = config.file_name().unwrap().to_str().unwrap();
        assert!(
            name.starts_with(&format!("{FIXTURE_GIT_CONFIG_NAME}.")),
            "{name}"
        );
        assert!(std::fs::symlink_metadata(&config).unwrap().is_file());
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            FIXTURE_GIT_CONFIG
        );
        assert_fixture_git_reads_the_settings_from(&config);
        // 그 폴더는 건드리지 않습니다.
        assert_eq!(
            std::fs::read_to_string(fixed.join("keep.txt")).unwrap(),
            "demo"
        );
    }

    // 새 이름의 파일은 언제나 새로 만듭니다(create_new). 그 이름 자리에 이미 무엇이 있으면(남이 미리 둔 링크 등)
    // 열지 않고 다음 이름으로 넘어갑니다.
    #[test]
    fn fixture_git_config_never_writes_into_something_already_at_its_own_name() {
        let temp = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let target = elsewhere.path().join("other.cfg");
        std::fs::write(&target, "# demo target\n").unwrap();
        // 이 프로세스가 처음 고를 이름 자리에 다른 파일을 가리키는 링크를 미리 둡니다.
        let first = temp.path().join(fixture_git_config_own_name(0));
        std::os::unix::fs::symlink(&target, &first).unwrap();

        let config = fixture_git_config_in(temp.path());
        assert_eq!(config, temp.path().join(FIXTURE_GIT_CONFIG_NAME));
        assert!(std::fs::symlink_metadata(&config).unwrap().is_file());
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            FIXTURE_GIT_CONFIG
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "# demo target\n");
        // 미리 둔 링크는 그대로 링크입니다.
        assert!(std::fs::symlink_metadata(&first).unwrap().is_symlink());
        assert_fixture_git_reads_the_settings_from(&config);
    }

    #[test]
    fn fixture_git_maintenance_off_reaches_the_receiving_side_of_a_push() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q", "--bare", "remote.git"]);
        let remote = t.path().join("remote.git");
        // 받는 쪽(git-receive-pack)이 어떤 설정을 보는지 pre-receive 훅이 파일로 남깁니다.
        let seen = t.path().join("seen.txt");
        let hook = remote.join("hooks").join("pre-receive");
        std::fs::write(
            &hook,
            format!(
                "#!/bin/sh\n{{ git config --show-origin --get maintenance.auto || echo unset; }} > '{}'\n",
                seen.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let seed = t.path().join("seed");
        std::fs::create_dir(&seed).unwrap();
        git_cmd(&seed, &["init", "-q"]);
        commit_file(&seed, "a.txt", "demo");
        git_cmd(&seed, &["push", "-q", "../remote.git", "main"]);
        let line = std::fs::read_to_string(&seen).expect("훅이 돌지 않았습니다");
        assert_from_file(&line, "maintenance.auto", "false");
        // 도우미로 받는 저장소 안에서 읽어도 같습니다.
        for (key, value) in [("maintenance.auto", "false"), ("gc.auto", "0")] {
            let line = git_out(&remote, &["config", "--show-origin", "--get", key]);
            assert_from_file(&line, key, value);
        }
    }
}
