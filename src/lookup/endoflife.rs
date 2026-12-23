// endoflife.date에서 런타임 지원 기간을 읽습니다. 보내는 것은 공개 제품 이름뿐입니다.

use anyhow::Context;
use chrono::NaiveDate;

use crate::collect::manifest::Runtime;
use crate::lookup::{ENDOFLIFE, PARSE_FAILED};
use crate::net::Net;
use crate::versions::version_parts;

// endoflife의 `eol` 값입니다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EolDate {
    // false: 종료 계획 없음
    Never,
    // "YYYY-MM-DD": 그 날짜에 종료
    On(NaiveDate),
    // true: 날짜 없이 이미 종료
    Ended,
}

// 버전 계열(cycle) 하나의 지원 정보입니다.
#[derive(Clone, Debug, PartialEq)]
pub struct Cycle {
    pub cycle: String,
    pub eol: EolDate,
    pub latest: Option<String>,
    pub lts: bool,
}

// endoflife.date의 `/api/{제품}.json` 본문을 읽습니다.
// 값의 모양이 제각각이라(eol은 false 또는 날짜, cycle은 글자 또는 숫자) Value로 직접 읽습니다.
pub fn parse_cycles(json: &str) -> anyhow::Result<Vec<Cycle>> {
    let value: serde_json::Value =
        serde_json::from_str(json).context("endoflife 응답이 JSON이 아닙니다")?;
    let items = value
        .as_array()
        .context("endoflife 응답이 목록이 아닙니다")?;
    let mut cycles = Vec::new();
    for item in items {
        // cycle이 글자나 숫자가 아니면 어느 계열인지 알 수 없어 건너뜁니다.
        let Some(name) = cycle_name(&item["cycle"]) else {
            continue;
        };
        cycles.push(Cycle {
            eol: parse_eol(&item["eol"])?,
            // as_str: 글자일 때만 Some입니다. 없거나 숫자·null이면 None입니다.
            latest: item["latest"].as_str().map(str::to_string),
            lts: is_lts(&item["lts"]),
            cycle: name,
        });
    }
    Ok(cycles)
}

fn cycle_name(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(s) => Some(s.clone()),
        // `"cycle": 22`처럼 숫자로 오는 경우가 있습니다.
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

// false → Never, true → Ended, "YYYY-MM-DD" → On. 값이 없으면 종료 계획이 없는 것으로 봅니다.
fn parse_eol(value: &serde_json::Value) -> anyhow::Result<EolDate> {
    match value {
        serde_json::Value::Bool(true) => Ok(EolDate::Ended),
        serde_json::Value::String(s) => {
            let date = NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .with_context(|| format!("endoflife 종료일을 읽을 수 없습니다: {s}"))?;
            Ok(EolDate::On(date))
        }
        _ => Ok(EolDate::Never),
    }
}

// lts는 false가 아니면(true이거나 시작 날짜가 있으면) LTS입니다.
fn is_lts(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::String(_) => true,
        _ => false,
    }
}

pub fn endoflife_product(runtime: Runtime) -> &'static str {
    match runtime {
        Runtime::Node => "nodejs",
        Runtime::Python => "python",
        Runtime::Php => "php",
        Runtime::Go => "go",
        Runtime::Java => "eclipse-temurin",
        Runtime::Rust => "rust",
        Runtime::Unity => "unity",
    }
}

// 제품 하나의 cycle 목록을 가져옵니다. 실패하거나 읽을 수 없으면 None입니다.
// 코드가 아는 제품(런타임 표, 프로그램 표)만 이 함수로 묻기 때문에 404도 조회 실패로 남깁니다.
pub fn fetch_cycles(net: &mut Net, product: &str) -> Option<Vec<Cycle>> {
    fetch_cycles_with(net, product, true)
}

// fetch_cycles와 같지만, 사용자가 항목에 적은 제품을 물을 때 씁니다. 그 서비스에 없는 제품(404)이면
// 그 항목만 None이고 조회 실패로 남기지 않습니다. (함께 쓰는 endoflife 기록을 그 항목 하나 때문에 실패로 만들지 않습니다)
pub fn fetch_written_cycles(net: &mut Net, product: &str) -> Option<Vec<Cycle>> {
    fetch_cycles_with(net, product, false)
}

// required면 404도 실패로 남깁니다(Net::fetch_required). 아니면 404는 "없음"입니다(Net::fetch).
fn fetch_cycles_with(net: &mut Net, product: &str, required: bool) -> Option<Vec<Cycle>> {
    let url = format!("{}/api/{product}.json", net.sources.endoflife);
    let key = format!("endoflife/{product}");
    let body = if required {
        net.fetch_required(ENDOFLIFE, &key, &url)?
    } else {
        net.fetch(ENDOFLIFE, &key, &url)?
    };
    match parse_cycles(&body) {
        Ok(cycles) => Some(cycles),
        Err(e) => {
            net.warn(format!("경고: endoflife {product}: {e:#}"));
            // HTTP는 성공했지만 읽지 못했으니 조회 실패로 남기고, 읽을 수 없는 내용은 캐시에서 지웁니다.
            // 기록에는 제품 이름을 넣지 않습니다. 이 기록은 여러 범위가 함께 쓰므로, 다른 범위의 제품 이름이 섞이지 않게 합니다.
            net.record_failure(ENDOFLIFE, PARSE_FAILED.to_string());
            net.cache.remove(&key);
            None
        }
    }
}

// 버전에 맞는 cycle을 찾습니다. `주.부`를 먼저, 없으면 `주`로 찾습니다.
// 예: "6000.0.32f1" → "6000.0", "20.19.5" → "20"
pub fn find_cycle<'a>(cycles: &'a [Cycle], version: &str) -> Option<&'a Cycle> {
    let parts = version_parts(version)?;
    if parts.len() >= 2 {
        let major_minor = format!("{}.{}", parts[0], parts[1]);
        if let Some(found) = cycles.iter().find(|c| c.cycle == major_minor) {
            return Some(found);
        }
    }
    let major = parts[0].to_string();
    cycles.iter().find(|c| c.cycle == major)
}

pub fn is_ended(c: &Cycle, today: NaiveDate) -> bool {
    match c.eol {
        EolDate::Never => false,
        EolDate::On(date) => date <= today,
        EolDate::Ended => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Sources;
    use crate::net::cache::Cache;
    use crate::net::http::Http;
    use chrono::{TimeZone, Utc};

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn cycle(name: &str) -> Cycle {
        Cycle {
            cycle: name.into(),
            eol: EolDate::Never,
            latest: None,
            lts: false,
        }
    }

    #[test]
    fn parses_cycles_with_bool_or_date_fields() {
        // 숫자 cycle, 없는 latest, eol=true, lts=true/날짜/false를 모두 섞었습니다.
        let json = r#"[
            {"cycle":"22","eol":"2027-04-30","latest":"22.21.1","lts":"2024-10-29"},
            {"cycle":23,"eol":true,"latest":null,"lts":false},
            {"cycle":"3.12","eol":false,"lts":true},
            {"cycle":"1.0","eol":false}
        ]"#;
        let cycles = parse_cycles(json).unwrap();
        assert_eq!(
            cycles,
            vec![
                Cycle {
                    cycle: "22".into(),
                    eol: EolDate::On(date(2027, 4, 30)),
                    latest: Some("22.21.1".into()),
                    lts: true,
                },
                Cycle {
                    cycle: "23".into(),
                    eol: EolDate::Ended,
                    latest: None,
                    lts: false,
                },
                Cycle {
                    cycle: "3.12".into(),
                    eol: EolDate::Never,
                    latest: None,
                    lts: true,
                },
                cycle("1.0"),
            ]
        );
        assert!(parse_cycles("not json").is_err());
        assert!(parse_cycles(r#"{"cycle":"1"}"#).is_err());
        assert!(parse_cycles(r#"[{"cycle":"1","eol":"soon"}]"#).is_err());
    }

    #[test]
    fn finds_cycle_by_major_minor_then_major() {
        let python = vec![cycle("3.13"), cycle("3.12"), cycle("3")];
        assert_eq!(find_cycle(&python, "3.12.4").unwrap().cycle, "3.12");
        // 주.부가 없으면 주로 찾습니다.
        assert_eq!(find_cycle(&python, "3.9.1").unwrap().cycle, "3");
        let node = vec![cycle("22"), cycle("20")];
        assert_eq!(find_cycle(&node, "20").unwrap().cycle, "20");
        assert_eq!(find_cycle(&node, "v20.19.5").unwrap().cycle, "20");
        assert!(find_cycle(&node, "18.1.0").is_none());
        assert!(find_cycle(&node, "lts").is_none());
        let unity = vec![cycle("6000.1"), cycle("6000.0"), cycle("2022.3")];
        assert_eq!(find_cycle(&unity, "6000.0.32f1").unwrap().cycle, "6000.0");
        assert_eq!(find_cycle(&unity, "2022.3.10f1").unwrap().cycle, "2022.3");
    }

    #[test]
    fn is_ended_follows_eol_date() {
        let today = date(2026, 11, 3);
        let mut c = cycle("20");
        assert!(!is_ended(&c, today));
        c.eol = EolDate::On(date(2026, 11, 3));
        assert!(is_ended(&c, today), "종료일 당일은 종료로 봅니다");
        c.eol = EolDate::On(date(2026, 11, 4));
        assert!(!is_ended(&c, today));
        c.eol = EolDate::Ended;
        assert!(is_ended(&c, today));
    }

    #[test]
    fn maps_runtimes_to_endoflife_products() {
        let expected = [
            (Runtime::Node, "nodejs"),
            (Runtime::Python, "python"),
            (Runtime::Php, "php"),
            (Runtime::Go, "go"),
            (Runtime::Java, "eclipse-temurin"),
            (Runtime::Rust, "rust"),
            (Runtime::Unity, "unity"),
        ];
        for (runtime, product) in expected {
            assert_eq!(endoflife_product(runtime), product);
        }
    }

    #[test]
    fn fetch_cycles_reads_from_sources_url() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/api/nodejs.json")
            .with_body(r#"[{"cycle":"22","eol":"2027-04-30","latest":"22.21.1","lts":true}]"#)
            .expect(1)
            .create();
        let now = Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now);
        let http = Http::new().unwrap();
        let sources = Sources {
            endoflife: server.url(),
            ..Sources::default()
        };
        let mut net = Net::new(&http, &cache, &sources, false, now);
        let cycles = fetch_cycles(&mut net, "nodejs").unwrap();
        assert_eq!(cycles.len(), 1);
        assert_eq!(cycles[0].cycle, "22");
        mock.assert();
        assert_eq!(net.statuses.len(), 1);
        assert_eq!(net.statuses[0].source, "endoflife");
        assert!(net.statuses[0].ok);
        // 캐시 키는 endoflife/{product}입니다.
        assert!(cache.get_any_age("endoflife/nodejs").is_some());
        // 없는 제품(404)은 None입니다.
        server
            .mock("GET", "/api/nothing.json")
            .with_status(404)
            .create();
        assert!(fetch_cycles(&mut net, "nothing").is_none());
    }

    #[test]
    fn endoflife_404_is_a_failure() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/api/nodejs.json")
            .with_status(404)
            .expect(1)
            .create();
        let now = Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now);
        let http = Http::new().unwrap();
        let sources = Sources {
            endoflife: server.url(),
            ..Sources::default()
        };
        let mut net = Net::new(&http, &cache, &sources, false, now);
        assert!(fetch_cycles(&mut net, "nodejs").is_none());
        // 아는 제품의 주소가 404면 "없음"이 아니라 조회 실패입니다. (주소가 바뀌었을 수 있습니다)
        assert_eq!(net.statuses.len(), 1);
        assert_eq!(net.statuses[0].source, "endoflife");
        assert!(!net.statuses[0].ok);
        assert_eq!(
            net.statuses[0].error.as_deref(),
            Some("찾을 수 없습니다 (404)")
        );
        assert_eq!(cache.get_any_age("endoflife/nodejs"), None);
        // 오프라인에서 캐시가 없으면 실패가 아니라 오프라인 기록입니다.
        let mut offline = Net::new(&http, &cache, &sources, true, now);
        assert!(fetch_cycles(&mut offline, "nodejs").is_none());
        assert_eq!(offline.statuses.len(), 1);
        assert!(offline.statuses[0].is_offline());
    }

    #[test]
    fn unparseable_response_is_recorded_as_failure_and_not_cached() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/api/nodejs.json")
            .with_body(r#"{"x":1}"#)
            .create();
        let now = Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now);
        let http = Http::new().unwrap();
        let sources = Sources {
            endoflife: server.url(),
            ..Sources::default()
        };
        let mut net = Net::new(&http, &cache, &sources, false, now);
        assert!(fetch_cycles(&mut net, "nodejs").is_none());
        // HTTP는 성공했어도 읽지 못했으니 실패로 남고, 읽을 수 없는 내용은 캐시에 두지 않습니다.
        assert_eq!(net.statuses.len(), 1);
        assert_eq!(net.statuses[0].source, "endoflife");
        assert!(!net.statuses[0].ok);
        // 기록에는 제품 이름을 넣지 않습니다. 여러 범위가 함께 쓰는 기록이라, 다른 범위의 제품 이름이 섞이지 않게 합니다.
        // 제품 이름은 경고에만 남깁니다.
        let error = net.statuses[0].error.clone().unwrap();
        assert_eq!(error, "응답 형식을 읽지 못했습니다");
        assert!(
            net.warnings
                .iter()
                .any(|w| w.starts_with("경고: endoflife nodejs: ")),
            "{:?}",
            net.warnings
        );
        assert_eq!(cache.get_any_age("endoflife/nodejs"), None);
    }
}
