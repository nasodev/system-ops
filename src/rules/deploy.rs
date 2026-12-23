// 서버에 떠 있는 것의 칸(DeploySection)에서 finding을 만드는 규칙입니다. 안내만 하고 실행은 하지 않습니다.
// 결과는 넷이고 모두 프로그램 메뉴, host는 그 서버, project는 그 프로젝트, 범위는 그 서버의 구분입니다.
// 제목·증거·제안에는 읽기 쪽의 거르기를 지난 값만 넣습니다. 원격 주소, docker와 git이 찍은 글, 풀어 쓴 홈 경로는 넣지 않습니다.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};

use crate::model::{Category, Finding, Menu, Scope, Severity};
use crate::report::{
    CommitSource, CompareReason, CompareResult, ContainerHealth, ContainerStatus, DeploySection,
    DeployState, DeployedContainer, DeployedProject, ProjectResult, carry, fetch_age,
};

// 인증 정보가 든 서버 폴더 하나입니다. 조립이 만들고 이 규칙이 deploy.repo-token의 증거 줄로 씁니다. 보고서에는 쓰지 않습니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenFolder {
    // 서버의 홈을 ~로 줄인 폴더입니다. 보고서의 folders[].path와 같은 글자입니다.
    pub path: String,
    // 그 폴더가 저장소의 아래 폴더인지입니다(읽은 답의 sub=1). 참이면 증거 줄 끝에 ` (위쪽 폴더의 저장소)`를 붙입니다.
    pub sub: bool,
}

// 결과의 이름입니다. 서버와 프로젝트 이름에는 `/`와 `:`가 없고 컨테이너 이름은 영문·숫자와 `_` `.` `-`뿐이라,
// 이름은 `:` 한 번과 `/` 한 번(컨테이너는 두 번)으로 나뉩니다. 이름을 나누는 함수는 두지 않습니다.
pub fn mismatch_id(host: &str, project: &str) -> String {
    format!("deploy.mismatch:{host}/{project}")
}

// 다시 시작 수가 이 수 이상이면 deploy.container(보통)를 냅니다. 쌓이는 수라고 보아 긴급으로 올리지 않습니다.
pub const RESTART_ALERT: u32 = 5;

// deploy.repo-token의 증거에서 폴더 줄의 머리와, 저장소의 아래 폴더인 폴더의 줄 끝에 붙는 글입니다.
const FOLDER_LINE: &str = "폴더: ";
const FROM_PARENT: &str = " (위쪽 폴더의 저장소)";

pub fn container_id(host: &str, project: &str, container: &str) -> String {
    format!("deploy.container:{host}/{project}/{container}")
}

pub fn gone_id(host: &str, project: &str) -> String {
    format!("deploy.gone:{host}/{project}")
}

pub fn repo_token_id(host: &str, project: &str) -> String {
    format!("deploy.repo-token:{host}/{project}")
}

// 이번에 조립한 칸(section)에서 결과 넷을 새로 만듭니다. 칸이 read가 아니면 빈 목록입니다.
// 이번에 이어진 줄(is_current)에서 deploy.mismatch, deploy.container, deploy.repo-token을, 못 찾은 줄에서 deploy.gone을 냅니다.
// 지난 줄을 그대로 둔 줄에서는 새로 만들지 않습니다. 그 프로젝트의 지난 결과는 표시와 함께 따로 남습니다.
// 등급 내림차순, 같은 등급은 id 순으로 돌려줍니다.
pub fn deploy_findings(
    host: &str,
    scope: Scope,
    section: &DeploySection,
    // 프로젝트 이름 → 인증 정보가 든 서버 폴더입니다. 이번에 이어진 줄의 이름에만 쓰고 나머지 이름은 버립니다.
    token_folders: &BTreeMap<String, Vec<TokenFolder>>,
    // 가려서 못 찾은 프로젝트의 이름입니다. 걸린 컨테이너 가운데 가리지 않았다면 그 프로젝트에 이어졌을 것이 있는 프로젝트와,
    // 지난 줄에서 빼는 컨테이너를 빼니 하나도 남지 않아 못 찾은 줄이 된 프로젝트입니다. 그 프로젝트에 deploy.gone을 내지 않는 데 씁니다.
    withheld_projects: &[String],
    // 점검한 프로젝트입니다. deploy.mismatch의 받아 둔 때의 줄에 project.name과 git의 from·fetched_at만 읽습니다.
    projects: &[ProjectResult],
    now: DateTime<Utc>,
) -> Vec<Finding> {
    // 읽지 못한 칸의 줄은 지난 점검의 것이라 새로 만들지 않습니다. 지난 결과는 합치기가 표시와 함께 둡니다.
    if section.state != DeployState::Read {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for row in &section.projects {
        if !section.is_current(row) {
            if let Some(finding) = gone(host, scope, section, row, withheld_projects, now) {
                findings.push(finding);
            }
            continue;
        }
        if let Some(finding) = mismatch(host, scope, row, projects, now) {
            findings.push(finding);
        }
        // 한 컨테이너가 두 줄에 있으면 줄마다 하나씩 냅니다(덜어 내지 않습니다).
        for c in &row.containers {
            let Some((severity, end, evidence)) = container_verdict(c) else {
                continue;
            };
            findings.push(
                base_finding(
                    host,
                    scope,
                    &row.name,
                    container_id(host, &row.name, &c.name),
                    severity,
                    &format!("컨테이너 {}: {end}", c.name),
                    now,
                )
                .with_evidence(evidence)
                .with_suggestion(&format!(
                    "서버에서 docker logs {} 로 까닭을 확인하세요",
                    c.name
                )),
            );
        }
        if let Some(folders) = token_folders.get(&row.name)
            && !folders.is_empty()
        {
            findings.push(repo_token(host, scope, &row.name, folders, now));
        }
    }
    findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
    findings
}

// 이번에 이어진 줄의 deploy.repo-token(긴급, secrets)입니다. 증거는 받은 차례 그대로 폴더마다 한 줄이고,
// 저장소의 아래 폴더인 폴더는 그 표시가 위쪽 폴더에서 잡힌 저장소의 설정에서 온 것이라 줄 끝에 그렇게 적습니다.
fn repo_token(
    host: &str,
    scope: Scope,
    project: &str,
    folders: &[TokenFolder],
    now: DateTime<Utc>,
) -> Finding {
    let evidence = folders
        .iter()
        .map(|folder| {
            let note = if folder.sub { FROM_PARENT } else { "" };
            format!("{FOLDER_LINE}{}{note}", folder.path)
        })
        .collect();
    Finding {
        category: Category::Secrets,
        ..base_finding(
            host,
            scope,
            project,
            repo_token_id(host, project),
            Severity::Urgent,
            "서버 폴더의 원격 주소에 인증 정보가 들어 있음",
            now,
        )
    }
    .with_evidence(evidence)
    .with_suggestion("서버에서 토큰 없는 주소로 바꾸고 토큰은 폐기하세요")
}

// 못 찾은 줄의 deploy.gone입니다. 본 적이 있고, 가르지 못한 묶음이 없고, 가려서 못 찾은 프로젝트가 아닐 때만 냅니다.
// 이어진 줄인데 이번 것이 아닌 줄(지난 줄을 그대로 둔 줄)은 못 찾은 줄이 아니라 None입니다. 날짜는 UTC의 날짜로 적습니다.
fn gone(
    host: &str,
    scope: Scope,
    section: &DeploySection,
    row: &DeployedProject,
    withheld_projects: &[String],
    now: DateTime<Utc>,
) -> Option<Finding> {
    if row.linked_by.is_some() || section.unsorted != 0 || withheld_projects.contains(&row.name) {
        return None;
    }
    let at = row.last_seen_at?;
    Some(
        base_finding(
            host,
            scope,
            &row.name,
            gone_id(host, &row.name),
            Severity::Medium,
            "떠 있다고 적은 프로젝트를 서버에서 찾지 못함",
            now,
        )
        .with_evidence(vec![format!("마지막으로 본 때: {}", at.date_naive())])
        .with_suggestion(&format!(
            "서버에서 내린 것이면 system-ops project edit {} --no-deployed 로 떠 있는 곳을 지우세요",
            row.name
        )),
    )
}

// 컨테이너 하나의 판정입니다. 위에서부터 처음 맞는 줄이 등급과 제목의 끝을 정하고, 증거에는 맞는 줄의 증거를 이 차례로 모두 적습니다.
// 맞는 줄이 없으면 None입니다. 받아 주는 낱말(other)과 모르는 수(None)는 어느 줄에도 맞지 않습니다.
fn container_verdict(c: &DeployedContainer) -> Option<(Severity, String, Vec<String>)> {
    let mut matched: Vec<(Severity, String, String)> = Vec::new();
    if c.status == ContainerStatus::Exited
        && let Some(code) = c.exit_code
        && code != 0
    {
        matched.push((
            Severity::Urgent,
            format!("오류로 멈춤 (종료 코드 {code})"),
            format!("상태: exited (종료 코드 {code})"),
        ));
    }
    if c.status == ContainerStatus::Dead {
        matched.push((
            Severity::Urgent,
            "죽은 상태 (dead)".to_string(),
            "상태: dead".to_string(),
        ));
    }
    if c.status == ContainerStatus::Restarting {
        matched.push((
            Severity::Urgent,
            "다시 시작을 되풀이함".to_string(),
            "상태: restarting".to_string(),
        ));
    }
    if c.health == ContainerHealth::Unhealthy {
        matched.push((
            Severity::Urgent,
            "상태 확인 실패 (unhealthy)".to_string(),
            "health: unhealthy".to_string(),
        ));
    }
    if let Some(restarts) = c.restarts
        && restarts >= RESTART_ALERT
    {
        matched.push((
            Severity::Medium,
            format!("{restarts}번 다시 시작됨"),
            format!("다시 시작: {restarts}번"),
        ));
    }
    let mut rows = matched.into_iter();
    let (severity, end, first) = rows.next()?;
    let mut evidence = vec![first];
    evidence.extend(rows.map(|(_, _, line)| line));
    Some((severity, end, evidence))
}

// 결과 넷의 공통 값입니다. 프로그램 메뉴, deploy 분류, 그 서버(host)와 그 프로젝트(project)를 적습니다.
// 분류가 다른 결과는 만든 뒤에 칸을 바꿉니다.
fn base_finding(
    host: &str,
    scope: Scope,
    project: &str,
    id: String,
    severity: Severity,
    title: &str,
    now: DateTime<Utc>,
) -> Finding {
    let mut finding = Finding::new(
        &id,
        scope,
        Menu::Program,
        severity,
        Category::Deploy,
        title,
        now,
    )
    .with_project(project);
    finding.host = Some(host.to_string());
    finding
}

// 견준 끝이 뒤처짐·앞섬·갈라짐인 줄의 deploy.mismatch입니다. 같음과 견주지 못한 끝은 어긋남이 아니라 None입니다.
// 제목은 근원을 따르고(서버 폴더면 `서버 폴더가 `), 증거는 있는 값만 정해진 차례로 적습니다.
fn mismatch(
    host: &str,
    scope: Scope,
    row: &DeployedProject,
    projects: &[ProjectResult],
    now: DateTime<Utc>,
) -> Option<Finding> {
    let compare = &row.compare;
    let (end, suggestion) = match compare.result {
        CompareResult::Behind => (
            "기준 가지보다 뒤처짐",
            "기준 가지의 새 커밋을 서버에 반영했는지 확인하세요",
        ),
        CompareResult::Ahead => (
            "기준 가지보다 앞섬",
            "반영된 커밋이 기준 가지에 들어갔는지 확인하세요",
        ),
        CompareResult::Diverged => (
            "기준 가지와 갈라짐",
            "반영된 커밋과 기준 가지가 갈라진 곳을 확인하세요",
        ),
        CompareResult::Same
        | CompareResult::MissingCommit
        | CompareResult::NotComparable
        | CompareResult::Unknown => return None,
    };
    let subject = match row.commit.source {
        CommitSource::ServerFolder => "서버 폴더가 ",
        CommitSource::ImageLabel
        | CommitSource::ImageTag
        | CommitSource::Mixed
        | CommitSource::Unknown => "떠 있는 것이 ",
    };

    let mut evidence = Vec::new();
    if let Some(commit) = row.commit.short_with_source() {
        evidence.push(format!("반영된 커밋: {commit}"));
    }
    if let Some(base) = compare.base_text() {
        evidence.push(format!("기준 가지: {base}"));
    }
    // 앞섬에도 견주기가 뒤처진 수를 0으로 싣지만, 뒤처진 수는 뒤처짐·갈라짐에서만 적습니다. 앞선 수도 같습니다.
    if matches!(
        compare.result,
        CompareResult::Behind | CompareResult::Diverged
    ) && let Some(behind) = compare.behind
    {
        evidence.push(format!("뒤처진 커밋: {behind}"));
    }
    if matches!(
        compare.result,
        CompareResult::Ahead | CompareResult::Diverged
    ) && let Some(ahead) = compare.ahead
    {
        evidence.push(format!("앞선 커밋: {ahead}"));
    }
    if row.commit.partial {
        evidence.push("일부 컨테이너에서만 읽은 커밋입니다".to_string());
    }
    if let Some(line) = fetch_line(projects, &row.name, now) {
        evidence.push(line);
    }

    Some(
        base_finding(
            host,
            scope,
            &row.name,
            mismatch_id(host, &row.name),
            Severity::Medium,
            &format!("{subject}{end}"),
            now,
        )
        .with_evidence(evidence)
        .with_suggestion(suggestion),
    )
}

// 받아 둔 때의 줄입니다. 그 프로젝트의 기준 가지를 받아 둔 원격 가지에서 읽었을 때만 붙습니다.
// 프로젝트 줄의 글 출력(read_line)과 같은 판정(fetch_age)을 써, 다 찬 날이 STALE_FETCH_DAYS를 넘을 때만 날수를 적습니다.
fn fetch_line(projects: &[ProjectResult], name: &str, now: DateTime<Utc>) -> Option<String> {
    let project = projects.iter().find(|p| p.project.name == name)?;
    let git = project.git.as_ref()?;
    Some(match fetch_age(git.from, git.fetched_at, now)? {
        Some(days) => format!("기준 가지를 받아 둔 지 {days}일"),
        None => "기준 가지를 받아 온 때를 알 수 없음".to_string(),
    })
}

// 떠 있는 것도 읽은 칸에서, 이번에 확인하지 못해 표시와 함께 둘 지난 deploy.* 결과를 고릅니다(설계 7.9의 세 가지).
// last는 그 서버의 지난 deploy.* 결과이고 fresh는 이번에 만든 결과입니다. 이번에 같은 이름이 있으면 두지 않습니다.
// unread_folders는 폴더를 이번에 읽지 못한 프로젝트마다 그 폴더의 경로이고, withheld_projects는 가려서 못 찾은 프로젝트의 이름입니다.
// 가려서 못 찾은 프로젝트는 걸린 컨테이너 가운데 가리지 않았다면 이어졌을 것이 있는 프로젝트와,
// 지난 줄에서 빼는 컨테이너를 빼니 하나도 남지 않은 프로젝트입니다. 둘 다 이번 줄이 못 찾은 줄이면 아무것도 두지 않습니다.
// 둔 결과는 증거 끝에 표시를 한 번 붙인 사본이고 두 때는 지난 값입니다. 차례는 last의 차례입니다.
pub fn carried_deploy_findings(
    section: &DeploySection,
    last: &[&Finding],
    fresh: &[Finding],
    unread_folders: &BTreeMap<String, Vec<String>>,
    withheld_projects: &[String],
) -> Vec<Finding> {
    if section.state != DeployState::Read {
        return Vec::new();
    }
    let mut kept = Vec::new();
    for f in last {
        if fresh.iter().any(|n| n.id == f.id) {
            continue;
        }
        let (Some(host), Some(project)) = (f.host.as_deref(), f.project.as_deref()) else {
            continue;
        };
        let Some(row) = section.projects.iter().find(|p| p.name == project) else {
            continue;
        };
        let carried = if section.is_current(row) {
            from_current_row(host, row, f, unread_folders)
        } else if row.linked_by.is_some() {
            from_kept_row(host, row, f)
        } else if section.unsorted == 0 || withheld_projects.iter().any(|w| w == project) {
            None
        } else {
            from_kept_row(host, row, f)
        };
        kept.extend(carried);
    }
    kept
}

// 이번에 이어진 줄의 지난 결과입니다. 견주지 못한 deploy.mismatch(설계 7.9의 1번)와,
// 폴더를 이번에 읽지 못한 deploy.repo-token(3번. 읽지 못한 폴더의 줄만)만 둡니다. 컨테이너와 gone은 이번 것이 맞습니다.
fn from_current_row(
    host: &str,
    row: &DeployedProject,
    f: &Finding,
    unread_folders: &BTreeMap<String, Vec<String>>,
) -> Option<Finding> {
    let not_compared = matches!(
        row.compare.reason,
        Some(CompareReason::NotRead | CompareReason::GitFailed | CompareReason::FolderUnread)
    );
    if f.id == mismatch_id(host, &row.name) && not_compared {
        return Some(carry(f.clone()));
    }
    match unread_folders.get(&row.name) {
        Some(unread) if f.id == repo_token_id(host, &row.name) => {
            folder_lines_left(f, |path| unread.iter().any(|u| u == path))
        }
        _ => None,
    }
}

// 지난 줄을 그대로 둔 줄과 뚜렷하지 않은 못 찾은 줄의 지난 결과입니다(설계 7.9의 2번).
// deploy.mismatch와 deploy.gone은 두고, deploy.container는 이번 줄에 그 컨테이너가 남아 있을 때만 둡니다.
// deploy.repo-token은 이번 줄의 folders에 남은 폴더의 줄만 둡니다. 못 찾은 줄은 두 목록이 비어 있어 deploy.container와 deploy.repo-token이 남지 않습니다.
fn from_kept_row(host: &str, row: &DeployedProject, f: &Finding) -> Option<Finding> {
    let whole = f.id == mismatch_id(host, &row.name) || f.id == gone_id(host, &row.name);
    let still_there = row
        .containers
        .iter()
        .any(|c| f.id == container_id(host, &row.name, &c.name));
    if f.id == repo_token_id(host, &row.name) {
        return folder_lines_left(f, |path| row.folders.iter().any(|d| d.path == path));
    }
    if whole || still_there {
        return Some(carry(f.clone()));
    }
    None
}

// deploy.repo-token의 증거에서 left가 참인 폴더 줄만 남긴 사본에 표시를 붙입니다. 남는 줄이 없으면 None입니다.
// 폴더 줄은 FOLDER_LINE으로 시작하는 줄이고, 견주는 경로는 그 뒤에서 끝의 FROM_PARENT를 뗀 글입니다.
// 남기는 줄은 받은 글 그대로입니다. 표시 줄과 그 밖의 줄은 폴더 줄로 세지 않습니다.
fn folder_lines_left(f: &Finding, left: impl Fn(&str) -> bool) -> Option<Finding> {
    let lines: Vec<String> = f
        .evidence
        .iter()
        .filter(|line| {
            line.strip_prefix(FOLDER_LINE)
                .map(|rest| rest.strip_suffix(FROM_PARENT).unwrap_or(rest))
                .is_some_and(&left)
        })
        .cloned()
        .collect();
    if lines.is_empty() {
        return None;
    }
    Some(carry(Finding {
        evidence: lines,
        ..f.clone()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::git::{GitInfo, ReadFrom};
    use crate::report::tests::{container, linked, missing, project_result, section};
    use crate::report::{DeployCompare, DeployedCommit, DeployedFolder, UnregisteredDeploy};
    use chrono::TimeZone;

    // 점검한 때입니다. 도우미가 칸에 적는 때를 글자로 적지 않고 칸에서 꺼냅니다.
    fn checked_at() -> DateTime<Utc> {
        section(Vec::new()).tried_at
    }

    // 점검한 때보다 그 날수만큼 앞선 때입니다.
    fn days_before(days: i64) -> DateTime<Utc> {
        checked_at() - chrono::Duration::days(days)
    }

    // 서버 demo-home(개인)의 칸에서 결과를 만듭니다. 넘기는 폴더와 가린 프로젝트는 없습니다.
    fn find_in(read: &DeploySection, projects: &[ProjectResult]) -> Vec<Finding> {
        deploy_findings(
            "demo-home",
            Scope::Personal,
            read,
            &BTreeMap::new(),
            &[],
            projects,
            checked_at(),
        )
    }

    // 점검한 프로젝트 없이 결과를 만듭니다.
    fn find(read: &DeploySection) -> Vec<Finding> {
        find_in(read, &[])
    }

    // 결과가 꼭 하나인지 보고 그 하나를 돌려줍니다.
    fn only(read: &DeploySection) -> Finding {
        let found = find(read);
        assert_eq!(found.len(), 1, "{found:?}");
        found.into_iter().next().unwrap()
    }

    // 결과의 이름을 글자 순으로 모읍니다. 돌려주는 차례를 보지 않는 시험이 씁니다.
    fn sorted_ids(found: &[Finding]) -> Vec<String> {
        let mut ids: Vec<String> = found.iter().map(|f| f.id.clone()).collect();
        ids.sort();
        ids
    }

    // 이번에 이어진 줄에 커밋과 견준 끝을 넣습니다. 기준 가지는 main bbbbbbb이고 뒤처진 수 3, 앞선 수 2입니다.
    fn compared(name: &str, result: CompareResult, source: CommitSource) -> DeployedProject {
        DeployedProject {
            commit: DeployedCommit {
                value: Some("a".repeat(40)),
                source,
                partial: false,
            },
            compare: DeployCompare {
                result,
                reason: None,
                base: Some("main".to_string()),
                base_commit: Some("b".repeat(7)),
                behind: Some(3),
                ahead: Some(2),
            },
            ..linked(name)
        }
    }

    // demo-blog의 이어진 줄 하나에 컨테이너 하나만 둔 칸입니다.
    fn with_one(c: DeployedContainer) -> DeploySection {
        section(vec![DeployedProject {
            containers: vec![c],
            ..linked("demo-blog")
        }])
    }

    // 점검한 프로젝트 하나입니다. 기준 가지를 읽은 곳과 받아 온 때만 고릅니다.
    fn read_from(name: &str, from: ReadFrom, fetched_at: Option<DateTime<Utc>>) -> ProjectResult {
        let git = GitInfo {
            branch: Some("main".to_string()),
            head: Some("b".repeat(7)),
            remotes: Vec::new(),
            last_commit_at: None,
            from,
            fetched_at,
        };
        project_result(name, Scope::Personal, Some(git), Vec::new())
    }

    // 인증 정보가 든 서버 폴더 하나입니다.
    fn token(path: &str, sub: bool) -> TokenFolder {
        TokenFolder {
            path: path.to_string(),
            sub,
        }
    }

    // 표시 줄의 글입니다. 기대는 report의 상수를 부르지 않고 글자로 적습니다.
    const MARK: &str = "이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다";

    // 지난 보고서에 있던 demo-home의 deploy.* 결과 하나입니다. 처음 본 때는 30일 전, 마지막으로 본 때는 하루 전입니다.
    fn past(id: String, project: &str) -> Finding {
        let mut f = Finding::new(
            &id,
            Scope::Personal,
            Menu::Program,
            Severity::Medium,
            Category::Deploy,
            "지난 결과",
            days_before(1),
        )
        .with_project(project);
        f.host = Some("demo-home".to_string());
        f.first_seen = days_before(30);
        f.evidence = vec!["지난 증거".to_string()];
        f
    }

    // 증거가 lines인 지난 deploy.repo-token입니다.
    fn past_token(project: &str, lines: &[&str]) -> Finding {
        let mut f = past(repo_token_id("demo-home", project), project);
        f.evidence = lines.iter().map(|l| l.to_string()).collect();
        f
    }

    // 그 프로젝트의 지난 결과 넷입니다: deploy.mismatch, <프로젝트>-web-1의 deploy.container, deploy.gone, 폴더 ~/dev/<프로젝트>의 deploy.repo-token.
    fn past_of(project: &str) -> Vec<Finding> {
        vec![
            past(mismatch_id("demo-home", project), project),
            past(
                container_id("demo-home", project, &format!("{project}-web-1")),
                project,
            ),
            past(gone_id("demo-home", project), project),
            past_token(project, &[&format!("폴더: ~/dev/{project}")]),
        ]
    }

    // 곁 줄 kept_row("demo-shop")의 지난 deploy.gone입니다. "두지 않는다"를 보는 시험이 빈 답만 보지 않게 늘 함께 넣습니다.
    fn witness() -> Finding {
        past(gone_id("demo-home", "demo-shop"), "demo-shop")
    }

    // 가지가 main인 폴더 줄들입니다.
    fn folder_rows(paths: &[&str]) -> Vec<DeployedFolder> {
        paths
            .iter()
            .map(|p| DeployedFolder {
                path: p.to_string(),
                branch: Some("main".to_string()),
            })
            .collect()
    }

    // 폴더 ~/dev/<이름> 하나를 가진 이번에 이어진 줄입니다.
    fn current_row(name: &str) -> DeployedProject {
        DeployedProject {
            folders: folder_rows(&[&format!("~/dev/{name}")]),
            ..linked(name)
        }
    }

    // current_row와 같고 마지막으로 본 때가 하루 전인 줄, 곧 지난 줄을 그대로 둔 줄입니다.
    fn kept_row(name: &str) -> DeployedProject {
        DeployedProject {
            last_seen_at: Some(days_before(1)),
            ..current_row(name)
        }
    }

    // 그 프로젝트의 이번에 읽지 못한 폴더 목록입니다.
    fn unread(project: &str, paths: &[&str]) -> BTreeMap<String, Vec<String>> {
        BTreeMap::from([(
            project.to_string(),
            paths.iter().map(|p| p.to_string()).collect(),
        )])
    }

    // 이번 결과, 읽지 못한 폴더, 가린 프로젝트를 모두 받아 부릅니다.
    fn carried_with(
        read: &DeploySection,
        last: &[Finding],
        fresh: &[Finding],
        unread_folders: &BTreeMap<String, Vec<String>>,
        withheld_projects: &[String],
    ) -> Vec<Finding> {
        let last: Vec<&Finding> = last.iter().collect();
        carried_deploy_findings(read, &last, fresh, unread_folders, withheld_projects)
    }

    // 이번 결과와 두 목록이 빈 채로 부릅니다.
    fn carried(read: &DeploySection, last: &[Finding]) -> Vec<Finding> {
        carried_with(read, last, &[], &BTreeMap::new(), &[])
    }

    // 경우의 표 4번과 18번: 가르지 못한 묶음이 있어 지난 줄을 그대로 둔 프로젝트의 지난 deploy.*는 표시와 함께 남습니다.
    // 두 때와 차례는 지난 값 그대로입니다. deploy.repo-token은 a_past_token_result_keeps_only_the_folders_left_in_the_row가 봅니다.
    #[test]
    fn a_kept_last_row_keeps_its_past_results_marked() {
        let mut read = section(vec![kept_row("demo-blog")]);
        read.unsorted = 1;
        read.withheld = 3;
        let all = past_of("demo-blog");
        let found = carried(&read, &all[..3]);
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "deploy.mismatch:demo-home/demo-blog",
                "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                "deploy.gone:demo-home/demo-blog"
            ]
        );
        for f in &found {
            assert_eq!(f.evidence, ["지난 증거", MARK], "{}", f.id);
            assert_eq!(
                (f.first_seen, f.last_seen),
                (days_before(30), days_before(1)),
                "{}",
                f.id
            );
        }
    }

    // 지난 줄을 그대로 둔 줄은 가르지 못한 묶음이 없어도(unsorted 0) 지난 결과를 표시와 함께 둡니다(설계 7.8, 7.9의 "지난 줄을 그대로 둔 것 포함").
    // 그 갈래는 unsorted를 보지 않습니다. 조립이 이런 칸을 짓지는 않지만 답은 있어야 합니다.
    #[test]
    fn a_kept_last_row_keeps_its_past_results_with_nothing_unsorted() {
        let read = section(vec![kept_row("demo-blog")]);
        let all = past_of("demo-blog");
        let found = carried(&read, &all[..3]);
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "deploy.mismatch:demo-home/demo-blog",
                "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                "deploy.gone:demo-home/demo-blog"
            ]
        );
        for f in &found {
            assert_eq!(f.evidence, ["지난 증거", MARK], "{}", f.id);
            assert_eq!(
                (f.first_seen, f.last_seen),
                (days_before(30), days_before(1)),
                "{}",
                f.id
            );
        }
    }

    // 경우의 표 5번: 가르지 못한 묶음 곁의 못 찾은 줄은 뚜렷하지 않아 지난 deploy.mismatch와 deploy.gone을 표시와 함께 둡니다.
    // 줄에 컨테이너와 폴더가 없어 deploy.container와 deploy.repo-token은 남지 않습니다.
    #[test]
    fn a_not_found_row_beside_an_unsorted_bundle_keeps_the_past_gone_marked() {
        let mut read = section(vec![missing("demo-blog", Some(days_before(2)))]);
        read.unsorted = 1;
        let found = carried(&read, &past_of("demo-blog"));
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "deploy.mismatch:demo-home/demo-blog",
                "deploy.gone:demo-home/demo-blog"
            ]
        );
        for f in &found {
            assert_eq!(f.evidence, ["지난 증거", MARK], "{}", f.id);
        }
    }

    // 이번에 이어진 줄의 견준 끝이 이번에 견주지 못한 까닭(not-read, git-failed, folder-unread)이면 지난 deploy.mismatch를 표시와 함께 둡니다.
    // 까닭이 없거나 다른 까닭이면 그 어긋남은 이번에 풀린 것이라 두지 않습니다.
    #[test]
    fn a_past_mismatch_stays_marked_while_the_compare_was_not_read() {
        let cases = [
            (None, false),
            (Some(CompareReason::NoFolder), false),
            (Some(CompareReason::NoBase), false),
            (Some(CompareReason::NotRead), true),
            (Some(CompareReason::Ambiguous), false),
            (Some(CompareReason::Shallow), false),
            (Some(CompareReason::NoCommit), false),
            (Some(CompareReason::MixedCommits), false),
            (Some(CompareReason::GitFailed), true),
            (Some(CompareReason::FolderUnread), true),
            (Some(CompareReason::Other), false),
        ];
        for (reason, kept) in cases {
            let row = DeployedProject {
                compare: DeployCompare {
                    result: CompareResult::Unknown,
                    reason,
                    ..current_row("demo-blog").compare
                },
                ..current_row("demo-blog")
            };
            let read = section(vec![row]);
            let found = carried(
                &read,
                &[past(mismatch_id("demo-home", "demo-blog"), "demo-blog")],
            );
            if !kept {
                assert!(found.is_empty(), "{reason:?}: {found:?}");
                continue;
            }
            assert_eq!(found.len(), 1, "{reason:?}: {found:?}");
            assert_eq!(found[0].evidence, ["지난 증거", MARK], "{reason:?}");
        }
    }

    // 가려서 못 찾은 프로젝트의 목록은 못 찾은 줄에만 닿습니다. 지난 줄을 그대로 둔 줄이면 그 이름이 목록에 있어도 지난 결과가 남습니다.
    #[test]
    fn a_withheld_project_whose_row_was_kept_keeps_its_results() {
        let mut read = section(vec![kept_row("demo-blog")]);
        read.unsorted = 1;
        read.withheld = 3;
        let all = past_of("demo-blog");
        let found = carried_with(
            &read,
            &all[..3],
            &[],
            &BTreeMap::new(),
            &["demo-blog".to_string()],
        );
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "deploy.mismatch:demo-home/demo-blog",
                "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                "deploy.gone:demo-home/demo-blog"
            ]
        );
        for f in &found {
            assert_eq!(f.evidence, ["지난 증거", MARK], "{}", f.id);
        }
    }

    // 둔 결과는 증거 끝에 표시 한 줄을 더한 것 말고는 지난 값 그대로입니다(두 때, 제목, 등급, 분류, 메뉴, 범위, 서버, 프로젝트).
    // 표시가 이미 붙은 지난 결과에는 표시를 또 붙이지 않습니다.
    #[test]
    fn a_carried_result_keeps_its_times_and_gets_the_mark_once() {
        let mut read = section(vec![kept_row("demo-blog")]);
        read.unsorted = 1;
        read.withheld = 3;
        let mut marked = past(gone_id("demo-home", "demo-blog"), "demo-blog");
        marked.evidence.push(MARK.to_string());
        let last = [
            past(mismatch_id("demo-home", "demo-blog"), "demo-blog"),
            marked,
        ];
        let found = carried(&read, &last);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(
            found[0],
            Finding {
                evidence: vec!["지난 증거".to_string(), MARK.to_string()],
                ..last[0].clone()
            }
        );
        assert_eq!(found[1].id, "deploy.gone:demo-home/demo-blog");
        assert_eq!(found[1].evidence, ["지난 증거", MARK]);
    }

    // 경우의 표 1번: 끝까지 읽어 이어진 줄은 이번 결과가 맞으니 그 프로젝트의 지난 deploy.*를 하나도 두지 않습니다.
    #[test]
    fn a_linked_row_read_in_full_keeps_no_past_results() {
        let read = section(vec![current_row("demo-blog"), kept_row("demo-shop")]);
        let mut last = past_of("demo-blog");
        last.push(witness());
        let found = carried(&read, &last);
        assert_eq!(sorted_ids(&found), ["deploy.gone:demo-home/demo-shop"]);
    }

    // 경우의 표 6번: 다시 이어진 프로젝트의 지난 deploy.gone은 풀린 것이라 두지 않습니다. 견주지 못한 줄이어도 같습니다.
    #[test]
    fn a_project_linked_again_loses_the_past_gone() {
        let not_read = DeployedProject {
            compare: DeployCompare {
                reason: Some(CompareReason::NotRead),
                ..linked("demo-blog").compare
            },
            ..linked("demo-blog")
        };
        for row in [linked("demo-blog"), not_read] {
            let read = section(vec![row, kept_row("demo-shop")]);
            let last = [
                past(gone_id("demo-home", "demo-blog"), "demo-blog"),
                witness(),
            ];
            let found = carried(&read, &last);
            assert_eq!(sorted_ids(&found), ["deploy.gone:demo-home/demo-shop"]);
        }
    }

    // 경우의 표 3번·13번과 2번: 가르지 못한 묶음이 없는 못 찾은 줄은 뚜렷하니 지난 결과를 두지 않습니다.
    // 본 적이 있는 줄의 새 deploy.gone은 deploy_findings가 냅니다. 이 함수는 새 결과를 짓지 않습니다.
    #[test]
    fn a_definite_not_found_row_keeps_no_past_results() {
        for row in [
            missing("demo-blog", Some(days_before(2))),
            missing("demo-blog", None),
        ] {
            let read = section(vec![row, kept_row("demo-shop")]);
            let mut last = past_of("demo-blog");
            last.push(witness());
            let found = carried(&read, &last);
            assert_eq!(sorted_ids(&found), ["deploy.gone:demo-home/demo-shop"]);
        }
    }

    // 경우의 표 14번·17번: 가려서 못 찾은 프로젝트의 못 찾은 줄은 가르지 못한 묶음이 있어도 지난 결과를 두지 않습니다.
    // 가려서 못 찾은 프로젝트는 걸린 컨테이너 가운데 가리지 않았다면 그 프로젝트에 이어졌을 것이 있는 프로젝트와,
    // 지난 줄에서 빼는 컨테이너를 빼니 컨테이너가 하나도 남지 않은 프로젝트입니다. 남기면 가린 것이 지난 결과로 드러납니다.
    #[test]
    fn a_withheld_missing_row_keeps_nothing() {
        for unsorted in [0, 1] {
            let mut read = section(vec![
                missing("demo-blog", Some(days_before(2))),
                kept_row("demo-shop"),
            ]);
            read.unsorted = unsorted;
            let mut last = past_of("demo-blog");
            last.push(witness());
            let found = carried_with(
                &read,
                &last,
                &[],
                &BTreeMap::new(),
                &["demo-blog".to_string()],
            );
            assert_eq!(
                sorted_ids(&found),
                ["deploy.gone:demo-home/demo-shop"],
                "{unsorted}"
            );
        }
    }

    // 경우의 표 15번: 지난 줄을 그대로 둔 줄의 지난 deploy.container는 그 줄에 컨테이너가 남아 있을 때만 둡니다.
    // 줄에서 빠진 컨테이너의 결과는 컨테이너와 함께 빠집니다.
    #[test]
    fn a_past_container_result_goes_with_its_container() {
        let mut read = section(vec![kept_row("demo-blog")]);
        read.unsorted = 1;
        let last = [
            past(
                container_id("demo-home", "demo-blog", "demo-blog-web-1"),
                "demo-blog",
            ),
            past(
                container_id("demo-home", "demo-blog", "demo-blog-worker-1"),
                "demo-blog",
            ),
        ];
        let found = carried(&read, &last);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].id,
            "deploy.container:demo-home/demo-blog/demo-blog-web-1"
        );
        assert_eq!(found[0].evidence.last().map(String::as_str), Some(MARK));
    }

    // 이번에 같은 이름의 결과가 있으면 지난 결과는 두지 않습니다. 이번 결과는 이 함수가 돌려주지 않습니다.
    #[test]
    fn a_fresh_result_of_the_same_name_replaces_the_past_one() {
        let mut read = section(vec![kept_row("demo-blog")]);
        read.unsorted = 1;
        let last = [
            past(mismatch_id("demo-home", "demo-blog"), "demo-blog"),
            past(gone_id("demo-home", "demo-blog"), "demo-blog"),
        ];
        let fresh = [Finding::new(
            &mismatch_id("demo-home", "demo-blog"),
            Scope::Personal,
            Menu::Program,
            Severity::Medium,
            Category::Deploy,
            "이번 결과",
            checked_at(),
        )
        .with_project("demo-blog")];
        let found = carried_with(&read, &last, &fresh, &BTreeMap::new(), &[]);
        assert_eq!(sorted_ids(&found), ["deploy.gone:demo-home/demo-blog"]);
    }

    // 경우의 표 19번(알려진 한계): 이어진 줄은 가르지 못한 묶음이 있어도 이번 줄이 맞으니, 지금 그 줄에 없는 묶음의 지난 결과를 두지 않습니다.
    // 읽지 못한 묶음의 것은 표시 없이 빠졌다가 그 묶음을 다시 읽으면 다음에 다시 나옵니다.
    #[test]
    fn a_linked_row_drops_past_results_of_a_bundle_it_no_longer_holds() {
        let mut read = section(vec![current_row("demo-blog"), kept_row("demo-shop")]);
        read.unsorted = 1;
        let last = [
            past(
                container_id("demo-home", "demo-blog", "demo-blog-worker-1"),
                "demo-blog",
            ),
            past_token("demo-blog", &["폴더: /srv/demo/blog-worker"]),
            witness(),
        ];
        let found = carried(&read, &last);
        assert_eq!(sorted_ids(&found), ["deploy.gone:demo-home/demo-shop"]);
    }

    // 칸이 read가 아니면 이 함수는 아무것도 두지 않습니다. 읽지 못한 끝의 지난 결과는 합치기가 표시와 함께 잇습니다.
    #[test]
    fn nothing_is_carried_here_when_the_section_was_not_read() {
        let mut read = section(vec![kept_row("demo-blog")]);
        read.unsorted = 1;
        read.withheld = 3;
        let all = past_of("demo-blog");
        let states = [
            DeployState::Read,
            DeployState::NoDocker,
            DeployState::NoPath,
            DeployState::NoPermission,
            DeployState::NoDaemon,
            DeployState::Failed,
            DeployState::Timeout,
            DeployState::Cut,
            DeployState::TooMany,
            DeployState::Unknown,
        ];
        for state in states {
            let given = DeploySection {
                state,
                ..read.clone()
            };
            let found = carried(&given, &all[..3]);
            if state == DeployState::Read {
                assert_eq!(found.len(), 3, "{state:?}: {found:?}");
                continue;
            }
            assert!(found.is_empty(), "{state:?}: {found:?}");
        }
    }

    // 이번 칸에 그 프로젝트의 줄이 없거나 결과에 서버나 프로젝트가 없으면, 어느 줄의 결과인지 몰라 두지 않습니다.
    #[test]
    fn a_project_without_a_row_keeps_no_past_results() {
        let read = section(vec![kept_row("demo-shop")]);
        let mut last = past_of("demo-none");
        last.push(Finding {
            host: None,
            ..witness()
        });
        last.push(Finding {
            project: None,
            ..witness()
        });
        last.push(witness());
        let found = carried(&read, &last);
        assert_eq!(sorted_ids(&found), ["deploy.gone:demo-home/demo-shop"]);
    }

    // 경우의 표 7번: 이번에 이어진 줄에서 폴더를 읽지 못해 견주지 못했으면 지난 deploy.mismatch와,
    // 지난 deploy.repo-token 가운데 읽지 못한 폴더의 줄을 표시와 함께 둡니다. 컨테이너와 gone은 이번 것이 맞아 두지 않습니다.
    #[test]
    fn an_unread_folder_keeps_the_past_mismatch_and_token_marked() {
        let row = DeployedProject {
            compare: DeployCompare {
                result: CompareResult::Unknown,
                reason: Some(CompareReason::FolderUnread),
                ..current_row("demo-blog").compare
            },
            ..current_row("demo-blog")
        };
        let read = section(vec![row]);
        let found = carried_with(
            &read,
            &past_of("demo-blog"),
            &[],
            &unread("demo-blog", &["~/dev/demo-blog"]),
            &[],
        );
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "deploy.mismatch:demo-home/demo-blog",
                "deploy.repo-token:demo-home/demo-blog"
            ]
        );
        assert_eq!(found[0].evidence, ["지난 증거", MARK]);
        assert_eq!(found[1].evidence, ["폴더: ~/dev/demo-blog", MARK]);
    }

    // 경우의 표 8번: 반영된 커밋은 다른 폴더로 견주었어도, 읽지 못한 폴더의 지난 deploy.repo-token 줄은 표시와 함께 남습니다.
    // 이번에 읽은 폴더의 줄은 이번 결과가 맞아 빠집니다.
    #[test]
    fn an_unread_folder_keeps_the_past_token_but_not_the_mismatch() {
        let row = DeployedProject {
            folders: folder_rows(&["~/dev/demo-blog", "/srv/demo/blog-api"]),
            ..current_row("demo-blog")
        };
        let read = section(vec![row]);
        let last = [
            past(mismatch_id("demo-home", "demo-blog"), "demo-blog"),
            past_token(
                "demo-blog",
                &["폴더: ~/dev/demo-blog", "폴더: /srv/demo/blog-api"],
            ),
        ];
        let found = carried_with(
            &read,
            &last,
            &[],
            &unread("demo-blog", &["/srv/demo/blog-api"]),
            &[],
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].id, "deploy.repo-token:demo-home/demo-blog");
        assert_eq!(found[0].evidence, ["폴더: /srv/demo/blog-api", MARK]);
    }

    // 경우의 표 15번·4번·18번: 지난 줄을 그대로 둔 줄의 지난 deploy.repo-token은 그 줄의 folders에 남은 폴더의 줄만 둡니다.
    // 남는 폴더 줄이 없으면 결과째 두지 않습니다.
    #[test]
    fn a_past_token_result_keeps_only_the_folders_left_in_the_row() {
        let mut read = section(vec![kept_row("demo-blog")]);
        read.unsorted = 1;
        let found = carried(
            &read,
            &[past_token(
                "demo-blog",
                &["폴더: ~/dev/demo-blog", "폴더: ~/dev/demo-old"],
            )],
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].evidence, ["폴더: ~/dev/demo-blog", MARK]);

        let found = carried(&read, &[past_token("demo-blog", &["폴더: ~/dev/demo-old"])]);
        assert!(found.is_empty(), "{found:?}");
    }

    // 폴더 줄은 끝의 ` (위쪽 폴더의 저장소)`를 떼고 견주고, 남기는 줄은 받은 글 그대로입니다. 지난 줄을 둔 줄과 이번에 이어진 줄이 같습니다.
    #[test]
    fn a_folder_line_is_matched_without_the_parent_repository_tail() {
        let last = [past_token(
            "demo-blog",
            &[
                "폴더: ~/dev/demo-blog (위쪽 폴더의 저장소)",
                "폴더: ~/dev/demo-blog/web (위쪽 폴더의 저장소)",
            ],
        )];
        let mut kept = section(vec![kept_row("demo-blog")]);
        kept.unsorted = 1;
        let current = section(vec![current_row("demo-blog")]);
        let cases = [
            ("a", carried(&kept, &last)),
            (
                "b",
                carried_with(
                    &current,
                    &last,
                    &[],
                    &unread("demo-blog", &["~/dev/demo-blog"]),
                    &[],
                ),
            ),
        ];
        for (case, found) in cases {
            assert_eq!(found.len(), 1, "{case}: {found:?}");
            assert_eq!(
                found[0].evidence,
                ["폴더: ~/dev/demo-blog (위쪽 폴더의 저장소)", MARK],
                "{case}"
            );
        }
    }

    // 표시 줄과 폴더 줄이 아닌 줄은 폴더 줄로 세지 않고 버립니다. 표시는 하나만 붙습니다.
    #[test]
    fn the_mark_line_is_not_counted_as_a_folder_line() {
        let mut read = section(vec![kept_row("demo-blog")]);
        read.unsorted = 1;
        let found = carried(
            &read,
            &[past_token("demo-blog", &["폴더: ~/dev/demo-blog", MARK])],
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].evidence, ["폴더: ~/dev/demo-blog", MARK]);

        let found = carried(
            &read,
            &[past_token("demo-blog", &["폴더: ~/dev/demo-old", MARK])],
        );
        assert!(found.is_empty(), "{found:?}");

        let found = carried(
            &read,
            &[past_token(
                "demo-blog",
                &["폴더: ~/dev/demo-blog", "지난 증거"],
            )],
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].evidence, ["폴더: ~/dev/demo-blog", MARK]);
    }

    // 설계 7.9의 3번: 폴더를 읽지 못한 이어진 줄이어도, 지난 deploy.repo-token이 이번에 읽은 폴더만 적었으면 그 결과는 이번 것이 맞아 두지 않습니다.
    // 다른 프로젝트의 읽지 못한 폴더 목록은 이 프로젝트에 닿지 않습니다. 견주지 못한 deploy.mismatch는 남습니다.
    #[test]
    fn a_past_token_result_listing_only_read_folders_goes() {
        let row = DeployedProject {
            compare: DeployCompare {
                result: CompareResult::Unknown,
                reason: Some(CompareReason::FolderUnread),
                ..current_row("demo-blog").compare
            },
            folders: folder_rows(&["~/dev/demo-blog", "/srv/demo/blog-api"]),
            ..current_row("demo-blog")
        };
        let read = section(vec![row]);
        let last = [
            past(mismatch_id("demo-home", "demo-blog"), "demo-blog"),
            past_token("demo-blog", &["폴더: ~/dev/demo-blog"]),
        ];
        for (case, unread_folders) in [
            ("a", unread("demo-blog", &["/srv/demo/blog-api"])),
            ("b", unread("demo-shop", &["~/dev/demo-blog"])),
        ] {
            let found = carried_with(&read, &last, &[], &unread_folders, &[]);
            let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
            assert_eq!(ids, ["deploy.mismatch:demo-home/demo-blog"], "{case}");
        }
    }

    // 경우의 표 9번·16번: 폴더를 뚜렷하게 읽은 이어진 줄은 커밋을 알지 못해 견주지 못했어도 이번 결과가 맞으니 지난 deploy.mismatch와 deploy.repo-token을 두지 않습니다.
    // 폴더가 허용 글자 밖이라 폴더 줄이 없는 줄도 같습니다.
    #[test]
    fn a_definitely_read_folder_drops_the_past_mismatch_and_token() {
        let no_commit = DeployedProject {
            compare: DeployCompare {
                result: CompareResult::Unknown,
                reason: Some(CompareReason::NoCommit),
                ..current_row("demo-blog").compare
            },
            ..current_row("demo-blog")
        };
        let no_folders = DeployedProject {
            folders: Vec::new(),
            ..no_commit.clone()
        };
        for row in [no_commit, no_folders] {
            let read = section(vec![row, kept_row("demo-shop")]);
            let mut last = past_of("demo-blog");
            last.push(witness());
            let found = carried_with(&read, &last, &[], &BTreeMap::new(), &[]);
            assert_eq!(sorted_ids(&found), ["deploy.gone:demo-home/demo-shop"]);
        }
    }

    // 견준 끝 일곱 가운데 behind, ahead, diverged만 deploy.mismatch(보통, deploy)를 냅니다.
    // 같음과 견주지 못한 끝(missing-commit, not-comparable, unknown)은 결과가 아닙니다.
    #[test]
    fn only_behind_ahead_and_diverged_make_a_mismatch() {
        let cases = [
            (CompareResult::Same, false),
            (CompareResult::Behind, true),
            (CompareResult::Ahead, true),
            (CompareResult::Diverged, true),
            (CompareResult::MissingCommit, false),
            (CompareResult::NotComparable, false),
            (CompareResult::Unknown, false),
        ];
        for (result, made) in cases {
            let read = section(vec![compared(
                "demo-blog",
                result,
                CommitSource::ImageLabel,
            )]);
            let found = find(&read);
            if !made {
                assert!(found.is_empty(), "{result:?}: {found:?}");
                continue;
            }
            assert_eq!(found.len(), 1, "{result:?}: {found:?}");
            assert_eq!(found[0].id, "deploy.mismatch:demo-home/demo-blog");
            assert_eq!(found[0].severity, Severity::Medium);
            assert_eq!(found[0].category, Category::Deploy);
        }
    }

    // [Q2] 제목은 근원을 따릅니다. 서버 폴더면 `서버 폴더가 `, 그 밖의 근원이면 `떠 있는 것이 `로 시작하고, 제안과 등급(보통)은 근원과 상관없습니다.
    // 근원이 mixed·unknown인 줄의 제목은 설계에 글자가 없어 지은 것입니다.
    #[test]
    fn the_mismatch_title_follows_the_source() {
        let ends = [
            (
                CompareResult::Behind,
                "떠 있는 것이 기준 가지보다 뒤처짐",
                "서버 폴더가 기준 가지보다 뒤처짐",
                "기준 가지의 새 커밋을 서버에 반영했는지 확인하세요",
            ),
            (
                CompareResult::Ahead,
                "떠 있는 것이 기준 가지보다 앞섬",
                "서버 폴더가 기준 가지보다 앞섬",
                "반영된 커밋이 기준 가지에 들어갔는지 확인하세요",
            ),
            (
                CompareResult::Diverged,
                "떠 있는 것이 기준 가지와 갈라짐",
                "서버 폴더가 기준 가지와 갈라짐",
                "반영된 커밋과 기준 가지가 갈라진 곳을 확인하세요",
            ),
        ];
        let sources = [
            CommitSource::ImageLabel,
            CommitSource::ImageTag,
            CommitSource::ServerFolder,
            CommitSource::Mixed,
            CommitSource::Unknown,
        ];
        for (result, running, folder, suggestion) in ends {
            for source in sources {
                let f = only(&section(vec![compared("demo-blog", result, source)]));
                let title = if source == CommitSource::ServerFolder {
                    folder
                } else {
                    running
                };
                assert_eq!(f.title, title, "{result:?} {source:?}");
                assert_eq!(
                    f.suggestion.as_deref(),
                    Some(suggestion),
                    "{result:?} {source:?}"
                );
                assert_eq!(f.severity, Severity::Medium, "{result:?} {source:?}");
            }
        }
    }

    // 증거는 반영된 커밋, 기준 가지, 뒤처진 수, 앞선 수, 일부에서만 읽은 표시의 차례이고 있는 것만 적습니다.
    // 뒤처진 수는 뒤처짐·갈라짐에서만, 앞선 수는 앞섬·갈라짐에서만 적습니다.
    #[test]
    fn mismatch_evidence_lists_what_is_known_in_order() {
        let mut first = compared("demo-blog", CompareResult::Behind, CommitSource::ImageLabel);
        first.commit.partial = true;
        let second = compared("demo-blog", CompareResult::Ahead, CommitSource::ImageTag);
        let third = compared(
            "demo-blog",
            CompareResult::Diverged,
            CommitSource::ServerFolder,
        );
        let mut fourth = compared(
            "demo-blog",
            CompareResult::Diverged,
            CommitSource::ImageLabel,
        );
        fourth.compare.base_commit = None;
        fourth.compare.behind = None;
        let mut fifth = compared("demo-blog", CompareResult::Ahead, CommitSource::Unknown);
        fifth.compare.base = None;
        let mut sixth = compared("demo-blog", CompareResult::Behind, CommitSource::Mixed);
        sixth.commit.value = None;
        sixth.compare.base = None;
        sixth.compare.base_commit = None;
        sixth.compare.behind = None;

        assert_eq!(
            only(&section(vec![first])).evidence,
            [
                "반영된 커밋: aaaaaaa (이미지 라벨)",
                "기준 가지: main bbbbbbb",
                "뒤처진 커밋: 3",
                "일부 컨테이너에서만 읽은 커밋입니다",
            ]
        );
        assert_eq!(
            only(&section(vec![second])).evidence,
            [
                "반영된 커밋: aaaaaaa (이미지 꼬리표)",
                "기준 가지: main bbbbbbb",
                "앞선 커밋: 2",
            ]
        );
        assert_eq!(
            only(&section(vec![third])).evidence,
            [
                "반영된 커밋: aaaaaaa (서버 폴더, 도는 것과 다를 수 있음)",
                "기준 가지: main bbbbbbb",
                "뒤처진 커밋: 3",
                "앞선 커밋: 2",
            ]
        );
        assert_eq!(
            only(&section(vec![fourth])).evidence,
            [
                "반영된 커밋: aaaaaaa (이미지 라벨)",
                "기준 가지: main",
                "앞선 커밋: 2",
            ]
        );
        assert_eq!(
            only(&section(vec![fifth])).evidence,
            ["반영된 커밋: aaaaaaa", "기준 가지: bbbbbbb", "앞선 커밋: 2"]
        );
        assert!(only(&section(vec![sixth])).evidence.is_empty());
    }

    // 받아 둔 때의 줄은 그 프로젝트의 기준 가지를 받아 둔 원격 가지에서 읽었을 때만 붙고, 날수는 프로젝트 줄의 글 출력과 같은 식입니다.
    // 다 찬 날이 7일이면 붙지 않고, 이름이 다른 프로젝트와 git이 없는 프로젝트는 보지 않습니다.
    #[test]
    fn the_fetch_line_follows_the_project_line_rule() {
        let read = section(vec![compared(
            "demo-blog",
            CompareResult::Behind,
            CommitSource::ImageLabel,
        )]);
        let cases = [
            (
                "a",
                read_from("demo-blog", ReadFrom::RemoteBase, Some(days_before(9))),
                Some("기준 가지를 받아 둔 지 9일"),
            ),
            (
                "b",
                read_from("demo-blog", ReadFrom::RemoteBase, Some(days_before(8))),
                Some("기준 가지를 받아 둔 지 8일"),
            ),
            (
                "c",
                read_from(
                    "demo-blog",
                    ReadFrom::RemoteBase,
                    Some(days_before(7) - chrono::Duration::hours(5)),
                ),
                None,
            ),
            (
                "d",
                read_from("demo-blog", ReadFrom::RemoteBase, None),
                Some("기준 가지를 받아 온 때를 알 수 없음"),
            ),
            ("e", read_from("demo-blog", ReadFrom::LocalBase, None), None),
            ("f", read_from("demo-blog", ReadFrom::Folder, None), None),
            (
                "g",
                read_from("demo-shop", ReadFrom::RemoteBase, None),
                None,
            ),
            (
                "h",
                project_result("demo-blog", Scope::Personal, None, Vec::new()),
                None,
            ),
        ];
        for (case, project, extra) in cases {
            let found = find_in(&read, &[project]);
            assert_eq!(found.len(), 1, "{case}: {found:?}");
            let mut want = vec![
                "반영된 커밋: aaaaaaa (이미지 라벨)".to_string(),
                "기준 가지: main bbbbbbb".to_string(),
                "뒤처진 커밋: 3".to_string(),
            ];
            want.extend(extra.map(str::to_string));
            assert_eq!(found[0].evidence, want, "{case}");
        }
    }

    // 컨테이너 하나의 판정 다섯 줄이 저마다 등급과 제목의 끝과 증거를 정합니다. 제안에는 컨테이너 이름을 넣습니다.
    // 2·3번 판정의 증거 줄(`상태: dead`, `상태: restarting`)은 설계에 글자가 없어 지은 것입니다.
    #[test]
    fn each_container_row_gives_its_title_and_severity() {
        let cases = [
            (
                DeployedContainer {
                    status: ContainerStatus::Exited,
                    exit_code: Some(137),
                    ..container("demo-blog-web-1")
                },
                Severity::Urgent,
                "컨테이너 demo-blog-web-1: 오류로 멈춤 (종료 코드 137)",
                "상태: exited (종료 코드 137)",
            ),
            (
                DeployedContainer {
                    status: ContainerStatus::Exited,
                    exit_code: Some(-1),
                    ..container("demo-blog-web-1")
                },
                Severity::Urgent,
                "컨테이너 demo-blog-web-1: 오류로 멈춤 (종료 코드 -1)",
                "상태: exited (종료 코드 -1)",
            ),
            (
                DeployedContainer {
                    status: ContainerStatus::Dead,
                    ..container("demo-blog-web-1")
                },
                Severity::Urgent,
                "컨테이너 demo-blog-web-1: 죽은 상태 (dead)",
                "상태: dead",
            ),
            (
                DeployedContainer {
                    status: ContainerStatus::Restarting,
                    ..container("demo-blog-web-1")
                },
                Severity::Urgent,
                "컨테이너 demo-blog-web-1: 다시 시작을 되풀이함",
                "상태: restarting",
            ),
            (
                DeployedContainer {
                    health: ContainerHealth::Unhealthy,
                    ..container("demo-blog-web-1")
                },
                Severity::Urgent,
                "컨테이너 demo-blog-web-1: 상태 확인 실패 (unhealthy)",
                "health: unhealthy",
            ),
            (
                DeployedContainer {
                    restarts: Some(7),
                    ..container("demo-blog-web-1")
                },
                Severity::Medium,
                "컨테이너 demo-blog-web-1: 7번 다시 시작됨",
                "다시 시작: 7번",
            ),
        ];
        for (c, severity, title, evidence) in cases {
            let f = only(&with_one(c));
            assert_eq!(f.id, "deploy.container:demo-home/demo-blog/demo-blog-web-1");
            assert_eq!(f.category, Category::Deploy, "{title}");
            assert_eq!(f.severity, severity, "{title}");
            assert_eq!(f.title, title);
            assert_eq!(f.evidence, [evidence], "{title}");
            assert_eq!(
                f.suggestion.as_deref(),
                Some("서버에서 docker logs demo-blog-web-1 로 까닭을 확인하세요")
            );
        }
    }

    // 처음 맞는 판정 줄이 제목과 등급을 정하고, 맞는 줄의 증거는 판정의 차례로 모두 적습니다.
    #[test]
    fn the_first_matching_row_sets_the_title_and_all_matches_go_to_the_evidence() {
        let cases = [
            (
                DeployedContainer {
                    status: ContainerStatus::Exited,
                    exit_code: Some(137),
                    health: ContainerHealth::Unhealthy,
                    restarts: Some(7),
                    ..container("demo-blog-web-1")
                },
                "컨테이너 demo-blog-web-1: 오류로 멈춤 (종료 코드 137)",
                vec![
                    "상태: exited (종료 코드 137)",
                    "health: unhealthy",
                    "다시 시작: 7번",
                ],
            ),
            (
                DeployedContainer {
                    status: ContainerStatus::Restarting,
                    health: ContainerHealth::Unhealthy,
                    restarts: Some(5),
                    ..container("demo-blog-web-1")
                },
                "컨테이너 demo-blog-web-1: 다시 시작을 되풀이함",
                vec!["상태: restarting", "health: unhealthy", "다시 시작: 5번"],
            ),
            (
                DeployedContainer {
                    health: ContainerHealth::Unhealthy,
                    restarts: Some(9),
                    ..container("demo-blog-web-1")
                },
                "컨테이너 demo-blog-web-1: 상태 확인 실패 (unhealthy)",
                vec!["health: unhealthy", "다시 시작: 9번"],
            ),
        ];
        for (c, title, evidence) in cases {
            let f = only(&with_one(c));
            assert_eq!(f.id, "deploy.container:demo-home/demo-blog/demo-blog-web-1");
            assert_eq!(f.category, Category::Deploy, "{title}");
            assert_eq!(f.severity, Severity::Urgent, "{title}");
            assert_eq!(f.title, title);
            assert_eq!(f.evidence, evidence, "{title}");
            assert_eq!(
                f.suggestion.as_deref(),
                Some("서버에서 docker logs demo-blog-web-1 로 까닭을 확인하세요")
            );
        }
    }

    // 다시 시작 수가 RESTART_ALERT(5) 이상이면 보통의 결과가 나고, 그보다 적으면 결과가 없습니다.
    #[test]
    fn restarts_at_the_alert_make_a_medium_finding() {
        assert_eq!(RESTART_ALERT, 5);
        let f = only(&with_one(DeployedContainer {
            restarts: Some(5),
            ..container("demo-blog-web-1")
        }));
        assert_eq!(f.id, "deploy.container:demo-home/demo-blog/demo-blog-web-1");
        assert_eq!(f.category, Category::Deploy);
        assert_eq!(f.severity, Severity::Medium);
        assert_eq!(f.title, "컨테이너 demo-blog-web-1: 5번 다시 시작됨");
        assert_eq!(f.evidence, ["다시 시작: 5번"]);
        assert_eq!(
            f.suggestion.as_deref(),
            Some("서버에서 docker logs demo-blog-web-1 로 까닭을 확인하세요")
        );

        let below = find(&with_one(DeployedContainer {
            restarts: Some(4),
            ..container("demo-blog-web-1")
        }));
        assert!(below.is_empty(), "{below:?}");
    }

    // 한 컨테이너가 두 프로젝트에 이어지면 결과를 덜어 내지 않고 프로젝트마다 하나씩 냅니다.
    #[test]
    fn one_container_under_two_projects_makes_a_finding_for_each() {
        let shared = || {
            vec![DeployedContainer {
                health: ContainerHealth::Unhealthy,
                ..container("demo-stack-web-1")
            }]
        };
        let read = section(vec![
            DeployedProject {
                containers: shared(),
                ..linked("demo-api")
            },
            DeployedProject {
                containers: shared(),
                ..linked("demo-blog")
            },
        ]);
        let found = find(&read);
        assert_eq!(
            sorted_ids(&found),
            [
                "deploy.container:demo-home/demo-api/demo-stack-web-1",
                "deploy.container:demo-home/demo-blog/demo-stack-web-1",
            ]
        );
        let of = |id: &str| found.iter().find(|f| f.id == id).unwrap().project.clone();
        assert_eq!(
            of("deploy.container:demo-home/demo-api/demo-stack-web-1").as_deref(),
            Some("demo-api")
        );
        assert_eq!(
            of("deploy.container:demo-home/demo-blog/demo-stack-web-1").as_deref(),
            Some("demo-blog")
        );
    }

    // 결과가 아닌 상태와 모르는 값은 결과를 내지 않고, 등록하지 않은 것의 줄은 오류로 멈춘 컨테이너가 있어도 결과가 없습니다.
    // healthy는 설계가 든 결과가 아닌 상태의 목록에 없지만 판정 표의 "그 밖"이라 넣었습니다.
    #[test]
    fn states_that_are_not_findings_make_none() {
        let quiet = vec![
            DeployedContainer {
                status: ContainerStatus::Created,
                ..container("demo-blog-1")
            },
            container("demo-blog-2"),
            DeployedContainer {
                status: ContainerStatus::Paused,
                ..container("demo-blog-3")
            },
            DeployedContainer {
                status: ContainerStatus::Removing,
                ..container("demo-blog-4")
            },
            DeployedContainer {
                status: ContainerStatus::Exited,
                exit_code: Some(0),
                ..container("demo-blog-5")
            },
            DeployedContainer {
                status: ContainerStatus::Exited,
                exit_code: None,
                ..container("demo-blog-6")
            },
            DeployedContainer {
                status: ContainerStatus::Other,
                exit_code: None,
                ..container("demo-blog-7")
            },
            DeployedContainer {
                health: ContainerHealth::Starting,
                ..container("demo-blog-8")
            },
            DeployedContainer {
                health: ContainerHealth::Healthy,
                ..container("demo-blog-9")
            },
            DeployedContainer {
                health: ContainerHealth::Other,
                ..container("demo-blog-10")
            },
            DeployedContainer {
                restarts: None,
                ..container("demo-blog-11")
            },
            DeployedContainer {
                restarts: Some(4),
                ..container("demo-blog-12")
            },
            // 있어야 하는 것입니다.
            DeployedContainer {
                health: ContainerHealth::Unhealthy,
                ..container("demo-blog-web-1")
            },
        ];
        let mut read = section(vec![DeployedProject {
            containers: quiet,
            ..linked("demo-blog")
        }]);
        read.unregistered = vec![UnregisteredDeploy {
            name: "demo-stack".to_string(),
            compose: true,
            repo: None,
            repo_from_parent: false,
            repo_host: None,
            same_repo_as: Vec::new(),
            unread: None,
            containers: vec![
                DeployedContainer {
                    status: ContainerStatus::Exited,
                    exit_code: Some(137),
                    ..container("demo-stack-app-1")
                },
                DeployedContainer {
                    health: ContainerHealth::Unhealthy,
                    ..container("demo-stack-db-1")
                },
            ],
        }];
        assert_eq!(
            sorted_ids(&find(&read)),
            ["deploy.container:demo-home/demo-blog/demo-blog-web-1"]
        );
    }

    // 칸이 read일 때만 결과를 만들고, 읽지 못한 끝 아홉(받아 주는 unknown 포함)에서는 줄과 읽은 때가 남아 있어도 하나도 만들지 않습니다.
    #[test]
    fn an_unread_section_makes_no_findings() {
        let stale = |name: &str| DeployedProject {
            containers: vec![DeployedContainer {
                health: ContainerHealth::Unhealthy,
                ..container(&format!("{name}-web-1"))
            }],
            ..compared(name, CompareResult::Behind, CommitSource::ImageLabel)
        };
        let read = section(vec![stale("demo-blog")]);
        assert_eq!(
            sorted_ids(&find(&read)),
            [
                "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                "deploy.mismatch:demo-home/demo-blog",
            ]
        );
        let unread = [
            DeployState::NoDocker,
            DeployState::NoPath,
            DeployState::NoPermission,
            DeployState::NoDaemon,
            DeployState::Failed,
            DeployState::Timeout,
            DeployState::Cut,
            DeployState::TooMany,
            DeployState::Unknown,
        ];
        for state in unread {
            let given = DeploySection {
                state,
                ..read.clone()
            };
            let found = find(&given);
            assert!(found.is_empty(), "{state:?}: {found:?}");
        }
    }

    // 결과는 이번에 이어진 줄(마지막으로 본 때가 칸을 읽은 때와 같은 줄)에서만 만듭니다.
    // 지난 줄을 그대로 둔 줄과 마지막으로 본 때가 없는 줄은 뒤처지고 unhealthy여도 새 결과가 없습니다.
    #[test]
    fn a_row_kept_from_the_last_check_makes_no_new_findings() {
        let stale = |name: &str| DeployedProject {
            containers: vec![DeployedContainer {
                health: ContainerHealth::Unhealthy,
                ..container(&format!("{name}-web-1"))
            }],
            ..compared(name, CompareResult::Behind, CommitSource::ImageLabel)
        };
        let kept = DeployedProject {
            last_seen_at: Some(days_before(1)),
            ..stale("demo-blog")
        };
        let timeless = DeployedProject {
            last_seen_at: None,
            ..stale("demo-wiki")
        };
        let current = compared("demo-api", CompareResult::Behind, CommitSource::ImageLabel);
        let read = section(vec![kept, timeless, current]);
        assert_eq!(
            sorted_ids(&find(&read)),
            ["deploy.mismatch:demo-home/demo-api"]
        );
    }

    // deploy.gone은 마지막으로 본 때가 있고, 가르지 못한 묶음이 없고, 가려서 못 찾은 프로젝트(withheld_projects)가 아닌 못 찾은 줄에만 냅니다.
    #[test]
    fn gone_needs_a_last_seen_time_no_unsorted_and_no_guard() {
        let seen = || missing("demo-blog", Some(days_before(2)));
        let cases = [
            ("a", seen(), 0, Vec::new(), true),
            ("b", missing("demo-blog", None), 0, Vec::new(), false),
            ("c", seen(), 1, Vec::new(), false),
            ("d", seen(), 0, vec!["demo-blog".to_string()], false),
            ("e", seen(), 0, vec!["demo-shop".to_string()], true),
        ];
        for (case, row, unsorted, withheld, made) in cases {
            let read = DeploySection {
                unsorted,
                ..section(vec![row])
            };
            let found = deploy_findings(
                "demo-home",
                Scope::Personal,
                &read,
                &BTreeMap::new(),
                &withheld,
                &[],
                checked_at(),
            );
            if !made {
                assert!(found.is_empty(), "{case}: {found:?}");
                continue;
            }
            assert_eq!(found.len(), 1, "{case}: {found:?}");
            assert_eq!(found[0].id, "deploy.gone:demo-home/demo-blog", "{case}");
            assert_eq!(found[0].severity, Severity::Medium, "{case}");
            assert_eq!(found[0].category, Category::Deploy, "{case}");
        }
    }

    // 증거는 마지막으로 본 날이고 제안에는 그 프로젝트의 이름을 넣습니다.
    // 날짜를 UTC의 날짜로 적는 것과 제안에 실제 이름을 넣는 것은 설계에 글자가 없어 지은 것입니다. 가려서 못 찾은 프로젝트의 목록은 withheld_projects입니다.
    #[test]
    fn gone_tells_the_day_it_was_last_seen_and_how_to_clear_it() {
        let at = Utc.with_ymd_and_hms(2026, 11, 1, 23, 30, 0).unwrap();
        let f = only(&section(vec![missing("demo-blog", Some(at))]));
        assert_eq!(f.title, "떠 있다고 적은 프로젝트를 서버에서 찾지 못함");
        // UTC의 날짜입니다. 한국 시각이면 다음 날입니다.
        assert_eq!(f.evidence, ["마지막으로 본 때: 2026-11-01"]);
        assert_eq!(
            f.suggestion.as_deref(),
            Some(
                "서버에서 내린 것이면 system-ops project edit demo-blog --no-deployed 로 떠 있는 곳을 지우세요"
            )
        );
    }

    // deploy.repo-token(긴급, secrets)은 이번에 이어진 줄의 폴더에만 내고, 증거는 받은 차례의 폴더 줄입니다.
    // 지난 줄, 못 찾은 줄, 줄이 없는 이름의 폴더는 버리고, 빈 목록이면 내지 않습니다.
    #[test]
    fn repo_token_is_made_only_for_a_linked_projects_folders() {
        let read = section(vec![
            linked("demo-blog"),
            DeployedProject {
                last_seen_at: Some(days_before(1)),
                ..linked("demo-shop")
            },
            missing("demo-wiki", None),
        ]);
        let mut folders = BTreeMap::from([
            (
                "demo-blog".to_string(),
                vec![
                    token("~/dev/demo-blog", false),
                    token("/srv/demo/blog-api", false),
                ],
            ),
            (
                "demo-shop".to_string(),
                vec![token("~/dev/demo-shop", false)],
            ),
            (
                "demo-wiki".to_string(),
                vec![token("~/dev/demo-wiki", false)],
            ),
            (
                "demo-none".to_string(),
                vec![token("~/dev/demo-none", false)],
            ),
        ]);
        let found = deploy_findings(
            "demo-home",
            Scope::Personal,
            &read,
            &folders,
            &[],
            &[],
            checked_at(),
        );
        assert_eq!(found.len(), 1, "{found:?}");
        let f = &found[0];
        assert_eq!(f.id, "deploy.repo-token:demo-home/demo-blog");
        assert_eq!(f.severity, Severity::Urgent);
        assert_eq!(f.category, Category::Secrets);
        assert_eq!(f.title, "서버 폴더의 원격 주소에 인증 정보가 들어 있음");
        assert_eq!(
            f.evidence,
            ["폴더: ~/dev/demo-blog", "폴더: /srv/demo/blog-api"]
        );
        assert_eq!(
            f.suggestion.as_deref(),
            Some("서버에서 토큰 없는 주소로 바꾸고 토큰은 폐기하세요")
        );

        folders.insert("demo-blog".to_string(), vec![]);
        let found = deploy_findings(
            "demo-home",
            Scope::Personal,
            &read,
            &folders,
            &[],
            &[],
            checked_at(),
        );
        assert!(found.is_empty(), "{found:?}");
    }

    // 저장소의 아래 폴더인 폴더의 줄은 끝에 ` (위쪽 폴더의 저장소)`를 붙입니다.
    #[test]
    fn a_sub_folder_line_ends_with_the_parent_note() {
        let read = section(vec![linked("demo-blog")]);
        let folders = BTreeMap::from([(
            "demo-blog".to_string(),
            vec![
                token("~/dev/demo-blog", true),
                token("~/dev/demo-blog/web", false),
            ],
        )]);
        let found = deploy_findings(
            "demo-home",
            Scope::Personal,
            &read,
            &folders,
            &[],
            &[],
            checked_at(),
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].evidence,
            [
                "폴더: ~/dev/demo-blog (위쪽 폴더의 저장소)",
                "폴더: ~/dev/demo-blog/web",
            ]
        );
    }

    // 결과 넷은 모두 프로그램 메뉴이고, host는 그 서버, project는 그 프로젝트, 범위는 넘긴 구분, 두 때는 점검한 때입니다.
    #[test]
    fn every_finding_belongs_to_the_program_menu_of_that_server() {
        let read = section(vec![
            DeployedProject {
                containers: vec![DeployedContainer {
                    health: ContainerHealth::Unhealthy,
                    ..container("demo-blog-web-1")
                }],
                ..compared("demo-blog", CompareResult::Behind, CommitSource::ImageLabel)
            },
            missing("demo-wiki", Some(days_before(2))),
        ]);
        let folders = BTreeMap::from([(
            "demo-blog".to_string(),
            vec![token("~/dev/demo-blog", false)],
        )]);
        for scope in [Scope::Personal, Scope::Company] {
            let found =
                deploy_findings("demo-home", scope, &read, &folders, &[], &[], checked_at());
            assert_eq!(
                sorted_ids(&found),
                [
                    "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                    "deploy.gone:demo-home/demo-wiki",
                    "deploy.mismatch:demo-home/demo-blog",
                    "deploy.repo-token:demo-home/demo-blog",
                ],
                "{scope:?}"
            );
            for f in &found {
                assert_eq!(f.menu, Menu::Program, "{}", f.id);
                assert_eq!(f.host.as_deref(), Some("demo-home"), "{}", f.id);
                assert_eq!(f.scope, scope, "{}", f.id);
                assert_eq!(f.first_seen, checked_at(), "{}", f.id);
                assert_eq!(f.last_seen, checked_at(), "{}", f.id);
                let project = if f.id.starts_with("deploy.gone:") {
                    "demo-wiki"
                } else {
                    "demo-blog"
                };
                assert_eq!(f.project.as_deref(), Some(project), "{}", f.id);
                let category = if f.id.starts_with("deploy.repo-token:") {
                    Category::Secrets
                } else {
                    Category::Deploy
                };
                assert_eq!(f.category, category, "{}", f.id);
            }
        }
    }

    // 결과의 이름은 `:` 한 번과 `/` 한 번(컨테이너는 두 번)으로 나뉘고, 프로젝트 조각은 그 결과의 project와 같습니다.
    // 프로젝트 이름에 빈칸과 한글이 들어도 같습니다.
    #[test]
    fn ids_split_by_one_colon_and_one_or_two_slashes() {
        let read = section(vec![
            DeployedProject {
                containers: vec![DeployedContainer {
                    health: ContainerHealth::Unhealthy,
                    ..container("demo_blog.web-1")
                }],
                ..compared(
                    "demo-블로그 앱",
                    CompareResult::Behind,
                    CommitSource::ImageLabel,
                )
            },
            missing("demo-위키 2", Some(days_before(2))),
        ]);
        let folders = BTreeMap::from([(
            "demo-블로그 앱".to_string(),
            vec![token("~/dev/demo-blog", false)],
        )]);
        let found = deploy_findings(
            "demo-home",
            Scope::Personal,
            &read,
            &folders,
            &[],
            &[],
            checked_at(),
        );
        assert_eq!(
            sorted_ids(&found),
            [
                "deploy.container:demo-home/demo-블로그 앱/demo_blog.web-1",
                "deploy.gone:demo-home/demo-위키 2",
                "deploy.mismatch:demo-home/demo-블로그 앱",
                "deploy.repo-token:demo-home/demo-블로그 앱",
            ]
        );
        for f in &found {
            assert_eq!(f.id.matches(':').count(), 1, "{}", f.id);
            let (rule, rest) = f.id.split_once(':').unwrap();
            let pieces: Vec<&str> = rest.split('/').collect();
            if rule == "deploy.container" {
                assert_eq!(pieces.len(), 3, "{}", f.id);
                assert_eq!(pieces[2], "demo_blog.web-1", "{}", f.id);
            } else {
                assert_eq!(pieces.len(), 2, "{}", f.id);
            }
            assert_eq!(pieces[0], "demo-home", "{}", f.id);
            assert_eq!(f.project.as_deref(), Some(pieces[1]), "{}", f.id);
        }
    }

    // 결과는 줄의 차례가 아니라 등급 내림차순, 같은 등급은 id 순으로 돌려줍니다(프로그램 규칙과 플러그인 규칙과 같은 차례).
    #[test]
    fn findings_come_by_severity_then_id() {
        let read = section(vec![
            compared("demo-wiki", CompareResult::Behind, CommitSource::ImageLabel),
            DeployedProject {
                containers: vec![DeployedContainer {
                    restarts: Some(7),
                    ..container("demo-blog-web-1")
                }],
                ..linked("demo-blog")
            },
            DeployedProject {
                containers: vec![DeployedContainer {
                    status: ContainerStatus::Exited,
                    exit_code: Some(1),
                    ..container("demo-api-web-1")
                }],
                ..linked("demo-api")
            },
            missing("demo-shop", Some(days_before(2))),
        ]);
        let folders = BTreeMap::from([(
            "demo-blog".to_string(),
            vec![token("~/dev/demo-blog", false)],
        )]);
        let found = deploy_findings(
            "demo-home",
            Scope::Personal,
            &read,
            &folders,
            &[],
            &[],
            checked_at(),
        );
        assert_eq!(
            found
                .iter()
                .map(|f| (f.id.as_str(), f.severity))
                .collect::<Vec<_>>(),
            [
                (
                    "deploy.container:demo-home/demo-api/demo-api-web-1",
                    Severity::Urgent
                ),
                ("deploy.repo-token:demo-home/demo-blog", Severity::Urgent),
                (
                    "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                    Severity::Medium
                ),
                ("deploy.gone:demo-home/demo-shop", Severity::Medium),
                ("deploy.mismatch:demo-home/demo-wiki", Severity::Medium),
            ]
        );
    }

    // 규칙이 읽지 않는 칸(폴더의 가지, 컨테이너의 서비스·이미지·커밋)에 `://`와 `@`가 든 글이 있어도 결과의 글에 실리지 않습니다.
    // 걸러 내는 것은 읽기 쪽이고, 서버의 답에 그 글자를 넣어 점검 끝까지 보는 시험은 이 시험이 아니라 점검 쪽에 있습니다.
    #[test]
    fn no_text_carries_what_the_rule_must_not_read() {
        let mut blog = compared(
            "demo-blog",
            CompareResult::Diverged,
            CommitSource::ServerFolder,
        );
        blog.commit.partial = true;
        blog.folders = vec![DeployedFolder {
            path: "~/dev/demo-blog".to_string(),
            branch: Some("https://demo@example.com/demo-blog".to_string()),
        }];
        blog.containers = vec![DeployedContainer {
            service: Some("https://demo@example.com/web".to_string()),
            image: Some("https://demo@example.com/demo-blog:1".to_string()),
            status: ContainerStatus::Exited,
            health: ContainerHealth::Unhealthy,
            restarts: Some(6),
            exit_code: Some(1),
            commit: Some("https://demo@example.com/commit".to_string()),
            ..container("demo-blog-web-1")
        }];
        let read = section(vec![blog, missing("demo-wiki", Some(days_before(2)))]);
        let folders = BTreeMap::from([(
            "demo-blog".to_string(),
            vec![token("~/dev/demo-blog", true)],
        )]);
        let projects = [read_from("demo-blog", ReadFrom::RemoteBase, None)];
        let found = deploy_findings(
            "demo-home",
            Scope::Personal,
            &read,
            &folders,
            &[],
            &projects,
            checked_at(),
        );
        assert_eq!(
            sorted_ids(&found),
            [
                "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                "deploy.gone:demo-home/demo-wiki",
                "deploy.mismatch:demo-home/demo-blog",
                "deploy.repo-token:demo-home/demo-blog",
            ]
        );
        for f in &found {
            let mut texts = vec![f.title.as_str()];
            texts.extend(f.evidence.iter().map(String::as_str));
            texts.extend(f.suggestion.as_deref());
            for text in texts {
                assert!(
                    !text.contains("://") && !text.contains('@'),
                    "{}: {text}",
                    f.id
                );
            }
        }
    }
}
