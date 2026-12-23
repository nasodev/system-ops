// 읽은 컨테이너를 등록한 프로젝트에 잇습니다.

use crate::config::ProjectConfig;
use crate::deploy::{Ident, StackKey, ident, stack_key, stacks};
use crate::reach::deploy::DeployRead;
use crate::repo_key::same_name;
use crate::repo_ref::{RepoRef, parse_remote};
use crate::report::LinkedBy;

// 잇기의 끝입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Linked {
    // 받은 프로젝트와 같은 차례, 같은 길이입니다. 이어진 것이 없어도 한 자리를 둡니다.
    pub projects: Vec<LinkedProject>,
    // 어느 프로젝트에도 붙지 않은 컨테이너를 묶음대로 모은 것입니다. 묶음의 차례는 stacks의 차례입니다.
    pub leftover: Vec<Leftover>,
}

// 프로젝트 하나에 이은 것입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedProject {
    // 직접 이어진 컨테이너의 방법 가운데 가장 센 것입니다. 없으면 이 서버에서 찾지 못한 줄입니다.
    pub linked_by: Option<LinkedBy>,
    // 직접 이어진 것과 곁 컨테이너입니다. 자리 번호의 오름차순입니다.
    pub containers: Vec<LinkedContainer>,
    // 그 컨테이너들의 폴더(서버의 절대 경로)입니다. 겹침 없이 글자 순입니다.
    pub folders: Vec<String>,
    // 걸린 컨테이너 가운데 이미지가 이 프로젝트의 저장소인 것이 있습니다. 원격 없이 등록했으면 늘 거짓입니다.
    pub caught_on_image: bool,
}

// 줄에 든 컨테이너 하나입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedContainer {
    // 읽은 답의 containers 안의 자리 번호입니다.
    pub index: usize,
    // 이은 방법입니다. None이면 곁 컨테이너라 커밋을 고를 때 끼지 않습니다.
    pub by: Option<LinkedBy>,
}

// 묶음 하나에서 어느 프로젝트에도 붙지 않은 컨테이너입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leftover {
    // 자리 번호의 오름차순입니다. 걸린 컨테이너도 듭니다.
    pub members: Vec<usize>,
    // 이어진 묶음에서 남은 조각입니다. 가르지 못한 묶음으로 세지 않습니다.
    pub of_linked_stack: bool,
}

// 컨테이너를 프로젝트에 잇습니다. caught는 read.containers와 길이가 같은 걸린 컨테이너의 표시입니다.
// 걸린 컨테이너는 잇거나 곁으로 붙이지 않고 남은 것에 묶음대로 넣습니다.
pub fn link(projects: &[&ProjectConfig], read: &DeployRead, caught: &[bool]) -> Linked {
    let refs: Vec<Option<RepoRef>> = projects
        .iter()
        .map(|project| project.remote.as_deref().and_then(parse_remote))
        .collect();
    let idents: Vec<Ident> = read.containers.iter().map(|c| ident(c, read)).collect();
    let stack_list = stacks(read);

    // 원격으로 잇습니다. 컨테이너는 맞는 모든 프로젝트에 이어집니다.
    let mut rows: Vec<Vec<LinkedContainer>> = vec![Vec::new(); projects.len()];
    for (index, id) in idents.iter().enumerate() {
        if caught[index] {
            continue;
        }
        for (row, project_ref) in rows.iter_mut().zip(&refs) {
            if let Some(project_ref) = project_ref
                && let Some(by) = remote_way(id, project_ref)
            {
                row.push(LinkedContainer {
                    index,
                    by: Some(by),
                });
            }
        }
    }

    // 곁 컨테이너: 원격으로 이어진 컨테이너가 있는 묶음에서 어느 프로젝트에도 이어지지 않은 것을,
    // 그 묶음에서 이어진 모든 프로젝트의 줄에 붙입니다.
    let direct = attached(&rows, read.containers.len());
    for stack in &stack_list {
        let sides: Vec<usize> = stack
            .iter()
            .copied()
            .filter(|&index| !caught[index] && !direct[index])
            .collect();
        for row in &mut rows {
            if row.iter().any(|c| stack.contains(&c.index)) {
                row.extend(
                    sides
                        .iter()
                        .map(|&index| LinkedContainer { index, by: None }),
                );
            }
        }
    }

    // 이름으로: 원격으로 하나도 이어지지 않은 프로젝트와 어느 줄에도 닿지 않은 묶음 사이에서만 잇습니다.
    // 묶음 이름이 맞으면 묶음의 걸리지 않은 컨테이너 모두를, 컨테이너 이름이 맞으면 그 컨테이너만 잇습니다.
    let open: Vec<bool> = rows.iter().map(Vec::is_empty).collect();
    let touched = attached(&rows, read.containers.len());
    let mut by_name: Vec<(usize, LinkedContainer)> = Vec::new();
    for stack in &stack_list {
        if stack.iter().any(|&index| touched[index]) {
            continue;
        }
        let free: Vec<usize> = stack
            .iter()
            .copied()
            .filter(|&index| !caught[index])
            .collect();
        let whole = match stack_key(read, stack[0]) {
            StackKey::Compose(name) => named(projects, name).filter(|&p| open[p]),
            StackKey::Lone(_) => None,
        };
        if let Some(p) = whole {
            by_name.extend(free.iter().map(|&index| {
                let by = Some(LinkedBy::ComposeName);
                (p, LinkedContainer { index, by })
            }));
        }
        for &index in &free {
            if let Some(p) = named(projects, &read.containers[index].name).filter(|&p| open[p])
                && whole != Some(p)
            {
                let by = Some(LinkedBy::ContainerName);
                by_name.push((p, LinkedContainer { index, by }));
            }
        }
    }
    for (p, c) in by_name {
        rows[p].push(c);
    }

    // 남은 것: 묶음마다 어느 줄에도 붙지 않은 컨테이너(걸린 컨테이너 포함)를 하나로 모읍니다.
    let taken = attached(&rows, read.containers.len());
    let holds = holding(&rows, read.containers.len());
    let leftover = stack_list
        .iter()
        .filter_map(|stack| {
            let members: Vec<usize> = stack
                .iter()
                .copied()
                .filter(|&index| !taken[index])
                .collect();
            let of_linked_stack = stack.iter().any(|&index| holds[index]);
            (!members.is_empty()).then_some(Leftover {
                members,
                of_linked_stack,
            })
        })
        .collect();

    let linked_projects = rows
        .into_iter()
        .zip(&refs)
        .map(|(mut containers, project_ref)| {
            containers.sort_by_key(|c| c.index);
            let linked_by = containers
                .iter()
                .filter_map(|c| c.by)
                .max_by_key(|&by| strength(by));
            let mut folders: Vec<String> = containers
                .iter()
                .filter_map(|c| read.containers[c.index].working_dir.clone())
                .collect();
            folders.sort();
            folders.dedup();
            let caught_on_image = project_ref.as_ref().is_some_and(|project_ref| {
                idents
                    .iter()
                    .zip(caught)
                    .any(|(id, &hit)| hit && id.img.as_ref() == Some(project_ref))
            });
            LinkedProject {
                linked_by,
                containers,
                folders,
                caught_on_image,
            }
        })
        .collect();
    Linked {
        projects: linked_projects,
        leftover,
    }
}

// 원격으로 잇는 방법입니다. 신원 셋을 src, img, dir 차례로 보아 처음 맞는 것입니다.
fn remote_way(id: &Ident, project_ref: &RepoRef) -> Option<LinkedBy> {
    if id.src.as_ref().is_some_and(|key| key.repo == *project_ref) {
        Some(LinkedBy::SourceLabel)
    } else if id.img.as_ref() == Some(project_ref) {
        Some(LinkedBy::ImageName)
    } else if id.dir.as_ref().is_some_and(|key| key.repo == *project_ref) {
        Some(LinkedBy::FolderRemote)
    } else {
        None
    }
}

// 어느 줄에든 든 컨테이너의 표시입니다. 읽은 답의 containers와 길이가 같습니다.
fn attached(rows: &[Vec<LinkedContainer>], len: usize) -> Vec<bool> {
    let mut seen = vec![false; len];
    for c in rows.iter().flatten() {
        seen[c.index] = true;
    }
    seen
}

// 이름이 name과 맞는 프로젝트의 자리입니다. ASCII 대소문자만 접어 견주고 다듬지 않습니다.
// 둘 이상 맞으면 글자까지 같은 것을, 그것도 없으면 아무도 고르지 않습니다. 이을 자격이 없는 프로젝트도 셉니다.
fn named(projects: &[&ProjectConfig], name: &str) -> Option<usize> {
    let matched: Vec<usize> = projects
        .iter()
        .enumerate()
        .filter(|(_, project)| same_name(&project.name, name))
        .map(|(p, _)| p)
        .collect();
    match matched.as_slice() {
        [only] => Some(*only),
        _ => matched.iter().copied().find(|&p| projects[p].name == name),
    }
}

// 묶음을 이은 것으로 치는 방법(원격 셋과 묶음 이름)으로 줄에 든 컨테이너의 표시입니다.
// 컨테이너 이름으로만 닿은 묶음은 이은 묶음이 아니라 그 나머지를 가르지 못한 묶음으로 셀 수 있게 둡니다.
fn holding(rows: &[Vec<LinkedContainer>], len: usize) -> Vec<bool> {
    let mut seen = vec![false; len];
    for c in rows.iter().flatten() {
        if c.by.is_some_and(|by| by != LinkedBy::ContainerName) {
            seen[c.index] = true;
        }
    }
    seen
}

// 센 차례입니다. 수가 클수록 셉니다. 받아 주는 낱말 other는 판정이 내지 않으므로 가장 약하게 둡니다.
// 낱말 타입에 Ord를 달지 않고 여기서 변형을 모두 적습니다.
fn strength(by: LinkedBy) -> u8 {
    match by {
        LinkedBy::SourceLabel => 5,
        LinkedBy::ImageName => 4,
        LinkedBy::FolderRemote => 3,
        LinkedBy::ComposeName => 2,
        LinkedBy::ContainerName => 1,
        LinkedBy::Other => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy::testkit::{answer, caught_by_name, ctr, folder, key, nobody, project};

    const BLOG_REMOTE: &str = "https://github.com/demo/demo-blog.git";
    const BLOG_KEY: &str = "github.com demo/demo-blog";
    const BLOG_IMAGE: &str = "ghcr.io/demo/demo-blog:1.4";
    const SHOP_REMOTE: &str = "git@github.com:demo/demo-shop.git";
    const SHOP_IMAGE: &str = "ghcr.io/demo/demo-shop:3";
    const DB_IMAGE: &str = "postgres:16";
    const SRC: Option<LinkedBy> = Some(LinkedBy::SourceLabel);
    const IMG: Option<LinkedBy> = Some(LinkedBy::ImageName);
    const DIR: Option<LinkedBy> = Some(LinkedBy::FolderRemote);
    const SIDE: Option<LinkedBy> = None;
    const COMPOSE: Option<LinkedBy> = Some(LinkedBy::ComposeName);
    const NAME: Option<LinkedBy> = Some(LinkedBy::ContainerName);

    fn blog() -> ProjectConfig {
        project("demo-blog", Some(BLOG_REMOTE))
    }

    fn shop() -> ProjectConfig {
        project("demo-shop", Some(SHOP_REMOTE))
    }

    // 줄 하나입니다. 컨테이너는 (자리 번호, 방법)으로 적고 caught_on_image는 거짓입니다.
    fn row(
        by: Option<LinkedBy>,
        containers: &[(usize, Option<LinkedBy>)],
        folders: &[&str],
    ) -> LinkedProject {
        LinkedProject {
            linked_by: by,
            containers: containers
                .iter()
                .map(|&(index, by)| LinkedContainer { index, by })
                .collect(),
            folders: folders.iter().map(|path| path.to_string()).collect(),
            caught_on_image: false,
        }
    }

    fn rest(members: &[usize], of_linked_stack: bool) -> Leftover {
        Leftover {
            members: members.to_vec(),
            of_linked_stack,
        }
    }

    #[test]
    fn links_by_source_label_and_attaches_the_rest_of_the_stack() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_source(key(BLOG_KEY))
                    .with_image("demo-blog-web:latest"),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog")
                    .with_image(DB_IMAGE),
                ctr("demo-proxy").with_image("nginx:1"),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &read, &nobody(&read));
        assert_eq!(linked.projects, vec![row(SRC, &[(0, SRC), (1, SIDE)], &[])]);
        assert_eq!(linked.leftover, vec![rest(&[2], false)]);
    }

    #[test]
    fn links_by_image_name_when_the_label_points_elsewhere() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_source(key("github.com demo/demo-base"))
                    .with_image(BLOG_IMAGE),
                ctr("demo-blog-worker-1")
                    .in_stack("demo-blog")
                    .with_image(BLOG_IMAGE),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog")
                    .with_image(DB_IMAGE),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &read, &nobody(&read));
        assert_eq!(
            linked.projects,
            vec![row(IMG, &[(0, IMG), (1, IMG), (2, SIDE)], &[])]
        );
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn links_by_folder_remote_even_under_a_parent_repository() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image("demo-blog-web:latest")
                    .in_dir("/srv/demo/blog"),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog")
                    .with_image(DB_IMAGE)
                    .in_dir("/srv/demo/blog"),
            ],
            vec![
                folder("/srv/demo/blog")
                    .with_remote(key(BLOG_KEY))
                    .under_parent(),
            ],
        );
        let linked = link(&[&blog()], &read, &nobody(&read));
        assert_eq!(
            linked.projects,
            vec![row(DIR, &[(0, DIR), (1, DIR)], &["/srv/demo/blog"])]
        );
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn reports_the_strongest_way_when_all_three_match() {
        let first = answer(
            vec![
                ctr("demo-blog-web-1")
                    .with_source(key(BLOG_KEY))
                    .with_image(BLOG_IMAGE)
                    .in_dir("/srv/demo-blog"),
            ],
            vec![folder("/srv/demo-blog").with_remote(key(BLOG_KEY))],
        );
        let linked = link(&[&blog()], &first, &nobody(&first));
        assert_eq!(
            linked.projects,
            vec![row(SRC, &[(0, SRC)], &["/srv/demo-blog"])]
        );
        assert!(linked.leftover.is_empty());

        let second = answer(
            vec![
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog")
                    .with_image(DB_IMAGE)
                    .in_dir("/srv/demo-blog"),
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image(BLOG_IMAGE)
                    .in_dir("/srv/demo-blog"),
            ],
            vec![folder("/srv/demo-blog").with_remote(key(BLOG_KEY))],
        );
        let linked = link(&[&blog()], &second, &nobody(&second));
        assert_eq!(
            linked.projects,
            vec![row(IMG, &[(0, DIR), (1, IMG)], &["/srv/demo-blog"])]
        );
        assert!(linked.leftover.is_empty());

        // 한 컨테이너는 이미지 이름으로만, 다른 컨테이너는 소스 라벨로만 이어지면 줄은 소스 라벨입니다.
        let third = answer(
            vec![
                ctr("demo-blog-worker").with_image(BLOG_IMAGE),
                ctr("demo-blog-web").with_source(key(BLOG_KEY)),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &third, &nobody(&third));
        assert_eq!(linked.projects, vec![row(SRC, &[(0, IMG), (1, SRC)], &[])]);
        assert!(linked.leftover.is_empty());

        // 원격으로 이어지지 않은 프로젝트에 묶음 이름과 컨테이너 이름이 함께 맞으면 줄은 묶음 이름입니다.
        let fourth = answer(
            vec![
                ctr("demo-blog-web-1").in_stack("demo-blog"),
                ctr("demo-blog"),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &fourth, &nobody(&fourth));
        assert_eq!(
            linked.projects,
            vec![row(COMPOSE, &[(0, COMPOSE), (1, NAME)], &[])]
        );
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn a_container_named_like_its_stack_and_the_project_is_listed_once() {
        let read = answer(vec![ctr("demo-blog").in_stack("demo-blog")], vec![]);
        let linked = link(&[&blog()], &read, &nobody(&read));
        // 묶음 이름으로 이미 이은 컨테이너는 컨테이너 이름으로 한 번 더 넣지 않습니다.
        assert_eq!(linked.projects, vec![row(COMPOSE, &[(0, COMPOSE)], &[])]);
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn two_subfolder_projects_share_the_same_containers() {
        let web = ProjectConfig {
            subdir: Some("web".to_string()),
            ..project("demo-web", Some("https://github.com/demo/demo-mono.git"))
        };
        let api = ProjectConfig {
            subdir: Some("api".to_string()),
            ..project("demo-api", Some("https://github.com/demo/demo-mono.git"))
        };
        let read = answer(
            vec![
                ctr("demo-mono-app-1")
                    .in_stack("demo-mono")
                    .with_image("ghcr.io/demo/demo-mono:2"),
                ctr("demo-mono-db-1")
                    .in_stack("demo-mono")
                    .with_image(DB_IMAGE),
            ],
            vec![],
        );
        let linked = link(&[&web, &api], &read, &nobody(&read));
        assert_eq!(
            linked.projects,
            vec![
                row(IMG, &[(0, IMG), (1, SIDE)], &[]),
                row(IMG, &[(0, IMG), (1, SIDE)], &[]),
            ]
        );
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn one_container_links_to_two_projects_by_different_ways() {
        let read = answer(
            vec![
                ctr("demo-app")
                    .with_source(key(BLOG_KEY))
                    .with_image(SHOP_IMAGE),
            ],
            vec![],
        );
        let linked = link(&[&blog(), &shop()], &read, &nobody(&read));
        assert_eq!(
            linked.projects,
            vec![row(SRC, &[(0, SRC)], &[]), row(IMG, &[(0, IMG)], &[])]
        );
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn one_project_spans_two_stacks_and_lists_both_folders() {
        let read = answer(
            vec![
                ctr("demo-blog-staging-web-1")
                    .in_stack("demo-blog-staging")
                    .with_image(BLOG_IMAGE)
                    .in_dir("/srv/demo-blog-staging"),
                ctr("demo-blog-staging-db-1")
                    .in_stack("demo-blog-staging")
                    .with_image(DB_IMAGE)
                    .in_dir("/srv/demo-blog-staging"),
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image(BLOG_IMAGE)
                    .in_dir("/srv/demo-blog"),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &read, &nobody(&read));
        assert_eq!(
            linked.projects,
            vec![row(
                IMG,
                &[(0, IMG), (1, SIDE), (2, IMG)],
                &["/srv/demo-blog", "/srv/demo-blog-staging"]
            )]
        );
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn side_containers_join_every_project_linked_in_the_stack() {
        let read = answer(
            vec![
                ctr("demo-pair-blog-1")
                    .in_stack("demo-pair")
                    .with_image(BLOG_IMAGE),
                ctr("demo-pair-shop-1")
                    .in_stack("demo-pair")
                    .with_image(SHOP_IMAGE),
                ctr("demo-pair-db-1")
                    .in_stack("demo-pair")
                    .with_image(DB_IMAGE),
            ],
            vec![],
        );
        let linked = link(&[&blog(), &shop()], &read, &nobody(&read));
        assert_eq!(
            linked.projects,
            vec![
                row(IMG, &[(0, IMG), (2, SIDE)], &[]),
                row(IMG, &[(1, IMG), (2, SIDE)], &[]),
            ]
        );
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn a_container_of_another_repository_is_a_side_container() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image(BLOG_IMAGE),
                ctr("demo-blog-cache-1")
                    .in_stack("demo-blog")
                    .with_image("ghcr.io/demo/demo-cache:1"),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &read, &nobody(&read));
        assert_eq!(linked.projects, vec![row(IMG, &[(0, IMG), (1, SIDE)], &[])]);
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn a_caught_container_is_neither_linked_nor_a_side_container() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image(BLOG_IMAGE),
                ctr("demo-blog-cache-1")
                    .in_stack("demo-blog")
                    .with_image("ghcr.io/demo/demo-cache:1"),
            ],
            vec![],
        );
        let linked = link(
            &[&blog()],
            &read,
            &caught_by_name(&read, &["demo-blog-cache-1"]),
        );
        assert_eq!(linked.projects, vec![row(IMG, &[(0, IMG)], &[])]);
        assert_eq!(linked.leftover, vec![rest(&[1], true)]);
    }

    #[test]
    fn an_undeclared_projects_image_is_left_over() {
        let read = answer(
            vec![ctr("demo-tools").with_image("ghcr.io/demo/demo-tools:1")],
            vec![],
        );
        let linked = link(&[&blog()], &read, &nobody(&read));
        assert_eq!(linked.projects, vec![row(None, &[], &[])]);
        assert_eq!(linked.leftover, vec![rest(&[0], false)]);
    }

    #[test]
    fn a_project_without_containers_stays_unlinked() {
        let read = answer(
            vec![
                ctr("demo-edge-nginx-1")
                    .in_stack("demo-edge")
                    .with_image("nginx:1"),
                ctr("demo-edge-certs-1")
                    .in_stack("demo-edge")
                    .with_image("demo-certs:2"),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &read, &nobody(&read));
        assert_eq!(linked.projects, vec![row(None, &[], &[])]);
        assert_eq!(linked.leftover, vec![rest(&[0, 1], false)]);
    }

    #[test]
    fn an_empty_answer_leaves_every_project_unlinked() {
        let read = answer(vec![], vec![]);
        let linked = link(&[&blog(), &shop()], &read, &nobody(&read));
        assert_eq!(
            linked.projects,
            vec![row(None, &[], &[]), row(None, &[], &[])]
        );
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn caught_containers_go_to_the_leftover_with_their_stack() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image(BLOG_IMAGE)
                    .in_dir("/srv/demo-blog"),
                ctr("demo-corp-agent")
                    .in_stack("demo-blog")
                    .with_image("ghcr.io/example-org/demo-agent:1")
                    .in_dir("/srv/demo-agent"),
                ctr("demo-corp-api-1").in_stack("demo-corp"),
                ctr("demo-corp-db-1").in_stack("demo-corp"),
                ctr("demo-corp-worker-1").in_stack("demo-corp"),
                ctr("demo-corp-cron"),
            ],
            vec![],
        );
        let caught = caught_by_name(
            &read,
            &[
                "demo-corp-agent",
                "demo-corp-api-1",
                "demo-corp-db-1",
                "demo-corp-cron",
            ],
        );
        let linked = link(&[&blog()], &read, &caught);
        assert_eq!(
            linked.projects,
            vec![row(IMG, &[(0, IMG)], &["/srv/demo-blog"])]
        );
        assert_eq!(
            linked.leftover,
            vec![rest(&[1], true), rest(&[2, 3, 4], false), rest(&[5], false)]
        );
    }

    #[test]
    fn every_project_gets_a_place_in_config_order() {
        let read = answer(vec![ctr("demo-blog-web-1").with_image(BLOG_IMAGE)], vec![]);
        let linked = link(
            &[&shop(), &blog(), &project("demo-tools", None)],
            &read,
            &nobody(&read),
        );
        assert_eq!(
            linked.projects,
            vec![
                row(None, &[], &[]),
                row(IMG, &[(0, IMG)], &[]),
                row(None, &[], &[]),
            ]
        );
        assert!(linked.leftover.is_empty());

        let linked = link(&[&blog(), &shop()], &read, &nobody(&read));
        assert_eq!(
            linked.projects,
            vec![row(IMG, &[(0, IMG)], &[]), row(None, &[], &[])]
        );
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn a_caught_container_of_the_projects_image_marks_the_project() {
        let same_image = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image(BLOG_IMAGE),
                ctr("demo-corp-web")
                    .in_stack("demo-blog")
                    .with_image(BLOG_IMAGE),
            ],
            vec![],
        );
        let linked = link(
            &[&blog()],
            &same_image,
            &caught_by_name(&same_image, &["demo-corp-web"]),
        );
        assert_eq!(
            linked.projects,
            vec![LinkedProject {
                caught_on_image: true,
                ..row(IMG, &[(0, IMG)], &[])
            }]
        );
        assert_eq!(linked.leftover, vec![rest(&[1], true)]);

        let other_image = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image(BLOG_IMAGE),
                ctr("demo-blog-agent-1")
                    .in_stack("demo-blog")
                    .with_image("ghcr.io/example-org/demo-agent:1"),
            ],
            vec![],
        );
        let linked = link(
            &[&blog()],
            &other_image,
            &caught_by_name(&other_image, &["demo-blog-agent-1"]),
        );
        assert_eq!(linked.projects, vec![row(IMG, &[(0, IMG)], &[])]);
        assert_eq!(linked.leftover, vec![rest(&[1], true)]);
    }

    #[test]
    fn a_project_without_a_remote_is_never_marked_by_a_caught_image() {
        let read = answer(
            vec![
                ctr("demo-notes-web-1")
                    .in_stack("demo-notes")
                    .with_image("demo-notes:81c07de"),
                ctr("demo-corp-cron")
                    .in_stack("demo-notes")
                    .with_image("registry.example.com/demo-cron:1"),
            ],
            vec![],
        );
        let linked = link(
            &[&project("demo-blog", None)],
            &read,
            &caught_by_name(&read, &["demo-corp-cron"]),
        );
        assert_eq!(linked.projects, vec![row(None, &[], &[])]);
        assert_eq!(linked.leftover, vec![rest(&[0, 1], false)]);
    }

    #[test]
    fn names_are_not_normalized() {
        let read = answer(
            vec![
                ctr("demo_blog-web-1")
                    .in_stack("demo_blog")
                    .with_image("demo-blog:1"),
                ctr("demo-blog-prod-web-1")
                    .in_stack("demo-blog-prod")
                    .with_image("demo-blog:1"),
                ctr("demo_blog"),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &read, &nobody(&read));
        assert_eq!(linked.projects, vec![row(None, &[], &[])]);
        assert_eq!(
            linked.leftover,
            vec![rest(&[0], false), rest(&[1], false), rest(&[2], false)]
        );
    }

    #[test]
    fn a_stack_linked_by_remote_is_not_offered_to_names() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image(SHOP_IMAGE),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog")
                    .with_image(DB_IMAGE),
            ],
            vec![],
        );
        let linked = link(&[&blog(), &shop()], &read, &nobody(&read));
        assert_eq!(
            linked.projects,
            vec![row(None, &[], &[]), row(IMG, &[(0, IMG), (1, SIDE)], &[])]
        );
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn name_link_is_the_last_resort() {
        let read = answer(
            vec![
                ctr("demo-blog-live-web-1")
                    .in_stack("demo-blog-live")
                    .with_image(BLOG_IMAGE),
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image("demo-blog:1"),
                ctr("demo-blog").with_image("demo-blog:1"),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &read, &nobody(&read));
        // 원격으로 이어진 프로젝트는 이름이 같은 묶음과 컨테이너가 있어도 이름으로 잇지 않습니다.
        assert_eq!(linked.projects, vec![row(IMG, &[(0, IMG)], &[])]);
        assert_eq!(linked.leftover, vec![rest(&[1], false), rest(&[2], false)]);
    }

    #[test]
    fn links_a_lone_container_by_its_name() {
        let read = answer(
            vec![
                ctr("demo-blog").with_image("demo-blog:1"),
                ctr("demo-proxy").with_image("nginx:1"),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &read, &nobody(&read));
        assert_eq!(linked.projects, vec![row(NAME, &[(0, NAME)], &[])]);
        assert_eq!(linked.leftover, vec![rest(&[1], false)]);
    }

    #[test]
    fn links_a_whole_stack_by_its_compose_name() {
        let first = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image("demo-blog-web:1")
                    .in_dir("/srv/demo-blog"),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog")
                    .with_image(DB_IMAGE)
                    .in_dir("/srv/demo-blog"),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &first, &nobody(&first));
        assert_eq!(
            linked.projects,
            vec![row(
                COMPOSE,
                &[(0, COMPOSE), (1, COMPOSE)],
                &["/srv/demo-blog"]
            )]
        );
        assert!(linked.leftover.is_empty());

        let second = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("Demo-Blog")
                    .with_image("demo-blog-web:1")
                    .in_dir("/srv/demo-blog"),
                ctr("demo-blog-db-1")
                    .in_stack("Demo-Blog")
                    .with_image(DB_IMAGE)
                    .in_dir("/srv/demo-blog"),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &second, &nobody(&second));
        assert_eq!(
            linked.projects,
            vec![row(
                COMPOSE,
                &[(0, COMPOSE), (1, COMPOSE)],
                &["/srv/demo-blog"]
            )]
        );
        assert!(linked.leftover.is_empty());

        // 한 컨테이너가 묶음 이름으로는 앞의 프로젝트에, 컨테이너 이름으로는 뒤의 프로젝트에 이어집니다.
        let third = answer(
            vec![
                ctr("demo-api").in_stack("demo-blog"),
                ctr("demo-blog-db-1").in_stack("demo-blog"),
            ],
            vec![],
        );
        let linked = link(
            &[&blog(), &project("demo-api", None)],
            &third,
            &nobody(&third),
        );
        assert_eq!(
            linked.projects,
            vec![
                row(COMPOSE, &[(0, COMPOSE), (1, COMPOSE)], &[]),
                row(NAME, &[(0, NAME)], &[]),
            ]
        );
        assert!(linked.leftover.is_empty());
    }

    #[test]
    fn a_container_name_inside_another_stack_links_only_that_container() {
        let read = answer(
            vec![
                ctr("demo-infra-db-1").in_stack("demo-infra"),
                ctr("demo-blog").in_stack("demo-infra"),
                ctr("demo-infra-proxy-1").in_stack("demo-infra"),
            ],
            vec![],
        );
        let linked = link(&[&blog()], &read, &nobody(&read));
        // 같은 묶음의 나머지는 곁 컨테이너로 붙지 않습니다.
        assert_eq!(linked.projects, vec![row(NAME, &[(1, NAME)], &[])]);
        assert_eq!(linked.leftover, vec![rest(&[0, 2], false)]);
    }

    #[test]
    fn names_differing_only_in_case_link_to_the_exact_one_or_none() {
        let upper = project("Demo-Blog", None);
        let lower = project("demo-blog", None);

        let first = answer(vec![ctr("demo-blog-web-1").in_stack("demo-blog")], vec![]);
        let linked = link(&[&upper, &lower], &first, &nobody(&first));
        assert_eq!(
            linked.projects,
            vec![row(None, &[], &[]), row(COMPOSE, &[(0, COMPOSE)], &[])]
        );
        assert!(linked.leftover.is_empty());

        let second = answer(vec![ctr("demo-blog-web-1").in_stack("DEMO-BLOG")], vec![]);
        let linked = link(&[&upper, &lower], &second, &nobody(&second));
        assert_eq!(
            linked.projects,
            vec![row(None, &[], &[]), row(None, &[], &[])]
        );
        assert_eq!(linked.leftover, vec![rest(&[0], false)]);

        // 글자까지 같은 프로젝트가 원격으로 이미 이어졌으면 대소문자만 다른 쪽에도 잇지 않습니다.
        let third = answer(
            vec![
                ctr("demo-blog-live-web-1")
                    .in_stack("demo-blog-live")
                    .with_image(BLOG_IMAGE),
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image("demo-blog:1"),
            ],
            vec![],
        );
        let linked = link(&[&upper, &blog()], &third, &nobody(&third));
        assert_eq!(
            linked.projects,
            vec![row(None, &[], &[]), row(IMG, &[(0, IMG)], &[])]
        );
        assert_eq!(linked.leftover, vec![rest(&[1], false)]);
    }

    #[test]
    fn a_project_without_a_remote_links_by_name_only() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_source(key(BLOG_KEY))
                    .with_image(BLOG_IMAGE),
                ctr("demo-x").with_image(BLOG_IMAGE),
            ],
            vec![],
        );
        let linked = link(&[&project("demo-blog", None)], &read, &nobody(&read));
        // 라벨과 이미지가 맞아도 원격 없이 등록한 프로젝트는 이름으로만 이어집니다.
        assert_eq!(linked.projects, vec![row(COMPOSE, &[(0, COMPOSE)], &[])]);
        assert_eq!(linked.leftover, vec![rest(&[1], false)]);
    }

    #[test]
    fn the_rest_of_a_linked_stack_is_marked() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image(BLOG_IMAGE),
                ctr("demo-corp-a").in_stack("demo-blog-live"),
                ctr("demo-notes-web-1").in_stack("demo-notes"),
                ctr("demo-corp-b").in_stack("demo-notes"),
                ctr("demo-shop").in_stack("demo-infra"),
                ctr("demo-infra-db-1").in_stack("demo-infra"),
                ctr("demo-corp-c").in_stack("demo-infra"),
            ],
            vec![],
        );
        let linked = link(
            &[
                &blog(),
                &project("demo-notes", None),
                &project("demo-shop", None),
            ],
            &read,
            &caught_by_name(&read, &["demo-corp-a", "demo-corp-b", "demo-corp-c"]),
        );
        assert_eq!(
            linked.projects,
            vec![
                row(IMG, &[(0, IMG)], &[]),
                row(COMPOSE, &[(2, COMPOSE)], &[]),
                row(NAME, &[(4, NAME)], &[]),
            ]
        );
        // 원격이나 묶음 이름으로 이은 묶음의 남은 조각은 참이고,
        // 컨테이너 이름으로만 닿은 묶음의 나머지는 걸린 컨테이너가 섞여도 거짓입니다.
        assert_eq!(
            linked.leftover,
            vec![rest(&[1], true), rest(&[3], true), rest(&[5, 6], false)]
        );
    }
}
