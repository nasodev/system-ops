// 런타임 지원 종료와 패치 뒤처짐 규칙입니다. 버전이 고정된 파일에서 읽은 것만 판정합니다.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, NaiveDate, Utc};

use crate::collect::manifest::{RuntimeRef, StackInfo};
use crate::lookup::endoflife::{Cycle, EolDate, endoflife_product, find_cycle, is_ended};
use crate::model::{Category, Finding, Menu, ProjectRef, Severity};
use crate::versions::{compare_versions, version_parts};

// 런타임 하나(제품+버전)마다 종료 finding 하나, 패치 finding 하나까지 만듭니다.
// 등급 내림차순, 같은 등급은 id 순으로 돌려줍니다.
pub fn runtime_findings(
    project: &ProjectRef,
    stack: &StackInfo,
    cycles: &HashMap<String, Vec<Cycle>>,
    today: NaiveDate,
    now: DateTime<Utc>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    // 이미 다룬 (제품, 버전)입니다. 먼저 나온 source만 evidence에 씁니다.
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for runtime_ref in &stack.runtimes {
        if !is_pinned_source(&runtime_ref.source) {
            continue;
        }
        let product = endoflife_product(runtime_ref.runtime);
        let version = runtime_ref.version.as_str();
        // insert는 새로 넣었을 때만 true입니다. 이미 있으면 건너뜁니다.
        if !seen.insert((product.to_string(), version.to_string())) {
            continue;
        }
        let Some(product_cycles) = cycles.get(product) else {
            continue;
        };
        let Some(cycle) = find_cycle(product_cycles, version) else {
            continue;
        };
        let key = format!("{}/{product}-{version}", project.name);
        if is_ended(cycle, today) {
            let ended_on = match cycle.eol {
                EolDate::On(date) => date.to_string(),
                _ => "날짜 없음".to_string(),
            };
            let mut finding = base_finding(
                project,
                format!("runtime.eol:{key}"),
                Severity::High,
                "지원이 끝난 런타임을 씀",
                now,
            )
            .with_evidence(vec![format!(
                "{product} {version} ({}) 지원 종료 {ended_on}",
                runtime_ref.source
            )]);
            if let Some(latest) = suggested_latest(product_cycles, today) {
                finding =
                    finding.with_suggestion(&format!("지원 중인 버전으로 올리세요: {latest}"));
            }
            findings.push(finding);
        } else if let Some(finding) = patch_finding(project, &key, product, runtime_ref, cycle, now)
        {
            findings.push(finding);
        }
    }
    // 등급은 큰 쪽이 먼저, 같으면 id 오름차순입니다.
    findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
    findings
}

// 버전이 고정된 파일인지 봅니다. 경로의 마지막 조각(파일 이름)만 봅니다.
// package.json engines·pyproject requires-python·composer php는 범위 표기라서 제외합니다.
pub fn is_pinned_source(source: &str) -> bool {
    let file = source.rsplit('/').next().unwrap_or(source);
    file == "Dockerfile"
        || file.starts_with("Dockerfile.")
        || matches!(
            file,
            ".nvmrc" | ".node-version" | ".python-version" | "go.mod" | "ProjectVersion.txt"
        )
}

fn base_finding(
    project: &ProjectRef,
    id: String,
    severity: Severity,
    title: &str,
    now: DateTime<Utc>,
) -> Finding {
    Finding::new(
        &id,
        project.scope,
        Menu::Project,
        severity,
        Category::Version,
        title,
        now,
    )
    .with_project(project.name)
}

// 추천할 최신 버전입니다. 종료 안 된 cycle 중 lts가 있으면 lts끼리, 없으면 전체에서 가장 높은 cycle의 latest입니다.
fn suggested_latest(cycles: &[Cycle], today: NaiveDate) -> Option<&str> {
    let supported: Vec<&Cycle> = cycles.iter().filter(|c| !is_ended(c, today)).collect();
    let lts: Vec<&Cycle> = supported.iter().copied().filter(|c| c.lts).collect();
    let pool = if lts.is_empty() { supported } else { lts };
    // max_by: 비교 규칙(클로저)으로 가장 큰 것을 고릅니다. 비교할 수 없는 cycle 이름은 같은 것으로 봅니다.
    let best = pool
        .into_iter()
        .max_by(|a, b| compare_versions(&a.cycle, &b.cycle).unwrap_or(Ordering::Equal))?;
    best.latest.as_deref()
}

// 지원 중인 cycle인데 패치가 뒤처졌을 때만 냅니다. 버전이 세 자리 이상이어야 합니다.
fn patch_finding(
    project: &ProjectRef,
    key: &str,
    product: &str,
    runtime_ref: &RuntimeRef,
    cycle: &Cycle,
    now: DateTime<Utc>,
) -> Option<Finding> {
    let version = runtime_ref.version.as_str();
    if version_parts(version)?.len() < 3 {
        return None;
    }
    let latest = cycle.latest.as_deref()?;
    if compare_versions(latest, version) != Some(Ordering::Greater) {
        return None;
    }
    Some(
        base_finding(
            project,
            format!("runtime.patch:{key}"),
            Severity::Low,
            "런타임 패치 버전이 뒤처짐",
            now,
        )
        .with_evidence(vec![format!("{product} {version} → {latest}")]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::manifest::{Runtime, RuntimeRef};
    use crate::lookup::endoflife::parse_cycles;
    use crate::model::{Category, Menu, Scope, Severity};
    use chrono::TimeZone;

    const NODE: &str = r#"[{"cycle":"24","eol":"2028-04-30","latest":"24.11.0","lts":"2025-10-28"},
 {"cycle":"22","eol":"2027-04-30","latest":"22.21.1","lts":"2024-10-29"},
 {"cycle":"20","eol":"2026-04-30","latest":"20.19.5","lts":"2023-10-24"},
 {"cycle":"23","eol":"2025-06-01","latest":"23.11.1","lts":false}]"#;

    fn app() -> ProjectRef<'static> {
        ProjectRef {
            name: "app",
            scope: Scope::Personal,
        }
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 3).unwrap()
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    fn cycles(product: &str, json: &str) -> HashMap<String, Vec<Cycle>> {
        let mut map = HashMap::new();
        map.insert(product.to_string(), parse_cycles(json).unwrap());
        map
    }

    fn rt(runtime: Runtime, version: &str, source: &str) -> RuntimeRef {
        RuntimeRef {
            runtime,
            version: version.into(),
            source: source.into(),
        }
    }

    fn stack(runtimes: Vec<RuntimeRef>) -> StackInfo {
        StackInfo {
            runtimes,
            ..StackInfo::default()
        }
    }

    fn run(stack: &StackInfo, map: &HashMap<String, Vec<Cycle>>) -> Vec<Finding> {
        runtime_findings(&app(), stack, map, today(), now())
    }

    #[test]
    fn ended_node_in_dockerfile_is_high_with_lts_suggestion() {
        // package.json engines는 범위 표기라서 무시합니다.
        let stack = stack(vec![
            rt(Runtime::Node, "20", "Dockerfile"),
            rt(Runtime::Node, "20", "package.json"),
        ]);
        let f = run(&stack, &cycles("nodejs", NODE));
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, "runtime.eol:app/nodejs-20");
        assert_eq!(f[0].severity, Severity::High);
        assert_eq!(f[0].category, Category::Version);
        assert_eq!(f[0].menu, Menu::Project);
        assert_eq!(f[0].scope, Scope::Personal);
        assert_eq!(f[0].project.as_deref(), Some("app"));
        assert_eq!(f[0].title, "지원이 끝난 런타임을 씀");
        assert_eq!(
            f[0].evidence,
            vec!["nodejs 20 (Dockerfile) 지원 종료 2026-04-30"]
        );
        assert_eq!(
            f[0].suggestion.as_deref(),
            Some("지원 중인 버전으로 올리세요: 24.11.0")
        );
    }

    #[test]
    fn engines_only_gives_nothing() {
        let stack = stack(vec![rt(Runtime::Node, "20", "package.json")]);
        assert!(run(&stack, &cycles("nodejs", NODE)).is_empty());
    }

    #[test]
    fn only_pinned_sources_are_judged() {
        let map = cycles("nodejs", NODE);
        for source in [
            "Dockerfile",
            "Dockerfile.dev",
            "apps/web/Dockerfile.prod",
            ".nvmrc",
            "apps/web/.nvmrc",
            ".node-version",
            ".python-version",
            "go.mod",
            "ProjectSettings/ProjectVersion.txt",
        ] {
            let stack = stack(vec![rt(Runtime::Node, "20", source)]);
            assert_eq!(run(&stack, &map).len(), 1, "{source}");
        }
        for source in [
            "package.json",
            "pyproject.toml",
            "composer.json",
            "MyDockerfile",
            "Dockerfile-dev",
            "notes.txt",
        ] {
            let stack = stack(vec![rt(Runtime::Node, "20", source)]);
            assert!(run(&stack, &map).is_empty(), "{source}");
        }
    }

    #[test]
    fn same_version_in_many_sources_is_reported_once_with_first_source() {
        let stack = stack(vec![
            rt(Runtime::Node, "20", "package.json"),
            rt(Runtime::Node, "20", ".nvmrc"),
            rt(Runtime::Node, "20", "Dockerfile"),
        ]);
        let f = run(&stack, &cycles("nodejs", NODE));
        assert_eq!(f.len(), 1);
        assert_eq!(
            f[0].evidence,
            vec!["nodejs 20 (.nvmrc) 지원 종료 2026-04-30"]
        );
    }

    #[test]
    fn patch_behind_is_low_only_for_full_versions() {
        let stack = stack(vec![
            rt(Runtime::Node, "22.15.0", ".nvmrc"),
            rt(Runtime::Node, "22", "Dockerfile"),
        ]);
        let f = run(&stack, &cycles("nodejs", NODE));
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, "runtime.patch:app/nodejs-22.15.0");
        assert_eq!(f[0].severity, Severity::Low);
        assert_eq!(f[0].category, Category::Version);
        assert_eq!(f[0].menu, Menu::Project);
        assert_eq!(f[0].title, "런타임 패치 버전이 뒤처짐");
        assert_eq!(f[0].evidence, vec!["nodejs 22.15.0 → 22.21.1"]);
        assert_eq!(f[0].suggestion, None);
    }

    #[test]
    fn up_to_date_or_ahead_has_no_patch_finding() {
        let map = cycles("nodejs", NODE);
        for version in ["22.21.1", "22.30.0"] {
            let stack = stack(vec![rt(Runtime::Node, version, ".nvmrc")]);
            assert!(run(&stack, &map).is_empty(), "{version}");
        }
    }

    #[test]
    fn ended_cycle_gets_eol_but_no_patch_and_sorts_high_first() {
        let stack = stack(vec![
            rt(Runtime::Node, "22.15.0", ".nvmrc"),
            rt(Runtime::Node, "20.1.0", "Dockerfile"),
        ]);
        let f = run(&stack, &cycles("nodejs", NODE));
        let ids: Vec<&str> = f.iter().map(|x| x.id.as_str()).collect();
        // 종료된 20.1.0은 패치 finding 없이 eol만, high가 low보다 앞입니다.
        assert_eq!(
            ids,
            vec![
                "runtime.eol:app/nodejs-20.1.0",
                "runtime.patch:app/nodejs-22.15.0"
            ]
        );
    }

    #[test]
    fn suggestion_prefers_lts_then_any_supported_then_none() {
        // lts가 없으면 종료 안 된 가장 높은 cycle의 latest입니다.
        let no_lts = r#"[{"cycle":"8.4","eol":"2028-12-31","latest":"8.4.2","lts":false},
 {"cycle":"8.3","eol":"2027-12-31","latest":"8.3.9","lts":false},
 {"cycle":"7.4","eol":true,"latest":"7.4.33","lts":false}]"#;
        let stack = stack(vec![rt(Runtime::Php, "7.4", ".php-version")]);
        assert!(run(&stack, &cycles("php", no_lts)).is_empty());
        let stack = self::stack(vec![rt(Runtime::Php, "7.4.1", "Dockerfile")]);
        let f = run(&stack, &cycles("php", no_lts));
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, "runtime.eol:app/php-7.4.1");
        assert_eq!(
            f[0].evidence,
            vec!["php 7.4.1 (Dockerfile) 지원 종료 날짜 없음"]
        );
        assert_eq!(
            f[0].suggestion.as_deref(),
            Some("지원 중인 버전으로 올리세요: 8.4.2")
        );
        // 종료 안 된 cycle이 하나도 없으면 suggestion이 없습니다.
        let all_ended = r#"[{"cycle":"7.4","eol":true,"latest":"7.4.33"},
 {"cycle":"7.3","eol":"2021-12-06","latest":"7.3.33"}]"#;
        let f = run(&stack, &cycles("php", all_ended));
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].suggestion, None);
    }

    #[test]
    fn unknown_product_or_cycle_gives_nothing() {
        let stack = stack(vec![
            rt(Runtime::Go, "1.23.4", "go.mod"),
            rt(Runtime::Node, "18.1.0", ".nvmrc"),
            rt(Runtime::Node, "lts", ".nvmrc"),
        ]);
        // go 제품 정보가 없고, node에는 18 cycle이 없고, "lts"는 버전이 아닙니다.
        assert!(run(&stack, &cycles("nodejs", NODE)).is_empty());
        assert!(run(&stack, &HashMap::new()).is_empty());
    }

    #[test]
    fn unity_version_matches_major_minor_cycle() {
        let unity = r#"[{"cycle":"6000.0","eol":"2027-10-01","latest":"6000.0.58","lts":true},
 {"cycle":"2021.3","eol":"2024-04-01","latest":"2021.3.45","lts":true}]"#;
        let stack = stack(vec![
            rt(
                Runtime::Unity,
                "6000.0.32f1",
                "ProjectSettings/ProjectVersion.txt",
            ),
            rt(Runtime::Unity, "2021.3.10f1", "other/ProjectVersion.txt"),
        ]);
        let f = run(&stack, &cycles("unity", unity));
        let ids: Vec<&str> = f.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "runtime.eol:app/unity-2021.3.10f1",
                "runtime.patch:app/unity-6000.0.32f1"
            ]
        );
        assert_eq!(f[1].evidence, vec!["unity 6000.0.32f1 → 6000.0.58"]);
        assert_eq!(
            f[0].suggestion.as_deref(),
            Some("지원 중인 버전으로 올리세요: 6000.0.58")
        );
    }

    #[test]
    fn company_scope_is_kept() {
        let project = ProjectRef {
            scope: Scope::Company,
            ..app()
        };
        let stack = stack(vec![rt(Runtime::Node, "20", "Dockerfile")]);
        let f = runtime_findings(&project, &stack, &cycles("nodejs", NODE), today(), now());
        assert_eq!(f[0].scope, Scope::Company);
        assert_eq!(f[0].first_seen, now());
    }
}
