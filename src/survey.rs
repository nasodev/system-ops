// 이 장비를 읽기만 해서 장비 항목으로 등록할 만한 것을 찾고 세 묶음으로 추천합니다. (설계 7.2)
// 네트워크를 쓰지 않고, 아무것도 쓰지 않고, 프로그램을 실행하지 않습니다.
// git은 로컬 읽기 명령만 부릅니다(inspect_git). 도구 저장소 안의 파일은 열지 않습니다.
// 홈 폴더와 환경 변수 값은 부르는 쪽이 넘깁니다. 경고와 까닭 글에는 경로를 넣지 않습니다. 경로는 후보의 path 칸에만 있습니다.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Serialize;
use ts_rs::TS;

use crate::config::{Config, ItemConfig, ItemKind};
use crate::discover::discover_projects;
use crate::exec::find_in_path;
use crate::folder::{FolderRemote, inspect_git};
use crate::model::Scope;
use crate::paths::{FolderKey, collapse_home_with, expand_tilde_with};
use crate::plugins::claude::{
    InstallRecord, claude_dir, marketplace_dir, read_install_record, scope_for, split_key,
};
use crate::plugins::skill::{SkillLock, installed_dir, read_skill_lock};
use crate::registry::name_problem;
use crate::rules::program::{ProgramSource, ProgramSources};

// 조사가 아는 프로그램입니다. (지금의 8개와 pm2)
pub const KNOWN_PROGRAMS: &[&str] = &[
    "claude", "codex", "node", "python3", "git", "docker", "rustc", "gh", "pm2",
];

const NO_DEVICE_NOTE: &str = "이 장비를 등록해야 점검됩니다";
const NO_SOURCE_NOTE: &str = "최신을 읽는 곳을 모릅니다. 깔린 버전만 보입니다";
const OWN_SKILL_NOTE: &str = "직접 만든 폴더라 올릴 원본이 없습니다";
const NOT_GIT_NOTE: &str = "git 저장소가 아니라 견줄 원본이 없습니다";
const SAME_TOOL_NAME: &str = "같은 이름의 도구가 이미 있습니다";
const SAME_CANDIDATE_NAME: &str =
    "같은 이름의 도구 후보가 또 있습니다. 새 도구에서 이름을 정해 등록하세요";
const KEPT_PLUGIN_NAME: &str = "같은 이름의 옛 [[plugins]] 항목이 설정에 남아 있습니다";
const UNUSABLE_FOLDER_NAME: &str =
    "폴더 이름을 항목 이름으로 쓸 수 없습니다. 새 도구에서 이름을 정해 등록하세요";
const CLAUDE_WARNING: &str = "Claude 설치 기록을 읽지 못해 Claude 플러그인을 추천하지 못했습니다";
const SKILL_WARNING: &str = "스킬 설치 기록을 읽지 못해 스킬을 추천하지 못했습니다";

// 조사가 읽는 홈 폴더와 환경 변수 값입니다. 환경 변수는 부르는 쪽(main.rs, 화면 서버의 처리기)이 읽어 넘깁니다.
pub struct SurveyEnv<'a> {
    pub home: &'a Path,
    // CLAUDE_CONFIG_DIR
    pub claude_env: Option<OsString>,
    // CODEX_HOME
    pub codex_env: Option<OsString>,
    // PATH
    pub path_env: Option<OsString>,
}

// 후보의 묶음입니다. (JSON에서는 "upgradable", "noRemote", "notTarget")
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum CandidateGroup {
    // 올릴 수 있음: 원본을 압니다.
    Upgradable,
    // 원격이 없음: git 저장소인데 원격이 없습니다. 등록하면 깔린 버전만 보입니다.
    NoRemote,
    // 대상 아님: git 저장소가 아닌 폴더입니다. 목록에만 나오고 등록하지 않습니다.
    NotTarget,
}

// 등록할 만한 장비 항목 하나입니다.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ItemCandidate {
    pub kind: ItemKind,
    pub name: String,
    pub group: CandidateGroup,
    // 숨길 때 쓰는 글입니다. 도구는 path, 그 밖은 name
    pub key: String,
    // 구분의 기본값입니다. 프로그램은 None
    pub scope: Option<Scope>,
    // 회사 목록의 것이라 구분을 고를 수 없습니다.
    pub scope_locked: bool,
    // 도구: 폴더(홈 아래는 `~/…`)
    pub path: Option<String>,
    // 도구: 견줄 원격의 이름
    pub remote_name: Option<String>,
    // 도구: 그 원격의 주소(사용자 정보를 가린 값)
    pub remote: Option<String>,
    // 도구: 딸린 스킬 수
    pub skills: u32,
    // 대상이 아닌 까닭, 또는 알아 둘 것
    pub note: Option<String>,
    // 등록할 수 없는 까닭
    pub cannot_register: Option<String>,
    pub hidden: bool,
}

impl ItemCandidate {
    // 이름이 숨길 때 쓰는 글이고, 나머지 칸은 비어 있는 후보입니다.
    fn new(
        kind: ItemKind,
        name: &str,
        group: CandidateGroup,
        scope: Option<Scope>,
    ) -> ItemCandidate {
        ItemCandidate {
            kind,
            name: name.to_string(),
            group,
            key: name.to_string(),
            scope,
            scope_locked: false,
            path: None,
            remote_name: None,
            remote: None,
            skills: 0,
            note: None,
            cannot_register: None,
            hidden: false,
        }
    }
}

// 조사 결과입니다. 화면과 명령에만 보이고 어디에도 저장하지 않습니다.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Survey {
    // 묶음 순(올릴 수 있음, 원격이 없음, 대상 아님) → 종류 순 → 이름 순입니다. 숨긴 것도 hidden: true로 넣습니다.
    pub candidates: Vec<ItemCandidate>,
    // 찾을 수 없었던 도구를 찾을 폴더입니다. 적힌 그대로입니다.
    pub missing_roots: Vec<String>,
    pub warnings: Vec<String>,
}

// 이 장비를 조사합니다. 이미 등록한 항목(도구는 폴더로 견줌)과 프로젝트로 등록한 폴더는 뺍니다.
pub fn survey(cfg: &Config, env: &SurveyEnv) -> Survey {
    let mut warnings = Vec::new();
    let mut found: Vec<Found> = programs(cfg, env).into_iter().map(Found::plain).collect();
    if cfg.claude.enabled {
        let claude = claude_candidates(cfg, env, &mut warnings);
        found.extend(claude.into_iter().map(Found::plain));
    }
    let record = recorded_skills(env.home);
    if record.is_none() {
        warnings.push(SKILL_WARNING.to_string());
    }
    let skills = SkillContext::new(env.home, record);
    found.extend(skills.recorded.iter().map(|name| {
        Found::plain(ItemCandidate::new(
            ItemKind::Skill,
            name,
            CandidateGroup::Upgradable,
            Some(Scope::Company),
        ))
    }));

    let mut seeds: BTreeMap<PathBuf, Seed> = BTreeMap::new();
    let mut missing_roots = Vec::new();
    // 도구를 찾을 폴더를 먼저 봐서, 같은 저장소를 링크로도 찾았을 때 적힌 꼴의 폴더가 보이게 합니다.
    for root in &cfg.item_suggest.roots {
        let Ok(dirs) = discover_projects(&expand_tilde_with(root, env.home)) else {
            missing_roots.push(root.clone());
            continue;
        };
        for dir in dirs {
            // 홈 폴더(홈의 위 폴더를 적었을 때)는 대상 아님으로도 내지 않습니다.
            if skills.home.is_home_or_above(&dir.abs_path) {
                continue;
            }
            if dir.abs_path.join(".git").exists() {
                add_seed(&mut seeds, dir.abs_path, true, None);
            } else {
                found.push(not_git_tool(&skills.home, dir.abs_path));
            }
        }
    }
    // 스킬 폴더의 항목을 가립니다. 직접 만든 스킬은 이름으로 한 번만 냅니다.
    let mut own: BTreeSet<String> = BTreeSet::new();
    for dir in skill_dirs(cfg, env) {
        for (name, path) in skill_entries(&dir) {
            match skills.classify(&path) {
                None | Some(SkillEntry::Recorded) => {}
                Some(SkillEntry::Repo(repo)) => add_seed(&mut seeds, repo, false, Some(name)),
                Some(SkillEntry::Own) => {
                    own.insert(name);
                }
            }
        }
    }
    // 저장소마다 한 번만 살핍니다. `.git`이 있어도 제 저장소가 아니면(뿌리가 아님) 저장소가 아닌 폴더로 봅니다.
    // 살필 수 없는 폴더(git이 없는 등)는 건너뜁니다.
    for seed in seeds.into_values() {
        match inspect_git(&seed.folder) {
            Ok(info) if info.is_git && info.subdir.is_none() => {
                found.push(tool_candidate(cfg, &skills.home, seed, &info.remotes));
            }
            Ok(_) => {
                if seed.in_root {
                    found.push(not_git_tool(&skills.home, seed.folder));
                }
                own.extend(seed.skills);
            }
            Err(_) => {}
        }
    }
    // 스킬 기록을 읽지 못했으면 직접 만든 스킬을 하나도 내지 않습니다. 기록에 있는 이름을 모르면 복사해 깐 스킬 폴더와
    // 직접 만든 폴더를 가릴 수 없어서, 어느 것도 직접 만든 것으로 단정하지 않습니다. (SKILL_WARNING이 사정을 알립니다)
    if skills.unreadable {
        own.clear();
    }
    // 설치 기록에 있는 이름은 그 스킬의 것으로 봅니다. (복사해 깐 스킬 폴더)
    // 이름에 제어 문자가 있는 폴더는 내지 않습니다. (plain_name)
    let own = own
        .difference(&skills.recorded)
        .filter(|name| plain_name(name));
    found.extend(own.map(|name| {
        Found::plain(ItemCandidate {
            note: Some(OWN_SKILL_NOTE.to_string()),
            ..ItemCandidate::new(
                ItemKind::Skill,
                name,
                CandidateGroup::NotTarget,
                Some(Scope::Company),
            )
        })
    }));

    let mut candidates = finish(cfg, &skills.home, found);
    candidates.sort_by(|a, b| order(a).cmp(&order(b)));
    mark_shared_names(&mut candidates);
    Survey {
        candidates,
        missing_roots,
        warnings,
    }
}

// 이 장비의 도구 이름 → 그 저장소 안을 가리키는 스킬 폴더 링크의 수입니다. (등록 목록의 "스킬 N개")
// 스킬 폴더는 이 장비의 것이라 이 장비의 도구(Config::is_local_item)와만 견줍니다. 다른 장비의 도구에 적힌 폴더는
// 그 장비의 것입니다.
// 조사와 같은 규칙으로 가립니다. 링크가 하나도 없는 도구는 넣지 않습니다. git은 부르지 않습니다.
pub fn linked_skill_counts(cfg: &Config, env: &SurveyEnv) -> HashMap<String, u32> {
    let skills = SkillContext::new(env.home, recorded_skills(env.home));
    let tools: Vec<(&str, Vec<PathBuf>)> = cfg
        .items
        .iter()
        .filter(|item| item.kind == ItemKind::Tool && cfg.is_local_item(item))
        .filter_map(|item| Some((item.name.as_str(), folder_keys(&item.root_with(env.home)?))))
        .collect();
    let mut counts = HashMap::new();
    for dir in skill_dirs(cfg, env) {
        for (_, path) in skill_entries(&dir) {
            let Some(SkillEntry::Repo(repo)) = skills.classify(&path) else {
                continue;
            };
            let keys = folder_keys(&repo);
            let owner = tools
                .iter()
                .find(|(_, folder)| keys.iter().any(|key| folder.contains(key)));
            if let Some((name, _)) = owner {
                *counts.entry(name.to_string()).or_insert(0) += 1;
            }
        }
    }
    counts
}

// 후보 하나와, 같은 폴더인지 견줄 때 쓰는 폴더입니다. (도구만 폴더가 있습니다)
struct Found {
    candidate: ItemCandidate,
    folder: Option<PathBuf>,
}

impl Found {
    fn plain(candidate: ItemCandidate) -> Found {
        Found {
            candidate,
            folder: None,
        }
    }
}

// 홈 폴더를 적힌 꼴과 실제 경로(링크를 푼 꼴) 둘로 들고 있습니다. 링크를 따라간 경로는 실제 경로라서 실제 홈과 견줍니다.
struct Home<'a> {
    given: &'a Path,
    real: PathBuf,
}

impl<'a> Home<'a> {
    fn new(given: &'a Path) -> Home<'a> {
        Home {
            given,
            real: std::fs::canonicalize(given).unwrap_or_else(|_| given.to_path_buf()),
        }
    }

    // 폴더를 보일 글로 만듭니다. 홈 아래면 `~/…` 꼴입니다. 실제 경로로 적힌 것도 적힌 홈 아래로 옮겨 줄입니다.
    fn show(&self, path: &Path) -> String {
        let path = match path.strip_prefix(&self.real) {
            Ok(rest) => self.given.join(rest),
            Err(_) => path.to_path_buf(),
        };
        collapse_home_with(&path.to_string_lossy(), self.given)
    }

    // 홈 폴더이거나 그 위의 폴더인지 봅니다. 그런 폴더는 홈이 git 저장소여도 도구로 보지 않습니다. (설계가 맡긴 것 8번)
    // 도구 후보나 그 씨앗이 생기는 모든 곳(도구를 찾을 폴더, 스킬 폴더의 진짜 폴더, 링크를 따라 올라가기)이 이것으로 거릅니다.
    // 적힌 꼴과 링크를 푼 실제 경로를 모두 견줍니다.
    fn is_home_or_above(&self, dir: &Path) -> bool {
        folder_keys(dir)
            .iter()
            .any(|key| self.real.starts_with(key) || self.given.starts_with(key))
    }
}

// 같은 폴더인지 견줄 때 쓰는 꼴들입니다. 적힌 꼴과, 링크를 푼 실제 경로(있을 때)입니다.
fn folder_keys(path: &Path) -> Vec<PathBuf> {
    let mut keys = vec![path.to_path_buf()];
    if let Ok(real) = std::fs::canonicalize(path)
        && real != path
    {
        keys.push(real);
    }
    keys
}

// PATH에 있는 아는 프로그램입니다. 실행하지 않고 파일만 봅니다.
// 이 장비가 없으면 등록해야 점검된다고 알리고, 코드가 최신을 읽는 곳을 모르는 프로그램(지금은 git)은
// 깔린 버전만 보인다고 알립니다. 둘 다면 그 차례로 `. `로 잇습니다.
// 옮기지 않고 설정에 그대로 둔 옛 실행 파일 플러그인([[plugins]])과 이름이 같은 것에는 등록할 수 없는 까닭을 답니다.
// (그 이름의 프로그램 등록은 거절됩니다. manage::add_item)
fn programs(cfg: &Config, env: &SurveyEnv) -> Vec<ItemCandidate> {
    let no_device = cfg.this_device().is_none();
    let sources = ProgramSources::default();
    KNOWN_PROGRAMS
        .iter()
        .filter(|name| find_in_path(name, env.path_env.as_deref()))
        .map(|name| {
            let notes: Vec<&str> = [
                no_device.then_some(NO_DEVICE_NOTE),
                (sources.pick(name, None) == ProgramSource::Unknown).then_some(NO_SOURCE_NOTE),
            ]
            .into_iter()
            .flatten()
            .collect();
            let kept = cfg.kept_plugin(ItemKind::Program, name).is_some();
            ItemCandidate {
                note: (!notes.is_empty()).then(|| notes.join(". ")),
                cannot_register: kept.then(|| KEPT_PLUGIN_NAME.to_string()),
                ..ItemCandidate::new(ItemKind::Program, name, CandidateGroup::Upgradable, None)
            }
        })
        .collect()
}

// Claude 설치 기록의 플러그인과, 그 플러그인들이 쓰는 마켓플레이스 가운데 폴더가 git 저장소인 것입니다.
// 구분의 기본값은 등록과 같은 규칙(마켓플레이스 목록으로 정하는 scope_for, 마켓플레이스가 없으면 회사)이고,
// 회사 목록의 마켓플레이스와 거기서 받은 플러그인은 구분을 고를 수 없습니다.
fn claude_candidates(
    cfg: &Config,
    env: &SurveyEnv,
    warnings: &mut Vec<String>,
) -> Vec<ItemCandidate> {
    let dir = claude_dir(&cfg.claude, env.claude_env.clone(), env.home);
    let plugins = match read_install_record(&dir) {
        InstallRecord::Missing => return Vec::new(),
        InstallRecord::Unreadable => {
            warnings.push(CLAUDE_WARNING.to_string());
            return Vec::new();
        }
        InstallRecord::Read { plugins, .. } => plugins,
    };
    // 마켓플레이스가 없는 키(`@`가 없음)는 모르는 것이라 회사입니다. (설계 7.1 "모르면 회사")
    let candidate = |kind: ItemKind, name: &str, market: Option<&str>| ItemCandidate {
        scope_locked: cfg.company_locked(&ItemConfig::new(kind, name)),
        ..ItemCandidate::new(
            kind,
            name,
            CandidateGroup::Upgradable,
            Some(match market {
                Some(market) => scope_for(&cfg.claude, market),
                None => Scope::Company,
            }),
        )
    };
    let markets: BTreeSet<&str> = plugins
        .iter()
        .filter_map(|plugin| split_key(&plugin.key).1)
        .collect();
    let mut out: Vec<ItemCandidate> = plugins
        .iter()
        .map(|plugin| {
            candidate(
                ItemKind::ClaudePlugin,
                &plugin.key,
                split_key(&plugin.key).1,
            )
        })
        .collect();
    out.extend(
        markets
            .into_iter()
            .filter(|market| {
                marketplace_dir(&dir, market).is_some_and(|path| path.join(".git").exists())
            })
            .map(|market| candidate(ItemKind::Marketplace, market, Some(market))),
    );
    out
}

// 스킬 기록에 있는 이름들입니다. 기록 파일이 없으면 빈 목록, 읽지 못했으면 None입니다.
fn recorded_skills(home: &Path) -> Option<BTreeSet<String>> {
    match read_skill_lock(home) {
        SkillLock::Missing => Some(BTreeSet::new()),
        SkillLock::Unreadable => None,
        SkillLock::Read(records) => Some(records.into_iter().map(|record| record.name).collect()),
    }
}

// 스킬 폴더들입니다. Claude 설정 폴더의 skills는 [claude] enabled일 때만 봅니다.
// Codex는 CODEX_HOME이 있으면 그 아래, 없으면 홈의 .codex 아래입니다.
fn skill_dirs(cfg: &Config, env: &SurveyEnv) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg.claude.enabled {
        dirs.push(claude_dir(&cfg.claude, env.claude_env.clone(), env.home).join("skills"));
    }
    let codex = match &env.codex_env {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => env.home.join(".codex"),
    };
    dirs.push(codex.join("skills"));
    dirs
}

// 스킬 폴더 안의 항목들을 이름 순으로 줍니다. `.`으로 시작하는 것과 UTF-8이 아닌 이름은 뺍니다. 폴더가 없으면 비어 있습니다.
fn skill_entries(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<(String, PathBuf)> = read
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            (!name.starts_with('.')).then(|| (name, entry.path()))
        })
        .collect();
    entries.sort();
    entries
}

// 스킬 폴더 안의 항목 하나를 가린 결과입니다.
enum SkillEntry {
    // 스킬 기록에 있는 스킬을 가리킵니다. 그 스킬의 것이라 따로 후보를 내지 않습니다.
    Recorded,
    // 이 저장소 안을 가리키거나, 그 자체가 저장소입니다.
    Repo(PathBuf),
    // 직접 만든 스킬입니다.
    Own,
}

// 스킬 폴더의 항목을 가릴 때 쓰는 것들입니다.
struct SkillContext<'a> {
    home: Home<'a>,
    // 스킬이 설치되는 폴더의 실제 경로입니다.
    installed: PathBuf,
    recorded: BTreeSet<String>,
    // 스킬 기록을 읽지 못했는지입니다. (기록 파일이 없는 것과 다릅니다)
    unreadable: bool,
}

impl<'a> SkillContext<'a> {
    // record는 recorded_skills의 값입니다. None(읽지 못함)이면 기록에 있는 이름은 모르는 것으로 둡니다.
    fn new(home: &'a Path, record: Option<BTreeSet<String>>) -> SkillContext<'a> {
        let home = Home::new(home);
        let installed = std::fs::canonicalize(installed_dir(home.given))
            .unwrap_or_else(|_| installed_dir(&home.real));
        SkillContext {
            home,
            installed,
            unreadable: record.is_none(),
            recorded: record.unwrap_or_default(),
        }
    }

    // 스킬 기록을 읽지 못했는데 항목이 설치 폴더 안으로 풀리는지입니다. 그런 항목은 기록에 있는 스킬일 수 있어서
    // 직접 만든 것으로 단정하지 않고 건너뜁니다. (기록 파일이 없으면 지금처럼 가립니다)
    fn maybe_recorded(&self, path: &Path) -> bool {
        self.unreadable
            && std::fs::canonicalize(path).is_ok_and(|real| real.starts_with(&self.installed))
    }

    // 항목 하나를 가립니다. 깨진 링크와, 폴더도 폴더를 가리키는 링크도 아닌 것은 None입니다(건너뜁니다).
    // 스킬 기록을 읽지 못했을 때 설치 폴더 안으로 풀리는 항목도 None입니다. (maybe_recorded)
    fn classify(&self, path: &Path) -> Option<SkillEntry> {
        // symlink_metadata는 링크 자체의 정보를 봅니다.
        let meta = path.symlink_metadata().ok()?;
        if self.maybe_recorded(path) {
            return None;
        }
        if !meta.file_type().is_symlink() {
            // 홈 폴더(스킬 폴더가 홈의 위에 있을 때)는 건너뜁니다.
            if !meta.is_dir() || self.home.is_home_or_above(path) {
                return None;
            }
            // 진짜 폴더는 그 폴더에 `.git`이 있을 때만 저장소입니다. (위쪽의 저장소는 보지 않습니다)
            return Some(if path.join(".git").exists() {
                SkillEntry::Repo(path.to_path_buf())
            } else {
                SkillEntry::Own
            });
        }
        // 링크를 끝까지 따라간 실제 경로입니다. 깨졌거나 서로를 가리키는 링크면 오류입니다.
        let target = std::fs::canonicalize(path).ok()?;
        if !target.is_dir() {
            return None;
        }
        let recorded = target.parent() == Some(self.installed.as_path())
            && target
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| self.recorded.contains(name));
        if recorded {
            return Some(SkillEntry::Recorded);
        }
        // 위로 올라가며 `.git`이 있는 폴더를 찾습니다. 홈 폴더와 그 위는 보지 않습니다. (홈이 저장소여도 홈은 도구가 아닙니다)
        let repo = target
            .ancestors()
            .take_while(|dir| !self.home.is_home_or_above(dir))
            .find(|dir| dir.join(".git").exists());
        Some(match repo {
            Some(repo) => SkillEntry::Repo(repo.to_path_buf()),
            None => SkillEntry::Own,
        })
    }
}

// 도구 후보가 될 저장소 폴더 하나입니다. (실제 경로로 한 번만 둡니다)
struct Seed {
    // 처음 찾은 꼴의 폴더입니다. 링크로 찾았으면 실제 경로입니다.
    folder: PathBuf,
    // 도구를 찾을 폴더 바로 아래에서 찾았는지입니다.
    in_root: bool,
    // 이 저장소 안을 가리키는 스킬 폴더 항목의 이름입니다. (딸린 스킬)
    skills: Vec<String>,
}

fn add_seed(
    seeds: &mut BTreeMap<PathBuf, Seed>,
    folder: PathBuf,
    in_root: bool,
    skill: Option<String>,
) {
    let key = std::fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
    let seed = seeds.entry(key).or_insert_with(|| Seed {
        folder,
        in_root: false,
        skills: Vec::new(),
    });
    seed.in_root |= in_root;
    seed.skills.extend(skill);
}

// 이름(폴더 이름)과 보일 폴더를 채운 도구 후보입니다. 숨길 때 쓰는 글은 보일 폴더입니다.
fn folder_candidate(home: &Home, folder: &Path, group: CandidateGroup) -> ItemCandidate {
    let name = folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let shown = home.show(folder);
    ItemCandidate {
        key: shown.clone(),
        path: Some(shown),
        ..ItemCandidate::new(ItemKind::Tool, &name, group, Some(Scope::Company))
    }
}

// 도구를 찾을 폴더 아래의, git 저장소가 아닌 폴더입니다.
fn not_git_tool(home: &Home, folder: PathBuf) -> Found {
    Found {
        candidate: ItemCandidate {
            note: Some(NOT_GIT_NOTE.to_string()),
            ..folder_candidate(home, &folder, CandidateGroup::NotTarget)
        },
        folder: Some(folder),
    }
}

// git 저장소인 도구 후보입니다. 원격이 하나라도 있으면 올릴 수 있음, 없으면 원격이 없음입니다.
// 이름으로 가리는 것은 모두 등록이 줄 이름(폴더 이름의 앞뒤 공백을 뗀 것, manage::add_item)으로 봅니다.
// 후보에 보이는 이름과 폴더는 디스크에 있는 그대로입니다.
// 구분의 기본값은 등록과 같습니다. 설정에 그대로 둔 옛 git 플러그인과 이름이 같고 그 옛 항목의 폴더(path)가 이 후보의
// 폴더이면(Config::kept_tool: 등록처럼 paths::FolderKey로 견줌) 그 옛 항목에 적힌 구분이고, 아니면(이름만 같은 다른 폴더도) 회사입니다.
// 그 이름의 도구가 이 장비에 이미 등록돼 있으면 등록할 수 없는 까닭을 답니다.
// 그 이름을 등록의 이름 규칙(name_problem)이 거절하면 그 까닭이 앞섭니다. 이름을 따로 정하면 등록할 수 있습니다.
// 이 까닭은 여기서 달아서, 같은 이름의 후보가 또 있다는 까닭(mark_shared_names)이 대신하지 않습니다.
fn tool_candidate(cfg: &Config, home: &Home, seed: Seed, remotes: &[FolderRemote]) -> Found {
    let remote = default_remote(remotes);
    let group = match remote {
        Some(_) => CandidateGroup::Upgradable,
        None => CandidateGroup::NoRemote,
    };
    let base = folder_candidate(home, &seed.folder, group);
    // 등록이 줄 이름입니다.
    let name = base.name.trim();
    let clash = cfg.find_local_item(ItemKind::Tool, name).is_some();
    let kept_scope = cfg
        .kept_tool(name, &FolderKey::new(&seed.folder), home.given)
        .and_then(|entry| entry.scope());
    let cannot_register = if name_problem(name).is_some() {
        Some(UNUSABLE_FOLDER_NAME)
    } else {
        clash.then_some(SAME_TOOL_NAME)
    };
    Found {
        candidate: ItemCandidate {
            scope: kept_scope.or(base.scope),
            remote_name: remote.map(|r| r.name.clone()),
            remote: remote.map(|r| r.url.clone()),
            skills: u32::try_from(seed.skills.len()).unwrap_or(u32::MAX),
            cannot_register: cannot_register.map(str::to_string),
            ..base
        },
        folder: Some(seed.folder),
    }
}

// 도구가 견줄 원격입니다. origin → 하나뿐인 원격 → 이름 순 첫 원격입니다. (remotes는 이름 순입니다)
pub(crate) fn default_remote(remotes: &[FolderRemote]) -> Option<&FolderRemote> {
    remotes
        .iter()
        .find(|remote| remote.name == "origin")
        .or_else(|| remotes.first())
}

// 이미 등록한 항목과 프로젝트로 등록한 폴더를 빼고, 숨긴 것을 표시합니다.
// 도구의 폴더는 등록과 같은 규칙(paths::FolderKey)으로 견줍니다. 적힌 꼴이 달라도(`..`, 겹친 `/`, 링크를 지나는 경로)
// 같은 폴더면 같습니다.
// 폴더가 없는 후보는 이 장비의 항목(Config::find_local_item)과 종류와 이름으로 견줍니다. 후보는 이 장비에서 찾은 것이기 때문입니다.
fn finish(cfg: &Config, home: &Home, found: Vec<Found>) -> Vec<ItemCandidate> {
    // 이 장비의 도구로 등록한 폴더와 프로젝트로 등록한 폴더입니다. 다른 장비의 도구에 적힌 폴더는 그 장비의 것이라,
    // 이 장비에서 찾은 후보를 가리지 않습니다.
    let taken: Vec<FolderKey> = cfg
        .items
        .iter()
        .filter(|item| item.kind == ItemKind::Tool && cfg.is_local_item(item))
        .filter_map(|item| item.path.as_deref())
        .chain(cfg.projects.iter().filter_map(|p| p.path.as_deref()))
        .filter_map(|path| FolderKey::stored(path, home.given))
        .collect();
    // 숨긴 도구는 폴더로, 그 밖은 이름으로 견줍니다.
    let hidden_tools: Vec<FolderKey> = cfg
        .item_suggest
        .hidden
        .iter()
        .filter(|item| item.kind == ItemKind::Tool)
        .filter_map(|item| FolderKey::stored(&item.key, home.given))
        .collect();
    let hidden_names: Vec<(ItemKind, &str)> = cfg
        .item_suggest
        .hidden
        .iter()
        .filter(|item| item.kind != ItemKind::Tool)
        .map(|item| (item.kind, item.key.as_str()))
        .collect();
    found
        .into_iter()
        .filter_map(|f| {
            let mut candidate = f.candidate;
            candidate.hidden = match &f.folder {
                Some(folder) => {
                    // 폴더 이름에서 온 이름에 제어 문자가 있으면 내지 않습니다. (plain_name)
                    // 공백으로 끝나는 이름도 내지 않습니다. (ends_in_white_space)
                    if !plain_name(&candidate.name) || ends_in_white_space(&candidate.name) {
                        return None;
                    }
                    let key = FolderKey::new(folder);
                    if taken.iter().any(|t| t.same(&key)) {
                        return None;
                    }
                    hidden_tools.iter().any(|h| h.same(&key))
                }
                None => {
                    if cfg
                        .find_local_item(candidate.kind, &candidate.name)
                        .is_some()
                    {
                        return None;
                    }
                    hidden_names
                        .iter()
                        .any(|(kind, key)| *kind == candidate.kind && *key == candidate.key)
                }
            };
            Some(candidate)
        })
        .collect()
}

// 도구 후보의 이름은 폴더 이름이라 다른 폴더의 후보끼리 겹칠 수 있고, 두 번째 등록은 언제나 거절됩니다.
// 그래서 이름이 같은 도구 후보 가운데 숨기지 않은 것끼리, 조사의 차례(candidates의 차례)로 첫 것만 그대로 두고
// 뒤의 것에는 등록할 수 없는 까닭(SAME_CANDIDATE_NAME)을 답니다. 이미 까닭이 있는 것은 그대로 둡니다.
// 이름은 등록이 줄 이름(폴더 이름의 앞뒤 공백을 뗀 것)으로 견줍니다. ` demo-kit` 폴더와 `demo-kit` 폴더는 같은 이름입니다.
// 숨긴 후보는 그 까닭을 받지도, 남에게 주지도 않습니다. 대상 아님(git 저장소가 아닌 폴더)은 등록하지 않는 후보라 보지 않습니다.
fn mark_shared_names(candidates: &mut [ItemCandidate]) {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let tools = candidates
        .iter_mut()
        .filter(|c| c.kind == ItemKind::Tool && !c.hidden && c.group != CandidateGroup::NotTarget);
    for candidate in tools {
        if !seen.insert(candidate.name.trim().to_string()) && candidate.cannot_register.is_none() {
            candidate.cannot_register = Some(SAME_CANDIDATE_NAME.to_string());
        }
    }
}

// 폴더 이름에서 온 후보 이름(도구, 직접 만든 스킬)에 제어 문자가 없는지입니다. 있는 것은 후보로 내지 않습니다.
// 등록하면 이름이 보고서와 결과 이름에, 명령의 출력에 그대로 나가기 때문입니다. (등록도 그런 이름을 거절합니다)
fn plain_name(name: &str) -> bool {
    !name.chars().any(char::is_control)
}

// 폴더 이름이 공백으로 끝나는지입니다. 그런 폴더는 도구 후보로 내지 않습니다. (대상 아님 줄도)
// 등록과 숨기기는 받은 폴더의 앞뒤 공백을 떼므로 그 줄은 등록도 숨기기도 할 수 없고, 공백을 뗀 이름의 이웃 폴더가 있으면
// 그 폴더가 대신 등록되기 때문입니다. (공백은 str::trim이 떼는 유니코드 공백입니다)
fn ends_in_white_space(name: &str) -> bool {
    name.trim_end() != name
}

// 정렬 순서입니다. 묶음 → 종류(보고서의 순서) → 이름 → 숨길 때 쓰는 글
fn order(candidate: &ItemCandidate) -> (u8, usize, &str, &str) {
    let kind = ItemKind::ALL
        .iter()
        .position(|kind| *kind == candidate.kind)
        .unwrap_or(ItemKind::ALL.len());
    (candidate.group as u8, kind, &candidate.name, &candidate.key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DeviceEntry, HiddenItem, ItemConfig, ProjectConfig, Sources};
    use crate::model::{DeviceKind, Scope};
    use crate::testutil::{commit_all, git_cmd};
    use std::collections::BTreeMap;
    use std::os::unix::fs::{PermissionsExt, symlink};

    const LOCK: &str = r#"{"version":3,"skills":{"demo-skill":{"source":"demo/demo-skills","sourceType":"github",
 "skillPath":"skills/demo-skill/SKILL.md","skillFolderHash":"0123456789abcdef0123456789abcdef01234567"}}}"#;

    const INSTALLED: &str = r#"{"version":2,"plugins":{
        "a@demo-market":[{"version":"1.0.0"}],
        "b@free-market":[{"version":"1.0.0"}]
    }}"#;

    const OWN_NOTE: &str = "직접 만든 폴더라 올릴 원본이 없습니다";
    const NOT_GIT_NOTE: &str = "git 저장소가 아니라 견줄 원본이 없습니다";
    const CLAUDE_WARNING: &str =
        "Claude 설치 기록을 읽지 못해 Claude 플러그인을 추천하지 못했습니다";
    const SKILL_WARNING: &str = "스킬 설치 기록을 읽지 못해 스킬을 추천하지 못했습니다";

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn mkdir(path: &Path) {
        std::fs::create_dir_all(path).unwrap();
    }

    // 홈 아래 폴더를 git 저장소로 만듭니다. files를 커밋 하나로 담고 원격들을 답니다.
    fn repo(home: &Path, rel: &str, remotes: &[(&str, &str)], files: &[&str]) -> PathBuf {
        let dir = home.join(rel);
        mkdir(&dir);
        git_cmd(&dir, &["init", "-q"]);
        let mut all: Vec<(&str, &str)> = vec![("README.md", "demo")];
        all.extend(files.iter().map(|f| (*f, "demo")));
        commit_all(&dir, &all);
        for (name, url) in remotes {
            git_cmd(&dir, &["remote", "add", name, url]);
        }
        dir
    }

    // at 자리에 target을 가리키는 링크를 만듭니다.
    fn link(target: impl AsRef<Path>, at: &Path) {
        mkdir(at.parent().unwrap());
        symlink(target, at).unwrap();
    }

    // 실행 권한이 있는 가짜 프로그램입니다. 실행되면 표시 파일(marker)을 만듭니다.
    fn program(path: &Path, marker: &Path) {
        write(path, &format!("#!/bin/sh\ntouch '{}'\n", marker.display()));
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // 환경 변수는 하나도 없는 것으로 둡니다. (Claude 폴더는 홈의 .claude, Codex 폴더는 홈의 .codex)
    fn env(home: &Path) -> SurveyEnv<'_> {
        SurveyEnv {
            home,
            claude_env: None,
            codex_env: None,
            path_env: None,
        }
    }

    // 홈의 bin 폴더만 PATH에 둡니다.
    fn env_with_bin(home: &Path) -> SurveyEnv<'_> {
        SurveyEnv {
            path_env: Some(std::env::join_paths([home.join("bin")]).unwrap()),
            ..env(home)
        }
    }

    fn of_kind(s: &Survey, kind: ItemKind) -> Vec<&ItemCandidate> {
        s.candidates.iter().filter(|c| c.kind == kind).collect()
    }

    fn names(s: &Survey, kind: ItemKind) -> Vec<&str> {
        of_kind(s, kind).iter().map(|c| c.name.as_str()).collect()
    }

    fn find<'a>(s: &'a Survey, kind: ItemKind, name: &str) -> &'a ItemCandidate {
        s.candidates
            .iter()
            .find(|c| c.kind == kind && c.name == name)
            .unwrap_or_else(|| {
                panic!(
                    "{} {name} 후보가 없습니다: {:?}",
                    kind.as_str(),
                    s.candidates
                )
            })
    }

    fn tool(name: &str, path: &str) -> ItemConfig {
        ItemConfig {
            path: Some(path.to_string()),
            ..ItemConfig::new(ItemKind::Tool, name)
        }
    }

    fn project(name: &str, path: &str) -> ProjectConfig {
        ProjectConfig {
            name: name.to_string(),
            scope: Scope::Company,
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

    fn real(path: &Path) -> PathBuf {
        std::fs::canonicalize(path).unwrap()
    }

    #[test]
    fn recommends_known_installed_programs_only() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        for name in ["node", "demo-other"] {
            program(&h.join("bin").join(name), &h.join("ran"));
        }
        let mut cfg = Config::default();
        let s = survey(&cfg, &env_with_bin(h));
        assert_eq!(names(&s, ItemKind::Program), ["node"]);
        let node = find(&s, ItemKind::Program, "node");
        assert_eq!(node.group, CandidateGroup::Upgradable);
        assert_eq!(node.key, "node");
        assert_eq!(node.scope, None);
        assert!(!node.scope_locked);
        assert_eq!(node.path, None);

        // 프로그램으로 등록하면 후보에서 빠집니다.
        cfg.items.push(ItemConfig::new(ItemKind::Program, "node"));
        let s = survey(&cfg, &env_with_bin(h));
        assert!(names(&s, ItemKind::Program).is_empty(), "{s:?}");
        assert!(!h.join("ran").exists());
    }

    // 이 장비가 없으면 등록해야 점검된다고 알리고, 코드가 최신을 읽는 곳을 모르는 프로그램(git)은 깔린 버전만 보인다고 알립니다.
    #[test]
    fn program_note_when_this_device_is_missing() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        program(&h.join("bin/git"), &h.join("ran"));
        program(&h.join("bin/node"), &h.join("ran"));
        let mut cfg = Config::default();
        let s = survey(&cfg, &env_with_bin(h));
        assert_eq!(
            find(&s, ItemKind::Program, "git").note.as_deref(),
            Some("이 장비를 등록해야 점검됩니다. 최신을 읽는 곳을 모릅니다. 깔린 버전만 보입니다")
        );
        assert_eq!(
            find(&s, ItemKind::Program, "node").note.as_deref(),
            Some("이 장비를 등록해야 점검됩니다")
        );

        cfg.devices.push(DeviceEntry {
            name: "demo-mac".to_string(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: None,
        });
        cfg.this_device = Some("demo-mac".to_string());
        let s = survey(&cfg, &env_with_bin(h));
        assert_eq!(
            find(&s, ItemKind::Program, "git").note.as_deref(),
            Some("최신을 읽는 곳을 모릅니다. 깔린 버전만 보입니다")
        );
        assert_eq!(find(&s, ItemKind::Program, "node").note, None);
        assert!(!h.join("ran").exists());
    }

    // 옮기지 않고 둔 옛 회사 실행 파일 플러그인([[plugins]])과 이름이 같은 프로그램 후보에는 등록할 수 없는 까닭을 답니다.
    // (그 이름의 프로그램 등록은 거절됩니다) 그대로 둔 git 플러그인(도구가 될 것)과 이름이 같은 프로그램 후보는 그대로입니다.
    #[test]
    fn a_program_named_like_a_kept_old_plugin_cannot_be_registered() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        for name in ["gh", "node"] {
            program(&h.join("bin").join(name), &h.join("ran"));
        }
        // 이 장비를 정하지 않은 설정이라 회사 실행 파일 플러그인 gh는 설정에 그대로 남습니다.
        let file = h.join("config/config.toml");
        write(
            &file,
            r#"
[[plugins]]
name = "gh"
kind = "binary"
scope = "company"
command = "/opt/demo/bin/gh"

[[plugins]]
name = "node"
kind = "git"
scope = "personal"
path = "~/tools/node"
remote = "demo-remote"
sync_remote = "demo-remote"
"#,
        );
        let cfg = Config::load(&file).unwrap();
        assert_eq!(cfg.kept_plugins.len(), 2);
        let s = survey(&cfg, &env_with_bin(h));
        assert_eq!(names(&s, ItemKind::Program), ["gh", "node"]);
        assert_eq!(
            find(&s, ItemKind::Program, "gh").cannot_register.as_deref(),
            Some("같은 이름의 옛 [[plugins]] 항목이 설정에 남아 있습니다")
        );
        assert_eq!(find(&s, ItemKind::Program, "node").cannot_register, None);
        assert!(!h.join("ran").exists());
    }

    #[test]
    fn claude_candidates_and_default_scope() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        // solo는 마켓플레이스가 없는 키입니다.
        let installed = r#"{"version":2,"plugins":{
            "a@demo-market":[{"version":"1.0.0"}],
            "b@free-market":[{"version":"1.0.0"}],
            "solo":[{"version":"1.0.0"}]
        }}"#;
        write(&h.join(".claude/plugins/installed_plugins.json"), installed);
        repo(
            h,
            ".claude/plugins/marketplaces/demo-market",
            &[("origin", "https://example.com/demo/demo-market.git")],
            &[],
        );
        // git 저장소가 아닌 마켓플레이스 폴더는 후보가 아닙니다.
        mkdir(&h.join(".claude/plugins/marketplaces/free-market"));
        let mut cfg = Config::default();
        cfg.claude.company_marketplaces = vec!["demo-market".to_string()];
        cfg.claude.personal_marketplaces = vec!["free-market".to_string()];
        let s = survey(&cfg, &env(h));

        assert_eq!(
            names(&s, ItemKind::ClaudePlugin),
            ["a@demo-market", "b@free-market", "solo"]
        );
        let a = find(&s, ItemKind::ClaudePlugin, "a@demo-market");
        assert_eq!(a.group, CandidateGroup::Upgradable);
        assert_eq!(a.key, "a@demo-market");
        assert_eq!(a.scope, Some(Scope::Company));
        assert!(a.scope_locked);
        let b = find(&s, ItemKind::ClaudePlugin, "b@free-market");
        assert_eq!(b.scope, Some(Scope::Personal));
        assert!(!b.scope_locked);
        // 마켓플레이스를 모르면 회사입니다. 회사 목록의 것이 아니라 구분은 고를 수 있습니다.
        let solo = find(&s, ItemKind::ClaudePlugin, "solo");
        assert_eq!(solo.scope, Some(Scope::Company));
        assert!(!solo.scope_locked);

        assert_eq!(names(&s, ItemKind::Marketplace), ["demo-market"]);
        let market = find(&s, ItemKind::Marketplace, "demo-market");
        assert_eq!(market.group, CandidateGroup::Upgradable);
        assert_eq!(market.scope, Some(Scope::Company));
        assert!(market.scope_locked);
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);

        // 등록한 플러그인은 빠지고, 마켓플레이스는 설치된 플러그인이 쓰는 한 그대로 나옵니다.
        cfg.items
            .push(ItemConfig::new(ItemKind::ClaudePlugin, "a@demo-market"));
        let s = survey(&cfg, &env(h));
        assert_eq!(names(&s, ItemKind::ClaudePlugin), ["b@free-market", "solo"]);
        assert_eq!(names(&s, ItemKind::Marketplace), ["demo-market"]);
    }

    #[test]
    fn disabled_claude_surveys_no_claude_folder() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        write(&h.join(".claude/plugins/installed_plugins.json"), "{");
        repo(h, ".claude/plugins/marketplaces/demo-market", &[], &[]);
        repo(
            h,
            "tools/demo-kit",
            &[("origin", "https://example.com/demo/demo-kit.git")],
            &["skills/a/SKILL.md", "skills/b/SKILL.md"],
        );
        link(
            h.join("tools/demo-kit/skills/a"),
            &h.join(".claude/skills/a"),
        );
        link(
            h.join("tools/demo-kit/skills/b"),
            &h.join(".codex/skills/b"),
        );
        mkdir(&h.join(".claude/skills/mine"));
        let mut cfg = Config::default();
        cfg.claude.enabled = false;

        let s = survey(&cfg, &env(h));
        assert!(names(&s, ItemKind::ClaudePlugin).is_empty());
        assert!(names(&s, ItemKind::Marketplace).is_empty());
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        // Claude의 skills 폴더에 있는 링크와 폴더는 보지 않습니다. (Codex의 링크 하나만 셉니다)
        assert_eq!(find(&s, ItemKind::Tool, "demo-kit").skills, 1);
        assert!(names(&s, ItemKind::Skill).is_empty(), "{s:?}");

        // 켜면 같은 홈에서 경고가 나오고 Claude의 skills 폴더도 봅니다.
        cfg.claude.enabled = true;
        let s = survey(&cfg, &env(h));
        assert_eq!(s.warnings, [CLAUDE_WARNING]);
        assert_eq!(find(&s, ItemKind::Tool, "demo-kit").skills, 2);
        assert_eq!(names(&s, ItemKind::Skill), ["mine"]);
    }

    // 기록 파일을 읽을 수 없는 꼴로 만듭니다.
    fn spoil(file: &Path, shape: &str) {
        mkdir(file.parent().unwrap());
        match shape {
            "garbled" => std::fs::write(file, "{").unwrap(),
            "empty" => std::fs::write(file, "").unwrap(),
            "oversized" => {
                let big = format!(
                    r#"{{"plugins":{{}},"skills":{{}},"pad":"{}"}}"#,
                    "x".repeat(1024 * 1024 + 1)
                );
                std::fs::write(file, big).unwrap();
            }
            "folder" => mkdir(file),
            "fifo" => {
                let ok = std::process::Command::new("mkfifo")
                    .arg(file)
                    .status()
                    .unwrap()
                    .success();
                assert!(ok, "mkfifo");
            }
            "broken-link" => symlink(file.with_extension("gone"), file).unwrap(),
            _ => unreachable!(),
        }
    }

    #[test]
    fn unreadable_records_warn_without_paths() {
        for shape in [
            "garbled",
            "empty",
            "oversized",
            "folder",
            "fifo",
            "broken-link",
        ] {
            let t = tempfile::tempdir().unwrap();
            let h = t.path();
            spoil(&h.join(".claude/plugins/installed_plugins.json"), shape);
            spoil(&h.join(".agents/.skill-lock.json"), shape);
            let s = survey(&Config::default(), &env(h));
            assert!(names(&s, ItemKind::ClaudePlugin).is_empty(), "{shape}");
            assert!(names(&s, ItemKind::Skill).is_empty(), "{shape}");
            // 깨진 링크도 기록 읽기 층이 "읽지 못함"으로 보므로 다른 꼴과 같이 경고합니다.
            assert_eq!(s.warnings, [CLAUDE_WARNING, SKILL_WARNING], "{shape}");
            for warning in &s.warnings {
                assert!(!warning.contains(h.to_str().unwrap()), "{warning}");
                assert!(!warning.contains(real(h).to_str().unwrap()), "{warning}");
                assert!(!warning.contains('/'), "{warning}");
            }
        }
    }

    // 스킬 기록을 읽지 못하면 직접 만든 스킬을 하나도 내지 않습니다. 기록에 있는 이름을 모르면 설치 폴더(~/.agents/skills) 안을
    // 가리키는 항목도, 복사해 깐 스킬 폴더(링크가 아닌 진짜 폴더)도, 직접 만든 폴더도 서로 가릴 수 없어서 단정하지 않습니다.
    // 스킬 폴더의 링크로 찾았지만 저장소가 아닌 폴더에 딸린 스킬도 내지 않습니다. 경고는 그대로 나옵니다.
    // 기록 파일이 없으면 지금처럼 모두 직접 만든 스킬입니다.
    #[test]
    fn an_unreadable_skill_record_makes_no_own_skills_of_installed_ones() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        // 끝이 잘려 읽을 수 없는 기록입니다. 글에는 복사해 깐 스킬의 이름(copied-skill)이 있습니다.
        write(
            &h.join(".agents/.skill-lock.json"),
            r#"{"version":3,"skills":{"copied-skill":{"source":"demo/demo-skills","#,
        );
        write(&h.join(".agents/skills/demo-skill/SKILL.md"), "demo");
        link(
            h.join(".agents/skills/demo-skill"),
            &h.join(".claude/skills/demo-skill"),
        );
        write(&h.join(".claude/skills/copied-skill/SKILL.md"), "demo");
        write(&h.join(".claude/skills/mine/SKILL.md"), "demo");
        // `.git`이 있지만 git 저장소가 아닌 폴더 안을 가리키는 링크입니다. (도구가 되지 못해 딸린 스킬이 직접 만든 스킬로 넘어오는 길)
        mkdir(&h.join("notes/fake/.git"));
        write(&h.join("notes/fake/skills/seeded/SKILL.md"), "demo");
        link(
            h.join("notes/fake/skills/seeded"),
            &h.join(".codex/skills/seeded"),
        );
        let s = survey(&Config::default(), &env(h));
        assert_eq!(s.warnings, [SKILL_WARNING]);
        assert!(names(&s, ItemKind::Skill).is_empty(), "{s:?}");
        assert!(
            !s.candidates
                .iter()
                .any(|c| c.note.as_deref() == Some(OWN_NOTE)),
            "{s:?}"
        );

        // 기록 파일이 없을 때는 지금과 같습니다.
        std::fs::remove_file(h.join(".agents/.skill-lock.json")).unwrap();
        let s = survey(&Config::default(), &env(h));
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        assert_eq!(
            names(&s, ItemKind::Skill),
            ["copied-skill", "demo-skill", "mine", "seeded"]
        );
        for skill in of_kind(&s, ItemKind::Skill) {
            assert_eq!(skill.group, CandidateGroup::NotTarget, "{}", skill.name);
            assert_eq!(skill.note.as_deref(), Some(OWN_NOTE), "{}", skill.name);
        }
    }

    #[test]
    fn skill_candidates_come_from_the_lock() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        write(&h.join(".agents/.skill-lock.json"), LOCK);
        write(&h.join(".agents/skills/demo-skill/SKILL.md"), "demo");
        // 설치된 곳이 git 저장소 안이어도 기록에 있는 스킬은 스킬입니다.
        git_cmd(&h.join(".agents"), &["init", "-q"]);
        link(
            h.join(".agents/skills/demo-skill"),
            &h.join(".claude/skills/demo-skill"),
        );
        link(
            "../../.agents/skills/demo-skill",
            &h.join(".codex/skills/demo-skill"),
        );
        let mut cfg = Config::default();
        let s = survey(&cfg, &env(h));

        assert_eq!(of_kind(&s, ItemKind::Skill).len(), 1, "{s:?}");
        let skill = find(&s, ItemKind::Skill, "demo-skill");
        assert_eq!(skill.group, CandidateGroup::Upgradable);
        assert_eq!(skill.scope, Some(Scope::Company));
        assert_eq!(skill.key, "demo-skill");
        assert_eq!(skill.note, None);
        assert!(names(&s, ItemKind::Tool).is_empty(), "{s:?}");

        // 등록하면 빠지고, 그것을 가리키는 링크도 따로 나오지 않습니다.
        cfg.items
            .push(ItemConfig::new(ItemKind::Skill, "demo-skill"));
        let s = survey(&cfg, &env(h));
        assert!(s.candidates.is_empty(), "{s:?}");
    }

    #[test]
    fn linked_repository_becomes_a_tool_with_skill_count() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(
            h,
            "tools/demo-kit",
            &[(
                "origin",
                "https://demo-user:demo-pass@example.com/demo/demo-kit.git",
            )],
            &["skills/a/SKILL.md", "skills/b/SKILL.md"],
        );
        link(
            h.join("tools/demo-kit/skills/a"),
            &h.join(".claude/skills/a"),
        );
        link(
            h.join("tools/demo-kit/skills/a"),
            &h.join(".codex/skills/a"),
        );
        link("../../tools/demo-kit/skills/b", &h.join(".codex/skills/b"));
        let s = survey(&Config::default(), &env(h));

        assert_eq!(of_kind(&s, ItemKind::Tool).len(), 1, "{s:?}");
        let kit = find(&s, ItemKind::Tool, "demo-kit");
        assert_eq!(kit.path.as_deref(), Some("~/tools/demo-kit"));
        assert_eq!(kit.key, "~/tools/demo-kit");
        assert_eq!(kit.skills, 3);
        assert_eq!(kit.remote_name.as_deref(), Some("origin"));
        assert_eq!(
            kit.remote.as_deref(),
            Some("https://***@example.com/demo/demo-kit.git")
        );
        assert_eq!(kit.group, CandidateGroup::Upgradable);
        assert_eq!(kit.scope, Some(Scope::Company));
        assert_eq!(kit.cannot_register, None);
        // 딸린 스킬은 따로 나오지 않습니다.
        assert!(names(&s, ItemKind::Skill).is_empty(), "{s:?}");
    }

    #[test]
    fn own_made_skills_are_not_targets() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        write(&h.join(".claude/skills/mine/SKILL.md"), "demo");
        write(&h.join(".codex/skills/mine/SKILL.md"), "demo");
        write(&h.join("notes/linked/SKILL.md"), "demo");
        link(h.join("notes/linked"), &h.join(".codex/skills/linked"));
        // `.`으로 시작하는 것은 git 저장소여도 보지 않습니다.
        repo(h, ".codex/skills/.system", &[], &[]);
        let s = survey(&Config::default(), &env(h));

        assert_eq!(names(&s, ItemKind::Skill), ["linked", "mine"]);
        for name in ["linked", "mine"] {
            let skill = find(&s, ItemKind::Skill, name);
            assert_eq!(skill.group, CandidateGroup::NotTarget);
            assert_eq!(skill.note.as_deref(), Some(OWN_NOTE));
            assert_eq!(skill.key, name);
            assert_eq!(skill.path, None);
        }
        assert!(names(&s, ItemKind::Tool).is_empty(), "{s:?}");
        assert!(!s.candidates.iter().any(|c| c.name == ".system"));
    }

    #[test]
    fn env_values_choose_the_skill_folders() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        // 환경 변수가 가리키는 곳만 봅니다. 홈의 .claude와 .codex는 보지 않습니다.
        mkdir(&h.join("alt-claude/skills/from-claude"));
        mkdir(&h.join("alt-codex/skills/from-codex"));
        mkdir(&h.join(".claude/skills/home-claude"));
        mkdir(&h.join(".codex/skills/home-codex"));
        let e = SurveyEnv {
            claude_env: Some(h.join("alt-claude").into_os_string()),
            codex_env: Some(h.join("alt-codex").into_os_string()),
            ..env(h)
        };
        let s = survey(&Config::default(), &e);
        assert_eq!(names(&s, ItemKind::Skill), ["from-claude", "from-codex"]);
    }

    #[test]
    fn real_folder_with_git_is_a_tool() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(
            h,
            ".claude/skills/demo-own-repo",
            &[("origin", "git@example.com:demo/demo-own-repo.git")],
            &["SKILL.md"],
        );
        let s = survey(&Config::default(), &env(h));
        let own = find(&s, ItemKind::Tool, "demo-own-repo");
        assert_eq!(own.path.as_deref(), Some("~/.claude/skills/demo-own-repo"));
        assert_eq!(own.skills, 1);
        assert_eq!(own.group, CandidateGroup::Upgradable);
        assert_eq!(
            own.remote.as_deref(),
            Some("git@example.com:demo/demo-own-repo.git")
        );
        assert!(names(&s, ItemKind::Skill).is_empty(), "{s:?}");
    }

    #[test]
    fn home_repository_is_never_a_tool() {
        // 임시 폴더 안에 홈을 두어, 홈의 위 폴더를 도구를 찾을 폴더로 적을 수 있게 합니다.
        let t = tempfile::tempdir().unwrap();
        let h = &t.path().join("home");
        mkdir(h);
        // 홈 자체가 git 저장소이고, 아래 폴더의 파일까지 추적합니다.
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
        commit_all(
            h,
            &[
                ("notes/x/SKILL.md", "demo"),
                ("work/plain/a.txt", "demo"),
                (".codex/skills/mine/SKILL.md", "demo"),
            ],
        );
        link(h.join("notes/x"), &h.join(".claude/skills/x"));
        // 기록에 없는 설치 폴더를 가리키는 링크입니다.
        write(&h.join(".agents/skills/unknown/SKILL.md"), "demo");
        link(
            h.join(".agents/skills/unknown"),
            &h.join(".claude/skills/unknown"),
        );
        // 홈 자체를 가리키는 링크입니다.
        link(h, &h.join(".claude/skills/home"));
        // 홈 옆의 저장소입니다. 홈의 위 폴더를 도구를 찾을 폴더로 적으면 이것만 도구로 나옵니다.
        repo(t.path(), "demo-sibling", &[], &[]);
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/work".to_string(), t.path().to_str().unwrap().to_string()];
        let s = survey(&cfg, &env(h));

        // 홈은 도구 후보가 아니고, 대상 아님에도 나오지 않습니다.
        assert_eq!(
            names(&s, ItemKind::Tool),
            ["demo-sibling", "plain"],
            "{s:?}"
        );
        assert!(
            !s.candidates
                .iter()
                .any(|c| c.kind == ItemKind::Tool && c.name == "home"),
            "{s:?}"
        );
        let plain = find(&s, ItemKind::Tool, "plain");
        assert_eq!(plain.group, CandidateGroup::NotTarget);
        assert_eq!(plain.note.as_deref(), Some(NOT_GIT_NOTE));
        assert_eq!(plain.remote, None);
        assert_eq!(names(&s, ItemKind::Skill), ["home", "mine", "unknown", "x"]);
        for skill in of_kind(&s, ItemKind::Skill) {
            assert_eq!(skill.group, CandidateGroup::NotTarget, "{}", skill.name);
            assert_eq!(skill.note.as_deref(), Some(OWN_NOTE), "{}", skill.name);
        }
        assert!(!s.candidates.iter().any(|c| c.path.as_deref() == Some("~")));

        // 스킬 폴더 안의 진짜 폴더가 홈인 경우입니다. (Claude 설정 폴더 claude의 skills/home이 홈)
        let t = tempfile::tempdir().unwrap();
        let claude = t.path().join("claude");
        let h = &claude.join("skills/home");
        mkdir(h);
        git_cmd(h, &["init", "-q"]);
        commit_all(h, &[("a.txt", "demo")]);
        let e = SurveyEnv {
            claude_env: Some(claude.into_os_string()),
            ..env(h)
        };
        let s = survey(&Config::default(), &e);
        assert!(s.candidates.is_empty(), "{s:?}");
    }

    #[test]
    fn broken_links_are_skipped() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        link(h.join("nowhere"), &h.join(".claude/skills/gone"));
        link(h.join("nowhere"), &h.join(".codex/skills/gone"));
        // 서로를 가리키는 링크도 깨진 링크입니다.
        link(
            h.join(".codex/skills/loop-b"),
            &h.join(".codex/skills/loop-a"),
        );
        link(
            h.join(".codex/skills/loop-a"),
            &h.join(".codex/skills/loop-b"),
        );
        let s = survey(&Config::default(), &env(h));
        assert!(s.candidates.is_empty(), "{s:?}");
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
    }

    #[test]
    fn tool_roots_list_one_level() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(
            h,
            "tools/with-remote",
            &[("origin", "https://example.com/demo/with-remote.git")],
            &[],
        );
        repo(h, "tools/no-remote", &[], &[]);
        mkdir(&h.join("tools/plain"));
        repo(
            h,
            "tools/group/deep",
            &[("origin", "https://example.com/demo/deep.git")],
            &[],
        );
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string(), "~/gone".to_string()];
        let s = survey(&cfg, &env(h));

        assert_eq!(
            names(&s, ItemKind::Tool),
            ["with-remote", "no-remote", "group", "plain"]
        );
        let with = find(&s, ItemKind::Tool, "with-remote");
        assert_eq!(with.group, CandidateGroup::Upgradable);
        assert_eq!(with.path.as_deref(), Some("~/tools/with-remote"));
        assert_eq!(with.remote_name.as_deref(), Some("origin"));
        assert_eq!(with.skills, 0);
        let none = find(&s, ItemKind::Tool, "no-remote");
        assert_eq!(none.group, CandidateGroup::NoRemote);
        assert_eq!(none.remote_name, None);
        assert_eq!(none.remote, None);
        assert_eq!(none.note, None);
        for name in ["plain", "group"] {
            let c = find(&s, ItemKind::Tool, name);
            assert_eq!(c.group, CandidateGroup::NotTarget);
            assert_eq!(c.note.as_deref(), Some(NOT_GIT_NOTE));
            assert_eq!(c.path.as_deref(), Some(format!("~/tools/{name}").as_str()));
        }
        assert!(!s.candidates.iter().any(|c| c.name == "deep"));
        assert_eq!(s.missing_roots, ["~/gone"]);
    }

    // 폴더 이름에 제어 문자가 있으면 후보로 내지 않습니다. (어느 묶음의 도구 후보도, 직접 만든 스킬도)
    // 이름이 등록되면 보고서와 터미널에 그대로 나가기 때문입니다.
    #[test]
    fn folders_named_with_control_characters_are_skipped() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(h, "tools/demo\u{7}kit", &[], &[]);
        repo(
            h,
            "tools/demo\u{1b}[2Jremote",
            &[("origin", "https://example.com/demo/x.git")],
            &[],
        );
        mkdir(&h.join("tools/plain\u{7}"));
        repo(h, "tools/demo-ok", &[], &[]);
        // 스킬 폴더의 링크로 찾은 저장소의 이름에 제어 문자가 있습니다.
        repo(h, "elsewhere/linked\u{7}repo", &[], &["skills/s/SKILL.md"]);
        link(
            h.join("elsewhere/linked\u{7}repo/skills/s"),
            &h.join(".codex/skills/s"),
        );
        mkdir(&h.join(".claude/skills/own\u{1b}skill"));
        mkdir(&h.join(".claude/skills/mine"));
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        let s = survey(&cfg, &env(h));
        assert_eq!(names(&s, ItemKind::Tool), ["demo-ok"], "{s:?}");
        assert_eq!(names(&s, ItemKind::Skill), ["mine"], "{s:?}");
        assert!(
            !s.candidates
                .iter()
                .any(|c| c.name.chars().any(char::is_control)),
            "{s:?}"
        );
    }

    // 조사는 등록이 받을 수 없는 도구 후보를 내지 않습니다.
    // 폴더 이름이 공백으로 끝나면(어느 묶음이든) 후보로 내지 않습니다. 등록과 숨기기가 받은 폴더의 앞뒤 공백을 떼므로
    // 그 줄은 등록도 숨기기도 할 수 없고, 공백을 뗀 이름의 이웃 폴더가 대신 등록될 수 있기 때문입니다.
    // 폴더 이름을 이름 규칙이 거절하면(`:`) 등록할 수 없는 까닭을 달고, 같은 이름의 후보가 또 있어도 그 까닭이 남습니다.
    #[test]
    fn tool_candidates_registration_cannot_take_are_not_offered() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        let origin = [("origin", "https://example.com/demo/x.git")];
        repo(h, "tools/demo:kit", &origin, &[]);
        repo(h, "tools/demo-end ", &origin, &[]);
        repo(h, "tools/ ", &origin, &[]);
        // 원격이 없는 저장소이고, 끝이 전각 공백(U+3000)입니다. 등록이 떼는 공백은 유니코드 공백입니다.
        repo(h, "tools/demo-wide\u{3000}", &[], &[]);
        repo(h, "tools/demo-ok", &origin, &[]);
        // git 저장소가 아닌 폴더(대상 아님)도 공백으로 끝나면 내지 않고, `:`이 든 이름은 등록하지 않는 줄이라 까닭을 달지 않습니다.
        mkdir(&h.join("tools/plain-end "));
        mkdir(&h.join("tools/plain:dir"));
        // 다른 폴더에 같은 이름의 저장소가 또 있습니다.
        repo(h, "more/demo:kit", &[], &[]);
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string(), "~/more".to_string()];
        let s = survey(&cfg, &env(h));

        let reason = "폴더 이름을 항목 이름으로 쓸 수 없습니다. 새 도구에서 이름을 정해 등록하세요";
        let tools: Vec<(&str, CandidateGroup, Option<&str>)> = of_kind(&s, ItemKind::Tool)
            .iter()
            .map(|c| (c.name.as_str(), c.group, c.cannot_register.as_deref()))
            .collect();
        assert_eq!(
            tools,
            [
                ("demo-ok", CandidateGroup::Upgradable, None),
                ("demo:kit", CandidateGroup::Upgradable, Some(reason)),
                ("demo:kit", CandidateGroup::NoRemote, Some(reason)),
                ("plain:dir", CandidateGroup::NotTarget, None),
            ],
            "{s:?}"
        );
        assert_eq!(
            find(&s, ItemKind::Tool, "demo:kit").path.as_deref(),
            Some("~/tools/demo:kit")
        );
    }

    #[test]
    fn tool_repositories_are_read_through_git_only() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        let locked = repo(
            h,
            "tools/demo-locked",
            &[("origin", "https://example.com/demo/demo-locked.git")],
            &["package.json"],
        );
        // 들어갈 수는 있지만 안을 나열할 수 없는 폴더입니다. git 정보(.git)는 읽히지만, 폴더 안을 훑으면 실패합니다.
        let mode = |m: u32| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(m));
        mode(0o311).unwrap();
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        let s = survey(&cfg, &env(h));
        // 임시 폴더를 지울 수 있게 단언 전에 되돌립니다.
        mode(0o755).unwrap();
        let c = find(&s, ItemKind::Tool, "demo-locked");
        assert_eq!(c.group, CandidateGroup::Upgradable);
        assert_eq!(c.remote_name.as_deref(), Some("origin"));
        assert_eq!(
            c.remote.as_deref(),
            Some("https://example.com/demo/demo-locked.git")
        );
    }

    #[test]
    fn remote_pick_order() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        let url = |name: &str| format!("https://example.com/demo/{name}.git");
        repo(
            h,
            "tools/r1",
            &[("backup", &url("b1")), ("origin", &url("o1"))],
            &[],
        );
        repo(h, "tools/r2", &[("backup", &url("b2"))], &[]);
        repo(
            h,
            "tools/r3",
            &[("beta", &url("e3")), ("alpha", &url("a3"))],
            &[],
        );
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        let s = survey(&cfg, &env(h));
        let pick = |name: &str| {
            let c = find(&s, ItemKind::Tool, name);
            (c.remote_name.clone().unwrap(), c.remote.clone().unwrap())
        };
        assert_eq!(pick("r1"), ("origin".to_string(), url("o1")));
        assert_eq!(pick("r2"), ("backup".to_string(), url("b2")));
        assert_eq!(pick("r3"), ("alpha".to_string(), url("a3")));
    }

    // 설정에 그대로 둔 옛 git 플러그인의 폴더(path)이고 이름(폴더 이름)이 같은 도구 후보는 구분의 기본값이 그 옛 항목에 적힌
    // 구분입니다. (등록이 구분을 적지 않았을 때 쓰는 값과 같습니다) 옛 항목이 없는 이웃 저장소는 회사입니다.
    #[test]
    fn a_tool_candidate_named_like_a_kept_git_plugin_takes_its_scope() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        let url = |name: &str| format!("https://example.com/demo/{name}.git");
        repo(
            h,
            "tools/demo-tools",
            &[
                ("demo-remote", &url("demo-remote")),
                ("origin", &url("demo-tools")),
            ],
            &[],
        );
        repo(
            h,
            "tools/demo-other",
            &[("origin", &url("demo-other"))],
            &[],
        );
        // 견줄 원격이 다른 장비와 맞추던 원격과 같은 git 플러그인은 옮기지 않고 설정에 그대로 둡니다.
        let file = h.join("config/config.toml");
        write(
            &file,
            r#"
[item_suggest]
roots = ["~/tools"]

[[plugins]]
name = "demo-tools"
kind = "git"
scope = "personal"
path = "~/tools/demo-tools"
remote = "demo-remote"
sync_remote = "demo-remote"
"#,
        );
        let cfg = Config::load(&file).unwrap();
        assert_eq!(cfg.kept_plugins.len(), 1);
        assert!(cfg.items.is_empty());
        let s = survey(&cfg, &env(h));
        assert_eq!(names(&s, ItemKind::Tool), ["demo-other", "demo-tools"]);
        let kept = find(&s, ItemKind::Tool, "demo-tools");
        assert_eq!(kept.scope, Some(Scope::Personal));
        assert_eq!(kept.cannot_register, None);
        assert_eq!(
            find(&s, ItemKind::Tool, "demo-other").scope,
            Some(Scope::Company)
        );
    }

    // 그대로 둔 옛 git 플러그인과 이름(폴더 이름)만 같고 옛 항목의 폴더(path)가 아닌 저장소의 후보는 보통의 기본값(회사)입니다.
    // (등록도 그 폴더를 구분 없이 등록하면 회사입니다) 옛 항목의 폴더(`~/tools/demo-tools`)는 도구를 찾을 폴더 밖에 있습니다.
    #[test]
    fn a_tool_candidate_only_named_like_a_kept_git_plugin_keeps_the_usual_scope() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        let url = |name: &str| format!("https://example.com/demo/{name}.git");
        repo(
            h,
            "tools/demo-tools",
            &[
                ("demo-remote", &url("demo-remote")),
                ("origin", &url("demo-tools")),
            ],
            &[],
        );
        repo(h, "work/demo-tools", &[("origin", &url("demo-tools"))], &[]);
        // 견줄 원격이 다른 장비와 맞추던 원격과 같은 git 플러그인은 옮기지 않고 설정에 그대로 둡니다.
        let file = h.join("config/config.toml");
        write(
            &file,
            r#"
[item_suggest]
roots = ["~/work"]

[[plugins]]
name = "demo-tools"
kind = "git"
scope = "personal"
path = "~/tools/demo-tools"
remote = "demo-remote"
sync_remote = "demo-remote"
"#,
        );
        let cfg = Config::load(&file).unwrap();
        assert_eq!(cfg.kept_plugins.len(), 1);
        assert!(cfg.items.is_empty());
        let s = survey(&cfg, &env(h));
        assert_eq!(names(&s, ItemKind::Tool), ["demo-tools"]);
        let other = find(&s, ItemKind::Tool, "demo-tools");
        assert_eq!(other.path.as_deref(), Some("~/work/demo-tools"));
        assert_eq!(other.scope, Some(Scope::Company));
        assert_eq!(other.cannot_register, None);
    }

    // 도구를 찾을 폴더가 `~/tools`이고 옛 git 플러그인 demo-tools(개인)의 폴더(path)를 path로 적은 설정을 쓰고 읽습니다.
    // 견줄 원격이 다른 장비와 맞추던 원격과 같아 옮기지 않고 설정에 그대로 둡니다. path는 적힌 그대로 남습니다.
    fn load_with_kept_git(h: &Path, path: &str) -> Config {
        let file = h.join("config/config.toml");
        write(
            &file,
            &format!(
                r#"
[item_suggest]
roots = ["~/tools"]

[[plugins]]
name = "demo-tools"
kind = "git"
scope = "personal"
path = "{path}"
remote = "demo-remote"
sync_remote = "demo-remote"
"#
            ),
        );
        let cfg = Config::load(&file).unwrap();
        assert!(cfg.items.is_empty(), "{path}");
        assert_eq!(cfg.kept_plugins.len(), 1, "{path}");
        assert_eq!(cfg.kept_plugins[0].path(), Some(path));
        cfg
    }

    // 그대로 둔 옛 git 플러그인의 폴더(path)를 후보의 폴더(`~/tools/demo-tools`)와 다른 꼴로 적었어도(홈 아래 절대 경로,
    // 겹친 `/`, 끝의 `/`, `..`, 링크를 지나는 경로) 같은 폴더면 후보는 그 옛 항목의 구분(개인)입니다. 등록처럼 폴더로 견줍니다.
    #[test]
    fn a_tool_candidate_takes_the_kept_scope_from_any_spelling_of_its_folder() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        let url = |name: &str| format!("https://example.com/demo/{name}.git");
        repo(
            h,
            "tools/demo-tools",
            &[
                ("demo-remote", &url("demo-remote")),
                ("origin", &url("demo-tools")),
            ],
            &[],
        );
        link(h.join("tools"), &h.join("tools-link"));
        for spelling in [
            "{home}/tools/demo-tools",
            "~//tools/demo-tools",
            "~/tools/demo-tools/",
            "~/tools/../tools/demo-tools",
            "~/tools-link/demo-tools",
        ] {
            let path = spelling.replace("{home}", &h.to_string_lossy());
            let cfg = load_with_kept_git(h, &path);
            let s = survey(&cfg, &env(h));
            assert_eq!(names(&s, ItemKind::Tool), ["demo-tools"], "{spelling}");
            let kept = find(&s, ItemKind::Tool, "demo-tools");
            assert_eq!(
                kept.path.as_deref(),
                Some("~/tools/demo-tools"),
                "{spelling}"
            );
            assert_eq!(kept.scope, Some(Scope::Personal), "{spelling}");
        }
    }

    // 그대로 둔 옛 git 플러그인의 폴더(path)가 상대 경로(`tools/demo-tools`)로 적혀 있으면 어느 폴더도 아니라서(홈 아래로
    // 읽지 않습니다) 후보에 구분을 물려주지 않습니다. 후보는 보통의 기본값(회사)입니다. (등록도 같습니다)
    #[test]
    fn a_kept_git_plugin_with_a_relative_path_gives_a_tool_candidate_no_scope() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        let url = |name: &str| format!("https://example.com/demo/{name}.git");
        repo(
            h,
            "tools/demo-tools",
            &[
                ("demo-remote", &url("demo-remote")),
                ("origin", &url("demo-tools")),
            ],
            &[],
        );
        let cfg = load_with_kept_git(h, "tools/demo-tools");
        let s = survey(&cfg, &env(h));
        assert_eq!(names(&s, ItemKind::Tool), ["demo-tools"]);
        let candidate = find(&s, ItemKind::Tool, "demo-tools");
        assert_eq!(candidate.path.as_deref(), Some("~/tools/demo-tools"));
        assert_eq!(candidate.scope, Some(Scope::Company));
    }

    // 이름이 공백으로 시작하는 폴더의 후보도 등록이 적을 이름(폴더 이름의 앞뒤 공백을 뗀 것)으로 그대로 둔 옛 git 플러그인을 찾습니다.
    // ` demo-tools` 폴더는 demo-tools로 등록되어 옛 항목 demo-tools의 구분을 이으므로, 후보의 구분의 기본값도 그 구분(개인)입니다.
    // 후보의 이름과 폴더는 디스크에 있는 그대로 보입니다.
    #[test]
    fn a_folder_starting_with_white_space_takes_the_kept_scope_under_its_trimmed_name() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        let url = |name: &str| format!("https://example.com/demo/{name}.git");
        repo(
            h,
            "tools/ demo-tools",
            &[
                ("demo-remote", &url("demo-remote")),
                ("origin", &url("demo-tools")),
            ],
            &[],
        );
        // 견줄 원격이 다른 장비와 맞추던 원격과 같은 git 플러그인은 옮기지 않고 설정에 그대로 둡니다.
        let file = h.join("config/config.toml");
        write(
            &file,
            r#"
[item_suggest]
roots = ["~/tools"]

[[plugins]]
name = "demo-tools"
kind = "git"
scope = "personal"
path = "~/tools/ demo-tools"
remote = "demo-remote"
sync_remote = "demo-remote"
"#,
        );
        let cfg = Config::load(&file).unwrap();
        assert_eq!(cfg.kept_plugins.len(), 1);
        assert!(cfg.items.is_empty());
        let s = survey(&cfg, &env(h));
        assert_eq!(names(&s, ItemKind::Tool), [" demo-tools"], "{s:?}");
        let kept = find(&s, ItemKind::Tool, " demo-tools");
        assert_eq!(kept.scope, Some(Scope::Personal));
        assert_eq!(kept.cannot_register, None);
        assert_eq!(kept.path.as_deref(), Some("~/tools/ demo-tools"));
    }

    #[test]
    fn registered_and_project_folders_are_excluded() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        for name in ["a", "b", "c", "d", "e", "f", "g"] {
            repo(
                h,
                &format!("tools/{name}"),
                &[("origin", &format!("https://example.com/demo/{name}.git"))],
                &["skills/s/SKILL.md"],
            );
        }
        // 등록한 도구 a를 가리키는 링크도 a를 다시 내지 않습니다. (링크는 실제 경로로 풀립니다)
        link(h.join("tools/a/skills/s"), &h.join(".claude/skills/s"));
        link(h.join("tools"), &h.join("tools-link"));
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        // f는 없는 폴더를 지나는 `..`로, g는 링크를 지나는 경로로 손으로 적었습니다. 그래도 같은 폴더입니다.
        cfg.items = vec![
            tool("a", "~/tools/a"),
            tool("demo-b", h.join("tools/b/").to_str().unwrap()),
            tool("demo-f", "~/tools/nope/../f"),
        ];
        cfg.projects = vec![
            project("c", "~/tools/c"),
            project("d", real(&h.join("tools/d")).to_str().unwrap()),
            project("g", "~/tools-link//g"),
        ];
        let s = survey(&cfg, &env(h));
        assert_eq!(names(&s, ItemKind::Tool), ["e"]);
        assert!(names(&s, ItemKind::Skill).is_empty(), "{s:?}");
    }

    #[test]
    fn hidden_candidates_are_marked() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        write(&h.join(".claude/plugins/installed_plugins.json"), INSTALLED);
        for name in ["demo-kit", "other", "shown", "dotted", "linked"] {
            repo(h, &format!("tools/{name}"), &[], &[]);
        }
        link(h.join("tools"), &h.join("tools-link"));
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        cfg.item_suggest.hidden = vec![
            // 없는 폴더를 지나는 `..`와 겹친 `/`로, 링크를 지나는 경로로 적어도 같은 폴더입니다.
            HiddenItem {
                kind: ItemKind::Tool,
                key: "~/tools/nope/..//dotted".to_string(),
            },
            HiddenItem {
                kind: ItemKind::Tool,
                key: "~/tools-link/linked".to_string(),
            },
            HiddenItem {
                kind: ItemKind::Tool,
                key: "~/tools/demo-kit".to_string(),
            },
            HiddenItem {
                kind: ItemKind::ClaudePlugin,
                key: "a@demo-market".to_string(),
            },
            // 절대 경로(끝의 `/` 포함)로 적어도 같은 폴더입니다.
            HiddenItem {
                kind: ItemKind::Tool,
                key: format!("{}/", h.join("tools/other").display()),
            },
            // 종류가 다르면 같은 글이어도 숨기지 않습니다.
            HiddenItem {
                kind: ItemKind::Skill,
                key: "b@free-market".to_string(),
            },
        ];
        let s = survey(&cfg, &env(h));
        assert!(find(&s, ItemKind::Tool, "demo-kit").hidden);
        assert!(find(&s, ItemKind::Tool, "other").hidden);
        assert!(find(&s, ItemKind::Tool, "dotted").hidden);
        assert!(find(&s, ItemKind::Tool, "linked").hidden);
        assert!(find(&s, ItemKind::ClaudePlugin, "a@demo-market").hidden);
        assert!(!find(&s, ItemKind::Tool, "shown").hidden);
        assert!(!find(&s, ItemKind::ClaudePlugin, "b@free-market").hidden);
    }

    #[test]
    fn name_clash_is_explained() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(h, "tools/demo-kit", &[], &[]);
        repo(h, "tools/demo-free", &[], &[]);
        repo(h, "elsewhere/demo-kit", &[], &[]);
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        cfg.items = vec![tool("demo-kit", "~/elsewhere/demo-kit")];
        let s = survey(&cfg, &env(h));
        assert_eq!(
            find(&s, ItemKind::Tool, "demo-kit")
                .cannot_register
                .as_deref(),
            Some("같은 이름의 도구가 이미 있습니다")
        );
        assert_eq!(find(&s, ItemKind::Tool, "demo-free").cannot_register, None);
    }

    // 다른 장비에만 등록한 항목은 이 장비의 후보를 가리지 않습니다. 후보는 이 장비에서 찾은 것이라,
    // 이 장비의 항목(장비를 적지 않은 것도)과만 견줍니다.
    #[test]
    fn an_item_registered_only_on_another_device_leaves_the_candidate() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        program(&h.join("bin/node"), &h.join("ran"));
        repo(h, "tools/demo-kit", &[], &[]);
        let mut cfg = Config::default();
        cfg.devices.push(DeviceEntry {
            name: "demo-mac".to_string(),
            kind: DeviceKind::Pc,
            scope: Scope::Company,
            ssh: None,
        });
        cfg.devices.push(DeviceEntry {
            name: "demo-server".to_string(),
            kind: DeviceKind::Server,
            scope: Scope::Personal,
            ssh: Some("demo-server".to_string()),
        });
        cfg.this_device = Some("demo-mac".to_string());
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        for (device, programs, cannot_register) in [
            (Some("demo-server"), "node", None),
            (
                Some("demo-mac"),
                "",
                Some("같은 이름의 도구가 이미 있습니다"),
            ),
            (None, "", Some("같은 이름의 도구가 이미 있습니다")),
        ] {
            cfg.items = vec![
                ItemConfig {
                    device: device.map(str::to_string),
                    ..ItemConfig::new(ItemKind::Program, "node")
                },
                ItemConfig {
                    device: device.map(str::to_string),
                    ..tool("demo-kit", "~/elsewhere/demo-kit")
                },
            ];
            let s = survey(&cfg, &env_with_bin(h));
            assert_eq!(
                names(&s, ItemKind::Program).join(","),
                programs,
                "{device:?}"
            );
            assert_eq!(
                find(&s, ItemKind::Tool, "demo-kit")
                    .cannot_register
                    .as_deref(),
                cannot_register,
                "{device:?}"
            );
        }
        assert!(!h.join("ran").exists());
    }

    // 이름이 공백으로 시작하는 폴더의 후보는 등록이 적을 이름(폴더 이름의 앞뒤 공백을 뗀 것)으로 등록한 도구와 견줍니다.
    // ` demo-kit` 폴더는 demo-kit으로 등록되므로, 그 이름의 도구가 있으면 등록할 수 없는 까닭을 답니다.
    // 후보의 이름과 폴더는 디스크에 있는 그대로 보입니다.
    #[test]
    fn a_folder_starting_with_white_space_clashes_under_its_trimmed_name() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(
            h,
            "tools/ demo-kit",
            &[("origin", "https://example.com/demo/demo-kit.git")],
            &[],
        );
        repo(h, "elsewhere/demo-kit", &[], &[]);
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        cfg.items = vec![tool("demo-kit", "~/elsewhere/demo-kit")];
        let s = survey(&cfg, &env(h));
        assert_eq!(names(&s, ItemKind::Tool), [" demo-kit"], "{s:?}");
        let c = find(&s, ItemKind::Tool, " demo-kit");
        assert_eq!(
            c.cannot_register.as_deref(),
            Some("같은 이름의 도구가 이미 있습니다")
        );
        assert_eq!(c.group, CandidateGroup::Upgradable);
        assert_eq!(c.key, "~/tools/ demo-kit");
        assert_eq!(c.path.as_deref(), Some("~/tools/ demo-kit"));
    }

    // 등록한 도구와 이름이 같은 후보가 다른 폴더에 둘 있으면 둘 다 "같은 이름의 도구가 이미 있습니다"를 그대로 가집니다.
    // 뒤의 후보에 이미 있는 그 까닭을 "같은 이름의 도구 후보가 또 있습니다"로 바꾸지 않습니다. (mark_shared_names)
    #[test]
    fn candidates_named_like_a_registered_tool_both_keep_that_reason() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(h, "tools/demo-kit", &[], &[]);
        repo(h, "more/demo-kit", &[], &[]);
        repo(h, "elsewhere/demo-kit", &[], &[]);
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string(), "~/more".to_string()];
        cfg.items = vec![tool("demo-kit", "~/elsewhere/demo-kit")];
        let s = survey(&cfg, &env(h));
        let mut kits: Vec<(Option<&str>, Option<&str>)> = of_kind(&s, ItemKind::Tool)
            .into_iter()
            .filter(|c| c.name == "demo-kit")
            .map(|c| (c.path.as_deref(), c.cannot_register.as_deref()))
            .collect();
        kits.sort();
        let registered = Some("같은 이름의 도구가 이미 있습니다");
        assert_eq!(
            kits,
            [
                (Some("~/more/demo-kit"), registered),
                (Some("~/tools/demo-kit"), registered),
            ],
            "{s:?}"
        );
    }

    // 다른 폴더의 도구 후보 둘이 같은 이름(폴더 이름)이면, 숨기지 않은 것 가운데 조사의 차례로 첫 것만 그대로 두고
    // 뒤의 것에는 새 도구에서 이름을 정해 등록하라는 까닭을 답니다. 숨긴 후보는 그 까닭을 받지도, 남에게 주지도 않습니다.
    #[test]
    fn tool_candidates_sharing_a_name_are_explained() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(
            h,
            "tools/demo-kit",
            &[("origin", "https://example.com/demo/demo-kit.git")],
            &[],
        );
        repo(
            h,
            "elsewhere/demo-kit",
            &[("origin", "https://example.com/demo/other-kit.git")],
            &["skills/s/SKILL.md"],
        );
        link(
            h.join("elsewhere/demo-kit/skills/s"),
            &h.join(".codex/skills/s"),
        );
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        let clash = "같은 이름의 도구 후보가 또 있습니다. 새 도구에서 이름을 정해 등록하세요";
        let kits = |s: &Survey| -> Vec<ItemCandidate> {
            of_kind(s, ItemKind::Tool)
                .into_iter()
                .filter(|c| c.name == "demo-kit")
                .cloned()
                .collect()
        };

        let s = survey(&cfg, &env(h));
        let found = kits(&s);
        assert_eq!(found.len(), 2, "{s:?}");
        assert_eq!(found[0].cannot_register, None, "{s:?}");
        assert_eq!(found[1].cannot_register.as_deref(), Some(clash), "{s:?}");

        // 첫 후보를 숨기면 다른 후보에는 그 까닭이 없고, 숨긴 후보도 받지 않습니다.
        cfg.item_suggest.hidden = vec![HiddenItem {
            kind: ItemKind::Tool,
            key: found[0].key.clone(),
        }];
        let s = survey(&cfg, &env(h));
        let found = kits(&s);
        assert_eq!(found.len(), 2, "{s:?}");
        assert!(found.iter().any(|c| c.hidden), "{s:?}");
        for c in &found {
            assert_eq!(c.cannot_register, None, "{s:?}");
        }
    }

    // 도구 후보의 이름은 등록이 적을 이름(폴더 이름의 앞뒤 공백을 뗀 것)으로 견줍니다. ` demo-kit` 폴더와 `demo-kit` 폴더는
    // 둘 다 demo-kit으로 등록되므로, 조사의 차례로 뒤의 것에 새 도구에서 이름을 정해 등록하라는 까닭을 답니다.
    // 첫 후보를 숨기면 그 까닭이 없어집니다. 후보의 이름은 디스크에 있는 그대로 보입니다.
    #[test]
    fn tool_candidates_whose_names_differ_only_by_leading_white_space_share_a_name() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(
            h,
            "tools/ demo-kit",
            &[("origin", "https://example.com/demo/demo-kit.git")],
            &[],
        );
        repo(
            h,
            "tools/demo-kit",
            &[("origin", "https://example.com/demo/other-kit.git")],
            &[],
        );
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        let clash = "같은 이름의 도구 후보가 또 있습니다. 새 도구에서 이름을 정해 등록하세요";
        // 조사의 차례대로 (이름, 숨김, 등록할 수 없는 까닭)입니다.
        let kits = |s: &Survey| -> Vec<(String, bool, Option<String>)> {
            of_kind(s, ItemKind::Tool)
                .into_iter()
                .map(|c| (c.name.clone(), c.hidden, c.cannot_register.clone()))
                .collect()
        };

        let s = survey(&cfg, &env(h));
        assert_eq!(
            kits(&s),
            [
                (" demo-kit".to_string(), false, None),
                ("demo-kit".to_string(), false, Some(clash.to_string())),
            ],
            "{s:?}"
        );

        // 첫 후보를 숨기면 다른 후보에는 그 까닭이 없고, 숨긴 후보도 받지 않습니다.
        cfg.item_suggest.hidden = vec![HiddenItem {
            kind: ItemKind::Tool,
            key: find(&s, ItemKind::Tool, " demo-kit").key.clone(),
        }];
        let s = survey(&cfg, &env(h));
        assert_eq!(
            kits(&s),
            [
                (" demo-kit".to_string(), true, None),
                ("demo-kit".to_string(), false, None),
            ],
            "{s:?}"
        );
    }

    // 폴더 아래의 모든 것을 링크를 따라가지 않고 모읍니다. 파일은 내용, 링크는 가리키는 곳입니다.
    fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut out = BTreeMap::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                let meta = path.symlink_metadata().unwrap();
                let body = if meta.file_type().is_symlink() {
                    std::fs::read_link(&path)
                        .unwrap()
                        .into_os_string()
                        .into_encoded_bytes()
                } else if meta.is_dir() {
                    stack.push(path.clone());
                    b"<dir>".to_vec()
                } else {
                    std::fs::read(&path).unwrap()
                };
                out.insert(path, body);
            }
        }
        out
    }

    // 저장소의 상태와 끝 커밋입니다. (색인을 고쳐 쓰지 않는 exec::git으로 읽습니다)
    fn repo_state(dir: &Path) -> (String, String) {
        let status = crate::exec::git(dir, &["status", "--porcelain"]).unwrap();
        let head = crate::exec::git(dir, &["rev-parse", "HEAD"]).unwrap();
        assert!(status.ok && head.ok);
        (status.stdout, head.stdout)
    }

    // 조사는 아무것도 바꾸지 않고 네트워크를 쓰지 않습니다. 접속하면 알 수 있게 이 시험의 열린 포트를 두고,
    // 조사가 보는 저장소의 원격과 모든 조회 주소가 그 포트를 가리키게 합니다. 조사 뒤 그 포트에 온 연결이 없어야 합니다.
    #[test]
    fn survey_changes_nothing() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let local = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let remote = format!("{local}/demo.git");
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        program(&h.join("bin/node"), &h.join("ran"));
        write(&h.join(".claude/plugins/installed_plugins.json"), INSTALLED);
        let market = repo(
            h,
            ".claude/plugins/marketplaces/demo-market",
            &[("origin", &remote)],
            &[],
        );
        write(&h.join(".agents/.skill-lock.json"), LOCK);
        write(&h.join(".agents/skills/demo-skill/SKILL.md"), "demo");
        link(
            h.join(".agents/skills/demo-skill"),
            &h.join(".claude/skills/demo-skill"),
        );
        let kit = repo(
            h,
            "tools/demo-kit",
            &[("origin", &remote)],
            &["skills/a/SKILL.md"],
        );
        // 손댄 파일이 있는 저장소입니다.
        write(&kit.join("README.md"), "changed");
        write(&kit.join("new.txt"), "new");
        link(kit.join("skills/a"), &h.join(".codex/skills/a"));
        mkdir(&h.join(".claude/skills/mine"));
        mkdir(&h.join("tools/plain"));
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        cfg.sources = Sources {
            osv: local.clone(),
            endoflife: local.clone(),
            kev: local.clone(),
            epss: local.clone(),
            npm: local.clone(),
            pypi: local.clone(),
            packagist: local.clone(),
            github_api: local.clone(),
        };

        let states = |dirs: &[&Path]| dirs.iter().map(|d| repo_state(d)).collect::<Vec<_>>();
        let states_before = states(&[&market, &kit]);
        let files_before = snapshot(h);
        let s = survey(&cfg, &env_with_bin(h));
        assert_eq!(snapshot(h), files_before);
        assert_eq!(states(&[&market, &kit]), states_before);
        // 후보는 모두 나왔고, 가짜 프로그램은 실행되지 않았습니다.
        for (kind, name) in [
            (ItemKind::Program, "node"),
            (ItemKind::ClaudePlugin, "a@demo-market"),
            (ItemKind::Marketplace, "demo-market"),
            (ItemKind::Skill, "demo-skill"),
            (ItemKind::Tool, "demo-kit"),
            (ItemKind::Tool, "plain"),
            (ItemKind::Skill, "mine"),
        ] {
            find(&s, kind, name);
        }
        assert!(!h.join("ran").exists());
        // 원격은 그 포트를 가리켰지만 아무도 접속하지 않았습니다. (조회도, git ls-remote도 없음)
        assert_eq!(
            find(&s, ItemKind::Tool, "demo-kit").remote.as_deref(),
            Some(remote.as_str())
        );
        match listener.accept() {
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
            other => panic!("조사가 네트워크에 접속했습니다: {other:?}"),
        }
    }

    #[test]
    fn linked_skill_counts_for_registered_tools() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(
            h,
            "tools/demo-kit",
            &[],
            &["skills/a/SKILL.md", "skills/b/SKILL.md"],
        );
        repo(h, "tools/demo-quiet", &[], &[]);
        link(
            h.join("tools/demo-kit/skills/a"),
            &h.join(".claude/skills/a"),
        );
        link("../../tools/demo-kit/skills/b", &h.join(".codex/skills/b"));
        mkdir(&h.join(".codex/skills/mine"));
        // 링크가 없는 도구는 넣지 않습니다. 직접 만든 스킬은 어느 도구에도 세지 않습니다.
        let cfg = Config {
            items: vec![
                tool("demo-kit", "~/tools/demo-kit"),
                tool("demo-quiet", h.join("tools/demo-quiet").to_str().unwrap()),
            ],
            ..Config::default()
        };
        let counts = linked_skill_counts(&cfg, &env(h));
        assert_eq!(counts, HashMap::from([("demo-kit".to_string(), 2)]));
    }

    // 이 장비 demo-mac과 다른 장비 demo-mini를 등록한 설정입니다. 항목은 받은 그대로이고 장비를 채우지 않습니다.
    fn mac_and_mini(items: Vec<ItemConfig>) -> Config {
        let device = |name: &str| DeviceEntry {
            name: name.to_string(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: None,
        };
        Config {
            devices: vec![device("demo-mac"), device("demo-mini")],
            this_device: Some("demo-mac".to_string()),
            items,
            ..Config::default()
        }
    }

    // 다른 장비의 도구가 적은 폴더는 그 장비의 것이라 이 장비의 도구 후보를 가리지 않습니다.
    // 이 장비의 도구가 적은 폴더는 지금처럼 후보에서 빠집니다.
    #[test]
    fn a_tool_candidate_is_not_hidden_by_an_item_of_another_device() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(h, "tools/demo-kit", &[], &[]);
        let mut cfg = mac_and_mini(vec![ItemConfig {
            device: Some("demo-mini".to_string()),
            ..tool("demo-kit", "~/tools/demo-kit")
        }]);
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        assert_eq!(
            find(&survey(&cfg, &env(h)), ItemKind::Tool, "demo-kit").cannot_register,
            None
        );
        cfg.items.push(tool("demo-local", "~/tools/demo-kit"));
        let s = survey(&cfg, &env(h));
        assert!(names(&s, ItemKind::Tool).is_empty(), "{s:?}");
    }

    // 스킬 폴더의 링크는 이 장비의 것이라 이 장비의 도구에만 셉니다. 다른 장비의 도구가 같은 폴더를 적어도 세지 않습니다.
    #[test]
    fn skills_are_counted_only_for_this_devices_tools() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        repo(h, "tools/demo-kit", &[], &["skills/a/SKILL.md"]);
        link(
            h.join("tools/demo-kit/skills/a"),
            &h.join(".claude/skills/a"),
        );
        let mut cfg = mac_and_mini(vec![ItemConfig {
            device: Some("demo-mini".to_string()),
            ..tool("demo-kit", "~/tools/demo-kit")
        }]);
        let counts = linked_skill_counts(&cfg, &env(h));
        assert!(counts.is_empty(), "{counts:?}");
        cfg.items.push(tool("demo-local", "~/tools/demo-kit"));
        assert_eq!(
            linked_skill_counts(&cfg, &env(h)),
            HashMap::from([("demo-local".to_string(), 1)])
        );
    }

    #[test]
    fn candidates_are_sorted_by_group_kind_and_name() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        program(&h.join("bin/node"), &h.join("ran"));
        program(&h.join("bin/git"), &h.join("ran"));
        write(&h.join(".claude/plugins/installed_plugins.json"), INSTALLED);
        write(&h.join(".agents/.skill-lock.json"), LOCK);
        repo(
            h,
            "tools/b-repo",
            &[("origin", "https://example.com/demo/b.git")],
            &[],
        );
        repo(h, "tools/a-bare", &[], &[]);
        mkdir(&h.join("tools/c-plain"));
        mkdir(&h.join(".claude/skills/mine"));
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        let s = survey(&cfg, &env_with_bin(h));
        let order: Vec<(CandidateGroup, ItemKind, &str)> = s
            .candidates
            .iter()
            .map(|c| (c.group, c.kind, c.name.as_str()))
            .collect();
        use CandidateGroup::*;
        use ItemKind::*;
        assert_eq!(
            order,
            [
                (Upgradable, Program, "git"),
                (Upgradable, Program, "node"),
                (Upgradable, Tool, "b-repo"),
                (Upgradable, ClaudePlugin, "a@demo-market"),
                (Upgradable, ClaudePlugin, "b@free-market"),
                (Upgradable, Skill, "demo-skill"),
                (NoRemote, Tool, "a-bare"),
                (NotTarget, Tool, "c-plain"),
                (NotTarget, Skill, "mine"),
            ]
        );
        // 화면과 명령으로 나가는 꼴입니다.
        let json = serde_json::to_value(&s.candidates[6]).unwrap();
        assert_eq!(json["group"], "noRemote");
        assert_eq!(json["kind"], "tool");
        assert_eq!(json["remoteName"], serde_json::Value::Null);
        assert_eq!(json["scopeLocked"], false);
        assert_eq!(json["cannotRegister"], serde_json::Value::Null);
        assert_eq!(
            serde_json::to_value(CandidateGroup::NotTarget).unwrap(),
            "notTarget"
        );
        assert!(serde_json::to_value(&s).unwrap()["missingRoots"].is_array());
    }
}
