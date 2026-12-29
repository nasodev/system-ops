// `check` 명령의 점검 흐름입니다. 단계마다 함수 하나씩이고, 순서는 이렇습니다.
// 수집(collect) → 장비(device) → 조립(assemble) → 조회·플러그인(lookups) → 규칙(rules) → 보고서 쓰기
// CLI와 화면 서버가 같은 `run_check`를 부릅니다. 이 함수는 아무것도 출력하지 않고,
// 경고는 결과(`CheckOutcome.warnings`)에 모아서 돌려줍니다.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use crate::agent::did;
use crate::collect::base::{
    BaseRead, BaseUnreadable, has_folder, project_remotes, read_copy, resolve_base,
};
use crate::collect::device::{ProgramStatus, ProgramVersion};
use crate::collect::git::{GitInfo, ReadFrom, classify_remote, collect_git};
use crate::collect::lockfile::{
    Ecosystem, Package, PackageKey, home_registry_scopes, parse_lockfiles,
};
use crate::collect::manifest::{StackInfo, detect_stack};
use crate::collect::source::{Source, TreeSource};
use crate::config::{Config, DeviceEntry, ItemKind, KeptDevice, ProjectConfig, Way};
use crate::copy::reason::Reason;
use crate::copy::status::Seen;
use crate::deploy::assemble::{DeployInput, assemble};
use crate::deploy::compare::compare;
use crate::deploy::guard::{Guard, build_guard};
use crate::devices::{guard_only_projects, linkable_projects};
use crate::evaluate::{ProjectContext, evaluate_project};
use crate::exec::{self, ExecError};
use crate::flock::Flock;
use crate::folder::{FolderRemote, RemotePick, pick_remote};
use crate::lookup::endoflife::{Cycle, endoflife_product, fetch_cycles};
use crate::lookup::osv::{VulnGroup, ask_vulns, lookup_vulns};
use crate::lookup::priority::{fetch_epss, fetch_kev};
use crate::lookup::registry::{npm_latest, packagist_latest, pypi_latest, registry_source};
use crate::lookup::{ENDOFLIFE, EPSS, GITHUB, GITHUB_TOKEN, KEV, NPM, OSV};
use crate::model::{Category, Finding, Menu, Scope, Severity};
use crate::net::cache::Cache;
use crate::net::http::Http;
use crate::net::token::{self, TokenFile};
use crate::net::{LookupStatus, Net, UsedSources};
use crate::opinion::lands_on_company_server;
use crate::paths;
use crate::plugins::PluginStatus;
use crate::plugins::claude::{check_claude_items, claude_dir};
use crate::plugins::skill::check_skill_items;
use crate::plugins::tool::{REMOTE_DEADLINE_SKIPPED, RemoteGate, check_tool};
use crate::reach::deploy::DeployRead;
use crate::reach::uplog::LogRead;
use crate::reach::{
    DeviceAnswer, DeviceAsks, DeviceRead, Edge, Limiter, Place, ProgramAsk, ProgramOutcome, Target,
    read_device,
};
use crate::repo_ref::same_repository;
use crate::report::{
    BaseCommit, BotRecord, DeploySection, DeployState, DeviceSection, DeviceState, OtherCopy,
    ProgramProblem, ProjectResult, Report, ReportFile, ShellPath, SkipReason, bot_log,
    build_reports, drop_device, drop_item, drop_project, is_deploy, keep_devices, merge_reports,
    read_report, write_report,
};
use crate::rules::deploy::{TokenFolder, carried_deploy_findings, deploy_findings};
use crate::rules::framework::{framework_ecosystem, framework_findings};
use crate::rules::plugin::plugin_findings;
use crate::rules::program::{
    ProgramHost, ProgramSource, ProgramSources, ProgramVulns, fill_ended_and_ahead,
    fill_program_latest, fill_program_status, fill_vuln_missed, program_findings,
    program_vuln_findings, refetch_ahead, update_failed_findings, vuln_key,
};
use crate::rules::runtime::{is_pinned_source, runtime_findings};
use crate::rules::vuln::vuln_findings;
use crate::update::able::updatable;
use crate::update::log::log_section;

// 점검 전체에 거는 시간 제한의 기본값입니다. 이 시간이 지나면 남은 네트워크 요청은 건너뜁니다.
const DEFAULT_DEADLINE: Duration = Duration::from_secs(10 * 60);

// 사람 없이 도는 점검의 조회 시한입니다.
pub const UNATTENDED_DEADLINE: Duration = Duration::from_secs(180);

// 봇이 한 일의 기록 파일을 읽을 수 없을 때 한 번 남기는 경고입니다.
const BOT_LOG_UNREAD: &str = "경고: 봇이 한 일의 기록을 읽지 못했습니다";

// 장비 점검을 켰는데 이 장비를 등록하지 않았을 때 한 번 남기는 경고입니다. 이 장비를 자동으로 등록하지 않습니다.
// undecided는 장비가 정해지지 않은 항목(item_device가 None)의 수입니다. 그런 항목이 있으면 몇 개를 점검하지 않는지 알리고,
// 없으면 이 장비의 프로그램 점검을 건너뛴다고 알립니다. 어느 쪽이든 사용자가 이 장비를 등록하면 풀립니다.
// 장비가 등록돼 있는데 표시만 없는 경우도 있어, 표시하는 명령도 함께 알립니다.
pub fn no_this_device_warning(undecided: usize) -> String {
    let fix = "`system-ops device add <이름> --kind <pc|server> --scope <personal|company> --this`로 등록하거나, 이미 등록한 장비면 `system-ops device this <이름>`으로 정하세요";
    if undecided == 0 {
        format!("경고: 이 장비를 등록하지 않아 이 장비의 프로그램 점검을 건너뜁니다. {fix}")
    } else {
        format!(
            "경고: 장비가 정해지지 않은 항목 {undecided}개는 점검하지 않습니다. 이 장비를 등록하면 그 장비의 것이 됩니다. {fix}"
        )
    }
}

// check의 옵션입니다.
pub struct CheckOptions {
    // 점검할 프로젝트 이름입니다. 비어 있으면 모든 프로젝트를 점검합니다.
    pub projects: Vec<String>,
    // true면 네트워크를 쓰지 않습니다 (캐시만 쓰고, git ls-remote도 다른 장비 읽기도 하지 않습니다)
    pub offline: bool,
    // 점검 전체의 시간 제한입니다. 지나면 남은 네트워크 요청을 건너뜁니다.
    pub deadline: Duration,
    // false면 어느 장비도 읽지 않고(다른 장비에 ssh도 띄우지 않음) 보고서의 장비 것도 지우지 않습니다. 시험이 개발자 장비를 읽지 않게 할 때 씁니다.
    // true면 이 장비와, ssh 별칭이 있고 프로그램 항목이 있거나 떠 있는 것을 읽는 다른 장비를 읽습니다. 이 장비를 등록하지 않아도 다른 장비는 읽습니다.
    pub device: bool,
    // 환경변수 CLAUDE_CONFIG_DIR의 값입니다. (CLI가 읽어서 넘깁니다. 화면 서버와 테스트는 None)
    pub claude_config_env: Option<OsString>,
    // 장비의 셸에 넘길 계정 이름(USER, 없거나 비었으면 LOGNAME)입니다.
    pub user: Option<OsString>,
    // 이 장비를 읽을 셸(SYSTEM_OPS_USER_SHELL)입니다. None이면 장비의 셸 스크립트가 계정 기록에서 찾습니다.
    pub user_shell: Option<OsString>,
    // ssh에 -F로 줄 설정 파일(SYSTEM_OPS_SSH_CONFIG)입니다. 이 장비를 읽을 때는 쓰지 않습니다.
    pub ssh_config: Option<OsString>,
    // false면 도구와 마켓플레이스의 원격을 견주지 않습니다. 그 줄은 오프라인 점검처럼 견주지 않음으로 남고 스킬과 프로그램의 조회는 그대로입니다.
    pub compare_remotes: bool,
}

impl CheckOptions {
    // 모든 프로젝트를 온라인으로, 시간 제한 10분으로 점검하는 기본 옵션입니다.
    pub fn new() -> CheckOptions {
        CheckOptions {
            projects: Vec::new(),
            offline: false,
            deadline: DEFAULT_DEADLINE,
            device: true,
            claude_config_env: None,
            user: None,
            user_shell: None,
            ssh_config: None,
            compare_remotes: true,
        }
    }

    // 사람 없이 도는 점검의 옵션입니다. 조회 시한은 180초이고 도구와 마켓플레이스의 원격은 견주지 않습니다.
    pub fn unattended() -> CheckOptions {
        CheckOptions {
            deadline: UNATTENDED_DEADLINE,
            compare_remotes: false,
            ..CheckOptions::new()
        }
    }

    // 장비를 읽을 때 쓰는 환경 변수 셋(USER·LOGNAME, SYSTEM_OPS_USER_SHELL, SYSTEM_OPS_SSH_CONFIG)을 var로 읽어 싣습니다.
    // 빈 값은 없는 것으로 봅니다. 점검 안쪽은 환경 변수를 읽지 않으므로 CLI와 화면 서버가 std::env::var_os를 넘깁니다(시험은 표를 넘깁니다).
    pub fn with_reach_env(self, var: impl Fn(&'static str) -> Option<OsString>) -> CheckOptions {
        let set = |name| var(name).filter(|value| !value.is_empty());
        CheckOptions {
            user: set("USER").or_else(|| set("LOGNAME")),
            user_shell: set("SYSTEM_OPS_USER_SHELL"),
            ssh_config: set("SYSTEM_OPS_SSH_CONFIG"),
            ..self
        }
    }
}

// Default: `CheckOptions::default()`로도 같은 값을 만들 수 있게 합니다.
impl Default for CheckOptions {
    fn default() -> CheckOptions {
        CheckOptions::new()
    }
}

// 점검 결과입니다. 두 보고서는 이전 보고서와 합쳐 파일로 쓴 뒤의 내용입니다.
#[derive(Debug)]
pub struct CheckOutcome {
    pub personal: Report,
    pub local: Report,
    // 점검 중 생긴 경고입니다. 실제 경로가 그대로 들어 있을 수 있으니, 터미널 밖으로 내보낼 때는
    // `scrub_outcome_warnings`로 경로를 가립니다.
    pub warnings: Vec<String>,
}

// 점검이 시작되지 못하는 이유 중 부르는 쪽이 따로 알아야 하는 것입니다.
// anyhow::Error에 담겨 나오며, `err.downcast_ref::<CheckError>()`로 꺼내 볼 수 있습니다.
#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    // 다른 점검(다른 프로세스 포함)이 이미 돌고 있습니다. 화면 API는 409로 바꿉니다.
    #[error("다른 점검이 이미 돌고 있습니다")]
    Busy,
    // 점검하라고 고른 이름의 프로젝트가 없습니다. 화면 API는 같은 글의 400으로 바꿉니다.
    #[error("프로젝트를 찾을 수 없습니다: {0}")]
    UnknownProject(String),
}

// 점검이 중간에 실패했을 때의 결과입니다. 실패하기 전까지 모인 경고도 함께 돌려줍니다.
// error와 warnings에는 실제 경로가 그대로 들어 있습니다(CLI는 사용자 터미널에 그대로 보여 줍니다).
// 터미널 밖(화면 API 등)으로 내보낼 때는 `scrub_failure`로 경로를 가립니다.
// 점검이 이미 돌고 있으면 error가 `CheckError::Busy`이고, `failure.error.downcast_ref::<CheckError>()`로 알아봅니다.
#[derive(Debug)]
pub struct CheckFailure {
    pub error: anyhow::Error,
    pub warnings: Vec<String>,
}

// 점검 결과 중 보고서를 만들기 전의 값입니다. build_reports에 그대로 넘깁니다.
struct CheckOutput {
    projects: Vec<ProjectResult>,
    // 이번에 읽으려 해 본 장비의 구역과 그 장비의 구분입니다(설정 순서). 구역은 그 구분의 보고서에만 들어갑니다.
    // 옵션 device가 false이면 비어 있습니다. 읽으려 하지 않은 장비는 들어 있지 않습니다.
    devices: Vec<(DeviceSection, Scope)>,
    plugins: Vec<PluginStatus>,
    lookups: Vec<LookupStatus>,
    // 범위마다 쓴 조회 출처입니다. 보고서마다 조회 기록을 고를 때 씁니다.
    used: UsedSources,
    // 프로젝트가 없는 finding입니다 (프로그램·플러그인·조회 실패).
    extra_findings: Vec<Finding>,
}

// 공개 정보 조회로 얻은 값 모음입니다. 규칙 함수에 넘깁니다.
#[derive(Default)]
struct Lookups {
    // endoflife 제품 이름 → cycle 목록 (런타임 규칙과 프로그램 규칙이 함께 씁니다)
    cycles: HashMap<String, Vec<Cycle>>,
    vulns: HashMap<PackageKey, Vec<VulnGroup>>,
    kev: HashSet<String>,
    epss: HashMap<String, f64>,
    // 등록한 프로그램의 취약점 답과 그 CVE의 KEV·EPSS입니다. 프로젝트의 것(위의 vulns, kev, epss)과 섞지 않습니다.
    program_vulns: ProgramVulns,
    // (생태계, 이름) → 최신 버전
    latest: HashMap<(Ecosystem, String), String>,
    // 범위마다 쓴 조회 출처입니다. 요청을 계획할 때 채웁니다.
    used: UsedSources,
}

// 글 안의 경로를 가립니다. 터미널 밖으로 나가는 글(화면 API의 경고·오류 등)에 씁니다.
// 순서: 데이터 폴더 → `<데이터 폴더>`, 그 밖의 폴더(roots) → 폴더마다 정한 이름표, 홈 폴더 → `~`
// 폴더 뒤쪽 경로는 남습니다. 예: `/srv/demo/code/app/x` → `<app 프로젝트 폴더>/x`
// roots는 (이름표, 실제 폴더) 쌍입니다(`scrub_roots`). 이름표는 `<app 프로젝트 폴더>`처럼 꺾쇠까지 이미 들어 있는 글입니다.
// 더 안쪽 폴더부터 바꾸려고 긴 것부터 처리합니다.
pub fn scrub_paths(
    text: &str,
    home: &Path,
    data_dir: &Path,
    roots: &[(String, PathBuf)],
) -> String {
    let mut text = paths::replace_path(text, &data_dir.to_string_lossy(), "<데이터 폴더>");
    let mut roots: Vec<&(String, PathBuf)> = roots.iter().collect();
    // 긴 경로가 먼저 오도록 길이의 내림차순으로 정렬합니다.
    roots.sort_by_key(|(_, root)| std::cmp::Reverse(root.as_os_str().len()));
    for (label, root) in roots {
        text = paths::replace_path(&text, &root.to_string_lossy(), label);
    }
    paths::hide_home(&text, home)
}

// 글에서 가릴 폴더들의 (이름표, 실제 폴더) 목록입니다. scrub_paths에 넘깁니다.
// 등록한 프로젝트의 폴더(`<이름 프로젝트 폴더>`), 훑을 폴더(`<훑을 폴더>`),
// 도구 폴더(`<도구 이름 폴더>`), 도구를 찾을 폴더(`<도구를 찾을 폴더>`), Claude 설정 폴더(`<Claude 설정 폴더>`)가 들어갑니다.
// claude_env는 환경변수 CLAUDE_CONFIG_DIR의 값입니다.
pub fn scrub_roots(
    cfg: &Config,
    home: &Path,
    claude_env: Option<OsString>,
) -> Vec<(String, PathBuf)> {
    let mut roots: Vec<(String, PathBuf)> = cfg
        .projects
        .iter()
        .filter_map(|p| {
            // 점검이 여는 것과 같은 꼴입니다. (gather)
            let folder = paths::stored_folder_path(p.path.as_deref()?, home);
            Some((format!("<{} 프로젝트 폴더>", p.name), folder))
        })
        .collect();
    roots.extend(cfg.suggest.roots.iter().map(|root| {
        (
            "<훑을 폴더>".to_string(),
            paths::expand_tilde_with(root, home),
        )
    }));
    for item in cfg.items.iter().filter(|item| item.kind == ItemKind::Tool) {
        if let Some(root) = item.root_with(home) {
            roots.push((format!("<도구 {} 폴더>", item.name), root));
        }
    }
    roots.extend(cfg.item_suggest.roots.iter().map(|root| {
        (
            "<도구를 찾을 폴더>".to_string(),
            paths::expand_tilde_with(root, home),
        )
    }));
    // 점검이 Claude 플러그인을 읽을 때 쓰는 폴더와 같은 곳입니다.
    roots.push((
        "<Claude 설정 폴더>".to_string(),
        claude_dir(&cfg.claude, claude_env, home),
    ));
    roots
}

// 실패 결과를 터미널 밖으로 내보낼 글로 바꿉니다. (오류 글, 경고 목록) 모두 경로를 가린 상태입니다.
pub fn scrub_failure(
    failure: &CheckFailure,
    home: &Path,
    data_dir: &Path,
    roots: &[(String, PathBuf)],
) -> (String, Vec<String>) {
    let error = scrub_paths(&format!("{:#}", failure.error), home, data_dir, roots);
    let warnings = scrub_warnings(&failure.warnings, home, data_dir, roots);
    (error, warnings)
}

// 점검 결과의 경고 목록을 터미널 밖으로 내보낼 글로 바꿉니다.
pub fn scrub_outcome_warnings(
    outcome: &CheckOutcome,
    home: &Path,
    data_dir: &Path,
    roots: &[(String, PathBuf)],
) -> Vec<String> {
    scrub_warnings(&outcome.warnings, home, data_dir, roots)
}

fn scrub_warnings(
    warnings: &[String],
    home: &Path,
    data_dir: &Path,
    roots: &[(String, PathBuf)],
) -> Vec<String> {
    warnings
        .iter()
        .map(|w| scrub_paths(w, home, data_dir, roots))
        .collect()
}

// 점검할 수 있는 프로젝트입니다. 등록한 것 가운데 막히지 않았고, 폴더를 적었거나(이 장비에서 점검) 복사본을 두면서 상태 파일에 적힌 것입니다(8.5. 다른 설정의 것이거나 깨진 상태 파일이면 복사본을 두는 프로젝트 모두).
// 막힌 프로젝트와 그 밖의 폴더 없이 등록한 프로젝트는 읽지 않고 어느 보고서에도 넣지 않습니다.
// 등록하지 않은 폴더는 여기 들어올 길이 없습니다. (점검은 이 목록의 폴더만 읽습니다)
pub(crate) fn checkable_projects(cfg: &Config, seen: &Seen) -> Vec<ProjectConfig> {
    let blocked = cfg.blocked();
    let copies = cfg.copy_projects();
    cfg.projects
        .iter()
        .filter(|p| !blocked.iter().any(|(b, _)| b.name == p.name))
        .filter(|p| {
            p.path.is_some() || (copies.iter().any(|c| std::ptr::eq(*c, *p)) && seen.lists(&p.name))
        })
        .cloned()
        .collect()
}

// 점검할 프로젝트를 고릅니다. 지정이 없으면 점검할 수 있는 것 전체, 있으면 그 가운데 목록에 적힌 것입니다.
// 이름은 등록한 프로젝트 전체에서 찾습니다. 모르는 이름이 있으면 CheckError::UnknownProject이고, 오류 글에는 경로가 없습니다.
// 고른 것 가운데 막힌 프로젝트는 까닭과 함께 경고합니다.
fn select_projects<'a>(
    cfg: &Config,
    checkable: &'a [ProjectConfig],
    names: &[String],
    warnings: &mut Vec<String>,
) -> Result<Vec<&'a ProjectConfig>, CheckError> {
    if let Some(name) = names
        .iter()
        .find(|n| !cfg.projects.iter().any(|p| p.name == **n))
    {
        return Err(CheckError::UnknownProject(name.clone()));
    }
    let wanted = |name: &str| names.is_empty() || names.iter().any(|n| n == name);
    for (project, block) in cfg.blocked() {
        if wanted(&project.name) {
            warnings.push(format!(
                "경고: 막힌 프로젝트라 점검하지 않습니다: {} ({})",
                project.name,
                block.message()
            ));
        }
    }
    Ok(checkable.iter().filter(|p| wanted(&p.name)).collect())
}

// 프로젝트 가운데 이 구분인 것의 이름입니다. 보고서를 합칠 때 이어 갈 프로젝트를 정하고, 보이는 보고서의 2번 걸음(visible::carried)이 등록에 없는 프로젝트를 거르는 데 씁니다.
pub(crate) fn names_in(projects: &[ProjectConfig], scope: Scope) -> Vec<String> {
    projects
        .iter()
        .filter(|p| p.scope == scope)
        .map(|p| p.name.clone())
        .collect()
}

// 장비를 읽는 함수의 꼴입니다. 점검은 read_device를, 단위 시험은 프로세스를 띄우지 않는 클로저를 넘깁니다. 여러 스레드가 함께 부르게 Sync입니다.
pub type DeviceReader = dyn Fn(&Target, &DeviceAsks, &Edge) -> DeviceRead + Sync;

// 점검을 돌리고 보고서를 이전 것과 합쳐 data_dir에 씁니다. 조회가 실패해도 끝까지 돕니다.
// 프로젝트가 하나도 없어도 장비와 플러그인을 점검합니다.
// 점검하는 프로젝트는 checkable_projects가 고른 것뿐입니다. CLI와 화면 서버가 모두 이 함수를 거칩니다.
// 설정은 load로 두 번 읽습니다. 잠금 전에 한 번 읽어 고른 이름이 등록돼 있는지 보고(모르는 이름이면 잠그지 않고
// 데이터 폴더도 만들지 않습니다), 점검 잠금을 잡은 뒤 다시 읽어 그 설정으로 점검할 프로젝트와 보고서에 남길 프로젝트를 정합니다.
// 그래서 설정을 읽은 뒤 잠금을 잡기 전에 등록을 고치거나 지워도(edit·remove는 같은 잠금 안에서 결과를 지웁니다)
// 지운 결과를 되살리지 않습니다. 다시 읽었을 때 고른 이름이 없어졌으면 같은 UnknownProject로 끝납니다.
// home은 `~`를 푸는 데 쓰고 이 장비를 읽는 셸의 HOME이기도 합니다. (HOME 환경변수를 읽지 않아서 화면 서버와 테스트가 폴더를 직접 정합니다)
// 이 장비는 read_device로 읽습니다(이 장비의 /bin/sh와 그 계정의 로그인 셸을 띄웁니다).
// ssh 별칭이 있고 프로그램 항목이 있거나 떠 있는 것을 읽는 다른 장비는 같은 read_device로 ssh를 띄워 나란히 읽습니다.
// 오프라인이거나 프로젝트를 고른 점검은 다른 장비를 읽지 않습니다(devices_to_read).
// 다른 점검이 이미 돌고 있으면 `CheckError::Busy`로 끝납니다.
// 중간에 실패해도 그때까지 모인 경고를 CheckFailure에 담아 돌려줍니다.
// 경고와 오류 글에는 실제 경로가 그대로 있습니다. 터미널 밖으로 보낼 때는 scrub_* 함수를 씁니다.
// config_file은 설정 파일의 경로입니다. 복사본의 상태 파일이 이 설정의 것인지 가리는 데와 GitHub 토큰 파일의 자리(그 옆의 `github-token`)를 정하는 데 쓰고, 두 파일 모두 읽기만 합니다.
pub fn run_check_with(
    load: impl Fn() -> anyhow::Result<Config>,
    config_file: &Path,
    data_dir: &Path,
    home: &Path,
    opts: &CheckOptions,
    now: DateTime<Utc>,
) -> Result<CheckOutcome, CheckFailure> {
    run_check_reading(load, config_file, data_dir, home, opts, now, &read_device)
}

// run_check_with와 같지만 장비를 읽는 함수(reader)를 받습니다. 단위 시험이 프로세스를 띄우지 않는 클로저를 넘깁니다.
fn run_check_reading(
    load: impl Fn() -> anyhow::Result<Config>,
    config_file: &Path,
    data_dir: &Path,
    home: &Path,
    opts: &CheckOptions,
    now: DateTime<Utc>,
    reader: &DeviceReader,
) -> Result<CheckOutcome, CheckFailure> {
    let mut warnings: Vec<String> = Vec::new();
    // 1) 잠그기 전: 고른 이름만 확인합니다. (경고는 잠근 뒤에 다시 고를 때 모읍니다)
    let before = match load() {
        Ok(cfg) => cfg,
        Err(error) => return Err(CheckFailure { error, warnings }),
    };
    if let Err(error) = select_projects(
        &before,
        &checkable_projects(&before, &crate::copy::status::read(data_dir, config_file)),
        &opts.projects,
        &mut Vec::new(),
    ) {
        return Err(CheckFailure {
            error: error.into(),
            warnings,
        });
    }
    // 2) 잠금 파일을 점검이 끝날 때까지 쥐고 있습니다. 변수가 버려질 때(함수 끝) 잠금이 풀립니다.
    let _lock = match acquire_lock(data_dir) {
        Ok(lock) => lock,
        Err(error) => return Err(CheckFailure { error, warnings }),
    };
    // 3) 잠근 뒤에 다시 읽은 설정으로 점검할 프로젝트를 정합니다.
    let cfg = match load() {
        Ok(cfg) => cfg,
        Err(error) => return Err(CheckFailure { error, warnings }),
    };
    // 상태 파일도 잠금을 쥔 뒤에 다시 읽습니다. 맞추기(project sync)는 같은 잠금 아래에서만 쓰므로 점검하는 동안 바뀌지 않습니다.
    let seen = crate::copy::status::read(data_dir, config_file);
    let registered = checkable_projects(&cfg, &seen);
    let selected = match select_projects(&cfg, &registered, &opts.projects, &mut warnings) {
        Ok(selected) => selected,
        Err(error) => {
            return Err(CheckFailure {
                error: error.into(),
                warnings,
            });
        }
    };

    let token_file = token::beside(config_file);
    let env = RunEnv {
        options: opts,
        data_dir,
        token_file: &token_file,
        home,
        now,
        reader,
        seen: &seen,
    };
    match check_and_write(&cfg, &registered, &selected, &env, &mut warnings) {
        Ok((personal, local)) => Ok(CheckOutcome {
            personal,
            local,
            warnings,
        }),
        Err(error) => Err(CheckFailure { error, warnings }),
    }
}

// 시험 전용: 이미 읽어 둔 설정으로 점검합니다. 잠금을 잡은 뒤에도 이 설정을 그대로 쓰므로,
// 그 사이에 고친 등록을 보지 못합니다. CLI와 화면 서버는 run_check_with에 설정을 읽는 함수를 넘깁니다.
#[cfg(test)]
pub fn run_check(
    cfg: &Config,
    data_dir: &Path,
    home: &Path,
    opts: &CheckOptions,
    now: DateTime<Utc>,
) -> Result<CheckOutcome, CheckFailure> {
    run_check_with(
        || Ok(cfg.clone()),
        &data_dir.join("config.toml"),
        data_dir,
        home,
        opts,
        now,
    )
}

// 점검 → 보고서 병합·쓰기입니다. 점검 잠금은 부르는 쪽(run_check_with)이 쥐고 있습니다.
// 경고는 실패해도 남도록 warnings에 바로 쌓습니다.
// registered는 점검할 수 있는 프로젝트 전부이고, selected는 그 가운데 이번에 점검할 것입니다.
// 보고서는 registered에 있는 프로젝트의 줄만 이어 갑니다. (막혔거나 지운 프로젝트의 지난 줄은 빠집니다)
fn check_and_write(
    cfg: &Config,
    registered: &[ProjectConfig],
    selected: &[&ProjectConfig],
    env: &RunEnv,
    warnings: &mut Vec<String>,
) -> anyhow::Result<CheckedReports> {
    // git이 아예 없으면 프로젝트마다 실패하므로 처음에 멈춥니다.
    if let Err(ExecError::NotFound(_)) = exec::run("git", &["--version"], None) {
        anyhow::bail!("git을 찾을 수 없습니다. git을 설치해 주세요.");
    }

    // 두 이전 보고서는 점검 앞에서 한 번 읽어 둡니다. 장비 경고의 끝 글(읽어 둔 결과가 있는지), 떠 있는 것의 지난 칸(조립과 그 경고)과 지난 결과(표시와 함께 둘 것), 합치기가 같은 값을 봅니다.
    let previous = PreviousReports::read(env.data_dir);
    let out = gather(cfg, selected, env, &previous, warnings)?;
    // 장비 구역은 그 장비의 구분인 보고서에만 넣습니다. 장비를 읽지 않았으면 out.devices가 비어 어느 보고서에도 없습니다.
    let (fresh_personal, fresh_local) = build_reports(
        &out.projects,
        &out.devices,
        &out.plugins,
        &out.lookups,
        &out.used,
        &out.extra_findings,
        env.now,
    );

    // 이 보고서에 남아도 되는 장비(등록돼 있고, 구분이 같고, 읽을 수 있는 장비)의 목록입니다. 그 밖의 장비의 것은 지웁니다.
    // 옵션 device가 꺼져 있으면(시험이 장비를 읽지 않을 때) 어느 장비도 보지 않았으니 None으로 두어 하나도 지우지 않습니다.
    let keep = |scope: Scope| env.options.device.then(|| cfg.device_keep_list(scope));

    // 이번에 점검하지 않은 프로젝트의 예전 결과는 합쳐서 남깁니다.
    let PreviousReports {
        personal: previous_personal,
        local: previous_local,
    } = previous;
    let personal = merge_and_write(
        env.data_dir,
        fresh_personal,
        previous_personal,
        &names_in(registered, Scope::Personal),
        (cfg, env.seen),
        keep(Scope::Personal).as_deref(),
        warnings,
    )?;
    let local = merge_and_write(
        env.data_dir,
        fresh_local,
        previous_local,
        &names_in(registered, Scope::Company),
        (cfg, env.seen),
        keep(Scope::Company).as_deref(),
        warnings,
    )?;
    Ok((personal, local))
}

// check_and_write의 결과입니다. (개인 보고서, 회사 보고서)
type CheckedReports = (Report, Report);

// data_dir/check.lock을 열어 배타 잠금을 겁니다. 이미 누가 잡고 있으면 Busy입니다.
// 돌려받은 가드를 들고 있는 동안 잠금이 유지되고, 버려지면 먼저 잠금을 푼 뒤 닫습니다(또는 프로세스가 끝나면 풀립니다).
// 닫기만 하면 그 순간 다른 스레드가 띄우는 자식이 쥔 서술자의 사본 때문에 잠금이 잠깐 남기 때문입니다(crate::flock).
fn acquire_lock(data_dir: &Path) -> anyhow::Result<Flock> {
    use anyhow::Context;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    // 데이터 폴더는 소유자만 쓰는 700으로 만듭니다. (캐시 폴더와 같습니다)
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(data_dir)
        .with_context(|| format!("폴더를 만들 수 없습니다: {}", data_dir.display()))?;
    let path = data_dir.join("check.lock");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)
        .with_context(|| format!("잠금 파일을 열 수 없습니다: {}", path.display()))?;
    // try_lock: 기다리지 않고 잠금을 시도합니다. 이미 잡혀 있으면 WouldBlock입니다.
    match file.try_lock() {
        Ok(()) => Ok(crate::flock::holding(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(CheckError::Busy.into()),
        Err(std::fs::TryLockError::Error(e)) => {
            Err(e).with_context(|| format!("잠금 파일을 잠글 수 없습니다: {}", path.display()))
        }
    }
}

// 점검 잠금(check.lock)을 잡고 work를 돌립니다. 등록을 고치거나 지우는 일이 씁니다.
// 점검이 돌고 있으면 work를 부르지 않고 CheckError::Busy로 끝납니다. 점검이 끝나며 쓰는 보고서가
// 방금 지운 결과를 되살리지 않게 하려는 것입니다. 잠금은 work가 끝날 때 풀립니다.
pub fn with_check_lock<T>(
    data_dir: &Path,
    work: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let _lock = acquire_lock(data_dir)?;
    work()
}

// 두 보고서(personal.json, local.json)에서 그 프로젝트의 줄과 결과를 지웁니다. 다음 점검을 기다리지 않습니다.
// 등록을 지우거나 이름·구분을 바꿀 때 부릅니다. 잠금은 부르는 쪽이 잡습니다(with_check_lock).
// 보고서가 없거나 옛 판이면 지울 것이 없습니다. 바뀐 것이 없으면 파일을 다시 쓰지 않습니다.
// 파일 안의 보고서가 다른 종류(personal.json 자리에 local 등)면 건드리지 않습니다. 다시 쓰면 그 보고서가 적은 종류의
// 파일(local.json)을 덮어쓰게 되기 때문입니다. (read_previous와 같은 막이)
pub fn purge_project(data_dir: &Path, name: &str) -> anyhow::Result<()> {
    rewrite_both_reports(data_dir, |report| drop_project(report, name))
}

// 두 보고서(personal.json, local.json)에서 그 장비의 구역·프로그램 결과·플러그인 줄과 결과를 지웁니다. 다음 점검을 기다리지 않습니다.
// 장비의 이름이나 구분을 바꿀 때, 명령이 끝났을 때 이 장비가 아닌 장비의 ssh 별칭을 바꾸거나 지울 때, 이 장비 표시를 옮긴 뒤
// 옛 이 장비를 읽을 수 없을 때(purge_changed_devices), 장비를 지울 때(remove_device), 프로그램 항목을 지운 뒤 그 장비를
// 읽을 수 없을 때(remove_item) 부릅니다. 잠금은 부르는 쪽이 잡습니다(with_check_lock).
// 보고서가 없거나 옛 판이면 지울 것이 없고, 바뀐 것이 없으면 다시 쓰지 않으며, 파일 안의 보고서가 다른 종류면
// 건드리지 않습니다. (purge_project와 같은 틀입니다)
pub fn purge_device(data_dir: &Path, name: &str) -> anyhow::Result<()> {
    rewrite_both_reports(data_dir, |report| drop_device(report, name))
}

// 두 보고서(personal.json, local.json)에서 그 장비(device)의 그 항목의 줄과 결과를 지웁니다(drop_item). 다음 점검을 기다리지 않습니다.
// 항목을 지우거나 구분 등을 고칠 때(remove_item, edit_item)와, 이 장비 표시를 옮긴 뒤에도 읽을 수 있는 옛 이 장비의
// 플러그인 줄과 결과를 지울 때(purge_changed_devices) 부릅니다. 잠금은 부르는 쪽이 잡습니다(with_check_lock).
// 보고서가 없거나 옛 판이면 지울 것이 없고, 바뀐 것이 없으면 다시 쓰지 않으며, 파일 안의 보고서가 다른 종류면
// 건드리지 않습니다. (purge_project와 같은 틀입니다)
pub fn purge_item(data_dir: &Path, device: &str, kind: ItemKind, name: &str) -> anyhow::Result<()> {
    rewrite_both_reports(data_dir, |report| drop_item(report, device, kind, name))
}

// 그 장비(device)의 그 항목의 줄과 결과를 keep이 아닌 보고서에서만 지웁니다(drop_item). keep은 고친 뒤 그 항목의 결과가 들어갈 보고서이고,
// 그 파일은 다시 쓰지 않습니다. 항목을 고친 뒤 그 항목의 것이 아닌 보고서에 지난 결과가 남지 않게 하는 데 씁니다.
// (구분이나 회사 마켓플레이스 목록을 명령 밖에서 바꾼 뒤의 수정) 잠금은 부르는 쪽이 잡습니다(with_check_lock).
// 보고서가 없거나 읽을 수 없거나 파일 안의 보고서가 다른 종류면 건드리지 않고, 바뀐 것이 없으면 다시 쓰지 않습니다.
// (purge_item과 같은 틀입니다)
pub fn purge_item_outside(
    data_dir: &Path,
    device: &str,
    kind: ItemKind,
    name: &str,
    keep: ReportFile,
) -> anyhow::Result<()> {
    rewrite_both_reports(data_dir, |report| {
        if report.file == keep {
            report
        } else {
            drop_item(report, device, kind, name)
        }
    })
}

// 두 보고서에서 남으면 안 되는 장비의 구역과 그 프로그램 결과를 지웁니다. 남아도 되는 장비는 파일마다 그 파일의 구분으로
// 고릅니다. 잠금은 부르는 쪽이 잡습니다.
pub fn purge_unkept_devices(data_dir: &Path, cfg: &Config) -> anyhow::Result<()> {
    rewrite_both_reports(data_dir, |report| {
        let keep = cfg.device_keep_list(report.file.scope());
        keep_devices(report, &keep)
    })
}

// 두 보고서를 읽어 change를 대고, 달라진 파일만 다시 씁니다. purge_project·purge_device·purge_item·purge_item_outside·
// purge_unkept_devices가 함께 씁니다.
// 파일 안의 보고서가 다른 종류면 건드리지 않습니다. 다시 쓰면 그 보고서가 적은 종류의 파일을 덮어쓰게 되기 때문입니다.
// 읽을 수 없는 보고서(깨졌거나 닿지 못함)도 건너뜁니다. 지울 결과를 읽을 수 없고, 그 때문에 등록을 고치거나 지우는 일이
// 막히면 안 되기 때문입니다. 다른 쪽 보고서는 그대로 고치고, 깨진 쪽은 다음 점검이 새로 씁니다(merge_and_write).
fn rewrite_both_reports(data_dir: &Path, change: impl Fn(Report) -> Report) -> anyhow::Result<()> {
    for file in [ReportFile::Personal, ReportFile::Local] {
        let Ok(Some(report)) = read_report(data_dir, file) else {
            continue;
        };
        if report.file != file {
            continue;
        }
        let kept = change(report.clone());
        if kept != report {
            write_report(data_dir, &kept)?;
        }
    }
    Ok(())
}

// 다른 프로세스(터미널 등)의 점검이 지금 돌고 있는지 봅니다. 화면 서버의 상태(/api/status)가 씁니다.
// check.lock에 공유 잠금을 걸어 봅니다. 점검이 배타 잠금을 쥐고 있으면 WouldBlock이라 true입니다.
// 파일이 없으면(점검을 한 번도 안 함) false이고, 파일을 만들지 않습니다. 그 밖의 오류도 false로 봅니다.
// 잡은 공유 잠금은 돌려주기 전에 먼저 풀고(shared_busy) 그다음 file을 닫으므로, 점검을 막지 않습니다.
// 닫기만 하면 그 순간 다른 스레드가 띄우는 자식이 쥔 서술자의 사본 때문에 공유 잠금이 잠깐 남기 때문입니다(crate::flock).
pub fn check_running(data_dir: &Path) -> bool {
    let Ok(file) = File::open(data_dir.join("check.lock")) else {
        return false;
    };
    shared_busy(&file)
}

// 열린 잠금 파일에 공유 잠금을 걸어 봅니다. 배타 잠금이 잡혀 있어 WouldBlock일 때만 true입니다.
// 걸었으면 돌려주기 전에 바로 풉니다. 푸는 데 실패해도 뒤따라 닫는 것으로 풀리므로 알리지 않습니다.
fn shared_busy(file: &File) -> bool {
    match file.try_lock_shared() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(std::fs::TryLockError::Error(_)) => false,
    }
}

// 이전 보고서와 합쳐 파일로 씁니다. 합친 보고서를 돌려줍니다.
// previous는 이 보고서의 이전 것입니다. 부르는 쪽이 점검 앞에서 읽어 넘깁니다(read_previous. 다른 종류의 보고서는 없는 것으로 봄).
// 점검하는 동안 잠금을 쥐고 있어 그 사이에 바뀌지 않고, 장비 경고와 같은 값을 봅니다.
// registered는 지금 등록된, 이 보고서와 같은 구분의 프로젝트 이름이고, known은 지금 설정과 잠금 뒤에 읽은 복사본의 상태입니다.
// 개인 보고서는 이번에 점검한 줄이든 이어 가는 줄이든, 주인이 개인 계정 목록(cfg.identity)에 있는 원격만 남기고
// (keep_personal_remotes), 장비 구역의 deploy 칸을 그 서버의 거르개(guard_for)에 다시 댑니다(keep_personal_deploy).
// 이 둘은 보이는 보고서의 4번 걸음(visible::personal_steps)으로, 합치는 길과 넘겨받는 길(visible::carried)이 같은 함수를 씁니다.
// 계정 목록이나 등록을 바꾸었거나 옛 버전이 쓴 줄도 다음 점검에서 걸러집니다.
// keep은 이 보고서에 남아도 되는 장비입니다(Config::device_keep_list). Some이면 그 밖의 장비의 구역과 프로그램 결과, 항목이 없어진 줄과 그 결과를 지웁니다(keep_devices).
// 합치는 길과 이전 보고서를 그대로 두는 길 모두에 댑니다. None(옵션 device가 꺼진 점검)이면 장비의 것을 하나도 지우지 않습니다.
fn merge_and_write(
    data_dir: &Path,
    fresh: Report,
    previous: anyhow::Result<Option<Report>>,
    registered: &[String],
    known: (&Config, &Seen),
    keep: Option<&[KeptDevice]>,
    warnings: &mut Vec<String>,
) -> anyhow::Result<Report> {
    let (cfg, seen) = known;
    let file = fresh.file;
    // 이전 보고서가 깨졌으면 경고만 하고 새로 씁니다.
    let previous = match previous {
        Ok(previous) => previous,
        Err(_) => {
            warnings.push(format!(
                "경고: 이전 보고서를 읽지 못해 새로 씁니다 ({})",
                file.file_name()
            ));
            None
        }
    };

    // 이번에 이 범위에서 바뀐 것이 하나도 없으면(점검한 프로젝트도, 장비 정보도, 플러그인도 없음) 이전 보고서를 그대로 둡니다.
    // 새로 쓰면 generatedAt만 지금 시각이 되어, 오래된 내용이 방금 바뀐 것처럼 보입니다.
    // 다만 등록에서 빠졌거나 구분을 바꾼 프로젝트의 내용과, 남으면 안 되는 장비의 것(keep)은 지워야 하므로,
    // 그때만 시각은 그대로 두고 다시 씁니다. 개인 보고서를 다시 거른 것(keep_personal_remotes, keep_personal_deploy)이
    // 무엇을 바꾸었을 때도 같습니다.
    // 프로젝트는 점검하지 않았어도 장비 정보나 플러그인을 새로 봤으면 아래의 합치기로 다시 씁니다.
    // (프로젝트 줄·결과·점검 시각은 이전 것을 두고, 장비는 장비마다 합치고, 플러그인·조회 기록과 프로젝트 없는 그 밖의 결과는 새것으로 바꿉니다)
    // 지난 보고서에 이 범위의 플러그인이 있었는데 이번에는 하나도 없으면(설정에서 지움) 그것도 바뀐 것으로 봅니다.
    // 그래야 지운 플러그인과 그 결과(plugin.missing 등)가 보고서에서 빠집니다.
    //
    // 알아 둘 점: 장비 정보만으로 보고서를 다시 쓰면(이 장비와 같은 구분의 프로젝트는 점검하지 않음), 조회 기록은 이번
    // 실행의 것(장비 프로그램이 쓴 endoflife·npm·github, 취약점을 묻는 줄이 있으면 osv, 찾은 CVE가 있으면 kev·epss)만 남습니다.
    // 지난 프로젝트 점검이 남긴 기록과 그 lookup.failed는 다음 점검 때까지 빠집니다. 프로그램이 같은 출처를 이번에 썼으면
    // 그 출처의 줄은 이번 실행의 것입니다. 프로젝트의 판정(verdict)은 그 점검 때 정해 둔 값이라 그대로 남습니다.
    // 넘겨받는 것은 보이는 보고서의 2~5번을 그대로 지납니다(visible::carried). 플러그인 줄 없이 남은 플러그인 결과도 여기서 걸러집니다(지운 항목, 구분을 바꾼 항목).
    let plugins_removed =
        fresh.plugins.is_empty() && previous.as_ref().is_some_and(|p| !p.plugins.is_empty());
    let collected = !fresh.projects.is_empty()
        || !fresh.devices.is_empty()
        || !fresh.plugins.is_empty()
        || plugins_removed;
    // `&&`로 이어 쓴 if let: 앞 조건이 맞을 때만 다음 조건을 확인합니다.
    if !collected && let Some(previous) = previous {
        let kept = crate::visible::carried(previous.clone(), cfg, seen, keep);
        if kept != previous {
            write_report(data_dir, &kept)?;
        }
        return Ok(kept);
    }

    let merged =
        crate::visible::personal_steps(merge_reports(previous, fresh, registered, keep), cfg);
    write_report(data_dir, &merged)?;
    Ok(merged)
}

// 개인 보고서에 남은 그 서버의 구역에 대는 거르개입니다. 가리는 데만 쓰는 프로젝트(회사 프로젝트와 막힌 프로젝트)로 짓고,
// 그 서버에 떠 있다고 적은 프로젝트(linkable_projects)와 같은 저장소는 넣지 않습니다.
// 판정에 넣는 프로젝트는 개인 서버에만 있어, 그 이름의 개인 장비가 설정에 없으면(보고서에만 남은 구역이거나 같은 이름의
// 장비가 회사 장비) 빼는 저장소 없이 가장 넓게 가립니다.
pub(crate) fn guard_for(cfg: &Config, server: &str) -> Guard {
    let declared = cfg
        .devices
        .iter()
        .find(|d| d.name == server && d.scope == Scope::Personal)
        .map(|device| linkable_projects(cfg, device))
        .unwrap_or_default();
    build_guard(
        &guard_only_projects(cfg, Scope::Personal),
        &declared,
        &cfg.identity,
    )
}

// 점검 한 번 동안 단계들이 함께 쓰는 값입니다. (함수마다 인자를 길게 늘어놓지 않으려고 묶었습니다)
struct RunEnv<'a> {
    options: &'a CheckOptions,
    data_dir: &'a Path,
    // GitHub 토큰 파일의 자리입니다(설정 파일 옆). 오프라인이면 읽지 않습니다.
    token_file: &'a Path,
    home: &'a Path,
    now: DateTime<Utc>,
    // 장비를 읽는 함수입니다. (점검은 read_device, 단위 시험은 클로저)
    reader: &'a DeviceReader,
    // 잠금을 쥔 뒤에 읽은 복사본의 상태입니다. 점검할 프로젝트를 고를 때와 복사본을 읽을 때 같은 값을 봅니다.
    seen: &'a Seen,
}

// 프로그램의 npm 읽는 곳을 비공개로 볼 이름 패턴입니다. 설정의 private_name_patterns에 이 장비 홈의 `.npmrc`가
// 레지스트리를 따로 정한 범위를 더합니다. 점검과 올리기가 함께 불러 같은 기준으로 묻지 않을 꾸러미를 정합니다.
pub(crate) fn private_patterns(cfg: &Config, home: &Path) -> Vec<String> {
    let mut patterns = cfg.security.private_name_patterns.clone();
    patterns.extend(home_registry_scopes(home));
    patterns
}

// 수집 → 장비 → 조립 → 조회·플러그인 → 규칙을 돌려 보고서 재료를 만듭니다.
// previous는 점검 앞에서 읽어 둔 두 보고서이고, 장비 경고의 끝 글과 떠 있는 것의 지난 칸(조립의 입력과 그 경고의 끝 글), 표시와 함께 둘 떠 있는 것의 지난 결과를 찾는 데 씁니다.
fn gather(
    cfg: &Config,
    selected: &[&ProjectConfig],
    env: &RunEnv,
    previous: &PreviousReports,
    warnings: &mut Vec<String>,
) -> anyhow::Result<CheckOutput> {
    let (home, now) = (env.home, env.now);
    // 1) 수집: 프로젝트마다 git·스택·lock 파일을 읽습니다. 폴더 없이 등록한 프로젝트 가운데 selected에 드는 것은 복사본을 두는 것뿐이고(checkable_projects), 복사본으로 읽습니다.
    let mut projects = Vec::new();
    for project in selected {
        let Some(path) = project.path.as_deref() else {
            projects.push(match collect_copy(project, cfg, env.seen, env) {
                Ok(result) => result,
                Err(error) => {
                    let mut row = unreadable_project(project, &error, now, warnings);
                    // 오류는 가지가 풀린 뒤에만 납니다. 마지막으로 해 본 것이 실패였으면(까닭이 무엇이든) 읽은 줄처럼 그것을 더합니다.
                    if let Some(reason) = env.seen.line(&project.name).and_then(|line| line.reason)
                    {
                        row.findings.push(sync_failed_finding(project, reason, now));
                    }
                    row
                }
            });
            continue;
        };
        // 적어 둔 폴더는 등록이 폴더를 견줄 때와 같은 꼴로 엽니다. (`~//a`는 홈 아래의 a, `..`은 글자로 접음)
        let folder = paths::stored_folder_path(path, home);
        projects.push(collect_project(cfg, project, &folder, home, now, warnings));
    }

    // 2) 장비: 옵션 device가 켜져 있으면 이 장비와, ssh 별칭이 있고 프로그램 항목이 있거나 떠 있는 것을 읽는 다른 장비를 장비마다 스레드 하나로 나란히 읽습니다.
    // 오프라인이거나 프로젝트를 고른 점검은 이 장비만 읽고, 다른 장비의 지난 결과는 합칠 때 그대로 남습니다.
    // 켜져 있는데 이 장비가 없으면 장비 경고들 앞에 경고를 한 번 남깁니다. 다른 장비는 그래도 읽습니다.
    if env.options.device && cfg.this_device().is_none() {
        // 이 장비가 없는 동안 장비가 정해지지 않은 항목은 어느 종류든 점검하지 않으므로, 그 수를 경고에 넣습니다.
        let undecided = cfg
            .items
            .iter()
            .filter(|item| cfg.item_device(item).is_none())
            .count();
        warnings.push(no_this_device_warning(undecided));
    }
    // Edge는 한 번 만들어 모든 스레드가 빌립니다.
    let edge = reach_edge(env.home, env.options);
    let mut tried = read_devices(
        devices_to_read(cfg, env.options),
        env.reader,
        &edge,
        previous,
        env.now,
        warnings,
    );
    // 2-1) 조립: 떠 있는 것을 물어 읽은 장비마다 읽은 답을 보고서의 칸으로 옮겨 구역의 deploy에 넣습니다.
    assemble_devices(cfg, &projects, previous, &mut tried, now, warnings);
    // 2-2) 봇이 한 일: 이 설치의 기록 파일을 이번에 읽은 버전과 견줘 구역의 bot_log에 넣습니다. 규칙(4)의 실패한 올리기가 봅니다.
    fill_bot_logs(env.data_dir, previous, &mut tried, now, warnings);
    // 3) 조회와 플러그인 점검: 읽은 장비마다 그 장비의 프로그램 항목으로 만든 읽는 곳 표로 최신 버전을 묻습니다.
    // 비공개 이름 패턴과 홈의 `.npmrc`는 이 장비 것만 봅니다(다른 장비의 홈은 읽지 않습니다). lock 파일의 패키지와 같은 기준입니다.
    let private_patterns = private_patterns(cfg, home);
    let sources: Vec<ProgramSources> = tried
        .iter()
        .map(|t| ProgramSources::from_items(cfg, &t.entry.name, &private_patterns))
        .collect();
    let mut device_lookups: Vec<DeviceLookup> = tried
        .iter_mut()
        .zip(&sources)
        .filter(|(t, _)| t.section.state == DeviceState::Read)
        .map(|(t, sources)| DeviceLookup {
            programs: &mut t.section.programs,
            scope: t.entry.scope,
            sources,
        })
        .collect();
    let (mut lookups, plugins, statuses) = lookup_phase(
        cfg,
        &projects,
        &mut device_lookups,
        &private_patterns,
        env,
        warnings,
    )?;
    warn_failed_lookups(&statuses, warnings);

    // 4) 규칙: 프로그램 규칙은 읽은 장비마다 한 번 돕니다. 결과 이름·제목·범위는 그 장비를 따르고,
    // 상태는 그 장비의 결과가 정해진 뒤에 채웁니다. 줄의 네 칸(ended, aheadOf, latestMissed, vulnMissed)은 상태를 채운 바로 뒤에 채웁니다.
    // 취약점 결과(program.vuln)는 상태를 채운 뒤에 만들어 상태를 바꾸지 않습니다.
    // 올릴 수 있는 줄의 칸은 결과보다 먼저 채운다(안내 명령이 그 칸을 본다).
    apply_project_rules(&mut projects, &lookups, now);
    let mut extra_findings = Vec::new();
    for (t, sources) in tried.iter_mut().zip(&sources) {
        if t.section.state != DeviceState::Read {
            continue;
        }
        let host = ProgramHost::of(t.entry);
        fill_updatable(&mut t.section.programs, cfg, t.entry, &t.places, sources);
        let findings = program_findings(
            &t.section.programs,
            &lookups.cycles,
            now.date_naive(),
            now,
            &host,
            sources,
            &t.exit_codes,
        );
        fill_program_status(&mut t.section.programs, &findings, &host);
        fill_ended_and_ahead(
            &mut t.section.programs,
            &lookups.cycles,
            now.date_naive(),
            sources,
        );
        fill_vuln_missed(
            &mut t.section.programs,
            sources,
            &private_patterns,
            &lookups.program_vulns,
        );
        extra_findings.extend(findings);
        extra_findings.extend(program_vuln_findings(
            &t.section.programs,
            &host,
            sources,
            &private_patterns,
            &lookups.program_vulns,
            now,
        ));
        // 실패한 올리기의 결과는 상태를 채운 뒤에 만들어 상태를 바꾸지 않습니다. 장비의 기록은 이번에 읽은 장비만, 봇이 한 일은 줄을 읽은 장비면 봅니다.
        extra_findings.extend(update_failed_findings(
            &t.section.programs,
            previous.programs_before(t.entry.scope, &t.entry.name),
            t.section.update_log.as_ref(),
            t.section.bot_log.as_deref().unwrap_or_default(),
            &host,
            now,
        ));
    }
    // 떠 있는 것의 결과: 조립한 서버마다 이번 결과(deploy_findings)를 내고, 그 서버의 지난 deploy.* 가운데
    // 표시와 함께 둘 것(carried_deploy_findings)을 더합니다. 조립하지 않은 장비는 deploy가 없어 건너뜁니다.
    // 두 목록의 범위는 그 서버의 구분이라 build_reports가 그 구분의 보고서에만 넣습니다.
    for t in &tried {
        let Some(deploy) = &t.section.deploy else {
            continue;
        };
        let fresh = deploy_findings(
            &t.entry.name,
            t.entry.scope,
            deploy,
            &t.token_folders,
            &t.withheld_projects,
            &projects,
            now,
        );
        let last = previous.deploy_results_before(t.entry.scope, &t.entry.name);
        let carried = carried_deploy_findings(
            deploy,
            &last,
            &fresh,
            &t.unread_folders,
            &t.withheld_projects,
        );
        extra_findings.extend(fresh);
        extra_findings.extend(carried);
    }
    extra_findings.extend(plugin_findings(&plugins, now));
    extra_findings.extend(lookup_failure_findings(&statuses, &lookups.used, now));

    // 읽으려 해 본 장비의 구역을 모두 그 장비의 구분과 함께 설정 순서로 넘깁니다.
    let devices: Vec<(DeviceSection, Scope)> = tried
        .into_iter()
        .map(|device| (device.section, device.entry.scope))
        .collect();

    Ok(CheckOutput {
        projects,
        devices,
        plugins,
        lookups: statuses,
        // mem::take: 값을 꺼내 가고 그 자리에는 빈 값을 남깁니다. (규칙을 다 돌았으니 더 쓰지 않습니다)
        used: std::mem::take(&mut lookups.used),
        extra_findings,
    })
}

// 2-1) 조립: 떠 있는 것을 물어 읽은 장비마다 지난 칸을 찾고, 읽지 못했으면 경고 한 줄을 남기고, 조립한 칸을 구역의 deploy에 넣습니다.
// 닿지 못했거나 읽지 못한 장비와 묻지 않은 장비는 deploy_read가 None이라 건너뜁니다. 그 구역의 deploy는 빈 채로 넘어가고 지난 값은 합칠 때 들어옵니다.
// now는 장비를 읽은 때와 같은 값이라 구역과 deploy의 두 triedAt이 같습니다.
fn assemble_devices(
    cfg: &Config,
    results: &[ProjectResult],
    previous: &PreviousReports,
    tried: &mut [TriedDevice<'_>],
    now: DateTime<Utc>,
    warnings: &mut Vec<String>,
) {
    for t in tried.iter_mut() {
        let Some((read, answered)) = t.deploy_read.take() else {
            continue;
        };
        let last = previous.deploy_before(t.entry.scope, &t.entry.name);
        let read_before = last.is_some_and(|last| last.read_at.is_some());
        let homes = [answered[0].as_str(), answered[1].as_str()];
        let input = DeployInput::new(cfg, t.entry, results, last, homes, now);
        let any_declared = !input.declared.is_empty();
        warnings.extend(deploy_warning(
            &t.entry.name,
            read.state,
            any_declared,
            read_before,
        ));
        let assembled = assemble(&input, read, &compare);
        t.section.deploy = Some(assembled.section);
        t.token_folders = assembled.token_folders;
        t.unread_folders = assembled.unread_folders;
        t.withheld_projects = assembled.withheld_projects;
    }
}

// 2-2) 봇이 한 일: 이 설치의 기록 파일(agent-did.json)을 한 번 읽어, 읽으려 해 본 장비마다 그 장비의 것을 구역의 bot_log에 넣습니다.
// 읽은 장비는 이번 줄과 견준 표시, 닿지 못했거나 읽지 못한 장비는 지난 보고서의 표시를 잇습니다. 하나도 없으면 칸을 비웁니다.
// 파일을 읽을 수 없으면 기록이 없는 것으로 보지 않습니다: 지난 칸을 그대로 두고 경고 한 줄을 남깁니다. 파일은 고치지 않습니다.
// 회사 서버의 것도 여기서는 채웁니다. 합칠 때 keep_devices가 그 칸과 그것으로 낸 결과를 함께 버립니다.
fn fill_bot_logs(
    data_dir: &Path,
    previous: &PreviousReports,
    tried: &mut [TriedDevice<'_>],
    now: DateTime<Utc>,
    warnings: &mut Vec<String>,
) {
    if tried.is_empty() {
        return;
    }
    let did = did::read(data_dir).ok();
    if did.is_none() {
        warnings.push(BOT_LOG_UNREAD.to_string());
    }
    for t in tried {
        let last = previous.bot_log_before(t.entry.scope, &t.entry.name);
        let rows = (t.section.state == DeviceState::Read).then_some(t.section.programs.as_slice());
        let log = match &did {
            Some(did) => bot_log(did, &t.entry.name, rows, last, now),
            None => last.to_vec(),
        };
        t.section.bot_log = (!log.is_empty()).then_some(log);
    }
}

// 그 장비의 프로그램 항목(설정 순서)에서 장비에 물을 것을 만듭니다. 명령이 없으면 이름을 묻습니다.
// 명령은 적힌 그대로 넘기고 `~`도 풀지 않습니다. 장비의 셸이 그 장비의 홈으로 풉니다.
// 설정에 적은 명령은 보고서에 들어가지 않습니다. 보고서에는 장비가 답한 프로그램 파일의 경로가 들어가고 홈 폴더는 ~로 적습니다.
fn registered_programs(cfg: &Config, device: &str) -> Vec<ProgramAsk> {
    cfg.items
        .iter()
        .filter(|item| item.kind == ItemKind::Program && cfg.item_device(item) == Some(device))
        .map(|item| ProgramAsk {
            name: item.name.clone(),
            command: item.command_name().to_string(),
        })
        .collect()
}

// 이번 점검에서 읽을 장비 하나입니다. asks는 그 장비에 물을 것의 묶음입니다(프로그램 항목은 설정 순서, 명령은 적힌 그대로). 물을 프로그램이 없고 떠 있는 것도 묻지 않으면 아무것도 실행하지 않고 구역만 적습니다.
struct DeviceJob<'a> {
    entry: &'a DeviceEntry,
    target: Target,
    asks: DeviceAsks,
}

// 읽으려 해 본 장비 하나의 결과입니다. 조회·규칙·보고서가 씁니다. exit_codes는 program.unread의 증거에 쓰는 "프로그램 이름 → failed의 종료 코드"입니다.
// deploy_read는 떠 있는 것을 물어 읽은 답과 그 장비가 답한 홈 둘(home, real_home)입니다. 조립(assemble_devices)이 꺼내 가고, 묻지 않았거나 장비를 읽지 못했으면 None입니다.
// token_folders, unread_folders, withheld_projects는 조립이 넘긴 것이고 결과(deploy_findings, carried_deploy_findings)가 읽습니다. 조립하지 않은 장비는 빈 값입니다.
// places는 ~로 줄이기 전의 실제 경로와 홈 둘이고 올릴 수 있는 줄의 칸(fill_updatable)이 읽습니다. 읽지 못했거나 셸을 띄우지 않은 장비는 빈 값입니다.
struct TriedDevice<'a> {
    entry: &'a DeviceEntry,
    section: DeviceSection,
    exit_codes: BTreeMap<String, i32>,
    places: RawPlaces,
    deploy_read: Option<(DeployRead, [String; 2])>,
    token_folders: BTreeMap<String, Vec<TokenFolder>>,
    unread_folders: BTreeMap<String, Vec<String>>,
    withheld_projects: Vec<String>,
}

// 점검 앞에서 한 번 읽어 둔 두 보고서입니다. 장비 경고의 끝 글, 떠 있는 것의 지난 칸과 지난 결과, 합치기가 같은 값을 봅니다. Err면 합칠 때 경고하고 새로 씁니다.
struct PreviousReports {
    personal: anyhow::Result<Option<Report>>,
    local: anyhow::Result<Option<Report>>,
}

impl PreviousReports {
    // 개인 보고서와 회사 보고서를 read_previous로 읽습니다.
    fn read(data_dir: &Path) -> PreviousReports {
        PreviousReports {
            personal: read_previous(data_dir, ReportFile::Personal),
            local: read_previous(data_dir, ReportFile::Local),
        }
    }

    // 그 구분의 보고서입니다. 개인이면 개인 보고서, 회사면 이 장비의 회사 보고서입니다.
    fn of(&self, scope: Scope) -> &anyhow::Result<Option<Report>> {
        match scope {
            Scope::Personal => &self.personal,
            Scope::Company => &self.local,
        }
    }

    // 그 장비의 구분인 보고서에 그 이름의 구역이 있고 checkedAt이 있으면 true입니다.
    fn read_before(&self, scope: Scope, name: &str) -> bool {
        let previous = self.of(scope);
        // 읽지 못한 보고서(Err)는 읽어 둔 것이 없는 것으로 봅니다. 합칠 때 새로 쓰므로 그 장비의 지난 결과도 남지 않습니다.
        let Ok(Some(report)) = previous else {
            return false;
        };
        report
            .devices
            .iter()
            .any(|section| section.name == name && section.checked_at.is_some())
    }

    // 그 장비의 구분인 보고서에서 그 이름의 구역이 가진 deploy 칸입니다.
    // 읽지 못한 보고서(Err)와 deploy가 없는 구역은 None입니다. 합칠 때 새로 쓰므로 지난 칸이 없는 것으로 봅니다.
    fn deploy_before(&self, scope: Scope, name: &str) -> Option<&DeploySection> {
        let previous = self.of(scope);
        let Ok(Some(report)) = previous else {
            return None;
        };
        report
            .devices
            .iter()
            .find(|section| section.name == name)
            .and_then(|section| section.deploy.as_ref())
    }

    // 그 장비의 구분인 보고서에서 그 이름의 구역이 가진 프로그램 줄입니다.
    // 읽지 못한 보고서(Err), 없는 보고서, 그 이름의 구역이 없는 보고서는 빈 목록입니다. 합칠 때 새로 쓰므로 지난 줄이 없는 것으로 봅니다.
    fn programs_before(&self, scope: Scope, name: &str) -> &[ProgramVersion] {
        let previous = self.of(scope);
        let Ok(Some(report)) = previous else {
            return &[];
        };
        report
            .devices
            .iter()
            .find(|section| section.name == name)
            .map_or(&[], |section| section.programs.as_slice())
    }

    // 그 장비의 구분인 보고서에서 그 이름의 구역이 가진 봇이 한 일입니다.
    // 읽지 못한 보고서(Err), 없는 보고서, 그 이름의 구역이나 칸이 없는 보고서는 빈 목록입니다.
    fn bot_log_before(&self, scope: Scope, name: &str) -> &[BotRecord] {
        let previous = self.of(scope);
        let Ok(Some(report)) = previous else {
            return &[];
        };
        report
            .devices
            .iter()
            .find(|section| section.name == name)
            .and_then(|section| section.bot_log.as_deref())
            .unwrap_or_default()
    }

    // 그 장비의 구분인 보고서에서 그 서버의 떠 있는 것 결과(프로그램 메뉴, host가 name, 이름이 deploy.)입니다.
    // 읽지 못한 보고서(Err)와 없는 보고서는 빈 목록입니다. 표시와 함께 둘 지난 결과를 고르는 carried_deploy_findings에 넘깁니다.
    fn deploy_results_before(&self, scope: Scope, name: &str) -> Vec<&Finding> {
        let previous = self.of(scope);
        let Ok(Some(report)) = previous else {
            return Vec::new();
        };
        report
            .findings
            .iter()
            .filter(|f| {
                f.menu == Menu::Program && f.host.as_deref() == Some(name) && is_deploy(&f.id)
            })
            .collect()
    }
}

// 보고서 하나를 읽습니다. 다른 종류의 보고서가 그 자리에 있으면 없는 것으로 봅니다.
fn read_previous(data_dir: &Path, file: ReportFile) -> anyhow::Result<Option<Report>> {
    Ok(read_report(data_dir, file)?.filter(|report| report.file == file))
}

// 읽을 장비를 설정의 장비 순서로 고릅니다. 옵션 device가 꺼졌으면 빈 목록입니다.
// 이 장비는 늘 셸로 읽습니다(오프라인이어도, 프로젝트를 골라도). 다른 장비는 읽을 수 있는 장비(ssh 별칭이 있고, 프로그램 항목이 있거나 떠 있는 것을 읽음)면
// 이 장비를 등록하지 않았어도 종류와 구분을 가리지 않고 ssh로 읽습니다. 다만 오프라인이거나 프로젝트를 고른 점검은 네트워크를 쓰지
// 않거나 일부만 보는 점검이라 다른 장비를 읽지 않습니다.
fn devices_to_read<'a>(cfg: &'a Config, options: &CheckOptions) -> Vec<DeviceJob<'a>> {
    if !options.device {
        return Vec::new();
    }
    let others = !options.offline && options.projects.is_empty();
    cfg.devices
        .iter()
        .filter_map(|entry| {
            // 이 장비인지와 별칭은 Config::way_to가 정한다.
            let target = match cfg.way_to(entry) {
                Way::This => Target::ThisDevice,
                Way::Ssh(alias) if others && cfg.is_readable_device(entry) => Target::Ssh {
                    alias: alias.to_string(),
                },
                _ => return None,
            };
            let programs = registered_programs(cfg, &entry.name);
            // 떠 있는 것은 ssh 별칭이 있는 개인 서버에만 묻습니다. 이 장비는 별칭이 적혀 있어도 묻지 않습니다(reads_deploy).
            let deploy = cfg.reads_deploy(entry);
            let mut asks = DeviceAsks {
                programs,
                deploy,
                uplog: false,
            };
            // 셸을 띄우는 장비에는 올리기의 기록도 묻습니다. 회사 서버와 그 ssh 별칭의 장비에는 묻지 않습니다. (설계 6.8, 결정 25)
            asks.uplog = asks.needs_shell() && !lands_on_company_server(cfg, entry);
            Some(DeviceJob {
                entry,
                target,
                asks,
            })
        })
        .collect()
}

// 장비마다 스레드 하나로 나란히 읽고, 결과와 경고를 설정 순서로 모읍니다.
// 물을 프로그램이 없고 떠 있는 것도 묻지 않는 장비는 셸을 띄우지 않고 줄이 없는 읽음 구역만 적습니다(두 시각은 지금). 그 장비에는 경고도 없습니다.
// 경고의 끝 글은 그 장비를 읽어 둔 결과가 이전 보고서에 있는지(previous.read_before)로 정합니다.
// 떠 있는 것의 읽은 답과 홈 둘은 구역을 만들기 전에 꺼내 deploy_read에 둡니다(take_deploy).
// 올리기의 기록을 읽은 답도 구역을 만들기 전에 꺼내(take_uplog) 구역의 update_log로 싣습니다. 셸을 띄우지 않은 장비의 구역에는 칸이 없습니다.
fn read_devices<'a>(
    jobs: Vec<DeviceJob<'a>>,
    reader: &DeviceReader,
    edge: &Edge,
    previous: &PreviousReports,
    now: DateTime<Utc>,
    warnings: &mut Vec<String>,
) -> Vec<TriedDevice<'a>> {
    // 이 단계에는 따로 시간 제한을 두지 않습니다.
    // read_device가 장비 하나를 85 + 12 × 프로그램 수초(떠 있는 것을 묻는 장비는 127 + 12 × 프로그램 수초) 안에 돌려주고, 조회의 시한은 이 단계가 끝난 뒤에 시작합니다.
    // 셸을 띄우는 장비는 올리기의 기록도 물으나, 회사 서버와 그 ssh 별칭의 장비는 기록을 묻지 않아 7초 적습니다.
    let reads: Vec<Option<DeviceRead>> = std::thread::scope(|scope| {
        // 스레드를 모두 먼저 띄운 뒤에 기다립니다. 하나씩 띄우고 기다리면 장비를 차례로 읽게 됩니다.
        let threads: Vec<_> = jobs
            .iter()
            .map(|job| {
                job.asks
                    .needs_shell()
                    .then(|| scope.spawn(move || reader(&job.target, &job.asks, edge)))
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| {
                thread.map(|thread| match thread.join() {
                    Ok(read) => read,
                    // 읽는 스레드가 죽었으면 그 panic을 그대로 올립니다.
                    Err(panic) => std::panic::resume_unwind(panic),
                })
            })
            .collect()
    });
    jobs.into_iter()
        .zip(reads)
        .map(|(job, read)| {
            let entry = job.entry;
            let (section, exit_codes, places, deploy_read) = match read {
                Some(mut read) => {
                    let read_before = previous.read_before(entry.scope, &entry.name);
                    warnings.extend(device_warnings(&entry.name, &read, read_before));
                    let deploy_read = take_deploy(&mut read);
                    let uplog = take_uplog(&mut read);
                    let (mut section, exit_codes, places) = device_section(&entry.name, read, now);
                    // 읽은 장비에만 칸이 있습니다. 닿지 못했거나 읽지 못한 장비의 구역(not_read)에는 칸이 없습니다.
                    section.update_log = uplog.as_ref().map(|read| log_section(read, now));
                    (section, exit_codes, places, deploy_read)
                }
                None => (
                    DeviceSection::read(&entry.name, now, None, Vec::new()),
                    BTreeMap::new(),
                    RawPlaces::default(),
                    None,
                ),
            };
            TriedDevice {
                entry,
                section,
                exit_codes,
                places,
                deploy_read,
                token_folders: BTreeMap::new(),
                unread_folders: BTreeMap::new(),
                withheld_projects: Vec::new(),
            }
        })
        .collect()
}

// 장비를 읽은 답에서 떠 있는 것의 읽은 답과 서버가 답한 홈 둘(home, real_home)을 꺼냅니다.
// 구역을 만들기(device_section) 전에 부릅니다. 묻지 않았거나 장비를 읽지 못했으면 None입니다.
fn take_deploy(read: &mut DeviceRead) -> Option<(DeployRead, [String; 2])> {
    let DeviceRead::Read(answer) = read else {
        return None;
    };
    let deploy = answer.deploy.take()?;
    Some((deploy, [answer.home.clone(), answer.real_home.clone()]))
}

// 장비를 읽은 답에서 올리기의 기록을 읽은 답을 꺼냅니다. 묻지 않았거나 장비를 읽지 못했으면 None입니다.
fn take_uplog(read: &mut DeviceRead) -> Option<LogRead> {
    let DeviceRead::Read(answer) = read else {
        return None;
    };
    answer.uplog.take()
}

// 경고의 끝 글입니다. 읽어 둔 결과가 있으면(read_before) 그대로 둔다고, 없으면 없다고 적습니다.
fn kept_ending(read_before: bool) -> &'static str {
    if read_before {
        "지난 결과를 그대로 둡니다"
    } else {
        "읽어 둔 결과가 없습니다"
    }
}

// 장비 하나의 경고 글입니다. 닿지 못함·읽지 못함 하나, 또는 끊김 → PATH → sh 차례입니다.
// 닿지 못함·읽지 못함의 끝 글은 read_before(읽어 둔 결과가 있는지)를 따릅니다. ssh의 마지막 줄(detail)은 가리지 않고 괄호에 넣고,
// 없으면 괄호째 뺍니다. 읽은 장비에서는 장비 쪽 까닭(답이 끊김, 셸의 PATH를 읽지 못함)으로 읽지 못한 줄만 세어 알립니다.
// 없음과 프로그램 하나의 읽지 못함은 그 줄이 보여 주므로 경고하지 않습니다.
fn device_warnings(name: &str, read: &DeviceRead, read_before: bool) -> Vec<String> {
    let end = kept_ending(read_before);
    let answer = match read {
        DeviceRead::Unreachable { reason, detail } => {
            let detail = detail
                .as_deref()
                .map(|detail| format!(" ({detail})"))
                .unwrap_or_default();
            return vec![format!(
                "경고: {name} 장비에 닿지 못했습니다. {}{detail} {end}",
                reason.sentence()
            )];
        }
        DeviceRead::Unread { reason } => {
            return vec![format!(
                "경고: {name} 장비에 닿았지만 읽지 못했습니다. {} {end}",
                reason.sentence()
            )];
        }
        DeviceRead::Read(answer) => answer,
    };
    // 그 까닭으로 읽지 못한 줄의 수입니다.
    let rows_with = |problem: ProgramProblem| {
        answer
            .programs
            .iter()
            .filter(|row| {
                matches!(&row.outcome, ProgramOutcome::Unread { problem: found, .. } if *found == problem)
            })
            .count()
    };
    let mut warnings = Vec::new();
    let cut = rows_with(ProgramProblem::Cut);
    if cut > 0 {
        warnings.push(format!(
            "경고: {name} 장비의 답이 중간에 끊겼습니다. 프로그램 {cut}개는 지난 결과를 그대로 둡니다"
        ));
    }
    // PATH를 읽었으면 이름만 적은 프로그램도 찾았으므로 경고하지 않습니다. 읽지 못했으면 첫 문장이 셸에 따라 다릅니다.
    let path_failed = match answer.shell_path {
        ShellPath::Ok => None,
        ShellPath::Failed => Some(format!(
            "경고: {name} 장비의 셸 시작 파일에서 PATH를 읽지 못했습니다."
        )),
        ShellPath::Unsupported => Some(format!(
            "경고: {name} 장비의 셸에서는 PATH를 읽어 오지 못합니다."
        )),
    };
    let no_path = rows_with(ProgramProblem::NoPath);
    if let Some(first) = path_failed
        && no_path > 0
    {
        warnings.push(format!(
            "{first} 이름만 적은 프로그램 {no_path}개는 지난 결과를 그대로 둡니다"
        ));
    }
    if matches!(answer.limiter, Limiter::Sh) {
        warnings.push(format!(
            "경고: {name} 장비에는 perl도 timeout도 없습니다. 멈춘 프로그램이 띄운 다른 프로세스는 끝내지 못할 수 있습니다"
        ));
    }
    warnings
}

// 장비는 읽었는데 떠 있는 것을 읽지 못했을 때의 경고 한 줄입니다. 가운데 문장은 state의 문장이고,
// 끝 글은 지난 칸에 readAt이 있는지(read_before)를 따릅니다. 장비 경고의 두 끝 글과 같은 글입니다.
// 읽었으면(read) 없습니다. no-docker이고 이을 프로젝트(declared)가 없고 읽어 둔 적도 없으면 조용히 넘어갑니다.
// (docker를 쓰지 않는 개인 서버에서 점검마다 같은 경고가 나오지 않게 하려는 것입니다)
fn deploy_warning(
    name: &str,
    state: DeployState,
    any_declared: bool,
    read_before: bool,
) -> Option<String> {
    let silent = state == DeployState::NoDocker && !any_declared && !read_before;
    if state == DeployState::Read || silent {
        return None;
    }
    Some(format!(
        "경고: {name} 서버에 떠 있는 것을 읽지 못했습니다. {} {}",
        state.sentence(),
        kept_ending(read_before)
    ))
}

// 올리기(update 명령)가 장비에 닿을 때 쓰는 Edge입니다. 점검의 길과 같은 곳(reach_edge, with_reach_env)에서 짓습니다.
// 환경 변수는 var로 읽습니다(명령은 std::env::var_os를 넘깁니다).
pub(crate) fn edge_from_env(home: &Path, var: impl Fn(&'static str) -> Option<OsString>) -> Edge {
    reach_edge(home, &CheckOptions::new().with_reach_env(var))
}

// 읽기가 바깥과 만나는 값(Edge)입니다. 셸의 HOME은 점검의 홈이고, 계정 이름·셸·ssh 설정 파일은 옵션의 값입니다.
// 셸을 정하지 않은 단위 시험은 /bin/sh로 읽습니다. 시험을 돌리는 계정의 셸과 그 시작 파일이 돌지 않게 하려는 것입니다.
fn reach_edge(home: &Path, opts: &CheckOptions) -> Edge {
    let user_shell = match &opts.user_shell {
        None if cfg!(test) => Some(OsString::from("/bin/sh")),
        shell => shell.clone(),
    };
    Edge {
        user: opts.user.clone(),
        user_shell,
        ssh_config: opts.ssh_config.clone(),
        ..Edge::new(home.to_path_buf())
    }
}

// 장비 하나를 읽은 값을 보고서의 구역으로 바꿉니다. 실패한(failed) 줄의 이름 → 종료 코드 표를 함께 돌려줍니다.
// 읽었으면 두 시각이 at이고 줄은 물은 차례 그대로입니다. 닿지 못했거나 읽지 못했으면 줄이 없는 구역이고 표는 빕니다.
// (그 장비의 지난 줄은 보고서를 합칠 때 지난 구역에서 가져옵니다)
// 경로는 그 장비의 홈을 ~로 줄여 적습니다(tidy_paths). 운영체제, 제한 장치, 홈, ssh의 마지막 줄, 종료 코드는 구역에 넣지 않습니다.
// 셋째 값은 ~로 줄이기 전의 실제 경로와 홈 둘입니다(RawPlaces). 올릴 수 있는 줄의 칸(fill_updatable)이 그것으로 고릅니다.
pub fn device_section(
    name: &str,
    read: DeviceRead,
    at: DateTime<Utc>,
) -> (DeviceSection, BTreeMap<String, i32>, RawPlaces) {
    let DeviceAnswer {
        home,
        real_home,
        shell_path,
        programs,
        ..
    } = match read {
        DeviceRead::Read(answer) => answer,
        DeviceRead::Unreachable { reason, .. } => {
            let section = DeviceSection::not_read(name, at, DeviceState::Unreachable, reason);
            return (section, BTreeMap::new(), RawPlaces::default());
        }
        DeviceRead::Unread { reason } => {
            let section = DeviceSection::not_read(name, at, DeviceState::Unread, reason);
            return (section, BTreeMap::new(), RawPlaces::default());
        }
    };
    let mut raw = RawPlaces {
        homes: [home.clone(), real_home.clone()],
        reals: BTreeMap::new(),
    };
    let homes = [home.as_str(), real_home.as_str()];
    // 찾은 파일의 자리(파일·실제 파일·설치 방법·다른 사본)를 줄에 담습니다. 파일을 모르면("") file은 null입니다.
    let placed = |row: ProgramVersion, place: Place| {
        let (file, real) = tidy_paths(&place.file, place.real.as_deref(), homes);
        let others = place
            .others
            .into_iter()
            .map(|other| {
                let (file, real) = tidy_paths(&other.file, other.real.as_deref(), homes);
                OtherCopy {
                    file,
                    real,
                    install: other.install,
                }
            })
            .collect();
        ProgramVersion {
            file: Some(file).filter(|file| !file.is_empty()),
            real,
            install: Some(place.install),
            others,
            ..row
        }
    };
    let mut rows = Vec::with_capacity(programs.len());
    let mut codes = BTreeMap::new();
    for read in programs {
        rows.push(match read.outcome {
            // 상태는 규칙이 채웁니다. 실제 경로를 알면 ~로 줄이기 전의 글을 따로 둡니다.
            ProgramOutcome::Version { version, place } => {
                if let Some(real) = &place.real {
                    raw.reals.insert(read.name.clone(), real.clone());
                }
                placed(
                    ProgramVersion {
                        version: Some(version),
                        read_at: Some(at),
                        ..ProgramVersion::new(&read.name, ProgramStatus::Unknown)
                    },
                    place,
                )
            }
            ProgramOutcome::Absent => ProgramVersion::new(&read.name, ProgramStatus::Absent),
            // 버전·최신·읽은 때는 비워 둡니다. 보고서를 합칠 때 같은 이름의 지난 줄에서 가져옵니다.
            ProgramOutcome::Unread {
                problem,
                exit_code,
                place,
            } => {
                if let Some(code) = exit_code {
                    codes.insert(read.name.clone(), code);
                }
                let row = ProgramVersion {
                    problem: Some(problem),
                    ..ProgramVersion::new(&read.name, ProgramStatus::Unread)
                };
                match place {
                    Some(place) => placed(row, place),
                    None => row,
                }
            }
        });
    }
    (
        DeviceSection::read(name, at, Some(shell_path), rows),
        codes,
        raw,
    )
}

// 장비가 답한 실제 경로를 ~로 줄이기 전의 글과 홈 둘(home, real_home)입니다. reals는 이번에 버전까지 읽힌 줄 가운데
// 실제 경로를 아는 줄의 이름 → 실제 경로입니다. 다듬어 모름이 된 경로의 줄은 들지 않습니다.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawPlaces {
    pub homes: [String; 2],
    pub reals: BTreeMap<String, String>,
}

// 줄마다 이 장비에서 system-ops가 올릴 수 있는지(updatable)를 채웁니다. 설치 방법이 있고 실제 경로를 아는 줄에만 넣습니다.
// update의 고르기와 같은 함수(update::able::updatable)에 ~로 줄이기 전의 실제 경로와 홈 둘을 넘깁니다.
fn fill_updatable(
    programs: &mut [ProgramVersion],
    cfg: &Config,
    device: &DeviceEntry,
    places: &RawPlaces,
    sources: &ProgramSources,
) {
    let homes = [places.homes[0].as_str(), places.homes[1].as_str()];
    for row in programs {
        let (Some(install), Some(real)) = (&row.install, places.reals.get(&row.name)) else {
            continue;
        };
        row.updatable = Some(updatable(
            cfg, device, &row.name, install, real, homes, sources,
        ));
    }
}

// 그 장비의 절대 경로가 홈 아래면 `~/…`로 줄입니다. 홈(home)으로 먼저, 그다음 실제 홈(real_home)으로 줄입니다.
// 홈 값이 비었거나 `/`뿐이면 그 값으로는 줄이지 않습니다. 모든 경로가 그 홈 아래로 보이기 때문입니다.
pub(crate) fn tilde_path(raw: &str, homes: [&str; 2]) -> String {
    homes
        .into_iter()
        .filter(|home| !home.trim_end_matches('/').is_empty())
        .fold(raw.to_string(), |path, home| {
            paths::collapse_home_with(&path, Path::new(home))
        })
}

// 파일과 실제 파일을 tilde_path로 줄입니다. 줄인 실제 파일이 비었거나 줄인 파일과 같으면 None입니다.
fn tidy_paths(file: &str, real: Option<&str>, homes: [&str; 2]) -> (String, Option<String>) {
    let file = tilde_path(file, homes);
    let real = real
        .map(|real| tilde_path(real, homes))
        .filter(|real| !real.is_empty() && *real != file);
    (file, real)
}

// 프로젝트 하나를 수집합니다. folder는 적어 둔 폴더를 푼 경로입니다(paths::stored_folder_path). 프로젝트의 finding은 아직 비어 있습니다.
// 순서는 폴더가 있는지 → 폴더를 열 수 있는지 → 원격이 바뀌었는지 → 무엇을 읽을지(resolve_base) → 읽기입니다.
// 폴더가 없거나 원격이 등록한 것과 다른 저장소면 lock 파일을 읽지 않고
// 점검하지 못한 줄(FolderMissing·RemoteChanged)과 그 까닭을 알리는 finding만 남깁니다.
// 기준 가지가 있으면 폴더 대신 저장소의 그 커밋을 읽습니다(작업 폴더와 저장소는 바꾸지 않습니다). 기준 가지를 읽을 수
// 없으면 폴더로 물러나지 않고 점검하지 못한 줄(Base…)과 project.base-missing finding을 남깁니다.
// 기준 가지를 적지 않았고 원격의 기본 가지도 모르면(또는 git 저장소가 아니면) 폴더 그대로 읽습니다.
// 읽다가 실패하면 경고하고, 점검하지 못한 줄(SkipReason::Unreadable)과 collect.failed finding을 남깁니다.
fn collect_project(
    cfg: &Config,
    project: &ProjectConfig,
    folder: &Path,
    home: &Path,
    now: DateTime<Utc>,
    warnings: &mut Vec<String>,
) -> ProjectResult {
    use anyhow::Context;
    if !folder.is_dir() {
        return skipped_project(
            project,
            SkipReason::FolderMissing,
            folder_missing_finding(project, now),
        );
    }
    // 오류 문구에는 절대 경로가 들어갈 수 있어서 보고서에는 넣지 않고 경고로만 돌려줍니다.
    // 보고서에는 "읽지 못했다"는 사실만 남겨, 화면을 다시 열어도 보이게 합니다.
    // 폴더를 열 수 없으면(권한 등) git도 들어가지 못해 저장소가 아닌 것처럼 보입니다. 원격이 바뀐 것이나 기준 가지를
    // 읽을 수 없는 것으로 잘못 알리지 않도록, 원격을 보기 전에 한 번 확인해 읽지 못한 프로젝트로 둡니다.
    if let Err(e) = std::fs::read_dir(folder)
        .with_context(|| format!("폴더를 읽을 수 없습니다: {}", folder.display()))
    {
        return unreadable_project(project, &e, now, warnings);
    }
    match remote_changed(project, folder) {
        Ok(false) => {}
        Ok(true) => {
            return skipped_project(
                project,
                SkipReason::RemoteChanged,
                remote_changed_finding(project, now),
            );
        }
        Err(e) => return unreadable_project(project, &e, now, warnings),
    }
    // 무엇을 읽을지 정합니다. git 요약은 기준 가지면 resolve_base가 준 것(읽은 가지), 폴더면 collect_git의 것입니다.
    // 기준 가지를 읽으면 그 저장소 폴더와 전체 커밋을 결과의 base에 옮겨 둡니다. (떠 있는 것과 견줄 때 씁니다)
    let (source, git, base) = match resolve_base(folder, project) {
        Ok(BaseRead::Tree { source, git }) => {
            let base = BaseCommit {
                repo: source.repo.clone(),
                commit: source.commit.clone(),
            };
            (Source::Tree(source), Some(git), Some(base))
        }
        Ok(BaseRead::Folder) => match collect_git(folder) {
            Ok(git) => (Source::Folder(folder.to_path_buf()), git, None),
            Err(e) => return unreadable_project(project, &e, now, warnings),
        },
        Ok(BaseRead::Unreadable { reason, branch }) => {
            return skipped_project(
                project,
                base_skip_reason(reason),
                base_missing_finding(project, reason, &branch, now),
            );
        }
        Err(e) => return unreadable_project(project, &e, now, warnings),
    };
    // 커밋의 파일 내용이 저장소에 없으면(부분 복제) 목록에서 오류가 나서, 빈 결과가 아니라 읽지 못한 프로젝트가 됩니다.
    let stack = match detect_stack(&source) {
        Ok(stack) => stack,
        Err(e) => return unreadable_project(project, &e, now, warnings),
    };
    // 레지스트리 설정(.npmrc 등)은 읽는 곳과 프로젝트 폴더(작업 폴더)의 것을 함께 봅니다. (커밋을 읽을 때도 폴더의 것을 씁니다)
    // 사용자 홈의 ~/.npmrc도 비공개 scope를 정할 수 있어서 홈 폴더를 함께 넘깁니다.
    let packages = parse_lockfiles(
        &source,
        folder,
        &stack.lockfiles,
        &cfg.security.private_name_patterns,
        home,
    );
    ProjectResult {
        project: project.clone(),
        kind: project.kind.unwrap_or_default(),
        stack,
        git,
        packages,
        findings: Vec::new(),
        skipped: None,
        base,
    }
}

// 복사본을 두는 프로젝트 하나를 읽습니다(8.5의 표). 쓰지 않습니다. 상태 파일에 줄이 없는 프로젝트는 checkable_projects가 걸러 여기 오지 않습니다.
// "복사본이 있다"는 넷이 모두 참입니다(결정 27): 상태가 이 설정의 것이고 그 줄의 주소가 설정의 주소와 글자 그대로 같다, copies와 그 폴더가 진짜 폴더다(place::readable), 가지 이름이 정해진다, 그 가지가 커밋으로 풀린다(read_copy).
// 하나라도 아니면 읽지 않고 점검하지 못한 줄과 project.copy-missing을 냅니다. 다른 설정의 것이거나 깨진 상태에서는 줄이 없어(Seen::line이 None) 늘 이 갈래이고 sync-failed도 없습니다.
fn collect_copy(
    project: &ProjectConfig,
    cfg: &Config,
    seen: &Seen,
    env: &RunEnv,
) -> anyhow::Result<ProjectResult> {
    let line = seen.line(&project.name);
    let failed = line.and_then(|line| line.reason);
    let read = match (
        line.and_then(|line| line.url.as_deref()),
        project.remote.as_deref(),
    ) {
        (Some(fetched), Some(remote)) if fetched == remote => {
            crate::copy::place::readable(env.data_dir, &project.name).and_then(|copy| {
                read_copy(&copy, project.base.as_deref(), remote).map(|read| (copy, read, remote))
            })
        }
        _ => None,
    };
    let Some((copy, read, remote)) = read else {
        let mut row = skipped_project(
            project,
            SkipReason::BaseNotFetched,
            copy_missing_finding(project, env.now),
        );
        // 없는 갈래에서 first-sync는 내지 않습니다(copy-missing의 안내가 같은 일을 시킵니다).
        if let Some(reason) = failed.filter(|reason| *reason != Reason::FirstSync) {
            row.findings
                .push(sync_failed_finding(project, reason, env.now));
        }
        return Ok(row);
    };
    // 등록한 하위 폴더가 그 커밋에 없으면 빈 프로젝트로 읽지 않습니다. 오류로 돌려 읽지 못한 줄(collect.failed)이 되게 합니다.
    let prefix = project
        .subdir
        .as_deref()
        .unwrap_or("")
        .trim_matches('/')
        .to_string();
    if !prefix.is_empty() && !has_folder(&copy, &read.commit, &prefix)? {
        anyhow::bail!("깨끗한 복사본의 기준 가지에 등록한 하위 폴더가 없습니다");
    }
    let source = Source::Tree(TreeSource {
        repo: copy.clone(),
        commit: read.commit.clone(),
        prefix,
    });
    let stack = detect_stack(&source)?;
    // 레지스트리 설정을 읽는 작업 폴더의 자리에도 복사본의 폴더를 줍니다(풀어 둔 파일이 없어 읽히는 것이 없습니다).
    let packages = parse_lockfiles(
        &source,
        &copy,
        &stack.lockfiles,
        &cfg.security.private_name_patterns,
        env.home,
    );
    // head는 맞추기의 줄이 찍는 짧은 커밋과 같은 앞 7자(결정 20), remotes는 복사본의 설정이 아니라 등록한 주소입니다.
    let git = GitInfo {
        branch: Some(read.branch),
        head: Some(read.commit.chars().take(7).collect()),
        remotes: vec![classify_remote("origin", remote)],
        last_commit_at: read.last_commit_at,
        from: ReadFrom::RemoteBase,
        fetched_at: read.fetched_at,
    };
    // 마지막으로 해 본 것이 실패였으면(까닭이 무엇이든) 지난 복사본으로 점검한 줄에 그것을 더합니다.
    let findings = failed
        .map(|reason| sync_failed_finding(project, reason, env.now))
        .into_iter()
        .collect();
    Ok(ProjectResult {
        project: project.clone(),
        kind: project.kind.unwrap_or_default(),
        stack,
        git: Some(git),
        packages,
        findings,
        skipped: None,
        base: Some(BaseCommit {
            repo: copy,
            commit: read.commit,
        }),
    })
}

// 점검하지 못한 프로젝트의 결과입니다. 스택·git·패키지와 기준 가지의 자리(base)는 비어 있고, finding은 그 까닭을 알리는 것 하나입니다.
fn skipped_project(project: &ProjectConfig, reason: SkipReason, finding: Finding) -> ProjectResult {
    ProjectResult {
        project: project.clone(),
        kind: project.kind.unwrap_or_default(),
        stack: StackInfo::default(),
        git: None,
        packages: Vec::new(),
        findings: vec![finding],
        skipped: Some(reason),
        base: None,
    }
}

// 읽다가 실패한 프로젝트입니다. 오류 글(경로가 들어 있을 수 있음)은 경고로만 남깁니다.
fn unreadable_project(
    project: &ProjectConfig,
    error: &anyhow::Error,
    now: DateTime<Utc>,
    warnings: &mut Vec<String>,
) -> ProjectResult {
    warnings.push(format!("경고: {}: {error:#}", project.name));
    skipped_project(
        project,
        SkipReason::Unreadable,
        collect_failed_finding(project, now),
    )
}

// 폴더의 원격이 등록한 원격과 다른 저장소인지 봅니다. 원격은 등록할 때와 같은 규칙으로 고릅니다.
// origin이 있으면 그것, 없으면 하나뿐인 원격입니다. 원격이 여럿이고 origin이 없으면, 그 가운데 등록한 원격과
// 같은 저장소가 있을 때만 같다고 봅니다. (등록할 때 사용자가 그 가운데 하나를 이름으로 골랐기 때문입니다)
// 원격 없이 등록한 폴더에 원격이 생긴 것, 원격이 있던 폴더에서 원격이 없어진 것도 다른 것입니다.
// 원격은 이 프로젝트의 저장소의 것(project_remotes)이고, 폴더의 파일은 훑지 않습니다.
// 등록할 때(inspect_folder)처럼 이름 순으로 두고 이름마다 하나만 남긴 뒤 고릅니다.
fn remote_changed(project: &ProjectConfig, folder: &Path) -> anyhow::Result<bool> {
    let mut remotes: Vec<FolderRemote> = project_remotes(folder, project)?
        .into_iter()
        .map(|r| FolderRemote {
            name: r.name,
            url: r.url,
        })
        .collect();
    remotes.sort_by(|a, b| a.name.cmp(&b.name));
    remotes.dedup_by(|a, b| a.name == b.name);
    let registered = project.remote.as_deref();
    Ok(match pick_remote(&remotes, None) {
        RemotePick::One(remote) => !same_repository(registered, Some(&remote.url)),
        RemotePick::None => !same_repository(registered, None),
        RemotePick::Choose(remotes) => !remotes
            .iter()
            .any(|remote| same_repository(registered, Some(&remote.url))),
    })
}

// 등록한 폴더가 없어 건너뛴 프로젝트의 finding입니다. 글에는 실제 경로를 넣지 않습니다.
fn folder_missing_finding(project: &ProjectConfig, now: DateTime<Utc>) -> Finding {
    Finding::new(
        &format!("project.folder-missing:{}", project.name),
        project.scope,
        Menu::Project,
        Severity::Medium,
        Category::Inventory,
        "등록한 폴더를 찾을 수 없음",
        now,
    )
    .with_project(&project.name)
    .with_suggestion(&format!(
        "system-ops project edit {} --path <폴더> 로 고치거나 등록을 지우세요",
        project.name
    ))
}

// 읽을 수 있는 깨끗한 복사본이 없어 건너뛴 프로젝트의 finding입니다.
fn copy_missing_finding(project: &ProjectConfig, now: DateTime<Utc>) -> Finding {
    Finding::new(
        &format!("project.copy-missing:{}", project.name),
        project.scope,
        Menu::Project,
        Severity::Medium,
        Category::Inventory,
        "깨끗한 복사본이 없음",
        now,
    )
    .with_project(&project.name)
    .with_suggestion(&format!("system-ops project sync {}", project.name))
}

// 깨끗한 복사본을 마지막으로 받아 오지 못한 프로젝트의 finding입니다. 근거는 정해진 까닭의 글 한 줄뿐입니다(git과 ssh가 찍은 글은 어디에도 없습니다).
fn sync_failed_finding(project: &ProjectConfig, reason: Reason, now: DateTime<Utc>) -> Finding {
    Finding::new(
        &format!("project.sync-failed:{}", project.name),
        project.scope,
        Menu::Project,
        Severity::Medium,
        Category::Inventory,
        "깨끗한 복사본을 받아 오지 못함",
        now,
    )
    .with_project(&project.name)
    .with_evidence(vec![reason.text().to_string()])
    .with_suggestion(&format!("system-ops project sync {}", project.name))
}

// 폴더의 원격이 달라져 건너뛴 프로젝트의 finding입니다. 글에는 실제 주소를 넣지 않습니다.
// (개인 보고서에 회사 저장소의 이름이 들어가면 안 되기 때문입니다)
fn remote_changed_finding(project: &ProjectConfig, now: DateTime<Utc>) -> Finding {
    Finding::new(
        &format!("project.remote-changed:{}", project.name),
        project.scope,
        Menu::Project,
        Severity::Medium,
        Category::Inventory,
        "폴더의 원격 주소가 등록한 것과 다름",
        now,
    )
    .with_project(&project.name)
    .with_suggestion(&format!(
        "system-ops project edit {} --reread 로 다시 읽거나 등록을 지우세요",
        project.name
    ))
}

// 기준 가지를 읽을 수 없는 까닭에 맞는, 점검하지 못한 까닭입니다.
fn base_skip_reason(reason: BaseUnreadable) -> SkipReason {
    match reason {
        BaseUnreadable::NotFetched => SkipReason::BaseNotFetched,
        BaseUnreadable::NoLocalBranch => SkipReason::BaseBranchMissing,
        BaseUnreadable::NotGit => SkipReason::BaseNotGit,
        BaseUnreadable::SubdirMissing => SkipReason::BaseSubdirMissing,
    }
}

// 기준 가지를 읽을 수 없어 건너뛴 프로젝트의 finding입니다. 제목과 안내는 까닭마다 다르고,
// 근거는 찾으려던 가지 이름 하나입니다. (경로와 원격 주소는 넣지 않습니다)
fn base_missing_finding(
    project: &ProjectConfig,
    reason: BaseUnreadable,
    branch: &str,
    now: DateTime<Utc>,
) -> Finding {
    let (title, suggestion) = match reason {
        BaseUnreadable::NotFetched => (
            "받아 둔 기준 가지가 없음",
            "그 폴더에서 git fetch를 한 뒤 다시 점검하세요",
        ),
        BaseUnreadable::NoLocalBranch => ("그 이름의 가지가 없음", "기준 가지를 다시 적으세요"),
        BaseUnreadable::NotGit => (
            "git 저장소가 아니라 기준 가지를 읽을 수 없음",
            "기준 가지를 지우거나 폴더를 다시 등록하세요",
        ),
        BaseUnreadable::SubdirMissing => (
            "기준 가지에 이 폴더가 없음",
            "기준 가지를 확인하거나 폴더를 다시 등록하세요",
        ),
    };
    Finding::new(
        &format!("project.base-missing:{}", project.name),
        project.scope,
        Menu::Project,
        Severity::Medium,
        Category::Inventory,
        title,
        now,
    )
    .with_project(&project.name)
    .with_evidence(vec![format!("기준 가지: {branch}")])
    .with_suggestion(suggestion)
}

// 읽지 못해 건너뛴 프로젝트의 finding입니다. 오류 글(경로가 들어 있음)은 넣지 않습니다.
fn collect_failed_finding(project: &ProjectConfig, now: DateTime<Utc>) -> Finding {
    Finding::new(
        &format!("collect.failed:{}", project.name),
        project.scope,
        Menu::Project,
        Severity::Low,
        Category::Inventory,
        "프로젝트를 읽지 못해 건너뜀",
        now,
    )
    .with_project(&project.name)
    .with_suggestion("터미널에서 system-ops check를 실행하면 이유가 경고로 보입니다")
}

// 조회 단계가 읽은 장비 하나에서 보는 것입니다. latest를 채우려고 줄을 고칠 수 있게 빌립니다.
struct DeviceLookup<'a> {
    // 그 장비의 줄입니다. absent·unread 줄은 묻지 않습니다.
    programs: &'a mut [ProgramVersion],
    // 그 장비의 구분입니다. 쓴 출처를 이 구분의 보고서에 적습니다.
    scope: Scope,
    // 그 장비의 프로그램 항목으로 만든 읽는 곳 표입니다.
    sources: &'a ProgramSources,
}

// 공개 정보를 조회하고 플러그인을 점검합니다.
// devices는 이번에 읽은 장비들입니다. 닿지 못했거나 읽지 못한 장비는 들어 있지 않습니다.
// private_patterns는 이 장비의 비공개 이름 패턴입니다. 프로그램의 취약점을 물을 때 나가는 이름을 한 번 더 거릅니다.
// 반환값은 (조회 결과, 플러그인 상태, 출처별 조회 기록)입니다.
fn lookup_phase(
    cfg: &Config,
    projects: &[ProjectResult],
    devices: &mut [DeviceLookup],
    private_patterns: &[String],
    env: &RunEnv,
    warnings: &mut Vec<String>,
) -> anyhow::Result<(Lookups, Vec<PluginStatus>, Vec<LookupStatus>)> {
    let (options, now) = (env.options, env.now);
    // GitHub 토큰 파일은 클라이언트를 짓는 여기서 한 번만 읽습니다. 오프라인이면 읽지 않고 없는 것으로 봅니다.
    let read = if options.offline {
        TokenFile::Absent
    } else {
        token::read(env.token_file)
    };
    // (클라이언트, 토큰 파일이 있는 실행인가, 있는데 쓰지 않는 까닭)입니다.
    let (http, token_file, unusable) = match read {
        TokenFile::Absent => (Http::new()?, false, None),
        TokenFile::Unusable(why) => (Http::new()?, true, Some(why)),
        TokenFile::Ready(token) => (Http::with_token(token)?, true, None),
    };
    let cache = Cache::new(env.data_dir.join("cache"), now);
    // 주소 끝의 `/`를 정리한 복사본을 씁니다.
    let sources = cfg.sources.normalized();
    let mut net = Net::new(&http, &cache, &sources, options.offline, now);
    // 쓸 수 없는 토큰 파일은 토큰을 붙일 물음이 없는 실행에서도 까닭을 남깁니다.
    if let Some(why) = unusable {
        net.record_failure(GITHUB_TOKEN, why.failure());
    }
    // 이 시각이 지나면 남은 네트워크 요청은 건너뜁니다.
    net.deadline = Some(Instant::now() + options.deadline);

    let mut lookups = lookup_projects(&mut net, projects);
    // 프로그램 최신 버전은 장비마다 그 장비의 표로 묻되 같은 cycles 맵을 함께 씁니다(같은 endoflife 제품은 한 번만 가져옵니다).
    // 장비의 줄은 그 장비의 구분인 보고서에만 들어가므로 출처도 그 구분에 적습니다.
    for device in devices.iter_mut() {
        note_program_sources(
            device.programs,
            device.scope,
            device.sources,
            token_file,
            &mut lookups.used,
        );
        fill_program_latest(
            &mut net,
            device.programs,
            &mut lookups.cycles,
            device.sources,
        );
    }
    let plugins = check_items(
        cfg,
        options,
        env.home,
        &mut net,
        &mut lookups.used,
        warnings,
    );
    // 최신 조회가 끝난 뒤에 한 번, 설치 버전이 읽어 둔 최신보다 높은 줄이 있는 곳(npm, GitHub 릴리스)을 다시 묻습니다.
    // 읽은 모든 장비의 줄을 함께 넘겨, 같은 곳을 읽는 다른 장비의 줄도 새로 읽은 값을 갖습니다.
    let mut rows: Vec<(&mut [ProgramVersion], &ProgramSources)> = devices
        .iter_mut()
        .map(|d| (&mut *d.programs, d.sources))
        .collect();
    refetch_ahead(&mut net, &mut rows);
    // 조회 단계의 맨 끝은 프로그램의 취약점 조회입니다. 시한이 모자라면 최신이 아니라 이쪽이 잘립니다.
    lookups.program_vulns =
        lookup_program_vulns(&mut net, devices, private_patterns, &mut lookups.used);

    // 조회 중 모인 경고를 넘기고, 기록을 꺼냅니다.
    warnings.append(&mut net.warnings);
    Ok((lookups, plugins, net.statuses))
}

// 프로젝트의 공개 정보(런타임 지원 기간, 공개 패키지 취약점, 프레임워크 최신 버전)를 조회합니다.
fn lookup_projects(net: &mut Net, projects: &[ProjectResult]) -> Lookups {
    let mut lookups = Lookups::default();
    lookups.cycles = lookup_runtime_cycles(net, projects, &mut lookups.used);
    lookup_vulnerabilities(net, projects, &mut lookups);
    lookups.latest = lookup_framework_versions(net, projects, &mut lookups.used);
    lookups
}

// 버전이 고정된 파일에서 읽은 런타임의 endoflife cycle을 제품마다 한 번씩 가져옵니다.
// 그런 런타임이 있는 프로젝트의 범위에 endoflife를 적습니다.
fn lookup_runtime_cycles(
    net: &mut Net,
    projects: &[ProjectResult],
    used: &mut UsedSources,
) -> HashMap<String, Vec<Cycle>> {
    let mut products: Vec<&'static str> = Vec::new();
    for project in projects {
        for runtime_ref in &project.stack.runtimes {
            if !is_pinned_source(&runtime_ref.source) {
                continue;
            }
            used.add(project.project.scope, ENDOFLIFE);
            let product = endoflife_product(runtime_ref.runtime);
            if !products.contains(&product) {
                products.push(product);
            }
        }
    }
    let mut cycles = HashMap::new();
    for product in products {
        if let Some(list) = fetch_cycles(net, product) {
            cycles.insert(product.to_string(), list);
        }
    }
    cycles
}

// 공개 패키지의 취약점을 OSV에서 찾고, 찾은 CVE의 KEV·EPSS를 가져옵니다.
// 비공개 패키지는 OSV 요청에 넣지 않습니다.
fn lookup_vulnerabilities(net: &mut Net, projects: &[ProjectResult], lookups: &mut Lookups) {
    let all: Vec<&Package> = projects.iter().flat_map(|p| &p.packages).collect();
    // 어느 프로젝트에서든 비공개로 표시된 (생태계, 이름, 버전)은 이름을 밖으로 보내지 않습니다.
    let private_keys: HashSet<PackageKey> =
        all.iter().filter(|p| p.private).map(|p| p.key()).collect();
    let public: Vec<Package> = all
        .into_iter()
        .filter(|p| !p.private && !private_keys.contains(&p.key()))
        .cloned()
        .collect();

    lookups.vulns = lookup_vulns(net, &public);
    note_vuln_sources(projects, &private_keys, &lookups.vulns, &mut lookups.used);

    // 찾은 CVE 번호만 모읍니다. (BTreeSet: 중복 없이 정렬된 채로 모읍니다)
    let cves: std::collections::BTreeSet<String> = lookups
        .vulns
        .values()
        .flatten()
        .flat_map(|group| group.cves.iter().cloned())
        .collect();
    // 취약점이 하나도 없으면 KEV 목록을 받을 이유가 없습니다.
    if cves.is_empty() {
        return;
    }
    let cves: Vec<String> = cves.into_iter().collect();
    lookups.kev = fetch_kev(net);
    lookups.epss = fetch_epss(net, &cves);
}

// 프레임워크 (생태계, 이름)마다 최신 버전을 한 번씩 가져옵니다.
// 이름은 manifest 탐지가 미리 정해 둔 공개 프레임워크 목록에서만 나옵니다.
// 프레임워크가 있는 프로젝트의 범위에 그 생태계의 레지스트리를 적습니다.
fn lookup_framework_versions(
    net: &mut Net,
    projects: &[ProjectResult],
    used: &mut UsedSources,
) -> HashMap<(Ecosystem, String), String> {
    let mut wanted: Vec<(Ecosystem, String)> = Vec::new();
    for project in projects {
        for dep in &project.stack.frameworks {
            let Some(ecosystem) = framework_ecosystem(&dep.source) else {
                continue;
            };
            if let Some(registry) = registry_source(ecosystem) {
                used.add(project.project.scope, registry);
            }
            let key = (ecosystem, dep.name.clone());
            if !wanted.contains(&key) {
                wanted.push(key);
            }
        }
    }
    let mut latest = HashMap::new();
    for (ecosystem, name) in wanted {
        let version = match ecosystem {
            Ecosystem::Npm => npm_latest(net, &name),
            Ecosystem::PyPI => pypi_latest(net, &name),
            Ecosystem::Packagist => packagist_latest(net, &name),
            // framework_ecosystem이 돌려주지 않는 생태계입니다.
            Ecosystem::Go | Ecosystem::CratesIo => None,
        };
        if let Some(version) = version {
            latest.insert((ecosystem, name), version);
        }
    }
    latest
}

// 범위마다 취약점 조회 출처를 적습니다. 공개 패키지가 있으면 osv, 그 패키지에서 CVE가 나왔으면 kev·epss입니다.
// (kev·epss는 CVE가 있을 때만 묻습니다. lookup_vulnerabilities와 같은 기준입니다)
fn note_vuln_sources(
    projects: &[ProjectResult],
    private_keys: &HashSet<PackageKey>,
    vulns: &HashMap<PackageKey, Vec<VulnGroup>>,
    used: &mut UsedSources,
) {
    for project in projects {
        let scope = project.project.scope;
        let public = project
            .packages
            .iter()
            .filter(|p| !p.private && !private_keys.contains(&p.key()));
        for package in public {
            used.add(scope, OSV);
            // is_some_and: 값이 있고 조건이 맞을 때만 true입니다. (이 패키지에서 CVE가 하나라도 나왔는지)
            let has_cve = vulns
                .get(&package.key())
                .is_some_and(|list| list.iter().any(|v| !v.cves.is_empty()));
            if has_cve {
                used.add(scope, KEV);
                used.add(scope, EPSS);
            }
        }
    }
}

// 장비 하나의 프로그램이 쓴 최신 버전 출처를 그 장비의 구분(scope)에 적습니다. (장비의 줄은 그 구분의 보고서에만 들어갑니다)
// fill_program_latest처럼 이번에 버전을 읽은 줄만 묻습니다. 없음·읽지 못함 줄은 지난 버전이 남아 있어도 묻지 않습니다.
// 출처도 fill_program_latest와 같게 줄의 이름과 설치 방법으로 고릅니다. (ProgramSources::pick)
// token_file은 "토큰 파일이 있는 실행인가"입니다(쓸 수 없는 파일도 있음입니다). 참이면 GitHub 릴리스를 읽는 줄에서 github-token도 함께 적습니다.
fn note_program_sources(
    programs: &[ProgramVersion],
    scope: Scope,
    sources: &ProgramSources,
    token_file: bool,
    used: &mut UsedSources,
) {
    for program in programs.iter().filter(|p| {
        !matches!(p.status, ProgramStatus::Absent | ProgramStatus::Unread) && p.version.is_some()
    }) {
        let source = match sources.pick(&program.name, program.install_kind()) {
            ProgramSource::Npm(_) => NPM,
            ProgramSource::EndOfLife(_) => ENDOFLIFE,
            ProgramSource::GithubRelease(_) => {
                if token_file {
                    used.add(scope, GITHUB_TOKEN);
                }
                GITHUB
            }
            ProgramSource::Unknown => continue,
        };
        used.add(scope, source);
    }
}

// 읽은 장비의 프로그램 가운데 물을 수 있는 줄의 취약점을 OSV에 한 번에 묻고, 찾은 CVE의 KEV·EPSS를 가져옵니다.
// 물을 줄은 vuln_key가 정합니다. 그 줄이 있는 구분에 osv를, 그 줄에서 CVE가 나왔으면 kev·epss를 적습니다(조회가 실패해도, 오프라인이어도).
// 여러 장비가 같은 (이름, 버전)을 깔았으면 한 번만 묻습니다. 요청에 장비 이름과 구분은 없습니다.
fn lookup_program_vulns(
    net: &mut Net,
    devices: &[DeviceLookup],
    private_patterns: &[String],
    used: &mut UsedSources,
) -> ProgramVulns {
    let mut asked: Vec<(Scope, PackageKey)> = Vec::new();
    for device in devices {
        for program in device.programs.iter() {
            if let Some(key) = vuln_key(program, device.sources, private_patterns) {
                used.add(device.scope, OSV);
                asked.push((device.scope, key));
            }
        }
    }
    if asked.is_empty() {
        return ProgramVulns::default();
    }
    let mut seen: HashSet<&PackageKey> = HashSet::new();
    let packages: Vec<Package> = asked
        .iter()
        .map(|(_, key)| key)
        .filter(|key| seen.insert(*key))
        .map(|key| Package {
            ecosystem: key.ecosystem,
            name: key.name.clone(),
            version: key.version.clone(),
            source: String::new(),
            private: false,
        })
        .collect();
    let answers = ask_vulns(net, &packages);

    for (scope, key) in &asked {
        let has_cve = answers
            .get(key)
            .is_some_and(|answer| answer.groups().iter().any(|group| !group.cves.is_empty()));
        if has_cve {
            used.add(*scope, KEV);
            used.add(*scope, EPSS);
        }
    }
    let cves: std::collections::BTreeSet<String> = answers
        .values()
        .flat_map(|answer| answer.groups())
        .flat_map(|group| group.cves.iter().cloned())
        .collect();
    let mut vulns = ProgramVulns {
        answers,
        ..ProgramVulns::default()
    };
    // 찾은 CVE가 없으면 KEV 목록을 받을 이유가 없습니다.
    if !cves.is_empty() {
        let cves: Vec<String> = cves.into_iter().collect();
        vulns.kev = fetch_kev(net);
        vulns.epss = fetch_epss(net, &cves);
    }
    vulns
}

// 이 장비의 항목(Config::checked_items) 가운데 프로그램이 아닌 것(도구, Claude 플러그인, 마켓플레이스, 스킬)을 점검합니다.
// 이 장비를 등록하지 않았으면 하나도 점검하지 않고, 다른 장비의 항목도 점검하지 않습니다. 줄의 구분은 그 항목의 구분(Config::item_scope, 없으면 회사)이라서
// 회사 항목의 줄과 결과는 회사 보고서에만 들어갑니다. 줄은 설정에 등록한 항목에서만 만들고, 깔려 있는 것을 훑지 않습니다.
// 줄의 장비(device)는 이 장비 이름입니다.
// 순서는 종류 순(도구, Claude 플러그인, 마켓플레이스, 스킬), 같은 종류 안에서는 이름 순입니다.
// 스킬은 공개 정보 조회(github)를 한 가지 쓰므로 조회(net)와 출처 기록(used)을 받습니다. 오프라인이면 원격과 견주지 않습니다.
// 도구·마켓플레이스의 원격 비교(ls-remote)도 조회의 시한(net.deadline)을 따릅니다. 지났으면 접속하지 않고 NotChecked입니다.
fn check_items(
    cfg: &Config,
    options: &CheckOptions,
    home: &Path,
    net: &mut Net,
    used: &mut UsedSources,
    warnings: &mut Vec<String>,
) -> Vec<PluginStatus> {
    // 점검할 항목을 한 번 골라 세 갈래(도구, Claude, 스킬)에 같은 목록을 넘깁니다.
    let items = cfg.checked_items();
    // 도구와 마켓플레이스의 원격 비교는 오프라인이거나 비교를 끈 옵션이면 하지 않고, 조회와 같은 점검 시한이 지나면 남은 것을 건너뜁니다.
    let mut gate = RemoteGate::new(!options.offline && options.compare_remotes, net.deadline);
    let mut statuses: Vec<PluginStatus> = items
        .iter()
        .filter(|item| item.kind == ItemKind::Tool)
        .map(|item| {
            let scope = cfg.item_scope(item).unwrap_or(Scope::Company);
            check_tool(item, scope, home, &mut gate, warnings)
        })
        .collect();
    statuses.extend(check_claude_items(
        cfg,
        &items,
        options.claude_config_env.clone(),
        home,
        &mut gate,
        warnings,
    ));
    // 시한 때문에 건너뛴 비교가 있었으면 점검마다 한 번만 알립니다.
    if gate.skipped() {
        warnings.push(REMOTE_DEADLINE_SKIPPED.to_string());
    }
    statuses.extend(check_skill_items(cfg, &items, home, net, used, warnings));
    // 종류의 자리(kind_rank) → 이름 순으로 놓습니다.
    statuses.sort_by(|a, b| {
        kind_rank(a.kind)
            .cmp(&kind_rank(b.kind))
            .then_with(|| a.name.cmp(&b.name))
    });
    // 줄은 이 장비의 항목(checked_items)에서만 생기므로 장비 이름을 여기서 한 번에 찍습니다. 생성자는 장비를 받지 않습니다.
    if let Some(device) = cfg.this_device() {
        for status in &mut statuses {
            status.device = device.name.clone();
        }
    }
    statuses
}

// 보고서에서 그 종류가 보이는 자리입니다. (ItemKind::ALL의 순서: 프로그램, 도구, Claude 플러그인, 마켓플레이스, 스킬)
fn kind_rank(kind: ItemKind) -> usize {
    ItemKind::ALL
        .iter()
        .position(|k| *k == kind)
        .unwrap_or(ItemKind::ALL.len())
}

// 프로젝트마다 원격 주소의 토큰 점검과 런타임·취약점·프레임워크 규칙을 대어 finding을 채웁니다.
// 점검하지 못한 프로젝트는 그 까닭을 알리는 결과만 두고 규칙을 대지 않습니다.
fn apply_project_rules(projects: &mut [ProjectResult], lookups: &Lookups, now: DateTime<Utc>) {
    for project in projects.iter_mut().filter(|p| p.skipped.is_none()) {
        // 모을 때 이미 붙은 결과(복사본의 project.sync-failed)는 남깁니다. 폴더를 읽은 줄은 여기까지 결과가 없습니다.
        let mut findings = std::mem::take(&mut project.findings);
        findings.extend(evaluate_project(
            &ProjectContext {
                project: project.project_ref(),
                git: project.git.as_ref(),
            },
            now,
        ));
        findings.extend(lookup_rule_findings(project, lookups, now));
        project.findings = findings;
    }
}

// 조회 결과로 내는 프로젝트 규칙(런타임·취약점·프레임워크)입니다. 원격 주소의 토큰 점검(evaluate_project)은 넣지 않습니다.
fn lookup_rule_findings(
    project: &ProjectResult,
    lookups: &Lookups,
    now: DateTime<Utc>,
) -> Vec<Finding> {
    let target = project.project_ref();
    let mut findings = runtime_findings(
        &target,
        &project.stack,
        &lookups.cycles,
        now.date_naive(),
        now,
    );
    findings.extend(vuln_findings(
        &target,
        &project.packages,
        &lookups.vulns,
        &lookups.kev,
        &lookups.epss,
        now,
    ));
    findings.extend(framework_findings(
        &target,
        &project.stack,
        &project.packages,
        &lookups.latest,
        now,
    ));
    findings
}

// 조회에 실패한 출처를 경고로 모읍니다. 오프라인이라 건너뛴 것은 실패가 아니므로 알리지 않습니다.
// 오류 문구에는 주소가 들어 있지 않습니다.
fn warn_failed_lookups(statuses: &[LookupStatus], warnings: &mut Vec<String>) {
    for status in statuses.iter().filter(|s| !s.ok && !s.is_offline()) {
        let error = status.error.as_deref().unwrap_or("알 수 없는 오류");
        warnings.push(format!(
            "경고: 공개 정보 조회 실패 ({}): {error}",
            status.source
        ));
    }
}

// 조회에 실패한 출처마다 finding을 만듭니다. 오프라인으로 건너뛴 출처는 만들지 않습니다.
// 그 출처를 쓴 범위마다 하나씩 만듭니다. (회사 일에만 쓴 출처의 실패는 개인 보고서에 들어가지 않습니다)
//
// 한계: 조회 기록은 범위마다가 아니라 출처마다 한 줄입니다(Net이 출처 이름으로 모읍니다).
// 그래서 두 범위가 함께 쓰는 출처에서 한쪽 범위의 요청만 실패해도, 그 출처는 두 보고서 모두에서 실패로 보입니다.
// 예: 개인 프로젝트의 react는 npm에서 받았고 회사 프로젝트의 프레임워크만 npm에서 실패해도, 개인 보고서의 npm도 실패이고
// 개인 보고서에도 lookup.failed:npm이 생기며, npm이 필요한 개인 프로젝트의 업그레이드 판정도 "확인 못 함"이 됩니다.
// 기록의 오류 문구에는 제품·패키지 이름을 넣지 않아(lookup::PARSE_FAILED 등), 다른 범위의 이름이 섞이지는 않습니다.
fn lookup_failure_findings(
    statuses: &[LookupStatus],
    used: &UsedSources,
    now: DateTime<Utc>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for status in statuses.iter().filter(|s| !s.ok && !s.is_offline()) {
        let error = status.error.as_deref().unwrap_or("알 수 없는 오류");
        for scope in [Scope::Personal, Scope::Company] {
            if !used.contains(scope, &status.source) {
                continue;
            }
            findings.push(
                Finding::new(
                    &format!("lookup.failed:{}", status.source),
                    scope,
                    Menu::Project,
                    Severity::Medium,
                    Category::Ops,
                    "공개 정보 조회 실패",
                    now,
                )
                .with_evidence(vec![format!("{}: {error}", status.source)]),
            );
        }
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::did::{Did, DidResult};
    use crate::collect::device::{AheadOf, ProgramEnded, ProgramStatus, Updatable};
    use crate::config::{DeviceEntry, ItemConfig, KeptDevice, item_ref};
    use crate::copy::status::{Line, Status};
    use crate::deploy::testkit;
    use crate::folder::inspect_folder;
    use crate::model::DeviceKind;
    use crate::net::OFFLINE_ERROR;
    use crate::reach::deploy::{ContainerRead, RepoRead, RepoState};
    use crate::reach::uplog::{LogEnd, LogLine};
    use crate::reach::{Limiter, ProgramRead};
    use crate::report::{
        BotMark, BotResult, ContainerHealth, DeviceReason, Install, InstallKind, LinkedBy,
        NoUpdateReason, ProgramProblem, ReportFile, ShellPath, UpdateLogState, UpdateResult,
        project_of,
    };
    use crate::testutil::{commit_file, git_cmd, snapshot};
    use chrono::TimeZone;
    use std::sync::{Arc, Barrier, Mutex, mpsc};

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    fn status(source: &str, ok: bool, error: Option<&str>) -> LookupStatus {
        LookupStatus {
            source: source.to_string(),
            ok,
            error: error.map(str::to_string),
            at: now(),
            cached: false,
        }
    }

    // 두 범위가 모두 쓴 출처 목록입니다.
    fn used_by_both(sources: &[&str]) -> UsedSources {
        let mut used = UsedSources::default();
        for source in sources {
            used.add(Scope::Personal, source);
            used.add(Scope::Company, source);
        }
        used
    }

    #[test]
    fn a_rate_limit_warning_says_when_it_reads_again() {
        let until = Utc.with_ymd_and_hms(2026, 11, 2, 19, 39, 0).unwrap();
        let seoul = chrono::FixedOffset::east_opt(9 * 3600).unwrap();
        let status = LookupStatus {
            source: "github".to_string(),
            ok: false,
            error: Some(crate::net::limit_error_in(Some(until), &seoul)),
            at: until,
            cached: false,
        };
        let mut warnings = Vec::new();
        warn_failed_lookups(&[status], &mut warnings);
        assert_eq!(
            warnings,
            vec![
                "경고: 공개 정보 조회 실패 (github): 요청 한도가 참 (04:39 뒤에 다시 읽음)"
                    .to_string()
            ]
        );
    }

    #[test]
    fn failed_lookups_become_one_finding_per_scope_that_used_the_source() {
        let statuses = [
            status("endoflife", true, None),
            status("osv", false, Some("응답 오류 (500)")),
        ];
        let findings =
            lookup_failure_findings(&statuses, &used_by_both(&["endoflife", "osv"]), now());
        assert_eq!(findings.len(), 2);
        let scopes: Vec<Scope> = findings.iter().map(|f| f.scope).collect();
        assert_eq!(scopes, vec![Scope::Personal, Scope::Company]);
        for f in &findings {
            assert_eq!(f.id, "lookup.failed:osv");
            assert_eq!(f.severity, Severity::Medium);
            assert_eq!(f.category, Category::Ops);
            assert_eq!(f.title, "공개 정보 조회 실패");
            assert_eq!(f.evidence, vec!["osv: 응답 오류 (500)"]);
            assert!(f.project.is_none());
        }

        // 회사 범위만 쓴 출처의 실패는 회사 범위 finding 하나뿐입니다.
        let mut company_only = UsedSources::default();
        company_only.add(Scope::Company, "osv");
        let findings = lookup_failure_findings(&statuses, &company_only, now());
        let scopes: Vec<Scope> = findings.iter().map(|f| f.scope).collect();
        assert_eq!(scopes, vec![Scope::Company]);
        // 어느 범위도 쓰지 않은 출처는 finding이 없습니다.
        assert!(lookup_failure_findings(&statuses, &UsedSources::default(), now()).is_empty());
    }

    #[test]
    fn offline_and_ok_lookups_make_no_failure_findings() {
        let statuses = [
            status("endoflife", true, None),
            status("kev", false, Some(OFFLINE_ERROR)),
        ];
        let used = used_by_both(&["endoflife", "kev"]);
        assert!(lookup_failure_findings(&statuses, &used, now()).is_empty());
    }

    // 임시 홈 폴더 아래 code/demo 폴더 하나를 개인 프로젝트 demo로 등록한 설정입니다.
    // 시험이 개발자 장비를 읽지 않도록 장비 점검은 끄고(`device: false`), 모든 조회 주소는
    // 닫힌 포트를 가리키게 합니다. (차단기나 시한이 깨져도 진짜 인터넷으로 나가지 않습니다)
    struct Fixture {
        _dir: tempfile::TempDir,
        home: PathBuf,
        data: PathBuf,
        cfg: Config,
    }

    // 모든 출처가 같은 주소를 보게 한 조회 설정입니다.
    fn sources_at(url: &str) -> crate::config::Sources {
        crate::config::Sources {
            osv: url.to_string(),
            endoflife: url.to_string(),
            kev: url.to_string(),
            epss: url.to_string(),
            npm: url.to_string(),
            pypi: url.to_string(),
            packagist: url.to_string(),
            github_api: url.to_string(),
        }
    }

    // 폴더(`~/…`)로 등록한 프로젝트입니다. 원격은 없습니다.
    fn project(name: &str, path: &str, scope: Scope) -> ProjectConfig {
        ProjectConfig {
            name: name.to_string(),
            scope,
            remote: None,
            subdir: None,
            base: None,
            path: Some(path.to_string()),
            kind: None,
            deployed: None,
            auto_fix: None,
            handoff: None,
            key: None,
        }
    }

    impl Fixture {
        // 설정 파일을 둘 자리입니다. (설정을 파일에서 읽는 점검을 시험할 때 씁니다)
        fn config_path(&self) -> PathBuf {
            self.home.with_file_name("config.toml")
        }

        // ~/code/<이름> 폴더를 개인 프로젝트로 등록합니다. 폴더는 만들지 않습니다.
        fn register(&mut self, name: &str) {
            self.cfg
                .projects
                .push(project(name, &format!("~/code/{name}"), Scope::Personal));
        }
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let demo = home.join("code/demo");
        std::fs::create_dir_all(&demo).unwrap();
        // 버전이 고정된 런타임 파일이 있으면 endoflife 조회가 일어납니다.
        std::fs::write(demo.join(".nvmrc"), "20\n").unwrap();
        let mut cfg = Config::default();
        cfg.projects
            .push(project("demo", "~/code/demo", Scope::Personal));
        cfg.sources = sources_at("http://127.0.0.1:9");
        Fixture {
            data: dir.path().join("data"),
            home,
            cfg,
            _dir: dir,
        }
    }

    fn offline() -> CheckOptions {
        CheckOptions {
            offline: true,
            device: false,
            ..CheckOptions::new()
        }
    }

    // 점검을 돌립니다. 잠금이 아직 잡혀 있으면(Busy) 잠깐 기다렸다 다시 합니다.
    // 다른 시험이 같은 순간에 프로그램을 띄우면, 그 자식 프로세스가 exec 직전까지 열린 잠금 파일을
    // 잠깐 쥐고 있을 수 있어서 방금 풀린 잠금이 짧게 남아 보일 수 있습니다.
    fn run_when_free(fx: &Fixture) -> Result<CheckOutcome, CheckFailure> {
        run_when_free_with(fx, &offline(), now())
    }

    // run_when_free와 같지만 옵션과 시각을 고릅니다.
    fn run_when_free_with(
        fx: &Fixture,
        opts: &CheckOptions,
        at: DateTime<Utc>,
    ) -> Result<CheckOutcome, CheckFailure> {
        retry_while_busy(|| run_check(&fx.cfg, &fx.data, &fx.home, opts, at))
    }

    // 설정을 load로 읽는 점검(CLI와 화면 서버가 쓰는 길)을 오프라인으로 돌립니다. Busy면 run_when_free처럼 기다립니다.
    fn run_loaded_when_free(
        fx: &Fixture,
        load: impl Fn() -> anyhow::Result<Config>,
        at: DateTime<Utc>,
    ) -> Result<CheckOutcome, CheckFailure> {
        retry_while_busy(|| {
            run_check_with(
                &load,
                &fx.data.join("config.toml"),
                &fx.data,
                &fx.home,
                &offline(),
                at,
            )
        })
    }

    fn retry_while_busy(
        run: impl Fn() -> Result<CheckOutcome, CheckFailure>,
    ) -> Result<CheckOutcome, CheckFailure> {
        let mut result = run();
        for _ in 0..50 {
            let busy = matches!(&result, Err(f) if f.error.downcast_ref::<CheckError>().is_some());
            if !busy {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            result = run();
        }
        result
    }

    // 읽을 수 없는 프로젝트 폴더(권한 000)를 만듭니다. 점검하면 프로젝트 경고가 하나 생깁니다.
    fn make_unreadable(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    }

    fn restore_readable(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn project_names(report: &Report) -> Vec<&str> {
        report.projects.iter().map(|p| p.name.as_str()).collect()
    }

    fn by_name<'a>(report: &'a Report, name: &str) -> &'a crate::report::ProjectSummary {
        report
            .projects
            .iter()
            .find(|p| p.name == name)
            .unwrap_or_else(|| panic!("{name} 줄이 없습니다"))
    }

    fn findings_of<'a>(report: &'a Report, project: &str) -> Vec<&'a str> {
        report
            .findings
            .iter()
            .filter(|f| f.project.as_deref() == Some(project))
            .map(|f| f.id.as_str())
            .collect()
    }

    fn only(names: &[&str]) -> CheckOptions {
        CheckOptions {
            projects: names.iter().map(|n| n.to_string()).collect(),
            ..offline()
        }
    }

    #[test]
    fn run_check_writes_reports_without_printing() {
        let fx = fixture();
        // 깨진 이전 보고서가 있으면 경고가 결과에 모입니다. (stderr에 직접 쓰지 않음)
        let reports = fx.data.join("reports");
        std::fs::create_dir_all(&reports).unwrap();
        std::fs::write(reports.join("personal.json"), "{ not json").unwrap();

        let out = run_check(&fx.cfg, &fx.data, &fx.home, &offline(), now()).unwrap();
        assert_eq!(out.personal.file, ReportFile::Personal);
        assert_eq!(out.local.file, ReportFile::Local);
        assert_eq!(project_names(&out.personal), vec!["demo"]);
        assert_eq!(by_name(&out.personal, "demo").checked_at, now());
        // 돌려받은 보고서와 파일에 쓰인 보고서가 같습니다.
        assert_eq!(
            read_report(&fx.data, ReportFile::Personal).unwrap(),
            Some(out.personal.clone())
        );
        assert_eq!(
            read_report(&fx.data, ReportFile::Local).unwrap(),
            Some(out.local.clone())
        );
        assert_eq!(
            out.warnings,
            vec!["경고: 이전 보고서를 읽지 못해 새로 씁니다 (personal.json)".to_string()]
        );
        // 점검이 끝나면 잠금이 풀려서 다시 돌 수 있습니다.
        assert!(run_when_free(&fx).is_ok());
    }

    #[test]
    fn data_dir_is_created_private() {
        use std::os::unix::fs::PermissionsExt;
        let fx = fixture();
        run_check(&fx.cfg, &fx.data, &fx.home, &offline(), now()).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&fx.data), 0o700);
        assert_eq!(mode(&fx.data.join("check.lock")), 0o600);
    }

    #[test]
    fn run_check_validates_project_names_first() {
        let fx = fixture();
        let failure = run_check(&fx.cfg, &fx.data, &fx.home, &only(&["nope"]), now()).unwrap_err();
        assert_eq!(
            format!("{:#}", failure.error),
            "프로젝트를 찾을 수 없습니다: nope"
        );
        assert!(matches!(
            failure.error.downcast_ref::<CheckError>(),
            Some(CheckError::UnknownProject(name)) if name == "nope"
        ));
        assert!(failure.warnings.is_empty());
        // 등록하지 않은 폴더의 이름은 점검할 프로젝트 이름이 아닙니다.
        std::fs::create_dir_all(fx.home.join("code/other")).unwrap();
        let failure = run_check(&fx.cfg, &fx.data, &fx.home, &only(&["other"]), now()).unwrap_err();
        assert_eq!(
            format!("{:#}", failure.error),
            "프로젝트를 찾을 수 없습니다: other"
        );
        // 검사에서 막히면 데이터 폴더도 만들지 않습니다.
        assert!(!fx.data.exists());
    }

    #[test]
    fn check_without_projects_still_checks_the_device() {
        // 등록한 프로젝트가 없고 회사 장비를 이 장비로 등록한 설정입니다. 프로그램 항목은 두지 않아
        // 개발자 장비를 읽지 않습니다. (프로그램 버전이 실제로 들어가는 것은 tests/cli.rs의 시험이 봅니다)
        let mut fx = fixture();
        fx.cfg.projects.clear();
        with_this_device(&mut fx, Scope::Company);
        let out = run_check(&fx.cfg, &fx.data, &fx.home, &with_device(), now()).unwrap();
        assert!(out.personal.projects.is_empty() && out.local.projects.is_empty());
        assert_eq!(
            out.local.devices,
            vec![DeviceSection::read("demo-mac", now(), None, Vec::new())]
        );
        assert!(out.personal.devices.is_empty());
        // 두 보고서 모두 써집니다.
        assert_eq!(
            read_report(&fx.data, ReportFile::Personal).unwrap(),
            Some(out.personal)
        );
        assert_eq!(
            read_report(&fx.data, ReportFile::Local).unwrap(),
            Some(out.local)
        );
    }

    // 등록한 폴더 옆의 폴더는 읽지 않습니다. 같은 훑을 폴더 안에 있어도 마찬가지입니다.
    #[test]
    fn folders_next_to_a_registered_project_are_not_read() {
        let mut fx = fixture();
        fx.cfg.suggest.roots.push("~/code".to_string());
        let extra = fx.home.join("code/extra");
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::write(extra.join(".nvmrc"), "18\n").unwrap();
        // 읽으면 경고가 나는 폴더도 둡니다. 읽지 않으니 경고가 없습니다.
        let locked = fx.home.join("code/locked");
        make_unreadable(&locked);
        let result = run_when_free(&fx);
        restore_readable(&locked);
        let out = result.unwrap();
        assert_eq!(project_names(&out.personal), vec!["demo"]);
        assert!(out.local.projects.is_empty());
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        for report in [&out.personal, &out.local] {
            let json = serde_json::to_string(report).unwrap();
            assert!(
                !json.contains("extra") && !json.contains("locked"),
                "{json}"
            );
        }
    }

    #[test]
    fn second_check_is_busy_while_lock_held() {
        let fx = fixture();
        std::fs::create_dir_all(&fx.data).unwrap();
        // 다른 점검이 잠금을 잡고 있는 상황입니다.
        let held = File::create(fx.data.join("check.lock")).unwrap();
        held.try_lock().unwrap();
        let failure = run_check(&fx.cfg, &fx.data, &fx.home, &offline(), now()).unwrap_err();
        assert!(matches!(
            failure.error.downcast_ref::<CheckError>(),
            Some(CheckError::Busy)
        ));
        assert_eq!(failure.error.to_string(), "다른 점검이 이미 돌고 있습니다");
        // 아무것도 쓰지 않았습니다.
        assert!(!fx.data.join("reports").exists());
        // 잠금이 풀리면 돌 수 있습니다. 닫기 전에 먼저 풀어, 다른 시험의 자식이 쥔 사본에 잠금이 남지 않게 합니다.
        held.unlock().unwrap();
        drop(held);
        let result = run_when_free(&fx);
        assert!(result.is_ok(), "{:#}", result.unwrap_err().error);
    }

    #[test]
    fn check_running_is_true_only_while_the_lock_is_held() {
        let fx = fixture();
        // 데이터 폴더도 잠금 파일도 없으면 false이고, 아무것도 만들지 않습니다.
        assert!(!check_running(&fx.data));
        assert!(!fx.data.exists());

        std::fs::create_dir_all(&fx.data).unwrap();
        let held = File::create(fx.data.join("check.lock")).unwrap();
        // 파일만 있고 잠그지 않았으면 false입니다.
        assert!(!check_running(&fx.data));
        crate::testutil::lock_soon(&held);
        assert!(check_running(&fx.data));

        held.unlock().unwrap();
        drop(held);
        // 먼저 풀었으므로 서술자의 사본이 다른 프로세스에 남아 있어도 곧바로 풀려 있다.
        assert!(!check_running(&fx.data));
    }

    #[test]
    fn the_check_lock_is_free_at_once_while_a_copy_of_its_descriptor_lives() {
        let fx = fixture();
        // 자식 프로세스가 exec 전까지 쥔 서술자의 사본을 try_clone으로 흉내 냅니다.
        let lock = acquire_lock(&fx.data).unwrap();
        let copy = lock.copy();
        drop(lock);
        let again = acquire_lock(&fx.data).unwrap_or_else(|e| panic!("{e:#}"));
        drop(again);
        drop(copy);
        // check_running이 거는 공유 잠금도 같습니다.
        let file = File::open(fx.data.join("check.lock")).unwrap();
        let copy = file.try_clone().unwrap();
        assert!(!shared_busy(&file));
        drop(file);
        let again = acquire_lock(&fx.data).unwrap_or_else(|e| panic!("{e:#}"));
        drop(again);
        drop(copy);
    }

    #[test]
    fn warnings_survive_a_later_failure() {
        let mut fx = fixture();
        fx.register("locked");
        // 읽을 수 없는 프로젝트(경고)가 있고, 보고서 폴더 자리에 파일이 있어 마지막에 쓰지 못합니다.
        let locked = fx.home.join("code/locked");
        make_unreadable(&locked);
        std::fs::create_dir_all(&fx.data).unwrap();
        std::fs::write(fx.data.join("reports"), "x").unwrap();

        let result = run_check(&fx.cfg, &fx.data, &fx.home, &offline(), now());
        restore_readable(&locked);
        let failure = result.unwrap_err();

        // 실패했어도 그 전에 모인 경고가 남아 있습니다.
        assert!(
            failure.warnings[0].starts_with("경고: locked: "),
            "{:?}",
            failure.warnings
        );
        // 오류 글에는 실제 경로가 그대로 있습니다.
        assert_eq!(
            format!("{:#}", failure.error),
            format!(
                "폴더를 만들 수 없습니다: {}: File exists (os error 17)",
                fx.data.join("reports").display()
            )
        );
        // 점검이 끝났으니 잠금은 풀려 있습니다.
        let again = run_when_free(&fx).unwrap_err();
        assert!(again.error.downcast_ref::<CheckError>().is_none());
    }

    // 등록한 폴더가 없으면 그 줄만 남기고(FolderMissing) 나머지는 점검합니다. 그 프로젝트의 지난 결과는 지웁니다.
    #[test]
    fn a_missing_folder_is_skipped_with_a_row_and_the_rest_are_checked() {
        let mut fx = fixture();
        let gone = fx.home.join("code/gone");
        std::fs::create_dir_all(&gone).unwrap();
        std::fs::write(gone.join(".nvmrc"), "20\n").unwrap();
        fx.register("gone");
        let earlier = now() - chrono::Duration::days(1);
        let first = run_when_free_with(&fx, &offline(), earlier).unwrap();
        assert_eq!(by_name(&first.personal, "gone").skipped, None);
        // 지난 보고서에 gone의 결과가 있었던 것으로 둡니다.
        let mut previous = first.personal;
        previous.findings.push(
            Finding::new(
                "vuln.package:gone/npm/lodash@4.17.20",
                Scope::Personal,
                Menu::Project,
                Severity::High,
                Category::Security,
                "의존성에 알려진 취약점이 있음",
                earlier,
            )
            .with_project("gone"),
        );
        write_report(&fx.data, &previous).unwrap();

        std::fs::remove_dir_all(&gone).unwrap();
        // 다른 프로젝트만 고른 점검도 막히지 않습니다.
        let partial = run_when_free_with(&fx, &only(&["demo"]), earlier).unwrap();
        assert_eq!(by_name(&partial.personal, "demo").skipped, None);
        let out = run_when_free(&fx).unwrap();
        let row = by_name(&out.personal, "gone");
        assert_eq!(row.skipped, Some(SkipReason::FolderMissing));
        assert_eq!(row.checked_at, now());
        // 읽지 않은 프로젝트는 판정하지 않습니다.
        assert_eq!(row.verdict, crate::verdict::ProjectVerdict::default());
        assert_eq!(by_name(&out.personal, "demo").skipped, None);
        assert_eq!(
            findings_of(&out.personal, "gone"),
            ["project.folder-missing:gone"]
        );
        let f = &out.personal.findings[0];
        assert_eq!(f.id, "project.folder-missing:gone");
        assert_eq!(
            (f.severity, f.category, f.menu, f.scope),
            (
                Severity::Medium,
                Category::Inventory,
                Menu::Project,
                Scope::Personal
            )
        );
        assert_eq!(f.title, "등록한 폴더를 찾을 수 없음");
        assert_eq!(
            f.suggestion.as_deref(),
            Some("system-ops project edit gone --path <폴더> 로 고치거나 등록을 지우세요")
        );
        // 글에는 실제 경로가 없습니다. 경고도 없습니다.
        let json = serde_json::to_string(&out.personal).unwrap();
        assert!(
            !json.contains(fx.home.to_str().unwrap()) && !json.contains("~/code"),
            "{json}"
        );
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }

    // 손으로 적은 프로젝트 폴더도 등록이 폴더를 견줄 때와 같은 꼴로 엽니다. `~//…`는 홈 아래이고(`/…`가 아닙니다),
    // `..`은 글자로 접어서, 없는 폴더(skip)를 지나게 적어도 그 폴더를 읽습니다.
    #[test]
    fn a_hand_written_project_folder_is_opened_the_way_registration_compares_it() {
        for path in ["~//code/demo", "~/code/skip/../demo"] {
            let mut fx = fixture();
            assert!(!fx.home.join("code/skip").exists());
            fx.cfg.projects[0].path = Some(path.to_string());
            let out = run_when_free(&fx).unwrap();
            let row = by_name(&out.personal, "demo");
            assert_eq!(row.skipped, None, "{path}");
            // 홈 아래 code/demo의 .nvmrc(20)를 읽었습니다.
            let runtimes: Vec<(&str, &str)> = row
                .stack
                .runtimes
                .iter()
                .map(|r| (r.version.as_str(), r.source.as_str()))
                .collect();
            assert_eq!(runtimes, [("20", ".nvmrc")], "{path}");
            assert!(findings_of(&out.personal, "demo").is_empty(), "{path}");
            assert!(out.warnings.is_empty(), "{path}: {:?}", out.warnings);
        }
    }

    // 원격 주소를 단 저장소를 ~/code/<이름>에 만들어 그 원격으로 등록합니다.
    fn register_repo(fx: &mut Fixture, name: &str, remotes: &[(&str, &str)]) -> PathBuf {
        let dir = fx.home.join("code").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        crate::testutil::git_cmd(&dir, &["init", "-q"]);
        for (remote, url) in remotes {
            crate::testutil::git_cmd(&dir, &["remote", "add", remote, url]);
        }
        let info = inspect_folder(&dir).unwrap();
        let remote = match pick_remote(&info.remotes, None) {
            RemotePick::One(r) => Some(r.url),
            _ => None,
        };
        // 개인으로 등록하므로 원격의 주인(demo)을 개인 계정 목록에 둡니다.
        let logins = &mut fx.cfg.identity.personal_github_logins;
        if !logins.iter().any(|l| l == "demo") {
            logins.push("demo".to_string());
        }
        fx.cfg.projects.push(ProjectConfig {
            remote,
            ..project(name, &format!("~/code/{name}"), Scope::Personal)
        });
        dir
    }

    // 폴더의 원격이 등록한 것과 다른 저장소면 건너뜁니다. 원격이 생기거나 없어진 것도 다른 것입니다.
    // 결과 글에는 새 주소도 옛 주소도 넣지 않습니다.
    #[test]
    fn a_folder_whose_remote_changed_is_skipped_without_naming_any_address() {
        let mut fx = fixture();
        let moved = register_repo(
            &mut fx,
            "moved",
            &[("origin", "git@example.com:demo/moved.git")],
        );
        let lost = register_repo(
            &mut fx,
            "lost",
            &[("origin", "git@example.com:demo/lost.git")],
        );
        let gained = register_repo(&mut fx, "gained", &[]);
        // 주소의 꼴만 바뀐 것(https)은 같은 저장소입니다.
        let respelled = register_repo(
            &mut fx,
            "respelled",
            &[("origin", "git@example.com:demo/re.git")],
        );
        let before = run_when_free(&fx).unwrap();
        for name in ["moved", "lost", "gained", "respelled"] {
            assert_eq!(by_name(&before.personal, name).skipped, None, "{name}");
        }

        let git = crate::testutil::git_cmd;
        git(
            &moved,
            &[
                "remote",
                "set-url",
                "origin",
                "git@example.com:acme/secret-repo.git",
            ],
        );
        git(&lost, &["remote", "remove", "origin"]);
        git(
            &gained,
            &[
                "remote",
                "add",
                "origin",
                "git@example.com:acme/new-repo.git",
            ],
        );
        git(
            &respelled,
            &["remote", "set-url", "origin", "https://example.com/Demo/re"],
        );
        let out = run_when_free(&fx).unwrap();
        for name in ["moved", "lost", "gained"] {
            let row = by_name(&out.personal, name);
            assert_eq!(row.skipped, Some(SkipReason::RemoteChanged), "{name}");
            assert!(row.git.is_none() && row.stack == StackInfo::default());
            assert_eq!(
                findings_of(&out.personal, name),
                [format!("project.remote-changed:{name}").as_str()]
            );
        }
        assert_eq!(by_name(&out.personal, "respelled").skipped, None);
        let f = out
            .personal
            .findings
            .iter()
            .find(|f| f.id == "project.remote-changed:moved")
            .unwrap();
        assert_eq!(f.title, "폴더의 원격 주소가 등록한 것과 다름");
        assert_eq!(
            (f.severity, f.category),
            (Severity::Medium, Category::Inventory)
        );
        assert_eq!(
            f.suggestion.as_deref(),
            Some("system-ops project edit moved --reread 로 다시 읽거나 등록을 지우세요")
        );
        let json = serde_json::to_string(&out.personal).unwrap();
        for banned in ["secret-repo", "new-repo", "acme", "demo/moved"] {
            assert!(!json.contains(banned), "{banned}: {json}");
        }
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }

    // 원격 주소의 토큰 결과(git.token-in-remote:secret)가 생기는 개인 프로젝트 secret 하나만 등록하고 설정 파일에 씁니다.
    fn fixture_with_one_secret_project() -> (Fixture, PathBuf) {
        let mut fx = fixture();
        fx.cfg.projects.clear();
        register_repo(
            &mut fx,
            "secret",
            &[("origin", "https://ghp_demo@example.com/demo/secret.git")],
        );
        let cfg_path = fx.config_path();
        fx.cfg.save(&cfg_path).unwrap();
        (fx, cfg_path)
    }

    // 점검은 점검 잠금을 잡은 뒤 설정을 다시 읽어, 그 설정으로 점검할 프로젝트와 보고서에 남길 프로젝트를 정합니다.
    // 점검이 설정을 읽은 뒤 잠금을 잡기 전에 등록을 회사로 고쳐도(edit가 같은 잠금 안에서 결과를 지움),
    // 지운 결과가 개인 보고서로 돌아오지 않습니다. 시각에 기대지 않으려고, 설정을 읽는 함수가
    // 잠금을 잡기 전에는 옛 설정을, 이 점검이 잠금을 쥔 뒤에는 파일의 지금 설정을 돌려주게 합니다.
    #[test]
    fn a_check_reads_the_registration_again_after_taking_the_lock() {
        let (fx, cfg_path) = fixture_with_one_secret_project();
        let first = run_loaded_when_free(&fx, || Config::load(&cfg_path), now()).unwrap();
        assert_eq!(
            findings_of(&first.personal, "secret"),
            ["git.token-in-remote:secret"]
        );

        // 점검이 설정을 읽었습니다(secret은 개인). 그다음, 점검이 잠금을 잡기 전에 회사로 고쳐집니다.
        let stale = Config::load(&cfg_path).unwrap();
        // (다른 시험의 자식 프로세스가 방금 놓은 잠금을 잠깐 쥐고 있을 수 있어 Busy면 다시 합니다)
        let to_company = || {
            crate::manage::edit_project(
                &cfg_path,
                &fx.data,
                &fx.home,
                &fx.home,
                "secret",
                crate::manage::EditProject {
                    name: None,
                    scope: Some(Scope::Company),
                    path: None,
                    kind: None,
                    reread: false,
                    deployed: None,
                    base: None,
                    auto_fix: None,
                    handoff: None,
                    key: None,
                },
            )
        };
        let mut edited = to_company();
        for _ in 0..50 {
            if !matches!(&edited, Err(e) if e.downcast_ref::<CheckError>().is_some()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            edited = to_company();
        }
        assert_eq!(edited.unwrap().project.scope, Scope::Company);
        assert!(!report_text(&fx, ReportFile::Personal).contains("secret"));

        let stale_until_locked = || {
            if check_running(&fx.data) {
                Config::load(&cfg_path)
            } else {
                Ok(stale.clone())
            }
        };
        let out = run_loaded_when_free(&fx, stale_until_locked, now()).unwrap();
        assert!(out.personal.projects.is_empty());
        assert!(!report_text(&fx, ReportFile::Personal).contains("secret"));
        assert_eq!(project_names(&out.local), vec!["secret"]);

        // 거울: 잠금 전에 읽은 설정을 끝까지 쓰면(시험 전용 run_check) 회사로 바꾼 프로젝트가 개인 보고서로 돌아옵니다.
        // 그래서 CLI와 화면 서버는 run_check_with에 설정을 읽는 함수를 넘깁니다. (run_check는 시험에서만 있습니다)
        retry_while_busy(|| run_check(&stale, &fx.data, &fx.home, &offline(), now())).unwrap();
        assert!(report_text(&fx, ReportFile::Personal).contains("git.token-in-remote:secret"));
    }

    // 설정 파일을 손으로 고쳐 개인 프로젝트를 회사로 바꾸거나 막히게 하면, 등록 명령을 거치지 않아 결과가 바로 지워지지 않습니다.
    // 다음 점검에서 개인 범위에 새로 모은 것이 없어도(merge_and_write의 그대로 두는 갈래) 개인 보고서에서
    // 그 줄과 결과는 빠지고, 새로 점검한 것이 없으니 generatedAt은 그대로입니다.
    #[test]
    fn a_hand_edited_scope_change_or_block_drops_the_row_without_a_new_personal_check() {
        for case in ["company", "blocked"] {
            let (fx, cfg_path) = fixture_with_one_secret_project();
            let from_disk = || Config::load(&cfg_path);
            let earlier = now() - chrono::Duration::days(1);
            let first = run_loaded_when_free(&fx, from_disk, earlier).unwrap();
            assert_eq!(project_names(&first.personal), vec!["secret"], "{case}");

            let mut edited = Config::load(&cfg_path).unwrap();
            match case {
                "company" => edited.projects[0].scope = Scope::Company,
                _ => edited.identity.personal_github_logins = vec!["other".to_string()],
            }
            edited.save(&cfg_path).unwrap();
            assert!(report_text(&fx, ReportFile::Personal).contains("secret"));

            let out = run_loaded_when_free(&fx, from_disk, now()).unwrap();
            assert!(out.personal.projects.is_empty(), "{case}");
            assert!(findings_of(&out.personal, "secret").is_empty(), "{case}");
            assert_eq!(out.personal.generated_at, earlier, "{case}");
            assert_eq!(
                read_report(&fx.data, ReportFile::Personal).unwrap(),
                Some(out.personal),
                "{case}"
            );
            assert!(!report_text(&fx, ReportFile::Personal).contains("secret"));
        }
    }

    // origin 없이 원격이 여럿이면, 그 가운데 등록한 원격과 같은 저장소가 있을 때만 점검합니다.
    #[test]
    fn several_remotes_without_origin_match_the_registered_one() {
        let mut fx = fixture();
        let dir = register_repo(
            &mut fx,
            "multi",
            &[("up", "git@example.com:demo/multi.git")],
        );
        crate::testutil::git_cmd(
            &dir,
            &["remote", "add", "down", "git@example.com:acme/other.git"],
        );
        let out = run_when_free(&fx).unwrap();
        assert_eq!(by_name(&out.personal, "multi").skipped, None);
        crate::testutil::git_cmd(&dir, &["remote", "remove", "up"]);
        crate::testutil::git_cmd(
            &dir,
            &["remote", "add", "side", "git@example.com:acme/side.git"],
        );
        let out = run_when_free(&fx).unwrap();
        assert_eq!(
            by_name(&out.personal, "multi").skipped,
            Some(SkipReason::RemoteChanged)
        );
    }

    // 막힌 프로젝트(개인인데 원격 주인이 개인 계정 목록에 없음)와 폴더 없이 등록한 프로젝트는 읽지 않고
    // 어느 보고서에도 넣지 않습니다. 막힌 프로젝트는 까닭과 함께 경고합니다. 지난 보고서의 줄도 빠집니다.
    #[test]
    fn blocked_and_folderless_projects_are_left_out_of_both_reports() {
        let mut fx = fixture();
        fx.cfg.identity.personal_github_logins = vec!["demo".to_string()];
        register_repo(
            &mut fx,
            "mine",
            &[("origin", "git@example.com:demo/mine.git")],
        );
        let first = run_when_free(&fx).unwrap();
        assert_eq!(project_names(&first.personal), vec!["demo", "mine"]);

        // 손으로 고친 설정: 개인 계정 목록에서 demo가 빠지면 mine은 막힙니다.
        fx.cfg.identity.personal_github_logins = vec!["other".to_string()];
        fx.cfg.projects.push(ProjectConfig {
            name: "remote-only".to_string(),
            scope: Scope::Company,
            remote: Some("git@example.com:acme/remote-only.git".to_string()),
            subdir: None,
            base: None,
            path: None,
            kind: None,
            deployed: None,
            auto_fix: None,
            handoff: None,
            key: None,
        });
        assert!(fx.cfg.validate().is_ok());
        let out = run_when_free(&fx).unwrap();
        assert_eq!(project_names(&out.personal), vec!["demo"]);
        assert!(out.local.projects.is_empty());
        for report in [&out.personal, &out.local] {
            let json = serde_json::to_string(report).unwrap();
            assert!(
                !json.contains("mine") && !json.contains("remote-only"),
                "{json}"
            );
        }
        assert_eq!(
            out.warnings,
            vec![
                "경고: 막힌 프로젝트라 점검하지 않습니다: mine (원격 주소의 주인(demo)이 개인 계정 목록에 없습니다)"
                    .to_string()
            ]
        );
        // 이름으로 골라도 읽지 않습니다. (모르는 이름은 아닙니다)
        let out = run_when_free_with(&fx, &only(&["mine", "remote-only"]), now()).unwrap();
        assert!(out.personal.projects.iter().all(|p| p.name != "mine"));
        assert_eq!(out.warnings.len(), 1);
    }

    #[test]
    fn purge_project_drops_one_project_from_both_reports_at_once() {
        let mut fx = fixture_with_company_plugin();
        fx.register("other");
        std::fs::create_dir_all(fx.home.join("code/other")).unwrap();
        run_when_free(&fx).unwrap();
        let before_local = report_text(&fx, ReportFile::Local);

        purge_project(&fx.data, "demo").unwrap();
        let personal = read_report(&fx.data, ReportFile::Personal)
            .unwrap()
            .unwrap();
        assert_eq!(project_names(&personal), vec!["other"]);
        assert!(findings_of(&personal, "demo").is_empty());
        // 다른 보고서에 그 이름이 없으면 파일을 다시 쓰지 않습니다.
        assert_eq!(report_text(&fx, ReportFile::Local), before_local);
        purge_project(&fx.data, "svc").unwrap();
        let local = read_report(&fx.data, ReportFile::Local).unwrap().unwrap();
        assert!(local.projects.is_empty());
        // 프로젝트 없는 결과(플러그인)는 남습니다.
        assert!(
            local
                .findings
                .iter()
                .any(|f| f.id == "plugin.missing:demo-mac/tool/tool")
        );
        // 보고서가 없어도 됩니다.
        purge_project(&fx.home.join("no-data"), "demo").unwrap();
    }

    // personal.json 자리에 다른 종류(local)의 보고서가 들어 있으면 purge_project는 그 파일을 건너뜁니다.
    // 그 보고서가 스스로 적은 종류를 따라 local.json을 덮어쓰지 않습니다. (read_previous와 같은 막이)
    #[test]
    fn purge_project_skips_a_report_found_in_the_wrong_file() {
        let mut fx = fixture();
        add_company_project(&mut fx);
        run_when_free(&fx).unwrap();
        let reports = fx.data.join("reports");
        std::fs::copy(reports.join("local.json"), reports.join("personal.json")).unwrap();
        write_report(&fx.data, &empty_fresh(ReportFile::Local, now())).unwrap();
        let personal_before = report_text(&fx, ReportFile::Personal);
        let local_before = report_text(&fx, ReportFile::Local);
        assert!(personal_before.contains("svc"));

        purge_project(&fx.data, "svc").unwrap();
        assert_eq!(report_text(&fx, ReportFile::Personal), personal_before);
        assert_eq!(report_text(&fx, ReportFile::Local), local_before);
    }

    // 저장소 안의 하위 폴더로 등록한 프로젝트도 git으로 점검합니다. 원격 주소의 토큰은 그 프로젝트의 결과로 나옵니다.
    // (저장소 뿌리로 등록한 프로젝트 app과 같이)
    #[test]
    fn a_registered_sub_folder_of_a_repository_is_checked_as_git() {
        let mut fx = fixture();
        fx.cfg.projects.clear();
        let git = crate::testutil::git_cmd;
        let mono = fx.home.join("code/mono");
        std::fs::create_dir_all(mono.join("blog")).unwrap();
        git(&mono, &["init", "-q"]);
        git(
            &mono,
            &[
                "remote",
                "add",
                "origin",
                "https://ghp_demo@example.com/demo/mono.git",
            ],
        );
        crate::testutil::commit_file(&mono, "blog/a.txt", "1");
        register_repo(
            &mut fx,
            "app",
            &[("origin", "https://ghp_demo@example.com/demo/app.git")],
        );
        let info = inspect_folder(&mono.join("blog")).unwrap();
        let RemotePick::One(origin) = pick_remote(&info.remotes, None) else {
            panic!("원격이 하나여야 합니다: {:?}", info.remotes);
        };
        fx.cfg.projects.push(ProjectConfig {
            remote: Some(origin.url),
            subdir: info.subdir,
            ..project("blog", "~/code/mono/blog", Scope::Personal)
        });

        let out = run_when_free(&fx).unwrap();
        assert_eq!(
            findings_of(&out.personal, "blog"),
            ["git.token-in-remote:blog"]
        );
        assert_eq!(
            findings_of(&out.personal, "app"),
            ["git.token-in-remote:app"]
        );
        let row = by_name(&out.personal, "blog");
        assert_eq!(row.skipped, None);
        assert!(row.is_git && row.git.is_some());
    }

    // 프로젝트 점검은 저장소 자신의 설정(.git/config)에 주소가 적힌 원격만 읽습니다.
    // 끌어온 파일([include])에만 적힌 원격은 없는 것이라, 폴더를 읽은 줄의 git 요약에 원격이 없고
    // 그 주소로 만드는 토큰 결과도 없습니다.
    #[test]
    fn a_remote_written_only_in_an_included_file_is_not_read_by_the_project_check() {
        let mut fx = fixture();
        let dir = fx.home.join("code/demo-app");
        std::fs::create_dir_all(&dir).unwrap();
        crate::testutil::git_cmd(&dir, &["init", "-q"]);
        crate::testutil::include_remote(
            &dir,
            "origin",
            "https://demo:example-token@example.com/demo/demo-app.git",
        );
        // 원격의 주인(demo)을 개인 계정 목록에 둡니다. 원격을 읽었다면 개인 보고서의 줄에도 남았을 것입니다.
        fx.cfg
            .identity
            .personal_github_logins
            .push("demo".to_string());
        // 등록도 저장소 자신의 설정만 읽으므로, 이 폴더는 원격 없이 등록된 프로젝트입니다.
        fx.register("demo-app");

        let out = run_when_free(&fx).unwrap();
        let row = by_name(&out.personal, "demo-app");
        // 기준 가지도 원격도 없어 폴더 그대로 읽은 줄입니다. (resolve_base가 Folder, git 요약은 collect_git의 것)
        assert_eq!(row.skipped, None);
        assert!(row.is_git);
        assert_eq!(
            row.git.as_ref().map(|g| g.from),
            Some(crate::collect::git::ReadFrom::Folder)
        );
        assert!(remote_names(row).is_empty(), "{:?}", row.git);
        // 원격 주소의 토큰 결과(git.token-in-remote:demo-app)도 없습니다.
        let findings = findings_of(&out.personal, "demo-app");
        assert!(findings.is_empty(), "{findings:?}");
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }

    // 기준 가지를 읽을 수 없는 네 까닭은 저마다 점검하지 못한 줄과 결과(project.base-missing) 하나가 됩니다.
    // 폴더로 물러나지 않으므로 스택·git은 비어 있습니다. 근거는 찾으려던 가지 이름 하나입니다.
    #[test]
    fn the_four_unreadable_reasons_become_skipped_rows_with_one_finding_each() {
        let git = crate::testutil::git_cmd;
        let with_base = |fx: &mut Fixture, base: &str| {
            fx.cfg.projects.last_mut().unwrap().base = Some(base.to_string());
        };
        let mut fx = fixture();
        // 원격이 있는 저장소인데 그 가지를 받아 둔 적이 없습니다.
        register_repo(
            &mut fx,
            "unfetched",
            &[("origin", "git@example.com:demo/unfetched.git")],
        );
        with_base(&mut fx, "nope");
        // 원격이 없는 저장소에 그 이름의 가지가 없습니다.
        let alone = register_repo(&mut fx, "alone", &[]);
        crate::testutil::commit_file(&alone, "a.txt", "1");
        with_base(&mut fx, "nope");
        // git 저장소가 아닌 폴더입니다.
        std::fs::create_dir_all(fx.home.join("code/plain")).unwrap();
        fx.register("plain");
        with_base(&mut fx, "main");
        // 기준 가지(release)에는 등록한 하위 폴더 blog가 없습니다. (지금 가지 main에는 있습니다)
        let mono = fx.home.join("code/mono");
        std::fs::create_dir_all(mono.join("blog")).unwrap();
        git(&mono, &["init", "-q"]);
        crate::testutil::commit_file(&mono, "a.txt", "1");
        git(&mono, &["branch", "release"]);
        crate::testutil::commit_file(&mono, "blog/b.txt", "2");
        fx.cfg.projects.push(ProjectConfig {
            subdir: Some("blog".to_string()),
            base: Some("release".to_string()),
            ..project("blog", "~/code/mono/blog", Scope::Personal)
        });
        // 폴더마다 런타임 파일을 둡니다. 폴더를 읽었다면 스택이 비어 있지 않습니다.
        for dir in ["unfetched", "alone", "plain", "mono/blog"] {
            std::fs::write(fx.home.join("code").join(dir).join(".nvmrc"), "20\n").unwrap();
        }

        let out = run_when_free(&fx).unwrap();
        for (name, reason, branch, title, suggestion) in [
            (
                "unfetched",
                SkipReason::BaseNotFetched,
                "nope",
                "받아 둔 기준 가지가 없음",
                "그 폴더에서 git fetch를 한 뒤 다시 점검하세요",
            ),
            (
                "alone",
                SkipReason::BaseBranchMissing,
                "nope",
                "그 이름의 가지가 없음",
                "기준 가지를 다시 적으세요",
            ),
            (
                "plain",
                SkipReason::BaseNotGit,
                "main",
                "git 저장소가 아니라 기준 가지를 읽을 수 없음",
                "기준 가지를 지우거나 폴더를 다시 등록하세요",
            ),
            (
                "blog",
                SkipReason::BaseSubdirMissing,
                "release",
                "기준 가지에 이 폴더가 없음",
                "기준 가지를 확인하거나 폴더를 다시 등록하세요",
            ),
        ] {
            let row = by_name(&out.personal, name);
            assert_eq!(row.skipped, Some(reason), "{name}");
            assert!(
                row.git.is_none() && row.stack == StackInfo::default(),
                "{name}"
            );
            let id = format!("project.base-missing:{name}");
            assert_eq!(findings_of(&out.personal, name), [id.as_str()]);
            let f = out.personal.findings.iter().find(|f| f.id == id).unwrap();
            assert_eq!(
                (f.severity, f.category, f.menu, f.scope),
                (
                    Severity::Medium,
                    Category::Inventory,
                    Menu::Project,
                    Scope::Personal
                ),
                "{name}"
            );
            assert_eq!(f.title, title, "{name}");
            assert_eq!(f.suggestion.as_deref(), Some(suggestion), "{name}");
            assert_eq!(f.evidence, [format!("기준 가지: {branch}")], "{name}");
        }
        assert_eq!(by_name(&out.personal, "demo").skipped, None);
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }

    // 기준 가지를 읽은 프로젝트의 결과에는 그 가지의 전체 커밋과 저장소 폴더가 남습니다. 꺼내 둔 가지의 커밋이 아닙니다.
    // 폴더 그대로 읽은 결과와 점검하지 못한 결과에는 남지 않습니다.
    #[test]
    fn a_project_read_from_its_base_branch_carries_the_full_commit() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let repo = home.join("code/demo-app");
        std::fs::create_dir_all(&repo).unwrap();
        git_cmd(&repo, &["init", "-q"]);
        let released = crate::testutil::commit_all(&repo, &[("a.txt", "1")]);
        git_cmd(&repo, &["branch", "release"]);
        let checked_out = crate::testutil::commit_all(&repo, &[("b.txt", "2")]);
        assert_ne!(released, checked_out);
        let cfg = Config::default();
        let mut warnings = Vec::new();

        // 원격이 없는 저장소를 원격 없이 등록하고 기준 가지를 적었으므로 그 저장소의 가지 release를 읽습니다.
        let on_base = ProjectConfig {
            base: Some("release".to_string()),
            ..project("demo-app", "~/code/demo-app", Scope::Personal)
        };
        let result = collect_project(&cfg, &on_base, &repo, &home, now(), &mut warnings);
        assert_eq!(result.skipped, None);
        assert_eq!(
            result.git.as_ref().and_then(|g| g.branch.as_deref()),
            Some("release")
        );
        let kept = result
            .base
            .as_ref()
            .expect("기준 가지를 읽은 결과에는 base가 있어야 합니다");
        let want = crate::testutil::git_out(&repo, &["rev-parse", "release"]);
        assert_eq!(kept.commit, want.trim());
        assert_eq!(kept.commit, released);
        assert_eq!(kept.repo, repo);

        // 기준 가지를 적지 않았고 원격도 없으면 폴더 그대로 읽습니다.
        let as_is = project("demo-app", "~/code/demo-app", Scope::Personal);
        let result = collect_project(&cfg, &as_is, &repo, &home, now(), &mut warnings);
        assert_eq!(result.skipped, None);
        assert_eq!(
            result.git.as_ref().map(|g| g.from),
            Some(crate::collect::git::ReadFrom::Folder)
        );
        assert!(result.base.is_none());

        // 폴더가 없으면 점검하지 못한 결과입니다.
        let gone = project("demo-gone", "~/code/demo-gone", Scope::Personal);
        let missing = home.join("code/demo-gone");
        let result = collect_project(&cfg, &gone, &missing, &home, now(), &mut warnings);
        assert_eq!(result.skipped, Some(SkipReason::FolderMissing));
        assert!(result.base.is_none());
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    // 원격 이름들입니다. git 요약이 없으면 panic합니다.
    fn remote_names(row: &crate::report::ProjectSummary) -> Vec<&str> {
        row.git
            .as_ref()
            .unwrap_or_else(|| panic!("{} 줄에 git 요약이 없습니다", row.name))
            .remotes
            .iter()
            .map(|r| r.name.as_str())
            .collect()
    }

    // 개인 보고서의 줄에는 주인이 개인 계정 목록에 있는 원격만 남습니다. 남의 저장소(acme)를 upstream으로 단
    // 개인 프로젝트도 그 원격의 이름·주소·호스트가 personal.json에 들어가지 않습니다.
    // 그 upstream 주소의 토큰은 여전히 결과로 나오고, 글에는 원격 이름만 있습니다. 회사 프로젝트의 줄은 원격을 모두 가집니다.
    #[test]
    fn personal_rows_keep_only_remotes_of_personal_owners() {
        let mut fx = fixture();
        register_repo(
            &mut fx,
            "tool",
            &[
                ("origin", "git@example.com:demo/tool.git"),
                (
                    "upstream",
                    "https://ghp_demo@example.com/acme/secret-upstream.git",
                ),
            ],
        );
        register_repo(
            &mut fx,
            "corp",
            &[
                ("origin", "git@example.com:acme/corp.git"),
                ("upstream", "https://example.com/demo/corp-up.git"),
            ],
        );
        for p in &mut fx.cfg.projects {
            if p.name == "corp" {
                p.scope = Scope::Company;
            }
        }
        let out = run_when_free(&fx).unwrap();

        let personal = report_text(&fx, ReportFile::Personal);
        for banned in ["acme", "secret-upstream"] {
            assert!(!personal.contains(banned), "{banned}: {personal}");
        }
        assert!(personal.contains("demo/tool"), "{personal}");
        assert_eq!(remote_names(by_name(&out.personal, "tool")), ["origin"]);
        let token = out
            .personal
            .findings
            .iter()
            .find(|f| f.id == "git.token-in-remote:tool")
            .expect("토큰 결과가 있어야 합니다");
        assert_eq!(token.evidence, vec!["remote: upstream"]);

        assert_eq!(
            remote_names(by_name(&out.local, "corp")),
            ["origin", "upstream"]
        );
        assert!(report_text(&fx, ReportFile::Local).contains("acme/corp"));
    }

    #[test]
    fn with_check_lock_runs_the_work_only_when_no_check_runs() {
        let fx = fixture();
        std::fs::create_dir_all(&fx.data).unwrap();
        let held = File::create(fx.data.join("check.lock")).unwrap();
        held.try_lock().unwrap();
        let mut ran = false;
        let err = with_check_lock(&fx.data, || {
            ran = true;
            Ok(())
        })
        .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<CheckError>(),
            Some(CheckError::Busy)
        ));
        assert!(!ran);
        held.unlock().unwrap();
        drop(held);
        // 일을 하는 동안은 점검이 잠금을 잡지 못합니다.
        assert!(with_check_lock(&fx.data, || Ok(check_running(&fx.data))).unwrap());
    }

    #[test]
    fn warnings_hide_project_folders_and_data_dir() {
        let mut fx = fixture();
        fx.register("locked");
        let locked = fx.home.join("code/locked");
        make_unreadable(&locked);
        let result = run_check(&fx.cfg, &fx.data, &fx.home, &offline(), now());
        restore_readable(&locked);
        let out = result.unwrap();
        let home = fx.home.to_string_lossy().into_owned();
        let data = fx.data.to_string_lossy().into_owned();
        let roots = scrub_roots(&fx.cfg, &fx.home, None);

        // run_check가 돌려주는 경고에는 실제 경로가 그대로 있습니다.
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
        assert!(out.warnings[0].contains(&home), "{}", out.warnings[0]);
        // 터미널 밖으로 보낼 때는 scrub_outcome_warnings로 가립니다.
        let scrubbed = scrub_outcome_warnings(&out, &fx.home, &fx.data, &roots);
        assert_eq!(scrubbed.len(), 1);
        assert!(
            scrubbed[0].contains("<locked 프로젝트 폴더>"),
            "{}",
            scrubbed[0]
        );
        assert!(!scrubbed[0].contains(&home) && !scrubbed[0].contains(&data));

        // 실패한 쪽도 scrub_failure로 데이터 폴더·프로젝트 폴더 경로를 가립니다.
        // (reports 자리에 파일이 있어 쓸 수 없음)
        std::fs::remove_dir_all(fx.data.join("reports")).unwrap();
        std::fs::write(fx.data.join("reports"), "x").unwrap();
        let failure = run_when_free(&fx).unwrap_err();
        let raw = format!("{:#}", failure.error);
        assert!(raw.contains(&data), "{raw}");
        let (text, warnings) = scrub_failure(&failure, &fx.home, &fx.data, &roots);
        assert!(text.contains("<데이터 폴더>/reports"), "{text}");
        assert!(!text.contains(&data) && !text.contains(&home), "{text}");
        assert!(warnings.iter().all(|w| !w.contains(&home)), "{warnings:?}");
    }

    #[test]
    fn scrub_paths_orders_data_dir_roots_and_home() {
        let home = Path::new("/h/demo");
        // 데이터 폴더와 다른 폴더 모두 홈 아래에 있어도 홈보다 먼저 바뀝니다. 안쪽 폴더(프로젝트 폴더)가 먼저입니다.
        let data = Path::new("/h/demo/.local/share/system-ops");
        let roots = vec![
            ("<훑을 폴더>".to_string(), PathBuf::from("/h/demo/code")),
            (
                "<inner 프로젝트 폴더>".to_string(),
                PathBuf::from("/h/demo/code/sub"),
            ),
            (
                "<far 프로젝트 폴더>".to_string(),
                PathBuf::from("/srv/work"),
            ),
        ];
        let text = "a /h/demo/.local/share/system-ops/cache/x, b /h/demo/code/sub/p, c /h/demo/code/q, \
                    d /srv/work/r, e /h/demo/other, f /data/h/demo/x";
        assert_eq!(
            scrub_paths(text, home, data, &roots),
            "a <데이터 폴더>/cache/x, b <inner 프로젝트 폴더>/p, c <훑을 폴더>/q, \
             d <far 프로젝트 폴더>/r, e ~/other, f /data/h/demo/x"
        );
        assert_eq!(
            scrub_paths("폴더를 찾을 수 없습니다: /srv/work", home, data, &roots),
            "폴더를 찾을 수 없습니다: <far 프로젝트 폴더>"
        );
    }

    #[test]
    fn error_text_hides_project_folders_and_scan_folders_behind_labels() {
        let mut fx = fixture();
        fx.register("app");
        // 홈 밖의 훑을 폴더도 가립니다. (프로젝트 폴더가 있는지는 보지 않습니다)
        fx.cfg.suggest.roots = vec!["~/code".to_string(), "/srv/demo-scan".to_string()];
        let roots = scrub_roots(&fx.cfg, &fx.home, None);
        let code = fx.home.join("code");
        // 프로젝트 폴더는 그 이름표로, 프로젝트 밖의 훑을 폴더 자리는 훑을 폴더 이름표로 가립니다.
        let text = format!(
            "a {}/x, b {}/x, c {}/notes, d /srv/demo-scan/y",
            code.join("app").display(),
            code.join("demo").display(),
            code.display()
        );
        assert_eq!(
            scrub_paths(&text, &fx.home, &fx.data, &roots),
            "a <app 프로젝트 폴더>/x, b <demo 프로젝트 폴더>/x, c <훑을 폴더>/notes, d <훑을 폴더>/y"
        );
    }

    // 가릴 폴더도 점검이 여는 것과 같은 꼴로 읽습니다. 손으로 `~//…`, `..`, 겹친 `/`를 넣어 적은
    // 프로젝트 폴더와 도구 폴더도 점검이 연 경로가 제 이름표로 가려집니다.
    #[test]
    fn scrub_roots_read_stored_folders_the_way_the_check_opens_them() {
        let home = Path::new("/fake-home");
        let data = Path::new("/fake-home/.local/share/system-ops");
        let mut cfg = Config::default();
        cfg.projects
            .push(project("app", "~//code/app", Scope::Personal));
        cfg.projects
            .push(project("web", "/srv//demo/skip/../web/", Scope::Company));
        cfg.items.push(tool_item(
            "demo-kit",
            "~/tools/skip/../demo-kit",
            Scope::Personal,
        ));
        let roots = scrub_roots(&cfg, home, None);
        assert_eq!(
            scrub_paths(
                "a /fake-home/code/app/x, b /srv/demo/web/y, c /fake-home/tools/demo-kit/.git",
                home,
                data,
                &roots
            ),
            "a <app 프로젝트 폴더>/x, b <web 프로젝트 폴더>/y, c <도구 demo-kit 폴더>/.git"
        );
    }

    #[test]
    fn scrub_roots_include_tool_folders_and_the_claude_folder() {
        let home = Path::new("/fake-home");
        let data = Path::new("/fake-home/.local/share/system-ops");
        let mut cfg = Config::default();
        cfg.suggest.roots.push("~/code".to_string());
        cfg.items
            .push(tool_item("demo-tool", "~/tools/demo-tool", Scope::Personal));
        // 폴더가 없는 항목(프로그램)은 가릴 폴더가 없습니다.
        cfg.items
            .push(ItemConfig::new(ItemKind::Program, "demo-cli"));

        let text = "a /fake-home/tools/demo-tool/.git, b /fake-home/.claude/plugins/x, \
                    c /fake-home/code/app, d /fake-home/other";
        let roots = scrub_roots(&cfg, home, None);
        assert_eq!(
            scrub_paths(text, home, data, &roots),
            "a <도구 demo-tool 폴더>/.git, b <Claude 설정 폴더>/plugins/x, \
             c <훑을 폴더>/app, d ~/other"
        );

        // 환경변수로 정한 폴더는 홈 밖이어도 가립니다. 설정의 config_dir이 있으면 그것이 먼저입니다.
        let roots = scrub_roots(&cfg, home, Some(OsString::from("/srv/claude-cfg")));
        assert_eq!(
            scrub_paths("x /srv/claude-cfg/plugins", home, data, &roots),
            "x <Claude 설정 폴더>/plugins"
        );
        cfg.claude.config_dir = Some("~/cfg/claude".into());
        let roots = scrub_roots(&cfg, home, Some(OsString::from("/srv/claude-cfg")));
        assert_eq!(
            scrub_paths("x /fake-home/cfg/claude/plugins", home, data, &roots),
            "x <Claude 설정 폴더>/plugins"
        );
    }

    #[test]
    fn expired_deadline_skips_requests_and_records_it() {
        let mut fx = fixture();
        let mut server = mockito::Server::new();
        let mock = server.mock("GET", mockito::Matcher::Any).expect(0).create();
        let post = server
            .mock("POST", mockito::Matcher::Any)
            .expect(0)
            .create();
        // 모든 출처가 가짜 서버를 보게 해서, 시한이 깨져도 진짜 인터넷으로 나가지 않습니다.
        fx.cfg.sources = sources_at(&server.url());
        let opts = CheckOptions {
            deadline: Duration::ZERO,
            device: false,
            ..CheckOptions::new()
        };
        let out = run_check(&fx.cfg, &fx.data, &fx.home, &opts, now()).unwrap();
        mock.assert();
        post.assert();
        let eol = out
            .personal
            .lookups
            .iter()
            .find(|l| l.source == "endoflife")
            .expect("endoflife 기록");
        assert!(!eol.ok);
        assert_eq!(eol.error.as_deref(), Some("시간 제한으로 생략"));
        assert!(
            out.warnings
                .iter()
                .any(|w| w.contains("endoflife") && w.contains("시간 제한으로 생략")),
            "{:?}",
            out.warnings
        );
    }

    #[test]
    fn device_programs_note_the_scope_of_the_device() {
        let program = |name: &str, version: Option<&str>| ProgramVersion {
            version: version.map(str::to_string),
            ..ProgramVersion::new(name, ProgramStatus::Unknown)
        };
        let mut used = UsedSources::default();
        // 장비 프로그램은 이 장비의 구분(여기서는 회사)에 적습니다. 버전을 읽지 못한 rustc(github), 지난 버전이 남은 읽지 못함 줄 gh(github), 출처가 없는 git은 묻지 않습니다.
        note_program_sources(
            &[
                program("claude", Some("2.0.0")),
                program("node", Some("22.1.0")),
                program("rustc", None),
                program("git", Some("2.50.1")),
                ProgramVersion {
                    status: ProgramStatus::Unread,
                    ..program("gh", Some("2.0.0"))
                },
            ],
            Scope::Company,
            &ProgramSources::default(),
            false,
            &mut used,
        );
        assert!(used.contains(Scope::Company, "npm"));
        assert!(used.contains(Scope::Company, "endoflife"));
        assert!(!used.contains(Scope::Company, "github"));
        for source in ["npm", "endoflife", "github"] {
            assert!(!used.contains(Scope::Personal, source), "{source}");
        }
    }

    // github-token을 썼다는 표시는 토큰 파일이 있는 실행에서 GitHub 릴리스를 읽는 줄이 있는 범위에만 합니다.
    #[test]
    fn token_source_is_noted_only_with_a_token_file_and_a_github_row() {
        let row = |name: &str| ProgramVersion {
            version: Some("1.0.0".to_string()),
            ..ProgramVersion::new(name, ProgramStatus::Unknown)
        };
        // gh는 GitHub 릴리스, claude는 npm, node는 endoflife에서 읽습니다.
        for (rows, token_file, noted) in [
            (vec![row("gh")], true, true),
            (vec![row("gh")], false, false),
            (vec![row("claude"), row("node")], true, false),
        ] {
            let mut used = UsedSources::default();
            note_program_sources(
                &rows,
                Scope::Personal,
                &ProgramSources::default(),
                token_file,
                &mut used,
            );
            assert_eq!(used.contains(Scope::Personal, "github-token"), noted);
            assert!(!used.contains(Scope::Company, "github-token"));
        }
    }

    // 개인 장비의 프로그램이 쓴 출처는 개인 보고서의 조회 기록에만 들어갑니다.
    // 그 조회가 실패하면 개인 범위의 lookup.failed 하나만 생기고, 회사 보고서에는 기록도 결과도 없습니다.
    #[test]
    fn a_personal_devices_program_lookups_stay_in_the_personal_report() {
        let program = |name: &str| ProgramVersion {
            version: Some("1.0.0".to_string()),
            ..ProgramVersion::new(name, ProgramStatus::Unknown)
        };
        // claude는 npm, node는 endoflife에서 최신 버전을 묻습니다.
        let programs = vec![program("claude"), program("node")];
        let mut used = UsedSources::default();
        note_program_sources(
            &programs,
            Scope::Personal,
            &ProgramSources::default(),
            false,
            &mut used,
        );
        let statuses = [
            status("npm", false, Some("응답 오류 (500)")),
            status("endoflife", true, None),
        ];
        let failed = lookup_failure_findings(&statuses, &used, now());
        let scopes: Vec<(&str, Scope)> = failed.iter().map(|f| (f.id.as_str(), f.scope)).collect();
        assert_eq!(scopes, [("lookup.failed:npm", Scope::Personal)]);

        let (personal, local) = build_reports(
            &[],
            &[(
                DeviceSection::read("demo-mac", now(), None, programs),
                Scope::Personal,
            )],
            &[],
            &statuses,
            &used,
            &failed,
            now(),
        );
        let sources = |r: &Report| {
            r.lookups
                .iter()
                .map(|l| l.source.clone())
                .collect::<Vec<_>>()
        };
        let failures = |r: &Report| {
            r.findings
                .iter()
                .filter(|f| f.id.starts_with("lookup.failed:"))
                .map(|f| (f.id.clone(), f.scope))
                .collect::<Vec<_>>()
        };
        assert_eq!(sources(&personal), ["npm", "endoflife"]);
        assert_eq!(
            failures(&personal),
            [("lookup.failed:npm".to_string(), Scope::Personal)]
        );
        assert!(sources(&local).is_empty(), "{:?}", local.lookups);
        assert!(failures(&local).is_empty(), "{:?}", local.findings);
    }

    #[test]
    fn unreadable_project_keeps_a_skipped_row_and_a_collect_failed_finding() {
        let mut fx = fixture();
        fx.register("locked");
        let locked = fx.home.join("code/locked");
        make_unreadable(&locked);
        let result = run_check(&fx.cfg, &fx.data, &fx.home, &offline(), now());
        restore_readable(&locked);
        let out = result.unwrap();

        // 경고와 함께 finding으로도 남아, 화면을 다시 열어도 보입니다.
        let failed = out
            .personal
            .findings
            .iter()
            .find(|f| f.id == "collect.failed:locked")
            .expect("collect.failed finding");
        assert_eq!(failed.severity, Severity::Low);
        assert_eq!(failed.category, Category::Inventory);
        assert_eq!(failed.menu, Menu::Project);
        assert_eq!(failed.scope, Scope::Personal);
        assert_eq!(failed.project.as_deref(), Some("locked"));
        assert_eq!(failed.title, "프로젝트를 읽지 못해 건너뜀");
        // 오류 글(경로가 들어 있음)은 넣지 않습니다.
        assert!(failed.evidence.is_empty());
        let json = serde_json::to_string(&out.personal).unwrap();
        assert!(!json.contains(fx.home.to_str().unwrap()), "{json}");
        // 프로젝트 줄은 남고, 그 줄에 까닭이 붙습니다. 스택·git·패키지는 비어 있고 판정하지 않습니다.
        let row = by_name(&out.personal, "locked");
        assert_eq!(row.skipped, Some(SkipReason::Unreadable));
        assert!(row.git.is_none() && row.stack == StackInfo::default());
        assert_eq!(row.packages.total, 0);
        assert_eq!(row.verdict, crate::verdict::ProjectVerdict::default());
        assert_eq!(by_name(&out.personal, "demo").skipped, None);
        assert_eq!(
            read_report(&fx.data, ReportFile::Personal).unwrap(),
            Some(out.personal)
        );

        // 다시 읽을 수 있게 되면 까닭과 결과가 사라집니다.
        let again = run_when_free(&fx).unwrap();
        assert!(
            again
                .personal
                .findings
                .iter()
                .all(|f| !f.id.starts_with("collect.failed:"))
        );
        assert_eq!(by_name(&again.personal, "locked").skipped, None);
    }

    #[test]
    fn an_unreadable_project_keeps_a_row_and_loses_its_old_findings() {
        let mut fx = fixture();
        fx.register("a");
        let a = fx.home.join("code/a");
        std::fs::create_dir_all(&a).unwrap();
        // 하루 전 점검으로 a 의 줄을 만들고, 그 보고서에 a 의 취약점 결과를 넣어 둡니다.
        let earlier = now() - chrono::Duration::days(1);
        let first = run_when_free_with(&fx, &offline(), earlier).unwrap();
        let mut previous = first.personal;
        previous.findings.push(
            Finding::new(
                "vuln.package:a/npm/lodash@4.17.20",
                Scope::Personal,
                Menu::Project,
                Severity::High,
                Category::Security,
                "의존성에 알려진 취약점이 있음",
                earlier,
            )
            .with_project("a"),
        );
        write_report(&fx.data, &previous).unwrap();

        // 이번에는 a 를 읽지 못합니다.
        make_unreadable(&a);
        let result = run_when_free(&fx);
        restore_readable(&a);
        let out = result.unwrap();
        let row = by_name(&out.personal, "a");
        assert_eq!(row.skipped, Some(SkipReason::Unreadable));
        assert_eq!(row.checked_at, now());
        assert_eq!(findings_of(&out.personal, "a"), ["collect.failed:a"]);
    }

    // 들어갈 수 없는 폴더(권한 000)는 git도 열지 못해 "저장소가 아님"처럼 보입니다.
    // 그래도 원격이 바뀐 것이나 기준 가지를 읽을 수 없는 것으로 알리지 않고, 읽지 못한 프로젝트가 됩니다.
    // (줄의 까닭은 Unreadable, 결과는 collect.failed 하나, 그 프로젝트의 경고 하나)
    fn check_with_locked_folder(fx: &Fixture, folder: &Path) -> CheckOutcome {
        make_unreadable(folder);
        let result = run_when_free(fx);
        restore_readable(folder);
        result.unwrap()
    }

    fn assert_only_unreadable(fx: &Fixture, out: &CheckOutcome, name: &str) {
        let row = by_name(&out.personal, name);
        assert_eq!(row.skipped, Some(SkipReason::Unreadable), "{name}");
        let failed = format!("collect.failed:{name}");
        assert_eq!(findings_of(&out.personal, name), [failed.as_str()]);
        assert!(
            out.personal
                .findings
                .iter()
                .all(|f| !f.id.starts_with("project.remote-changed:")),
            "{:?}",
            out.personal.findings
        );
        // 경고는 이 프로젝트의 것 하나이고, 폴더를 읽을 수 없다고 말합니다. (경로는 경고에만 있습니다)
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
        assert!(
            out.warnings[0].starts_with(&format!("경고: {name}: 폴더를 읽을 수 없습니다: ")),
            "{}",
            out.warnings[0]
        );
        let json = serde_json::to_string(&out.personal).unwrap();
        assert!(!json.contains(fx.home.to_str().unwrap()), "{json}");
    }

    #[test]
    fn a_locked_folder_registered_with_a_remote_is_unreadable_not_a_changed_remote() {
        let mut fx = fixture();
        let locked = register_repo(
            &mut fx,
            "locked",
            &[("origin", "git@example.com:demo/locked.git")],
        );
        assert!(fx.cfg.projects.last().unwrap().remote.is_some());
        let out = check_with_locked_folder(&fx, &locked);
        assert_only_unreadable(&fx, &out, "locked");
    }

    #[test]
    fn a_locked_folder_registered_with_a_remote_and_a_base_is_unreadable_not_a_missing_base() {
        let mut fx = fixture();
        let locked = register_repo(
            &mut fx,
            "locked",
            &[("origin", "git@example.com:demo/locked.git")],
        );
        fx.cfg.projects.last_mut().unwrap().base = Some("main".to_string());
        let out = check_with_locked_folder(&fx, &locked);
        assert_only_unreadable(&fx, &out, "locked");
    }

    #[test]
    fn a_locked_folder_registered_without_a_remote_but_with_a_base_is_unreadable() {
        let mut fx = fixture();
        let locked = register_repo(&mut fx, "locked", &[]);
        let registered = fx.cfg.projects.last_mut().unwrap();
        assert!(registered.remote.is_none());
        registered.base = Some("main".to_string());
        let out = check_with_locked_folder(&fx, &locked);
        assert_only_unreadable(&fx, &out, "locked");
    }

    // 개인 프로젝트 demo와 회사 프로젝트 svc, 그리고 폴더가 없어 찾을 수 없는 회사 도구 tool이 있는 설정입니다. 이 장비는 회사 PC demo-mac입니다.
    fn fixture_with_company_plugin() -> Fixture {
        let mut fx = fixture();
        ensure_this_device(&mut fx);
        add_company_project(&mut fx);
        fx.cfg
            .items
            .push(tool_item("tool", "~/tools/tool", Scope::Company));
        fx
    }

    fn report_text(fx: &Fixture, file: ReportFile) -> String {
        std::fs::read_to_string(fx.data.join("reports").join(file.file_name())).unwrap()
    }

    #[test]
    fn report_is_rewritten_when_only_plugins_of_that_scope_were_checked() {
        let fx = fixture_with_company_plugin();
        let first = run_check(&fx.cfg, &fx.data, &fx.home, &offline(), now()).unwrap();
        assert!(
            first
                .local
                .findings
                .iter()
                .any(|f| f.id == "plugin.missing:demo-mac/tool/tool")
        );
        let personal_before = report_text(&fx, ReportFile::Personal);

        // 하루 뒤 개인 프로젝트만 점검합니다. 회사 프로젝트는 점검하지 않았지만 회사 플러그인은 새로 봤습니다.
        let later = now() + chrono::Duration::days(1);
        let out = run_when_free_with(&fx, &only(&["demo"]), later).unwrap();
        let local = &out.local;
        assert_eq!(local.generated_at, later);
        // 회사 프로젝트의 줄·결과·점검 시각은 이전 것을 그대로 둡니다.
        assert_eq!(local.projects, first.local.projects);
        assert_eq!(project_names(local), vec!["svc"]);
        assert_eq!(by_name(local, "svc").checked_at, now());
        // 플러그인과 프로젝트 없는 결과는 새것입니다. (처음 발견한 시각은 이어 갑니다)
        let missing = local
            .findings
            .iter()
            .find(|f| f.id == "plugin.missing:demo-mac/tool/tool")
            .expect("plugin.missing");
        assert_eq!((missing.first_seen, missing.last_seen), (now(), later));
        assert_eq!(local.plugins.len(), 1);
        assert_eq!(
            read_report(&fx.data, ReportFile::Local).unwrap().as_ref(),
            Some(local)
        );

        // 개인 보고서는 프로젝트를 점검했으니 새 시각입니다.
        assert_ne!(report_text(&fx, ReportFile::Personal), personal_before);
        assert_eq!(by_name(&out.personal, "demo").checked_at, later);
    }

    #[test]
    fn report_stays_untouched_when_nothing_of_that_scope_was_checked() {
        let fx = fixture_with_company_plugin();
        run_check(&fx.cfg, &fx.data, &fx.home, &offline(), now()).unwrap();
        let personal_before = report_text(&fx, ReportFile::Personal);

        // 회사 프로젝트만 점검합니다. 개인 범위에는 플러그인도 장비 정보도 없으니 개인 보고서는 글자 하나 바뀌지 않습니다.
        let later = now() + chrono::Duration::days(1);
        let out = run_when_free_with(&fx, &only(&["svc"]), later).unwrap();
        assert_eq!(report_text(&fx, ReportFile::Personal), personal_before);
        assert_eq!(out.personal.generated_at, now());
        assert_eq!(by_name(&out.local, "svc").checked_at, later);
    }

    #[test]
    fn removing_the_last_plugin_of_a_scope_clears_it_from_that_report() {
        let mut fx = fixture_with_company_plugin();
        let first = run_check(&fx.cfg, &fx.data, &fx.home, &offline(), now()).unwrap();
        assert_eq!(first.local.plugins.len(), 1);

        // 회사 도구를 설정에서 지우고 개인 프로젝트만 점검합니다. 회사 범위에서 새로 모은 것은 없지만,
        // 지난 보고서의 플러그인과 그 결과는 이제 틀린 내용이라 다시 써서 지워야 합니다.
        fx.cfg.items.clear();
        let later = now() + chrono::Duration::days(1);
        let out = run_when_free_with(&fx, &only(&["demo"]), later).unwrap();
        assert!(out.local.plugins.is_empty());
        assert!(
            out.local
                .findings
                .iter()
                .all(|f| f.id != "plugin.missing:demo-mac/tool/tool")
        );
        assert_eq!(out.local.generated_at, later);
        // 회사 프로젝트의 줄은 그대로입니다.
        assert_eq!(out.local.projects, first.local.projects);
        assert_eq!(
            read_report(&fx.data, ReportFile::Local).unwrap(),
            Some(out.local)
        );
    }

    #[test]
    fn device_info_alone_rewrites_the_local_report() {
        // 장비 점검(device)은 시험에서 개발자 장비를 읽지 않도록, merge_and_write에 바로 새 보고서를 넣어 봅니다.
        let fx = fixture_with_company_plugin();
        let first = run_check(&fx.cfg, &fx.data, &fx.home, &offline(), now()).unwrap();
        let later = now() + chrono::Duration::days(1);
        let mut fresh = empty_fresh(ReportFile::Local, later);
        fresh.devices = vec![DeviceSection::read("demo-mac", later, None, Vec::new())];
        let mut warnings = Vec::new();
        let registered = vec!["svc".to_string()];
        let merged = merge_and_write(
            &fx.data,
            fresh,
            read_previous(&fx.data, ReportFile::Local),
            &registered,
            (&fx.cfg, &Seen::Missing),
            None,
            &mut warnings,
        )
        .unwrap();
        assert_eq!(merged.generated_at, later);
        assert_eq!(
            merged.devices,
            vec![DeviceSection::read("demo-mac", later, None, Vec::new())]
        );
        assert_eq!(merged.projects, first.local.projects);
        // 이번에 플러그인을 보지 않았으니 플러그인과 그 결과는 비어 있습니다.
        assert!(merged.plugins.is_empty());
        assert!(merged.findings.iter().all(|f| project_of(f).is_some()));
        assert_eq!(
            read_report(&fx.data, ReportFile::Local).unwrap(),
            Some(merged)
        );

        // 새로 모은 것이 하나도 없으면 파일을 건드리지 않습니다.
        let before = report_text(&fx, ReportFile::Local);
        let nothing = empty_fresh(ReportFile::Local, later + chrono::Duration::days(1));
        let kept = merge_and_write(
            &fx.data,
            nothing,
            read_previous(&fx.data, ReportFile::Local),
            &registered,
            (&fx.cfg, &Seen::Missing),
            None,
            &mut warnings,
        )
        .unwrap();
        assert_eq!(kept.generated_at, later);
        assert_eq!(report_text(&fx, ReportFile::Local), before);
        assert!(warnings.is_empty());
    }

    // 이번 점검에서 아무것도 모으지 않은 새 보고서입니다.
    fn empty_fresh(file: ReportFile, at: DateTime<Utc>) -> Report {
        let (personal, local) = build_reports(&[], &[], &[], &[], &UsedSources::default(), &[], at);
        match file {
            ReportFile::Personal => personal,
            ReportFile::Local => local,
        }
    }

    // 회사 프로젝트 demo-work와 개인 프로젝트 demo-blog가 한 저장소(demo/demo-mono)를 나눠 등록하고 demo-blog를 server에
    // 떠 있다고 적은 설정입니다. 원격의 주인이 회사 쪽인 개인 프로젝트 demo-blocked는 막힙니다. 개인 계정은 demo이고
    // 장비는 개인 서버 셋(demo-home, demo-mini, demo-server)입니다.
    fn shared_repo_config(server: &str) -> Config {
        let with_remote = |url: &str, p: ProjectConfig| ProjectConfig {
            remote: Some(url.to_string()),
            ..p
        };
        let mono = "https://github.com/demo/demo-mono.git";
        let blocked = "https://github.com/example-corp/demo-blocked.git";
        Config {
            identity: crate::deploy::testkit::logins(&["demo"]),
            devices: ["demo-home", "demo-mini", "demo-server"]
                .iter()
                .map(|&d| device_entry(d, DeviceKind::Server, Scope::Personal, Some(d)))
                .collect(),
            projects: vec![
                with_remote(
                    mono,
                    project("demo-work", "~/code/demo-work", Scope::Company),
                ),
                ProjectConfig {
                    deployed: Some(server.to_string()),
                    ..with_remote(
                        mono,
                        project("demo-blog", "~/code/demo-blog", Scope::Personal),
                    )
                },
                with_remote(
                    blocked,
                    project("demo-blocked", "~/code/demo-blocked", Scope::Personal),
                ),
            ],
            ..Config::default()
        }
    }

    // [Q1] 지난 목록에 demo-work라는 등록하지 않은 것의 줄과 demo-work라는 컨테이너가 있는데 그사이 demo-work를 회사
    // 프로젝트로 등록했으면, 새로 모은 것이 있는 길과 지난 보고서를 그대로 두는 길 모두에서 그 줄과 컨테이너와 결과가
    // 개인 보고서에서 빠지고 withheld가 오릅니다. 그대로 두는 길은 generatedAt을 바꾸지 않습니다.
    #[test]
    fn stored_deploy_rows_are_filtered_again_on_both_paths() {
        use crate::report::tests::{candidate, container, deploy_result, linked, section};
        use crate::report::{DeploySection, DeployedProject, UnregisteredDeploy};
        let mut fx = fixture();
        let (day1, day2) = (now() - chrono::Duration::days(1), now());
        // 서버 demo-home의 구역 하나를 든 개인 보고서입니다. 거르기 전의 값입니다.
        let stored = |at: DateTime<Utc>| {
            let deploy = DeploySection {
                unregistered: vec![
                    UnregisteredDeploy {
                        containers: vec![container("demo-work-app-1"), container("demo-work-db-1")],
                        ..candidate("demo-work", &[])
                    },
                    candidate("demo-shop", &[]),
                ],
                ..section(vec![DeployedProject {
                    containers: vec![container("demo-blog-web-1"), container("demo-work")],
                    ..linked("demo-blog")
                }])
            };
            let mut report = empty_fresh(ReportFile::Personal, at);
            report.devices = vec![DeviceSection {
                deploy: Some(deploy),
                ..DeviceSection::read("demo-home", at, None, Vec::new())
            }];
            report.findings = ["demo-blog-web-1", "demo-work"]
                .iter()
                .map(|c| {
                    let id = format!("deploy.container:demo-home/demo-blog/{c}");
                    deploy_result(&id, "demo-blog")
                })
                .collect();
            report
        };
        fx.cfg
            .projects
            .push(project("demo-work", "~/code/demo-work", Scope::Company));
        let registered = vec!["demo".to_string()];
        let mut warnings = Vec::new();

        // ① 새로 모은 것이 있는 길입니다. 지난 보고서 없이 그 구역을 든 새 보고서를 넘깁니다.
        let merged = merge_and_write(
            &fx.data,
            stored(day2),
            Ok(None),
            &registered,
            (&fx.cfg, &Seen::Missing),
            None,
            &mut warnings,
        )
        .unwrap();
        let merged_text = report_text(&fx, ReportFile::Personal);

        // ② 새로 모은 것이 없는 길입니다. 거르지 않은 보고서를 써 두고 빈 새 보고서를 넘깁니다.
        write_report(&fx.data, &stored(day1)).unwrap();
        assert!(report_text(&fx, ReportFile::Personal).contains("demo-work"));
        let kept = merge_and_write(
            &fx.data,
            empty_fresh(ReportFile::Personal, day2),
            read_previous(&fx.data, ReportFile::Personal),
            &registered,
            (&fx.cfg, &Seen::Missing),
            None,
            &mut warnings,
        )
        .unwrap();
        assert_eq!(kept.generated_at, day1);
        let kept_text = report_text(&fx, ReportFile::Personal);

        for (report, text) in [(&merged, &merged_text), (&kept, &kept_text)] {
            let deploy = report.devices[0].deploy.as_ref().unwrap();
            let rows: Vec<&str> = deploy
                .unregistered
                .iter()
                .map(|r| r.name.as_str())
                .collect();
            assert_eq!(rows, ["demo-shop"]);
            let left: Vec<&str> = deploy.projects[0]
                .containers
                .iter()
                .map(|c| c.name.as_str())
                .collect();
            assert_eq!(left, ["demo-blog-web-1"]);
            assert_eq!(deploy.withheld, 3);
            let ids: Vec<&str> = report.findings.iter().map(|f| f.id.as_str()).collect();
            assert_eq!(
                ids,
                ["deploy.container:demo-home/demo-blog/demo-blog-web-1"]
            );
            assert!(text.contains("demo-shop"), "{text}");
            assert!(!text.contains("demo-work"), "{text}");
        }
        assert_eq!(
            read_report(&fx.data, ReportFile::Personal).unwrap(),
            Some(kept)
        );
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    // 서버의 거르개는 그 서버에 떠 있다고 적은 프로젝트(demo-blog)와 같은 저장소만 빼고 짓습니다. 그래서 같은 저장소의
    // 이미지는 demo-home의 거르개에서만 걸리지 않고 demo-mini의 거르개에는 걸립니다. 회사 프로젝트와 막힌 프로젝트의
    // 이름은 두 거르개 모두에 걸리고, 떠 있다고 적은 개인 프로젝트의 이름은 어느 쪽에도 걸리지 않습니다.
    #[test]
    fn the_guard_of_a_server_leaves_out_repositories_of_projects_declared_there() {
        let cfg = shared_repo_config("demo-home");
        let home = guard_for(&cfg, "demo-home");
        let mini = guard_for(&cfg, "demo-mini");
        let image = Some("ghcr.io/demo/demo-mono:1");
        assert!(mini.catches_stored("demo-mono-web-1", image));
        assert!(!home.catches_stored("demo-mono-web-1", image));
        for guard in [&home, &mini] {
            assert!(guard.catches_stored("demo-work", None));
            assert!(guard.catches_stored("demo-blocked", None));
            assert!(!guard.catches_stored("demo-blog", None));
        }
    }

    // [Q1] 설정에 없는 서버(보고서에만 남은 구역)의 거르개는 빼는 저장소 없이 가장 넓게 가립니다. 회사 프로젝트와 같은
    // 저장소를 적은 저장된 등록하지 않은 것의 줄은, 그 저장소의 개인 프로젝트를 떠 있다고 적은 서버의 거르개에는 걸리지
    // 않고 설정에 없는 서버의 거르개에는 걸립니다. 줄의 이름과 컨테이너 이름은 어느 프로젝트와도 달라 저장소만 봅니다.
    #[test]
    fn the_guard_of_a_server_missing_from_the_config_leaves_no_repository_out() {
        use crate::report::UnregisteredDeploy;
        use crate::report::tests::candidate;
        let cfg = shared_repo_config("demo-server");
        let row = UnregisteredDeploy {
            repo: Some("demo/demo-mono".to_string()),
            repo_host: Some("github.com".to_string()),
            ..candidate("demo-stack", &[])
        };
        assert!(!guard_for(&cfg, "demo-server").catches_row(&row));
        assert!(guard_for(&cfg, "demo-gone").catches_row(&row));
    }

    // 판정에 넣는 프로젝트는 개인 서버에만 있어, 같은 이름의 장비가 회사 장비면 그 거르개는 빼는 저장소 없이 짓습니다.
    // 그 회사 서버에 떠 있다고 적은 회사 프로젝트(demo-work)의 저장소를 적은 줄은 그 거르개에 걸리고, 같은 저장소의
    // 개인 프로젝트(demo-blog)를 떠 있다고 적은 개인 서버(demo-mini)의 거르개에는 걸리지 않습니다.
    #[test]
    fn the_guard_of_a_company_device_of_that_name_leaves_no_repository_out() {
        use crate::report::UnregisteredDeploy;
        use crate::report::tests::candidate;
        let mut cfg = shared_repo_config("demo-mini");
        for device in &mut cfg.devices {
            if device.name == "demo-home" {
                device.scope = Scope::Company;
            }
        }
        for project in &mut cfg.projects {
            if project.name == "demo-work" {
                project.deployed = Some("demo-home".to_string());
            }
        }
        let row = UnregisteredDeploy {
            repo: Some("demo/demo-mono".to_string()),
            repo_host: Some("github.com".to_string()),
            ..candidate("demo-stack", &[])
        };
        assert!(guard_for(&cfg, "demo-home").catches_row(&row));
        assert!(!guard_for(&cfg, "demo-mini").catches_row(&row));
    }

    // 이 장비가 없을 때의 경고 가운데 장비가 정해지지 않은 항목이 count개 있을 때의 꼴입니다.
    // 경고 글을 글자 그대로 견주려고 제품의 함수(no_this_device_warning)를 부르지 않고 시험 안에 적습니다.
    fn undecided_items_warning(count: usize) -> String {
        format!(
            "경고: 장비가 정해지지 않은 항목 {count}개는 점검하지 않습니다. 이 장비를 등록하면 그 장비의 것이 됩니다. `system-ops device add <이름> --kind <pc|server> --scope <personal|company> --this`로 등록하거나, 이미 등록한 장비면 `system-ops device this <이름>`으로 정하세요"
        )
    }

    // 이 장비가 없을 때의 경고 가운데 장비가 정해지지 않은 항목이 없을 때의 꼴입니다. 위와 같은 까닭으로 시험 안에 글자 그대로 적습니다.
    const SKIPPED_PROGRAM_CHECK: &str = "경고: 이 장비를 등록하지 않아 이 장비의 프로그램 점검을 건너뜁니다. `system-ops device add <이름> --kind <pc|server> --scope <personal|company> --this`로 등록하거나, 이미 등록한 장비면 `system-ops device this <이름>`으로 정하세요";

    // 등록한 이 장비가 있는 설정으로 바꿉니다. 장비 목록은 demo-mac 하나로 덮어씁니다.
    fn with_this_device(fx: &mut Fixture, scope: Scope) {
        fx.cfg.devices = vec![DeviceEntry {
            name: "demo-mac".into(),
            kind: DeviceKind::Pc,
            scope,
            ssh: None,
        }];
        fx.cfg.this_device = Some("demo-mac".into());
    }

    // 항목을 넣는 도우미가 부릅니다. 항목은 이 장비가 있어야 점검되므로, 이 장비가 없으면 회사 PC demo-mac을 이 장비로 넣습니다.
    // 그때 장비 목록이 demo-mac 하나로 덮이므로(with_this_device) 다른 장비는 이 도우미를 부른 뒤에 넣습니다.
    // 이미 있으면 그대로 둡니다. (이 장비의 구분은 이 장비 구역에만 영향을 줍니다)
    fn ensure_this_device(fx: &mut Fixture) {
        if fx.cfg.this_device().is_none() {
            with_this_device(fx, Scope::Company);
        }
    }

    // 장비 점검을 켠 오프라인 옵션입니다. 등록한 프로그램 항목이 없으면 셸을 띄우지 않고 구역만 생깁니다.
    // 항목이 있으면 이 장비를 /bin/sh와 임시 홈으로 읽습니다(시험을 돌리는 계정의 셸과 시작 파일은 돌지 않습니다).
    fn with_device() -> CheckOptions {
        CheckOptions {
            device: true,
            ..offline()
        }
    }

    // 옛 이름(old-mac)의 장비 구역(node 줄 하나, 두 시각 at)과 그 보고서 구분의 프로그램 결과 하나를 심습니다.
    fn with_old_device_results(mut report: Report, at: DateTime<Utc>) -> Report {
        report.devices = vec![DeviceSection::read(
            "old-mac",
            at,
            None,
            vec![ProgramVersion {
                version: Some("22.1.0".into()),
                latest: Some("24.0.0".into()),
                ..ProgramVersion::new("node", crate::collect::device::ProgramStatus::Major)
            }],
        )];
        let mut finding = Finding::new(
            "program.outdated:old-mac/node",
            report.file.scope(),
            Menu::Program,
            Severity::Medium,
            Category::Version,
            "old-mac 프로그램이 뒤처짐 (안내)",
            at,
        );
        finding.host = Some("old-mac".into());
        report.findings.push(finding);
        report
    }

    // 그 장비의 프로그램 결과입니다. (점검이 만드는 꼴: id에 장비, host가 장비, 범위는 그 보고서의 구분)
    fn program_result(file: ReportFile, device: &str, name: &str, at: DateTime<Utc>) -> Finding {
        let id = format!("program.outdated:{device}/{name}");
        let title = format!("{device} 프로그램이 뒤처짐 (안내)");
        let finding = Finding::new(
            &id,
            file.scope(),
            Menu::Program,
            Severity::Medium,
            Category::Version,
            &title,
            at,
        );
        Finding {
            host: Some(device.to_string()),
            ..finding
        }
    }

    // 보고서의 장비 구역 이름입니다. (보고서 차례)
    fn section_names(report: &Report) -> Vec<&str> {
        report.devices.iter().map(|d| d.name.as_str()).collect()
    }

    // 보고서의 프로그램 결과 id입니다.
    fn program_ids(report: &Report) -> Vec<&str> {
        report
            .findings
            .iter()
            .filter(|f| f.menu == Menu::Program)
            .map(|f| f.id.as_str())
            .collect()
    }

    // 회사 프로젝트의 보고서 줄입니다.
    fn company_row(name: &str, at: DateTime<Utc>) -> crate::report::ProjectSummary {
        crate::report::ProjectSummary {
            scope: Scope::Company,
            name: name.to_string(),
            kind: crate::model::ProjectKind::Internal,
            is_git: false,
            stack: StackInfo::default(),
            git: None,
            packages: crate::report::PackageCounts::default(),
            verdict: crate::verdict::ProjectVerdict::default(),
            checked_at: at,
            skipped: None,
        }
    }

    #[test]
    fn without_this_device_the_program_check_is_skipped_with_one_warning() {
        let fx = fixture();
        assert!(fx.cfg.this_device().is_none());
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        let skipped = out
            .warnings
            .iter()
            .filter(|w| *w == SKIPPED_PROGRAM_CHECK)
            .count();
        assert_eq!(skipped, 1, "{:?}", out.warnings);
        assert!(out.personal.devices.is_empty());
        assert!(out.local.devices.is_empty());
    }

    // `--version`에 "<이름> 1.2.3"을 출력하는 실행 파일을 만들고 그 경로를 돌려줍니다.
    // marker가 Some이면 실행될 때 그 파일을 만듭니다.
    fn fake_program(fx: &Fixture, name: &str, marker: Option<&Path>) -> String {
        use std::os::unix::fs::PermissionsExt;
        let bin = fx.home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let path = bin.join(name);
        let touch = marker
            .map(|m| format!("touch '{}'\n", m.display()))
            .unwrap_or_default();
        std::fs::write(&path, format!("#!/bin/sh\n{touch}echo \"{name} 1.2.3\"\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.to_str().unwrap().to_string()
    }

    // 프로그램 항목 하나를 설정에 더합니다. command가 None이면 이름을 실행합니다.
    fn add_program(fx: &mut Fixture, name: &str, command: Option<&str>) {
        let mut item = crate::config::ItemConfig::new(ItemKind::Program, name);
        item.command = command.map(str::to_string);
        fx.cfg.items.push(item);
    }

    // 다른 장비 demo-mini를 등록합니다. ssh 별칭이 없어 점검이 그 장비에 닿으려 하지 않습니다.
    fn with_other_device(fx: &mut Fixture) {
        fx.cfg.devices.push(DeviceEntry {
            name: "demo-mini".into(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: None,
        });
    }

    // 보고서에 든 이 장비(demo-mac) 구역의 프로그램 줄입니다. 구역이 없으면 빈 목록입니다.
    fn programs_of(report: &Report) -> &[ProgramVersion] {
        report
            .devices
            .iter()
            .find(|d| d.name == "demo-mac")
            .map(|d| d.programs.as_slice())
            .unwrap_or(&[])
    }

    fn program_names(report: &Report) -> Vec<&str> {
        programs_of(report)
            .iter()
            .map(|p| p.name.as_str())
            .collect()
    }

    #[test]
    fn registered_programs_are_asked_with_the_command_as_written() {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Personal);
        add_program(&mut fx, "demo-b", Some("/opt/demo/bin/demo-b"));
        fx.cfg
            .items
            .push(crate::config::ItemConfig::new(ItemKind::Tool, "demo-tools"));
        add_program(&mut fx, "demo-a", None);
        add_program(&mut fx, "demo-c", Some("~/bin/demo-c"));
        let asks: Vec<(String, String)> = registered_programs(&fx.cfg, "demo-mac")
            .into_iter()
            .map(|ask| (ask.name, ask.command))
            .collect();
        assert_eq!(
            asks,
            vec![
                ("demo-b".to_string(), "/opt/demo/bin/demo-b".to_string()),
                ("demo-a".to_string(), "demo-a".to_string()),
                ("demo-c".to_string(), "~/bin/demo-c".to_string())
            ]
        );
    }

    // 버전을 읽을 프로그램은 그 장비의 항목만입니다. 장비를 적지 않은 항목은 이 장비(demo-mac)의 것이고,
    // 설정 순서는 지금 그대로이고 명령은 적힌 그대로입니다(`~`는 장비의 셸이 풉니다).
    #[test]
    fn registered_programs_are_those_of_the_device() {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Personal);
        with_other_device(&mut fx);
        for (device, name, command) in [
            (None, "demo-a", "/opt/demo/bin/demo-a"),
            (Some("demo-mini"), "demo-a", "/opt/mini/bin/demo-a"),
            (Some("demo-mini"), "demo-b", "/opt/mini/bin/demo-b"),
            (Some("demo-mac"), "demo-c", "~/bin/demo-c"),
        ] {
            fx.cfg.items.push(ItemConfig {
                device: device.map(str::to_string),
                command: Some(command.to_string()),
                ..ItemConfig::new(ItemKind::Program, name)
            });
        }
        let asks = |device: &str| -> Vec<(String, String)> {
            registered_programs(&fx.cfg, device)
                .into_iter()
                .map(|ask| (ask.name, ask.command))
                .collect()
        };
        let pair = |name: &str, command: &str| (name.to_string(), command.to_string());
        assert_eq!(
            asks("demo-mac"),
            [
                pair("demo-a", "/opt/demo/bin/demo-a"),
                pair("demo-c", "~/bin/demo-c")
            ]
        );
        assert_eq!(
            asks("demo-mini"),
            [
                pair("demo-a", "/opt/mini/bin/demo-a"),
                pair("demo-b", "/opt/mini/bin/demo-b")
            ]
        );
        assert!(registered_programs(&fx.cfg, "demo-server").is_empty());
    }

    // 다른 장비의 프로그램은 이 장비에서 실행하지 않고, 이 장비 구역의 줄도 되지 않습니다.
    #[test]
    fn a_program_of_another_device_is_not_run_on_this_device() {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Personal);
        with_other_device(&mut fx);
        let script = fake_program(&fx, "demo", None);
        add_program(&mut fx, "demo", Some(&script));
        // 실행되면 표시 파일을 남기는 다른 장비의 프로그램입니다.
        let ran = fx.home.join("demo-far-ran");
        let far = fake_program(&fx, "demo-far", Some(&ran));
        add_program(&mut fx, "demo-far", Some(&far));
        fx.cfg.items.last_mut().unwrap().device = Some("demo-mini".into());
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        assert!(
            !ran.exists(),
            "다른 장비의 프로그램이 이 장비에서 실행됐습니다"
        );
        let rows: Vec<(&str, &str, Option<&str>)> =
            out.personal
                .devices
                .iter()
                .flat_map(|section| {
                    section.programs.iter().map(move |p| {
                        (section.name.as_str(), p.name.as_str(), p.version.as_deref())
                    })
                })
                .collect();
        assert_eq!(rows, [("demo-mac", "demo", Some("1.2.3"))]);
    }

    #[test]
    fn checks_only_registered_programs() {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Personal);
        let script = fake_program(&fx, "demo", None);
        add_program(&mut fx, "demo", Some(&script));
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        assert_eq!(program_names(&out.personal), vec!["demo"]);
        assert_eq!(
            programs_of(&out.personal)[0].version.as_deref(),
            Some("1.2.3")
        );
        assert!(out.local.devices.is_empty());
        assert_eq!(out.personal.devices[0].checked_at, Some(now()));
        // 실행 명령(절대 경로)은 보고서에 없고, 읽은 파일은 홈을 ~로 줄여 적습니다.
        let text = report_text(&fx, ReportFile::Personal);
        assert!(!text.contains(&script), "{text}");
        assert!(text.contains("\"~/bin/demo\""), "{text}");
    }

    // 버전 명령이 실패한 프로그램은 읽지 못함이고 까닭은 failed입니다.
    #[test]
    fn a_failing_program_is_unread_with_the_failed_problem() {
        use std::os::unix::fs::PermissionsExt;
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Personal);
        let bin = fx.home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let broken = bin.join("demo-broken");
        std::fs::write(&broken, "#!/bin/sh\nexit 3\n").unwrap();
        std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o755)).unwrap();
        add_program(&mut fx, "demo-broken", Some(broken.to_str().unwrap()));
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        let row = &programs_of(&out.personal)[0];
        assert_eq!(row.name, "demo-broken");
        assert_eq!(row.status, ProgramStatus::Unread);
        assert_eq!(row.problem, Some(crate::report::ProgramProblem::Failed));
        assert_eq!(row.version, None);
        let json: serde_json::Value =
            serde_json::from_str(&report_text(&fx, ReportFile::Personal)).unwrap();
        assert_eq!(
            json["devices"][0]["programs"][0]["status"], "unread",
            "{json}"
        );
        assert_eq!(
            json["devices"][0]["programs"][0]["problem"], "failed",
            "{json}"
        );
    }

    // 명령을 `~/…`로 적으면 장비의 셸이 그 홈 폴더로 풀어 실행합니다. 적어 둔 글은 그대로이고, 보고서에는 읽은 파일이 `~/…`로 들어갈 뿐 홈 경로는 없습니다.
    #[test]
    fn a_program_command_under_the_home_folder_is_run() {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Personal);
        fake_program(&fx, "demo", None);
        add_program(&mut fx, "demo", Some("~/bin/demo"));
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        assert_eq!(program_names(&out.personal), vec!["demo"]);
        assert_eq!(
            programs_of(&out.personal)[0].version.as_deref(),
            Some("1.2.3")
        );
        assert_eq!(fx.cfg.items[0].command.as_deref(), Some("~/bin/demo"));
        let text = report_text(&fx, ReportFile::Personal);
        assert!(text.contains("\"~/bin/demo\""), "{text}");
        assert!(!text.contains(fx.home.to_str().unwrap()), "{text}");
    }

    // 이 장비를 읽은 답입니다. 셸에서 PATH를 읽었고 제한 장치는 perl입니다.
    fn read_answer(home: &str, real_home: &str, programs: Vec<ProgramRead>) -> DeviceRead {
        DeviceRead::Read(DeviceAnswer {
            os: "Darwin".to_string(),
            home: home.to_string(),
            real_home: real_home.to_string(),
            shell_path: ShellPath::Ok,
            limiter: Limiter::Perl,
            programs,
            deploy: None,
            uplog: None,
        })
    }

    // 설치 방법을 모르고 다른 사본이 없는 자리입니다.
    fn place(file: &str, real: Option<&str>) -> Place {
        Place {
            file: file.to_string(),
            real: real.map(str::to_string),
            install: Install {
                kind: InstallKind::Unknown,
                detail: None,
            },
            others: Vec::new(),
        }
    }

    fn read_row(name: &str, outcome: ProgramOutcome) -> ProgramRead {
        ProgramRead {
            name: name.to_string(),
            outcome,
        }
    }

    fn read_version(version: &str, place: Place) -> ProgramOutcome {
        ProgramOutcome::Version {
            version: version.to_string(),
            place,
        }
    }

    // 이름 → 값 표로 읽는 환경 변수입니다. 표에 없는 이름은 없는 변수입니다.
    fn fake_env(
        pairs: &'static [(&'static str, &'static str)],
    ) -> impl Fn(&'static str) -> Option<OsString> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(*value))
        }
    }

    // 읽은 답의 줄은 물은 차례 그대로 구역의 줄이 됩니다. 버전·없음·읽지 못함(자리가 있을 때와 없을 때)을 보고,
    // 실패한 줄의 종료 코드는 구역에 넣지 않고 표로 따로 나옵니다.
    #[test]
    fn a_read_answer_becomes_a_section_in_ask_order() {
        let brew = Install {
            kind: InstallKind::BrewFormula,
            detail: Some("demo-b".to_string()),
        };
        let unknown = Install {
            kind: InstallKind::Unknown,
            detail: None,
        };
        let rows = vec![
            read_row(
                "demo-b",
                read_version(
                    "1.2.3",
                    Place {
                        install: brew.clone(),
                        ..place(
                            "/opt/homebrew/bin/demo-b",
                            Some("/opt/homebrew/Cellar/demo-b/1.2.3/bin/demo-b"),
                        )
                    },
                ),
            ),
            read_row("demo-a", ProgramOutcome::Absent),
            read_row(
                "demo-c",
                ProgramOutcome::Unread {
                    problem: ProgramProblem::Failed,
                    exit_code: Some(3),
                    place: Some(place("/opt/demo-home/bin/demo-c", None)),
                },
            ),
            read_row(
                "demo-d",
                ProgramOutcome::Unread {
                    problem: ProgramProblem::NoPath,
                    exit_code: None,
                    place: None,
                },
            ),
        ];
        let (section, codes, _) = device_section(
            "demo-mini",
            read_answer("/opt/demo-home", "/opt/demo-home", rows),
            now(),
        );
        assert_eq!(
            section,
            DeviceSection {
                name: "demo-mini".to_string(),
                state: DeviceState::Read,
                reason: None,
                tried_at: now(),
                checked_at: Some(now()),
                shell_path: Some(ShellPath::Ok),
                programs: vec![
                    ProgramVersion {
                        version: Some("1.2.3".to_string()),
                        read_at: Some(now()),
                        file: Some("/opt/homebrew/bin/demo-b".to_string()),
                        real: Some("/opt/homebrew/Cellar/demo-b/1.2.3/bin/demo-b".to_string()),
                        install: Some(brew),
                        ..ProgramVersion::new("demo-b", ProgramStatus::Unknown)
                    },
                    ProgramVersion::new("demo-a", ProgramStatus::Absent),
                    ProgramVersion {
                        problem: Some(ProgramProblem::Failed),
                        file: Some("~/bin/demo-c".to_string()),
                        install: Some(unknown),
                        ..ProgramVersion::new("demo-c", ProgramStatus::Unread)
                    },
                    ProgramVersion {
                        problem: Some(ProgramProblem::NoPath),
                        ..ProgramVersion::new("demo-d", ProgramStatus::Unread)
                    },
                ],
                deploy: None,
                update_log: None,
                bot_log: None,
            }
        );
        assert_eq!(codes, BTreeMap::from([("demo-c".to_string(), 3)]));
    }

    // 홈과 실제 홈 아래의 경로는 모두 ~로 줄입니다. 다른 사본도 줄이고, 공백·한글·작은따옴표가 든 경로도 줄이며,
    // 이름만 홈과 비슷한 폴더(demo-homework)는 줄이지 않습니다.
    #[test]
    fn home_and_real_home_become_a_tilde_in_every_path() {
        let cargo = Install {
            kind: InstallKind::Cargo,
            detail: None,
        };
        let rows = vec![
            read_row(
                "demo-a",
                read_version(
                    "2.0.0",
                    Place {
                        others: vec![OtherCopy {
                            file: "/opt/demo-real-home/.cargo/bin/demo-a".to_string(),
                            real: Some("/opt/demo-home/.cargo/bin/demo-a".to_string()),
                            install: cargo.clone(),
                        }],
                        ..place(
                            "/opt/demo-home/bin/demo-a",
                            Some("/opt/demo-real-home/.local/share/demo-a/2.0.0/demo-a"),
                        )
                    },
                ),
            ),
            read_row(
                "demo-b",
                ProgramOutcome::Unread {
                    problem: ProgramProblem::NotExecutable,
                    exit_code: None,
                    place: Some(place("/opt/demo-real-home/bin/demo-b", None)),
                },
            ),
            read_row(
                "demo-c",
                read_version("1.0.0", place("/opt/demo-home/앱 폴더/it's/demo-c", None)),
            ),
            read_row(
                "demo-d",
                read_version("1.0.0", place("/opt/demo-homework/bin/demo-d", None)),
            ),
        ];
        let (section, _, _) = device_section(
            "demo-mini",
            read_answer("/opt/demo-home", "/opt/demo-real-home", rows),
            now(),
        );
        let paths: Vec<(Option<&str>, Option<&str>)> = section
            .programs
            .iter()
            .map(|p| (p.file.as_deref(), p.real.as_deref()))
            .collect();
        assert_eq!(
            paths,
            vec![
                (
                    Some("~/bin/demo-a"),
                    Some("~/.local/share/demo-a/2.0.0/demo-a")
                ),
                (Some("~/bin/demo-b"), None),
                (Some("~/앱 폴더/it's/demo-c"), None),
                (Some("/opt/demo-homework/bin/demo-d"), None)
            ]
        );
        assert_eq!(
            section.programs[0].others,
            vec![OtherCopy {
                file: "~/.cargo/bin/demo-a".to_string(),
                real: None,
                install: cargo
            }]
        );
    }

    // 홈 값이 비었거나 `/`뿐이면 그 값으로는 줄이지 않습니다. 끝의 `/`는 떼고 봅니다.
    #[test]
    fn an_empty_or_root_home_is_left_alone() {
        let paths_with = |home: &str, real_home: &str| {
            let rows = vec![read_row(
                "demo-a",
                read_version(
                    "1.0.0",
                    place("/opt/demo-home/bin/demo-a", Some("/opt/demo/bin/demo-a")),
                ),
            )];
            let (section, _, _) =
                device_section("demo-mini", read_answer(home, real_home, rows), now());
            (
                section.programs[0].file.clone(),
                section.programs[0].real.clone(),
            )
        };
        let untouched = (
            Some("/opt/demo-home/bin/demo-a".to_string()),
            Some("/opt/demo/bin/demo-a".to_string()),
        );
        for (home, real_home) in [("", "/"), ("/", ""), ("//", "")] {
            assert_eq!(
                paths_with(home, real_home),
                untouched,
                "{home:?} {real_home:?}"
            );
        }
        assert_eq!(
            paths_with("/opt/demo-home/", ""),
            (
                Some("~/bin/demo-a".to_string()),
                Some("/opt/demo/bin/demo-a".to_string())
            )
        );
    }

    // 줄인 실제 파일이 줄인 파일과 같으면 null입니다. 파일을 모르는("") 줄은 파일도 null입니다.
    #[test]
    fn real_equal_to_file_becomes_null() {
        let rows = vec![
            read_row(
                "demo-a",
                read_version(
                    "1.0.0",
                    place("/opt/homebrew/bin/demo-a", Some("/opt/homebrew/bin/demo-a")),
                ),
            ),
            read_row(
                "demo-b",
                read_version(
                    "1.0.0",
                    place(
                        "/opt/demo-home/bin/demo-b",
                        Some("/opt/demo-real-home/bin/demo-b"),
                    ),
                ),
            ),
            read_row(
                "demo-c",
                ProgramOutcome::Unread {
                    problem: ProgramProblem::NoAccess,
                    exit_code: None,
                    place: Some(place("", None)),
                },
            ),
        ];
        let (section, _, _) = device_section(
            "demo-mini",
            read_answer("/opt/demo-home", "/opt/demo-real-home", rows),
            now(),
        );
        let paths: Vec<(Option<&str>, Option<&str>)> = section
            .programs
            .iter()
            .map(|p| (p.file.as_deref(), p.real.as_deref()))
            .collect();
        assert_eq!(
            paths,
            vec![
                (Some("/opt/homebrew/bin/demo-a"), None),
                (Some("~/bin/demo-b"), None),
                (None, None)
            ]
        );
    }

    // 닿지 못했거나 읽지 못한 장비는 줄이 없는 구역이고 종료 코드 표는 빕니다. ssh의 마지막 줄(detail)은 구역에 들지 않습니다.
    #[test]
    fn a_device_read_that_failed_becomes_a_section_without_rows() {
        let cases = [
            (
                "demo-mini",
                DeviceRead::Unreachable {
                    reason: DeviceReason::Timeout,
                    detail: Some(
                        "ssh: connect to host demo-mini port 22: Operation timed out".to_string(),
                    ),
                },
                DeviceState::Unreachable,
                DeviceReason::Timeout,
            ),
            (
                "demo-mac",
                DeviceRead::Unread {
                    reason: DeviceReason::NoShell,
                },
                DeviceState::Unread,
                DeviceReason::NoShell,
            ),
        ];
        for (name, read, state, reason) in cases {
            let (section, codes, _) = device_section(name, read, now());
            assert_eq!(
                section,
                DeviceSection {
                    name: name.to_string(),
                    state,
                    reason: Some(reason),
                    tried_at: now(),
                    checked_at: None,
                    shell_path: None,
                    programs: Vec::new(),
                    deploy: None,
                    update_log: None,
                    bot_log: None,
                }
            );
            assert!(codes.is_empty(), "{name}: {codes:?}");
        }
    }

    // 설치 방법이 정해진 자리. file과 real이 같다.
    fn placed_as(real: &str, kind: InstallKind, detail: Option<&str>) -> Place {
        Place {
            install: Install {
                kind,
                detail: detail.map(str::to_string),
            },
            ..place(real, Some(real))
        }
    }

    // demo-mini(개인 PC, 별칭 demo-mini)와 demo-work(회사 서버, 별칭 demo-work)에 names마다 읽는 곳을 적은 프로그램 항목을 둔 설정.
    fn able_config(names: &[(&str, &str)]) -> Config {
        let devices = vec![
            DeviceEntry {
                name: "demo-mini".to_string(),
                kind: DeviceKind::Pc,
                scope: Scope::Personal,
                ssh: Some("demo-mini".to_string()),
            },
            DeviceEntry {
                name: "demo-work".to_string(),
                kind: DeviceKind::Server,
                scope: Scope::Company,
                ssh: Some("demo-work".to_string()),
            },
        ];
        let items = devices
            .iter()
            .flat_map(|d| {
                names.iter().map(|(name, source)| ItemConfig {
                    device: Some(d.name.clone()),
                    source: Some(source.to_string()),
                    ..ItemConfig::new(ItemKind::Program, name)
                })
            })
            .collect();
        Config {
            devices,
            items,
            ..Config::default()
        }
    }

    // device_section을 부르고 돌려받은 자리로 fill_updatable까지 부른 줄들.
    fn filled_rows(cfg: &Config, device: &str, read: DeviceRead) -> Vec<ProgramVersion> {
        let (mut section, _, places) = device_section(device, read, now());
        let entry = cfg.devices.iter().find(|d| d.name == device).unwrap();
        let sources = ProgramSources::from_items(cfg, device, &[]);
        fill_updatable(&mut section.programs, cfg, entry, &places, &sources);
        section.programs
    }

    // 홈 아래의 npm 패키지(demo-in)는 실제 경로로 가리면 올릴 수 있고, `~/…`로 줄인 경로로 가리면 홈 밖이 된다.
    #[test]
    fn a_read_row_gets_the_field_from_the_real_path_before_shortening() {
        let cfg = able_config(&[("demo-out", "npm:demo-out"), ("demo-in", "npm:demo-in")]);
        let claude = "/opt/demo-home/.local/share/claude/versions/2.1.97";
        let out = "/usr/local/lib/node_modules/demo-out/cli.js";
        let inside = "/opt/demo-home/.npm-global/lib/node_modules/demo-in/cli.js";
        let rows = filled_rows(
            &cfg,
            "demo-mini",
            read_answer(
                "/opt/demo-home",
                "/opt/demo-home",
                vec![
                    read_row(
                        "claude",
                        read_version("2.1.97", placed_as(claude, InstallKind::ClaudeNative, None)),
                    ),
                    read_row(
                        "demo-out",
                        read_version(
                            "1.0.0",
                            placed_as(out, InstallKind::NpmGlobal, Some("demo-out")),
                        ),
                    ),
                    read_row(
                        "demo-in",
                        read_version(
                            "1.0.0",
                            placed_as(inside, InstallKind::NpmGlobal, Some("demo-in")),
                        ),
                    ),
                ],
            ),
        );
        assert_eq!(
            rows[0].file.as_deref(),
            Some("~/.local/share/claude/versions/2.1.97")
        );
        assert_eq!(
            rows[0].updatable,
            Some(Updatable {
                ok: true,
                why: None
            })
        );
        assert_eq!(
            rows[1].updatable,
            Some(Updatable {
                ok: false,
                why: Some(NoUpdateReason::OutsideHome)
            })
        );
        assert_eq!(
            rows[2].file.as_deref(),
            Some("~/.npm-global/lib/node_modules/demo-in/cli.js")
        );
        assert_eq!(
            rows[2].updatable,
            Some(Updatable {
                ok: true,
                why: None
            })
        );
    }

    // 없음 줄과 자리가 있어도 버전을 읽지 못한 줄에는 칸이 없다. 실제 경로의 표에는 버전까지 읽힌 줄만 든다.
    #[test]
    fn an_absent_or_unread_row_gets_no_field() {
        let cfg = able_config(&[("demo-pkg", "npm:demo-pkg")]);
        let claude = "/opt/demo-home/.local/share/claude/versions/2.1.97";
        let pkg = "/opt/demo-home/.npm-global/lib/node_modules/demo-pkg/cli.js";
        let read = || {
            read_answer(
                "/opt/demo-home",
                "/opt/demo-home",
                vec![
                    read_row("demo-gone", ProgramOutcome::Absent),
                    read_row(
                        "claude",
                        ProgramOutcome::Unread {
                            problem: ProgramProblem::Failed,
                            exit_code: Some(1),
                            place: Some(placed_as(claude, InstallKind::ClaudeNative, None)),
                        },
                    ),
                    read_row(
                        "demo-pkg",
                        read_version(
                            "1.0.0",
                            placed_as(pkg, InstallKind::NpmGlobal, Some("demo-pkg")),
                        ),
                    ),
                ],
            )
        };
        let rows = filled_rows(&cfg, "demo-mini", read());
        assert_eq!((&rows[0].updatable, &rows[1].updatable), (&None, &None));
        assert_eq!(
            rows[2].updatable,
            Some(Updatable {
                ok: true,
                why: None
            })
        );
        let (_, _, places) = device_section("demo-mini", read(), now());
        assert_eq!(places.reals.keys().collect::<Vec<_>>(), ["demo-pkg"]);
        assert_eq!(places.homes, ["/opt/demo-home", "/opt/demo-home"]);
    }

    #[test]
    fn a_company_server_row_says_company_server() {
        let cfg = able_config(&[]);
        let claude = "/opt/demo-home/.local/share/claude/versions/2.1.97";
        let rows = filled_rows(
            &cfg,
            "demo-work",
            read_answer(
                "/opt/demo-home",
                "/opt/demo-home",
                vec![read_row(
                    "claude",
                    read_version("2.1.97", placed_as(claude, InstallKind::ClaudeNative, None)),
                )],
            ),
        );
        assert_eq!(
            rows[0].updatable,
            Some(Updatable {
                ok: false,
                why: Some(NoUpdateReason::CompanyServer)
            })
        );
    }

    // 답의 글: hello, path, 그리고 줄마다 버전 1.0.0을 찍은 item(file과 real이 같은 바이트 경로)이다.
    fn answer_text(home: &str, real_home: &str, rows: &[(&str, &[u8])]) -> String {
        use crate::reach::deploy::tests as raw;
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let mut text = raw::line(&format!(
            "hello v=1 ok=1 lim=sh os={} home={} realhome={}",
            hex(b"Linux"),
            hex(home.as_bytes()),
            hex(real_home.as_bytes())
        ));
        text += &raw::line("path src=interactive i=ok");
        for (i, (name, path)) in rows.iter().enumerate() {
            text += &raw::line(&format!(
                "item i={i} st=ran file={} real={} mix=:0:{}",
                hex(path),
                hex(path),
                hex(format!("{name} 1.0.0\n").as_bytes())
            ));
        }
        text
    }

    // Review Focus 3. 같은 답의 바이트가 점검의 길과 올리는 길에서 같은 판단을 받는다.
    #[test]
    fn the_report_field_and_the_update_choice_agree_for_the_same_answer() {
        use crate::reach::RawRow;
        use crate::reach::answer::{ItemRecord, parse_answer};
        use crate::reach::deploy::tests as raw;
        use crate::reach::interpret::{Interpreted, interpret};
        use crate::update::able::reason_of;
        use crate::update::choose::{Unfit, fit};
        use crate::update::{homes_of, real_of};
        let (home, real_home) = ("/opt/demo-home", "/data/opt/demo-home");
        let rows: [(&str, &[u8]); 7] = [
            (
                "claude",
                b"/opt/demo-home/.local/share/claude/versions/2.1.97",
            ),
            (
                "demo-pkg",
                b"/opt/demo-home/.npm-global/lib/node_modules/demo-pkg/cli.js",
            ),
            ("demo-out", b"/usr/local/lib/node_modules/demo-out/cli.js"),
            (
                "demo-real",
                b"/data/opt/demo-home/.npm-global/lib/node_modules/demo-real/cli.js",
            ),
            ("gh", b"/opt/homebrew/Cellar/gh/2.80.0/bin/gh"),
            (
                "demo-ctl",
                b"/opt/demo-home/.npm-global/lib/node_modules/demo-ctl/c\x1bli.js",
            ),
            (
                "demo-bin",
                b"/opt/demo-home/.npm-global/lib/node_modules/demo-bin/c\xffli.js",
            ),
        ];
        let text = answer_text(home, real_home, &rows);
        let cfg = able_config(&[
            ("demo-pkg", "npm:demo-pkg"),
            ("demo-out", "npm:demo-out"),
            ("demo-real", "npm:demo-real"),
            ("demo-ctl", "npm:demo-ctl"),
            ("demo-bin", "npm:demo-bin"),
        ]);
        let device = cfg.devices.iter().find(|d| d.name == "demo-mini").unwrap();
        let sources = ProgramSources::from_items(&cfg, "demo-mini", &[]);
        let asks = DeviceAsks {
            programs: rows
                .iter()
                .map(|(name, _)| ProgramAsk {
                    name: name.to_string(),
                    command: name.to_string(),
                })
                .collect(),
            deploy: false,
            uplog: false,
        };
        let answer = parse_answer(text.as_bytes(), raw::NONCE);
        let Interpreted::Read(found) = interpret(&asks, &answer) else {
            panic!("읽은 답이 아닙니다")
        };
        let outcomes: Vec<ProgramOutcome> =
            found.programs.iter().map(|p| p.outcome.clone()).collect();
        let (mut section, _, places) =
            device_section("demo-mini", DeviceRead::Read((*found).clone()), now());
        fill_updatable(&mut section.programs, &cfg, device, &places, &sources);
        // 올리는 길: device_turn이 고르기에 넘기는 두 홈과 실제 경로를 같은 함수(homes_of, real_of)로 짓는다.
        // 날것 줄은 read_device_raw가 짓는 꼴로 답의 item에서 옮긴다.
        let homes = homes_of(&found);
        let mut with_field = Vec::new();
        for (i, row) in section.programs.iter().enumerate() {
            let raw = match answer.items.get(&i) {
                Some(ItemRecord::Ran {
                    real,
                    mix: Some(mix),
                    ..
                }) => Some(RawRow {
                    real: real.clone(),
                    stdout: mix.stdout.clone(),
                    stderr: mix.stderr.clone(),
                    tail: false,
                }),
                _ => None,
            };
            let real = real_of(raw.as_ref());
            let Some(field) = &row.updatable else {
                continue;
            };
            let ProgramOutcome::Version { place, .. } = &outcomes[i] else {
                panic!("{}", row.name)
            };
            let fitted = fit(&row.name, &place.install, real.unwrap(), homes, &sources);
            let why = match &fitted {
                Err(Unfit::Skip(skip)) => reason_of(skip),
                _ => None,
            };
            assert_eq!((field.ok, field.why), (fitted.is_ok(), why), "{}", row.name);
            with_field.push((row.name.as_str(), field.ok));
        }
        assert_eq!(
            with_field,
            [
                ("claude", true),
                ("demo-pkg", true),
                ("demo-out", false),
                ("demo-real", true),
                ("gh", false)
            ]
        );
    }

    // 가장자리 값은 환경 변수에서 옵션으로, 옵션에서 Edge로 옮겨집니다. 빈 값은 없는 것이고, USER가 없으면 LOGNAME입니다.
    // 셸을 정하지 않은 단위 시험은 /bin/sh로 읽습니다.
    #[test]
    fn reach_values_come_from_the_environment_into_the_edge() {
        let first = CheckOptions::new().with_reach_env(fake_env(&[
            ("USER", ""),
            ("LOGNAME", "demo-user"),
            ("SYSTEM_OPS_USER_SHELL", "/opt/demo/bin/demo-sh"),
            ("SYSTEM_OPS_SSH_CONFIG", ""),
        ]));
        assert_eq!(first.user, Some(OsString::from("demo-user")));
        assert_eq!(
            first.user_shell,
            Some(OsString::from("/opt/demo/bin/demo-sh"))
        );
        assert_eq!(first.ssh_config, None);
        assert!(first.device);
        let second = CheckOptions::new().with_reach_env(fake_env(&[
            ("USER", "demo-owner"),
            ("LOGNAME", "demo-user"),
            ("SYSTEM_OPS_SSH_CONFIG", "/opt/demo-home/.ssh/config"),
        ]));
        assert_eq!(second.user, Some(OsString::from("demo-owner")));
        assert_eq!(second.user_shell, None);
        assert_eq!(
            second.ssh_config,
            Some(OsString::from("/opt/demo-home/.ssh/config"))
        );

        let edge = reach_edge(Path::new("/opt/demo-home"), &second);
        assert_eq!(edge.home, PathBuf::from("/opt/demo-home"));
        assert_eq!(edge.user, Some(OsString::from("demo-owner")));
        assert_eq!(edge.user_shell, Some(OsString::from("/bin/sh")));
        assert_eq!(
            edge.ssh_config,
            Some(OsString::from("/opt/demo-home/.ssh/config"))
        );
        assert_eq!(edge.sh, OsString::from("/bin/sh"));
        assert_eq!(edge.ssh, OsString::from("ssh"));
        assert_eq!(
            reach_edge(Path::new("/opt/demo-home"), &first).user_shell,
            Some(OsString::from("/opt/demo/bin/demo-sh"))
        );
        let bare = reach_edge(Path::new("/opt/demo-home"), &CheckOptions::new());
        assert_eq!(
            (bare.user, bare.user_shell, bare.ssh_config),
            (None, Some(OsString::from("/bin/sh")), None)
        );
    }

    // 장비 단계는 읽는 함수에 등록한 항목(적힌 명령 그대로)과 점검의 홈, 셸 /bin/sh를 넘기고, 답을 구역으로 바꿔 보고서에 넣습니다.
    // 실패한 줄의 종료 코드는 program.unread의 증거가 됩니다.
    #[test]
    fn the_device_phase_asks_this_device_through_the_reader() {
        let mut fx = fixture();
        fx.cfg.projects.clear();
        with_this_device(&mut fx, Scope::Company);
        add_program(&mut fx, "demo-a", None);
        add_program(&mut fx, "demo-c", Some("~/bin/demo-c"));
        // 읽는 함수가 받은 것: 이 장비인지, (이름, 명령) 목록, 셸의 홈, 셸입니다.
        type Seen = (bool, Vec<(String, String)>, PathBuf, Option<OsString>);
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::new(Mutex::new(Vec::new()));
        let reader = {
            let seen = Arc::clone(&seen);
            move |target: &Target, asks: &DeviceAsks, edge: &Edge| {
                seen.lock().unwrap().push((
                    matches!(target, Target::ThisDevice),
                    asks.programs
                        .iter()
                        .map(|ask| (ask.name.clone(), ask.command.clone()))
                        .collect(),
                    edge.home.clone(),
                    edge.user_shell.clone(),
                ));
                let home = edge.home.to_str().unwrap();
                read_answer(
                    home,
                    home,
                    vec![
                        read_row(
                            "demo-a",
                            read_version(
                                "1.2.3",
                                Place {
                                    install: Install {
                                        kind: InstallKind::PlainFile,
                                        detail: None,
                                    },
                                    ..place(&format!("{home}/bin/demo-a"), None)
                                },
                            ),
                        ),
                        read_row(
                            "demo-c",
                            ProgramOutcome::Unread {
                                problem: ProgramProblem::Failed,
                                exit_code: Some(3),
                                place: None,
                            },
                        ),
                    ],
                )
            }
        };
        let out = retry_while_busy(|| {
            run_check_reading(
                || Ok(fx.cfg.clone()),
                &fx.data.join("config.toml"),
                &fx.data,
                &fx.home,
                &with_device(),
                now(),
                &reader,
            )
        })
        .unwrap();
        let asked = seen.lock().unwrap().clone();
        assert_eq!(
            asked,
            vec![(
                true,
                vec![
                    ("demo-a".to_string(), "demo-a".to_string()),
                    ("demo-c".to_string(), "~/bin/demo-c".to_string())
                ],
                fx.home.clone(),
                Some(OsString::from("/bin/sh"))
            )]
        );
        let rows: Vec<(&str, ProgramStatus, Option<&str>, Option<&str>)> = out.local.devices[0]
            .programs
            .iter()
            .map(|p| {
                (
                    p.name.as_str(),
                    p.status,
                    p.version.as_deref(),
                    p.file.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    "demo-a",
                    ProgramStatus::Unknown,
                    Some("1.2.3"),
                    Some("~/bin/demo-a")
                ),
                ("demo-c", ProgramStatus::Unread, None, None)
            ]
        );
        let unread = out
            .local
            .findings
            .iter()
            .find(|f| f.id == "program.unread:demo-mac/demo-c")
            .unwrap_or_else(|| panic!("{:#?}", out.local.findings));
        assert_eq!(
            unread.evidence,
            vec!["demo-c: 버전을 묻는 명령이 실패했습니다 (종료 코드 3)"]
        );
        assert!(out.personal.devices.is_empty());
    }

    fn device_entry(name: &str, kind: DeviceKind, scope: Scope, ssh: Option<&str>) -> DeviceEntry {
        DeviceEntry {
            name: name.into(),
            kind,
            scope,
            ssh: ssh.map(str::to_string),
        }
    }

    fn program_on(device: &str, name: &str) -> ItemConfig {
        let mut item = ItemConfig::new(ItemKind::Program, name);
        item.device = Some(device.to_string());
        item
    }

    // demo-mac(이 장비, 개인), demo-mini(개인 PC, 별칭 demo-mini), demo-server(회사 서버, 별칭 demo-server)입니다.
    // 프로그램 항목은 두 다른 장비의 demo-cli뿐이라 이 장비는 아무것도 실행하지 않습니다.
    fn three_devices() -> Config {
        Config {
            devices: vec![
                device_entry("demo-mac", DeviceKind::Pc, Scope::Personal, None),
                device_entry(
                    "demo-mini",
                    DeviceKind::Pc,
                    Scope::Personal,
                    Some("demo-mini"),
                ),
                device_entry(
                    "demo-server",
                    DeviceKind::Server,
                    Scope::Company,
                    Some("demo-server"),
                ),
            ],
            this_device: Some("demo-mac".to_string()),
            items: vec![
                program_on("demo-mini", "demo-cli"),
                program_on("demo-server", "demo-cli"),
            ],
            ..Config::default()
        }
    }

    // 세 장비를 픽스처에 옮기고 프로젝트를 비웁니다. 조회가 일어나지 않아 경고에 장비의 것만 남습니다.
    // 다른 두 장비에 ssh 별칭과 프로그램 항목이 있습니다. 이 픽스처로 장비를 읽는 점검은 run_reading으로 읽는 함수를 바꿔 끼워 돌립니다. 단위 시험의 PATH에는 진짜 ssh를 막는 폴더가 없어, run_check로 온라인 점검을 돌리면 진짜 ssh가 뜹니다.
    fn with_three_devices(fx: &mut Fixture) {
        let cfg = three_devices();
        (fx.cfg.devices, fx.cfg.this_device, fx.cfg.items) =
            (cfg.devices, cfg.this_device, cfg.items);
        fx.cfg.projects.clear();
    }

    // (장비 이름, Ssh면 별칭이고 ThisDevice면 None)입니다.
    fn picked<'a>(jobs: &'a [DeviceJob]) -> Vec<(&'a str, Option<&'a str>)> {
        jobs.iter()
            .map(|job| {
                let alias = match &job.target {
                    Target::ThisDevice => None,
                    Target::Ssh { alias } => Some(alias.as_str()),
                };
                (job.entry.name.as_str(), alias)
            })
            .collect()
    }

    // 자리는 file "/opt/demo-home/bin/{name}", real None, install PlainFile(detail None), others 빔입니다.
    fn version_row(name: &str, version: &str) -> ProgramRead {
        let place = Place {
            install: Install {
                kind: InstallKind::PlainFile,
                detail: None,
            },
            ..place(&format!("/opt/demo-home/bin/{name}"), None)
        };
        read_row(name, read_version(version, place))
    }

    // 설치 방법이 kind인 줄입니다. 자리는 version_row와 같습니다.
    fn installed_row(name: &str, version: &str, kind: InstallKind) -> ProgramRead {
        let place = Place {
            install: Install { kind, detail: None },
            ..place(&format!("/opt/demo-home/bin/{name}"), None)
        };
        read_row(name, read_version(version, place))
    }

    // 읽는 장비가 묻는 이름마다 설치 방법이 kind이고 버전이 version인 줄로 답하는 점검입니다.
    fn check_installed(fx: &Fixture, version: &str, kind: InstallKind) -> CheckOutcome {
        // DeviceReader는 'static인 닫힌 함수만 받으므로 버전의 사본과 설치 방법을 닫힌 함수가 갖습니다.
        let version = version.to_string();
        let reader = move |_: &Target, asks: &DeviceAsks, _: &Edge| {
            let rows = asks
                .programs
                .iter()
                .map(|ask| installed_row(&ask.name, &version, kind))
                .collect();
            answer_with(ShellPath::Ok, Limiter::Perl, rows)
        };
        run_reading(fx, &CheckOptions::new(), now(), &reader).unwrap()
    }

    // ProgramOutcome::Unread { problem, exit_code: None, place: None }입니다.
    fn unread_row(name: &str, problem: ProgramProblem) -> ProgramRead {
        read_row(
            name,
            ProgramOutcome::Unread {
                problem,
                exit_code: None,
                place: None,
            },
        )
    }

    // ProgramOutcome::Absent입니다.
    fn absent_row(name: &str) -> ProgramRead {
        read_row(name, ProgramOutcome::Absent)
    }

    fn answer_with(
        shell_path: ShellPath,
        limiter: Limiter,
        programs: Vec<ProgramRead>,
    ) -> DeviceRead {
        let home = "/opt/demo-home".to_string();
        DeviceRead::Read(DeviceAnswer {
            os: "Darwin".to_string(),
            real_home: home.clone(),
            home,
            shell_path,
            limiter,
            programs,
            deploy: None,
            uplog: None,
        })
    }

    // answer_with(ShellPath::Ok, Limiter::Perl, 묻는 차례마다 version_row(이름, version))입니다.
    fn read_versions(asks: &DeviceAsks, version: &str) -> DeviceRead {
        let rows = asks
            .programs
            .iter()
            .map(|ask| version_row(&ask.name, version))
            .collect();
        answer_with(ShellPath::Ok, Limiter::Perl, rows)
    }

    // personal·local 모두 Ok(None)입니다.
    fn no_previous() -> PreviousReports {
        PreviousReports {
            personal: Ok(None),
            local: Ok(None),
        }
    }

    // Edge::new(PathBuf::from("/opt/demo-home"))입니다.
    fn demo_edge() -> Edge {
        Edge::new(PathBuf::from("/opt/demo-home"))
    }

    // 읽는 함수를 바꿔 끼운 점검입니다. 진짜 셸도 ssh도 띄우지 않습니다.
    fn run_reading(
        fx: &Fixture,
        opts: &CheckOptions,
        at: DateTime<Utc>,
        reader: &DeviceReader,
    ) -> Result<CheckOutcome, CheckFailure> {
        retry_while_busy(|| {
            run_check_reading(
                || Ok(fx.cfg.clone()),
                &fx.data.join("config.toml"),
                &fx.data,
                &fx.home,
                opts,
                at,
                reader,
            )
        })
    }

    fn section_named<'a>(report: &'a Report, name: &str) -> &'a DeviceSection {
        report
            .devices
            .iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("{name} 구역이 없습니다"))
    }

    #[test]
    fn the_read_path_follows_the_way_function() {
        let mut cfg = three_devices();
        cfg.devices[0].ssh = Some("demo-mac-alias".into()); // 별칭이 적힌 이 장비
        cfg.devices.push(device_entry(
            "demo-bare",
            DeviceKind::Pc,
            Scope::Personal,
            None,
        ));
        cfg.items.push(program_on("demo-bare", "demo-cli"));
        let jobs = devices_to_read(&cfg, &CheckOptions::new());
        for job in &jobs {
            let way = match &job.target {
                Target::ThisDevice => Way::This,
                Target::Ssh { alias } => Way::Ssh(alias.as_str()),
            };
            assert_eq!(way, cfg.way_to(job.entry), "{}", job.entry.name);
        }
        // 별칭이 없는 다른 장비(demo-bare)는 NoAlias라 읽지 않는다.
        assert_eq!(
            picked(&jobs),
            [
                ("demo-mac", None),
                ("demo-mini", Some("demo-mini")),
                ("demo-server", Some("demo-server"))
            ]
        );
        assert_eq!(cfg.way_to(&cfg.devices[3]), Way::NoAlias);
    }

    #[test]
    fn this_device_is_read_offline_and_with_selected_projects() {
        let mut cfg = three_devices();
        cfg.items.push(program_on("demo-mac", "demo-tool"));
        for options in [
            CheckOptions::new(),
            CheckOptions {
                offline: true,
                ..CheckOptions::new()
            },
            CheckOptions {
                projects: vec!["demo".into()],
                ..CheckOptions::new()
            },
        ] {
            let jobs = devices_to_read(&cfg, &options);
            assert_eq!(picked(&jobs)[0], ("demo-mac", None));
            let asks: Vec<(&str, &str)> = jobs[0]
                .asks
                .programs
                .iter()
                .map(|a| (a.name.as_str(), a.command.as_str()))
                .collect();
            assert_eq!(asks, [("demo-tool", "demo-tool")]);
        }
        // 프로그램이 없어도 이 장비는 고릅니다. 읽는 함수는 부르지 않고 구역만 적습니다.
        let bare = three_devices();
        let jobs = devices_to_read(
            &bare,
            &CheckOptions {
                offline: true,
                ..CheckOptions::new()
            },
        );
        assert_eq!(picked(&jobs), [("demo-mac", None)]);
        assert!(jobs[0].asks.programs.is_empty());
    }

    #[test]
    fn another_device_needs_an_alias_and_a_program() {
        let mut cfg = three_devices();
        let all = CheckOptions::new();
        // 회사 서버도 읽습니다.
        assert_eq!(
            picked(&devices_to_read(&cfg, &all)),
            [
                ("demo-mac", None),
                ("demo-mini", Some("demo-mini")),
                ("demo-server", Some("demo-server"))
            ]
        );
        cfg.devices[0].ssh = Some("demo-alias".into());
        cfg.devices[1].ssh = Some("demo-alias".into());
        assert_eq!(
            picked(&devices_to_read(&cfg, &all))[..2],
            [("demo-mac", None), ("demo-mini", Some("demo-alias"))]
        );
        cfg.devices[1].ssh = None;
        cfg.items
            .retain(|item| item.device.as_deref() != Some("demo-server"));
        assert_eq!(picked(&devices_to_read(&cfg, &all)), [("demo-mac", None)]);
        let mut cfg = three_devices();
        cfg.this_device = None;
        assert_eq!(
            picked(&devices_to_read(&cfg, &all)),
            [
                ("demo-mini", Some("demo-mini")),
                ("demo-server", Some("demo-server"))
            ]
        );
    }

    #[test]
    fn other_devices_are_skipped_offline_or_with_selected_projects() {
        let cfg = three_devices();
        for options in [
            CheckOptions {
                offline: true,
                ..CheckOptions::new()
            },
            CheckOptions {
                projects: vec!["demo".into()],
                ..CheckOptions::new()
            },
        ] {
            assert_eq!(
                picked(&devices_to_read(&cfg, &options)),
                [("demo-mac", None)]
            );
        }
        assert!(
            devices_to_read(
                &cfg,
                &CheckOptions {
                    device: false,
                    ..CheckOptions::new()
                }
            )
            .is_empty()
        );
    }

    // ssh 별칭이 있는 개인 서버는 프로그램 항목이 없어도 고르고, 떠 있는 것을 묻습니다. 이 장비, 개인 PC, 회사 서버에는 묻지 않습니다.
    // 오프라인이거나 프로젝트를 고른 점검은 다른 장비를 읽지 않으므로 그 서버도 고르지 않습니다.
    #[test]
    fn a_personal_server_is_picked_without_programs_and_asked_for_deploys() {
        let mut cfg = three_devices();
        cfg.devices.push(device_entry(
            "demo-home",
            DeviceKind::Server,
            Scope::Personal,
            Some("demo-home"),
        ));
        let jobs = devices_to_read(&cfg, &CheckOptions::new());
        assert_eq!(
            picked(&jobs),
            [
                ("demo-mac", None),
                ("demo-mini", Some("demo-mini")),
                ("demo-server", Some("demo-server")),
                ("demo-home", Some("demo-home"))
            ]
        );
        let deploys: Vec<bool> = jobs.iter().map(|job| job.asks.deploy).collect();
        assert_eq!(deploys, [false, false, false, true]);
        assert!(jobs[3].asks.programs.is_empty());
        for options in [
            CheckOptions {
                offline: true,
                ..CheckOptions::new()
            },
            CheckOptions {
                projects: vec!["demo".into()],
                ..CheckOptions::new()
            },
        ] {
            let jobs = devices_to_read(&cfg, &options);
            assert_eq!(picked(&jobs), [("demo-mac", None)]);
            assert!(!jobs[0].asks.deploy);
        }
    }

    // 개인 서버에 적힌 ssh 별칭이 회사 서버(demo-server)에 적힌 것과 글자 그대로 같으면 떠 있는 것도 기록도 묻지 않습니다.
    // 프로그램 항목이 있으면 그 프로그램만 묻고, 없으면 고르지 않습니다. 제 별칭의 개인 서버는 그대로 묻습니다.
    #[test]
    fn a_personal_server_on_a_company_servers_alias_is_not_asked_for_deploys() {
        let mut cfg = three_devices();
        for name in ["demo-twin", "demo-home"] {
            let alias = if name == "demo-twin" {
                "demo-server"
            } else {
                name
            };
            cfg.devices.push(device_entry(
                name,
                DeviceKind::Server,
                Scope::Personal,
                Some(alias),
            ));
        }
        cfg.items.push(program_on("demo-twin", "demo-tool"));
        let jobs = devices_to_read(&cfg, &CheckOptions::new());
        let twin = jobs
            .iter()
            .find(|job| job.entry.name == "demo-twin")
            .expect("프로그램 항목이 있는 demo-twin은 고릅니다");
        assert_eq!(
            picked(std::slice::from_ref(twin)),
            [("demo-twin", Some("demo-server"))]
        );
        let names: Vec<&str> = twin.asks.programs.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["demo-tool"]);
        assert!(!twin.asks.deploy);
        assert!(!twin.asks.uplog);
        let home = jobs
            .iter()
            .find(|job| job.entry.name == "demo-home")
            .unwrap();
        assert!(home.asks.deploy);
        // 프로그램 항목이 없으면 고르지 않습니다. demo-home은 그대로 묻습니다.
        cfg.items
            .retain(|item| item.device.as_deref() != Some("demo-twin"));
        let jobs = devices_to_read(&cfg, &CheckOptions::new());
        assert!(
            jobs.iter().all(|job| job.entry.name != "demo-twin"),
            "{:?}",
            picked(&jobs)
        );
        let home = jobs
            .iter()
            .find(|job| job.entry.name == "demo-home")
            .unwrap();
        assert!(home.asks.deploy);
    }

    // 프로그램 항목이 없는 이 장비는 늘 고르지만 셸을 띄우지 않으므로 올리기의 기록도 묻지 않습니다.
    #[test]
    fn this_device_without_programs_is_not_asked_for_the_log() {
        let cfg = three_devices();
        let jobs = devices_to_read(&cfg, &CheckOptions::new());
        assert_eq!(picked(&jobs)[0], ("demo-mac", None));
        let asks = &jobs[0].asks;
        assert!(asks.programs.is_empty());
        assert!(!asks.deploy);
        assert!(!asks.uplog);
    }

    // 이 장비는 별칭이 적힌 개인 서버여도 셸로 읽고 떠 있는 것을 묻지 않습니다. 읽는 함수가 받은 묶음으로 봅니다.
    #[test]
    fn this_device_is_not_asked_for_deploys_even_as_a_personal_server() {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        fx.cfg.devices[0] = device_entry(
            "demo-mac",
            DeviceKind::Server,
            Scope::Personal,
            Some("demo-alias"),
        );
        fx.cfg.items.push(program_on("demo-mac", "demo-tool"));
        fx.cfg.devices.push(device_entry(
            "demo-home",
            DeviceKind::Server,
            Scope::Personal,
            Some("demo-home"),
        ));
        // DeviceReader는 'static인 닫힌 함수만 받으므로 적는 곳을 닫힌 함수가 갖습니다.
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let reader = move |target: &Target, asks: &DeviceAsks, _: &Edge| {
            let alias = match target {
                Target::ThisDevice => None,
                Target::Ssh { alias } => Some(alias.clone()),
            };
            log.lock().unwrap().push((alias, asks.deploy));
            read_versions(asks, "1.2.3")
        };
        run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        // 나란히 읽어 적힌 차례가 정해져 있지 않으므로 정렬해서 봅니다.
        let mut seen = seen.lock().unwrap().clone();
        seen.sort();
        let ssh = |alias: &str, deploy: bool| (Some(alias.to_string()), deploy);
        assert_eq!(
            seen,
            [
                (None, false),
                ssh("demo-home", true),
                ssh("demo-mini", false),
                ssh("demo-server", false)
            ]
        );
    }

    // 두 ssh 장비의 읽는 함수가 장벽에서 서로를 기다리므로, 차례로 읽으면 끝나지 않습니다. 시간에는 기대지 않습니다.
    // demo-server가 먼저 끝나도 결과와 경고는 설정 순서입니다.
    #[test]
    fn devices_are_read_side_by_side_and_gathered_in_config_order() {
        let barrier = Barrier::new(2);
        let (done, wait) = mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        // DeviceReader는 'static인 닫힌 함수만 받으므로 장벽과 통로를 닫힌 함수 안으로 옮깁니다.
        let reader = move |target: &Target, _: &DeviceAsks, _: &Edge| {
            barrier.wait();
            match target {
                Target::Ssh { alias } if alias == "demo-mini" => {
                    wait.lock().unwrap().recv().unwrap();
                    DeviceRead::Unreachable {
                        reason: DeviceReason::Timeout,
                        detail: None,
                    }
                }
                Target::Ssh { alias } if alias == "demo-server" => {
                    done.send(()).unwrap();
                    DeviceRead::Unreachable {
                        reason: DeviceReason::Refused,
                        detail: None,
                    }
                }
                other => panic!("읽지 않을 대상입니다: {other:?}"),
            }
        };
        let mut warnings = Vec::new();
        let cfg = three_devices();
        let jobs = devices_to_read(&cfg, &CheckOptions::new());
        let tried = read_devices(
            jobs,
            &reader,
            &demo_edge(),
            &no_previous(),
            now(),
            &mut warnings,
        );
        let names: Vec<&str> = tried.iter().map(|t| t.entry.name.as_str()).collect();
        assert_eq!(names, ["demo-mac", "demo-mini", "demo-server"]);
        assert_eq!(
            tried[0].section,
            DeviceSection::read("demo-mac", now(), None, Vec::new())
        );
        assert_eq!(
            (tried[1].section.reason, tried[2].section.reason),
            (Some(DeviceReason::Timeout), Some(DeviceReason::Refused))
        );
        assert_eq!(
            warnings,
            [
                "경고: demo-mini 장비에 닿지 못했습니다. 시간 안에 답이 없었습니다. 읽어 둔 결과가 없습니다",
                "경고: demo-server 장비에 닿지 못했습니다. 장비가 연결을 받지 않았습니다. 읽어 둔 결과가 없습니다",
            ]
        );
    }

    #[test]
    #[should_panic(expected = "demo-reader-panic")]
    fn a_reader_panic_is_raised_again() {
        let reader = |target: &Target, _: &DeviceAsks, _: &Edge| match target {
            Target::Ssh { alias } if alias == "demo-mini" => panic!("demo-reader-panic"),
            _ => DeviceRead::Unread {
                reason: DeviceReason::NoAnswer,
            },
        };
        let cfg = three_devices();
        let jobs = devices_to_read(&cfg, &CheckOptions::new());
        read_devices(
            jobs,
            &reader,
            &demo_edge(),
            &no_previous(),
            now(),
            &mut Vec::new(),
        );
    }

    // 물을 프로그램이 없어도 떠 있는 것을 묻는 장비는 읽는 함수를 부릅니다. 둘 다 묻지 않는 장비는 부르지 않고 줄이 없는 읽음 구역만 적습니다.
    #[test]
    fn a_device_without_programs_is_read_only_when_deploys_are_asked() {
        let pc = device_entry(
            "demo-mini",
            DeviceKind::Pc,
            Scope::Personal,
            Some("demo-mini"),
        );
        let server = device_entry(
            "demo-server",
            DeviceKind::Server,
            Scope::Personal,
            Some("demo-server"),
        );
        let jobs = vec![
            DeviceJob {
                entry: &pc,
                target: Target::Ssh {
                    alias: "demo-mini".to_string(),
                },
                asks: DeviceAsks {
                    programs: Vec::new(),
                    deploy: false,
                    uplog: false,
                },
            },
            DeviceJob {
                entry: &server,
                target: Target::Ssh {
                    alias: "demo-server".to_string(),
                },
                asks: DeviceAsks {
                    programs: Vec::new(),
                    deploy: true,
                    uplog: false,
                },
            },
        ];
        // DeviceReader는 'static인 닫힌 함수만 받으므로 적는 곳을 닫힌 함수가 갖습니다.
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let reader = move |target: &Target, asks: &DeviceAsks, _: &Edge| {
            log.lock().unwrap().push((target.clone(), asks.clone()));
            DeviceRead::Unreachable {
                reason: DeviceReason::Timeout,
                detail: None,
            }
        };
        let mut warnings = Vec::new();
        let tried = read_devices(
            jobs,
            &reader,
            &demo_edge(),
            &no_previous(),
            now(),
            &mut warnings,
        );
        // 읽는 함수는 떠 있는 것을 묻는 장비에 한 번만 불리고, 묶음을 받은 그대로 넘겨받습니다.
        assert_eq!(
            *seen.lock().unwrap(),
            [(
                Target::Ssh {
                    alias: "demo-server".to_string(),
                },
                DeviceAsks {
                    programs: Vec::new(),
                    deploy: true,
                    uplog: false,
                },
            )]
        );
        let names: Vec<&str> = tried.iter().map(|t| t.entry.name.as_str()).collect();
        assert_eq!(names, ["demo-mini", "demo-server"]);
        assert_eq!(
            tried[0].section,
            DeviceSection::read("demo-mini", now(), None, Vec::new())
        );
        assert_eq!(tried[1].section.reason, Some(DeviceReason::Timeout));
        assert_eq!(
            warnings,
            [
                "경고: demo-server 장비에 닿지 못했습니다. 시간 안에 답이 없었습니다. 읽어 둔 결과가 없습니다"
            ]
        );
    }

    // 장비의 시계가 clock일 때 그 시각 600초 전에 claude를 2.1.97에서 2.1.98로 올린(`--allowed`로) 시작 줄과 끝 줄입니다.
    // 올리는 글이 쓰는 꼴 그대로입니다. 끝 줄의 때는 시작 줄의 10초 뒤입니다.
    fn done_lines(clock: u64) -> Vec<LogLine> {
        let hex = |text: &str| -> String { text.bytes().map(|b| format!("{b:02x}")).collect() };
        let pair = "5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e-0";
        let start = format!(
            "u1 s {pair} {} a p {} {} {}",
            clock - 600,
            hex("claude"),
            hex("2.1.97"),
            hex("2.1.98")
        );
        let end = format!(
            "u1 e {pair} {} 0 {}",
            clock - 590,
            hex("2.1.98 (Claude Code)")
        );
        vec![
            LogLine::Text(start.into_bytes()),
            LogLine::Text(end.into_bytes()),
        ]
    }

    // read_versions(asks, "1.2.3")에 기록의 읽은 답(uplog)을 얹은 답입니다.
    fn read_with_log(asks: &DeviceAsks, uplog: Option<LogRead>) -> DeviceRead {
        let mut read = read_versions(asks, "1.2.3");
        if let DeviceRead::Read(answer) = &mut read {
            answer.uplog = uplog;
        }
        read
    }

    // LogRead { end: LogEnd::Read, clock: Some(clock), lines: done_lines(clock) }입니다.
    fn log_read(clock: u64) -> LogRead {
        LogRead {
            end: LogEnd::Read,
            clock: Some(clock),
            lines: done_lines(clock),
        }
    }

    // 셸을 띄우는 장비(프로그램만 등록한 장비, 떠 있는 것만 묻는 서버, 이 장비)는 모두 기록을 묻는다.
    // 회사 서버 demo-server는 셸을 띄워도 묻지 않는다(결정 25).
    #[test]
    fn a_device_that_gets_a_shell_is_asked_for_its_log() {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        fx.cfg.items.push(program_on("demo-mac", "demo-tool"));
        fx.cfg.devices.push(device_entry(
            "demo-home",
            DeviceKind::Server,
            Scope::Personal,
            Some("demo-home"),
        ));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let reader = move |target: &Target, asks: &DeviceAsks, _: &Edge| {
            let alias = match target {
                Target::ThisDevice => None,
                Target::Ssh { alias } => Some(alias.clone()),
            };
            log.lock().unwrap().push((alias, asks.uplog));
            read_versions(asks, "1.2.3")
        };
        run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        let mut seen = seen.lock().unwrap().clone();
        seen.sort();
        let ssh = |alias: &str| (Some(alias.to_string()), true);
        assert_eq!(
            seen,
            [
                (None, true),
                ssh("demo-home"),
                ssh("demo-mini"),
                (Some("demo-server".to_string()), false)
            ]
        );
    }

    // 회사 서버와, 별칭이 회사 서버에 적힌 것과 글자 그대로 같은 장비(이 장비여도)는 셸을 띄워도 기록을 묻지 않고
    // 구역에 칸이 없다(결정 25). 같은 점검의 다른 장비는 묻는다. 묻지 않고 칸을 지우는 장비는
    // update가 회사 서버나 회사 서버와 같은 ssh 별칭으로 거절하는 장비와 같다(이 시험의 네 장비는 모두 셸을 띄운다).
    #[test]
    fn a_company_server_and_a_device_on_its_alias_are_not_asked_for_their_log() {
        // update의 거절은 이 시험에서만 부른다(시험 밖의 check.rs는 올리는 길을 부르지 않는다).
        use crate::update::line::Skip;
        use crate::update::target::{Aim, refuse};
        let mut fx = fixture();
        with_three_devices(&mut fx);
        fx.cfg.devices[0].ssh = Some("demo-server".into()); // 이 장비 demo-mac에 회사 서버의 별칭을 적는다
        fx.cfg.devices.push(device_entry(
            "demo-twin",
            DeviceKind::Pc,
            Scope::Personal,
            Some("demo-server"),
        ));
        fx.cfg.items.push(program_on("demo-mac", "demo-tool"));
        fx.cfg.items.push(program_on("demo-twin", "demo-cli"));
        let clock = now().timestamp() as u64;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let reader = move |target: &Target, asks: &DeviceAsks, _: &Edge| {
            let alias = match target {
                Target::ThisDevice => None,
                Target::Ssh { alias } => Some(alias.clone()),
            };
            log.lock().unwrap().push((alias, asks.uplog));
            // 진짜 풀이(interpret_uplog)처럼 물었을 때만 기록을 돌려준다.
            read_with_log(asks, asks.uplog.then(|| log_read(clock)))
        };
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        let mut seen = seen.lock().unwrap().clone();
        seen.sort();
        let ssh = |alias: &str, asked: bool| (Some(alias.to_string()), asked);
        assert_eq!(
            seen,
            [
                (None, false),
                ssh("demo-mini", true),
                ssh("demo-server", false),
                ssh("demo-server", false)
            ]
        );
        for name in ["demo-mac", "demo-twin"] {
            assert_eq!(
                section_named(&out.personal, name).update_log,
                None,
                "{name}"
            );
        }
        assert_eq!(section_named(&out.local, "demo-server").update_log, None);
        let mini = section_named(&out.personal, "demo-mini")
            .update_log
            .as_ref()
            .map(|l| l.state);
        assert_eq!(mini, Some(UpdateLogState::Read));
        // update가 회사 서버나 회사 서버와 같은 ssh 별칭으로 거절하는 장비와, 점검이 기록을 묻지 않고 칸을 지우는 장비가 같다(결정 25).
        let refused = |name: &str| {
            let aim = Aim {
                device: name.to_string(),
                kind: ItemKind::Program,
                name: "demo-cli".to_string(),
            };
            matches!(
                refuse(&fx.cfg, &aim, false),
                Some(Skip::CompanyServer | Skip::CompanyAlias)
            )
        };
        for job in devices_to_read(&fx.cfg, &CheckOptions::new()) {
            assert_eq!(
                job.asks.uplog,
                !refused(&job.entry.name),
                "{}",
                job.entry.name
            );
        }
        for scope in [Scope::Personal, Scope::Company] {
            for k in fx.cfg.device_keep_list(scope) {
                assert_eq!(k.uplog, !refused(&k.name), "{}", k.name);
            }
        }
    }

    // 읽은 장비의 구역에 이번에 읽은 기록이 실린다. 없으면 absent와 빈 목록이다.
    #[test]
    fn the_section_carries_the_log_read_this_time() {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        let clock = now().timestamp() as u64;
        let reader = move |_: &Target, asks: &DeviceAsks, _: &Edge| {
            read_with_log(asks, Some(log_read(clock)))
        };
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        let log = section_named(&out.personal, "demo-mini")
            .update_log
            .clone()
            .unwrap();
        assert_eq!(
            (log.state, log.tried_at, log.read_at),
            (UpdateLogState::Read, now(), Some(now()))
        );
        assert_eq!(log.records.len(), 1);
        assert_eq!(
            (log.records[0].name.as_str(), log.records[0].result),
            ("claude", UpdateResult::Done)
        );
        let absent = |_: &Target, asks: &DeviceAsks, _: &Edge| {
            read_with_log(
                asks,
                Some(LogRead {
                    end: LogEnd::Absent,
                    clock: None,
                    lines: vec![],
                }),
            )
        };
        let out = run_reading(&fx, &CheckOptions::new(), now(), &absent).unwrap();
        let log = section_named(&out.personal, "demo-mini")
            .update_log
            .clone()
            .unwrap();
        assert_eq!((log.state, log.records.len()), (UpdateLogState::Absent, 0));
    }

    // 묻는 것이 없는 장비는 셸을 띄우지 않고 구역에 기록 칸이 없다. 지난 보고서에 칸이 있었으면 합친 보고서에 그대로 남는다(읽은 때도).
    #[test]
    fn a_device_with_nothing_to_ask_gets_no_shell_and_no_log_field() {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        fx.cfg.items.push(program_on("demo-mac", "demo-tool"));
        let clock = now().timestamp() as u64;
        let reader = move |_: &Target, asks: &DeviceAsks, _: &Edge| {
            read_with_log(asks, Some(log_read(clock)))
        };
        let first = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        let before = section_named(&first.personal, "demo-mac")
            .update_log
            .clone();
        assert!(before.is_some(), "{before:?}");
        // 둘째 점검은 이 장비의 항목을 지운 설정으로 돌린다. 이 장비를 읽으려 하면 멈춘다.
        fx.cfg
            .items
            .retain(|item| item.device.as_deref() != Some("demo-mac"));
        let panicking_reader = move |target: &Target, asks: &DeviceAsks, _: &Edge| match target {
            Target::ThisDevice => panic!("묻는 것이 없는 이 장비를 읽었습니다"),
            Target::Ssh { .. } => read_with_log(asks, asks.uplog.then(|| log_read(clock))),
        };
        let later = now() + chrono::Duration::hours(1);
        let second = run_reading(&fx, &CheckOptions::new(), later, &panicking_reader).unwrap();
        let log = section_named(&second.personal, "demo-mac")
            .update_log
            .clone()
            .unwrap();
        assert_eq!(log.read_at, Some(now()));
        assert_eq!(log.records.len(), 1);
        assert_eq!(Some(log), before);
        // 이번 구역만 따로 보면 칸이 없다.
        let tried = read_devices(
            devices_to_read(&fx.cfg, &CheckOptions::new()),
            &panicking_reader,
            &demo_edge(),
            &no_previous(),
            now(),
            &mut vec![],
        );
        let mac = tried
            .iter()
            .find(|t| t.entry.name == "demo-mac")
            .unwrap_or_else(|| panic!("demo-mac을 읽으려 하지 않았습니다"));
        assert_eq!(mac.section.update_log, None);
    }

    // 둘째 점검에서 기록을 읽지 못하면 끝과 해 본 때만 둘째의 것이고, 읽은 때와 목록은 첫째의 것이다.
    #[test]
    fn an_unread_log_keeps_the_last_list_through_a_whole_check() {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        let clock = now().timestamp() as u64;
        let reader = move |_: &Target, asks: &DeviceAsks, _: &Edge| {
            read_with_log(asks, Some(log_read(clock)))
        };
        let first = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        let before = section_named(&first.personal, "demo-mini")
            .update_log
            .clone()
            .unwrap();
        assert_eq!(before.records.len(), 1);
        let unread = |_: &Target, asks: &DeviceAsks, _: &Edge| {
            read_with_log(
                asks,
                Some(LogRead {
                    end: LogEnd::Unread,
                    clock: None,
                    lines: vec![],
                }),
            )
        };
        let later = now() + chrono::Duration::hours(1);
        let second = run_reading(&fx, &CheckOptions::new(), later, &unread).unwrap();
        let log = section_named(&second.personal, "demo-mini")
            .update_log
            .clone()
            .unwrap();
        assert_eq!(
            (log.state, log.tried_at, log.read_at),
            (UpdateLogState::Unread, later, Some(now()))
        );
        assert_eq!(log.records, before.records);
    }

    // 닿지 못한 장비의 구역은 지난 구역 그대로라 기록 칸도 첫째의 것이다.
    #[test]
    fn a_device_that_was_not_reached_keeps_its_last_log() {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        let clock = now().timestamp() as u64;
        let reader = move |_: &Target, asks: &DeviceAsks, _: &Edge| {
            read_with_log(asks, Some(log_read(clock)))
        };
        let first = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        let before = section_named(&first.personal, "demo-mini")
            .update_log
            .clone();
        assert!(before.is_some(), "{before:?}");
        let unreachable = move |target: &Target, asks: &DeviceAsks, _: &Edge| match target {
            Target::Ssh { alias } if alias == "demo-mini" => DeviceRead::Unreachable {
                reason: DeviceReason::Timeout,
                detail: None,
            },
            _ => read_with_log(asks, Some(log_read(clock))),
        };
        let later = now() + chrono::Duration::hours(1);
        let second = run_reading(&fx, &CheckOptions::new(), later, &unreachable).unwrap();
        let mini = section_named(&second.personal, "demo-mini");
        assert_eq!(mini.state, DeviceState::Unreachable);
        assert_eq!(mini.update_log, before);
    }

    // done_lines와 같은 꼴(claude 2.1.97 → 2.1.98)에 끝 줄의 코드만 7인 기록을 읽은 답입니다. 두 실패 시험이 함께 씁니다.
    fn failed_log(clock: u64) -> LogRead {
        let mut lines = done_lines(clock);
        let LogLine::Text(end) = &lines[1] else {
            panic!("done_lines의 끝 줄이 글이 아닙니다");
        };
        // 끝 줄 `u1 e <짝> <때> <코드> <뒤 버전>`의 다섯째 칸(코드)만 0에서 7로 바꿉니다.
        let mut fields: Vec<String> = String::from_utf8(end.clone())
            .unwrap()
            .split(' ')
            .map(String::from)
            .collect();
        assert_eq!(fields[4], "0");
        fields[4] = "7".to_string();
        lines[1] = LogLine::Text(fields.join(" ").into_bytes());
        LogRead {
            end: LogEnd::Read,
            clock: Some(clock),
            lines,
        }
    }

    // 보고서에서 이름이 id인 결과들입니다.
    fn findings_named<'a>(report: &'a Report, id: &str) -> Vec<&'a Finding> {
        report.findings.iter().filter(|f| f.id == id).collect()
    }

    // 실패한 올리기는 다음 점검의 결과로 보이고, 깔린 버전이 찍은 버전에 닿으면 같은 기록이 남아 있어도 사라진다.
    #[test]
    fn a_failed_update_shows_after_the_next_check_and_goes_when_the_version_arrives() {
        let setup = || {
            let mut fx = fixture();
            with_three_devices(&mut fx);
            fx.cfg.items.push(program_on("demo-mini", "claude"));
            fx
        };
        let clock = now().timestamp() as u64;
        // 묻는 이름마다 version을 답하고, with_log면 실패 기록을 얹습니다.
        let reading = move |version: &'static str, with_log: bool| {
            move |_: &Target, asks: &DeviceAsks, _: &Edge| {
                let mut read = read_versions(asks, version);
                if let DeviceRead::Read(answer) = &mut read {
                    answer.uplog = with_log.then(|| failed_log(clock));
                }
                read
            }
        };
        let id = "program.update-failed:demo-mini/claude";
        let row_status = |report: &Report| {
            section_named(report, "demo-mini")
                .programs
                .iter()
                .find(|p| p.name == "claude")
                .map(|p| p.status)
        };
        let fx = setup();
        let first =
            run_reading(&fx, &CheckOptions::new(), now(), &reading("2.1.97", true)).unwrap();
        let failed = findings_named(&first.personal, id);
        assert_eq!(failed.len(), 1, "{:#?}", first.personal.findings);
        assert_eq!(
            failed[0].evidence,
            ["claude 2.1.97 → 2.1.98", "종료 코드 7"]
        );
        // 줄의 상태는 실패 결과가 없을 때(기록이 없는 같은 점검)와 같다.
        let plain = setup();
        let without = run_reading(
            &plain,
            &CheckOptions::new(),
            now(),
            &reading("2.1.97", false),
        )
        .unwrap();
        assert!(findings_named(&without.personal, id).is_empty());
        assert!(row_status(&first.personal).is_some());
        assert_eq!(row_status(&first.personal), row_status(&without.personal));
        let later = now() + chrono::Duration::hours(1);
        let second =
            run_reading(&fx, &CheckOptions::new(), later, &reading("2.1.98", true)).unwrap();
        assert!(
            findings_named(&second.personal, id).is_empty(),
            "{:#?}",
            second.personal.findings
        );
    }

    // demo-mini의 claude를 2.1.98로 깔았다고(또는 못 깔았다고) 봇이 적은 기록입니다.
    fn bot_said(result: DidResult, at: DateTime<Utc>) -> Did {
        Did {
            device: "demo-mini".into(),
            name: "claude".into(),
            from: Some("2.1.97".into()),
            to: "2.1.98".into(),
            result,
            at,
            early: false,
        }
    }

    // claude를 등록한 demo-mini가 있는 설정입니다.
    fn with_claude_on_mini() -> Fixture {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        fx.cfg.items.push(program_on("demo-mini", "claude"));
        fx
    }

    fn bot_marks(report: &Report) -> Vec<BotMark> {
        section_named(report, "demo-mini")
            .bot_log
            .iter()
            .flatten()
            .map(|record| record.mark)
            .collect()
    }

    // 묻는 이름마다 version을 답하고, 물은 장비의 올리기 기록은 없다고(Absent) 답합니다.
    fn read_without_log(asks: &DeviceAsks, version: &str) -> DeviceRead {
        let mut read = read_versions(asks, version);
        if let DeviceRead::Read(answer) = &mut read {
            answer.uplog = asks.uplog.then(|| LogRead {
                end: LogEnd::Absent,
                clock: None,
                lines: vec![],
            });
        }
        read
    }

    const BOT_FAILED_ID: &str = "program.update-failed:demo-mini/claude";

    // 봇이 적은 것을 읽은 버전과 견줘 보고서에 싣고, 깔리지 않았으면 결과를 낸다. 버전이 오르면 사라진다.
    #[test]
    fn the_check_compares_what_the_bot_said() {
        let fx = with_claude_on_mini();
        let wait = Duration::ZERO;
        let hour = chrono::Duration::hours(1);
        did::add(&fx.data, wait, bot_said(DidResult::Ok, now() - hour)).unwrap();
        // 다른 장비의 기록은 그 장비의 구역에만 간다
        let elsewhere = Did {
            device: "demo-server".into(),
            ..bot_said(DidResult::Skipped, now() - hour)
        };
        did::add(&fx.data, wait, elsewhere).unwrap();
        let reading = |version: &'static str| {
            move |_: &Target, asks: &DeviceAsks, _: &Edge| read_without_log(asks, version)
        };
        let check = |at, reader: &DeviceReader| {
            let out = run_reading(&fx, &CheckOptions::new(), at, reader).unwrap();
            assert!(
                !out.warnings.iter().any(|w| w.contains("봇이 한 일")),
                "{:?}",
                out.warnings
            );
            out
        };
        // 깔았다고 적었는데 낮다
        let first = check(now(), &reading("2.1.97"));
        assert_eq!(
            section_named(&first.personal, "demo-mini").bot_log,
            Some(vec![BotRecord {
                at: now() - hour,
                name: "claude".into(),
                from: Some("2.1.97".into()),
                to: "2.1.98".into(),
                result: BotResult::Ok,
                mark: BotMark::Mismatch,
            }])
        );
        assert_eq!(
            section_named(&first.personal, "demo-mac").bot_log,
            None,
            "기록이 없는 장비에는 칸이 없다"
        );
        // 회사 서버의 것은 싣지 않는다
        assert_eq!(section_named(&first.local, "demo-server").bot_log, None);
        let failed = findings_named(&first.personal, BOT_FAILED_ID);
        assert_eq!(failed.len(), 1, "{:#?}", first.personal.findings);
        assert_eq!(
            failed[0].evidence,
            [
                "claude 2.1.97 → 2.1.98",
                "봇은 깔았다고 적었지만 읽은 버전은 2.1.97입니다"
            ]
        );
        // 닿지 못하면 지난 표시와 결과를 잇고, 그 사이에 적은 것은 아직 모름이다
        did::add(&fx.data, wait, bot_said(DidResult::Failed, now())).unwrap();
        let written = std::fs::read(fx.data.join(did::FILE)).unwrap();
        let unreachable = |target: &Target, asks: &DeviceAsks, _: &Edge| match target {
            Target::Ssh { alias } if alias == "demo-mini" => DeviceRead::Unreachable {
                reason: DeviceReason::Timeout,
                detail: None,
            },
            _ => read_without_log(asks, "2.1.97"),
        };
        let second = check(now() + hour, &unreachable);
        assert_eq!(
            bot_marks(&second.personal),
            [BotMark::Pending, BotMark::Mismatch]
        );
        assert_eq!(findings_named(&second.personal, BOT_FAILED_ID).len(), 1);
        // 이 장비만 읽은 점검은 지난 칸을 그대로 둔다
        let offline = CheckOptions {
            offline: true,
            ..CheckOptions::new()
        };
        let third = run_reading(&fx, &offline, now() + hour * 2, &reading("2.1.97")).unwrap();
        assert_eq!(bot_marks(&third.personal), bot_marks(&second.personal));
        // 버전이 오르면 확인되고 결과가 사라진다
        let fourth = check(now() + hour * 3, &reading("2.1.98"));
        assert_eq!(
            bot_marks(&fourth.personal),
            [BotMark::Confirmed, BotMark::Confirmed]
        );
        assert!(findings_named(&fourth.personal, BOT_FAILED_ID).is_empty());
        // 점검은 봇의 기록 파일을 고치지 않는다
        assert_eq!(std::fs::read(fx.data.join(did::FILE)).unwrap(), written);
    }

    // 기록 파일이 깨졌거나 다른 판의 것이면 "없음"이 아니다: 지난 칸과 결과가 남고 경고가 한 줄 있고 파일은 그대로다.
    #[test]
    fn an_unreadable_did_file_keeps_the_last_log_and_warns() {
        let fx = with_claude_on_mini();
        let hour = chrono::Duration::hours(1);
        did::add(
            &fx.data,
            Duration::ZERO,
            bot_said(DidResult::Failed, now() - hour),
        )
        .unwrap();
        let low = |_: &Target, asks: &DeviceAsks, _: &Edge| read_without_log(asks, "2.1.97");
        let first = run_reading(&fx, &CheckOptions::new(), now(), &low).unwrap();
        assert_eq!(bot_marks(&first.personal), [BotMark::Failed]);
        let before = section_named(&first.personal, "demo-mini").bot_log.clone();
        let file = fx.data.join(did::FILE);
        for (n, broken) in ["{", r#"{"schema":2,"did":[]}"#].into_iter().enumerate() {
            std::fs::write(&file, broken).unwrap();
            let at = now() + hour * (n as i32 + 1);
            let out = run_reading(&fx, &CheckOptions::new(), at, &low).unwrap();
            assert_eq!(section_named(&out.personal, "demo-mini").bot_log, before);
            assert_eq!(
                findings_named(&out.personal, BOT_FAILED_ID).len(),
                1,
                "{broken}"
            );
            let told: Vec<&String> = out
                .warnings
                .iter()
                .filter(|w| w.contains("봇이 한 일"))
                .collect();
            assert_eq!(
                told,
                ["경고: 봇이 한 일의 기록을 읽지 못했습니다"],
                "{broken}"
            );
            assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
        }
        // 파일이 없는 것은 기록이 없는 것이다: 경고가 없고 칸도 없다
        std::fs::remove_file(&file).unwrap();
        let out = run_reading(&fx, &CheckOptions::new(), now() + hour * 5, &low).unwrap();
        assert_eq!(section_named(&out.personal, "demo-mini").bot_log, None);
        assert!(!out.warnings.iter().any(|w| w.contains("봇이 한 일")));
        assert!(!file.exists());
    }

    // 이번에 버전을 읽지 못한 줄은 합친 보고서가 보일 지난 버전으로 견준다. 지난 버전이 찍은 버전에 닿았으면 실패 결과를 내지 않고,
    // 낮으면 낸다. 줄의 읽지 못함 결과는 그대로 남는다.
    #[test]
    fn an_unread_row_is_judged_by_the_version_of_the_last_report() {
        let clock = now().timestamp() as u64;
        let id = "program.update-failed:demo-mini/claude";
        let unread_id = "program.unread:demo-mini/claude";
        // 첫 점검은 기록 없이 claude를 version으로 읽고, 둘째 점검은 claude의 --version이 시간을 넘기고 실패 기록을 얹는다.
        let second_check = |version: &'static str| {
            let mut fx = fixture();
            with_three_devices(&mut fx);
            fx.cfg.items.push(program_on("demo-mini", "claude"));
            let first = move |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, version);
            run_reading(&fx, &CheckOptions::new(), now(), &first).unwrap();
            let second = move |_: &Target, asks: &DeviceAsks, _: &Edge| {
                let rows = asks
                    .programs
                    .iter()
                    .map(|ask| match ask.name.as_str() {
                        "claude" => unread_row("claude", ProgramProblem::Timeout),
                        name => version_row(name, "1.2.3"),
                    })
                    .collect();
                let mut read = answer_with(ShellPath::Ok, Limiter::Perl, rows);
                if let DeviceRead::Read(answer) = &mut read {
                    answer.uplog = asks.uplog.then(|| failed_log(clock));
                }
                read
            };
            let later = now() + chrono::Duration::hours(1);
            run_reading(&fx, &CheckOptions::new(), later, &second).unwrap()
        };
        let reached = second_check("2.1.98");
        assert!(
            !reached
                .personal
                .findings
                .iter()
                .any(|f| f.id.starts_with("program.update-failed:")),
            "{:#?}",
            reached.personal.findings
        );
        let row = section_named(&reached.personal, "demo-mini")
            .programs
            .iter()
            .find(|p| p.name == "claude")
            .unwrap();
        assert_eq!(
            (row.version.as_deref(), row.status),
            (Some("2.1.98"), ProgramStatus::Unread)
        );
        assert_eq!(findings_named(&reached.personal, unread_id).len(), 1);
        let below = second_check("2.1.97");
        assert_eq!(
            findings_named(&below.personal, id).len(),
            1,
            "{:#?}",
            below.personal.findings
        );
    }

    // 별칭이 회사 서버의 것과 같아진 장비(결정 25)는 지난 실패 결과를 닿지 않아도 잇지 않고, 다시 읽혀도 기록을 묻지 않아 내지 않는다.
    #[test]
    fn a_device_on_a_company_alias_makes_no_failure_and_drops_the_past_one() {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        fx.cfg.devices.push(device_entry(
            "demo-twin",
            DeviceKind::Pc,
            Scope::Personal,
            Some("demo-twin"),
        ));
        fx.cfg.items.push(program_on("demo-twin", "claude"));
        let clock = now().timestamp() as u64;
        // 물었을 때만 실패 기록을 얹습니다. 줄의 버전 1.2.3은 찍은 버전 2.1.98보다 낮습니다.
        let reader = move |_: &Target, asks: &DeviceAsks, _: &Edge| {
            read_with_log(asks, asks.uplog.then(|| failed_log(clock)))
        };
        let id = "program.update-failed:demo-twin/claude";
        let first = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        assert_eq!(
            findings_named(&first.personal, id).len(),
            1,
            "{:#?}",
            first.personal.findings
        );
        // 둘째 점검: demo-twin의 별칭을 회사 서버(demo-server)의 것으로 바꾸고 오프라인으로 돌린다(그 장비에 닿지 않는다).
        fx.cfg
            .devices
            .iter_mut()
            .find(|d| d.name == "demo-twin")
            .unwrap()
            .ssh = Some("demo-server".into());
        let offline = CheckOptions {
            offline: true,
            ..CheckOptions::new()
        };
        let second =
            run_reading(&fx, &offline, now() + chrono::Duration::hours(1), &reader).unwrap();
        section_named(&second.personal, "demo-twin");
        assert!(
            findings_named(&second.personal, id).is_empty(),
            "{:#?}",
            second.personal.findings
        );
        // 셋째 점검: 같은 설정을 온라인으로 돌린다. 그 장비는 읽히지만 기록을 묻지 않아 칸이 없고 결과도 없다.
        let third = run_reading(
            &fx,
            &CheckOptions::new(),
            now() + chrono::Duration::hours(2),
            &reader,
        )
        .unwrap();
        let twin = section_named(&third.personal, "demo-twin");
        assert_eq!(twin.state, DeviceState::Read);
        assert_eq!(twin.update_log, None);
        assert!(
            findings_named(&third.personal, id).is_empty(),
            "{:#?}",
            third.personal.findings
        );
    }

    // 지난 보고서에 칸이 있던 장비가 회사 서버의 별칭을 갖게 되거나 회사 서버가 되면, 그 장비를 고르지 않는
    // 오프라인 점검 뒤에도 그 구역에 칸이 없다(결정 25). 결정 25의 장비가 아니면 결정 12대로 지난 칸을 잇는다.
    #[test]
    fn a_past_log_is_dropped_once_the_device_shares_a_company_servers_alias() {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        fx.cfg.devices.push(device_entry(
            "demo-twin",
            DeviceKind::Pc,
            Scope::Personal,
            Some("demo-twin"),
        ));
        fx.cfg.devices.push(device_entry(
            "demo-office",
            DeviceKind::Pc,
            Scope::Company,
            Some("demo-office"),
        ));
        fx.cfg.items.push(program_on("demo-twin", "demo-cli"));
        fx.cfg.items.push(program_on("demo-office", "demo-cli"));
        let clock = now().timestamp() as u64;
        let reader = move |_: &Target, asks: &DeviceAsks, _: &Edge| {
            read_with_log(asks, asks.uplog.then(|| log_read(clock)))
        };
        let first = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        let state = |report: &Report, name: &str| {
            section_named(report, name)
                .update_log
                .as_ref()
                .map(|l| l.state)
        };
        assert_eq!(
            state(&first.personal, "demo-twin"),
            Some(UpdateLogState::Read)
        );
        assert_eq!(
            state(&first.local, "demo-office"),
            Some(UpdateLogState::Read)
        );
        let mini_before = section_named(&first.personal, "demo-mini")
            .update_log
            .clone();
        assert!(mini_before.is_some(), "{mini_before:?}");
        for device in &mut fx.cfg.devices {
            match device.name.as_str() {
                // 회사 서버 demo-server의 별칭을 적는다.
                "demo-twin" => device.ssh = Some("demo-server".into()),
                // 회사 서버가 된다. 이름·구분·별칭은 그대로다.
                "demo-office" => device.kind = DeviceKind::Server,
                _ => {}
            }
        }
        let later = now() + chrono::Duration::hours(1);
        let opts = CheckOptions {
            offline: true,
            ..CheckOptions::new()
        };
        let second = run_reading(&fx, &opts, later, &reader).unwrap();
        assert_eq!(
            section_named(&second.personal, "demo-twin").update_log,
            None
        );
        assert_eq!(section_named(&second.local, "demo-office").update_log, None);
        assert_eq!(
            section_named(&second.personal, "demo-mini").update_log,
            mini_before
        );
    }

    // 지난 보고서에 떠 있는 것의 칸과 결과가 있던 개인 서버에 회사 서버(demo-server)의 별칭이 적히면, 다음 점검은 그 서버에
    // 떠 있는 것을 묻지 않고 그 칸과 deploy.* 결과를 지운다. 프로그램 줄은 이번에 읽은 것이다.
    // 별칭이 한 글자 다르면 떠 있는 것을 묻고, 답이 끊겨 지난 칸과 결과를 그대로 둔다.
    #[test]
    fn a_past_deploy_is_dropped_once_the_server_shares_a_company_servers_alias() {
        let id = "deploy.mismatch:demo-twin/demo-blog";
        let check_on = |alias: &str| {
            let mut fx = fixture();
            with_three_devices(&mut fx);
            fx.cfg.devices.push(device_entry(
                "demo-twin",
                DeviceKind::Server,
                Scope::Personal,
                Some(alias),
            ));
            fx.cfg.items.push(program_on("demo-twin", "demo-cli"));
            fx.cfg.identity = testkit::logins(&["demo"]);
            fx.cfg.projects = vec![ProjectConfig {
                deployed: Some("demo-twin".to_string()),
                ..testkit::project("demo-blog", Some("https://github.com/demo/demo-blog.git"))
            }];
            let last =
                crate::report::tests::section(vec![crate::report::tests::linked("demo-blog")]);
            let old_row = ProgramVersion {
                version: Some("0.9.0".to_string()),
                ..ProgramVersion::new("demo-cli", ProgramStatus::Unknown)
            };
            let mut before = empty_fresh(ReportFile::Personal, now());
            before.devices = vec![DeviceSection {
                deploy: Some(last.clone()),
                ..DeviceSection::read("demo-twin", now(), None, vec![old_row])
            }];
            before.findings = vec![crate::report::tests::deploy_result(id, "demo-blog")];
            write_report(&fx.data, &before).unwrap();
            let clock = now().timestamp() as u64;
            let seen = Arc::new(Mutex::new(Vec::new()));
            let log = Arc::clone(&seen);
            // 물었을 때만 떠 있는 것의 끊긴 답을 얹는다(지난 칸과 결과를 그대로 두는 답이다).
            let reader = move |target: &Target, asks: &DeviceAsks, _: &Edge| {
                if let Target::Ssh { alias } = target {
                    log.lock().unwrap().push((alias.clone(), asks.deploy));
                }
                let mut read = read_with_log(asks, asks.uplog.then(|| log_read(clock)));
                if let DeviceRead::Read(answer) = &mut read {
                    answer.deploy = asks.deploy.then(|| DeployRead {
                        state: DeployState::Cut,
                        containers: Vec::new(),
                        repos: Vec::new(),
                    });
                }
                read
            };
            let later = now() + chrono::Duration::hours(1);
            let out = run_reading(&fx, &CheckOptions::new(), later, &reader).unwrap();
            let mut seen = seen.lock().unwrap().clone();
            seen.sort();
            (out, seen, last, later)
        };

        let (out, seen, _, later) = check_on("demo-server");
        let ssh = |alias: &str, deploy: bool| (alias.to_string(), deploy);
        assert_eq!(
            seen,
            [
                ssh("demo-mini", false),
                ssh("demo-server", false),
                ssh("demo-server", false)
            ]
        );
        let twin = section_named(&out.personal, "demo-twin");
        assert_eq!(twin.deploy, None);
        assert!(
            findings_named(&out.personal, id).is_empty(),
            "{:#?}",
            out.personal.findings
        );
        let rows: Vec<_> = twin
            .programs
            .iter()
            .map(|p| (p.name.as_str(), p.version.as_deref(), p.read_at))
            .collect();
        assert_eq!(rows, [("demo-cli", Some("1.2.3"), Some(later))]);

        // 회사 서버의 별칭과 한 글자 다르면 떠 있는 것을 묻고, 지난 칸과 결과가 남는다.
        let (out, seen, last, _) = check_on("demo-servar");
        assert_eq!(
            seen,
            [
                ssh("demo-mini", false),
                ssh("demo-servar", true),
                ssh("demo-server", false)
            ]
        );
        let deploy = section_named(&out.personal, "demo-twin")
            .deploy
            .as_ref()
            .expect("떠 있는 것을 물은 서버의 구역에는 deploy가 있습니다");
        assert_eq!(
            (deploy.state, deploy.read_at, &deploy.projects),
            (DeployState::Cut, last.read_at, &last.projects)
        );
        assert_eq!(
            findings_named(&out.personal, id).len(),
            1,
            "{:#?}",
            out.personal.findings
        );
    }

    #[test]
    fn the_check_lock_is_held_while_devices_are_read() {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        // DeviceReader는 'static인 닫힌 함수만 받으므로 적는 곳과 데이터 폴더를 닫힌 함수가 갖습니다.
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (log, data) = (Arc::clone(&seen), fx.data.clone());
        let reader = move |_: &Target, _: &DeviceAsks, _: &Edge| {
            log.lock().unwrap().push(check_running(&data));
            DeviceRead::Unreachable {
                reason: DeviceReason::Timeout,
                detail: None,
            }
        };
        run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        assert_eq!(*seen.lock().unwrap(), [true, true]);
    }

    #[test]
    fn an_unreachable_device_does_not_fail_the_check() {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        let first = |target: &Target, asks: &DeviceAsks, _: &Edge| match target {
            Target::Ssh { alias } if alias == "demo-mini" => read_versions(asks, "1.2.3"),
            _ => DeviceRead::Unread {
                reason: DeviceReason::NoTools,
            },
        };
        let out = run_reading(&fx, &CheckOptions::new(), now(), &first).unwrap();
        assert_eq!(
            out.warnings,
            [
                "경고: demo-server 장비에 닿았지만 읽지 못했습니다. 그 장비에 점검에 필요한 기본 명령(od, tr, head)이 없습니다. 읽어 둔 결과가 없습니다"
            ]
        );
        let later = now() + chrono::Duration::days(1);
        let timeout = |_: &Target, _: &DeviceAsks, _: &Edge| DeviceRead::Unreachable {
            reason: DeviceReason::Timeout,
            detail: None,
        };
        let out = run_reading(&fx, &CheckOptions::new(), later, &timeout).unwrap();
        assert_eq!(
            out.warnings,
            [
                "경고: demo-mini 장비에 닿지 못했습니다. 시간 안에 답이 없었습니다. 지난 결과를 그대로 둡니다",
                "경고: demo-server 장비에 닿지 못했습니다. 시간 안에 답이 없었습니다. 읽어 둔 결과가 없습니다",
            ]
        );
        let mini = section_named(&out.personal, "demo-mini");
        assert_eq!(
            (mini.state, mini.reason, mini.tried_at, mini.checked_at),
            (
                DeviceState::Unreachable,
                Some(DeviceReason::Timeout),
                later,
                Some(now())
            )
        );
        assert_eq!(
            section_named(&out.local, "demo-server").state,
            DeviceState::Unreachable
        );
    }

    // 이 장비가 없어도 다른 장비는 읽고, 경고는 프로젝트 → 이 장비 없음 → 장비 차례입니다.
    #[test]
    fn another_device_is_read_without_this_device_and_warns_after_it() {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        fx.cfg.this_device = None;
        fx.register("locked");
        let locked = fx.home.join("code/locked");
        make_unreadable(&locked);
        let closed = |_: &Target, _: &DeviceAsks, _: &Edge| DeviceRead::Unreachable {
            reason: DeviceReason::Closed,
            detail: None,
        };
        let result = run_reading(&fx, &CheckOptions::new(), now(), &closed);
        restore_readable(&locked);
        let warnings = result.unwrap().warnings;
        assert!(warnings[0].starts_with("경고: locked: "), "{warnings:?}");
        assert!(
            warnings[1]
                .starts_with("경고: 이 장비를 등록하지 않아 이 장비의 프로그램 점검을 건너뜁니다."),
            "{warnings:?}"
        );
        assert_eq!(
            warnings[2..],
            [
                "경고: demo-mini 장비에 닿지 못했습니다. 연결이 중간에 끊겼습니다. 읽어 둔 결과가 없습니다",
                "경고: demo-server 장비에 닿지 못했습니다. 연결이 중간에 끊겼습니다. 읽어 둔 결과가 없습니다",
            ]
        );
    }

    // 닿지 못한 경고는 까닭 문장 뒤에 ssh의 마지막 줄을 가리지 않고 괄호에 넣습니다. 닿았지만 읽지 못한 경고는 까닭만 씁니다.
    #[test]
    fn the_unreachable_warning_has_the_reason_and_the_last_ssh_line() {
        assert_eq!(
            device_warnings(
                "demo-mini",
                &DeviceRead::Unreachable {
                    reason: DeviceReason::Auth,
                    detail: Some("demo-mini: Permission denied (publickey,password).".into()),
                },
                true
            ),
            [
                "경고: demo-mini 장비에 닿지 못했습니다. ssh 인증에 실패했습니다. (demo-mini: Permission denied (publickey,password).) 지난 결과를 그대로 둡니다"
            ]
        );
        assert_eq!(
            device_warnings(
                "demo-mini",
                &DeviceRead::Unreachable {
                    reason: DeviceReason::NoRoute,
                    detail: Some("ssh: connect to host demo-mini port 22: No route to host".into()),
                },
                true
            ),
            [
                "경고: demo-mini 장비에 닿지 못했습니다. 장비까지 가는 길이 없습니다. (꺼져 있거나 다른 네트워크에 있을 수 있습니다) (ssh: connect to host demo-mini port 22: No route to host) 지난 결과를 그대로 둡니다"
            ]
        );
        assert_eq!(
            device_warnings(
                "demo-mini",
                &DeviceRead::Unread {
                    reason: DeviceReason::NoAnswer
                },
                true
            ),
            [
                "경고: demo-mini 장비에 닿았지만 읽지 못했습니다. 장비에 닿았지만 점검 답을 끝까지 받지 못했습니다. 지난 결과를 그대로 둡니다"
            ]
        );
    }

    #[test]
    fn the_parentheses_go_when_ssh_said_nothing() {
        assert_eq!(
            device_warnings(
                "demo-mini",
                &DeviceRead::Unreachable {
                    reason: DeviceReason::Closed,
                    detail: None
                },
                true
            ),
            [
                "경고: demo-mini 장비에 닿지 못했습니다. 연결이 중간에 끊겼습니다. 지난 결과를 그대로 둡니다"
            ]
        );
    }

    // 읽어 둔 결과가 없으면 닿지 못함·읽지 못함 경고의 끝이 바뀝니다. 읽어 둔 것은 그 장비의 구분인 보고서에서 봅니다.
    #[test]
    fn nothing_read_before_changes_the_ending() {
        assert_eq!(
            device_warnings(
                "demo-mini",
                &DeviceRead::Unreachable {
                    reason: DeviceReason::Timeout,
                    detail: None
                },
                false
            ),
            [
                "경고: demo-mini 장비에 닿지 못했습니다. 시간 안에 답이 없었습니다. 읽어 둔 결과가 없습니다"
            ]
        );
        assert_eq!(
            device_warnings(
                "demo-mini",
                &DeviceRead::Unread {
                    reason: DeviceReason::NoTools
                },
                false
            ),
            [
                "경고: demo-mini 장비에 닿았지만 읽지 못했습니다. 그 장비에 점검에 필요한 기본 명령(od, tr, head)이 없습니다. 읽어 둔 결과가 없습니다"
            ]
        );
        // 끊김과 PATH 경고는 읽어 둔 것이 없어도 끝이 그대로입니다.
        assert_eq!(
            device_warnings(
                "demo-mini",
                &answer_with(
                    ShellPath::Failed,
                    Limiter::Perl,
                    vec![
                        unread_row("demo-a", ProgramProblem::Cut),
                        unread_row("demo-b", ProgramProblem::NoPath)
                    ]
                ),
                false
            ),
            [
                "경고: demo-mini 장비의 답이 중간에 끊겼습니다. 프로그램 1개는 지난 결과를 그대로 둡니다",
                "경고: demo-mini 장비의 셸 시작 파일에서 PATH를 읽지 못했습니다. 이름만 적은 프로그램 1개는 지난 결과를 그대로 둡니다",
            ]
        );

        let day1 = now() - chrono::Duration::days(1);
        let mut personal = empty_fresh(ReportFile::Personal, day1);
        personal.devices = vec![
            DeviceSection::read("demo-mini", day1, Some(ShellPath::Ok), Vec::new()),
            DeviceSection::not_read(
                "demo-new",
                day1,
                DeviceState::Unreachable,
                DeviceReason::Timeout,
            ),
            DeviceSection::read("demo-server", day1, Some(ShellPath::Ok), Vec::new()),
        ];
        let previous = PreviousReports {
            personal: Ok(Some(personal)),
            local: Ok(None),
        };
        assert!(previous.read_before(Scope::Personal, "demo-mini"));
        assert!(!previous.read_before(Scope::Personal, "demo-new"));
        assert!(!previous.read_before(Scope::Company, "demo-server"));
        assert!(!previous.read_before(Scope::Personal, "demo-gone"));
        let broken = PreviousReports {
            personal: Err(anyhow::anyhow!("demo")),
            local: Ok(None),
        };
        assert!(!broken.read_before(Scope::Personal, "demo-mini"));
    }

    // PATH 경고는 이름만 적은 프로그램(no-path 줄)이 있을 때만 내고, 첫 문장은 셸의 PATH를 읽지 못한 까닭을 따릅니다.
    #[test]
    fn the_path_warning_needs_a_name_only_program() {
        assert_eq!(
            device_warnings(
                "demo-mini",
                &answer_with(
                    ShellPath::Failed,
                    Limiter::Perl,
                    vec![
                        unread_row("demo-a", ProgramProblem::NoPath),
                        version_row("demo-b", "1.0.0")
                    ]
                ),
                true
            ),
            [
                "경고: demo-mini 장비의 셸 시작 파일에서 PATH를 읽지 못했습니다. 이름만 적은 프로그램 1개는 지난 결과를 그대로 둡니다"
            ]
        );
        assert_eq!(
            device_warnings(
                "demo-mini",
                &answer_with(
                    ShellPath::Unsupported,
                    Limiter::Perl,
                    vec![
                        unread_row("demo-a", ProgramProblem::NoPath),
                        unread_row("demo-b", ProgramProblem::NoPath)
                    ]
                ),
                true
            ),
            [
                "경고: demo-mini 장비의 셸에서는 PATH를 읽어 오지 못합니다. 이름만 적은 프로그램 2개는 지난 결과를 그대로 둡니다"
            ]
        );
        // 경로를 적은 프로그램만 있으면 PATH를 읽지 못해도 경고가 없습니다.
        assert!(
            device_warnings(
                "demo-mini",
                &answer_with(
                    ShellPath::Failed,
                    Limiter::Perl,
                    vec![version_row("demo-a", "1.0.0")]
                ),
                true
            )
            .is_empty()
        );
        // 없음과 프로그램 하나의 읽지 못함에는 경고가 없습니다.
        assert!(
            device_warnings(
                "demo-mini",
                &answer_with(
                    ShellPath::Ok,
                    Limiter::Timeout,
                    vec![
                        absent_row("demo-a"),
                        unread_row("demo-b", ProgramProblem::Failed)
                    ]
                ),
                true
            )
            .is_empty()
        );
    }

    #[test]
    fn only_the_sh_limiter_warns() {
        assert_eq!(
            device_warnings(
                "demo-server",
                &answer_with(
                    ShellPath::Ok,
                    Limiter::Sh,
                    vec![version_row("demo-cli", "1.0.0")]
                ),
                true
            ),
            [
                "경고: demo-server 장비에는 perl도 timeout도 없습니다. 멈춘 프로그램이 띄운 다른 프로세스는 끝내지 못할 수 있습니다"
            ]
        );
        for limiter in [Limiter::Perl, Limiter::Timeout] {
            assert!(
                device_warnings(
                    "demo-server",
                    &answer_with(
                        ShellPath::Ok,
                        limiter,
                        vec![version_row("demo-cli", "1.0.0")]
                    ),
                    true
                )
                .is_empty(),
                "{limiter:?}"
            );
        }
    }

    // 끊긴 줄만 세고, 한 장비의 경고는 끊김 → PATH → sh 차례입니다.
    #[test]
    fn a_cut_answer_counts_its_cut_rows_and_warns_first() {
        assert_eq!(
            device_warnings(
                "demo-mini",
                &answer_with(
                    ShellPath::Failed,
                    Limiter::Sh,
                    vec![
                        version_row("demo-a", "1.0.0"),
                        unread_row("demo-b", ProgramProblem::NoPath),
                        unread_row("demo-c", ProgramProblem::Cut),
                        unread_row("demo-d", ProgramProblem::Cut)
                    ]
                ),
                true
            ),
            [
                "경고: demo-mini 장비의 답이 중간에 끊겼습니다. 프로그램 2개는 지난 결과를 그대로 둡니다",
                "경고: demo-mini 장비의 셸 시작 파일에서 PATH를 읽지 못했습니다. 이름만 적은 프로그램 1개는 지난 결과를 그대로 둡니다",
                "경고: demo-mini 장비에는 perl도 timeout도 없습니다. 멈춘 프로그램이 띄운 다른 프로세스는 끝내지 못할 수 있습니다",
            ]
        );
    }

    fn sourced(device: &str, name: &str, source: &str) -> ItemConfig {
        let mut item = program_on(device, name);
        item.source = Some(source.to_string());
        item
    }

    fn failed_row(name: &str, code: i32) -> ProgramRead {
        let outcome = ProgramOutcome::Unread {
            problem: ProgramProblem::Failed,
            exit_code: Some(code),
            place: None,
        };
        ProgramRead {
            name: name.into(),
            outcome,
        }
    }

    fn latest_of<'a>(report: &'a Report, device: &str) -> Vec<(&'a str, Option<&'a str>)> {
        section_named(report, device)
            .programs
            .iter()
            .map(|p| (p.name.as_str(), p.latest.as_deref()))
            .collect()
    }

    fn lookup_sources(report: &Report) -> Vec<&str> {
        report.lookups.iter().map(|l| l.source.as_str()).collect()
    }

    fn findings_on<'a>(report: &'a Report, host: &str) -> Vec<&'a Finding> {
        report
            .findings
            .iter()
            .filter(|f| f.host.as_deref() == Some(host))
            .collect()
    }

    // 세 장비와 주어진 프로그램 항목, 가짜 조회 주소로 만든 픽스처입니다. 프로젝트는 없습니다.
    fn lookup_fixture(server: &mockito::Server, items: Vec<ItemConfig>) -> Fixture {
        let mut fx = fixture();
        with_three_devices(&mut fx);
        fx.cfg.items = items;
        fx.cfg.sources = sources_at(&server.url());
        fx
    }

    // path는 주소에 들어가는 꼴 그대로입니다. (`@demo/cli`는 `@demo%2Fcli`)
    fn npm_mock(
        server: &mut mockito::Server,
        path: &str,
        version: &str,
        times: usize,
    ) -> mockito::Mock {
        server
            .mock("GET", format!("/{path}/latest").as_str())
            .with_body(format!(r#"{{"version":"{version}"}}"#))
            .expect(times)
            .create()
    }

    // POST /v1/querybatch의 모의 답입니다. 받은 본문을 JSON으로 읽어 차례로 담고, 질의의 차례대로 그 꾸러미 이름이
    // found에 있으면 {"vulns":[{"id":"<번호>"},…]}를, 없으면 {}를 results에 담아 답합니다. times번 불려야 합니다.
    fn osv_batch(
        server: &mut mockito::Server,
        found: &'static [(&'static str, &'static [&'static str])],
        times: usize,
    ) -> (Arc<Mutex<Vec<serde_json::Value>>>, mockito::Mock) {
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let seen = bodies.clone();
        let mock = server
            .mock("POST", "/v1/querybatch")
            .with_body_from_request(move |request| {
                let body: serde_json::Value =
                    serde_json::from_slice(request.body().unwrap()).unwrap();
                let results: Vec<serde_json::Value> = body["queries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|query| {
                        let name = query["package"]["name"].as_str().unwrap();
                        match found.iter().find(|(package, _)| *package == name) {
                            Some((_, ids)) => {
                                let vulns: Vec<serde_json::Value> = ids
                                    .iter()
                                    .map(|id| serde_json::json!({ "id": id }))
                                    .collect();
                                serde_json::json!({ "vulns": vulns })
                            }
                            None => serde_json::json!({}),
                        }
                    })
                    .collect();
                seen.lock().unwrap().push(body);
                serde_json::json!({ "results": results })
                    .to_string()
                    .into_bytes()
            })
            .expect(times)
            .create();
        (bodies, mock)
    }

    // 찾은 것이 없다고 답하는 묶음 조회입니다.
    fn osv_none(server: &mut mockito::Server, times: usize) -> mockito::Mock {
        osv_batch(server, &[], times).1
    }

    // 상세의 본문입니다. 고친 버전은 npm 꾸러미 package의 SEMVER 범위에 적고, fixed가 None이면 fixed 사건을 넣지 않습니다.
    // id는 물은 번호와 같아야 읽은 상세입니다.
    fn osv_detail_body(
        id: &str,
        package: &str,
        severity: &str,
        fixed: Option<&str>,
        aliases: &[&str],
    ) -> String {
        let mut events = vec![serde_json::json!({ "introduced": "0" })];
        if let Some(fixed) = fixed {
            events.push(serde_json::json!({ "fixed": fixed }));
        }
        serde_json::json!({
            "id": id,
            "aliases": aliases,
            "database_specific": { "severity": severity },
            "affected": [{
                "package": { "ecosystem": "npm", "name": package },
                "ranges": [{ "type": "SEMVER", "events": events }]
            }]
        })
        .to_string()
    }

    // GET /v1/vulns/<id>가 그 본문을 답합니다. 횟수는 걸지 않습니다.
    fn osv_detail(
        server: &mut mockito::Server,
        id: &str,
        package: &str,
        severity: &str,
        fixed: Option<&str>,
        aliases: &[&str],
    ) -> mockito::Mock {
        server
            .mock("GET", format!("/v1/vulns/{id}").as_str())
            .with_body(osv_detail_body(id, package, severity, fixed, aliases))
            .create()
    }

    // 요청 본문의 질의를 (이름, 버전)으로 꺼내 정렬한 것입니다.
    fn asked_in(body: &serde_json::Value) -> Vec<(String, String)> {
        let mut asked: Vec<(String, String)> = body["queries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|query| {
                (
                    query["package"]["name"].as_str().unwrap().to_string(),
                    query["version"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        asked.sort();
        asked
    }

    // id가 program.vuln:<device>/<name>인 결과입니다.
    fn vuln_of<'a>(report: &'a Report, device: &str, name: &str) -> Option<&'a Finding> {
        let id = format!("program.vuln:{device}/{name}");
        report.findings.iter().find(|f| f.id == id)
    }

    // 그 장비 구역의 그 이름 줄입니다. 없으면 panic입니다.
    fn row_of<'a>(report: &'a Report, device: &str, name: &str) -> &'a ProgramVersion {
        section_named(report, device)
            .programs
            .iter()
            .find(|p| p.name == name)
            .unwrap_or_else(|| panic!("{device}에 {name} 줄이 없습니다"))
    }

    // 설치 방법과 깔린 꾸러미 이름(detail)을 정한 줄입니다. 자리는 /opt/demo-home/bin/<name>입니다.
    fn kind_row(name: &str, version: &str, kind: InstallKind, detail: Option<&str>) -> ProgramRead {
        let place = placed_as(&format!("/opt/demo-home/bin/{name}"), kind, detail);
        read_row(name, read_version(version, place))
    }

    // 두 장비가 같은 endoflife 제품을 물어도 요청은 한 번입니다. (cycles 맵을 함께 써서인지 조회 캐시가 막아서인지는 이 시험이 가르지 못합니다)
    // npm 이름은 장비마다 그 장비의 항목에 적은 것을 묻습니다.
    #[test]
    fn each_device_asks_its_own_sources() {
        let mut server = mockito::Server::new();
        let mac = npm_mock(&mut server, "demo-mac-cli", "1.5.0", 1);
        let mini = npm_mock(&mut server, "demo-mini-cli", "2.0.0", 1);
        let runtime = server
            .mock("GET", "/api/demo-runtime.json")
            .with_body(r#"[{"cycle":"1","eol":"2030-01-01","latest":"1.4.0"}]"#)
            .expect(1)
            .create();
        let fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mac", "demo-cli", "npm:demo-mac-cli"),
                sourced("demo-mac", "demo-runtime", "endoflife:demo-runtime"),
                sourced("demo-mini", "demo-cli", "npm:demo-mini-cli"),
                sourced("demo-mini", "demo-runtime", "endoflife:demo-runtime"),
            ],
        );
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        mac.assert();
        mini.assert();
        runtime.assert();
        assert_eq!(
            latest_of(&out.personal, "demo-mac"),
            [("demo-cli", Some("1.5.0")), ("demo-runtime", Some("1.4.0"))]
        );
        assert_eq!(
            latest_of(&out.personal, "demo-mini"),
            [("demo-cli", Some("2.0.0")), ("demo-runtime", Some("1.4.0"))]
        );
    }

    // 쓴 출처는 그 장비의 구분인 보고서에 적습니다. 개인 PC가 쓴 npm은 개인 보고서에, 회사 서버가 쓴 endoflife는 회사 보고서에만 있습니다.
    #[test]
    fn used_sources_are_noted_under_each_devices_scope() {
        let mut server = mockito::Server::new();
        let mini = npm_mock(&mut server, "demo-mini-cli", "2.0.0", 1);
        let runtime = server
            .mock("GET", "/api/demo-runtime.json")
            .with_body(r#"[{"cycle":"1","eol":"2030-01-01","latest":"1.4.0"}]"#)
            .expect(1)
            .create();
        let osv = osv_none(&mut server, 1);
        let fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mini", "demo-cli", "npm:demo-mini-cli"),
                sourced("demo-server", "demo-runtime", "endoflife:demo-runtime"),
            ],
        );
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        mini.assert();
        runtime.assert();
        osv.assert();
        assert_eq!(lookup_sources(&out.personal), ["npm", "osv"]);
        assert_eq!(lookup_sources(&out.local), ["endoflife"]);
    }

    // 이번에 버전을 읽은 줄만 최신을 묻습니다. 없음·읽지 못함 줄과 닿지 못한 장비의 줄은 묻지 않고, 그 장비가 쓴 출처도 없습니다.
    #[test]
    fn absent_and_unread_rows_are_not_looked_up() {
        let mut server = mockito::Server::new();
        let a = npm_mock(&mut server, "demo-a", "1.5.0", 0);
        let b = npm_mock(&mut server, "demo-b", "1.5.0", 0);
        let d = npm_mock(&mut server, "demo-d", "1.5.0", 0);
        let c = npm_mock(&mut server, "demo-c", "1.5.0", 1);
        let fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mini", "demo-a", "npm:demo-a"),
                sourced("demo-mini", "demo-b", "npm:demo-b"),
                sourced("demo-mini", "demo-c", "npm:demo-c"),
                sourced("demo-server", "demo-d", "npm:demo-d"),
            ],
        );
        let reader = |target: &Target, _: &DeviceAsks, _: &Edge| match target {
            Target::Ssh { alias } if alias == "demo-mini" => answer_with(
                ShellPath::Ok,
                Limiter::Perl,
                vec![
                    absent_row("demo-a"),
                    failed_row("demo-b", 1),
                    version_row("demo-c", "1.2.0"),
                ],
            ),
            _ => DeviceRead::Unreachable {
                reason: DeviceReason::Timeout,
                detail: None,
            },
        };
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        a.assert();
        b.assert();
        d.assert();
        c.assert();
        assert_eq!(
            latest_of(&out.personal, "demo-mini"),
            [
                ("demo-a", None),
                ("demo-b", None),
                ("demo-c", Some("1.5.0"))
            ]
        );
        assert!(
            lookup_sources(&out.local).is_empty(),
            "{:?}",
            out.local.lookups
        );
    }

    // 다른 장비의 npm 읽는 곳도 이 장비의 비공개 이름 패턴과 홈의 `.npmrc`로 거릅니다. (다른 장비의 홈은 읽지 않습니다)
    #[test]
    fn private_patterns_come_from_this_device_only() {
        let run = |npmrc: Option<&str>, times: usize| {
            let mut server = mockito::Server::new();
            let cli = npm_mock(&mut server, "@demo%2Fcli", "1.5.0", times);
            let osv = osv_none(&mut server, times);
            let fx = lookup_fixture(
                &server,
                vec![sourced("demo-mini", "demo-cli", "npm:@demo/cli")],
            );
            if let Some(text) = npmrc {
                std::fs::write(fx.home.join(".npmrc"), text).unwrap();
            }
            let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
            let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
            cli.assert();
            osv.assert();
            out.personal
        };
        let personal = run(Some("@demo:registry=https://npm.demo.example/\n"), 0);
        assert_eq!(latest_of(&personal, "demo-mini"), [("demo-cli", None)]);
        assert!(lookup_sources(&personal).is_empty());
        let personal = run(None, 1);
        assert_eq!(
            latest_of(&personal, "demo-mini"),
            [("demo-cli", Some("1.5.0"))]
        );
        assert_eq!(lookup_sources(&personal), ["npm", "osv"]);
    }

    // Claude의 설치 프로그램으로 깐 claude의 최신은 GitHub 릴리스에만 묻고, 그 장비의 구분에 쓴 출처로 github와 osv(취약점)가 적힙니다.
    #[test]
    fn a_claude_native_row_asks_github_for_the_latest_and_notes_it() {
        let mut server = mockito::Server::new();
        let release = server
            .mock("GET", "/repos/anthropics/claude-code/releases/latest")
            .with_body(r#"{"tag_name":"v2.1.341"}"#)
            .expect(1)
            .create();
        let npm = npm_mock(&mut server, "@anthropic-ai%2Fclaude-code", "2.1.337", 0);
        let osv = osv_none(&mut server, 1);
        let fx = lookup_fixture(&server, vec![program_on("demo-mini", "claude")]);
        let out = check_installed(&fx, "2.1.341", InstallKind::ClaudeNative);
        release.assert();
        npm.assert();
        osv.assert();
        assert_eq!(
            latest_of(&out.personal, "demo-mini"),
            [("claude", Some("2.1.341"))]
        );
        assert_eq!(lookup_sources(&out.personal), ["github", "osv"]);
    }

    // 다른 설치 방법의 claude는 지금처럼 npm에 묻습니다.
    #[test]
    fn a_claude_row_of_another_install_kind_asks_npm() {
        let mut server = mockito::Server::new();
        let release = server
            .mock("GET", "/repos/anthropics/claude-code/releases/latest")
            .with_body(r#"{"tag_name":"v2.1.341"}"#)
            .expect(0)
            .create();
        let npm = npm_mock(&mut server, "@anthropic-ai%2Fclaude-code", "2.1.337", 1);
        let fx = lookup_fixture(&server, vec![program_on("demo-mini", "claude")]);
        let out = check_installed(&fx, "2.1.337", InstallKind::NpmGlobal);
        release.assert();
        npm.assert();
        assert_eq!(
            latest_of(&out.personal, "demo-mini"),
            [("claude", Some("2.1.337"))]
        );
        assert_eq!(lookup_sources(&out.personal), ["npm"]);
    }

    // 설정의 비공개 이름 규칙은 다른 장비의 프로그램에도 듭니다. 그런 이름을 적은 줄은 claude-native여도 어디에도 묻지 않습니다.
    // (홈에 .npmrc는 두지 않습니다. 규칙은 설정에 적은 것 하나입니다)
    #[test]
    fn a_private_name_written_on_another_device_is_asked_nowhere() {
        let mut server = mockito::Server::new();
        // 어느 주소로든 요청이 나가면 떨어집니다.
        let any = server.mock("GET", mockito::Matcher::Any).expect(0).create();
        let mut fx = lookup_fixture(
            &server,
            vec![sourced("demo-mini", "claude", "npm:@demo/claude")],
        );
        fx.cfg.security.private_name_patterns = vec!["@demo/".to_string()];
        let out = check_installed(&fx, "2.1.341", InstallKind::ClaudeNative);
        any.assert();
        assert_eq!(latest_of(&out.personal, "demo-mini"), [("claude", None)]);
        assert!(lookup_sources(&out.personal).is_empty());
    }

    // OSV로 가는 것은 물어도 되는 줄의 공개 꾸러미 이름, 생태계, 버전뿐입니다. 장비 이름과 구분도, 비공개 이름도 없습니다.
    // 비공개 이름은 항목에 적은 읽는 곳, 코드의 표에서 온 이름, 깔린 꾸러미 이름 가운데 어디서 왔든 묻지 않습니다.
    #[test]
    fn the_vuln_request_carries_only_names_and_versions_that_may_go_out() {
        let mut server = mockito::Server::new();
        let (bodies, osv) = osv_batch(&mut server, &[], 1);
        let mut fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mini", "demo-cli", "npm:demo-pkg"),
                sourced("demo-mini", "demo-two", "npm:demo-two-pkg"),
                sourced("demo-mini", "demo-runtime", "endoflife:demo-runtime"),
                sourced("demo-mini", "demo-else", "npm:demo-else-pkg"),
                sourced("demo-mini", "demo-inner", "npm:@demo/inner"),
                sourced("demo-mini", "demo-gone", "npm:demo-gone-pkg"),
                sourced("demo-mini", "demo-fail", "npm:demo-fail-pkg"),
                program_on("demo-server", "codex"),
                sourced("demo-server", "claude", "github:anthropics/claude-code"),
            ],
        );
        fx.cfg.security.private_name_patterns = vec![
            "@demo/".to_string(),
            "@openai/".to_string(),
            "@anthropic-ai/".to_string(),
        ];
        let reader = |target: &Target, _: &DeviceAsks, _: &Edge| {
            let rows = match target {
                Target::Ssh { alias } if alias == "demo-mini" => vec![
                    version_row("demo-cli", "1.2.0"),
                    version_row("demo-two", "1.2"),
                    version_row("demo-runtime", "1.2.0"),
                    kind_row(
                        "demo-else",
                        "1.2.0",
                        InstallKind::NpmGlobal,
                        Some("demo-other-pkg"),
                    ),
                    version_row("demo-inner", "1.2.0"),
                    absent_row("demo-gone"),
                    failed_row("demo-fail", 1),
                ],
                Target::Ssh { alias } if alias == "demo-server" => vec![
                    version_row("codex", "1.2.0"),
                    kind_row(
                        "claude",
                        "2.1.337",
                        InstallKind::NpmGlobal,
                        Some("@anthropic-ai/claude-code"),
                    ),
                ],
                _ => Vec::new(),
            };
            answer_with(ShellPath::Ok, Limiter::Perl, rows)
        };
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        osv.assert();
        assert_eq!(
            bodies.lock().unwrap()[0],
            serde_json::json!({"queries": [{"package": {"name": "demo-pkg", "ecosystem": "npm"}, "version": "1.2.0"}]})
        );
        assert!(lookup_sources(&out.personal).contains(&"osv"));
        assert!(!lookup_sources(&out.local).contains(&"osv"));
        // 묻지 않는 줄은 묻지 못한 줄이 아닙니다.
        let rows = [
            &section_named(&out.personal, "demo-mini").programs,
            &section_named(&out.local, "demo-server").programs,
        ];
        assert_eq!(rows.map(Vec::len), [7, 2]);
        for row in rows.into_iter().flatten() {
            assert!(!row.vuln_missed, "{}", row.name);
        }
    }

    // Claude의 두 배포처(GitHub 릴리스와 npm)는 서로 바꿔 적혀 있어도 npm 이름으로 묻고, 그 밖의 어긋남은 묻지 않습니다.
    #[test]
    fn claude_is_asked_under_its_npm_name_from_either_place() {
        let mut server = mockito::Server::new();
        let (bodies, osv) = osv_batch(&mut server, &[], 1);
        let fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mini", "claude", "npm:@anthropic-ai/claude-code"),
                sourced("demo-server", "claude", "github:anthropics/claude-code"),
                sourced("demo-mac", "demo-a", "github:anthropics/claude-code"),
                sourced("demo-mac", "demo-b", "npm:demo-pkg"),
            ],
        );
        let reader = |target: &Target, _: &DeviceAsks, _: &Edge| {
            let rows = match target {
                Target::Ssh { alias } if alias == "demo-mini" => {
                    vec![kind_row(
                        "claude",
                        "2.1.341",
                        InstallKind::ClaudeNative,
                        None,
                    )]
                }
                Target::Ssh { alias } if alias == "demo-server" => vec![kind_row(
                    "claude",
                    "2.1.337",
                    InstallKind::NpmGlobal,
                    Some("@anthropic-ai/claude-code"),
                )],
                _ => vec![
                    kind_row("demo-a", "1.2.0", InstallKind::NpmGlobal, Some("demo-pkg")),
                    kind_row("demo-b", "1.2.0", InstallKind::ClaudeNative, None),
                ],
            };
            answer_with(ShellPath::Ok, Limiter::Perl, rows)
        };
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        osv.assert();
        assert_eq!(
            asked_in(&bodies.lock().unwrap()[0]),
            ["2.1.337", "2.1.341"]
                .map(|version| ("@anthropic-ai/claude-code".to_string(), version.to_string()))
        );
        for report in [&out.personal, &out.local] {
            assert!(lookup_sources(report).contains(&"osv"));
        }
        for (report, device, name) in [
            (&out.personal, "demo-mini", "claude"),
            (&out.local, "demo-server", "claude"),
            (&out.personal, "demo-mac", "demo-a"),
            (&out.personal, "demo-mac", "demo-b"),
        ] {
            assert!(!row_of(report, device, name).vuln_missed, "{device}/{name}");
        }
    }

    // 두 장비가 같은 (이름, 버전)을 깔았으면 질의는 하나이고 결과는 장비마다 그 구분의 보고서에 있습니다.
    // 번호 목록은 캐시가 살아 있어도 점검마다 새로 묻습니다.
    #[test]
    fn two_devices_share_one_query_and_ids_are_asked_again_while_the_cache_is_fresh() {
        let mut server = mockito::Server::new();
        let npm = npm_mock(&mut server, "demo-pkg", "1.2.0", 1);
        let (bodies, osv) = osv_batch(&mut server, &[("demo-pkg", &["GHSA-demo-0001"])], 2);
        osv_detail(
            &mut server,
            "GHSA-demo-0001",
            "demo-pkg",
            "HIGH",
            Some("1.2.1"),
            &[],
        );
        let fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mini", "demo-cli", "npm:demo-pkg"),
                sourced("demo-server", "demo-cli", "npm:demo-pkg"),
            ],
        );
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
        for run in 1..=2 {
            let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
            let bodies = bodies.lock().unwrap();
            assert_eq!(bodies.len(), run);
            assert_eq!(
                asked_in(&bodies[run - 1]),
                [("demo-pkg".to_string(), "1.2.0".to_string())]
            );
            for (report, device, scope) in [
                (&out.personal, "demo-mini", Scope::Personal),
                (&out.local, "demo-server", Scope::Company),
            ] {
                let found = vuln_of(report, device, "demo-cli").expect(device);
                assert_eq!(
                    (found.scope, found.severity, found.title.as_str()),
                    (
                        scope,
                        Severity::High,
                        "demo-cli 1.2.0에 알려진 취약점 1개 (고친 버전 1.2.1)"
                    )
                );
                // 취약점 결과는 줄의 상태를 바꾸지 않습니다. 설치와 최신이 같아 최신입니다.
                let row = row_of(report, device, "demo-cli");
                assert_eq!(
                    (row.status, row.vuln_missed),
                    (ProgramStatus::Latest, false)
                );
                assert_eq!(lookup_sources(report), ["npm", "osv"]);
            }
            assert!(vuln_of(&out.personal, "demo-server", "demo-cli").is_none());
            assert!(vuln_of(&out.local, "demo-mini", "demo-cli").is_none());
        }
        npm.assert();
        osv.assert();
    }

    // 물을 줄이 없으면 OSV에 요청하지 않고, 쓴 출처로도 적지 않습니다.
    #[test]
    fn a_device_with_nothing_to_ask_sends_no_vuln_request() {
        let mut server = mockito::Server::new();
        let post = server
            .mock("POST", mockito::Matcher::Any)
            .expect(0)
            .create();
        let fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mini", "demo-runtime", "endoflife:demo-runtime"),
                sourced("demo-server", "demo-tool", "github:demo/tool"),
            ],
        );
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        post.assert();
        for (report, file) in [
            (&out.personal, ReportFile::Personal),
            (&out.local, ReportFile::Local),
        ] {
            assert!(!lookup_sources(report).contains(&"osv"));
            assert!(
                !report
                    .findings
                    .iter()
                    .any(|f| f.id.starts_with("program.vuln:") || f.id == "lookup.failed:osv"),
                "{:?}",
                report.findings
            );
            assert!(!report_text(&fx, file).contains("vulnMissed"));
        }
    }

    // 답을 다 읽지 못한 줄에는 까닭이 무엇이든 표시(vuln_missed)가 붙고, 오프라인이 아니면 lookup.failed:osv도 나옵니다.
    // 다 읽은 답(있음, 없음)에는 둘 다 없습니다.
    #[test]
    fn an_answer_not_fully_read_marks_the_row_and_never_reads_as_clean() {
        type Mocks = fn(&mut mockito::Server) -> Vec<mockito::Mock>;
        // (경우, 모의 답, 옵션, (줄의 표시, 결과가 있음, lookup.failed:osv가 있음))입니다.
        type Case = (&'static str, Mocks, CheckOptions, (bool, bool, bool));
        fn detail(server: &mut mockito::Server) -> mockito::Mock {
            osv_detail(
                server,
                "GHSA-demo-0001",
                "demo-pkg",
                "HIGH",
                Some("1.2.1"),
                &[],
            )
        }
        fn batch(server: &mut mockito::Server, body: &str) -> mockito::Mock {
            server
                .mock("POST", "/v1/querybatch")
                .with_body(body)
                .expect(1)
                .create()
        }
        fn no_post(server: &mut mockito::Server) -> mockito::Mock {
            server
                .mock("POST", mockito::Matcher::Any)
                .expect(0)
                .create()
        }
        fn found(server: &mut mockito::Server) -> mockito::Mock {
            osv_batch(server, &[("demo-pkg", &["GHSA-demo-0001"])], 1).1
        }
        let expired = CheckOptions {
            deadline: Duration::ZERO,
            ..CheckOptions::new()
        };
        let cases: Vec<Case> = vec![
            (
                "묶음 실패",
                |s| {
                    vec![
                        s.mock("POST", "/v1/querybatch")
                            .with_status(500)
                            .expect(1)
                            .create(),
                    ]
                },
                CheckOptions::new(),
                (true, false, true),
            ),
            ("시한", |s| vec![no_post(s)], expired, (true, false, true)),
            (
                "상세 실패",
                |s| {
                    let failing = s
                        .mock("GET", "/v1/vulns/GHSA-demo-0001")
                        .with_status(500)
                        .expect(1)
                        .create();
                    vec![found(s), failing]
                },
                CheckOptions::new(),
                (true, true, true),
            ),
            (
                "잘린 답",
                |s| {
                    let body = r#"{"results":[{"vulns":[{"id":"GHSA-demo-0001"}],"next_page_token":"t"}]}"#;
                    vec![batch(s, body), detail(s)]
                },
                CheckOptions::new(),
                (true, true, true),
            ),
            (
                "버린 번호",
                |s| {
                    let body =
                        r#"{"results":[{"vulns":[{"id":"GHSA-demo-0001"},{"id":"bad id"}]}]}"#;
                    vec![batch(s, body), detail(s)]
                },
                CheckOptions::new(),
                (true, true, true),
            ),
            (
                "오프라인",
                |s| vec![no_post(s)],
                with_device(),
                (true, false, false),
            ),
            (
                "있음",
                |s| vec![found(s), detail(s)],
                CheckOptions::new(),
                (false, true, false),
            ),
            (
                "없음",
                |s| vec![osv_none(s, 1)],
                CheckOptions::new(),
                (false, false, false),
            ),
        ];
        for (case, prepare, opts, wanted) in cases {
            let mut server = mockito::Server::new();
            let mocks = prepare(&mut server);
            let fx = lookup_fixture(
                &server,
                vec![sourced("demo-mac", "demo-cli", "npm:demo-pkg")],
            );
            let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
            let out = run_reading(&fx, &opts, now(), &reader).unwrap();
            for mock in &mocks {
                mock.assert();
            }
            let failed = lookup_failures(&out.personal)
                .iter()
                .any(|(id, _)| *id == "lookup.failed:osv");
            assert_eq!(
                (
                    row_of(&out.personal, "demo-mac", "demo-cli").vuln_missed,
                    vuln_of(&out.personal, "demo-mac", "demo-cli").is_some(),
                    failed
                ),
                wanted,
                "{case}"
            );
            assert!(lookup_sources(&out.personal).contains(&"osv"), "{case}");
            if case == "시한" {
                let osv = out.personal.lookups.iter().find(|l| l.source == "osv");
                assert_eq!(
                    osv.unwrap().error.as_deref(),
                    Some("시간 제한으로 생략"),
                    "{case}"
                );
            }
        }
    }

    // 오프라인 점검은 묻지 않고 나이를 가리지 않은 지난 캐시로 결과를 짓되, 묻지 못한 것이라 표시를 붙입니다.
    #[test]
    fn an_offline_check_reads_vulns_from_the_past_cache_and_marks_the_row() {
        let mut server = mockito::Server::new();
        let get = server.mock("GET", mockito::Matcher::Any).expect(0).create();
        let post = server
            .mock("POST", mockito::Matcher::Any)
            .expect(0)
            .create();
        let fx = lookup_fixture(
            &server,
            vec![sourced("demo-mac", "demo-cli", "npm:demo-pkg")],
        );
        let past = Cache::new(fx.data.join("cache"), now() - chrono::Duration::days(3));
        past.put("osv/q/npm/demo-pkg@1.2.0", r#"["GHSA-demo-0001"]"#)
            .unwrap();
        past.put(
            "osv/v/GHSA-demo-0001",
            &osv_detail_body("GHSA-demo-0001", "demo-pkg", "HIGH", Some("1.2.1"), &[]),
        )
        .unwrap();
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
        let out = run_reading(&fx, &with_device(), now(), &reader).unwrap();
        get.assert();
        post.assert();
        let found = vuln_of(&out.personal, "demo-mac", "demo-cli").expect("program.vuln");
        assert_eq!(
            found.title,
            "demo-cli 1.2.0에 알려진 취약점 1개 (고친 버전 1.2.1)"
        );
        assert!(row_of(&out.personal, "demo-mac", "demo-cli").vuln_missed);
        assert!(lookup_failures(&out.personal).is_empty());
        assert!(lookup_sources(&out.personal).contains(&"osv"));
    }

    // OSV만 실패하면 묻던 줄이 있는 구분마다 조회 실패가 나오고, 최신은 그대로 읽힙니다.
    #[test]
    fn osv_failing_alone_is_told_in_each_scope_and_the_latest_is_still_read() {
        let mut server = mockito::Server::new();
        let mini = npm_mock(&mut server, "demo-mini-pkg", "1.5.0", 1);
        let srv = npm_mock(&mut server, "demo-server-pkg", "1.5.0", 1);
        let osv = server
            .mock("POST", "/v1/querybatch")
            .with_status(500)
            .expect(1)
            .create();
        let fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mini", "demo-cli", "npm:demo-mini-pkg"),
                sourced("demo-server", "demo-cli", "npm:demo-server-pkg"),
            ],
        );
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        for mock in [&mini, &srv, &osv] {
            mock.assert();
        }
        assert_eq!(
            lookup_warnings(&out),
            ["경고: 공개 정보 조회 실패 (osv): 응답 오류 (500)"]
        );
        for (report, device) in [(&out.personal, "demo-mini"), (&out.local, "demo-server")] {
            let ids: Vec<&str> = lookup_failures(report).iter().map(|(id, _)| *id).collect();
            assert_eq!(ids, ["lookup.failed:osv"]);
            assert_eq!(lookup_sources(report), ["npm", "osv"]);
            assert_eq!(latest_of(report, device), [("demo-cli", Some("1.5.0"))]);
            assert!(row_of(report, device, "demo-cli").vuln_missed);
            assert!(vuln_of(report, device, "demo-cli").is_none());
        }
    }

    // kev와 epss는 CVE를 찾은 줄이 있는 구분에만 쓴 출처로 적습니다.
    #[test]
    fn kev_and_epss_are_noted_only_in_the_scope_that_found_a_cve() {
        let mut server = mockito::Server::new();
        let (_bodies, osv) = osv_batch(
            &mut server,
            &[
                ("demo-mini-pkg", &["GHSA-demo-0001"]),
                ("demo-server-pkg", &["GHSA-demo-0002"]),
            ],
            1,
        );
        osv_detail(
            &mut server,
            "GHSA-demo-0001",
            "demo-mini-pkg",
            "MODERATE",
            Some("1.2.1"),
            &["CVE-2099-0001"],
        );
        osv_detail(
            &mut server,
            "GHSA-demo-0002",
            "demo-server-pkg",
            "HIGH",
            None,
            &[],
        );
        let kev = server
            .mock("GET", "/kev.json")
            .with_body(r#"{"vulnerabilities":[{"cveID":"CVE-2099-0001"}]}"#)
            .expect(1)
            .create();
        let epss = server
            .mock("GET", "/epss")
            .match_query(mockito::Matcher::Any)
            .with_body(r#"{"data":[{"cve":"CVE-2099-0001","epss":"0.01"}]}"#)
            .expect(1)
            .create();
        let mut fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mini", "demo-cli", "npm:demo-mini-pkg"),
                sourced("demo-server", "demo-cli", "npm:demo-server-pkg"),
            ],
        );
        fx.cfg.sources = crate::config::Sources {
            kev: format!("{}/kev.json", server.url()),
            epss: format!("{}/epss", server.url()),
            ..sources_at(&server.url())
        };
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        for mock in [&osv, &kev, &epss] {
            mock.assert();
        }
        let mini = vuln_of(&out.personal, "demo-mini", "demo-cli").expect("demo-mini");
        assert_eq!(
            (mini.severity, mini.title.as_str()),
            (
                Severity::Urgent,
                "demo-cli 1.2.0에 알려진 취약점 1개 (고친 버전 1.2.1)"
            )
        );
        let srv = vuln_of(&out.local, "demo-server", "demo-cli").expect("demo-server");
        assert_eq!(
            (srv.severity, srv.title.as_str()),
            (
                Severity::High,
                "demo-cli 1.2.0에 알려진 취약점 1개 (고친 버전이 없는 것 1개)"
            )
        );
        for source in ["osv", "kev", "epss"] {
            assert!(
                lookup_sources(&out.personal).contains(&source),
                "{source}: {:?}",
                out.personal.lookups
            );
            assert_eq!(
                lookup_sources(&out.local).contains(&source),
                source == "osv",
                "{source}: {:?}",
                out.local.lookups
            );
        }
    }

    // KEV나 EPSS만 닿지 않아도 결과는 OSV의 심각도로 나오고, 닫힌 출처 하나만 조회 실패로 알립니다.
    #[test]
    fn a_closed_kev_keeps_the_finding_and_reports_the_lookup() {
        // (KEV의 상태와 본문, EPSS의 상태와 본문, 닫힌 출처)입니다.
        for (kev_answer, epss_answer, closed) in [
            (
                (500, ""),
                (200, r#"{"data":[{"cve":"CVE-2099-0001","epss":"0.01"}]}"#),
                "kev",
            ),
            ((200, r#"{"vulnerabilities":[]}"#), (500, ""), "epss"),
        ] {
            let mut server = mockito::Server::new();
            let npm = npm_mock(&mut server, "demo-pkg", "1.2.0", 1);
            let (_bodies, osv) = osv_batch(&mut server, &[("demo-pkg", &["GHSA-demo-0001"])], 1);
            osv_detail(
                &mut server,
                "GHSA-demo-0001",
                "demo-pkg",
                "HIGH",
                Some("1.2.1"),
                &["CVE-2099-0001"],
            );
            let kev = server
                .mock("GET", "/kev.json")
                .with_status(kev_answer.0)
                .with_body(kev_answer.1)
                .expect(1)
                .create();
            let epss = server
                .mock("GET", "/epss")
                .match_query(mockito::Matcher::Any)
                .with_status(epss_answer.0)
                .with_body(epss_answer.1)
                .expect(1)
                .create();
            let mut fx = lookup_fixture(
                &server,
                vec![sourced("demo-mac", "demo-cli", "npm:demo-pkg")],
            );
            fx.cfg.sources = crate::config::Sources {
                kev: format!("{}/kev.json", server.url()),
                epss: format!("{}/epss", server.url()),
                ..sources_at(&server.url())
            };
            let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
            let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
            for mock in [&npm, &osv, &kev, &epss] {
                mock.assert();
            }
            // 결과는 그대로 나오고 등급은 OSV의 심각도(HIGH)로 정해집니다.
            let found = vuln_of(&out.personal, "demo-mac", "demo-cli").expect(closed);
            assert_eq!(
                (found.severity, found.title.as_str()),
                (
                    Severity::High,
                    "demo-cli 1.2.0에 알려진 취약점 1개 (고친 버전 1.2.1)"
                ),
                "{closed}"
            );
            // KEV나 EPSS의 실패는 줄에 표시를 붙이지 않습니다.
            assert!(
                !row_of(&out.personal, "demo-mac", "demo-cli").vuln_missed,
                "{closed}"
            );
            // 조회 실패는 그 줄이 있는 구분(개인)에 닫힌 출처 하나만 나옵니다.
            let ids: Vec<&str> = lookup_failures(&out.personal)
                .iter()
                .map(|(id, _)| *id)
                .collect();
            assert_eq!(ids, [format!("lookup.failed:{closed}")], "{closed}");
            assert!(lookup_failures(&out.local).is_empty(), "{closed}");
            assert_eq!(
                lookup_sources(&out.personal),
                ["npm", "osv", "kev", "epss"],
                "{closed}"
            );
            let record = out
                .personal
                .lookups
                .iter()
                .find(|l| l.source == closed)
                .expect(closed);
            assert_eq!(
                (record.ok, record.error.as_deref()),
                (false, Some("응답 오류 (500)")),
                "{closed}"
            );
        }
    }

    // 최신을 읽은 뒤 취약점을 묻기 전에 시한이 지난 점검입니다. 최신은 그대로이고 묻는 줄에 표시가 붙습니다.
    // (시한은 조회 단계에 하나뿐이라, 최신은 살아 있는 캐시로 읽히게 두고 시한을 0으로 줍니다)
    #[test]
    fn a_deadline_that_passed_before_the_vuln_lookup_marks_the_rows() {
        let mut server = mockito::Server::new();
        let get = server.mock("GET", mockito::Matcher::Any).expect(0).create();
        let post = server
            .mock("POST", mockito::Matcher::Any)
            .expect(0)
            .create();
        let fx = lookup_fixture(
            &server,
            vec![sourced("demo-mac", "demo-cli", "npm:demo-pkg")],
        );
        Cache::new(fx.data.join("cache"), now())
            .put("npm/demo-pkg", r#"{"version":"1.5.0"}"#)
            .unwrap();
        let opts = CheckOptions {
            deadline: Duration::ZERO,
            ..CheckOptions::new()
        };
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
        let out = run_reading(&fx, &opts, now(), &reader).unwrap();
        get.assert();
        post.assert();
        // 이미 읽은 최신은 그대로입니다. 설치(1.2.0)가 더 낮아 다시 묻지도 않습니다.
        assert_eq!(
            latest_of(&out.personal, "demo-mac"),
            [("demo-cli", Some("1.5.0"))]
        );
        let npm = out
            .personal
            .lookups
            .iter()
            .find(|l| l.source == "npm")
            .expect("npm 기록");
        assert!(npm.ok && npm.cached, "{npm:?}");
        // 묻지 못한 줄에는 표시가 붙고 결과는 없습니다.
        assert!(row_of(&out.personal, "demo-mac", "demo-cli").vuln_missed);
        assert!(vuln_of(&out.personal, "demo-mac", "demo-cli").is_none());
        assert_eq!(lookup_sources(&out.personal), ["npm", "osv"]);
        let osv = out
            .personal
            .lookups
            .iter()
            .find(|l| l.source == "osv")
            .expect("osv 기록");
        assert_eq!(
            (osv.ok, osv.error.as_deref()),
            (false, Some("시간 제한으로 생략"))
        );
        let ids: Vec<&str> = lookup_failures(&out.personal)
            .iter()
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(ids, ["lookup.failed:osv"]);
    }

    // 프로젝트의 취약점과 프로그램의 취약점을 한 점검에서 함께 물어도, 프로젝트의 결과는 프로그램 항목이 없을 때와 글자까지 같습니다.
    #[test]
    fn project_findings_do_not_change_when_programs_are_asked_too() {
        // 회사 프로젝트 svc와 주어진 프로그램 항목으로 점검한 회사 보고서입니다. fails가 참이면 프로그램 쪽 묶음 요청만 500입니다.
        let check = |items: Vec<ItemConfig>, fails: bool| {
            let mut server = mockito::Server::new();
            let mut posts = Vec::new();
            if fails {
                // osv_batch는 실패를 답하지 못해, 같은 주소의 두 요청을 본문으로 갈라 여기서 짓습니다.
                posts.push(
                    server
                        .mock("POST", "/v1/querybatch")
                        .match_body(mockito::Matcher::Regex("lodash".into()))
                        .with_body(r#"{"results":[{"vulns":[{"id":"GHSA-demo-0001"}]}]}"#)
                        .expect(1)
                        .create(),
                );
                posts.push(
                    server
                        .mock("POST", "/v1/querybatch")
                        .match_body(mockito::Matcher::Regex("demo-pkg".into()))
                        .with_status(500)
                        .expect(1)
                        .create(),
                );
            } else {
                // 프로젝트 쪽 요청이 한 번 오고, 프로그램 항목이 있으면 프로그램 쪽 요청이 한 번 더 옵니다.
                let times = 1 + usize::from(!items.is_empty());
                posts.push(
                    osv_batch(
                        &mut server,
                        &[
                            ("lodash", &["GHSA-demo-0001"]),
                            ("demo-pkg", &["GHSA-demo-0002"]),
                        ],
                        times,
                    )
                    .1,
                );
            }
            osv_detail(
                &mut server,
                "GHSA-demo-0001",
                "lodash",
                "HIGH",
                Some("4.17.21"),
                &["CVE-2099-0001"],
            );
            osv_detail(
                &mut server,
                "GHSA-demo-0002",
                "demo-pkg",
                "HIGH",
                Some("1.2.1"),
                &["CVE-2099-0002"],
            );
            // KEV 목록에는 프로그램 쪽의 CVE만 있고, EPSS에는 점수가 없습니다.
            server
                .mock("GET", "/kev.json")
                .with_body(r#"{"vulnerabilities":[{"cveID":"CVE-2099-0002"}]}"#)
                .create();
            server
                .mock("GET", "/epss")
                .match_query(mockito::Matcher::Any)
                .with_body(r#"{"data":[]}"#)
                .create();
            let mut fx = lookup_fixture(&server, items);
            add_company_project(&mut fx);
            fx.cfg.sources = crate::config::Sources {
                kev: format!("{}/kev.json", server.url()),
                epss: format!("{}/epss", server.url()),
                ..sources_at(&server.url())
            };
            let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
            let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
            for post in &posts {
                post.assert();
            }
            out.local
        };
        // 견주는 것은 vuln.package: 결과의 여섯 칸뿐입니다.
        let pinned = |report: &Report| -> Vec<_> {
            report
                .findings
                .iter()
                .filter(|f| f.id.starts_with("vuln.package:"))
                .map(|f| {
                    (
                        f.id.clone(),
                        f.severity,
                        f.title.clone(),
                        f.evidence.clone(),
                        f.suggestion.clone(),
                        f.fix.clone(),
                    )
                })
                .collect()
        };
        let item = || vec![sourced("demo-server", "demo-cli", "npm:demo-pkg")];

        // 바탕: 프로그램 항목이 없는 점검입니다. 견줌이 비지 않게 결과 하나와 그 등급을 먼저 봅니다.
        let wanted = pinned(&check(Vec::new(), false));
        assert_eq!(wanted.len(), 1, "{wanted:?}");
        assert_eq!(
            (wanted[0].0.as_str(), wanted[0].1),
            ("vuln.package:svc/npm/lodash@4.17.20", Severity::High)
        );

        // 프로그램 쪽에만 KEV에 오른 CVE가 있는 점검입니다. 프로그램의 결과는 긴급이고 프로젝트의 결과는 바탕과 같습니다.
        let with_kev = check(item(), false);
        let found = vuln_of(&with_kev, "demo-server", "demo-cli").expect("program.vuln");
        assert_eq!(found.severity, Severity::Urgent);
        assert!(!row_of(&with_kev, "demo-server", "demo-cli").vuln_missed);
        assert_eq!(pinned(&with_kev), wanted);

        // 프로그램 쪽 묶음 요청만 실패한 점검입니다. 그 줄에 표시가 붙고 프로젝트의 결과는 바탕과 같습니다.
        let failed = check(item(), true);
        assert!(row_of(&failed, "demo-server", "demo-cli").vuln_missed);
        assert!(vuln_of(&failed, "demo-server", "demo-cli").is_none());
        assert!(
            lookup_failures(&failed)
                .iter()
                .any(|(id, _)| *id == "lookup.failed:osv")
        );
        assert_eq!(pinned(&failed), wanted);
    }

    // 설정 파일의 자리를 데이터 폴더 밖(Fixture::config_path)으로 준 점검입니다. 토큰 파일은 그 옆에서 찾습니다.
    fn run_beside(fx: &Fixture, opts: &CheckOptions) -> CheckOutcome {
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.0.0");
        retry_while_busy(|| {
            run_check_reading(
                || Ok(fx.cfg.clone()),
                &fx.config_path(),
                &fx.data,
                &fx.home,
                opts,
                now(),
                &reader,
            )
        })
        .unwrap()
    }

    // 그 설정 파일 옆에 권한이 mode인 토큰 파일을 둡니다.
    fn put_token(fx: &Fixture, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = crate::net::token::beside(&fx.config_path());
        std::fs::write(&path, "demo-token-1\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    // 그 저장소의 최신 릴리스(v1.5.0)를 답하는 모의 답입니다. signed면 토큰 머리가 있는 물음만, 아니면 머리가 없는 물음만 받습니다.
    fn release_mock(
        server: &mut mockito::Server,
        repo: &str,
        signed: bool,
        (status, header): (usize, Option<(&str, &str)>),
        times: usize,
    ) -> mockito::Mock {
        let login = if signed {
            mockito::Matcher::Exact("Bearer demo-token-1".to_string())
        } else {
            mockito::Matcher::Missing
        };
        let mut mock = server
            .mock("GET", format!("/repos/{repo}/releases/latest").as_str())
            .match_header("authorization", login)
            .with_status(status)
            .with_body(r#"{"tag_name":"v1.5.0"}"#)
            .expect(times);
        if let Some((name, value)) = header {
            mock = mock.with_header(name, value);
        }
        mock.create()
    }

    // 경고 가운데 "경고: 공개 정보 조회 실패"로 시작하는 것입니다.
    fn lookup_warnings(out: &CheckOutcome) -> Vec<&str> {
        out.warnings
            .iter()
            .map(String::as_str)
            .filter(|w| w.starts_with("경고: 공개 정보 조회 실패"))
            .collect()
    }

    // id가 "lookup.failed:"로 시작하는 결과의 (id, 증거)입니다.
    fn lookup_failures(report: &Report) -> Vec<(&str, &[String])> {
        report
            .findings
            .iter()
            .filter(|f| f.id.starts_with("lookup.failed:"))
            .map(|f| (f.id.as_str(), f.evidence.as_slice()))
            .collect()
    }

    // 토큰의 값과 파일의 경로는 보고서, 경고, 데이터 폴더의 어떤 파일(이름과 내용)에도 없습니다.
    fn assert_token_is_nowhere(fx: &Fixture, out: &CheckOutcome, token_path: &Path) {
        // (곳의 종류, 그 곳의 글)입니다. 떨어질 때는 종류만 찍습니다.
        let mut places = vec![("점검의 결과", format!("{out:?}"))];
        for (name, _, bytes) in snapshot(&fx.data) {
            places.push(("데이터 폴더의 파일 이름", name));
            let text = String::from_utf8_lossy(&bytes).into_owned();
            places.push(("데이터 폴더의 파일 내용", text));
        }
        let path = token_path.to_str().unwrap();
        for (kind, text) in &places {
            assert!(!text.contains("demo-token"), "토큰의 값이 나온 곳: {kind}");
            assert!(!text.contains(path), "토큰 파일의 경로가 나온 곳: {kind}");
        }
    }

    // 토큰이 받아들여졌는지, 거절됐는지, 파일을 쓰지 못했는지가 조회 기록, 터미널, 경고, 결과에 나옵니다.
    #[test]
    fn token_row_says_what_became_of_the_token() {
        // (권한, 머리 있는 물음의 답, 머리 있는 횟수, 머리 없는 횟수, github-token의 실패 글)
        type Row<'a> = (
            u32,
            (usize, Option<(&'a str, &'a str)>),
            usize,
            usize,
            Option<&'a str>,
        );
        let rows: [Row; 5] = [
            (0o600, (200, None), 1, 0, None),
            (0o600, (401, None), 1, 1, Some("토큰이 거절됨")),
            (0o600, (403, None), 1, 1, Some("토큰으로 읽지 못함 (403)")),
            (
                0o600,
                (200, Some(("x-oauth-scopes", "repo"))),
                1,
                0,
                Some("권한이 있는 토큰임"),
            ),
            (
                0o644,
                (200, None),
                0,
                1,
                Some("토큰 파일을 쓰지 않음 (권한이 넓음)"),
            ),
        ];
        for (mode, answer, signed_times, plain_times, why) in rows {
            let mut server = mockito::Server::new();
            let signed = release_mock(&mut server, "demo/tool", true, answer, signed_times);
            let plain = release_mock(&mut server, "demo/tool", false, (200, None), plain_times);
            let fx = lookup_fixture(
                &server,
                vec![sourced("demo-mini", "demo-tool", "github:demo/tool")],
            );
            let token_path = put_token(&fx, mode);
            let _origin = crate::net::http::test_origin(&server.url());
            let out = run_beside(&fx, &CheckOptions::new());
            signed.assert();
            plain.assert();
            assert_eq!(
                latest_of(&out.personal, "demo-mini"),
                [("demo-tool", Some("1.5.0"))]
            );
            // 두 기록의 차례는 보지 않습니다.
            let mut sources = lookup_sources(&out.personal);
            sources.sort();
            assert_eq!(sources, ["github", "github-token"]);
            let of = |name: &str| {
                out.personal
                    .lookups
                    .iter()
                    .find(|l| l.source == name)
                    .unwrap()
            };
            assert!(of("github").ok);
            assert_eq!(
                (of("github-token").ok, of("github-token").error.as_deref()),
                (why.is_none(), why)
            );
            // 터미널의 `조회:` 줄, 경고, 결과입니다.
            let text = crate::output::render_text(&out.personal, now());
            let word = if why.is_none() {
                "github-token ok"
            } else {
                "github-token 실패"
            };
            assert!(
                text.lines()
                    .any(|l| l.starts_with("조회: ") && l.contains(word)),
                "{text}"
            );
            match why {
                None => assert!(
                    lookup_warnings(&out).is_empty() && lookup_failures(&out.personal).is_empty()
                ),
                Some(why) => {
                    assert_eq!(
                        lookup_warnings(&out),
                        [format!("경고: 공개 정보 조회 실패 (github-token): {why}")]
                    );
                    let evidence = [format!("github-token: {why}")];
                    assert_eq!(
                        lookup_failures(&out.personal),
                        [("lookup.failed:github-token", evidence.as_slice())]
                    );
                }
            }
            // GitHub 프로그램은 개인 장비에만 있으므로 회사 보고서에는 없습니다.
            assert!(out.local.lookups.is_empty() && lookup_failures(&out.local).is_empty());
            assert_token_is_nowhere(&fx, &out, &token_path);
        }
    }

    // GitHub에서 읽는 줄이 두 범위에 있으면 토큰 파일의 실패도 두 보고서에 하나씩 나옵니다. 경고는 한 줄입니다.
    #[test]
    fn token_failure_is_told_in_every_scope_that_reads_github() {
        let mut server = mockito::Server::new();
        let tool = release_mock(&mut server, "demo/tool", false, (200, None), 1);
        let other = release_mock(&mut server, "demo/other", false, (200, None), 1);
        let fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mini", "demo-tool", "github:demo/tool"),
                sourced("demo-server", "demo-tool", "github:demo/other"),
            ],
        );
        put_token(&fx, 0o644);
        let out = run_beside(&fx, &CheckOptions::new());
        tool.assert();
        other.assert();
        for report in [&out.personal, &out.local] {
            let ids: Vec<&str> = lookup_failures(report).iter().map(|(id, _)| *id).collect();
            assert_eq!(ids, ["lookup.failed:github-token"]);
        }
        assert_eq!(
            lookup_warnings(&out),
            ["경고: 공개 정보 조회 실패 (github-token): 토큰 파일을 쓰지 않음 (권한이 넓음)"]
        );
    }

    // 답이 모두 24시간 캐시에서 왔으면 토큰을 쓰지 않았으므로 github-token은 나오지 않습니다.
    #[test]
    fn token_is_not_named_when_every_answer_came_from_the_cache() {
        let mut server = mockito::Server::new();
        let any = server.mock("GET", mockito::Matcher::Any).expect(0).create();
        let fx = lookup_fixture(
            &server,
            vec![sourced("demo-mini", "demo-tool", "github:demo/tool")],
        );
        put_token(&fx, 0o600);
        Cache::new(fx.data.join("cache"), now())
            .put("github/demo/tool", r#"{"tag_name":"v1.5.0"}"#)
            .unwrap();
        let _origin = crate::net::http::test_origin(&server.url());
        let out = run_beside(&fx, &CheckOptions::new());
        any.assert();
        assert_eq!(lookup_sources(&out.personal), ["github"]);
        assert!(out.personal.lookups[0].ok && out.personal.lookups[0].cached);
        assert!(lookup_warnings(&out).is_empty());
    }

    // 오프라인 점검은 토큰 파일을 읽지 않으므로, 쓸 수 없는 파일이 있어도 아무 말을 하지 않습니다.
    #[test]
    fn token_file_is_not_looked_at_offline() {
        let mut server = mockito::Server::new();
        let any = server.mock("GET", mockito::Matcher::Any).expect(0).create();
        let fx = lookup_fixture(
            &server,
            vec![sourced("demo-mac", "demo-tool", "github:demo/tool")],
        );
        put_token(&fx, 0o644);
        let out = run_beside(&fx, &with_device());
        any.assert();
        assert_eq!(lookup_sources(&out.personal), ["github"]);
        assert!(lookup_warnings(&out).is_empty());
        assert!(!format!("{out:?}").contains("github-token"));
    }

    // 토큰 파일이 없으면 성공한 점검에도 실패한 점검에도 github-token이라는 말이 없습니다.
    #[test]
    fn token_file_missing_leaves_the_check_as_it_was() {
        for status in [200, 500] {
            let mut server = mockito::Server::new();
            let signed = release_mock(&mut server, "demo/tool", true, (200, None), 0);
            let plain = release_mock(&mut server, "demo/tool", false, (status, None), 1);
            let fx = lookup_fixture(
                &server,
                vec![sourced("demo-mini", "demo-tool", "github:demo/tool")],
            );
            let _origin = crate::net::http::test_origin(&server.url());
            let out = run_beside(&fx, &CheckOptions::new());
            signed.assert();
            plain.assert();
            assert_eq!(lookup_sources(&out.personal), ["github"]);
            assert!(!format!("{out:?}").contains("github-token"));
            let failed: Vec<&str> = lookup_failures(&out.personal)
                .iter()
                .map(|(id, _)| *id)
                .collect();
            if status == 200 {
                assert!(lookup_warnings(&out).is_empty() && failed.is_empty());
            } else {
                assert_eq!(
                    lookup_warnings(&out),
                    ["경고: 공개 정보 조회 실패 (github): 응답 오류 (500)"]
                );
                assert_eq!(failed, ["lookup.failed:github"]);
            }
        }
    }

    // GitHub에서 읽는 줄이 하나도 없으면, 쓸 수 없는 토큰 파일은 경고로만 보이고 보고서에는 나오지 않습니다.
    #[test]
    fn token_file_that_cannot_be_used_is_only_a_warning_without_a_github_row() {
        let mut server = mockito::Server::new();
        let npm = npm_mock(&mut server, "demo-cli", "1.5.0", 1);
        let osv = osv_none(&mut server, 1);
        let fx = lookup_fixture(
            &server,
            vec![sourced("demo-mini", "demo-cli", "npm:demo-cli")],
        );
        put_token(&fx, 0o644);
        let out = run_beside(&fx, &CheckOptions::new());
        npm.assert();
        osv.assert();
        assert_eq!(
            lookup_warnings(&out),
            ["경고: 공개 정보 조회 실패 (github-token): 토큰 파일을 쓰지 않음 (권한이 넓음)"]
        );
        assert_eq!(lookup_sources(&out.personal), ["npm", "osv"]);
        assert!(out.local.lookups.is_empty());
        for report in [&out.personal, &out.local] {
            assert!(lookup_failures(report).is_empty());
        }
    }

    // 설정의 github_api가 허용 주소가 아니면 토큰은 나가지 않고 로그인 없이 묻습니다. (시험의 허용 주소를 두지 않아 제품의 것 그대로입니다)
    #[test]
    fn token_stays_home_when_github_api_is_another_address() {
        let mut server = mockito::Server::new();
        let signed = release_mock(&mut server, "demo/tool", true, (200, None), 0);
        let plain = release_mock(&mut server, "demo/tool", false, (200, None), 1);
        let fx = lookup_fixture(
            &server,
            vec![sourced("demo-mini", "demo-tool", "github:demo/tool")],
        );
        put_token(&fx, 0o600);
        let out = run_beside(&fx, &CheckOptions::new());
        signed.assert();
        plain.assert();
        assert_eq!(
            latest_of(&out.personal, "demo-mini"),
            [("demo-tool", Some("1.5.0"))]
        );
        assert_eq!(lookup_sources(&out.personal), ["github"]);
        assert!(lookup_warnings(&out).is_empty());
    }

    // 최신 버전은 캐시로 답하고 다시 묻기만 토큰을 싣고 나가 거절된 점검입니다. 거절은 github-token에만 남고 github은 성공입니다.
    #[test]
    fn token_refused_on_the_second_ask_is_told_while_github_stays_ok() {
        let mut server = mockito::Server::new();
        let signed = release_mock(&mut server, "demo/tool", true, (401, None), 1);
        let plain = release_mock(&mut server, "demo/tool", false, (200, None), 1);
        let fx = lookup_fixture(
            &server,
            vec![sourced("demo-mini", "demo-tool", "github:demo/tool")],
        );
        let token_path = put_token(&fx, 0o600);
        Cache::new(fx.data.join("cache"), now())
            .put("github/demo/tool", r#"{"tag_name":"v0.9.0"}"#)
            .unwrap();
        let _origin = crate::net::http::test_origin(&server.url());
        let out = run_beside(&fx, &CheckOptions::new());
        // 처음 묻기는 캐시로 답했으므로 두 요청은 다시 묻기와 그것을 로그인 없이 다시 물은 것입니다.
        signed.assert();
        plain.assert();
        assert_eq!(
            latest_of(&out.personal, "demo-mini"),
            [("demo-tool", Some("1.5.0"))]
        );
        let of = |name: &str| {
            out.personal
                .lookups
                .iter()
                .find(|l| l.source == name)
                .unwrap()
        };
        assert!(of("github").ok);
        assert_eq!(
            (of("github-token").ok, of("github-token").error.as_deref()),
            (false, Some("토큰이 거절됨"))
        );
        assert_eq!(
            lookup_warnings(&out),
            ["경고: 공개 정보 조회 실패 (github-token): 토큰이 거절됨"]
        );
        let evidence = ["github-token: 토큰이 거절됨".to_string()];
        assert_eq!(
            lookup_failures(&out.personal),
            [("lookup.failed:github-token", evidence.as_slice())]
        );
        assert_token_is_nowhere(&fx, &out, &token_path);
    }

    // 로그인 없는 쪽의 요청 한도가 이미 찬 망에서 토큰을 놓은 뒤의 점검입니다. 토큰을 실은 물음은 그 한도에 막히지 않습니다.
    #[test]
    fn token_reads_the_release_while_the_plain_limit_is_full() {
        let mut server = mockito::Server::new();
        let signed = release_mock(&mut server, "demo/tool", true, (200, None), 1);
        let plain = release_mock(&mut server, "demo/tool", false, (200, None), 0);
        let fx = lookup_fixture(
            &server,
            vec![sourced("demo-mini", "demo-tool", "github:demo/tool")],
        );
        let token_path = put_token(&fx, 0o600);
        let cache = Cache::new(fx.data.join("cache"), now());
        let until = now() + chrono::Duration::minutes(30);
        cache.put_limit(GITHUB, until).unwrap();
        let _origin = crate::net::http::test_origin(&server.url());
        let out = run_beside(&fx, &CheckOptions::new());
        signed.assert();
        plain.assert();
        assert_eq!(
            latest_of(&out.personal, "demo-mini"),
            [("demo-tool", Some("1.5.0"))]
        );
        let mut sources = lookup_sources(&out.personal);
        sources.sort();
        assert_eq!(sources, ["github", "github-token"]);
        assert!(
            out.personal.lookups.iter().all(|l| l.ok),
            "{:?}",
            out.personal.lookups
        );
        assert!(lookup_warnings(&out).is_empty() && lookup_failures(&out.personal).is_empty());
        // 적어 둔 한도는 로그인 없는 쪽에만 그대로 있습니다.
        assert_eq!(cache.limit_until(GITHUB), Some(until));
        assert!(!fx.data.join("cache/_limits/github-login.json").exists());
        assert_token_is_nowhere(&fx, &out, &token_path);
    }

    // 읽은 장비마다 그 장비의 이름과 구분으로 결과를 냅니다. 실패한 줄의 종료 코드는 그 장비의 program.unread 증거에 들어갑니다.
    #[test]
    fn each_read_device_gets_findings_under_its_own_name_and_scope() {
        let mut server = mockito::Server::new();
        let mac = npm_mock(&mut server, "demo-mac-cli", "2.0.0", 1);
        let srv = npm_mock(&mut server, "demo-server-cli", "2.0.0", 1);
        let fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mac", "demo-cli", "npm:demo-mac-cli"),
                sourced("demo-server", "demo-cli", "npm:demo-server-cli"),
                program_on("demo-server", "demo-x"),
            ],
        );
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| {
            let rows = asks
                .programs
                .iter()
                .map(|a| {
                    if a.name == "demo-x" {
                        failed_row(&a.name, 3)
                    } else {
                        version_row(&a.name, "1.0.0")
                    }
                })
                .collect();
            answer_with(ShellPath::Ok, Limiter::Perl, rows)
        };
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        mac.assert();
        srv.assert();
        let ids = |report: &Report| {
            let mut ids: Vec<(String, Scope)> = report
                .findings
                .iter()
                .filter(|f| f.id.starts_with("program."))
                .map(|f| (f.id.clone(), f.scope))
                .collect();
            ids.sort_by(|a, b| a.0.cmp(&b.0));
            ids
        };
        assert_eq!(
            ids(&out.personal),
            [(
                "program.outdated:demo-mac/demo-cli".to_string(),
                Scope::Personal
            )]
        );
        assert_eq!(
            ids(&out.local),
            [
                (
                    "program.outdated:demo-server/demo-cli".to_string(),
                    Scope::Company
                ),
                (
                    "program.unread:demo-server/demo-x".to_string(),
                    Scope::Company
                ),
            ]
        );
        let unread = out
            .local
            .findings
            .iter()
            .find(|f| f.id == "program.unread:demo-server/demo-x")
            .unwrap();
        assert_eq!(
            unread.evidence,
            ["demo-x: 버전을 묻는 명령이 실패했습니다 (종료 코드 3)"]
        );
        let statuses: Vec<ProgramStatus> = section_named(&out.local, "demo-server")
            .programs
            .iter()
            .map(|p| p.status)
            .collect();
        assert_eq!(statuses, [ProgramStatus::Major, ProgramStatus::Unread]);
    }

    // 한 점검에서 지원이 끝난 줄에는 ended가, 설치가 더 높은 줄에는 aheadOf가 붙고 그 밖의 줄에는 없습니다.
    #[test]
    fn a_check_marks_the_ended_and_the_ahead_rows() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/api/docker-engine.json")
            .with_body(
                r#"[{"cycle":"29","eol":false,"latest":"29.10.1"},{"cycle":"27","eol":"2025-05-03","latest":"27.5.1"}]"#,
            )
            .create();
        let release = server
            .mock("GET", "/repos/anthropics/claude-code/releases/latest")
            .with_body(r#"{"tag_name":"v2.1.341"}"#)
            .expect(1)
            .create();
        server
            .mock("GET", "/repos/cli/cli/releases/latest")
            .with_body(r#"{"tag_name":"v2.89.0"}"#)
            .create();
        let secret = npm_mock(&mut server, "demo-secret-cli", "1.0.0", 1);
        let fx = lookup_fixture(
            &server,
            vec![
                program_on("demo-mini", "docker"),
                program_on("demo-mini", "claude"),
                program_on("demo-mini", "gh"),
                sourced("demo-mini", "demo-cli", "npm:demo-secret-cli"),
            ],
        );
        // docker는 지원이 끝난 계열, claude와 demo-cli는 설치가 읽어 온 최신보다 높고, gh는 같습니다.
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| {
            let rows = asks
                .programs
                .iter()
                .map(|ask| match ask.name.as_str() {
                    "docker" => version_row("docker", "27.5.1"),
                    "claude" => installed_row("claude", "2.1.342", InstallKind::ClaudeNative),
                    "gh" => version_row("gh", "2.89.0"),
                    name => version_row(name, "1.0.1"),
                })
                .collect();
            answer_with(ShellPath::Ok, Limiter::Perl, rows)
        };
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        // 요청은 곳마다 한 번입니다. (이번 점검이 방금 물은 곳은 설치가 더 높아도 다시 묻지 않습니다)
        release.assert();
        secret.assert();
        let row = |name: &str| {
            section_named(&out.personal, "demo-mini")
                .programs
                .iter()
                .find(|p| p.name == name)
                .unwrap()
        };
        assert_eq!(row("docker").status, ProgramStatus::Eol);
        assert_eq!(row("docker").latest.as_deref(), Some("27.5.1"));
        assert_eq!(
            row("docker").ended,
            Some(ProgramEnded {
                cycle: "27".into(),
                on: Some("2025-05-03".into()),
                newest: Some("29.10.1".into()),
            })
        );
        assert_eq!(row("docker").ahead_of, None);
        assert_eq!(
            (row("claude").ended.clone(), row("claude").ahead_of),
            (None, Some(AheadOf::Github))
        );
        assert_eq!(
            (row("demo-cli").ended.clone(), row("demo-cli").ahead_of),
            (None, Some(AheadOf::Item))
        );
        assert_eq!((row("gh").ended.clone(), row("gh").ahead_of), (None, None));
        // 설정에 적은 글은 보고서 어디에도 없고, 칸이 없는 줄의 열쇠는 열 개입니다.
        let text = serde_json::to_string(&out.personal).unwrap();
        assert!(text.contains(r#""aheadOf":"item""#), "{text}");
        assert!(!text.contains("demo-secret-cli"), "{text}");
        assert_eq!(
            serde_json::to_value(row("gh"))
                .unwrap()
                .as_object()
                .unwrap()
                .len(),
            10
        );
    }

    // 설치가 읽어 둔 최신보다 높으면 그곳을 한 번 다시 묻고, 같은 곳을 읽는 다른 장비의 줄도 새 값을 갖습니다.
    #[test]
    fn a_row_ahead_of_the_cached_latest_asks_again_once() {
        // 항목의 차례를 바꿔도 같습니다.
        for mac_first in [true, false] {
            let mut server = mockito::Server::new();
            let again = npm_mock(&mut server, "demo-cli", "1.0.2", 1);
            let mut items = vec![
                sourced("demo-mac", "demo-cli", "npm:demo-cli"),
                sourced("demo-mini", "demo-cli", "npm:demo-cli"),
            ];
            if !mac_first {
                items.reverse();
            }
            let fx = lookup_fixture(&server, items);
            Cache::new(fx.data.join("cache"), now())
                .put("npm/demo-cli", r#"{"version":"1.0.0"}"#)
                .unwrap();
            // demo-mini의 설치(1.0.1)만 읽어 둔 최신(1.0.0)보다 높습니다.
            let reader = |target: &Target, asks: &DeviceAsks, _: &Edge| match target {
                Target::Ssh { alias } if alias == "demo-mini" => read_versions(asks, "1.0.1"),
                _ => read_versions(asks, "1.0.0"),
            };
            let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
            again.assert();
            for device in ["demo-mac", "demo-mini"] {
                assert_eq!(
                    latest_of(&out.personal, device),
                    [("demo-cli", Some("1.0.2"))],
                    "{device}"
                );
                // 바꾼 값으로 상태와 결과를 정합니다: 두 줄 모두 뒤처짐이고 program.outdated가 납니다.
                let row = &section_named(&out.personal, device).programs[0];
                assert_eq!(
                    (row.status, row.ahead_of),
                    (ProgramStatus::Behind, None),
                    "{device}"
                );
                let ids: Vec<&str> = findings_on(&out.personal, device)
                    .iter()
                    .map(|f| f.id.as_str())
                    .filter(|id| id.starts_with("program."))
                    .collect();
                assert_eq!(
                    ids,
                    [format!("program.outdated:{device}/demo-cli")],
                    "{device}"
                );
            }
            // 다시 물어 버전을 읽었으니 그 출처의 기록은 네트워크 성공입니다.
            let npm = out
                .personal
                .lookups
                .iter()
                .find(|l| l.source == "npm")
                .unwrap();
            assert!(npm.ok && !npm.cached, "{npm:?}");
        }
    }

    // 취약점 조회는 최신을 다시 묻는 것보다도 뒤입니다. 시한이 모자라면 최신이 아니라 취약점 쪽이 잘리게 하는 차례입니다.
    #[test]
    fn the_vuln_lookup_comes_after_the_second_asking_of_the_latest() {
        let mut server = mockito::Server::new();
        // 두 모의가 불린 차례대로 낱말을 넣습니다.
        let order: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));
        let seen = order.clone();
        let again = server
            .mock("GET", "/demo-cli/latest")
            .with_body_from_request(move |_| {
                seen.lock().unwrap().push("npm");
                br#"{"version":"1.0.2"}"#.to_vec()
            })
            .expect(1)
            .create();
        let seen = order.clone();
        let osv = server
            .mock("POST", "/v1/querybatch")
            .with_body_from_request(move |_| {
                seen.lock().unwrap().push("osv");
                br#"{"results":[{}]}"#.to_vec()
            })
            .expect(1)
            .create();
        let fx = lookup_fixture(
            &server,
            vec![sourced("demo-mini", "demo-cli", "npm:demo-cli")],
        );
        // 설치(1.0.1)가 읽어 둔 최신(1.0.0)보다 높아, npm에 묻는 것은 다시 묻는 한 번뿐입니다.
        Cache::new(fx.data.join("cache"), now())
            .put("npm/demo-cli", r#"{"version":"1.0.0"}"#)
            .unwrap();
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.0.1");
        run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        again.assert();
        osv.assert();
        assert_eq!(*order.lock().unwrap(), ["npm", "osv"]);
    }

    // 다시 묻기가 실패하면 줄과 조회 기록이 그대로이고 조회 실패가 생기지 않습니다.
    #[test]
    fn a_failed_refetch_leaves_the_check_as_it_was() {
        let mut server = mockito::Server::new();
        let again = server
            .mock("GET", "/demo-cli/latest")
            .with_status(500)
            .expect(1)
            .create();
        let osv = osv_none(&mut server, 1);
        let fx = lookup_fixture(
            &server,
            vec![sourced("demo-mini", "demo-cli", "npm:demo-cli")],
        );
        Cache::new(fx.data.join("cache"), now())
            .put("npm/demo-cli", r#"{"version":"1.0.0"}"#)
            .unwrap();
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.0.1");
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        again.assert();
        osv.assert();
        assert_eq!(
            latest_of(&out.personal, "demo-mini"),
            [("demo-cli", Some("1.0.0"))]
        );
        let npm = out
            .personal
            .lookups
            .iter()
            .find(|l| l.source == "npm")
            .unwrap();
        assert!(npm.ok && npm.cached, "{npm:?}");
        assert!(
            !out.personal
                .findings
                .iter()
                .any(|f| f.id.starts_with("lookup.failed"))
        );
        assert!(
            !out.warnings.iter().any(|w| w.contains("npm")),
            "{:?}",
            out.warnings
        );
        // 그 줄은 설치가 더 높은 채로 남아 aheadOf가 붙습니다.
        let row = &section_named(&out.personal, "demo-mini").programs[0];
        assert_eq!(
            (row.status, row.ahead_of),
            (ProgramStatus::Latest, Some(AheadOf::Item))
        );
    }

    // 요청 한도에 걸린 출처는 한 번만 묻고, 최신이 빈 줄은 모두 최신 못 읽음이며, 경고는 다시 읽을 때를 말합니다.
    // 다음 점검도 그때가 지나기 전이면 묻지 않고 같은 경고를 냅니다.
    #[test]
    fn a_rate_limited_source_marks_its_rows_and_holds_until_it_refills() {
        let mut server = mockito::Server::new();
        let until = now() + chrono::Duration::minutes(30);
        let release = server
            .mock("GET", "/repos/demo/tool/releases/latest")
            .with_status(403)
            .with_header("x-ratelimit-remaining", "0")
            .with_header("x-ratelimit-reset", &until.timestamp().to_string())
            .expect(1)
            .create();
        let fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mac", "demo-tool", "github:demo/tool"),
                sourced("demo-mini", "demo-tool", "github:demo/tool"),
            ],
        );
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.0.0");
        let expected = format!(
            "경고: 공개 정보 조회 실패 (github): {}",
            crate::net::limit_error(Some(until))
        );
        let failed = |warnings: &[String]| -> Vec<String> {
            warnings
                .iter()
                .filter(|w| w.starts_with("경고: 공개 정보 조회 실패"))
                .cloned()
                .collect()
        };
        for at in [now(), now() + chrono::Duration::minutes(10)] {
            let out = run_reading(&fx, &CheckOptions::new(), at, &reader).unwrap();
            for device in ["demo-mac", "demo-mini"] {
                let row = &section_named(&out.personal, device).programs[0];
                assert_eq!((row.latest.as_deref(), row.latest_missed), (None, true));
            }
            assert_eq!(
                failed(&out.warnings),
                std::slice::from_ref(&expected),
                "{at}"
            );
        }
        // 두 점검을 통틀어 요청은 한 번입니다.
        release.assert();
    }

    // 오프라인 점검은 다시 묻지 않습니다.
    #[test]
    fn an_offline_check_never_asks_again() {
        let mut server = mockito::Server::new();
        // 어느 주소로든 요청이 나가면 떨어집니다.
        let any = server.mock("GET", mockito::Matcher::Any).expect(0).create();
        let fx = lookup_fixture(
            &server,
            vec![sourced("demo-mac", "demo-cli", "npm:demo-cli")],
        );
        Cache::new(fx.data.join("cache"), now())
            .put("npm/demo-cli", r#"{"version":"1.0.0"}"#)
            .unwrap();
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.0.1");
        // 장비 점검을 켠 오프라인 옵션입니다. (offline()은 장비 점검을 끕니다)
        let out = run_reading(&fx, &with_device(), now(), &reader).unwrap();
        any.assert();
        assert_eq!(
            latest_of(&out.personal, "demo-mac"),
            [("demo-cli", Some("1.0.0"))]
        );
        let row = &section_named(&out.personal, "demo-mac").programs[0];
        assert_eq!(
            (row.status, row.ahead_of),
            (ProgramStatus::Latest, Some(AheadOf::Item))
        );
    }

    // 회사 장비의 줄과 결과, 그 장비가 쓴 출처는 회사 보고서에만 들어갑니다. 개인 보고서에는 그 장비의 이름도 없습니다.
    #[test]
    fn a_company_devices_rows_and_findings_stay_out_of_the_personal_report() {
        let mut server = mockito::Server::new();
        let srv = npm_mock(&mut server, "demo-server-cli", "2.0.0", 1);
        let osv = osv_none(&mut server, 1);
        let fx = lookup_fixture(
            &server,
            vec![sourced("demo-server", "demo-cli", "npm:demo-server-cli")],
        );
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.0.0");
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        srv.assert();
        osv.assert();
        assert_eq!(
            latest_of(&out.local, "demo-server"),
            [("demo-cli", Some("2.0.0"))]
        );
        assert!(
            out.local
                .findings
                .iter()
                .any(|f| f.id == "program.outdated:demo-server/demo-cli"),
            "{:?}",
            out.local.findings
        );
        assert_eq!(lookup_sources(&out.local), ["npm", "osv"]);
        let personal = report_text(&fx, ReportFile::Personal);
        assert!(!personal.contains("demo-server"), "{personal}");
        assert!(lookup_sources(&out.personal).is_empty());
    }

    // 오프라인 점검과 프로젝트를 고른 점검은 다른 장비를 읽지도 묻지도 않고, 그 장비의 구역과 결과를 표시 없이 그대로 둡니다.
    // 고를 프로젝트 demo는 런타임 파일을 지워 프로젝트 조회가 일어나지 않게 합니다.
    #[test]
    fn offline_and_project_checks_leave_other_devices_as_they_were() {
        let mut server = mockito::Server::new();
        let mini = npm_mock(&mut server, "demo-mini-cli", "2.0.0", 1);
        let srv = npm_mock(&mut server, "demo-server-cli", "2.0.0", 1);
        let mut fx = lookup_fixture(
            &server,
            vec![
                sourced("demo-mini", "demo-cli", "npm:demo-mini-cli"),
                sourced("demo-server", "demo-cli", "npm:demo-server-cli"),
            ],
        );
        std::fs::remove_file(fx.home.join("code/demo/.nvmrc")).unwrap();
        fx.register("demo");
        let reader = |_: &Target, asks: &DeviceAsks, _: &Edge| read_versions(asks, "1.2.0");
        let first = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        assert!(
            first
                .personal
                .findings
                .iter()
                .any(|f| f.id == "program.outdated:demo-mini/demo-cli"),
            "{:?}",
            first.personal.findings
        );
        let no_other = |target: &Target, _: &DeviceAsks, _: &Edge| -> DeviceRead {
            panic!("다른 장비를 읽었습니다: {target:?}")
        };
        let later = now() + chrono::Duration::days(1);
        for options in [
            CheckOptions {
                offline: true,
                ..CheckOptions::new()
            },
            CheckOptions {
                projects: vec!["demo".into()],
                ..CheckOptions::new()
            },
        ] {
            let out = run_reading(&fx, &options, later, &no_other).unwrap();
            assert_eq!(
                section_named(&out.personal, "demo-mini"),
                section_named(&first.personal, "demo-mini")
            );
            assert_eq!(
                findings_on(&out.personal, "demo-mini"),
                findings_on(&first.personal, "demo-mini")
            );
            assert_eq!(
                section_named(&out.local, "demo-server"),
                section_named(&first.local, "demo-server")
            );
            assert_eq!(
                findings_on(&out.local, "demo-server"),
                findings_on(&first.local, "demo-server")
            );
            assert_eq!(section_named(&out.personal, "demo-mac").tried_at, later);
        }
        mini.assert();
        srv.assert();
    }

    #[test]
    fn no_registered_program_still_records_the_device_time() {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Personal);
        // 지난 보고서에 프로그램 줄과 program.* 결과가 있었습니다.
        let day1 = now() - chrono::Duration::days(1);
        let seeded = with_old_device_results(empty_fresh(ReportFile::Personal, day1), day1);
        write_report(&fx.data, &seeded).unwrap();
        assert!(!seeded.devices.is_empty());

        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        assert_eq!(
            out.personal.devices,
            vec![DeviceSection::read("demo-mac", now(), None, Vec::new())]
        );
        assert!(
            out.personal
                .findings
                .iter()
                .all(|f| f.menu != Menu::Program)
        );
        let written = read_report(&fx.data, ReportFile::Personal)
            .unwrap()
            .unwrap();
        assert_eq!(
            written.devices,
            vec![DeviceSection::read("demo-mac", now(), None, Vec::new())]
        );
        assert!(written.findings.iter().all(|f| f.menu != Menu::Program));
    }

    #[test]
    fn programs_follow_the_device_scope() {
        let mut fx = fixture();
        let script = fake_program(&fx, "demo", None);
        add_program(&mut fx, "demo", Some(&script));
        // 먼저 개인 장비로 점검해 개인 보고서에 프로그램을 남깁니다.
        with_this_device(&mut fx, Scope::Personal);
        let day1 = now() - chrono::Duration::days(1);
        let first = run_when_free_with(&fx, &with_device(), day1).unwrap();
        assert_eq!(program_names(&first.personal), vec!["demo"]);

        // 회사 장비로 바꾸면 프로그램은 회사 보고서에만 있고, 개인 보고서에서는 줄도 결과도 장비 이름도 빠집니다.
        with_this_device(&mut fx, Scope::Company);
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        assert_eq!(program_names(&out.local), vec!["demo"]);
        assert!(out.personal.devices.is_empty());
        let personal = report_text(&fx, ReportFile::Personal);
        assert!(!personal.contains("program."), "{personal}");
        assert!(!personal.contains("demo-mac"), "{personal}");
        let written = read_report(&fx.data, ReportFile::Personal)
            .unwrap()
            .unwrap();
        assert!(written.devices.is_empty());
        assert!(written.findings.iter().all(|f| f.menu != Menu::Program));
    }

    // 프로그램 항목에 적은 endoflife 제품을 그 서비스가 모르면(404) 그 프로그램의 최신만 모릅니다.
    // endoflife 조회 기록은 실패가 아니고 lookup.failed도 없으며, 같은 점검에서 받은 프로젝트 런타임의 cycle은 그대로 씁니다.
    #[test]
    fn an_unknown_endoflife_product_on_an_item_affects_only_that_program() {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Personal);
        let script = fake_program(&fx, "demo-cli", None);
        add_program(&mut fx, "demo-cli", Some(&script));
        fx.cfg.items[0].source = Some("endoflife:nope".to_string());
        let mut server = mockito::Server::new();
        let node = server
            .mock("GET", "/api/nodejs.json")
            .with_body(
                r#"[{"cycle":"20","eol":"2026-04-30","latest":"20.19.5","lts":"2023-10-24"}]"#,
            )
            .expect(1)
            .create();
        let nope = server
            .mock("GET", "/api/nope.json")
            .with_status(404)
            .expect(1)
            .create();
        fx.cfg.sources = sources_at(&server.url());
        let out = run_check(&fx.cfg, &fx.data, &fx.home, &CheckOptions::new(), now()).unwrap();
        node.assert();
        nope.assert();

        let personal = &out.personal;
        let eol = personal
            .lookups
            .iter()
            .find(|l| l.source == "endoflife")
            .expect("endoflife 기록");
        assert!(eol.ok, "{eol:?}");
        assert!(
            personal
                .findings
                .iter()
                .all(|f| !f.id.starts_with("lookup.failed")),
            "{:?}",
            personal.findings
        );
        assert!(
            out.warnings.iter().all(|w| !w.contains("endoflife")),
            "{:?}",
            out.warnings
        );
        assert_eq!(program_names(personal), vec!["demo-cli"]);
        assert_eq!(programs_of(personal)[0].version.as_deref(), Some("1.2.3"));
        assert_eq!(programs_of(personal)[0].latest, None);
        // 프로젝트의 node 20은 받은 cycle로 지원 종료를 압니다.
        assert!(
            findings_of(personal, "demo")
                .iter()
                .any(|id| id.starts_with("runtime.eol:")),
            "{:?}",
            personal.findings
        );
    }

    // 홈 폴더의 `.npmrc`가 레지스트리를 따로 정한 범위(@scope)의 npm 이름은 프로그램의 읽는 곳이어도 묻지 않습니다.
    // (lock 파일의 패키지와 같은 기준) 묻지 않으면 조회 기록에 npm도 없고 최신은 모릅니다. 그 줄이 없으면 묻습니다.
    // 범위의 대소문자는 가리지 않습니다. `.npmrc`와 읽는 곳에 대문자를 섞어 적어도 묻지 않습니다.
    #[test]
    fn a_program_npm_source_private_through_the_home_npmrc_is_not_asked() {
        // scope는 읽는 곳에 적은 범위 이름입니다. (`npm:@<scope>/cli`) 요청이 가는 길도 그 글자 그대로입니다.
        let run = |scope: &str, npmrc: Option<&str>, expected: usize| {
            let mut fx = fixture();
            fx.cfg.projects.clear();
            with_this_device(&mut fx, Scope::Personal);
            let script = fake_program(&fx, "demo-cli", None);
            add_program(&mut fx, "demo-cli", Some(&script));
            fx.cfg.items[0].source = Some(format!("npm:@{scope}/cli"));
            if let Some(text) = npmrc {
                std::fs::write(fx.home.join(".npmrc"), text).unwrap();
            }
            let mut server = mockito::Server::new();
            let cli = server
                .mock("GET", format!("/@{scope}%2Fcli/latest").as_str())
                .with_body(r#"{"version":"1.5.0"}"#)
                .expect(expected)
                .create();
            fx.cfg.sources = sources_at(&server.url());
            let out = run_check(&fx.cfg, &fx.data, &fx.home, &CheckOptions::new(), now()).unwrap();
            cli.assert();
            out.personal
        };

        let personal = run(
            "demo",
            Some("@demo:registry=https://npm.demo.example/\n"),
            0,
        );
        assert_eq!(programs_of(&personal)[0].latest, None);
        assert!(personal.lookups.iter().all(|l| l.source != "npm"));

        let personal = run("demo", None, 1);
        assert_eq!(programs_of(&personal)[0].latest.as_deref(), Some("1.5.0"));
        assert!(personal.lookups.iter().any(|l| l.source == "npm"));

        // 대문자를 섞어 적은 범위: `.npmrc`와 읽는 곳의 글이 같아도, 한쪽만 대문자여도 묻지 않습니다.
        for npmrc in [
            "@Demo:registry=https://npm.demo.example/\n",
            "@demo:registry=https://npm.demo.example/\n",
        ] {
            let personal = run("Demo", Some(npmrc), 0);
            assert_eq!(programs_of(&personal)[0].latest, None, "{npmrc}");
            assert!(
                personal.lookups.iter().all(|l| l.source != "npm"),
                "{npmrc}"
            );
        }
        // 그 줄이 없으면 대문자를 섞은 이름도 적힌 그대로 묻습니다. (위의 "요청 없음"이 길이 달라서가 아님을 봅니다)
        let personal = run("Demo", None, 1);
        assert_eq!(programs_of(&personal)[0].latest.as_deref(), Some("1.5.0"));
    }

    #[test]
    fn unregistered_device_skips_registered_programs() {
        let mut fx = fixture();
        // 실행되면 표시 파일이 생기는 프로그램입니다. 장비가 정해지지 않은 항목은 실행하지 않습니다.
        let marker = fx.home.join("ran");
        let script = fake_program(&fx, "demo", Some(&marker));
        add_program(&mut fx, "demo", Some(&script));
        assert!(fx.cfg.this_device().is_none());
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        assert!(
            out.warnings.contains(&undecided_items_warning(1)),
            "{:?}",
            out.warnings
        );
        assert!(out.personal.devices.is_empty());
        assert!(out.local.devices.is_empty());
        assert!(!marker.exists());
    }

    #[test]
    fn device_info_follows_the_scope_of_this_device() {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Company);
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        assert_eq!(
            out.local.devices,
            vec![DeviceSection::read("demo-mac", now(), None, Vec::new())]
        );
        assert!(out.personal.devices.is_empty());
        assert!(
            !out.warnings.iter().any(|w| w == SKIPPED_PROGRAM_CHECK),
            "{:?}",
            out.warnings
        );

        // 같은 장비를 개인으로 바꾸면 반대입니다. 회사 보고서에 남아 있던 장비 구역도 빠집니다.
        with_this_device(&mut fx, Scope::Personal);
        let later = now() + chrono::Duration::days(1);
        let out = run_when_free_with(&fx, &with_device(), later).unwrap();
        assert_eq!(
            out.personal.devices,
            vec![DeviceSection::read("demo-mac", later, None, Vec::new())]
        );
        assert!(out.local.devices.is_empty());
        assert!(
            !out.warnings.iter().any(|w| w == SKIPPED_PROGRAM_CHECK),
            "{:?}",
            out.warnings
        );
        assert_eq!(
            read_report(&fx.data, ReportFile::Local).unwrap(),
            Some(out.local)
        );
    }

    #[test]
    fn an_untouched_report_still_loses_what_may_not_stay() {
        let mut fx = fixture();
        fx.cfg
            .projects
            .push(project("svc", "~/work/svc", Scope::Company));
        let (day1, day2) = (now() - chrono::Duration::days(1), now());
        let mut previous = empty_fresh(ReportFile::Local, day1);
        previous.projects.push(company_row("svc", day1));
        previous.lookups = vec![status("osv", true, None)];
        let major = |name: &str| ProgramVersion::new(name, ProgramStatus::Major);
        previous.devices = vec![
            DeviceSection::read("demo-mac", day1, None, vec![major("node"), major("git")]),
            DeviceSection::read("demo-mini", day1, None, vec![major("docker")]),
        ];
        for (device, name) in [
            ("demo-mac", "node"),
            ("demo-mac", "git"),
            ("demo-mini", "docker"),
        ] {
            previous
                .findings
                .push(program_result(ReportFile::Local, device, name, day1));
        }
        write_report(&fx.data, &previous).unwrap();
        let before = report_text(&fx, ReportFile::Local);
        let registered = vec!["svc".to_string()];
        let kept = |name: &str, programs: &[&str]| KeptDevice {
            name: name.to_string(),
            programs: programs.iter().map(|p| p.to_string()).collect(),
            deployed: None,
            uplog: true,
        };
        let all = [
            kept("demo-mac", &["node", "git"]),
            kept("demo-mini", &["docker"]),
        ];
        let only = [kept("demo-mac", &["node"])];
        let mut warnings = Vec::new();
        // 지우는 규칙을 대지 않거나(None) 모두 남아도 되면(all), 새로 모은 것이 없으니 파일이 글자 하나 달라지지 않습니다.
        for keep in [None, Some(&all[..])] {
            let fresh = empty_fresh(ReportFile::Local, day2);
            let untouched = merge_and_write(
                &fx.data,
                fresh,
                read_previous(&fx.data, ReportFile::Local),
                &registered,
                (&fx.cfg, &Seen::Missing),
                keep,
                &mut warnings,
            )
            .unwrap();
            assert_eq!(untouched, previous, "{keep:?}");
            assert_eq!(report_text(&fx, ReportFile::Local), before, "{keep:?}");
        }
        // demo-mini가 남으면 안 되고 demo-mac의 git 항목이 없어졌으면(only) 그것만 빼고 다시 씁니다.
        // 새로 점검한 것이 없으니 시각은 그대로이고, 프로젝트 줄이 남아 조회 기록도 그대로입니다.
        let fresh = empty_fresh(ReportFile::Local, day2);
        let stripped = merge_and_write(
            &fx.data,
            fresh,
            read_previous(&fx.data, ReportFile::Local),
            &registered,
            (&fx.cfg, &Seen::Missing),
            Some(&only[..]),
            &mut warnings,
        )
        .unwrap();
        let written = read_report(&fx.data, ReportFile::Local).unwrap().unwrap();
        for report in [&stripped, &written] {
            assert_eq!(project_names(report), ["svc"]);
            assert_eq!(report.lookups, previous.lookups);
            assert_eq!(report.generated_at, day1);
            assert_eq!(section_names(report), ["demo-mac"]);
            let rows: Vec<&str> = report.devices[0]
                .programs
                .iter()
                .map(|p| p.name.as_str())
                .collect();
            assert_eq!(rows, ["node"]);
            assert_eq!(program_ids(report), ["program.outdated:demo-mac/node"]);
        }
        assert_eq!(stripped, written);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    // 회사 PC demo-mac이 이 장비이고 회사 도구 demo-kept와 개인 도구 demo-moved(보고서를 쓴 뒤 구분을 바꾼 것)를 등록한 설정과,
    // 플러그인 줄 없이 플러그인 결과 셋(그 둘과 설정에서 지운 demo-gone의 것)만 남은 어제의 회사 보고서를 써 둔 것입니다.
    fn stale_plugin_results() -> (Fixture, Report) {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Company);
        fx.cfg.items = vec![
            tool_item("demo-kept", "~/tools/demo-kept", Scope::Company),
            tool_item("demo-moved", "~/tools/demo-moved", Scope::Personal),
        ];
        let day1 = now() - chrono::Duration::days(1);
        let mut previous = empty_fresh(ReportFile::Local, day1);
        previous.findings = ["demo-kept", "demo-moved", "demo-gone"]
            .iter()
            .map(|name| Finding {
                host: Some("demo-mac".to_string()),
                project: Some(format!("tool/{name}")),
                ..Finding::new(
                    &format!("plugin.missing:demo-mac/tool/{name}"),
                    Scope::Company,
                    Menu::Plugin,
                    Severity::Medium,
                    Category::Version,
                    "demo",
                    day1,
                )
            })
            .collect();
        write_report(&fx.data, &previous).unwrap();
        (fx, previous)
    }

    // 아무것도 모으지 않은 점검 하나입니다(옵션 device가 꺼진 점검처럼 keep은 None).
    fn collect_nothing(fx: &Fixture) -> Report {
        let mut warnings = Vec::new();
        let kept = merge_and_write(
            &fx.data,
            empty_fresh(ReportFile::Local, now()),
            read_previous(&fx.data, ReportFile::Local),
            &[],
            (&fx.cfg, &Seen::Missing),
            None,
            &mut warnings,
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        kept
    }

    #[test]
    fn the_carried_part_drops_plugin_results_of_a_removed_item() {
        let (fx, previous) = stale_plugin_results();
        let before = report_text(&fx, ReportFile::Local);
        assert_eq!(plugin_ids(&previous).len(), 3); // 거울
        let kept = collect_nothing(&fx);
        assert_eq!(
            plugin_ids(&kept),
            ["plugin.missing:demo-mac/tool/demo-kept"]
        ); // 지운 항목과 구분을 바꾼 항목의 결과만 빠진다(나20)
        assert_eq!(kept.generated_at, previous.generated_at); // 때는 그대로다
        assert_ne!(report_text(&fx, ReportFile::Local), before);
        assert_eq!(
            read_report(&fx.data, ReportFile::Local).unwrap(),
            Some(kept)
        );
    } // 파일을 다시 썼다

    #[test]
    fn a_check_that_collects_nothing_writes_what_the_filter_shows() {
        let (fx, previous) = stale_plugin_results();
        let shown = crate::visible::carried(previous, &fx.cfg, &Seen::Missing, None);
        assert_eq!(collect_nothing(&fx), shown);
        assert_eq!(
            read_report(&fx.data, ReportFile::Local).unwrap(),
            Some(shown.clone())
        );
        let stamp = || {
            (
                report_text(&fx, ReportFile::Local),
                std::fs::metadata(fx.data.join("reports/local.json"))
                    .unwrap()
                    .modified()
                    .unwrap(),
            )
        };
        let written = stamp();
        assert_eq!(collect_nothing(&fx), shown);
        assert_eq!(stamp(), written);
    } // 걸러 낼 것이 없으면 다시 쓰지 않는다

    #[test]
    fn with_the_device_option_off_nothing_of_a_device_is_dropped() {
        let fx = fixture();
        assert!(fx.cfg.devices.is_empty());
        let day1 = now() - chrono::Duration::days(1);
        for (file, device, name) in [
            (ReportFile::Personal, "demo-mac", "node"),
            (ReportFile::Local, "demo-mini", "git"),
        ] {
            let mut report = empty_fresh(file, day1);
            report.devices = vec![DeviceSection::read(
                device,
                day1,
                None,
                vec![ProgramVersion::new(name, ProgramStatus::Major)],
            )];
            report
                .findings
                .push(program_result(file, device, name, day1));
            write_report(&fx.data, &report).unwrap();
        }
        let personal_before = read_report(&fx.data, ReportFile::Personal)
            .unwrap()
            .unwrap();
        let local_before = report_text(&fx, ReportFile::Local);
        // offline()은 장비를 읽지 않습니다(device: false).
        let out = run_when_free_with(&fx, &offline(), now()).unwrap();
        // 개인 보고서는 프로젝트 demo를 점검해 다시 쓰지만, 등록돼 있지 않은 장비의 구역과 결과도 그대로이고 표시도 없습니다.
        assert_eq!(project_names(&out.personal), ["demo"]);
        assert_eq!(out.personal.generated_at, now());
        assert_eq!(out.personal.devices, personal_before.devices);
        assert_eq!(
            program_ids(&out.personal),
            ["program.outdated:demo-mac/node"]
        );
        let programs: Vec<&Finding> = out
            .personal
            .findings
            .iter()
            .filter(|f| f.menu == Menu::Program)
            .collect();
        assert!(
            programs.iter().all(|f| f.evidence.is_empty()),
            "{programs:?}"
        );
        // 회사 보고서는 새로 모은 것이 없어 글자 하나 달라지지 않습니다.
        assert_eq!(report_text(&fx, ReportFile::Local), local_before);
    }

    #[test]
    fn purge_device_strips_both_reports_and_skips_a_report_in_the_wrong_file() {
        let fx = fixture();
        for file in [ReportFile::Personal, ReportFile::Local] {
            let seeded = with_old_device_results(empty_fresh(file, now()), now());
            write_report(&fx.data, &seeded).unwrap();
        }
        purge_device(&fx.data, "old-mac").unwrap();
        for file in [ReportFile::Personal, ReportFile::Local] {
            let report = read_report(&fx.data, file).unwrap().unwrap();
            assert!(report.devices.is_empty(), "{file:?}");
            assert!(
                report.findings.iter().all(|f| f.menu != Menu::Program),
                "{file:?}"
            );
        }

        // personal.json 자리에 local 보고서가 들어 있으면 그 파일은 건드리지 않습니다. (purge_project와 같은 막이)
        let seeded = with_old_device_results(empty_fresh(ReportFile::Local, now()), now());
        write_report(&fx.data, &seeded).unwrap();
        let reports = fx.data.join("reports");
        std::fs::copy(reports.join("local.json"), reports.join("personal.json")).unwrap();
        let personal_before = report_text(&fx, ReportFile::Personal);
        purge_device(&fx.data, "old-mac").unwrap();
        assert_eq!(report_text(&fx, ReportFile::Personal), personal_before);
        // 제자리의 local.json에서는 지웁니다.
        let local = read_report(&fx.data, ReportFile::Local).unwrap().unwrap();
        assert!(local.devices.is_empty());
        // 보고서가 없어도 됩니다.
        purge_device(&fx.home.join("no-data"), "old-mac").unwrap();
    }

    #[test]
    fn purging_a_device_leaves_the_other_devices_sections() {
        let fx = fixture();
        for file in [ReportFile::Personal, ReportFile::Local] {
            let mut report = empty_fresh(file, now());
            report.devices = vec![
                DeviceSection::read(
                    "demo-mac",
                    now(),
                    None,
                    vec![ProgramVersion::new("node", ProgramStatus::Major)],
                ),
                DeviceSection::read(
                    "demo-mini",
                    now(),
                    None,
                    vec![ProgramVersion::new("git", ProgramStatus::Major)],
                ),
            ];
            report.plugins = vec![PluginStatus {
                device: "demo-mac".into(),
                ..PluginStatus::empty("demo", ItemKind::Tool, file.scope())
            }];
            report.findings = plugin_findings(&report.plugins, now());
            report
                .findings
                .push(program_result(file, "demo-mac", "node", now()));
            report
                .findings
                .push(program_result(file, "demo-mini", "git", now()));
            write_report(&fx.data, &report).unwrap();
        }

        // demo-mac을 지우면 두 보고서에서 그 장비의 것이 모두 빠지고 demo-mini의 것은 남습니다.
        purge_device(&fx.data, "demo-mac").unwrap();
        let personal = read_report(&fx.data, ReportFile::Personal)
            .unwrap()
            .unwrap();
        let local = read_report(&fx.data, ReportFile::Local).unwrap().unwrap();
        for report in [&personal, &local] {
            assert_eq!(
                (section_names(report), program_ids(report)),
                (vec!["demo-mini"], vec!["program.outdated:demo-mini/git"])
            );
            assert!(report.plugins.is_empty() && plugin_ids(report).is_empty());
            assert_eq!(report.generated_at, now());
        }
    }

    // 회사 프로젝트 svc(~/work/svc)를 만들어 등록합니다: composer.json(laravel → packagist), package-lock.json(lodash → osv)
    // 개인 프로젝트 demo와 이름이 겹치지 않습니다.
    fn add_company_project(fx: &mut Fixture) {
        let svc = fx.home.join("work/svc");
        std::fs::create_dir_all(&svc).unwrap();
        std::fs::write(
            svc.join("composer.json"),
            r#"{"require":{"php":"^8.1","laravel/framework":"^10.0"}}"#,
        )
        .unwrap();
        std::fs::write(
            svc.join("package-lock.json"),
            r#"{"lockfileVersion":3,"packages":{"":{},"node_modules/lodash":{"version":"4.17.20",
                "resolved":"https://registry.npmjs.org/lodash/-/lodash-4.17.20.tgz"}}}"#,
        )
        .unwrap();
        fx.cfg
            .projects
            .push(project("svc", "~/work/svc", Scope::Company));
    }

    #[test]
    fn lookups_and_lookup_failures_stay_in_the_scope_that_used_them() {
        let mut fx = fixture();
        // 개인 프로젝트 demo: .nvmrc(endoflife)와 package.json(react → npm). 패키지 lock은 없습니다.
        std::fs::write(
            fx.home.join("code/demo/package.json"),
            r#"{"dependencies":{"react":"19.0.0"}}"#,
        )
        .unwrap();
        add_company_project(&mut fx);

        let mut server = mockito::Server::new();
        // 개인만 쓰는 endoflife는 실패, npm은 정상입니다.
        server
            .mock("GET", "/api/nodejs.json")
            .with_status(500)
            .create();
        server
            .mock("GET", "/react/latest")
            .with_body(r#"{"version":"19.0.0"}"#)
            .create();
        // 회사만 쓰는 osv는 취약점(CVE)을 돌려주고, kev·epss·packagist는 실패합니다.
        server
            .mock("POST", "/v1/querybatch")
            .with_body(r#"{"results":[{"vulns":[{"id":"GHSA-test-1"}]}]}"#)
            .create();
        server
            .mock("GET", "/v1/vulns/GHSA-test-1")
            .with_body(
                r#"{"id":"GHSA-test-1","aliases":["CVE-2099-0001"],"database_specific":{"severity":"HIGH"},
                    "affected":[{"package":{"ecosystem":"npm","name":"lodash"},
                      "ranges":[{"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"4.17.21"}]}]}]}"#,
            )
            .create();
        server.mock("GET", "/kev.json").with_status(500).create();
        server
            .mock("GET", "/epss")
            .match_query(mockito::Matcher::Any)
            .with_status(500)
            .create();
        server
            .mock("GET", "/p2/laravel/framework.json")
            .with_status(500)
            .create();
        fx.cfg.sources = crate::config::Sources {
            kev: format!("{}/kev.json", server.url()),
            epss: format!("{}/epss", server.url()),
            ..sources_at(&server.url())
        };
        let opts = CheckOptions {
            device: false,
            ..CheckOptions::new()
        };
        let out = run_check(&fx.cfg, &fx.data, &fx.home, &opts, now()).unwrap();

        let sources = |r: &Report| {
            r.lookups
                .iter()
                .map(|l| l.source.clone())
                .collect::<Vec<_>>()
        };
        let failed = |r: &Report| {
            r.findings
                .iter()
                .filter(|f| f.id.starts_with("lookup.failed:"))
                .map(|f| f.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(sources(&out.personal), vec!["endoflife", "npm"]);
        assert_eq!(sources(&out.local), vec!["osv", "kev", "epss", "packagist"]);
        assert_eq!(failed(&out.personal), vec!["lookup.failed:endoflife"]);
        assert_eq!(
            failed(&out.local),
            vec![
                "lookup.failed:epss",
                "lookup.failed:kev",
                "lookup.failed:packagist"
            ]
        );
        // 회사 일에만 쓴 출처 이름은 개인 보고서 어디에도 없습니다.
        let personal = serde_json::to_string(&out.personal).unwrap();
        for word in ["osv", "kev", "epss", "packagist", "laravel", "lodash"] {
            assert!(!personal.contains(word), "{word}: {personal}");
        }
        // 파일에 쓴 보고서도 같습니다.
        assert_eq!(
            read_report(&fx.data, ReportFile::Personal).unwrap(),
            Some(out.personal)
        );
    }

    // 폴더를 적은 도구 항목입니다. 폴더는 만들지 않습니다.
    fn tool_item(name: &str, path: &str, scope: Scope) -> ItemConfig {
        let mut item = ItemConfig::new(ItemKind::Tool, name);
        item.path = Some(path.to_string());
        item.scope = Some(scope);
        item
    }

    // ~/tools/<이름>에 커밋 하나가 있는 git 저장소를 만들고 그 폴더를 도구로 등록합니다. 이 장비가 없으면 넣습니다(ensure_this_device).
    fn add_tool_repo(fx: &mut Fixture, name: &str, scope: Scope) -> PathBuf {
        let dir = fx.home.join("tools").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        git_cmd(&dir, &["init", "-q"]);
        commit_file(&dir, "a.txt", "1");
        ensure_this_device(fx);
        fx.cfg
            .items
            .push(tool_item(name, &format!("~/tools/{name}"), scope));
        dir
    }

    // add_tool_repo와 같고, 임시 폴더의 bare 저장소(<temp>/remotes/<이름>.git)를 origin으로 달아 올려 둡니다.
    // 진짜 호스트에는 닿지 않습니다. (도구 폴더, bare 저장소)를 돌려줍니다.
    fn add_tool_with_origin(fx: &mut Fixture, name: &str, scope: Scope) -> (PathBuf, PathBuf) {
        let dir = add_tool_repo(fx, name, scope);
        let bare = fx
            .home
            .with_file_name("remotes")
            .join(format!("{name}.git"));
        std::fs::create_dir_all(&bare).unwrap();
        git_cmd(&bare, &["init", "-q", "--bare"]);
        git_cmd(&dir, &["remote", "add", "origin", bare.to_str().unwrap()]);
        git_cmd(&dir, &["push", "-q", "-u", "origin", "main"]);
        (dir, bare)
    }

    // 원격이 있는 마켓플레이스를 등록합니다. 임시 폴더의 bare 저장소에 커밋 하나를 올리고 가짜 Claude 폴더의 마켓플레이스로 복제합니다. (진짜 호스트에는 닿지 않습니다)
    fn add_market_with_origin(fx: &mut Fixture, name: &str, scope: Scope) {
        // 임시 폴더의 bare 저장소에 커밋 하나를 올리고, 가짜 Claude 폴더의 마켓플레이스로 복제합니다. (진짜 호스트에는 닿지 않습니다)
        let remotes = fx.home.with_file_name("remotes");
        let bare = remotes.join(format!("{name}.git"));
        std::fs::create_dir_all(&bare).unwrap();
        git_cmd(&bare, &["init", "-q", "--bare"]);
        let seed = remotes.join("seed");
        std::fs::create_dir_all(&seed).unwrap();
        git_cmd(&seed, &["init", "-q"]);
        commit_file(&seed, "a.txt", "1");
        git_cmd(&seed, &["push", "-q", bare.to_str().unwrap(), "main"]);
        let marketplaces = fx.home.join(".claude/plugins/marketplaces");
        std::fs::create_dir_all(&marketplaces).unwrap();
        git_cmd(
            &marketplaces,
            &["clone", "-q", bare.to_str().unwrap(), name],
        );
        add_item(fx, ItemKind::Marketplace, name, scope);
    }

    // 설치 기록에 뒤처진 스킬 하나를 쓰고, 그 조회(GET)를 꼭 한 번 받는 가짜 조회를 겁니다. 조회 주소는 가짜 서버로 돌리고 스킬을 회사 구분으로 등록합니다.
    fn add_behind_skill(fx: &mut Fixture, server: &mut mockito::ServerGuard) -> mockito::Mock {
        // 설치 기록에 스킬이 하나 있고, 원본 저장소의 폴더 해시는 기록과 다릅니다.
        let lock = fx.home.join(".agents/.skill-lock.json");
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(
            lock,
            r#"{"skills":{"demo-skill":{"source":"demo/demo-skills","sourceType":"github",
            "skillPath":"skills/demo-skill/SKILL.md","skillFolderHash":"0123456789abcdef0123456789abcdef01234567"}}}"#,
        )
        .unwrap();
        let asked = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(format!(
                r#"{{"sha":"{}","tree":[{{"path":"skills/demo-skill","type":"tree","sha":"fedcba9876543210fedcba9876543210fedcba98"}}]}}"#,
                "a".repeat(40)
            ))
            .expect(1)
            .create();
        fx.cfg.sources = sources_at(&server.url());
        add_item(fx, ItemKind::Skill, "demo-skill", Scope::Company);
        asked
    }

    // 구분을 적은 항목 하나를 더합니다. 이 장비가 없으면 넣습니다(ensure_this_device).
    fn add_item(fx: &mut Fixture, kind: ItemKind, name: &str, scope: Scope) {
        let mut item = ItemConfig::new(kind, name);
        item.scope = Some(scope);
        ensure_this_device(fx);
        fx.cfg.items.push(item);
    }

    // 가짜 Claude 폴더(임시 홈의 .claude)에 설치 기록을 씁니다.
    fn write_claude_record(fx: &Fixture, text: &str) {
        let file = fx.home.join(".claude/plugins/installed_plugins.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    // 보고서의 플러그인 줄을 가리킴(`<종류>/<이름>`)으로 봅니다.
    fn item_rows(report: &Report) -> Vec<String> {
        report
            .plugins
            .iter()
            .map(|p| item_ref(p.kind, &p.name))
            .collect()
    }

    // 보고서의 플러그인 결과 id입니다.
    fn plugin_ids(report: &Report) -> Vec<&str> {
        report
            .findings
            .iter()
            .filter(|f| f.menu == Menu::Plugin)
            .map(|f| f.id.as_str())
            .collect()
    }

    #[test]
    fn checks_only_registered_items() {
        let mut fx = fixture();
        // 가짜 Claude 폴더에 플러그인 둘이 깔려 있고, 도구 폴더가 하나 있습니다.
        write_claude_record(
            &fx,
            r#"{"plugins": {"a@demo-market": [{"version": "1.0.0"}], "b@demo-market": [{"version": "1.0.0"}]}}"#,
        );
        add_tool_repo(&mut fx, "demo-tools", Scope::Personal);
        add_item(
            &mut fx,
            ItemKind::ClaudePlugin,
            "a@demo-market",
            Scope::Company,
        );
        let out = run_when_free(&fx).unwrap();
        // 두 보고서의 줄을 합치면 등록한 둘뿐입니다.
        let mut rows = item_rows(&out.personal);
        rows.extend(item_rows(&out.local));
        assert_eq!(rows, ["tool/demo-tools", "claude-plugin/a@demo-market"]);
        assert!(out.personal.plugins.iter().all(|p| p.found));
        assert!(out.local.plugins.iter().all(|p| p.found));
        // 등록하지 않은 플러그인은 어느 보고서에도 없습니다.
        for file in [ReportFile::Personal, ReportFile::Local] {
            assert!(
                !report_text(&fx, file).contains("b@demo-market"),
                "{file:?}"
            );
        }
    }

    // 등록한 Claude 항목과 스킬이 하나도 없으면(4단계에서 올라온 설정이 이 상태입니다), 읽을 수 있는 설치 기록에
    // 플러그인과 스킬이 있어도 줄도 결과도 없습니다. 기록에 적힌 이름은 점검 결과와 두 보고서 어디에도 없습니다.
    #[test]
    fn records_without_registered_items_put_nothing_in_the_outcome() {
        let mut fx = fixture();
        // 가짜 Claude 폴더에 플러그인 둘이 깔려 있고, 그 마켓플레이스는 더 새 버전을 적은 목록이 있는 git 저장소입니다.
        // (줄이 생긴다면 뒤처짐 결과도 함께 생기는 상태입니다)
        write_claude_record(
            &fx,
            r#"{"plugins": {"a@demo-market": [{"version": "1.0.0"}], "b@demo-market": [{"version": "1.0.0"}]}}"#,
        );
        let market = fx.home.join(".claude/plugins/marketplaces/demo-market");
        std::fs::create_dir_all(market.join(".claude-plugin")).unwrap();
        std::fs::write(
            market.join(".claude-plugin/marketplace.json"),
            r#"{"name": "demo-market", "plugins": [{"name": "a", "version": "2.0.0"}, {"name": "b", "version": "2.0.0"}]}"#,
        )
        .unwrap();
        git_cmd(&market, &["init", "-q"]);
        commit_file(&market, "one.txt", "1");
        // 스킬 설치 기록에도 스킬이 하나 있습니다.
        let lock = fx.home.join(".agents/.skill-lock.json");
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(
            lock,
            r#"{"skills":{"demo-skill":{"source":"demo/demo-skills","sourceType":"github",
            "skillPath":"skills/demo-skill/SKILL.md","skillFolderHash":"0123456789abcdef0123456789abcdef01234567"}}}"#,
        )
        .unwrap();
        // 등록한 항목은 도구 하나뿐입니다.
        add_tool_repo(&mut fx, "demo-tools", Scope::Personal);

        let out = run_when_free(&fx).unwrap();
        let mut rows = item_rows(&out.personal);
        rows.extend(item_rows(&out.local));
        assert_eq!(rows, ["tool/demo-tools"]);
        for report in [&out.personal, &out.local] {
            assert!(plugin_ids(report).is_empty(), "{:?}", plugin_ids(report));
        }
        let outcome = format!("{out:?}");
        for name in [
            "a@demo-market",
            "b@demo-market",
            "demo-market",
            "demo-skill",
        ] {
            assert!(!outcome.contains(name), "{name}: {outcome}");
            for file in [ReportFile::Personal, ReportFile::Local] {
                assert!(!report_text(&fx, file).contains(name), "{name} {file:?}");
            }
        }
    }

    #[test]
    fn registered_skill_row_and_finding() {
        let mut fx = fixture();
        fx.cfg.projects.clear();
        let mut server = mockito::Server::new();
        add_behind_skill(&mut fx, &mut server);
        // 종류 순(도구, 스킬)으로 놓이는지도 함께 봅니다.
        add_tool_repo(&mut fx, "demo-tools", Scope::Company);
        let opts = CheckOptions {
            device: false,
            ..CheckOptions::new()
        };
        let out = run_when_free_with(&fx, &opts, now()).unwrap();

        // 회사 보고서에 스킬 줄이 있고 개인 보고서에는 없습니다.
        assert_eq!(
            item_rows(&out.local),
            ["tool/demo-tools", "skill/demo-skill"]
        );
        let row = out
            .local
            .plugins
            .iter()
            .find(|p| p.kind == ItemKind::Skill)
            .unwrap();
        assert_eq!(row.upstream, crate::plugins::UpstreamState::Behind);
        assert_eq!(row.head.as_deref(), Some("0123456"));
        assert_eq!(row.latest.as_deref(), Some("fedcba9"));
        let finding = out
            .local
            .findings
            .iter()
            .find(|f| f.id == "plugin.behind:demo-mac/skill/demo-skill")
            .expect("뒤처짐 결과가 있어야 합니다");
        assert_eq!(
            finding.suggestion.as_deref(),
            Some("스킬 설치 도구로 업데이트하세요")
        );
        assert!(item_rows(&out.personal).is_empty());
        assert!(plugin_ids(&out.personal).is_empty());
        // github 조회 기록은 회사 보고서에만 있습니다.
        let sources = |r: &Report| {
            r.lookups
                .iter()
                .map(|l| l.source.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(sources(&out.local), ["github"]);
        assert!(sources(&out.personal).is_empty());
        // 파일에 쓴 개인 보고서에도 스킬 이름과 github 조회 기록이 없습니다.
        let text = report_text(&fx, ReportFile::Personal);
        assert!(!text.contains("demo-skill"), "{text}");
        assert!(!text.contains(r#""source":"github""#), "{text}");
    }

    #[test]
    fn item_rows_go_to_the_report_of_their_scope() {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Company);
        // 둘 다 폴더가 없어 찾을 수 없음 결과가 하나씩 생깁니다.
        fx.cfg.items.push(tool_item(
            "corp-tools",
            "~/tools/corp-tools",
            Scope::Company,
        ));
        fx.cfg.items.push(tool_item(
            "demo-tools",
            "~/tools/demo-tools",
            Scope::Personal,
        ));
        let day1 = now() - chrono::Duration::days(1);
        let out = run_when_free_with(&fx, &offline(), day1).unwrap();
        assert_eq!(item_rows(&out.local), ["tool/corp-tools"]);
        assert_eq!(item_rows(&out.personal), ["tool/demo-tools"]);
        assert_eq!(
            plugin_ids(&out.local),
            ["plugin.missing:demo-mac/tool/corp-tools"]
        );
        assert_eq!(
            plugin_ids(&out.personal),
            ["plugin.missing:demo-mac/tool/demo-tools"]
        );
        // 회사 도구의 이름은 개인 보고서 어디에도 없습니다. (반대도 같습니다)
        assert!(!report_text(&fx, ReportFile::Personal).contains("corp-tools"));
        assert!(!report_text(&fx, ReportFile::Local).contains("demo-tools"));

        // 구분을 지우면(적지 않으면) 회사입니다. 개인 보고서에서 그 줄과 결과가 빠집니다.
        fx.cfg.items[1].scope = None;
        let out = run_when_free(&fx).unwrap();
        assert_eq!(
            item_rows(&out.local),
            ["tool/corp-tools", "tool/demo-tools"]
        );
        assert!(out.personal.plugins.is_empty());
        assert!(plugin_ids(&out.personal).is_empty());
        assert!(!report_text(&fx, ReportFile::Personal).contains("demo-tools"));
    }

    // 줄의 장비(device)는 이 장비 이름이고, 회사 장비의 개인 도구 줄에도 붙습니다. 결과의 host와 결과 이름의 장비도 그 이름입니다.
    // 결과는 장비를 찍은 뒤의 줄로 만들어야 합니다. 찍기 전의 줄(장비가 빈 글)로 만들면 host와 결과 이름이 어긋납니다.
    #[test]
    fn plugin_rows_carry_the_device() {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Company);
        // 둘 다 폴더가 없어 찾을 수 없음 결과가 하나씩 생깁니다.
        fx.cfg.items.push(tool_item(
            "demo-tools",
            "~/tools/demo-tools",
            Scope::Personal,
        ));
        fx.cfg.items.push(tool_item(
            "corp-tools",
            "~/tools/corp-tools",
            Scope::Company,
        ));
        let out = run_when_free_with(&fx, &offline(), now()).unwrap();
        for report in [&out.personal, &out.local] {
            let devices: Vec<&str> = report.plugins.iter().map(|p| p.device.as_str()).collect();
            assert_eq!(devices, ["demo-mac"], "{:?}", report.file);
            let hosts: Vec<Option<&str>> = report
                .findings
                .iter()
                .filter(|f| f.menu == Menu::Plugin)
                .map(|f| f.host.as_deref())
                .collect();
            assert_eq!(hosts, [Some("demo-mac")], "{:?}", report.file);
        }
        assert_eq!(
            plugin_ids(&out.personal),
            ["plugin.missing:demo-mac/tool/demo-tools"]
        );
        assert_eq!(
            plugin_ids(&out.local),
            ["plugin.missing:demo-mac/tool/corp-tools"]
        );
        // 파일에 쓴 줄에도 장비 이름이 있습니다.
        let written: serde_json::Value =
            serde_json::from_str(&report_text(&fx, ReportFile::Personal)).unwrap();
        assert_eq!(written["plugins"][0]["device"], "demo-mac");
    }

    #[test]
    fn rows_are_ordered_by_kind_then_name() {
        let mut fx = fixture();
        add_item(&mut fx, ItemKind::Marketplace, "b-market", Scope::Personal);
        fx.cfg
            .items
            .push(tool_item("z-tools", "~/tools/z-tools", Scope::Personal));
        add_item(
            &mut fx,
            ItemKind::ClaudePlugin,
            "b@b-market",
            Scope::Personal,
        );
        fx.cfg
            .items
            .push(tool_item("a-tools", "~/tools/a-tools", Scope::Personal));
        add_item(
            &mut fx,
            ItemKind::ClaudePlugin,
            "a@b-market",
            Scope::Personal,
        );
        add_item(&mut fx, ItemKind::Marketplace, "a-market", Scope::Personal);
        let out = run_when_free(&fx).unwrap();
        let expected = [
            "tool/a-tools",
            "tool/z-tools",
            "claude-plugin/a@b-market",
            "claude-plugin/b@b-market",
            "marketplace/a-market",
            "marketplace/b-market",
        ];
        assert_eq!(item_rows(&out.personal), expected);
        let written = read_report(&fx.data, ReportFile::Personal)
            .unwrap()
            .unwrap();
        assert_eq!(item_rows(&written), expected);
    }

    #[test]
    fn disabling_claude_removes_previous_claude_rows() {
        let mut fx = fixture();
        add_company_project(&mut fx);
        // 기록을 읽었는데 없는 개인 Claude 플러그인이라 찾을 수 없음 결과가 생깁니다. 회사 도구도 하나 있습니다.
        write_claude_record(&fx, r#"{"plugins": {}}"#);
        add_item(
            &mut fx,
            ItemKind::ClaudePlugin,
            "demo@demo-market",
            Scope::Personal,
        );
        add_tool_repo(&mut fx, "corp-tools", Scope::Company);
        let day1 = now() - chrono::Duration::days(1);
        let first = run_when_free_with(&fx, &offline(), day1).unwrap();
        assert_eq!(
            item_rows(&first.personal),
            ["claude-plugin/demo@demo-market"]
        );
        assert_eq!(
            plugin_ids(&first.personal),
            ["plugin.missing:demo-mac/claude-plugin/demo@demo-market"]
        );

        // Claude 점검을 끄고 회사 프로젝트만 점검합니다. 개인 범위에서 새로 모은 것이 없어도 지난 줄과 결과가 빠집니다.
        fx.cfg.claude.enabled = false;
        let out = run_when_free_with(&fx, &only(&["svc"]), now()).unwrap();
        assert!(out.personal.plugins.is_empty());
        assert!(plugin_ids(&out.personal).is_empty());
        let written = read_report(&fx.data, ReportFile::Personal)
            .unwrap()
            .unwrap();
        assert_eq!(written, out.personal);
        assert!(!report_text(&fx, ReportFile::Personal).contains("demo@demo-market"));
        // 개인 프로젝트의 줄과 회사 도구의 줄은 그대로입니다.
        assert_eq!(project_names(&out.personal), vec!["demo"]);
        assert_eq!(item_rows(&out.local), ["tool/corp-tools"]);
    }

    // 원격 비교(ls-remote)도 점검의 시간 제한을 따릅니다. 시한이 지났으면 접속하지 않고 "확인 안 함"이며,
    // 건너뛰었다는 경고는 점검마다 한 번입니다. 시한 안이면 둘 다 견줍니다.
    #[test]
    fn remote_comparisons_respect_the_check_deadline() {
        let mut fx = fixture();
        fx.cfg.projects.clear();
        add_tool_with_origin(&mut fx, "demo-a", Scope::Personal);
        add_tool_with_origin(&mut fx, "demo-b", Scope::Personal);
        let upstreams = |out: &CheckOutcome| {
            out.personal
                .plugins
                .iter()
                .map(|p| (p.name.clone(), p.upstream))
                .collect::<Vec<_>>()
        };
        let skipped = "경고: 시간 제한으로 남은 도구·마켓플레이스의 원격 확인을 건너뜁니다";

        let late = CheckOptions {
            deadline: Duration::ZERO,
            device: false,
            ..CheckOptions::new()
        };
        let out = run_when_free_with(&fx, &late, now()).unwrap();
        use crate::plugins::UpstreamState::{NotChecked, UpToDate};
        assert_eq!(
            upstreams(&out),
            [
                ("demo-a".to_string(), NotChecked),
                ("demo-b".to_string(), NotChecked)
            ]
        );
        assert_eq!(
            out.warnings.iter().filter(|w| *w == skipped).count(),
            1,
            "{:?}",
            out.warnings
        );

        let in_time = CheckOptions {
            device: false,
            ..CheckOptions::new()
        };
        let out = run_when_free_with(&fx, &in_time, now()).unwrap();
        assert_eq!(
            upstreams(&out),
            [
                ("demo-a".to_string(), UpToDate),
                ("demo-b".to_string(), UpToDate)
            ]
        );
        assert!(
            !out.warnings.iter().any(|w| w == skipped),
            "{:?}",
            out.warnings
        );
    }

    // 마켓플레이스만 등록한 점검도 같은 시한을 따릅니다. 시한이 지났으면 그 원격에 접속하지 않고 "확인 안 함"이며
    // 건너뛰었다는 경고가 한 번 있습니다. 시한 안이면 견주고 경고가 없습니다.
    #[test]
    fn a_marketplace_comparison_respects_the_check_deadline() {
        let mut fx = fixture();
        fx.cfg.projects.clear();
        add_market_with_origin(&mut fx, "demo-market", Scope::Personal);
        let rows = |out: &CheckOutcome| {
            out.personal
                .plugins
                .iter()
                .map(|p| (item_ref(p.kind, &p.name), p.found, p.upstream))
                .collect::<Vec<_>>()
        };
        let skipped = "경고: 시간 제한으로 남은 도구·마켓플레이스의 원격 확인을 건너뜁니다";
        use crate::plugins::UpstreamState::{NotChecked, UpToDate};

        let late = CheckOptions {
            deadline: Duration::ZERO,
            device: false,
            ..CheckOptions::new()
        };
        let out = run_when_free_with(&fx, &late, now()).unwrap();
        assert_eq!(
            rows(&out),
            [("marketplace/demo-market".to_string(), true, NotChecked)]
        );
        assert_eq!(
            out.warnings.iter().filter(|w| *w == skipped).count(),
            1,
            "{:?}",
            out.warnings
        );

        let in_time = CheckOptions {
            device: false,
            ..CheckOptions::new()
        };
        let out = run_when_free_with(&fx, &in_time, now()).unwrap();
        assert_eq!(
            rows(&out),
            [("marketplace/demo-market".to_string(), true, UpToDate)]
        );
        assert!(
            !out.warnings.iter().any(|w| w == skipped),
            "{:?}",
            out.warnings
        );
    }

    // 원격이 있는 도구 demo-a와 마켓플레이스 demo-market을 등록한 점검의 (줄의 (이름, upstream), 경고)입니다.
    fn remote_rows(
        opts: CheckOptions,
    ) -> (Vec<(String, crate::plugins::UpstreamState)>, Vec<String>) {
        let mut fx = fixture();
        fx.cfg.projects.clear();
        add_tool_with_origin(&mut fx, "demo-a", Scope::Personal);
        add_market_with_origin(&mut fx, "demo-market", Scope::Personal);
        let out = run_when_free_with(
            &fx,
            &CheckOptions {
                device: false,
                ..opts
            },
            now(),
        )
        .unwrap();
        (
            out.personal
                .plugins
                .iter()
                .map(|p| (p.name.clone(), p.upstream))
                .collect(),
            out.warnings,
        )
    }

    // 시한으로 건너뛰었다는 경고의 수입니다.
    fn skipped(warnings: &[String]) -> usize {
        warnings
            .iter()
            .filter(|w| *w == REMOTE_DEADLINE_SKIPPED)
            .count()
    }

    #[test]
    fn unattended_options_use_180_seconds_and_close_the_gate_and_the_others_do_not() {
        let quiet = CheckOptions::unattended();
        assert_eq!(
            (UNATTENDED_DEADLINE, quiet.deadline, quiet.compare_remotes),
            (Duration::from_secs(180), Duration::from_secs(180), false)
        );
        // 그 밖은 new()와 같다.
        assert_eq!(
            (
                quiet.offline,
                quiet.device,
                quiet.projects.len(),
                quiet.claude_config_env.is_none()
                    && quiet.user.is_none()
                    && quiet.user_shell.is_none()
                    && quiet.ssh_config.is_none()
            ),
            (false, true, 0, true)
        );
        for other in [CheckOptions::new(), CheckOptions::default()] {
            assert_eq!(
                (other.deadline, other.compare_remotes),
                (Duration::from_secs(600), true)
            );
        }
    }

    #[test]
    fn a_check_without_remote_compare_leaves_tool_and_marketplace_rows_not_checked() {
        use crate::plugins::UpstreamState::NotChecked;
        let (rows, _) = remote_rows(CheckOptions::unattended());
        assert_eq!(
            rows,
            [
                ("demo-a".to_string(), NotChecked),
                ("demo-market".to_string(), NotChecked)
            ]
        );
        // 오프라인 점검과 같은 값이다.
        assert_eq!(rows, remote_rows(offline()).0);
    }

    #[test]
    fn a_check_without_remote_compare_adds_no_deadline_warning() {
        // 시한이 이미 지났어도 문이 닫혀 있으면 건너뛴 것으로 적지 않는다.
        for deadline in [UNATTENDED_DEADLINE, Duration::ZERO] {
            let (_, warnings) = remote_rows(CheckOptions {
                deadline,
                ..CheckOptions::unattended()
            });
            assert_eq!(skipped(&warnings), 0, "{warnings:?}");
        }
    }

    #[test]
    fn a_check_without_remote_compare_still_looks_up_skills() {
        use crate::plugins::UpstreamState::{Behind, NotChecked};
        let mut fx = fixture();
        fx.cfg.projects.clear();
        let mut server = mockito::Server::new();
        let asked = add_behind_skill(&mut fx, &mut server);
        add_tool_with_origin(&mut fx, "demo-a", Scope::Company);
        let out = run_when_free_with(
            &fx,
            &CheckOptions {
                device: false,
                ..CheckOptions::unattended()
            },
            now(),
        )
        .unwrap();
        // 가짜 조회가 꼭 한 번 불렸다. 도구의 줄은 견주지 않음이고 스킬의 줄은 견준 값이다.
        asked.assert();
        assert_eq!(
            out.local
                .plugins
                .iter()
                .map(|p| (p.kind, p.upstream))
                .collect::<Vec<_>>(),
            [(ItemKind::Tool, NotChecked), (ItemKind::Skill, Behind)]
        );
    }

    #[test]
    fn the_user_check_still_compares() {
        use crate::plugins::UpstreamState::UpToDate;
        let (rows, warnings) = remote_rows(CheckOptions::new());
        assert_eq!(
            (rows, skipped(&warnings)),
            (
                vec![
                    ("demo-a".to_string(), UpToDate),
                    ("demo-market".to_string(), UpToDate)
                ],
                0
            )
        );
        // 거울: 사용자의 늦은 점검은 지금처럼 한 번 알린다.
        assert_eq!(
            skipped(
                &remote_rows(CheckOptions {
                    deadline: Duration::ZERO,
                    ..CheckOptions::new()
                })
                .1
            ),
            1
        );
    }

    #[test]
    fn only_the_agent_asks_for_the_unattended_options() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut folders, needle) = (vec![src.clone()], concat!("unattended", "("));
        // 시험 밖에서 compare_remotes라는 낱말이나 시한의 상수를 담은 줄(주석 줄은 뺀다)
        let mut written: Vec<(String, String)> = Vec::new();
        while let Some(folder) = folders.pop() {
            for path in std::fs::read_dir(&folder)
                .unwrap()
                .map(|entry| entry.unwrap().path())
            {
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let (rel, text) = (
                    path.strip_prefix(&src)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    std::fs::read_to_string(&path).unwrap_or_default(),
                );
                // 시험 밖(`mod tests {`의 앞)에서 그 함수를 부르는 줄은 src/agent 아래에만 있다.
                for line in text
                    .lines()
                    .take_while(|line| !line.contains("mod tests {"))
                    .filter(|line| line.contains(needle) && !line.contains("fn unattended("))
                {
                    assert!(rel.starts_with("agent/"), "{rel}: {line}");
                }
                written.extend(
                    text.lines()
                        .take_while(|line| !line.contains("mod tests {"))
                        .filter(|line| {
                            !line.trim_start().starts_with("//")
                                && (line.contains("compare_remotes")
                                    || line.contains("UNATTENDED_DEADLINE"))
                        })
                        .map(|line| (rel.clone(), line.trim().to_string())),
                );
            }
        }
        // 시험 밖에서 compare_remotes라는 낱말은 check.rs의 네 줄(칸, new의 true, unattended의 false, 그 칸을 읽는 한 곳)에만 있고,
        // 시한의 상수는 그 정의와 unattended에만 있다. 그래서 src 아래 어디서든 다른 곳에서 그 칸을 쓰거나 읽는 줄이 생기면 이 시험이 깨진다.
        written.sort();
        assert_eq!(
            written,
            [
                ("check.rs", "compare_remotes: false,"),
                ("check.rs", "compare_remotes: true,"),
                ("check.rs", "deadline: UNATTENDED_DEADLINE,"),
                (
                    "check.rs",
                    "let mut gate = RemoteGate::new(!options.offline && options.compare_remotes, net.deadline);"
                ),
                ("check.rs", "pub compare_remotes: bool,"),
                (
                    "check.rs",
                    "pub const UNATTENDED_DEADLINE: Duration = Duration::from_secs(180);"
                ),
            ]
            .map(|(rel, line)| (rel.to_string(), line.to_string()))
        );
    }

    // 도구 점검과 Claude 점검이 남긴 경고는 점검 결과의 경고에 들어갑니다.
    // 닿지 못하는 도구 폴더(위 폴더의 권한이 000)와 `.git`을 쓸 수 없는 마켓플레이스(빈 폴더)가 하나씩 있습니다.
    #[cfg(unix)]
    #[test]
    fn item_warnings_reach_the_check_outcome() {
        let mut fx = fixture();
        fx.cfg.projects.clear();
        let locked = fx.home.join("tools/locked");
        let folder = locked.join("demo-tools");
        std::fs::create_dir_all(&folder).unwrap();
        git_cmd(&folder, &["init", "-q"]);
        fx.cfg.items.push(tool_item(
            "demo-tools",
            "~/tools/locked/demo-tools",
            Scope::Personal,
        ));
        let market = fx.home.join(".claude/plugins/marketplaces/demo-market");
        std::fs::create_dir_all(market.join(".git")).unwrap();
        add_item(
            &mut fx,
            ItemKind::Marketplace,
            "demo-market",
            Scope::Company,
        );

        make_unreadable(&locked);
        // root는 권한과 상관없이 읽으므로 그때는 도구 쪽 경고를 보지 않습니다.
        let reachable = std::fs::read_dir(&locked).is_ok();
        let out = run_when_free(&fx);
        restore_readable(&locked);
        let out = out.unwrap();
        let count = |text: &str| out.warnings.iter().filter(|w| *w == text).count();
        assert_eq!(
            count(
                "경고: 마켓플레이스 demo-market의 폴더에서 git 저장소를 읽지 못해 확인하지 못했습니다"
            ),
            1,
            "{:?}",
            out.warnings
        );
        if !reachable {
            assert_eq!(
                count("경고: 도구 demo-tools의 폴더에 닿지 못해 확인하지 못했습니다"),
                1,
                "{:?}",
                out.warnings
            );
        }
        // 두 항목의 줄은 그대로 있습니다. (경고만 있고 줄이 사라지는 일이 없게)
        assert_eq!(item_rows(&out.personal), ["tool/demo-tools"]);
        assert_eq!(item_rows(&out.local), ["marketplace/demo-market"]);
    }

    // 이 장비가 없으면 장비가 정해지지 않은 항목은 어느 종류든 점검하지 않습니다. 줄도 결과도 없고 설치 기록도 열지 않으며, 경고는 그 수를 말합니다.
    #[test]
    fn items_are_not_checked_without_this_device() {
        let mut fx = fixture();
        for mut item in [
            tool_item("demo-tools", "~/tools/demo-tools", Scope::Personal),
            ItemConfig::new(ItemKind::ClaudePlugin, "demo@demo-market"),
            ItemConfig::new(ItemKind::Skill, "demo-skill"),
        ] {
            item.scope = Some(Scope::Personal);
            fx.cfg.items.push(item);
        }
        assert!(fx.cfg.this_device().is_none());
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        assert!(
            out.warnings.contains(&undecided_items_warning(3)),
            "{:?}",
            out.warnings
        );
        for report in [&out.personal, &out.local] {
            assert!(report.plugins.is_empty(), "{:?}", report.plugins);
            assert!(plugin_ids(report).is_empty());
        }
        assert!(
            !out.warnings.iter().any(|w| w.contains("설치 기록")),
            "{:?}",
            out.warnings
        );
    }

    // 다른 장비의 항목은 설정에 있어도 이 장비에서 점검하지 않습니다.
    #[test]
    fn items_of_another_device_are_read_but_not_checked() {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Personal);
        fx.cfg.devices.push(DeviceEntry {
            name: "demo-mini".into(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: None,
        });
        add_tool_repo(&mut fx, "demo-tools", Scope::Personal);
        for mut item in [
            tool_item("demo-other", "~/tools/demo-other", Scope::Personal),
            ItemConfig::new(ItemKind::ClaudePlugin, "demo-other@demo-market"),
            ItemConfig::new(ItemKind::Skill, "demo-other-skill"),
        ] {
            item.device = Some("demo-mini".into());
            item.scope = Some(Scope::Personal);
            fx.cfg.items.push(item);
        }
        // 다른 장비의 항목이 든 설정도 올바른 설정입니다. (읽을 때 거절하지 않습니다)
        fx.cfg.validate().unwrap();
        let out = run_when_free(&fx).unwrap();
        let rows: Vec<String> = item_rows(&out.personal)
            .into_iter()
            .chain(item_rows(&out.local))
            .collect();
        assert_eq!(rows, ["tool/demo-tools"]);
        assert!(!format!("{out:?}").contains("demo-other")); // 두 보고서와 경고 어디에도 없습니다.
        assert!(
            !out.warnings.iter().any(|w| w.contains("설치 기록")),
            "{:?}",
            out.warnings
        );
    }

    // 장비를 적지 않은 항목도, 이 장비 이름을 적은 항목도 전처럼 점검합니다.
    #[test]
    fn this_devices_items_are_checked_as_before() {
        let mut fx = fixture();
        with_this_device(&mut fx, Scope::Company);
        // 두 도구 모두 폴더가 없어 찾을 수 없음 줄과 그 결과가 하나씩 생깁니다.
        fx.cfg
            .items
            .push(tool_item("demo-a", "~/tools/demo-a", Scope::Personal));
        let mut named = tool_item("demo-b", "~/tools/demo-b", Scope::Personal);
        named.device = Some("demo-mac".into());
        fx.cfg.items.push(named);
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        assert_eq!(item_rows(&out.personal), ["tool/demo-a", "tool/demo-b"]);
        assert_eq!(plugin_ids(&out.personal).len(), 2);
        assert!(
            !out.warnings.iter().any(|w| w.contains("이 장비를 등록")),
            "{:?}",
            out.warnings
        );
    }

    // 경고는 장비가 정해지지 않은 항목만 세고, 다른 장비의 항목은 세지 않으며, 한 번 납니다.
    #[test]
    fn the_warning_counts_undecided_items() {
        let mut fx = fixture();
        fx.cfg.devices.push(DeviceEntry {
            name: "demo-mini".into(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: None,
        });
        fx.cfg
            .items
            .push(ItemConfig::new(ItemKind::Program, "demo-cli"));
        fx.cfg.items.push(tool_item(
            "demo-tools",
            "~/tools/demo-tools",
            Scope::Personal,
        ));
        let mut node = ItemConfig::new(ItemKind::Program, "node");
        node.device = Some("demo-mini".into());
        fx.cfg.items.push(node);
        assert!(fx.cfg.this_device().is_none());
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        let expected = undecided_items_warning(2);
        assert_eq!(
            out.warnings.iter().filter(|w| **w == expected).count(),
            1,
            "{:?}",
            out.warnings
        );
        assert!(out.personal.plugins.is_empty() && out.local.plugins.is_empty());
    }

    // 장비가 정해지지 않은 항목이 없으면 경고는 이 장비의 프로그램 점검을 건너뛴다고 말합니다.
    #[test]
    fn without_undecided_items_the_warning_names_this_devices_program_check() {
        let mut fx = fixture();
        fx.cfg.devices.push(DeviceEntry {
            name: "demo-mini".into(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: None,
        });
        let mut node = ItemConfig::new(ItemKind::Program, "node");
        node.device = Some("demo-mini".into());
        fx.cfg.items.push(node);
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        assert_eq!(
            out.warnings
                .iter()
                .filter(|w| *w == SKIPPED_PROGRAM_CHECK)
                .count(),
            1,
            "{:?}",
            out.warnings
        );
        assert!(
            !out.warnings
                .iter()
                .any(|w| w.contains("장비가 정해지지 않은")),
            "{:?}",
            out.warnings
        );
    }

    // 저장소의 상태입니다. (색인을 고쳐 쓰지 않는 exec::git으로 읽습니다)
    fn porcelain(dir: &Path) -> String {
        let out = exec::git(dir, &["status", "--porcelain"]).unwrap();
        assert!(out.ok, "{out:?}");
        out.stdout
    }

    // 파일을 같은 내용으로 다시 쓰고 수정 시각을 옛날(2020-01-01)로 옮깁니다. 내용은 그대로이고 stat만 달라집니다.
    // git의 색인은 파일마다 stat을 적어 두므로, 색인을 고쳐 쓰는 명령이 돌면 이 파일 때문에 .git/index가 바뀝니다.
    fn rewrite_with_another_mtime(path: &Path) {
        let body = std::fs::read(path).unwrap();
        std::fs::write(path, body).unwrap();
        let old = std::time::UNIX_EPOCH + Duration::from_secs(1_577_836_800);
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(old).unwrap();
    }

    // 점검은 등록한 폴더(도구, Claude 폴더의 마켓플레이스, 스킬 기록)에 아무것도 쓰지 않습니다. 원격과 견주는 온라인 점검도 같습니다.
    // 색인(.git/index)도 고쳐 쓰지 않습니다. 추적하는 파일의 내용은 그대로인데 stat만 달라진 저장소에서 봅니다.
    #[test]
    fn the_item_check_changes_nothing_in_the_registered_folders() {
        let mut fx = fixture();
        fx.cfg.projects.clear();
        // 손댄 파일과 새 파일이 있는 도구(원격은 임시 폴더의 bare 저장소)
        let (tool, bare) = add_tool_with_origin(&mut fx, "demo-tools", Scope::Personal);
        // 내용은 두고 수정 시각만 옮길 파일을 하나 더 커밋해 올립니다. (아래의 마켓플레이스도 이 커밋까지 복제합니다)
        commit_file(&tool, "same.txt", "same");
        git_cmd(&tool, &["push", "-q", "origin", "main"]);
        std::fs::write(tool.join("a.txt"), "changed").unwrap();
        std::fs::write(tool.join("new.txt"), "new").unwrap();
        // 가짜 Claude 폴더: 설치 기록과, 같은 bare 저장소를 복제한 마켓플레이스
        write_claude_record(
            &fx,
            r#"{"plugins": {"demo@demo-market": [{"version": "1.0.0"}]}}"#,
        );
        let marketplaces = fx.home.join(".claude/plugins/marketplaces");
        std::fs::create_dir_all(&marketplaces).unwrap();
        git_cmd(
            &marketplaces,
            &["clone", "-q", bare.to_str().unwrap(), "demo-market"],
        );
        let market = marketplaces.join("demo-market");
        // 가짜 스킬 기록과 설치된 스킬 폴더
        let agents = fx.home.join(".agents");
        std::fs::create_dir_all(agents.join("skills/demo-skill")).unwrap();
        std::fs::write(agents.join("skills/demo-skill/SKILL.md"), "# demo").unwrap();
        std::fs::write(
            agents.join(".skill-lock.json"),
            r#"{"skills":{"demo-skill":{"source":"demo/demo-skills","sourceType":"github",
            "skillPath":"skills/demo-skill/SKILL.md","skillFolderHash":"0123456789abcdef0123456789abcdef01234567"}}}"#,
        )
        .unwrap();
        add_item(
            &mut fx,
            ItemKind::Marketplace,
            "demo-market",
            Scope::Personal,
        );
        add_item(
            &mut fx,
            ItemKind::ClaudePlugin,
            "demo@demo-market",
            Scope::Personal,
        );
        add_item(&mut fx, ItemKind::Skill, "demo-skill", Scope::Personal);
        let mut server = mockito::Server::new();
        let tree = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(format!(
                r#"{{"sha":"{}","tree":[{{"path":"skills/demo-skill","type":"tree","sha":"fedcba9876543210fedcba9876543210fedcba98"}}]}}"#,
                "a".repeat(40)
            ))
            .expect(1)
            .create();
        fx.cfg.sources = sources_at(&server.url());

        let status_before = (porcelain(&tool), porcelain(&market));
        // 두 저장소에서 추적하는 파일 하나를 같은 내용으로 다시 쓰고 수정 시각을 옮깁니다. 내용은 같고 stat만 달라서,
        // 점검이 색인을 고쳐 쓰는 git 명령(잠금을 끄지 않은 status, update-index --refresh 등)을 부르면 .git/index가 바뀝니다.
        // 상태를 읽은 뒤에 합니다. 그래서 폴더를 앞뒤로 모으는 사이에 도는 git은 점검의 것뿐입니다.
        for repo in [&tool, &market] {
            rewrite_with_another_mtime(&repo.join("same.txt"));
        }
        let folders = [tool.clone(), fx.home.join(".claude"), agents];
        let files_before: Vec<_> = folders.iter().map(|dir| snapshot(dir)).collect();
        let opts = CheckOptions {
            device: false,
            ..CheckOptions::new()
        };
        let out = run_when_free_with(&fx, &opts, now()).unwrap();
        tree.assert();
        // 정말로 원격과 견주고 기록을 읽었습니다.
        use crate::plugins::UpstreamState::{Behind, UpToDate};
        let state = |kind: ItemKind| {
            let row = out
                .personal
                .plugins
                .iter()
                .find(|p| p.kind == kind)
                .unwrap();
            (row.found, row.upstream)
        };
        assert_eq!(state(ItemKind::Tool), (true, UpToDate));
        assert_eq!(state(ItemKind::Marketplace), (true, UpToDate));
        assert_eq!(state(ItemKind::Skill), (true, Behind));
        assert!(state(ItemKind::ClaudePlugin).0);
        assert_eq!(out.personal.plugins[0].dirty, 2);

        let files_after: Vec<_> = folders.iter().map(|dir| snapshot(dir)).collect();
        for (i, dir) in folders.iter().enumerate() {
            assert!(!files_before[i].is_empty(), "{}", dir.display());
            assert!(
                files_before[i] == files_after[i],
                "{} 아래가 바뀌었습니다",
                dir.display()
            );
        }
        assert_eq!((porcelain(&tool), porcelain(&market)), status_before);

        // 준비가 맞았는지도 봅니다: 색인을 고쳐 쓰는 명령이 돌면 두 저장소의 .git/index가 정말 바뀝니다.
        // (그래서 위의 앞뒤 비교는 점검이 그런 명령을 불렀다면 틀렸을 것입니다)
        for repo in [&tool, &market] {
            let index = repo.join(".git/index");
            let before = std::fs::read(&index).unwrap();
            git_cmd(repo, &["update-index", "-q", "--refresh"]);
            assert!(
                std::fs::read(&index).unwrap() != before,
                "{}의 색인이 그대로입니다",
                repo.display()
            );
        }
    }

    // 장비에 등록한 프로그램의 명령·읽는 곳과 도구의 폴더는 어느 보고서에도 들어가지 않습니다.
    // 프로그램 줄과 플러그인 줄의 칸은 정해진 것뿐입니다.
    // 프로그램 줄에는 장비가 답한 파일만 홈 폴더를 ~로 줄여 들어갑니다.
    #[test]
    fn reports_never_carry_a_command_a_source_or_a_folder() {
        let mut fx = fixture();
        fx.cfg.projects.clear();
        with_this_device(&mut fx, Scope::Company);
        let script = fake_program(&fx, "demo-cli", None);
        add_program(&mut fx, "demo-cli", Some(&script));
        fx.cfg.items[0].source = Some("github:demo/demo-secret-cli".to_string());
        // 개인 도구 demo-kit의 폴더는 이름과 다른 ~/work/demo-kit-folder입니다.
        let folder = fx.home.join("work/demo-kit-folder");
        std::fs::create_dir_all(&folder).unwrap();
        git_cmd(&folder, &["init", "-q"]);
        commit_file(&folder, "a.txt", "1");
        fx.cfg.items.push(tool_item(
            "demo-kit",
            "~/work/demo-kit-folder",
            Scope::Personal,
        ));
        let mut server = mockito::Server::new();
        let release = server
            .mock("GET", "/repos/demo/demo-secret-cli/releases/latest")
            .with_body(r#"{"tag_name":"v2.0.0"}"#)
            .expect(1)
            .create();
        fx.cfg.sources = sources_at(&server.url());
        let out = run_check(&fx.cfg, &fx.data, &fx.home, &CheckOptions::new(), now()).unwrap();
        release.assert();
        // 두 보고서에 그 줄들이 있습니다. (빈 보고서라 지나가는 일이 없게)
        assert_eq!(program_names(&out.local), vec!["demo-cli"]);
        assert_eq!(programs_of(&out.local)[0].latest.as_deref(), Some("2.0.0"));
        assert_eq!(item_rows(&out.personal), ["tool/demo-kit"]);

        let home = fx.home.to_str().unwrap().to_string();
        let banned = [
            script.as_str(),
            "github:",
            "demo-secret",
            "demo-kit-folder",
            "~/work",
            home.as_str(),
        ];
        for file in [ReportFile::Personal, ReportFile::Local] {
            let text = report_text(&fx, file);
            for word in banned {
                assert!(!text.contains(word), "{file:?} {word}: {text}");
            }
        }
        let row = &out.local.devices[0].programs[0];
        assert_eq!(
            (row.file.as_deref(), row.real.as_deref()),
            (Some("~/bin/demo-cli"), None)
        );

        let keys = |file: ReportFile, path: &str| {
            let value: serde_json::Value = serde_json::from_str(&report_text(&fx, file)).unwrap();
            let mut keys: Vec<String> = value
                .pointer(path)
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            keys.sort();
            keys
        };
        let sorted = |names: &[&str]| {
            let mut names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
            names.sort();
            names
        };
        assert_eq!(
            keys(ReportFile::Local, "/devices/0"),
            sorted(&[
                "name",
                "state",
                "reason",
                "triedAt",
                "checkedAt",
                "shellPath",
                "programs",
                "updateLog"
            ])
        );
        // 상태 폴더가 없는 홈이라 기록은 없음이고 목록이 빈다.
        let log = out.local.devices[0].update_log.as_ref().unwrap();
        assert_eq!(log.state, UpdateLogState::Absent);
        assert!(log.records.is_empty(), "{log:?}");
        assert_eq!(
            keys(ReportFile::Local, "/devices/0/programs/0"),
            sorted(&[
                "name",
                "status",
                "problem",
                "version",
                "latest",
                "readAt",
                "file",
                "real",
                "install",
                "others",
                "updatable"
            ])
        );
        // 진짜 글로 읽힌 줄이라 올릴 수 있는지의 칸이 있다. 칸에는 낱말만 있고 경로가 없다.
        let field = row.updatable.as_ref().unwrap();
        assert!(!field.ok, "{field:?}");
        assert_eq!(
            keys(ReportFile::Local, "/devices/0/programs/0/updatable"),
            sorted(&["ok", "why"])
        );
        assert_eq!(
            keys(ReportFile::Personal, "/plugins/0"),
            sorted(&[
                "name",
                "kind",
                "scope",
                "version",
                "head",
                "latest",
                "upstream",
                "dirty",
                "found",
                "marketplace",
                "device"
            ])
        );
    }

    // 읽는 곳을 물어도 답이 없을 때(오프라인, 404, 서버 오류)에도 프로그램의 읽는 곳은 어느 보고서에도 들어가지 않습니다.
    // 저장소 이름과 패키지 이름을 항목의 이름과 다르게 지어서, 보고서 어디에 나와도 잡힙니다.
    #[test]
    fn reports_never_carry_a_source_whose_lookup_yields_nothing() {
        let mut fx = fixture();
        fx.cfg.projects.clear();
        with_this_device(&mut fx, Scope::Company);
        let by_release = fake_program(&fx, "demo-gh-tool", None);
        add_program(&mut fx, "demo-gh-tool", Some(&by_release));
        fx.cfg.items[0].source = Some("github:demo-org/hidden-repo".to_string());
        let by_package = fake_program(&fx, "demo-npm-tool", None);
        add_program(&mut fx, "demo-npm-tool", Some(&by_package));
        fx.cfg.items[1].source = Some("npm:hidden-pkg".to_string());
        let banned = [
            "github:demo-org/hidden-repo",
            "npm:hidden-pkg",
            "demo-org",
            "hidden-repo",
            "hidden-pkg",
        ];

        // 한 번 점검한 뒤의 두 보고서에서 어긋난 점을 모읍니다. 프로그램 줄은 있고(버전은 읽혔고) 최신 칸은 비어 있어야 합니다.
        let problems_of = |label: &str, fx: &Fixture, out: &CheckOutcome| {
            let mut problems = Vec::new();
            let rows: Vec<(&str, Option<&str>, Option<&str>)> = programs_of(&out.local)
                .iter()
                .map(|p| (p.name.as_str(), p.version.as_deref(), p.latest.as_deref()))
                .collect();
            let expected = [
                ("demo-gh-tool", Some("1.2.3"), None),
                ("demo-npm-tool", Some("1.2.3"), None),
            ];
            if rows != expected {
                problems.push(format!("{label}: 프로그램 줄 {rows:?}"));
            }
            for file in [ReportFile::Personal, ReportFile::Local] {
                let text = report_text(fx, file);
                for word in banned {
                    if text.contains(word) {
                        problems.push(format!("{label}: {file:?} 보고서에 {word}"));
                    }
                }
            }
            problems
        };
        let mut problems = Vec::new();

        // 1) 오프라인: 묻지 않습니다.
        let out = run_when_free_with(&fx, &with_device(), now()).unwrap();
        problems.extend(problems_of("오프라인", &fx, &out));

        // 2) 온라인, 3) 온라인: 두 읽는 곳이 404로, 그다음에는 서버 오류로 답합니다. 둘 다 한 번씩 묻습니다.
        for (label, status) in [("404", 404), ("서버 오류", 500)] {
            let mut server = mockito::Server::new();
            let release = server
                .mock("GET", "/repos/demo-org/hidden-repo/releases/latest")
                .with_status(status)
                .expect(1)
                .create();
            let package = server
                .mock("GET", "/hidden-pkg/latest")
                .with_status(status)
                .expect(1)
                .create();
            fx.cfg.sources = sources_at(&server.url());
            let out = run_when_free_with(&fx, &CheckOptions::new(), now()).unwrap();
            release.assert();
            package.assert();
            problems.extend(problems_of(label, &fx, &out));
        }
        assert!(problems.is_empty(), "{problems:#?}");
    }

    // 프로그램 항목에 적은 읽는 곳(github)이 점검까지 이어집니다. 그 릴리스를 한 번 묻고, 최신과 뒤처짐 결과가 생기며,
    // 그 장비의 보고서 조회 기록에 github이 있습니다.
    #[test]
    fn a_program_source_written_on_the_item_reaches_the_check() {
        let mut fx = fixture();
        fx.cfg.projects.clear();
        with_this_device(&mut fx, Scope::Personal);
        let script = fake_program(&fx, "demo-cli", None);
        add_program(&mut fx, "demo-cli", Some(&script));
        fx.cfg.items[0].source = Some("github:demo/demo-cli".to_string());
        let mut server = mockito::Server::new();
        let release = server
            .mock("GET", "/repos/demo/demo-cli/releases/latest")
            .with_body(r#"{"tag_name":"v1.5.0"}"#)
            .expect(1)
            .create();
        fx.cfg.sources = sources_at(&server.url());
        let out = run_check(&fx.cfg, &fx.data, &fx.home, &CheckOptions::new(), now()).unwrap();
        release.assert();
        let personal = &out.personal;
        assert_eq!(program_names(personal), vec!["demo-cli"]);
        assert_eq!(programs_of(personal)[0].latest.as_deref(), Some("1.5.0"));
        assert!(
            personal
                .findings
                .iter()
                .any(|f| f.id == "program.outdated:demo-mac/demo-cli"),
            "{:?}",
            personal.findings
        );
        let sources: Vec<&str> = personal.lookups.iter().map(|l| l.source.as_str()).collect();
        assert_eq!(sources, ["github"]);
        assert!(out.local.lookups.is_empty());

        // 적은 읽는 곳은 결과를 만드는 규칙(program_findings)까지도 이어집니다. endoflife 제품을 적은 프로그램은
        // 그 제품의 cycle로 지원 종료 결과가 생깁니다. 코드가 아는 표에는 이 이름이 없어서, 규칙이 그 표만 받으면 결과가 없습니다.
        assert_eq!(
            ProgramSources::default().pick("demo-runtime", None),
            ProgramSource::Unknown
        );
        let runtime = fake_program(&fx, "demo-runtime", None);
        add_program(&mut fx, "demo-runtime", Some(&runtime));
        fx.cfg.items[1].source = Some("endoflife:demo-product".to_string());
        let cycles = server
            .mock("GET", "/api/demo-product.json")
            .with_body(r#"[{"cycle":"1.2","eol":"2026-04-30","latest":"1.2.9","lts":false}]"#)
            .expect(1)
            .create();
        let out = run_when_free_with(&fx, &CheckOptions::new(), now()).unwrap();
        cycles.assert();
        // 앞에서 받은 릴리스는 캐시에서 답하므로 다시 묻지 않습니다.
        release.assert();
        let personal = &out.personal;
        assert_eq!(program_names(personal), vec!["demo-cli", "demo-runtime"]);
        assert_eq!(programs_of(personal)[1].latest.as_deref(), Some("1.2.9"));
        assert!(
            personal
                .findings
                .iter()
                .any(|f| f.id == "program.eol:demo-mac/demo-runtime"),
            "{:?}",
            personal.findings
        );
    }

    #[test]
    fn purge_item_clears_both_reports() {
        let fx = fixture();
        // 이 장비(demo-mac)의 도구 줄입니다.
        let row = |name: &str, scope: Scope| {
            let mut row = PluginStatus::empty(name, ItemKind::Tool, scope);
            row.device = "demo-mac".to_string();
            row
        };
        // 두 보고서에 도구 demo와 demo-2의 줄과 결과를 심습니다.
        for file in [ReportFile::Personal, ReportFile::Local] {
            let mut report = empty_fresh(file, now());
            report.plugins = vec![row("demo", file.scope()), row("demo-2", file.scope())];
            report.findings = plugin_findings(&report.plugins, now());
            write_report(&fx.data, &report).unwrap();
        }
        purge_item(&fx.data, "demo-mac", ItemKind::Tool, "demo").unwrap();
        for file in [ReportFile::Personal, ReportFile::Local] {
            let report = read_report(&fx.data, file).unwrap().unwrap();
            assert_eq!(item_rows(&report), ["tool/demo-2"], "{file:?}");
            assert_eq!(plugin_ids(&report), ["plugin.missing:demo-mac/tool/demo-2"]);
            assert_eq!(report.generated_at, now());
        }
        // 보고서가 없어도 됩니다.
        purge_item(&fx.home.join("no-data"), "demo-mac", ItemKind::Tool, "demo").unwrap();
    }

    // 한쪽 보고서가 깨져 읽을 수 없어도 항목을 지울 수 있습니다. 읽을 수 있는 다른 쪽에서는 지우고,
    // 깨진 쪽은 건드리지 않습니다. (다음 점검이 새로 씁니다)
    #[test]
    fn a_damaged_report_does_not_block_purging_the_other() {
        let fx = fixture();
        // 이 장비(demo-mac)의 도구 줄입니다.
        let row = |name: &str, scope: Scope| {
            let mut row = PluginStatus::empty(name, ItemKind::Tool, scope);
            row.device = "demo-mac".to_string();
            row
        };
        let mut local = empty_fresh(ReportFile::Local, now());
        local.plugins = vec![row("demo", Scope::Company), row("demo-2", Scope::Company)];
        local.findings = plugin_findings(&local.plugins, now());
        write_report(&fx.data, &local).unwrap();
        let personal = fx.data.join("reports/personal.json");
        std::fs::write(&personal, "{").unwrap();

        purge_item(&fx.data, "demo-mac", ItemKind::Tool, "demo").unwrap();
        let local = read_report(&fx.data, ReportFile::Local).unwrap().unwrap();
        assert_eq!(item_rows(&local), ["tool/demo-2"]);
        assert_eq!(plugin_ids(&local), ["plugin.missing:demo-mac/tool/demo-2"]);
        assert_eq!(std::fs::read_to_string(&personal).unwrap(), "{");
        // 프로젝트와 장비를 지울 때도 같습니다.
        purge_project(&fx.data, "demo").unwrap();
        purge_device(&fx.data, "demo-mac").unwrap();
        assert_eq!(std::fs::read_to_string(&personal).unwrap(), "{");
    }

    #[test]
    fn scrub_roots_hide_tool_folders() {
        let home = Path::new("/fake-home");
        let data = Path::new("/fake-home/.local/share/system-ops");
        let mut cfg = Config::default();
        cfg.items.push(tool_item(
            "demo-tools",
            "~/tools/demo-tools",
            Scope::Personal,
        ));
        cfg.items.push(tool_item(
            "far-tools",
            "/srv/demo/far-tools",
            Scope::Company,
        ));
        cfg.item_suggest.roots = vec!["~/tools".to_string(), "/srv/demo-root".to_string()];
        let roots = scrub_roots(&cfg, home, None);
        let text = "a /fake-home/tools/demo-tools/.git, b /srv/demo/far-tools/x, \
                    c /fake-home/tools/other, d /srv/demo-root/y";
        assert_eq!(
            scrub_paths(text, home, data, &roots),
            "a <도구 demo-tools 폴더>/.git, b <도구 far-tools 폴더>/x, \
             c <도구를 찾을 폴더>/other, d <도구를 찾을 폴더>/y"
        );
    }

    // 글에서 가리는 폴더는 모든 장비의 도구 폴더입니다. 다른 장비의 도구 폴더도 실제 경로를 드러내지 않게 가립니다.
    #[test]
    fn scrub_roots_still_hide_the_folders_of_another_devices_tools() {
        let home = Path::new("/opt/demo-home");
        let data = Path::new("/opt/demo-home/.local/share/system-ops");
        let cfg = Config {
            this_device: Some("demo-mac".into()),
            items: vec![ItemConfig {
                device: Some("demo-mini".to_string()),
                ..tool_item("demo-far", "/opt/far/demo-far", Scope::Personal)
            }],
            ..Config::default()
        };
        assert_eq!(
            scrub_paths(
                "a /opt/far/demo-far/x",
                home,
                data,
                &scrub_roots(&cfg, home, None)
            ),
            "a <도구 demo-far 폴더>/x"
        );
    }

    // demo-mac(이 장비, 개인 PC)과 demo-home(개인 서버, 별칭 demo-home)이고 프로그램 항목은 없습니다.
    // 프로젝트는 폴더 없이 등록한 개인 프로젝트 demo-blog 하나이고 demo-home에 떠 있다고 적었습니다. 개인 계정은 demo입니다.
    // 이 장비는 물을 것이 없어 읽는 함수는 demo-home에만 불립니다.
    fn with_home_server(fx: &mut Fixture) {
        fx.cfg.devices = vec![
            device_entry("demo-mac", DeviceKind::Pc, Scope::Personal, None),
            device_entry(
                "demo-home",
                DeviceKind::Server,
                Scope::Personal,
                Some("demo-home"),
            ),
        ];
        fx.cfg.this_device = Some("demo-mac".to_string());
        fx.cfg.items.clear();
        fx.cfg.identity = testkit::logins(&["demo"]);
        fx.cfg.projects = vec![ProjectConfig {
            deployed: Some("demo-home".to_string()),
            ..testkit::project("demo-blog", Some("https://github.com/demo/demo-blog.git"))
        }];
    }

    // 떠 있는 것을 물은 장비에는 deploy를, 묻지 않은 장비에는 None을 담아 읽음으로 답하는 함수입니다. 프로그램 줄은 없습니다.
    // DeviceReader는 'static인 닫힌 함수만 받으므로 답을 닫힌 함수 안으로 옮기고 부를 때마다 복사합니다.
    fn deploy_reader(
        deploy: DeployRead,
    ) -> impl Fn(&Target, &DeviceAsks, &Edge) -> DeviceRead + Sync + 'static {
        move |_: &Target, asks: &DeviceAsks, _: &Edge| {
            let DeviceRead::Read(mut answer) =
                answer_with(ShellPath::Ok, Limiter::Perl, Vec::new())
            else {
                unreachable!("answer_with는 늘 읽은 답입니다");
            };
            answer.deploy = asks.deploy.then(|| deploy.clone());
            DeviceRead::Read(answer)
        }
    }

    // demo-home이 답한 홈(answer_with의 /opt/demo-home) 아래 폴더라 보고서에는 ~/srv/demo-blog로 적힙니다.
    const BLOG_DIR: &str = "/opt/demo-home/srv/demo-blog";

    // 지난 결과 표시 줄입니다. 제품의 상수를 부르지 않고 글자 그대로 적습니다.
    const CARRIED: &str = "이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다";

    // 이미지 이름으로 demo-blog에 이어지는 컨테이너 하나입니다. 상태와 폴더는 testkit::ctr의 빈 값 그대로입니다.
    fn blog_container() -> ContainerRead {
        testkit::ctr("demo-blog-web-1")
            .in_stack("demo-blog-live")
            .with_image("ghcr.io/demo/demo-blog:1.4")
    }

    // BLOG_DIR의 폴더 기록입니다. 끝은 state이고, 원격 주소에 인증 정보가 있었는지는 had_credentials입니다.
    fn blog_folder(state: RepoState, had_credentials: bool) -> RepoRead {
        RepoRead {
            state,
            had_credentials,
            ..testkit::folder(BLOG_DIR)
        }
    }

    // 보고서에서 이름이 id인 결과입니다. 없으면 panic합니다.
    fn finding<'a>(report: &'a Report, id: &str) -> &'a Finding {
        report
            .findings
            .iter()
            .find(|f| f.id == id)
            .unwrap_or_else(|| panic!("{id} 결과가 없습니다"))
    }

    // 경고 가운데 떠 있는 것의 경고만 모읍니다.
    fn deploy_warns(out: &CheckOutcome) -> Vec<&str> {
        out.warnings
            .iter()
            .map(String::as_str)
            .filter(|w| w.contains("서버에 떠 있는 것을 읽지 못했습니다"))
            .collect()
    }

    // 닿지 못한 서버에는 장비 경고 한 줄뿐이고, 떠 있는 것의 경고는 따로 내지 않으며 조립하지 않습니다.
    #[test]
    fn an_unreachable_server_warns_only_about_the_device() {
        let mut fx = fixture();
        with_home_server(&mut fx);
        let reader = |_: &Target, _: &DeviceAsks, _: &Edge| DeviceRead::Unreachable {
            reason: DeviceReason::Timeout,
            detail: None,
        };
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        let about_home: Vec<&str> = out
            .warnings
            .iter()
            .map(String::as_str)
            .filter(|w| w.contains("demo-home"))
            .collect();
        assert_eq!(
            about_home,
            [
                "경고: demo-home 장비에 닿지 못했습니다. 시간 안에 답이 없었습니다. 읽어 둔 결과가 없습니다"
            ]
        );
        let home = section_named(&out.personal, "demo-home");
        assert_eq!(home.state, DeviceState::Unreachable);
        assert_eq!(home.deploy, None);
    }

    // 오프라인이거나 프로젝트를 고른 점검은 다른 장비를 읽지 않으므로, 서버의 지난 deploy 칸이 그대로 남습니다.
    #[test]
    fn offline_and_project_checks_leave_a_servers_deploy_as_it_was() {
        let mut fx = fixture();
        with_home_server(&mut fx);
        let last = crate::report::tests::section(vec![crate::report::tests::linked("demo-blog")]);
        let mut before = empty_fresh(ReportFile::Personal, now());
        before.devices = vec![DeviceSection {
            deploy: Some(last.clone()),
            ..DeviceSection::read("demo-home", now(), None, Vec::new())
        }];
        before.findings = vec![crate::report::tests::deploy_result(
            "deploy.mismatch:demo-home/demo-blog",
            "demo-blog",
        )];
        write_report(&fx.data, &before).unwrap();
        let reader = |_: &Target, _: &DeviceAsks, _: &Edge| -> DeviceRead {
            panic!("다른 장비를 읽었습니다")
        };
        for opts in [
            CheckOptions {
                offline: true,
                ..CheckOptions::new()
            },
            CheckOptions {
                projects: vec!["demo-blog".into()],
                ..CheckOptions::new()
            },
        ] {
            let out = run_reading(&fx, &opts, now(), &reader).unwrap();
            assert_eq!(
                section_named(&out.personal, "demo-home").deploy.as_ref(),
                Some(&last)
            );
            let kept = finding(&out.personal, "deploy.mismatch:demo-home/demo-blog");
            assert!(!crate::report::is_carried(kept));
        }
    }

    // 같은 점검에서 구역의 triedAt과 deploy의 triedAt은 같은 때이고, 읽었으면 readAt도 그때입니다.
    #[test]
    fn both_tried_times_of_a_server_are_the_same_in_one_check() {
        let mut fx = fixture();
        with_home_server(&mut fx);
        let at = Utc.with_ymd_and_hms(2026, 12, 12, 1, 0, 13).unwrap();
        let reader = deploy_reader(testkit::answer(Vec::new(), Vec::new()));
        let out = run_reading(&fx, &CheckOptions::new(), at, &reader).unwrap();
        let home = section_named(&out.personal, "demo-home");
        let deploy = home
            .deploy
            .as_ref()
            .expect("떠 있는 것을 물은 서버의 구역에는 deploy가 있습니다");
        assert_eq!(
            (home.tried_at, deploy.tried_at, deploy.read_at),
            (at, at, Some(at))
        );
    }

    // 설계 1794~1795줄의 두 줄입니다. 가운데 문장은 state의 문장이고, 끝 글은 지난 칸에 readAt이 있는지를 따릅니다.
    #[test]
    fn the_deploy_line_warns_by_what_was_read_before() {
        let mut fx = fixture();
        with_home_server(&mut fx);
        let ended = |state: DeployState| {
            deploy_reader(DeployRead {
                state,
                containers: Vec::new(),
                repos: Vec::new(),
            })
        };

        // 읽어 둔 것이 없을 때 끊긴 답입니다. 두 번째 점검에서는 장비 구역에 checkedAt이 있지만, 끝 글은
        // 장비를 읽은 때가 아니라 지난 deploy 칸의 readAt을 따르므로 그대로 읽어 둔 결과가 없다고 합니다.
        for _ in 0..2 {
            let cut =
                run_reading(&fx, &CheckOptions::new(), now(), &ended(DeployState::Cut)).unwrap();
            assert_eq!(
                deploy_warns(&cut),
                [
                    "경고: demo-home 서버에 떠 있는 것을 읽지 못했습니다. 답이 중간에 끊겨 다 읽지 못했습니다. 읽어 둔 결과가 없습니다"
                ]
            );
        }
        let before = read_report(&fx.data, ReportFile::Personal)
            .unwrap()
            .unwrap();
        assert!(section_named(&before, "demo-home").checked_at.is_some());

        // 한 번 읽어 두면(readAt) 다음에 읽지 못했을 때의 끝 글이 바뀝니다.
        let empty = deploy_reader(testkit::answer(Vec::new(), Vec::new()));
        let read = run_reading(&fx, &CheckOptions::new(), now(), &empty).unwrap();
        assert!(deploy_warns(&read).is_empty(), "{:?}", read.warnings);
        let home = section_named(&read.personal, "demo-home");
        assert_eq!(home.deploy.as_ref().and_then(|d| d.read_at), Some(now()));
        let denied = run_reading(
            &fx,
            &CheckOptions::new(),
            now(),
            &ended(DeployState::NoPermission),
        )
        .unwrap();
        assert_eq!(
            deploy_warns(&denied),
            [
                "경고: demo-home 서버에 떠 있는 것을 읽지 못했습니다. 그 계정으로는 docker를 쓸 권한이 없습니다. 지난 결과를 그대로 둡니다"
            ]
        );
    }

    // no-docker이고 이을 프로젝트가 없고 읽어 둔 적도 없으면 경고하지 않습니다. 셋 가운데 하나라도 다르면 경고합니다.
    #[test]
    fn no_docker_without_declared_projects_and_nothing_read_is_silent() {
        let no_docker = || {
            deploy_reader(DeployRead {
                state: DeployState::NoDocker,
                containers: Vec::new(),
                repos: Vec::new(),
            })
        };

        // ① 이을 프로젝트가 없고 읽어 둔 적도 없습니다. 경고는 없어도 까닭은 구역에 남습니다.
        let mut fx = fixture();
        with_home_server(&mut fx);
        fx.cfg.projects.clear();
        let out = run_reading(&fx, &CheckOptions::new(), now(), &no_docker()).unwrap();
        assert!(deploy_warns(&out).is_empty(), "{:?}", out.warnings);
        let deploy = section_named(&out.personal, "demo-home")
            .deploy
            .as_ref()
            .expect("떠 있는 것을 물은 서버의 구역에는 deploy가 있습니다");
        assert_eq!(deploy.state, DeployState::NoDocker);
        assert_eq!(deploy.read_at, None);

        // ② 같은 설정이어도 한 번 읽어 둔 뒤에는 경고합니다.
        let empty = deploy_reader(testkit::answer(Vec::new(), Vec::new()));
        let read = run_reading(&fx, &CheckOptions::new(), now(), &empty).unwrap();
        assert!(deploy_warns(&read).is_empty(), "{:?}", read.warnings);
        let home = section_named(&read.personal, "demo-home");
        assert_eq!(home.deploy.as_ref().and_then(|d| d.read_at), Some(now()));
        let out = run_reading(&fx, &CheckOptions::new(), now(), &no_docker()).unwrap();
        assert_eq!(
            deploy_warns(&out),
            [
                "경고: demo-home 서버에 떠 있는 것을 읽지 못했습니다. 그 서버에서 docker 명령을 찾지 못했습니다. 지난 결과를 그대로 둡니다"
            ]
        );

        // ③ 이을 프로젝트(demo-blog)가 있으면 읽어 둔 적이 없어도 경고합니다.
        let mut fx = fixture();
        with_home_server(&mut fx);
        let out = run_reading(&fx, &CheckOptions::new(), now(), &no_docker()).unwrap();
        assert_eq!(
            deploy_warns(&out),
            [
                "경고: demo-home 서버에 떠 있는 것을 읽지 못했습니다. 그 서버에서 docker 명령을 찾지 못했습니다. 읽어 둔 결과가 없습니다"
            ]
        );
    }

    // 지난 칸은 그 장비의 구분인 보고서에서 그 이름의 구역이 가진 deploy입니다. 읽지 못한 보고서에서는 없는 것으로 봅니다.
    #[test]
    fn deploy_before_reads_the_servers_last_deploy() {
        let last = crate::report::tests::section(vec![crate::report::tests::linked("demo-blog")]);
        let mut report = empty_fresh(ReportFile::Personal, now());
        report.devices = vec![
            DeviceSection {
                deploy: Some(last.clone()),
                ..DeviceSection::read("demo-home", now(), None, Vec::new())
            },
            DeviceSection::read("demo-mini", now(), None, Vec::new()),
        ];
        let previous = PreviousReports {
            personal: Ok(Some(report)),
            local: Ok(None),
        };
        assert_eq!(
            previous.deploy_before(Scope::Personal, "demo-home"),
            Some(&last)
        );
        assert_eq!(previous.deploy_before(Scope::Company, "demo-home"), None);
        assert_eq!(previous.deploy_before(Scope::Personal, "demo-mini"), None);
        assert_eq!(previous.deploy_before(Scope::Personal, "demo-gone"), None);

        let unreadable = PreviousReports {
            personal: Err(anyhow::anyhow!("demo")),
            local: Ok(None),
        };
        assert_eq!(unreadable.deploy_before(Scope::Personal, "demo-home"), None);
    }

    // 폴더 없이 등록한 프로젝트도 서버에 떠 있는 것의 줄은 생깁니다. 프로젝트 줄은 없습니다.
    #[test]
    fn a_project_without_a_folder_keeps_its_deploy_row() {
        let mut fx = fixture();
        with_home_server(&mut fx);
        let reader = deploy_reader(testkit::answer(
            vec![
                testkit::ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:1.4"),
            ],
            Vec::new(),
        ));
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        let deploy = section_named(&out.personal, "demo-home")
            .deploy
            .as_ref()
            .expect("떠 있는 것을 물은 서버의 구역에는 deploy가 있습니다");
        let rows: Vec<(&str, Option<LinkedBy>)> = deploy
            .projects
            .iter()
            .map(|row| (row.name.as_str(), row.linked_by))
            .collect();
        assert_eq!(rows, [("demo-blog", Some(LinkedBy::ImageName))]);
        assert!(
            !out.personal.projects.iter().any(|p| p.name == "demo-blog"),
            "{:#?}",
            out.personal.projects
        );
    }

    // 조립한 개인 서버의 결과는 그 서버의 프로그램 메뉴 결과로 개인 보고서에만 실리고, 같은 답으로 다시 점검해도 처음 본 때가 이어집니다.
    #[test]
    fn deploy_findings_land_in_the_personal_report_of_that_server() {
        let mut fx = fixture();
        with_home_server(&mut fx);
        let sick = ContainerRead {
            health: ContainerHealth::Unhealthy,
            ..blog_container()
        };
        let reader = deploy_reader(testkit::answer(vec![sick], vec![]));
        let later = now() + chrono::Duration::hours(1);
        for at in [now(), later] {
            let out = run_reading(&fx, &CheckOptions::new(), at, &reader).unwrap();
            let found = finding(
                &out.personal,
                "deploy.container:demo-home/demo-blog/demo-blog-web-1",
            );
            assert_eq!(found.severity, Severity::Urgent);
            assert_eq!(found.menu, Menu::Program);
            assert_eq!(found.scope, Scope::Personal);
            assert_eq!(found.host.as_deref(), Some("demo-home"));
            assert_eq!(found.project.as_deref(), Some("demo-blog"));
            assert_eq!(
                found.title,
                "컨테이너 demo-blog-web-1: 상태 확인 실패 (unhealthy)"
            );
            assert_eq!(found.evidence, ["health: unhealthy"]);
            assert_eq!((found.first_seen, found.last_seen), (now(), at));
            assert!(
                out.local
                    .findings
                    .iter()
                    .all(|f| !f.id.starts_with("deploy."))
            );
        }
    }

    // 한 번 이어진 프로젝트를 다음 두 점검에서 찾지 못하면 두 점검 모두 deploy.gone이 있고, 처음 본 때는 처음 낸 점검의 때입니다.
    #[test]
    fn deploy_gone_stays_on_the_next_check() {
        let mut fx = fixture();
        with_home_server(&mut fx);
        let seen = deploy_reader(testkit::answer(vec![blog_container()], vec![]));
        let empty = deploy_reader(testkit::answer(vec![], vec![]));
        let first = run_reading(&fx, &CheckOptions::new(), now(), &seen).unwrap();
        let deploy = section_named(&first.personal, "demo-home")
            .deploy
            .as_ref()
            .unwrap();
        assert!(
            deploy
                .projects
                .iter()
                .any(|p| p.name == "demo-blog" && p.linked_by.is_some())
        );
        assert!(
            first
                .personal
                .findings
                .iter()
                .all(|f| !f.id.starts_with("deploy.gone:"))
        );
        let second = now() + chrono::Duration::hours(1);
        for at in [second, now() + chrono::Duration::hours(2)] {
            let out = run_reading(&fx, &CheckOptions::new(), at, &empty).unwrap();
            let gone = finding(&out.personal, "deploy.gone:demo-home/demo-blog");
            assert_eq!((gone.first_seen, gone.last_seen), (second, at));
            assert!(!crate::report::is_carried(gone));
        }
    }

    // 인증 정보가 든 폴더를 읽은 뒤 그 폴더의 끝이 뚜렷하지 않으면, 지난 deploy.repo-token이 그 폴더의 줄과 표시를 달고 남습니다.
    // 글 출력에서는 그 줄 끝에 (지난 결과)가 붙습니다.
    #[test]
    fn an_unread_folder_keeps_the_past_repo_token_through_a_check() {
        let mut fx = fixture();
        with_home_server(&mut fx);
        let in_folder = blog_container().in_dir(BLOG_DIR);
        let token = "deploy.repo-token:demo-home/demo-blog";
        let read = deploy_reader(testkit::answer(
            vec![in_folder.clone()],
            vec![blog_folder(RepoState::Read, true)],
        ));
        let first = run_reading(&fx, &CheckOptions::new(), now(), &read).unwrap();
        assert_eq!(
            finding(&first.personal, token).evidence,
            ["폴더: ~/srv/demo-blog"]
        );

        let timed_out = deploy_reader(testkit::answer(
            vec![in_folder],
            vec![blog_folder(RepoState::Timeout, false)],
        ));
        let later = now() + chrono::Duration::hours(1);
        let out = run_reading(&fx, &CheckOptions::new(), later, &timed_out).unwrap();
        let kept = finding(&out.personal, token);
        assert_eq!(kept.evidence, ["폴더: ~/srv/demo-blog", CARRIED]);
        assert_eq!((kept.first_seen, kept.last_seen), (now(), now()));
        let text = crate::output::render_text(&out.personal, later);
        let line = text
            .lines()
            .find(|l| l.contains("서버 폴더의 원격 주소에 인증 정보가 들어 있음"))
            .unwrap_or_else(|| panic!("결과 줄이 없습니다: {text}"));
        assert!(line.ends_with(" (지난 결과)"), "{line}");
    }

    // 서버가 답한 날것의 기록 줄에서 시작합니다. 폴더 경로와 가지에 ://와 @가 든 값을 넣고 두 폴더 모두 인증 정보 표시를 답니다.
    // 걸러 내는 일은 읽기 쪽의 풀이가 하고, 이 시험은 그 답으로 만든 결과의 글과 구역의 deploy 칸에 그 글자가 없음을 봅니다.
    #[test]
    fn no_finding_text_carries_a_url_or_an_at_sign_from_the_server() {
        use crate::reach::answer::parse_answer;
        use crate::reach::deploy::tests as raw;
        use crate::reach::interpret::{Interpreted, interpret};
        let mut fx = fixture();
        with_home_server(&mut fx);
        let tainted = "/opt/demo-home/https://demo@example.com/blog";
        let mut web = raw::ctr(1, "/demo-blog-web-1");
        web.im = raw::hex("ghcr.io/demo/demo-blog:1.4");
        web.pj = raw::hex("demo-blog-live");
        web.wd = raw::hex(BLOG_DIR);
        web.so = String::new();
        let mut worker = raw::ctr(2, "/demo-blog-worker-1");
        worker.im = web.im.clone();
        worker.pj = web.pj.clone();
        worker.wd = raw::hex(tainted);
        worker.so = String::new();
        let mut kept = raw::repo(BLOG_DIR);
        kept.br = raw::hex("https://demo@example.com/main");
        kept.cr = "1".to_string();
        let mut dropped = raw::repo(tainted);
        dropped.cr = "1".to_string();
        let home = raw::hex("/opt/demo-home");
        let bodies = [
            format!(
                "hello v=1 ok=1 lim=sh os={} home={home} realhome={home}",
                raw::hex("Linux")
            ),
            web.body(),
            worker.body(),
            kept.body(),
            dropped.body(),
            raw::dend("ok", 2, 2),
        ];
        let text: String = bodies.iter().map(|body| raw::line(body)).collect();
        let reader = move |_: &Target, asks: &DeviceAsks, _: &Edge| -> DeviceRead {
            match interpret(asks, &parse_answer(text.as_bytes(), raw::NONCE)) {
                Interpreted::Read(found) => DeviceRead::Read(*found),
                other => panic!("읽은 답이 아닙니다: {other:?}"),
            }
        };
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();

        // 있어야 하는 것: 거르기를 지난 폴더의 인증 정보 결과입니다.
        let token = finding(&out.personal, "deploy.repo-token:demo-home/demo-blog");
        assert_eq!(token.evidence, ["폴더: ~/srv/demo-blog"]);
        for f in findings_on(&out.personal, "demo-home") {
            let texts = [&f.title, &f.detail]
                .into_iter()
                .chain(&f.evidence)
                .chain(f.suggestion.as_ref());
            for t in texts {
                assert!(!t.contains("://") && !t.contains('@'), "{}: {t}", f.id);
            }
        }
        let deploy = section_named(&out.personal, "demo-home")
            .deploy
            .as_ref()
            .unwrap();
        let written = serde_json::to_string(deploy).unwrap();
        assert!(
            !written.contains("://") && !written.contains('@'),
            "{written}"
        );
    }

    // 점검 한 번이 견준 결과를 보고서 파일까지 싣습니다. 합칠 때 deploy.*를 프로그램 이름으로 거르지 않는다는 것(keep_devices가 is_deploy를 먼저 봄)도 붙잡습니다.
    // 기준 가지 main은 받아 둔 원격 가지이고, 서버의 컨테이너는 그보다 앞 커밋을 커밋 라벨로 말합니다. 커밋 라벨은 소스 라벨이 이 저장소일 때만 쓰므로 소스 라벨도 답니다.
    #[test]
    fn a_deploy_result_reaches_the_report() {
        let mut fx = fixture();
        with_home_server(&mut fx);
        fx.cfg.projects.clear();
        let dir = register_repo(
            &mut fx,
            "demo-blog",
            &[("origin", "https://github.com/demo/demo-blog.git")],
        );
        let older = crate::testutil::commit_all(&dir, &[("a.txt", "1")]);
        let newer = crate::testutil::commit_all(&dir, &[("b.txt", "2")]);
        git_cmd(&dir, &["update-ref", "refs/remotes/origin/main", &newer]);
        let blog = fx.cfg.projects.last_mut().unwrap();
        blog.base = Some("main".to_string());
        blog.deployed = Some("demo-home".to_string());
        let behind = blog_container()
            .with_source(testkit::key("github.com demo/demo-blog"))
            .with_revision(&older);
        let reader = deploy_reader(testkit::answer(vec![behind], vec![]));
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();

        let id = "deploy.mismatch:demo-home/demo-blog";
        assert_eq!(finding(&out.personal, id).severity, Severity::Medium);
        assert!(report_text(&fx, ReportFile::Personal).contains(id));
    }

    // 폴더 없이 등록한 프로젝트는 이 장비에서 모으지 않지만, 서버에서 읽은 것의 결과는 보고서에 실립니다.
    // 견줄 기준 가지가 없어 deploy.mismatch는 없습니다.
    #[test]
    fn a_project_registered_without_a_folder_gets_its_server_findings() {
        let mut fx = fixture();
        with_home_server(&mut fx);
        assert!(fx.cfg.projects.iter().all(|p| p.path.is_none()));
        let sick = ContainerRead {
            health: ContainerHealth::Unhealthy,
            ..blog_container().in_dir(BLOG_DIR)
        };
        let reader = deploy_reader(testkit::answer(
            vec![sick],
            vec![blog_folder(RepoState::Read, true)],
        ));
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();
        let mut ids: Vec<&str> = out
            .personal
            .findings
            .iter()
            .map(|f| f.id.as_str())
            .filter(|id| id.starts_with("deploy."))
            .collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            [
                "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                "deploy.repo-token:demo-home/demo-blog",
            ]
        );
    }

    // 회사 프로젝트(demo-work)와 막힌 프로젝트(demo-blocked)의 것은 개인 보고서 파일 어디에도 닿지 않습니다.
    // 걸린 컨테이너를 남은 묶음 둘([Q1] 가리지 않으면 등록하지 않은 것의 줄이 됨)과 demo-blog에 이어진 묶음 안 셋에 넣고,
    // 이미지 글, 묶음 이름, 컨테이너 이름, 서비스 이름, 폴더 경로마다 다른 표시 글을 넣어 어느 길로 새는지 가립니다.
    // 거르개는 서비스 이름을 보지 않지만, 걸린 컨테이너의 서비스 이름도 닿지 않아야 합니다.
    #[test]
    fn nothing_of_a_company_or_blocked_project_reaches_the_personal_report() {
        let mut fx = fixture();
        with_home_server(&mut fx);
        let corp = "https://github.com/example-corp/demo-work.git";
        let team = "https://github.com/example-team/demo-blocked.git";
        fx.cfg.projects.push(ProjectConfig {
            scope: Scope::Company,
            deployed: None,
            ..testkit::project("demo-work", Some(corp))
        });
        // 개인으로 등록했으나 원격의 주인(example-team)이 개인 계정 목록(demo) 밖이라 막힌 프로젝트입니다.
        fx.cfg.projects.push(ProjectConfig {
            deployed: None,
            ..testkit::project("demo-blocked", Some(team))
        });
        // 자리 k의 걸린 컨테이너입니다. 서비스와 폴더에 k의 표시 글이 들고, 걸리지 않았다면 결과가 나는 상태입니다.
        let marked = |k: &str, name: &str, stack: &str, image: &str| ContainerRead {
            compose_service: Some(format!("mark-{k}-svc")),
            health: ContainerHealth::Unhealthy,
            ..testkit::ctr(name)
                .in_stack(stack)
                .with_image(image)
                .in_dir(&format!("/opt/demo-home/mark-{k}-dir"))
        };
        let containers = vec![
            ContainerRead {
                health: ContainerHealth::Unhealthy,
                ..blog_container()
            },
            marked(
                "a",
                "mark-a-name-1",
                "mark-a-stack",
                "ghcr.io/example-corp/mark-a-image:1",
            ),
            marked(
                "b",
                "mark-b-name-1",
                "mark-b-stack",
                "ghcr.io/example-team/mark-b-image:1",
            ),
            marked(
                "c",
                "mark-c-name-1",
                "demo-blog-live",
                "ghcr.io/example-corp/mark-c-image:1",
            ),
            marked(
                "d",
                "mark-d-name-1",
                "demo-blog-live",
                "registry.example.com/example-team/mark-d-image:1",
            ),
            marked(
                "e",
                "demo-work",
                "demo-blog-live",
                "registry.example.com/mark-e-image:1",
            ),
        ];
        let marks = ["a", "b", "c", "d", "e"];
        let repos = marks
            .iter()
            .map(|k| RepoRead {
                had_credentials: true,
                ..testkit::folder(&format!("/opt/demo-home/mark-{k}-dir"))
            })
            .collect();
        let reader = deploy_reader(testkit::answer(containers, repos));
        let out = run_reading(&fx, &CheckOptions::new(), now(), &reader).unwrap();

        let personal = report_text(&fx, ReportFile::Personal);
        let mut banned: Vec<String> = [
            "example-corp",
            "example-team",
            "demo-work",
            "demo-blocked",
            "mark-a-stack",
            "mark-b-stack",
        ]
        .iter()
        .map(|word| word.to_string())
        .collect();
        for k in marks {
            for part in ["name", "svc", "image", "dir"] {
                banned.push(format!("mark-{k}-{part}"));
            }
        }
        for word in &banned {
            assert!(!personal.contains(word.as_str()), "{word}: {personal}");
        }
        // 가린 컨테이너는 다섯입니다. 남은 묶음 둘은 묶음째 가려 하나씩, 이어진 묶음에서는 걸린 셋입니다.
        let deploy = section_named(&out.personal, "demo-home")
            .deploy
            .as_ref()
            .unwrap();
        assert_eq!(deploy.withheld, 5);
        // 있어야 하는 것: 걸리지 않은 개인 컨테이너의 결과가 같은 보고서 파일에 있습니다.
        assert!(
            personal.contains("deploy.container:demo-home/demo-blog/demo-blog-web-1"),
            "{personal}"
        );
    }

    fn copy_url(name: &str) -> String {
        format!("git@example.com:demo/{name}.git")
    }

    fn copy_place(fx: &Fixture, name: &str) -> PathBuf {
        crate::copy::place::copy_dir(&fx.data, &crate::copy::place::folder_name(name))
    }

    fn status_file(fx: &Fixture) -> PathBuf {
        fx.data.join(crate::copy::status::FILE)
    }

    // register_copy: 폴더 없이 ssh 주소로 등록한 개인 프로젝트(복사본을 두는 프로젝트)를 더하고, 원격의 주인 demo를 개인 계정에 둡니다.
    fn register_copy(fx: &mut Fixture, name: &str, base: Option<&str>) {
        if !fx
            .cfg
            .identity
            .personal_github_logins
            .iter()
            .any(|l| l == "demo")
        {
            fx.cfg.identity.personal_github_logins.push("demo".into());
        }
        fx.cfg.projects.push(ProjectConfig {
            remote: Some(copy_url(name)),
            base: base.map(str::to_string),
            path: None,
            ..project(name, "", Scope::Personal)
        });
    }

    // make_copy: 복사본을 손으로 만듭니다. 임시 폴더의 저장소(가지 main, requirements.txt 하나)를 복사본의 자리에서 받아 refs/remotes/origin/main만 둡니다(풀어 둔 파일이 없다). head가 참이면 origin/HEAD가 그 가지를 가리킵니다. (복사본의 폴더, 그 커밋의 전체 해시)
    fn make_copy(fx: &Fixture, name: &str, head: bool) -> (PathBuf, String) {
        let (src, copy) = (
            fx.home.with_file_name(format!("src-{name}")),
            copy_place(fx, name),
        );
        for dir in [&src, &copy] {
            std::fs::create_dir_all(dir).unwrap();
            git_cmd(dir, &["init", "-q"]);
        }
        let full = crate::testutil::commit_all(&src, &[("requirements.txt", "demo-lib==1.0.0\n")]);
        git_cmd(&copy, &["config", "core.logAllRefUpdates", "true"]);
        git_cmd(
            &copy,
            &[
                "fetch",
                "-q",
                src.to_str().unwrap(),
                "+refs/heads/main:refs/remotes/origin/main",
            ],
        ); // 손질 5번이 쓰는 값: 받아 온 때를 가지의 기록에서 읽는다
        if head {
            git_cmd(
                &copy,
                &[
                    "symbolic-ref",
                    "refs/remotes/origin/HEAD",
                    "refs/remotes/origin/main",
                ],
            );
        }
        (copy, full)
    }

    // copy_line: 상태 파일의 줄(url이 Some이면 받아 온 적 있는 줄이라 ok_at도 적는다). synced: 설정의 주소로 받아 온 줄. write_status: 이 모듈의 점검(run_check)이 넘기는 설정 파일 경로(<데이터 폴더>/config.toml)의 상태 파일을 쓴다.
    fn copy_line(name: &str, url: Option<String>, reason: Option<Reason>) -> Line {
        Line {
            name: name.into(),
            folder: crate::copy::place::folder_name(name),
            ok_at: url.as_ref().map(|_| now()),
            url,
            tried_at: now(),
            reason,
            git_failures: 0,
        }
    }

    fn synced(name: &str) -> Line {
        copy_line(name, Some(copy_url(name)), None)
    }

    fn write_status(fx: &Fixture, lines: Vec<Line>) {
        let mut status = Status::new(&fx.data.join("config.toml"));
        status.projects = lines;
        crate::copy::status::write(&fx.data, &status).unwrap();
    }

    #[test]
    fn a_copy_project_is_checkable_only_when_listed() {
        let mut fx = fixture();
        register_copy(&mut fx, "demo-copy", None);
        register_copy(&mut fx, "demo-new", None);
        fx.cfg.projects.extend([
            ProjectConfig {
                remote: Some(copy_url("demo-work")),
                path: None,
                ..project("demo-work", "", Scope::Company)
            }, // 폴더 없는 회사 프로젝트와, 원격의 주인이 개인 계정에 없어 막힌 개인 프로젝트: 줄이 있어도 들지 않는다
            ProjectConfig {
                remote: Some("git@example.com:demo-other/demo-blocked.git".into()),
                path: None,
                ..project("demo-blocked", "", Scope::Personal)
            },
        ]);
        let names = |seen: &Seen| -> Vec<String> {
            checkable_projects(&fx.cfg, seen)
                .into_iter()
                .map(|p| p.name)
                .collect()
        };
        let ours = |listed: &[&str]| {
            Seen::Ours(Status {
                config: "/opt/demo-home/config.toml".into(),
                projects: listed.iter().map(|n| copy_line(n, None, None)).collect(),
            })
        };
        assert_eq!(names(&Seen::Missing), ["demo"]);
        assert_eq!(names(&ours(&[])), ["demo"]);
        assert_eq!(names(&ours(&["demo-new"])), ["demo", "demo-new"]); // 폴더 있는 것과, 줄이 있는 복사본 프로젝트만
        assert_eq!(
            names(&ours(&[
                "demo-new",
                "demo-copy",
                "demo-work",
                "demo-blocked"
            ])),
            ["demo", "demo-copy", "demo-new"]
        ); // 설정의 차례
        for seen in [Seen::Foreign, Seen::Broken] {
            assert_eq!(names(&seen), ["demo", "demo-copy", "demo-new"], "{seen:?}");
        } // 복사본을 두는 프로젝트 모두
    }

    #[test]
    fn a_synced_copy_is_read_through_its_base_branch() {
        let mut fx = fixture();
        register_copy(&mut fx, "demo-copy", Some("main"));
        register_copy(&mut fx, "demo-head", None); // base를 적은 것과, base 없이 origin/HEAD가 가리키는 가지를 읽는 것
        let copies = [
            ("demo-copy", make_copy(&fx, "demo-copy", false)),
            ("demo-head", make_copy(&fx, "demo-head", true)),
        ];
        write_status(&fx, vec![synced("demo-copy"), synced("demo-head")]);
        let out = run_when_free(&fx).unwrap();
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        for (name, (copy, full)) in &copies {
            let row = by_name(&out.personal, name);
            let git = row.git.as_ref().expect("git 요약");
            assert_eq!(
                (row.skipped, row.packages.total, remote_names(row)),
                (None, 1, vec!["origin"]),
                "{name}"
            ); // 그 커밋의 패키지를 읽었다
            assert_eq!(
                (git.from, git.branch.as_deref(), git.head.as_deref()),
                (
                    crate::collect::git::ReadFrom::RemoteBase,
                    Some("main"),
                    Some(&full[..7])
                ),
                "{name}"
            );
            assert!(
                git.fetched_at.is_some()
                    && git.last_commit_at.is_some()
                    && findings_of(&out.personal, name).is_empty(),
                "{name}"
            );
            assert_eq!(
                std::fs::read_dir(copy)
                    .unwrap()
                    .map(|e| e.unwrap().file_name())
                    .collect::<Vec<_>>(),
                [std::ffi::OsString::from(".git")],
                "{name}"
            );
        } // 점검 뒤에도 풀어 둔 파일이 없다
        add_company_project(&mut fx);
        let again = run_when_free_with(&fx, &only(&["svc"]), now()).unwrap(); // 개인 쪽에서 아무것도 모으지 않은 점검(회사 프로젝트만 고름)이 지난 줄을 넘겨받을 때도 같은 상태를 본다
        assert!(
            ["demo-copy", "demo-head"]
                .iter()
                .all(|name| project_names(&again.personal).contains(name)),
            "{:?}",
            project_names(&again.personal)
        );
    }

    #[test]
    fn an_unresolved_copy_is_copy_missing_and_not_read_as_an_empty_folder() {
        let mut fx = fixture(); // 복사본에 없는 가지를 base로 적은 것, base도 origin/HEAD도 없는 것, 자리에 폴더만 있는 것(.git이 없다)
        register_copy(&mut fx, "demo-copy", Some("demo-none"));
        register_copy(&mut fx, "demo-nohead", None);
        register_copy(&mut fx, "demo-bare", None);
        make_copy(&fx, "demo-copy", true);
        make_copy(&fx, "demo-nohead", false);
        std::fs::create_dir_all(copy_place(&fx, "demo-bare")).unwrap();
        write_status(
            &fx,
            vec![
                synced("demo-copy"),
                synced("demo-nohead"),
                synced("demo-bare"),
            ],
        );
        let out = run_when_free(&fx).unwrap();
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        for name in ["demo-copy", "demo-nohead", "demo-bare"] {
            let row = by_name(&out.personal, name); // 패키지 0개의 점검한 줄이 아니라 점검하지 못한 줄이다
            assert_eq!(
                (
                    row.skipped,
                    row.git.is_none(),
                    row.stack == Default::default(),
                    row.packages.total
                ),
                (Some(SkipReason::BaseNotFetched), true, true, 0),
                "{name}"
            );
            assert_eq!(
                findings_of(&out.personal, name),
                [format!("project.copy-missing:{name}")],
                "{name}"
            );
        }
        // 줄에는 받아 온 것으로 적혀 있는데 copies 폴더가 통째로 없는 때(손으로 지운 것)도 같다. 점검은 그 자리를 만들지 않는다
        std::fs::remove_dir_all(fx.data.join("copies")).unwrap();
        let out = run_when_free(&fx).unwrap();
        assert_eq!(
            (
                by_name(&out.personal, "demo-copy").skipped,
                findings_of(&out.personal, "demo-copy")
            ),
            (
                Some(SkipReason::BaseNotFetched),
                vec!["project.copy-missing:demo-copy"]
            )
        );
        assert!(!fx.data.join("copies").exists());
    }

    #[test]
    fn a_never_tried_project_has_no_result() {
        let mut fx = fixture();
        register_copy(&mut fx, "demo-copy", Some("main"));
        register_copy(&mut fx, "demo-new", Some("main"));
        make_copy(&fx, "demo-copy", false);
        make_copy(&fx, "demo-new", false); // 풀리는 복사본이 있어도 줄이 없으면 읽지 않는다
        let quiet = |out: &CheckOutcome, name: &str| {
            !project_names(&out.personal).contains(&name)
                && findings_of(&out.personal, name).is_empty()
        };
        let out = run_when_free(&fx).unwrap();
        assert!(
            project_names(&out.personal) == ["demo"]
                && quiet(&out, "demo-copy")
                && quiet(&out, "demo-new")
        ); // 상태 파일이 없다
        write_status(&fx, vec![synced("demo-copy")]);
        let out = run_when_free(&fx).unwrap();
        assert!(by_name(&out.personal, "demo-copy").skipped.is_none() && quiet(&out, "demo-new")); // demo-copy의 줄만 있다
        assert!(quiet(
            &run_when_free_with(&fx, &only(&["demo-new"]), now()).unwrap(),
            "demo-new"
        )); // 이름을 골라 돌려도 오류 없이 결과가 없다
    }

    #[test]
    fn a_failed_last_try_adds_sync_failed_with_the_text() {
        let mut fx = fixture();
        register_copy(&mut fx, "demo-copy", Some("main"));
        make_copy(&fx, "demo-copy", false);
        for reason in [Reason::Timeout, Reason::Unreachable, Reason::FirstSync] {
            // 풀리는 갈래는 까닭을 가리지 않는다(8.5의 표)
            write_status(
                &fx,
                vec![copy_line(
                    "demo-copy",
                    Some(copy_url("demo-copy")),
                    Some(reason),
                )],
            );
            let out = run_when_free(&fx).unwrap();
            let row = by_name(&out.personal, "demo-copy");
            assert_eq!(
                (
                    row.skipped,
                    row.packages.total,
                    findings_of(&out.personal, "demo-copy")
                ),
                (None, 1, vec!["project.sync-failed:demo-copy"]),
                "{reason:?}"
            ); // 지난 복사본으로 점검한 줄이다
            assert_eq!(
                out.personal
                    .findings
                    .iter()
                    .find(|f| f.id == "project.sync-failed:demo-copy")
                    .unwrap()
                    .evidence,
                [reason.text()],
                "{reason:?}"
            );
        } // 근거는 8.2 표의 글 한 줄
        assert_eq!(Reason::Timeout.text(), "시간 넘김");
    }

    #[test]
    fn first_sync_on_an_unresolved_copy_adds_no_sync_failed() {
        let mut fx = fixture();
        register_copy(&mut fx, "demo-copy", Some("main")); // 복사본의 자리가 없다(받아 온 적 없다)
        let (missing, failed) = (
            "project.copy-missing:demo-copy",
            "project.sync-failed:demo-copy",
        );
        for (reason, ids) in [
            (Some(Reason::FirstSync), vec![missing]),
            (None, vec![missing]),
            (Some(Reason::NoKey), vec![missing, failed]),
            (Some(Reason::Git), vec![missing, failed]),
        ] {
            write_status(&fx, vec![copy_line("demo-copy", None, reason)]);
            let out = run_when_free(&fx).unwrap();
            let mut found = findings_of(&out.personal, "demo-copy");
            found.sort();
            assert_eq!(
                (found, by_name(&out.personal, "demo-copy").skipped),
                (ids, Some(SkipReason::BaseNotFetched)),
                "{reason:?}"
            );
        }
    }

    #[test]
    fn an_unreadable_copy_whose_last_try_failed_also_says_sync_failed() {
        let mut fx = fixture();
        register_copy(&mut fx, "demo-sub", Some("main"));
        fx.cfg.projects.last_mut().unwrap().subdir = Some("demo-none".into()); // 가지는 풀리지만 그 커밋에 없는 하위 폴더
        make_copy(&fx, "demo-sub", false);
        let (unread, failed) = ("collect.failed:demo-sub", "project.sync-failed:demo-sub");
        for (reason, ids) in [
            (Some(Reason::Timeout), vec![unread, failed]),
            (Some(Reason::FirstSync), vec![unread, failed]), // 가지가 풀리는 갈래라 까닭을 가리지 않는다
            (None, vec![unread]),
        ] {
            write_status(
                &fx,
                vec![copy_line("demo-sub", Some(copy_url("demo-sub")), reason)],
            );
            let out = run_when_free(&fx).unwrap();
            let saved = read_report(&fx.data, ReportFile::Personal)
                .unwrap()
                .unwrap();
            for report in [&out.personal, &saved] {
                let mut found = findings_of(report, "demo-sub");
                found.sort();
                assert_eq!(
                    (found, by_name(report, "demo-sub").skipped),
                    (ids.clone(), Some(SkipReason::Unreadable)),
                    "{reason:?}"
                );
                assert_eq!(
                    report
                        .findings
                        .iter()
                        .find(|f| f.id == failed)
                        .map(|f| f.evidence.clone()),
                    reason.map(|reason| vec![reason.text().to_string()])
                );
            }
            assert!(
                out.warnings
                    .iter()
                    .any(|w| w.starts_with("경고: demo-sub: ")),
                "{:?}",
                out.warnings
            );
        }
    }

    #[test]
    fn a_copy_never_gets_the_three_folder_findings() {
        let mut fx = fixture();
        for (name, base) in [
            ("demo-ok", Some("main")),
            ("demo-nobranch", Some("demo-none")),
            ("demo-noplace", None),
            ("demo-moved", Some("main")),
            ("demo-sub", Some("main")),
        ] {
            register_copy(&mut fx, name, base);
        }
        fx.cfg.projects.last_mut().unwrap().subdir = Some("demo-none".into());
        for name in ["demo-ok", "demo-nobranch", "demo-moved", "demo-sub"] {
            make_copy(&fx, name, false);
        } // demo-sub: 그 커밋에 없는 하위 폴더
        git_cmd(
            &copy_place(&fx, "demo-moved"),
            &[
                "remote",
                "add",
                "origin",
                "git@example.com:demo/demo-elsewhere.git",
            ],
        ); // 복사본에 다른 저장소를 가리키는 origin을 심는다(폴더였다면 remote-changed가 났을 것이다. 점검은 복사본의 설정이 아니라 상태 파일의 주소를 본다)
        write_status(
            &fx,
            vec![
                synced("demo-ok"),
                synced("demo-nobranch"),
                copy_line("demo-noplace", None, Some(Reason::Denied)),
                synced("demo-moved"),
                synced("demo-sub"),
            ],
        );
        let out = run_when_free(&fx).unwrap();
        let skipped = |name: &str| by_name(&out.personal, name).skipped;
        for f in &out.personal.findings {
            for word in [
                "project.base-missing",
                "project.remote-changed",
                "project.folder-missing",
            ] {
                assert!(!f.id.starts_with(word), "{}", f.id);
            }
        }
        assert_eq!(
            (
                skipped("demo-ok"),
                skipped("demo-moved"),
                skipped("demo-nobranch"),
                skipped("demo-noplace")
            ),
            (
                None,
                None,
                Some(SkipReason::BaseNotFetched),
                Some(SkipReason::BaseNotFetched)
            )
        ); // 갈래가 모두 돌았다
        assert_eq!(
            (skipped("demo-sub"), findings_of(&out.personal, "demo-sub")),
            (
                Some(SkipReason::Unreadable),
                vec!["collect.failed:demo-sub"]
            )
        ); // 등록한 하위 폴더가 그 커밋에 없으면 읽지 못한 줄이다(빈 프로젝트로 읽지 않고, base-missing도 내지 않는다)
        assert!(
            out.warnings
                .iter()
                .any(|w| w.starts_with("경고: demo-sub: ")),
            "{:?}",
            out.warnings
        );
    }

    #[test]
    fn a_line_whose_address_differs_or_is_absent_is_copy_missing() {
        let mut fx = fixture();
        register_copy(&mut fx, "demo-copy", Some("main"));
        make_copy(&fx, "demo-copy", true); // 풀리는 복사본이 있다
        for url in [
            None,
            Some("git@example.com:demo/demo-elsewhere.git".to_string()),
            Some("https://example.com/demo/demo-copy.git".to_string()),
        ] {
            // 주소가 없는 줄, 다른 저장소의 주소, 같은 저장소를 다른 글로 적은 주소(글자 그대로 견준다)
            write_status(&fx, vec![copy_line("demo-copy", url.clone(), None)]);
            let out = run_when_free(&fx).unwrap();
            let row = by_name(&out.personal, "demo-copy");
            assert_eq!(
                (
                    row.skipped,
                    row.git.is_none(),
                    row.packages.total,
                    findings_of(&out.personal, "demo-copy")
                ),
                (
                    Some(SkipReason::BaseNotFetched),
                    true,
                    0,
                    vec!["project.copy-missing:demo-copy"]
                ),
                "{url:?}"
            );
        }
        write_status(&fx, vec![synced("demo-copy")]);
        assert_eq!(
            by_name(&run_when_free(&fx).unwrap().personal, "demo-copy").skipped,
            None
        ); // 거울: 설정의 주소가 적힌 줄이면 읽는다
    }

    #[test]
    fn a_foreign_or_broken_status_gives_copy_missing_for_every_copy_project_and_reads_none() {
        let mut fx = fixture();
        register_copy(&mut fx, "demo-copy", Some("main"));
        register_copy(&mut fx, "demo-new", None);
        make_copy(&fx, "demo-copy", true); // 풀리는 복사본이 있다. demo-new는 자리도 없다
        // 다른 설정의 것: 이 설정이 썼다면 읽혔을 줄(실패도 적혀 있다)을 다른 경로의 이름으로 쓴다. 깨진 것: JSON이 아니다
        let mut other = Status::new(Path::new("/opt/demo-home/other/config.toml"));
        other.projects = vec![copy_line(
            "demo-copy",
            Some(copy_url("demo-copy")),
            Some(Reason::Timeout),
        )];
        crate::copy::status::write(&fx.data, &other).unwrap();
        for bytes in [
            std::fs::read(status_file(&fx)).unwrap(),
            b"{ not json".to_vec(),
        ] {
            std::fs::write(status_file(&fx), &bytes).unwrap();
            let out = run_when_free(&fx).unwrap();
            for name in ["demo-copy", "demo-new"] {
                assert_eq!(
                    by_name(&out.personal, name).skipped,
                    Some(SkipReason::BaseNotFetched),
                    "{name}"
                );
                assert_eq!(
                    findings_of(&out.personal, name),
                    [format!("project.copy-missing:{name}")],
                    "{name}"
                );
            } // 읽지 않고, sync-failed도 없다
            assert_eq!(std::fs::read(status_file(&fx)).unwrap(), bytes);
        } // 점검은 상태 파일을 고치지 않는다
    }

    #[test]
    fn a_symlinked_copy_is_not_read() {
        let mut fx = fixture();
        register_copy(&mut fx, "demo-copy", Some("main"));
        register_copy(&mut fx, "demo-link", Some("main"));
        let (copy, _) = make_copy(&fx, "demo-copy", false);
        let seen = |name: &str| {
            let out = run_when_free(&fx).unwrap();
            (
                by_name(&out.personal, name).skipped,
                findings_of(&out.personal, name).join(" "),
            )
        };
        let missing = |name: &str| {
            (
                Some(SkipReason::BaseNotFetched),
                format!("project.copy-missing:{name}"),
            )
        };
        std::os::unix::fs::symlink(&copy, copy_place(&fx, "demo-link")).unwrap();
        write_status(&fx, vec![synced("demo-copy"), synced("demo-link")]); // 1. 폴더가 링크: demo-link의 자리가 demo-copy의 복사본(풀리는 저장소)을 가리킨다
        assert_eq!(
            (seen("demo-link"), seen("demo-copy")),
            (missing("demo-link"), (None, String::new()))
        ); // 거울: 진짜 폴더의 것은 읽는다
        let (copies, real) = (fx.data.join("copies"), fx.data.join("copies-real"));
        std::fs::rename(&copies, &real).unwrap();
        std::os::unix::fs::symlink(&real, &copies).unwrap(); // 2. copies가 링크: 진짜 폴더를 옆으로 옮기고 그 자리에 링크를 둔다
        assert_eq!(seen("demo-copy"), missing("demo-copy"));
    }

    #[test]
    fn the_two_findings_have_the_designed_words() {
        // (id, 구분, 메뉴, 등급, 분류, 제목, 프로젝트, 안내, 근거)
        type Words<'a> = (
            &'a str,
            Scope,
            Menu,
            Severity,
            Category,
            &'a str,
            Option<&'a str>,
            Option<&'a str>,
            &'a [String],
        );
        fn words(f: &Finding) -> Words<'_> {
            (
                &f.id,
                f.scope,
                f.menu,
                f.severity,
                f.category,
                &f.title,
                f.project.as_deref(),
                f.suggestion.as_deref(),
                &f.evidence,
            )
        }
        let p = ProjectConfig {
            remote: Some(copy_url("demo-copy")),
            path: None,
            ..project("demo-copy", "", Scope::Personal)
        };
        let (none, text) = (Vec::<String>::new(), vec!["호스트 열쇠를 모름".to_string()]);
        assert_eq!(
            words(&copy_missing_finding(&p, now())),
            (
                "project.copy-missing:demo-copy",
                Scope::Personal,
                Menu::Project,
                Severity::Medium,
                Category::Inventory,
                "깨끗한 복사본이 없음",
                Some("demo-copy"),
                Some("system-ops project sync demo-copy"),
                none.as_slice()
            )
        );
        assert_eq!(
            words(&sync_failed_finding(&p, Reason::HostKey, now())),
            (
                "project.sync-failed:demo-copy",
                Scope::Personal,
                Menu::Project,
                Severity::Medium,
                Category::Inventory,
                "깨끗한 복사본을 받아 오지 못함",
                Some("demo-copy"),
                Some("system-ops project sync demo-copy"),
                text.as_slice()
            )
        );
        assert_eq!(crate::model::SCHEMA_VERSION, 7); // 보고서의 판 번호는 그대로다(결정 26)
    }

    #[test]
    fn the_stale_fetch_notice_still_applies_to_a_copy() {
        let mut fx = fixture();
        register_copy(&mut fx, "demo-copy", Some("main"));
        let (_, full) = make_copy(&fx, "demo-copy", false);
        write_status(&fx, vec![synced("demo-copy")]);
        let out = run_when_free(&fx).unwrap();
        let git = by_name(&out.personal, "demo-copy").git.as_ref().unwrap();
        let fetched = git.fetched_at.expect("가지의 기록에서 읽은 받아 온 때"); // 손으로 받은 때다. 아래는 그 값에서 센 날로만 본다(시계를 읽지 않는다)
        let text = |days: i64| {
            crate::output::render_text(
                &out.personal,
                fetched + chrono::Duration::days(days) + chrono::Duration::hours(1),
            )
        };
        let row = format!("demo-copy: 기준 main · {}", &full[..7]);
        assert!(
            text(8).contains(&format!("{row} · 받아 둔 지 8일")),
            "{}",
            text(8)
        );
        assert!(
            text(7).contains(&row) && !text(7).contains("받아 둔 지"),
            "{}",
            text(7)
        ); // 꼭 7일은 적지 않는다(지금의 규칙 그대로)
        assert_eq!(
            crate::report::fetch_age(
                git.from,
                git.fetched_at,
                fetched + chrono::Duration::days(30)
            ),
            Some(Some(30))
        );
    }

    #[test]
    fn the_check_never_writes_under_copies_or_the_status_file() {
        let mut fx = fixture();
        for (name, base) in [
            ("demo-ok", Some("main")),
            ("demo-nobranch", Some("demo-none")),
            ("demo-new", None),
            ("demo-empty", None),
        ] {
            register_copy(&mut fx, name, base);
        }
        for name in ["demo-ok", "demo-nobranch", "demo-new"] {
            make_copy(&fx, name, false);
        }
        std::fs::create_dir_all(copy_place(&fx, "demo-empty")).unwrap(); // demo-empty는 .git이 없는 자리
        // 풀림(demo-ok), 풀리지 않음(demo-nobranch, demo-empty), 줄 없음(demo-new). 그리고 다른 설정의 것과 깨진 것
        write_status(
            &fx,
            vec![
                synced("demo-ok"),
                copy_line(
                    "demo-nobranch",
                    Some(copy_url("demo-nobranch")),
                    Some(Reason::NoBranch),
                ),
                synced("demo-empty"),
            ],
        );
        let ours = std::fs::read(status_file(&fx)).unwrap();
        let foreign = String::from_utf8(ours.clone())
            .unwrap()
            .replace("/config.toml", "/other.toml")
            .into_bytes();
        assert_ne!(foreign, ours);
        for (i, bytes) in [ours, foreign, b"{ not json".to_vec()]
            .into_iter()
            .enumerate()
        {
            std::fs::write(status_file(&fx), &bytes).unwrap();
            let before = snapshot(&fx.data.join("copies"));
            run_when_free(&fx).unwrap();
            assert!(
                snapshot(&fx.data.join("copies")) == before,
                "{i}: copies 아래가 달라졌다"
            );
            assert_eq!(std::fs::read(status_file(&fx)).unwrap(), bytes, "{i}");
        }
        assert!(!fx.data.join("copies-trash").exists() && !fx.data.join("copy-home").exists()); // 지우는 길과 임시 HOME도 만들지 않는다
    }
}
