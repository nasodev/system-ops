// 점검 결과(finding)와 범위·등급 같은 공통 타입 모음입니다.
// 이 파일의 타입은 여러 모듈이 함께 씁니다.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::collect::lockfile::Ecosystem;

// 리포트 JSON 형식 버전입니다. 판이 다른 보고서는 읽지 않고 없는 것으로 봅니다. (report::read_report)
// v3: 프로젝트 판정(verdict), 프로그램 상태(status), 그룹·장비별 점검 시각, 범위별 조회 기록
//     서버 보고서(server.json)의 칸(server, github, autoUpdates, snapshotAt)도 v3 안에서 기본값과 함께 더했습니다.
//     네 칸은 7단계에서 판 번호를 올리지 않고 뺐습니다. 옛 보고서에 남아 있으면 건너뛰어 읽습니다.
// v4: 그룹이 빠지고 프로젝트 단위가 됐습니다. 프로젝트 줄마다 점검 시각(checkedAt)과 점검하지 못한 까닭(skipped)이 있습니다.
// v5: 폴더 대신 받아 둔 기준 가지를 읽습니다. git 요약에 무엇을 읽었는지(from)와 받아 온 때(fetchedAt)가 있고,
//     기준 가지를 읽을 수 없는 까닭 넷(baseNotFetched 등)이 점검하지 못한 까닭에 더해졌습니다.
// v6: 장비 항목. 플러그인 줄에서 sync가 빠지고 종류와 결과 이름이 바뀜
// v7: 장비 읽기. 맨 위의 programs·deviceCheckedAt 대신 장비마다 구역 하나(devices)가 생겼고, 프로그램 줄의 상태 missing이
//     absent·unread로 나뉘었으며, 플러그인 줄에 장비(device)가 붙고 플러그인 결과 이름에도 장비가 들어갔습니다.
//     장비 구역의 deploy(서버에 떠 있는 것)는 7단계에서 판 번호를 올리지 않고 더했습니다. 이 칸이 없는 보고서도 그대로 읽습니다.
// 결과의 fix는 9단계에서 판 번호를 올리지 않고 더했습니다. 없으면 쓰지 않고, 없는 보고서는 없는 것으로 읽습니다.
// 결과의 programVuln과 프로그램 줄의 vulnMissed도 판 번호를 올리지 않고 더했습니다. 없는 보고서는 없음과 거짓으로 읽습니다.
pub const SCHEMA_VERSION: u32 = 7;

// 점검 범위: 개인 데이터인지, 회사 데이터인지 구분합니다.
// derive: 여러 기능(복사, 비교, JSON 변환 등)을 컴파일러가 자동으로 만들어 줍니다.
// rename_all = "lowercase": JSON에서는 Personal을 "personal"로 씁니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Scope {
    Personal,
    Company,
}

// 장비 종류입니다. (TOML과 JSON에서는 "pc", "server")
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum DeviceKind {
    // 개발에 쓰는 PC
    Pc,
    // 프로젝트가 떠 있는 서버
    Server,
}

// 등급: 뒤에 있는 값일수록 큽니다 (Low < Urgent).
// PartialOrd, Ord: 등급끼리 크기를 비교할 수 있게 해 줍니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Severity {
    Low,
    Medium,
    High,
    Urgent,
}

// 메뉴: 결과가 어느 화면(프로그램, 플러그인, 프로젝트)에 속하는지 나타냅니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Menu {
    Program,
    Plugin,
    Project,
}

// 분류: 점검 항목의 종류입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Category {
    Inventory,
    Git,
    Secrets,
    Deploy,
    Version,
    Security,
    Server,
    Ops,
}

// 프로젝트 종류입니다. 기본값은 Internal입니다.
// #[default]: Default 트레이트를 derive할 때 기본으로 쓸 값을 표시합니다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ProjectKind {
    Service,
    #[default]
    Internal,
}

// 규칙 함수가 받는 프로젝트입니다. 결과 이름(`<종류>:<프로젝트>[/…]`)과 결과의 범위를 정하는 데 씁니다.
#[derive(Clone, Copy, Debug)]
pub struct ProjectRef<'a> {
    pub name: &'a str,
    pub scope: Scope,
}

// Fix.ids에 싣는 취약점 번호의 최대 수입니다. 넘친 수는 more_ids에 셉니다.
pub const MAX_FIX_IDS: usize = 50;

// 취약점 결과가 가리키는 패키지 하나와 고칠 버전입니다. lock 파일과 조회의 글 그대로이고, 글자 규칙은 목록을 짓는 쪽이 겁니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Fix {
    pub ecosystem: Ecosystem,
    // Package.name, Package.version, Package.source 그대로입니다.
    pub package: String,
    pub version: String,
    pub source: String,
    // 가장 높은 고칠 버전입니다. 고칠 버전이 하나도 없으면 없습니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fixed: Option<String>,
    // 고칠 버전이 없는 묶음이 섞여 있습니다.
    pub partial: bool,
    pub malicious: bool,
    // 취약점 번호(display_id) 전부를 정렬하고 겹침을 없앤 앞의 MAX_FIX_IDS개입니다.
    pub ids: Vec<String>,
    // 넘쳐 싣지 못한 번호의 수입니다. (JSON은 moreIds)
    pub more_ids: u32,
    // 지금 버전에서 고칠 버전까지의 크기입니다. 잴 수 없거나 숫자가 같으면 없습니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub size: Option<FixSize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum FixSize {
    Patch,
    Minor,
    Major,
}

// 프로그램의 취약점 결과(program.vuln:)가 싣는 셈입니다. 봇의 목록과 화면이 제목의 글을 풀지 않고 이 칸을 읽습니다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProgramVuln {
    pub count: u32,   // 취약점 묶음의 수
    pub unfixed: u32, // 고친 버전이 없는 묶음의 수
    // 고칠 버전입니다. 하나도 없으면 칸째 적지 않습니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fixed: Option<String>,
    pub mark: String, // 묶음의 표시(소문자 16진 8자). 다른 취약점이 생기면 달라집니다.
    pub malicious: bool, // 깔린 버전이 악성으로 알려졌는지
}

// 점검 결과 한 건입니다.
// Option<String>: 값이 있을 수도, 없을 수도 있는 문자열입니다 (없으면 None).
// Vec<String>: 여러 개의 문자열을 담는 목록입니다.
// DateTime<Utc>: UTC 기준 날짜와 시간입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Finding {
    pub id: String,
    pub scope: Scope,
    pub menu: Menu,
    pub severity: Severity,
    pub category: Category,
    pub project: Option<String>,
    pub host: Option<String>,
    pub title: String,
    pub detail: String,
    pub evidence: Vec<String>,
    pub suggestion: Option<String>,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    // vuln.package: 결과만 가집니다. 없으면 쓰지 않습니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fix: Option<Fix>,
    // program.vuln: 결과만 가집니다. 없으면 쓰지 않습니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub program_vuln: Option<ProgramVuln>,
}

impl Finding {
    // 새 결과를 만듭니다. 처음 발견한 시각과 마지막 확인 시각은 모두 now입니다.
    pub fn new(
        id: &str,
        scope: Scope,
        menu: Menu,
        severity: Severity,
        category: Category,
        title: &str,
        now: DateTime<Utc>,
    ) -> Finding {
        Finding {
            id: id.to_string(),
            scope,
            menu,
            severity,
            category,
            project: None,
            host: None,
            title: title.to_string(),
            detail: String::new(),
            evidence: Vec::new(),
            suggestion: None,
            first_seen: now,
            last_seen: now,
            fix: None,
            program_vuln: None,
        }
    }

    // 프로젝트 이름을 붙입니다.
    // self를 값으로 받아 돌려주므로 .with_detail(..) 식으로 이어 쓸 수 있습니다.
    pub fn with_project(mut self, project: &str) -> Finding {
        self.project = Some(project.to_string());
        self
    }

    #[allow(dead_code)] // 아직 detail을 채우는 규칙이 없음 (finding 틀의 일부로 남김)
    pub fn with_detail(mut self, detail: &str) -> Finding {
        self.detail = detail.to_string();
        self
    }

    pub fn with_evidence(mut self, evidence: Vec<String>) -> Finding {
        self.evidence = evidence;
        self
    }

    pub fn with_suggestion(mut self, suggestion: &str) -> Finding {
        self.suggestion = Some(suggestion.to_string());
        self
    }

    pub fn with_fix(mut self, fix: Fix) -> Finding {
        self.fix = Some(fix);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    #[test]
    fn severity_orders_from_low_to_urgent() {
        assert!(Severity::Urgent > Severity::High);
        assert!(Severity::High > Severity::Medium);
        assert!(Severity::Medium > Severity::Low);
    }

    #[test]
    fn finding_serializes_with_camel_case_and_lowercase_enums() {
        let now = Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap();
        let f = Finding::new(
            "git.token-in-remote:app",
            Scope::Personal,
            Menu::Project,
            Severity::Medium,
            Category::Git,
            "원격 주소에 토큰이 들어 있음",
            now,
        )
        .with_project("app");
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(v["firstSeen"], "2026-11-03T00:00:00Z");
        assert_eq!(v["lastSeen"], "2026-11-03T00:00:00Z");
        assert_eq!(v["scope"], "personal");
        assert_eq!(v["severity"], "medium");
        assert_eq!(v["menu"], "project");
        assert_eq!(v["category"], "git");
        assert!(v.get("group").is_none(), "{v}");
        assert_eq!(v["project"], "app");
    }

    #[test]
    fn project_kind_defaults_to_internal() {
        assert_eq!(ProjectKind::default(), ProjectKind::Internal);
    }

    // fix가 생기기 전의 판이 쓴 결과 하나입니다(키 열셋).
    const OLD: &str = r#"{"id":"vuln.package:app/npm/lodash@4.17.20","scope":"personal","menu":"project","severity":"high","category":"security","project":"app","host":null,"title":"demo","detail":"","evidence":[],"suggestion":null,"firstSeen":"2026-11-03T00:00:00Z","lastSeen":"2026-11-03T00:00:00Z"}"#;

    fn plain() -> Finding {
        Finding::new(
            "vuln.package:app/npm/lodash@4.17.20",
            Scope::Personal,
            Menu::Project,
            Severity::High,
            Category::Security,
            "demo",
            Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap(),
        )
        .with_project("app")
    }

    fn fix_all() -> Fix {
        Fix {
            ecosystem: Ecosystem::Npm,
            package: "lodash".into(),
            version: "4.17.20".into(),
            source: "web/package-lock.json".into(),
            fixed: Some("4.17.21".into()),
            partial: true,
            malicious: false,
            ids: vec!["GHSA-aaaa".into()],
            more_ids: 2,
            size: Some(FixSize::Patch),
        }
    }

    #[test]
    fn a_finding_without_fix_writes_no_fix_key() {
        assert_eq!(serde_json::to_string(&plain()).unwrap(), OLD);
    } // 옛 판의 글과 한 글자도 다르지 않다.

    #[test]
    fn an_old_finding_without_the_key_reads_with_none() {
        let read: Finding = serde_json::from_str(OLD).unwrap();
        assert_eq!((read.fix.is_none(), &read), (true, &plain()));
    }

    #[test]
    fn a_finding_with_a_key_this_build_does_not_know_still_reads() {
        let mut v = serde_json::to_value(plain().with_fix(fix_all())).unwrap();
        (v["demoLater"], v["fix"]["demoLater"]) =
            (serde_json::json!({ "a": 1 }), serde_json::json!("x"));
        assert_eq!(
            serde_json::from_value::<Finding>(v).unwrap(),
            plain().with_fix(fix_all())
        );
    }

    #[test]
    fn fix_reads_back_the_same() {
        let text = serde_json::to_string(&fix_all()).unwrap();
        assert_eq!(
            text,
            r#"{"ecosystem":"npm","package":"lodash","version":"4.17.20","source":"web/package-lock.json","fixed":"4.17.21","partial":true,"malicious":false,"ids":["GHSA-aaaa"],"moreIds":2,"size":"patch"}"#
        );
        assert_eq!(serde_json::from_str::<Fix>(&text).unwrap(), fix_all());
        let bare = Fix {
            fixed: None,
            size: None,
            ..fix_all()
        };
        let text = serde_json::to_string(&bare).unwrap();
        assert!(!text.contains("fixed") && !text.contains("size"), "{text}");
        assert_eq!(serde_json::from_str::<Fix>(&text).unwrap(), bare);
    }

    fn with_vuln(fixed: Option<&str>) -> Finding {
        Finding {
            program_vuln: Some(ProgramVuln {
                count: 3,
                unfixed: 1,
                fixed: fixed.map(str::to_string),
                mark: "0a1b2c3d".into(),
                malicious: false,
            }),
            ..plain()
        }
    }

    #[test]
    fn program_vuln_is_the_last_key_and_reads_back_the_same() {
        for (fixed, tail) in [
            (
                Some("0.180.1"),
                r#","programVuln":{"count":3,"unfixed":1,"fixed":"0.180.1","mark":"0a1b2c3d","malicious":false}}"#,
            ),
            (
                None,
                r#","programVuln":{"count":3,"unfixed":1,"mark":"0a1b2c3d","malicious":false}}"#,
            ),
        ] {
            let finding = with_vuln(fixed);
            let text = serde_json::to_string(&finding).unwrap();
            // 새 칸 앞까지는 칸이 없던 판의 글과 같습니다.
            assert_eq!(text, format!("{}{tail}", OLD.strip_suffix('}').unwrap()));
            assert_eq!(serde_json::from_str::<Finding>(&text).unwrap(), finding);
        }
    }
}
