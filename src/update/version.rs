//! 올릴 버전의 글자 규칙(`숫자.숫자.숫자`)과 릴리스 목록에서 푼 후보.

use std::fmt;

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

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

/// 예외로 함께 풀 수 있는 자기 선택 꾸러미의 윗값.
pub const OWN_MAX: usize = 32;

/// 버전 하나의 문서 자리에서 읽은 선택 꾸러미(optionalDependencies).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Optional {
    /// 칸이 없거나 빈 객체.
    Absent,
    /// 모두 자기 것이다(1~32개).
    Own(Own),
    /// 자기 것이 아닌 것이 하나라도 있거나 32개를 넘는다.
    Present,
    /// 그 밖의 꼴이거나 읽은 것이 없다.
    Unread,
}

/// 모두 자기 것인 선택 꾸러미: 자기 이름의 별칭과 같은 scope의 조각.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Own {
    pub aliases: Vec<Alias>,
    /// 조각의 이름. 버전은 모두 V다.
    pub pieces: Vec<String>,
}

/// 같은 꾸러미의 다른 버전을 다른 이름으로 까는 항목.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alias {
    /// `V-<꼬리>` 그대로.
    pub version: String,
    /// `versions`에 자리가 있고, 그 자리에 선택 꾸러미도 꼭 기대는 꾸러미도 없고, `time`이 읽힐 때만 그 때다. 아니면 None(닫힘).
    pub at: Option<DateTime<Utc>>,
}

/// 자기 것인 항목 하나. 별칭은 버전을, 조각은 이름을 지닌다.
#[derive(Debug, PartialEq, Eq)]
enum Entry {
    Alias(String),
    Piece(String),
}

/// 선택 꾸러미의 항목 하나(이름과 글)가 package 자신의 별칭이나 조각인가. 아니면 None.
fn own_entry(package: &str, version: Exact3, name: &str, text: &str) -> Option<Entry> {
    let version = version.to_string();
    let tail_ok = |tail: &str, dot: bool| {
        !tail.is_empty()
            && tail.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || (dot && b == b'.')
            })
    };
    if let Some(alias) = text.strip_prefix("npm:") {
        let full = alias.strip_prefix(package)?.strip_prefix('@')?;
        let tail = full.strip_prefix(version.as_str())?.strip_prefix('-')?;
        // 빈 토막이나 0으로 시작하는 숫자 토막은 버전의 바른 꼴이 아니라, npm이 다른 버전으로 읽을 수 있다.
        let plain = tail.split('.').all(|part| {
            let digits = part.bytes().all(|b| b.is_ascii_digit());
            !part.is_empty() && (!digits || part == "0" || !part.starts_with('0'))
        });
        return (plain && tail_ok(tail, true)).then(|| Entry::Alias(full.to_string()));
    }
    // scope가 없으면 같은 앞부분의 이름을 다른 임자가 올렸을 수 있다.
    let scoped = package.starts_with('@') && package.contains('/');
    let tail = name.strip_prefix(package)?.strip_prefix('-')?;
    (scoped && text == version && tail_ok(tail, false)).then(|| Entry::Piece(name.to_string()))
}

/// 문서의 그 버전이 올라와 있고 다른 것에 기대지 않을 때만 나온 때. 지금보다 뒤인지는 부르는 쪽이 본다.
fn ready_at(doc: &Map<String, Value>, version: &str) -> Option<DateTime<Utc>> {
    let place = doc.get("versions")?.get(version)?.as_object()?;
    let alone = ["optionalDependencies", "dependencies", "peerDependencies"]
        .iter()
        .all(|field| match place.get(*field) {
            None => true,
            Some(Value::Object(names)) => names.is_empty(),
            Some(_) => false,
        });
    if !alone {
        return None;
    }
    instant(doc.get("time")?.get(version))
}

/// 조각의 문서에서 그 버전이 올라온 때. 자리가 있고, 그 자리에 선택 꾸러미도 꼭 기대는 꾸러미도 없고, 때가 읽힐 때만 Some이다.
/// `latest`와 거둬들였다는 표시는 보지 않는다. 지금보다 뒤인지는 부르는 쪽이 본다.
pub fn npm_ready_at(body: &str, version: Exact3) -> Option<DateTime<Utc>> {
    let doc: Map<String, Value> = serde_json::from_str(body).ok()?;
    ready_at(&doc, &version.to_string())
}

/// 비지 않은 선택 꾸러미 칸을 자기 것과 남의 것으로 가른다. 하나라도 남의 것이면 전부 Present다.
fn own_or_present(
    doc: &Map<String, Value>,
    package: &str,
    version: Exact3,
    entries: &Map<String, Value>,
) -> Optional {
    if entries.len() > OWN_MAX {
        return Optional::Present;
    }
    let mut own = Own::default();
    for (name, value) in entries {
        let entry = value
            .as_str()
            .and_then(|text| own_entry(package, version, name, text));
        match entry {
            None => return Optional::Present,
            Some(Entry::Piece(piece)) => own.pieces.push(piece),
            Some(Entry::Alias(alias)) => {
                // 두 이름이 같은 버전을 가리키면 한 번만 싣는다.
                if own.aliases.iter().all(|have| have.version != alias) {
                    let at = ready_at(doc, &alias);
                    own.aliases.push(Alias { version: alias, at });
                }
            }
        }
    }
    Optional::Own(own)
}

/// package의 npm 레지스트리 문서에서 버전마다의 선택 꾸러미(optionalDependencies). 세 자리 숫자의 버전만 싣는다.
/// 문서를 풀 수 없거나 `versions`가 객체가 아니면 빈 목록.
pub fn npm_optional(body: &str, package: &str) -> Vec<(Exact3, Optional)> {
    let Ok(Value::Object(doc)) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(Value::Object(versions)) = doc.get("versions") else {
        return Vec::new();
    };
    let of = |version: Exact3, meta: &Value| {
        // 자리 자체가 객체가 아니면 칸이 "없음"으로 읽히지 않게 먼저 가른다.
        let Value::Object(meta) = meta else {
            return Optional::Unread;
        };
        match meta.get("optionalDependencies") {
            None => Optional::Absent,
            Some(Value::Object(names)) if names.is_empty() => Optional::Absent,
            Some(Value::Object(names)) => own_or_present(&doc, package, version, names),
            Some(_) => Optional::Unread,
        }
    };
    versions
        .iter()
        .filter_map(|(key, meta)| {
            let version = Exact3::parse(key)?;
            Some((version, of(version, meta)))
        })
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
        let got = npm_optional(&body, "demo-tool");
        let of = |version: &str| {
            got.iter()
                .find(|(have, _)| *have == v(version))
                .map(|(_, optional)| optional.clone())
        };
        assert_eq!(of("3.1.0"), Some(Optional::Absent)); // 칸 없음
        assert_eq!(of("3.1.1"), Some(Optional::Absent)); // 빈 칸
        assert_eq!(of("3.1.2"), Some(Optional::Present));
        for odd in ["3.1.3", "3.1.4", "3.1.5", "3.1.6"] {
            assert_eq!(of(odd), Some(Optional::Unread), "{odd}");
        }
        assert_eq!(got.len(), 7); // 세 자리 숫자가 아닌 열쇠는 싣지 않는다
        for broken in ["{", "{}", r#"{"versions": []}"#, r#"{"versions": null}"#] {
            assert!(npm_optional(broken, "demo-tool").is_empty(), "{broken}");
        }
    }

    // 설계 4.1절의 본보기 표 그대로다.
    #[test]
    fn own_entry_follows_the_design_table() {
        let alias = |text: &str| Some(Entry::Alias(text.to_string()));
        let piece = |text: &str| Some(Entry::Piece(text.to_string()));
        for (package, name, text, want) in [
            (
                "@demo/tool",
                "@demo/tool-plat",
                "npm:@demo/tool@3.1.1-plat",
                alias("3.1.1-plat"),
            ),
            (
                "@demo/tool",
                "@demo/tool-plat",
                "3.1.1",
                piece("@demo/tool-plat"),
            ),
            ("@demo/tool", "@demo/tool-plat", "^3.1.1", None),
            ("@demo/tool", "@demo/tool-plat", "3.1.0", None),
            (
                "@demo/tool",
                "@demo/tool-plat",
                "npm:@demo/other@3.1.1-plat",
                None,
            ),
            ("@demo/tool", "demo-dep", "3.1.1", None),
            ("@demo/tool", "@demo/toolbox", "3.1.1", None),
            ("demo-tool", "demo-tool-plat", "3.1.1", None),
            (
                "demo-tool",
                "demo-tool-plat",
                "npm:demo-tool@3.1.1-plat",
                alias("3.1.1-plat"),
            ),
            // 항목의 이름은 별칭에서 보지 않는다
            (
                "@demo/tool",
                "demo-any",
                "npm:@demo/tool@3.1.1-plat.x64",
                alias("3.1.1-plat.x64"),
            ),
            // 본체 자신, 다른 버전의 별칭, 꼬리가 없는 것
            (
                "@demo/tool",
                "@demo/tool-plat",
                "npm:@demo/tool@3.1.1",
                None,
            ),
            (
                "@demo/tool",
                "@demo/tool-plat",
                "npm:@demo/tool@3.1.10-plat",
                None,
            ),
            (
                "@demo/tool",
                "@demo/tool-plat",
                "npm:@demo/tool@3.1.1-",
                None,
            ),
            ("@demo/tool", "@demo/tool-", "3.1.1", None),
            ("@demo/tool", "@demo/tool", "3.1.1", None),
            ("@demo/tool", "@other/tool-plat", "3.1.1", None),
            ("@demo/tool", "@demo/tool-plat", " 3.1.1", None),
            ("@demo/tool", "@demo/tool-plat", "", None),
        ] {
            assert_eq!(
                own_entry(package, v("3.1.1"), name, text),
                want,
                "{package} {name} {text}"
            );
        }
    }

    #[test]
    fn odd_letters_in_a_tail_are_not_own() {
        for tail in [
            "Plat", "a_b", "a b", "a*", "a,b", "a/b", "a@b", "a+b", "가", "a\n",
        ] {
            let name = format!("@demo/tool-{tail}");
            assert_eq!(
                own_entry("@demo/tool", v("3.1.1"), &name, "3.1.1"),
                None,
                "{tail:?}"
            );
            let text = format!("npm:@demo/tool@3.1.1-{tail}");
            assert_eq!(
                own_entry("@demo/tool", v("3.1.1"), "demo-any", &text),
                None,
                "{tail:?}"
            );
        }
        // 점은 별칭의 꼬리에만 된다
        assert_eq!(
            own_entry("@demo/tool", v("3.1.1"), "@demo/tool-a.b", "3.1.1"),
            None
        );
    }

    // npm이 다른 버전으로 읽을 수 있는 꼴(빈 토막, 0으로 시작하는 숫자 토막)의 별칭은 자기 것이 아니다.
    #[test]
    fn an_alias_tail_takes_only_plain_version_parts() {
        let of = |tail: &str| {
            let text = format!("npm:@demo/tool@3.1.1-{tail}");
            own_entry("@demo/tool", v("3.1.1"), "demo-any", &text)
        };
        for tail in ["0", "0a", "a.0", "darwin-arm64", "1"] {
            let want = Some(Entry::Alias(format!("3.1.1-{tail}")));
            assert_eq!(of(tail), want, "{tail}");
        }
        let taken: Vec<&str> = ["01", "1.02", "a..b", ".a", "a."]
            .into_iter()
            .filter(|tail| of(tail).is_some())
            .collect();
        assert!(taken.is_empty(), "별칭으로 받은 꼬리: {taken:?}");
        // 조각의 꼬리는 버전이 아니라 이름이라 이 규칙을 보지 않는다
        assert_eq!(
            own_entry("@demo/tool", v("3.1.1"), "@demo/tool-01", "3.1.1"),
            Some(Entry::Piece("@demo/tool-01".into()))
        );
    }

    const PLAT_AT: &str = "2026-12-20T00:00:00Z";

    // rest의 versions와 time에 3.1.1의 선택 꾸러미 칸(entries)을 더한 문서에서 3.1.1의 답을 낸다.
    fn optional_in(package: &str, entries: Value, rest: Value) -> Optional {
        let mut doc = rest;
        doc["versions"]["3.1.1"]["optionalDependencies"] = entries;
        npm_optional(&doc.to_string(), package)
            .into_iter()
            .find(|(have, _)| *have == v("3.1.1"))
            .map(|(_, optional)| optional)
            .unwrap()
    }

    // 별칭 하나와 조각 둘
    fn mixed_entries() -> Value {
        json!({
            "@demo/tool-any": "npm:@demo/tool@3.1.1-plat",
            "@demo/tool-plat": "3.1.1",
            "@demo/tool-plat2": "3.1.1",
        })
    }

    // 별칭의 버전이 meta로 올라와 있는 나머지 문서
    fn plat_place(meta: Value) -> Value {
        json!({"versions": {"3.1.1-plat": meta}, "time": {"3.1.1-plat": PLAT_AT}})
    }

    // 별칭 하나뿐인 문서에서 그 별칭의 나온 때
    fn alias_at(rest: Value) -> Option<DateTime<Utc>> {
        let entries = json!({"@demo/tool-any": "npm:@demo/tool@3.1.1-plat"});
        match optional_in("@demo/tool", entries, rest) {
            Optional::Own(own) => {
                assert_eq!((own.aliases.len(), own.pieces.len()), (1, 0));
                assert_eq!(own.aliases[0].version, "3.1.1-plat");
                own.aliases[0].at
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn own_entries_are_carried_with_their_versions_and_times() {
        let want = Optional::Own(Own {
            aliases: vec![Alias {
                version: "3.1.1-plat".into(),
                at: Some(at(PLAT_AT)),
            }],
            pieces: vec!["@demo/tool-plat".into(), "@demo/tool-plat2".into()],
        });
        let mut entries = mixed_entries();
        assert_eq!(
            optional_in("@demo/tool", entries.clone(), plat_place(json!({}))),
            want
        );
        // 두 이름이 같은 별칭 버전을 가리키면 한 번만 싣는다
        entries["demo-any"] = json!("npm:@demo/tool@3.1.1-plat");
        assert_eq!(
            optional_in("@demo/tool", entries, plat_place(json!({}))),
            want
        );
    }

    #[test]
    fn one_foreign_entry_closes_all() {
        for odd in [json!("3.1.1"), json!(1), json!(null), json!({})] {
            let mut entries = mixed_entries();
            entries["demo-dep"] = odd.clone();
            assert_eq!(
                optional_in("@demo/tool", entries, plat_place(json!({}))),
                Optional::Present,
                "{odd}"
            );
        }
        // 이름은 자기 조각의 꼴이고 값만 글이 아니어도 같다
        for odd in [json!(1), json!(null), json!({})] {
            let mut entries = mixed_entries();
            entries["@demo/tool-plat3"] = odd.clone();
            assert_eq!(
                optional_in("@demo/tool", entries, plat_place(json!({}))),
                Optional::Present,
                "{odd}"
            );
        }
    }

    #[test]
    fn thirty_two_entries_pass_and_thirty_three_close() {
        let pieces = |count: usize| -> Value {
            (0..count)
                .map(|i| (format!("@demo/tool-p{i}"), json!("3.1.1")))
                .collect::<Map<String, Value>>()
                .into()
        };
        match optional_in("@demo/tool", pieces(32), json!({})) {
            Optional::Own(own) => {
                assert_eq!(own.pieces.len(), OWN_MAX);
                assert!(own.aliases.is_empty());
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            optional_in("@demo/tool", pieces(33), json!({})),
            Optional::Present
        );
        let mut with_alias = pieces(32);
        with_alias["demo-any"] = json!("npm:@demo/tool@3.1.1-plat");
        assert_eq!(
            optional_in("@demo/tool", with_alias, plat_place(json!({}))),
            Optional::Present
        );
    }

    // 32개는 같은 버전을 가리키는 별칭의 겹침을 걷기 전에 센다.
    #[test]
    fn thirty_three_names_of_one_alias_close() {
        let names = |count: usize| -> Value {
            (0..count)
                .map(|i| (format!("demo-n{i}"), json!("npm:@demo/tool@3.1.1-plat")))
                .collect::<Map<String, Value>>()
                .into()
        };
        match optional_in("@demo/tool", names(32), plat_place(json!({}))) {
            Optional::Own(own) => assert_eq!((own.aliases.len(), own.pieces.len()), (1, 0)),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            optional_in("@demo/tool", names(33), plat_place(json!({}))),
            Optional::Present
        );
    }

    #[test]
    fn an_alias_is_ready_only_with_its_place_and_time() {
        for (case, rest) in [
            (
                "versions에만 있음",
                json!({"versions": {"3.1.1-plat": {}}, "time": {}}),
            ),
            ("time 칸이 없음", json!({"versions": {"3.1.1-plat": {}}})),
            ("time에만 있음", json!({"time": {"3.1.1-plat": PLAT_AT}})),
            (
                "때가 읽히지 않음",
                json!({"versions": {"3.1.1-plat": {}}, "time": {"3.1.1-plat": "yesterday"}}),
            ),
            ("자리가 객체가 아님", plat_place(json!("odd"))),
            (
                "자기 선택 꾸러미가 있음",
                plat_place(json!({"optionalDependencies": {"demo-dep": "1"}})),
            ),
            ("null", plat_place(json!({"optionalDependencies": null}))),
            ("배열", plat_place(json!({"optionalDependencies": []}))),
            (
                "글",
                plat_place(json!({"optionalDependencies": "demo-dep"})),
            ),
        ] {
            assert_eq!(alias_at(rest), None, "{case}");
        }
        for meta in [json!({}), json!({"optionalDependencies": {}})] {
            assert_eq!(
                alias_at(plat_place(meta.clone())),
                Some(at(PLAT_AT)),
                "{meta}"
            );
        }
    }

    // 별칭의 자리의 field 칸이 비지 않았으면 닫히고, 본체의 자리에 있는 것은 보지 않는다.
    fn assert_field_closes_only_the_alias(field: &str) {
        for odd in [
            json!({"demo-dep": "1.0.0"}),
            json!(null),
            json!([]),
            json!("demo-dep"),
        ] {
            assert_eq!(
                alias_at(plat_place(json!({field: odd.clone()}))),
                None,
                "{field} {odd}"
            );
        }
        for meta in [json!({}), json!({field: {}})] {
            assert_eq!(
                alias_at(plat_place(meta.clone())),
                Some(at(PLAT_AT)),
                "{meta}"
            );
        }
        let mut rest = plat_place(json!({}));
        rest["versions"]["3.1.1"] = json!({field: {"demo-dep": "1.0.0"}});
        assert_eq!(alias_at(rest), Some(at(PLAT_AT)), "본체의 {field}");
    }

    #[test]
    fn an_alias_with_dependencies_is_not_ready() {
        assert_field_closes_only_the_alias("dependencies");
    }

    #[test]
    fn an_alias_with_peer_dependencies_is_not_ready() {
        assert_field_closes_only_the_alias("peerDependencies");
    }

    #[test]
    fn npm_ready_at_needs_the_place_and_the_time_of_that_version() {
        let when = "2026-12-18T00:00:00Z";
        let doc =
            |meta: Value| json!({"versions": {"3.1.1": meta}, "time": {"3.1.1": when}}).to_string();
        let ready = |body: &str| npm_ready_at(body, v("3.1.1"));
        assert_eq!(ready(&doc(json!({}))), Some(at(when)));
        assert_eq!(
            ready(&doc(json!({"optionalDependencies": {}}))),
            Some(at(when))
        );
        // 거둬들였다는 표시와 latest는 보지 않는다
        assert_eq!(ready(&doc(json!({"deprecated": "demo"}))), Some(at(when)));
        // latest가 그 버전보다 낮아도 읽힌다
        let low_latest = json!({
            "dist-tags": {"latest": "3.1.0"},
            "versions": {"3.1.1": {}},
            "time": {"3.1.1": when},
        });
        assert_eq!(ready(&low_latest.to_string()), Some(at(when)));
        let empty = json!({"dependencies": {}, "optionalDependencies": {}, "peerDependencies": {}});
        assert_eq!(ready(&doc(empty)), Some(at(when)));
        for own in [
            json!({"demo-dep": "1"}),
            json!(null),
            json!([]),
            json!("odd"),
        ] {
            // 꼭 기대는 꾸러미가 갓 나온 것이면 npm이 조각을 통째로 조용히 뺀다(peer 쪽은 재지 않아 닫아 둔다)
            for field in ["optionalDependencies", "dependencies", "peerDependencies"] {
                assert_eq!(ready(&doc(json!({field: own}))), None, "{field} {own}");
            }
        }
        assert_eq!(npm_ready_at(&doc(json!({})), v("3.1.2")), None);
        for broken in [
            "{",
            "[]",
            "{}",
            r#"{"versions":{"3.1.1":{}}}"#,
            r#"{"time":{"3.1.1":"2026-12-18T00:00:00Z"}}"#,
            r#"{"versions":{"3.1.1":{}},"time":{"3.1.1":"odd"}}"#,
            r#"{"versions":{"3.1.1":"odd"},"time":{"3.1.1":"2026-12-18T00:00:00Z"}}"#,
        ] {
            assert_eq!(ready(broken), None, "{broken}");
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
