// 점검 결과를 개인(personal.json)과 회사(local.json) 보고서로 나눠 만들고, 읽고 씁니다.
// 나누는 기준은 프로젝트마다 등록한 구분입니다.
// personal.json에는 회사 프로젝트, 메일, gh 계정, 토큰이 들어가지 않습니다. 경로는 개인 장비의 프로그램 파일 것만 들어가고 홈 폴더는 ~로 적습니다.

mod bot_log;
mod deploy;
mod merge;
mod section;
mod update_log;
mod words;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::collect::git::{GitInfo, ReadFrom, RemoteInfo};
use crate::collect::lockfile::Package;
use crate::collect::manifest::StackInfo;
use crate::config::{IdentityConfig, ItemKind, KeptDevice, ProjectConfig, item_ref};
use crate::model::{Finding, Menu, ProjectKind, ProjectRef, SCHEMA_VERSION, Scope};
use crate::net::cache::write_private;
use crate::net::{LookupStatus, UsedSources};
use crate::plugins::PluginStatus;
use crate::registry::is_personal_remote;
use crate::verdict::{ProjectVerdict, project_verdict};

// 낱말은 다른 모듈에서 `crate::report::DeviceState`처럼 이 모듈의 이름으로 부릅니다. (`words`는 이 모듈 밖에서 보이지 않습니다)
pub use words::*;
// 장비 구역도 같은 까닭으로 `crate::report::DeviceSection`처럼 이 모듈의 이름으로 부릅니다.
pub use section::*;
// 떠 있는 것의 묶음도 같은 까닭으로 `crate::report::DeploySection`처럼 이 모듈의 이름으로 부릅니다.
pub use deploy::*;
// 올리기의 기록 칸도 같은 까닭으로 `crate::report::UpdateLog`처럼 이 모듈의 이름으로 부릅니다.
pub use update_log::*;
// 봇이 한 일의 칸도 같은 까닭으로 `crate::report::BotRecord`처럼 이 모듈의 이름으로 부릅니다.
pub use bot_log::*;
// 지우는 규칙(keep_devices)은 점검이 이전 보고서를 그대로 둘 때도 대어 밖으로 냅니다. 장비마다 합치기는 merge_reports만 씁니다.
pub use merge::keep_devices;
use merge::merge_devices;

// 보고서 파일 종류입니다. JSON에서는 "personal" / "local"로 씁니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ReportFile {
    Personal,
    Local,
}

impl ReportFile {
    pub fn file_name(&self) -> &'static str {
        match self {
            ReportFile::Personal => "personal.json",
            ReportFile::Local => "local.json",
        }
    }

    // 이 보고서에 담는 범위입니다. (personal.json은 개인, local.json은 회사)
    pub fn scope(&self) -> Scope {
        match self {
            ReportFile::Personal => Scope::Personal,
            ReportFile::Local => Scope::Company,
        }
    }
}

// 보고서에 담는 git 요약입니다. (원격 목록, 가지, 끝 커밋, 마지막 커밋 시각, 무엇을 읽었는지, 받아 온 때)
// 가지·끝 커밋·마지막 커밋 시각은 "읽은 것"의 값입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitSummary {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub remotes: Vec<RemoteInfo>,
    pub last_commit_at: Option<DateTime<Utc>>,
    // 칸이 없는 글은 기본값(폴더 그대로, 받아 온 때 모름)으로 읽습니다.
    #[serde(default)]
    pub from: ReadFrom,
    #[serde(default)]
    pub fetched_at: Option<DateTime<Utc>>,
}

// From: `GitSummary::from(&git_info)` 또는 `(&git_info).into()`로 바꿀 수 있게 해 줍니다.
impl From<&GitInfo> for GitSummary {
    fn from(git: &GitInfo) -> GitSummary {
        GitSummary {
            branch: git.branch.clone(),
            head: git.head.clone(),
            remotes: git.remotes.clone(),
            last_commit_at: git.last_commit_at,
            from: git.from,
            fetched_at: git.fetched_at,
        }
    }
}

// 프로젝트가 쓰는 패키지 개수입니다. 이름 목록은 보고서에 넣지 않습니다. (비공개 패키지 이름 보호)
// Default: 0개로 시작할 수 있게 합니다. (칸이 빠진 파일도 기본값으로 읽습니다. 다른 판의 보고서는 읽지 않습니다)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PackageCounts {
    pub total: u32,
    pub private: u32,
}

impl PackageCounts {
    pub fn from_packages(packages: &[Package]) -> PackageCounts {
        PackageCounts {
            total: packages.len() as u32,
            private: packages.iter().filter(|p| p.private).count() as u32,
        }
    }

    // 공개 패키지 수입니다. (saturating_sub: 빼서 0보다 작아지면 0으로 둡니다)
    pub fn public(&self) -> u32 {
        self.total.saturating_sub(self.private)
    }
}

// 점검하지 못한 프로젝트의 까닭입니다. 그 프로젝트의 줄에 붙습니다. (JSON은 folderMissing 등)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SkipReason {
    // 등록한 폴더가 이 장비에 없습니다.
    FolderMissing,
    // 폴더의 원격 주소가 등록한 것과 다릅니다.
    RemoteChanged,
    // 폴더를 읽다가 실패했습니다.
    Unreadable,
    // 등록한 저장소의 원격에서 기준 가지를 받아 둔 적이 없습니다.
    BaseNotFetched,
    // 원격이 없는 저장소에 기준 가지 이름의 가지가 없습니다.
    BaseBranchMissing,
    // 폴더가 git 저장소가 아니라 적어 둔 기준 가지를 읽을 수 없습니다.
    BaseNotGit,
    // 기준 가지에 등록한 하위 폴더가 없습니다.
    BaseSubdirMissing,
}

// 받아 둔 원격 가지를 받아 온 지 이 날수가 넘으면 오래됐다고 표시합니다. (결과로 세지는 않습니다)
// 날수는 다 찬 날만 셉니다. 꼭 7일(7일 하고 몇 시간)은 표시하지 않습니다.
pub const STALE_FETCH_DAYS: i64 = 7;

// 받아 온 때를 적을지 정합니다. 프로젝트 줄의 글 출력과 deploy의 어긋남 증거가 같은 판정을 쓰게 여기 하나만 둡니다.
// 받아 둔 원격 가지를 읽지 않았거나(원격이 없는 저장소의 가지는 받아 오지 않습니다) 오래되지 않았으면 None입니다.
// 받아 온 때를 모르면 Some(None)이고, 다 찬 날이 STALE_FETCH_DAYS를 넘으면 Some(Some(날수))입니다.
pub fn fetch_age(
    from: ReadFrom,
    fetched_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Option<Option<i64>> {
    if from != ReadFrom::RemoteBase {
        return None;
    }
    match fetched_at {
        Some(at) => {
            // num_days: 다 찬 날만 셉니다.
            let days = (now - at).num_days();
            (days > STALE_FETCH_DAYS).then_some(Some(days))
        }
        None => Some(None),
    }
}

// 보고서의 프로젝트 줄 하나입니다. 이름은 모든 프로젝트에서 하나뿐입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectSummary {
    pub scope: Scope,
    pub name: String,
    pub kind: ProjectKind,
    pub is_git: bool,
    pub stack: StackInfo,
    pub git: Option<GitSummary>,
    // #[serde(default)]: 칸이 빠진 파일은 기본값으로 읽습니다. (다른 판의 보고서는 판 번호에서 걸러 읽지 않습니다)
    #[serde(default)]
    pub packages: PackageCounts,
    // 업그레이드·보안 칸의 판정입니다. 보고서를 만들 때 정합니다. (칸이 빠진 파일은 판정하지 않은 기본값)
    #[serde(default)]
    pub verdict: ProjectVerdict,
    // 이 프로젝트를 마지막으로 점검한 시각입니다. 점검하지 못했으면 시도한 시각입니다.
    // 이번에 점검하지 않은 프로젝트의 줄은 이전 값을 그대로 둡니다.
    pub checked_at: DateTime<Utc>,
    // 점검하지 못했으면 그 까닭입니다. 그때 스택·git·패키지는 비어 있습니다.
    pub skipped: Option<SkipReason>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Report {
    pub schema_version: u32,
    pub file: ReportFile,
    // 이 파일이 마지막으로 바뀐 시각입니다. 프로젝트를 점검하지 않았어도 장비 구역·플러그인을 새로 쓰면 바뀝니다.
    // 무엇을 언제 점검했는지는 프로젝트 줄의 checked_at과 장비 구역의 tried_at·checked_at을 봅니다.
    pub generated_at: DateTime<Utc>,
    pub projects: Vec<ProjectSummary>,
    // 장비 구역입니다. 이 보고서의 구분인 장비의 구역만 설정 순서로 들어갑니다.
    pub devices: Vec<DeviceSection>,
    pub findings: Vec<Finding>,
    // 이 보고서 범위의 플러그인 상태입니다. (경로는 없음)
    #[serde(default)]
    pub plugins: Vec<PluginStatus>,
    // 공개 정보 조회 기록입니다. 이 보고서 범위가 쓴 출처의 기록만 들어갑니다.
    #[serde(default)]
    pub lookups: Vec<LookupStatus>,
}

// 이번 점검이 읽은 기준 가지의 자리입니다. 점검 안에서만 쓰고 보고서에는 쓰지 않습니다.
#[derive(Clone, Debug)]
pub struct BaseCommit {
    // 그 프로젝트의 폴더입니다. 견주기가 git -C 의 자리로 씁니다.
    pub repo: PathBuf,
    // 기준 가지의 전체 커밋입니다.
    pub commit: String,
}

// 프로젝트 하나를 점검한 결과입니다. (절대 경로와 메일이 들어 있어 그대로 저장하지 않습니다)
// project는 등록 정보입니다. 이름과 구분(어느 보고서에 넣을지)을 여기서 읽고, 폴더는 보고서에 넣지 않습니다.
// packages는 lock 파일에서 읽은 목록이라 비공개 패키지 이름이 들어 있습니다. 보고서에는 개수만 씁니다.
// 점검하지 못했으면 skipped에 까닭이 있고, 스택·git·패키지·base는 비어 있으며 findings에는 그 까닭을 알리는 결과만 있습니다.
#[derive(Clone, Debug)]
pub struct ProjectResult {
    pub project: ProjectConfig,
    pub kind: ProjectKind,
    pub stack: StackInfo,
    pub git: Option<GitInfo>,
    pub packages: Vec<Package>,
    pub findings: Vec<Finding>,
    pub skipped: Option<SkipReason>,
    // 기준 가지를 읽었으면 그 저장소 폴더와 전체 커밋입니다. 점검하지 못한 결과와 폴더 그대로 읽은 결과는 None입니다.
    pub base: Option<BaseCommit>,
}

impl ProjectResult {
    // 규칙 함수에 넘기는 프로젝트(이름과 구분)입니다.
    pub fn project_ref(&self) -> ProjectRef<'_> {
        ProjectRef {
            name: &self.project.name,
            scope: self.project.scope,
        }
    }
}

// 점검 결과를 범위별 보고서 둘로 나눕니다. 반환값은 (개인, 회사)입니다.
// 프로젝트는 등록한 구분에 따라 나뉘고, 줄마다 점검 시각(now)이 붙습니다.
// devices는 이번에 읽으려 해 본 장비의 구역과 그 장비의 구분입니다(설정 순서).
// 구역은 그 구분의 보고서에만 받은 차례대로 들어갑니다. (회사 장비의 구역이 personal.json에 들어가지 않게)
// plugins는 범위에 따라 나누고, lookups는 used(범위마다 쓴 출처)를 보고 그 출처를 쓴 범위의 보고서에만 넣습니다.
// extra_findings는 프로젝트가 없는 결과(프로그램·플러그인·조회 실패)이고, 결과의 범위에 따라 나눕니다.
pub fn build_reports(
    projects: &[ProjectResult],
    devices: &[(DeviceSection, Scope)],
    plugins: &[PluginStatus],
    lookups: &[LookupStatus],
    used: &UsedSources,
    extra_findings: &[Finding],
    now: DateTime<Utc>,
) -> (Report, Report) {
    let extras = Extras {
        plugins,
        lookups,
        used,
        extra_findings,
    };
    // 장비 구역은 그 장비의 구분이 이 범위일 때만 넣습니다.
    let devices_in = |scope: Scope| {
        devices
            .iter()
            .filter(|(_, s)| *s == scope)
            .map(|(d, _)| d.clone())
            .collect::<Vec<DeviceSection>>()
    };
    let personal = build_scope_report(
        projects,
        Scope::Personal,
        ReportFile::Personal,
        devices_in(Scope::Personal),
        &extras,
        now,
    );
    let local = build_scope_report(
        projects,
        Scope::Company,
        ReportFile::Local,
        devices_in(Scope::Company),
        &extras,
        now,
    );
    (personal, local)
}

// 프로젝트에 속하지 않는 보고서 재료를 한데 묶은 것입니다. (함수 인자가 길어지지 않게 합니다)
struct Extras<'a> {
    plugins: &'a [PluginStatus],
    lookups: &'a [LookupStatus],
    used: &'a UsedSources,
    extra_findings: &'a [Finding],
}

// 한 범위의 프로젝트만 골라 보고서 하나를 만듭니다. devices는 받은 그대로 넣습니다.
fn build_scope_report(
    projects: &[ProjectResult],
    scope: Scope,
    file: ReportFile,
    devices: Vec<DeviceSection>,
    extras: &Extras,
    now: DateTime<Utc>,
) -> Report {
    let mut report = Report {
        schema_version: SCHEMA_VERSION,
        file,
        generated_at: now,
        projects: Vec::new(),
        devices,
        findings: Vec::new(),
        plugins: extras
            .plugins
            .iter()
            .filter(|p| p.scope == scope)
            .cloned()
            .collect(),
        // 이 범위가 쓴 출처의 기록만, 처음 기록한 순서대로 넣습니다.
        lookups: extras
            .lookups
            .iter()
            .filter(|l| extras.used.contains(scope, &l.source))
            .cloned()
            .collect(),
    };
    for pr in projects.iter().filter(|p| p.project.scope == scope) {
        let packages = PackageCounts::from_packages(&pr.packages);
        // 점검하지 못한 프로젝트는 판정하지 않습니다. 읽지 않은 프로젝트를 "취약점 없음"으로 보이지 않게 합니다.
        let verdict = match pr.skipped {
            Some(_) => ProjectVerdict::default(),
            None => project_verdict(&pr.findings, &pr.stack, packages.public(), &report.lookups),
        };
        // 등록 정보의 폴더(path)와 원격 주소는 보고서에 넣지 않습니다. (원격은 git 요약의 가린 주소만)
        // 개인 보고서는 쓰기 전에 주인이 개인 계정인 원격만 남깁니다. (keep_personal_remotes)
        report.projects.push(ProjectSummary {
            scope,
            name: pr.project.name.clone(),
            kind: pr.kind,
            is_git: pr.git.is_some(),
            stack: pr.stack.clone(),
            git: pr.git.as_ref().map(GitSummary::from),
            packages,
            verdict,
            checked_at: now,
            skipped: pr.skipped,
        });
        // 결과 자신의 범위도 확인합니다. 다른 범위의 결과가 섞여도 이 보고서에는 넣지 않습니다.
        report
            .findings
            .extend(pr.findings.iter().filter(|f| f.scope == scope).cloned());
    }
    // 줄은 이름 순입니다. 처음 쓴 보고서와 합친 보고서(merge_reports)의 순서가 같게 합니다.
    report.projects.sort_by(|a, b| a.name.cmp(&b.name));
    report.findings.extend(
        extras
            .extra_findings
            .iter()
            .filter(|f| f.scope == scope)
            .cloned(),
    );
    sort_findings(&mut report.findings);
    report
}

// 등급 높은 순, 같으면 id 순으로 정렬합니다.
fn sort_findings(findings: &mut [Finding]) {
    findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
}

// 이번 점검에서 확인하지 못해 지난 결과를 그대로 둔 결과의 증거 끝에 붙이는 줄입니다.
// 붙이는 일은 carry, 붙었는지 보는 일은 is_carried가 합니다.
pub const CARRIED_NOTE: &str = "이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다";

// 증거 끝에 CARRIED_NOTE를 한 번만 붙입니다. 증거 밖의 칸은 그대로입니다.
pub fn carry(mut finding: Finding) -> Finding {
    if !is_carried(&finding) {
        finding.evidence.push(CARRIED_NOTE.to_string());
    }
    finding
}

// 증거에 CARRIED_NOTE와 글자 그대로 같은 줄이 있는지입니다.
pub fn is_carried(finding: &Finding) -> bool {
    finding.evidence.iter().any(|e| e == CARRIED_NOTE)
}

// 프로젝트 줄에 딸린 결과면 그 프로젝트 이름입니다. 아니면 None입니다.
// 플러그인 결과도 project 칸에 플러그인 이름이 있지만 프로젝트의 것이 아니라서 메뉴로 가립니다.
pub(crate) fn project_of(f: &Finding) -> Option<&str> {
    match f.menu {
        Menu::Project => f.project.as_deref(),
        Menu::Program | Menu::Plugin => None,
    }
}

// 이번 점검 결과(fresh)를 이전 보고서(previous)에 합칩니다.
// 이번에 점검한 프로젝트(fresh에 줄이 있는 것)는 fresh가 대신하고, 점검하지 않은 프로젝트는 previous의 줄과 결과를 그대로 둡니다.
// 점검하지 못한 프로젝트도 fresh에 줄이 있으므로 지난 결과가 지워집니다. (다른 저장소가 됐을 수 있습니다)
// registered는 지금 등록돼 있는, 이 보고서와 같은 구분의 프로젝트 이름입니다.
// 이전 내용 중 여기에 없는 프로젝트(구분을 바꾼 것, 지우거나 이름을 바꾼 것)는 버립니다.
// 이렇게 하지 않으면 예전 데이터가 보고서에 계속 남아, 회사 프로젝트가 개인 보고서에 섞일 수 있습니다.
// 장비의 구역과 프로그램 결과는 장비마다 합칩니다(merge_devices). keep은 이 보고서에 남아도 되는 장비이고, 그 밖의 장비의 것은 지웁니다. None이면 지우는 규칙을 대지 않습니다.
// 프로젝트가 없는 그 밖의 결과와 플러그인·조회 기록은 늘 fresh 것만 씁니다.
// 이어 가는 줄은 점검 시각(checked_at)도 이전 값 그대로입니다.
pub fn merge_reports(
    previous: Option<Report>,
    fresh: Report,
    registered: &[String],
    keep: Option<&[KeptDevice]>,
) -> Report {
    // 다른 종류(personal/local)의 보고서는 합치지 않습니다.
    let previous = previous.filter(|p| p.file == fresh.file);
    let Some(previous) = previous else {
        return match keep {
            Some(keep) => keep_devices(fresh, keep),
            None => fresh,
        };
    };
    let scope = fresh.file.scope();
    let mut merged = fresh;
    let checked: HashSet<String> = merged.projects.iter().map(|p| p.name.clone()).collect();

    // 이전 내용을 가져올 조건: 지금 등록돼 있고, 이번에 점검하지 않았고, 범위가 같은 프로젝트
    let keeps_project =
        |name: &str| registered.iter().any(|r| r == name) && !checked.contains(name);

    // 같은 id의 결과는 처음 발견한 시각을 이전 값으로 유지합니다.
    // 결과를 꺼내기 전에 고칩니다. 그래야 장비마다 합치기(merge_devices)가 처음 발견한 때를 이은 프로그램 결과를 냅니다.
    let first_seen_before: HashMap<&str, DateTime<Utc>> = previous
        .findings
        .iter()
        .map(|f| (f.id.as_str(), f.first_seen))
        .collect();
    for f in &mut merged.findings {
        if let Some(first_seen) = first_seen_before.get(f.id.as_str()) {
            f.first_seen = *first_seen;
        }
    }
    let (devices, programs) = merge_devices(Some(&previous), &merged, keep);
    merged.devices = devices;
    // mem::take: 필드의 값을 꺼내 가고 그 자리에는 빈 값을 남깁니다.
    let mut findings = std::mem::take(&mut merged.findings);
    // 프로그램 결과는 장비마다 합친 것으로 바꿉니다.
    findings.retain(|f| f.menu != Menu::Program);
    findings.extend(programs);
    // is_some_and: 값이 있고 조건이 맞을 때만 true입니다.
    findings.extend(
        previous
            .findings
            .iter()
            .filter(|f| f.scope == scope && project_of(f).is_some_and(keeps_project))
            .cloned(),
    );

    let mut projects = std::mem::take(&mut merged.projects);
    projects.extend(
        previous
            .projects
            .iter()
            .filter(|p| p.scope == scope && keeps_project(&p.name))
            .cloned(),
    );

    projects.sort_by(|a, b| a.name.cmp(&b.name));
    sort_findings(&mut findings);

    merged.projects = projects;
    merged.findings = findings;
    merged
}

// 지금 등록돼 있지 않은 프로젝트(지웠거나 구분을 바꾼 것)의 줄과 결과, 보고서와 범위가 다른 항목을 뺍니다.
// 그 밖의 내용과 순서, 시각(generatedAt·checkedAt), 장비 구역(devices), 플러그인·조회 기록은 그대로 둡니다.
// registered는 merge_reports와 같이, 지금 이 보고서와 같은 구분으로 등록된 프로젝트 이름입니다.
pub fn drop_unregistered(mut report: Report, registered: &[String]) -> Report {
    let scope = report.file.scope();
    let is_registered = |name: &str| registered.iter().any(|r| r == name);
    report
        .projects
        .retain(|p| p.scope == scope && is_registered(&p.name));
    // 프로젝트가 없는 결과는 지울 프로젝트가 없으므로 범위만 봅니다. (is_none_or: None이거나 조건이 맞으면 true)
    report
        .findings
        .retain(|f| f.scope == scope && project_of(f).is_none_or(is_registered));
    report
}

// 프로젝트 줄의 git 요약에서 주인이 개인 계정 목록에 있는 원격만 남기고, 나머지(회사나 남의 저장소, 로컬 원격)는
// 이름·주소·호스트째 뺍니다. 개인 보고서(personal.json)를 쓰기 전에 부릅니다. (check의 merge_and_write)
// 개인 프로젝트에 회사 저장소를 upstream으로 달아 둔 경우 그 주소가 개인 보고서에 들어가지 않게 합니다.
// 토큰 결과(git.token-in-remote)는 모은 git 정보로 따로 만들므로 이 거르기와 상관없이 남습니다. (글에는 원격 이름만 있습니다)
pub fn keep_personal_remotes(mut report: Report, identity: &IdentityConfig) -> Report {
    for row in &mut report.projects {
        if let Some(git) = &mut row.git {
            git.remotes
                .retain(|remote| is_personal_remote(&remote.url, identity));
        }
    }
    report
}

// 그 이름의 프로젝트 줄과 그 프로젝트의 결과를 뺍니다. 장비 구역의 deploy에서 그 이름의 줄과, project가 그 이름인 떠 있는 것의
// 결과(deploy.*)도 빼고, 후보 줄의 same_repo_as에서 그 이름을 뺍니다(후보 줄은 남깁니다). 그 밖의 내용과 순서, 시각은 그대로 둡니다.
// 다만 남은 것이 없으면 조회 기록과 조회 실패 결과도 뺍니다(clear_lookups_if_empty).
// 등록을 지우거나 이름·구분을 바꿀 때, 다음 점검을 기다리지 않고 지난 결과를 지우는 데 씁니다. (check::purge_project)
pub fn drop_project(mut report: Report, name: &str) -> Report {
    report.projects.retain(|p| p.name != name);
    report.findings.retain(|f| {
        project_of(f) != Some(name) && !(is_deploy(&f.id) && f.project.as_deref() == Some(name))
    });
    for deploy in report.devices.iter_mut().filter_map(|d| d.deploy.as_mut()) {
        deploy.projects.retain(|row| row.name != name);
        for row in &mut deploy.unregistered {
            row.same_repo_as.retain(|p| p != name);
        }
    }
    clear_lookups_if_empty(report)
}

// 조회 기록은 프로젝트의 것과 프로그램의 것이 한 목록에 섞여 있어 가려낼 수 없습니다. 그래서 프로젝트 줄도
// 플러그인도 구역도 남지 않았을 때만 조회 기록과 조회 실패 결과(lookup.failed)를 함께 뺍니다.
// 남겨 두면 그 구분에 새로 볼 것이 없어 다음 점검도 보고서를 그대로 두므로(check::merge_and_write), 조회 실패가 치워지지 않습니다.
// drop_project와 drop_section이 함께 씁니다.
fn clear_lookups_if_empty(mut report: Report) -> Report {
    if report.projects.is_empty() && report.plugins.is_empty() && report.devices.is_empty() {
        report.lookups.clear();
        report
            .findings
            .retain(|f| !f.id.starts_with("lookup.failed:"));
    }
    report
}

// 등록한 항목 하나의 줄과 결과를 뺍니다. 그 밖의 내용과 순서, 시각은 그대로 둡니다.
// 항목을 지우거나 구분을 고칠 때, 다음 점검을 기다리지 않고 지난 결과를 지우는 데 씁니다. (check::purge_item)
// 그 장비(device)의 것만 봅니다. 프로그램이면 그 장비 구역의 그 이름 줄과, host가 그 장비이고 결과 이름의 프로그램이 그 이름과 꼭 같은 프로그램 결과를 뺍니다(떠 있는 것의 결과 deploy.*는 남깁니다). 구역은 줄이 비어도 남깁니다.
// 그 밖의 종류면 장비·종류·이름이 같은 플러그인 줄과, host가 그 장비이고 project 칸이 그 가리킴(`<종류>/<이름>`)과 꼭 같은 플러그인 결과를 뺍니다. 다른 장비의 같은 이름은 남습니다.
pub fn drop_item(mut report: Report, device: &str, kind: ItemKind, name: &str) -> Report {
    match kind {
        ItemKind::Program => {
            for section in report.devices.iter_mut().filter(|d| d.name == device) {
                section.programs.retain(|p| p.name != name);
            }
            report.findings.retain(|f| {
                !(f.menu == Menu::Program
                    && f.host.as_deref() == Some(device)
                    && program_of(&f.id) == Some(name)
                    && !is_deploy(&f.id))
            });
        }
        ItemKind::Tool | ItemKind::ClaudePlugin | ItemKind::Marketplace | ItemKind::Skill => {
            let item = item_ref(kind, name);
            report
                .plugins
                .retain(|p| !(p.device == device && p.kind == kind && p.name == name));
            report.findings.retain(|f| {
                !(f.menu == Menu::Plugin
                    && f.host.as_deref() == Some(device)
                    && f.project.as_deref() == Some(item.as_str()))
            });
        }
    }
    report
}

// 프로그램 결과 이름(`program.<규칙>:<장비>/<프로그램>`)의 프로그램입니다. 첫 `:` 뒤의 첫 `/` 다음 전부입니다.
// (글 출력의 결과 이름도 이것으로 정합니다. output::finding_name)
pub(crate) fn program_of(id: &str) -> Option<&str> {
    let (_, rest) = id.split_once(':')?;
    let (_, program) = rest.split_once('/')?;
    Some(program)
}

// 떠 있는 것의 결과(`deploy.<규칙>:<서버>/<프로젝트>…`)인지입니다. program_of는 이 이름의 프로젝트를 프로그램으로 읽으므로,
// 프로그램 결과를 가르는 곳은 이것을 먼저 봅니다.
pub(crate) fn is_deploy(id: &str) -> bool {
    id.starts_with("deploy.")
}

// 실패한 올리기 결과(`program.update-failed:<장비>/<이름>`)의 이름 머리입니다. 규칙과 합치기가 함께 씁니다.
pub(crate) const UPDATE_FAILED: &str = "program.update-failed:";

// 그 장비의 구역과, host가 그 장비인 프로그램 결과를 뺍니다. 플러그인 줄과 결과, 다른 장비의 것, 순서, 시각은 그대로 둡니다.
// 남은 것이 없으면 조회 기록과 조회 실패 결과도 뺍니다(clear_lookups_if_empty).
pub fn drop_section(mut report: Report, name: &str) -> Report {
    report.devices.retain(|d| d.name != name);
    report
        .findings
        .retain(|f| !(f.menu == Menu::Program && f.host.as_deref() == Some(name)));
    clear_lookups_if_empty(report)
}

// 그 장비의 구역·프로그램 결과와 플러그인 줄·결과를 뺍니다. 다른 장비의 것, 프로젝트 쪽, 순서, 시각은 그대로 둡니다.
// 장비의 이름이나 구분이 바뀌거나 이 장비를 옮길 때 씁니다. (check::purge_device) 조회 기록은 drop_section과 같이 다룹니다.
pub fn drop_device(mut report: Report, name: &str) -> Report {
    report.plugins.retain(|p| p.device != name);
    report
        .findings
        .retain(|f| !(f.menu == Menu::Plugin && f.host.as_deref() == Some(name)));
    drop_section(report, name)
}

// 보고서 폴더입니다. 이름 "reports"는 여기서만 적습니다.
pub fn reports_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("reports")
}

fn report_path(data_dir: &Path, file: ReportFile) -> PathBuf {
    reports_dir(data_dir).join(file.file_name())
}

// data_dir/reports/ 아래에 보고서를 씁니다. 파일 권한은 600입니다.
pub fn write_report(data_dir: &Path, report: &Report) -> anyhow::Result<PathBuf> {
    let path = report_path(data_dir, report.file);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("폴더를 만들 수 없습니다: {}", parent.display()))?;
    }
    // 한 줄로 이어진 JSON(compact)으로 저장합니다.
    let text = serde_json::to_string(report).context("보고서를 JSON으로 바꿀 수 없습니다")?;
    // 임시 파일(600)에 먼저 쓰고 rename으로 바꿉니다. 점검 중에 화면이 읽어도 반쯤 쓰인 보고서는 보이지 않습니다.
    write_private(&path, &text, "보고서 파일")?;
    Ok(path)
}

// 판 번호만 먼저 읽는 모양입니다. 판이 다르면 나머지 칸의 모양도 다를 수 있어 따로 읽습니다.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SchemaOnly {
    schema_version: u32,
}

// 보고서를 읽습니다. 파일이 없거나 판 번호(schemaVersion)가 SCHEMA_VERSION과 다르면 None입니다.
// 옛 판 보고서는 "결과 없음"으로 보고 옮겨 주지 않습니다. 다음 점검이 새 판으로 다시 씁니다.
pub fn read_report(data_dir: &Path, file: ReportFile) -> anyhow::Result<Option<Report>> {
    let path = report_path(data_dir, file);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(e)
                .with_context(|| format!("보고서 파일을 읽을 수 없습니다: {}", path.display()));
        }
    };
    let bad_format = || format!("보고서 파일 형식이 올바르지 않습니다: {}", path.display());
    let version: SchemaOnly = serde_json::from_str(&text).with_context(bad_format)?;
    if version.schema_version != SCHEMA_VERSION {
        return Ok(None);
    }
    let report = serde_json::from_str(&text).with_context(bad_format)?;
    Ok(Some(report))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    // 생성된 TypeScript 타입 파일이 있고, serde 이름 바꾸기가 반영됐는지 봅니다.
    #[test]
    fn types_are_exported() {
        // 테스트 실행 순서는 정해져 있지 않으므로, 여기서 직접 내보내 둡니다. (의존하는 타입 포함)
        Report::export_all(&ts_rs::Config::from_env()).expect("타입을 내보낼 수 있어야 합니다");
        let types = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web/src/types");
        let text =
            std::fs::read_to_string(types.join("Report.ts")).expect("Report.ts가 있어야 합니다");
        assert!(text.contains("schemaVersion: number"), "{text}");
        let skip = std::fs::read_to_string(types.join("SkipReason.ts"))
            .expect("SkipReason.ts가 있어야 합니다");
        assert!(
            skip.contains(
                r#""folderMissing" | "remoteChanged" | "unreadable" | "baseNotFetched" | "baseBranchMissing" | "baseNotGit" | "baseSubdirMissing""#
            ),
            "{skip}"
        );
        assert!(text.contains("devices: Array<DeviceSection>"), "{text}");
        assert!(
            !text.contains("deviceCheckedAt") && !text.contains("programs:"),
            "{text}"
        );
        let section = std::fs::read_to_string(types.join("DeviceSection.ts"))
            .expect("DeviceSection.ts가 있어야 합니다");
        assert!(
            section.contains("deploy?: DeploySection, updateLog?: UpdateLog, }"),
            "{section}"
        );
    }
    use crate::collect::device::{ProgramStatus, ProgramVersion};
    use crate::model::{Category, Severity};
    use chrono::TimeZone;
    use std::os::unix::fs::PermissionsExt;

    fn day(n: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, n, 0, 0, 0).unwrap()
    }

    fn now() -> DateTime<Utc> {
        day(3)
    }

    fn project_config(name: &str, scope: Scope) -> ProjectConfig {
        ProjectConfig {
            name: name.to_string(),
            scope,
            remote: None,
            subdir: None,
            base: None,
            path: Some(format!("~/example/{name}")),
            kind: None,
            deployed: None,
            auto_fix: None,
            handoff: None,
            key: None,
        }
    }

    pub(crate) fn project_result(
        name: &str,
        scope: Scope,
        git: Option<GitInfo>,
        findings: Vec<Finding>,
    ) -> ProjectResult {
        ProjectResult {
            project: project_config(name, scope),
            kind: ProjectKind::Internal,
            stack: StackInfo::default(),
            git,
            packages: Vec::new(),
            findings,
            skipped: None,
            base: None,
        }
    }

    // 결과 하나를 붙인 프로젝트입니다. 범위별로 나뉘는지 확인할 수 있게 합니다.
    fn checked_project(name: &str, scope: Scope) -> ProjectResult {
        project_result(
            name,
            scope,
            None,
            vec![finding_in_scope(
                scope,
                name,
                &format!("git.token-in-remote:{name}"),
                Severity::Low,
                day(1),
            )],
        )
    }

    fn project_with_git(name: &str, scope: Scope) -> ProjectResult {
        let git = GitInfo {
            branch: Some("main".to_string()),
            head: Some("abc123".to_string()),
            remotes: Vec::new(),
            last_commit_at: Some(day(2)),
            from: ReadFrom::Folder,
            fetched_at: None,
        };
        project_result(name, scope, Some(git), Vec::new())
    }

    // 읽은 끝의 떠 있는 것 칸입니다. 두 때는 이 모듈의 now()이고, 다른 모듈의 시험은 이 때를 글자로 적지 않고 돌려받은 칸에서 꺼내 씁니다.
    pub(crate) fn section(projects: Vec<DeployedProject>) -> DeploySection {
        DeploySection {
            state: DeployState::Read,
            tried_at: now(),
            read_at: Some(now()),
            unsorted: 0,
            withheld: 0,
            projects,
            unregistered: Vec::new(),
        }
    }

    // 이번에 이어진 줄입니다. 마지막으로 본 때가 칸을 읽은 때와 같고, 도는 컨테이너 하나가 이어져 있습니다.
    pub(crate) fn linked(name: &str) -> DeployedProject {
        DeployedProject {
            name: name.to_string(),
            linked_by: Some(LinkedBy::SourceLabel),
            last_seen_at: Some(now()),
            commit: DeployedCommit {
                value: Some("a".repeat(40)),
                source: CommitSource::ImageLabel,
                partial: false,
            },
            compare: DeployCompare {
                result: CompareResult::Same,
                reason: None,
                base: Some("main".to_string()),
                base_commit: Some("a".repeat(7)),
                behind: Some(0),
                ahead: Some(0),
            },
            folders: Vec::new(),
            containers: vec![container(&format!("{name}-web-1"))],
        }
    }

    // 못 찾은 줄입니다. 이어진 것이 없고 커밋을 모르며, 마지막으로 본 때만 받은 값으로 적습니다.
    pub(crate) fn missing(name: &str, last_seen: Option<DateTime<Utc>>) -> DeployedProject {
        DeployedProject {
            name: name.to_string(),
            linked_by: None,
            last_seen_at: last_seen,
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
        }
    }

    // 도는 컨테이너 하나입니다. 종료 코드는 docker가 도는 컨테이너에 주는 0입니다.
    pub(crate) fn container(name: &str) -> DeployedContainer {
        DeployedContainer {
            name: name.to_string(),
            service: None,
            image: None,
            status: ContainerStatus::Running,
            health: ContainerHealth::None,
            restarts: Some(0),
            exit_code: Some(0),
            commit: None,
        }
    }

    fn section_with_programs(at: DateTime<Utc>) -> DeviceSection {
        DeviceSection::read(
            "demo-mac",
            at,
            None,
            vec![ProgramVersion {
                version: Some("2.50.1".to_string()),
                ..ProgramVersion::new("git", ProgramStatus::Unknown)
            }],
        )
    }

    fn finding(project: &str, id: &str, severity: Severity, first_seen: DateTime<Utc>) -> Finding {
        finding_in_scope(Scope::Personal, project, id, severity, first_seen)
    }

    fn finding_in_scope(
        scope: Scope,
        project: &str,
        id: &str,
        severity: Severity,
        first_seen: DateTime<Utc>,
    ) -> Finding {
        let mut f = Finding::new(
            id,
            scope,
            Menu::Project,
            severity,
            Category::Git,
            "테스트 결과",
            first_seen,
        )
        .with_project(project);
        f.last_seen = first_seen;
        f
    }

    fn empty_report() -> Report {
        Report {
            schema_version: SCHEMA_VERSION,
            file: ReportFile::Personal,
            generated_at: now(),
            projects: Vec::new(),
            devices: Vec::new(),
            findings: Vec::new(),
            plugins: Vec::new(),
            lookups: Vec::new(),
        }
    }

    pub(crate) fn project_summary(name: &str, checked_at: DateTime<Utc>) -> ProjectSummary {
        ProjectSummary {
            scope: Scope::Personal,
            name: name.to_string(),
            kind: ProjectKind::Internal,
            is_git: false,
            stack: StackInfo::default(),
            git: None,
            packages: PackageCounts::default(),
            verdict: ProjectVerdict::default(),
            checked_at,
            skipped: None,
        }
    }

    // (프로젝트, 결과 id, 시각) 목록으로 보고서를 만듭니다. 프로젝트마다 줄 하나가 생기고, 줄의 점검 시각은 그 시각입니다.
    fn report_with(items: &[(&str, &str, DateTime<Utc>)]) -> Report {
        let mut r = empty_report();
        for (project, id, at) in items {
            if !r.projects.iter().any(|p| p.name == *project) {
                r.projects.push(project_summary(project, *at));
            }
            r.findings.push(finding(project, id, Severity::Low, *at));
        }
        r
    }

    fn report_with_project(name: &str) -> Report {
        let mut r = empty_report();
        r.projects.push(project_summary(name, now()));
        r
    }

    fn names(projects: &[&str]) -> Vec<String> {
        projects.iter().map(|g| g.to_string()).collect()
    }

    fn project_names(report: &Report) -> Vec<&str> {
        report.projects.iter().map(|p| p.name.as_str()).collect()
    }

    fn by_name<'a>(report: &'a Report, name: &str) -> &'a ProjectSummary {
        report.projects.iter().find(|p| p.name == name).unwrap()
    }

    fn ids(report: &Report) -> Vec<String> {
        report.findings.iter().map(|f| f.id.clone()).collect()
    }

    // 등급마다 결과 하나씩 넣습니다. id는 순서 번호로 만듭니다.
    pub(crate) fn report_with_severities(severities: &[Severity]) -> Report {
        let mut r = report_with_project("x");
        r.findings = severities
            .iter()
            .enumerate()
            .map(|(i, s)| finding("x", &format!("test.id:x/{i}"), *s, day(1)))
            .collect();
        r
    }

    #[test]
    fn build_reports_splits_by_scope() {
        let (personal, local) = build_reports(
            &[
                checked_project("p", Scope::Personal),
                checked_project("c", Scope::Company),
            ],
            &[(section_with_programs(now()), Scope::Company)],
            &[],
            &[],
            &UsedSources::default(),
            &[],
            now(),
        );
        assert!(personal.projects.iter().all(|p| p.scope == Scope::Personal));
        assert!(local.projects.iter().all(|p| p.scope == Scope::Company));
        assert!(personal.devices.is_empty());
        assert_eq!(local.devices, vec![section_with_programs(now())]);
        assert_eq!(project_names(&personal), vec!["p"]);
        assert_eq!(project_names(&local), vec!["c"]);
        // 결과도 범위별로 나뉘어, 회사 프로젝트의 결과는 개인 보고서에 없습니다.
        assert_eq!(ids(&personal), vec!["git.token-in-remote:p"]);
        assert_eq!(ids(&local), vec!["git.token-in-remote:c"]);
    }

    #[test]
    fn build_reports_stamps_each_project_and_the_device() {
        let projects = [
            checked_project("p", Scope::Personal),
            checked_project("c", Scope::Company),
        ];
        let (personal, local) = build_reports(
            &projects,
            &[(section_with_programs(now()), Scope::Company)],
            &[],
            &[],
            &UsedSources::default(),
            &[],
            now(),
        );
        for report in [&personal, &local] {
            assert!(report.projects.iter().all(|p| p.checked_at == now()));
            assert!(report.projects.iter().all(|p| p.skipped.is_none()));
        }
        // 회사 장비의 정보는 회사 보고서(local)에만 있습니다.
        assert!(personal.devices.is_empty());
        assert_eq!(local.devices, vec![section_with_programs(now())]);
        let json = serde_json::to_value(&local).unwrap();
        assert_eq!(json["projects"][0]["checkedAt"], "2026-11-03T00:00:00Z");
        assert_eq!(json["projects"][0]["skipped"], serde_json::Value::Null);
        assert_eq!(json["devices"][0]["triedAt"], "2026-11-03T00:00:00Z");
        assert_eq!(json["devices"][0]["checkedAt"], "2026-11-03T00:00:00Z");

        // 장비를 읽지 않았으면 구역이 없습니다.
        let (_, local) = build_reports(
            &projects,
            &[],
            &[],
            &[],
            &UsedSources::default(),
            &[],
            now(),
        );
        assert!(local.devices.is_empty());
    }

    #[test]
    fn a_skipped_project_keeps_its_row_and_finding_in_the_report_of_its_scope() {
        // 읽지 못한 프로젝트는 줄이 남고, 그 줄에 까닭이 붙으며, 알리는 결과는 그 범위의 보고서에만 들어갑니다.
        let skipped = |name: &str, scope: Scope| ProjectResult {
            skipped: Some(SkipReason::Unreadable),
            ..project_result(
                name,
                scope,
                None,
                vec![finding_in_scope(
                    scope,
                    name,
                    &format!("collect.failed:{name}"),
                    Severity::Low,
                    day(1),
                )],
            )
        };
        let (personal, local) = build_reports(
            &[
                skipped("broken", Scope::Personal),
                checked_project("p", Scope::Personal),
                skipped("corp-broken", Scope::Company),
            ],
            &[],
            &[],
            &[],
            &UsedSources::default(),
            &[],
            now(),
        );
        assert_eq!(
            ids(&personal),
            vec!["collect.failed:broken", "git.token-in-remote:p"]
        );
        assert_eq!(ids(&local), vec!["collect.failed:corp-broken"]);
        assert_eq!(
            by_name(&personal, "broken").skipped,
            Some(SkipReason::Unreadable)
        );
        assert_eq!(by_name(&personal, "broken").checked_at, now());
        assert_eq!(by_name(&personal, "p").skipped, None);
        assert_eq!(project_names(&local), vec!["corp-broken"]);
        let json = serde_json::to_value(&personal).unwrap();
        assert_eq!(json["projects"][0]["skipped"], "unreadable");
        // 까닭마다의 JSON 이름입니다.
        for (reason, text) in [
            (SkipReason::FolderMissing, "folderMissing"),
            (SkipReason::RemoteChanged, "remoteChanged"),
            (SkipReason::Unreadable, "unreadable"),
            (SkipReason::BaseNotFetched, "baseNotFetched"),
            (SkipReason::BaseBranchMissing, "baseBranchMissing"),
            (SkipReason::BaseNotGit, "baseNotGit"),
            (SkipReason::BaseSubdirMissing, "baseSubdirMissing"),
        ] {
            assert_eq!(serde_json::to_value(reason).unwrap(), text);
        }
    }

    // 점검하지 못한 줄은 판정하지 않습니다(기본값, 화면에서는 —). 줄은 처음 쓸 때부터 이름 순입니다.
    #[test]
    fn a_skipped_row_has_no_verdict_and_rows_are_sorted_by_name() {
        use crate::verdict::SecurityVerdict;
        for reason in [
            SkipReason::FolderMissing,
            SkipReason::RemoteChanged,
            SkipReason::Unreadable,
            SkipReason::BaseNotFetched,
            SkipReason::BaseBranchMissing,
            SkipReason::BaseNotGit,
            SkipReason::BaseSubdirMissing,
        ] {
            let gone = ProjectResult {
                skipped: Some(reason),
                ..project_result("b-gone", Scope::Personal, None, Vec::new())
            };
            let (personal, _) = build_reports(
                &[
                    checked_project("c", Scope::Personal),
                    gone,
                    project_result("a", Scope::Personal, None, Vec::new()),
                ],
                &[],
                &[],
                &[],
                &UsedSources::default(),
                &[],
                now(),
            );
            assert_eq!(project_names(&personal), vec!["a", "b-gone", "c"]);
            assert_eq!(
                by_name(&personal, "b-gone").verdict,
                ProjectVerdict::default()
            );
            // 점검한 프로젝트는 판정합니다. (패키지가 없으니 취약점 없음)
            assert_eq!(
                by_name(&personal, "a").verdict.security,
                SecurityVerdict::None
            );
        }
    }

    #[test]
    fn drop_project_removes_only_that_row_and_its_results() {
        let mut report = report_with(&[
            ("a", "vuln.package:a/npm/x@1.0.0", day(1)),
            ("b", "vuln.package:b/npm/x@1.0.0", day(1)),
        ]);
        // 프로젝트가 없는 결과와, 이름이 같은 플러그인의 결과는 남습니다.
        let mut plugin = finding("a", "plugin.missing:a", Severity::Low, day(1));
        plugin.menu = Menu::Plugin;
        report.findings.push(plugin);
        let mut lookup = finding("a", "lookup.failed:osv", Severity::Low, day(1));
        lookup.project = None;
        report.findings.push(lookup);
        let kept = drop_project(report.clone(), "a");
        assert_eq!(project_names(&kept), vec!["b"]);
        assert_eq!(
            ids(&kept),
            vec![
                "vuln.package:b/npm/x@1.0.0",
                "plugin.missing:a",
                "lookup.failed:osv"
            ]
        );
        assert_eq!(kept.generated_at, report.generated_at);
        // 없는 이름이면 그대로입니다.
        assert_eq!(drop_project(report.clone(), "nope"), report);
    }

    // 이 장비(demo-mac)의 플러그인 메뉴 결과입니다. 결과 이름은 `<규칙>:demo-mac/<가리킴>`이고 host 칸이 장비,
    // project 칸이 가리킴입니다.
    fn item_finding(rule: &str, item: &str) -> Finding {
        let mut finding = Finding::new(
            &format!("{rule}:demo-mac/{item}"),
            Scope::Personal,
            Menu::Plugin,
            Severity::Medium,
            Category::Version,
            "플러그인 결과",
            now(),
        )
        .with_project(item);
        finding.host = Some("demo-mac".to_string());
        finding
    }

    // 프로그램 줄입니다.
    fn program_row(name: &str) -> ProgramVersion {
        ProgramVersion {
            version: Some("1.0.0".to_string()),
            ..ProgramVersion::new(name, ProgramStatus::Unknown)
        }
    }

    #[test]
    fn drop_item_is_exact() {
        let mut report = report_with(&[("app", "vuln.package:app/npm/x@1.0.0", day(1))]);
        report.plugins = vec![
            device_plugin_row("demo-mac", ItemKind::Tool, "demo"),
            device_plugin_row("demo-mac", ItemKind::Tool, "demo-2"),
            device_plugin_row("demo-mac", ItemKind::Skill, "demo"),
        ];
        report.devices = vec![DeviceSection::read(
            "demo-mac",
            now(),
            None,
            vec![program_row("demo"), program_row("demo-cli")],
        )];
        report.findings.extend([
            device_plugin_finding("demo-mac", ItemKind::Tool, "demo"),
            device_plugin_finding("demo-mac", ItemKind::Tool, "demo-2"),
            device_plugin_finding("demo-mac", ItemKind::Skill, "demo"),
            program_finding("program.outdated:demo-mac/demo"),
            program_finding("program.outdated:demo-mac/demo-cli"),
        ]);
        let plugin_rows = |r: &Report| {
            r.plugins
                .iter()
                .map(|p| format!("{}/{}", p.kind.as_str(), p.name))
                .collect::<Vec<_>>()
        };
        let program_rows = |r: &Report| {
            r.devices[0]
                .programs
                .iter()
                .map(|p| p.name.clone())
                .collect::<Vec<_>>()
        };

        // 도구 demo의 줄과 결과만 빠집니다. 이름이 비슷한 demo-2, 종류가 다른 스킬 demo, 프로그램 demo는 남습니다.
        let kept = drop_item(report.clone(), "demo-mac", ItemKind::Tool, "demo");
        assert_eq!(plugin_rows(&kept), ["tool/demo-2", "skill/demo"]);
        assert_eq!(program_rows(&kept), ["demo", "demo-cli"]);
        assert_eq!(
            ids(&kept),
            [
                "vuln.package:app/npm/x@1.0.0",
                "plugin.missing:demo-mac/tool/demo-2",
                "plugin.missing:demo-mac/skill/demo",
                "program.outdated:demo-mac/demo",
                "program.outdated:demo-mac/demo-cli",
            ]
        );
        assert_eq!(kept.projects, report.projects);
        assert_eq!(kept.generated_at, report.generated_at);

        // 프로그램 demo의 줄과 program.*:<장비>/demo 결과만 빠집니다. demo-cli와 플러그인 쪽 demo는 남습니다.
        let kept = drop_item(report.clone(), "demo-mac", ItemKind::Program, "demo");
        assert_eq!(program_rows(&kept), ["demo-cli"]);
        assert_eq!(plugin_rows(&kept), plugin_rows(&report));
        assert_eq!(
            ids(&kept),
            [
                "vuln.package:app/npm/x@1.0.0",
                "plugin.missing:demo-mac/tool/demo",
                "plugin.missing:demo-mac/tool/demo-2",
                "plugin.missing:demo-mac/skill/demo",
                "program.outdated:demo-mac/demo-cli",
            ]
        );

        // 없는 항목이면 그대로입니다.
        assert_eq!(
            drop_item(report.clone(), "demo-mac", ItemKind::Marketplace, "demo"),
            report
        );
        assert_eq!(
            drop_item(report.clone(), "demo-mac", ItemKind::Program, "dem"),
            report
        );
    }

    // 구역은 그 장비의 구분인 보고서에만 받은 차례대로 들어가고, 읽은 장비가 없으면 어느 보고서에도 없습니다.
    #[test]
    fn device_sections_go_only_to_the_report_of_the_device_scope() {
        let section = |name: &str| DeviceSection::read(name, now(), None, Vec::new());
        let devices = [
            (section("demo-server"), Scope::Company),
            (section("demo-mac"), Scope::Personal),
            (section("demo-mini"), Scope::Company),
        ];
        let build = |devices: &[(DeviceSection, Scope)]| {
            build_reports(&[], devices, &[], &[], &UsedSources::default(), &[], now())
        };
        let section_names =
            |r: &Report| r.devices.iter().map(|d| d.name.clone()).collect::<Vec<_>>();
        let (personal, local) = build(&devices);
        assert_eq!(section_names(&personal), ["demo-mac"]);
        assert_eq!(section_names(&local), ["demo-server", "demo-mini"]);
        let (personal, local) = build(&[]);
        assert!(
            personal.devices.is_empty() && local.devices.is_empty(),
            "{personal:?} {local:?}"
        );
    }

    // 보고서 맨 위에는 devices가 있고 programs와 deviceCheckedAt은 없습니다. devices가 없는 글은 읽지 않습니다.
    #[test]
    fn a_report_has_devices_and_no_programs_or_device_checked_at() {
        let json = serde_json::to_value(empty_report()).unwrap();
        let mut keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "devices",
                "file",
                "findings",
                "generatedAt",
                "lookups",
                "plugins",
                "projects",
                "schemaVersion"
            ]
        );
        assert_eq!(json["devices"], serde_json::json!([]));
        let mut without = json.clone();
        without.as_object_mut().unwrap().remove("devices");
        assert!(serde_json::from_value::<Report>(without).is_err());
    }

    // 장비 구역입니다. 줄은 그 이름의 알 수 없는 상태의 줄입니다.
    fn read_section(name: &str, programs: &[&str]) -> DeviceSection {
        let rows = programs
            .iter()
            .map(|p| ProgramVersion::new(p, ProgramStatus::Unknown))
            .collect();
        DeviceSection::read(name, now(), None, rows)
    }

    // 그 장비의 플러그인 줄입니다.
    fn device_plugin_row(device: &str, kind: ItemKind, name: &str) -> PluginStatus {
        PluginStatus {
            device: device.to_string(),
            ..PluginStatus::empty(name, kind, Scope::Personal)
        }
    }

    // 그 장비의 플러그인 결과입니다. (점검이 만드는 꼴: id에 장비, host가 장비, project가 가리킴)
    fn device_plugin_finding(device: &str, kind: ItemKind, name: &str) -> Finding {
        let item = item_ref(kind, name);
        Finding {
            id: format!("plugin.missing:{device}/{item}"),
            host: Some(device.to_string()),
            ..item_finding("plugin.missing", &item)
        }
    }

    // 프로그램 메뉴의 결과입니다. host는 결과 이름 `program.<규칙>:<장비>/<프로그램>`의 장비입니다. (점검이 만드는 꼴)
    fn program_finding(id: &str) -> Finding {
        let host = id
            .split_once(':')
            .and_then(|(_, rest)| rest.split_once('/'))
            .map(|(device, _)| device.to_string());
        Finding {
            menu: Menu::Program,
            host,
            ..extra(Scope::Personal, id)
        }
    }

    // 떠 있는 것의 결과입니다. host는 결과 이름 `deploy.<규칙>:<서버>/<프로젝트>…`의 서버이고, project는 그 프로젝트입니다.
    pub(crate) fn deploy_result(id: &str, project: &str) -> Finding {
        Finding {
            category: Category::Deploy,
            ..program_finding(id).with_project(project)
        }
    }

    // [Q1] 등록하지 않은 것의 줄입니다. compose 묶음 하나에 그 이름의 컨테이너 하나이고, same_repo_as는 같은 저장소로 등록한 프로젝트입니다.
    pub(crate) fn candidate(name: &str, same_repo_as: &[&str]) -> UnregisteredDeploy {
        UnregisteredDeploy {
            name: name.to_string(),
            compose: true,
            repo: None,
            repo_from_parent: false,
            repo_host: None,
            same_repo_as: same_repo_as.iter().map(|p| p.to_string()).collect(),
            unread: None,
            containers: vec![container(name)],
        }
    }

    #[test]
    fn the_carried_note_goes_once_at_the_end_of_the_evidence() {
        let mut plain = program_finding("program.outdated:demo-mac/node");
        plain.evidence = vec!["지난 증거".to_string()];
        let once = carry(plain.clone());
        assert_eq!(
            once.evidence,
            vec![
                "지난 증거",
                "이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다"
            ]
        );
        assert_eq!(carry(once.clone()), once);
        assert_eq!(
            Finding {
                evidence: plain.evidence.clone(),
                ..once
            },
            plain
        );
    }

    #[test]
    fn a_result_with_the_note_counts_as_carried() {
        let plain = program_finding("program.outdated:demo-mac/node");
        assert!(!is_carried(&plain));
        assert!(is_carried(&carry(plain.clone())));
        let mut more = carry(plain.clone());
        more.evidence.push("다음 증거".to_string());
        assert!(is_carried(&more));
        // 표시의 앞부분만 같은 줄은 표시가 아닙니다.
        let mut part = plain;
        part.evidence
            .push("이번 점검에서 확인하지 못해".to_string());
        assert!(!is_carried(&part));
    }

    // 항목 하나나 장비 하나를 지우면 그 장비의 것만 빠집니다. 다른 장비의 같은 이름은 남습니다.
    #[test]
    fn drop_item_and_drop_device_touch_only_the_named_device() {
        let mut report = report_with(&[("app", "vuln.package:app/npm/x@1.0.0", day(1))]);
        report.devices = vec![
            read_section("demo-mac", &["node", "git"]),
            read_section("demo-mini", &["node"]),
        ];
        report.plugins = vec![
            device_plugin_row("demo-mac", ItemKind::Tool, "demo"),
            device_plugin_row("demo-mini", ItemKind::Tool, "demo"),
        ];
        report.findings.extend([
            program_finding("program.outdated:demo-mac/node"),
            program_finding("program.outdated:demo-mac/git"),
            program_finding("program.outdated:demo-mini/node"),
            device_plugin_finding("demo-mac", ItemKind::Tool, "demo"),
            device_plugin_finding("demo-mini", ItemKind::Tool, "demo"),
        ]);
        // 구역마다 `<구역>: <줄>`입니다.
        let rows = |r: &Report| {
            r.devices
                .iter()
                .flat_map(|d| {
                    d.programs
                        .iter()
                        .map(move |p| format!("{}: {}", d.name, p.name))
                })
                .collect::<Vec<_>>()
        };
        // 플러그인 줄마다 `<장비>/<가리킴>`입니다.
        let plugin_rows = |r: &Report| {
            r.plugins
                .iter()
                .map(|p| format!("{}/{}", p.device, item_ref(p.kind, &p.name)))
                .collect::<Vec<_>>()
        };

        let kept = drop_item(report.clone(), "demo-mac", ItemKind::Program, "node");
        assert_eq!(rows(&kept), ["demo-mac: git", "demo-mini: node"]);
        assert_eq!(
            ids(&kept),
            [
                "vuln.package:app/npm/x@1.0.0",
                "program.outdated:demo-mac/git",
                "program.outdated:demo-mini/node",
                "plugin.missing:demo-mac/tool/demo",
                "plugin.missing:demo-mini/tool/demo"
            ]
        );
        assert_eq!(kept.plugins, report.plugins);
        // 줄이 하나도 남지 않아도 구역은 남습니다.
        let emptied = drop_item(report.clone(), "demo-mini", ItemKind::Program, "node");
        assert_eq!(emptied.devices.len(), 2);
        assert!(emptied.devices[1].programs.is_empty());
        let kept = drop_item(report.clone(), "demo-mac", ItemKind::Tool, "demo");
        assert_eq!(plugin_rows(&kept), ["demo-mini/tool/demo"]);
        assert_eq!(
            ids(&kept),
            [
                "vuln.package:app/npm/x@1.0.0",
                "program.outdated:demo-mac/node",
                "program.outdated:demo-mac/git",
                "program.outdated:demo-mini/node",
                "plugin.missing:demo-mini/tool/demo"
            ]
        );
        assert_eq!(kept.devices, report.devices);
        let kept = drop_device(report.clone(), "demo-mac");
        assert_eq!(rows(&kept), ["demo-mini: node"]);
        assert_eq!(plugin_rows(&kept), ["demo-mini/tool/demo"]);
        assert_eq!(
            ids(&kept),
            [
                "vuln.package:app/npm/x@1.0.0",
                "program.outdated:demo-mini/node",
                "plugin.missing:demo-mini/tool/demo"
            ]
        );
        assert_eq!(
            (kept.projects.clone(), kept.generated_at),
            (report.projects.clone(), report.generated_at)
        );
        // 없는 장비, 다른 장비, 없는 항목이면 그대로입니다.
        assert_eq!(drop_device(report.clone(), "demo-server"), report);
        assert_eq!(
            drop_item(report.clone(), "demo-server", ItemKind::Program, "node"),
            report
        );
        assert_eq!(
            drop_item(report.clone(), "demo-mac", ItemKind::Skill, "demo"),
            report
        );
    }

    // 한 서버에 이름이 같은 프로그램 항목과 프로젝트(demo-blog)가 있습니다. 프로그램 항목을 지워도 떠 있는 것의 결과와 줄은 남습니다.
    #[test]
    fn dropping_a_program_item_keeps_a_deploy_result_of_the_same_name() {
        let mut report = empty_report();
        let mut home = read_section("demo-home", &["demo-blog"]);
        home.deploy = Some(section(vec![linked("demo-blog")]));
        report.devices = vec![home];
        report.findings = vec![
            program_finding("program.outdated:demo-home/demo-blog"),
            deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog"),
        ];
        let left = drop_item(report, "demo-home", ItemKind::Program, "demo-blog");
        assert!(left.devices[0].programs.is_empty());
        assert_eq!(
            left.devices[0].deploy,
            Some(section(vec![linked("demo-blog")]))
        );
        assert_eq!(ids(&left), ["deploy.mismatch:demo-home/demo-blog"]);
    }

    // 실패한 올리기 결과의 이름도 지금의 program_of가 그대로 읽고, 항목을 지우면 그 결과도 빠집니다.
    #[test]
    fn program_of_reads_the_new_id() {
        let failed = "program.update-failed:demo-mini/claude";
        assert_eq!(program_of(failed), Some("claude"));
        assert_eq!(
            program_of(&format!("{UPDATE_FAILED}demo-mini/a/b")),
            Some("a/b")
        );
        assert!(!is_deploy(failed));
        let mut report = empty_report();
        report.devices = vec![read_section("demo-mini", &["claude"])];
        report.findings = vec![
            program_finding(failed),
            program_finding("program.outdated:demo-mini/claude"),
        ];
        let left = drop_item(report.clone(), "demo-mini", ItemKind::Program, "claude");
        assert!(ids(&left).is_empty(), "{:?}", ids(&left));
        let kept = drop_item(report.clone(), "demo-other", ItemKind::Program, "claude");
        assert_eq!(ids(&kept), [failed, "program.outdated:demo-mini/claude"]);
    }

    // 프로젝트를 지우면 구역의 deploy에서 그 이름의 줄과, project가 그 이름인 deploy.* 결과도 빠집니다. [Q1] 후보 줄은 남고 same_repo_as에서 그 이름만 빠집니다.
    #[test]
    fn drop_project_also_removes_its_deploy_row_results_and_candidate_names() {
        let mut report =
            report_with(&[("demo-blog", "vuln.package:demo-blog/npm/x@1.0.0", day(1))]);
        let mut home = read_section("demo-home", &[]);
        let mut deploy = section(vec![linked("demo-blog"), linked("demo-shop")]);
        deploy.unregistered = vec![candidate("demo-stack", &["demo-blog", "demo-shop"])];
        home.deploy = Some(deploy);
        report.devices = vec![home];
        report.findings.extend([
            deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog"),
            deploy_result("deploy.gone:demo-home/demo-shop", "demo-shop"),
        ]);
        let left = drop_project(report.clone(), "demo-blog");
        assert!(project_names(&left).is_empty());
        assert_eq!(ids(&left), ["deploy.gone:demo-home/demo-shop"]);
        let deploy = left.devices[0].deploy.as_ref().unwrap();
        let rows: Vec<&str> = deploy.projects.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(rows, ["demo-shop"]);
        assert_eq!(deploy.unregistered.len(), 1);
        assert_eq!(deploy.unregistered[0].same_repo_as, ["demo-shop"]);
        assert_eq!(left.generated_at, report.generated_at);
    }

    // 이전 보고서의 그 장비 구역에 deploy가 없으면, 읽지 못한 deploy 칸은 끝과 해 본 때만 이번 것이고
    // 읽은 때·두 수·두 목록은 지난 것이 없어 없음, 0, 빈 목록입니다. 이번 칸에 남은 값이 있어도 가져오지 않습니다.
    #[test]
    fn without_a_previous_deploy_an_unread_deploy_has_nothing_read() {
        let mut previous = empty_report();
        previous.devices = vec![read_section("demo-home", &["node"])];
        assert_eq!(previous.devices[0].deploy, None);
        let mut fresh = empty_report();
        let mut home = read_section("demo-home", &["node"]);
        let mut unread = section(vec![linked("demo-blog")]);
        unread.state = DeployState::NoDaemon;
        unread.unsorted = 2;
        unread.withheld = 1;
        unread.unregistered = vec![candidate("demo-stack", &[])];
        home.deploy = Some(unread.clone());
        fresh.devices = vec![home];
        let merged = merge_reports(Some(previous), fresh, &[], None);
        assert_eq!(merged.devices.len(), 1);
        assert_eq!(
            merged.devices[0].deploy,
            Some(DeploySection {
                state: DeployState::NoDaemon,
                tried_at: unread.tried_at,
                read_at: None,
                unsorted: 0,
                withheld: 0,
                projects: Vec::new(),
                unregistered: Vec::new(),
            })
        );
    }

    // 지난 deploy.* 결과는 떠 있는 것을 읽었으면 규칙(carried_deploy_findings)이, 읽지 못했으면 합치기(merge_reports)가 이어 갑니다.
    // 두 쪽은 같은 끝(읽었는가)을 서로 반대로 보므로, 어느 쪽이든 합친 보고서에 그 결과가 꼭 한 번 있습니다.
    // 지난 줄을 그대로 둔 줄(demo-blog)의 deploy.mismatch는 읽은 칸에서도 규칙이 이어 가는 결과입니다.
    #[test]
    fn a_past_deploy_result_is_carried_once_whether_the_deploy_was_read_or_not() {
        use crate::rules::deploy::carried_deploy_findings;
        use std::collections::BTreeMap;
        let past = deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog");
        let mut kept_row = linked("demo-blog");
        kept_row.last_seen_at = Some(day(1));
        let mut previous = empty_report();
        let mut last_home = read_section("demo-home", &[]);
        last_home.deploy = Some(section(vec![kept_row.clone()]));
        previous.devices = vec![last_home];
        previous.findings = vec![past.clone()];
        let mut unread = section(vec![]);
        unread.state = DeployState::NoDaemon;
        unread.read_at = None;
        for deploy in [section(vec![kept_row]), unread] {
            let last: Vec<&Finding> = previous.findings.iter().collect();
            let carried = carried_deploy_findings(&deploy, &last, &[], &BTreeMap::new(), &[]);
            let mut fresh = empty_report();
            let mut home = read_section("demo-home", &[]);
            home.deploy = Some(deploy.clone());
            fresh.devices = vec![home];
            fresh.findings = carried;
            let registered = ["demo-blog".to_string()];
            let merged = merge_reports(Some(previous.clone()), fresh, &registered, None);
            let count = merged.findings.iter().filter(|f| f.id == past.id).count();
            assert_eq!(count, 1, "{:?}", deploy.state);
        }
    }

    #[test]
    fn drop_device_removes_programs_the_time_and_program_findings_only() {
        let mut report = report_with(&[("a", "vuln.package:a/npm/x@1.0.0", day(1))]);
        report.generated_at = day(2);
        report.lookups = vec![lookup_status("osv", true)];
        report.devices = vec![DeviceSection {
            name: "old-mac".to_string(),
            ..section_with_programs(day(2))
        }];
        report
            .findings
            .push(program_finding("program.outdated:old-mac/node"));
        // extra는 플러그인 메뉴의 결과입니다.
        report
            .findings
            .push(extra(Scope::Personal, "plugin.dirty:tool"));

        let kept = drop_device(report.clone(), "old-mac");
        assert!(kept.devices.is_empty());
        // 프로그램 결과만 빠지고, 프로젝트의 결과와 플러그인 결과는 그대로입니다.
        let others: Vec<Finding> = report
            .findings
            .iter()
            .filter(|f| f.menu != Menu::Program)
            .cloned()
            .collect();
        assert_eq!(kept.findings, others);
        assert_eq!(
            ids(&kept),
            vec!["vuln.package:a/npm/x@1.0.0", "plugin.dirty:tool"]
        );
        // 프로젝트 줄이 남아 있으니 조회 기록도 그대로입니다. 시각도 그대로입니다.
        assert_eq!(kept.projects, report.projects);
        assert_eq!(kept.lookups, report.lookups);
        assert_eq!(kept.generated_at, report.generated_at);
    }

    #[test]
    fn lookups_are_cleared_only_when_nothing_is_left() {
        let mut report = empty_report();
        report.lookups = vec![lookup_status("npm", false)];
        report.devices = vec![
            read_section("demo-mac", &["node"]),
            read_section("demo-mini", &["node"]),
        ];
        report.findings = vec![
            program_finding("program.outdated:demo-mac/node"),
            program_finding("program.outdated:demo-mini/node"),
            Finding {
                menu: Menu::Project,
                ..extra(Scope::Personal, "lookup.failed:npm")
            },
        ];

        let one = drop_section(report.clone(), "demo-mac");
        assert_eq!(one.lookups, report.lookups);
        assert_eq!(
            ids(&one),
            ["program.outdated:demo-mini/node", "lookup.failed:npm"]
        );
        // 마지막 구역을 지우면 조회 기록과 조회 실패 결과도 뺍니다. drop_device도 같습니다.
        for last in [
            drop_section(one.clone(), "demo-mini"),
            drop_device(one.clone(), "demo-mini"),
        ] {
            assert!(
                last.lookups.is_empty() && last.findings.is_empty(),
                "{:?} {:?}",
                last.lookups,
                ids(&last)
            );
        }
        // 프로젝트 줄이나 다른 장비의 플러그인 줄이 남아 있으면 둡니다.
        let mut with_project = one.clone();
        with_project.projects.push(project_summary("app", now()));
        assert_eq!(
            drop_section(with_project, "demo-mini").lookups,
            report.lookups
        );
        let mut with_plugin = one.clone();
        with_plugin
            .plugins
            .push(device_plugin_row("demo-mac", ItemKind::Tool, "demo"));
        assert_eq!(
            drop_device(with_plugin, "demo-mini").lookups,
            report.lookups
        );
        // 항목 하나를 지우는 일은 마지막 줄을 지워도 조회 기록을 건드리지 않습니다.
        assert_eq!(
            drop_item(one, "demo-mini", ItemKind::Program, "node").lookups,
            report.lookups
        );
    }

    // 마지막 프로젝트를 지울 때도 같은 규칙입니다. 남겨 두면 그 구분에 새로 볼 것이 없어 다음 점검도 이 보고서를 그대로 두므로,
    // 조회 실패가 치워지지 않고 날마다 다시 알려집니다.
    #[test]
    fn dropping_the_last_project_clears_lookups_only_when_nothing_is_left() {
        let mut last = report_with(&[("demo-app", "vuln.package:demo-app/npm/x@1.0.0", day(1))]);
        last.lookups = vec![lookup_status("osv", false)];
        last.findings.push(Finding {
            menu: Menu::Project,
            ..extra(Scope::Personal, "lookup.failed:osv")
        });
        let left = drop_project(last.clone(), "demo-app");
        assert!(left.projects.is_empty());
        assert!(
            left.lookups.is_empty() && left.findings.is_empty(),
            "{:?} {:?}",
            left.lookups,
            ids(&left)
        );
        assert_eq!(left.generated_at, last.generated_at);

        // 다른 프로젝트나 장비 구역, 플러그인 줄이 하나라도 남아 있으면 둡니다.
        let mut with_project = last.clone();
        with_project
            .projects
            .push(project_summary("demo-shop", now()));
        let mut with_section = last.clone();
        with_section.devices = vec![read_section("demo-mac", &[])];
        let mut with_plugin = last.clone();
        with_plugin.plugins = vec![device_plugin_row("demo-mac", ItemKind::Tool, "demo")];
        for (what, report) in [
            ("프로젝트", with_project),
            ("장비 구역", with_section),
            ("플러그인", with_plugin),
        ] {
            let left = drop_project(report, "demo-app");
            assert_eq!(left.lookups, last.lookups, "{what}");
            assert_eq!(ids(&left), ["lookup.failed:osv"], "{what}");
        }
    }

    #[test]
    fn merge_keeps_check_times_of_unchecked_projects_and_takes_device_time_from_fresh() {
        let mut prev = report_with(&[
            ("a", "git.token-in-remote:a", day(1)),
            ("b", "git.token-in-remote:b", day(1)),
            // g는 지금 등록돼 있지 않은 프로젝트입니다.
            ("g", "git.token-in-remote:g", day(1)),
        ]);
        prev.devices = vec![section_with_programs(day(1))];
        let mut fresh = report_with(&[("a", "git.token-in-remote:a", day(3))]);
        fresh.devices = vec![section_with_programs(day(3))];
        let merged = merge_reports(Some(prev.clone()), fresh, &names(&["a", "b"]), None);
        assert_eq!(project_names(&merged), vec!["a", "b"]);
        assert_eq!(by_name(&merged, "a").checked_at, day(3));
        assert_eq!(by_name(&merged, "b").checked_at, day(1));
        assert_eq!(merged.devices, vec![section_with_programs(day(3))]);

        // 지울 프로젝트의 줄과 점검 시각도 함께 지웁니다.
        let kept = drop_unregistered(prev, &names(&["a"]));
        assert_eq!(project_names(&kept), vec!["a"]);
        assert_eq!(by_name(&kept, "a").checked_at, day(1));
        assert_eq!(kept.devices, vec![section_with_programs(day(1))]);
    }

    #[test]
    fn unchecked_registered_projects_carry_over_and_unregistered_ones_drop() {
        // 이전: a, b, c. 이번 점검: a 만. 등록: a, b
        let prev = report_with(&[
            ("a", "vuln.package:a/npm/x@1.0.0", day(1)),
            ("b", "vuln.package:b/npm/x@1.0.0", day(1)),
            ("c", "vuln.package:c/npm/x@1.0.0", day(1)),
        ]);
        let prev_copy = prev.clone();
        let fresh = report_with(&[("a", "vuln.package:a/npm/x@1.0.0", day(3))]);
        let merged = merge_reports(Some(prev), fresh, &["a".into(), "b".into()], None);
        assert_eq!(project_names(&merged), ["a", "b"]);
        assert!(
            merged
                .findings
                .iter()
                .all(|f| f.project.as_deref() != Some("c"))
        );
        assert!(
            merged
                .findings
                .iter()
                .any(|f| f.id == "vuln.package:b/npm/x@1.0.0")
        );
        assert_eq!(
            by_name(&merged, "b").checked_at,
            by_name(&prev_copy, "b").checked_at
        );
    }

    #[test]
    fn merge_does_not_carry_plugin_findings_that_share_a_project_name() {
        // 플러그인 결과도 project 칸에 이름이 있지만 프로젝트의 결과가 아니라서 이어 가지 않습니다.
        let mut prev = report_with(&[("b", "git.token-in-remote:b", day(1))]);
        prev.findings.push(
            Finding::new(
                "plugin.missing:b",
                Scope::Personal,
                Menu::Plugin,
                Severity::Medium,
                Category::Version,
                "플러그인",
                day(1),
            )
            .with_project("b"),
        );
        let fresh = report_with(&[("a", "git.token-in-remote:a", day(3))]);
        let merged = merge_reports(Some(prev), fresh, &names(&["a", "b"]), None);
        assert_eq!(
            ids(&merged),
            vec!["git.token-in-remote:a", "git.token-in-remote:b"]
        );
    }

    #[test]
    fn build_reports_drops_findings_of_other_scope_inside_a_project() {
        // 개인 프로젝트 안에 회사 범위 결과가 잘못 섞여 있어도 개인 보고서에는 넣지 않습니다.
        let mut pr = checked_project("p", Scope::Personal);
        pr.findings = vec![finding_in_scope(
            Scope::Company,
            "p",
            "git.token-in-remote:p",
            Severity::Low,
            day(1),
        )];
        let (personal, _) =
            build_reports(&[pr], &[], &[], &[], &UsedSources::default(), &[], now());
        assert!(personal.findings.is_empty());
    }

    #[test]
    fn personal_report_has_no_absolute_paths() {
        let mut pr = project_with_git("p", Scope::Personal);
        let folder = std::env::temp_dir().join("system-ops-demo-abs/p");
        pr.project.path = Some(folder.to_string_lossy().into_owned());
        pr.project.remote = Some("git@example.com:demo/p.git".to_string());
        let (personal, _) = build_reports(
            std::slice::from_ref(&pr),
            &[],
            &[],
            &[],
            &UsedSources::default(),
            &[],
            now(),
        );
        let json = serde_json::to_string(&personal).unwrap();
        assert!(!json.contains(folder.to_str().unwrap()), "{json}");
        // 등록 정보의 원격 주소도 넣지 않습니다. (원격은 git 요약의 가린 주소만 들어갑니다)
        assert!(!json.contains("example.com"), "{json}");
    }

    // 개인 장비의 줄에는 풀어 쓴 홈 폴더나 임시 폴더의 경로가 없고, ~로 줄인 경로는 있어도 됩니다.
    // 홈을 임시 폴더 아래에 두어, 줄이지 않은 경로가 남으면 임시 폴더의 글로도 잡힙니다.
    #[test]
    fn a_personal_device_row_has_no_expanded_home_or_temp_path_but_may_have_a_tilde() {
        use crate::reach::{DeviceAnswer, DeviceRead, Limiter, Place, ProgramOutcome, ProgramRead};
        let temp = std::env::temp_dir();
        let home = temp.join("system-ops-demo-home");
        let home = home.to_str().unwrap();
        let unknown = Install {
            kind: InstallKind::Unknown,
            detail: None,
        };
        let read = DeviceRead::Read(DeviceAnswer {
            os: "Darwin".to_string(),
            home: home.to_string(),
            real_home: "/opt/demo-home".to_string(),
            shell_path: ShellPath::Ok,
            limiter: Limiter::Perl,
            programs: vec![
                ProgramRead {
                    name: "demo-cli".to_string(),
                    outcome: ProgramOutcome::Version {
                        version: "1.0.0".to_string(),
                        place: Place {
                            file: format!("{home}/bin/demo-cli"),
                            real: Some(
                                "/opt/demo-home/.local/share/demo-cli/1.0.0/demo-cli".to_string(),
                            ),
                            install: unknown.clone(),
                            others: vec![OtherCopy {
                                file: format!("{home}/.npm-global/bin/demo-cli"),
                                real: None,
                                install: Install {
                                    kind: InstallKind::NpmGlobal,
                                    detail: None,
                                },
                            }],
                        },
                    },
                },
                ProgramRead {
                    name: "demo-tool".to_string(),
                    outcome: ProgramOutcome::Unread {
                        problem: ProgramProblem::NotExecutable,
                        exit_code: None,
                        place: Some(Place {
                            file: format!("{home}/tools/demo-tool"),
                            real: None,
                            install: unknown.clone(),
                            others: Vec::new(),
                        }),
                    },
                },
            ],
            deploy: None,
            uplog: None,
        });
        let (section, _, _) = crate::check::device_section("demo-mini", read, now());
        let (personal, _) = build_reports(
            &[],
            &[(section, Scope::Personal)],
            &[],
            &[],
            &UsedSources::default(),
            &[],
            now(),
        );
        assert_eq!(personal.devices.len(), 1);
        let json = serde_json::to_string(&personal).unwrap();
        for banned in [home, temp.to_str().unwrap(), "/opt/demo-home"] {
            assert!(!json.contains(banned), "{banned}: {json}");
        }
        for kept in [
            "\"~/bin/demo-cli\"",
            "\"~/.local/share/demo-cli/1.0.0/demo-cli\"",
            "\"~/.npm-global/bin/demo-cli\"",
            "\"~/tools/demo-tool\"",
        ] {
            assert!(json.contains(kept), "{kept}: {json}");
        }
    }

    fn plugin_status(name: &str, scope: Scope) -> PluginStatus {
        PluginStatus::empty(name, ItemKind::Tool, scope)
    }

    fn lookup_status(source: &str, ok: bool) -> LookupStatus {
        LookupStatus {
            source: source.to_string(),
            ok,
            error: if ok {
                None
            } else {
                Some("응답 오류 (500)".to_string())
            },
            at: now(),
            cached: false,
        }
    }

    // 프로젝트가 없는 결과입니다.
    fn extra(scope: Scope, id: &str) -> Finding {
        Finding::new(
            id,
            scope,
            Menu::Plugin,
            Severity::Medium,
            Category::Version,
            "프로젝트 없는 결과",
            now(),
        )
    }

    #[test]
    fn build_reports_splits_plugins_extra_findings_and_lookups_by_scope() {
        let plugins = [
            plugin_status("mine", Scope::Personal),
            plugin_status("ours", Scope::Company),
        ];
        let lookups = [
            lookup_status("osv", true),
            lookup_status("kev", false),
            lookup_status("packagist", true),
        ];
        // osv는 두 범위가, kev와 packagist는 회사 범위만 썼습니다.
        let mut used = UsedSources::default();
        used.add(Scope::Personal, "osv");
        used.add(Scope::Company, "osv");
        used.add(Scope::Company, "kev");
        used.add(Scope::Company, "packagist");
        let extras = [
            extra(Scope::Personal, "plugin.dirty:mine"),
            extra(Scope::Company, "plugin.dirty:ours"),
        ];
        let (personal, local) = build_reports(
            &[checked_project("p", Scope::Personal)],
            &[],
            &plugins,
            &lookups,
            &used,
            &extras,
            now(),
        );
        let plugin_names =
            |r: &Report| r.plugins.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(plugin_names(&personal), vec!["mine"]);
        assert_eq!(plugin_names(&local), vec!["ours"]);
        // 조회 기록은 그 출처를 쓴 범위의 보고서에만, 처음 기록한 순서대로 들어갑니다.
        assert_eq!(personal.lookups, vec![lookup_status("osv", true)]);
        assert_eq!(local.lookups, lookups.to_vec());
        // 프로젝트가 없는 결과는 범위에 따라 나뉩니다. 개인 보고서에는 개인 것만 있습니다.
        // 등급 순(medium이 low보다 앞)으로 정렬됩니다.
        assert_eq!(
            ids(&personal),
            vec!["plugin.dirty:mine", "git.token-in-remote:p"]
        );
        assert_eq!(ids(&local), vec!["plugin.dirty:ours"]);
    }

    #[test]
    fn all_private_project_in_a_scope_without_osv_has_no_security_doubt() {
        use crate::collect::lockfile::Ecosystem;
        use crate::verdict::SecurityVerdict;
        let private = |name: &str| Package {
            ecosystem: Ecosystem::Npm,
            name: name.to_string(),
            version: "1.0.0".to_string(),
            source: "package-lock.json".to_string(),
            private: true,
        };
        // 비공개 패키지만 있는 프로젝트입니다. 이 범위는 osv를 쓰지 않았으니 조회 기록도 없습니다.
        let mut pr = checked_project("p", Scope::Personal);
        pr.packages = vec![private("@corp/a"), private("@corp/b")];
        let (personal, _) =
            build_reports(&[pr], &[], &[], &[], &UsedSources::default(), &[], now());
        let project = &personal.projects[0];
        assert_eq!(
            project.packages,
            PackageCounts {
                total: 2,
                private: 2
            }
        );
        assert_eq!(project.verdict.security, SecurityVerdict::None);
        assert!(project.verdict.unverified_sources.is_empty());
    }

    // git 요약은 무엇을 읽었는지와 받아 온 때를 그대로 옮깁니다. 두 칸이 없는 글은 기본값으로 읽습니다.
    #[test]
    fn git_summary_carries_what_was_read_and_reads_text_without_it_as_the_folder() {
        let mut git = project_with_git("p", Scope::Personal).git.unwrap();
        git.from = ReadFrom::RemoteBase;
        git.fetched_at = Some(day(1));
        let summary = GitSummary::from(&git);
        assert_eq!(
            (summary.from, summary.fetched_at),
            (ReadFrom::RemoteBase, Some(day(1)))
        );
        let json = serde_json::to_value(&summary).unwrap();
        assert_eq!(json["from"], "remoteBase");
        assert_eq!(json["fetchedAt"], "2026-11-01T00:00:00Z");

        let without: GitSummary = serde_json::from_str(
            r#"{"branch":"main","head":null,"remotes":[],"lastCommitAt":null}"#,
        )
        .unwrap();
        assert_eq!((without.from, without.fetched_at), (ReadFrom::Folder, None));
    }

    #[test]
    fn project_summary_keeps_only_package_counts() {
        use crate::collect::lockfile::Ecosystem;
        let package = |name: &str, private: bool| Package {
            ecosystem: Ecosystem::Npm,
            name: name.to_string(),
            version: "1.0.0".to_string(),
            source: "package-lock.json".to_string(),
            private,
        };
        let mut pr = checked_project("p", Scope::Personal);
        pr.packages = vec![package("lodash", false), package("@corp/secret-ui", true)];
        let (personal, _) =
            build_reports(&[pr], &[], &[], &[], &UsedSources::default(), &[], now());
        assert_eq!(
            personal.projects[0].packages,
            PackageCounts {
                total: 2,
                private: 1
            }
        );
        // 이름 목록은 보고서에 없습니다.
        let json = serde_json::to_string(&personal).unwrap();
        assert!(!json.contains("lodash") && !json.contains("secret-ui"));
        assert!(
            json.contains(r#""packages":{"total":2,"private":1}"#),
            "{json}"
        );
    }

    #[test]
    fn build_reports_puts_a_verdict_on_each_project() {
        use crate::collect::manifest::{Runtime, RuntimeRef};
        use crate::verdict::{SecurityVerdict, UpgradeVerdict};
        // 버전이 고정된 런타임(.nvmrc)이 있는데 endoflife 조회가 실패한 프로젝트입니다.
        let mut pr = checked_project("p", Scope::Personal);
        pr.stack.runtimes.push(RuntimeRef {
            runtime: Runtime::Node,
            version: "22".to_string(),
            source: ".nvmrc".to_string(),
        });
        let lookups = [
            lookup_status("endoflife", false),
            lookup_status("osv", true),
        ];
        let mut used = UsedSources::default();
        used.add(Scope::Personal, "endoflife");
        used.add(Scope::Personal, "osv");
        let (personal, _) = build_reports(
            std::slice::from_ref(&pr),
            &[],
            &[],
            &lookups,
            &used,
            &[],
            now(),
        );
        let verdict = &personal.projects[0].verdict;
        assert_eq!(verdict.upgrade, UpgradeVerdict::Unverified);
        assert_eq!(verdict.security, SecurityVerdict::None);
        assert_eq!(verdict.unverified_sources, vec!["endoflife"]);

        // 프로젝트의 finding이 판정에 쓰입니다.
        pr.findings.push(finding(
            "p",
            "runtime.eol:p/nodejs-18",
            Severity::High,
            day(1),
        ));
        let (personal, _) = build_reports(&[pr], &[], &[], &lookups, &used, &[], now());
        assert_eq!(personal.projects[0].verdict.upgrade, UpgradeVerdict::Eol);
        let json = serde_json::to_value(&personal.projects[0]).unwrap();
        assert_eq!(json["verdict"]["upgrade"], "eol");
    }

    #[test]
    fn reports_have_no_group_keys() {
        let (report, _) = build_reports(
            &[checked_project("p", Scope::Personal)],
            &[],
            &[],
            &[],
            &UsedSources::default(),
            &[],
            now(),
        );
        let json = serde_json::to_value(&report).unwrap();
        for key in ["checkedGroups", "groupCheckedAt"] {
            assert!(json.get(key).is_none(), "{key}: {json}");
        }
        assert!(
            json["projects"][0].get("group").is_none()
                && json["projects"][0].get("relPath").is_none()
        );
        assert!(json["findings"][0].get("group").is_none());
        assert_eq!(json["schemaVersion"], 7);
        assert_eq!(SCHEMA_VERSION, 7);
    }

    #[test]
    fn an_older_schema_report_reads_as_missing() {
        // 판 3 보고서입니다. 그룹 칸이 있고 프로젝트 줄에 점검 시각이 없습니다.
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(reports_dir(dir.path())).unwrap();
        let v3 = r#"{"schemaVersion":3,"file":"personal","generatedAt":"2026-11-02T00:00:00Z",
            "checkedGroups":["g"],"groupCheckedAt":{"g":"2026-11-02T00:00:00Z"},
            "projects":[{"group":"g","scope":"personal","name":"x","relPath":"x",
              "kind":"internal","isGit":false,
              "stack":{"runtimes":[],"frameworks":[],"lockfiles":[]},"git":null}],
            "programs":[],"findings":[]}"#;
        for file in [ReportFile::Personal, ReportFile::Local] {
            // to_value(file)은 따옴표까지 든 JSON 글("local" 등)입니다.
            let name = serde_json::to_value(file).unwrap();
            let text = v3.replace(r#""file":"personal""#, &format!(r#""file":{name}"#));
            std::fs::write(report_path(dir.path(), file), text).unwrap();
            assert_eq!(read_report(dir.path(), file).unwrap(), None, "{file:?}");
        }
        // 판이 맞으면 그대로 읽힙니다. 판이 맞는데 모양이 틀리면 오류입니다.
        let current = report_with_project("x");
        write_report(dir.path(), &current).unwrap();
        assert_eq!(
            read_report(dir.path(), ReportFile::Personal).unwrap(),
            Some(current)
        );
        std::fs::write(
            report_path(dir.path(), ReportFile::Personal),
            r#"{"schemaVersion":7,"file":"personal"}"#,
        )
        .unwrap();
        assert!(read_report(dir.path(), ReportFile::Personal).is_err());
    }

    // 판 6 보고서는 모양이 맞아도 없는 것으로 읽습니다. 두 파일 모두 같습니다.
    #[test]
    fn a_version_6_report_reads_as_missing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(reports_dir(dir.path())).unwrap();
        let v6 = r#"{"schemaVersion":6,"file":"personal","generatedAt":"2026-12-01T00:00:00Z",
            "projects":[],"programs":[{"name":"git","version":"2.50.1","latest":null,"status":"unknown"}],
            "findings":[],"plugins":[],"lookups":[],"deviceCheckedAt":"2026-12-01T00:00:00Z"}"#;
        for file in [ReportFile::Personal, ReportFile::Local] {
            // to_value(file)은 따옴표까지 든 JSON 글("local" 등)입니다.
            let name = serde_json::to_value(file).unwrap();
            let text = v6.replace(r#""file":"personal""#, &format!(r#""file":{name}"#));
            std::fs::write(report_path(dir.path(), file), text).unwrap();
            assert_eq!(read_report(dir.path(), file).unwrap(), None, "{file:?}");
        }
    }

    // 예전 실행 파일이 쓴 판 7 보고서에는 맨 위에 칸 넷(server, github, autoUpdates, snapshotAt)이 더 있습니다.
    // 네 칸에 값이 들어 있든 비어 있든 보고서는 그대로 읽히고, 다시 쓴 파일에는 나머지 여덟 칸만 처음 값 그대로 있습니다.
    #[test]
    fn a_version_7_report_with_the_four_old_top_level_keys_reads_and_is_rewritten_without_them() {
        // 나머지 여덟 칸입니다. 프로젝트 한 줄, 장비 구역 하나(프로그램 한 줄), 결과 하나, 조회 기록 하나가 있습니다.
        let kept = r#""schemaVersion":7,"file":"personal","generatedAt":"2026-11-02T00:00:00Z",
            "projects":[{"scope":"personal","name":"demo-app","kind":"service","isGit":true,
              "stack":{"runtimes":[],"frameworks":[],"lockfiles":["package-lock.json"]},
              "git":{"branch":"main","head":"abc123","remotes":[],"lastCommitAt":"2026-11-01T00:00:00Z","from":"folder","fetchedAt":null},
              "packages":{"total":3,"private":1},
              "verdict":{"upgrade":"latest","security":"none","unverifiedSources":[]},
              "checkedAt":"2026-11-02T00:00:00Z","skipped":null}],
            "devices":[{"name":"demo-home","state":"read","reason":null,"triedAt":"2026-11-02T00:00:00Z","checkedAt":"2026-11-02T00:00:00Z","shellPath":null,
              "programs":[{"name":"node","status":"major","problem":null,"version":"22.1.0","latest":"24.0.0","readAt":null,"file":null,"real":null,"install":null,"others":[]}]}],
            "findings":[{"id":"program.outdated:demo-home/node","scope":"personal","menu":"program",
              "severity":"medium","category":"version","project":null,"host":"demo-home",
              "title":"프로그램이 뒤처짐 (안내)","detail":"","evidence":[],"suggestion":null,
              "firstSeen":"2026-11-02T00:00:00Z","lastSeen":"2026-11-02T00:00:00Z"}],
            "plugins":[],
            "lookups":[{"source":"endoflife","ok":true,"error":null,"at":"2026-11-02T00:00:00Z","cached":false}]"#;
        // 네 칸에 값이 든 꼴입니다.
        let filled = r#""server":{"os":{"apt":{"total":4,"security":1},"rebootRequired":false,
                "listens":[{"addr":"0.0.0.0","port":443,"public":true}],"disk":{"usedPercent":41},
                "mem":{"totalMb":7900,"availableMb":5200},"uptimeDays":12,"serverNames":["demo.example"],"unknown":[]},
              "containers":[{"name":"demo-app-web","image":"demo/app:1","state":"running","health":"healthy","restarts":0,"composeProject":"demo-app"}],
              "pm2":[{"name":"demo-bot","status":"online"}],
              "cli":[{"name":"node","status":"major","problem":null,"version":"22.1.0","latest":"24.0.0","readAt":null,"file":null,"real":null,"install":null,"others":[]}],
              "unknown":["nginx"],
              "links":[{"project":"demo-app","repos":["code/demo-app"],"containers":["demo-app-web"],"domains":["demo.example"]}]},
            "github":{"repos":[{"name":"demo-app","fullName":"demo/demo-app","defaultBranch":"main","archived":false,"fork":false,"private":true,
              "lastRun":{"conclusion":"success","status":"completed","workflow":"ci","at":"2026-11-01T00:00:00Z"}}]},
            "autoUpdates":[{"name":"claude","before":"2.1.0","latest":"2.1.1","after":"2.1.1","ran":true,"ok":true,"error":null}],
            "snapshotAt":"2026-11-01T12:00:00Z""#;
        // 네 칸이 빈 꼴입니다. (값이 없을 때 적히던 꼴)
        let empty = r#""server":null,"github":null,"autoUpdates":[],"snapshotAt":null"#;
        let expected: serde_json::Value = serde_json::from_str(&format!("{{{kept}}}")).unwrap();

        for (shape, old) in [("값이 든 꼴", filled), ("빈 꼴", empty)] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(reports_dir(dir.path())).unwrap();
            let path = report_path(dir.path(), ReportFile::Personal);
            std::fs::write(&path, format!("{{{kept},{old}}}")).unwrap();

            let report = read_report(dir.path(), ReportFile::Personal)
                .unwrap()
                .unwrap_or_else(|| panic!("{shape}: 판 7 보고서는 읽혀야 합니다"));
            write_report(dir.path(), &report).unwrap();
            let rewritten: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(rewritten, expected, "{shape}");
        }
    }

    // 설계의 본보기(7.7절)에서 `"deploy":` 뒤에 오는 묶음입니다. 객체 안에 배열과 null이 있는, 7단계가 구역에 쓸 진짜 꼴입니다.
    // 커밋 두 자리(<commit>)에는 같은 글자를 되풀이한 40자를 넣습니다. (긴 16진을 손으로 적지 않으려는 것입니다)
    pub(crate) fn deploy_example() -> String {
        let text = r#"{
    "state": "read",
    "triedAt": "2026-12-12T01:00:13Z",
    "readAt": "2026-12-12T01:00:13Z",
    "unsorted": 1,
    "withheld": 0,
    "projects": [
      { "name": "demo-blog",
        "linkedBy": "source-label",
        "lastSeenAt": "2026-12-12T01:00:13Z",
        "commit": { "value": "<commit>", "source": "image-label", "partial": false },
        "compare": { "result": "behind", "reason": null, "base": "main", "baseCommit": "a1b2c3d", "behind": 3, "ahead": 0 },
        "folders": [ { "path": "~/dev/demo-blog", "branch": "main" } ],
        "containers": [
          { "name": "demo-blog-web-1", "service": "web", "image": "ghcr.io/demo/demo-blog:latest",
            "status": "running", "health": "healthy", "restarts": 0, "exitCode": 0,
            "commit": "<commit>" } ] },
      { "name": "demo-wiki",
        "linkedBy": null,
        "lastSeenAt": null,
        "commit": { "value": null, "source": "unknown", "partial": false },
        "compare": { "result": "unknown", "reason": "no-commit", "base": null, "baseCommit": null, "behind": null, "ahead": null },
        "folders": [],
        "containers": [] }
    ],
    "unregistered": [
      { "name": "demo-cache", "compose": true,
        "repo": null, "repoFromParent": false, "repoHost": null, "sameRepoAs": [],
        "unread": "timeout",
        "containers": [
          { "name": "demo-cache-redis-1", "service": "redis", "image": "redis:7",
            "status": "running", "health": "none", "restarts": 0, "exitCode": 0, "commit": null } ] },
      { "name": "demo-shop", "compose": true,
        "repo": "demo/demo-shop", "repoFromParent": false, "repoHost": "github.com", "sameRepoAs": [],
        "unread": null,
        "containers": [
          { "name": "demo-shop-app-1", "service": "app", "image": "ghcr.io/demo/demo-shop:latest",
            "status": "running", "health": "none", "restarts": 0, "exitCode": 0, "commit": null } ] }
    ]
  }"#;
        text.replace("<commit>", &"a".repeat(40))
    }

    // 떠 있는 것(deploy)이 든 개인 보고서를 읽고 다시 쓰는 꼴입니다. 구역에는 이 실행 파일이 모르는 키 하나(later)가 있고,
    // 결과에는 이름이 `deploy.`으로 시작하는 줄이 있습니다. 그 줄의 낱말(menu의 program, category의 deploy)은 지금도 아는 낱말입니다.
    // 보고서는 그대로 읽히고, 다시 쓴 파일에서는 모르는 키만 빠지며 deploy 칸과 결과 줄은 처음 값 그대로 남습니다.
    #[test]
    fn a_report_with_an_unknown_section_key_and_a_deploy_finding_reads_and_drops_only_the_key() {
        // 이 실행 파일이 모르는 구역의 키입니다. 다시 쓴 파일에서 빠지는 것은 이 키뿐입니다.
        let unknown = ["later"];
        let id = "deploy.mismatch:demo-server/demo-blog";
        let shape = r#"{"schemaVersion":7,"file":"personal","generatedAt":"2026-12-12T01:00:13Z",
            "projects":[],
            "devices":[{"name":"demo-server","state":"read","reason":null,
              "triedAt":"2026-12-12T01:00:13Z","checkedAt":"2026-12-12T01:00:13Z","shellPath":"ok",
              "programs":[],
              "deploy":<deploy>,
              "later":<later>}],
            "findings":[{"id":"deploy.mismatch:demo-server/demo-blog","scope":"personal","menu":"program",
              "severity":"medium","category":"deploy","project":"demo-blog","host":"demo-server",
              "title":"떠 있는 것이 기준 가지보다 뒤처짐","detail":"",
              "evidence":["반영된 커밋: aaaaaaa (이미지 라벨)","기준 가지: main a1b2c3d","뒤처진 커밋: 3"],
              "suggestion":"기준 가지의 새 커밋을 서버에 반영했는지 확인하세요",
              "firstSeen":"2026-12-12T01:00:13Z","lastSeen":"2026-12-12T01:00:13Z"}],
            "plugins":[],"lookups":[]}"#;
        // later는 어느 단계도 쓰지 않을 이름입니다. 값은 이 실행 파일이 모르는 낱말이 든 묶음입니다.
        let later = r#"{"state":"brand-new","rows":[{"kind":"brand-new"}]}"#;
        let text = shape.replace("<deploy>", &deploy_example());
        let text = text.replace("<later>", later);

        // 바라는 값은 쓴 글에서 모르는 키만 뺀 것입니다. 쓴 글의 구역에 그 키가 정말 있었는지를 여기서 함께 봅니다.
        let mut expected: serde_json::Value = serde_json::from_str(&text).unwrap();
        for key in unknown {
            let section = expected["devices"][0].as_object_mut().unwrap();
            assert!(section.remove(key).is_some(), "{key}");
        }

        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(reports_dir(dir.path())).unwrap();
        let path = report_path(dir.path(), ReportFile::Personal);
        std::fs::write(&path, &text).unwrap();

        let report = read_report(dir.path(), ReportFile::Personal)
            .unwrap()
            .expect("모르는 키가 든 판 7 보고서는 읽혀야 합니다");
        assert_eq!(report.devices[0].name, "demo-server");
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].id, id);
        assert_eq!(report.findings[0].menu, Menu::Program);
        assert_eq!(report.findings[0].category, Category::Deploy);

        write_report(dir.path(), &report).unwrap();
        let rewritten: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(rewritten, expected);
        for key in unknown {
            assert!(rewritten["devices"][0].get(key).is_none(), "{key}");
        }
        assert_eq!(rewritten["findings"][0]["id"], id);
    }

    #[test]
    fn merge_takes_plugins_lookups_and_projectless_findings_from_fresh_only() {
        let mut prev = report_with(&[("a", "git.token-in-remote:a", day(1))]);
        prev.plugins = vec![plugin_status("old-plugin", Scope::Personal)];
        prev.lookups = vec![lookup_status("osv", false)];
        let mut stale = extra(Scope::Personal, "lookup.failed:osv");
        stale.first_seen = day(1);
        prev.findings.push(stale);

        let mut fresh = report_with(&[("a", "git.token-in-remote:a", day(3))]);
        fresh.plugins = vec![plugin_status("new-plugin", Scope::Personal)];
        fresh.lookups = vec![lookup_status("osv", true)];
        let merged = merge_reports(Some(prev), fresh, &names(&["a"]), None);
        assert_eq!(merged.plugins.len(), 1);
        assert_eq!(merged.plugins[0].name, "new-plugin");
        assert_eq!(merged.lookups, vec![lookup_status("osv", true)]);
        // 이전 조회 실패 결과는 이번에 나오지 않았으니 사라집니다.
        assert!(merged.findings.iter().all(|f| f.id != "lookup.failed:osv"));
    }

    #[test]
    fn merge_keeps_first_seen_and_unchecked_projects() {
        let prev = report_with(&[
            ("a", "git.token-in-remote:a", day(1)),
            ("b", "git.token-in-remote:b", day(1)),
        ]);
        let fresh = report_with(&[("a", "git.token-in-remote:a", day(3))]);
        let merged = merge_reports(Some(prev), fresh, &names(&["a", "b"]), None);
        let a = merged
            .findings
            .iter()
            .find(|f| f.id == "git.token-in-remote:a")
            .unwrap();
        assert_eq!((a.first_seen, a.last_seen), (day(1), day(3)));
        assert!(
            merged
                .findings
                .iter()
                .any(|f| f.id == "git.token-in-remote:b")
        );
        assert_eq!(project_names(&merged), vec!["a", "b"]);
    }

    #[test]
    fn merge_drops_the_old_results_of_a_project_checked_again() {
        // 이번에 점검한 프로젝트의 지난 결과는 이어 가지 않습니다. (이번에 나오지 않았으면 고친 것입니다)
        let prev = report_with(&[
            ("a", "git.token-in-remote:a", day(1)),
            ("a", "vuln.package:a/npm/x@1.0.0", day(1)),
        ]);
        let fresh = report_with(&[("a", "git.token-in-remote:a", day(3))]);
        let merged = merge_reports(Some(prev), fresh, &names(&["a"]), None);
        assert_eq!(ids(&merged), vec!["git.token-in-remote:a"]);
    }

    #[test]
    fn merge_drops_projects_no_longer_registered_in_scope() {
        // g는 예전에 개인 프로젝트였지만, 지금은 이 구분으로 등록돼 있지 않습니다(회사로 바꿨거나 지웠음).
        let prev = report_with(&[
            ("a", "git.token-in-remote:a", day(1)),
            ("g", "git.token-in-remote:g", day(1)),
        ]);
        let fresh = report_with(&[("a", "git.token-in-remote:a", day(3))]);
        let merged = merge_reports(Some(prev), fresh, &names(&["a"]), None);
        assert!(merged.projects.iter().all(|p| p.name != "g"));
        assert!(
            merged
                .findings
                .iter()
                .all(|f| f.project.as_deref() != Some("g"))
        );
        assert_eq!(project_names(&merged), vec!["a"]);
    }

    #[test]
    fn merge_ignores_previous_of_other_file_or_scope() {
        let registered = names(&["a", "b"]);
        // 다른 종류의 보고서(local)는 통째로 무시합니다.
        let mut other_file = report_with(&[("b", "git.token-in-remote:b", day(1))]);
        other_file.file = ReportFile::Local;
        let fresh = report_with(&[("a", "git.token-in-remote:a", day(3))]);
        let merged = merge_reports(Some(other_file), fresh, &registered, None);
        assert_eq!(merged.findings.len(), 1);

        // 같은 파일이어도 범위가 다른 항목은 가져오지 않습니다.
        let mut prev = report_with(&[("b", "git.token-in-remote:b", day(1))]);
        prev.findings[0].scope = Scope::Company;
        prev.projects[0].scope = Scope::Company;
        let fresh = report_with(&[("a", "git.token-in-remote:a", day(3))]);
        let merged = merge_reports(Some(prev), fresh, &registered, None);
        assert_eq!(merged.findings.len(), 1);
        assert_eq!(project_names(&merged), vec!["a"]);
    }

    #[test]
    fn drop_unregistered_keeps_the_rest_as_is() {
        let mut prev = report_with(&[
            ("a", "git.token-in-remote:a", day(1)),
            ("g", "git.token-in-remote:g", day(1)),
        ]);
        prev.generated_at = day(2);
        prev.findings
            .push(extra(Scope::Personal, "plugin.dirty:tool"));
        let kept = drop_unregistered(prev.clone(), &names(&["a"]));
        assert_eq!(project_names(&kept), vec!["a"]);
        // 프로젝트가 없는 결과는 그대로 둡니다.
        assert_eq!(
            ids(&kept),
            vec!["git.token-in-remote:a", "plugin.dirty:tool"]
        );
        assert_eq!(kept.generated_at, day(2));
        // 지울 것이 없으면 처음과 똑같습니다.
        assert_eq!(drop_unregistered(prev.clone(), &names(&["a", "g"])), prev);
    }

    #[test]
    fn write_then_read_roundtrip_keeps_korean_names() {
        let d = tempfile::tempdir().unwrap();
        let r = report_with_project("무제 폴더");
        let path = write_report(d.path(), &r).unwrap();
        assert!(path.ends_with("reports/personal.json"));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(
            read_report(d.path(), ReportFile::Personal).unwrap(),
            Some(r)
        );
        assert_eq!(read_report(d.path(), ReportFile::Local).unwrap(), None);
    }

    #[test]
    fn write_report_is_atomic() {
        let d = tempfile::tempdir().unwrap();
        let first = report_with_project("처음");
        write_report(d.path(), &first).unwrap();
        // 임시 파일이 남지 않습니다.
        let names = |dir: &Path| -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        assert_eq!(names(&d.path().join("reports")), vec!["personal.json"]);

        // 한쪽이 계속 새로 쓰는 동안 다른 쪽이 읽어도 항상 온전한 보고서만 읽힙니다.
        let big = report_with_project(&"긴 이름 ".repeat(20_000));
        let dir = d.path().to_path_buf();
        let reader_dir = dir.clone();
        let reader = std::thread::spawn(move || {
            for _ in 0..200 {
                let read = read_report(&reader_dir, ReportFile::Personal)
                    .expect("읽는 도중 보고서가 깨져 보였습니다");
                assert!(read.is_some());
            }
        });
        for i in 0..40 {
            let r = if i % 2 == 0 { &big } else { &first };
            write_report(&dir, r).unwrap();
        }
        reader.join().unwrap();
        assert_eq!(names(&dir.join("reports")), vec!["personal.json"]);
        let mode = std::fs::metadata(dir.join("reports/personal.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    // 새로 쓰는 보고서에는 issueRefs 칸이 없고, 그 칸이 든 옛 파일은 그대로 읽힙니다.
    #[test]
    fn old_report_with_issue_refs_still_reads_and_new_reports_have_no_such_key() {
        let report = empty_report();
        let mut json = serde_json::to_value(&report).unwrap();
        assert!(json.get("issueRefs").is_none(), "{json}");
        json["issueRefs"] =
            serde_json::json!({ "a": { "identifier": "DEMO-1", "url": "https://example.com/1" } });
        let back: Report = serde_json::from_value(json).unwrap();
        assert_eq!(back, report);
    }

    // 새로 쓰는 보고서에는 groupTrackers 칸이 없고, 그 칸이 든 옛 파일은 그대로 읽힙니다.
    #[test]
    fn old_report_with_group_trackers_still_reads_and_new_reports_have_no_such_key() {
        let report = empty_report();
        let mut json = serde_json::to_value(&report).unwrap();
        assert!(json.get("groupTrackers").is_none(), "{json}");
        json["groupTrackers"] = serde_json::json!({ "p": "linear" });
        let back: Report = serde_json::from_value(json).unwrap();
        assert_eq!(back, report);
    }

    #[test]
    fn fix_survives_merge_and_is_dropped_with_its_finding() {
        let fix = crate::model::Fix {
            ecosystem: crate::collect::lockfile::Ecosystem::Npm,
            package: "lodash".into(),
            version: "4.17.20".into(),
            source: "package-lock.json".into(),
            fixed: Some("4.17.21".into()),
            partial: false,
            malicious: false,
            ids: vec!["GHSA-aaaa".into()],
            more_ids: 0,
            size: Some(crate::model::FixSize::Patch),
        };
        let mut prev = report_with(&[
            ("a", "runtime.eol:a/node", day(1)),
            ("b", "vuln.package:b/npm/lodash@4.17.20", day(1)),
        ]);
        prev.findings[1] = prev.findings[1].clone().with_fix(fix.clone());
        // b를 점검하지 않은 점검입니다. b의 결과는 지난 보고서에서 넘겨받습니다.
        let merged = merge_reports(
            Some(prev.clone()),
            report_with(&[("a", "runtime.eol:a/node", day(2))]),
            &names(&["a", "b"]),
            None,
        );
        assert_eq!(
            merged
                .findings
                .iter()
                .filter_map(|f| f.fix.as_ref())
                .collect::<Vec<_>>(),
            [&fix]
        );
        for gone in [
            drop_project(prev.clone(), "b"),
            drop_unregistered(prev.clone(), &names(&["a"])),
        ] {
            assert_eq!(ids(&gone), ["runtime.eol:a/node"]);
            assert!(!serde_json::to_string(&gone).unwrap().contains("\"fix\""));
        }
    }
}
