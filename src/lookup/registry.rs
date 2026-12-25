// 공개 레지스트리(npm·PyPI·Packagist·GitHub 릴리스)에서 최신 정식 버전을 읽습니다.
// 보내는 것은 공개 패키지 이름뿐이며, 비공개 패키지 이름은 부르는 쪽이 걸러서 넘기지 않습니다.
// 레지스트리가 404로 답하면 "그 레지스트리에 없는 패키지"라는 뜻이라 실패로 남기지 않고 None입니다.
// GitHub 토큰은 프로그램의 릴리스 물음에만 붙을 수 있습니다(release_login). 스킬의 트리와 다른 레지스트리에는 붙이지 않습니다.

use anyhow::{Context, bail};
use serde_json::Value;

use crate::collect::lockfile::Ecosystem;
use crate::config::is_github_repo;
use crate::lookup::{GITHUB, NPM, PACKAGIST, PARSE_FAILED, PYPI};
use crate::net::http::{Login, NetError};
use crate::net::{DAY, Net, QuietGet};
use crate::versions::{is_prerelease, version_parts};

pub fn npm_latest(net: &mut Net, name: &str) -> Option<String> {
    let url = npm_latest_url(net, name);
    lookup(net, Login::Never, NPM, name, &url, parse_npm)
}

pub fn pypi_latest(net: &mut Net, name: &str) -> Option<String> {
    let url = format!("{}/pypi/{name}/json", net.sources.pypi);
    lookup(net, Login::Never, PYPI, name, &url, parse_pypi)
}

pub fn packagist_latest(net: &mut Net, name: &str) -> Option<String> {
    let url = format!("{}/p2/{name}.json", net.sources.packagist);
    lookup(net, Login::Never, PACKAGIST, name, &url, parse_packagist)
}

// repo는 `owner/name`입니다. releases/latest는 사전 출시를 이미 빼 줍니다.
pub fn github_latest_release(net: &mut Net, repo: &str) -> Option<String> {
    let url = github_release_url(net, repo);
    lookup(net, release_login(repo), GITHUB, repo, &url, parse_github)
}

// 최신 버전을 한 번 다시 물은 결과입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refetch {
    // 버전을 읽었습니다. 값은 읽은 버전입니다. 캐시를 받은 답으로 바꾸고, 쓰지 못하면 경고만 남깁니다.
    Read(String),
    // 물었지만 버전을 읽지 못했습니다(요청 실패, 시간 초과, 404, 읽을 수 없는 답, 정식 버전이 없는 답).
    // 캐시와 조회 기록은 그대로입니다. 다만 토큰을 실은 물음이 응답을 받으면 github-token의 기록은 남습니다.
    Failed,
    // 묻지 않았습니다. 안전하지 않은 이름이거나, Net::get_quiet_with가 묻지 않는 때입니다.
    NotAsked,
}

// npm_latest와 같은 곳(같은 주소, 같은 캐시 키)을 24시간 안의 캐시가 있어도 한 번 다시 묻습니다.
// 캐시가 낡았다고 볼 까닭이 있을 때 씁니다. 처음 묻는 길과 달리 받은 답에서 버전을 읽은 뒤에만 캐시를 바꿉니다. (refetch)
pub fn npm_latest_refetch(net: &mut Net, name: &str) -> Refetch {
    let url = npm_latest_url(net, name);
    refetch(net, Login::Never, NPM, name, &url, parse_npm)
}

// github_latest_release와 같은 곳을 한 번 다시 묻습니다. 규칙은 npm_latest_refetch와 같습니다.
pub fn github_latest_release_refetch(net: &mut Net, repo: &str) -> Refetch {
    let url = github_release_url(net, repo);
    refetch(net, release_login(repo), GITHUB, repo, &url, parse_github)
}

// npm 패키지의 latest 꼬리표를 묻는 주소입니다. 처음 묻는 함수와 다시 묻는 함수가 함께 씁니다.
fn npm_latest_url(net: &Net, name: &str) -> String {
    // 범위 이름(@scope/name)은 범위와 이름 사이의 `/`만 %2F로 바꿔 보냅니다.
    let path = name.replacen('/', "%2F", 1);
    format!("{}/{path}/latest", net.sources.npm)
}

// 저장소의 최신 릴리스를 묻는 주소입니다. 처음 묻는 함수와 다시 묻는 함수가 함께 씁니다.
fn github_release_url(net: &Net, repo: &str) -> String {
    format!("{}/repos/{repo}/releases/latest", net.sources.github_api)
}

// 프로그램의 릴리스 물음(최신 릴리스, 그 다시 묻기, 나온 날의 목록)에 GitHub 토큰을 붙여도 되는지입니다. 토막이 "."이나 ".."면 주소를 풀 때 다른 경로가 되므로 붙이지 않습니다. 물을지 말지는 여기서 정하지 않습니다.
pub fn release_login(repo: &str) -> Login {
    let dotted = repo.split('/').any(|part| matches!(part, "." | ".."));
    if is_github_repo(repo) && !dotted {
        Login::Allowed
    } else {
        Login::Never
    }
}

// repo는 `owner/name`, folder는 저장소 안의 폴더 경로("": 저장소 뿌리)입니다. 그 폴더의 지금 트리 해시를 돌려줍니다.
// 주소로 나가는 것은 repo뿐이고 폴더 경로는 받은 응답과 여기서만 견줍니다. 폴더가 응답에 없으면(없어졌거나 응답이 잘렸음) None입니다.
// 캐시 키는 `github/trees/{repo}`입니다. 같은 저장소의 스킬은 한 번만 묻습니다.
pub fn github_folder_sha(net: &mut Net, repo: &str, folder: &str) -> Option<String> {
    if !is_github_repo(repo) || !is_safe_name(repo) {
        return None;
    }
    let url = tree_url(net, repo);
    let name = format!("trees/{repo}");
    let parse = |body: &str, _: &str| parse_github_tree(body, folder);
    lookup(net, Login::Never, GITHUB, &name, &url, parse)
}

// 트리를 다시 물은 결과입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderRefresh {
    // 트리를 읽었습니다. 읽은 트리에 있는 폴더의 해시이고, 그 트리에 폴더가 없으면 None입니다. 캐시는 읽은 트리로 바뀌었습니다.
    Answered(Option<String>),
    // 저장소가 404로 답했습니다(없어졌거나 비공개). 읽은 트리가 없고, 캐시의 트리는 그대로 있습니다.
    NotFound,
    // 답을 받지 못했습니다(실패·시간 초과·시한·읽을 수 없는 답). 캐시의 트리는 그대로 있습니다.
    NotHad,
}

// github_folder_sha와 같은 것을 24시간 안의 캐시가 있어도 다시 묻습니다. 캐시가 낡았다고 볼 까닭이 있을 때 씁니다.
// 읽을 수 있는 트리를 받았을 때만 캐시를 그 트리로 바꿉니다. 404는 "답을 받았는데 없다"라서 조회 실패가 아니고,
// 캐시도 건드리지 않습니다. 부르는 쪽이 "트리를 읽었는데 그 폴더가 없다"와 가릴 수 있게 NotFound로 따로 돌려줍니다.
// 실패하거나 읽을 수 없는 답이면 캐시를 그대로 두고 NotHad입니다.
// (읽을 수 없는 답은 지금처럼 조회 실패로 남기고 경고합니다)
pub fn github_folder_sha_refresh(net: &mut Net, repo: &str, folder: &str) -> FolderRefresh {
    if !is_github_repo(repo) || !is_safe_name(repo) {
        return FolderRefresh::NotHad;
    }
    let url = tree_url(net, repo);
    let key = format!("{GITHUB}/trees/{repo}");
    match net.get_result(GITHUB, &url) {
        Ok(body) => match parse_github_tree(&body, folder) {
            Ok(sha) => {
                if let Err(e) = net.cache.put(&key, &body) {
                    net.warn(format!("경고: 캐시를 쓰지 못했습니다: {e:#}"));
                }
                FolderRefresh::Answered(sha)
            }
            Err(e) => {
                net.warn(format!("경고: {GITHUB}: {e:#}"));
                net.record_failure(GITHUB, PARSE_FAILED.to_string());
                FolderRefresh::NotHad
            }
        },
        Err(NetError::NotFound) => FolderRefresh::NotFound,
        Err(_) => FolderRefresh::NotHad,
    }
}

// 저장소 전체 트리를 묻는 주소입니다. 주소로 나가는 것은 저장소 이름뿐입니다.
fn tree_url(net: &Net, repo: &str) -> String {
    format!(
        "{}/repos/{repo}/git/trees/HEAD?recursive=1",
        net.sources.github_api
    )
}

// 그 저장소의 트리가 24시간 안의 캐시에 있는지입니다. 있으면 github_folder_sha는 묻지 않고 캐시로 답합니다.
pub fn github_tree_cached(net: &Net, repo: &str) -> bool {
    net.cache
        .get(&format!("{GITHUB}/trees/{repo}"), DAY)
        .is_some()
}

// 프레임워크의 생태계마다 최신 버전을 묻는 레지스트리의 출처 이름입니다. 묻지 않는 생태계는 None입니다.
pub fn registry_source(ecosystem: Ecosystem) -> Option<&'static str> {
    match ecosystem {
        Ecosystem::Npm => Some(NPM),
        Ecosystem::PyPI => Some(PYPI),
        Ecosystem::Packagist => Some(PACKAGIST),
        Ecosystem::Go | Ecosystem::CratesIo => None,
    }
}

// 캐시 키는 `{출처}/{이름}`입니다. 처음 묻는 흐름(lookup)과 다시 묻는 흐름(refetch)이 함께 써서, 같은 곳은 키가 같습니다.
fn cache_key(source: &str, name: &str) -> String {
    format!("{source}/{name}")
}

// 네 조회가 함께 쓰는 흐름입니다. 캐시 키는 cache_key가 만듭니다.
// login은 이 물음에 GitHub 토큰을 붙여도 되는지입니다. 부르는 함수가 정합니다.
// parse는 본문을 읽는 함수나 클로저입니다. (impl Fn(..) -> ..: 부를 수 있는 값을 받는 타입입니다)
// parse 결과: Err는 읽을 수 없는 응답, Ok(None)은 읽었지만 정식 버전이 없음입니다.
fn lookup(
    net: &mut Net,
    login: Login,
    source: &str,
    name: &str,
    url: &str,
    parse: impl Fn(&str, &str) -> anyhow::Result<Option<String>>,
) -> Option<String> {
    // 주소 경로나 질의를 바꿀 수 있는 이름은 보내지 않습니다.
    if !is_safe_name(name) {
        return None;
    }
    let key = cache_key(source, name);
    // 404면 None입니다. 그 레지스트리에 없는 패키지(예: 비공개)라는 뜻이라 실패로 남기지 않습니다.
    let body = net.fetch_with(login, source, &key, url)?;
    match parse(&body, name) {
        Ok(version) => version,
        Err(e) => {
            net.warn(format!("경고: {source}: {e:#}"));
            // HTTP는 성공했지만 읽지 못했으니 조회 실패로 남기고, 읽을 수 없는 내용은 캐시에서 지웁니다.
            net.record_failure(source, PARSE_FAILED.to_string());
            net.cache.remove(&key);
            None
        }
    }
}

// 두 다시 묻기가 함께 쓰는 흐름입니다. 캐시 키와 parse는 lookup이 쓰는 것과 같습니다.
// 요청은 조용히 한 번 보냅니다(Net::get_quiet_with). 받은 본문에서 버전을 읽었을 때만(Ok(Some)) 캐시를 그 본문으로 바꾸고
// 그 출처에 네트워크 성공을 적습니다. 버전을 읽지 못한 답(Err, Ok(None))에는 lookup과 달리 아무것도 하지 않습니다.
// 경고도 실패 기록도 남기지 않고 캐시도 지우지 않습니다. 다만 토큰을 실은 물음이 응답을 받으면 github-token의 기록은 남고(Net::get_quiet_with), 그것이 거절이면 점검이 경고와 조회 실패로 알립니다.
fn refetch(
    net: &mut Net,
    login: Login,
    source: &str,
    name: &str,
    url: &str,
    parse: impl Fn(&str, &str) -> anyhow::Result<Option<String>>,
) -> Refetch {
    // 주소 경로나 질의를 바꿀 수 있는 이름은 보내지 않습니다.
    if !is_safe_name(name) {
        return Refetch::NotAsked;
    }
    let key = cache_key(source, name);
    let body = match net.get_quiet_with(login, source, &key, url) {
        QuietGet::Body(body) => body,
        QuietGet::Failed => return Refetch::Failed,
        QuietGet::NotAsked => return Refetch::NotAsked,
    };
    let Ok(Some(version)) = parse(&body, name) else {
        return Refetch::Failed;
    };
    if let Err(e) = net.cache.put(&key, &body) {
        net.warn(format!("경고: 캐시를 쓰지 못했습니다: {e:#}"));
    }
    net.record_network(source);
    Refetch::Read(version)
}

// 영문·숫자와 `.` `_` `-` `@` `/`만 쓰고 `..`가 없는 이름만 받습니다.
fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@' | '/'))
}

fn parse_json(body: &str) -> anyhow::Result<Value> {
    serde_json::from_str(body).context("응답이 JSON이 아닙니다")
}

// 버전 글자를 꺼냅니다. 읽을 수 없는 모양이면 Err, 사전 출시면 Ok(None)입니다.
fn stable_version(raw: Option<&str>) -> anyhow::Result<Option<String>> {
    let raw = raw.context("버전이 없습니다")?;
    if version_parts(raw).is_none() {
        bail!("버전을 읽을 수 없습니다");
    }
    if is_prerelease(raw) {
        return Ok(None);
    }
    Ok(Some(raw.to_string()))
}

fn parse_npm(body: &str, _name: &str) -> anyhow::Result<Option<String>> {
    let value = parse_json(body)?;
    stable_version(value["version"].as_str())
}

fn parse_pypi(body: &str, _name: &str) -> anyhow::Result<Option<String>> {
    let value = parse_json(body)?;
    stable_version(value["info"]["version"].as_str())
}

// 최신순으로 나열된 버전 중 dev도 사전 출시도 아닌 첫 버전을 고릅니다. 앞의 `v`는 뗍니다.
fn parse_packagist(body: &str, name: &str) -> anyhow::Result<Option<String>> {
    let value = parse_json(body)?;
    let entries = value["packages"][name]
        .as_array()
        .context("패키지 목록이 없습니다")?;
    for entry in entries {
        let Some(version) = entry["version"].as_str() else {
            continue;
        };
        let normalized = entry["version_normalized"].as_str().unwrap_or("");
        let is_dev = version.starts_with("dev-") || normalized.ends_with("-dev");
        if is_dev || is_prerelease(version) || version_parts(version).is_none() {
            continue;
        }
        return Ok(Some(version.trim_start_matches(['v', 'V']).to_string()));
    }
    Ok(None)
}

// tag_name에서 첫 숫자부터 읽습니다. 예: `cli-v1.2.3` → `1.2.3`
// 태그에 읽을 수 있는 버전이 없으면(`nightly` 등) 최신을 모를 뿐이라 Ok(None)입니다. (조회 실패가 아니고, 답은 캐시합니다)
// tag_name이 없는 응답은 읽지 못한 응답(Err)입니다.
fn parse_github(body: &str, _name: &str) -> anyhow::Result<Option<String>> {
    let value = parse_json(body)?;
    let tag = value["tag_name"].as_str().context("tag_name이 없습니다")?;
    // find: 조건에 맞는 첫 글자의 위치(바이트)입니다. ASCII 숫자라서 그 위치에서 잘라도 안전합니다.
    let Some(start) = tag.find(|c: char| c.is_ascii_digit()) else {
        return Ok(None);
    };
    let rest = &tag[start..];
    let Some(parts) = version_parts(rest) else {
        return Ok(None);
    };
    if is_prerelease(rest) {
        return Ok(None);
    }
    let joined: Vec<String> = parts.iter().map(u64::to_string).collect();
    Ok(Some(joined.join(".")))
}

// 트리 응답에서 폴더의 sha를 꺼냅니다. 읽을 수 없는 모양이면 Err, 폴더가 없거나 같은 경로가 트리가 아니면 Ok(None)입니다.
// folder가 빈 글이면 저장소 뿌리라서 응답 맨 위의 sha입니다.
fn parse_github_tree(body: &str, folder: &str) -> anyhow::Result<Option<String>> {
    let value = parse_json(body)?;
    let entries = value["tree"].as_array().context("tree가 없습니다")?;
    let sha = if folder.is_empty() {
        value["sha"].as_str()
    } else {
        entries
            .iter()
            .find(|entry| entry["path"].as_str() == Some(folder) && entry["type"] == "tree")
            .and_then(|entry| entry["sha"].as_str())
    };
    Ok(sha.filter(|sha| is_sha1(sha)).map(str::to_string))
}

// git 개체 해시(16진수 40자)인지 봅니다.
pub fn is_sha1(text: &str) -> bool {
    text.len() == 40 && text.chars().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Sources;
    use crate::lookup::GITHUB_TOKEN;
    use crate::net::cache::Cache;
    use crate::net::http::Http;
    use crate::net::token::demo_token;
    use chrono::{TimeZone, Utc};
    use mockito::Matcher;

    fn now() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    // 가짜 서버 주소를 모든 출처에 넣은 설정입니다.
    fn sources(url: &str) -> Sources {
        Sources {
            npm: url.to_string(),
            pypi: url.to_string(),
            packagist: url.to_string(),
            github_api: url.to_string(),
            ..Sources::default()
        }
    }

    #[test]
    fn npm_scoped_name_is_encoded_and_prerelease_skipped() {
        let mut server = mockito::Server::new();
        // 범위 이름의 `/`만 %2F로 바뀐 경로여야 맞습니다.
        let scoped = server
            .mock("GET", "/@anthropic-ai%2Fclaude-code/latest")
            .with_body(r#"{"name":"@anthropic-ai/claude-code","version":"2.1.5"}"#)
            .expect(1)
            .create();
        server
            .mock("GET", "/demo-pre/latest")
            .with_body(r#"{"version":"2.0.0-beta.1"}"#)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = Http::new().unwrap();
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());

        assert_eq!(
            npm_latest(&mut net, "@anthropic-ai/claude-code").as_deref(),
            Some("2.1.5")
        );
        scoped.assert();
        // 캐시 키는 npm/{name}입니다.
        assert!(cache.get_any_age("npm/@anthropic-ai/claude-code").is_some());
        // 사전 출시 버전은 건너뜁니다.
        assert_eq!(npm_latest(&mut net, "demo-pre"), None);
        assert_eq!(net.statuses.len(), 1);
        assert_eq!(net.statuses[0].source, "npm");
        assert!(net.statuses[0].ok);
    }

    #[test]
    fn pypi_packagist_and_github_latest() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/pypi/demo-lib/json")
            .with_body(r#"{"info":{"name":"demo-lib","version":"0.115.6"}}"#)
            .create();
        // 앞에서부터 dev 브랜치·dev 번호·사전 출시를 건너뛰고 첫 정식 버전을 고릅니다.
        server
            .mock("GET", "/p2/demo/lib.json")
            .with_body(
                r#"{"packages":{"demo/lib":[
                    {"version":"dev-main","version_normalized":"dev-main"},
                    {"version":"v2.5.x-dev","version_normalized":"2.5.9999999.9999999-dev"},
                    {"version":"v3.0.0-beta1","version_normalized":"3.0.0.0-beta1"},
                    {"version":"v2.4.1","version_normalized":"2.4.1.0"},
                    {"version":"v2.4.0","version_normalized":"2.4.0.0"}
                ]}}"#,
            )
            .create();
        server
            .mock("GET", "/repos/demo-org/demo-cli/releases/latest")
            .with_body(r#"{"tag_name":"cli-v1.2.3","prerelease":false}"#)
            .create();
        server
            .mock("GET", "/repos/demo-org/plain/releases/latest")
            .with_body(r#"{"tag_name":"1.91.0"}"#)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = Http::new().unwrap();
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());

        assert_eq!(
            pypi_latest(&mut net, "demo-lib").as_deref(),
            Some("0.115.6")
        );
        assert_eq!(
            packagist_latest(&mut net, "demo/lib").as_deref(),
            Some("2.4.1")
        );
        assert_eq!(
            github_latest_release(&mut net, "demo-org/demo-cli").as_deref(),
            Some("1.2.3")
        );
        assert_eq!(
            github_latest_release(&mut net, "demo-org/plain").as_deref(),
            Some("1.91.0")
        );
        let sources_seen: Vec<(&str, bool)> = net
            .statuses
            .iter()
            .map(|s| (s.source.as_str(), s.ok))
            .collect();
        assert_eq!(
            sources_seen,
            vec![("pypi", true), ("packagist", true), ("github", true)]
        );
        assert!(cache.get_any_age("pypi/demo-lib").is_some());
        assert!(cache.get_any_age("packagist/demo/lib").is_some());
        assert!(cache.get_any_age("github/demo-org/demo-cli").is_some());
    }

    // 릴리스 태그에 읽을 수 있는 버전이 없으면(nightly 등) 최신을 모를 뿐 조회 실패가 아닙니다. 답은 여느 때처럼 캐시합니다.
    // tag_name이 아예 없는 응답은 지금처럼 읽지 못한 응답(실패)입니다.
    #[test]
    fn a_release_tag_without_a_version_is_no_latest_and_no_failure() {
        let mut server = mockito::Server::new();
        let nightly = server
            .mock("GET", "/repos/demo-org/notag/releases/latest")
            .with_body(r#"{"tag_name":"nightly"}"#)
            .expect(1)
            .create();
        // 숫자는 있지만 버전으로 읽을 수 없는 태그(u64를 넘는 수)입니다.
        let huge = server
            .mock("GET", "/repos/demo-org/huge/releases/latest")
            .with_body(r#"{"tag_name":"r99999999999999999999999"}"#)
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = Http::new().unwrap();
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());

        assert_eq!(github_latest_release(&mut net, "demo-org/notag"), None);
        assert_eq!(github_latest_release(&mut net, "demo-org/huge"), None);
        // 두 번째 물음은 캐시에서 답합니다. (요청은 한 번)
        assert_eq!(github_latest_release(&mut net, "demo-org/notag"), None);
        nightly.assert();
        huge.assert();
        assert_eq!(net.statuses.len(), 1);
        assert_eq!(net.statuses[0].source, "github");
        assert!(net.statuses[0].ok, "{:?}", net.statuses);
        assert!(net.warnings.is_empty(), "{:?}", net.warnings);
        assert!(cache.get_any_age("github/demo-org/notag").is_some());

        server
            .mock("GET", "/repos/demo-org/untagged/releases/latest")
            .with_body(r#"{"name":"demo"}"#)
            .create();
        let mut net = Net::new(&http, &cache, &sources, false, now());
        assert_eq!(github_latest_release(&mut net, "demo-org/untagged"), None);
        assert!(!net.statuses[0].ok);
        assert_eq!(net.statuses[0].error.as_deref(), Some(PARSE_FAILED));
        assert_eq!(cache.get_any_age("github/demo-org/untagged"), None);
    }

    #[test]
    fn missing_package_is_none_without_failure_and_unreadable_is_recorded() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/@corp%2Fprivate/latest")
            .with_status(404)
            .create();
        server
            .mock("GET", "/pypi/broken/json")
            .with_body(r#"{"info":{}}"#)
            .create();
        server
            .mock("GET", "/repos/demo-org/limited/releases/latest")
            .with_status(403)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = Http::new().unwrap();
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());

        // 404: 그 레지스트리에 없는 패키지입니다. 실패로 남기지 않습니다.
        assert_eq!(npm_latest(&mut net, "@corp/private"), None);
        assert!(net.statuses[0].ok);
        // 읽을 수 없는 응답: 실패로 남기고 캐시에서 지웁니다.
        assert_eq!(pypi_latest(&mut net, "broken"), None);
        let pypi = net.statuses.iter().find(|s| s.source == "pypi").unwrap();
        assert!(!pypi.ok);
        assert_eq!(pypi.error.as_deref(), Some(PARSE_FAILED));
        assert_eq!(cache.get_any_age("pypi/broken"), None);
        // 머리 없는 403 같은 응답 오류는 Net이 이미 기록합니다.
        assert_eq!(github_latest_release(&mut net, "demo-org/limited"), None);
        let github = net.statuses.iter().find(|s| s.source == "github").unwrap();
        assert_eq!(github.error.as_deref(), Some("응답 오류 (403)"));
    }

    #[test]
    fn names_that_could_change_the_request_path_are_not_sent() {
        let mut server = mockito::Server::new();
        let any = server
            .mock("GET", mockito::Matcher::Any)
            .with_body("{}")
            .expect(0)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = Http::new().unwrap();
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());
        assert_eq!(npm_latest(&mut net, "../etc"), None);
        assert_eq!(pypi_latest(&mut net, "a?b=c"), None);
        assert_eq!(packagist_latest(&mut net, "a b/c"), None);
        assert_eq!(github_latest_release(&mut net, "x/y#z"), None);
        any.assert();
        assert!(net.statuses.is_empty());
    }

    const SHA_ROOT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA_DIR: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const SHA_FILE: &str = "cccccccccccccccccccccccccccccccccccccccc";

    fn tree_body() -> String {
        format!(
            r#"{{"sha":"{SHA_ROOT}","tree":[{{"path":"skills/demo-skill","type":"tree","sha":"{SHA_DIR}"}},
            {{"path":"skills/demo-skill/SKILL.md","type":"blob","sha":"{SHA_FILE}"}}],"truncated":false}}"#
        )
    }

    #[test]
    fn folder_sha_finds_the_tree_entry() {
        let mut server = mockito::Server::new();
        // 요청한 주소가 저장소 이름만 담은 트리 주소여야 맞습니다.
        let tree = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(tree_body())
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = Http::new().unwrap();
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());

        assert_eq!(
            github_folder_sha(&mut net, "demo/demo-skills", "skills/demo-skill").as_deref(),
            Some(SHA_DIR)
        );
        // 저장소 뿌리는 응답 맨 위의 sha이고, 없는 폴더는 None입니다. (두 번째부터는 캐시)
        assert_eq!(
            github_folder_sha(&mut net, "demo/demo-skills", "").as_deref(),
            Some(SHA_ROOT)
        );
        assert_eq!(
            github_folder_sha(&mut net, "demo/demo-skills", "skills/none"),
            None
        );
        tree.assert();
        assert!(cache.get_any_age("github/trees/demo/demo-skills").is_some());
        // 폴더를 못 찾은 것은 조회 실패가 아닙니다.
        assert_eq!(net.statuses.len(), 1);
        assert_eq!(net.statuses[0].source, "github");
        assert!(net.statuses[0].ok);
    }

    #[test]
    fn folder_sha_ignores_blobs_and_bad_shas() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(format!(
                r#"{{"sha":"zz","tree":[{{"path":"skills/file","type":"blob","sha":"{SHA_FILE}"}},
                {{"path":"skills/bad","type":"tree","sha":"xyz"}}]}}"#
            ))
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = Http::new().unwrap();
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());

        // 같은 경로의 항목이 blob이면 None입니다.
        assert_eq!(
            github_folder_sha(&mut net, "demo/demo-skills", "skills/file"),
            None
        );
        // sha가 16진수 40자가 아니면 None입니다. 뿌리의 sha도 같습니다.
        assert_eq!(
            github_folder_sha(&mut net, "demo/demo-skills", "skills/bad"),
            None
        );
        assert_eq!(github_folder_sha(&mut net, "demo/demo-skills", ""), None);
    }

    #[test]
    fn folder_sha_refuses_unsafe_repo_names() {
        let mut server = mockito::Server::new();
        let any = server
            .mock("GET", mockito::Matcher::Any)
            .with_body("{}")
            .expect(0)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = Http::new().unwrap();
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());

        for repo in ["demo/../x", "demo", "a/b/c", "../x", "demo/x?y=1", ""] {
            assert_eq!(
                github_folder_sha(&mut net, repo, "skills/a"),
                None,
                "{repo}"
            );
        }
        any.assert();
        assert!(net.statuses.is_empty());
    }

    #[test]
    fn folder_sha_unreadable_body_is_a_lookup_failure() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body("nope")
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = Http::new().unwrap();
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());

        assert_eq!(
            github_folder_sha(&mut net, "demo/demo-skills", "skills/demo-skill"),
            None
        );
        let github = net.statuses.iter().find(|s| s.source == "github").unwrap();
        assert!(!github.ok);
        assert_eq!(github.error.as_deref(), Some(PARSE_FAILED));
        // 읽을 수 없는 내용은 캐시에서 지웁니다.
        assert_eq!(cache.get_any_age("github/trees/demo/demo-skills"), None);
    }

    // 다시 묻기는 "저장소가 404로 답했다"와 "트리를 읽었는데 그 폴더가 없다"를 가려서 돌려줍니다.
    // 404는 캐시의 트리를 그대로 두고 조회 실패로 남기지 않습니다. 읽은 트리는 캐시가 됩니다.
    #[test]
    fn folder_sha_refresh_tells_not_found_from_a_tree_without_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let key = "github/trees/demo/demo-skills";
        cache.put(key, &tree_body()).unwrap();
        let http = Http::new().unwrap();

        let mut server = mockito::Server::new();
        let gone = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_status(404)
            .expect(1)
            .create();
        let at_gone = sources(&server.url());
        let mut net = Net::new(&http, &cache, &at_gone, false, now());
        assert_eq!(
            github_folder_sha_refresh(&mut net, "demo/demo-skills", "skills/demo-skill"),
            FolderRefresh::NotFound
        );
        gone.assert();
        assert_eq!(cache.get_any_age(key), Some(tree_body()));
        assert_eq!(net.statuses.len(), 1);
        assert!(net.statuses[0].ok, "{:?}", net.statuses);
        assert!(net.warnings.is_empty(), "{:?}", net.warnings);

        let mut server = mockito::Server::new();
        let fresh = format!(r#"{{"sha":"{SHA_ROOT}","tree":[]}}"#);
        let emptied = server
            .mock("GET", "/repos/demo/demo-skills/git/trees/HEAD")
            .match_query("recursive=1")
            .with_body(&fresh)
            .expect(1)
            .create();
        let at_emptied = sources(&server.url());
        let mut net = Net::new(&http, &cache, &at_emptied, false, now());
        assert_eq!(
            github_folder_sha_refresh(&mut net, "demo/demo-skills", "skills/demo-skill"),
            FolderRefresh::Answered(None)
        );
        emptied.assert();
        assert_eq!(cache.get_any_age(key), Some(fresh));
    }

    #[test]
    fn a_refetch_replaces_the_cache_only_after_a_version_is_read() {
        let mut server = mockito::Server::new();
        let npm_again = server
            .mock("GET", "/demo-cli/latest")
            .with_body(r#"{"version":"1.0.2"}"#)
            .expect(1)
            .create();
        let github_again = server
            .mock("GET", "/repos/demo/tool/releases/latest")
            .with_body(r#"{"tag_name":"v1.0.2"}"#)
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        cache.put("npm/demo-cli", r#"{"version":"1.0.0"}"#).unwrap();
        cache
            .put("github/demo/tool", r#"{"tag_name":"v1.0.0"}"#)
            .unwrap();
        let http = Http::new().unwrap();
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());
        // 처음에는 읽어 둔 값으로 답합니다(요청 없음).
        assert_eq!(npm_latest(&mut net, "demo-cli").as_deref(), Some("1.0.0"));
        assert_eq!(
            github_latest_release(&mut net, "demo/tool").as_deref(),
            Some("1.0.0")
        );
        assert!(
            net.statuses.iter().all(|s| s.ok && s.cached),
            "{:?}",
            net.statuses
        );

        assert_eq!(
            npm_latest_refetch(&mut net, "demo-cli"),
            Refetch::Read("1.0.2".to_string())
        );
        assert_eq!(npm_latest(&mut net, "demo-cli").as_deref(), Some("1.0.2")); // 읽어 둔 값이 바뀜
        assert_eq!(npm_latest_refetch(&mut net, "demo-cli"), Refetch::NotAsked); // 한 번만
        npm_again.assert();

        assert_eq!(
            github_latest_release_refetch(&mut net, "demo/tool"),
            Refetch::Read("1.0.2".to_string())
        );
        assert_eq!(
            github_latest_release(&mut net, "demo/tool").as_deref(),
            Some("1.0.2")
        );
        assert_eq!(
            github_latest_release_refetch(&mut net, "demo/tool"),
            Refetch::NotAsked
        );
        github_again.assert();
        // 버전을 읽은 다시 묻기는 그 출처의 기록을 네트워크 성공으로 바꿉니다.
        assert_eq!(net.statuses.len(), 2);
        assert!(
            net.statuses.iter().all(|s| s.ok && !s.cached),
            "{:?}",
            net.statuses
        );
    }

    #[test]
    fn a_refetch_that_reads_no_version_changes_nothing() {
        let answers = [
            (500, ""),
            (404, ""),
            (200, "demo"),                          // JSON이 아님
            (200, r#"{"version":"1.0.3-beta.1"}"#), // 정식 버전이 없음
            (200, r#"{"name":"demo-cli"}"#),        // 버전이 없음
        ];
        for (status, body) in answers {
            let mut server = mockito::Server::new();
            let again = server
                .mock("GET", "/demo-cli/latest")
                .with_status(status)
                .with_body(body)
                .expect(1)
                .create();
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), now());
            cache.put("npm/demo-cli", r#"{"version":"1.0.0"}"#).unwrap();
            let http = Http::new().unwrap();
            let sources = sources(&server.url());
            let mut net = Net::new(&http, &cache, &sources, false, now());
            assert_eq!(npm_latest(&mut net, "demo-cli").as_deref(), Some("1.0.0"));
            let before = net.statuses.clone();
            assert_eq!(
                npm_latest_refetch(&mut net, "demo-cli"),
                Refetch::Failed,
                "{status} {body}"
            );
            again.assert();
            assert_eq!(net.statuses, before, "{status} {body}");
            assert!(net.warnings.is_empty(), "{status} {body}");
            // 읽어 둔 값 그대로입니다.
            assert_eq!(
                npm_latest(&mut net, "demo-cli").as_deref(),
                Some("1.0.0"),
                "{status} {body}"
            );
        }
        // 안전하지 않은 이름은 묻지 않습니다.
        let mut server = mockito::Server::new();
        let any = server.mock("GET", mockito::Matcher::Any).expect(0).create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = Http::new().unwrap();
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());
        assert_eq!(
            npm_latest_refetch(&mut net, "demo/../cli"),
            Refetch::NotAsked
        );
        any.assert();
    }

    // 토큰을 붙여도 되는 이름은 `owner/name` 꼴이고 두 토막이 `.`이나 `..`가 아닌 것뿐입니다.
    #[test]
    fn release_login_allows_only_names_that_stay_in_their_path() {
        for repo in [
            "demo/demo-cli",
            "demo-org/demo.tool",
            "demo/.demo-tool",
            "demo/demo..tool",
        ] {
            assert_eq!(release_login(repo), Login::Allowed, "{repo}");
        }
        for repo in [
            "demo/..",
            "demo/.",
            "../demo",
            "./demo",
            "../..",
            "",
            "demo",
            "demo/",
            "demo/demo-a/demo-b",
            "demo/%2e%2e",
            "demo/demo-cli?x=1",
        ] {
            assert_eq!(release_login(repo), Login::Never, "{repo}");
        }
    }

    // 토큰을 실은 클라이언트입니다. 허용 주소는 이 모의 서버입니다.
    fn http_with_token(origin: &str) -> Http {
        Http::with_token_at(demo_token("demo-token-1"), origin).unwrap()
    }

    // Authorization 머리가 header에 맞는 요청에만 답합니다. 맞는 자리가 없는 요청은 501입니다.
    fn answer(
        server: &mut mockito::ServerGuard,
        header: Matcher,
        path: &str,
        body: &str,
        hits: usize,
    ) -> mockito::Mock {
        server
            .mock("GET", path)
            .match_header("authorization", header)
            .with_body(body)
            .expect(hits)
            .create()
    }

    #[test]
    fn the_release_questions_carry_the_token_and_the_others_do_not() {
        let mut server = mockito::Server::new();
        let bearer = || Matcher::Exact("Bearer demo-token-1".into());
        let tree = "/repos/demo/demo-skills/git/trees/HEAD?recursive=1";
        let packagist = r#"{"packages":{"demo/lib":[{"version":"1.0.3"}]}}"#;
        let mocks = [
            answer(
                &mut server,
                Matcher::Missing,
                "/demo-pkg/latest",
                r#"{"version":"1.0.0"}"#,
                1,
            ),
            answer(
                &mut server,
                Matcher::Missing,
                "/demo-more/latest",
                r#"{"version":"1.0.1"}"#,
                1,
            ),
            answer(
                &mut server,
                Matcher::Missing,
                "/pypi/demo-lib/json",
                r#"{"info":{"version":"1.0.2"}}"#,
                1,
            ),
            answer(
                &mut server,
                Matcher::Missing,
                "/p2/demo/lib.json",
                packagist,
                1,
            ),
            answer(&mut server, Matcher::Missing, tree, &tree_body(), 2), // 처음 묻기와 다시 묻기
            answer(
                &mut server,
                bearer(),
                "/repos/demo/demo-cli/releases/latest",
                r#"{"tag_name":"v2.0.0"}"#,
                1,
            ),
            answer(
                &mut server,
                bearer(),
                "/repos/demo/demo-tool/releases/latest",
                r#"{"tag_name":"v2.0.1"}"#,
                1,
            ),
        ];
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = http_with_token(&server.url());
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());

        assert_eq!(npm_latest(&mut net, "demo-pkg").as_deref(), Some("1.0.0"));
        assert_eq!(
            npm_latest_refetch(&mut net, "demo-more"),
            Refetch::Read("1.0.1".into())
        );
        assert_eq!(pypi_latest(&mut net, "demo-lib").as_deref(), Some("1.0.2"));
        assert_eq!(
            packagist_latest(&mut net, "demo/lib").as_deref(),
            Some("1.0.3")
        );
        let (repo, folder) = ("demo/demo-skills", "skills/demo-skill");
        assert_eq!(
            github_folder_sha(&mut net, repo, folder).as_deref(),
            Some(SHA_DIR)
        );
        let again = github_folder_sha_refresh(&mut net, repo, folder);
        assert_eq!(again, FolderRefresh::Answered(Some(SHA_DIR.into())));
        // 여기까지는 토큰을 실은 요청이 없어 github-token의 기록도 없습니다.
        assert!(
            net.statuses.iter().all(|s| s.source != GITHUB_TOKEN),
            "{:?}",
            net.statuses
        );

        assert_eq!(
            github_latest_release(&mut net, "demo/demo-cli").as_deref(),
            Some("2.0.0")
        );
        assert_eq!(
            github_latest_release_refetch(&mut net, "demo/demo-tool"),
            Refetch::Read("2.0.1".into())
        );
        assert!(
            net.statuses.iter().any(|s| s.source == GITHUB_TOKEN),
            "{:?}",
            net.statuses
        );
        assert!(net.statuses.iter().all(|s| s.ok), "{:?}", net.statuses);
        for mock in &mocks {
            mock.assert();
        }
    }

    #[test]
    fn a_dotted_repo_name_never_carries_the_token() {
        let mut server = mockito::Server::new();
        // `demo/.`과 `./demo`는 지금처럼 묻습니다. 주소를 풀면 `.` 토막이 없어져 둘 다 이 경로가 됩니다.
        let dot = answer(
            &mut server,
            Matcher::Missing,
            "/repos/demo/releases/latest",
            r#"{"tag_name":"v1.0.0"}"#,
            2,
        );
        // `demo/..`는 is_safe_name이 막아 묻지 않습니다. 물었다면 이 경로입니다.
        let up = server
            .mock("GET", "/repos/releases/latest")
            .expect(0)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = http_with_token(&server.url());
        let sources = sources(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, now());

        assert_eq!(
            github_latest_release(&mut net, "demo/.").as_deref(),
            Some("1.0.0")
        );
        assert_eq!(
            github_latest_release_refetch(&mut net, "./demo"),
            Refetch::Read("1.0.0".into())
        );
        assert_eq!(github_latest_release(&mut net, "demo/.."), None);
        assert_eq!(
            github_latest_release_refetch(&mut net, "demo/.."),
            Refetch::NotAsked
        );
        dot.assert();
        up.assert();
        assert!(
            net.statuses.iter().all(|s| s.source != GITHUB_TOKEN),
            "{:?}",
            net.statuses
        );
    }
}
