// 어느 프로젝트에도 잇지 못한 묶음에서 "등록하지 않은 것"의 줄을 만듭니다.

use crate::config::{IdentityConfig, ProjectConfig};
use crate::deploy::link::Leftover;
use crate::deploy::{Ident, StackKey, ident, name_order, repo_of, stack_key};
use crate::reach::deploy::{ContainerRead, DeployRead, RepoState};
use crate::registry::is_personal_owner;
use crate::repo_ref::{RepoRef, parse_remote};
use crate::report::{DeployedContainer, UnreadReason, UnregisteredDeploy};

// 여럿이 걸리면 적는 차례입니다.
const ORDER: [UnreadReason; 5] = [
    UnreadReason::NoGit,
    UnreadReason::Unsafe,
    UnreadReason::Failed,
    UnreadReason::Timeout,
    UnreadReason::Dropped,
];

// 묶음에서 읽지 못한 것의 까닭입니다. 컨테이너마다 폴더 기록의 끝과 partial을 보고 여럿이면 ORDER의 차례로
// 처음 것 하나입니다. 걸린 컨테이너도 묶음의 컨테이너로 봅니다. 다 읽은 묶음은 None입니다.
pub fn unread_reason(members: &[usize], read: &DeployRead) -> Option<UnreadReason> {
    let mut found: Vec<UnreadReason> = Vec::new();
    for c in members
        .iter()
        .filter_map(|&index| read.containers.get(index))
    {
        found.extend(repo_of(c, read).and_then(|repo| folder_reason(repo.state)));
        if c.partial {
            found.push(UnreadReason::Dropped);
        }
    }
    ORDER.into_iter().find(|reason| found.contains(reason))
}

// 폴더 기록의 끝이 뚜렷하지 않으면 그 까닭입니다. 걸음의 시간이 다 되어 읽지 않은 폴더는 시간을 넘긴 것과 같습니다.
fn folder_reason(state: RepoState) -> Option<UnreadReason> {
    match state {
        RepoState::NoGit => Some(UnreadReason::NoGit),
        RepoState::Unsafe => Some(UnreadReason::Unsafe),
        RepoState::Failed => Some(UnreadReason::Failed),
        RepoState::Timeout | RepoState::Skipped => Some(UnreadReason::Timeout),
        RepoState::Read | RepoState::NotRepo | RepoState::NoDir => None,
    }
}

// 가르지 못한 묶음의 수입니다. 이어진 묶음의 조각(걸린 컨테이너만 남은 것)은 세지 않습니다.
// 거르개에 대기 전의 목록을 받습니다. 가린 묶음도 다 읽지 못했으면 셉니다.
pub fn count_unsorted(leftover: &[Leftover], read: &DeployRead) -> u32 {
    let count = leftover
        .iter()
        .filter(|stack| is_unsorted(stack, read))
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

// 남은 묶음 하나가 가르지 못한 묶음인가입니다. 이어진 묶음의 조각이 아니고 다 읽지 못한 묶음입니다.
// 세는 쪽과 거르개에 건넬 표시를 짓는 쪽이 이 한 곳을 씁니다.
pub fn is_unsorted(stack: &Leftover, read: &DeployRead) -> bool {
    !stack.of_linked_stack && unread_reason(&stack.members, read).is_some()
}

// 컨테이너 하나의 줄입니다. 프로젝트의 줄과 등록하지 않은 것의 줄이 함께 씁니다. 종료 코드가 i32에 들지 않으면
// 잘라 넣지 않고 None입니다. commit은 부르는 쪽이 정합니다(등록하지 않은 것의 줄에서는 None).
pub fn container_row(c: &ContainerRead, commit: Option<String>) -> DeployedContainer {
    DeployedContainer {
        name: c.name.clone(),
        service: c.compose_service.clone(),
        image: c.image.clone(),
        status: c.status,
        health: c.health,
        restarts: Some(c.restarts),
        exit_code: i32::try_from(c.exit_code).ok(),
        commit,
    }
}

// 등록하지 않은 것의 줄에 적을 호스트입니다. 고른 저장소를 낸 열쇠(소스 라벨과 폴더의 원격. 아래 폴더인지는
// 가리지 않습니다)가 모두 github.com이거나(ASCII 대소문자를 가리지 않습니다), 열쇠 없이 ghcr.io 이미지 이름에서만
// 읽었을 때 github.com입니다. 다른 호스트의 열쇠가 하나라도 있으면 None입니다. 서버가 답한 글로 호스트를 만들지 않습니다.
fn repo_host(repo: &RepoRef, idents: &[Ident]) -> Option<String> {
    let keys: Vec<_> = idents
        .iter()
        .flat_map(|id| [id.src.as_ref(), id.dir.as_ref()])
        .flatten()
        .filter(|key| key.repo == *repo)
        .collect();
    let github = if keys.is_empty() {
        idents.iter().any(|id| id.img.as_ref() == Some(repo))
    } else {
        keys.iter()
            .all(|key| key.host.eq_ignore_ascii_case("github.com"))
    };
    github.then(|| "github.com".to_string())
}

// 거르개를 지난 남은 묶음마다 "등록하지 않은 것"의 줄 하나를 만듭니다. 줄은 이름 순이고(ASCII 대소문자를 가리지 않고,
// 같으면 글자 순) 이름이 글자까지 같으면 compose 묶음의 줄이 먼저입니다. others는 구분이 서버와 같고 막히지 않았으며
// 이 서버에 떠 있다고 적지 않은 등록 프로젝트이고 설정 순서입니다.
pub fn unregistered_rows(
    leftover: &[Leftover],
    read: &DeployRead,
    others: &[&ProjectConfig],
    identity: &IdentityConfig,
) -> Vec<UnregisteredDeploy> {
    let mut rows: Vec<UnregisteredDeploy> = leftover
        .iter()
        .filter_map(|stack| row_of(stack, read, others, identity))
        .collect();
    rows.sort_by(|a, b| name_order(&a.name, &b.name).then_with(|| b.compose.cmp(&a.compose)));
    rows
}

// 묶음 하나의 줄입니다. 컨테이너가 없는 묶음은 줄을 만들지 않습니다.
fn row_of(
    stack: &Leftover,
    read: &DeployRead,
    others: &[&ProjectConfig],
    identity: &IdentityConfig,
) -> Option<UnregisteredDeploy> {
    let &head = stack.members.first()?;
    let (name, compose) = match stack_key(read, head) {
        StackKey::Compose(name) => (name.to_string(), true),
        StackKey::Lone(index) => (read.containers[index].name.clone(), false),
    };
    let mut members: Vec<&ContainerRead> = stack
        .members
        .iter()
        .map(|&index| &read.containers[index])
        .collect();
    members.sort_by(|a, b| name_order(&a.name, &b.name));
    let idents: Vec<Ident> = members.iter().map(|c| ident(c, read)).collect();
    let picked = pick_repo(&members, &idents, read, others, identity);
    let same_repo_as = match &picked {
        Some((repo, _)) => others
            .iter()
            .filter(|project| holds_repo(project, repo))
            .map(|project| project.name.clone())
            .collect(),
        None => Vec::new(),
    };
    Some(UnregisteredDeploy {
        name,
        compose,
        repo: picked
            .as_ref()
            .map(|(repo, _)| format!("{}/{}", repo.owner, repo.name)),
        repo_from_parent: picked.as_ref().is_some_and(|(_, parent)| *parent),
        repo_host: picked
            .as_ref()
            .and_then(|(repo, _)| repo_host(repo, &idents)),
        same_repo_as,
        unread: unread_reason(&stack.members, read),
        containers: members.iter().map(|c| container_row(c, None)).collect(),
    })
}

// 줄에 적을 저장소와, 그것을 저장소의 아래 폴더인 폴더의 원격에서 읽었는지입니다. 컨테이너를 이름 순으로, 그 안에서
// 소스 라벨 → 이미지 이름 → 폴더의 원격(저장소의 맨 위 폴더만) 차례로 모아 주인이 개인 계정인 것만 남기고, 등록한
// 프로젝트와 같은 저장소가 있으면 그것, 없으면 첫째입니다. 하나도 없으면 아래 폴더인 폴더를 경로의 글자 순으로 보아
// 원격이 등록한 프로젝트의 저장소와 같은 첫째를 씁니다.
fn pick_repo(
    members: &[&ContainerRead],
    idents: &[Ident],
    read: &DeployRead,
    others: &[&ProjectConfig],
    identity: &IdentityConfig,
) -> Option<(RepoRef, bool)> {
    let mut personal: Vec<&RepoRef> = Vec::new();
    for (c, id) in members.iter().zip(idents) {
        let top = repo_of(c, read).is_some_and(|folder| !folder.sub);
        let dir = id.dir.as_ref().filter(|_| top).map(|key| &key.repo);
        let said = [id.src.as_ref().map(|key| &key.repo), id.img.as_ref(), dir];
        personal.extend(
            said.into_iter()
                .flatten()
                .filter(|repo| is_personal_owner(&repo.owner, identity)),
        );
    }
    if let Some(repo) = personal.iter().find(|repo| registered(others, repo)) {
        return Some((RepoRef::clone(repo), false));
    }
    if let Some(repo) = personal.first() {
        return Some((RepoRef::clone(repo), false));
    }
    let mut parents: Vec<(&str, &RepoRef)> = members
        .iter()
        .zip(idents)
        .filter_map(|(c, id)| {
            let folder = repo_of(c, read)?;
            let key = id.dir.as_ref()?;
            folder
                .sub
                .then_some((folder.working_dir.as_str(), &key.repo))
        })
        .collect();
    parents.sort_by_key(|(path, _)| *path);
    parents
        .into_iter()
        .find(|(_, repo)| registered(others, repo))
        .map(|(_, repo)| (repo.clone(), true))
}

// 등록한 프로젝트 가운데 원격이 그 저장소인 것이 있습니다.
fn registered(others: &[&ProjectConfig], repo: &RepoRef) -> bool {
    others.iter().any(|project| holds_repo(project, repo))
}

// 프로젝트의 원격이 그 저장소입니다. 원격이 없거나 읽지 못하면 아닙니다.
fn holds_repo(project: &ProjectConfig, repo: &RepoRef) -> bool {
    project.remote.as_deref().and_then(parse_remote).as_ref() == Some(repo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy::link::link;
    use crate::deploy::testkit::{
        answer, caught_by_name, ctr, folder, key, logins, nobody, project,
    };
    use crate::reach::deploy::SeenRemote;
    use crate::repo_key::{image_repo, parse_key};
    use crate::report::{ContainerHealth, ContainerStatus};

    #[test]
    fn unread_reason_follows_the_table_order() {
        let read = answer(
            vec![
                ctr("demo-a").in_dir("/srv/demo-a"),
                ctr("demo-b").in_dir("/srv/demo-b"),
                ctr("demo-c").in_dir("/srv/demo-c"),
                ctr("demo-d").in_dir("/srv/demo-d"),
                ctr("demo-e").in_dir("/srv/demo-e"),
                ctr("demo-f").dropped(),
                ctr("demo-g").in_dir("/srv/demo-d").dropped(),
            ],
            vec![
                folder("/srv/demo-a").ended(RepoState::NoGit),
                folder("/srv/demo-b").ended(RepoState::Unsafe),
                folder("/srv/demo-c").ended(RepoState::Failed),
                folder("/srv/demo-d").ended(RepoState::Timeout),
                folder("/srv/demo-e").ended(RepoState::Skipped),
            ],
        );
        let cases: [(&[usize], UnreadReason); 8] = [
            (&[0, 1, 2, 3, 4, 5], UnreadReason::NoGit),
            (&[5, 4, 3, 2, 1, 0], UnreadReason::NoGit),
            (&[1, 2, 3, 4, 5], UnreadReason::Unsafe),
            (&[2, 3, 4, 5], UnreadReason::Failed),
            (&[3, 5], UnreadReason::Timeout),
            (&[4, 5], UnreadReason::Timeout),
            (&[5], UnreadReason::Dropped),
            (&[6], UnreadReason::Timeout),
        ];
        for (members, reason) in cases {
            assert_eq!(unread_reason(members, &read), Some(reason), "{members:?}");
        }
    }

    #[test]
    fn a_fully_read_stack_has_no_unread_reason() {
        let read = answer(
            vec![
                ctr("demo-a").with_source(SeenRemote::Unreadable),
                ctr("demo-b").in_dir("/srv/demo-b"),
                ctr("demo-c").in_dir("/srv/demo-c"),
                ctr("demo-d").in_dir("/srv/demo-d"),
                ctr("demo-e").in_dir("/srv/demo-e"),
                ctr("demo-z").in_dir("/srv/demo-z"),
            ],
            vec![
                folder("/srv/demo-b").with_remote(SeenRemote::Unreadable),
                folder("/srv/demo-c").ended(RepoState::NotRepo),
                folder("/srv/demo-d").ended(RepoState::NoDir),
                folder("/srv/demo-e").under_parent(),
                folder("/srv/demo-z").ended(RepoState::Timeout),
            ],
        );
        // 열쇠로 줄이지 못한 라벨과 원격은 까닭이 아닙니다. 조각 밖의 컨테이너는 보지 않습니다.
        assert_eq!(unread_reason(&[0, 1, 2, 3, 4], &read), None);
        assert_eq!(unread_reason(&[], &read), None);
        // 조각 밖에 둔 컨테이너는 넣으면 까닭이 나오는 자료입니다.
        assert_eq!(unread_reason(&[5], &read), Some(UnreadReason::Timeout));
    }

    // 폴더를 읽었는가를 RepoState::definite와 folder_reason이 따로 정하므로, 모든 끝에서 둘이 맞는지 봅니다.
    #[test]
    fn folder_reason_is_none_exactly_for_a_definite_state() {
        // 끝마다 다음 끝을 적은 match입니다. 끝을 하나 더하면 이 match가 컴파일되지 않아 목록에 빠뜨릴 수 없습니다.
        let next = |state: RepoState| match state {
            RepoState::Read => Some(RepoState::NotRepo),
            RepoState::NotRepo => Some(RepoState::NoDir),
            RepoState::NoDir => Some(RepoState::NoGit),
            RepoState::NoGit => Some(RepoState::Unsafe),
            RepoState::Unsafe => Some(RepoState::Failed),
            RepoState::Failed => Some(RepoState::Timeout),
            RepoState::Timeout => Some(RepoState::Skipped),
            RepoState::Skipped => None,
        };
        let states: Vec<RepoState> =
            std::iter::successors(Some(RepoState::Read), |&s| next(s)).collect();
        assert_eq!(states.len(), 8);
        for state in states {
            assert_eq!(
                folder_reason(state).is_none(),
                state.definite(),
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_leftover_stack_with_a_timed_out_folder_is_unsorted() {
        let read = answer(
            vec![
                ctr("demo-photos-web-1")
                    .in_stack("demo-photos")
                    .in_dir("/srv/demo-photos"),
                ctr("demo-proxy").with_image("demo-proxy:2"),
            ],
            vec![
                folder("/srv/demo-photos")
                    .with_remote(SeenRemote::Unreadable)
                    .ended(RepoState::Timeout),
            ],
        );
        let linked = link(&[], &read, &nobody(&read));
        assert_eq!(
            linked.leftover,
            vec![
                Leftover {
                    members: vec![0],
                    of_linked_stack: false,
                },
                Leftover {
                    members: vec![1],
                    of_linked_stack: false,
                },
            ]
        );
        assert_eq!(
            unread_reason(&linked.leftover[0].members, &read),
            Some(UnreadReason::Timeout)
        );
        assert_eq!(unread_reason(&linked.leftover[1].members, &read), None);
        assert_eq!(count_unsorted(&linked.leftover, &read), 1);
    }

    #[test]
    fn nothing_left_means_zero_unsorted() {
        // 읽은 컨테이너가 없습니다.
        let empty = answer(vec![], vec![]);
        let linked = link(&[], &empty, &nobody(&empty));
        assert!(linked.leftover.is_empty());
        assert_eq!(count_unsorted(&linked.leftover, &empty), 0);

        // 다 읽지 못한 컨테이너가 이어진 줄에만 있습니다.
        let blog = project("demo-blog", Some("https://github.com/demo/demo-blog.git"));
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image("ghcr.io/demo/demo-blog:1.4")
                    .dropped(),
            ],
            vec![],
        );
        // 남았다면 세었을 컨테이너입니다.
        assert_eq!(unread_reason(&[0], &read), Some(UnreadReason::Dropped));
        let linked = link(&[&blog], &read, &nobody(&read));
        assert!(linked.leftover.is_empty());
        assert_eq!(count_unsorted(&linked.leftover, &read), 0);

        assert_eq!(count_unsorted(&[], &read), 0);
    }

    #[test]
    fn count_unsorted_skips_the_rest_of_a_linked_stack() {
        let blog = project("demo-blog", Some("https://github.com/demo/demo-blog.git"));
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:1.4"),
                ctr("demo-blog-tool-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/example-org/demo-tool:1")
                    .dropped(),
            ],
            vec![],
        );
        assert_eq!(unread_reason(&[1], &read), Some(UnreadReason::Dropped));
        let linked = link(
            &[&blog],
            &read,
            &caught_by_name(&read, &["demo-blog-tool-1"]),
        );
        assert_eq!(
            linked.leftover,
            vec![Leftover {
                members: vec![1],
                of_linked_stack: true,
            }]
        );
        // 걸린 컨테이너는 가린 수에만 셉니다.
        assert_eq!(count_unsorted(&linked.leftover, &read), 0);
    }

    #[test]
    fn the_rest_after_a_container_name_link_is_counted() {
        let tools = project("demo-tools", None);
        let read = answer(
            vec![
                ctr("demo-tools").in_stack("demo-misc"),
                ctr("demo-misc-cache-1")
                    .in_stack("demo-misc")
                    .in_dir("/srv/demo-misc"),
            ],
            vec![
                folder("/srv/demo-misc")
                    .with_remote(SeenRemote::Unreadable)
                    .ended(RepoState::Timeout),
            ],
        );
        let linked = link(
            &[&tools],
            &read,
            &caught_by_name(&read, &["demo-misc-cache-1"]),
        );
        // demo-tools는 컨테이너 이름으로 이어졌습니다.
        assert_eq!(
            linked.leftover,
            vec![Leftover {
                members: vec![1],
                of_linked_stack: false,
            }]
        );
        // 나머지가 걸린 컨테이너뿐이어도 셉니다.
        assert_eq!(count_unsorted(&linked.leftover, &read), 1);
    }

    const PHOTOS_KEY: &str = "github.com demo/demo-photos";
    const PHOTOS_IMAGE: &str = "ghcr.io/demo/demo-photos:2";

    // 컨테이너 하나의 신원 셋을 글에서 짓습니다. 열쇠는 parse_key, 이미지는 image_repo로 읽습니다.
    fn says(src: Option<&str>, img: Option<&str>, dir: Option<&str>) -> Ident {
        Ident {
            src: src.and_then(parse_key),
            img: img.and_then(image_repo),
            dir: dir.and_then(parse_key),
        }
    }

    #[test]
    fn an_exit_code_outside_i32_becomes_none() {
        let cases = [
            (0, Some(0)),
            (137, Some(137)),
            (-1, Some(-1)),
            (i64::from(i32::MAX), Some(i32::MAX)),
            (i64::from(i32::MIN), Some(i32::MIN)),
            (i64::from(i32::MAX) + 1, None),
            (i64::from(i32::MIN) - 1, None),
            (i64::MAX, None),
        ];
        for (exit_code, expected) in cases {
            let c = ContainerRead {
                exit_code,
                ..ctr("demo-blog-web-1")
            };
            assert_eq!(container_row(&c, None).exit_code, expected, "{exit_code}");
        }
        let c = ContainerRead {
            compose_service: Some("web".to_string()),
            status: ContainerStatus::Exited,
            health: ContainerHealth::Unhealthy,
            restarts: 7,
            exit_code: 1 << 40,
            ..ctr("demo-blog-web-1")
                .in_stack("demo-blog")
                .with_image("ghcr.io/demo/demo-blog:1.4")
                .in_dir("/srv/demo-blog")
        };
        assert_eq!(
            container_row(&c, Some("a".repeat(40))),
            DeployedContainer {
                name: "demo-blog-web-1".to_string(),
                service: Some("web".to_string()),
                image: Some("ghcr.io/demo/demo-blog:1.4".to_string()),
                status: ContainerStatus::Exited,
                health: ContainerHealth::Unhealthy,
                restarts: Some(7),
                exit_code: None,
                commit: Some("a".repeat(40)),
            }
        );
    }

    // [Q1] 호스트는 열쇠의 글을 옮겨 적지 않고 github.com이거나 없는 값입니다.
    #[test]
    fn repo_host_is_github_only_when_nothing_says_otherwise() {
        let photos = parse_key(PHOTOS_KEY).map(|key| key.repo).unwrap();
        let other = "git.example.com demo/demo-photos";
        let cases = [
            (
                vec![says(Some("GitHub.com demo/demo-photos"), None, None)],
                Some("github.com"),
            ),
            (
                vec![says(None, Some(PHOTOS_IMAGE), None)],
                Some("github.com"),
            ),
            (
                vec![
                    says(None, None, Some("GITHUB.COM demo/demo-photos")),
                    says(Some(PHOTOS_KEY), None, None),
                ],
                Some("github.com"),
            ),
            (
                vec![
                    says(Some(PHOTOS_KEY), None, None),
                    says(None, None, Some(other)),
                ],
                None,
            ),
            (
                vec![says(
                    None,
                    Some(PHOTOS_IMAGE),
                    Some("demo-alias demo/demo-photos"),
                )],
                None,
            ),
            (vec![says(Some(other), Some(PHOTOS_IMAGE), None)], None),
            (
                vec![says(
                    Some("git.example.com demo/demo-album"),
                    Some(PHOTOS_IMAGE),
                    None,
                )],
                Some("github.com"),
            ),
            (
                vec![says(Some("github.com demo/demo-album"), None, None)],
                None,
            ),
            // 이미지는 다른 저장소의 것이고 맞는 열쇠도 없습니다.
            (
                vec![says(
                    Some("git.example.com demo/demo-album"),
                    Some("ghcr.io/demo/demo-album:1"),
                    None,
                )],
                None,
            ),
            (vec![], None),
        ];
        for (idents, expected) in cases {
            assert_eq!(
                repo_host(&photos, &idents).as_deref(),
                expected,
                "{idents:?}"
            );
        }
    }

    const PHOTOS_REMOTE: &str = "https://github.com/demo/demo-photos.git";

    // 등록하지 않은 것의 줄의 기대입니다. 저장소 칸은 비어 있고 다 읽은 줄입니다.
    fn blank(name: &str, compose: bool, containers: Vec<DeployedContainer>) -> UnregisteredDeploy {
        UnregisteredDeploy {
            name: name.to_string(),
            compose,
            repo: None,
            repo_from_parent: false,
            repo_host: None,
            same_repo_as: Vec::new(),
            unread: None,
            containers,
        }
    }

    // 줄의 컨테이너의 기대입니다. ctr의 값 그대로이고 commit은 없습니다.
    fn shown(name: &str, image: Option<&str>) -> DeployedContainer {
        DeployedContainer {
            name: name.to_string(),
            service: None,
            image: image.map(str::to_string),
            status: ContainerStatus::Running,
            health: ContainerHealth::None,
            restarts: Some(0),
            exit_code: Some(0),
            commit: None,
        }
    }

    // 걸린 컨테이너 없이 이은 뒤 남은 묶음 전부의 줄입니다. 떠 있다고 적은 프로젝트는 없고 개인 계정은 demo입니다.
    fn rows(read: &DeployRead, others: &[&ProjectConfig]) -> Vec<UnregisteredDeploy> {
        let linked = link(&[], read, &nobody(read));
        unregistered_rows(&linked.leftover, read, others, &logins(&["demo"]))
    }

    // 개인 계정의 ghcr.io 이미지로 뜬 묶음 demo-photos입니다.
    fn photos_stack() -> DeployRead {
        answer(
            vec![
                ctr("demo-photos-web-1")
                    .in_stack("demo-photos")
                    .with_image(PHOTOS_IMAGE),
                ctr("demo-photos-db-1")
                    .in_stack("demo-photos")
                    .with_image("postgres:16"),
            ],
            vec![],
        )
    }

    // photos_stack의 줄입니다.
    fn photos_row() -> UnregisteredDeploy {
        UnregisteredDeploy {
            repo: Some("demo/demo-photos".to_string()),
            repo_host: Some("github.com".to_string()),
            ..blank(
                "demo-photos",
                true,
                vec![
                    shown("demo-photos-db-1", Some("postgres:16")),
                    shown("demo-photos-web-1", Some(PHOTOS_IMAGE)),
                ],
            )
        }
    }

    // [Q1] 개인 계정의 ghcr.io 이미지로 뜬 묶음은 그 저장소와 github.com을 적습니다.
    #[test]
    fn row_01_a_stack_with_a_personal_ghcr_image() {
        assert_eq!(rows(&photos_stack(), &[]), vec![photos_row()]);
    }

    // [Q1] 같은 저장소로 등록한 프로젝트의 이름을 적습니다.
    #[test]
    fn row_02_a_registered_project_of_the_same_repository_is_named() {
        let photos = project("demo-photos", Some(PHOTOS_REMOTE));
        assert_eq!(
            rows(&photos_stack(), &[&photos]),
            vec![UnregisteredDeploy {
                same_repo_as: vec!["demo-photos".to_string()],
                ..photos_row()
            }]
        );
    }

    // [Q1] 같은 저장소의 하위 폴더로 나눠 등록한 프로젝트는 둘 다 받은 차례로 적습니다. 주소의 꼴은 보지 않습니다.
    #[test]
    fn row_03_two_registered_subfolder_projects_are_both_named() {
        let api = ProjectConfig {
            subdir: Some("api".to_string()),
            ..project("demo-photos-api", Some(PHOTOS_REMOTE))
        };
        let web = ProjectConfig {
            subdir: Some("web".to_string()),
            ..project(
                "demo-photos-web",
                Some("git@github.com:demo/demo-photos.git"),
            )
        };
        let blog = project("demo-blog", Some("https://github.com/demo/demo-blog.git"));
        assert_eq!(
            rows(&photos_stack(), &[&web, &blog, &api]),
            vec![UnregisteredDeploy {
                same_repo_as: vec!["demo-photos-web".to_string(), "demo-photos-api".to_string()],
                ..photos_row()
            }]
        );
    }

    // [Q1] compose 없이 뜬 저장소 없는 컨테이너는 그 이름과 compose 거짓의 줄입니다.
    #[test]
    fn row_04_a_lone_container_without_a_repository() {
        let read = answer(vec![ctr("demo-proxy").with_image("demo-proxy:2")], vec![]);
        assert_eq!(
            rows(&read, &[]),
            vec![blank(
                "demo-proxy",
                false,
                vec![shown("demo-proxy", Some("demo-proxy:2"))],
            )]
        );
    }

    // [Q1] 주인이 개인 계정이 아닌 신원은 어디에도 적지 않습니다. 이미지 글은 그대로입니다.
    #[test]
    fn row_05_a_non_personal_owner_is_never_written() {
        let read = answer(
            vec![
                ctr("demo-tool-1")
                    .in_stack("demo-tool")
                    .with_image("ghcr.io/example-org/demo-tool:1")
                    .with_source(key("github.com example-org/demo-tool"))
                    .in_dir("/srv/demo-tool"),
            ],
            vec![folder("/srv/demo-tool").with_remote(key("github.com example-org/demo-tool"))],
        );
        assert_eq!(
            rows(&read, &[]),
            vec![blank(
                "demo-tool",
                true,
                vec![shown(
                    "demo-tool-1",
                    Some("ghcr.io/example-org/demo-tool:1")
                )],
            )]
        );
    }

    // [Q1] 등록한 프로젝트의 저장소가 있으면 그것이고, 없으면 이름 순으로 첫 컨테이너의 첫 신원입니다.
    #[test]
    fn row_06_a_registered_repository_wins_over_the_first_identity() {
        let photos = project("demo-photos", Some(PHOTOS_REMOTE));
        let read = answer(
            vec![
                ctr("demo-photos-web-1")
                    .in_stack("demo-photos")
                    .with_source(key("github.com demo/demo-album"))
                    .with_image(PHOTOS_IMAGE),
            ],
            vec![],
        );
        assert_eq!(
            rows(&read, &[&photos]),
            vec![UnregisteredDeploy {
                repo: Some("demo/demo-photos".to_string()),
                repo_host: Some("github.com".to_string()),
                same_repo_as: vec!["demo-photos".to_string()],
                ..blank(
                    "demo-photos",
                    true,
                    vec![shown("demo-photos-web-1", Some(PHOTOS_IMAGE))],
                )
            }]
        );
        assert_eq!(
            rows(&read, &[]),
            vec![UnregisteredDeploy {
                repo: Some("demo/demo-album".to_string()),
                repo_host: Some("github.com".to_string()),
                ..blank(
                    "demo-photos",
                    true,
                    vec![shown("demo-photos-web-1", Some(PHOTOS_IMAGE))],
                )
            }]
        );
        // 답의 차례로 모으면 demo/demo-photos, 폴더의 원격을 이미지보다 먼저 보면 demo/demo-notes가 됩니다.
        let read = answer(
            vec![
                ctr("demo-photos-web-1")
                    .in_stack("demo-photos")
                    .with_image(PHOTOS_IMAGE),
                ctr("demo-photos-api-1")
                    .in_stack("demo-photos")
                    .with_image("ghcr.io/demo/demo-album:1")
                    .in_dir("/srv/demo-notes"),
            ],
            vec![folder("/srv/demo-notes").with_remote(key("github.com demo/demo-notes"))],
        );
        assert_eq!(
            rows(&read, &[]),
            vec![UnregisteredDeploy {
                repo: Some("demo/demo-album".to_string()),
                repo_host: Some("github.com".to_string()),
                ..blank(
                    "demo-photos",
                    true,
                    vec![
                        shown("demo-photos-api-1", Some("ghcr.io/demo/demo-album:1")),
                        shown("demo-photos-web-1", Some(PHOTOS_IMAGE)),
                    ],
                )
            }]
        );
    }

    // [Q1] 저장소를 폴더의 원격에서만 읽었고 그 호스트가 github.com이 아니면 호스트는 없는 값입니다.
    #[test]
    fn row_07_a_folder_remote_on_another_host_has_no_repo_host() {
        for remote in [
            "git.example.com demo/demo-notes",
            "demo-alias demo/demo-notes",
        ] {
            let read = answer(
                vec![
                    ctr("demo-notes-web-1")
                        .in_stack("demo-notes")
                        .in_dir("/srv/demo-notes"),
                ],
                vec![folder("/srv/demo-notes").with_remote(key(remote))],
            );
            assert_eq!(
                rows(&read, &[]),
                vec![UnregisteredDeploy {
                    repo: Some("demo/demo-notes".to_string()),
                    ..blank("demo-notes", true, vec![shown("demo-notes-web-1", None)])
                }],
                "{remote}"
            );
        }
    }

    // [Q1] 아래 폴더의 원격은 그 저장소로 등록한 프로젝트가 없으면 저장소로 적지 않습니다.
    #[test]
    fn row_08_a_parent_folder_remote_alone_is_not_a_repository() {
        let blog = project("demo-blog", Some("https://github.com/demo/demo-blog.git"));
        let read = answer(
            vec![
                ctr("demo-photos-web-1")
                    .in_stack("demo-photos")
                    .in_dir("/srv/demo-monorepo/photos"),
            ],
            vec![
                folder("/srv/demo-monorepo/photos")
                    .with_remote(key("github.com demo/demo-monorepo"))
                    .under_parent(),
            ],
        );
        assert_eq!(
            rows(&read, &[&blog]),
            vec![blank(
                "demo-photos",
                true,
                vec![shown("demo-photos-web-1", None)],
            )]
        );
    }

    // [Q1] 아래 폴더의 원격은 등록한 프로젝트의 저장소일 때만 쓰고, 그런 폴더가 여럿이면 경로의 글자 순으로 첫째입니다.
    #[test]
    fn row_09_a_parent_folder_remote_of_a_registered_project_is_marked() {
        let read = answer(
            vec![
                ctr("demo-photos-a-1")
                    .in_stack("demo-photos")
                    .in_dir("/srv/demo-tools/shop"),
                ctr("demo-photos-web-1")
                    .in_stack("demo-photos")
                    .in_dir("/srv/demo-monorepo/photos"),
            ],
            vec![
                folder("/srv/demo-tools/shop")
                    .with_remote(key("github.com demo/demo-shop"))
                    .under_parent(),
                folder("/srv/demo-monorepo/photos")
                    .with_remote(key(PHOTOS_KEY))
                    .under_parent(),
            ],
        );
        let shop = project("demo-shop", Some("git@github.com:demo/demo-shop.git"));
        let photos = project("demo-photos", Some(PHOTOS_REMOTE));
        assert_eq!(
            rows(&read, &[&shop, &photos]),
            vec![UnregisteredDeploy {
                repo: Some("demo/demo-photos".to_string()),
                repo_from_parent: true,
                repo_host: Some("github.com".to_string()),
                same_repo_as: vec!["demo-photos".to_string()],
                ..blank(
                    "demo-photos",
                    true,
                    vec![
                        shown("demo-photos-a-1", None),
                        shown("demo-photos-web-1", None)
                    ],
                )
            }]
        );
    }

    // [Q1] 주인이 개인 계정이 아닌 소스 라벨은 버려져 아래 폴더의 원격을 막지 않습니다.
    #[test]
    fn row_10_a_foreign_source_label_does_not_block_the_parent_folder() {
        let photos = project("demo-photos", Some(PHOTOS_REMOTE));
        let read = answer(
            vec![
                ctr("demo-photos-web-1")
                    .in_stack("demo-photos")
                    .in_dir("/srv/demo-monorepo/photos"),
                ctr("demo-photos-worker-1")
                    .in_stack("demo-photos")
                    .with_source(key("github.com example-org/demo-photos")),
            ],
            vec![
                folder("/srv/demo-monorepo/photos")
                    .with_remote(key(PHOTOS_KEY))
                    .under_parent(),
            ],
        );
        assert_eq!(
            rows(&read, &[&photos]),
            vec![UnregisteredDeploy {
                repo: Some("demo/demo-photos".to_string()),
                repo_from_parent: true,
                repo_host: Some("github.com".to_string()),
                same_repo_as: vec!["demo-photos".to_string()],
                ..blank(
                    "demo-photos",
                    true,
                    vec![
                        shown("demo-photos-web-1", None),
                        shown("demo-photos-worker-1", None),
                    ],
                )
            }]
        );
    }

    // [Q1] 개인 계정의 다른 신원이 있으면 아래 폴더의 원격을 쓰지 않습니다.
    #[test]
    fn row_11_another_identity_beats_the_parent_folder() {
        let photos = project("demo-photos", Some(PHOTOS_REMOTE));
        let read = answer(
            vec![
                ctr("demo-photos-web-1")
                    .in_stack("demo-photos")
                    .with_source(key("github.com demo/demo-album"))
                    .in_dir("/srv/demo-monorepo/photos"),
            ],
            vec![
                folder("/srv/demo-monorepo/photos")
                    .with_remote(key(PHOTOS_KEY))
                    .under_parent(),
            ],
        );
        assert_eq!(
            rows(&read, &[&photos]),
            vec![UnregisteredDeploy {
                repo: Some("demo/demo-album".to_string()),
                repo_host: Some("github.com".to_string()),
                ..blank("demo-photos", true, vec![shown("demo-photos-web-1", None)])
            }]
        );
    }

    // [Q1] 같은 이름의 compose 묶음과 홀로 뜬 컨테이너는 두 줄이고 compose 묶음의 줄이 먼저입니다.
    #[test]
    fn row_12_a_stack_and_a_container_of_the_same_name_are_two_rows() {
        let read = answer(
            vec![ctr("demo-x"), ctr("demo-x-web-1").in_stack("demo-x")],
            vec![],
        );
        assert_eq!(
            rows(&read, &[]),
            vec![
                blank("demo-x", true, vec![shown("demo-x-web-1", None)]),
                blank("demo-x", false, vec![shown("demo-x", None)]),
            ]
        );
    }

    // [Q1] 폴더의 git이 시간을 넘긴 묶음도 줄을 만들고 그 까닭을 적습니다.
    #[test]
    fn row_13_a_timed_out_folder_is_named_in_unread() {
        let read = answer(
            vec![
                ctr("demo-photos-web-1")
                    .in_stack("demo-photos")
                    .with_image(PHOTOS_IMAGE)
                    .in_dir("/srv/demo-photos"),
            ],
            vec![
                folder("/srv/demo-photos")
                    .with_remote(SeenRemote::Unreadable)
                    .ended(RepoState::Timeout),
            ],
        );
        assert_eq!(
            rows(&read, &[]),
            vec![UnregisteredDeploy {
                repo: Some("demo/demo-photos".to_string()),
                repo_host: Some("github.com".to_string()),
                unread: Some(UnreadReason::Timeout),
                ..blank(
                    "demo-photos",
                    true,
                    vec![shown("demo-photos-web-1", Some(PHOTOS_IMAGE))],
                )
            }]
        );
        assert_eq!(
            count_unsorted(&link(&[], &read, &nobody(&read)).leftover, &read),
            1
        );
    }

    // [Q1] 줄은 ASCII 대소문자를 가리지 않는 이름 순이고 같으면 글자 순입니다.
    #[test]
    fn rows_are_sorted_by_name_ignoring_ascii_case() {
        let read = answer(
            vec![
                ctr("demo-c"),
                ctr("demo-b"),
                ctr("Demo-B"),
                ctr("demo-a-web-1").in_stack("demo-A"),
            ],
            vec![],
        );
        assert_eq!(
            rows(&read, &[]),
            vec![
                blank("demo-A", true, vec![shown("demo-a-web-1", None)]),
                blank("Demo-B", false, vec![shown("Demo-B", None)]),
                blank("demo-b", false, vec![shown("demo-b", None)]),
                blank("demo-c", false, vec![shown("demo-c", None)]),
            ]
        );
    }

    // [Q1] 줄의 컨테이너는 이름 순이고 커밋을 말한 컨테이너도 commit은 없습니다.
    #[test]
    fn row_containers_are_sorted_and_carry_no_commit() {
        let read = answer(
            vec![
                ctr("demo-photos-web-1")
                    .in_stack("demo-photos")
                    .with_revision(&"a".repeat(40)),
                ctr("Demo-photos-cache-1").in_stack("demo-photos"),
                ctr("demo-photos-api-1")
                    .in_stack("demo-photos")
                    .with_image("demo-photos-api:1"),
            ],
            vec![],
        );
        assert_eq!(
            rows(&read, &[]),
            vec![blank(
                "demo-photos",
                true,
                vec![
                    shown("demo-photos-api-1", Some("demo-photos-api:1")),
                    shown("Demo-photos-cache-1", None),
                    shown("demo-photos-web-1", None),
                ],
            )]
        );
    }
}
