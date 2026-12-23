// 개인 보고서를 쓸 때마다 저장된 deploy 칸을 거르개에 다시 댑니다.

use crate::config::IdentityConfig;
use crate::deploy::guard::Guard;
use crate::registry::is_personal_owner;
use crate::repo_key::path_repo;
use crate::report::{DeployedProject, Report, UnregisteredDeploy, is_deploy};
use crate::rules::deploy::{container_id, mismatch_id, repo_token_id};

// 저장된 보고서의 장비 구역마다 deploy 칸을 그 서버의 거르개(guard_of가 구역 이름으로 줍니다)에 다시 댑니다.
// 그사이 바뀐 설정으로 가릴 것이 된 등록하지 않은 것의 줄과 프로젝트 줄의 컨테이너를 빼고, 뺀 컨테이너 수만큼
// withheld를 올립니다. 뺀 컨테이너의 결과와, 컨테이너가 하나도 남지 않은 줄의 deploy.mismatch·deploy.repo-token도 뺍니다.
// 남은 줄의 repo는 꼴이 바르고 주인이 개인 계정일 때만 둡니다. unsorted와 폴더 줄은 건드리지 않습니다.
pub fn keep_personal_deploy(
    mut report: Report,
    identity: &IdentityConfig,
    guard_of: &dyn Fn(&str) -> Guard,
) -> Report {
    let mut dropped = Vec::new();
    for section in &mut report.devices {
        let Some(deploy) = section.deploy.as_mut() else {
            continue;
        };
        let host = section.name.as_str();
        let guard = guard_of(host);
        let mut caught = 0;
        deploy.unregistered.retain(|row| {
            let hit = guard.catches_row(row);
            if hit {
                caught += row.containers.len();
            }
            !hit
        });
        for row in &mut deploy.unregistered {
            keep_personal_repo(row, identity);
        }
        for row in &mut deploy.projects {
            caught += drop_caught(row, &guard, host, &mut dropped);
        }
        deploy.withheld = deploy.withheld.saturating_add(count(caught));
    }
    report
        .findings
        .retain(|f| !(is_deploy(&f.id) && dropped.contains(&f.id)));
    report
}

// 프로젝트 줄에서 걸린 컨테이너를 빼고 그 결과의 이름을 dropped에 적습니다. 뺀 컨테이너의 수를 돌려줍니다.
// 컨테이너가 있던 줄이 비면 못 찾은 줄로 바꾸고(마지막으로 본 때는 그대로) 그 프로젝트의 deploy.mismatch와
// deploy.repo-token도 적습니다. 일부만 뺀 줄의 나머지 칸(이은 것, 커밋, 견준 끝, 폴더 줄)은 다음에 서버를 읽을 때 다시 만듭니다.
fn drop_caught(
    row: &mut DeployedProject,
    guard: &Guard,
    host: &str,
    dropped: &mut Vec<String>,
) -> usize {
    let had = row.containers.len();
    row.containers.retain(|c| {
        let hit = guard.catches_stored(&c.name, c.image.as_deref());
        if hit {
            dropped.push(container_id(host, &row.name, &c.name));
        }
        !hit
    });
    let left = row.containers.len();
    if had > 0 && left == 0 {
        dropped.push(mismatch_id(host, &row.name));
        dropped.push(repo_token_id(host, &row.name));
        *row = DeployedProject::not_found(&row.name, row.last_seen_at);
    }
    had - left
}

// 저장된 repo(주인/이름)를 읽지 못하거나(빈 조각, `.`, `..`) 주인이 개인 계정 목록에 없으면 repo와 repo_host를 비웁니다.
// 같은 저장소로 등록한 프로젝트의 이름과 위쪽 폴더 표시는 그대로 둡니다.
fn keep_personal_repo(row: &mut UnregisteredDeploy, identity: &IdentityConfig) {
    let foreign = row
        .repo
        .as_deref()
        .is_some_and(|repo| path_repo(repo).is_none_or(|r| !is_personal_owner(&r.owner, identity)));
    if foreign {
        row.repo = None;
        row.repo_host = None;
    }
}

// 컨테이너 수를 withheld의 꼴로 옮깁니다. 넘치면 윗값으로 둡니다.
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProjectConfig;
    use crate::deploy::guard::build_guard;
    use crate::deploy::testkit::{logins, project};
    use crate::model::{Finding, SCHEMA_VERSION, Scope};
    use crate::report::tests::{candidate, container, deploy_result, linked, missing, section};
    use crate::report::{
        DeploySection, DeployedContainer, DeployedFolder, DeployedProject, DeviceSection,
        ReportFile, UnreadReason, UnregisteredDeploy,
    };

    const WORK_REMOTE: &str = "https://github.com/example-corp/demo-work.git";

    // 가리는 데만 쓰는 프로젝트(이름, 원격)로 지은 거르개입니다. 판정에 넣는 프로젝트는 없고 개인 계정은 demo입니다.
    fn guard_with(guard_only: &[(&str, &str)]) -> Guard {
        let projects: Vec<ProjectConfig> = guard_only
            .iter()
            .map(|&(name, remote)| ProjectConfig {
                scope: Scope::Company,
                ..project(name, Some(remote))
            })
            .collect();
        let refs: Vec<&ProjectConfig> = projects.iter().collect();
        build_guard(&refs, &[], &logins(&["demo"]))
    }

    // 회사 프로젝트 demo-work를 가리는 거르개입니다. 이름 demo-work, 저장소 example-corp/demo-work, 주인 example-corp를 지닙니다.
    fn work_guard() -> Guard {
        guard_with(&[("demo-work", WORK_REMOTE)])
    }

    // 모든 구역을 같은 거르개로 다시 거릅니다. 개인 계정은 demo입니다.
    fn keep_with(report: Report, guard: impl Fn() -> Guard) -> Report {
        keep_personal_deploy(report, &logins(&["demo"]), &|_: &str| guard())
    }

    // 구역들과 결과를 든 개인 보고서입니다.
    fn report(devices: Vec<DeviceSection>, findings: Vec<Finding>) -> Report {
        Report {
            schema_version: SCHEMA_VERSION,
            file: ReportFile::Personal,
            generated_at: section(Vec::new()).tried_at,
            projects: Vec::new(),
            devices,
            findings,
            plugins: Vec::new(),
            lookups: Vec::new(),
        }
    }

    // 그 이름의 서버 구역입니다. deploy 칸은 받은 것입니다.
    fn server(name: &str, deploy: DeploySection) -> DeviceSection {
        let at = deploy.tried_at;
        DeviceSection {
            deploy: Some(deploy),
            ..DeviceSection::read(name, at, None, Vec::new())
        }
    }

    // 서버 demo-home의 구역 하나와 결과를 든 개인 보고서입니다.
    fn one_server(deploy: DeploySection, findings: Vec<Finding>) -> Report {
        report(vec![server("demo-home", deploy)], findings)
    }

    // 그 이름의 구역의 deploy 칸입니다. 없으면 시험이 떨어집니다.
    fn deploy_of<'a>(report: &'a Report, name: &str) -> &'a DeploySection {
        report
            .devices
            .iter()
            .find(|d| d.name == name)
            .and_then(|d| d.deploy.as_ref())
            .unwrap()
    }

    // 등록하지 않은 것의 줄의 이름입니다. (칸의 차례)
    fn row_names(deploy: &DeploySection) -> Vec<&str> {
        deploy
            .unregistered
            .iter()
            .map(|row| row.name.as_str())
            .collect()
    }

    // 결과의 이름입니다. (보고서의 차례)
    fn ids(report: &Report) -> Vec<&str> {
        report.findings.iter().map(|f| f.id.as_str()).collect()
    }

    // 이미지 글을 단 도는 컨테이너입니다.
    fn with_image(name: &str, image: &str) -> DeployedContainer {
        DeployedContainer {
            image: Some(image.to_string()),
            ..container(name)
        }
    }

    // 받은 컨테이너를 지닌 등록하지 않은 것의 줄입니다.
    fn stored_row(name: &str, containers: Vec<DeployedContainer>) -> UnregisteredDeploy {
        UnregisteredDeploy {
            containers,
            ..candidate(name, &[])
        }
    }

    // 받은 컨테이너를 지닌 이어진 프로젝트 줄입니다.
    fn row(name: &str, containers: Vec<DeployedContainer>) -> DeployedProject {
        DeployedProject {
            containers,
            ..linked(name)
        }
    }

    // 가지가 main인 폴더 줄입니다.
    fn folder(path: &str) -> DeployedFolder {
        DeployedFolder {
            path: path.to_string(),
            branch: Some("main".to_string()),
        }
    }

    // 프로젝트 줄의 컨테이너 이름입니다. (줄의 차례)
    fn container_names(row: &DeployedProject) -> Vec<&str> {
        row.containers.iter().map(|c| c.name.as_str()).collect()
    }

    // [Q1] 지난 목록에 이름이 demo-work인 줄이 있는데 그사이 demo-work를 회사 프로젝트로 등록했으면, 그 줄이 빠지고
    // withheld가 그 줄의 컨테이너 수만큼 오릅니다. 이름은 대소문자를 가리지 않고 견줍니다.
    #[test]
    fn a_stored_row_named_like_a_guard_only_project_is_dropped_and_counted() {
        let pair = vec![container("demo-work-app-1"), container("demo-work-db-1")];
        let given = one_server(
            DeploySection {
                withheld: 1,
                unregistered: vec![
                    stored_row("demo-work", pair),
                    candidate("Demo-Work", &[]),
                    candidate("demo-shop", &[]),
                ],
                ..section(Vec::new())
            },
            Vec::new(),
        );
        assert_eq!(row_names(deploy_of(&given, "demo-home")).len(), 3);
        let kept = keep_with(given, work_guard);
        let deploy = deploy_of(&kept, "demo-home");
        assert_eq!(row_names(deploy), ["demo-shop"]);
        assert_eq!(deploy.withheld, 4);
    }

    // 저장된 withheld는 파일에서 읽은 값이라 이미 윗값일 수 있습니다. 더 올리면 넘치지 않고 윗값에 머뭅니다.
    #[test]
    fn a_stored_withheld_at_the_ceiling_stays_there() {
        let given = one_server(
            DeploySection {
                withheld: u32::MAX,
                unregistered: vec![stored_row("demo-work", vec![container("demo-work-app-1")])],
                ..section(Vec::new())
            },
            Vec::new(),
        );
        let kept = keep_with(given, work_guard);
        let deploy = deploy_of(&kept, "demo-home");
        assert!(row_names(deploy).is_empty());
        assert_eq!(deploy.withheld, u32::MAX);
    }

    // [Q1] 줄의 repo가 가리는 데만 쓰는 프로젝트의 저장소이면(대소문자와 끝의 .git은 가리지 않습니다) 그 줄이 빠지고
    // withheld가 그 줄의 컨테이너 수만큼 오릅니다. 줄과 컨테이너의 이름은 어느 프로젝트와도 달라 저장소 규칙만 봅니다.
    #[test]
    fn a_stored_row_whose_repo_is_a_guard_only_repository_is_dropped_and_counted() {
        let pair = vec![container("demo-stack-app-1"), container("demo-stack-db-1")];
        let given = one_server(
            DeploySection {
                unregistered: vec![
                    UnregisteredDeploy {
                        repo: Some("demo/demo-work".to_string()),
                        repo_host: Some("github.com".to_string()),
                        ..stored_row("demo-stack", pair)
                    },
                    UnregisteredDeploy {
                        repo: Some("Demo/Demo-Work.git".to_string()),
                        ..candidate("demo-other", &[])
                    },
                    UnregisteredDeploy {
                        repo: Some("demo/demo-shop".to_string()),
                        repo_host: Some("github.com".to_string()),
                        ..candidate("demo-shop", &[])
                    },
                ],
                ..section(Vec::new())
            },
            Vec::new(),
        );
        assert_eq!(row_names(deploy_of(&given, "demo-home")).len(), 3);
        let kept = keep_with(given, || {
            guard_with(&[("demo-work", "https://github.com/demo/demo-work.git")])
        });
        let deploy = deploy_of(&kept, "demo-home");
        assert_eq!(row_names(deploy), ["demo-shop"]);
        assert_eq!(deploy.withheld, 3);
        assert_eq!(
            deploy.unregistered[0].repo.as_deref(),
            Some("demo/demo-shop")
        );
        assert_eq!(
            deploy.unregistered[0].repo_host.as_deref(),
            Some("github.com")
        );
    }

    // [Q1] 저장된 줄은 컨테이너 이름, 이미지의 저장소, 이미지 경로의 주인 조각 가운데 하나로도 빠집니다.
    #[test]
    fn a_stored_row_is_dropped_by_a_container_name_or_an_image() {
        let given = one_server(
            DeploySection {
                unregistered: vec![
                    stored_row("demo-a", vec![container("demo-work")]),
                    stored_row(
                        "demo-b",
                        vec![with_image(
                            "demo-b-web-1",
                            "ghcr.io/example-corp/demo-work:1",
                        )],
                    ),
                    stored_row(
                        "demo-c",
                        vec![with_image(
                            "demo-c-web-1",
                            "registry.example.com/example-corp/demo-x:1",
                        )],
                    ),
                    stored_row(
                        "demo-d",
                        vec![with_image("demo-d-web-1", "ghcr.io/demo/demo-d:1")],
                    ),
                ],
                ..section(Vec::new())
            },
            Vec::new(),
        );
        assert_eq!(row_names(deploy_of(&given, "demo-home")).len(), 4);
        let kept = keep_with(given, work_guard);
        let deploy = deploy_of(&kept, "demo-home");
        assert_eq!(row_names(deploy), ["demo-d"]);
        assert_eq!(deploy.withheld, 3);
    }

    // [Q1] 같은 저장소로 등록한 프로젝트의 이름을 적은 칸은 거르개에 대지 않아, 줄도 그 칸의 이름도 남습니다.
    // 이 이름이 남는 길은 다시 거르기를 넓히지 않기로 한 것입니다.
    #[test]
    fn same_repo_as_is_not_checked() {
        let given = one_server(
            DeploySection {
                unregistered: vec![candidate("demo-stack", &["demo-work"])],
                ..section(Vec::new())
            },
            Vec::new(),
        );
        let kept = keep_with(given, work_guard);
        let deploy = deploy_of(&kept, "demo-home");
        assert_eq!(
            deploy.unregistered,
            vec![candidate("demo-stack", &["demo-work"])]
        );
        assert_eq!(deploy.withheld, 0);
    }

    // [Q1] 남은 줄의 repo는 꼴이 바르고(빈 조각, `.`, `..`이 없음) 주인이 개인 계정일 때만 남고, 아니면 repo와
    // repo_host가 비며 다른 칸은 그대로입니다. 주인은 소문자로 견주되 저장된 글은 바꾸지 않습니다.
    #[test]
    fn a_stored_repo_with_a_foreign_owner_or_dot_segments_becomes_null() {
        let repos = [
            "example-org/demo-tool",
            "demo/..",
            "demo/./demo-x",
            "demo//x",
            "demo/demo-tool",
            "Demo/Demo-Tool",
        ];
        let rows: Vec<UnregisteredDeploy> = repos
            .iter()
            .enumerate()
            .map(|(i, repo)| UnregisteredDeploy {
                repo: Some(repo.to_string()),
                repo_host: Some("github.com".to_string()),
                ..candidate(&format!("demo-row-{i}"), &[])
            })
            .collect();
        let given = one_server(
            DeploySection {
                unregistered: rows.clone(),
                ..section(Vec::new())
            },
            Vec::new(),
        );
        let kept = keep_with(given, Guard::default);
        let deploy = deploy_of(&kept, "demo-home");
        assert_eq!(deploy.unregistered.len(), 6);
        assert_eq!(deploy.withheld, 0);
        for (i, given_row) in rows.iter().enumerate() {
            let expected = if i < 4 {
                UnregisteredDeploy {
                    repo: None,
                    repo_host: None,
                    ..given_row.clone()
                }
            } else {
                given_row.clone()
            };
            assert_eq!(deploy.unregistered[i], expected);
        }
    }

    // deploy 칸이 없는 구역과 구역이 없는 보고서는 결과까지 그대로입니다.
    #[test]
    fn a_section_without_deploy_is_untouched() {
        let findings = vec![deploy_result(
            "deploy.container:demo-mac/demo-blog/demo-work",
            "demo-blog",
        )];
        let without_deploy = report(
            vec![DeviceSection::read(
                "demo-mac",
                section(Vec::new()).tried_at,
                None,
                Vec::new(),
            )],
            findings.clone(),
        );
        assert!(without_deploy.devices[0].deploy.is_none());
        assert_eq!(without_deploy.findings.len(), 1);
        assert_eq!(
            keep_with(without_deploy.clone(), work_guard),
            without_deploy
        );
        let without_sections = report(Vec::new(), findings);
        assert_eq!(
            keep_with(without_sections.clone(), work_guard),
            without_sections
        );
    }

    // 프로젝트 줄의 저장된 컨테이너가 걸리면 그 컨테이너와 그 deploy.container 결과가 함께 빠지고 withheld가 오릅니다.
    // 컨테이너가 남은 줄의 다른 결과는 그대로입니다.
    #[test]
    fn a_stored_container_that_is_caught_goes_with_its_result() {
        let web = with_image("demo-blog-web-1", "ghcr.io/demo/demo-blog:1");
        let other = with_image("demo-blog-worker-1", "ghcr.io/example-corp/other:1");
        let given = one_server(
            section(vec![row("demo-blog", vec![web, other])]),
            vec![
                deploy_result(
                    "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                    "demo-blog",
                ),
                deploy_result(
                    "deploy.container:demo-home/demo-blog/demo-blog-worker-1",
                    "demo-blog",
                ),
                deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog"),
            ],
        );
        assert_eq!(
            container_names(&deploy_of(&given, "demo-home").projects[0]).len(),
            2
        );
        assert_eq!(ids(&given).len(), 3);
        let kept = keep_with(given, work_guard);
        let deploy = deploy_of(&kept, "demo-home");
        assert_eq!(container_names(&deploy.projects[0]), ["demo-blog-web-1"]);
        assert_eq!(deploy.withheld, 1);
        assert_eq!(
            ids(&kept),
            [
                "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                "deploy.mismatch:demo-home/demo-blog",
            ]
        );
    }

    // 걸린 컨테이너를 빼고 컨테이너가 하나도 남지 않은 줄은 못 찾은 줄(마지막으로 본 때는 그대로)이 되고,
    // 그 프로젝트의 deploy.mismatch와 deploy.repo-token도 빠집니다. 다른 프로젝트의 줄과 결과는 그대로입니다.
    #[test]
    fn a_row_left_without_containers_becomes_a_missing_row() {
        let work = with_image("demo-work-worker-1", "ghcr.io/example-corp/demo-work:1");
        let given = one_server(
            section(vec![
                DeployedProject {
                    folders: vec![folder("~/dev/demo-blog")],
                    ..row("demo-blog", vec![work])
                },
                linked("demo-shop"),
            ]),
            vec![
                deploy_result(
                    "deploy.container:demo-home/demo-blog/demo-work-worker-1",
                    "demo-blog",
                ),
                deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog"),
                deploy_result("deploy.repo-token:demo-home/demo-blog", "demo-blog"),
                deploy_result("deploy.mismatch:demo-home/demo-shop", "demo-shop"),
            ],
        );
        assert_eq!(deploy_of(&given, "demo-home").projects.len(), 2);
        assert_eq!(ids(&given).len(), 4);
        let kept = keep_with(given, work_guard);
        let deploy = deploy_of(&kept, "demo-home");
        assert_eq!(
            deploy.projects,
            vec![
                missing("demo-blog", linked("demo-blog").last_seen_at),
                linked("demo-shop"),
            ]
        );
        assert_eq!(deploy.withheld, 1);
        assert_eq!(ids(&kept), ["deploy.mismatch:demo-home/demo-shop"]);
    }

    // 일부 컨테이너만 뺀 줄은 뺀 컨테이너가 커밋을 말하던 것이어도 나머지 칸(이은 것, 커밋, 견준 끝, 폴더 줄,
    // 마지막으로 본 때)과 deploy.mismatch·deploy.repo-token 결과를 그대로 둡니다.
    #[test]
    fn a_partly_stripped_row_keeps_its_other_cells_and_its_mismatch() {
        let web = with_image("demo-blog-web-1", "ghcr.io/demo/demo-blog:1");
        let other = with_image("demo-blog-worker-1", "ghcr.io/example-corp/other:1");
        let given_row = DeployedProject {
            folders: vec![folder("~/dev/demo-blog")],
            ..row(
                "demo-blog",
                vec![
                    web,
                    DeployedContainer {
                        commit: Some("b".repeat(40)),
                        ..other
                    },
                ],
            )
        };
        let given = one_server(
            section(vec![given_row.clone()]),
            vec![
                deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog"),
                deploy_result("deploy.repo-token:demo-home/demo-blog", "demo-blog"),
                deploy_result(
                    "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                    "demo-blog",
                ),
                deploy_result(
                    "deploy.container:demo-home/demo-blog/demo-blog-worker-1",
                    "demo-blog",
                ),
            ],
        );
        assert_eq!(container_names(&given_row).len(), 2);
        assert_eq!(ids(&given).len(), 4);
        let kept = keep_with(given, work_guard);
        let deploy = deploy_of(&kept, "demo-home");
        assert_eq!(
            deploy.projects,
            vec![DeployedProject {
                containers: vec![given_row.containers[0].clone()],
                ..given_row.clone()
            }]
        );
        assert_eq!(deploy.withheld, 1);
        assert_eq!(
            ids(&kept),
            [
                "deploy.mismatch:demo-home/demo-blog",
                "deploy.repo-token:demo-home/demo-blog",
                "deploy.container:demo-home/demo-blog/demo-blog-web-1",
            ]
        );
    }

    // 가르지 못한 묶음의 수는 가르지 못한 채 가린 줄을 빼도 내리지 않고, 프로젝트 줄의 폴더 줄도 그대로 둡니다.
    #[test]
    fn unsorted_and_folder_rows_are_left_alone() {
        let web = with_image("demo-blog-web-1", "ghcr.io/demo/demo-blog:1");
        let work = with_image("demo-work-worker-1", "ghcr.io/example-corp/demo-work:1");
        let folders = vec![folder("~/dev/demo-blog"), folder("~/srv/demo-work")];
        let given = one_server(
            DeploySection {
                unsorted: 2,
                withheld: 1,
                unregistered: vec![UnregisteredDeploy {
                    unread: Some(UnreadReason::Timeout),
                    ..candidate("demo-work", &[])
                }],
                ..section(vec![DeployedProject {
                    folders: folders.clone(),
                    ..row("demo-blog", vec![web, work])
                }])
            },
            Vec::new(),
        );
        assert_eq!(row_names(deploy_of(&given, "demo-home")).len(), 1);
        let kept = keep_with(given, work_guard);
        let deploy = deploy_of(&kept, "demo-home");
        assert_eq!(deploy.unsorted, 2);
        assert_eq!(deploy.withheld, 3);
        assert!(row_names(deploy).is_empty());
        assert_eq!(deploy.projects[0].folders, folders);
        assert_eq!(container_names(&deploy.projects[0]), ["demo-blog-web-1"]);
    }

    // 구역마다 그 서버의 거르개로 거르고, 다른 서버의 결과와 deploy.*가 아닌 결과는 그대로 둡니다.
    #[test]
    fn each_section_is_filtered_with_the_guard_of_its_own_server() {
        let web = with_image("demo-blog-web-1", "ghcr.io/demo/demo-blog:1");
        let other = with_image("demo-blog-worker-1", "ghcr.io/example-corp/other:1");
        let blog = section(vec![row("demo-blog", vec![web, other])]);
        let given = report(
            vec![server("demo-home", blog.clone()), server("demo-mini", blog)],
            vec![
                deploy_result(
                    "deploy.container:demo-home/demo-blog/demo-blog-worker-1",
                    "demo-blog",
                ),
                deploy_result(
                    "deploy.container:demo-mini/demo-blog/demo-blog-worker-1",
                    "demo-blog",
                ),
                deploy_result("program.outdated:demo-home/node", "node"),
            ],
        );
        assert_eq!(ids(&given).len(), 3);
        let kept = keep_personal_deploy(given, &logins(&["demo"]), &|server: &str| {
            if server == "demo-home" {
                work_guard()
            } else {
                Guard::default()
            }
        });
        let home = deploy_of(&kept, "demo-home");
        assert_eq!(container_names(&home.projects[0]), ["demo-blog-web-1"]);
        assert_eq!(home.withheld, 1);
        let mini = deploy_of(&kept, "demo-mini");
        assert_eq!(
            container_names(&mini.projects[0]),
            ["demo-blog-web-1", "demo-blog-worker-1"]
        );
        assert_eq!(mini.withheld, 0);
        assert_eq!(
            ids(&kept),
            [
                "deploy.container:demo-mini/demo-blog/demo-blog-worker-1",
                "program.outdated:demo-home/node",
            ]
        );
    }

    // 같은 거르개로 두 번 대면 둘째는 아무것도 바꾸지 않습니다. 첫째는 바꾼 것이 있습니다.
    #[test]
    fn filtering_twice_changes_nothing_more() {
        let web = with_image("demo-blog-web-1", "ghcr.io/demo/demo-blog:1");
        let other = with_image("demo-blog-worker-1", "ghcr.io/example-corp/other:1");
        let given = one_server(
            DeploySection {
                unregistered: vec![candidate("demo-work", &[])],
                ..section(vec![row("demo-blog", vec![web, other])])
            },
            vec![
                deploy_result(
                    "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                    "demo-blog",
                ),
                deploy_result(
                    "deploy.container:demo-home/demo-blog/demo-blog-worker-1",
                    "demo-blog",
                ),
                deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog"),
            ],
        );
        let once = keep_with(given.clone(), work_guard);
        assert_ne!(once, given);
        assert_eq!(deploy_of(&once, "demo-home").withheld, 2);
        assert_eq!(keep_with(once.clone(), work_guard), once);
    }
}
