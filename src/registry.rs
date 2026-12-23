// 프로젝트를 등록할 때 지킬 규칙입니다. 이름, 개인/회사 구분 대조, 겹침을 봅니다.

use crate::config::{IdentityConfig, ProjectConfig};
use crate::model::Scope;
use crate::repo_ref::{RepoRef, parse_remote};

// 이름에 문제가 있으면 그 까닭을 돌려줍니다. 한글과 띄어쓰기는 됩니다.
pub fn name_problem(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        return Some("이름을 입력하세요");
    }
    if name.contains('/') || name.contains(':') {
        return Some("이름에는 `/`와 `:`를 쓸 수 없습니다");
    }
    // 주소 경로(/api/projects/{이름})에서 `.`과 `..`은 접혀 사라집니다.
    if matches!(name.trim(), "." | "..") {
        return Some("이름으로 `.`과 `..`은 쓸 수 없습니다");
    }
    None
}

// 개인 프로젝트로 등록할 수 없는 까닭입니다.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    OwnerNotPersonal { owner: String },
    NoPersonalLogins,
    UnreadableRemote,
}

impl Block {
    pub fn message(&self) -> String {
        match self {
            Block::OwnerNotPersonal { owner } => {
                format!("원격 주소의 주인({owner})이 개인 계정 목록에 없습니다")
            }
            Block::NoPersonalLogins => {
                "개인 계정 목록이 비어 있습니다. 개인 계정을 먼저 적으세요".to_string()
            }
            Block::UnreadableRemote => "원격 주소에서 주인을 읽을 수 없습니다".to_string(),
        }
    }
}

// 개인 계정 목록에 주인이 있는지 봅니다. 대소문자는 가리지 않습니다.
// parse_remote가 주인을 이미 소문자로 돌려줍니다.
pub fn is_personal_owner(owner: &str, identity: &IdentityConfig) -> bool {
    identity
        .personal_github_logins
        .iter()
        .any(|login| login.to_lowercase() == owner)
}

// 개인으로 등록한 프로젝트의 원격 주인이 개인 계정 목록에 없으면 막는 까닭을 돌려줍니다.
// 회사 프로젝트와 원격이 없는 프로젝트는 대조할 것이 없어 None입니다.
pub fn scope_block(project: &ProjectConfig, identity: &IdentityConfig) -> Option<Block> {
    if project.scope != Scope::Personal {
        return None;
    }
    let remote = project.remote.as_deref()?;
    if identity.personal_github_logins.is_empty() {
        return Some(Block::NoPersonalLogins);
    }
    let Some(repo) = parse_remote(remote) else {
        return Some(Block::UnreadableRemote);
    };
    if is_personal_owner(&repo.owner, identity) {
        None
    } else {
        Some(Block::OwnerNotPersonal { owner: repo.owner })
    }
}

// 원격 주소의 주인이 개인 계정 목록에 있는지 봅니다. 주인을 읽을 수 없는 주소(로컬 원격의 "local" 등)는 아닙니다.
pub fn is_personal_remote(url: &str, identity: &IdentityConfig) -> bool {
    parse_remote(url).is_some_and(|repo| is_personal_owner(&repo.owner, identity))
}

// 원격 주소의 주인이 개인 계정 목록에 있을 때만 개인으로 짐작합니다.
pub fn guess_scope(remote: Option<&str>, identity: &IdentityConfig) -> Scope {
    match remote.and_then(parse_remote) {
        Some(repo) if is_personal_owner(&repo.owner, identity) => Scope::Personal,
        _ => Scope::Company,
    }
}

// 화면과 명령에 그대로 보일 등록 거절 까닭입니다.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RegisterError {
    #[error("{0}")]
    BadName(&'static str),
    #[error("같은 이름의 프로젝트가 이미 있습니다")]
    NameTaken,
    #[error("이미 등록한 폴더입니다: {by}")]
    FolderTaken { by: String },
    #[error("같은 저장소의 같은 위치가 이미 등록돼 있습니다: {by}")]
    SameRepo { by: String },
    #[error("{}", .0.message())]
    Blocked(Block),
    #[error("폴더나 원격 주소 가운데 하나는 있어야 합니다")]
    NeedsRemoteOrFolder,
}

// 저장소가 같고 하위 폴더도 같으면 같은 위치입니다. 원격을 읽을 수 없으면 None입니다.
fn place(project: &ProjectConfig) -> Option<(RepoRef, Option<&str>)> {
    let repo = parse_remote(project.remote.as_deref()?)?;
    Some((repo, project.subdir.as_deref()))
}

// 이미 등록한 폴더이거나, 같은 저장소의 같은 위치이면 그 까닭을 돌려줍니다. 폴더를 먼저 봅니다.
// 이름은 보지 않습니다. 이름이 겹쳐도 위치가 겹치는지는 알 수 있어야 해서 따로 뺐습니다.
pub fn place_conflict(
    others: &[ProjectConfig],
    candidate: &ProjectConfig,
) -> Option<RegisterError> {
    if let Some(path) = &candidate.path
        && let Some(other) = others.iter().find(|o| o.path.as_ref() == Some(path))
    {
        return Some(RegisterError::FolderTaken {
            by: other.name.clone(),
        });
    }
    if let Some(mine) = place(candidate)
        && let Some(other) = others.iter().find(|o| place(o).as_ref() == Some(&mine))
    {
        return Some(RegisterError::SameRepo {
            by: other.name.clone(),
        });
    }
    None
}

// 등록하기 전에 규칙을 차례로 봅니다. 수정일 때는 고치는 프로젝트를 뺀 나머지를 others로 넘깁니다.
// 폴더는 적힌 글 그대로 견줍니다. 저장할 때 한 꼴로 맞추는 일은 따로 합니다.
pub fn check_register(
    others: &[ProjectConfig],
    candidate: &ProjectConfig,
    identity: &IdentityConfig,
) -> Result<(), RegisterError> {
    if let Some(msg) = name_problem(&candidate.name) {
        return Err(RegisterError::BadName(msg));
    }
    if others.iter().any(|o| o.name == candidate.name) {
        return Err(RegisterError::NameTaken);
    }
    if candidate.remote.is_none() && candidate.path.is_none() {
        return Err(RegisterError::NeedsRemoteOrFolder);
    }
    if let Some(conflict) = place_conflict(others, candidate) {
        return Err(conflict);
    }
    match scope_block(candidate, identity) {
        Some(block) => Err(RegisterError::Blocked(block)),
        None => Ok(()),
    }
}

// 그 계정을 개인 계정 목록에서 빼면 막히게 되는 개인 프로젝트의 이름을 돌려줍니다. 없으면 None입니다.
pub fn login_in_use(
    projects: &[ProjectConfig],
    identity: &IdentityConfig,
    login: &str,
) -> Option<String> {
    let mut without = identity.clone();
    without
        .personal_github_logins
        .retain(|l| !l.eq_ignore_ascii_case(login));
    projects
        .iter()
        .find(|p| scope_block(p, identity).is_none() && scope_block(p, &without).is_some())
        .map(|p| p.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, scope: Scope, remote: Option<&str>, path: Option<&str>) -> ProjectConfig {
        ProjectConfig {
            name: name.into(),
            scope,
            remote: remote.map(Into::into),
            subdir: None,
            base: None,
            path: path.map(Into::into),
            kind: None,
            deployed: None,
            auto_fix: None,
            handoff: None,
            key: None,
        }
    }

    fn id(logins: &[&str]) -> IdentityConfig {
        IdentityConfig {
            personal_github_logins: logins.iter().map(|l| l.to_string()).collect(),
        }
    }

    #[test]
    fn personal_needs_an_owner_from_the_list() {
        let me = id(&["demo"]);
        assert_eq!(
            scope_block(
                &p(
                    "a",
                    Scope::Personal,
                    Some("git@example.com:demo/a.git"),
                    None
                ),
                &me
            ),
            None
        );
        assert_eq!(
            scope_block(
                &p(
                    "a",
                    Scope::Personal,
                    Some("git@example.com:Demo/a.git"),
                    None
                ),
                &me
            ),
            None
        ); // 대소문자
        assert_eq!(
            scope_block(
                &p(
                    "a",
                    Scope::Personal,
                    Some("git@example.com:acme/a.git"),
                    None
                ),
                &me
            ),
            Some(Block::OwnerNotPersonal {
                owner: "acme".into()
            })
        );
        assert_eq!(
            scope_block(
                &p(
                    "a",
                    Scope::Personal,
                    Some("git@example.com:demo/a.git"),
                    None
                ),
                &id(&[])
            ),
            Some(Block::NoPersonalLogins)
        );
        assert_eq!(
            scope_block(&p("a", Scope::Personal, Some("/srv/git/a.git"), None), &me),
            Some(Block::UnreadableRemote)
        );
    }

    #[test]
    fn company_and_remoteless_projects_are_never_blocked() {
        assert_eq!(
            scope_block(
                &p(
                    "a",
                    Scope::Company,
                    Some("git@example.com:acme/a.git"),
                    None
                ),
                &id(&[])
            ),
            None
        );
        assert_eq!(
            scope_block(&p("a", Scope::Personal, None, Some("~/code/a")), &id(&[])),
            None
        );
    }

    #[test]
    fn guess_is_personal_only_for_a_listed_owner() {
        let me = id(&["demo"]);
        assert_eq!(
            guess_scope(Some("https://example.com/demo/a"), &me),
            Scope::Personal
        );
        assert_eq!(
            guess_scope(Some("https://example.com/acme/a"), &me),
            Scope::Company
        );
        assert_eq!(guess_scope(None, &me), Scope::Company);
    }

    #[test]
    fn names_reject_separators_and_emptiness_but_take_korean_and_spaces() {
        assert!(name_problem("").is_some() && name_problem("  ").is_some());
        assert!(name_problem("a/b").is_some() && name_problem("a:b").is_some());
        assert_eq!(name_problem("데모 블로그"), None);
    }

    // `.`과 `..`은 주소 경로(/api/projects/{이름})에서 접혀 사라지므로 이름으로 쓸 수 없습니다. 점이 든 다른 이름은 됩니다.
    #[test]
    fn names_reject_dot_and_dot_dot() {
        for name in [".", "..", " .. "] {
            assert_eq!(
                name_problem(name),
                Some("이름으로 `.`과 `..`은 쓸 수 없습니다"),
                "{name:?}"
            );
        }
        assert_eq!(name_problem("..."), None);
        assert_eq!(name_problem(".dotfiles"), None);
        assert_eq!(name_problem("demo.app"), None);
    }

    #[test]
    fn register_refuses_taken_name_taken_folder_and_the_same_repo_twice() {
        let me = id(&["demo"]);
        let mut blog = p(
            "blog",
            Scope::Personal,
            Some("git@example.com:demo/mono.git"),
            Some("~/code/mono/blog"),
        );
        blog.subdir = Some("blog".into());
        let others = vec![blog.clone()];
        assert_eq!(
            check_register(&others, &p("blog", Scope::Company, None, Some("~/x")), &me),
            Err(RegisterError::NameTaken)
        );
        assert_eq!(
            check_register(&others, &p("Blog", Scope::Company, None, Some("~/x")), &me),
            Ok(())
        ); // 글자 그대로 견준다
        assert!(matches!(
            check_register(
                &others,
                &p("b2", Scope::Company, None, Some("~/code/mono/blog")),
                &me
            ),
            Err(RegisterError::FolderTaken { .. })
        ));
        let mut copy = p(
            "b3",
            Scope::Personal,
            Some("https://example.com/demo/mono"),
            Some("~/copy/blog"),
        );
        copy.subdir = Some("blog".into());
        assert!(matches!(
            check_register(&others, &copy, &me),
            Err(RegisterError::SameRepo { .. })
        ));
        let mut sibling = copy.clone();
        sibling.subdir = Some("admin".into());
        sibling.path = Some("~/code/mono/admin".into());
        assert_eq!(check_register(&others, &sibling, &me), Ok(())); // 같은 저장소의 다른 하위 폴더
    }

    #[test]
    fn place_conflict_ignores_the_name() {
        let blog = p(
            "blog",
            Scope::Personal,
            Some("git@example.com:demo/blog.git"),
            Some("~/code/blog"),
        );
        let others = vec![blog];
        // 이름이 같아도 위치가 겹치면 그 까닭을 돌려준다
        let copy = p(
            "blog",
            Scope::Personal,
            Some("https://example.com/demo/blog"),
            Some("~/copy/blog"),
        );
        assert_eq!(
            place_conflict(&others, &copy),
            Some(RegisterError::SameRepo { by: "blog".into() })
        );
        assert_eq!(
            check_register(&others, &copy, &id(&["demo"])),
            Err(RegisterError::NameTaken)
        );
        let same_folder = p("blog", Scope::Company, None, Some("~/code/blog"));
        assert_eq!(
            place_conflict(&others, &same_folder),
            Some(RegisterError::FolderTaken { by: "blog".into() })
        );
        let elsewhere = p("blog", Scope::Company, None, Some("~/x"));
        assert_eq!(place_conflict(&others, &elsewhere), None);
    }

    #[test]
    fn register_needs_a_remote_or_a_folder_and_passes_the_scope_guard() {
        let me = id(&["demo"]);
        assert_eq!(
            check_register(&[], &p("a", Scope::Company, None, None), &me),
            Err(RegisterError::NeedsRemoteOrFolder)
        );
        assert!(matches!(
            check_register(
                &[],
                &p(
                    "a",
                    Scope::Personal,
                    Some("git@example.com:acme/a.git"),
                    None
                ),
                &me
            ),
            Err(RegisterError::Blocked(_))
        ));
    }

    #[test]
    fn a_login_is_in_use_while_a_personal_project_depends_on_it() {
        let projects = vec![p(
            "a",
            Scope::Personal,
            Some("git@example.com:demo/a.git"),
            None,
        )];
        assert_eq!(
            login_in_use(&projects, &id(&["demo", "other"]), "demo"),
            Some("a".into())
        );
        assert_eq!(
            login_in_use(&projects, &id(&["demo", "other"]), "other"),
            None
        );
    }
}
