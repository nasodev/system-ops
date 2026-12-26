//! 올릴 버전의 글자 규칙(`숫자.숫자.숫자`)과 릴리스 목록에서 푼 후보.

use std::fmt;

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::collect::device::parse_version;

/// `숫자.숫자.숫자`: ASCII 숫자 세 조각, 조각은 `0`이거나 1~9로 시작하며 아홉 자리까지.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Exact3 {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Exact3 {
    pub fn parse(text: &str) -> Option<Exact3> {
        let mut parts = text.split('.');
        let (a, b, c) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        Some(Exact3 {
            major: part(a)?,
            minor: part(b)?,
            patch: part(c)?,
        })
    }
}

fn part(text: &str) -> Option<u32> {
    let plain = !text.is_empty()
        && text.len() <= 9
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    if plain { text.parse().ok() } else { None }
}

impl fmt::Display for Exact3 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// 올린 뒤 `--version`의 글을 찍은 버전에 대어 본 답. 안의 글은 `parse_version`이 뽑은 버전(숫자와 점)뿐이다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AfterCheck {
    /// 뽑은 버전이 세 칸이고 찍은 버전 이상이다.
    Reached(String),
    /// 뽑은 버전이 찍은 버전보다 낮거나 세 칸이 아니라 견줄 수 없다.
    Short(String),
    /// 글에서 버전을 뽑지 못했다.
    Unread,
}

/// 올린 뒤 버전을 판정한다. `update`의 줄과 기록의 풀이가 함께 쓰는 함수 하나다.
/// 버전을 뽑은 자리 뒤의 꼬리는 보지 않는다(깔린 버전의 꼬리 규칙은 올린 뒤 버전에 대지 않는다).
pub fn check_after(after: &[u8], to: Exact3) -> AfterCheck {
    match parse_version(&String::from_utf8_lossy(after)) {
        None => AfterCheck::Unread,
        Some(found) => match Exact3::parse(&found) {
            Some(version) if version >= to => AfterCheck::Reached(found),
            _ => AfterCheck::Short(found),
        },
    }
}

/// 나온 날이 있는 올릴 수 있는 버전 하나.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub version: Exact3,
    pub at: DateTime<Utc>,
}

/// 응답이 기대한 꼴이 아님.
#[derive(Debug, PartialEq, Eq)]
pub struct Unparsed;

fn instant(value: Option<&Value>) -> Option<DateTime<Utc>> {
    let text = value?.as_str()?;
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

/// 릴리스 목록(JSON 배열)에서 후보를 푼다. 차례는 응답 그대로.
pub fn github_candidates(body: &str) -> Result<Vec<Candidate>, Unparsed> {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(body) else {
        return Err(Unparsed);
    };
    let mut out = Vec::new();
    for item in &list {
        let Some(tag) = item.get("tag_name").and_then(Value::as_str) else {
            continue;
        };
        let Some(version) = Exact3::parse(tag.strip_prefix('v').unwrap_or(tag)) else {
            continue;
        };
        let flag = |key: &str| item.get(key).and_then(Value::as_bool);
        if flag("prerelease") != Some(false) || flag("draft") != Some(false) {
            continue;
        }
        let Some(at) = instant(item.get("published_at")) else {
            continue;
        };
        out.push(Candidate { version, at });
    }
    Ok(out)
}

/// 꾸러미의 전체 문서에서 후보를 푼다. 차례는 `versions`의 키를 글자로 정렬한 차례(문서에 적힌 차례가 아님).
pub fn npm_candidates(body: &str) -> Result<Vec<Candidate>, Unparsed> {
    let Ok(Value::Object(doc)) = serde_json::from_str::<Value>(body) else {
        return Err(Unparsed);
    };
    let latest = doc
        .get("dist-tags")
        .and_then(|t| t.get("latest"))
        .and_then(Value::as_str)
        .and_then(Exact3::parse)
        .ok_or(Unparsed)?;
    let Some(Value::Object(versions)) = doc.get("versions") else {
        return Err(Unparsed);
    };
    let Some(Value::Object(time)) = doc.get("time") else {
        return Err(Unparsed);
    };
    let mut out = Vec::new();
    for (key, meta) in versions {
        let Some(version) = Exact3::parse(key) else {
            continue;
        };
        if version > latest {
            continue;
        }
        let withdrawn = match meta.get("deprecated") {
            None | Some(Value::Null) => false,
            Some(Value::String(s)) => !s.is_empty(),
            Some(_) => true,
        };
        if withdrawn {
            continue;
        }
        let Some(at) = instant(time.get(key)) else {
            continue;
        };
        out.push(Candidate { version, at });
    }
    Ok(out)
}

/// 버전 하나의 문서 자리에서 읽은 선택 꾸러미(optionalDependencies).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Optional {
    /// 칸이 없거나 빈 객체.
    Absent,
    /// 이름이 하나라도 있다.
    Present,
    /// 그 밖의 꼴이거나 읽은 것이 없다.
    Unread,
}

/// npm 레지스트리 문서의 버전마다 선택 꾸러미(optionalDependencies)가 있는가. 세 자리 숫자의 버전만 싣는다.
/// 문서를 풀 수 없거나 `versions`가 객체가 아니면 빈 목록.
pub fn npm_optional(body: &str) -> Vec<(Exact3, Optional)> {
    let Ok(Value::Object(doc)) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(Value::Object(versions)) = doc.get("versions") else {
        return Vec::new();
    };
    let of = |meta: &Value| {
        // 자리 자체가 객체가 아니면 칸이 "없음"으로 읽히지 않게 먼저 가른다.
        let Value::Object(meta) = meta else {
            return Optional::Unread;
        };
        match meta.get("optionalDependencies") {
            None => Optional::Absent,
            Some(Value::Object(names)) if names.is_empty() => Optional::Absent,
            Some(Value::Object(_)) => Optional::Present,
            Some(_) => Optional::Unread,
        }
    };
    versions
        .iter()
        .filter_map(|(key, meta)| Some((Exact3::parse(key)?, of(meta))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn v(text: &str) -> Exact3 {
        Exact3::parse(text).unwrap()
    }

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn rel(tag: &str) -> serde_json::Value {
        json!({"tag_name": tag, "prerelease": false, "draft": false, "published_at": "2026-12-01T00:00:00Z"})
    }

    #[test]
    fn npm_optional_reads_the_field_of_each_version() {
        let body = serde_json::json!({"versions": {
            "3.1.0": {"name": "demo-tool"},
            "3.1.1": {"optionalDependencies": {}},
            "3.1.2": {"optionalDependencies": {"demo-dep": "^1.0.0"}},
            "3.1.3": {"optionalDependencies": null},
            "3.1.4": {"optionalDependencies": ["demo-dep"]},
            "3.1.5": {"optionalDependencies": "demo-dep"},
            "3.1.6": "odd",
            "3.2.0-rc.1": {"optionalDependencies": {"demo-dep": "1"}},
        }})
        .to_string();
        let got = npm_optional(&body);
        let of = |version: &str| {
            got.iter()
                .find(|(have, _)| *have == v(version))
                .map(|(_, optional)| *optional)
        };
        assert_eq!(of("3.1.0"), Some(Optional::Absent)); // 칸 없음
        assert_eq!(of("3.1.1"), Some(Optional::Absent)); // 빈 칸
        assert_eq!(of("3.1.2"), Some(Optional::Present));
        for odd in ["3.1.3", "3.1.4", "3.1.5", "3.1.6"] {
            assert_eq!(of(odd), Some(Optional::Unread), "{odd}");
        }
        assert_eq!(got.len(), 7); // 세 자리 숫자가 아닌 열쇠는 싣지 않는다
        for broken in ["{", "{}", r#"{"versions": []}"#, r#"{"versions": null}"#] {
            assert!(npm_optional(broken).is_empty(), "{broken}");
        }
    }

    #[test]
    fn exact3_takes_only_three_plain_number_parts() {
        for good in ["0.0.0", "2.1.98", "10.20.30", "999999999.0.1"] {
            assert_eq!(
                Exact3::parse(good).map(|x| x.to_string()).as_deref(),
                Some(good)
            );
        }
        for bad in [
            "2.0.0-0",
            "2.0.0+1",
            "1.x",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            " 1.2.3",
            "1.2.3\n",
            "01.2.3",
            "1.02.3",
            "1..3",
            "",
            "1.2.３",
            "1234567890.0.0",
        ] {
            assert_eq!(Exact3::parse(bad), None, "{bad:?}");
        }
    }

    // 올린 뒤 버전의 판정은 update의 줄과 기록의 풀이가 함께 쓰는 함수 하나다.
    #[test]
    fn check_after_tells_reached_short_and_unread() {
        let to = Exact3::parse("2.1.98").unwrap();
        assert_eq!(
            check_after(b"2.1.98 (Claude Code)", to),
            AfterCheck::Reached("2.1.98".into())
        );
        assert_eq!(
            check_after(b"2.1.100", to),
            AfterCheck::Reached("2.1.100".into())
        );
        assert_eq!(
            check_after(b"2.1.97 (Claude Code)", to),
            AfterCheck::Short("2.1.97".into())
        );
        // 세 칸이 아닌 버전은 견줄 수 없어 닿지 못한 것으로 본다(지금의 verdict와 같다).
        assert_eq!(check_after(b"2.1", to), AfterCheck::Short("2.1".into()));
        assert_eq!(check_after(b"demo failure text", to), AfterCheck::Unread);
        assert_eq!(check_after(b"", to), AfterCheck::Unread);
        assert_eq!(check_after(&[0xff, 0xfe], to), AfterCheck::Unread);
        // 꼬리는 올린 뒤 버전의 판정을 바꾸지 않는다(결정 19).
        assert_eq!(
            check_after(b"2.1.98-rc.1", to),
            AfterCheck::Reached("2.1.98".into())
        );
    }

    #[test]
    fn exact3_orders_by_numbers() {
        assert!(v("2.1.98") > v("2.1.9") && v("2.10.0") > v("2.9.9"));
        assert_eq!(v("2.1.98").to_string(), "2.1.98");
    }

    #[test]
    fn github_takes_dated_releases_that_are_not_prerelease_or_draft() {
        let (mut pre, mut draft, mut null, mut created) = (
            rel("v2.1.95"),
            rel("v2.1.94"),
            rel("v2.1.93"),
            rel("v2.1.92"),
        );
        pre["prerelease"] = json!(true);
        draft["draft"] = json!(true);
        null["published_at"] = json!(null);
        created.as_object_mut().unwrap().remove("published_at");
        created["created_at"] = json!("2026-12-01T00:00:00Z");
        let list = json!([
            rel("v2.1.98"),
            rel("2.1.97"),
            rel("vv2.1.96"),
            rel("demo-sdk-v3.0.0"),
            pre,
            draft,
            null,
            created
        ]);
        let when = at("2026-12-01T00:00:00Z");
        assert_eq!(
            github_candidates(&list.to_string()).unwrap(),
            [
                Candidate {
                    version: v("2.1.98"),
                    at: when
                },
                Candidate {
                    version: v("2.1.97"),
                    at: when
                }
            ]
        );
    }

    #[test]
    fn npm_takes_versions_with_a_time_that_are_not_withdrawn_or_above_latest() {
        let t = "2026-12-01T00:00:00Z";
        let doc = json!({"dist-tags": {"latest": "2.1.98"},
            "versions": {"2.1.94": {}, "2.1.95": {"deprecated": "demo reason"}, "2.1.96": {}, "2.1.97": {"deprecated": ""}, "2.1.98": {}, "2.1.99": {}, "2.0.0-0": {}},
            "time": {"created": t, "modified": t, "2.1.93": t, "2.1.95": t, "2.1.96": t, "2.1.97": t, "2.1.98": t, "2.1.99": t, "2.0.0-0": t}});
        let mut got: Vec<String> = npm_candidates(&doc.to_string())
            .unwrap()
            .iter()
            .map(|c| c.version.to_string())
            .collect();
        got.sort();
        assert_eq!(got, ["2.1.96", "2.1.97", "2.1.98"]); // 2.1.94는 time에 없고 2.1.93은 versions에 없다
    }

    #[test]
    fn npm_deprecated_null_is_kept_and_a_value_that_is_not_text_withdraws() {
        let t = "2026-12-01T00:00:00Z";
        let doc = json!({"dist-tags": {"latest": "1.0.3"},
            "versions": {"1.0.0": {"deprecated": null}, "1.0.1": {"deprecated": true}, "1.0.2": {"deprecated": 1}, "1.0.3": {"deprecated": {"demo": "reason"}}},
            "time": {"1.0.0": t, "1.0.1": t, "1.0.2": t, "1.0.3": t}});
        let got: Vec<String> = npm_candidates(&doc.to_string())
            .unwrap()
            .iter()
            .map(|c| c.version.to_string())
            .collect();
        assert_eq!(got, ["1.0.0"]);
    }

    #[test]
    fn npm_versions_or_time_that_are_not_objects_are_unparsed() {
        let t = "2026-12-01T00:00:00Z";
        let good = json!({"dist-tags": {"latest": "1.0.0"}, "versions": {"1.0.0": {}}, "time": {"1.0.0": t}});
        assert_eq!(npm_candidates(&good.to_string()).map(|l| l.len()), Ok(1));
        for (key, value) in [
            ("versions", json!(["1.0.0"])),
            ("versions", json!("1.0.0")),
            ("time", json!([t])),
            ("time", json!(null)),
        ] {
            let mut doc = good.clone();
            doc[key] = value.clone();
            assert_eq!(
                npm_candidates(&doc.to_string()),
                Err(Unparsed),
                "{key} {value}"
            );
        }
    }

    #[test]
    fn npm_without_a_usable_latest_is_unparsed() {
        let mut doc = json!({"versions": {"1.0.0": {}}, "time": {"1.0.0": "2026-12-01T00:00:00Z"}});
        assert_eq!(npm_candidates(&doc.to_string()), Err(Unparsed));
        doc["dist-tags"] = json!({"latest": "2.0.0-beta"});
        assert_eq!(npm_candidates(&doc.to_string()), Err(Unparsed));
    }

    #[test]
    fn bodies_of_another_shape_are_unparsed() {
        for body in ["not json", "{"] {
            assert_eq!(
                (github_candidates(body), npm_candidates(body)),
                (Err(Unparsed), Err(Unparsed))
            );
        }
        assert_eq!(
            (github_candidates("{}"), npm_candidates("[]")),
            (Err(Unparsed), Err(Unparsed))
        );
    }

    #[test]
    fn dates_are_instants() {
        let one = |date: &str| {
            let mut r = rel("v1.0.0");
            r["published_at"] = json!(date);
            github_candidates(&json!([r]).to_string()).unwrap()
        };
        assert_eq!(
            one("2026-12-01T12:00:00+09:00")[0].at,
            at("2026-12-01T03:00:00Z")
        );
        assert_eq!(
            one("2026-12-01T03:00:00.123Z")[0].at,
            at("2026-12-01T03:00:00.123Z")
        );
        for bad in ["2026-12-01", "yesterday", ""] {
            assert!(one(bad).is_empty(), "{bad}");
        }
    }
}
