// 프로그램 줄(이름, 상태, 버전, 읽은 파일과 설치 방법)의 타입과, `--version` 출력에서 버전을 찾는 함수입니다.
// 줄은 점검이 장비를 읽은 답을 바꿔 만듭니다(check::device_section). 장비의 줄은 그 장비의 구분인 보고서에만 들어갑니다.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::report::{Install, InstallKind, NoUpdateReason, OtherCopy, ProgramProblem};

// 프로그램 하나의 상태입니다. 규칙(rules/program.rs)이 정하고, 화면의 프로그램 표가 그대로 보여 줍니다.
// JSON에서는 "eol", "major"처럼 씁니다. Default는 규칙을 돌리기 전의 Unknown입니다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum ProgramStatus {
    // 지원이 끝났습니다.
    Eol,
    // 메이저 버전이 뒤처졌습니다.
    Major,
    // 마이너·패치가 뒤처졌습니다.
    Behind,
    Latest,
    // 최신 버전을 모르거나 버전을 비교할 수 없습니다.
    #[default]
    Unknown,
    // 없음: 그 장비에서 프로그램 파일을 찾지 못했습니다. 이름과 상태만 있고 나머지 칸은 null입니다.
    Absent,
    // 읽지 못함: 까닭은 problem이고, 모르면 null입니다.
    Unread,
}

// 지원이 끝난 줄의 ended 칸에 들어가는 값입니다. 규칙(rules/program.rs)이 채웁니다.
// on과 newest는 모르면 칸을 빼지 않고 null로 적습니다.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProgramEnded {
    // 깔린 버전이 든 계열의 이름입니다. ("27", "3.9")
    pub cycle: String,
    // 그 계열의 지원이 끝난 날입니다. (YYYY-MM-DD) 날짜 없이 끝났다고만 알면 null입니다.
    pub on: Option<String>,
    // 그 제품에서 지원 중인 가장 새 버전입니다. 모르면 null입니다.
    pub newest: Option<String>,
}

// 설치 버전이 읽어 온 최신보다 높은 줄의 aheadOf 칸에 들어가는 낱말입니다. 그 최신을 읽은 곳을 말하고, 규칙(rules/program.rs)이 채웁니다.
// JSON에서는 "npm", "github", "endoflife", "item"으로 씁니다. 패키지와 저장소의 이름, 설정에 적은 글은 싣지 않습니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum AheadOf {
    Npm,
    // GitHub 릴리스입니다.
    Github,
    // 지원 기간 정보(endoflife.date)입니다.
    Endoflife,
    // 그 항목에 적은 곳입니다. 읽는 곳을 적어 두었다는 것만 알립니다.
    Item,
}

// 그 줄을 이 장비에서 system-ops가 올릴 수 있는지입니다(프로그램 줄의 updatable). update의 고르기와 같은 함수(update::able::updatable)가 채웁니다.
// 올리지 못하면 까닭 낱말을 두고, 일곱 까닭에 없는 갈래(꾸러미 이름이 장비로 보낼 수 없는 꼴)는 낱말 없이 적습니다.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Updatable {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub why: Option<NoUpdateReason>,
}

// 장비 구역의 프로그램 한 줄입니다. 값이 없는 칸도 null로 적습니다. 끝의 다섯 칸(ended, aheadOf, updatable, latestMissed, vulnMissed)만 값이 있을 때만 적습니다.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProgramVersion {
    pub name: String,
    // 상태입니다. 버전을 읽은 줄을 Unknown으로 두었다가 규칙이 채우고, absent·unread 줄은 읽을 때 정합니다.
    pub status: ProgramStatus,
    // 버전을 읽지 못한 까닭입니다. unread 줄에만 있고, 까닭을 모르면 null입니다.
    pub problem: Option<ProgramProblem>,
    // 읽은 버전입니다. absent 줄에서는 null입니다. unread 줄에서는 합치기가 지난 점검의 값을 채웁니다(없으면 null).
    pub version: Option<String>,
    // 알려진 최신 버전입니다.
    pub latest: Option<String>,
    // 그 버전을 읽은 때입니다.
    pub read_at: Option<DateTime<Utc>>,
    // 읽은 프로그램 파일입니다. 홈 폴더는 ~로 적습니다.
    pub file: Option<String>,
    // 실제 파일입니다. file과 같거나 모르면 null입니다.
    pub real: Option<String>,
    // 설치 방법입니다.
    pub install: Option<Install>,
    // PATH에서 이 파일보다 뒤에 있는 다른 사본입니다.
    pub others: Vec<OtherCopy>,
    // 지원이 끝난 계열과 끝난 날, 지원 중인 가장 새 버전입니다. 등록한 장비의 줄 가운데 상태가 eol인 줄에만 있고,
    // 없으면 칸째 적지 않습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ended: Option<ProgramEnded>,
    // 설치 버전이 읽어 온 최신(latest)보다 높을 때 그 최신을 읽은 곳입니다. 등록한 장비의 줄 가운데 상태가 latest인 줄에만 있고,
    // 없으면 칸째 적지 않습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ahead_of: Option<AheadOf>,
    // 이 장비에서 system-ops가 올릴 수 있는지입니다. 이번에 버전까지 읽혀 실제 경로를 아는 줄에만 있고(check::fill_updatable),
    // 읽지 못해 지난 값으로 채운 줄에는 잇지 않습니다. 없으면 칸째 적지 않습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub updatable: Option<Updatable>,
    // 읽는 곳은 있는데 이번 점검에서 최신을 얻지 못했을 때만 참입니다. 상태가 unknown이고 최신이 빈 줄에 규칙이 붙입니다.
    // 참일 때만 적고, 칸이 없는 보고서는 거짓으로 읽습니다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub latest_missed: bool,
    // 취약점을 이번 점검에서 다 확인하지 못했을 때만 참입니다(묻지 못함, 일부만 읽음). 아는 취약점이 있어도 참일 수 있습니다.
    // 버전을 읽지 못해 지난 줄의 값으로 채운 줄에서는 그 버전을 마지막으로 읽은 점검의 값입니다.
    // 참일 때만 적고, 칸이 없는 보고서는 거짓으로 읽습니다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub vuln_missed: bool,
}

impl ProgramVersion {
    // 이름과 상태만 정한 줄입니다. 나머지 칸은 None이고 others는 빈 목록입니다.
    // 줄을 만드는 곳은 모두 이것을 거쳐, 칸이 늘어도 고칠 곳이 이 함수 하나입니다.
    pub fn new(name: &str, status: ProgramStatus) -> ProgramVersion {
        ProgramVersion {
            name: name.to_string(),
            status,
            problem: None,
            version: None,
            latest: None,
            read_at: None,
            file: None,
            real: None,
            install: None,
            others: Vec::new(),
            ended: None,
            ahead_of: None,
            updatable: None,
            latest_missed: false,
            vuln_missed: false,
        }
    }

    // 줄의 설치 방법(install의 kind)입니다. 설치 방법이 없는 줄(없음 줄 등)은 None입니다.
    pub fn install_kind(&self) -> Option<InstallKind> {
        self.install.as_ref().map(|install| install.kind)
    }
}

// 시작 위치부터 이어지는 숫자 글자의 끝 위치(그 바로 뒤 칸)를 돌려줍니다.
fn digits_end(bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    end
}

// `--version` 출력에서 처음 나오는 `숫자.숫자(.숫자)` 글자를 찾습니다.
pub fn parse_version(raw: &str) -> Option<String> {
    version_span(raw).map(|(start, end)| raw[start..end].to_string())
}

// `--version` 출력에서 처음 나오는 `숫자.숫자(.숫자)`의 바이트 자리(시작, 끝)를 돌려줍니다.
// 바이트 단위로 훑습니다. 숫자 글자는 ASCII라서 잘라도 글자 경계가 깨지지 않습니다.
pub fn version_span(raw: &str) -> Option<(usize, usize)> {
    let bytes = raw.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        if !bytes[start].is_ascii_digit() {
            start += 1;
            continue;
        }
        let major_end = digits_end(bytes, start);
        // 첫 숫자 뒤에 `.숫자`가 있으면 버전입니다. 없으면 이 숫자 묶음은 건너뜁니다.
        if major_end < bytes.len() && bytes[major_end] == b'.' {
            let minor_start = major_end + 1;
            let minor_end = digits_end(bytes, minor_start);
            if minor_end > minor_start {
                // 세 번째 `.숫자`는 있을 때만 붙입니다.
                let mut end = minor_end;
                if end < bytes.len() && bytes[end] == b'.' {
                    let patch_end = digits_end(bytes, end + 1);
                    if patch_end > end + 1 {
                        end = patch_end;
                    }
                }
                return Some((start, end));
            }
        }
        start = major_end;
    }
    None
}

// 처음 나오는 버전 바로 뒤에 꼬리(`-rc.1`, `+build5`, `rc1`, `.1` 같은 것)가 붙었는지 봅니다(설계가 맡긴 것 결정 19).
// 꼬리가 아닌 것은 글의 끝, ASCII 공백, `,`·`(`·`)`, 그리고 다음이 끝이나 ASCII 공백인 `.`(문장의 마침표)뿐입니다.
// 그 밖의 글자는 무엇인지 몰라도 모두 꼬리로 봅니다(모르면 올리지 않습니다). 버전이 없으면 거짓입니다.
pub fn has_version_tail(raw: &str) -> bool {
    let Some((_, end)) = version_span(raw) else {
        return false;
    };
    let bytes = raw.as_bytes();
    match bytes.get(end) {
        None => false,
        Some(b) if b.is_ascii_whitespace() => false,
        Some(b',' | b'(' | b')') => false,
        Some(b'.') => bytes
            .get(end + 1)
            .is_some_and(|next| !next.is_ascii_whitespace()),
        Some(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions_from_real_world_outputs() {
        let cases = [
            ("2.1.312 (Claude Code)", "2.1.312"),
            ("codex-cli 0.164.0", "0.164.0"),
            ("v22.15.0", "22.15.0"),
            ("Python 3.13.3", "3.13.3"),
            ("git version 2.50.1 (Apple Git-155)", "2.50.1"),
            ("Docker version 29.1.2, build 890dcca", "29.1.2"),
            ("rustc 1.91.0 (f8297e351 2025-10-28)", "1.91.0"),
            ("gh version 2.83.0 (2026-01-01)", "2.83.0"),
        ];
        for (raw, want) in cases {
            assert_eq!(parse_version(raw).as_deref(), Some(want), "{raw}");
        }
        assert_eq!(parse_version("no digits"), None);
    }

    const TAILED: [&str; 8] = [
        "2.0.0-rc.1",
        "2.0.0+build5",
        "2.0.0rc1",
        "2.0.0_1",
        "2.0.0~beta",
        "2.0.0.1",
        "1.2.3-4",
        "claude 2.0.0-beta (Claude Code)",
    ];

    const PLAIN: [&str; 16] = [
        "2.0.0",
        "2.0.0\n",
        "2.0.0 (Claude Code)",
        "2.0.0,",
        "2.0.0)",
        "2.0.0.",
        "2.0.0\t",
        "2.0.0\r\n",
        "2.0.0\u{c}",
        "2.0.0(x)",
        "2.0.0.\n",
        "2.0.0. done",
        "v2.0.0",
        "Docker version 27.1.1, build 6312585",
        "git version 2.39.5 (Apple Git-154)",
        "no digits here",
    ];

    // 버전 바로 뒤에 무엇인지 모르는 글자가 온 글이다. 꼬리로 본다(모르면 올리지 않는다). parse_version은 모두 2.0.0을 뽑는다.
    // 세로 탭(\u{b})은 Rust의 ASCII 공백이 아니라 여기에 든다.
    const UNSURE: [&str; 11] = [
        "2.0.0:1",
        "2.0.0/1",
        "2.0.0@next",
        "2.0.0#g1a2b",
        "2.0.0=x",
        "2.0.0\u{3b2}",
        "2.0.0\u{2013}rc",
        "2.0.0.-rc",
        "2.0.0\u{fffd}",
        "2.0.0\u{1b}[0m",
        "2.0.0\u{b}",
    ];

    // 결정 19: 꼬리가 아닌 것은 글의 끝, ASCII 공백, `,`·`(`·`)`, `.` 다음이 끝이나 공백인 것뿐이다. 그 밖은 모르는 글자까지 모두 꼬리다.
    #[test]
    fn the_tail_rule_table() {
        for raw in TAILED {
            assert!(has_version_tail(raw), "{raw}");
        }
        for raw in PLAIN {
            assert!(!has_version_tail(raw), "{raw}");
        }
        for raw in UNSURE {
            assert!(has_version_tail(raw), "{raw:?}");
            assert_eq!(parse_version(raw).as_deref(), Some("2.0.0"), "{raw:?}");
        }
    }

    // 버전을 찾는 자리를 뽑아내도 parse_version이 돌려주는 값은 그대로다.
    #[test]
    fn parse_version_gives_what_it_gave() {
        let want = [
            "2.0.0", "2.0.0", "2.0.0", "2.0.0", "2.0.0", "2.0.0", "1.2.3", "2.0.0",
        ];
        for (raw, want) in TAILED.iter().zip(want) {
            assert_eq!(parse_version(raw).as_deref(), Some(want), "{raw}");
        }
        let want = [
            Some("2.0.0"),
            Some("2.0.0"),
            Some("2.0.0"),
            Some("2.0.0"),
            Some("2.0.0"),
            Some("2.0.0"),
            Some("2.0.0"),
            Some("2.0.0"),
            Some("2.0.0"),
            Some("2.0.0"),
            Some("2.0.0"),
            Some("2.0.0"),
            Some("2.0.0"),
            Some("27.1.1"),
            Some("2.39.5"),
            None,
        ];
        for (raw, want) in PLAIN.iter().zip(want) {
            assert_eq!(parse_version(raw).as_deref(), want, "{raw}");
        }
        // 자리는 바이트로 잰다(앞에 한글이 있어도 그 자리에서 자른 글이 버전이다).
        let raw = "데모 2.0.0-rc";
        let (start, end) = version_span(raw).unwrap();
        assert_eq!(&raw[start..end], "2.0.0");
    }

    // 없음 줄은 이름과 상태만 있고 나머지 칸은 null(others는 빈 목록)로 씁니다. 없어진 상태 missing은 읽지 않습니다.
    #[test]
    fn an_absent_row_has_only_a_name_and_a_status() {
        let row = ProgramVersion::new("demo-gone", ProgramStatus::Absent);
        let json = serde_json::to_value(&row).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"name": "demo-gone", "status": "absent", "problem": null, "version": null,
            "latest": null, "readAt": null, "file": null, "real": null, "install": null, "others": []})
        );
        assert_eq!(serde_json::from_value::<ProgramVersion>(json).unwrap(), row);
        assert_eq!(
            serde_json::to_value(ProgramStatus::Unread).unwrap(),
            "unread"
        );
        assert!(serde_json::from_str::<ProgramStatus>(r#""missing""#).is_err());
    }

    // 생성자는 이름과 상태만 채우고 버전과 최신 버전은 비워 둡니다.
    #[test]
    fn new_fills_only_the_name_and_the_status() {
        let row = ProgramVersion::new("demo-cli", ProgramStatus::Major);
        assert_eq!(row.name, "demo-cli");
        assert_eq!(row.status, ProgramStatus::Major);
        assert_eq!(row.version, None);
        assert_eq!(row.latest, None);
    }

    #[test]
    fn ended_and_ahead_of_are_written_only_when_set() {
        let plain =
            serde_json::to_value(ProgramVersion::new("demo-cli", ProgramStatus::Latest)).unwrap();
        assert!(
            plain.get("ended").is_none() && plain.get("aheadOf").is_none(),
            "{plain}"
        );
        assert_eq!(plain.as_object().unwrap().len(), 10);

        let mut row = ProgramVersion::new("docker", ProgramStatus::Eol);
        row.ended = Some(ProgramEnded {
            cycle: "27".into(),
            on: None,
            newest: None,
        });
        let json = serde_json::to_value(&row).unwrap();
        assert_eq!(
            json["ended"],
            serde_json::json!({ "cycle": "27", "on": null, "newest": null })
        );
        assert!(json.get("aheadOf").is_none(), "{json}");
        assert_eq!(serde_json::from_value::<ProgramVersion>(json).unwrap(), row);

        let words = [
            (AheadOf::Npm, "npm"),
            (AheadOf::Github, "github"),
            (AheadOf::Endoflife, "endoflife"),
            (AheadOf::Item, "item"),
        ];
        for (word, text) in words {
            let mut row = ProgramVersion::new("demo-cli", ProgramStatus::Latest);
            row.ahead_of = Some(word);
            let json = serde_json::to_value(&row).unwrap();
            assert_eq!(json["aheadOf"], text);
            assert!(json.get("ended").is_none(), "{json}");
        }
        // 칸이 없는 줄(지난 보고서)은 그대로 읽힙니다.
        let old: ProgramVersion = serde_json::from_value(plain).unwrap();
        assert_eq!((old.ended, old.ahead_of), (None, None));
    }

    #[test]
    fn latest_missed_is_written_only_when_true() {
        let plain =
            serde_json::to_value(ProgramVersion::new("gh", ProgramStatus::Unknown)).unwrap();
        assert!(plain.get("latestMissed").is_none(), "{plain}");
        assert_eq!(plain.as_object().unwrap().len(), 10);
        let mut row = ProgramVersion::new("gh", ProgramStatus::Unknown);
        row.latest_missed = true;
        let json = serde_json::to_value(&row).unwrap();
        assert_eq!(json["latestMissed"], true);
        assert_eq!(serde_json::from_value::<ProgramVersion>(json).unwrap(), row);
        // 칸이 없는 줄(고치기 전의 보고서)은 거짓으로 읽힙니다.
        let old: ProgramVersion = serde_json::from_value(plain).unwrap();
        assert!(!old.latest_missed);
        // 7단계의 실행 파일처럼 모르는 칸이 있어도 줄을 읽습니다(새 보고서를 옛 실행 파일이 읽는 것의 대리).
        let mut newer = serde_json::to_value(&row).unwrap();
        newer["demoNewField"] = serde_json::json!(true);
        assert!(serde_json::from_value::<ProgramVersion>(newer).is_ok());
    }

    #[test]
    fn vuln_missed_is_written_only_when_true() {
        let row = |vuln_missed| ProgramVersion {
            latest_missed: true,
            vuln_missed,
            ..ProgramVersion::new("codex", ProgramStatus::Unknown)
        };
        for (missed, tail) in [
            (true, r#","latestMissed":true,"vulnMissed":true}"#),
            (false, r#","others":[],"latestMissed":true}"#),
        ] {
            let text = serde_json::to_string(&row(missed)).unwrap();
            assert!(text.ends_with(tail), "{text}");
            // 칸이 없는 줄(고치기 전의 보고서)은 거짓으로 읽힙니다.
            let read: ProgramVersion = serde_json::from_str(&text).unwrap();
            assert_eq!(read, row(missed));
        }
    }

    #[test]
    fn a_row_without_the_field_writes_no_updatable_key() {
        let plain =
            serde_json::to_value(ProgramVersion::new("demo-cli", ProgramStatus::Latest)).unwrap();
        assert!(plain.get("updatable").is_none(), "{plain}");
        assert_eq!(plain.as_object().unwrap().len(), 10);
        let old: ProgramVersion = serde_json::from_value(plain).unwrap();
        assert_eq!(old.updatable, None);
    }

    #[test]
    fn a_row_with_the_field_reads_and_writes_back_the_same() {
        for (field, json) in [
            (
                Updatable {
                    ok: true,
                    why: None,
                },
                serde_json::json!({"ok": true}),
            ),
            (
                Updatable {
                    ok: false,
                    why: Some(NoUpdateReason::Method),
                },
                serde_json::json!({"ok": false, "why": "method"}),
            ),
        ] {
            let mut row = ProgramVersion::new("demo-cli", ProgramStatus::Latest);
            row.updatable = Some(field);
            let written = serde_json::to_value(&row).unwrap();
            assert_eq!(written["updatable"], json);
            assert_eq!(
                serde_json::from_value::<ProgramVersion>(written).unwrap(),
                row
            );
        }
    }

    // 이 실행 파일이 모르는 까닭 낱말은 받아 주는 낱말로 읽습니다.
    #[test]
    fn a_why_this_build_does_not_know_reads_as_unknown() {
        let field: Updatable =
            serde_json::from_value(serde_json::json!({"ok": false, "why": "later"})).unwrap();
        assert_eq!(field.why, Some(NoUpdateReason::Unknown));
    }
}
