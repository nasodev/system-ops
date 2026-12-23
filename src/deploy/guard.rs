// 회사 프로젝트와 막힌 프로젝트의 것을 잡는 거르개입니다.

use crate::config::{IdentityConfig, ProjectConfig};
use crate::deploy::ident;
use crate::deploy::link::Leftover;
use crate::reach::deploy::{ContainerRead, DeployRead};
use crate::registry::is_personal_owner;
use crate::repo_key::{image_parts, image_repo, path_repo, same_name};
use crate::repo_ref::{RepoRef, parse_remote};
use crate::report::{DeployedProject, UnregisteredDeploy};

// 가릴 프로젝트(구분이 서버와 다른 것과 막힌 것)의 이름, 저장소, 주인입니다. 메모리에만 있고 어디에도 적지 않습니다.
// 그래서 칸을 열지 않고 Debug도 달지 않습니다. 밖으로 나가는 것은 아래의 답(참과 거짓)뿐입니다.
#[derive(Default)]
pub struct Guard {
    // 가릴 프로젝트의 이름입니다.
    names: Vec<String>,
    // 가릴 프로젝트의 원격을 읽은 저장소입니다. 판정에 넣는 프로젝트와 같은 저장소는 넣지 않습니다.
    repos: Vec<RepoRef>,
    // 그 원격들의 주인 가운데 개인 계정 목록에 없는 것입니다. (소문자)
    owners: Vec<String>,
}

// 거르개를 짓습니다. guard_only는 가리는 데만 쓰는 프로젝트이고 declared는 판정에 넣는 프로젝트입니다.
// 원격이 없거나 읽지 못하는 프로젝트는 이름만 남깁니다.
pub fn build_guard(
    guard_only: &[&ProjectConfig],
    declared: &[&ProjectConfig],
    identity: &IdentityConfig,
) -> Guard {
    let declared_repos: Vec<RepoRef> = declared
        .iter()
        .filter_map(|p| p.remote.as_deref().and_then(parse_remote))
        .collect();
    let mut guard = Guard::default();
    for p in guard_only {
        guard.names.push(p.name.clone());
        let Some(repo) = p.remote.as_deref().and_then(parse_remote) else {
            continue;
        };
        // 주인은 판정에 넣는 프로젝트와 같은 저장소인지와 상관없이 원격에서 봅니다. 저장소 하나를 함께 쓴다고
        // 그 주인의 다른 이미지까지 보이게 되면 안 되므로, 저장소를 빼기 전에 주인을 넣습니다.
        if !is_personal_owner(&repo.owner, identity) {
            guard.owners.push(repo.owner.clone());
        }
        if !declared_repos.contains(&repo) {
            guard.repos.push(repo);
        }
    }
    guard
}

impl Guard {
    // 글이 거르개의 이름과 같은가입니다. 잇기와 같은 이름 견주기를 씁니다.
    fn hits_name(&self, text: &str) -> bool {
        self.names.iter().any(|name| same_name(name, text))
    }

    // 저장소가 거르개의 저장소와 같은가입니다.
    fn hits_repo(&self, repo: &RepoRef) -> bool {
        self.repos.iter().any(|r| r == repo)
    }

    // 주인이 거르개의 주인과 같은가입니다. 받은 글을 소문자로 바꿔 견줍니다.
    fn hits_owner(&self, owner: &str) -> bool {
        let owner = owner.to_lowercase();
        self.owners.contains(&owner)
    }

    // 이미지 글이 걸리는가입니다. 이미지의 저장소가 거르개의 저장소이거나,
    // 호스트·다이제스트·꼬리표를 뗀 경로의 어느 조각이 거르개의 주인입니다.
    fn hits_image(&self, image: &str) -> bool {
        image_repo(image).is_some_and(|repo| self.hits_repo(&repo))
            || image_parts(image)
                .is_some_and(|parts| parts.path.iter().any(|segment| self.hits_owner(segment)))
    }

    // 보고서에 보이게 될 글 셋(컨테이너 이름, 묶음 이름, 이미지 글)을 보는 한 곳입니다.
    // 읽은 컨테이너도 저장된 컨테이너도 여기를 거칩니다. 규칙을 고칠 곳이 하나이게 하려는 것입니다.
    fn catches_text(&self, name: &str, bundle: Option<&str>, image: Option<&str>) -> bool {
        self.hits_name(name)
            || bundle.is_some_and(|bundle| self.hits_name(bundle))
            || image.is_some_and(|image| self.hits_image(image))
    }

    // 읽은 컨테이너가 걸린 컨테이너인가입니다. 소스 라벨, 폴더의 원격, 서비스 이름은 보지 않습니다.
    pub fn catches(&self, c: &ContainerRead) -> bool {
        self.catches_text(&c.name, c.compose_project.as_deref(), c.image.as_deref())
    }

    // 저장된 컨테이너가 걸리는가입니다. 저장된 컨테이너에는 묶음 이름이 없습니다.
    pub fn catches_stored(&self, name: &str, image: Option<&str>) -> bool {
        self.catches_text(name, None, image)
    }

    // 저장된 "등록하지 않은 것"의 줄이 걸리는가입니다. 줄의 이름, 줄의 컨테이너, 줄의 저장소를 봅니다.
    // 같은 저장소로 등록한 프로젝트의 이름을 적은 칸은 대지 않습니다.
    pub fn catches_row(&self, row: &UnregisteredDeploy) -> bool {
        self.hits_name(&row.name)
            || row
                .containers
                .iter()
                .any(|c| self.catches_stored(&c.name, c.image.as_deref()))
            || row
                .repo
                .as_deref()
                .and_then(path_repo)
                .is_some_and(|repo| self.hits_repo(&repo))
    }

    // 남은 묶음 하나를 가릴 것인가입니다. 걸린 컨테이너가 하나라도 있거나, 어느 컨테이너의 소스 라벨의 열쇠나
    // 폴더의 원격이 거르개의 저장소이거나 그 주인이 거르개의 주인이면 묶음째 가립니다.
    pub fn withholds(&self, group: &[usize], read: &DeployRead) -> bool {
        let hits = |repo: &RepoRef| self.hits_repo(repo) || self.hits_owner(&repo.owner);
        group.iter().any(|&i| {
            let c = &read.containers[i];
            let id = ident(c, read);
            self.catches(c)
                || id.src.is_some_and(|key| hits(&key.repo))
                || id.dir.is_some_and(|key| hits(&key.repo))
        })
    }
}

// 남은 묶음을 거르개에 댄 답입니다. 자리 번호와 수뿐이라 밖에 보여도 거르개가 지닌 글이 나가지 않습니다.
#[derive(Debug, PartialEq)]
pub struct Sifted {
    // 거르개를 지난 남은 묶음입니다. (받은 차례) 걸린 컨테이너가 없습니다.
    pub shown: Vec<Leftover>,
    // 이번 답에서 거르개 때문에 적지 않은 컨테이너의 수입니다.
    pub withheld: u32,
    // 지난 줄에서 빼는 컨테이너입니다. (읽은 답의 containers 안의 자리 번호)
    pub dropped: Vec<usize>,
}

// 남은 묶음을 보일 것과 가릴 것으로 가릅니다. unsorted는 leftover와, caught는 읽은 답의 containers와 길이가 같습니다.
pub fn sift(
    guard: &Guard,
    leftover: &[Leftover],
    unsorted: &[bool],
    caught: &[bool],
    read: &DeployRead,
) -> Sifted {
    let mut shown = Vec::new();
    let mut withheld: u32 = 0;
    let mut dropped = Vec::new();
    for (i, g) in leftover.iter().enumerate() {
        let has_caught = g.members.iter().any(|&c| caught[c]);
        if !has_caught && !guard.withholds(&g.members, read) {
            shown.push(g.clone());
            continue;
        }
        withheld = withheld.saturating_add(u32::try_from(g.members.len()).unwrap_or(u32::MAX));
        if unsorted[i] {
            // 가르지 못한 채 가린 묶음에서는 걸린 컨테이너만 지난 줄에서 뺍니다.
            dropped.extend(g.members.iter().copied().filter(|&c| caught[c]));
        } else {
            dropped.extend(g.members.iter().copied());
        }
    }
    Sifted {
        shown,
        withheld,
        dropped,
    }
}

// 걸린 컨테이너 가운데 가리지 않았다면 이 프로젝트에 이어졌을 것이 있는가입니다.
// 참이면 이번에 이어지지 않은 그 프로젝트는 가려서 못 찾은 프로젝트입니다.
pub fn hidden_from(project: &ProjectConfig, caught: &[bool], read: &DeployRead) -> bool {
    let r = project.remote.as_deref().and_then(parse_remote);
    read.containers.iter().enumerate().any(|(i, c)| {
        if !caught[i] {
            return false;
        }
        let by_repo = r.as_ref().is_some_and(|r| {
            let id = ident(c, read);
            id.src.is_some_and(|key| key.repo == *r)
                || id.img.is_some_and(|img| img == *r)
                || id.dir.is_some_and(|key| key.repo == *r)
        });
        by_repo
            || same_name(&c.name, &project.name)
            || c.compose_project
                .as_deref()
                .is_some_and(|bundle| same_name(bundle, &project.name))
    })
}

// 지난 이어진 줄을 둘 때 그 줄에서 빼는 것을 뺀 줄입니다. dropped는 지난 줄에서 빼는 컨테이너이고,
// folders는 읽은 답의 containers와 길이가 같은 폴더 글입니다. (줄의 폴더 경로와 같은 줄임을 거친 글)
// 나머지 칸은 건드리지 않습니다. 컨테이너가 남지 않은 줄을 못 찾은 줄로 바꾸는 것은 부르는 쪽입니다.
pub fn strip_last_row(
    mut row: DeployedProject,
    dropped: &[usize],
    read: &DeployRead,
    folders: &[Option<String>],
) -> DeployedProject {
    // 이름이 글자까지 같은 컨테이너만 뺍니다. 서버의 컨테이너 이름은 한 답에서 겹치지 않고 대소문자를 가릅니다.
    row.containers
        .retain(|c| !dropped.iter().any(|&d| read.containers[d].name == c.name));
    // 이번 답에서 그 폴더를 쓰는 컨테이너가 줄에 남았는가입니다. 줄에 남아도 이번 답에 없는 컨테이너는
    // 그 폴더를 쓰는 것으로 치지 않습니다. 가린 묶음의 이름이 실린 폴더 경로를 남기지 않으려는 것입니다.
    let left = &row.containers;
    let still_used = |path: &str| {
        read.containers.iter().enumerate().any(|(i, seen)| {
            folders[i].as_deref() == Some(path) && left.iter().any(|c| c.name == seen.name)
        })
    };
    row.folders.retain(|f| {
        let of_dropped = dropped
            .iter()
            .any(|&d| folders[d].as_deref() == Some(f.path.as_str()));
        !of_dropped || still_used(&f.path)
    });
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy::testkit::{
        answer, caught_by_name, ctr, folder, key, logins, nobody, project,
    };
    use crate::model::Scope;
    use crate::report::{
        CommitSource, CompareResult, ContainerHealth, ContainerStatus, DeployCompare,
        DeployedCommit, DeployedContainer, DeployedFolder, LinkedBy,
    };
    use chrono::{TimeZone, Utc};

    const WORK_REMOTE: &str = "https://github.com/example-corp/demo-work.git";
    const BLOG_REMOTE: &str = "https://github.com/demo/demo-blog.git";

    // 회사로 등록한 프로젝트입니다. 거르개는 구분을 읽지 않지만(가릴 프로젝트는 부르는 쪽이 고릅니다) 본보기를 맞춥니다.
    fn company(name: &str, remote: Option<&str>) -> ProjectConfig {
        ProjectConfig {
            scope: Scope::Company,
            ..project(name, remote)
        }
    }

    // 경우의 표의 거르개입니다. 가릴 것은 회사 프로젝트 demo-work, 판정에 넣는 것은 개인 프로젝트 demo-blog입니다.
    fn work_guard() -> Guard {
        let work = company("demo-work", Some(WORK_REMOTE));
        let blog = project("demo-blog", Some(BLOG_REMOTE));
        build_guard(&[&work], &[&blog], &logins(&["demo"]))
    }

    // 저장된 컨테이너 하나입니다.
    fn stored(name: &str, image: Option<&str>) -> DeployedContainer {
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

    // 저장된 "등록하지 않은 것"의 줄입니다. 다른 칸은 쓰는 시험이 바꿔 적습니다.
    fn stored_row(name: &str, containers: Vec<DeployedContainer>) -> UnregisteredDeploy {
        UnregisteredDeploy {
            name: name.to_string(),
            compose: true,
            repo: None,
            repo_from_parent: false,
            repo_host: None,
            same_repo_as: vec![],
            unread: None,
            containers,
        }
    }

    // 남은 묶음 하나입니다.
    fn rest(members: &[usize], of_linked_stack: bool) -> Leftover {
        Leftover {
            members: members.to_vec(),
            of_linked_stack,
        }
    }

    // 지난 줄의 폴더 줄 하나입니다.
    fn dir_row(path: &str) -> DeployedFolder {
        DeployedFolder {
            path: path.to_string(),
            branch: Some("main".to_string()),
        }
    }

    // 지난 이어진 줄입니다. 커밋과 견준 끝을 빈 값이 아닌 것으로 채워, 그대로 남는지 볼 수 있게 합니다.
    fn last_row(
        folders: Vec<DeployedFolder>,
        containers: Vec<DeployedContainer>,
    ) -> DeployedProject {
        DeployedProject {
            name: "demo-blog".to_string(),
            linked_by: Some(LinkedBy::FolderRemote),
            last_seen_at: Some(Utc.with_ymd_and_hms(2026, 12, 10, 3, 0, 0).unwrap()),
            commit: DeployedCommit {
                value: Some("4f2a9c1".to_string()),
                source: CommitSource::ImageTag,
                partial: true,
            },
            compare: DeployCompare {
                result: CompareResult::Behind,
                reason: None,
                base: Some("main".to_string()),
                base_commit: Some("9c1d2e3".to_string()),
                behind: Some(3),
                ahead: Some(0),
            },
            folders,
            containers,
        }
    }

    // 컨테이너마다의 폴더 글입니다. 읽은 답의 containers와 같은 차례로 적습니다.
    fn dirs(paths: &[Option<&str>]) -> Vec<Option<String>> {
        paths.iter().map(|path| path.map(str::to_string)).collect()
    }

    #[test]
    fn the_guard_keeps_names_repositories_and_foreign_owners() {
        let work = company("demo-work", Some(WORK_REMOTE));
        let side = company("demo-side", Some("https://github.com/demo/demo-side.git"));
        let bare = company("demo-bare", None);
        let odd = company("demo-odd", Some("local"));
        let guard = build_guard(&[&work, &side, &bare, &odd], &[], &logins(&["demo"]));
        // 이름은 가릴 프로젝트마다 듭니다. 원격이 없거나 읽지 못하는 프로젝트도 이름은 듭니다.
        for name in ["demo-work", "demo-side", "demo-bare", "demo-odd"] {
            assert!(guard.catches(&ctr(name)), "{name}");
        }
        // 저장소는 읽히는 원격마다 듭니다. 주인이 개인 계정이어도 듭니다.
        for image in [
            "ghcr.io/example-corp/demo-work:1",
            "ghcr.io/demo/demo-side:1",
        ] {
            assert!(guard.catches(&ctr("demo-x-1").with_image(image)), "{image}");
        }
        // 주인은 개인 계정 목록에 없는 것만 듭니다.
        assert!(guard.catches(&ctr("demo-x-1").with_image("ghcr.io/example-corp/other:1")));
        assert!(!guard.catches(&ctr("demo-x-1").with_image("ghcr.io/demo/other:1")));
    }

    #[test]
    fn a_repository_shared_with_a_declared_project_is_left_out() {
        let work = company("demo-work", Some("git@github.com:Demo/Demo-Mono.git"));
        let blog = project("demo-blog", Some("https://github.com/demo/demo-mono.git"));
        let web = ctr("demo-mono-web-1")
            .in_stack("demo-mono")
            .with_image("ghcr.io/demo/demo-mono:1");
        let alone = build_guard(&[&work], &[], &logins(&["demo"]));
        let shared = build_guard(&[&work], &[&blog], &logins(&["demo"]));
        // 같은 저장소를 판정에 넣는 프로젝트가 없으면 그 저장소가 거르개에 듭니다.
        assert!(alone.catches(&web));
        // 주소의 꼴이 달라도 같은 저장소라 넣지 않습니다.
        assert!(!shared.catches(&web));
        // 회사 프로젝트의 이름과 같은 컨테이너와 묶음은 그래도 걸립니다.
        assert!(shared.catches(&ctr("demo-work")));
        assert!(shared.catches(&ctr("demo-mono-web-1").in_stack("demo-work")));

        // 함께 쓰는 저장소의 주인이 개인 계정이 아니면, 저장소는 빠져도 그 주인은 거르개에 남습니다.
        let work = company(
            "demo-work",
            Some("https://github.com/example-corp/demo-mono.git"),
        );
        let blog = project(
            "demo-blog",
            Some("git@github.com:example-corp/demo-mono.git"),
        );
        let shared = build_guard(&[&work], &[&blog], &logins(&["demo"]));
        assert!(shared.catches(&ctr("demo-x-1").with_image("ghcr.io/example-corp/demo-other:1")));
    }

    #[test]
    fn a_blocked_project_is_caught_like_a_company_one() {
        // 개인으로 등록했으나 원격의 주인이 목록 밖이라 막힌 프로젝트입니다.
        let blocked = project(
            "demo-blocked",
            Some("https://github.com/example-team/demo-blocked.git"),
        );
        let guard = build_guard(&[&blocked], &[], &logins(&["demo"]));
        let caught = [
            // 묶음 이름입니다.
            ctr("demo-blocked-web-1").in_stack("demo-blocked"),
            // 컨테이너 이름입니다.
            ctr("demo-blocked"),
            // 저장소입니다.
            ctr("demo-x-web-1")
                .in_stack("demo-x")
                .with_image("ghcr.io/example-team/demo-blocked:1"),
            // 주인입니다.
            ctr("demo-y-web-1")
                .in_stack("demo-y")
                .with_image("registry.example.com/example-team/demo-y:1"),
        ];
        for c in caught {
            assert!(
                guard.catches(&c),
                "{} {:?} {:?}",
                c.name,
                c.compose_project,
                c.image
            );
        }
        assert!(
            !guard.catches(
                &ctr("demo-z-web-1")
                    .in_stack("demo-z")
                    .with_image("ghcr.io/demo/demo-z:1")
            )
        );
        // 개인 계정 목록이 비어 막힌 프로젝트입니다. 목록이 비면 읽히는 원격의 주인이 모두 목록에 없는 것입니다.
        let blog = project("demo-blog", Some(BLOG_REMOTE));
        let unlisted = build_guard(&[&blog], &[], &logins(&[]));
        assert!(unlisted.catches(&ctr("demo-x-1").with_image("registry.example.com/demo/other:1")));
    }

    #[test]
    fn an_empty_guard_hides_nothing() {
        let web = ctr("demo-work-web-1")
            .in_stack("demo-work")
            .with_image("ghcr.io/example-corp/demo-work:1");
        let row = UnregisteredDeploy {
            repo: Some("example-corp/demo-work".to_string()),
            ..stored_row(
                "demo-work",
                vec![stored(
                    "demo-work-web-1",
                    Some("ghcr.io/example-corp/demo-work:1"),
                )],
            )
        };
        let blog = project("demo-blog", Some(BLOG_REMOTE));
        // 가득 찬 거르개는 셋을 다 잡습니다. 아래의 "잡지 않음"이 빈말이 아니게 합니다.
        let full = work_guard();
        assert!(full.catches(&web));
        assert!(full.catches_stored("demo-work-web-1", Some("ghcr.io/example-corp/demo-work:1")));
        assert!(full.catches_row(&row));
        for empty in [
            Guard::default(),
            build_guard(&[], &[&blog], &logins(&["demo"])),
            build_guard(&[], &[], &logins(&[])),
        ] {
            assert!(!empty.catches(&web));
            assert!(
                !empty.catches_stored("demo-work-web-1", Some("ghcr.io/example-corp/demo-work:1"))
            );
            assert!(!empty.catches_row(&row));
        }
    }

    #[test]
    fn a_container_is_caught_by_its_name_or_its_bundle_name() {
        let guard = work_guard();
        let caught = [
            ctr("demo-work-api-1").in_stack("demo-work"),
            ctr("demo-work-api-1").in_stack("Demo-Work"),
            ctr("demo-work"),
            ctr("Demo-Work").in_stack("demo-misc"),
            // 묶음 이름이 같으면 그 묶음의 컨테이너가 모두 걸립니다.
            ctr("demo-db-1")
                .in_stack("demo-work")
                .with_image("postgres:16"),
        ];
        for c in caught {
            assert!(
                guard.catches(&c),
                "{} {:?} {:?}",
                c.name,
                c.compose_project,
                c.image
            );
        }
        // 서비스 이름은 보지 않습니다.
        let by_service = ContainerRead {
            compose_service: Some("demo-work".to_string()),
            ..ctr("demo-misc-app-1").in_stack("demo-misc")
        };
        assert!(!guard.catches(&by_service));
    }

    #[test]
    fn a_container_is_caught_by_the_repository_of_its_image() {
        // 설계의 본보기입니다.
        assert!(
            work_guard().catches(&ctr("demo-x-1").with_image("ghcr.io/example-corp/demo-work:1"))
        );
        // 주인이 개인 계정인 회사 프로젝트로 저장소 규칙만 봅니다.
        let side = company("demo-side", Some("https://github.com/demo/demo-side.git"));
        let guard = build_guard(&[&side], &[], &logins(&["demo"]));
        let cases = [
            ("ghcr.io/demo/demo-side:1", true),
            ("GHCR.IO/Demo/Demo-Side:1", true),
            // 앞 두 조각이 저장소입니다.
            ("ghcr.io/demo/demo-side/web:sha-4f2a9c1", true),
            ("ghcr.io/demo/demo-side-api:1", false),
            // 다른 레지스트리의 주인/이름은 저장소가 아닙니다.
            ("registry.example.com/demo/demo-side:1", false),
            // 호스트가 없습니다.
            ("demo/demo-side:1", false),
        ];
        for (image, caught) in cases {
            assert_eq!(
                guard.catches(&ctr("demo-x-1").with_image(image)),
                caught,
                "{image}"
            );
        }
    }

    #[test]
    fn a_container_is_caught_by_an_owner_segment_of_its_image_path() {
        let guard = work_guard();
        let cases = [
            ("ghcr.io/example-corp/other:1", true),
            ("registry.example.com/example-corp/demo-x:1", true),
            // 소문자로 견줍니다.
            ("registry.example.com/Example-Corp/demo-x:1", true),
            // 호스트가 없는 글입니다.
            ("example-corp/demo-x:1", true),
            // 마지막 조각도 조각입니다.
            ("registry.example.com/demo-mirror/example-corp:1", true),
            // 호스트는 조각이 아닙니다.
            ("example-corp.example.com/demo/demo-x:1", false),
            // 꼬리표는 조각이 아닙니다.
            ("ghcr.io/demo/demo-x:example-corp", false),
        ];
        for (image, caught) in cases {
            assert_eq!(
                guard.catches(&ctr("demo-x-1").with_image(image)),
                caught,
                "{image}"
            );
        }
    }

    #[test]
    fn the_source_label_and_the_folder_remote_do_not_catch_a_container() {
        let guard = work_guard();
        // 거르개가 example-corp를 압니다.
        assert!(guard.catches(&ctr("demo-x-1").with_image("ghcr.io/example-corp/base:1")));
        let not_caught = [
            // 회사의 바탕 이미지에서 소스 라벨을 물려받은 개인 이미지입니다.
            ctr("demo-blog-web-1")
                .in_stack("demo-blog")
                .with_image("ghcr.io/demo/demo-blog:1.4")
                .with_source(key("github.com example-corp/base")),
            // 소스 라벨이 거르개의 저장소 그 자체입니다.
            ctr("demo-tool-1")
                .with_image("demo-tool:1")
                .with_source(key("github.com example-corp/demo-work")),
            // 폴더의 원격은 폴더 기록에 있고 catches는 컨테이너만 받습니다.
            ctr("demo-data-db-1")
                .in_stack("demo-data")
                .with_image("postgres:16")
                .in_dir("/srv/demo/data"),
        ];
        for c in not_caught {
            assert!(
                !guard.catches(&c),
                "{} {:?} {:?}",
                c.name,
                c.compose_project,
                c.image
            );
        }
    }

    #[test]
    fn only_equality_counts() {
        let guard = work_guard();
        assert!(guard.catches(&ctr("demo-work")));
        let not_caught = [
            // 이름으로 시작만 하는 묶음 이름입니다.
            ctr("demo-work-api-web-1").in_stack("demo-work-api"),
            ctr("demo-work-1"),
            ctr("my-demo-work"),
            // -와 _는 다른 글자입니다.
            ctr("demo_work"),
            // 주인으로 시작만 하는 조각입니다.
            ctr("demo-x-1").with_image("ghcr.io/example-corp-tools/demo-x:1"),
            ctr("demo-x-1").with_image("ghcr.io/demo/demo-work-api:1"),
            // 프로젝트 이름은 이미지 글에 대지 않습니다.
            ctr("demo-x-1").with_image("registry.example.com/demo-work:1"),
        ];
        for c in not_caught {
            assert!(
                !guard.catches(&c),
                "{} {:?} {:?}",
                c.name,
                c.compose_project,
                c.image
            );
        }
        // 저장소 이름이 프로젝트 이름과 다른 회사 프로젝트입니다.
        let api = company(
            "demo-work",
            Some("https://github.com/example-corp/demo-api.git"),
        );
        let guard = build_guard(&[&api], &[], &logins(&["demo"]));
        // 저장소 이름과 같은 묶음 이름만으로는 가리지 않습니다.
        assert!(
            !guard.catches(
                &ctr("demo-api-web-1")
                    .in_stack("demo-api")
                    .with_image("postgres:16")
            )
        );
        // 이미지가 걸리면 가립니다.
        assert!(
            guard.catches(
                &ctr("demo-api-web-1")
                    .in_stack("demo-api")
                    .with_image("ghcr.io/example-corp/demo-api:1")
            )
        );
    }

    #[test]
    fn an_image_of_an_owner_the_guard_does_not_know_is_not_caught() {
        let guard = work_guard();
        assert!(guard.catches(&ctr("demo-tool-1").with_image("ghcr.io/example-corp/demo-tool:1")));
        assert!(!guard.catches(&ctr("demo-tool-1").with_image("ghcr.io/example-org/demo-tool:1")));
        assert!(!guard.catches_stored("demo-tool-1", Some("ghcr.io/example-org/demo-tool:1")));
    }

    #[test]
    fn a_read_container_and_a_stored_one_with_the_same_text_get_the_same_answer() {
        let guard = work_guard();
        let cases: [(&str, Option<&str>, bool); 7] = [
            ("demo-work", None, true),
            ("Demo-Work", Some("postgres:16"), true),
            ("demo-x-1", Some("ghcr.io/example-corp/demo-work:1"), true),
            (
                "demo-x-1",
                Some("registry.example.com/Example-Corp/demo-x:1"),
                true,
            ),
            ("demo-x-1", Some("ghcr.io/example-org/demo-tool:1"), false),
            ("demo-work-1", Some("postgres:16"), false),
            ("demo-x-1", None, false),
        ];
        for (name, image, caught) in cases {
            let read = match image {
                Some(image) => ctr(name).with_image(image),
                None => ctr(name),
            };
            assert_eq!(guard.catches(&read), caught, "{name} {image:?}");
            assert_eq!(
                guard.catches_stored(name, image),
                caught,
                "{name} {image:?}"
            );
        }
        // 묶음 이름은 저장된 컨테이너에 없습니다. 읽은 컨테이너만 묶음 이름으로 걸립니다.
        assert!(guard.catches(&ctr("demo-db-1").in_stack("demo-work")));
        assert!(!guard.catches_stored("demo-db-1", None));
    }

    #[test]
    fn a_stored_row_is_caught_by_its_name_a_container_or_its_repo() {
        // 주인이 개인 계정인 저장소를 회사 프로젝트로 등록했습니다.
        let work = company("demo-work", Some("https://github.com/demo/demo-work.git"));
        let guard = build_guard(&[&work], &[], &logins(&["demo"]));
        let web = || stored("demo-x-web-1", Some("ghcr.io/demo/demo-x:1"));
        // 줄의 이름입니다.
        assert!(guard.catches_row(&stored_row("demo-work", vec![web()])));
        assert!(guard.catches_row(&stored_row("Demo-Work", vec![web()])));
        // 줄의 컨테이너입니다. (이름, 이미지 글)
        let named = stored("demo-work", None);
        assert!(guard.catches_row(&stored_row("demo-x", vec![web(), named])));
        let imaged = stored("demo-x-api-1", Some("ghcr.io/demo/demo-work:1"));
        assert!(guard.catches_row(&stored_row("demo-x", vec![web(), imaged])));
        // 줄의 저장소입니다. 열쇠의 경로와 같은 규칙으로 읽습니다.
        for repo in ["demo/demo-work", "Demo/Demo-Work.git"] {
            let row = UnregisteredDeploy {
                repo: Some(repo.to_string()),
                ..stored_row("demo-x", vec![web()])
            };
            assert!(guard.catches_row(&row), "{repo}");
        }
        // 닿지 않는 줄은 걸리지 않습니다. 같은 저장소로 등록한 프로젝트의 이름은 대지 않습니다.
        let other = UnregisteredDeploy {
            repo: Some("demo/demo-x".to_string()),
            same_repo_as: vec!["demo-work".to_string()],
            ..stored_row("demo-x", vec![web()])
        };
        assert!(!guard.catches_row(&other));
    }

    #[test]
    fn a_leftover_group_is_withheld_by_a_source_label_or_a_folder_remote() {
        let guard = work_guard();
        let read = answer(
            vec![
                // 0: 소스 라벨의 열쇠가 거르개의 저장소입니다.
                ctr("demo-tool-1")
                    .with_image("demo-tool:1")
                    .with_source(key("github.com example-corp/demo-work")),
                // 1: 소스 라벨의 열쇠의 주인이 거르개의 주인입니다.
                ctr("demo-base-1")
                    .with_image("demo-base:1")
                    .with_source(key("github.com example-corp/other")),
                // 2: 폴더의 원격이 거르개의 저장소입니다.
                ctr("demo-data-db-1")
                    .in_stack("demo-data")
                    .with_image("postgres:16")
                    .in_dir("/srv/demo-data"),
                // 3: 폴더의 원격의 주인이 거르개의 주인입니다. 저장소의 아래 폴더인 폴더입니다.
                ctr("demo-docs-web-1")
                    .in_stack("demo-docs")
                    .with_image("nginx:1")
                    .in_dir("/srv/demo-mono/docs"),
                // 4: 소스 라벨도 폴더의 원격도 개인 저장소입니다.
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image("ghcr.io/demo/demo-blog:1.4")
                    .with_source(key("github.com demo/demo-blog"))
                    .in_dir("/srv/demo-blog"),
                // 5: 신원이 없습니다.
                ctr("demo-cache-1").with_image("redis:7"),
            ],
            vec![
                folder("/srv/demo-data").with_remote(key("github.com example-corp/demo-work")),
                folder("/srv/demo-mono/docs")
                    .with_remote(key("github.com example-corp/other"))
                    .under_parent(),
                folder("/srv/demo-blog").with_remote(key("github.com demo/demo-blog")),
            ],
        );
        // 넷은 걸린 컨테이너가 아니지만 그 묶음은 가립니다. 남은 묶음에서만 보는 값입니다.
        for (i, c) in read.containers.iter().enumerate().take(4) {
            assert!(guard.withholds(&[i], &read), "{i}");
            assert!(!guard.catches(c), "{i}");
        }
        // 개인 저장소의 것과 신원이 없는 것은 가리지 않습니다.
        assert!(!guard.withholds(&[4], &read));
        assert!(!guard.withholds(&[5], &read));
        assert!(!guard.withholds(&[4, 5], &read));
        // 컨테이너 하나만 닿아도 묶음째입니다. 닿는 컨테이너가 묶음의 맨 앞이 아니어도 같습니다.
        assert!(guard.withholds(&[2, 4, 5], &read));
        assert!(guard.withholds(&[4, 5, 2], &read));

        // 주인이 개인 계정인 저장소를 회사 프로젝트로 등록했습니다. 거르개에 주인이 없어도 저장소 규칙이 가립니다.
        let side = company("demo-side", Some("https://github.com/demo/demo-side.git"));
        let repo_only = build_guard(&[&side], &[], &logins(&["demo"]));
        let read = answer(
            vec![
                ctr("demo-x-1").with_source(key("github.com demo/demo-side")),
                ctr("demo-y-1").in_dir("/srv/demo-y"),
                ctr("demo-z-1").with_source(key("github.com demo/demo-side-api")),
            ],
            vec![folder("/srv/demo-y").with_remote(key("github.com demo/demo-side"))],
        );
        assert!(repo_only.withholds(&[0], &read));
        assert!(repo_only.withholds(&[1], &read));
        assert!(!repo_only.withholds(&[2], &read));
    }

    #[test]
    fn a_withheld_group_goes_whole_and_counts_its_containers() {
        let guard = work_guard();
        let read = answer(
            vec![
                // 묶음 demo-misc: 이름이 demo-work인 컨테이너 하나와 DB 컨테이너입니다.
                ctr("demo-work")
                    .in_stack("demo-misc")
                    .with_image("demo-misc:1"),
                ctr("demo-misc-db-1")
                    .in_stack("demo-misc")
                    .with_image("postgres:16"),
                // 묶음 demo-tool: 걸린 컨테이너는 없고 소스 라벨의 열쇠가 거르개의 저장소입니다.
                ctr("demo-tool-app-1")
                    .in_stack("demo-tool")
                    .with_image("demo-tool:1")
                    .with_source(key("github.com example-corp/demo-work")),
                ctr("demo-tool-db-1")
                    .in_stack("demo-tool")
                    .with_image("postgres:16"),
                ctr("demo-tool-cache-1")
                    .in_stack("demo-tool")
                    .with_image("redis:7"),
            ],
            vec![],
        );
        let leftover = [rest(&[0, 1], false), rest(&[2, 3, 4], false)];
        let unsorted = [false, false];
        let caught = caught_by_name(&read, &["demo-work"]);
        // 걸린 컨테이너가 든 묶음은 DB 컨테이너까지 묶음째 가리고 하나씩 셉니다.
        let first = sift(&guard, &leftover[..1], &unsorted[..1], &caught, &read);
        assert_eq!(
            first,
            Sifted {
                shown: vec![],
                withheld: 2,
                dropped: vec![0, 1],
            }
        );
        // 걸린 컨테이너 없이 세 규칙에만 걸린 묶음도 같습니다.
        let both = sift(&guard, &leftover, &unsorted, &caught, &read);
        assert_eq!(
            both,
            Sifted {
                shown: vec![],
                withheld: 5,
                dropped: vec![0, 1, 2, 3, 4],
            }
        );
    }

    #[test]
    fn a_caught_fragment_of_a_linked_bundle_counts_one() {
        let guard = work_guard();
        let read = answer(
            vec![
                // 프로젝트에 이어져 남은 것에 없는 컨테이너입니다.
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image("ghcr.io/demo/demo-blog:1.4"),
                ctr("demo-blog-agent-1")
                    .in_stack("demo-blog")
                    .with_image("registry.example.com/example-corp/agent:2"),
            ],
            vec![],
        );
        // 이어진 묶음에서 걸린 컨테이너만 남은 조각입니다. 가르지 못한 묶음이 아닙니다.
        let leftover = [rest(&[1], true)];
        let unsorted = [false];
        let caught = caught_by_name(&read, &["demo-blog-agent-1"]);
        assert_eq!(
            sift(&guard, &leftover, &unsorted, &caught, &read),
            Sifted {
                shown: vec![],
                withheld: 1,
                dropped: vec![1],
            }
        );
    }

    #[test]
    fn an_unsorted_group_that_is_withheld_drops_only_its_caught_containers() {
        let guard = work_guard();
        // 걸린 컨테이너 하나가 든 묶음입니다. 두 부름은 unsorted만 다릅니다.
        let read = answer(
            vec![
                ctr("demo-prod-web-1")
                    .in_stack("demo-prod")
                    .with_image("demo-prod-web:1"),
                ctr("demo-prod-db-1")
                    .in_stack("demo-prod")
                    .with_image("postgres:16"),
                ctr("demo-prod-agent-1")
                    .in_stack("demo-prod")
                    .with_image("registry.example.com/example-corp/agent:2"),
            ],
            vec![],
        );
        let leftover = [rest(&[0, 1, 2], false)];
        let caught = caught_by_name(&read, &["demo-prod-agent-1"]);
        // 가르지 못한 채 가린 묶음에서는 걸린 컨테이너만 지난 줄에서 뺍니다.
        assert_eq!(
            sift(&guard, &leftover, &[true], &caught, &read),
            Sifted {
                shown: vec![],
                withheld: 3,
                dropped: vec![2],
            }
        );
        assert_eq!(
            sift(&guard, &leftover, &[false], &caught, &read),
            Sifted {
                shown: vec![],
                withheld: 3,
                dropped: vec![0, 1, 2],
            }
        );

        // 묶음 이름이 demo-work인 묶음입니다. 모두 걸린 컨테이너라 모두 뺍니다.
        let read = answer(
            vec![
                ctr("demo-work-web-1").in_stack("demo-work"),
                ctr("demo-work-db-1")
                    .in_stack("demo-work")
                    .with_image("postgres:16"),
                ctr("demo-work-cache-1")
                    .in_stack("demo-work")
                    .with_image("redis:7"),
            ],
            vec![],
        );
        let leftover = [rest(&[0, 1, 2], false)];
        assert_eq!(
            sift(&guard, &leftover, &[true], &[true, true, true], &read),
            Sifted {
                shown: vec![],
                withheld: 3,
                dropped: vec![0, 1, 2],
            }
        );

        // 걸린 컨테이너가 없는 묶음입니다. 가리되 지난 줄에서 뺄 것은 없습니다.
        let read = answer(
            vec![
                ctr("demo-tool-app-1")
                    .in_stack("demo-tool")
                    .with_source(key("github.com example-corp/demo-work")),
                ctr("demo-tool-db-1")
                    .in_stack("demo-tool")
                    .with_image("postgres:16"),
            ],
            vec![],
        );
        let leftover = [rest(&[0, 1], false)];
        assert_eq!(
            sift(&guard, &leftover, &[true], &nobody(&read), &read),
            Sifted {
                shown: vec![],
                withheld: 2,
                dropped: vec![],
            }
        );
    }

    #[test]
    fn groups_that_pass_are_shown_in_the_order_given() {
        let guard = work_guard();
        let read = answer(
            vec![
                ctr("demo-zeta-web-1")
                    .in_stack("demo-zeta")
                    .with_image("nginx:1"),
                ctr("demo-zeta-db-1")
                    .in_stack("demo-zeta")
                    .with_image("postgres:16"),
                ctr("demo-work"),
                ctr("demo-alpha-1").with_image("redis:7"),
                ctr("demo-misc-app-1")
                    .in_stack("demo-misc")
                    .with_image("demo-misc:1"),
                ctr("demo-misc-db-1")
                    .in_stack("demo-misc")
                    .with_image("postgres:16"),
            ],
            vec![],
        );
        let leftover = [
            rest(&[0, 1], false),
            rest(&[2], false),
            rest(&[3], false),
            rest(&[4, 5], false),
        ];
        let unsorted = [true, false, false, false];
        // 받은 차례입니다. 이름 순으로 다시 세우지 않고, 가르지 못한 묶음도 가리지 않았으면 보이는 쪽에 남습니다.
        let caught = caught_by_name(&read, &["demo-work"]);
        assert_eq!(
            sift(&guard, &leftover, &unsorted, &caught, &read),
            Sifted {
                shown: vec![
                    rest(&[0, 1], false),
                    rest(&[3], false),
                    rest(&[4, 5], false)
                ],
                withheld: 1,
                dropped: vec![2],
            }
        );
        // 표시가 참인 컨테이너가 든 묶음은 거르개가 그 글을 몰라도 보이는 쪽에 남지 않습니다.
        let caught = caught_by_name(&read, &["demo-work", "demo-misc-db-1"]);
        assert_eq!(
            sift(&guard, &leftover, &unsorted, &caught, &read),
            Sifted {
                shown: vec![rest(&[0, 1], false), rest(&[3], false)],
                withheld: 3,
                dropped: vec![2, 4, 5],
            }
        );
    }

    #[test]
    fn an_empty_guard_leaves_every_leftover_bundle_shown() {
        let read = answer(
            vec![
                ctr("demo-work-web-1")
                    .in_stack("demo-work")
                    .with_image("ghcr.io/example-corp/demo-work:1"),
                ctr("demo-work-db-1")
                    .in_stack("demo-work")
                    .with_image("postgres:16"),
                ctr("demo-tool-1")
                    .with_image("demo-tool:1")
                    .with_source(key("github.com example-corp/demo-work")),
            ],
            vec![],
        );
        let leftover = [rest(&[0, 1], false), rest(&[2], false)];
        let unsorted = [false, false];
        // 가득 찬 거르개는 둘을 다 가립니다. 아래의 "가리지 않음"이 빈말이 아니게 합니다.
        let caught = caught_by_name(&read, &["demo-work-web-1", "demo-work-db-1"]);
        assert_eq!(
            sift(&work_guard(), &leftover, &unsorted, &caught, &read),
            Sifted {
                shown: vec![],
                withheld: 3,
                dropped: vec![0, 1, 2],
            }
        );
        let blog = project("demo-blog", Some(BLOG_REMOTE));
        for empty in [
            Guard::default(),
            build_guard(&[], &[&blog], &logins(&["demo"])),
            build_guard(&[], &[], &logins(&[])),
        ] {
            assert_eq!(
                sift(&empty, &leftover, &unsorted, &nobody(&read), &read),
                Sifted {
                    shown: vec![rest(&[0, 1], false), rest(&[2], false)],
                    withheld: 0,
                    dropped: vec![],
                }
            );
            assert!(!empty.withholds(&[0, 1], &read));
            assert!(!empty.withholds(&[2], &read));
        }
    }

    #[test]
    fn a_bundle_of_an_image_owner_the_guard_does_not_know_stays_shown() {
        let guard = work_guard();
        let read = answer(
            vec![
                ctr("demo-tool-1")
                    .with_image("ghcr.io/example-org/demo-tool:1")
                    .with_source(key("github.com example-org/demo-tool")),
                ctr("demo-kit-1").with_image("ghcr.io/example-corp/demo-kit:1"),
            ],
            vec![],
        );
        assert!(guard.withholds(&[1], &read));
        assert!(!guard.withholds(&[0], &read));
        let leftover = [rest(&[0], false), rest(&[1], false)];
        let unsorted = [false, false];
        let caught = caught_by_name(&read, &["demo-kit-1"]);
        assert_eq!(
            sift(&guard, &leftover, &unsorted, &caught, &read),
            Sifted {
                shown: vec![rest(&[0], false)],
                withheld: 1,
                dropped: vec![1],
            }
        );
    }

    #[test]
    fn a_project_whose_would_be_container_is_caught_is_hidden() {
        let blog = project("demo-blog", Some(BLOG_REMOTE));
        let bare = project("demo-blog", None);
        let shop = project("demo-shop", Some("https://github.com/demo/demo-shop.git"));
        // 걸린 컨테이너의 소스 라벨이 개인 저장소입니다.
        let labelled = answer(
            vec![
                ctr("demo-x-web-1")
                    .in_stack("demo-x")
                    .with_image("ghcr.io/example-corp/demo-work:1")
                    .with_source(key("github.com demo/demo-blog")),
                ctr("demo-x-db-1")
                    .in_stack("demo-x")
                    .with_image("postgres:16"),
            ],
            vec![],
        );
        // 묶음 이름으로 걸린 묶음의 이미지가 개인 저장소입니다.
        let named = answer(
            vec![
                ctr("demo-work-blog-1")
                    .in_stack("demo-work")
                    .with_image("ghcr.io/demo/demo-blog:1.4"),
                ctr("demo-work-db-1")
                    .in_stack("demo-work")
                    .with_image("postgres:16"),
            ],
            vec![],
        );
        // 걸린 컨테이너의 폴더가 개인 저장소의 아래 폴더입니다.
        let foldered = answer(
            vec![ctr("demo-work").in_dir("/srv/demo-blog")],
            vec![
                folder("/srv/demo-blog")
                    .with_remote(key("github.com demo/demo-blog"))
                    .under_parent(),
            ],
        );
        // 묶음 이름과 컨테이너 이름이 프로젝트의 이름입니다.
        let by_name = answer(
            vec![
                ctr("demo-blog-agent-1")
                    .in_stack("Demo-Blog")
                    .with_image("registry.example.com/example-corp/agent:2"),
                ctr("demo-blog").with_image("registry.example.com/example-corp/agent:2"),
            ],
            vec![],
        );
        // 소스 라벨, 이미지, 폴더의 원격이 그 프로젝트의 저장소입니다.
        assert!(hidden_from(
            &blog,
            &caught_by_name(&labelled, &["demo-x-web-1"]),
            &labelled
        ));
        assert!(hidden_from(&blog, &[true, true], &named));
        assert!(hidden_from(&blog, &[true], &foldered));
        // 묶음 이름은 대소문자만 다릅니다. 컨테이너 이름도 봅니다.
        assert!(hidden_from(&bare, &[true, false], &by_name));
        assert!(hidden_from(&bare, &[false, true], &by_name));
        // 걸린 컨테이너가 그 프로젝트와 닿지 않습니다.
        assert!(!hidden_from(
            &shop,
            &caught_by_name(&labelled, &["demo-x-web-1"]),
            &labelled
        ));
        // 원격 없이 등록한 프로젝트는 신원으로 닿지 않고 이름도 다릅니다.
        assert!(!hidden_from(
            &bare,
            &caught_by_name(&labelled, &["demo-x-web-1"]),
            &labelled
        ));
        // 닿는 컨테이너가 걸리지 않았거나 걸린 것이 닿지 않는 컨테이너입니다.
        assert!(!hidden_from(&blog, &nobody(&labelled), &labelled));
        assert!(!hidden_from(
            &blog,
            &caught_by_name(&labelled, &["demo-x-db-1"]),
            &labelled
        ));
        assert!(!hidden_from(&bare, &[false, false], &by_name));
        // 이름으로 시작만 하는 것은 닿지 않습니다.
        assert!(!hidden_from(
            &project("demo-blog-agent", None),
            &[true, true],
            &by_name
        ));
    }

    #[test]
    fn the_last_row_loses_dropped_containers_by_name() {
        // 지난 줄의 두 컨테이너가 이번에 묶음 이름 demo-work로 둘 다 걸렸습니다.
        let read = answer(
            vec![
                ctr("demo-work-api-1").in_stack("demo-work"),
                ctr("demo-work-blog-1").in_stack("demo-work"),
            ],
            vec![],
        );
        let folders = dirs(&[Some("~/srv/demo-work"), Some("~/srv/demo-work")]);
        let row = last_row(
            vec![dir_row("~/srv/demo-work")],
            vec![
                stored("demo-work-api-1", None),
                stored("demo-work-blog-1", None),
            ],
        );
        // 둘 다 빼면 컨테이너가 남지 않고, 그 둘만 쓰던 폴더 줄도 빠집니다.
        let emptied = strip_last_row(row.clone(), &[0, 1], &read, &folders);
        assert_eq!(
            emptied,
            DeployedProject {
                folders: vec![],
                containers: vec![],
                ..row.clone()
            }
        );
        // 하나만 빼면 그 하나만 빠집니다. 남는 컨테이너가 이번 답에서 같은 폴더를 쓰므로 폴더 줄은 남습니다.
        let one = strip_last_row(row.clone(), &[0], &read, &folders);
        assert_eq!(
            one,
            DeployedProject {
                containers: vec![stored("demo-work-blog-1", None)],
                ..row
            }
        );
        // 이름이 글자까지 같은 것만 뺍니다. 그 이름의 앞부분이거나 그 이름으로 시작만 하는 컨테이너는 남습니다.
        let near = last_row(
            vec![],
            vec![
                stored("demo-work-api", None),
                stored("demo-work-api-10", None),
            ],
        );
        assert_eq!(strip_last_row(near.clone(), &[0], &read, &folders), near);
        // 대소문자만 다른 이름도 다른 컨테이너입니다. 남는 쪽은 이번 답에 없어 그 폴더를 쓰는 것으로 치지 않습니다.
        let cased = last_row(
            vec![dir_row("~/srv/demo-work")],
            vec![
                stored("Demo-Work-Api-1", None),
                stored("demo-work-api-1", None),
            ],
        );
        assert_eq!(
            strip_last_row(cased.clone(), &[0], &read, &folders),
            DeployedProject {
                folders: vec![],
                containers: vec![stored("Demo-Work-Api-1", None)],
                ..cased
            }
        );
    }

    #[test]
    fn a_folder_only_a_dropped_container_used_goes_with_it() {
        let read = answer(
            vec![
                ctr("demo-prod-web-1").in_stack("demo-prod"),
                ctr("demo-work-worker-1")
                    .in_stack("demo-work")
                    .with_image("ghcr.io/demo/demo-blog:1.4"),
            ],
            vec![],
        );
        let folders = dirs(&[Some("~/srv/demo-prod"), Some("~/srv/demo-work")]);
        let row = last_row(
            vec![dir_row("~/srv/demo-prod"), dir_row("~/srv/demo-work")],
            vec![
                stored("demo-prod-web-1", None),
                stored("demo-work-worker-1", Some("ghcr.io/demo/demo-blog:1.4")),
            ],
        );
        assert_eq!(
            strip_last_row(row.clone(), &[1], &read, &folders),
            DeployedProject {
                folders: vec![dir_row("~/srv/demo-prod")],
                containers: vec![stored("demo-prod-web-1", None)],
                ..row
            }
        );
    }

    #[test]
    fn a_folder_a_remaining_container_still_uses_stays() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1").in_stack("demo-blog"),
                ctr("demo-blog-agent-1")
                    .in_stack("demo-blog")
                    .with_image("registry.example.com/example-corp/agent:2"),
            ],
            vec![],
        );
        let row = last_row(
            vec![dir_row("~/srv/demo-blog")],
            vec![
                stored(
                    "demo-blog-agent-1",
                    Some("registry.example.com/example-corp/agent:2"),
                ),
                stored("demo-blog-web-1", None),
            ],
        );
        // 남는 컨테이너가 이번 답에서 같은 폴더를 쓰므로 폴더 줄이 남습니다.
        let folders = dirs(&[Some("~/srv/demo-blog"), Some("~/srv/demo-blog")]);
        assert_eq!(
            strip_last_row(row.clone(), &[1], &read, &folders),
            DeployedProject {
                containers: vec![stored("demo-blog-web-1", None)],
                ..row.clone()
            }
        );
        // 남는 컨테이너가 이번 답에서 다른 폴더를 씁니다.
        let folders = dirs(&[Some("~/srv/demo-blog-next"), Some("~/srv/demo-blog")]);
        assert_eq!(
            strip_last_row(row.clone(), &[1], &read, &folders),
            DeployedProject {
                folders: vec![],
                containers: vec![stored("demo-blog-web-1", None)],
                ..row.clone()
            }
        );
        // 남는 컨테이너가 이번 답에 없으면 그 폴더를 쓰는 것으로 치지 않습니다. 컨테이너는 줄에 남습니다.
        let alone = answer(
            vec![
                ctr("demo-blog-agent-1")
                    .in_stack("demo-blog")
                    .with_image("registry.example.com/example-corp/agent:2"),
            ],
            vec![],
        );
        let folders = dirs(&[Some("~/srv/demo-blog")]);
        assert_eq!(
            strip_last_row(row.clone(), &[0], &alone, &folders),
            DeployedProject {
                folders: vec![],
                containers: vec![stored("demo-blog-web-1", None)],
                ..row
            }
        );
    }

    #[test]
    fn a_folder_row_goes_even_when_its_container_already_left_the_row() {
        let read = answer(
            vec![
                ctr("demo-prod-web-1").in_stack("demo-prod"),
                ctr("demo-work-worker-1").in_stack("demo-work"),
            ],
            vec![],
        );
        // 빼는 컨테이너의 이름은 지난 줄에 이미 없습니다.
        let row = last_row(
            vec![dir_row("~/srv/demo-prod"), dir_row("~/srv/demo-work")],
            vec![stored("demo-prod-web-1", None)],
        );
        let folders = dirs(&[Some("~/srv/demo-prod"), Some("~/srv/demo-work")]);
        assert_eq!(
            strip_last_row(row.clone(), &[1], &read, &folders),
            DeployedProject {
                folders: vec![dir_row("~/srv/demo-prod")],
                ..row.clone()
            }
        );
        // 빼는 컨테이너의 폴더 글이 없으면 어느 폴더 줄도 빼지 않습니다.
        let folders = dirs(&[Some("~/srv/demo-prod"), None]);
        assert_eq!(strip_last_row(row.clone(), &[1], &read, &folders), row);
    }

    #[test]
    fn a_folder_used_this_time_only_by_containers_outside_the_row_goes() {
        // 걸린 컨테이너와, 가르지 못한 채 보이는 묶음의 컨테이너가 같은 폴더를 씁니다. 둘 다 지난 줄에 없습니다.
        let read = answer(
            vec![
                ctr("demo-blog-agent-1")
                    .in_stack("demo-blog-live")
                    .with_image("registry.example.com/example-corp/agent:2"),
                ctr("demo-misc-web-1").in_stack("demo-misc"),
            ],
            vec![],
        );
        let folders = dirs(&[Some("~/srv/demo-shared"), Some("~/srv/demo-shared")]);
        let row = last_row(
            vec![dir_row("~/srv/demo-shared")],
            vec![stored("demo-blog-web-1", None)],
        );
        // 빼지 않는 컨테이너가 그 폴더를 써도, 줄에 남은 컨테이너가 아니면 그 폴더 줄은 빠집니다.
        assert_eq!(
            strip_last_row(row.clone(), &[0], &read, &folders),
            DeployedProject {
                folders: vec![],
                ..row
            }
        );
    }

    #[test]
    fn the_rest_of_the_last_row_stays_as_it_was() {
        let read = answer(
            vec![
                ctr("demo-prod-web-1").in_stack("demo-prod"),
                ctr("demo-prod-db-1")
                    .in_stack("demo-prod")
                    .with_image("postgres:16"),
                ctr("demo-prod-agent-1")
                    .in_stack("demo-prod")
                    .with_image("registry.example.com/example-corp/agent:2"),
            ],
            vec![],
        );
        let folders = dirs(&[
            Some("~/srv/demo-prod"),
            Some("~/srv/demo-prod"),
            Some("~/srv/demo-prod"),
        ]);
        let row = last_row(
            vec![dir_row("~/srv/demo-prod")],
            vec![
                stored("demo-prod-db-1", Some("postgres:16")),
                DeployedContainer {
                    commit: Some("4f2a9c1".to_string()),
                    ..stored("demo-prod-web-1", Some("demo-prod-web:4f2a9c1"))
                },
            ],
        );
        // 커밋을 말하던 컨테이너를 빼도 이은 길, 마지막으로 본 때, 커밋, 견준 끝, 남은 폴더 줄은 지난 값 그대로입니다.
        assert_eq!(
            strip_last_row(row.clone(), &[0], &read, &folders),
            DeployedProject {
                containers: vec![stored("demo-prod-db-1", Some("postgres:16"))],
                ..row.clone()
            }
        );
        // 가르지 못한 채 가린 묶음에서는 걸린 컨테이너만 옵니다. 그 이름은 지난 줄에 없고
        // 그 폴더는 남는 컨테이너가 이번 답에서 쓰므로 줄 전체가 그대로입니다.
        assert_eq!(strip_last_row(row.clone(), &[2], &read, &folders), row);
        assert_eq!(strip_last_row(row.clone(), &[], &read, &folders), row);
    }
}
