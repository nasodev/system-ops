// OSV에서 취약점을 조회하고, 같은 취약점의 여러 이름(GHSA·CVE 등)을 하나로 합칩니다.
// 보내는 것은 공개 패키지 이름·버전뿐이며, 비공개 패키지는 어떤 요청에도 넣지 않습니다.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use crate::collect::lockfile::{Ecosystem, Package, PackageKey};
use crate::lookup::{OSV, PARSE_FAILED};
use crate::net::{DAY, Net};
use crate::versions::compare_versions;

const SOURCE: &str = OSV;
// querybatch에 한 번에 보내는 질의 수입니다.
const BATCH_SIZE: usize = 500;
// 한 번에 다 받지 못한 결과(next_page_token이 있는 경우)를 알릴 때 남기는 문구입니다.
const TRUNCATED: &str = "결과가 많아 일부만 읽었습니다";

// 선언 순서가 곧 심각도 순서입니다. (derive(PartialOrd, Ord)가 위에서 아래로 작은 값으로 봅니다)
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum VulnSeverity {
    Unknown,
    Low,
    Moderate,
    High,
    Critical,
}

// OSV 취약점 하나입니다.
#[derive(Clone, Debug, PartialEq)]
pub struct Vuln {
    pub id: String,
    pub aliases: Vec<String>,
    pub severity: VulnSeverity,
    pub fixed: Vec<String>,
}

// 같은 취약점을 가리키는 Vuln들을 하나로 묶은 것입니다.
#[derive(Clone, Debug, PartialEq)]
pub struct VulnGroup {
    pub display_id: String,
    pub ids: Vec<String>,
    pub cves: Vec<String>,
    // id·alias 가운데 `MAL-`로 시작하는 것입니다. 있으면 악성 패키지로 알려진 것입니다. (OSV 악성 패키지 목록)
    pub malicious: Vec<String>,
    pub severity: VulnSeverity,
    pub fixed: Option<String>,
}

fn query_cache_key(package: &Package) -> String {
    format!(
        "osv/q/{}/{}@{}",
        package.ecosystem.osv_name(),
        package.name,
        package.version
    )
}

// 응답이 준 id는 주소에 들어가므로, 알려진 id 모양(영문·숫자·`.`·`_`·`:`·`-`, 128자 이하)만 받습니다.
// 첫 글자가 `.`이면 `..`처럼 주소 경로를 바꿀 수 있어 받지 않습니다.
fn is_valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
}

// 패키지별 캐시를 읽습니다. 온라인이면 24시간 안의 것만, offline이면 오래된 것도 씁니다.
// 읽을 수 없는 캐시는 실패로 남기고 지운 뒤 None을 돌려줍니다.
fn read_cached_ids(net: &mut Net, key: &str) -> Option<Vec<String>> {
    let body = if net.offline {
        net.cache.get_any_age(key)?
    } else {
        net.cache.get(key, DAY)?
    };
    let ids = parse_cached_ids(&body);
    if ids.is_none() {
        net.record_failure(SOURCE, PARSE_FAILED.to_string());
        net.cache.remove(key);
    } else {
        // 캐시로 채운 출처로 남깁니다.
        net.record_cache_hit(SOURCE, key);
    }
    ids
}

// 캐시에 적어 둔 id 목록(JSON 배열)을 읽습니다. 읽을 수 없으면 None입니다.
// 캐시 파일도 믿지 않고 모양이 맞지 않는 id는 버립니다.
fn parse_cached_ids(body: &str) -> Option<Vec<String>> {
    let ids = serde_json::from_str::<Vec<String>>(body).ok()?;
    Some(ids.into_iter().filter(|id| is_valid_id(id)).collect())
}

// 온라인 조회가 실패한 묶음의 패키지는, 기간이 지난 캐시라도 있으면 그것을 씁니다.
// 조회가 한 번 실패했다고 알던 취약점이 보고서에서 사라지지 않게 하려는 것입니다. 실패 기록은 그대로 둡니다.
fn use_stale_ids(net: &Net, chunk: &[&Package], found: &mut HashMap<PackageKey, Vec<String>>) {
    for package in chunk {
        let stale = net.cache.get_any_age(&query_cache_key(package));
        // and_then: 캐시가 있을 때만 읽어 보고, 읽을 수 없으면 None입니다.
        if let Some(ids) = stale.as_deref().and_then(parse_cached_ids) {
            found.insert(package.key(), ids);
        }
    }
}

// 비공개가 아닌 패키지의 취약점 id 목록을 가져옵니다.
// 캐시에 있는 것은 그대로 쓰고, 없는 것만 500개씩 querybatch로 묻습니다.
// 묻다가 실패한 묶음은 기간이 지난 캐시라도 있으면 그것을 씁니다.
// offline이면 캐시에 있는 것만 담기고, 없는 패키지는 결과에 빠집니다.
pub fn query_packages(net: &mut Net, packages: &[Package]) -> HashMap<PackageKey, Vec<String>> {
    let mut found: HashMap<PackageKey, Vec<String>> = HashMap::new();
    let mut missing: Vec<&Package> = Vec::new();
    let mut seen: HashSet<PackageKey> = HashSet::new();
    for package in packages {
        if package.private || !seen.insert(package.key()) {
            continue;
        }
        match read_cached_ids(net, &query_cache_key(package)) {
            Some(ids) => {
                found.insert(package.key(), ids);
            }
            None => missing.push(package),
        }
    }
    if net.offline {
        // 캐시에 없어서 묻지 못한 패키지가 있으면 오프라인이라 못 물었다고 남깁니다.
        if !missing.is_empty() {
            net.record_offline(SOURCE);
        }
        return found;
    }
    let url = format!("{}/v1/querybatch", net.sources.osv);
    // chunks: 목록을 최대 500개씩 나눠서 차례로 줍니다.
    for chunk in missing.chunks(BATCH_SIZE) {
        let queries: Vec<serde_json::Value> = chunk
            .iter()
            .map(|p| {
                serde_json::json!({
                    "package": {"name": p.name, "ecosystem": p.ecosystem.osv_name()},
                    "version": p.version,
                })
            })
            .collect();
        let body = serde_json::json!({ "queries": queries });
        let Some(text) = net.post(SOURCE, &url, &body) else {
            // 오류는 post가 이미 기록했습니다. 404면 ok로 남았으니 여기서 실패로 바꿉니다.
            net.record_not_found(SOURCE);
            use_stale_ids(net, chunk, &mut found);
            continue;
        };
        let Some(per_query) = parse_batch(&text, chunk.len()) else {
            net.record_failure(SOURCE, PARSE_FAILED.to_string());
            use_stale_ids(net, chunk, &mut found);
            continue;
        };
        // zip: results[i]를 i번째 질의와 짝지어 줍니다.
        for (package, (ids, truncated)) in chunk.iter().zip(per_query.results) {
            if truncated {
                // 일부만 읽은 목록은 이번 실행에서만 쓰고, 24시간 캐시에는 남기지 않습니다.
                net.record_failure(SOURCE, TRUNCATED.to_string());
            } else {
                let cached = serde_json::to_string(&ids).unwrap_or_else(|_| "[]".to_string());
                if let Err(e) = net.cache.put(&query_cache_key(package), &cached) {
                    net.warn(format!("경고: 캐시를 쓰지 못했습니다: {e:#}"));
                }
            }
            found.insert(package.key(), ids);
        }
        // 이번 응답에서 알게 된 modified를 기억해 둡니다. 상세 캐시가 아직 맞는지 볼 때 씁니다.
        net.osv_modified.extend(per_query.modified);
    }
    found
}

// querybatch 응답을 읽은 결과입니다.
struct Batch {
    // 질의마다 (취약점 id 목록, 일부만 받았는지)
    results: Vec<(Vec<String>, bool)>,
    // 응답에 나온 취약점 id → modified
    modified: HashMap<String, String>,
}

// querybatch 응답에서 질의마다 (취약점 id 목록, 일부만 받았는지)를 꺼냅니다.
// next_page_token이 있으면 뒷부분이 더 있다는 뜻이라 일부만 받은 것으로 봅니다.
// 결과 개수가 질의 개수와 다르면 어느 결과가 어느 질의 것인지 알 수 없어 None입니다.
// 응답에 `modified`가 있으면 id별로 함께 꺼냅니다.
fn parse_batch(text: &str, expected: usize) -> Option<Batch> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let results = value["results"].as_array()?;
    if results.len() != expected {
        return None;
    }
    let mut modified = HashMap::new();
    let all = results
        .iter()
        .map(|result| {
            // vulns가 없으면 취약점 없음입니다. 주소에 쓸 수 없는 모양의 id는 버립니다.
            let mut ids = Vec::new();
            for vuln in result["vulns"].as_array().into_iter().flatten() {
                let Some(id) = vuln["id"].as_str().filter(|id| is_valid_id(id)) else {
                    continue;
                };
                ids.push(id.to_string());
                if let Some(value) = vuln["modified"].as_str() {
                    modified.insert(id.to_string(), value.to_string());
                }
            }
            (ids, !result["next_page_token"].is_null())
        })
        .collect();
    Some(Batch {
        results: all,
        modified,
    })
}

// 캐시에 저장된 상세 본문의 `modified` 값을 읽습니다.
fn cached_modified(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    value["modified"].as_str().map(str::to_string)
}

// 취약점 상세를 가져옵니다. 없거나 읽을 수 없으면 None입니다.
// 이번 querybatch 응답에서 이 id의 modified를 알면, 캐시가 얼마나 오래됐든 modified가 같을 때만 캐시를 쓰고
// 다르면(또는 캐시가 없으면) 다시 받습니다. modified를 모르면(패키지별 캐시에서 온 id) 24시간 기준을 씁니다.
pub fn fetch_vuln(net: &mut Net, id: &str) -> Option<serde_json::Value> {
    let key = format!("osv/v/{id}");
    let url = format!("{}/v1/vulns/{id}", net.sources.osv);
    let body = match net.osv_modified.get(id).cloned() {
        Some(expected) => {
            let cached = net.cache.get_any_age(&key);
            if let Some(body) = cached.filter(|b| cached_modified(b).as_deref() == Some(&expected))
            {
                net.record_cache_hit(SOURCE, &key);
                body
            } else {
                // 받은 id의 상세라서 404도 조회 실패입니다. 캐시가 낡았으니 24시간 안이어도 먼저 요청합니다.
                net.fetch_required_refresh(SOURCE, &key, &url)?
            }
        }
        // 받은 id의 상세라서 404도 조회 실패입니다.
        None => net.fetch_required(SOURCE, &key, &url)?,
    };
    match serde_json::from_str::<serde_json::Value>(&body) {
        Ok(value) if value.is_object() => Some(value),
        _ => {
            // HTTP는 성공했지만 읽지 못했으니 실패로 남기고, 읽을 수 없는 내용은 캐시에서 지웁니다.
            net.record_failure(SOURCE, PARSE_FAILED.to_string());
            net.cache.remove(&key);
            None
        }
    }
}

fn parse_severity(json: &serde_json::Value) -> VulnSeverity {
    match json["database_specific"]["severity"].as_str() {
        Some("LOW") => VulnSeverity::Low,
        Some("MODERATE") | Some("MEDIUM") => VulnSeverity::Moderate,
        Some("HIGH") => VulnSeverity::High,
        Some("CRITICAL") => VulnSeverity::Critical,
        _ => VulnSeverity::Unknown,
    }
}

// PyPI 이름은 대소문자를 가리지 않고 `-`·`_`·`.`을 같게 봅니다. (PEP 503)
fn normalize_pypi(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        let c = if c == '_' || c == '.' {
            '-'
        } else {
            c.to_ascii_lowercase()
        };
        // 구분자가 연달아 나와도 하나로 봅니다.
        if c == '-' && out.ends_with('-') {
            continue;
        }
        out.push(c);
    }
    out
}

fn same_package(ecosystem: Ecosystem, a: &str, b: &str) -> bool {
    match ecosystem {
        Ecosystem::PyPI => normalize_pypi(a) == normalize_pypi(b),
        _ => a == b,
    }
}

// 상세 JSON에서 Vuln을 만듭니다. fixed는 이 패키지의 수정 버전 가운데 현재보다 큰 것만 담습니다.
pub fn parse_vuln(
    json: &serde_json::Value,
    ecosystem: Ecosystem,
    name: &str,
    version: &str,
) -> Vuln {
    let strings = |value: &serde_json::Value| -> Vec<String> {
        value
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut fixed: Vec<String> = Vec::new();
    for affected in json["affected"].as_array().into_iter().flatten() {
        let package = &affected["package"];
        let same_ecosystem = package["ecosystem"].as_str() == Some(ecosystem.osv_name());
        let same_name = package["name"]
            .as_str()
            .is_some_and(|n| same_package(ecosystem, n, name));
        if !(same_ecosystem && same_name) {
            continue;
        }
        for range in affected["ranges"].as_array().into_iter().flatten() {
            // GIT 범위의 fixed는 커밋 해시라 버전이 아닙니다. 버전 범위만 읽습니다.
            if !matches!(range["type"].as_str(), Some("SEMVER") | Some("ECOSYSTEM")) {
                continue;
            }
            for event in range["events"].as_array().into_iter().flatten() {
                if let Some(v) = event["fixed"].as_str()
                    && compare_versions(v, version) == Some(Ordering::Greater)
                {
                    fixed.push(v.to_string());
                }
            }
        }
    }
    // 버전 크기 순으로 정렬합니다. 비교할 수 없는 쌍은 같게 봅니다. (위에서 이미 읽을 수 있는 것만 담았습니다)
    fixed.sort_by(|a, b| compare_versions(a, b).unwrap_or(Ordering::Equal));
    fixed.dedup();
    Vuln {
        id: json["id"].as_str().unwrap_or_default().to_string(),
        aliases: strings(&json["aliases"]),
        severity: parse_severity(json),
        fixed,
    }
}

// union-find에서 x가 속한 묶음의 대표 번호를 찾습니다. 지나온 길은 대표에 바로 잇습니다.
fn find_root(parent: &mut [usize], x: usize) -> usize {
    let mut root = x;
    while parent[root] != root {
        root = parent[root];
    }
    let mut cur = x;
    while parent[cur] != root {
        let next = parent[cur];
        parent[cur] = root;
        cur = next;
    }
    root
}

// id나 alias가 하나라도 겹치는 취약점을 한 묶음으로 합칩니다.
pub fn group_by_alias(vulns: Vec<Vuln>) -> Vec<VulnGroup> {
    // union-find: 처음에는 취약점마다 자기가 대표입니다. 이름(id·alias)이 같은 둘을 만나면 대표를 하나로 잇습니다.
    // owner는 "이 이름을 처음 가진 취약점"입니다. 가져오지 않은 id가 alias에만 나와도 같은 이름이면 합쳐집니다.
    let mut parent: Vec<usize> = (0..vulns.len()).collect();
    let mut owner: HashMap<&str, usize> = HashMap::new();
    for (i, vuln) in vulns.iter().enumerate() {
        let names = std::iter::once(&vuln.id).chain(vuln.aliases.iter());
        for name in names {
            match owner.get(name.as_str()) {
                Some(&j) => {
                    let (a, b) = (find_root(&mut parent, i), find_root(&mut parent, j));
                    parent[a] = b;
                }
                None => {
                    owner.insert(name.as_str(), i);
                }
            }
        }
    }
    // 대표 번호별로 취약점을 모읍니다.
    let mut members: HashMap<usize, Vec<&Vuln>> = HashMap::new();
    for (i, vuln) in vulns.iter().enumerate() {
        let root = find_root(&mut parent, i);
        members.entry(root).or_default().push(vuln);
    }
    let mut groups: Vec<VulnGroup> = members.values().map(|list| build_group(list)).collect();
    groups.sort_by(|a, b| a.display_id.cmp(&b.display_id));
    groups
}

fn build_group(members: &[&Vuln]) -> VulnGroup {
    let mut ids: Vec<String> = members.iter().map(|v| v.id.clone()).collect();
    ids.sort();
    ids.dedup();
    // id와 alias 가운데 접두어가 맞는 이름만 모아 정렬합니다.
    let names_with_prefix = |prefix: &str| -> Vec<String> {
        let mut names: Vec<String> = members
            .iter()
            .flat_map(|v| std::iter::once(&v.id).chain(v.aliases.iter()))
            .filter(|n| n.starts_with(prefix))
            .cloned()
            .collect();
        names.sort();
        names.dedup();
        names
    };
    let cves = names_with_prefix("CVE-");
    let malicious = names_with_prefix("MAL-");
    let display_id = cves
        .first()
        .cloned()
        .or_else(|| names_with_prefix("GHSA-").first().cloned())
        .unwrap_or_else(|| ids[0].clone());
    let severity = members
        .iter()
        .map(|v| v.severity)
        .max()
        .unwrap_or(VulnSeverity::Unknown);
    let mut fixed: Option<&String> = None;
    for candidate in members.iter().flat_map(|v| v.fixed.iter()) {
        let smaller = match fixed {
            None => true,
            Some(best) => compare_versions(candidate, best) == Some(Ordering::Less),
        };
        if smaller {
            fixed = Some(candidate);
        }
    }
    VulnGroup {
        display_id,
        ids,
        cves,
        malicious,
        severity,
        fixed: fixed.cloned(),
    }
}

// 패키지마다 취약점을 찾아 별칭으로 합친 목록을 돌려줍니다. 취약점이 없는 패키지는 담지 않습니다.
pub fn lookup_vulns(net: &mut Net, packages: &[Package]) -> HashMap<PackageKey, Vec<VulnGroup>> {
    let ids_by_package = query_packages(net, packages);
    // 여러 패키지가 같은 id를 가져도 상세는 한 번만 받습니다.
    let mut details: HashMap<String, Option<serde_json::Value>> = HashMap::new();
    for package in packages {
        let Some(ids) = ids_by_package.get(&package.key()) else {
            continue;
        };
        for id in ids {
            if !details.contains_key(id) {
                let detail = fetch_vuln(net, id);
                details.insert(id.clone(), detail);
            }
        }
    }
    let mut result: HashMap<PackageKey, Vec<VulnGroup>> = HashMap::new();
    for package in packages {
        let Some(ids) = ids_by_package.get(&package.key()) else {
            continue;
        };
        let vulns: Vec<Vuln> = ids
            .iter()
            .map(|id| match details.get(id) {
                Some(Some(json)) => {
                    parse_vuln(json, package.ecosystem, &package.name, &package.version)
                }
                // 상세를 받지 못해도 취약점이 있다는 사실은 남깁니다. (심각도는 알 수 없음)
                _ => Vuln {
                    id: id.clone(),
                    aliases: Vec::new(),
                    severity: VulnSeverity::Unknown,
                    fixed: Vec::new(),
                },
            })
            .collect();
        let groups = group_by_alias(vulns);
        if !groups.is_empty() {
            result.insert(package.key(), groups);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Sources;
    use crate::net::cache::Cache;
    use crate::net::http::Http;
    use chrono::{TimeZone, Utc};
    use mockito::Matcher;
    use serde_json::json;

    fn t0() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    fn pkg(ecosystem: Ecosystem, name: &str, version: &str, private: bool) -> Package {
        Package {
            ecosystem,
            name: name.into(),
            version: version.into(),
            source: "package-lock.json".into(),
            private,
        }
    }

    fn npm(name: &str, version: &str) -> Package {
        pkg(Ecosystem::Npm, name, version, false)
    }

    fn vuln(id: &str, aliases: &[&str], severity: VulnSeverity, fixed: &[&str]) -> Vuln {
        Vuln {
            id: id.into(),
            aliases: aliases.iter().map(|s| s.to_string()).collect(),
            severity,
            fixed: fixed.iter().map(|s| s.to_string()).collect(),
        }
    }

    // 가짜 서버를 가리키는 Net을 만드는 도구입니다. (캐시 폴더, Http, Sources를 함께 돌려줍니다)
    struct Fixture {
        _dir: tempfile::TempDir,
        cache: Cache,
        http: Http,
        sources: Sources,
    }

    fn fixture(server: &mockito::ServerGuard, now: chrono::DateTime<Utc>) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        Fixture {
            cache: Cache::new(dir.path().into(), now),
            _dir: dir,
            http: Http::new().unwrap(),
            sources: Sources {
                osv: server.url(),
                ..Sources::default()
            },
        }
    }

    #[test]
    fn querybatch_never_sends_private_packages() {
        let mut server = mockito::Server::new();
        let public = server
            .mock("POST", "/v1/querybatch")
            .match_body(Matcher::Regex("lodash".into()))
            .with_body(r#"{"results":[{"vulns":[{"id":"GHSA-1111"}]}]}"#)
            .expect(1)
            .create();
        // 비공개 이름이 들어간 요청이 오면 이 mock이 받아서 expect(0)이 깨집니다.
        let private = server
            .mock("POST", "/v1/querybatch")
            .match_body(Matcher::Regex("@corp".into()))
            .with_body(r#"{"results":[]}"#)
            .expect(0)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let packages = vec![
            pkg(Ecosystem::Npm, "@corp/ui", "1.0.0", true),
            npm("lodash", "4.17.0"),
        ];
        let found = query_packages(&mut net, &packages);
        public.assert();
        private.assert();
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[&npm("lodash", "4.17.0").key()],
            vec!["GHSA-1111".to_string()]
        );
        assert!(net.statuses.iter().all(|s| s.ok));
    }

    #[test]
    fn querybatch_sends_expected_request_shape() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/v1/querybatch")
            .match_body(Matcher::PartialJsonString(
                r#"{"queries":[{"package":{"name":"lodash","ecosystem":"npm"},"version":"4.17.0"},{"package":{"name":"Django","ecosystem":"PyPI"},"version":"4.2.0"}]}"#.into(),
            ))
            .with_body(r#"{"results":[{},{"vulns":[{"id":"PYSEC-1"},{"id":"GHSA-2"}]}]}"#)
            .expect(1)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let django = pkg(Ecosystem::PyPI, "Django", "4.2.0", false);
        let packages = vec![npm("lodash", "4.17.0"), django.clone()];
        let found = query_packages(&mut net, &packages);
        mock.assert();
        // vulns가 없는 결과도 "취약점 없음"으로 담깁니다.
        assert_eq!(found[&npm("lodash", "4.17.0").key()], Vec::<String>::new());
        assert_eq!(
            found[&django.key()],
            vec!["PYSEC-1".to_string(), "GHSA-2".to_string()]
        );
        // 패키지별 캐시: 빈 목록도 저장합니다.
        assert_eq!(
            fx.cache.get_any_age("osv/q/npm/lodash@4.17.0").as_deref(),
            Some("[]")
        );
        assert_eq!(
            fx.cache.get_any_age("osv/q/PyPI/Django@4.2.0").as_deref(),
            Some(r#"["PYSEC-1","GHSA-2"]"#)
        );
    }

    #[test]
    fn querybatch_is_chunked_by_500() {
        let mut server = mockito::Server::new();
        // 요청의 질의 수만큼 빈 결과를 돌려줍니다.
        let mock = server
            .mock("POST", "/v1/querybatch")
            .with_body_from_request(|request| {
                let body: serde_json::Value =
                    serde_json::from_slice(request.body().unwrap()).unwrap();
                let count = body["queries"].as_array().unwrap().len();
                assert!(count <= 500);
                json!({"results": vec![json!({}); count]})
                    .to_string()
                    .into_bytes()
            })
            .expect(3)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let packages: Vec<Package> = (0..1200)
            .map(|i| npm(&format!("pkg{i}"), "1.0.0"))
            .collect();
        let found = query_packages(&mut net, &packages);
        mock.assert();
        assert_eq!(found.len(), 1200);
    }

    #[test]
    fn cached_packages_are_not_queried_again() {
        let mut server = mockito::Server::new();
        let first = server
            .mock("POST", "/v1/querybatch")
            .match_body(Matcher::Regex("lodash".into()))
            .with_body(r#"{"results":[{"vulns":[{"id":"GHSA-1"}]},{}]}"#)
            .expect(1)
            .create();
        let second = server
            .mock("POST", "/v1/querybatch")
            .match_body(Matcher::Regex("express".into()))
            .with_body(r#"{"results":[{"vulns":[{"id":"GHSA-9"}]}]}"#)
            .expect(1)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let mut packages = vec![npm("lodash", "4.17.0"), npm("left-pad", "1.3.0")];
        let found = query_packages(&mut net, &packages);
        assert_eq!(found.len(), 2);
        // 두 번째 호출에서는 새 패키지(express)만 서버로 갑니다. lodash가 또 가면 first가 2번 불립니다.
        packages.push(npm("express", "4.0.0"));
        let again = query_packages(&mut net, &packages);
        first.assert();
        second.assert();
        assert_eq!(again.len(), 3);
        assert_eq!(
            again[&npm("lodash", "4.17.0").key()],
            vec!["GHSA-1".to_string()]
        );
        assert_eq!(
            again[&npm("express", "4.0.0").key()],
            vec!["GHSA-9".to_string()]
        );
    }

    #[test]
    fn mismatched_result_count_is_a_parse_failure_and_not_cached() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(r#"{"results":[{"vulns":[{"id":"GHSA-1"}]}]}"#)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let packages = vec![npm("lodash", "4.17.0"), npm("left-pad", "1.3.0")];
        let found = query_packages(&mut net, &packages);
        assert!(found.is_empty());
        assert_eq!(net.statuses.len(), 1);
        assert_eq!(net.statuses[0].source, "osv");
        assert!(!net.statuses[0].ok);
        assert_eq!(
            net.statuses[0].error.as_deref(),
            Some("응답 형식을 읽지 못했습니다")
        );
        assert_eq!(fx.cache.get_any_age("osv/q/npm/lodash@4.17.0"), None);
        assert_eq!(fx.cache.get_any_age("osv/q/npm/left-pad@1.3.0"), None);
    }

    #[test]
    fn unparseable_batch_body_is_a_parse_failure() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body("not json")
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let found = query_packages(&mut net, &[npm("lodash", "4.17.0")]);
        assert!(found.is_empty());
        assert!(!net.statuses[0].ok);
        assert_eq!(fx.cache.get_any_age("osv/q/npm/lodash@4.17.0"), None);
    }

    #[test]
    fn unparseable_package_cache_is_removed_and_requeried() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/v1/querybatch")
            .with_body(r#"{"results":[{"vulns":[{"id":"GHSA-1"}]}]}"#)
            .expect(1)
            .create();
        let fx = fixture(&server, t0());
        fx.cache.put("osv/q/npm/lodash@4.17.0", "garbage").unwrap();
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let found = query_packages(&mut net, &[npm("lodash", "4.17.0")]);
        mock.assert();
        assert_eq!(
            found[&npm("lodash", "4.17.0").key()],
            vec!["GHSA-1".to_string()]
        );
        // 읽을 수 없던 캐시는 실패로 남고, 새 결과로 바뀝니다.
        assert!(!net.statuses[0].ok);
        assert_eq!(
            fx.cache.get_any_age("osv/q/npm/lodash@4.17.0").as_deref(),
            Some(r#"["GHSA-1"]"#)
        );
    }

    #[test]
    fn offline_uses_only_cached_results_even_if_stale() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/v1/querybatch")
            .with_body(r#"{"results":[]}"#)
            .expect(0)
            .create();
        let fx = fixture(&server, t0());
        fx.cache
            .put("osv/q/npm/lodash@4.17.0", r#"["GHSA-1"]"#)
            .unwrap();
        // 30일 뒤: 기간이 지난 캐시입니다.
        let later = t0() + chrono::Duration::days(30);
        let cache = Cache::new(fx._dir.path().into(), later);
        let mut net = Net::new(&fx.http, &cache, &fx.sources, true, later);
        let found = query_packages(
            &mut net,
            &[npm("lodash", "4.17.0"), npm("left-pad", "1.3.0")],
        );
        mock.assert();
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[&npm("lodash", "4.17.0").key()],
            vec!["GHSA-1".to_string()]
        );
        // 캐시에 없던 left-pad는 오프라인 기록 하나로 남습니다.
        assert_eq!(net.statuses.len(), 1);
        assert!(net.statuses[0].is_offline());
    }

    #[test]
    fn stale_cache_survives_online_failure() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/v1/querybatch")
            .with_status(500)
            .expect(1)
            .create();
        let fx = fixture(&server, t0());
        fx.cache
            .put("osv/q/npm/lodash@4.17.0", r#"["GHSA-1"]"#)
            .unwrap();
        // 이틀 뒤: 24시간이 지난 캐시라 다시 묻지만, 서버가 500으로 답합니다.
        let later = t0() + chrono::Duration::days(2);
        let cache = Cache::new(fx._dir.path().into(), later);
        let mut net = Net::new(&fx.http, &cache, &fx.sources, false, later);
        let packages = [npm("lodash", "4.17.0"), npm("left-pad", "1.3.0")];
        let found = query_packages(&mut net, &packages);
        mock.assert();
        // 알던 취약점은 오래된 캐시에서 그대로 나옵니다. 캐시가 없던 left-pad는 빠집니다.
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[&npm("lodash", "4.17.0").key()],
            vec!["GHSA-1".to_string()]
        );
        // 실패 기록은 그대로 남습니다.
        assert_eq!(net.statuses.len(), 1);
        assert!(!net.statuses[0].ok);
        assert_eq!(net.statuses[0].error.as_deref(), Some("응답 오류 (500)"));

        // 응답을 읽지 못한 경우도 같습니다.
        let mut garbage = mockito::Server::new();
        garbage
            .mock("POST", "/v1/querybatch")
            .with_body("not json")
            .create();
        let sources = Sources {
            osv: garbage.url(),
            ..Sources::default()
        };
        let mut net = Net::new(&fx.http, &cache, &sources, false, later);
        let found = query_packages(&mut net, &packages);
        assert_eq!(
            found[&npm("lodash", "4.17.0").key()],
            vec!["GHSA-1".to_string()]
        );
        assert!(!net.statuses[0].ok);
        assert_eq!(
            net.statuses[0].error.as_deref(),
            Some("응답 형식을 읽지 못했습니다")
        );
    }

    #[test]
    fn fetch_vuln_reads_caches_and_rejects_garbage() {
        let mut server = mockito::Server::new();
        let ok = server
            .mock("GET", "/v1/vulns/GHSA-1")
            .with_body(r#"{"id":"GHSA-1"}"#)
            .expect(1)
            .create();
        server
            .mock("GET", "/v1/vulns/GHSA-bad")
            .with_body("not json")
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let value = fetch_vuln(&mut net, "GHSA-1").unwrap();
        assert_eq!(value["id"], "GHSA-1");
        // 두 번째는 캐시에서 나옵니다.
        assert!(fetch_vuln(&mut net, "GHSA-1").is_some());
        ok.assert();
        assert!(fx.cache.get_any_age("osv/v/GHSA-1").is_some());
        assert!(net.statuses[0].ok);

        assert!(fetch_vuln(&mut net, "GHSA-bad").is_none());
        assert!(!net.statuses[0].ok);
        assert_eq!(
            net.statuses[0].error.as_deref(),
            Some("응답 형식을 읽지 못했습니다")
        );
        assert_eq!(fx.cache.get_any_age("osv/v/GHSA-bad"), None);
    }

    // 취약점 상세 응답 본문입니다.
    fn detail_body(modified: &str) -> String {
        json!({"id": "GHSA-1", "modified": modified}).to_string()
    }

    fn batch_body(modified: &str) -> String {
        json!({"results": [{"vulns": [{"id": "GHSA-1", "modified": modified}]}]}).to_string()
    }

    #[test]
    fn osv_detail_cache_reused_until_modified_changes() {
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new().unwrap();
        let packages = [npm("lodash", "4.17.0")];

        // 1) 처음: 상세를 한 번 받습니다.
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(batch_body("2026-01-01T00:00:00Z"))
            .create();
        let detail = server
            .mock("GET", "/v1/vulns/GHSA-1")
            .with_body(detail_body("2026-01-01T00:00:00Z"))
            .expect(1)
            .create();
        let sources = Sources {
            osv: server.url(),
            ..Sources::default()
        };
        let cache = Cache::new(dir.path().into(), t0());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        assert_eq!(lookup_vulns(&mut net, &packages).len(), 1);
        assert_eq!(net.osv_modified["GHSA-1"], "2026-01-01T00:00:00Z");
        detail.assert();

        // 2) 사흘 뒤: 패키지별 캐시는 낡아 querybatch를 다시 하지만, modified가 같아 상세는 받지 않습니다.
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(batch_body("2026-01-01T00:00:00Z"))
            .create();
        let detail = server
            .mock("GET", "/v1/vulns/GHSA-1")
            .with_body(detail_body("2026-01-01T00:00:00Z"))
            .expect(0)
            .create();
        let sources = Sources {
            osv: server.url(),
            ..Sources::default()
        };
        let day3 = t0() + chrono::Duration::days(3);
        let cache = Cache::new(dir.path().into(), day3);
        let mut net = Net::new(&http, &cache, &sources, false, day3);
        assert_eq!(lookup_vulns(&mut net, &packages).len(), 1);
        detail.assert();

        // 3) 열흘 뒤: modified가 바뀌었으니 상세를 다시 받고 캐시를 고칩니다.
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(batch_body("2026-02-02T00:00:00Z"))
            .create();
        let detail = server
            .mock("GET", "/v1/vulns/GHSA-1")
            .with_body(detail_body("2026-02-02T00:00:00Z"))
            .expect(1)
            .create();
        let sources = Sources {
            osv: server.url(),
            ..Sources::default()
        };
        let day10 = t0() + chrono::Duration::days(10);
        let cache = Cache::new(dir.path().into(), day10);
        let mut net = Net::new(&http, &cache, &sources, false, day10);
        lookup_vulns(&mut net, &packages);
        detail.assert();
        let saved = cache.get_any_age("osv/v/GHSA-1").unwrap();
        assert!(saved.contains("2026-02-02"), "{saved}");

        // 4) 같은 날 다시: 패키지별 캐시에서 id가 와서 modified를 모릅니다. 24시간 안 상세 캐시를 그대로 씁니다.
        let server = mockito::Server::new();
        let sources = Sources {
            osv: server.url(),
            ..Sources::default()
        };
        let mut net = Net::new(&http, &cache, &sources, false, day10);
        assert_eq!(lookup_vulns(&mut net, &packages).len(), 1);
        assert!(net.osv_modified.is_empty());

        // 5) modified를 아는데 24시간 안의 상세 캐시가 그와 다르면 다시 받습니다.
        let mut server = mockito::Server::new();
        let detail = server
            .mock("GET", "/v1/vulns/GHSA-1")
            .with_body(detail_body("2026-03-03T00:00:00Z"))
            .expect(1)
            .create();
        let sources = Sources {
            osv: server.url(),
            ..Sources::default()
        };
        let mut net = Net::new(&http, &cache, &sources, false, day10);
        net.osv_modified
            .insert("GHSA-1".to_string(), "2026-03-03T00:00:00Z".to_string());
        let value = fetch_vuln(&mut net, "GHSA-1").unwrap();
        assert_eq!(value["modified"], "2026-03-03T00:00:00Z");
        detail.assert();
    }

    #[test]
    fn not_found_is_recorded_as_failure_for_batch_and_detail() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_status(404)
            .create();
        server
            .mock("GET", "/v1/vulns/GHSA-gone")
            .with_status(404)
            .create();
        let fx = fixture(&server, t0());
        // querybatch가 404면 "취약점 없음"이 아니라 조회 실패입니다.
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let found = query_packages(&mut net, &[npm("lodash", "4.17.0")]);
        assert!(found.is_empty());
        assert!(!net.statuses[0].ok);
        assert_eq!(
            net.statuses[0].error.as_deref(),
            Some("찾을 수 없습니다 (404)")
        );
        assert_eq!(fx.cache.get_any_age("osv/q/npm/lodash@4.17.0"), None);
        // 상세 조회가 404여도 같습니다.
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        assert!(fetch_vuln(&mut net, "GHSA-gone").is_none());
        assert!(!net.statuses[0].ok);
        assert_eq!(
            net.statuses[0].error.as_deref(),
            Some("찾을 수 없습니다 (404)")
        );
    }

    #[test]
    fn offline_misses_are_not_recorded_as_failures() {
        let server = mockito::Server::new();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, true, t0());
        assert!(fetch_vuln(&mut net, "GHSA-1").is_none());
        assert!(query_packages(&mut net, &[npm("lodash", "4.17.0")]).is_empty());
        // 실패가 아니라 오프라인 기록입니다. 출처당 한 줄입니다.
        assert_eq!(net.statuses.len(), 1);
        assert!(net.statuses[0].is_offline());
    }

    #[test]
    fn hostile_ids_from_the_response_are_dropped() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(
                r#"{"results":[{"vulns":[
                    {"id":"GHSA-ok1"},{"id":"GHSA-x?y=1"},{"id":"../x"},{"id":".."},
                    {"id":"a/b"},{"id":""},{"id":"CVE-2025-1:v2_x.y"}
                ]}]}"#,
            )
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let found = query_packages(&mut net, &[npm("lodash", "4.17.0")]);
        let expected = vec!["GHSA-ok1".to_string(), "CVE-2025-1:v2_x.y".to_string()];
        assert_eq!(found[&npm("lodash", "4.17.0").key()], expected);
        // 캐시에도 걸러진 목록만 들어갑니다.
        assert_eq!(
            fx.cache.get_any_age("osv/q/npm/lodash@4.17.0").as_deref(),
            Some(r#"["GHSA-ok1","CVE-2025-1:v2_x.y"]"#)
        );
        // 캐시에 이미 나쁜 id가 있어도 읽을 때 걸러냅니다.
        fx.cache
            .put("osv/q/npm/express@4.0.0", r#"["GHSA-ok2","../etc","x y"]"#)
            .unwrap();
        let found = query_packages(&mut net, &[npm("express", "4.0.0")]);
        assert_eq!(
            found[&npm("express", "4.0.0").key()],
            vec!["GHSA-ok2".to_string()]
        );
        assert!(is_valid_id(&"a".repeat(128)));
        assert!(!is_valid_id(&"a".repeat(129)));
    }

    #[test]
    fn truncated_result_is_kept_for_this_run_but_not_cached() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(
                r#"{"results":[
                    {"vulns":[{"id":"GHSA-1"}],"next_page_token":"abc"},
                    {"vulns":[{"id":"GHSA-2"}]}
                ]}"#,
            )
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let found = query_packages(
            &mut net,
            &[npm("lodash", "4.17.0"), npm("express", "4.0.0")],
        );
        assert_eq!(
            found[&npm("lodash", "4.17.0").key()],
            vec!["GHSA-1".to_string()]
        );
        assert!(!net.statuses[0].ok);
        assert_eq!(
            net.statuses[0].error.as_deref(),
            Some("결과가 많아 일부만 읽었습니다")
        );
        assert_eq!(fx.cache.get_any_age("osv/q/npm/lodash@4.17.0"), None);
        // 잘리지 않은 패키지는 평소처럼 캐시합니다.
        assert_eq!(
            fx.cache.get_any_age("osv/q/npm/express@4.0.0").as_deref(),
            Some(r#"["GHSA-2"]"#)
        );
    }

    #[test]
    fn parse_vuln_ignores_git_ranges() {
        let json = json!({
            "id": "X",
            "affected": [{
                "package": {"ecosystem": "npm", "name": "lodash"},
                "ranges": [
                    {"type": "GIT", "repo": "https://example.test/r", "events": [
                        {"introduced": "0"}, {"fixed": "9c1d5e7f3a2b4c6d8e0f1a2b3c4d5e6f7a8b9c0d"}
                    ]},
                    {"type": "SEMVER", "events": [{"fixed": "4.17.21"}]}
                ]
            }]
        });
        let v = parse_vuln(&json, Ecosystem::Npm, "lodash", "4.17.0");
        assert_eq!(v.fixed, vec!["4.17.21".to_string()]);
    }

    #[test]
    fn parse_vuln_reads_severity_and_fixed_above_current() {
        let json = json!({
            "id": "GHSA-aaaa",
            "aliases": ["CVE-2025-1"],
            "database_specific": {"severity": "HIGH"},
            "affected": [
                {
                    "package": {"ecosystem": "npm", "name": "lodash"},
                    "ranges": [{"type": "SEMVER", "events": [
                        {"introduced": "0"}, {"fixed": "4.17.5"},
                        {"introduced": "5.0.0"}, {"fixed": "5.0.2"}
                    ]}]
                },
                {
                    "package": {"ecosystem": "npm", "name": "lodash"},
                    "ranges": [{"type": "SEMVER", "events": [{"fixed": "5.0.2"}, {"fixed": "4.17.1"}]}]
                },
                {
                    "package": {"ecosystem": "npm", "name": "other"},
                    "ranges": [{"type": "SEMVER", "events": [{"fixed": "9.9.9"}]}]
                },
                {
                    "package": {"ecosystem": "PyPI", "name": "lodash"},
                    "ranges": [{"type": "ECOSYSTEM", "events": [{"fixed": "8.8.8"}]}]
                }
            ]
        });
        let v = parse_vuln(&json, Ecosystem::Npm, "lodash", "4.17.2");
        assert_eq!(v.id, "GHSA-aaaa");
        assert_eq!(v.aliases, vec!["CVE-2025-1".to_string()]);
        assert_eq!(v.severity, VulnSeverity::High);
        // 4.17.1은 현재(4.17.2)보다 작아 빠지고, 4.17.5는 큽니다. 5.0.2는 두 번 나와도 한 번만 남습니다.
        assert_eq!(v.fixed, vec!["4.17.5".to_string(), "5.0.2".to_string()]);
    }

    #[test]
    fn parse_vuln_maps_severity_names() {
        let with = |s: &str| {
            let json = json!({"id": "X", "database_specific": {"severity": s}});
            parse_vuln(&json, Ecosystem::Npm, "a", "1.0.0").severity
        };
        assert_eq!(with("LOW"), VulnSeverity::Low);
        assert_eq!(with("MODERATE"), VulnSeverity::Moderate);
        assert_eq!(with("MEDIUM"), VulnSeverity::Moderate);
        assert_eq!(with("HIGH"), VulnSeverity::High);
        assert_eq!(with("CRITICAL"), VulnSeverity::Critical);
        assert_eq!(with("whatever"), VulnSeverity::Unknown);
        let none = parse_vuln(&json!({"id": "X"}), Ecosystem::Npm, "a", "1.0.0");
        assert_eq!(none.severity, VulnSeverity::Unknown);
        assert!(none.aliases.is_empty());
        assert!(none.fixed.is_empty());
    }

    #[test]
    fn parse_vuln_matches_pypi_names_per_pep_503() {
        let json = json!({
            "id": "PYSEC-1",
            "affected": [{
                "package": {"ecosystem": "PyPI", "name": "Typing_Extensions"},
                "ranges": [{"type": "ECOSYSTEM", "events": [{"fixed": "4.12.0"}]}]
            }]
        });
        let v = parse_vuln(&json, Ecosystem::PyPI, "typing.extensions", "4.0.0");
        assert_eq!(v.fixed, vec!["4.12.0".to_string()]);
        // npm은 이름이 정확히 같아야 합니다.
        let json = json!({
            "id": "X",
            "affected": [{
                "package": {"ecosystem": "npm", "name": "Left-Pad"},
                "ranges": [{"type": "SEMVER", "events": [{"fixed": "2.0.0"}]}]
            }]
        });
        assert!(
            parse_vuln(&json, Ecosystem::Npm, "left-pad", "1.0.0")
                .fixed
                .is_empty()
        );
    }

    #[test]
    fn groups_vulns_by_aliases() {
        let ghsa_a = vuln(
            "GHSA-aaaa",
            &["CVE-2025-1"],
            VulnSeverity::Moderate,
            &["1.2.0"],
        );
        let pysec = vuln(
            "PYSEC-2025-9",
            &["CVE-2025-1", "GHSA-aaaa"],
            VulnSeverity::High,
            &["1.1.0", "2.0.0"],
        );
        let ghsa_b = vuln("GHSA-bbbb", &[], VulnSeverity::Low, &[]);
        let g = group_by_alias(vec![ghsa_a, pysec, ghsa_b]);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].display_id, "CVE-2025-1");
        assert_eq!(g[0].ids.len(), 2);
        assert_eq!(
            g[0].ids,
            vec!["GHSA-aaaa".to_string(), "PYSEC-2025-9".to_string()]
        );
        assert_eq!(g[0].cves, vec!["CVE-2025-1".to_string()]);
        assert_eq!(g[0].severity, VulnSeverity::High);
        assert_eq!(g[0].fixed.as_deref(), Some("1.1.0"));
        // CVE도 GHSA도 없는 쪽은 id로 보입니다.
        assert_eq!(g[1].display_id, "GHSA-bbbb");
        assert!(g[1].cves.is_empty());
        assert_eq!(g[1].severity, VulnSeverity::Low);
        assert_eq!(g[1].fixed, None);
    }

    #[test]
    fn group_lists_mal_ids_from_ids_and_aliases() {
        // MAL- 이름은 id로 와도, 다른 취약점의 alias로만 와도 묶음의 malicious에 담깁니다.
        let ghsa = vuln("GHSA-mmmm", &["MAL-2026-0002"], VulnSeverity::Unknown, &[]);
        let mal = vuln("MAL-2026-0001", &[], VulnSeverity::Unknown, &[]);
        let plain = vuln("GHSA-pppp", &[], VulnSeverity::Low, &[]);
        let g = group_by_alias(vec![ghsa, mal, plain]);
        assert_eq!(g.len(), 3);
        assert_eq!(g[0].display_id, "GHSA-mmmm");
        assert_eq!(g[0].malicious, vec!["MAL-2026-0002".to_string()]);
        assert_eq!(g[1].display_id, "GHSA-pppp");
        assert!(g[1].malicious.is_empty());
        assert_eq!(g[2].display_id, "MAL-2026-0001");
        assert_eq!(g[2].malicious, vec!["MAL-2026-0001".to_string()]);
    }

    #[test]
    fn groups_by_alias_that_was_never_fetched() {
        // CVE-2025-5는 어느 취약점의 id도 아니지만, 둘 다 alias로 가졌으니 한 묶음입니다.
        let a = vuln("GHSA-zzzz", &["CVE-2025-5"], VulnSeverity::Unknown, &[]);
        let b = vuln(
            "OSV-2025-7",
            &["CVE-2025-5", "CVE-2025-6"],
            VulnSeverity::Low,
            &[],
        );
        let c = vuln("GHSA-yyyy", &[], VulnSeverity::Unknown, &[]);
        let g = group_by_alias(vec![a, c, b]);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].display_id, "CVE-2025-5");
        assert_eq!(
            g[0].cves,
            vec!["CVE-2025-5".to_string(), "CVE-2025-6".to_string()]
        );
        assert_eq!(g[0].severity, VulnSeverity::Low);
        // CVE가 없으면 GHSA 중 가장 작은 것이 보이는 이름입니다.
        assert_eq!(g[1].display_id, "GHSA-yyyy");
    }

    #[test]
    fn display_id_prefers_cve_then_ghsa_then_smallest_id() {
        let g = group_by_alias(vec![vuln(
            "PYSEC-1",
            &["GHSA-bbbb", "GHSA-aaaa"],
            VulnSeverity::Unknown,
            &[],
        )]);
        assert_eq!(g[0].display_id, "GHSA-aaaa");
        let g = group_by_alias(vec![vuln(
            "PYSEC-2",
            &["RUSTSEC-1"],
            VulnSeverity::Unknown,
            &[],
        )]);
        assert_eq!(g[0].display_id, "PYSEC-2");
    }

    #[test]
    fn lookup_vulns_fetches_each_id_once_and_groups_per_package() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(
                r#"{"results":[
                    {"vulns":[{"id":"GHSA-aaaa"},{"id":"PYSEC-9"}]},
                    {"vulns":[{"id":"GHSA-aaaa"}]},
                    {}
                ]}"#,
            )
            .create();
        let shared = server
            .mock("GET", "/v1/vulns/GHSA-aaaa")
            .with_body(
                r#"{"id":"GHSA-aaaa","aliases":["CVE-2025-1"],"database_specific":{"severity":"HIGH"},
                    "affected":[
                      {"package":{"ecosystem":"npm","name":"lodash"},"ranges":[{"type":"SEMVER","events":[{"fixed":"4.17.21"}]}]},
                      {"package":{"ecosystem":"npm","name":"express"},"ranges":[{"type":"SEMVER","events":[{"fixed":"4.19.0"}]}]}
                    ]}"#,
            )
            .expect(1)
            .create();
        server
            .mock("GET", "/v1/vulns/PYSEC-9")
            .with_body(r#"{"id":"PYSEC-9","aliases":["CVE-2025-1"]}"#)
            .expect(1)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let packages = vec![
            npm("lodash", "4.17.0"),
            npm("express", "4.0.0"),
            npm("clean", "1.0.0"),
        ];
        let found = lookup_vulns(&mut net, &packages);
        shared.assert();
        let lodash = &found[&npm("lodash", "4.17.0").key()];
        assert_eq!(lodash.len(), 1);
        assert_eq!(lodash[0].display_id, "CVE-2025-1");
        assert_eq!(lodash[0].ids.len(), 2);
        assert_eq!(lodash[0].severity, VulnSeverity::High);
        assert_eq!(lodash[0].fixed.as_deref(), Some("4.17.21"));
        let express = &found[&npm("express", "4.0.0").key()];
        assert_eq!(express.len(), 1);
        assert_eq!(express[0].ids, vec!["GHSA-aaaa".to_string()]);
        assert_eq!(express[0].fixed.as_deref(), Some("4.19.0"));
        // 취약점이 없는 패키지는 담지 않습니다.
        assert!(!found.contains_key(&npm("clean", "1.0.0").key()));
    }

    #[test]
    fn lookup_vulns_keeps_a_vuln_whose_details_could_not_be_fetched() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(r#"{"results":[{"vulns":[{"id":"GHSA-aaaa"}]}]}"#)
            .create();
        server
            .mock("GET", "/v1/vulns/GHSA-aaaa")
            .with_status(500)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let found = lookup_vulns(&mut net, &[npm("lodash", "4.17.0")]);
        let groups = &found[&npm("lodash", "4.17.0").key()];
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].display_id, "GHSA-aaaa");
        assert_eq!(groups[0].severity, VulnSeverity::Unknown);
        assert!(!net.statuses[0].ok);
    }
}
