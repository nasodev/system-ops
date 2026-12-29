// 조회 결과를 데이터 폴더 아래 파일로 캐시합니다. 파일은 600, 폴더는 700입니다.
// 저장 시각은 파일 mtime 대신 같은 이름의 `.at` 파일(RFC3339)에 적습니다. 테스트가 시각을 고정하기 위해서입니다.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Context;
use chrono::{DateTime, Utc};

pub struct Cache {
    dir: PathBuf,
    now: DateTime<Utc>,
}

impl Cache {
    pub fn new(dir: PathBuf, now: DateTime<Utc>) -> Cache {
        Cache { dir, now }
    }

    // max_age 안에 저장된 내용만 돌려줍니다.
    pub fn get(&self, key: &str, max_age: chrono::Duration) -> Option<String> {
        let (body_path, at_path) = self.paths(key);
        let at_text = std::fs::read_to_string(at_path).ok()?;
        // `?`: 읽거나 해석하지 못하면 None으로 끝냅니다.
        let saved_at = DateTime::parse_from_rfc3339(at_text.trim()).ok()?;
        if self.now - saved_at.with_timezone(&Utc) > max_age {
            return None;
        }
        read_body(body_path)
    }

    // 저장된 지 얼마나 됐든 내용이 있으면 돌려줍니다.
    pub fn get_any_age(&self, key: &str) -> Option<String> {
        let (body_path, _) = self.paths(key);
        read_body(body_path)
    }

    // 저장된 시각을 돌려줍니다. 시각 파일이 없거나 읽을 수 없으면 None입니다.
    pub fn saved_at(&self, key: &str) -> Option<DateTime<Utc>> {
        let (_, at_path) = self.paths(key);
        let at_text = std::fs::read_to_string(at_path).ok()?;
        let saved_at = DateTime::parse_from_rfc3339(at_text.trim()).ok()?;
        Some(saved_at.with_timezone(&Utc))
    }

    pub fn put(&self, key: &str, body: &str) -> anyhow::Result<()> {
        let (body_path, at_path) = self.paths(key);
        if let Some(parent) = body_path.parent() {
            // 새로 만드는 폴더는 모두 700입니다.
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)
                .with_context(|| format!("캐시 폴더를 만들 수 없습니다: {}", parent.display()))?;
        }
        write_private(&body_path, body, "캐시 파일")?;
        write_private(&at_path, &self.now.to_rfc3339(), "캐시 파일")
    }

    // 저장된 내용과 시각 파일을 지웁니다. 이미 없으면 그냥 넘어갑니다.
    pub fn remove(&self, key: &str) {
        let (body_path, at_path) = self.paths(key);
        // 지우지 못해도(없거나 권한 문제) 조회 흐름을 멈추지 않으려고 오류는 버립니다.
        let _ = std::fs::remove_file(body_path);
        let _ = std::fs::remove_file(at_path);
    }

    // 요청 한도에 걸린 한도의 열쇠가 다시 찰 때를 적습니다. 캐시 열쇠는 `_limits/<한도의 열쇠>`라 출처 이름의 폴더 밖에 있어
    // 같은 이름의 패키지나 제품의 캐시(`<출처>/<이름>`)와 겹치지 않습니다. 본문은 RFC 3339 시각의 JSON 글입니다.
    // 한도의 열쇠는 출처 이름이고, GitHub 토큰을 실은 요청만 github-login입니다.
    pub fn put_limit(&self, limit: &str, until: DateTime<Utc>) -> anyhow::Result<()> {
        let body = serde_json::to_string(&until)?;
        self.put(&limit_key(limit), &body)
    }

    // 적어 둔 다시 찰 때를 읽습니다. 그때가 지금보다 늦고 지금 + LIMIT_MAX보다 늦지 않을 때만 돌려줍니다.
    // 없거나 시각으로 읽지 못하는 본문, 이미 지난 때, 너무 먼 때(시계가 틀렸을 수 있음)는 None입니다.
    pub fn limit_until(&self, limit: &str) -> Option<DateTime<Utc>> {
        let body = self.get_any_age(&limit_key(limit))?;
        let until: DateTime<Utc> = serde_json::from_str(&body).ok()?;
        (until > self.now && until <= self.now + super::LIMIT_MAX).then_some(until)
    }

    // 키를 (내용 파일, 시각 파일) 경로로 바꿉니다.
    // `/`로 나눈 조각마다 [A-Za-z0-9._-] 밖의 글자는 `_`로 바꾸고, 빈 조각과 `.`/`..`도 `_`로 바꿔서
    // 키가 캐시 폴더 밖으로 나갈 수 없게 합니다.
    fn paths(&self, key: &str) -> (PathBuf, PathBuf) {
        let mut parts: Vec<String> = key.split('/').map(safe_part).collect();
        // split은 항상 조각을 하나 이상 주므로 pop은 실패하지 않습니다.
        let last = parts.pop().unwrap_or_else(|| "_".to_string());
        let mut folder = self.dir.clone();
        for part in &parts {
            folder.push(part);
        }
        (
            folder.join(format!("{last}.json")),
            folder.join(format!("{last}.at")),
        )
    }
}

// 한도의 때를 적는 캐시 열쇠입니다. 한도의 열쇠는 소문자 낱말이거나 github-login이라 `_limits`와 겹치지 않습니다.
fn limit_key(limit: &str) -> String {
    format!("_limits/{limit}")
}

fn safe_part(part: &str) -> String {
    if part.is_empty() || part == "." || part == ".." {
        return "_".to_string();
    }
    part.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

// 임시 파일 이름에 붙이는 번호입니다. 프로세스 전체에서 하나를 공유하며, 부를 때마다 1씩 커집니다.
// (static + AtomicU64: 여러 스레드가 동시에 불러도 같은 번호가 나가지 않는 전역 카운터입니다)
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

// 대상 파일과 같은 폴더에 둘 임시 파일 경로입니다. `.{이름}.tmp-{프로세스 번호}-{호출 번호}`
// 프로세스 번호만 쓰면 한 프로세스 안의 여러 스레드가 같은 키를 쓸 때 임시 파일이 겹칩니다.
fn temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!(".{name}.tmp-{}-{counter}", std::process::id()))
}

// 같은 폴더의 임시 파일(600)에 먼저 쓰고, 다 쓴 뒤 rename으로 대상 파일을 바꿉니다.
// 쓰다가 멈추거나 동시에 읽어도 반쯤 쓰인 파일은 보이지 않습니다. (rename은 대상 자리의 링크를 따라가지도 않습니다)
// what은 오류 문구에 쓰는 이름입니다. (예: "캐시 파일", "보고서 파일")
pub(crate) fn write_private(path: &Path, text: &str, what: &str) -> anyhow::Result<()> {
    write_atomic(path, text, what, 0o600)
}

// 없는 폴더와 없는 윗 폴더를 모두 700으로 만듭니다. 이미 있는 폴더는 그대로 둡니다.
// 에이전트 명령(agent wake, 에이전트 상태 파일), 사람 없이 도는 점검, 예약(schedule on)과 올리기의 시도 기록이 데이터 폴더를 만들 때 이 함수를 부릅니다.
pub(crate) fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

// write_private와 같지만 파일 권한(mode)을 직접 정합니다.
pub(crate) fn write_atomic(path: &Path, text: &str, what: &str, mode: u32) -> anyhow::Result<()> {
    let tmp = temp_path(path);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(&tmp)
        .with_context(|| format!("{what}을 쓸 수 없습니다: {}", path.display()))?;
    // 임시 파일이 이미 있었거나 umask가 권한을 줄였을 수 있으므로, 내용을 쓰기 전에 권한부터 고칩니다.
    file.set_permissions(std::fs::Permissions::from_mode(mode))?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = written {
        // 실패하면 임시 파일을 남기지 않습니다.
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("{what}을 쓸 수 없습니다: {}", path.display()));
    }
    Ok(())
}

// 내용이 빈 파일은 없는 것으로 봅니다.
fn read_body(path: PathBuf) -> Option<String> {
    let body = std::fs::read_to_string(path).ok()?;
    if body.is_empty() { None } else { Some(body) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn cache_respects_max_age_and_any_age() {
        let d = tempfile::tempdir().unwrap();
        let t0 = Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap();
        Cache::new(d.path().into(), t0)
            .put("osv/v/GHSA-x:1", "{}")
            .unwrap();
        let later = Cache::new(d.path().into(), t0 + chrono::Duration::hours(25));
        assert_eq!(
            later.get("osv/v/GHSA-x:1", chrono::Duration::hours(24)),
            None
        );
        assert_eq!(later.get_any_age("osv/v/GHSA-x:1").as_deref(), Some("{}"));
        // 키의 이상한 글자는 파일 이름에서 바뀌지만 같은 키로는 다시 찾을 수 있습니다.
        let mode = std::fs::metadata(d.path().join("osv/v/GHSA-x_1.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn fresh_entry_is_returned_within_max_age() {
        let d = tempfile::tempdir().unwrap();
        let t0 = Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap();
        Cache::new(d.path().into(), t0).put("k", "body").unwrap();
        let soon = Cache::new(d.path().into(), t0 + chrono::Duration::hours(23));
        assert_eq!(
            soon.get("k", chrono::Duration::hours(24)).as_deref(),
            Some("body")
        );
        assert_eq!(soon.get("missing", chrono::Duration::hours(24)), None);
        assert_eq!(soon.get_any_age("missing"), None);
    }

    #[test]
    fn directories_are_700_and_put_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("cache");
        let t0 = Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap();
        let cache = Cache::new(root.clone(), t0);
        cache.put("a/b/c", "one").unwrap();
        cache.put("a/b/c", "two").unwrap();
        assert_eq!(cache.get_any_age("a/b/c").as_deref(), Some("two"));
        for dir in [root.clone(), root.join("a"), root.join("a/b")] {
            let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", dir.display());
        }
        let at_mode = std::fs::metadata(root.join("a/b/c.at"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(at_mode, 0o600);
    }

    #[test]
    fn empty_body_is_a_miss() {
        let d = tempfile::tempdir().unwrap();
        let t0 = Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap();
        let cache = Cache::new(d.path().into(), t0);
        // 쓰다가 끊긴 것처럼 빈 내용 파일과 새 시각 파일만 남은 경우입니다.
        std::fs::write(d.path().join("k.json"), "").unwrap();
        std::fs::write(d.path().join("k.at"), t0.to_rfc3339()).unwrap();
        assert_eq!(cache.get("k", chrono::Duration::hours(24)), None);
        assert_eq!(cache.get_any_age("k"), None);
    }

    #[test]
    fn put_leaves_no_temp_files() {
        let d = tempfile::tempdir().unwrap();
        let t0 = Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap();
        Cache::new(d.path().into(), t0).put("k", "body").unwrap();
        let mut names: Vec<String> = std::fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec!["k.at", "k.json"]);
    }

    #[test]
    fn cache_temp_names_are_unique_per_call() {
        let target = Path::new("/c/osv/k.json");
        let a = temp_path(target);
        let b = temp_path(target);
        assert_ne!(a, b);
        // 대상과 같은 폴더에, 점으로 시작하는 `.{이름}.tmp-{pid}-{번호}` 모양입니다.
        for tmp in [&a, &b] {
            assert_eq!(tmp.parent(), target.parent());
            let name = tmp.file_name().unwrap().to_string_lossy().into_owned();
            let prefix = format!(".k.json.tmp-{}-", std::process::id());
            assert!(name.starts_with(&prefix), "{name}");
            assert!(name[prefix.len()..].parse::<u64>().is_ok(), "{name}");
        }
        // 여러 스레드가 동시에 불러도 겹치지 않습니다.
        let handles: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    (0..50)
                        .map(|_| temp_path(Path::new("/c/x")))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut all = std::collections::HashSet::new();
        for handle in handles {
            for path in handle.join().unwrap() {
                assert!(all.insert(path), "겹치는 임시 파일 이름");
            }
        }
        assert_eq!(all.len(), 400);
    }

    #[test]
    fn saved_at_returns_the_time_written_with_put() {
        let d = tempfile::tempdir().unwrap();
        let t0 = Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap();
        let cache = Cache::new(d.path().into(), t0);
        cache.put("k", "body").unwrap();
        assert_eq!(cache.saved_at("k"), Some(t0));
        assert_eq!(cache.saved_at("missing"), None);
    }

    #[test]
    fn dotdot_key_cannot_escape_cache_dir() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("cache");
        let t0 = Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap();
        let cache = Cache::new(root.clone(), t0);
        cache.put("../x", "body").unwrap();
        assert!(!d.path().join("x.json").exists());
        assert!(root.join("_/x.json").exists());
        assert_eq!(cache.get_any_age("../x").as_deref(), Some("body"));
        // 빈 조각과 `.` 조각도 `_`가 됩니다.
        cache.put("a//./b", "body2").unwrap();
        assert!(root.join("a/_/_/b.json").exists());
    }

    #[test]
    fn limit_times_are_kept_per_source_outside_the_source_folders() {
        let d = tempfile::tempdir().unwrap();
        let t0 = Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap();
        let cache = Cache::new(d.path().into(), t0);
        let until = t0 + chrono::Duration::minutes(10);
        cache.put("npm/limit", "body").unwrap();
        cache.put_limit("npm", until).unwrap();
        // 같은 이름의 패키지 캐시와 겹치지 않습니다.
        assert_eq!(cache.get_any_age("npm/limit").as_deref(), Some("body"));
        assert_eq!(cache.limit_until("npm"), Some(until));
        assert_eq!(cache.limit_until("github"), None);
        assert!(d.path().join("_limits/npm.json").exists());
        // 시각이 아닌 본문은 없는 것으로 봅니다.
        cache.put("_limits/github", "not a time").unwrap();
        assert_eq!(cache.limit_until("github"), None);
        // 지난 때는 없는 것으로 봅니다.
        cache
            .put_limit("pypi", t0 - chrono::Duration::minutes(1))
            .unwrap();
        assert_eq!(cache.limit_until("pypi"), None);
    }

    #[test]
    fn create_private_dir_makes_missing_folders_700_and_leaves_an_existing_one() {
        let d = tempfile::tempdir().unwrap();
        let b = d.path().join("a/b");
        create_private_dir(&b).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&d.path().join("a")), mode(&b)), (0o700, 0o700));
        let old = d.path().join("old");
        std::fs::create_dir(&old).unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(create_private_dir(&old).is_ok());
        assert_eq!(mode(&old), 0o755);
    }
}
