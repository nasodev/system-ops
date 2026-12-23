// 읽은 답과 판정의 출력을 보고서의 묶음(DeploySection)으로 옮기는 조립입니다.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};

use crate::check::tilde_path;
use crate::config::{Config, DeviceEntry, IdentityConfig, ProjectConfig};
use crate::deploy::commit::{folder_usable, pick_commit, unread_folders};
use crate::deploy::compare::{Comparer, LocalSide};
use crate::deploy::guard::{build_guard, hidden_from, sift, strip_last_row};
use crate::deploy::link::{LinkedProject, link};
use crate::deploy::unregistered::{container_row, count_unsorted, is_unsorted, unregistered_rows};
use crate::deploy::{name_order, record_of};
use crate::devices::{guard_only_projects, linkable_projects, other_projects};
use crate::reach::deploy::DeployRead;
use crate::repo_ref::{RepoRef, parse_remote};
use crate::report::{
    DeploySection, DeployState, DeployedCommit, DeployedContainer, DeployedFolder, DeployedProject,
    ProjectResult,
};
use crate::rules::deploy::TokenFolder;

// 조립이 받는 것입니다. 설정을 통째로 받지 않고, 프로젝트를 쓰임새대로 셋으로 갈라 받습니다.
pub struct DeployInput<'a> {
    // 이 서버에 떠 있다고 적은 프로젝트 가운데 구분이 서버와 같고 막히지 않은 것입니다. 잇는 데 씁니다. (설정 순서)
    pub declared: Vec<&'a ProjectConfig>,
    // [Q1] 구분이 서버와 같고 막히지 않았으며 이 서버에 떠 있다고 적지 않은 프로젝트입니다. 등록하지 않은 줄이 가리키기만 합니다.
    pub others: Vec<&'a ProjectConfig>,
    // 구분이 서버와 다르거나 막힌 프로젝트입니다. 가리는 데만 씁니다.
    pub guard_only: Vec<&'a ProjectConfig>,
    // 개인 계정 목록입니다.
    pub identity: &'a IdentityConfig,
    // 이번 점검이 읽은 프로젝트 줄입니다. 견줄 이 장비 쪽 입력을 여기서 찾습니다.
    pub results: &'a [ProjectResult],
    // 지난 보고서에서 같은 서버의 칸입니다. 없으면 None입니다.
    pub last: Option<&'a DeploySection>,
    // 그 서버의 홈과 실제 홈입니다. 폴더를 `~`로 줄이는 데 씁니다.
    pub homes: [&'a str; 2],
    // 이번 점검의 때입니다.
    pub now: DateTime<Utc>,
}

impl<'a> DeployInput<'a> {
    // 설정에서 그 서버의 조립에 쓸 프로젝트를 셋으로 가릅니다. 세 목록은 겹치지 않고 모두 설정 순서입니다.
    pub fn new(
        cfg: &'a Config,
        server: &'a DeviceEntry,
        results: &'a [ProjectResult],
        last: Option<&'a DeploySection>,
        homes: [&'a str; 2],
        now: DateTime<Utc>,
    ) -> DeployInput<'a> {
        DeployInput {
            declared: linkable_projects(cfg, server),
            others: other_projects(cfg, server),
            guard_only: guard_only_projects(cfg, server.scope),
            identity: &cfg.identity,
            results,
            last,
            homes,
            now,
        }
    }
}

// 조립이 내는 것입니다. 보고서에 싣는 칸 하나와, 보고서에 적지 않고 결과를 만드는 쪽에 넘기는 목록 셋입니다.
#[derive(Debug, PartialEq)]
pub struct Assembled {
    // 장비 구역의 deploy 칸에 싣는 것입니다.
    pub section: DeploySection,
    // 이어진 프로젝트마다, 원격 주소에 인증 정보가 든 폴더입니다. (프로젝트 이름 → 폴더)
    pub token_folders: BTreeMap<String, Vec<TokenFolder>>,
    // 이어진 프로젝트마다, 이번에 읽지 못한 폴더의 경로입니다. (프로젝트 이름 → `~`로 줄인 경로)
    pub unread_folders: BTreeMap<String, Vec<String>>,
    // 가려서 못 찾은 프로젝트의 이름입니다.
    pub withheld_projects: Vec<String>,
}

// 읽은 답 하나를 보고서의 칸과 넘기는 목록으로 조립합니다. 견주는 함수는 받아서 부르기만 합니다.
pub fn assemble(input: &DeployInput, read: DeployRead, compare: &Comparer<'_>) -> Assembled {
    // 읽지 못한 답은 끝과 해 본 때만 적습니다. 지난 목록은 합칠 때 채웁니다.
    if read.state != DeployState::Read {
        return Assembled {
            section: DeploySection {
                state: read.state,
                tried_at: input.now,
                read_at: None,
                unsorted: 0,
                withheld: 0,
                projects: Vec::new(),
                unregistered: Vec::new(),
            },
            token_folders: BTreeMap::new(),
            unread_folders: BTreeMap::new(),
            withheld_projects: Vec::new(),
        };
    }

    // 걸린 컨테이너의 표시입니다. 읽은 답의 containers와 길이가 같고, 잇기는 걸리지 않은 컨테이너만 잇습니다.
    let guard = build_guard(&input.guard_only, &input.declared, input.identity);
    let caught: Vec<bool> = read.containers.iter().map(|c| guard.catches(c)).collect();
    let linked = link(&input.declared, &read, &caught);

    // 가르지 못한 묶음은 거르기보다 먼저 셉니다. 가린 묶음도 신원을 다 읽지 못했으면 이 수에 듭니다.
    let unsorted = count_unsorted(&linked.leftover, &read);
    // 남은 묶음마다 가르지 못한 묶음인가입니다. 이어진 묶음에서 걸린 컨테이너만 남은 조각은 거짓입니다.
    let unsorted_flags: Vec<bool> = linked
        .leftover
        .iter()
        .map(|rest| is_unsorted(rest, &read))
        .collect();
    // 남은 묶음을 거르개에 댑니다. 걸린 컨테이너의 표시는 잇기에 건넨 것과 같은 표입니다.
    let sifted = sift(&guard, &linked.leftover, &unsorted_flags, &caught, &read);
    // [Q1] 거르개를 지난 남은 묶음만 등록하지 않은 것의 줄이 됩니다.
    let unregistered = unregistered_rows(&sifted.shown, &read, &input.others, input.identity);

    // 컨테이너마다의 폴더를 줄의 폴더와 같은 글로 줄인 것입니다. 지난 줄에서 폴더 줄을 뺄 때 이 글로 견줍니다.
    let folders: Vec<Option<String>> = read
        .containers
        .iter()
        .map(|c| {
            c.working_dir
                .as_deref()
                .map(|path| tilde_path(path, input.homes))
        })
        .collect();

    // declared의 프로젝트마다 줄 하나입니다. 이어진 프로젝트는 넘기는 폴더 목록 둘에도 넣습니다.
    let mut projects = Vec::new();
    let mut tokens = BTreeMap::new();
    let mut unread = BTreeMap::new();
    let mut hidden = Vec::new();
    for (project, row) in input.declared.iter().zip(&linked.projects) {
        if row.linked_by.is_some() {
            projects.push(linked_row(input, project, row, &read, compare));
            hand_over(
                &mut tokens,
                &project.name,
                token_rows(row, &read, input.homes),
            );
            hand_over(
                &mut unread,
                &project.name,
                unread_rows(row, &read, input.homes),
            );
            continue;
        }
        let last = last_row(input.last, &project.name);
        // 가르지 못한 묶음이 있고 지난 줄이 이어진 줄이면 그 줄을 둡니다. 지난 줄에서 빼는 컨테이너와 그 폴더 줄은 뺍니다.
        let kept = last
            .filter(|last| unsorted != 0 && last.linked_by.is_some())
            .map(|last| strip_last_row(last.clone(), &sifted.dropped, &read, &folders));
        // 빼고 나니 컨테이너가 남지 않은 줄은 두지 않습니다. 그 프로젝트도 가려서 못 찾은 프로젝트입니다.
        let emptied = kept.as_ref().is_some_and(|kept| kept.containers.is_empty());
        if emptied || hidden_from(project, &caught, &read) {
            hidden.push(project.name.clone());
        }
        projects.push(match kept {
            Some(kept) if !emptied => kept,
            _ => DeployedProject::not_found(&project.name, last.and_then(|last| last.last_seen_at)),
        });
    }

    Assembled {
        section: DeploySection {
            state: DeployState::Read,
            tried_at: input.now,
            read_at: Some(input.now),
            unsorted,
            withheld: sifted.withheld,
            projects,
            unregistered,
        },
        token_folders: tokens,
        unread_folders: unread,
        withheld_projects: hidden,
    }
}

// 이번에 이어진 프로젝트의 줄입니다. 커밋을 고르고 견준 뒤 판정이 낸 값을 칸에 옮깁니다. 마지막으로 본 때는 지금입니다.
fn linked_row(
    input: &DeployInput,
    project: &ProjectConfig,
    row: &LinkedProject,
    read: &DeployRead,
    compare: &Comparer<'_>,
) -> DeployedProject {
    let project_ref = project.remote.as_deref().and_then(parse_remote);
    let commit = pick_commit(project_ref.as_ref(), row, read);
    // 견줄 이 장비 쪽 입력은 이번 점검이 읽은 그 프로젝트의 줄에서 만듭니다. 줄은 이름으로 찾습니다.
    let result = input
        .results
        .iter()
        .find(|r| r.project.name == project.name);
    let compared = compare(&LocalSide::of(project, result), &commit);
    let folders = folder_rows(project_ref.as_ref(), row, read, input.homes);
    let containers = container_rows(row, &commit.said, read);
    DeployedProject {
        name: project.name.clone(),
        linked_by: row.linked_by,
        last_seen_at: Some(input.now),
        commit: DeployedCommit {
            value: commit.value,
            source: commit.source,
            partial: commit.partial,
        },
        compare: compared,
        folders,
        containers,
    }
}

// 지난 칸에서 이름이 글자 그대로 같은 줄입니다. 지난 칸이 없거나 그 줄이 없으면 None입니다.
fn last_row<'a>(last: Option<&'a DeploySection>, name: &str) -> Option<&'a DeployedProject> {
    last?.projects.iter().find(|p| p.name == name)
}

// 줄에 든 컨테이너의 줄입니다. 커밋은 그 컨테이너가 말한 값이고(말하지 않았으면 None), 차례는 이름 순입니다.
fn container_rows(
    row: &LinkedProject,
    said: &[(usize, String)],
    read: &DeployRead,
) -> Vec<DeployedContainer> {
    let mut rows: Vec<DeployedContainer> = row
        .containers
        .iter()
        .map(|c| {
            let commit = said
                .iter()
                .find(|(index, _)| *index == c.index)
                .map(|(_, value)| value.clone());
            container_row(&read.containers[c.index], commit)
        })
        .collect();
    rows.sort_by(|a, b| name_order(&a.name, &b.name));
    rows
}

// 줄의 폴더 줄입니다. 경로는 `~`로 줄인 글이고 그 글의 글자 순이며, 같은 글로 줄어드는 폴더는 한 줄로 모읍니다.
// 가지는 쓸 수 있는 폴더의 것만 적고(같은 글의 폴더가 여럿이면 가지가 있는 쓸 수 있는 폴더 가운데 절대 경로의 글자 순으로 앞선 것),
// 기록이 오지 않은 폴더는 가지 없이 경로만 적습니다.
fn folder_rows(
    project_ref: Option<&RepoRef>,
    row: &LinkedProject,
    read: &DeployRead,
    homes: [&str; 2],
) -> Vec<DeployedFolder> {
    let mut table: BTreeMap<String, Option<String>> = BTreeMap::new();
    for path in &row.folders {
        let branch = record_of(path, read)
            .filter(|repo| folder_usable(project_ref, repo))
            .and_then(|repo| repo.branch.clone());
        let slot = table.entry(tilde_path(path, homes)).or_default();
        *slot = slot.take().or(branch);
    }
    table
        .into_iter()
        .map(|(path, branch)| DeployedFolder { path, branch })
        .collect()
}

// 넘기는 목록에 프로젝트 하나의 몫을 넣습니다. 빈 목록이면 열쇠를 만들지 않습니다.
fn hand_over<T>(table: &mut BTreeMap<String, Vec<T>>, name: &str, list: Vec<T>) {
    if !list.is_empty() {
        table.insert(name.to_string(), list);
    }
}

// 이어진 줄의 폴더 가운데 원격 주소에 인증 정보가 든 폴더입니다. 경로는 `~`로 줄인 글이고 그 글의 글자 순이며,
// 같은 글로 줄어드는 폴더는 하나로 모읍니다(아래 폴더인가는 절대 경로의 글자 순으로 앞선 기록의 값).
// 쓸 수 있는 폴더인가는 보지 않습니다.
fn token_rows(row: &LinkedProject, read: &DeployRead, homes: [&str; 2]) -> Vec<TokenFolder> {
    let mut table: BTreeMap<String, bool> = BTreeMap::new();
    for path in &row.folders {
        let record = record_of(path, read);
        if let Some(record) = record
            && record.had_credentials
        {
            table.entry(tilde_path(path, homes)).or_insert(record.sub);
        }
    }
    table
        .into_iter()
        .map(|(path, sub)| TokenFolder { path, sub })
        .collect()
}

// 이어진 줄의 폴더 가운데 이번에 읽지 못한 폴더입니다. 경로는 `~`로 줄인 글이고, 겹침 없이 글자 순입니다.
fn unread_rows(row: &LinkedProject, read: &DeployRead, homes: [&str; 2]) -> Vec<String> {
    let mut paths: Vec<String> = unread_folders(row, read)
        .into_iter()
        .map(|path| tilde_path(path, homes))
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::RefCell;
    use std::path::PathBuf;

    use chrono::TimeZone;

    use crate::deploy::commit::Commit;
    use crate::deploy::compare::compare;
    use crate::deploy::keep::keep_personal_deploy;
    use crate::deploy::testkit::{answer, ctr, folder, key, logins, project};
    use crate::model::{DeviceKind, SCHEMA_VERSION, Scope};
    use crate::reach::deploy::{ContainerRead, RepoRead, RepoState};
    use crate::report::tests::{container, linked, missing, project_result, section};
    use crate::report::{
        BaseCommit, CommitSource, CompareReason, CompareResult, DeployCompare, DeviceSection,
        LinkedBy, Report, ReportFile, UnreadReason, UnregisteredDeploy,
    };

    const BLOG_REMOTE: &str = "https://github.com/demo/demo-blog.git";
    const BLOG_KEY: &str = "github.com demo/demo-blog";
    // 꼬리표가 커밋 꼴이 아니라 커밋을 말하지 않는 이미지와, 꼬리표로 커밋 aaaaaaa를 말하는 이미지입니다.
    const BLOG_IMAGE: &str = "ghcr.io/demo/demo-blog:1.4";
    const BLOG_SHA_IMAGE: &str = "ghcr.io/demo/demo-blog:sha-aaaaaaa";
    const SHOP_REMOTE: &str = "https://github.com/demo/demo-shop.git";
    const OTHER_KEY: &str = "github.com demo/demo-base";
    // 그 서버의 홈과 실제 홈입니다.
    const HOMES: [&str; 2] = ["/opt/demo-home", "/srv/demo/home-real"];
    // 가리는 데만 쓰는 회사 프로젝트의 원격입니다.
    const WORK_REMOTE: &str = "https://github.com/example-corp/demo-work.git";
    // 경로의 조각이 회사 쪽 주인이라 걸리는 이미지입니다.
    const AGENT_IMAGE: &str = "ghcr.io/example-corp/demo-agent:1";
    // 등록했지만 이 서버에 떠 있다고 적지 않은 프로젝트의 이미지입니다.
    const NOTES_IMAGE: &str = "ghcr.io/demo/demo-notes:2";

    // 이번 점검의 때입니다.
    fn at() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap()
    }

    // 지난 점검의 때입니다. 이번보다 앞섭니다.
    fn earlier(day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, day, 9, 0, 0).unwrap()
    }

    // 원격을 적은 개인 프로젝트 demo-blog입니다.
    fn blog() -> ProjectConfig {
        project("demo-blog", Some(BLOG_REMOTE))
    }

    // 원격을 적은 개인 프로젝트 demo-shop입니다.
    fn shop() -> ProjectConfig {
        project("demo-shop", Some(SHOP_REMOTE))
    }

    // 가리는 데만 쓰는 목록에 들어가는 회사 프로젝트입니다.
    fn company(name: &str, remote: &str) -> ProjectConfig {
        ProjectConfig {
            scope: Scope::Company,
            ..project(name, Some(remote))
        }
    }

    // 조립의 입력입니다. 잇는 프로젝트와 개인 계정만 받고 나머지는 비웁니다.
    fn input_of<'a>(
        declared: &[&'a ProjectConfig],
        identity: &'a IdentityConfig,
    ) -> DeployInput<'a> {
        DeployInput {
            declared: declared.to_vec(),
            others: Vec::new(),
            guard_only: Vec::new(),
            identity,
            results: &[],
            last: None,
            homes: HOMES,
            now: at(),
        }
    }

    // 가짜 견주기가 돌려주는, 정해 둔 견준 끝입니다.
    fn fixed() -> DeployCompare {
        DeployCompare {
            result: CompareResult::Behind,
            reason: None,
            base: Some("main".to_string()),
            base_commit: Some("b".repeat(7)),
            behind: Some(3),
            ahead: Some(0),
        }
    }

    // 읽은 때의 칸입니다. 두 수는 0이고 등록하지 않은 줄이 없습니다.
    fn read_section(projects: Vec<DeployedProject>) -> DeploySection {
        DeploySection {
            tried_at: at(),
            read_at: Some(at()),
            ..section(projects)
        }
    }

    // 넘기는 목록 셋이 빈 답입니다.
    fn only(deploy: DeploySection) -> Assembled {
        Assembled {
            section: deploy,
            token_folders: BTreeMap::new(),
            unread_folders: BTreeMap::new(),
            withheld_projects: Vec::new(),
        }
    }

    // 프로젝트 줄이 하나뿐인 답에서 그 줄입니다.
    fn one_row(out: &Assembled) -> &DeployedProject {
        assert_eq!(
            out.section.projects.len(),
            1,
            "프로젝트 줄은 하나여야 합니다"
        );
        &out.section.projects[0]
    }

    // 이미지와 컨테이너의 커밋을 적은 컨테이너 줄입니다.
    fn shown(name: &str, image: &str, commit: Option<&str>) -> DeployedContainer {
        DeployedContainer {
            image: Some(image.to_string()),
            commit: commit.map(str::to_string),
            ..container(name)
        }
    }

    // 폴더 줄입니다.
    fn dir(path: &str, branch: Option<&str>) -> DeployedFolder {
        DeployedFolder {
            path: path.to_string(),
            branch: branch.map(str::to_string),
        }
    }

    // 가지 이름을 적은 폴더 기록입니다.
    fn on_branch(repo: RepoRead, branch: &str) -> RepoRead {
        RepoRead {
            branch: Some(branch.to_string()),
            ..repo
        }
    }

    // 지난 점검에서 이어졌던 줄입니다.
    fn seen_at(name: &str, when: DateTime<Utc>) -> DeployedProject {
        DeployedProject {
            last_seen_at: Some(when),
            ..linked(name)
        }
    }

    // 꼬리표로 커밋을 말하는 demo-blog의 컨테이너입니다. 묶음 이름이 프로젝트 이름과 달라 이름으로는 이어지지 않습니다.
    fn tagged_blog() -> ContainerRead {
        ctr("demo-blog-web-1")
            .in_stack("demo-blog-live")
            .with_image(BLOG_SHA_IMAGE)
    }

    // tagged_blog 하나로 이어진 이번 줄입니다.
    fn tagged_blog_row() -> DeployedProject {
        DeployedProject {
            linked_by: Some(LinkedBy::ImageName),
            last_seen_at: Some(at()),
            commit: DeployedCommit {
                value: Some("aaaaaaa".to_string()),
                source: CommitSource::ImageTag,
                partial: false,
            },
            compare: fixed(),
            containers: vec![shown("demo-blog-web-1", BLOG_SHA_IMAGE, Some("aaaaaaa"))],
            ..linked("demo-blog")
        }
    }

    // 가리는 데만 쓰는 회사 프로젝트입니다. 거르개가 이름 demo-work, 저장소 example-corp/demo-work, 주인 example-corp를 지닙니다.
    fn work() -> ProjectConfig {
        company("demo-work", WORK_REMOTE)
    }

    // 등록했지만 이 서버에 떠 있다고 적지 않은 프로젝트입니다.
    fn notes() -> ProjectConfig {
        ProjectConfig {
            deployed: None,
            ..project("demo-notes", Some("https://github.com/demo/demo-notes.git"))
        }
    }

    // 걸린 컨테이너입니다.
    fn agent(name: &str) -> ContainerRead {
        ctr(name).with_image(AGENT_IMAGE)
    }

    // 어느 프로젝트에도 이어지지 않는 묶음 demo-extra의 컨테이너입니다.
    fn extra() -> ContainerRead {
        ctr("demo-extra-web-1")
            .in_stack("demo-extra")
            .with_image("nginx:1")
            .in_dir("/srv/demo/extra")
    }

    // 그 묶음의 폴더 기록입니다. 끝이 Timeout이면 그 묶음이 가르지 못한 묶음이 됩니다.
    fn extra_dir(end: RepoState) -> RepoRead {
        folder("/srv/demo/extra").ended(end)
    }

    // 잇는 프로젝트 하나와 가리는 데만 쓰는 프로젝트 하나를 받는 입력입니다.
    fn input_hiding<'a>(
        declared: &'a ProjectConfig,
        guard_only: &'a ProjectConfig,
        me: &'a IdentityConfig,
    ) -> DeployInput<'a> {
        DeployInput {
            guard_only: vec![guard_only],
            ..input_of(&[declared], me)
        }
    }

    // [Q1] 등록하지 않은 것의 줄의 기대입니다. 저장소 칸은 빕니다.
    fn loose_row(
        name: &str,
        compose: bool,
        unread: Option<UnreadReason>,
        containers: Vec<DeployedContainer>,
    ) -> UnregisteredDeploy {
        UnregisteredDeploy {
            name: name.to_string(),
            compose,
            repo: None,
            repo_from_parent: false,
            repo_host: None,
            same_repo_as: Vec::new(),
            unread,
            containers,
        }
    }

    // 지난 점검에서 이어졌던 demo-blog의 줄입니다. 폴더 줄과 컨테이너는 받은 것입니다.
    fn past_row(
        folders: Vec<DeployedFolder>,
        containers: Vec<DeployedContainer>,
    ) -> DeployedProject {
        DeployedProject {
            folders,
            containers,
            ..seen_at("demo-blog", earlier(20))
        }
    }

    // 읽은 답을 조립합니다. 견주는 자리에는 정해 둔 답을 돌려주는 클로저를 넘깁니다.
    fn built(input: &DeployInput, read: DeployRead) -> Assembled {
        assemble(input, read, &|_: &LocalSide, _: &Commit| fixed())
    }

    // 프로젝트의 이름만 모읍니다.
    fn names(list: &[&ProjectConfig]) -> Vec<String> {
        list.iter().map(|p| p.name.clone()).collect()
    }

    // 견주는 함수는 이번 점검이 읽은 기준 가지의 전체 커밋과 조립이 고른 커밋을 받고, 그 답이 줄의 견준 끝이 됩니다.
    #[test]
    fn the_compare_function_gets_the_base_commit_of_this_check() {
        let blog = ProjectConfig {
            path: Some("~/example/demo-blog".to_string()),
            ..blog()
        };
        let me = logins(&["demo"]);
        let based = |name: &str, commit: String| ProjectResult {
            base: Some(BaseCommit {
                repo: PathBuf::from(format!("/opt/demo-base/{name}")),
                commit,
            }),
            ..project_result(name, Scope::Personal, None, Vec::new())
        };
        // 줄은 이름으로 찾습니다. 앞에 놓인 다른 프로젝트의 줄을 집지 않습니다.
        let results = [
            based("demo-shop", "c".repeat(40)),
            based("demo-blog", "b".repeat(40)),
        ];
        let input = DeployInput {
            results: &results,
            ..input_of(&[&blog], &me)
        };
        let seen = RefCell::new(Vec::new());
        // 받은 값은 빌린 채로 두지 않고 가진 값으로 옮겨 적습니다.
        let fake = |local: &LocalSide, commit: &Commit| {
            if let LocalSide::Base(base) = local {
                seen.borrow_mut().push((
                    base.repo.to_path_buf(),
                    base.commit.to_string(),
                    commit.value.clone(),
                ));
            }
            fixed()
        };
        let out = assemble(&input, answer(vec![tagged_blog()], vec![]), &fake);
        assert_eq!(
            *seen.borrow(),
            [(
                PathBuf::from("/opt/demo-base/demo-blog"),
                "b".repeat(40),
                Some("aaaaaaa".to_string()),
            )]
        );
        assert_eq!(out, only(read_section(vec![tagged_blog_row()])));
    }

    // 소스 라벨과 커밋 라벨로 이어진 프로젝트는 이번 때를 마지막으로 본 때로 적고 견준 끝을 담은 줄을 얻습니다.
    #[test]
    fn a_linked_project_gets_this_runs_row() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let a40 = "a".repeat(40);
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_source(key(BLOG_KEY))
                    .with_revision(&a40),
            ],
            vec![],
        );
        let out = built(&input_of(&[&blog], &me), read);
        assert_eq!(
            out,
            only(read_section(vec![DeployedProject {
                last_seen_at: Some(at()),
                compare: fixed(),
                containers: vec![DeployedContainer {
                    commit: Some(a40),
                    ..container("demo-blog-web-1")
                }],
                ..linked("demo-blog")
            }]))
        );
    }

    // 이어지지 않았고 지난 칸도 없는 프로젝트는 마지막으로 본 때가 없는 못 찾은 줄입니다.
    #[test]
    fn an_unlinked_project_never_seen_is_a_not_found_row_without_a_time() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let shop = shop();
        let out = built(
            &input_of(&[&blog, &shop], &me),
            answer(vec![tagged_blog()], vec![]),
        );
        let not_found = DeployedProject {
            name: "demo-shop".to_string(),
            linked_by: None,
            last_seen_at: None,
            commit: DeployedCommit {
                value: None,
                source: CommitSource::Unknown,
                partial: false,
            },
            compare: DeployCompare {
                result: CompareResult::Unknown,
                reason: Some(CompareReason::NoCommit),
                base: None,
                base_commit: None,
                behind: None,
                ahead: None,
            },
            folders: Vec::new(),
            containers: Vec::new(),
        };
        assert_eq!(out, only(read_section(vec![tagged_blog_row(), not_found])));
        assert_eq!(out.section.projects[1], missing("demo-shop", None));
    }

    // 이어지지 않은 프로젝트는 지난 칸의 같은 이름 줄에서 마지막으로 본 때를 잇습니다. 그 줄이 이어진 줄이든 못 찾은 줄이든 같습니다.
    #[test]
    fn an_unlinked_project_seen_before_keeps_the_last_seen_time() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let shop = shop();
        let past = section(vec![
            seen_at("demo-blog", earlier(20)),
            missing("demo-shop", Some(earlier(5))),
        ]);
        let input = DeployInput {
            last: Some(&past),
            ..input_of(&[&blog, &shop], &me)
        };
        let out = built(&input, answer(vec![], vec![]));
        assert_eq!(
            out,
            only(read_section(vec![
                missing("demo-blog", Some(earlier(20))),
                missing("demo-shop", Some(earlier(5))),
            ]))
        );
    }

    // 지난번에 못 찾았던 프로젝트가 다시 이어지면 마지막으로 본 때는 지난 값이 아니라 이번 때입니다.
    #[test]
    fn a_project_linked_again_gets_last_seen_now() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let past = section(vec![missing("demo-blog", Some(earlier(20)))]);
        let input = DeployInput {
            last: Some(&past),
            ..input_of(&[&blog], &me)
        };
        let out = built(&input, answer(vec![tagged_blog()], vec![]));
        assert_eq!(out, only(read_section(vec![tagged_blog_row()])));
    }

    // 폴더가 저장소가 아니거나 없으면 커밋을 고르지 못해 견준 끝이 unknown / no-commit이고, 폴더 줄은 경로만 적습니다.
    #[test]
    fn a_folder_that_is_no_repository_ends_in_no_commit() {
        let (blog, me) = (blog(), logins(&["demo"]));
        for end in [RepoState::NotRepo, RepoState::NoDir] {
            let read = answer(
                vec![
                    ctr("demo-blog-web-1")
                        .in_stack("demo-blog-live")
                        .with_image(BLOG_IMAGE)
                        .in_dir("/srv/demo/blog"),
                ],
                vec![folder("/srv/demo/blog").ended(end)],
            );
            let out = assemble(&input_of(&[&blog], &me), read, &compare);
            let row = DeployedProject {
                linked_by: Some(LinkedBy::ImageName),
                last_seen_at: Some(at()),
                folders: vec![dir("/srv/demo/blog", None)],
                containers: vec![shown("demo-blog-web-1", BLOG_IMAGE, None)],
                ..missing("demo-blog", None)
            };
            assert_eq!(out, only(read_section(vec![row])), "{end:?}");
        }
    }

    // 컨테이너가 하나도 없으면 떠 있다고 적은 프로젝트마다 못 찾은 줄 하나입니다.
    #[test]
    fn no_containers_means_a_not_found_row_per_declared_project() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let shop = shop();
        let out = built(&input_of(&[&blog, &shop], &me), answer(vec![], vec![]));
        assert_eq!(
            out,
            only(read_section(vec![
                missing("demo-blog", None),
                missing("demo-shop", None),
            ]))
        );
    }

    // 폴더를 읽는 쪽이 빼 기록이 없는 컨테이너는 커밋을 고르지 못하고, 줄에 폴더 줄이 없습니다.
    #[test]
    fn a_folder_without_a_record_ends_in_no_commit_and_has_no_folder_row() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image(BLOG_IMAGE)
                    .dropped(),
            ],
            vec![],
        );
        let out = assemble(&input_of(&[&blog], &me), read, &compare);
        let row = DeployedProject {
            linked_by: Some(LinkedBy::ImageName),
            last_seen_at: Some(at()),
            containers: vec![shown("demo-blog-web-1", BLOG_IMAGE, None)],
            ..missing("demo-blog", None)
        };
        assert_eq!(out, only(read_section(vec![row])));
    }

    // 끝이 read가 아닌 답은 답에 컨테이너가 있어도, 지난 칸이 있어도 끝과 해 본 때만 적고 줄을 만들지 않습니다.
    #[test]
    fn an_answer_that_was_not_read_keeps_only_the_state_and_the_tried_time() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let past = section(vec![seen_at("demo-blog", earlier(20))]);
        let input = DeployInput {
            last: Some(&past),
            ..input_of(&[&blog], &me)
        };
        for state in [
            DeployState::NoDocker,
            DeployState::Timeout,
            DeployState::Cut,
        ] {
            let out = built(
                &input,
                DeployRead {
                    state,
                    ..answer(vec![tagged_blog()], vec![])
                },
            );
            assert_eq!(
                out,
                only(DeploySection {
                    state,
                    tried_at: at(),
                    read_at: None,
                    unsorted: 0,
                    withheld: 0,
                    projects: Vec::new(),
                    unregistered: Vec::new(),
                }),
                "{state:?}"
            );
        }
    }

    // 줄의 컨테이너는 답의 차례도 글자 그대로의 차례도 아닌 이름 순입니다.
    #[test]
    fn containers_of_a_row_are_in_name_order() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let read = answer(
            vec![
                tagged_blog(),
                ctr("Demo-blog-zeta-1")
                    .in_stack("demo-blog-live")
                    .with_image("postgres:16"),
                ctr("demo-blog-api-1")
                    .in_stack("demo-blog-live")
                    .with_image("redis:7"),
            ],
            vec![],
        );
        let out = built(&input_of(&[&blog], &me), read);
        let order: Vec<&str> = one_row(&out)
            .containers
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(
            order,
            ["demo-blog-api-1", "demo-blog-web-1", "Demo-blog-zeta-1"]
        );
    }

    // 설정에서 세 목록을 가르고, 떠 있다고 적은 프로젝트마다 이어진 것이 없어도 줄 하나를 설정 순서로 둡니다.
    #[test]
    fn rows_follow_the_config_order_and_every_declared_project_has_one() {
        let cfg = Config {
            identity: logins(&["demo"]),
            projects: vec![
                shop(),
                company("demo-work", "https://github.com/example-corp/demo-work.git"),
                ProjectConfig {
                    deployed: None,
                    ..project("demo-notes", Some("https://github.com/demo/demo-notes.git"))
                },
                project(
                    "demo-fork",
                    Some("https://github.com/example-org/demo-fork.git"),
                ),
                blog(),
            ],
            ..Config::default()
        };
        let server = DeviceEntry {
            name: "demo-server".to_string(),
            kind: DeviceKind::Server,
            scope: Scope::Personal,
            ssh: Some("demo-server".to_string()),
        };
        let input = DeployInput::new(&cfg, &server, &[], None, HOMES, at());
        assert_eq!(names(&input.declared), ["demo-shop", "demo-blog"]);
        assert_eq!(names(&input.others), ["demo-notes"]);
        assert_eq!(names(&input.guard_only), ["demo-work", "demo-fork"]);
        let out = built(&input, answer(vec![tagged_blog()], vec![]));
        let rows: Vec<(&str, Option<LinkedBy>)> = out
            .section
            .projects
            .iter()
            .map(|p| (p.name.as_str(), p.linked_by))
            .collect();
        assert_eq!(
            rows,
            [
                ("demo-shop", None),
                ("demo-blog", Some(LinkedBy::ImageName))
            ]
        );
    }

    // 폴더 줄의 가지는 쓸 수 있는 폴더에만 적습니다. 다른 저장소의 폴더와 기록이 오지 않은 폴더도 경로는 적습니다.
    #[test]
    fn a_folder_branch_is_written_only_for_a_usable_folder() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let a40 = "a".repeat(40);
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image(BLOG_IMAGE)
                    .in_dir("/srv/demo/blog"),
                ctr("demo-blog-worker-1")
                    .in_stack("demo-blog-live")
                    .with_image(BLOG_IMAGE)
                    .in_dir("/srv/demo/other"),
                ctr("demo-blog-cron-1")
                    .in_stack("demo-blog-live")
                    .with_image(BLOG_IMAGE)
                    .in_dir("/srv/demo/norecord")
                    .dropped(),
            ],
            vec![
                on_branch(
                    folder("/srv/demo/blog")
                        .with_remote(key(BLOG_KEY))
                        .with_head(&a40),
                    "main",
                ),
                on_branch(
                    folder("/srv/demo/other")
                        .with_remote(key(OTHER_KEY))
                        .with_head(&a40),
                    "release",
                ),
            ],
        );
        let out = built(&input_of(&[&blog], &me), read);
        assert_eq!(
            one_row(&out).folders,
            [
                dir("/srv/demo/blog", Some("main")),
                dir("/srv/demo/norecord", None),
                dir("/srv/demo/other", None),
            ]
        );
    }

    // 커밋을 말하지 않는 컨테이너는 줄에서 커밋이 비고, 말한 컨테이너의 값으로 정한 줄의 커밋은 그대로입니다.
    #[test]
    fn a_silent_container_has_no_commit_in_its_row() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let read = answer(
            vec![
                tagged_blog(),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog-live")
                    .with_image("postgres:16"),
            ],
            vec![],
        );
        let out = built(&input_of(&[&blog], &me), read);
        assert_eq!(
            one_row(&out).containers,
            [
                shown("demo-blog-db-1", "postgres:16", None),
                shown("demo-blog-web-1", BLOG_SHA_IMAGE, Some("aaaaaaa")),
            ]
        );
        assert_eq!(one_row(&out).commit, tagged_blog_row().commit);
    }

    // 근원이 mixed나 unknown인 커밋은 값이 없고, mixed여도 컨테이너마다의 커밋은 남습니다.
    #[test]
    fn mixed_and_unknown_commits_have_no_value() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let mixed = answer(
            vec![
                tagged_blog(),
                ctr("demo-blog-worker-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:sha-bbbbbbb"),
            ],
            vec![],
        );
        let out = built(&input_of(&[&blog], &me), mixed);
        assert_eq!(
            one_row(&out).commit,
            DeployedCommit {
                value: None,
                source: CommitSource::Mixed,
                partial: false,
            }
        );
        let commits: Vec<Option<String>> = one_row(&out)
            .containers
            .iter()
            .map(|c| c.commit.clone())
            .collect();
        assert_eq!(
            commits,
            [Some("aaaaaaa".to_string()), Some("bbbbbbb".to_string())]
        );

        let unknown = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image(BLOG_IMAGE),
            ],
            vec![],
        );
        let out = built(&input_of(&[&blog], &me), unknown);
        assert_eq!(
            one_row(&out).commit,
            DeployedCommit {
                value: None,
                source: CommitSource::Unknown,
                partial: false,
            }
        );
    }

    // 두 홈 아래의 경로는 같은 글이 되어 한 줄이고, 줄의 폴더와 넘기는 두 목록은 모두 줄인 글의 글자 순입니다.
    // 인증 정보가 든 폴더는 이어진 프로젝트의 것만 넘깁니다.
    #[test]
    fn two_paths_that_shorten_to_the_same_text_make_one_folder_row() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let a40 = "a".repeat(40);
        let mine = |name: &str, path: &str| {
            ctr(name)
                .in_stack("demo-blog-live")
                .with_image(BLOG_IMAGE)
                .in_dir(path)
        };
        let head = |path: &str, remote: &str| folder(path).with_remote(key(remote)).with_head(&a40);
        // 원격 주소에 인증 정보가 든 기록입니다.
        let with_token = |repo: RepoRead| RepoRead {
            had_credentials: true,
            ..repo
        };
        let read = answer(
            vec![
                mine("demo-blog-web-1", "/opt/demo-home/dev/demo-blog"),
                mine("demo-blog-api-1", "/srv/demo/api"),
                mine("demo-blog-worker-1", "/srv/demo/home-real/dev/demo-blog"),
                mine("demo-blog-cron-1", "/opt/demo-home/jobs"),
                mine("demo-blog-jobs-1", "/srv/demo/home-real/jobs"),
                mine("demo-blog-mail-1", "/srv/demo/mail"),
                // 어느 프로젝트에도 이어지지 않는 묶음입니다.
                ctr("demo-extra-1").in_dir("/srv/demo/extra"),
            ],
            vec![
                // 다른 저장소라 쓸 수 없는 폴더입니다. 가지를 적지 않습니다.
                with_token(on_branch(
                    head("/opt/demo-home/dev/demo-blog", OTHER_KEY),
                    "stale",
                )),
                with_token(on_branch(
                    head("/srv/demo/api", BLOG_KEY).under_parent(),
                    "api",
                )),
                with_token(on_branch(
                    head("/srv/demo/home-real/dev/demo-blog", BLOG_KEY),
                    "main",
                )),
                folder("/opt/demo-home/jobs").ended(RepoState::Timeout),
                folder("/srv/demo/home-real/jobs").ended(RepoState::Timeout),
                folder("/srv/demo/mail").ended(RepoState::Failed),
                with_token(head("/srv/demo/extra", OTHER_KEY)),
            ],
        );
        let out = built(&input_of(&[&blog], &me), read);
        assert_eq!(
            one_row(&out).folders,
            [
                dir("/srv/demo/api", Some("api")),
                dir("/srv/demo/mail", None),
                dir("~/dev/demo-blog", Some("main")),
                dir("~/jobs", None),
            ]
        );
        let token = |path: &str, sub: bool| TokenFolder {
            path: path.to_string(),
            sub,
        };
        assert_eq!(
            out.token_folders,
            BTreeMap::from([(
                "demo-blog".to_string(),
                vec![
                    token("/srv/demo/api", true),
                    token("~/dev/demo-blog", false)
                ],
            )])
        );
        assert_eq!(
            out.unread_folders,
            BTreeMap::from([(
                "demo-blog".to_string(),
                vec!["/srv/demo/mail".to_string(), "~/jobs".to_string()],
            )])
        );
    }

    // 이미지가 개인 프로젝트의 저장소이고 소스 라벨만 회사 쪽이면 걸리지 않고 이미지 이름으로 이어집니다.
    #[test]
    fn a_company_source_label_on_a_personal_image_is_not_caught() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let read = answer(
            vec![tagged_blog().with_source(key("github.com example-corp/demo-work"))],
            vec![],
        );
        let out = built(&input_hiding(&blog, &work, &me), read);
        assert_eq!(out, only(read_section(vec![tagged_blog_row()])));
    }

    // 등록한 원격과 이 장비의 폴더 경로에 든 글자가 칸으로 새지 않습니다. 보이지 않는 표시 글자도 그대로 찾습니다.
    #[test]
    fn no_text_of_the_section_carries_a_marker_character() {
        let (me, work) = (logins(&["demo"]), work());
        let blog = ProjectConfig {
            remote: Some("git@github.com:demo/demo-blog.git".to_string()),
            path: Some("~/문서\u{ad}\u{e0020}/demo blog".to_string()),
            ..blog()
        };
        let notes = notes();
        let input = DeployInput {
            others: vec![&notes],
            ..input_hiding(&blog, &work, &me)
        };
        // 읽는 쪽이 표시 글자가 든 폴더 경로를 버린 뒤의 답입니다. 폴더는 없는 값이고 그 폴더의 기록은 없습니다.
        let read = answer(
            vec![
                tagged_blog().dropped(),
                ctr("demo-notes-web-1")
                    .in_stack("demo-notes")
                    .with_image(NOTES_IMAGE),
            ],
            vec![],
        );
        let out = built(&input, read);
        let probe = serde_json::to_string("\u{ad}\u{e0020}").unwrap();
        assert!(probe.contains('\u{ad}') && probe.contains('\u{e0020}'));
        let text = serde_json::to_string(&out.section).unwrap();
        assert!(text.contains("demo-blog-web-1"), "{text}");
        assert!(!text.contains('\u{ad}'), "{text}");
        assert!(!text.contains('\u{e0020}'), "{text}");
        assert!(!text.contains(' '), "{text}");
        assert!(!text.contains("://"), "{text}");
        assert!(!text.contains('@'), "{text}");
        assert!(!text.chars().any(|c| ('가'..='힣').contains(&c)), "{text}");
    }

    // 가리지 않았다면 이어졌을 컨테이너를 거르개가 가린 프로젝트는 넘기고, 그 묶음은 통째로 가립니다.
    #[test]
    fn a_project_whose_container_the_guard_hid_is_handed_over() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let past = section(vec![seen_at("demo-blog", earlier(20))]);
        let input = DeployInput {
            last: Some(&past),
            ..input_hiding(&blog, &work, &me)
        };
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_source(key(BLOG_KEY))
                    .with_image("ghcr.io/example-corp/demo-work:3"),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog-live")
                    .with_image("postgres:16"),
            ],
            vec![],
        );
        let out = built(&input, read);
        assert_eq!(
            out,
            Assembled {
                withheld_projects: vec!["demo-blog".to_string()],
                ..only(DeploySection {
                    withheld: 2,
                    ..read_section(vec![missing("demo-blog", Some(earlier(20)))])
                })
            }
        );
    }

    // [Q1] 다 읽은 남은 묶음은 까닭 없는 등록하지 않은 줄이고, 줄은 이름의 차례입니다.
    #[test]
    fn a_fully_read_leftover_bundle_is_a_row_without_a_reason() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let notes = notes();
        let input = DeployInput {
            others: vec![&notes],
            ..input_hiding(&blog, &work, &me)
        };
        let read = answer(
            vec![
                tagged_blog(),
                ctr("demo-notes-web-1")
                    .in_stack("demo-notes")
                    .with_image(NOTES_IMAGE),
                ctr("demo-cache-1").with_image("redis:7"),
            ],
            vec![],
        );
        let out = built(&input, read);
        assert_eq!(
            out,
            only(DeploySection {
                unregistered: vec![
                    loose_row(
                        "demo-cache-1",
                        false,
                        None,
                        vec![shown("demo-cache-1", "redis:7", None)]
                    ),
                    UnregisteredDeploy {
                        repo: Some("demo/demo-notes".to_string()),
                        repo_host: Some("github.com".to_string()),
                        same_repo_as: vec!["demo-notes".to_string()],
                        ..loose_row(
                            "demo-notes",
                            true,
                            None,
                            vec![shown("demo-notes-web-1", NOTES_IMAGE, None)]
                        )
                    },
                ],
                ..read_section(vec![tagged_blog_row()])
            })
        );
    }

    // [Q1] 신원을 다 읽지 못한 남은 묶음은 가르지 못한 묶음으로 세고, 줄에 읽지 못한 까닭을 적습니다.
    #[test]
    fn a_leftover_bundle_with_an_unread_identity_counts_as_unsorted() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let read = answer(vec![extra()], vec![extra_dir(RepoState::Timeout)]);
        let out = built(&input_hiding(&blog, &work, &me), read);
        assert_eq!(
            out,
            only(DeploySection {
                unsorted: 1,
                unregistered: vec![loose_row(
                    "demo-extra",
                    true,
                    Some(UnreadReason::Timeout),
                    vec![shown("demo-extra-web-1", "nginx:1", None)]
                )],
                ..read_section(vec![missing("demo-blog", None)])
            })
        );
    }

    // [Q1] 가르지 못한 채 거르개가 가린 묶음은 줄이 없지만 세고, 걸리지 않은 컨테이너까지 withheld에 듭니다.
    #[test]
    fn an_unsorted_bundle_the_guard_hides_has_no_row_but_is_counted() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let read = answer(
            vec![extra(), agent("demo-extra-agent-1").in_stack("demo-extra")],
            vec![extra_dir(RepoState::Timeout)],
        );
        let out = built(&input_hiding(&blog, &work, &me), read);
        assert_eq!(
            out,
            only(DeploySection {
                unsorted: 1,
                withheld: 2,
                ..read_section(vec![missing("demo-blog", None)])
            })
        );
    }

    // 가르지 못한 묶음이 곁에 있어도, 걸린 컨테이너의 이미지가 이 프로젝트의 저장소면 그 프로젝트를 넘깁니다.
    #[test]
    fn a_withheld_project_beside_an_unsorted_bundle_is_handed_over() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let past = section(vec![missing("demo-blog", Some(earlier(20)))]);
        let input = DeployInput {
            last: Some(&past),
            ..input_hiding(&blog, &work, &me)
        };
        let read = answer(
            vec![
                ctr("demo-work-web-1")
                    .in_stack("demo-work")
                    .with_image(BLOG_SHA_IMAGE),
                ctr("demo-work-db-1")
                    .in_stack("demo-work")
                    .with_image("postgres:16"),
                extra(),
            ],
            vec![extra_dir(RepoState::Timeout)],
        );
        let out = built(&input, read);
        assert_eq!(
            out.section.projects,
            [missing("demo-blog", Some(earlier(20)))]
        );
        assert_eq!((out.section.unsorted, out.section.withheld), (1, 2));
        assert_eq!(out.withheld_projects, ["demo-blog"]);
    }

    // 이어진 묶음에서 걸린 컨테이너만 남은 조각은 다 읽지 못했어도 가르지 못한 묶음으로 세지 않고 가린 수에만 듭니다.
    #[test]
    fn a_caught_piece_of_a_linked_bundle_is_withheld_but_not_unsorted() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let read = answer(
            vec![
                tagged_blog(),
                agent("demo-blog-agent-1")
                    .in_stack("demo-blog-live")
                    .dropped(),
            ],
            vec![],
        );
        let out = built(&input_hiding(&blog, &work, &me), read);
        assert_eq!(
            out,
            only(DeploySection {
                withheld: 1,
                ..read_section(vec![tagged_blog_row()])
            })
        );
    }

    // 컨테이너 이름으로 하나만 이은 묶음의 나머지는 걸린 컨테이너뿐이어도 가르지 못한 묶음으로 셉니다.
    #[test]
    fn the_caught_rest_of_a_bundle_linked_by_container_name_is_unsorted() {
        let (me, work) = (logins(&["demo"]), work());
        let tool = project("demo-tool", None);
        let read = answer(
            vec![
                ctr("demo-tool").in_stack("demo-misc"),
                agent("demo-misc-agent-1").in_stack("demo-misc").dropped(),
            ],
            vec![],
        );
        let out = built(&input_hiding(&tool, &work, &me), read);
        assert_eq!(one_row(&out).linked_by, Some(LinkedBy::ContainerName));
        assert_eq!((out.section.unsorted, out.section.withheld), (1, 1));
        assert!(out.section.unregistered.is_empty());
    }

    // 걸리지 않은 컨테이너는 다 읽었어도, 걸린 컨테이너도 그 묶음의 컨테이너로 쳐 가르지 못한 묶음이 됩니다.
    #[test]
    fn a_caught_container_alone_can_make_a_leftover_bundle_unsorted() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let read = answer(
            vec![
                tagged_blog(),
                extra(),
                agent("demo-extra-agent-1").in_stack("demo-extra").dropped(),
            ],
            vec![extra_dir(RepoState::Read)],
        );
        let out = built(&input_hiding(&blog, &work, &me), read);
        assert_eq!(
            out,
            only(DeploySection {
                unsorted: 1,
                withheld: 2,
                ..read_section(vec![tagged_blog_row()])
            })
        );
    }

    // 이어진 묶음에 회사 주인의 이미지가 있으면 그 컨테이너만 빠지고, 그 이름과 이미지는 칸에 남지 않습니다.
    #[test]
    fn a_company_owned_image_in_a_linked_bundle_takes_only_that_container() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let read = answer(
            vec![
                tagged_blog(),
                agent("demo-blog-agent-1").in_stack("demo-blog-live"),
            ],
            vec![],
        );
        let out = built(&input_hiding(&blog, &work, &me), read);
        assert_eq!(
            out,
            only(DeploySection {
                withheld: 1,
                ..read_section(vec![tagged_blog_row()])
            })
        );
        let text = serde_json::to_string(&out.section).unwrap();
        assert!(!text.contains("demo-blog-agent-1"), "{text}");
        assert!(!text.contains("example-corp"), "{text}");
        assert!(text.contains("demo-blog-web-1"), "{text}");
    }

    // 두 프로젝트가 함께 쓰는 저장소는 거르개에 들지 않고, 회사 프로젝트의 이름과 같은 컨테이너와 묶음만 걸립니다.
    #[test]
    fn a_repository_shared_across_scopes_is_not_caught_but_the_company_name_is() {
        let me = logins(&["demo"]);
        let mono = "https://github.com/demo/demo-mono.git";
        let web = project("demo-mono-web", Some(mono));
        let admin = company("demo-mono-admin", mono);
        let image = "ghcr.io/demo/demo-mono:sha-aaaaaaa";
        let read = answer(
            vec![
                ctr("demo-mono-web-1")
                    .in_stack("demo-mono-live")
                    .with_image(image),
                ctr("demo-mono-admin").with_image(image),
                ctr("demo-mono-admin-api-1")
                    .in_stack("demo-mono-admin")
                    .with_image(image),
            ],
            vec![],
        );
        let out = built(&input_hiding(&web, &admin, &me), read);
        assert_eq!(one_row(&out).linked_by, Some(LinkedBy::ImageName));
        let row_names: Vec<&str> = one_row(&out)
            .containers
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(row_names, ["demo-mono-web-1"]);
        assert_eq!((out.section.unsorted, out.section.withheld), (0, 2));
        assert!(out.section.unregistered.is_empty());
        assert!(out.withheld_projects.is_empty());
    }

    // 걸린 컨테이너는 줄에서 빠지고 가린 수에 한 번만 듭니다. 커밋의 partial은 걸린 컨테이너를 뺀 뒤의 값입니다.
    #[test]
    fn a_caught_container_is_left_out_of_the_row_and_withheld_once() {
        let (blog, me) = (blog(), logins(&["demo"]));
        let a40 = "a".repeat(40);
        let row_names = |out: &Assembled| -> Vec<String> {
            one_row(out)
                .containers
                .iter()
                .map(|c| c.name.clone())
                .collect()
        };

        let corp = company(
            "demo-corp-web",
            "https://github.com/example-corp/demo-corp-web.git",
        );
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_source(key(BLOG_KEY))
                    .with_revision(&a40)
                    .with_image(BLOG_IMAGE),
                ctr("demo-corp-web")
                    .in_stack("demo-blog")
                    .with_image(BLOG_IMAGE),
            ],
            vec![],
        );
        let out = built(&input_hiding(&blog, &corp, &me), read);
        assert_eq!(row_names(&out), ["demo-blog-web-1"]);
        assert_eq!(
            one_row(&out).commit,
            DeployedCommit {
                value: Some(a40.clone()),
                source: CommitSource::ImageLabel,
                partial: true,
            }
        );
        assert_eq!(out.section.withheld, 1);

        let tool = company(
            "demo-agent",
            "https://github.com/example-org/demo-agent.git",
        );
        let read = answer(
            vec![
                tagged_blog(),
                ctr("demo-blog-worker-1")
                    .in_stack("demo-blog-live")
                    .with_image(BLOG_SHA_IMAGE),
                ctr("demo-blog-agent-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/example-org/demo-agent:1"),
            ],
            vec![],
        );
        let out = built(&input_hiding(&blog, &tool, &me), read);
        assert_eq!(row_names(&out), ["demo-blog-web-1", "demo-blog-worker-1"]);
        assert_eq!(one_row(&out).commit, tagged_blog_row().commit);
        assert_eq!(out.section.withheld, 1);
    }

    // 가르지 못한 묶음이 있어도 지난 이어진 줄이 없으면 못 찾은 줄입니다.
    #[test]
    fn with_an_unsorted_bundle_and_no_last_linked_row_the_row_is_not_found() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let read = || answer(vec![extra()], vec![extra_dir(RepoState::Timeout)]);

        let out = built(&input_hiding(&blog, &work, &me), read());
        assert_eq!(out.section.projects, [missing("demo-blog", None)]);
        assert_eq!(out.section.unsorted, 1);
        assert!(out.withheld_projects.is_empty());

        let past = section(vec![missing("demo-blog", Some(earlier(20)))]);
        let input = DeployInput {
            last: Some(&past),
            ..input_hiding(&blog, &work, &me)
        };
        let out = built(&input, read());
        assert_eq!(
            out.section.projects,
            [missing("demo-blog", Some(earlier(20)))]
        );
        assert_eq!(out.section.unsorted, 1);
        assert!(out.withheld_projects.is_empty());
    }

    // 이어진 프로젝트 곁의 다른 묶음이 폴더를 읽지 못했으면 가르지 못한 묶음이고, 그 컨테이너와 폴더는 줄에 없습니다.
    #[test]
    fn a_second_bundle_with_an_unread_folder_stays_unsorted() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let read = answer(
            vec![
                tagged_blog(),
                ctr("demo-blog-jobs-1")
                    .in_stack("demo-blog-jobs")
                    .with_image("demo-blog-jobs:latest")
                    .in_dir("/srv/demo/jobs"),
            ],
            vec![folder("/srv/demo/jobs").ended(RepoState::Timeout)],
        );
        let out = built(&input_hiding(&blog, &work, &me), read);
        assert_eq!(out.section.projects, [tagged_blog_row()]);
        assert_eq!(out.section.unsorted, 1);
        assert!(out.unread_folders.is_empty());
    }

    // 끝이 read이고 지난 줄을 두지 않은 칸은 같은 거르개로 다시 걸러도 그대로입니다.
    #[test]
    fn refiltering_a_freshly_read_section_changes_nothing() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let notes = notes();
        let input = DeployInput {
            others: vec![&notes],
            ..input_hiding(&blog, &work, &me)
        };
        let read = answer(
            vec![
                tagged_blog(),
                agent("demo-blog-agent-1").in_stack("demo-blog-live"),
                ctr("demo-notes-web-1")
                    .in_stack("demo-notes")
                    .with_image(NOTES_IMAGE),
            ],
            vec![],
        );
        let out = built(&input, read);
        // 거를 것이 있던 답이고, 걸린 컨테이너는 이미 빠졌습니다.
        assert_eq!(out.section.withheld, 1);
        assert_eq!(out.section.projects, [tagged_blog_row()]);
        let report = Report {
            schema_version: SCHEMA_VERSION,
            file: ReportFile::Personal,
            generated_at: at(),
            projects: Vec::new(),
            devices: vec![DeviceSection {
                deploy: Some(out.section.clone()),
                ..DeviceSection::read("demo-server", at(), None, Vec::new())
            }],
            findings: Vec::new(),
            plugins: Vec::new(),
            lookups: Vec::new(),
        };
        let again =
            keep_personal_deploy(report, &me, &|_: &str| build_guard(&[&work], &[&blog], &me));
        assert_eq!(again.devices[0].deploy.as_ref(), Some(&out.section));
    }

    // 가르지 못한 묶음이 있으면 지난 이어진 줄을 그대로 두고, 화면은 마지막으로 본 때가 읽은 때보다 앞선 것으로 압니다.
    #[test]
    fn with_an_unsorted_bundle_the_last_linked_row_stays() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let past = section(vec![seen_at("demo-blog", earlier(20))]);
        let input = DeployInput {
            last: Some(&past),
            ..input_hiding(&blog, &work, &me)
        };
        let out = built(
            &input,
            answer(vec![extra()], vec![extra_dir(RepoState::Timeout)]),
        );
        assert_eq!(one_row(&out), &seen_at("demo-blog", earlier(20)));
        assert!(one_row(&out).last_seen_at < out.section.read_at);
        assert_eq!(out.section.unsorted, 1);
        assert!(out.withheld_projects.is_empty());
    }

    // 커밋을 고를 차례의 폴더를 읽지 못하면 커밋을 모르고, 그 폴더를 넘기는 목록에 넣습니다. 이어진 묶음은 가르지 못한 묶음이 아닙니다.
    #[test]
    fn an_unread_folder_in_turn_makes_the_commit_unknown() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image(BLOG_IMAGE)
                    .in_dir("/opt/demo-home/dev/demo-blog"),
            ],
            vec![folder("/opt/demo-home/dev/demo-blog").ended(RepoState::Timeout)],
        );
        let out = assemble(&input_hiding(&blog, &work, &me), read, &compare);
        let row = DeployedProject {
            linked_by: Some(LinkedBy::ImageName),
            last_seen_at: Some(at()),
            compare: DeployCompare {
                result: CompareResult::Unknown,
                reason: Some(CompareReason::FolderUnread),
                base: None,
                base_commit: None,
                behind: None,
                ahead: None,
            },
            folders: vec![dir("~/dev/demo-blog", None)],
            containers: vec![shown("demo-blog-web-1", BLOG_IMAGE, None)],
            ..missing("demo-blog", None)
        };
        assert_eq!(
            out,
            Assembled {
                unread_folders: BTreeMap::from([(
                    "demo-blog".to_string(),
                    vec!["~/dev/demo-blog".to_string()]
                )]),
                ..only(read_section(vec![row]))
            }
        );
    }

    // 이미지가 말한 커밋 곁에 읽지 못한 폴더가 있으면 폴더 줄의 가지만 빕니다. 걸린 컨테이너만 쓰는 폴더는 넘기지 않습니다.
    #[test]
    fn an_unread_folder_beside_an_image_commit_only_blanks_the_branch() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let read = answer(
            vec![
                tagged_blog().in_dir("/srv/demo/blog"),
                agent("demo-blog-agent-1")
                    .in_stack("demo-blog-live")
                    .in_dir("/srv/demo/agent"),
            ],
            vec![
                folder("/srv/demo/blog").ended(RepoState::Failed),
                folder("/srv/demo/agent").ended(RepoState::Timeout),
            ],
        );
        let out = built(&input_hiding(&blog, &work, &me), read);
        let row = DeployedProject {
            folders: vec![dir("/srv/demo/blog", None)],
            ..tagged_blog_row()
        };
        assert_eq!(
            out,
            Assembled {
                unread_folders: BTreeMap::from([(
                    "demo-blog".to_string(),
                    vec!["/srv/demo/blog".to_string()]
                )]),
                ..only(DeploySection {
                    withheld: 1,
                    ..read_section(vec![row])
                })
            }
        );
    }

    // 지난 줄을 둘 때 걸린 컨테이너와 그 컨테이너만 쓰던 폴더 줄을 빼고, withheld는 더 올리지 않습니다.
    #[test]
    fn containers_to_drop_leave_the_kept_last_row_with_their_folders() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let past = section(vec![past_row(
            vec![
                dir("/srv/demo/agent", Some("main")),
                dir("/srv/demo/blog", Some("main")),
            ],
            vec![container("demo-blog-agent-1"), container("demo-blog-web-1")],
        )]);
        let input = DeployInput {
            last: Some(&past),
            ..input_hiding(&blog, &work, &me)
        };
        let read = answer(
            vec![
                agent("demo-blog-agent-1")
                    .in_stack("demo-agents")
                    .in_dir("/srv/demo/agent"),
                extra(),
            ],
            vec![folder("/srv/demo/agent"), extra_dir(RepoState::Timeout)],
        );
        let out = built(&input, read);
        assert_eq!(
            one_row(&out),
            &past_row(
                vec![dir("/srv/demo/blog", Some("main"))],
                vec![container("demo-blog-web-1")]
            )
        );
        assert_eq!((out.section.unsorted, out.section.withheld), (1, 1));
        assert!(out.withheld_projects.is_empty());
    }

    // 지난 줄의 컨테이너가 모두 빠지면 못 찾은 줄이 되고, 그 프로젝트를 넘깁니다.
    #[test]
    fn a_kept_last_row_left_without_containers_becomes_not_found() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let past = section(vec![past_row(
            vec![],
            vec![container("demo-blog-db-1"), container("demo-blog-web-1")],
        )]);
        let input = DeployInput {
            last: Some(&past),
            ..input_hiding(&blog, &work, &me)
        };
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-work")
                    .with_image("nginx:1"),
                ctr("demo-blog-db-1")
                    .in_stack("demo-work")
                    .with_image("postgres:16"),
                extra(),
            ],
            vec![extra_dir(RepoState::Timeout)],
        );
        let out = built(&input, read);
        assert_eq!(
            out.section.projects,
            [missing("demo-blog", Some(earlier(20)))]
        );
        assert_eq!((out.section.unsorted, out.section.withheld), (1, 2));
        assert_eq!(out.withheld_projects, ["demo-blog"]);
    }

    // 신원을 다 읽은 묶음을 묶음째 가리면 걸리지 않은 컨테이너까지 지난 줄에서 빠집니다.
    #[test]
    fn a_fully_read_withheld_bundle_takes_every_container_from_the_last_row() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let past = section(vec![past_row(
            vec![],
            vec![container("demo-blog-db-1"), container("demo-blog-web-1")],
        )]);
        let input = DeployInput {
            last: Some(&past),
            ..input_hiding(&blog, &work, &me)
        };
        let read = answer(
            vec![
                agent("demo-blog-web-1").in_stack("demo-blog-live"),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog-live")
                    .with_image("postgres:16"),
                extra(),
            ],
            vec![extra_dir(RepoState::Timeout)],
        );
        let out = built(&input, read);
        assert_eq!(
            out.section.projects,
            [missing("demo-blog", Some(earlier(20)))]
        );
        assert_eq!((out.section.unsorted, out.section.withheld), (1, 2));
        assert_eq!(out.withheld_projects, ["demo-blog"]);
    }

    // 가르지 못한 채 묶음째 가린 묶음에서는 걸린 컨테이너만 지난 줄에서 빠지고, 남는 컨테이너가 함께 쓰는 폴더의 줄은 남습니다.
    #[test]
    fn a_bundle_hidden_unsorted_takes_only_the_caught_container_from_the_last_row() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let past = section(vec![past_row(
            vec![dir("/srv/demo/blog", Some("main"))],
            vec![container("demo-blog-agent-1"), container("demo-blog-web-1")],
        )]);
        let input = DeployInput {
            last: Some(&past),
            ..input_hiding(&blog, &work, &me)
        };
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("demo-blog-web:latest")
                    .in_dir("/srv/demo/blog"),
                agent("demo-blog-agent-1")
                    .in_stack("demo-blog-live")
                    .in_dir("/srv/demo/blog"),
            ],
            vec![folder("/srv/demo/blog").ended(RepoState::Timeout)],
        );
        let out = built(&input, read);
        assert_eq!(
            out,
            only(DeploySection {
                unsorted: 1,
                withheld: 2,
                ..read_section(vec![past_row(
                    vec![dir("/srv/demo/blog", Some("main"))],
                    vec![container("demo-blog-web-1")]
                )])
            })
        );
    }

    // 지난 줄에서 뺀 컨테이너만 쓰던 폴더의 경로는 칸에 남지 않습니다.
    #[test]
    fn a_folder_only_dropped_containers_used_leaves_the_kept_row() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let past = section(vec![past_row(
            vec![
                dir("/srv/demo/blog", Some("main")),
                dir("/srv/demo/zz-agent-only", Some("main")),
            ],
            vec![container("demo-blog-agent-1"), container("demo-blog-web-1")],
        )]);
        let input = DeployInput {
            last: Some(&past),
            ..input_hiding(&blog, &work, &me)
        };
        let read = answer(
            vec![
                agent("demo-blog-agent-1").in_dir("/srv/demo/zz-agent-only"),
                extra(),
            ],
            vec![
                folder("/srv/demo/zz-agent-only"),
                extra_dir(RepoState::Timeout),
            ],
        );
        let out = built(&input, read);
        let text = serde_json::to_string(&out.section).unwrap();
        assert!(!text.contains("zz-agent-only"), "{text}");
        assert!(text.contains("/srv/demo/blog"), "{text}");
    }

    // 걸린 컨테이너는 빠지고, 남는 컨테이너가 이번 답에서 함께 쓰는 폴더의 줄은 남습니다.
    #[test]
    fn a_folder_a_remaining_container_still_uses_stays() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let past = section(vec![past_row(
            vec![dir("/srv/demo/zz-shared", Some("main"))],
            vec![container("demo-blog-agent-1"), container("demo-blog-web-1")],
        )]);
        let input = DeployInput {
            last: Some(&past),
            ..input_hiding(&blog, &work, &me)
        };
        let read = answer(
            vec![
                ctr("demo-blog-web-1").in_dir("/srv/demo/zz-shared"),
                agent("demo-blog-agent-1").in_dir("/srv/demo/zz-shared"),
            ],
            vec![folder("/srv/demo/zz-shared").ended(RepoState::Timeout)],
        );
        let out = built(&input, read);
        assert_eq!(
            one_row(&out),
            &past_row(
                vec![dir("/srv/demo/zz-shared", Some("main"))],
                vec![container("demo-blog-web-1")]
            )
        );
        assert_eq!(out.section.withheld, 1);
    }

    // 다시 거르기가 이름을 먼저 뺀 지난 줄에서도, 조립이 컨테이너의 폴더를 줄의 폴더와 같은 글로 줄여 건네면 그 폴더 줄이 빠집니다.
    #[test]
    fn a_dropped_containers_folder_goes_even_when_its_name_already_left_the_row() {
        let (blog, me, work) = (blog(), logins(&["demo"]), work());
        let past = section(vec![past_row(
            vec![
                dir("/srv/demo/blog", Some("main")),
                dir("~/agent", Some("main")),
            ],
            vec![container("demo-blog-web-1")],
        )]);
        let input = DeployInput {
            last: Some(&past),
            ..input_hiding(&blog, &work, &me)
        };
        let read = answer(
            vec![
                agent("demo-blog-agent-1").in_dir("/opt/demo-home/agent"),
                extra(),
            ],
            vec![
                folder("/opt/demo-home/agent"),
                extra_dir(RepoState::Timeout),
            ],
        );
        let out = built(&input, read);
        assert_eq!(
            one_row(&out),
            &past_row(
                vec![dir("/srv/demo/blog", Some("main"))],
                vec![container("demo-blog-web-1")]
            )
        );
    }
}
