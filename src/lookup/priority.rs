// 취약점 우선순위 자료입니다. CISA KEV(실제 악용 목록)와 FIRST EPSS(악용 확률)를 읽습니다.
// 보내는 것은 CVE 번호뿐입니다.

use std::collections::{HashMap, HashSet};

use crate::lookup::{EPSS, KEV, PARSE_FAILED};
use crate::net::{DAY, Net};

// EPSS가 이 값 이상이면 급한 취약점으로 봅니다.
pub const EPSS_URGENT: f64 = 0.5;

// EPSS는 한 번에 CVE를 100개까지만 묻습니다.
const EPSS_BATCH_SIZE: usize = 100;

// KEV 목록에 있는 CVE 번호 집합입니다. 조회나 해석에 실패하면 빈 집합입니다.
pub fn fetch_kev(net: &mut Net) -> HashSet<String> {
    let url = net.sources.kev.clone();
    // 목록 주소는 늘 있어야 하므로 404도 조회 실패입니다.
    let Some(body) = net.fetch_required(KEV, "kev/catalog", &url) else {
        return HashSet::new();
    };
    match parse_kev(&body) {
        Some(set) => set,
        None => {
            // HTTP는 성공했지만 읽지 못했으니 실패로 남기고, 읽을 수 없는 내용은 캐시에서 지웁니다.
            net.record_failure(KEV, PARSE_FAILED.to_string());
            net.cache.remove("kev/catalog");
            HashSet::new()
        }
    }
}

// 이번 실행에서 망으로 받은 KEV 목록입니다. 받지 못했거나 풀지 못했거나 번호를 읽지 못한 항목이 하나라도 있으면
// 빈 집합이나 일부가 아니라 None입니다. (parse_kev는 그런 항목을 말없이 뺍니다)
// 조회 캐시는 24시간 안의 것도 읽지 않고, 쓰지도 지우지도 않습니다. 인증을 붙이지 않습니다.
pub fn kev_strict(net: &mut Net) -> Option<HashSet<String>> {
    let body = net.fetch_fresh(KEV, "kev/catalog", &net.sources.kev)?;
    if !every_entry_has_an_id(&body) {
        return None;
    }
    // 기본 주소의 목록이 비는 일은 없으므로 빈 목록도 읽지 못한 것입니다.
    parse_kev(&body).filter(|cves| !cves.is_empty())
}

// 목록의 모든 항목에 글자로 된 cveID가 있는지 봅니다.
fn every_entry_has_an_id(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body).is_ok_and(|value| {
        value["vulnerabilities"]
            .as_array()
            .is_some_and(|items| items.iter().all(|item| item["cveID"].is_string()))
    })
}

fn parse_kev(body: &str) -> Option<HashSet<String>> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let items = value["vulnerabilities"].as_array()?;
    Some(
        items
            .iter()
            .filter_map(|item| item["cveID"].as_str().map(str::to_string))
            .collect(),
    )
}

// CVE 번호 모양(`CVE-연도4자리-번호4자리이상`)인지 봅니다. 주소에 들어가는 값이라 모양이 다르면 버립니다.
fn is_cve_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("CVE-") else {
        return false;
    };
    let Some((year, number)) = rest.split_once('-') else {
        return false;
    };
    year.len() == 4
        && number.len() >= 4
        && year.chars().all(|c| c.is_ascii_digit())
        && number.chars().all(|c| c.is_ascii_digit())
}

// CVE마다 EPSS 점수(0~1)를 가져옵니다. 점수가 없는 CVE는 결과에 빠집니다.
// 캐시에 있는 것은 그대로 쓰고, 없는 것만 100개씩 묻습니다. offline이면 캐시만 씁니다.
// 묻다가 실패한 묶음의 CVE는 기간이 지난 캐시라도 있으면 그 점수를 씁니다.
pub fn fetch_epss(net: &mut Net, cves: &[String]) -> HashMap<String, f64> {
    let mut scores: HashMap<String, f64> = HashMap::new();
    let mut missing: Vec<&String> = Vec::new();
    let mut seen: HashSet<&String> = HashSet::new();
    for cve in cves {
        if !is_cve_id(cve) || !seen.insert(cve) {
            continue;
        }
        let key = format!("epss/{cve}");
        let cached = if net.offline {
            net.cache.get_any_age(&key)
        } else {
            net.cache.get(&key, DAY)
        };
        let Some(text) = cached else {
            missing.push(cve);
            continue;
        };
        // 캐시에는 점수를 글자로 적어 둡니다.
        match text.trim().parse::<f64>() {
            Ok(score) => {
                net.record_cache_hit(EPSS, &key);
                scores.insert(cve.clone(), score);
            }
            Err(_) => {
                net.record_failure(EPSS, PARSE_FAILED.to_string());
                net.cache.remove(&key);
                missing.push(cve);
            }
        }
    }
    if net.offline {
        // 캐시에 없는 CVE가 있으면 오프라인이라 못 물었다고 남깁니다.
        if !missing.is_empty() {
            net.record_offline(EPSS);
        }
        return scores;
    }
    for chunk in missing.chunks(EPSS_BATCH_SIZE) {
        let joined = chunk
            .iter()
            .map(|c| c.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let url = format!("{}?cve={joined}", net.sources.epss);
        // 응답은 CVE마다 따로 캐시하므로 캐시를 쓰지 않는 get으로 받습니다.
        let Some(body) = net.get(EPSS, &url) else {
            // 오류는 get이 이미 기록했습니다. 404면 ok로 남았으니 여기서 실패로 바꿉니다.
            net.record_not_found(EPSS);
            use_stale_scores(net, chunk, &mut scores);
            continue;
        };
        let Some(found) = parse_epss(&body) else {
            net.record_failure(EPSS, PARSE_FAILED.to_string());
            use_stale_scores(net, chunk, &mut scores);
            continue;
        };
        for (cve, text, score) in found {
            // 물어보지 않은 CVE가 섞여 와도 받지 않습니다.
            if !chunk.contains(&&cve) {
                continue;
            }
            if let Err(e) = net.cache.put(&format!("epss/{cve}"), &text) {
                net.warn(format!("경고: 캐시를 쓰지 못했습니다: {e:#}"));
            }
            scores.insert(cve, score);
        }
    }
    scores
}

// 온라인 조회가 실패한 묶음의 CVE는, 기간이 지난 캐시라도 있으면 그 점수를 씁니다.
// 조회가 한 번 실패했다고 알던 급한 취약점이 사라지지 않게 하려는 것입니다. 실패 기록은 그대로 둡니다.
fn use_stale_scores(net: &Net, chunk: &[&String], scores: &mut HashMap<String, f64>) {
    for cve in chunk {
        let stale = net.cache.get_any_age(&format!("epss/{cve}"));
        // 캐시에는 점수를 글자로 적어 둡니다. 숫자로 읽을 수 없으면 건너뜁니다.
        if let Some(score) = stale.and_then(|text| text.trim().parse::<f64>().ok()) {
            scores.insert(cve.to_string(), score);
        }
    }
}

// 응답의 data[]에서 (CVE, 점수 글자, 점수)를 꺼냅니다. 점수가 숫자가 아닌 항목은 건너뜁니다.
fn parse_epss(body: &str) -> Option<Vec<(String, String, f64)>> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let items = value["data"].as_array()?;
    let mut found = Vec::new();
    for item in items {
        let (Some(cve), Some(text)) = (item["cve"].as_str(), item["epss"].as_str()) else {
            continue;
        };
        if let Ok(score) = text.trim().parse::<f64>() {
            found.push((cve.to_string(), text.trim().to_string(), score));
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Sources;
    use crate::net::cache::Cache;
    use crate::net::http::Http;
    use crate::net::token;
    use chrono::{TimeZone, Utc};
    use mockito::Matcher;

    fn t0() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    fn cves(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    struct Fixture {
        cache: Cache,
        _dir: tempfile::TempDir,
        http: Http,
        sources: Sources,
    }

    fn fixture(server: &mockito::ServerGuard) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        Fixture {
            cache: Cache::new(dir.path().into(), t0()),
            _dir: dir,
            http: Http::new().unwrap(),
            sources: Sources {
                kev: format!("{}/kev.json", server.url()),
                epss: format!("{}/epss", server.url()),
                ..Sources::default()
            },
        }
    }

    #[test]
    fn kev_and_epss_are_parsed_and_cached() {
        let mut server = mockito::Server::new();
        let kev = server
            .mock("GET", "/kev.json")
            .with_body(
                r#"{"title":"x","vulnerabilities":[{"cveID":"CVE-2025-1001","vendorProject":"a"},{"cveID":"CVE-2025-1002"}]}"#,
            )
            .expect(1)
            .create();
        let first = server
            .mock("GET", "/epss")
            .match_query(Matcher::UrlEncoded("cve".into(), "CVE-2025-1001,CVE-2025-1002".into()))
            .with_body(r#"{"status":"OK","data":[{"cve":"CVE-2025-1001","epss":"0.00043","percentile":"0.1"}]}"#)
            .expect(1)
            .create();
        // 데이터가 없던 CVE-2025-1002만 다시 물어봐야 합니다.
        let second = server
            .mock("GET", "/epss")
            .match_query(Matcher::UrlEncoded("cve".into(), "CVE-2025-1002".into()))
            .with_body(r#"{"status":"OK","data":[{"cve":"CVE-2025-1002","epss":"0.9"}]}"#)
            .expect(1)
            .create();
        let fx = fixture(&server);
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());

        let set = fetch_kev(&mut net);
        assert_eq!(set.len(), 2);
        assert!(set.contains("CVE-2025-1001") && set.contains("CVE-2025-1002"));
        // 두 번째는 캐시에서 나옵니다.
        assert_eq!(fetch_kev(&mut net), set);
        kev.assert();
        assert!(fx.cache.get_any_age("kev/catalog").is_some());

        let scores = fetch_epss(&mut net, &cves(&["CVE-2025-1001", "CVE-2025-1002"]));
        assert_eq!(scores.len(), 1);
        assert_eq!(scores["CVE-2025-1001"], 0.00043);
        first.assert();
        assert_eq!(
            fx.cache.get_any_age("epss/CVE-2025-1001").as_deref(),
            Some("0.00043")
        );
        // 데이터가 없는 CVE는 캐시하지 않습니다.
        assert_eq!(fx.cache.get_any_age("epss/CVE-2025-1002"), None);

        let scores = fetch_epss(&mut net, &cves(&["CVE-2025-1001", "CVE-2025-1002"]));
        second.assert();
        assert_eq!(scores["CVE-2025-1001"], 0.00043);
        assert_eq!(scores["CVE-2025-1002"], 0.9);
        assert!(net.statuses.iter().all(|s| s.ok));
    }

    #[test]
    fn epss_is_requested_in_chunks_of_100() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/epss")
            .match_query(Matcher::Any)
            .with_body_from_request(|request| {
                // 요청마다 CVE가 100개 이하인지 확인하고 빈 데이터를 돌려줍니다.
                let query = request
                    .path_and_query()
                    .split_once("cve=")
                    .unwrap()
                    .1
                    .to_string();
                let count = query.replace("%2C", ",").split(',').count();
                assert!(count <= 100, "{count}");
                br#"{"data":[]}"#.to_vec()
            })
            .expect(3)
            .create();
        let fx = fixture(&server);
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let list: Vec<String> = (0..250).map(|i| format!("CVE-2025-{}", 1000 + i)).collect();
        assert!(fetch_epss(&mut net, &list).is_empty());
        mock.assert();
    }

    #[test]
    fn not_found_is_recorded_as_failure_for_kev_and_epss() {
        let mut server = mockito::Server::new();
        server.mock("GET", "/kev.json").with_status(404).create();
        server
            .mock("GET", "/epss")
            .match_query(Matcher::Any)
            .with_status(404)
            .create();
        let fx = fixture(&server);
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        assert!(fetch_kev(&mut net).is_empty());
        assert!(fetch_epss(&mut net, &cves(&["CVE-2025-1234"])).is_empty());
        assert_eq!(net.statuses.len(), 2);
        for status in &net.statuses {
            assert!(!status.ok, "{status:?}");
            assert_eq!(status.error.as_deref(), Some("찾을 수 없습니다 (404)"));
        }
        assert_eq!(fx.cache.get_any_age("kev/catalog"), None);
    }

    #[test]
    fn offline_misses_are_not_recorded_as_failures() {
        let server = mockito::Server::new();
        let fx = fixture(&server);
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, true, t0());
        assert!(fetch_kev(&mut net).is_empty());
        assert!(fetch_epss(&mut net, &cves(&["CVE-2025-1234"])).is_empty());
        // 실패가 아니라 오프라인 기록입니다. 출처당 한 줄입니다.
        let sources: Vec<&str> = net.statuses.iter().map(|s| s.source.as_str()).collect();
        assert_eq!(sources, vec!["kev", "epss"]);
        assert!(net.statuses.iter().all(|s| s.is_offline()));
    }

    #[test]
    fn malformed_cve_ids_are_never_sent() {
        let mut server = mockito::Server::new();
        // 올바른 CVE만 들어간 요청 하나만 와야 합니다.
        let mock = server
            .mock("GET", "/epss")
            .match_query(Matcher::UrlEncoded("cve".into(), "CVE-2025-1234".into()))
            .with_body(r#"{"data":[{"cve":"CVE-2025-1234","epss":"0.3"}]}"#)
            .expect(1)
            .create();
        let fx = fixture(&server);
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let scores = fetch_epss(
            &mut net,
            &cves(&[
                "CVE-2025-1234,CVE-2024-9999",
                "CVE-2025-12&x=1",
                "CVE-25-1234",
                "CVE-2025-123",
                "cve-2025-1234",
                "../x",
                "CVE-2025-1234",
            ]),
        );
        mock.assert();
        assert_eq!(scores.len(), 1);
        assert_eq!(scores["CVE-2025-1234"], 0.3);
        assert!(is_cve_id("CVE-2025-12345"));
        assert!(!is_cve_id("CVE-2025-1234 "));
    }

    #[test]
    fn epss_skips_scores_that_are_not_numbers() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/epss")
            .match_query(Matcher::Any)
            .with_body(
                r#"{"data":[{"cve":"CVE-2025-1001","epss":"abc"},{"cve":"CVE-2025-1002","epss":"0.25"},{"cve":"CVE-2025-1003"}]}"#,
            )
            .create();
        let fx = fixture(&server);
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        let scores = fetch_epss(
            &mut net,
            &cves(&["CVE-2025-1001", "CVE-2025-1002", "CVE-2025-1003"]),
        );
        assert_eq!(scores.len(), 1);
        assert_eq!(scores["CVE-2025-1002"], 0.25);
        assert_eq!(fx.cache.get_any_age("epss/CVE-2025-1001"), None);
        assert_eq!(fx.cache.get_any_age("epss/CVE-2025-1003"), None);
    }

    #[test]
    fn unparseable_kev_is_recorded_and_not_cached() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/kev.json")
            .with_body(r#"{"x":1}"#)
            .create();
        let fx = fixture(&server);
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        assert!(fetch_kev(&mut net).is_empty());
        assert_eq!(net.statuses.len(), 1);
        assert_eq!(net.statuses[0].source, "kev");
        assert!(!net.statuses[0].ok);
        assert_eq!(
            net.statuses[0].error.as_deref(),
            Some("응답 형식을 읽지 못했습니다")
        );
        assert_eq!(fx.cache.get_any_age("kev/catalog"), None);
    }

    #[test]
    fn unparseable_epss_is_recorded_and_not_cached() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/epss")
            .match_query(Matcher::Any)
            .with_body("not json")
            .create();
        let fx = fixture(&server);
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        assert!(fetch_epss(&mut net, &cves(&["CVE-2025-1001"])).is_empty());
        assert_eq!(net.statuses[0].source, "epss");
        assert!(!net.statuses[0].ok);
    }

    #[test]
    fn stale_cache_survives_online_failure() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/epss")
            .match_query(Matcher::Any)
            .with_status(500)
            .expect(1)
            .create();
        let fx = fixture(&server);
        fx.cache.put("epss/CVE-2025-1001", "0.7").unwrap();
        // 이틀 뒤: 24시간이 지난 캐시라 다시 묻지만, 서버가 500으로 답합니다.
        let later = t0() + chrono::Duration::days(2);
        let cache = Cache::new(fx._dir.path().into(), later);
        let mut net = Net::new(&fx.http, &cache, &fx.sources, false, later);
        let scores = fetch_epss(&mut net, &cves(&["CVE-2025-1001", "CVE-2025-1002"]));
        mock.assert();
        // 알던 점수는 오래된 캐시에서 그대로 나옵니다. 캐시가 없던 CVE는 빠집니다.
        assert_eq!(scores.len(), 1);
        assert_eq!(scores["CVE-2025-1001"], 0.7);
        // 실패 기록은 그대로 남습니다.
        assert_eq!(net.statuses.len(), 1);
        assert_eq!(net.statuses[0].source, "epss");
        assert!(!net.statuses[0].ok);
        assert_eq!(net.statuses[0].error.as_deref(), Some("응답 오류 (500)"));
    }

    #[test]
    fn offline_epss_uses_only_cache() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/epss")
            .match_query(Matcher::Any)
            .expect(0)
            .create();
        let fx = fixture(&server);
        fx.cache.put("epss/CVE-2025-1001", "0.7").unwrap();
        let later = t0() + chrono::Duration::days(30);
        let cache = Cache::new(fx._dir.path().into(), later);
        let mut net = Net::new(&fx.http, &cache, &fx.sources, true, later);
        let scores = fetch_epss(&mut net, &cves(&["CVE-2025-1001", "CVE-2025-1002"]));
        mock.assert();
        assert_eq!(scores.len(), 1);
        assert_eq!(scores["CVE-2025-1001"], 0.7);
        // 캐시에 없던 CVE 때문에 오프라인 기록이 남습니다.
        assert_eq!(net.statuses.len(), 1);
        assert!(net.statuses[0].is_offline());
    }

    // 표 6·7: 이번 실행에서 받은 KEV만 쓴다. 24시간 안의 캐시가 있어도 받지 못하면 None이다. 캐시는 읽지도 쓰지도 않는다.
    #[test]
    fn kev_strict_takes_only_this_runs_answer() {
        let mut server = mockito::Server::new();
        let fx = fixture(&server);
        // 토큰을 든 클라이언트라도 머리는 실리지 않는다.
        let http = Http::with_token_at(token::demo_token("demo-token-1"), &server.url()).unwrap();
        let old = r#"{"vulnerabilities":[{"cveID":"CVE-2099-0009"}]}"#;
        fx.cache.put("kev/catalog", old).unwrap();

        // (가) 500
        let failed = server
            .mock("GET", "/kev.json")
            .with_status(500)
            .expect(1)
            .create();
        let mut net = Net::new(&http, &fx.cache, &fx.sources, false, t0());
        assert_eq!(kev_strict(&mut net), None);
        failed.assert();
        failed.remove();
        assert_eq!(fx.cache.get_any_age("kev/catalog").as_deref(), Some(old));

        // (나) 한 번 받아 두 번 답한다. 캐시의 0009가 아니다.
        let live = server
            .mock("GET", "/kev.json")
            .match_header("authorization", Matcher::Missing)
            .with_body(r#"{"vulnerabilities":[{"cveID":"CVE-2099-0001"}]}"#)
            .expect(1)
            .create();
        let mut net = Net::new(&http, &fx.cache, &fx.sources, false, t0());
        let expected = Some(HashSet::from(["CVE-2099-0001".to_string()]));
        assert_eq!(kev_strict(&mut net), expected);
        assert_eq!(kev_strict(&mut net), expected);
        live.assert();
        live.remove();
        assert_eq!(fx.cache.get_any_age("kev/catalog").as_deref(), Some(old));

        // (다) 풀 수 없는 글
        let broken = server
            .mock("GET", "/kev.json")
            .with_body("oops")
            .expect(1)
            .create();
        let mut net = Net::new(&http, &fx.cache, &fx.sources, false, t0());
        assert_eq!(kev_strict(&mut net), None);
        broken.assert();
        broken.remove();
        assert_eq!(fx.cache.get_any_age("kev/catalog").as_deref(), Some(old));

        // (라) 오프라인: 요청이 나가지 않는다.
        let idle = server.mock("GET", "/kev.json").expect(0).create();
        let mut net = Net::new(&http, &fx.cache, &fx.sources, true, t0());
        assert_eq!(kev_strict(&mut net), None);
        idle.assert();
        assert_eq!(fx.cache.get_any_age("kev/catalog").as_deref(), Some(old));
    }

    // 항목 하나라도 번호를 읽지 못하면 목록 전체가 읽지 못한 것이다. 알리기 쪽은 지금처럼 읽은 만큼 쓴다.
    #[test]
    fn kev_strict_refuses_a_catalog_with_an_odd_entry() {
        let one = HashSet::from(["CVE-2099-0001".to_string()]);
        for odd in [r#"{"cveID":7}"#, r#"{"vendorProject":"a"}"#, "7"] {
            let body = format!(r#"{{"vulnerabilities":[{{"cveID":"CVE-2099-0001"}},{odd}]}}"#);
            let mut server = mockito::Server::new();
            server.mock("GET", "/kev.json").with_body(&body).create();
            let fx = fixture(&server);
            let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
            assert_eq!(kev_strict(&mut net), None, "{odd}");
            assert_eq!(fetch_kev(&mut net), one, "{odd}");
        }
    }

    // KEV 목록이 비는 일은 없다. 빈 목록은 "급한 것이 없음"이 아니라 읽지 못한 것이다.
    #[test]
    fn kev_strict_reads_an_empty_catalog_as_unread() {
        let mut server = mockito::Server::new();
        let live = server
            .mock("GET", "/kev.json")
            .with_body(r#"{"vulnerabilities":[]}"#)
            .expect(1)
            .create();
        let fx = fixture(&server);
        let mut net = Net::new(&fx.http, &fx.cache, &fx.sources, false, t0());
        assert_eq!(kev_strict(&mut net), None);
        live.assert();
    }
}
