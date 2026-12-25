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
        let body = batch_request(chunk);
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
        for (package, answered) in chunk.iter().zip(per_query.results) {
            let Answered { ids, truncated, .. } = answered;
            if truncated {
                // 일부만 읽은 목록은 이번 실행에서만 쓰고, 24시간 캐시에는 남기지 않습니다.
                net.record_failure(SOURCE, TRUNCATED.to_string());
            } else {
                put_ids(net, package, &ids);
            }
            found.insert(package.key(), ids);
        }
        // 이번 응답에서 알게 된 modified를 기억해 둡니다. 상세 캐시가 아직 맞는지 볼 때 씁니다.
        net.osv_modified.extend(per_query.modified);
    }
    found
}

// querybatch 요청의 본문입니다. 밖으로 나가는 글(이름, 생태계, 버전뿐)은 여기서만 정합니다.
fn batch_request(chunk: &[&Package]) -> serde_json::Value {
    let queries: Vec<serde_json::Value> = chunk
        .iter()
        .map(|p| {
            serde_json::json!({
                "package": {"name": p.name, "ecosystem": p.ecosystem.osv_name()},
                "version": p.version,
            })
        })
        .collect();
    serde_json::json!({ "queries": queries })
}

// 패키지 하나의 id 목록을 캐시에 씁니다. 쓰지 못하면 경고만 남깁니다.
fn put_ids(net: &mut Net, package: &Package, ids: &[String]) {
    let cached = serde_json::to_string(ids).unwrap_or_else(|_| "[]".to_string());
    if let Err(e) = net.cache.put(&query_cache_key(package), &cached) {
        net.warn(format!("경고: 캐시를 쓰지 못했습니다: {e:#}"));
    }
}

// 질의 하나의 답입니다. dropped와 odd는 ask_vulns와 ask_strict만 읽습니다.
#[derive(Debug, PartialEq)]
struct Answered {
    // 모양이 맞는 취약점 id입니다.
    ids: Vec<String>,
    // 뒷부분이 더 있어(next_page_token) 일부만 받았습니다.
    truncated: bool,
    // vulns의 원소 가운데 모양이 달라 버린 것이 있습니다.
    dropped: bool,
    // 결과가 객체가 아니거나, vulns가 있는데 배열이 아닙니다(null 포함).
    odd: bool,
}

// querybatch 응답을 읽은 결과입니다.
struct Batch {
    // 질의마다의 답입니다. 질의의 차례와 같습니다.
    results: Vec<Answered>,
    // 응답에 나온 취약점 id → modified
    modified: HashMap<String, String>,
}

// querybatch 응답에서 질의마다의 답을 꺼냅니다.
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
            let mut dropped = false;
            for vuln in result["vulns"].as_array().into_iter().flatten() {
                let Some(id) = vuln["id"].as_str().filter(|id| is_valid_id(id)) else {
                    dropped = true;
                    continue;
                };
                ids.push(id.to_string());
                if let Some(value) = vuln["modified"].as_str() {
                    modified.insert(id.to_string(), value.to_string());
                }
            }
            Answered {
                ids,
                truncated: !result["next_page_token"].is_null(),
                dropped,
                // get: 열쇠가 없으면 None입니다. 열쇠가 있고 값이 null인 것과 가립니다.
                odd: !result.is_object() || result.get("vulns").is_some_and(|v| !v.is_array()),
            }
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

// 패키지 하나의 id 목록과 받아 둔 상세로 묶음을 짓습니다.
fn groups_of(
    package: &Package,
    ids: &[String],
    details: &HashMap<String, Option<serde_json::Value>>,
) -> Vec<VulnGroup> {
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
    group_by_alias(vulns)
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
        let groups = groups_of(package, ids, &details);
        if !groups.is_empty() {
            result.insert(package.key(), groups);
        }
    }
    result
}

// 꾸러미 하나를 OSV에 물은 답입니다. 묻지 못한 것이 "없음"으로 보이지 않게 넷으로 가릅니다.
#[derive(Clone, Debug, PartialEq)]
pub enum VulnAnswer {
    // 있음. 묶음은 비어 있지 않습니다.
    Found(Vec<VulnGroup>),
    // 없음. OSV가 빈 목록으로 답했습니다.
    Clean,
    // 묻지 못함. 지난 캐시의 번호로 지은 묶음입니다. (없으면 빈 목록)
    NotAsked(Vec<VulnGroup>),
    // 일부만 읽음. 읽은 번호로 지은 묶음입니다. (빈 목록일 수 있음)
    Partial(Vec<VulnGroup>),
}

impl VulnAnswer {
    // 아는 취약점의 묶음입니다. Clean은 빈 목록입니다.
    pub fn groups(&self) -> &[VulnGroup] {
        match self {
            VulnAnswer::Found(groups)
            | VulnAnswer::NotAsked(groups)
            | VulnAnswer::Partial(groups) => groups,
            VulnAnswer::Clean => &[],
        }
    }

    // 다 확인하지 못했으면 참입니다.
    pub fn missed(&self) -> bool {
        matches!(self, VulnAnswer::NotAsked(_) | VulnAnswer::Partial(_))
    }
}

// ask_vulns가 꾸러미 하나의 번호 목록을 어디까지 읽었는지입니다. 값은 읽은 번호입니다.
enum Listed {
    // 묻지 못함. 지난 캐시의 번호입니다.
    NotAsked(Vec<String>),
    // 잘렸거나 버린 번호가 있음
    Partial(Vec<String>),
    // 다 읽음
    Whole(Vec<String>),
}

impl Listed {
    fn ids(&self) -> &[String] {
        match self {
            Listed::NotAsked(ids) | Listed::Partial(ids) | Listed::Whole(ids) => ids,
        }
    }
}

// 묻지 못한 꾸러미입니다. 지난 캐시에 번호가 있으면 나이를 보지 않고 그것을 씁니다.
fn not_asked(net: &Net, package: &Package) -> Listed {
    let mut old = HashMap::new();
    use_stale_ids(net, &[package], &mut old);
    Listed::NotAsked(old.remove(&package.key()).unwrap_or_default())
}

// 꾸러미마다 취약점을 물어 네 갈래로 답합니다. 비공개 꾸러미는 묻지 않고 답에도 넣지 않습니다.
// lookup_vulns와 달리 번호 목록은 24시간 안의 캐시가 있어도 새로 묻고, 캐시는 묻지 못했을 때만 봅니다.
// 다 읽은 목록만(빈 목록도) 캐시에 씁니다. 오프라인이 아니면 missed()인 답이 있을 때 조회 기록도 실패입니다.
pub fn ask_vulns(net: &mut Net, packages: &[Package]) -> HashMap<PackageKey, VulnAnswer> {
    let mut seen: HashSet<PackageKey> = HashSet::new();
    let asked: Vec<&Package> = packages
        .iter()
        .filter(|package| !package.private && seen.insert(package.key()))
        .collect();
    // asked와 같은 차례로 담습니다.
    let listed = if net.offline {
        list_offline(net, &asked)
    } else {
        list_online(net, &asked)
    };
    // 여러 꾸러미가 같은 번호를 가져도 상세는 한 번만 받습니다.
    let mut details: HashMap<String, Option<serde_json::Value>> = HashMap::new();
    for id in listed.iter().flat_map(|one| one.ids()) {
        if !details.contains_key(id) {
            let detail = fetch_own_detail(net, id);
            details.insert(id.clone(), detail);
        }
    }
    let mut answers = HashMap::new();
    for (package, one) in asked.into_iter().zip(listed) {
        let groups = groups_of(package, one.ids(), &details);
        let answer = match one {
            Listed::NotAsked(_) => VulnAnswer::NotAsked(groups),
            Listed::Partial(_) => VulnAnswer::Partial(groups),
            Listed::Whole(ids) if ids.is_empty() => VulnAnswer::Clean,
            Listed::Whole(ids) if ids.iter().any(|id| details[id].is_none()) => {
                VulnAnswer::Partial(groups)
            }
            Listed::Whole(_) => VulnAnswer::Found(groups),
        };
        answers.insert(package.key(), answer);
    }
    answers
}

// 오프라인이면 지난 캐시만 봅니다. 캐시로 다 채워도 묻지 못한 것입니다.
// Net::post는 오프라인이면 늘 오프라인 기록을 남기므로 부르지 않습니다.
fn list_offline(net: &mut Net, asked: &[&Package]) -> Vec<Listed> {
    let mut absent = false;
    let mut listed = Vec::new();
    for package in asked {
        let ids = read_cached_ids(net, &query_cache_key(package));
        absent |= ids.is_none();
        listed.push(Listed::NotAsked(ids.unwrap_or_default()));
    }
    if absent {
        net.record_offline(SOURCE);
    }
    listed
}

// 번호 목록을 500개씩 새로 묻습니다. 묻기 전에는 캐시를 읽지 않습니다.
fn list_online(net: &mut Net, asked: &[&Package]) -> Vec<Listed> {
    let url = format!("{}/v1/querybatch", net.sources.osv);
    let mut listed = Vec::new();
    for chunk in asked.chunks(BATCH_SIZE) {
        let Some(text) = net.post(SOURCE, &url, &batch_request(chunk)) else {
            // 오류는 post가 이미 기록했습니다. 404면 ok로 남았으니 여기서 실패로 바꿉니다.
            net.record_not_found(SOURCE);
            listed.extend(chunk.iter().map(|package| not_asked(net, package)));
            continue;
        };
        let Some(batch) = parse_batch(&text, chunk.len()) else {
            net.record_failure(SOURCE, PARSE_FAILED.to_string());
            listed.extend(chunk.iter().map(|package| not_asked(net, package)));
            continue;
        };
        for (package, answered) in chunk.iter().zip(batch.results) {
            // 목록이 비었는지는 여기서 보지 않습니다. 잘렸는데 번호가 없는 답은 "없음"이 아닙니다.
            listed.push(if answered.odd {
                net.record_failure(SOURCE, PARSE_FAILED.to_string());
                not_asked(net, package)
            } else if answered.truncated || answered.dropped {
                // 기록에는 첫 실패의 글만 남으므로 잘린 것을 먼저 적습니다.
                if answered.truncated {
                    net.record_failure(SOURCE, TRUNCATED.to_string());
                }
                if answered.dropped {
                    net.record_failure(SOURCE, PARSE_FAILED.to_string());
                }
                Listed::Partial(answered.ids)
            } else {
                put_ids(net, package, &answered.ids);
                Listed::Whole(answered.ids)
            });
        }
        // 이번 응답에서 알게 된 modified입니다. 상세 캐시가 아직 맞는지 볼 때 씁니다.
        net.osv_modified.extend(batch.modified);
    }
    listed
}

// fetch_vuln으로 상세를 받되, id가 물은 번호와 다르면(없거나 빈 글 포함) 받지 못한 것으로 봅니다.
fn fetch_own_detail(net: &mut Net, id: &str) -> Option<serde_json::Value> {
    let json = fetch_vuln(net, id)?;
    if json["id"].as_str() == Some(id) {
        return Some(json);
    }
    net.record_failure(SOURCE, PARSE_FAILED.to_string());
    None
}

// 엄격한 조회가 버전 하나에 주는 답입니다. 올리기(3일 대기의 예외와 악성 거름)가 씁니다.
#[derive(Clone, Debug, PartialEq)]
pub enum Strict {
    // 끝까지 읽음. 거둬들인 권고를 뺀 묶음입니다. (없으면 빈 목록)
    Read(Vec<VulnGroup>),
    // 읽지 못함. 하나라도 빠졌거나 모양이 다르면 이것입니다.
    Unread,
}

// 열쇠마다 취약점을 물어 같은 길이, 같은 차례로 답합니다. 일부만 읽은 답은 없고, 읽지 못했으면 Unread입니다.
// ask_vulns와 달리 이번 실행에서 망으로 받은 것만 씁니다. 조회 캐시는 읽지도 쓰지도 지우지도 않습니다.
// (캐시에는 어느 서버의 답인지가 없어, 주소가 기본값이 아니던 때의 본문이 섞일 수 있습니다)
// 인증을 붙이지 않는 받기(post, fetch_fresh)만 부릅니다.
// 비공개 이름(묻지 않을 열쇠)은 여기서 가리지 않습니다. 부르는 쪽이 걸러서 넘깁니다.
// 읽었는지는 받은 값으로만 가립니다. 404는 조회 기록(statuses)에 성공으로 남기 때문입니다.
pub fn ask_strict(net: &mut Net, keys: &[PackageKey]) -> Vec<Strict> {
    let mut answers = Vec::new();
    for chunk in keys.chunks(BATCH_SIZE) {
        match strict_ids(net, chunk) {
            Some(per_key) => {
                for (key, ids) in chunk.iter().zip(per_key) {
                    answers.push(strict_answer(net, key, &ids));
                }
            }
            None => answers.extend(chunk.iter().map(|_| Strict::Unread)),
        }
    }
    answers
}

// 묶음 물음 하나를 보내 열쇠마다의 번호 목록을 받습니다.
// 보내지 못했거나, 풀지 못했거나, 어느 결과든 잘렸거나 모양이 다르면 묶음 전체가 None입니다.
fn strict_ids(net: &mut Net, chunk: &[PackageKey]) -> Option<Vec<Vec<String>>> {
    // batch_request가 받는 꼴로 옮깁니다. 그 함수는 이름, 생태계, 버전만 읽습니다.
    let packages: Vec<Package> = chunk
        .iter()
        .map(|key| Package {
            ecosystem: key.ecosystem,
            name: key.name.clone(),
            version: key.version.clone(),
            source: String::new(),
            private: false,
        })
        .collect();
    let url = format!("{}/v1/querybatch", net.sources.osv);
    let body = batch_request(&packages.iter().collect::<Vec<_>>());
    let text = net.post(SOURCE, &url, &body)?;
    let results = parse_batch(&text, chunk.len())?.results;
    let whole = results
        .iter()
        .all(|one| !one.truncated && !one.dropped && !one.odd);
    whole.then(|| results.into_iter().map(|one| one.ids).collect())
}

// 버전 하나에 닿는 권고의 상세를 모두 받아 묶습니다. 하나라도 읽지 못하면 Unread입니다.
fn strict_answer(net: &mut Net, key: &PackageKey, ids: &[String]) -> Strict {
    let mut vulns = Vec::new();
    let mut unread = false;
    for id in ids {
        match fetch_advisory(net, id) {
            Some(Advisory::Alive(json)) => {
                vulns.push(parse_vuln(&json, key.ecosystem, &key.name, &key.version));
            }
            Some(Advisory::Withdrawn) => {}
            None => unread = true,
        }
    }
    if unread {
        Strict::Unread
    } else {
        Strict::Read(group_by_alias(vulns))
    }
}

// 끝까지 읽은 권고의 상세입니다.
enum Advisory {
    Alive(serde_json::Value),
    // 거둬들인 권고입니다. 없는 것으로 칩니다.
    Withdrawn,
}

// 권고의 상세를 이번 실행에서 받아 읽습니다. 받지 못했거나, 객체가 아니거나, id가 물은 번호와 다르거나,
// aliases의 모양이 다르거나, withdrawn을 때로 읽지 못하면 None입니다. 거둬들임으로 잘못 읽으면 깨끗해 보이므로 모르는 꼴은 읽지 못한 것입니다.
// 같은 번호를 다시 물으면 fetch_fresh가 요청 없이 앞의 답을 줍니다. 여기의 열쇠는 그 기억의 이름이고 캐시와는 상관없습니다.
fn fetch_advisory(net: &mut Net, id: &str) -> Option<Advisory> {
    let url = format!("{}/v1/vulns/{id}", net.sources.osv);
    let body = net.fetch_fresh(SOURCE, &format!("osv/v/{id}"), &url)?;
    let json: serde_json::Value = serde_json::from_str(&body).ok()?;
    // 객체가 아니면 ["id"]가 null이라 여기서 함께 걸립니다.
    if json["id"].as_str() != Some(id) {
        return None;
    }
    // parse_vuln은 글자가 아닌 별칭을 말없이 버립니다. 버린 것이 KEV에 오른 번호일 수 있어 여기서 먼저 봅니다.
    // 칸이 없어도 null입니다. (아래의 withdrawn도 같습니다)
    let aliases = &json["aliases"];
    let whole = aliases
        .as_array()
        .is_some_and(|list| list.iter().all(|one| one.is_string()));
    if !aliases.is_null() && !whole {
        return None;
    }
    if json["withdrawn"].is_null() {
        return Some(Advisory::Alive(json));
    }
    let at = json["withdrawn"].as_str()?;
    chrono::DateTime::parse_from_rfc3339(at).ok()?;
    Some(Advisory::Withdrawn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Sources;
    use crate::lookup::priority::kev_strict;
    use crate::net::LookupStatus;
    use crate::net::cache::Cache;
    use crate::net::http::Http;
    use crate::net::token;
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

    // 상세 하나의 본문입니다. npm 꾸러미 name이 fixed에서 고쳐졌다고 답합니다.
    fn demo_detail(id: &str, severity: &str, name: &str, fixed: &str) -> String {
        json!({"id": id, "database_specific": {"severity": severity}, "affected": [{
            "package": {"ecosystem": "npm", "name": name},
            "ranges": [{"type": "SEMVER", "events": [{"introduced": "0"}, {"fixed": fixed}]}]}]})
        .to_string()
    }

    // 번호 하나로 된 묶음입니다. CVE와 악성 이름은 없습니다.
    fn demo_group(id: &str, severity: VulnSeverity, fixed: Option<&str>) -> VulnGroup {
        VulnGroup {
            display_id: id.into(),
            ids: vec![id.into()],
            cves: vec![],
            malicious: vec![],
            severity,
            fixed: fixed.map(str::to_string),
        }
    }

    // ask_vulns의 시험이 함께 쓰는 꾸러미 둘과 그 캐시 열쇠, codex의 취약점 하나입니다.
    const CODEX_KEY: &str = "osv/q/npm/@openai/codex@0.179.0";
    const PM2_KEY: &str = "osv/q/npm/pm2@5.4.0";
    const DETAIL_KEY: &str = "osv/v/GHSA-demo-0001";

    fn codex_pkg() -> Package {
        npm("@openai/codex", "0.179.0")
    }

    fn pm2_pkg() -> Package {
        npm("pm2", "5.4.0")
    }

    fn codex_detail() -> String {
        demo_detail("GHSA-demo-0001", "HIGH", "@openai/codex", "0.180.1")
    }

    fn codex_group() -> VulnGroup {
        demo_group("GHSA-demo-0001", VulnSeverity::High, Some("0.180.1"))
    }

    // codex의 번호 목록과 상세를 fixture의 때로 캐시에 적습니다.
    fn put_old_codex(fx: &Fixture) {
        fx.cache.put(CODEX_KEY, r#"["GHSA-demo-0001"]"#).unwrap();
        fx.cache.put(DETAIL_KEY, &codex_detail()).unwrap();
    }

    // 같은 폴더를 다른 때로 여는 캐시입니다.
    fn cache_at(fx: &Fixture, now: chrono::DateTime<Utc>) -> Cache {
        Cache::new(fx._dir.path().into(), now)
    }

    // 조회 기록이 실패 한 줄뿐임을 보고 그 오류 글을 돌려줍니다.
    fn only_error(net: &Net) -> String {
        assert_eq!(net.statuses.len(), 1);
        assert_eq!(net.statuses[0].source, "osv");
        assert!(!net.statuses[0].ok);
        net.statuses[0].error.clone().unwrap()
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

    #[test]
    fn query_packages_reads_odd_results_as_empty_lists() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(
                r#"{"results":["oops",{"vulns":"x"},{"vulns":[{"id":"GHSA-demo-0001"},{"id":"../x"},7]},{"vulns":null}]}"#,
            )
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let names = ["demo-a", "demo-b", "demo-c", "demo-d"];
        let packages = names.map(|name| npm(name, "1.0.0"));
        let found = query_packages(&mut net, &packages);
        assert_eq!(found.len(), 4);
        let expected = [vec![], vec![], vec!["GHSA-demo-0001".to_string()], vec![]];
        let cached = ["[]", "[]", r#"["GHSA-demo-0001"]"#, "[]"];
        for (i, package) in packages.iter().enumerate() {
            assert_eq!(found[&package.key()], expected[i], "{}", package.name);
            let key = format!("osv/q/npm/{}@1.0.0", package.name);
            assert_eq!(fx.cache.get_any_age(&key).as_deref(), Some(cached[i]));
        }
        assert_eq!(net.statuses.len(), 1);
        assert!(net.statuses[0].ok);
    }

    #[test]
    fn lookup_vulns_whole_answer_is_pinned() {
        let mut server = mockito::Server::new();
        let batch = server
            .mock("POST", "/v1/querybatch")
            .match_body(Matcher::Json(json!({"queries": [
                {"package": {"name": "demo-tool", "ecosystem": "npm"}, "version": "1.2.3"},
                {"package": {"name": "demo-lib", "ecosystem": "PyPI"}, "version": "2.0.0"},
                {"package": {"name": "demo-clean", "ecosystem": "npm"}, "version": "1.0.0"},
            ]})))
            .with_body(
                r#"{"results":[{"vulns":[{"id":"GHSA-demo-0001","modified":"2099-01-01T00:00:00Z"},{"id":"GHSA-demo-0002"}]},{"vulns":[{"id":"GHSA-demo-0002"}]},{}]}"#,
            )
            .expect(1)
            .create();
        let first = server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .with_body(demo_detail("GHSA-demo-0001", "HIGH", "demo-tool", "1.2.9"))
            .expect(1)
            .create();
        // 두 꾸러미가 함께 가진 번호도 한 번만 받습니다.
        let second = server
            .mock("GET", "/v1/vulns/GHSA-demo-0002")
            .with_status(500)
            .expect(1)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let tool = npm("demo-tool", "1.2.3");
        let lib = pkg(Ecosystem::PyPI, "demo-lib", "2.0.0", false);
        let packages = [
            tool.clone(),
            lib.clone(),
            npm("demo-clean", "1.0.0"),
            pkg(Ecosystem::Npm, "demo-private", "1.0.0", true),
        ];
        let found = lookup_vulns(&mut net, &packages);
        batch.assert();
        first.assert();
        second.assert();
        let unread = demo_group("GHSA-demo-0002", VulnSeverity::Unknown, None);
        let expected = HashMap::from([
            (
                tool.key(),
                vec![
                    demo_group("GHSA-demo-0001", VulnSeverity::High, Some("1.2.9")),
                    unread.clone(),
                ],
            ),
            (lib.key(), vec![unread]),
        ]);
        assert_eq!(found, expected);
        let cached = |key: &str| fx.cache.get_any_age(key);
        assert_eq!(
            cached("osv/q/npm/demo-tool@1.2.3").as_deref(),
            Some(r#"["GHSA-demo-0001","GHSA-demo-0002"]"#)
        );
        assert_eq!(
            cached("osv/q/PyPI/demo-lib@2.0.0").as_deref(),
            Some(r#"["GHSA-demo-0002"]"#)
        );
        assert_eq!(cached("osv/q/npm/demo-clean@1.0.0").as_deref(), Some("[]"));
        assert_eq!(cached("osv/q/npm/demo-private@1.0.0"), None);
        assert_eq!(
            net.statuses,
            vec![LookupStatus {
                source: "osv".into(),
                ok: false,
                error: Some("응답 오류 (500)".into()),
                at: t0(),
                cached: false,
            }]
        );
        assert_eq!(
            net.osv_modified,
            HashMap::from([(
                "GHSA-demo-0001".to_string(),
                "2099-01-01T00:00:00Z".to_string()
            )])
        );
        assert!(net.warnings.is_empty());
    }

    #[test]
    fn parse_batch_tells_filtered_ids_and_odd_results() {
        // (결과, ids, truncated, dropped, odd)
        let rows: [(&str, &[&str], bool, bool, bool); 9] = [
            ("{}", &[], false, false, false),
            (
                r#"{"vulns":[{"id":"GHSA-demo-0001","modified":"2099-01-01T00:00:00Z"}]}"#,
                &["GHSA-demo-0001"],
                false,
                false,
                false,
            ),
            (
                r#"{"vulns":[{"id":"GHSA-demo-0002"},{"id":"../x"}]}"#,
                &["GHSA-demo-0002"],
                false,
                true,
                false,
            ),
            (r#"{"vulns":[{"id":7},7,{}]}"#, &[], false, true, false),
            (r#"{"next_page_token":"t"}"#, &[], true, false, false),
            (r#"{"vulns":"x"}"#, &[], false, false, true),
            (r#"{"vulns":null}"#, &[], false, false, true),
            (r#""oops""#, &[], false, false, true),
            (
                r#"{"vulns":{"id":"GHSA-demo-0003"},"next_page_token":"t"}"#,
                &[],
                true,
                false,
                true,
            ),
        ];
        let text = format!(r#"{{"results":[{}]}}"#, rows.map(|row| row.0).join(","));
        let batch = parse_batch(&text, 9).unwrap();
        assert_eq!(batch.results.len(), 9);
        for ((shown, ids, truncated, dropped, odd), answered) in rows.iter().zip(&batch.results) {
            let expected = Answered {
                ids: ids.iter().map(|id| id.to_string()).collect(),
                truncated: *truncated,
                dropped: *dropped,
                odd: *odd,
            };
            assert_eq!(answered, &expected, "{shown}");
        }
        assert_eq!(
            batch.modified,
            HashMap::from([(
                "GHSA-demo-0001".to_string(),
                "2099-01-01T00:00:00Z".to_string()
            )])
        );
        assert!(parse_batch(&text, 8).is_none());
        assert!(parse_batch("not json", 1).is_none());
        assert!(parse_batch(r#"{"results":{}}"#, 1).is_none());
    }

    #[test]
    fn ask_vulns_answers_found_and_clean_and_caches_both() {
        let mut server = mockito::Server::new();
        let batch = server
            .mock("POST", "/v1/querybatch")
            .match_body(Matcher::Json(json!({"queries": [
                {"package": {"name": "@openai/codex", "ecosystem": "npm"}, "version": "0.179.0"},
                {"package": {"name": "pm2", "ecosystem": "npm"}, "version": "5.4.0"},
            ]})))
            .with_body(r#"{"results":[{"vulns":[{"id":"GHSA-demo-0001"}]},{}]}"#)
            .expect(1)
            .create();
        let detail = server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .with_body(demo_detail(
                "GHSA-demo-0001",
                "HIGH",
                "@openai/codex",
                "0.180.1",
            ))
            .expect(1)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let (codex, pm2) = (npm("@openai/codex", "0.179.0"), npm("pm2", "5.4.0"));
        let answers = ask_vulns(&mut net, &[codex.clone(), pm2.clone()]);
        batch.assert();
        detail.assert();
        assert_eq!(answers.len(), 2);
        let high = demo_group("GHSA-demo-0001", VulnSeverity::High, Some("0.180.1"));
        assert_eq!(answers[&codex.key()], VulnAnswer::Found(vec![high]));
        assert_eq!(answers[&pm2.key()], VulnAnswer::Clean);
        assert!(answers.values().all(|answer| !answer.missed()));
        let cached = |key: &str| fx.cache.get_any_age(key);
        assert_eq!(
            cached("osv/q/npm/@openai/codex@0.179.0").as_deref(),
            Some(r#"["GHSA-demo-0001"]"#)
        );
        assert_eq!(cached("osv/q/npm/pm2@5.4.0").as_deref(), Some("[]"));
        assert!(net.statuses.len() == 1 && net.statuses[0].ok && !net.statuses[0].cached);
    }

    #[test]
    fn ask_vulns_asks_even_when_the_cache_is_fresh() {
        let mut server = mockito::Server::new();
        let batch = server
            .mock("POST", "/v1/querybatch")
            .with_body(r#"{"results":[{}]}"#)
            .expect(1)
            .create();
        let detail = server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .with_body(codex_detail())
            .expect(0)
            .create();
        let fx = fixture(&server, t0());
        fx.cache.put(PM2_KEY, r#"["GHSA-demo-0001"]"#).unwrap();
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let answers = ask_vulns(&mut net, &[pm2_pkg()]);
        batch.assert();
        detail.assert();
        assert_eq!(answers[&pm2_pkg().key()], VulnAnswer::Clean);
        assert_eq!(fx.cache.get_any_age(PM2_KEY).as_deref(), Some("[]"));
        assert!(net.statuses[0].ok && !net.statuses[0].cached);
    }

    #[test]
    fn ask_vulns_asks_a_repeated_package_once_and_leaves_private_ones_out() {
        let mut server = mockito::Server::new();
        let public = server
            .mock("POST", "/v1/querybatch")
            .match_body(Matcher::Json(json!({"queries": [
                {"package": {"name": "pm2", "ecosystem": "npm"}, "version": "5.4.0"},
            ]})))
            .with_body(r#"{"results":[{}]}"#)
            .expect(1)
            .create();
        // 비공개 이름이 들어간 요청이 오면 이 mock이 받아서 expect(0)이 깨집니다.
        let leaked = server
            .mock("POST", "/v1/querybatch")
            .match_body(Matcher::Regex("demo-private".into()))
            .with_body(r#"{"results":[]}"#)
            .expect(0)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let private = pkg(Ecosystem::Npm, "demo-private", "1.0.0", true);
        let answers = ask_vulns(&mut net, &[pm2_pkg(), pm2_pkg(), private.clone()]);
        public.assert();
        leaked.assert();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[&pm2_pkg().key()], VulnAnswer::Clean);
        assert!(!answers.contains_key(&private.key()));
        assert_eq!(fx.cache.get_any_age("osv/q/npm/demo-private@1.0.0"), None);
    }

    #[test]
    fn ask_vulns_with_nothing_to_ask_sends_and_records_nothing() {
        let mut server = mockito::Server::new();
        let batch = server
            .mock("POST", "/v1/querybatch")
            .with_body(r#"{"results":[]}"#)
            .expect(0)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        assert!(ask_vulns(&mut net, &[]).is_empty());
        let private = pkg(Ecosystem::Npm, "demo-private", "1.0.0", true);
        assert!(ask_vulns(&mut net, &[private]).is_empty());
        batch.assert();
        assert!(net.statuses.is_empty());
        assert!(net.warnings.is_empty());
    }

    #[test]
    fn ask_vulns_is_chunked_by_500() {
        let mut server = mockito::Server::new();
        // 질의의 이름을 보고 답합니다: demo-500에만 취약점 하나, 나머지는 빈 결과입니다.
        let batch = server
            .mock("POST", "/v1/querybatch")
            .with_body_from_request(|request| {
                let body: serde_json::Value =
                    serde_json::from_slice(request.body().unwrap()).unwrap();
                let queries = body["queries"].as_array().unwrap();
                assert!(queries.len() <= 500);
                let results: Vec<serde_json::Value> = queries
                    .iter()
                    .map(|query| match query["package"]["name"].as_str() {
                        Some("demo-500") => json!({"vulns": [{"id": "GHSA-demo-0001"}]}),
                        _ => json!({}),
                    })
                    .collect();
                json!({ "results": results }).to_string().into_bytes()
            })
            .expect(2)
            .create();
        let detail = demo_500_detail(&mut server);
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let packages = packages_0_to_500();
        let answers = ask_vulns(&mut net, &packages);
        batch.assert();
        detail.assert();
        assert_eq!(answers.len(), 501);
        assert_eq!(answers[&packages[499].key()], VulnAnswer::Clean);
        assert_eq!(answers[&packages[500].key()], demo_500_found());
        assert!(
            packages[..500]
                .iter()
                .all(|package| answers[&package.key()] == VulnAnswer::Clean)
        );
    }

    // 첫 묶음의 요청만 실패하면 첫 500개만 묻지 못한 것이고, 둘째 묶음의 답은 제 꾸러미에 붙습니다.
    #[test]
    fn a_failed_first_chunk_does_not_shift_the_answers_of_the_second() {
        let mut server = mockito::Server::new();
        let first = server
            .mock("POST", "/v1/querybatch")
            .match_body(Matcher::Regex(r#""demo-0""#.into()))
            .with_status(500)
            .expect(1)
            .create();
        let second = server
            .mock("POST", "/v1/querybatch")
            .match_body(Matcher::Regex(r#""demo-500""#.into()))
            .with_body(r#"{"results":[{"vulns":[{"id":"GHSA-demo-0001"}]}]}"#)
            .expect(1)
            .create();
        let detail = demo_500_detail(&mut server);
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let packages = packages_0_to_500();
        let answers = ask_vulns(&mut net, &packages);
        first.assert();
        second.assert();
        detail.assert();
        assert_eq!(answers.len(), 501);
        for package in &packages[..500] {
            assert_eq!(
                answers[&package.key()],
                VulnAnswer::NotAsked(vec![]),
                "{}",
                package.name
            );
        }
        assert_eq!(answers[&packages[500].key()], demo_500_found());
        assert_eq!(only_error(&net), "응답 오류 (500)");
    }

    // 한 번에 묻는 500개를 하나 넘긴 꾸러미들입니다(demo-0부터 demo-500까지). demo-500만 둘째 묶음에 듭니다.
    fn packages_0_to_500() -> Vec<Package> {
        (0..=500)
            .map(|i| npm(&format!("demo-{i}"), "1.0.0"))
            .collect()
    }

    // demo-500의 취약점 하나의 상세입니다. 한 번 불려야 합니다.
    fn demo_500_detail(server: &mut mockito::ServerGuard) -> mockito::Mock {
        server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .with_body(demo_detail("GHSA-demo-0001", "HIGH", "demo-500", "1.0.1"))
            .expect(1)
            .create()
    }

    fn demo_500_found() -> VulnAnswer {
        let high = demo_group("GHSA-demo-0001", VulnSeverity::High, Some("1.0.1"));
        VulnAnswer::Found(vec![high])
    }

    #[test]
    fn ask_vulns_that_could_not_ask_answers_from_the_old_cache() {
        let packages = [codex_pkg(), pm2_pkg()];
        let hour = t0() + chrono::Duration::hours(1);
        let month = t0() + chrono::Duration::days(30);
        let check =
            |case: &str, net: &Net, answers: &HashMap<PackageKey, VulnAnswer>, error: &str| {
                assert_eq!(answers.len(), 2, "{case}");
                let (codex, pm2) = (&answers[&packages[0].key()], &answers[&packages[1].key()]);
                assert_eq!(*codex, VulnAnswer::NotAsked(vec![codex_group()]), "{case}");
                assert_eq!(*pm2, VulnAnswer::NotAsked(vec![]), "{case}");
                assert!(codex.missed() && pm2.missed(), "{case}");
                assert_eq!(net.cache.saved_at(CODEX_KEY), Some(t0()), "{case}");
                assert_eq!(net.cache.get_any_age(PM2_KEY), None, "{case}");
                assert_eq!(only_error(net), error, "{case}");
            };

        // 연결 실패, 이어서 그 때문에 막힌 출처입니다. (닫힌 포트)
        let server = mockito::Server::new();
        let mut fx = fixture(&server, t0());
        fx.sources.osv = "http://127.0.0.1:9".into();
        put_old_codex(&fx);
        let cache = cache_at(&fx, hour);
        let mut net = Net::new(&fx.http, &cache, &fx.sources, false, hour);
        let answers = ask_vulns(&mut net, &packages);
        check("연결", &net, &answers, "연결 실패");
        let answers = ask_vulns(&mut net, &packages);
        check("차단", &net, &answers, "연결 실패 (이후 요청 생략)");

        // 답은 왔지만 쓸 수 없는 갈래입니다.
        // 한 시간 뒤면 상세 캐시가 살아 있어 상세를 묻지 않고, 30일 뒤면 새로 받습니다.
        for (case, status, body, now, error) in [
            ("상태 코드", 500, "", month, "응답 오류 (500)"),
            ("404", 404, "", hour, "찾을 수 없습니다 (404)"),
            ("한도", 429, "", hour, "요청 한도가 참"),
            (
                "읽지 못한 본문",
                200,
                "not json",
                hour,
                "응답 형식을 읽지 못했습니다",
            ),
            (
                "수가 다름",
                200,
                r#"{"results":[{}]}"#,
                hour,
                "응답 형식을 읽지 못했습니다",
            ),
        ] {
            let mut server = mockito::Server::new();
            let batch = server
                .mock("POST", "/v1/querybatch")
                .with_status(status)
                .with_body(body)
                .expect(1)
                .create();
            let detail = server
                .mock("GET", "/v1/vulns/GHSA-demo-0001")
                .with_body(codex_detail())
                .expect(usize::from(now == month))
                .create();
            let fx = fixture(&server, t0());
            put_old_codex(&fx);
            let cache = cache_at(&fx, now);
            let mut net = Net::new(&fx.http, &cache, &fx.sources, false, now);
            let answers = ask_vulns(&mut net, &packages);
            batch.assert();
            detail.assert();
            check(case, &net, &answers, error);
        }

        // 앞선 조회가 한도에 걸려 이미 막힌 출처입니다. 묶음 요청은 앞의 하나뿐입니다.
        let mut server = mockito::Server::new();
        let batch = server
            .mock("POST", "/v1/querybatch")
            .with_status(429)
            .expect(1)
            .create();
        let fx = fixture(&server, t0());
        put_old_codex(&fx);
        let cache = cache_at(&fx, hour);
        let mut net = Net::new(&fx.http, &cache, &fx.sources, false, hour);
        assert!(lookup_vulns(&mut net, &[npm("demo-lib", "1.0.0")]).is_empty());
        let answers = ask_vulns(&mut net, &packages);
        batch.assert();
        check("이미 찬 한도", &net, &answers, "요청 한도가 참");

        // 이미 지난 시한입니다. 상세도 건너뛰고 읽어 둔 것으로 읽습니다.
        let mut server = mockito::Server::new();
        let batch = server
            .mock("POST", "/v1/querybatch")
            .with_body(r#"{"results":[{},{}]}"#)
            .expect(0)
            .create();
        let detail = server
            .mock("GET", Matcher::Any)
            .with_body("{}")
            .expect(0)
            .create();
        let fx = fixture(&server, t0());
        put_old_codex(&fx);
        let cache = cache_at(&fx, month);
        let mut net = Net::new(&fx.http, &cache, &fx.sources, false, month);
        net.deadline = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        let answers = ask_vulns(&mut net, &packages);
        batch.assert();
        detail.assert();
        check("시한", &net, &answers, "시간 제한으로 생략");
    }

    #[test]
    fn ask_vulns_answers_partial_for_a_cut_or_filtered_list_and_does_not_cache_it() {
        const CUT: &str = "결과가 많아 일부만 읽었습니다";
        const FILTERED: &str = "응답 형식을 읽지 못했습니다";
        for (result, groups, error) in [
            (
                r#"{"vulns":[{"id":"GHSA-demo-0001"}],"next_page_token":"t"}"#,
                vec![codex_group()],
                CUT,
            ),
            (r#"{"next_page_token":"t"}"#, vec![], CUT),
            (
                r#"{"vulns":[{"id":"GHSA-demo-0001"},{"id":"../x"}]}"#,
                vec![codex_group()],
                FILTERED,
            ),
            (r#"{"vulns":[{"id":"../x"},{"id":""},7]}"#, vec![], FILTERED),
            (
                r#"{"vulns":[{"id":"GHSA-demo-0001"},{"id":"a/b"}],"next_page_token":"t"}"#,
                vec![codex_group()],
                CUT,
            ),
        ] {
            let mut server = mockito::Server::new();
            server
                .mock("POST", "/v1/querybatch")
                .with_body(format!(r#"{{"results":[{result}]}}"#))
                .create();
            server
                .mock("GET", "/v1/vulns/GHSA-demo-0001")
                .with_body(codex_detail())
                .create();
            let fx = fixture(&server, t0());
            fx.cache.put(CODEX_KEY, r#"["GHSA-demo-0009"]"#).unwrap();
            let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
            let answers = ask_vulns(&mut net, &[codex_pkg()]);
            let answer = &answers[&codex_pkg().key()];
            assert_eq!(*answer, VulnAnswer::Partial(groups), "{result}");
            assert!(answer.missed(), "{result}");
            assert_eq!(
                fx.cache.get_any_age(CODEX_KEY).as_deref(),
                Some(r#"["GHSA-demo-0009"]"#),
                "{result}"
            );
            assert_eq!(only_error(&net), error, "{result}");
        }
    }

    #[test]
    fn ask_vulns_reads_an_odd_result_as_not_asked_for_that_package_only() {
        let mut server = mockito::Server::new();
        let batch = server
            .mock("POST", "/v1/querybatch")
            .with_body(
                r#"{"results":["oops",{"vulns":"x","next_page_token":"t"},{},{"vulns":null}]}"#,
            )
            .expect(1)
            .create();
        let fx = fixture(&server, t0());
        put_old_codex(&fx);
        let hour = t0() + chrono::Duration::hours(1);
        let cache = cache_at(&fx, hour);
        let mut net = Net::new(&fx.http, &cache, &fx.sources, false, hour);
        let (tool, null) = (npm("demo-tool", "1.2.3"), npm("demo-null", "1.0.0"));
        let packages = [codex_pkg(), pm2_pkg(), tool.clone(), null.clone()];
        let answers = ask_vulns(&mut net, &packages);
        batch.assert();
        assert_eq!(answers.len(), 4);
        assert_eq!(
            answers[&codex_pkg().key()],
            VulnAnswer::NotAsked(vec![codex_group()])
        );
        // 잘림 표시가 함께 있어도 일부만 읽은 것이 아니라 묻지 못한 것입니다.
        assert_eq!(answers[&pm2_pkg().key()], VulnAnswer::NotAsked(vec![]));
        assert_eq!(answers[&tool.key()], VulnAnswer::Clean);
        assert_eq!(answers[&null.key()], VulnAnswer::NotAsked(vec![]));
        assert_eq!(
            cache.get_any_age("osv/q/npm/demo-tool@1.2.3").as_deref(),
            Some("[]")
        );
        assert_eq!(cache.get_any_age(PM2_KEY), None);
        assert_eq!(cache.get_any_age("osv/q/npm/demo-null@1.0.0"), None);
        assert_eq!(cache.saved_at(CODEX_KEY), Some(t0()));
        assert_eq!(only_error(&net), "응답 형식을 읽지 못했습니다");
    }

    #[test]
    fn ask_vulns_tells_a_missing_detail_from_one_read_from_the_old_cache() {
        const UNREAD: &str = "응답 형식을 읽지 못했습니다";
        let other = r#"{"id":"GHSA-demo-0003","database_specific":{"severity":"HIGH"}}"#;
        // (상태, 본문, 옛 상세 캐시가 있는가, 다 읽은 것인가, 둘째 묶음의 심각도, 오류 글)
        for (status, body, old, whole, severity, error) in [
            (
                500,
                "",
                false,
                false,
                VulnSeverity::Unknown,
                "응답 오류 (500)",
            ),
            (500, "", true, true, VulnSeverity::Low, "응답 오류 (500)"),
            (
                404,
                "",
                true,
                false,
                VulnSeverity::Unknown,
                "찾을 수 없습니다 (404)",
            ),
            (200, "not json", true, false, VulnSeverity::Unknown, UNREAD),
            (200, "{}", false, false, VulnSeverity::Unknown, UNREAD),
            // 다른 번호의 상세를 이 번호의 것으로 읽지 않습니다.
            (200, other, false, false, VulnSeverity::Unknown, UNREAD),
        ] {
            let case = format!("{status} {body:?} {old}");
            let mut server = mockito::Server::new();
            server
                .mock("POST", "/v1/querybatch")
                .with_body(
                    r#"{"results":[{"vulns":[{"id":"GHSA-demo-0001"},{"id":"GHSA-demo-0002"}]}]}"#,
                )
                .create();
            server
                .mock("GET", "/v1/vulns/GHSA-demo-0001")
                .with_body(codex_detail())
                .create();
            server
                .mock("GET", "/v1/vulns/GHSA-demo-0002")
                .with_status(status)
                .with_body(body)
                .create();
            let fx = fixture(&server, t0());
            if old {
                fx.cache
                    .put(
                        "osv/v/GHSA-demo-0002",
                        r#"{"id":"GHSA-demo-0002","database_specific":{"severity":"LOW"}}"#,
                    )
                    .unwrap();
            }
            let later = t0() + chrono::Duration::days(3);
            let cache = cache_at(&fx, later);
            let mut net = Net::new(&fx.http, &cache, &fx.sources, false, later);
            let answers = ask_vulns(&mut net, &[codex_pkg()]);
            let answer = &answers[&codex_pkg().key()];
            let groups = vec![codex_group(), demo_group("GHSA-demo-0002", severity, None)];
            let expected = if whole {
                VulnAnswer::Found(groups)
            } else {
                VulnAnswer::Partial(groups)
            };
            assert_eq!(*answer, expected, "{case}");
            assert_eq!(answer.missed(), !whole, "{case}");
            assert_eq!(
                cache.get_any_age(CODEX_KEY).as_deref(),
                Some(r#"["GHSA-demo-0001","GHSA-demo-0002"]"#),
                "{case}"
            );
            assert_eq!(only_error(&net), error, "{case}");
        }
    }

    #[test]
    fn ask_vulns_offline_reads_the_old_cache_and_never_posts() {
        let mut server = mockito::Server::new();
        let batch = server
            .mock("POST", "/v1/querybatch")
            .with_body(r#"{"results":[]}"#)
            .expect(0)
            .create();
        let detail = server
            .mock("GET", Matcher::Any)
            .with_body("{}")
            .expect(0)
            .create();
        let fx = fixture(&server, t0());
        put_old_codex(&fx);
        fx.cache.put("osv/q/npm/demo-tool@1.2.3", "[]").unwrap();
        let later = t0() + chrono::Duration::days(30);
        let cache = cache_at(&fx, later);
        let from_cache = VulnAnswer::NotAsked(vec![codex_group()]);

        // 1) 모두 캐시에 있습니다. 캐시가 빈 목록이어도 "없음"이 아니라 묻지 못한 것입니다.
        let tool = npm("demo-tool", "1.2.3");
        let mut net = Net::new(&fx.http, &cache, &fx.sources, true, later);
        let answers = ask_vulns(&mut net, &[codex_pkg(), tool.clone()]);
        assert_eq!(answers[&codex_pkg().key()], from_cache);
        assert_eq!(answers[&tool.key()], VulnAnswer::NotAsked(vec![]));
        assert_eq!(net.statuses.len(), 1);
        assert!(net.statuses[0].ok && net.statuses[0].cached);
        assert_eq!(net.statuses[0].at, t0());
        assert!(!net.statuses[0].is_offline());

        // 2) 캐시에 없는 꾸러미가 있으면 오프라인 기록이 남습니다.
        let mut net = Net::new(&fx.http, &cache, &fx.sources, true, later);
        let answers = ask_vulns(&mut net, &[codex_pkg(), pm2_pkg()]);
        assert_eq!(answers[&codex_pkg().key()], from_cache);
        assert_eq!(answers[&pm2_pkg().key()], VulnAnswer::NotAsked(vec![]));
        assert_eq!(net.statuses.len(), 1);
        assert!(net.statuses[0].is_offline());
        assert_eq!(cache.get_any_age(PM2_KEY), None);

        // 3) 읽을 수 없는 캐시는 실패로 적고 지웁니다.
        let null_key = "osv/q/npm/demo-null@1.0.0";
        fx.cache.put(null_key, "not json").unwrap();
        let null = npm("demo-null", "1.0.0");
        let mut net = Net::new(&fx.http, &cache, &fx.sources, true, later);
        let answers = ask_vulns(&mut net, std::slice::from_ref(&null));
        assert_eq!(answers[&null.key()], VulnAnswer::NotAsked(vec![]));
        assert_eq!(only_error(&net), "응답 형식을 읽지 못했습니다");
        assert_eq!(cache.get_any_age(null_key), None);

        batch.assert();
        detail.assert();
    }

    #[test]
    fn ask_vulns_after_lookup_vulns_asks_once_more_and_gives_the_same_groups() {
        let mut server = mockito::Server::new();
        let batch = server
            .mock("POST", "/v1/querybatch")
            .with_body(
                r#"{"results":[{"vulns":[{"id":"GHSA-demo-0001","modified":"2099-01-01T00:00:00Z"}]}]}"#,
            )
            .expect(2)
            .create();
        let detail = server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .with_body(codex_detail())
            .expect(1)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let codex = codex_pkg();
        let first = lookup_vulns(&mut net, std::slice::from_ref(&codex));
        let second = ask_vulns(&mut net, std::slice::from_ref(&codex));
        // 방금 쓰인 캐시가 있어도 묶음 요청은 한 번 더 나가고, 상세는 다시 받지 않습니다.
        batch.assert();
        detail.assert();
        assert_eq!(
            second[&codex.key()],
            VulnAnswer::Found(first[&codex.key()].clone())
        );
    }

    #[test]
    fn ask_vulns_keeps_the_modified_rule_for_details() {
        let batch = r#"{"results":[{"vulns":[{"id":"GHSA-demo-0001","modified":"2099-02-02T00:00:00Z"}]}]}"#;
        let changed = r#"{"id":"GHSA-demo-0001","modified":"2099-02-02T00:00:00Z","database_specific":{"severity":"HIGH"}}"#;
        let expected =
            VulnAnswer::Found(vec![demo_group("GHSA-demo-0001", VulnSeverity::High, None)]);

        // 1) 24시간 안의 상세 캐시라도 modified가 다르면 새로 받습니다.
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(batch)
            .create();
        let detail = server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .with_body(changed)
            .expect(1)
            .create();
        let mut fx = fixture(&server, t0());
        fx.cache
            .put(
                DETAIL_KEY,
                r#"{"id":"GHSA-demo-0001","modified":"2099-01-01T00:00:00Z","database_specific":{"severity":"LOW"}}"#,
            )
            .unwrap();
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let answers = ask_vulns(&mut net, &[codex_pkg()]);
        detail.assert();
        assert_eq!(answers[&codex_pkg().key()], expected);
        assert_eq!(net.osv_modified["GHSA-demo-0001"], "2099-02-02T00:00:00Z");

        // 2) 열흘 뒤라도 modified가 같으면 캐시를 씁니다.
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(batch)
            .create();
        let detail = server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .with_body(changed)
            .expect(0)
            .create();
        fx.sources.osv = server.url();
        let day10 = t0() + chrono::Duration::days(10);
        let cache = cache_at(&fx, day10);
        let mut net = Net::new(&fx.http, &cache, &fx.sources, false, day10);
        let answers = ask_vulns(&mut net, &[codex_pkg()]);
        detail.assert();
        assert_eq!(answers[&codex_pkg().key()], expected);
    }

    #[test]
    fn vuln_answer_tells_groups_and_missed() {
        let one = vec![codex_group()];
        for (answer, groups, missed) in [
            (VulnAnswer::Found(one.clone()), one.as_slice(), false),
            (VulnAnswer::Clean, &[], false),
            (VulnAnswer::NotAsked(one.clone()), &one, true),
            (VulnAnswer::Partial(vec![]), &[], true),
        ] {
            assert_eq!(answer.groups(), groups, "{answer:?}");
            assert_eq!(answer.missed(), missed, "{answer:?}");
        }
    }

    fn tool(version: &str) -> PackageKey {
        PackageKey {
            ecosystem: Ecosystem::Npm,
            name: "demo-tool".into(),
            version: version.into(),
        }
    }

    const M1: &str = "2026-11-01T00:00:00.000000Z";

    // 폴더 아래 모든 파일의 (폴더에서 본 길, 글)을 길의 차례로 모은다(.json과 .at 모두). 캐시 폴더의 앞뒤를 견주는 데 쓴다.
    fn files_of(dir: &std::path::Path) -> Vec<(std::path::PathBuf, String)> {
        let mut files = Vec::new();
        let mut folders = vec![dir.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let text = std::fs::read_to_string(&path).unwrap();
                    files.push((path.strip_prefix(dir).unwrap().to_path_buf(), text));
                }
            }
        }
        files.sort();
        files
    }

    // 결과마다 (번호, modified)들을 적은 묶음 답
    fn strict_batch(per_version: &[&[(&str, &str)]]) -> String {
        let results: Vec<_> = per_version
            .iter()
            .map(|hits| {
                let vulns: Vec<_> = hits
                    .iter()
                    .map(|(id, m)| json!({"id": id, "modified": m}))
                    .collect();
                json!({"vulns": vulns})
            })
            .collect();
        json!({"results": results}).to_string()
    }

    // demo_detail에 modified(와 더할 칸)를 넣은 상세
    fn strict_detail(
        id: &str,
        severity: &str,
        fixed: &str,
        modified: &str,
        more: serde_json::Value,
    ) -> String {
        let mut detail: serde_json::Value =
            serde_json::from_str(&demo_detail(id, severity, "demo-tool", fixed)).unwrap();
        detail["modified"] = json!(modified);
        for (key, value) in more.as_object().into_iter().flatten() {
            detail[key] = value.clone();
        }
        detail.to_string()
    }

    // 표의 바탕: 버전마다 차례대로 답한다. 묻는 몸은 알리기 쪽과 같은 꼴이다.
    // 묶음 답의 항목에 modified가 없어도 같은 답이다(항목에서 읽는 것은 id뿐이고 상세는 늘 받는다).
    #[test]
    fn strict_reads_the_groups_of_each_version_in_order() {
        for body in [
            strict_batch(&[&[("GHSA-demo-0001", M1)], &[]]),
            r#"{"results":[{"vulns":[{"id":"GHSA-demo-0001"}]},{"vulns":[]}]}"#.to_string(),
        ] {
            let mut server = mockito::Server::new();
            let batch = server
                .mock("POST", "/v1/querybatch")
                .match_body(Matcher::Json(json!({"queries": [
                    {"package": {"name": "demo-tool", "ecosystem": "npm"}, "version": "3.1.0"},
                    {"package": {"name": "demo-tool", "ecosystem": "npm"}, "version": "3.1.1"},
                ]})))
                .with_body(&body)
                .expect(1)
                .create();
            let detail = server
                .mock("GET", "/v1/vulns/GHSA-demo-0001")
                .with_body(strict_detail(
                    "GHSA-demo-0001",
                    "HIGH",
                    "3.1.1",
                    M1,
                    json!({}),
                ))
                .expect(1)
                .create();
            let fx = fixture(&server, t0());
            let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
            assert_eq!(
                ask_strict(&mut net, &[tool("3.1.0"), tool("3.1.1")]),
                [
                    Strict::Read(vec![demo_group(
                        "GHSA-demo-0001",
                        VulnSeverity::High,
                        Some("3.1.1")
                    )]),
                    Strict::Read(vec![]),
                ],
                "{body}"
            );
            batch.assert();
            detail.assert();
        }
    }

    // 같은 번호가 여러 버전에 닿아도 상세 요청은 한 번이고, 받지 못한 것도 다시 묻지 않는다.
    #[test]
    fn strict_fetches_a_shared_detail_once() {
        let good = strict_detail("GHSA-demo-0001", "HIGH", "3.2.2", M1, json!({}));
        let group = demo_group("GHSA-demo-0001", VulnSeverity::High, Some("3.2.2"));
        for (status, answer) in [
            (200, Strict::Read(vec![group])),
            (500, Strict::Unread),
            // 404도 받지 못한 것이다(조회 기록에는 성공으로 적히므로 돌려준 값으로 가린다).
            (404, Strict::Unread),
        ] {
            let mut server = mockito::Server::new();
            let hit: &[(&str, &str)] = &[("GHSA-demo-0001", M1)];
            server
                .mock("POST", "/v1/querybatch")
                .with_body(strict_batch(&[hit, hit]))
                .create();
            let detail = server
                .mock("GET", "/v1/vulns/GHSA-demo-0001")
                .with_status(status)
                .with_body(&good)
                .expect(1)
                .create();
            let fx = fixture(&server, t0());
            let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
            assert_eq!(
                ask_strict(&mut net, &[tool("3.1.0"), tool("3.2.0")]),
                [answer.clone(), answer],
                "{status}"
            );
            detail.assert();
        }
    }

    // 표 1: 묶음 물음을 보내지 못함·오류·건너뜀 → 물은 버전 모두 읽지 못함
    #[test]
    fn an_unsent_or_failed_batch_makes_every_asked_version_unread() {
        let keys = [tool("3.1.0"), tool("3.2.0")];
        let unread = [Strict::Unread, Strict::Unread];

        // 500
        let mut server = mockito::Server::new();
        let failed = server
            .mock("POST", "/v1/querybatch")
            .with_status(500)
            .expect(1)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        assert_eq!(ask_strict(&mut net, &keys), unread);
        failed.assert();

        // 닫힌 포트
        let mut fx = fixture(&server, t0());
        fx.sources.osv = "http://127.0.0.1:9".into();
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        assert_eq!(ask_strict(&mut net, &keys), unread);

        // 지난 시한, 오프라인: 요청이 나가지 않는다.
        let mut server = mockito::Server::new();
        let idle = server
            .mock("POST", "/v1/querybatch")
            .with_body(strict_batch(&[&[], &[]]))
            .expect(0)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        net.deadline = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        assert_eq!(ask_strict(&mut net, &keys), unread);
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, true, t0());
        assert_eq!(ask_strict(&mut net, &keys), unread);
        idle.assert();
    }

    // 표 2: 답이 잘림·모양이 다른 번호가 섞임·수가 맞지 않음 → 물은 버전 모두 읽지 못함
    #[test]
    fn a_cut_or_odd_answer_makes_every_asked_version_unread() {
        // 첫 결과의 번호는 멀쩡하다. 묶음을 통째로 버리지 않는 구현이면 그 상세를 물으러 간다.
        let whole = json!({"vulns": [{"id": "GHSA-demo-0001", "modified": M1}]});
        let two = |second: serde_json::Value| json!({"results": [whole, second]}).to_string();
        for (name, body) in [
            ("잘림", two(json!({"vulns": [], "next_page_token": "t"}))),
            ("번호가 글자가 아님", two(json!({"vulns": [{"id": 7}]}))),
            ("결과가 하나뿐", json!({"results": [whole]}).to_string()),
            ("풀 수 없는 몸", "oops".to_string()),
            ("vulns가 null", two(json!({"vulns": null}))),
            ("결과가 객체가 아님", two(json!(7))),
        ] {
            let mut server = mockito::Server::new();
            let batch = server
                .mock("POST", "/v1/querybatch")
                .with_body(body)
                .expect(1)
                .create();
            let detail = server
                .mock("GET", Matcher::Regex("^/v1/vulns/".into()))
                .expect(0)
                .create();
            let fx = fixture(&server, t0());
            let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
            assert_eq!(
                ask_strict(&mut net, &[tool("3.1.0"), tool("3.2.0")]),
                [Strict::Unread, Strict::Unread],
                "{name}"
            );
            batch.assert();
            detail.assert();
        }
    }

    // 표 3: 상세를 받지 못함 → 그 권고가 닿는 버전만 읽지 못함
    #[test]
    fn a_detail_that_cannot_be_fetched_makes_only_its_versions_unread() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(strict_batch(&[
                &[("GHSA-demo-0001", M1)],
                &[("GHSA-demo-0002", M1)],
            ]))
            .create();
        server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .with_status(500)
            .create();
        server
            .mock("GET", "/v1/vulns/GHSA-demo-0002")
            .with_body(strict_detail(
                "GHSA-demo-0002",
                "HIGH",
                "3.2.2",
                M1,
                json!({}),
            ))
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        assert_eq!(
            ask_strict(&mut net, &[tool("3.1.0"), tool("3.2.0")]),
            [
                Strict::Unread,
                Strict::Read(vec![demo_group(
                    "GHSA-demo-0002",
                    VulnSeverity::High,
                    Some("3.2.2")
                )]),
            ]
        );
    }

    // 한 버전에 닿는 권고 둘 가운데 하나만 읽히면, 읽은 것이 높음 등급이어도 그 버전은 읽지 못한 것이다.
    #[test]
    fn one_unread_detail_beside_a_read_one_makes_the_version_unread() {
        for (read, lost) in [
            ("GHSA-demo-0001", "GHSA-demo-0002"),
            ("GHSA-demo-0002", "GHSA-demo-0001"),
        ] {
            let mut server = mockito::Server::new();
            server
                .mock("POST", "/v1/querybatch")
                .with_body(strict_batch(&[&[
                    ("GHSA-demo-0001", M1),
                    ("GHSA-demo-0002", M1),
                ]]))
                .create();
            let good = server
                .mock("GET", format!("/v1/vulns/{read}").as_str())
                .with_body(strict_detail(read, "HIGH", "3.1.1", M1, json!({})))
                .expect(1)
                .create();
            server
                .mock("GET", format!("/v1/vulns/{lost}").as_str())
                .with_status(500)
                .create();
            let fx = fixture(&server, t0());
            let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
            assert_eq!(
                ask_strict(&mut net, &[tool("3.1.0")]),
                [Strict::Unread],
                "{lost}"
            );
            good.assert();
        }
    }

    // 표 4와 Review Focus 3: 캐시의 상세는 쓰지 않는다(캐시에는 어느 서버의 답인지가 없다). 늘 이번 실행에서 받는다.
    #[test]
    fn a_cached_detail_never_feeds_the_strict_answer() {
        // 앞날의 modified가 적힌 캐시에서도 GET이 나간다(견줘서 "새 것"으로 믿는 길이 없다).
        for cached_at in ["2026-10-01T00:00:00Z", M1, "2099-01-01T00:00:00Z"] {
            let cached = strict_detail("GHSA-demo-0001", "HIGH", "3.1.1", cached_at, json!({}));
            let live = strict_detail("GHSA-demo-0001", "LOW", "3.1.2", M1, json!({}));
            let group = demo_group("GHSA-demo-0001", VulnSeverity::Low, Some("3.1.2"));
            for (status, answer) in [
                // 답은 망의 것이다.
                (200, Strict::Read(vec![group])),
                // 받지 못해도 캐시의 본문으로 돌아가지 않는다.
                (500, Strict::Unread),
            ] {
                let mut server = mockito::Server::new();
                server
                    .mock("POST", "/v1/querybatch")
                    .with_body(strict_batch(&[&[("GHSA-demo-0001", M1)]]))
                    .create();
                let detail = server
                    .mock("GET", "/v1/vulns/GHSA-demo-0001")
                    .with_status(status)
                    .with_body(&live)
                    .expect(1)
                    .create();
                let fx = fixture(&server, t0());
                fx.cache.put(DETAIL_KEY, &cached).unwrap();
                let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
                assert_eq!(
                    ask_strict(&mut net, &[tool("3.1.0")]),
                    [answer],
                    "{cached_at} {status}"
                );
                detail.assert();
                // 쓰지도 지우지도 않는다.
                assert_eq!(fx.cache.get_any_age(DETAIL_KEY), Some(cached.clone()));
            }
        }
    }

    // 묶음 답이 GHSA-demo-0001 하나이고 그 상세가 detail인 서버에 3.1.0을 물은 답과, 끝난 뒤 캐시에 있는 상세입니다.
    fn strict_with_detail(detail: &str) -> (Vec<Strict>, Option<String>) {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/v1/querybatch")
            .with_body(strict_batch(&[&[("GHSA-demo-0001", M1)]]))
            .create();
        server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .with_body(detail)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let answers = ask_strict(&mut net, &[tool("3.1.0")]);
        (answers, fx.cache.get_any_age(DETAIL_KEY))
    }

    // 표 5: withdrawn → 읽어서 없는 것으로 침
    #[test]
    fn a_withdrawn_advisory_is_read_as_absent() {
        let group = demo_group("GHSA-demo-0001", VulnSeverity::High, Some("3.1.1"));
        for (withdrawn, answer) in [
            (json!("2026-11-02T00:00:00Z"), Strict::Read(vec![])),
            (json!(null), Strict::Read(vec![group])),
            // 때로 읽히지 않는 값은 거둬들임으로도 살아 있음으로도 보지 않는다.
            (json!(true), Strict::Unread),
            (json!("곧"), Strict::Unread),
        ] {
            let more = json!({"withdrawn": withdrawn});
            let detail = strict_detail("GHSA-demo-0001", "HIGH", "3.1.1", M1, more);
            assert_eq!(strict_with_detail(&detail).0, [answer], "{withdrawn}");
        }
    }

    #[test]
    fn a_detail_with_another_id_or_a_broken_body_is_unread_and_leaves_no_cache() {
        let other = strict_detail("GHSA-demo-9999", "HIGH", "3.1.1", M1, json!({}));
        for detail in [other.as_str(), "[]", "oops"] {
            // 받은 것을 캐시에 적은 적이 없다.
            assert_eq!(
                strict_with_detail(detail),
                (vec![Strict::Unread], None),
                "{detail}"
            );
        }
    }

    // 별칭을 다 읽지 못하면 KEV와 견줄 번호가 빠져 깨끗해 보일 수 있다. 모양이 다르면 읽지 못한 것이다.
    #[test]
    fn a_detail_with_odd_aliases_is_unread() {
        let group = demo_group("GHSA-demo-0001", VulnSeverity::High, Some("3.1.1"));
        let named = VulnGroup {
            display_id: "CVE-2099-0001".into(),
            cves: vec!["CVE-2099-0001".into()],
            ..group.clone()
        };
        for (more, answer) in [
            (json!({"aliases": "CVE-2099-0001"}), Strict::Unread),
            (json!({"aliases": ["CVE-2099-0001", 7]}), Strict::Unread),
            (json!({"aliases": {}}), Strict::Unread),
            // 칸이 없거나 null이거나 글자의 배열이면 읽은 것이다.
            (json!({}), Strict::Read(vec![group.clone()])),
            (json!({"aliases": null}), Strict::Read(vec![group.clone()])),
            (json!({"aliases": []}), Strict::Read(vec![group])),
            (
                json!({"aliases": ["CVE-2099-0001"]}),
                Strict::Read(vec![named]),
            ),
        ] {
            let detail = strict_detail("GHSA-demo-0001", "HIGH", "3.1.1", M1, more.clone());
            assert_eq!(strict_with_detail(&detail).0, [answer], "{more}");
        }
    }

    // 인증 머리는 어디에도 실리지 않고, 알리기 쪽의 번호 캐시는 읽지도 쓰지도 않는다.
    #[test]
    fn strict_sends_no_login_and_keeps_away_from_the_notice_cache() {
        let mut server = mockito::Server::new();
        let batch = server
            .mock("POST", "/v1/querybatch")
            .match_header("authorization", Matcher::Missing)
            .with_body(strict_batch(&[&[("GHSA-demo-0001", M1)]]))
            .expect(1)
            .create();
        let detail = server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .match_header("authorization", Matcher::Missing)
            .with_body(strict_detail(
                "GHSA-demo-0001",
                "HIGH",
                "3.1.1",
                M1,
                json!({}),
            ))
            .expect(1)
            .create();
        let fx = fixture(&server, t0());
        let http = Http::with_token_at(token::demo_token("demo-token-1"), &server.url()).unwrap();
        let key = "osv/q/npm/demo-tool@3.1.0";
        fx.cache.put(key, "[]").unwrap();
        let mut net = Net::new(&http, &fx.cache, &fx.sources, false, t0());
        assert_eq!(
            ask_strict(&mut net, &[tool("3.1.0")]),
            [Strict::Read(vec![demo_group(
                "GHSA-demo-0001",
                VulnSeverity::High,
                Some("3.1.1")
            )])]
        );
        batch.assert();
        detail.assert();
        assert_eq!(fx.cache.get_any_age(key).as_deref(), Some("[]"));
        assert!(net.osv_modified.is_empty());
    }

    #[test]
    fn no_keys_ask_nothing_and_many_keys_are_asked_in_chunks() {
        let mut server = mockito::Server::new();
        let idle = server.mock("POST", "/v1/querybatch").expect(0).create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        assert_eq!(ask_strict(&mut net, &[]), []);
        idle.assert();

        let mut server = mockito::Server::new();
        let batch = server
            .mock("POST", "/v1/querybatch")
            .with_body_from_request(|request| {
                let body: serde_json::Value =
                    serde_json::from_slice(request.body().unwrap()).unwrap();
                match body["queries"].as_array().unwrap().len() {
                    500 => json!({"results": vec![json!({}); 500]})
                        .to_string()
                        .into_bytes(),
                    _ => b"oops".to_vec(),
                }
            })
            .expect(2)
            .create();
        let fx = fixture(&server, t0());
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let keys: Vec<PackageKey> = (0..=500).map(|i| tool(&format!("3.0.{i}"))).collect();
        let answers = ask_strict(&mut net, &keys);
        batch.assert();
        let mut expected = vec![Strict::Read(vec![]); 500];
        expected.push(Strict::Unread);
        assert_eq!(answers, expected);
    }

    // 알리기 쪽이 쓰는 캐시는 엄격한 조회 때문에 한 글자도 달라지지 않는다: 돌린 앞뒤로 캐시 폴더의 파일과 그 글이 같다.
    #[test]
    fn the_strict_lookups_leave_the_cache_folder_as_it_was() {
        let mut server = mockito::Server::new();
        let fx = fixture(&server, t0());
        let sources = Sources {
            kev: format!("{}/kev.json", server.url()),
            ..fx.sources.clone()
        };
        fx.cache.put("osv/q/npm/demo-tool@3.1.0", "[]").unwrap();
        let old = strict_detail("GHSA-demo-0001", "LOW", "3.1.2", M1, json!({}));
        fx.cache.put(DETAIL_KEY, &old).unwrap();
        let old_kev = r#"{"vulnerabilities":[{"cveID":"CVE-2099-0009"}]}"#;
        fx.cache.put("kev/catalog", old_kev).unwrap();
        let before = files_of(fx._dir.path());
        assert_eq!(before.len(), 6);
        // 조회는 한 시간 뒤에 돈다. 같은 글을 다시 적어도 .at의 때가 달라져 드러난다.
        let hour = t0() + chrono::Duration::hours(1);
        let cache = cache_at(&fx, hour);

        // (가) 모두 받는다. 0001은 캐시에 있는 번호, 0002는 없는 번호다.
        server
            .mock("POST", "/v1/querybatch")
            .with_body(strict_batch(&[&[
                ("GHSA-demo-0001", M1),
                ("GHSA-demo-0002", M1),
            ]]))
            .create();
        let details = ["GHSA-demo-0001", "GHSA-demo-0002"].map(|id| {
            server
                .mock("GET", format!("/v1/vulns/{id}").as_str())
                .with_body(strict_detail(id, "HIGH", "3.1.1", M1, json!({})))
                .expect(1)
                .create()
        });
        let kev = server
            .mock("GET", "/kev.json")
            .with_body(r#"{"vulnerabilities":[{"cveID":"CVE-2099-0001"}]}"#)
            .expect(1)
            .create();
        let mut net = Net::new(&fx.http, &cache, &sources, false, hour);
        let group = |id| demo_group(id, VulnSeverity::High, Some("3.1.1"));
        assert_eq!(
            ask_strict(&mut net, &[tool("3.1.0")]),
            [Strict::Read(vec![
                group("GHSA-demo-0001"),
                group("GHSA-demo-0002")
            ])]
        );
        assert_eq!(
            kev_strict(&mut net),
            Some(HashSet::from(["CVE-2099-0001".to_string()]))
        );
        assert_eq!(files_of(fx._dir.path()), before);
        for mock in details.iter().chain([&kev]) {
            mock.assert();
            mock.remove();
        }

        // (나) 받지 못한다. 깨진 본문은 캐시에 있는 번호에 준다(그 열쇠를 지우는 구현이 드러난다).
        let broken = server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .with_body("[]")
            .expect(1)
            .create();
        let failed = server
            .mock("GET", "/v1/vulns/GHSA-demo-0002")
            .with_status(500)
            .expect(1)
            .create();
        let odd_kev = server
            .mock("GET", "/kev.json")
            .with_body("oops")
            .expect(1)
            .create();
        let mut net = Net::new(&fx.http, &cache, &sources, false, hour);
        assert_eq!(ask_strict(&mut net, &[tool("3.1.0")]), [Strict::Unread]);
        assert_eq!(kev_strict(&mut net), None);
        assert_eq!(files_of(fx._dir.path()), before);
        for mock in [broken, failed, odd_kev] {
            mock.assert();
        }
    }
}
