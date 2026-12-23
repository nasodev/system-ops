// 프레임워크(의존성)가 최신보다 뒤처졌는지 보는 규칙입니다.
// 현재 버전은 lock 파일에 적힌 설치 버전을 먼저 쓰고, 없으면 manifest에 적힌 버전을 씁니다.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};

use crate::collect::lockfile::{Ecosystem, Package};
use crate::collect::manifest::StackInfo;
use crate::model::{Category, Finding, Menu, ProjectRef, Severity};
use crate::versions::{Lag, compare_versions, lag, version_parts};

// manifest 파일 이름(경로의 마지막 조각)으로 생태계를 정합니다. 모르는 파일이면 None입니다.
pub fn framework_ecosystem(source: &str) -> Option<Ecosystem> {
    let file = source.rsplit('/').next().unwrap_or(source);
    match file {
        "package.json" => Some(Ecosystem::Npm),
        "requirements.txt" | "pyproject.toml" => Some(Ecosystem::PyPI),
        "composer.json" => Some(Ecosystem::Packagist),
        _ => None,
    }
}

// 최신보다 뒤처진 프레임워크마다 finding 하나를 만듭니다. 같은 이름은 첫 source만 봅니다.
// latest는 (생태계, 이름) → 최신 버전입니다. 이름은 manifest에 적힌 그대로입니다.
// 등급 내림차순, 같은 등급은 id 순으로 돌려줍니다.
pub fn framework_findings(
    project: &ProjectRef,
    stack: &StackInfo,
    packages: &[Package],
    latest: &HashMap<(Ecosystem, String), String>,
    now: DateTime<Utc>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    // 이미 다룬 이름입니다. id가 이름만 쓰므로 이름당 하나만 냅니다.
    let mut seen: HashSet<&str> = HashSet::new();
    for dep in &stack.frameworks {
        let Some(ecosystem) = framework_ecosystem(&dep.source) else {
            continue;
        };
        // 버전을 읽을 수 없는 항목(url·other·latest·빈 값)은 건너뜁니다. 다른 source가 읽힐 수 있어 표시하지 않습니다.
        let Some(current) = current_version(ecosystem, &dep.name, &dep.version, packages) else {
            continue;
        };
        // insert는 새로 넣었을 때만 true입니다. 이미 있으면 건너뜁니다.
        if !seen.insert(dep.name.as_str()) {
            continue;
        }
        let Some(newest) = latest.get(&(ecosystem, dep.name.clone())) else {
            continue;
        };
        let severity = match lag(&current, newest) {
            Some(Lag::Major) => Severity::Medium,
            Some(Lag::Minor | Lag::Patch) => Severity::Low,
            _ => continue,
        };
        findings.push(
            Finding::new(
                &format!("framework.outdated:{}/{}", project.name, dep.name),
                project.scope,
                Menu::Project,
                severity,
                Category::Version,
                "프레임워크 새 버전이 있음",
                now,
            )
            .with_project(project.name)
            .with_evidence(vec![format!(
                "{} {current} → {newest} ({})",
                dep.name, dep.source
            )])
            .with_suggestion(&format!(
                "{} {newest} 변경 사항을 확인하고 올리세요",
                dep.name
            )),
        );
    }
    findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
    findings
}

// 현재 버전을 정합니다. 같은 생태계·이름의 lock 패키지 중 가장 높은 버전이 먼저이고,
// 없으면 manifest 버전입니다. 읽을 수 없으면 None입니다.
fn current_version(
    ecosystem: Ecosystem,
    name: &str,
    manifest_version: &str,
    packages: &[Package],
) -> Option<String> {
    let wanted = lock_name(ecosystem, name);
    let locked = packages
        .iter()
        .filter(|p| p.ecosystem == ecosystem && lock_name(ecosystem, &p.name) == wanted)
        .filter(|p| version_parts(&p.version).is_some())
        // max_by: 비교 규칙(클로저)으로 가장 높은 버전을 고릅니다.
        .max_by(|a, b| compare_versions(&a.version, &b.version).unwrap_or(Ordering::Equal));
    if let Some(package) = locked {
        return Some(package.version.clone());
    }
    version_parts(manifest_version)?;
    Some(manifest_version.to_string())
}

// lock과 manifest의 이름을 맞출 때 쓰는 이름입니다.
// PyPI는 PEP 503 규칙으로 소문자로 바꾸고, `-` `_` `.`가 이어진 곳을 `-` 하나로 합칩니다.
fn lock_name(ecosystem: Ecosystem, name: &str) -> String {
    if ecosystem != Ecosystem::PyPI {
        return name.to_string();
    }
    let mut out = String::new();
    let mut in_separator = false;
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') {
            // 구분 글자가 이어져도 `-` 하나만 둡니다.
            if !in_separator {
                out.push('-');
            }
            in_separator = true;
        } else {
            out.extend(c.to_lowercase());
            in_separator = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::manifest::DepRef;
    use crate::model::Scope;
    use chrono::TimeZone;

    fn app() -> ProjectRef<'static> {
        ProjectRef {
            name: "app",
            scope: Scope::Company,
        }
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    fn dep(name: &str, version: &str, source: &str) -> DepRef {
        DepRef {
            name: name.into(),
            version: version.into(),
            source: source.into(),
        }
    }

    fn stack(frameworks: Vec<DepRef>) -> StackInfo {
        StackInfo {
            frameworks,
            ..StackInfo::default()
        }
    }

    fn lock(ecosystem: Ecosystem, name: &str, version: &str) -> Package {
        Package {
            ecosystem,
            name: name.into(),
            version: version.into(),
            source: "lock".into(),
            private: false,
        }
    }

    fn latest(items: &[(Ecosystem, &str, &str)]) -> HashMap<(Ecosystem, String), String> {
        items
            .iter()
            .map(|(e, n, v)| ((*e, n.to_string()), v.to_string()))
            .collect()
    }

    fn run(
        stack: &StackInfo,
        packages: &[Package],
        latest: &HashMap<(Ecosystem, String), String>,
    ) -> Vec<Finding> {
        framework_findings(&app(), stack, packages, latest, now())
    }

    #[test]
    fn maps_manifest_files_to_ecosystems() {
        assert_eq!(framework_ecosystem("package.json"), Some(Ecosystem::Npm));
        assert_eq!(
            framework_ecosystem("web/package.json"),
            Some(Ecosystem::Npm)
        );
        assert_eq!(
            framework_ecosystem("requirements.txt"),
            Some(Ecosystem::PyPI)
        );
        assert_eq!(
            framework_ecosystem("api/pyproject.toml"),
            Some(Ecosystem::PyPI)
        );
        assert_eq!(
            framework_ecosystem("composer.json"),
            Some(Ecosystem::Packagist)
        );
        assert_eq!(framework_ecosystem("go.mod"), None);
        assert_eq!(framework_ecosystem("Dockerfile"), None);
    }

    #[test]
    fn framework_uses_locked_version_over_manifest_spec() {
        let stack = stack(vec![dep("next", "^15.0.0", "package.json")]);
        let packages = [lock(Ecosystem::Npm, "next", "15.5.4")];
        let latest = latest(&[(Ecosystem::Npm, "next", "16.1.0")]);
        let f = run(&stack, &packages, &latest);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, "framework.outdated:app/next");
        assert_eq!(f[0].severity, Severity::Medium);
        assert_eq!(f[0].category, Category::Version);
        assert_eq!(f[0].menu, Menu::Project);
        assert_eq!(f[0].scope, Scope::Company);
        assert_eq!(f[0].project.as_deref(), Some("app"));
        assert_eq!(f[0].host, None);
        assert_eq!(f[0].title, "프레임워크 새 버전이 있음");
        assert_eq!(f[0].evidence, vec!["next 15.5.4 → 16.1.0 (package.json)"]);
        assert_eq!(
            f[0].suggestion.as_deref(),
            Some("next 16.1.0 변경 사항을 확인하고 올리세요")
        );
    }

    #[test]
    fn manifest_version_is_used_without_lock_and_minor_is_low() {
        let stack = stack(vec![dep("laravel/framework", "11.2.0", "composer.json")]);
        let latest = latest(&[(Ecosystem::Packagist, "laravel/framework", "11.9.1")]);
        let f = run(&stack, &[], &latest);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Low);
        assert_eq!(
            f[0].evidence,
            vec!["laravel/framework 11.2.0 → 11.9.1 (composer.json)"]
        );
        // 패치만 다른 경우도 low입니다.
        let latest = latest_patch();
        let f = run(&stack, &[], &latest);
        assert_eq!(f[0].severity, Severity::Low);
    }

    fn latest_patch() -> HashMap<(Ecosystem, String), String> {
        latest(&[(Ecosystem::Packagist, "laravel/framework", "11.2.4")])
    }

    #[test]
    fn unparseable_framework_versions_are_skipped() {
        let stack = stack(vec![
            dep("a", "url", "package.json"),
            dep("b", "other", "package.json"),
            dep("c", "latest", "package.json"),
            dep("d", "", "package.json"),
        ]);
        let latest = latest(&[
            (Ecosystem::Npm, "a", "9.0.0"),
            (Ecosystem::Npm, "b", "9.0.0"),
            (Ecosystem::Npm, "c", "9.0.0"),
            (Ecosystem::Npm, "d", "9.0.0"),
        ]);
        assert!(run(&stack, &[], &latest).is_empty());
    }

    #[test]
    fn up_to_date_ahead_unknown_latest_and_unknown_files_give_nothing() {
        let stack = stack(vec![
            dep("same", "1.0.0", "package.json"),
            dep("ahead", "3.0.0", "package.json"),
            dep("nolatest", "1.0.0", "package.json"),
            dep("gomod", "1.0.0", "go.mod"),
        ]);
        let latest = latest(&[
            (Ecosystem::Npm, "same", "1.0.0"),
            (Ecosystem::Npm, "ahead", "2.0.0"),
        ]);
        assert!(run(&stack, &[], &latest).is_empty());
    }

    #[test]
    fn highest_locked_version_wins_and_ecosystem_must_match() {
        let stack = stack(vec![dep("lib", "1.0.0", "package.json")]);
        let packages = [
            lock(Ecosystem::Npm, "lib", "1.2.0"),
            lock(Ecosystem::Npm, "lib", "1.10.0"),
            // 다른 생태계의 같은 이름은 무시합니다.
            lock(Ecosystem::PyPI, "lib", "9.9.9"),
        ];
        let latest = latest(&[(Ecosystem::Npm, "lib", "1.10.0")]);
        // 가장 높은 lock 버전이 최신과 같으므로 finding이 없습니다.
        assert!(run(&stack, &packages, &latest).is_empty());
        let latest = self::latest(&[(Ecosystem::Npm, "lib", "1.11.0")]);
        let f = run(&stack, &packages, &latest);
        assert_eq!(f[0].evidence, vec!["lib 1.10.0 → 1.11.0 (package.json)"]);
    }

    #[test]
    fn pypi_lock_names_match_by_pep_503_normalization() {
        let stack = stack(vec![dep(
            "Django_Rest.Framework",
            "3.0",
            "requirements.txt",
        )]);
        let packages = [lock(Ecosystem::PyPI, "django-rest-framework", "3.14.0")];
        let latest = latest(&[(Ecosystem::PyPI, "Django_Rest.Framework", "3.15.2")]);
        let f = run(&stack, &packages, &latest);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, "framework.outdated:app/Django_Rest.Framework");
        assert_eq!(
            f[0].evidence,
            vec!["Django_Rest.Framework 3.14.0 → 3.15.2 (requirements.txt)"]
        );
        assert_eq!(f[0].severity, Severity::Low);
    }

    #[test]
    fn same_name_in_many_sources_is_reported_once_with_first_source() {
        let stack = stack(vec![
            dep("next", "14.0.0", "package.json"),
            dep("next", "14.0.0", "web/package.json"),
        ]);
        let latest = latest(&[(Ecosystem::Npm, "next", "15.0.0")]);
        let f = run(&stack, &[], &latest);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].evidence, vec!["next 14.0.0 → 15.0.0 (package.json)"]);
    }

    #[test]
    fn findings_are_sorted_by_severity_then_id() {
        let stack = stack(vec![
            dep("b-minor", "1.0.0", "package.json"),
            dep("z-major", "1.0.0", "package.json"),
            dep("a-minor", "1.0.0", "package.json"),
        ]);
        let latest = latest(&[
            (Ecosystem::Npm, "b-minor", "1.1.0"),
            (Ecosystem::Npm, "z-major", "2.0.0"),
            (Ecosystem::Npm, "a-minor", "1.1.0"),
        ]);
        let ids: Vec<String> = run(&stack, &[], &latest)
            .into_iter()
            .map(|f| f.id)
            .collect();
        assert_eq!(
            ids,
            vec![
                "framework.outdated:app/z-major",
                "framework.outdated:app/a-minor",
                "framework.outdated:app/b-minor",
            ]
        );
    }
}
