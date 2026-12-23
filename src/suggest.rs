// 훑을 폴더 아래에서 프로젝트로 등록할 만한 폴더를 추립니다. 폴더 이름, 로컬 git 설정과 추적하는 파일 목록,
// 매니페스트 파일만 읽습니다. 네트워크도, 쓰기도 없습니다.
// 위쪽 저장소가 추적하지 않는 폴더는 저장소가 아닌 폴더로 봅니다. (folder::inspect_folder, 원격 없음이라 회사로 짐작)

use std::path::Path;

use serde::Serialize;

use crate::config::{Config, IdentityConfig, ItemKind, ProjectConfig};
use crate::discover::discover_projects;
use crate::folder::{FolderRemote, RemotePick, inspect_folder, pick_remote};
use crate::model::Scope;
use crate::paths::{FolderKey, collapse_home_with, expand_tilde_with};
use crate::registry::{guess_scope, place_conflict};
use crate::repo_ref::parse_remote;

// 등록할 만한 폴더 하나입니다. 경로는 `~/…` 꼴입니다. (`project suggest --json`은 이 모양을 camelCase로 냅니다)
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub name: String,
    pub path: String,
    pub remote: Option<String>,
    // 사용자가 원격을 골라야 할 때만 채웁니다.
    pub remote_choices: Vec<FolderRemote>,
    pub subdir: Option<String>,
    pub stack: Vec<String>,
    pub guessed_scope: Scope,
    // 같은 저장소를 등록한 프로젝트의 이름입니다. 하위 폴더가 달라도 적습니다.
    pub same_repo_as: Option<String>,
    // 이미 등록한 폴더이거나 같은 저장소의 같은 위치일 때의 까닭입니다. 구분 대조는 여기 담지 않습니다.
    pub cannot_register: Option<String>,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestions {
    // 훑을 폴더 순서대로, 그 안에서는 이름 순입니다. 숨긴 것도 hidden: true로 넣습니다.
    pub candidates: Vec<Candidate>,
    // 찾을 수 없었던 훑을 폴더입니다. 적힌 그대로입니다.
    pub missing_roots: Vec<String>,
}

// 이 장비의 도구(Config::is_local_item)로 등록한 폴더들입니다. 적힌 그대로입니다. (suggest의 tools로 넘깁니다)
// 다른 장비의 도구에 적힌 폴더는 그 장비의 것이라 이 장비의 프로젝트 후보를 가리지 않습니다.
pub fn tool_folders(cfg: &Config) -> Vec<String> {
    cfg.items
        .iter()
        .filter(|item| item.kind == ItemKind::Tool && cfg.is_local_item(item))
        .filter_map(|item| item.path.clone())
        .collect()
}

// tools는 도구로 등록한 폴더들입니다. 그 폴더는 프로젝트 후보에서 뺍니다. (한 폴더는 프로젝트나 도구 하나로만)
pub fn suggest(
    roots: &[String],
    hidden: &[String],
    registered: &[ProjectConfig],
    tools: &[String],
    identity: &IdentityConfig,
    home: &Path,
) -> Suggestions {
    // 폴더는 등록과 같은 규칙(paths::FolderKey)으로 견줍니다. 적힌 꼴이 달라도(`~/…`와 절대 경로, `..`, 겹친 `/`,
    // 링크를 지나는 경로) 같은 폴더면 같습니다.
    let hidden: Vec<FolderKey> = hidden
        .iter()
        .filter_map(|h| FolderKey::stored(h, home))
        .collect();
    let taken: Vec<FolderKey> = registered
        .iter()
        .filter_map(|p| p.path.as_deref())
        .chain(tools.iter().map(String::as_str))
        .filter_map(|path| FolderKey::stored(path, home))
        .collect();

    let mut candidates = Vec::new();
    let mut missing_roots = Vec::new();
    for root in roots {
        let Ok(dirs) = discover_projects(&expand_tilde_with(root, home)) else {
            missing_roots.push(root.clone());
            continue;
        };
        for dir in dirs {
            let path = collapse_home_with(&dir.abs_path.to_string_lossy(), home);
            let here = FolderKey::new(&dir.abs_path);
            if taken.iter().any(|t| t.same(&here)) {
                continue;
            }
            // 살필 수 없는 폴더는 건너뜁니다.
            let Ok(info) = inspect_folder(&dir.abs_path) else {
                continue;
            };
            if !info.is_git && info.stack.is_empty() {
                continue;
            }
            let (remote, remote_choices) = match pick_remote(&info.remotes, None) {
                RemotePick::One(r) => (Some(r.url), Vec::new()),
                RemotePick::Choose(v) => (None, v),
                RemotePick::None => (None, Vec::new()),
            };
            let guessed_scope = guess_scope(remote.as_deref(), identity);
            let same_repo_as = remote
                .as_deref()
                .and_then(parse_remote)
                .and_then(|mine| {
                    registered.iter().find(|o| {
                        o.remote.as_deref().and_then(parse_remote).as_ref() == Some(&mine)
                    })
                })
                .map(|o| o.name.clone());
            let as_project = ProjectConfig {
                name: dir.name.clone(),
                scope: guessed_scope,
                remote: remote.clone(),
                subdir: info.subdir.clone(),
                base: None,
                path: Some(path.clone()),
                kind: None,
                deployed: None,
                auto_fix: None,
                handoff: None,
                key: None,
            };
            candidates.push(Candidate {
                hidden: hidden.iter().any(|h| h.same(&here)),
                cannot_register: place_conflict(registered, &as_project).map(|e| e.to_string()),
                name: dir.name,
                path,
                remote,
                remote_choices,
                subdir: info.subdir,
                stack: info.stack,
                guessed_scope,
                same_repo_as,
            });
        }
    }
    Suggestions {
        candidates,
        missing_roots,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, DeviceEntry, IdentityConfig, ItemConfig, ItemKind, ProjectConfig};
    use crate::model::{DeviceKind, Scope};
    use crate::testutil::{commit_file, git_cmd};
    use std::path::Path;

    fn id(logins: &[&str]) -> IdentityConfig {
        IdentityConfig {
            personal_github_logins: logins.iter().map(|l| l.to_string()).collect(),
        }
    }

    // 홈 아래에 폴더를 만듭니다.
    fn mkdir(home: &Path, rel: &str) {
        std::fs::create_dir_all(home.join(rel)).unwrap();
    }

    // 홈 아래 폴더를 저장소로 만들고 원격을 단다.
    fn repo(home: &Path, rel: &str, remotes: &[(&str, &str)]) {
        mkdir(home, rel);
        git_cmd(&home.join(rel), &["init", "-q"]);
        for (name, url) in remotes {
            git_cmd(&home.join(rel), &["remote", "add", name, url]);
        }
    }

    fn registered(
        name: &str,
        remote: Option<&str>,
        subdir: Option<&str>,
        path: &str,
    ) -> ProjectConfig {
        ProjectConfig {
            name: name.into(),
            scope: Scope::Personal,
            remote: remote.map(Into::into),
            subdir: subdir.map(Into::into),
            base: None,
            path: Some(path.into()),
            kind: None,
            deployed: None,
            auto_fix: None,
            handoff: None,
            key: None,
        }
    }

    fn names(s: &Suggestions) -> Vec<&str> {
        s.candidates.iter().map(|c| c.name.as_str()).collect()
    }

    fn by_name<'a>(s: &'a Suggestions, name: &str) -> &'a Candidate {
        s.candidates
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("{name} 후보가 없습니다: {:?}", names(s)))
    }

    fn by_path<'a>(s: &'a Suggestions, path: &str) -> Option<&'a Candidate> {
        s.candidates.iter().find(|c| c.path == path)
    }

    // 훑을 폴더 code 아래에 여러 종류의 폴더를 둔 홈입니다.
    fn home_with_code() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(
            h,
            "code/blog",
            &[("origin", "git@example.com:demo/blog.git")],
        );
        repo(
            h,
            "code/acme-lib",
            &[("origin", "git@example.com:acme/acme-lib.git")],
        );
        repo(
            h,
            "code/two-remotes",
            &[
                ("up", "https://example.com/acme/up.git"),
                ("down", "https://example.com/acme/down.git"),
            ],
        );
        mkdir(h, "code/notes");
        std::fs::write(
            h.join("code/notes/package.json"),
            r#"{"dependencies":{"next":"15.0.0"}}"#,
        )
        .unwrap();
        mkdir(h, "code/photos");
        mkdir(h, "code/.hidden");
        mkdir(h, "code/_tmp");
        t
    }

    #[test]
    fn only_repositories_and_known_stacks_are_candidates() {
        let t = home_with_code();
        let s = suggest(&["~/code".into()], &[], &[], &[], &id(&["demo"]), t.path());
        assert_eq!(names(&s), ["acme-lib", "blog", "notes", "two-remotes"]);
    }

    #[test]
    fn candidates_carry_folder_remote_stack_and_a_guessed_scope() {
        let t = home_with_code();
        let s = suggest(&["~/code".into()], &[], &[], &[], &id(&["demo"]), t.path());
        let blog = by_name(&s, "blog");
        assert_eq!(blog.path, "~/code/blog");
        assert_eq!(
            blog.remote.as_deref(),
            Some("git@example.com:demo/blog.git")
        );
        assert_eq!(blog.guessed_scope, Scope::Personal);
        let notes = by_name(&s, "notes");
        assert_eq!(notes.guessed_scope, Scope::Company); // 원격이 없으면 회사
        assert!(!notes.stack.is_empty());
        assert_eq!(by_name(&s, "acme-lib").guessed_scope, Scope::Company); // 주인이 목록에 없음
    }

    #[test]
    fn registered_folders_drop_out_and_the_same_repo_elsewhere_is_marked() {
        let t = home_with_code();
        repo(
            t.path(),
            "copy/blog",
            &[("origin", "git@example.com:demo/blog.git")],
        );
        let blog = registered(
            "blog",
            Some("git@example.com:demo/blog.git"),
            None,
            "~/code/blog",
        );
        let s = suggest(
            &["~/code".into(), "~/copy".into()],
            &[],
            &[blog],
            &[],
            &id(&["demo"]),
            t.path(),
        );
        assert!(by_path(&s, "~/code/blog").is_none());
        let copy = by_path(&s, "~/copy/blog").unwrap();
        assert_eq!(copy.same_repo_as.as_deref(), Some("blog"));
        assert!(copy.cannot_register.is_some());
    }

    #[test]
    fn siblings_inside_one_repository_stay_selectable() {
        let t = tempfile::tempdir().unwrap();
        repo(
            t.path(),
            "mono",
            &[("origin", "git@example.com:demo/mono.git")],
        );
        mkdir(t.path(), "mono/blog");
        mkdir(t.path(), "mono/admin");
        let mono = t.path().join("mono");
        commit_file(&mono, "blog/a.txt", "1");
        commit_file(&mono, "admin/a.txt", "1");
        let blog = registered(
            "blog",
            Some("git@example.com:demo/mono.git"),
            Some("blog"),
            "~/mono/blog",
        );
        let s = suggest(
            &["~/mono".into()],
            &[],
            &[blog],
            &[],
            &id(&["demo"]),
            t.path(),
        );
        let admin = by_name(&s, "admin");
        assert_eq!(admin.subdir.as_deref(), Some("admin"));
        assert_eq!(admin.same_repo_as.as_deref(), Some("blog"));
        assert_eq!(admin.cannot_register, None);
    }

    // 홈이 저장소(dotfiles, 모든 파일을 무시)이고 그 아래에 저장소가 아닌 회사 폴더가 있습니다.
    // 그 폴더는 dotfiles의 원격을 받지 않으므로 원격 없음, 회사로 짐작합니다. (모르면 회사)
    #[test]
    fn a_folder_under_a_dotfiles_home_does_not_take_its_remote() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        git_cmd(h, &["init", "-q"]);
        git_cmd(
            h,
            &[
                "remote",
                "add",
                "origin",
                "git@example.com:demo/dotfiles.git",
            ],
        );
        std::fs::write(h.join(".gitignore"), "*\n").unwrap();
        mkdir(h, "work/acme-tool");
        std::fs::write(
            h.join("work/acme-tool/package.json"),
            r#"{"dependencies":{"next":"15.0.0"}}"#,
        )
        .unwrap();
        let s = suggest(&["~/work".into()], &[], &[], &[], &id(&["demo"]), h);
        let tool = by_name(&s, "acme-tool");
        assert_eq!(tool.remote, None);
        assert!(tool.remote_choices.is_empty());
        assert_eq!(tool.subdir, None);
        assert_eq!(tool.guessed_scope, Scope::Company);
    }

    #[test]
    fn hidden_candidates_are_flagged_not_removed() {
        let t = home_with_code();
        let s = suggest(
            &["~/code".into()],
            &["~/code/notes".into()],
            &[],
            &[],
            &id(&[]),
            t.path(),
        );
        assert!(by_name(&s, "notes").hidden && !by_name(&s, "blog").hidden);

        // 숨긴 폴더를 `..`나 겹친 `/`, 링크를 지나는 경로로 적어도 같은 폴더입니다.
        std::os::unix::fs::symlink(t.path().join("code"), t.path().join("code-link")).unwrap();
        let s = suggest(
            &["~/code".into()],
            &["~/code/nope/..//notes".into(), "~/code-link/blog".into()],
            &[],
            &[],
            &id(&[]),
            t.path(),
        );
        assert!(by_name(&s, "notes").hidden && by_name(&s, "blog").hidden);
        assert!(!by_name(&s, "acme-lib").hidden);
    }

    #[test]
    fn a_folder_with_remotes_but_no_origin_asks_which_one() {
        let t = home_with_code();
        let s = suggest(&["~/code".into()], &[], &[], &[], &id(&[]), t.path());
        let c = by_name(&s, "two-remotes");
        assert_eq!(c.remote, None);
        assert_eq!(c.remote_choices.len(), 2);
        assert_eq!(c.guessed_scope, Scope::Company);
    }

    #[test]
    fn tool_folders_are_not_project_candidates() {
        let t = home_with_code();
        // 도구로 등록한 폴더는 `~/…` 꼴로 적었든 절대 경로로 적었든 프로젝트 후보에서 빠집니다.
        let tool = |name: &str, path: &str| ItemConfig {
            path: Some(path.to_string()),
            ..ItemConfig::new(ItemKind::Tool, name)
        };
        let items = [
            tool("blog", "~/code/blog"),
            tool("notes", t.path().join("code/notes").to_str().unwrap()),
            // 도구가 아닌 항목은 폴더가 없습니다.
            ItemConfig::new(ItemKind::Program, "two-remotes"),
        ];
        let tools = tool_folders(&Config {
            items: items.to_vec(),
            ..Config::default()
        });
        assert_eq!(tools.len(), 2);
        let s = suggest(&["~/code".into()], &[], &[], &tools, &id(&[]), t.path());
        assert_eq!(names(&s), ["acme-lib", "two-remotes"]);

        // `..`나 겹친 `/`로 손으로 적은 도구 폴더와 링크를 지나는 프로젝트 폴더도 같은 폴더로 보고 뺍니다.
        std::os::unix::fs::symlink(t.path().join("code"), t.path().join("code-link")).unwrap();
        let tools = ["~/code/nope/..//blog".to_string()];
        let notes = registered("notes", None, None, "~/code-link/notes");
        let s = suggest(
            &["~/code".into()],
            &[],
            &[notes],
            &tools,
            &id(&[]),
            t.path(),
        );
        assert_eq!(names(&s), ["acme-lib", "two-remotes"]);
    }

    // 다른 장비의 도구가 적은 폴더는 그 장비의 것이라 이 장비의 프로젝트 후보를 가리지 않습니다.
    // 이 장비의 도구가 적은 폴더는 지금처럼 빠집니다.
    #[test]
    fn a_tool_folder_of_another_device_stays_a_project_candidate() {
        let t = home_with_code();
        let device = |name: &str| DeviceEntry {
            name: name.to_string(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: None,
        };
        let tool = |name: &str, path: &str| ItemConfig {
            path: Some(path.to_string()),
            ..ItemConfig::new(ItemKind::Tool, name)
        };
        let cfg = Config {
            devices: vec![device("demo-mac"), device("demo-mini")],
            this_device: Some("demo-mac".to_string()),
            items: vec![
                ItemConfig {
                    device: Some("demo-mini".to_string()),
                    ..tool("blog", "~/code/blog")
                },
                tool("notes", "~/code/notes"),
            ],
            ..Config::default()
        };
        let tools = tool_folders(&cfg);
        assert_eq!(tools, ["~/code/notes"]);
        let s = suggest(&["~/code".into()], &[], &[], &tools, &id(&[]), t.path());
        assert_eq!(names(&s), ["acme-lib", "blog", "two-remotes"]);
    }

    #[test]
    fn a_missing_root_is_reported_and_the_rest_still_listed() {
        let t = home_with_code();
        let s = suggest(
            &["~/gone".into(), "~/code".into()],
            &[],
            &[],
            &[],
            &id(&[]),
            t.path(),
        );
        assert_eq!(s.missing_roots, ["~/gone"]);
        assert!(!s.candidates.is_empty());
    }
}
