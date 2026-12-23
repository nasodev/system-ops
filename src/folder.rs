// 폴더 하나를 읽기 전용으로 살핍니다. git 저장소인지, 원격은 무엇인지, 저장소 안 어디인지, 어떤 스택인지 봅니다.
// git은 로컬 명령(rev-parse, ls-files, config)만 부릅니다. 네트워크도, 쓰기도 없습니다.

use std::path::Path;

use anyhow::bail;
use serde::Serialize;

use crate::collect::git::{GitPlace, git_place, parse_remotes, run_git};
use crate::collect::manifest::detect_stack;
use crate::collect::source::Source;

// 원격 하나의 이름과 주소입니다. 주소는 사용자 정보를 가린 값입니다(로컬 원격은 "local").
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FolderRemote {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FolderInfo {
    // 저장소 뿌리이거나, 저장소가 파일을 추적하는 하위 폴더이면 true입니다. (git_place)
    // 위쪽 저장소가 추적하지 않는 폴더(무시했거나 추적하지 않음)는 false이고, 원격과 하위 폴더도 없습니다.
    pub is_git: bool,
    // 이름 순입니다.
    pub remotes: Vec<FolderRemote>,
    // 저장소 뿌리에서 이 폴더까지의 경로입니다(끝의 `/` 없음). 뿌리이거나 저장소가 아니면 None입니다.
    pub subdir: Option<String>,
    // 화면에 보일 스택 이름입니다. 비어 있으면 알아본 스택이 없는 것입니다.
    pub stack: Vec<String>,
}

// 사용자가 원격을 고르는 결과입니다.
#[derive(Debug, Clone, PartialEq)]
pub enum RemotePick {
    None,
    One(FolderRemote),
    Choose(Vec<FolderRemote>),
}

// 폴더의 git 정보입니다. FolderInfo에서 스택을 뺀 것이고, 칸의 뜻은 같습니다.
#[derive(Debug, Clone, PartialEq)]
pub struct FolderGit {
    pub is_git: bool,
    // 이름 순입니다.
    pub remotes: Vec<FolderRemote>,
    pub subdir: Option<String>,
}

// 폴더를 살핍니다. 폴더가 없거나 폴더가 아니면 오류입니다.
pub fn inspect_folder(dir: &Path) -> anyhow::Result<FolderInfo> {
    let git = inspect_git(dir)?;
    Ok(FolderInfo {
        is_git: git.is_git,
        remotes: git.remotes,
        subdir: git.subdir,
        stack: stack_names(dir)?,
    })
}

// 폴더의 git 정보만 읽습니다. 폴더 안을 훑지 않고 작업 파일(매니페스트 등)도 열지 않습니다.
// 로컬 git 명령(rev-parse, ls-files, config)만 부릅니다.
// 원격은 저장소 자신의 설정 파일(.git/config)에 주소가 적힌 것만입니다.
// 폴더가 없거나 폴더가 아니면 오류입니다.
pub fn inspect_git(dir: &Path) -> anyhow::Result<FolderGit> {
    if !dir.is_dir() {
        bail!("폴더를 찾을 수 없습니다: {}", dir.display());
    }

    // 저장소인지와 저장소 안의 자리는 점검(collect_git)과 같은 git_place로 정합니다.
    let place = git_place(dir)?;
    let is_git = place != GitPlace::NotGit;
    let subdir = match place {
        GitPlace::Sub(prefix) => Some(prefix),
        GitPlace::Root | GitPlace::NotGit => None,
    };
    let mut remotes = Vec::new();
    // 원래 저장된 주소를 읽습니다(insteadOf가 적용되기 전 값). 저장소 자신의 설정 파일만 읽습니다(`--local`).
    // 전역·시스템 설정이나 끌어온 파일(include)에만 있는 원격은 이 저장소의 원격이 아닙니다. (점검이 견주는 것과 같은 기준)
    if is_git
        && let Some(out) = run_git(
            dir,
            &["config", "--local", "--get-regexp", r"^remote\..*\.url$"],
        )?
    {
        remotes = parse_remotes(&out)
            .into_iter()
            .map(|r| FolderRemote {
                name: r.name,
                url: r.url,
            })
            .collect();
        // 한 원격에 주소가 여럿이어도 이름마다 하나만 둡니다.
        remotes.sort_by(|a, b| a.name.cmp(&b.name));
        remotes.dedup_by(|a, b| a.name == b.name);
    }

    Ok(FolderGit {
        is_git,
        remotes,
        subdir,
    })
}

// 런타임 이름(node, python …)을 먼저, 프레임워크 이름(next, react …)을 뒤에 적습니다. 겹치는 이름은 한 번만 적습니다.
fn stack_names(dir: &Path) -> anyhow::Result<Vec<String>> {
    let info = detect_stack(&Source::Folder(dir.to_path_buf()))?;
    let mut names: Vec<String> = Vec::new();
    let found = info
        .runtimes
        .iter()
        .map(|r| format!("{:?}", r.runtime).to_lowercase())
        .chain(info.frameworks.iter().map(|f| f.name.clone()));
    for name in found {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

// 등록할 원격을 고릅니다. (설계 7.1) origin이 있으면 고른 이름(wanted)과 상관없이 언제나 origin입니다.
// origin이 없으면 고른 이름이 목록에 있을 때 그것, 아니면 하나뿐인 원격(None이면 원격 없음)이고,
// 여럿이면 사용자가 고르도록 Choose를 돌려줍니다.
// 고른 이름이 목록에 없어도 원격이 하나뿐이면 그것을 돌려줍니다. 이름이 꼭 맞아야 하는 쪽(등록)은 따로 확인합니다.
pub fn pick_remote(remotes: &[FolderRemote], wanted: Option<&str>) -> RemotePick {
    let by_name = |name: &str| remotes.iter().find(|r| r.name == name).cloned();
    if let Some(r) = by_name("origin") {
        return RemotePick::One(r);
    }
    if let Some(r) = wanted.and_then(by_name) {
        return RemotePick::One(r);
    }
    choose(remotes)
}

// 후보가 없으면 None, 하나뿐이면 그것, 여럿이면 고르게 합니다.
fn choose(remotes: &[FolderRemote]) -> RemotePick {
    match remotes {
        [] => RemotePick::None,
        [one] => RemotePick::One(one.clone()),
        many => RemotePick::Choose(many.to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{commit_file, git_cmd, include_remote};

    fn names(remotes: &[FolderRemote]) -> Vec<&str> {
        remotes.iter().map(|r| r.name.as_str()).collect()
    }

    fn remote(name: &str) -> FolderRemote {
        FolderRemote {
            name: name.to_string(),
            url: format!("https://example.com/acme/{name}.git"),
        }
    }

    // origin 과 upstream 을 단 저장소입니다. apps/web 폴더가 있습니다.
    fn repo_with_remotes() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        std::fs::create_dir_all(t.path().join("apps/web")).unwrap();
        commit_file(t.path(), "apps/web/a.txt", "1");
        // upstream 을 먼저 달아도 이름 순으로 나오는지 봅니다.
        git_cmd(
            t.path(),
            &[
                "remote",
                "add",
                "upstream",
                "https://example.com/acme/up.git",
            ],
        );
        git_cmd(
            t.path(),
            &["remote", "add", "origin", "git@example.com:acme/web.git"],
        );
        t
    }

    #[test]
    fn repository_root_reports_remotes_and_no_subdir() {
        let repo = repo_with_remotes();
        let info = inspect_folder(repo.path()).unwrap();
        assert!(info.is_git);
        assert_eq!(names(&info.remotes), ["origin", "upstream"]);
        assert_eq!(info.remotes[0].url, "git@example.com:acme/web.git");
        assert_eq!(info.subdir, None);
    }

    // 원격은 저장소 자신의 설정 파일(.git/config)에 주소가 적힌 것만입니다.
    // 끌어온 파일(include)이나 전역 설정처럼 저장소 밖의 설정에만 있는 원격은 없는 것으로 봅니다.
    #[test]
    fn remotes_are_those_of_the_repository_config_only() {
        // origin은 .git/config에, inc는 끌어온 파일에만 있습니다.
        let both = tempfile::tempdir().unwrap();
        git_cmd(both.path(), &["init", "-q"]);
        git_cmd(
            both.path(),
            &["remote", "add", "origin", "git@example.com:acme/web.git"],
        );
        include_remote(both.path(), "inc", "https://example.com/acme/inc.git");
        let git = inspect_git(both.path()).unwrap();
        assert!(git.is_git);
        assert_eq!(names(&git.remotes), ["origin"]);

        // 끌어온 파일에만 원격이 있는 저장소는 원격이 없는 저장소입니다.
        let outside_only = tempfile::tempdir().unwrap();
        git_cmd(outside_only.path(), &["init", "-q"]);
        include_remote(
            outside_only.path(),
            "inc",
            "https://example.com/acme/inc.git",
        );
        let git = inspect_git(outside_only.path()).unwrap();
        assert!(git.is_git);
        assert!(git.remotes.is_empty(), "{:?}", git.remotes);
    }

    // 저장소가 파일을 추적하는 하위 폴더는 저장소의 원격과 뿌리에서의 위치를 받습니다.
    #[test]
    fn folder_inside_a_repository_reports_its_place() {
        let repo = tempfile::tempdir().unwrap();
        git_cmd(repo.path(), &["init", "-q"]);
        std::fs::create_dir_all(repo.path().join("apps/web")).unwrap();
        commit_file(repo.path(), "apps/web/a.txt", "1");
        git_cmd(
            repo.path(),
            &["remote", "add", "origin", "git@example.com:acme/web.git"],
        );
        let info = inspect_folder(&repo.path().join("apps/web")).unwrap();
        assert!(info.is_git);
        assert_eq!(info.subdir.as_deref(), Some("apps/web"));
        assert_eq!(names(&info.remotes), ["origin"]);
    }

    // 위쪽 저장소(홈을 저장소로 쓰는 dotfiles 등)가 추적하지 않는 폴더는 저장소가 아닙니다.
    // 무시한 폴더도, 그냥 추적하지 않는 폴더도 그 저장소의 원격과 위치를 받지 않습니다.
    #[test]
    fn a_folder_the_enclosing_repository_does_not_track_is_not_git() {
        let home = tempfile::tempdir().unwrap();
        git_cmd(home.path(), &["init", "-q"]);
        git_cmd(
            home.path(),
            &[
                "remote",
                "add",
                "origin",
                "git@example.com:demo/dotfiles.git",
            ],
        );
        commit_file(home.path(), ".gitignore", "ignored/\n");
        for rel in ["ignored/acme-tool", "work/acme-tool"] {
            let dir = home.path().join(rel);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("package.json"), "{}").unwrap();
            let info = inspect_folder(&dir).unwrap();
            assert!(!info.is_git, "{rel}");
            assert!(info.remotes.is_empty(), "{rel}: {:?}", info.remotes);
            assert_eq!(info.subdir, None, "{rel}");
        }
    }

    #[test]
    fn plain_folder_is_not_git_and_has_no_remotes() {
        let plain = tempfile::tempdir().unwrap();
        let info = inspect_folder(plain.path()).unwrap();
        assert!(!info.is_git && info.remotes.is_empty() && info.subdir.is_none());
    }

    // git 쪽만 읽는 함수는 inspect_folder와 같은 git 정보를 주고, 폴더 안의 파일은 보지 않습니다.
    #[test]
    fn git_half_matches_and_does_not_list_the_folder() {
        use std::os::unix::fs::PermissionsExt;
        let repo = repo_with_remotes();
        let plain = tempfile::tempdir().unwrap();
        for dir in [
            repo.path().to_path_buf(),
            repo.path().join("apps/web"),
            plain.path().to_path_buf(),
        ] {
            let full = inspect_folder(&dir).unwrap();
            let git = inspect_git(&dir).unwrap();
            assert_eq!(
                git,
                FolderGit {
                    is_git: full.is_git,
                    remotes: full.remotes,
                    subdir: full.subdir,
                },
                "{}",
                dir.display()
            );
        }
        let gone = repo.path().join("nope");
        assert_eq!(
            inspect_git(&gone).unwrap_err().to_string(),
            inspect_folder(&gone).unwrap_err().to_string()
        );

        // 들어갈 수는 있지만 안을 나열할 수 없는 저장소입니다. inspect_folder는 스택을 보려고 폴더를 훑다가 실패하고,
        // git 쪽만 읽는 함수는 .git만 보므로 읽힙니다.
        let mode =
            |m: u32| std::fs::set_permissions(repo.path(), std::fs::Permissions::from_mode(m));
        mode(0o311).unwrap();
        let git = inspect_git(repo.path());
        let full = inspect_folder(repo.path());
        // 임시 폴더를 지울 수 있게 단언 전에 되돌립니다.
        mode(0o755).unwrap();
        let git = git.unwrap();
        assert!(git.is_git);
        assert_eq!(names(&git.remotes), ["origin", "upstream"]);
        assert_eq!(git.subdir, None);
        assert!(full.is_err());
    }

    #[test]
    fn missing_folder_is_an_error() {
        let t = tempfile::tempdir().unwrap();
        assert!(inspect_folder(&t.path().join("nope")).is_err());
    }

    #[test]
    fn stack_names_come_from_the_manifest() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"dependencies":{"next":"15.0.0"}}"#,
        )
        .unwrap();
        assert!(
            inspect_folder(dir.path())
                .unwrap()
                .stack
                .iter()
                .any(|s| s.contains("next"))
        );
    }

    #[test]
    fn inspecting_writes_nothing() {
        let repo = repo_with_remotes();
        std::fs::write(repo.path().join("apps/web/b.txt"), "new").unwrap();
        let listing = |dir: &Path| {
            let mut files: Vec<_> = walk(dir);
            files.sort();
            files
        };
        let status = || {
            run_git(repo.path(), &["status", "--porcelain"])
                .unwrap()
                .unwrap()
        };
        let (status_before, files_before) = (status(), listing(repo.path()));
        inspect_folder(repo.path()).unwrap();
        inspect_folder(&repo.path().join("apps/web")).unwrap();
        assert_eq!(status(), status_before);
        assert_eq!(listing(repo.path()), files_before);
    }

    // 폴더 아래의 모든 파일과 폴더(.git 안 포함)를 경로로 모읍니다.
    fn walk(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            out.push(path.display().to_string());
            if path.is_dir() {
                out.extend(walk(&path));
            }
        }
        out
    }

    #[test]
    fn pick_prefers_origin_then_the_only_one_then_asks() {
        let two_with_origin = [remote("origin"), remote("upstream")];
        let only_company = [remote("company")];
        let two_without_origin = [remote("a"), remote("b")];
        assert!(matches!(pick_remote(&[], None), RemotePick::None));
        assert!(
            matches!(pick_remote(&two_with_origin, None), RemotePick::One(r) if r.name == "origin")
        );
        assert!(
            matches!(pick_remote(&only_company, None), RemotePick::One(r) if r.name == "company")
        );
        assert!(
            matches!(pick_remote(&two_without_origin, None), RemotePick::Choose(v) if v.len() == 2)
        );
        assert!(
            matches!(pick_remote(&two_without_origin, Some("b")), RemotePick::One(r) if r.name == "b")
        );
        // origin이 있으면 고른 이름과 상관없이 origin입니다. (설계 7.1: origin이 없을 때만 사용자가 고릅니다)
        assert!(
            matches!(pick_remote(&two_with_origin, Some("nope")), RemotePick::One(r) if r.name == "origin")
        );
        assert!(
            matches!(pick_remote(&two_with_origin, Some("upstream")), RemotePick::One(r) if r.name == "origin")
        );
    }
}
