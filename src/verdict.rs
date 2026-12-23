// 프로젝트 표의 업그레이드·보안 칸에 보일 판정입니다. 보고서를 만들 때 Rust가 정하고, 화면은 그대로 보여 줍니다.
// 판정 재료는 그 프로젝트의 finding과 스택·패키지 개수, 이번 점검의 조회 기록입니다.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::collect::manifest::StackInfo;
use crate::lookup::registry::registry_source;
use crate::lookup::{ENDOFLIFE, OSV};
use crate::model::Finding;
use crate::net::LookupStatus;
use crate::rules::framework::framework_ecosystem;
use crate::rules::runtime::is_pinned_source;

// 업그레이드 칸의 판정입니다. JSON에서는 "eol", "new-version"처럼 씁니다. (kebab-case: 낱말 사이에 `-`)
// Default: 판정 없이 읽은 예전(v2) 보고서의 프로젝트는 None(—)입니다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum UpgradeVerdict {
    // 지원이 끝난 런타임이 있습니다.
    Eol,
    // 프레임워크에 새 버전이 있습니다.
    NewVersion,
    // 런타임에 패치가 있습니다.
    Patch,
    Latest,
    // 필요한 버전 조회를 하지 못해 최신인지 모릅니다.
    Unverified,
    // 확인할 런타임·프레임워크가 없습니다. (Option의 None이 아니라 이 열거형의 값입니다)
    #[default]
    None,
}

// 보안 칸의 판정입니다.
// Default: 판정 없이 읽은 예전(v2) 보고서의 프로젝트는 Unverified이고, 이유(unverified_sources)가 비어 있습니다.
// 화면은 이유가 없는 Unverified를 판정하지 않은 것으로 보고 —로 보입니다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum SecurityVerdict {
    // 취약점이 있는 패키지가 있습니다.
    Vulns,
    // 찾은 취약점이 없습니다. (Option의 None이 아니라 이 열거형의 값입니다)
    None,
    // OSV에 물을 공개 패키지가 있는데 취약점 조회(osv)를 하지 못했습니다.
    #[default]
    Unverified,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectVerdict {
    pub upgrade: UpgradeVerdict,
    pub security: SecurityVerdict,
    // 판정이 unverified가 된 이유인 출처 이름입니다. 업그레이드 쪽(endoflife·레지스트리)이 먼저, osv가 마지막입니다.
    pub unverified_sources: Vec<String>,
}

// 프로젝트 하나의 판정을 정합니다. findings는 그 프로젝트의 결과, lookups는 이 보고서 범위의 조회 기록입니다.
// public_packages는 공개 패키지 수(전체 - 비공개)입니다. 비공개 패키지는 OSV에 묻지 않으므로 보안 판정에 넣지 않습니다.
pub fn project_verdict(
    findings: &[Finding],
    stack: &StackInfo,
    public_packages: u32,
    lookups: &[LookupStatus],
) -> ProjectVerdict {
    let has = |prefix: &str| findings.iter().any(|f| f.id.starts_with(prefix));
    let mut unverified_sources: Vec<String> = Vec::new();

    // 우선순위: 지원 종료 → 새 버전(프레임워크) → 패치(런타임) → 확인할 것 없음 → 확인 못 함 → 최신
    let upgrade = if has("runtime.eol:") {
        UpgradeVerdict::Eol
    } else if has("framework.outdated:") {
        UpgradeVerdict::NewVersion
    } else if has("runtime.patch:") {
        UpgradeVerdict::Patch
    } else if stack.runtimes.is_empty() && stack.frameworks.is_empty() {
        UpgradeVerdict::None
    } else {
        // finding이 없어도 필요한 버전 조회를 하지 못했다면 "최신"이 아니라 "확인 못 함"입니다.
        for source in upgrade_sources(stack) {
            if unavailable(lookups, source) {
                unverified_sources.push(source.to_string());
            }
        }
        if unverified_sources.is_empty() {
            UpgradeVerdict::Latest
        } else {
            UpgradeVerdict::Unverified
        }
    };

    // 찾은 취약점이 없을 때, OSV에 물을 공개 패키지가 있는데 조회를 못 했으면 "없음"이라고 말할 수 없습니다.
    // 비공개 패키지만 있으면 묻지 않았으니(이 범위는 osv를 쓰지 않음) 없음입니다. 비공개 개수는 vuln.unverifiable이 따로 알립니다.
    let security = if has("vuln.package:") {
        SecurityVerdict::Vulns
    } else if public_packages > 0 && unavailable(lookups, OSV) {
        unverified_sources.push(OSV.to_string());
        SecurityVerdict::Unverified
    } else {
        SecurityVerdict::None
    };

    ProjectVerdict {
        upgrade,
        security,
        unverified_sources,
    }
}

// 업그레이드 판정에 필요한 조회 출처입니다. 같은 출처는 한 번만, 처음 나온 순서대로 담습니다.
// - 버전이 고정된 파일에서 읽은 런타임이 있으면 endoflife (범위 표기 런타임은 묻지 않습니다)
// - 프레임워크마다 그 manifest 생태계의 레지스트리
fn upgrade_sources(stack: &StackInfo) -> Vec<&'static str> {
    let mut sources: Vec<&'static str> = Vec::new();
    if stack.runtimes.iter().any(|r| is_pinned_source(&r.source)) {
        sources.push(ENDOFLIFE);
    }
    for dep in &stack.frameworks {
        // and_then: 앞의 값이 있을 때만 다음 함수를 부릅니다. (생태계를 알 때만 레지스트리를 찾음)
        let registry = framework_ecosystem(&dep.source).and_then(registry_source);
        if let Some(registry) = registry
            && !sources.contains(&registry)
        {
            sources.push(registry);
        }
    }
    sources
}

// 출처를 쓸 수 없었는지 봅니다: 기록이 없거나 실패했거나 오프라인이라 건너뛴 경우입니다. (오프라인도 ok=false입니다)
fn unavailable(lookups: &[LookupStatus], source: &str) -> bool {
    !lookups.iter().any(|l| l.source == source && l.ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::manifest::{DepRef, Runtime, RuntimeRef};
    use crate::model::{Category, Menu, Scope, Severity};
    use crate::net::OFFLINE_ERROR;
    use chrono::{TimeZone, Utc};

    fn finding(id: &str) -> Finding {
        Finding::new(
            id,
            Scope::Personal,
            Menu::Project,
            Severity::Low,
            Category::Version,
            "테스트 결과",
            Utc.with_ymd_and_hms(2026, 11, 4, 0, 0, 0).unwrap(),
        )
        .with_project("app")
    }

    fn lookup(source: &str, ok: bool, error: Option<&str>) -> LookupStatus {
        LookupStatus {
            source: source.to_string(),
            ok,
            error: error.map(str::to_string),
            at: Utc.with_ymd_and_hms(2026, 11, 4, 0, 0, 0).unwrap(),
            cached: false,
        }
    }

    fn ok(source: &str) -> LookupStatus {
        lookup(source, true, None)
    }

    fn runtime(source: &str) -> RuntimeRef {
        RuntimeRef {
            runtime: Runtime::Node,
            version: "22".to_string(),
            source: source.to_string(),
        }
    }

    fn dep(source: &str) -> DepRef {
        DepRef {
            name: "demo-lib".to_string(),
            version: "1.0.0".to_string(),
            source: source.to_string(),
        }
    }

    fn stack(runtimes: Vec<RuntimeRef>, frameworks: Vec<DepRef>) -> StackInfo {
        StackInfo {
            runtimes,
            frameworks,
            lockfiles: Vec::new(),
        }
    }

    fn upgrade(
        findings: &[Finding],
        stack: &StackInfo,
        lookups: &[LookupStatus],
    ) -> UpgradeVerdict {
        project_verdict(findings, stack, 0, lookups).upgrade
    }

    #[test]
    fn upgrade_follows_eol_then_new_version_then_patch() {
        let st = stack(vec![runtime(".nvmrc")], vec![dep("package.json")]);
        let all = [ok("endoflife"), ok("npm")];
        let eol = finding("runtime.eol:app/nodejs-18");
        let new = finding("framework.outdated:app/next");
        let patch = finding("runtime.patch:app/nodejs-22.1.0");
        assert_eq!(
            upgrade(&[patch.clone(), new.clone(), eol], &st, &all),
            UpgradeVerdict::Eol
        );
        assert_eq!(
            upgrade(&[patch.clone(), new], &st, &all),
            UpgradeVerdict::NewVersion
        );
        assert_eq!(
            upgrade(std::slice::from_ref(&patch), &st, &all),
            UpgradeVerdict::Patch
        );
        // finding이 있으면 조회를 못 했어도 finding이 먼저입니다.
        assert_eq!(upgrade(&[patch], &st, &[]), UpgradeVerdict::Patch);
        assert_eq!(upgrade(&[], &st, &all), UpgradeVerdict::Latest);
    }

    #[test]
    fn upgrade_is_none_without_runtimes_or_frameworks() {
        // lock 파일만 있어도, 조회 기록이 전혀 없어도 확인할 것이 없으니 none입니다.
        let mut st = stack(Vec::new(), Vec::new());
        st.lockfiles.push("package-lock.json".to_string());
        let verdict = project_verdict(&[], &st, 0, &[]);
        assert_eq!(verdict.upgrade, UpgradeVerdict::None);
        assert!(verdict.unverified_sources.is_empty());
    }

    #[test]
    fn upgrade_is_unverified_when_endoflife_is_needed_but_unavailable() {
        let st = stack(vec![runtime("docker/Dockerfile.prod")], Vec::new());
        for lookups in [
            vec![lookup("endoflife", false, Some("시간 초과"))],
            vec![lookup("endoflife", false, Some(OFFLINE_ERROR))],
            // 기록이 없어도 조회하지 못한 것입니다.
            vec![ok("osv")],
        ] {
            let verdict = project_verdict(&[], &st, 0, &lookups);
            assert_eq!(verdict.upgrade, UpgradeVerdict::Unverified, "{lookups:?}");
            assert_eq!(verdict.unverified_sources, vec!["endoflife"]);
        }
        assert_eq!(
            upgrade(&[], &st, &[ok("endoflife")]),
            UpgradeVerdict::Latest
        );
    }

    #[test]
    fn range_runtime_sources_need_no_lookup_and_stay_latest() {
        // package.json engines·pyproject requires-python·composer php는 범위 표기라 endoflife로 묻지 않습니다.
        let st = stack(
            vec![
                runtime("web/package.json"),
                runtime("pyproject.toml"),
                runtime("composer.json"),
            ],
            Vec::new(),
        );
        assert_eq!(upgrade(&[], &st, &[]), UpgradeVerdict::Latest);
    }

    #[test]
    fn upgrade_is_unverified_when_the_framework_registry_is_unavailable() {
        let cases = [
            ("web/package.json", "npm"),
            ("pyproject.toml", "pypi"),
            ("requirements.txt", "pypi"),
            ("composer.json", "packagist"),
        ];
        for (source, registry) in cases {
            let st = stack(Vec::new(), vec![dep(source)]);
            let failed = [lookup(registry, false, Some("응답 오류 (500)"))];
            let verdict = project_verdict(&[], &st, 0, &failed);
            assert_eq!(verdict.upgrade, UpgradeVerdict::Unverified, "{source}");
            assert_eq!(verdict.unverified_sources, vec![registry], "{source}");
            assert_eq!(
                upgrade(&[], &st, &[ok(registry)]),
                UpgradeVerdict::Latest,
                "{source}"
            );
        }
        // 레지스트리를 모르는 manifest의 프레임워크는 묻지 않으니 최신으로 봅니다.
        let st = stack(Vec::new(), vec![dep("go.mod")]);
        assert_eq!(upgrade(&[], &st, &[]), UpgradeVerdict::Latest);
    }

    #[test]
    fn unverified_sources_list_each_missing_source_once_in_order() {
        let st = stack(
            vec![runtime(".nvmrc"), runtime(".node-version")],
            vec![
                dep("package.json"),
                dep("composer.json"),
                dep("web/package.json"),
            ],
        );
        let lookups = [ok("packagist")];
        let verdict = project_verdict(&[], &st, 3, &lookups);
        assert_eq!(verdict.upgrade, UpgradeVerdict::Unverified);
        assert_eq!(verdict.security, SecurityVerdict::Unverified);
        assert_eq!(verdict.unverified_sources, vec!["endoflife", "npm", "osv"]);
    }

    #[test]
    fn security_is_vulns_when_a_vulnerable_package_was_found() {
        let st = StackInfo::default();
        let vuln = finding("vuln.package:app/npm/left-pad@1.0.0");
        // 조회 일부가 실패했어도 찾은 취약점이 먼저입니다.
        let failed = [lookup("osv", false, Some("시간 초과"))];
        let verdict = project_verdict(&[vuln], &st, 5, &failed);
        assert_eq!(verdict.security, SecurityVerdict::Vulns);
        assert!(verdict.unverified_sources.is_empty());
    }

    #[test]
    fn security_is_unverified_only_when_public_packages_exist_and_osv_is_unavailable() {
        let st = StackInfo::default();
        // 첫 인자는 공개 패키지 수입니다.
        let security = |public: u32, lookups: &[LookupStatus]| {
            project_verdict(&[], &st, public, lookups).security
        };
        let offline = [lookup("osv", false, Some(OFFLINE_ERROR))];
        let failed = [lookup("osv", false, Some("응답 오류 (500)"))];
        assert_eq!(security(10, &offline), SecurityVerdict::Unverified);
        assert_eq!(security(10, &failed), SecurityVerdict::Unverified);
        assert_eq!(security(10, &[]), SecurityVerdict::Unverified);
        assert_eq!(
            project_verdict(&[], &st, 10, &failed).unverified_sources,
            vec!["osv"]
        );
        // 공개 패키지가 없으면 조회할 것이 없으니 없음입니다.
        assert_eq!(security(0, &failed), SecurityVerdict::None);
        assert_eq!(security(10, &[ok("osv")]), SecurityVerdict::None);
        // vuln.unverifiable(비공개 패키지 안내)은 취약점이 아닙니다.
        let note = finding("vuln.unverifiable:app");
        assert_eq!(
            project_verdict(&[note], &st, 10, &[ok("osv")]).security,
            SecurityVerdict::None
        );
    }

    #[test]
    fn security_is_none_when_every_package_is_private() {
        // 비공개 패키지는 OSV에 묻지 않으므로, 공개 패키지가 없는 범위는 osv를 쓰지 않아 기록도 없습니다.
        // 묻지 않은 것이라 "확인 못 함"이 아니라 없음입니다. (비공개 개수는 vuln.unverifiable 안내가 따로 보여 줍니다)
        let st = StackInfo::default();
        let verdict = project_verdict(&[], &st, 0, &[]);
        assert_eq!(verdict.security, SecurityVerdict::None);
        assert!(verdict.unverified_sources.is_empty());
    }

    #[test]
    fn verdict_json_uses_kebab_values_and_defaults_to_unjudged() {
        let verdict = ProjectVerdict {
            upgrade: UpgradeVerdict::NewVersion,
            security: SecurityVerdict::Vulns,
            unverified_sources: vec!["npm".to_string()],
        };
        assert_eq!(
            serde_json::to_value(&verdict).unwrap(),
            serde_json::json!({"upgrade": "new-version", "security": "vulns", "unverifiedSources": ["npm"]})
        );
        // 판정하지 않은 기본값: 업그레이드 none, 보안 unverified(이유 없음)
        assert_eq!(
            serde_json::to_value(ProjectVerdict::default()).unwrap(),
            serde_json::json!({"upgrade": "none", "security": "unverified", "unverifiedSources": []})
        );
    }
}
