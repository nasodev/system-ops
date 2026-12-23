// 스킬 설치 도구가 남긴 기록(`~/.agents/.skill-lock.json`)을 읽습니다.
// 읽는 칸은 skills.<이름>의 source, sourceType, skillPath, skillFolderHash뿐이고, 아무것도 쓰지 않습니다.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::config::{Config, ItemConfig, ItemKind, is_github_repo};
use crate::lookup::GITHUB;
use crate::lookup::registry::{
    FolderRefresh, github_folder_sha, github_folder_sha_refresh, github_tree_cached, is_sha1,
};
use crate::model::Scope;
use crate::net::{Net, UsedSources};
use crate::plugins::tool::{is_absent, read_capped};
use crate::plugins::{PluginStatus, UpstreamState};

// 기록 파일에서 쓰는 칸만 적었습니다. serde는 구조체에 없는 칸을 그냥 건너뜁니다.
#[derive(Deserialize)]
struct LockFile {
    #[serde(default)]
    skills: HashMap<String, LockEntry>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct LockEntry {
    source: Option<String>,
    #[serde(rename = "sourceType")]
    source_type: Option<String>,
    #[serde(rename = "skillPath")]
    skill_path: Option<String>,
    #[serde(rename = "skillFolderHash")]
    skill_folder_hash: Option<String>,
}

// 설치 기록에 적힌 스킬 하나입니다. 없는 칸은 빈 글입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillRecord {
    pub name: String,
    // `owner/repo`
    pub source: String,
    // "github" 등
    pub source_type: String,
    // skillPath에서 끝 파일 이름을 뗀 폴더입니다. 저장소 뿌리면 빈 글입니다.
    pub folder: String,
    // skillFolderHash
    pub hash: String,
}

// 스킬 설치 기록을 읽은 결과입니다.
#[derive(Debug)]
pub enum SkillLock {
    // 기록 파일이 없습니다. (그 자리에 아무것도 없다고 확인했을 때만)
    Missing,
    // 있는데 읽거나 해석하지 못했습니다. (보통 파일이 아니거나 1 MiB를 넘거나 닿지 못하거나 끊어진 링크인 경우 포함)
    Unreadable,
    // 이름 순입니다. 쓸 수 없는 이름(빈 글, 200자 넘음, 제어 문자)은 뺍니다.
    Read(Vec<SkillRecord>),
}

// 스킬이 설치되는 폴더입니다. ({home}/.agents/skills)
pub fn installed_dir(home: &Path) -> PathBuf {
    home.join(".agents/skills")
}

// {home}/.agents/.skill-lock.json을 읽습니다. 일반 파일이고 1 MiB 이하일 때만 읽습니다.
pub fn read_skill_lock(home: &Path) -> SkillLock {
    let file = home.join(".agents/.skill-lock.json");
    if is_absent(&file) {
        return SkillLock::Missing;
    }
    let Some(lock) =
        read_capped(&file).and_then(|text| serde_json::from_str::<LockFile>(&text).ok())
    else {
        return SkillLock::Unreadable;
    };
    // 이름은 JSON에서 오고 보고서에 들어가므로, 비었거나 길거나 제어 문자가 있으면 건너뜁니다.
    let mut records: Vec<SkillRecord> = lock
        .skills
        .into_iter()
        .filter(|(name, _)| is_usable_name(name))
        .map(|(name, entry)| SkillRecord {
            name,
            source: entry.source.unwrap_or_default(),
            source_type: entry.source_type.unwrap_or_default(),
            folder: skill_folder(entry.skill_path.as_deref()),
            hash: entry.skill_folder_hash.unwrap_or_default(),
        })
        .collect();
    records.sort_by(|a, b| a.name.cmp(&b.name));
    SkillLock::Read(records)
}

// 비어 있지 않고, 200자 이하이고, 제어 문자가 없어야 합니다. (Claude 플러그인 키와 같은 규칙)
fn is_usable_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 200 && !name.chars().any(char::is_control)
}

// skillPath에서 끝 파일 이름을 뗀 폴더입니다. `/`가 없거나 칸이 없으면 빈 글입니다.
fn skill_folder(skill_path: Option<&str>) -> String {
    skill_path
        .and_then(|path| path.rsplit_once('/'))
        .map(|(folder, _)| folder.to_string())
        .unwrap_or_default()
}

// 설치 기록을 읽을 수 없을 때 한 번 남기는 경고입니다. (경로는 넣지 않습니다)
const LOCK_MISSING: &str =
    "경고: 스킬 설치 기록(.skill-lock.json)이 없어 등록한 스킬을 확인하지 못했습니다";
const LOCK_UNREADABLE: &str =
    "경고: 스킬 설치 기록(.skill-lock.json)을 읽을 수 없어 등록한 스킬을 확인하지 못했습니다";

// 넘겨받은 항목(items) 가운데 스킬의 줄입니다. 그 순서 그대로입니다. 줄의 구분은 항목의 구분(Config::item_scope)입니다.
// (점검할 항목은 부르는 쪽 check::check_items가 고릅니다)
// 설치 기록은 넘겨받은 항목에 스킬이 있을 때만 엽니다. 기록이 없거나 읽지 못하면 경고를 한 번 남기고 그 스킬들은
// "알 수 없음"(PluginStatus::unknown)으로 둡니다. "찾을 수 없음"은 기록을 읽었는데 거기 없을 때만입니다.
// 설치 기록의 해시와 원본 저장소의 지금 해시(공개 정보 조회 한 가지)를 견줍니다. 오프라인이면 묻지 않습니다.
// 캐시의 답이 기록과 다르면 저장소마다 한 번만 캐시를 건너뛰고 다시 묻습니다(skill_row).
// 다시 물은 답이 404였던 저장소는, 캐시의 답이 기록과 다른 스킬이 항목의 순서와 상관없이 모두 "알 수 없음"입니다.
// 물은 항목의 구분에는 조회 출처(github)를 적습니다. 경고에는 경로를 쓰지 않습니다.
pub fn check_skill_items(
    cfg: &Config,
    items: &[&ItemConfig],
    home: &Path,
    net: &mut Net,
    used: &mut UsedSources,
    warnings: &mut Vec<String>,
) -> Vec<PluginStatus> {
    let items: Vec<&ItemConfig> = items
        .iter()
        .copied()
        .filter(|item| item.kind == ItemKind::Skill)
        .collect();
    if items.is_empty() {
        return Vec::new();
    }
    let lock = read_skill_lock(home);
    match &lock {
        SkillLock::Missing => warnings.push(LOCK_MISSING.to_string()),
        SkillLock::Unreadable => warnings.push(LOCK_UNREADABLE.to_string()),
        SkillLock::Read(_) => {}
    }
    // 이번 실행에서 원본 트리를 네트워크로 물은(묻기를 시도한) 저장소입니다.
    let mut asked = HashSet::new();
    // 그 가운데 다시 물은 답이 404였던 저장소입니다.
    let mut not_found = HashSet::new();
    items
        .into_iter()
        .map(|item| {
            // 프로그램이 아닌 항목의 구분은 언제나 있습니다. (없으면 회사로 봅니다)
            let scope = cfg.item_scope(item).unwrap_or(Scope::Company);
            let SkillLock::Read(records) = &lock else {
                // 기록이 없거나 읽지 못했으면 있는지 없는지 모릅니다.
                return PluginStatus::unknown(&item.name, ItemKind::Skill, scope);
            };
            match records.iter().find(|record| record.name == item.name) {
                Some(record) => skill_row(record, scope, net, used, &mut asked, &mut not_found),
                // 읽을 때 건너뛴(쓸 수 없는) 이름이면 기록에 있었는지 알 수 없습니다.
                None if !is_usable_name(&item.name) => {
                    PluginStatus::unknown(&item.name, ItemKind::Skill, scope)
                }
                // 기록을 읽었는데 거기 없으니 찾을 수 없음입니다.
                None => PluginStatus::empty(&item.name, ItemKind::Skill, scope),
            }
        })
        .collect()
}

// 설치 기록에 있는 스킬 하나의 줄입니다.
// 원본 트리는 24시간 캐시되고 해시에는 앞뒤가 없어서, 캐시가 생긴 뒤 원본이 바뀌고 스킬을 올렸으면
// 캐시의 답만 보고 뒤처졌다고 할 수 있습니다. 그래서 캐시에서 온 답(이번 실행에서 묻지 않은 저장소)이
// 기록과 다르면 캐시를 건너뛰고 한 번 더 물어 다시 견줍니다. asked는 이번 실행에서 물은 저장소라서
// 다시 묻는 요청은 저장소마다 많아야 한 번이고, 이번 실행에서 네트워크로 받은 저장소는 다시 묻지 않습니다.
// 다시 물어 트리를 읽었으면 그 답을 씁니다. 읽은 트리에 폴더가 없으면 알 수 없음입니다.
// 저장소가 404로 답했으면(없어졌거나 비공개) 캐시는 그대로 두지만 그 캐시의 "다르다"는 답을 믿지 않습니다.
// not_found는 이번 실행에서 그렇게 답한 저장소라서, 캐시의 답이 기록과 다른 그 저장소의 스킬은 다시 물은 스킬이든
// 그 뒤에 본 스킬이든 모두 알 수 없음입니다. 캐시의 답이 기록과 같은 스킬은 그대로 최신입니다.
// 다시 묻지 못하면(실패·시한·읽을 수 없는 답) 캐시를 그대로 두고 캐시의 답대로 둡니다. 같은 저장소의 다른 스킬도 그 캐시로 답합니다.
fn skill_row(
    record: &SkillRecord,
    scope: Scope,
    net: &mut Net,
    used: &mut UsedSources,
    asked: &mut HashSet<String>,
    not_found: &mut HashSet<String>,
) -> PluginStatus {
    let mut row = PluginStatus::unknown(&record.name, ItemKind::Skill, scope);
    let hash_ok = is_sha1(&record.hash);
    // 해시가 16진수 40자일 때만 앞 7자를 보여 줍니다.
    row.head = hash_ok.then(|| short(&record.hash));
    if net.offline {
        row.upstream = UpstreamState::NotChecked;
        return row;
    }
    // 묻는 곳은 GitHub뿐이고, 저장소 이름이 맞는 모양이고 기록의 해시가 맞는 모양일 때만 묻습니다.
    if record.source_type != "github" || !is_github_repo(&record.source) || !hash_ok {
        return row;
    }
    used.add(scope, GITHUB);
    // 이번 실행에서 아직 묻지 않은 저장소이고 24시간 안의 캐시가 있으면, 답은 캐시에서 옵니다.
    let from_cache = !asked.contains(&record.source) && github_tree_cached(net, &record.source);
    if !from_cache {
        asked.insert(record.source.clone());
    }
    let mut answer = github_folder_sha(net, &record.source, &record.folder);
    // 지금 가진 답(캐시의 답이거나 이번 실행에서 받은 답)이 기록과 다른지입니다.
    let differs = answer
        .as_deref()
        .is_some_and(|sha| !sha.eq_ignore_ascii_case(&record.hash));
    if from_cache && differs {
        asked.insert(record.source.clone());
        match github_folder_sha_refresh(net, &record.source, &record.folder) {
            FolderRefresh::Answered(fresh) => answer = fresh,
            FolderRefresh::NotFound => {
                not_found.insert(record.source.clone());
            }
            FolderRefresh::NotHad => {}
        }
    }
    // 다시 물은 답이 404였던 저장소는 캐시가 그대로라서 answer가 캐시의 답입니다. 기록과 다른 그 답은 쓰지 않습니다.
    if differs && not_found.contains(&record.source) {
        answer = None;
    }
    if let Some(sha) = answer {
        row.latest = Some(short(&sha));
        row.upstream = if sha.eq_ignore_ascii_case(&record.hash) {
            UpstreamState::UpToDate
        } else {
            UpstreamState::Behind
        };
    }
    row
}

// 해시의 앞 7자입니다. (16진수 40자로 확인한 글에만 씁니다)
fn short(hash: &str) -> String {
    hash[..7].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const LOCK: &str = r#"{"version":3,"skills":{"demo-skill":{"source":"demo/demo-skills","sourceType":"github",
 "sourceUrl":"https://github.com/demo/demo-skills.git","skillPath":"skills/demo-skill/SKILL.md",
 "skillFolderHash":"0123456789abcdef0123456789abcdef01234567","installedAt":"2026-01-01T00:00:00.000Z","updatedAt":"2026-01-01T00:00:00.000Z"}}}"#;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn home_with_lock(text: &str) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        write(&home.path().join(".agents/.skill-lock.json"), text);
        home
    }

    fn records(home: &Path) -> Vec<SkillRecord> {
        match read_skill_lock(home) {
            SkillLock::Read(list) => list,
            _ => panic!("읽혀야 합니다"),
        }
    }

    #[test]
    fn skill_lock_states() {
        // .agents 폴더가 없으면 Missing입니다.
        let home = tempfile::tempdir().unwrap();
        assert!(matches!(read_skill_lock(home.path()), SkillLock::Missing));

        // 해석하지 못하는 내용은 Unreadable입니다.
        let home = home_with_lock("nope");
        assert!(matches!(
            read_skill_lock(home.path()),
            SkillLock::Unreadable
        ));

        // 1 MiB를 넘으면 Unreadable입니다.
        let big = format!(
            r#"{{"skills":{{}},"pad":"{}"}}"#,
            "x".repeat(1024 * 1024 + 1)
        );
        let home = home_with_lock(&big);
        assert!(matches!(
            read_skill_lock(home.path()),
            SkillLock::Unreadable
        ));

        // 보통 파일이 아니어도 Unreadable입니다.
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".agents/.skill-lock.json")).unwrap();
        assert!(matches!(
            read_skill_lock(home.path()),
            SkillLock::Unreadable
        ));

        // 본보기는 한 줄로 읽힙니다.
        let home = home_with_lock(LOCK);
        assert_eq!(
            records(home.path()),
            vec![SkillRecord {
                name: "demo-skill".to_string(),
                source: "demo/demo-skills".to_string(),
                source_type: "github".to_string(),
                folder: "skills/demo-skill".to_string(),
                hash: "0123456789abcdef0123456789abcdef01234567".to_string(),
            }]
        );
    }

    // 기록이 있는데 닿지 못하면 없음(Missing)이 아니라 읽지 못함(Unreadable)입니다.
    #[cfg(unix)]
    #[test]
    fn skill_lock_that_cannot_be_reached_is_unreadable() {
        use std::os::unix::fs::PermissionsExt;

        // 끊어진 링크
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".agents")).unwrap();
        std::os::unix::fs::symlink(
            home.path().join("gone.json"),
            home.path().join(".agents/.skill-lock.json"),
        )
        .unwrap();
        assert!(matches!(
            read_skill_lock(home.path()),
            SkillLock::Unreadable
        ));

        // 닿을 수 없는 폴더(권한 000) 아래의 기록
        let home = home_with_lock(LOCK);
        let locked = home.path().join(".agents");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // root는 권한과 상관없이 읽으므로 이 경우는 건너뜁니다.
        let reachable = std::fs::read_dir(&locked).is_ok();
        let lock = read_skill_lock(home.path());
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !reachable {
            assert!(matches!(lock, SkillLock::Unreadable), "{lock:?}");
        }
    }

    #[test]
    fn skill_folder_is_the_path_without_the_file() {
        let lock = r#"{"skills":{
            "a":{"skillPath":"skills/a/SKILL.md"},
            "b":{"skillPath":"SKILL.md"},
            "c":{}
        }}"#;
        let home = home_with_lock(lock);
        let list = records(home.path());
        let folder = |name: &str| list.iter().find(|r| r.name == name).unwrap().folder.clone();
        assert_eq!(folder("a"), "skills/a");
        assert_eq!(folder("b"), "");
        assert_eq!(folder("c"), "");
    }

    #[test]
    fn skill_lock_sorts_and_skips_bad_names() {
        let long = "x".repeat(201);
        let lock =
            format!(r#"{{"skills":{{"b":{{}},"a":{{}},"":{{}},"bad\nname":{{}},"{long}":{{}}}}}}"#);
        let home = home_with_lock(&lock);
        let names: Vec<String> = records(home.path()).into_iter().map(|r| r.name).collect();
        assert_eq!(names, ["a", "b"]);
    }

    #[test]
    fn skill_lock_tolerates_missing_fields() {
        let home = home_with_lock(r#"{"skills":{"bare":{}}}"#);
        assert_eq!(
            records(home.path()),
            vec![SkillRecord {
                name: "bare".to_string(),
                source: String::new(),
                source_type: String::new(),
                folder: String::new(),
                hash: String::new(),
            }]
        );
        let home = home_with_lock("{}");
        assert_eq!(records(home.path()), Vec::<SkillRecord>::new());
    }

    #[test]
    fn installed_dir_is_agents_skills() {
        assert_eq!(
            installed_dir(Path::new("/fake-home")),
            Path::new("/fake-home/.agents/skills")
        );
    }

    // ---- 등록한 스킬 점검 ----

    use crate::config::{ItemConfig, Sources};
    use crate::net::cache::Cache;
    use crate::net::http::Http;
    use chrono::{TimeZone, Utc};

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba98";

    fn now() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    fn cfg_with(items: &[(&str, Scope)]) -> Config {
        let mut cfg = Config::default();
        for (name, scope) in items {
            let mut item = ItemConfig::new(ItemKind::Skill, name);
            item.scope = Some(*scope);
            cfg.items.push(item);
        }
        cfg
    }

    fn tree_for(hash: &str) -> String {
        format!(
            r#"{{"sha":"{}","tree":[{{"path":"skills/demo-skill","type":"tree","sha":"{hash}"}}]}}"#,
            "a".repeat(40)
        )
    }

    // 스킬 점검을 돌린 결과입니다. cached_after는 점검 뒤 원본 트리(demo/demo-skills) 캐시의 글입니다.
    struct Run {
        rows: Vec<PluginStatus>,
        warnings: Vec<String>,
        used: UsedSources,
        statuses: Vec<crate::net::LookupStatus>,
        cached_after: Option<String>,
    }

    // 가짜 서버(url)를 GitHub 주소로 삼아 스킬 점검을 돌립니다.
    fn run(cfg: &Config, home: &Path, url: &str, offline: bool) -> Run {
        run_with_cache(cfg, home, url, offline, None)
    }

    // run과 같고, cached가 있으면 그 글을 원본 트리(demo/demo-skills)의 24시간 안 캐시로 미리 넣어 둡니다.
    fn run_with_cache(
        cfg: &Config,
        home: &Path,
        url: &str,
        offline: bool,
        cached: Option<&str>,
    ) -> Run {
        let cache_dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(cache_dir.path().into(), now());
        if let Some(body) = cached {
            cache.put("github/trees/demo/demo-skills", body).unwrap();
        }
        let http = Http::new().unwrap();
        let sources = Sources {
            github_api: url.to_string(),
            ..Sources::default()
        };
        let mut net = Net::new(&http, &cache, &sources, offline, now());
        let (mut warnings, mut used) = (Vec::new(), UsedSources::default());
        let rows = check_skill_items(
            cfg,
            &cfg.items.iter().collect::<Vec<_>>(),
            home,
            &mut net,
            &mut used,
            &mut warnings,
        );
        Run {
            rows,
            warnings,
            used,
            statuses: net.statuses,
            cached_after: cache.get_any_age("github/trees/demo/demo-skills"),
        }
    }

    #[test]
    fn skill_states() {
        let home = home_with_lock(LOCK);
        let cfg = cfg_with(&[("demo-skill", Scope::Personal)]);

        // 같은 해시면 UpToDate입니다.
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(tree_for(HASH))
            .create();
        let out = run(&cfg, home.path(), &server.url(), false);
        assert_eq!(out.rows.len(), 1);
        let row = &out.rows[0];
        assert_eq!(row.kind, ItemKind::Skill);
        assert_eq!(row.name, "demo-skill");
        assert_eq!(row.scope, Scope::Personal);
        assert!(row.found);
        assert_eq!(row.upstream, UpstreamState::UpToDate);
        assert_eq!(row.head.as_deref(), Some("0123456"));
        assert_eq!(row.latest.as_deref(), Some("0123456"));
        assert!(out.warnings.is_empty());

        // 다른 해시면 Behind이고, head는 기록의 앞 7자, latest는 받은 해시의 앞 7자입니다.
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(tree_for(OTHER))
            .create();
        let out = run(&cfg, home.path(), &server.url(), false);
        let row = &out.rows[0];
        assert_eq!(row.upstream, UpstreamState::Behind);
        assert_eq!(row.head.as_deref(), Some("0123456"));
        assert_eq!(row.latest.as_deref(), Some("fedcba9"));

        // 404면 Unknown이고 latest가 없습니다.
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_status(404)
            .create();
        let out = run(&cfg, home.path(), &server.url(), false);
        let row = &out.rows[0];
        assert!(row.found);
        assert_eq!(row.upstream, UpstreamState::Unknown);
        assert_eq!(row.latest, None);
        assert_eq!(row.head.as_deref(), Some("0123456"));
    }

    #[test]
    fn skill_absent_from_a_read_lock_is_missing() {
        let home = home_with_lock(LOCK);
        let cfg = cfg_with(&[("other-skill", Scope::Company)]);
        let mut server = mockito::Server::new();
        let any = server
            .mock("GET", mockito::Matcher::Any)
            .with_body("{}")
            .expect(0)
            .create();
        let out = run(&cfg, home.path(), &server.url(), false);
        any.assert();
        assert_eq!(
            out.rows,
            vec![PluginStatus::empty(
                "other-skill",
                ItemKind::Skill,
                Scope::Company
            )]
        );
        assert!(!out.rows[0].found);
        assert!(out.warnings.is_empty());
        // 기록에서 찾지 못했으니 묻지 않았고, 출처도 적지 않습니다.
        assert!(!out.used.contains(Scope::Company, "github"));

        // 쓸 수 없는 이름은 읽을 때 건너뛰므로 없다고 확인한 것이 아닙니다.
        let cfg = cfg_with(&[("bad\nname", Scope::Company)]);
        let out = run(&cfg, home.path(), &server.url(), false);
        assert!(out.rows[0].found);
        assert_eq!(out.rows[0].upstream, UpstreamState::Unknown);
    }

    #[test]
    fn missing_or_unreadable_lock_is_unknown_with_one_warning() {
        let cfg = cfg_with(&[("a", Scope::Personal), ("b", Scope::Company)]);

        let home = tempfile::tempdir().unwrap();
        let out = run(&cfg, home.path(), "http://127.0.0.1:9", false);
        assert_eq!(
            out.warnings,
            ["경고: 스킬 설치 기록(.skill-lock.json)이 없어 등록한 스킬을 확인하지 못했습니다"]
        );
        assert_eq!(
            out.rows,
            vec![
                PluginStatus::unknown("a", ItemKind::Skill, Scope::Personal),
                PluginStatus::unknown("b", ItemKind::Skill, Scope::Company),
            ]
        );
        assert!(out.rows.iter().all(|row| row.found));
        assert!(out.statuses.is_empty());

        let home = home_with_lock("nope");
        let out = run(&cfg, home.path(), "http://127.0.0.1:9", false);
        assert_eq!(
            out.warnings,
            [
                "경고: 스킬 설치 기록(.skill-lock.json)을 읽을 수 없어 등록한 스킬을 확인하지 못했습니다"
            ]
        );
        assert_eq!(
            out.rows,
            vec![
                PluginStatus::unknown("a", ItemKind::Skill, Scope::Personal),
                PluginStatus::unknown("b", ItemKind::Skill, Scope::Company),
            ]
        );
        assert!(out.statuses.is_empty());

        // 등록한 스킬이 없으면 기록을 열지 않으므로 경고도 줄도 없습니다.
        let home = tempfile::tempdir().unwrap();
        let out = run(&Config::default(), home.path(), "http://127.0.0.1:9", false);
        assert!(out.rows.is_empty());
        assert!(out.warnings.is_empty());
    }

    // 등록한 스킬이 하나도 없으면 설치 기록이 읽히고 거기 스킬이 있어도 줄도 경고도 없고, 아무것도 묻지 않습니다.
    // (바로 위 시험의 마지막 부분은 기록이 없는 홈이라 "줄이 없다"가 틀릴 수 없습니다)
    #[test]
    fn a_readable_lock_without_registered_skills_reports_nothing() {
        let home = home_with_lock(&two_skill_lock());
        // 전제: 기록은 읽히고 스킬 둘이 있습니다.
        assert_eq!(records(home.path()).len(), 2);
        let mut server = mockito::Server::new();
        let any = server
            .mock("GET", mockito::Matcher::Any)
            .with_body("{}")
            .expect(0)
            .create();
        // 등록한 항목이 아예 없는 설정과, 스킬이 아닌 항목(기록의 스킬과 이름이 같은 도구)만 있는 설정입니다.
        let mut tool_only = Config::default();
        let mut tool = ItemConfig::new(ItemKind::Tool, "demo-skill");
        tool.scope = Some(Scope::Personal);
        tool_only.items.push(tool);
        for cfg in [Config::default(), tool_only] {
            for offline in [true, false] {
                let out = run(&cfg, home.path(), &server.url(), offline);
                assert_eq!(out.rows, Vec::new(), "{offline}");
                assert!(out.warnings.is_empty(), "{:?}", out.warnings);
                assert!(out.statuses.is_empty(), "{:?}", out.statuses);
                assert!(!out.used.contains(Scope::Company, "github"));
                assert!(!out.used.contains(Scope::Personal, "github"));
            }
        }
        any.assert();
    }

    #[test]
    fn offline_skill_is_not_checked_and_asks_nothing() {
        let home = home_with_lock(LOCK);
        let cfg = cfg_with(&[("demo-skill", Scope::Company)]);
        let mut server = mockito::Server::new();
        let any = server
            .mock("GET", mockito::Matcher::Any)
            .with_body("{}")
            .expect(0)
            .create();
        let out = run(&cfg, home.path(), &server.url(), true);
        any.assert();
        let row = &out.rows[0];
        assert!(row.found);
        assert_eq!(row.upstream, UpstreamState::NotChecked);
        assert_eq!(row.head.as_deref(), Some("0123456"));
        assert_eq!(row.latest, None);
        assert!(out.statuses.is_empty());
        assert!(!out.used.contains(Scope::Company, "github"));
    }

    #[test]
    fn non_github_or_malformed_records_ask_nothing() {
        let lock = format!(
            r#"{{"skills":{{
            "gitlab":{{"source":"demo/demo-skills","sourceType":"gitlab","skillPath":"skills/a/SKILL.md","skillFolderHash":"{HASH}"}},
            "shape":{{"source":"demo","sourceType":"github","skillPath":"skills/a/SKILL.md","skillFolderHash":"{HASH}"}},
            "hash":{{"source":"demo/demo-skills","sourceType":"github","skillPath":"skills/a/SKILL.md","skillFolderHash":"xyz"}}
        }}}}"#
        );
        let home = home_with_lock(&lock);
        let cfg = cfg_with(&[
            ("gitlab", Scope::Company),
            ("shape", Scope::Company),
            ("hash", Scope::Company),
        ]);
        let mut server = mockito::Server::new();
        let any = server
            .mock("GET", mockito::Matcher::Any)
            .with_body("{}")
            .expect(0)
            .create();
        let out = run(&cfg, home.path(), &server.url(), false);
        any.assert();
        assert_eq!(out.rows.len(), 3);
        for row in &out.rows {
            assert!(row.found, "{}", row.name);
            assert_eq!(row.upstream, UpstreamState::Unknown, "{}", row.name);
            assert_eq!(row.latest, None, "{}", row.name);
        }
        // 해시가 16진수 40자가 아니면 head도 없습니다.
        let head = |name: &str| {
            out.rows
                .iter()
                .find(|r| r.name == name)
                .unwrap()
                .head
                .clone()
        };
        assert_eq!(head("hash"), None);
        assert_eq!(head("gitlab").as_deref(), Some("0123456"));
        assert!(out.statuses.is_empty());
        assert!(!out.used.contains(Scope::Company, "github"));
    }

    // ---- 캐시의 원본 트리가 기록과 다를 때 ----

    // 같은 저장소(demo/demo-skills)의 스킬 둘을 적은 설치 기록입니다. 기록의 해시는 둘 다 HASH입니다.
    fn two_skill_lock() -> String {
        format!(
            r#"{{"skills":{{
            "demo-skill":{{"source":"demo/demo-skills","sourceType":"github","skillPath":"skills/demo-skill/SKILL.md","skillFolderHash":"{HASH}"}},
            "second-skill":{{"source":"demo/demo-skills","sourceType":"github","skillPath":"skills/second-skill/SKILL.md","skillFolderHash":"{HASH}"}}
        }}}}"#
        )
    }

    // 두 스킬 폴더의 해시가 first, second인 원본 트리입니다.
    fn two_skill_tree(first: &str, second: &str) -> String {
        format!(
            r#"{{"sha":"{}","tree":[{{"path":"skills/demo-skill","type":"tree","sha":"{first}"}},
            {{"path":"skills/second-skill","type":"tree","sha":"{second}"}}]}}"#,
            "a".repeat(40)
        )
    }

    // 같은 저장소(demo/demo-skills)의 스킬 셋을 적은 설치 기록입니다. 기록의 해시는 셋 다 HASH입니다.
    fn three_skill_lock() -> String {
        format!(
            r#"{{"skills":{{
            "demo-skill":{{"source":"demo/demo-skills","sourceType":"github","skillPath":"skills/demo-skill/SKILL.md","skillFolderHash":"{HASH}"}},
            "second-skill":{{"source":"demo/demo-skills","sourceType":"github","skillPath":"skills/second-skill/SKILL.md","skillFolderHash":"{HASH}"}},
            "third-skill":{{"source":"demo/demo-skills","sourceType":"github","skillPath":"skills/third-skill/SKILL.md","skillFolderHash":"{HASH}"}}
        }}}}"#
        )
    }

    // 세 스킬 폴더의 해시가 first, second, third인 원본 트리입니다.
    fn three_skill_tree(first: &str, second: &str, third: &str) -> String {
        format!(
            r#"{{"sha":"{}","tree":[{{"path":"skills/demo-skill","type":"tree","sha":"{first}"}},
            {{"path":"skills/second-skill","type":"tree","sha":"{second}"}},
            {{"path":"skills/third-skill","type":"tree","sha":"{third}"}}]}}"#,
            "a".repeat(40)
        )
    }

    // 캐시는 옛 트리(기록과 다름)이고 원본은 이제 기록과 같으면, 한 번 더 물어 UpToDate입니다. 요청은 한 번입니다.
    #[test]
    fn a_stale_cached_tree_is_asked_again_and_reads_up_to_date() {
        let home = home_with_lock(LOCK);
        let cfg = cfg_with(&[("demo-skill", Scope::Personal)]);
        let mut server = mockito::Server::new();
        let tree = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(tree_for(HASH))
            .expect(1)
            .create();
        let out = run_with_cache(
            &cfg,
            home.path(),
            &server.url(),
            false,
            Some(&tree_for(OTHER)),
        );
        tree.assert();
        assert_eq!(out.rows[0].upstream, UpstreamState::UpToDate);
        assert_eq!(out.rows[0].latest.as_deref(), Some("0123456"));
    }

    // 캐시의 트리가 기록과 같으면 묻지 않고 UpToDate입니다.
    #[test]
    fn a_cached_tree_equal_to_the_record_asks_nothing() {
        let home = home_with_lock(LOCK);
        let cfg = cfg_with(&[("demo-skill", Scope::Personal)]);
        let mut server = mockito::Server::new();
        let any = server
            .mock("GET", mockito::Matcher::Any)
            .with_body("{}")
            .expect(0)
            .create();
        let out = run_with_cache(
            &cfg,
            home.path(),
            &server.url(),
            false,
            Some(&tree_for(HASH)),
        );
        any.assert();
        assert_eq!(out.rows[0].upstream, UpstreamState::UpToDate);
    }

    // 다시 물어도 원본이 기록과 다르면 Behind입니다. 요청은 한 번입니다.
    // 다시 묻지 못하면(서버 오류) 캐시의 답대로 Behind입니다.
    #[test]
    fn a_cached_tree_that_still_differs_is_behind() {
        let home = home_with_lock(LOCK);
        let cfg = cfg_with(&[("demo-skill", Scope::Personal)]);
        let mut server = mockito::Server::new();
        let tree = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(tree_for(OTHER))
            .expect(1)
            .create();
        let out = run_with_cache(
            &cfg,
            home.path(),
            &server.url(),
            false,
            Some(&tree_for(OTHER)),
        );
        tree.assert();
        assert_eq!(out.rows[0].upstream, UpstreamState::Behind);
        assert_eq!(out.rows[0].latest.as_deref(), Some("fedcba9"));

        let mut server = mockito::Server::new();
        let failing = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_status(500)
            .expect(1)
            .create();
        let out = run_with_cache(
            &cfg,
            home.path(),
            &server.url(),
            false,
            Some(&tree_for(OTHER)),
        );
        failing.assert();
        assert_eq!(out.rows[0].upstream, UpstreamState::Behind);
        assert_eq!(out.rows[0].latest.as_deref(), Some("fedcba9"));
    }

    // 같은 저장소의 스킬 둘이 모두 캐시와 다르면, 다시 묻는 것은 저장소마다 한 번입니다.
    #[test]
    fn two_skills_of_one_repository_ask_again_once() {
        let home = home_with_lock(&two_skill_lock());
        let cfg = cfg_with(&[
            ("demo-skill", Scope::Personal),
            ("second-skill", Scope::Personal),
        ]);
        let mut server = mockito::Server::new();
        let tree = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(two_skill_tree(HASH, HASH))
            .expect(1)
            .create();
        let out = run_with_cache(
            &cfg,
            home.path(),
            &server.url(),
            false,
            Some(&two_skill_tree(OTHER, OTHER)),
        );
        tree.assert();
        assert_eq!(out.rows.len(), 2);
        for row in &out.rows {
            assert_eq!(row.upstream, UpstreamState::UpToDate, "{}", row.name);
        }

        // 다시 물은 트리도 다르면 둘 다 Behind이고, 그래도 요청은 한 번입니다.
        let mut server = mockito::Server::new();
        let tree = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(two_skill_tree(OTHER, OTHER))
            .expect(1)
            .create();
        let out = run_with_cache(
            &cfg,
            home.path(),
            &server.url(),
            false,
            Some(&two_skill_tree(OTHER, OTHER)),
        );
        tree.assert();
        for row in &out.rows {
            assert_eq!(row.upstream, UpstreamState::Behind, "{}", row.name);
        }
    }

    // 다시 묻지 못하면(서버 오류, 읽을 수 없는 답) 캐시의 트리를 지우지 않고 그 답대로 둡니다.
    // 같은 저장소의 다른 스킬도 그 캐시로 답하고 다시 묻지 않습니다. (요청은 저장소마다 한 번)
    #[test]
    fn a_refresh_that_cannot_be_had_keeps_the_cached_tree_for_every_skill() {
        let home = home_with_lock(&two_skill_lock());
        let cfg = cfg_with(&[
            ("demo-skill", Scope::Personal),
            ("second-skill", Scope::Personal),
        ]);
        // demo-skill은 캐시의 해시가 기록과 달라 다시 묻고, second-skill은 캐시가 기록과 같습니다.
        let cached = two_skill_tree(OTHER, HASH);
        for (label, status, body) in [("읽을 수 없는 답", 200, "nope"), ("서버 오류", 500, "")]
        {
            let mut server = mockito::Server::new();
            let tree = server
                .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
                .match_query("recursive=1")
                .with_status(status)
                .with_body(body)
                .expect(1)
                .create();
            let out = run_with_cache(&cfg, home.path(), &server.url(), false, Some(&cached));
            tree.assert();
            let state: Vec<(&str, UpstreamState, Option<&str>)> = out
                .rows
                .iter()
                .map(|r| (r.name.as_str(), r.upstream, r.latest.as_deref()))
                .collect();
            assert_eq!(
                state,
                [
                    ("demo-skill", UpstreamState::Behind, Some("fedcba9")),
                    ("second-skill", UpstreamState::UpToDate, Some("0123456")),
                ],
                "{label}"
            );
            assert_eq!(
                out.cached_after.as_deref(),
                Some(cached.as_str()),
                "{label}"
            );
        }
    }

    // 다시 묻지 못한 저장소는 이번 실행에서 다시 묻지 않습니다. 같은 저장소의 다음 스킬도 캐시와 달라
    // 다시 물을 까닭이 있지만 요청은 한 번이고, 둘 다 캐시의 답대로 Behind입니다.
    #[test]
    fn a_refresh_that_cannot_be_had_is_not_tried_again_for_a_differing_skill() {
        let home = home_with_lock(&two_skill_lock());
        let cfg = cfg_with(&[
            ("demo-skill", Scope::Personal),
            ("second-skill", Scope::Personal),
        ]);
        // 두 스킬 모두 캐시의 해시가 기록과 다릅니다.
        let cached = two_skill_tree(OTHER, OTHER);
        for (label, status, body) in [("서버 오류", 500, ""), ("읽을 수 없는 답", 200, "nope")]
        {
            let mut server = mockito::Server::new();
            let tree = server
                .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
                .match_query("recursive=1")
                .with_status(status)
                .with_body(body)
                .expect(1)
                .create();
            let out = run_with_cache(&cfg, home.path(), &server.url(), false, Some(&cached));
            tree.assert();
            let state: Vec<(&str, UpstreamState, Option<&str>)> = out
                .rows
                .iter()
                .map(|r| (r.name.as_str(), r.upstream, r.latest.as_deref()))
                .collect();
            assert_eq!(
                state,
                [
                    ("demo-skill", UpstreamState::Behind, Some("fedcba9")),
                    ("second-skill", UpstreamState::Behind, Some("fedcba9")),
                ],
                "{label}"
            );
            assert_eq!(
                out.cached_after.as_deref(),
                Some(cached.as_str()),
                "{label}"
            );
        }
    }

    // 다시 물은 답을 읽었는데 그 스킬의 폴더가 없으면 옛 캐시의 답(뒤처짐)이 아니라 "알 수 없음"입니다.
    #[test]
    fn a_refreshed_tree_without_the_folder_is_unknown() {
        let home = home_with_lock(LOCK);
        let cfg = cfg_with(&[("demo-skill", Scope::Personal)]);
        let mut server = mockito::Server::new();
        let fresh = format!(r#"{{"sha":"{}","tree":[]}}"#, "a".repeat(40));
        let tree = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(&fresh)
            .expect(1)
            .create();
        let out = run_with_cache(
            &cfg,
            home.path(),
            &server.url(),
            false,
            Some(&tree_for(OTHER)),
        );
        tree.assert();
        assert_eq!(out.rows[0].upstream, UpstreamState::Unknown);
        assert_eq!(out.rows[0].latest, None);
        assert_eq!(out.rows[0].head.as_deref(), Some("0123456"));
        // 읽은 새 트리가 캐시가 됩니다.
        assert_eq!(out.cached_after.as_deref(), Some(fresh.as_str()));
    }

    // 다시 물었더니 404(저장소가 없어졌거나 비공개)면 "답을 받았는데 없다"입니다.
    // 줄은 "알 수 없음"이고, 캐시의 트리는 그대로 두며, 조회 실패로 남기지 않습니다.
    #[test]
    fn a_refresh_answered_not_found_is_unknown_and_keeps_the_cache() {
        let home = home_with_lock(LOCK);
        let cfg = cfg_with(&[("demo-skill", Scope::Personal)]);
        let mut server = mockito::Server::new();
        let tree = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_status(404)
            .expect(1)
            .create();
        let cached = tree_for(OTHER);
        let out = run_with_cache(&cfg, home.path(), &server.url(), false, Some(&cached));
        tree.assert();
        assert_eq!(out.rows[0].upstream, UpstreamState::Unknown);
        assert_eq!(out.rows[0].latest, None);
        assert_eq!(out.cached_after.as_deref(), Some(cached.as_str()));
        assert_eq!(out.statuses.len(), 1);
        assert_eq!(out.statuses[0].source, "github");
        assert!(out.statuses[0].ok, "{:?}", out.statuses);
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }

    // 다시 물은 답이 404면, 그 저장소에서 캐시의 답이 기록과 다른 스킬은 어느 것을 먼저 보았든 모두 "알 수 없음"입니다.
    // 캐시의 답이 기록과 같은 스킬은 그대로 최신입니다. 요청은 한 번이고 캐시의 트리는 그대로입니다.
    #[test]
    fn a_refresh_answered_not_found_is_unknown_for_every_differing_skill() {
        let home = home_with_lock(&three_skill_lock());
        // demo-skill과 third-skill은 캐시의 해시가 기록과 다르고, second-skill은 같습니다.
        let cached = three_skill_tree(OTHER, HASH, OTHER);
        // 설정에 적은 순서 그대로, 거꾸로, 그리고 캐시와 같은 스킬을 맨 앞에 둔 순서입니다.
        for order in [
            ["demo-skill", "second-skill", "third-skill"],
            ["third-skill", "second-skill", "demo-skill"],
            ["second-skill", "third-skill", "demo-skill"],
        ] {
            let items = order.map(|name| (name, Scope::Personal));
            let cfg = cfg_with(&items);
            let mut server = mockito::Server::new();
            let tree = server
                .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
                .match_query("recursive=1")
                .with_status(404)
                .expect(1)
                .create();
            let out = run_with_cache(&cfg, home.path(), &server.url(), false, Some(&cached));
            tree.assert();
            // 줄은 설정 순서 그대로입니다.
            let names: Vec<&str> = out.rows.iter().map(|r| r.name.as_str()).collect();
            assert_eq!(names, order);
            let state = |name: &str| {
                let row = out.rows.iter().find(|r| r.name == name).unwrap();
                (row.upstream, row.latest.as_deref())
            };
            assert_eq!(
                state("demo-skill"),
                (UpstreamState::Unknown, None),
                "{order:?}"
            );
            assert_eq!(
                state("second-skill"),
                (UpstreamState::UpToDate, Some("0123456")),
                "{order:?}"
            );
            assert_eq!(
                state("third-skill"),
                (UpstreamState::Unknown, None),
                "{order:?}"
            );
            assert_eq!(
                out.cached_after.as_deref(),
                Some(cached.as_str()),
                "{order:?}"
            );
            // 404는 조회 실패가 아닙니다.
            assert!(out.statuses.iter().all(|s| s.ok), "{:?}", out.statuses);
            assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        }
    }

    // 캐시가 없어 이번 실행에서 네트워크로 받은 저장소는 같은 저장소의 다른 스킬 때문에 다시 묻지 않습니다.
    // (받은 답이 기록과 달라도 한 번 더 묻지 않습니다)
    #[test]
    fn a_tree_fetched_in_this_run_is_not_asked_again() {
        let home = home_with_lock(&two_skill_lock());
        let cfg = cfg_with(&[
            ("demo-skill", Scope::Personal),
            ("second-skill", Scope::Personal),
        ]);
        let mut server = mockito::Server::new();
        let tree = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(two_skill_tree(OTHER, OTHER))
            .expect(1)
            .create();
        let out = run(&cfg, home.path(), &server.url(), false);
        tree.assert();
        assert_eq!(out.rows.len(), 2);
        for row in &out.rows {
            assert_eq!(row.upstream, UpstreamState::Behind, "{}", row.name);
        }
    }

    // 다시 물은 답이 404인 저장소의 "알 수 없음"은 그 저장소의 스킬에만 갑니다. 다른 저장소의 스킬은 제 저장소에 다시 물은
    // 답대로입니다. 404인 저장소의 스킬을 먼저 보든 나중에 보든 같고, 요청은 저장소마다 한 번입니다.
    #[test]
    fn a_404_of_one_repository_leaves_the_skills_of_another_alone() {
        // 두 저장소(demo/demo-skills, demo/other-skills)의 스킬입니다. 기록의 해시는 둘 다 HASH입니다.
        let lock = format!(
            r#"{{"skills":{{
            "demo-skill":{{"source":"demo/demo-skills","sourceType":"github","skillPath":"skills/demo-skill/SKILL.md","skillFolderHash":"{HASH}"}},
            "other-skill":{{"source":"demo/other-skills","sourceType":"github","skillPath":"skills/other-skill/SKILL.md","skillFolderHash":"{HASH}"}}
        }}}}"#
        );
        let home = home_with_lock(&lock);
        // other-skill 폴더의 해시가 hash인 demo/other-skills의 원본 트리입니다.
        let other_tree = |hash: &str| {
            format!(
                r#"{{"sha":"{}","tree":[{{"path":"skills/other-skill","type":"tree","sha":"{hash}"}}]}}"#,
                "b".repeat(40)
            )
        };
        for order in [["demo-skill", "other-skill"], ["other-skill", "demo-skill"]] {
            let items = order.map(|name| (name, Scope::Personal));
            let cfg = cfg_with(&items);
            let mut server = mockito::Server::new();
            let not_found = server
                .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
                .match_query("recursive=1")
                .with_status(404)
                .expect(1)
                .create();
            let answered = server
                .mock("GET", "/repos/demo/other-skills/git/trees/HEAD")
                .match_query("recursive=1")
                .with_body(other_tree(HASH))
                .expect(1)
                .create();
            // 두 저장소 모두 24시간 안의 캐시가 있고, 캐시의 해시(OTHER)가 기록과 달라 둘 다 다시 묻습니다.
            let cache_dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(cache_dir.path().into(), now());
            cache
                .put("github/trees/demo/demo-skills", &tree_for(OTHER))
                .unwrap();
            cache
                .put("github/trees/demo/other-skills", &other_tree(OTHER))
                .unwrap();
            let http = Http::new().unwrap();
            let sources = Sources {
                github_api: server.url(),
                ..Sources::default()
            };
            let mut net = Net::new(&http, &cache, &sources, false, now());
            let (mut warnings, mut used) = (Vec::new(), UsedSources::default());
            let rows = check_skill_items(
                &cfg,
                &cfg.items.iter().collect::<Vec<_>>(),
                home.path(),
                &mut net,
                &mut used,
                &mut warnings,
            );
            not_found.assert();
            answered.assert();
            let state = |name: &str| {
                let row = rows.iter().find(|r| r.name == name).unwrap();
                (row.upstream, row.latest.as_deref())
            };
            assert_eq!(
                state("demo-skill"),
                (UpstreamState::Unknown, None),
                "{order:?}"
            );
            assert_eq!(
                state("other-skill"),
                (UpstreamState::UpToDate, Some("0123456")),
                "{order:?}"
            );
        }
    }

    #[test]
    fn github_source_is_noted_for_the_item_scope() {
        let home = home_with_lock(LOCK);
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(tree_for(HASH))
            .create();
        // 회사 스킬만 있으면 회사에만 적힙니다.
        let out = run(
            &cfg_with(&[("demo-skill", Scope::Company)]),
            home.path(),
            &server.url(),
            false,
        );
        assert!(out.used.contains(Scope::Company, "github"));
        assert!(!out.used.contains(Scope::Personal, "github"));
        assert_eq!(out.statuses.len(), 1);
        assert_eq!(out.statuses[0].source, "github");

        let out = run(
            &cfg_with(&[("demo-skill", Scope::Personal)]),
            home.path(),
            &server.url(),
            false,
        );
        assert!(out.used.contains(Scope::Personal, "github"));
        assert!(!out.used.contains(Scope::Company, "github"));
    }
}
