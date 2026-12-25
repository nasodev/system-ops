// 패키지별 취약점 finding입니다. 비공개 패키지는 확인할 수 없어서 개수만 알립니다.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};

use crate::collect::lockfile::{Package, PackageKey};
use crate::lookup::osv::{VulnGroup, VulnSeverity};
use crate::lookup::priority::EPSS_URGENT;
use crate::model::{Category, Finding, Fix, FixSize, MAX_FIX_IDS, Menu, ProjectRef, Severity};
use crate::versions::{Lag, compare_versions, lag};

// 한 줄에 보여 줄 취약점 id 개수입니다. 넘는 것은 "외 k건"으로 줄입니다.
const MAX_LISTED_IDS: usize = 5;

// 취약점이 있는 패키지(같은 생태계·이름·버전)마다 finding 하나를 만들고,
// 비공개 패키지가 있으면 확인 불가 finding 하나를 더합니다.
// 등급 내림차순, 같은 등급은 id 순으로 돌려줍니다.
pub fn vuln_findings(
    project: &ProjectRef,
    packages: &[Package],
    vulns: &HashMap<PackageKey, Vec<VulnGroup>>,
    kev: &HashSet<String>,
    epss: &HashMap<String, f64>,
    now: DateTime<Utc>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut seen: HashSet<PackageKey> = HashSet::new();
    let mut private_keys: HashSet<PackageKey> = HashSet::new();
    for package in packages {
        if package.private {
            // 비공개는 이름 없이 개수만 셉니다.
            private_keys.insert(package.key());
            continue;
        }
        // insert는 새로 넣었을 때만 true입니다. 이미 다룬 패키지는 건너뜁니다.
        if !seen.insert(package.key()) {
            continue;
        }
        // let ... else: 값이 없거나 비어 있으면 else 블록(건너뛰기)을 실행합니다.
        let Some(groups) = vulns.get(&package.key()) else {
            continue;
        };
        if groups.is_empty() {
            continue;
        }
        findings.push(package_finding(project, package, groups, kev, epss, now));
    }
    if !private_keys.is_empty() {
        findings.push(private_packages_finding(project, private_keys.len(), now));
    }
    // 등급은 큰 쪽이 먼저, 같으면 id 오름차순입니다.
    findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
    findings
}

// 비공개 패키지는 취약점을 확인할 수 없다는 finding입니다. 이름 없이 개수만 적습니다.
pub fn private_packages_finding(project: &ProjectRef, count: usize, now: DateTime<Utc>) -> Finding {
    base_finding(
        project,
        format!("vuln.unverifiable:{}", project.name),
        Severity::Low,
        "비공개 패키지는 취약점을 확인할 수 없음",
        now,
    )
    .with_evidence(vec![format!("비공개 패키지 {count}개")])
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
        Category::Security,
        title,
        now,
    )
    .with_project(project.name)
}

// 취약점 묶음들의 등급과 그 까닭입니다. 프로젝트 결과와 프로그램 결과가 함께 씁니다.
pub struct Grade<'a> {
    pub severity: Severity,
    // OSV 악성 패키지 목록(MAL-)의 이름입니다. 겹침 없이 정렬돼 있습니다.
    malicious: Vec<&'a str>,
    // KEV에 있는 CVE입니다. 겹침 없이 정렬돼 있습니다.
    kev: Vec<&'a str>,
    // KEV에 없고 EPSS 점수가 기준 이상인 CVE의 글("CVE-… 0.75")입니다.
    epss: Vec<String>,
}

impl Grade<'_> {
    pub fn is_malicious(&self) -> bool {
        !self.malicious.is_empty()
    }
}

// 묶음들의 등급을 셉니다. groups가 비어 있으면 보통을 답하므로, 부르는 쪽이 빈 목록을 먼저 거릅니다.
pub fn grade<'a>(
    groups: &'a [VulnGroup],
    kev: &HashSet<String>,
    epss: &HashMap<String, f64>,
) -> Grade<'a> {
    // BTreeSet: 넣으면 중복이 없어지고 정렬된 채로 꺼낼 수 있습니다.
    let all_cves: BTreeSet<&str> = groups
        .iter()
        .flat_map(|g| g.cves.iter().map(|c| c.as_str()))
        .collect();
    let kev_cves: Vec<&str> = all_cves
        .iter()
        .copied()
        .filter(|cve| kev.contains(*cve))
        .collect();
    // EPSS 줄은 KEV 줄에 없는 CVE 중 점수가 기준 이상인 것만 담습니다.
    let epss_cves: Vec<String> = all_cves
        .iter()
        .copied()
        .filter(|cve| !kev.contains(*cve))
        .filter_map(|cve| {
            let score = *epss.get(cve)?;
            (score >= EPSS_URGENT).then(|| format!("{cve} {score:.2}"))
        })
        .collect();

    // OSV 악성 패키지 목록(MAL-)에 있는 이름입니다. 중복 없이 정렬합니다.
    let malicious: BTreeSet<&str> = groups
        .iter()
        .flat_map(|g| g.malicious.iter().map(|m| m.as_str()))
        .collect();
    let malicious: Vec<&str> = malicious.into_iter().collect();

    // 악성 패키지는 심각도와 상관없이 가장 급합니다.
    let severity = if !malicious.is_empty() || !kev_cves.is_empty() || !epss_cves.is_empty() {
        Severity::Urgent
    } else {
        // 묶음마다 먼저 finding 등급으로 바꾼 뒤 가장 높은 것을 고릅니다.
        // (VulnSeverity는 Unknown이 가장 낮아서, 원본에 max를 쓰면 Unknown이 Low보다 아래가 됩니다)
        groups
            .iter()
            .map(|g| match g.severity {
                VulnSeverity::Critical | VulnSeverity::High => Severity::High,
                VulnSeverity::Moderate | VulnSeverity::Unknown => Severity::Medium,
                VulnSeverity::Low => Severity::Low,
            })
            .max()
            .unwrap_or(Severity::Medium)
    };

    Grade {
        severity,
        malicious,
        kev: kev_cves,
        epss: epss_cves,
    }
}

// 3일 대기의 보안 예외를 여는 등급인지입니다. 심각도가 높음·심각이거나 KEV에 오른 CVE가 있으면 참입니다.
// grade와 달리 EPSS는 보지 않고, 악성 기록만으로는 열지 않습니다.
pub fn opens(group: &VulnGroup, kev: &HashSet<String>) -> bool {
    matches!(group.severity, VulnSeverity::High | VulnSeverity::Critical)
        || group.cves.iter().any(|cve| kev.contains(cve))
}

// 근거의 줄입니다. 차례: 취약점의 수와 번호, (있으면) 악성, 고칠 버전, (있으면) KEV, (있으면) EPSS.
// 무엇의 취약점인지를 적는 첫 줄은 부르는 쪽이 붙입니다.
pub fn vuln_lines(groups: &[VulnGroup], grade: &Grade) -> Vec<String> {
    let fixed_line = match highest_fixed(groups) {
        Some(v) if partly_unfixed(groups) => format!("{v} (일부 취약점은 아직 고칠 버전 없음)"),
        Some(v) => v.to_string(),
        None => "아직 없음".to_string(),
    };
    let mut lines = vec![format!("취약점 {}건: {}", groups.len(), listed_ids(groups))];
    // 악성 줄은 고칠 버전 줄보다 앞에 둡니다.
    if grade.is_malicious() {
        lines.push(format!(
            "악성 패키지로 알려짐: {}",
            grade.malicious.join(", ")
        ));
    }
    lines.push(format!("고칠 버전: {fixed_line}"));
    if !grade.kev.is_empty() {
        lines.push(format!("실제 악용 확인(KEV): {}", grade.kev.join(", ")));
    }
    if !grade.epss.is_empty() {
        lines.push(format!("악용 가능성 높음(EPSS): {}", grade.epss.join(", ")));
    }
    lines
}

// 고칠 버전이 있는 묶음과 없는 묶음이 섞여 있는지입니다.
fn partly_unfixed(groups: &[VulnGroup]) -> bool {
    highest_fixed(groups).is_some() && groups.iter().any(|g| g.fixed.is_none())
}

// 취약점이 있는 패키지 하나의 finding입니다. groups는 비어 있지 않습니다.
fn package_finding(
    project: &ProjectRef,
    package: &Package,
    groups: &[VulnGroup],
    kev: &HashSet<String>,
    epss: &HashMap<String, f64>,
    now: DateTime<Utc>,
) -> Finding {
    let grade = grade(groups, kev, epss);
    let fixed = highest_fixed(groups);
    // 고칠 버전이 있는 묶음과 없는 묶음이 섞여 있으면 문구에 알립니다.
    let partly_unfixed = partly_unfixed(groups);
    let mut evidence = vec![format!(
        "{} {} ({})",
        package.name, package.version, package.source
    )];
    evidence.extend(vuln_lines(groups, &grade));

    let id = format!(
        "vuln.package:{}/{}/{}@{}",
        project.name,
        package.ecosystem.osv_name(),
        package.name,
        package.version
    );
    let mut finding = base_finding(
        project,
        id,
        grade.severity,
        "의존성에 알려진 취약점이 있음",
        now,
    )
    .with_evidence(evidence);
    if grade.is_malicious() {
        // 악성 패키지는 버전을 올려서 해결되지 않습니다. 이미 설치한 장비의 비밀값이 새었을 수 있습니다.
        finding = finding.with_suggestion(&format!(
            "{} 을(를) 즉시 제거하고 설치된 장비의 비밀값을 교체하세요",
            package.name
        ));
    } else if let Some(fixed) = fixed {
        let note = if partly_unfixed {
            " (일부 취약점은 아직 고칠 버전이 없습니다)"
        } else {
            ""
        };
        finding = finding.with_suggestion(&format!(
            "{} 을(를) {fixed} 이상으로 올리세요{note}",
            package.name
        ));
    }
    // 목록이 읽을 고칠 것입니다. 번호는 정렬하고 겹침을 없앤 뒤 앞의 MAX_FIX_IDS개만 싣고 넘친 수를 셉니다.
    let all_ids: BTreeSet<&str> = groups.iter().map(|g| g.display_id.as_str()).collect();
    let ids: Vec<String> = all_ids
        .iter()
        .take(MAX_FIX_IDS)
        .map(|id| id.to_string())
        .collect();
    let more_ids = u32::try_from(all_ids.len() - ids.len()).unwrap_or(u32::MAX);
    // 크기는 숫자로 잴 수 있고 뒤처졌을 때만 있습니다. 잴 수 없거나(None) 숫자가 같으면(Same) 없습니다.
    let size = fixed.and_then(|fixed| match lag(&package.version, fixed) {
        Some(Lag::Patch) => Some(FixSize::Patch),
        Some(Lag::Minor) => Some(FixSize::Minor),
        Some(Lag::Major) => Some(FixSize::Major),
        Some(Lag::Same) | None => None,
    });
    finding.with_fix(Fix {
        ecosystem: package.ecosystem,
        package: package.name.clone(),
        version: package.version.clone(),
        source: package.source.clone(),
        fixed: fixed.map(str::to_string),
        partial: partly_unfixed,
        malicious: grade.is_malicious(),
        ids,
        more_ids,
        size,
    })
}

// 묶음마다 이미 "현재보다 높은 가장 작은 고친 버전"이라서, 그중 가장 높은 것이 모두를 고칩니다.
// 비교할 수 없는 버전은 같은 것으로 봅니다.
pub fn highest_fixed(groups: &[VulnGroup]) -> Option<&str> {
    groups
        .iter()
        .filter_map(|g| g.fixed.as_deref())
        .max_by(|a, b| compare_versions(a, b).unwrap_or(Ordering::Equal))
}

// 앞에서 다섯 개의 display_id를 쉼표로 잇고, 남은 것은 "… 외 k건"으로 줄입니다.
fn listed_ids(groups: &[VulnGroup]) -> String {
    let shown: Vec<&str> = groups
        .iter()
        .take(MAX_LISTED_IDS)
        .map(|g| g.display_id.as_str())
        .collect();
    let mut text = shown.join(", ");
    if groups.len() > MAX_LISTED_IDS {
        text.push_str(&format!(" … 외 {}건", groups.len() - MAX_LISTED_IDS));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::lockfile::Ecosystem;
    use crate::model::Scope;
    use chrono::TimeZone;

    fn app() -> ProjectRef<'static> {
        ProjectRef {
            name: "app",
            scope: Scope::Personal,
        }
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    fn pkg(name: &str, version: &str) -> Package {
        Package {
            ecosystem: Ecosystem::Npm,
            name: name.into(),
            version: version.into(),
            source: "package-lock.json".into(),
            private: false,
        }
    }

    fn private_pkg(name: &str) -> Package {
        Package {
            private: true,
            ..pkg(name, "1.0.0")
        }
    }

    fn group(
        display_id: &str,
        cves: &[&str],
        severity: VulnSeverity,
        fixed: Option<&str>,
    ) -> VulnGroup {
        VulnGroup {
            display_id: display_id.into(),
            ids: vec![display_id.into()],
            cves: cves.iter().map(|c| c.to_string()).collect(),
            malicious: Vec::new(),
            severity,
            fixed: fixed.map(|f| f.to_string()),
        }
    }

    // 패키지 하나와 그 묶음들로 finding을 만듭니다.
    fn run_one(
        package: &Package,
        groups: Vec<VulnGroup>,
        kev: &[&str],
        epss: &[(&str, f64)],
    ) -> Vec<Finding> {
        let mut vulns = HashMap::new();
        vulns.insert(package.key(), groups);
        let kev: HashSet<String> = kev.iter().map(|c| c.to_string()).collect();
        let epss: HashMap<String, f64> = epss.iter().map(|(c, s)| (c.to_string(), *s)).collect();
        vuln_findings(
            &app(),
            std::slice::from_ref(package),
            &vulns,
            &kev,
            &epss,
            now(),
        )
    }

    #[test]
    fn high_and_moderate_map_to_high_and_medium() {
        let p = pkg("left-pad", "1.0.0");
        let cases = [
            (VulnSeverity::Critical, Severity::High),
            (VulnSeverity::High, Severity::High),
            (VulnSeverity::Moderate, Severity::Medium),
            (VulnSeverity::Unknown, Severity::Medium),
            (VulnSeverity::Low, Severity::Low),
        ];
        for (vuln, expected) in cases {
            let f = run_one(&p, vec![group("GHSA-aaaa", &[], vuln, None)], &[], &[]);
            assert_eq!(f.len(), 1);
            assert_eq!(f[0].severity, expected, "{vuln:?}");
        }
        // 묶음이 여러 개면 가장 높은 severity를 따릅니다.
        let f = run_one(
            &p,
            vec![
                group("GHSA-aaaa", &[], VulnSeverity::Low, None),
                group("GHSA-bbbb", &[], VulnSeverity::Moderate, None),
            ],
            &[],
            &[],
        );
        assert_eq!(f[0].severity, Severity::Medium);
    }

    #[test]
    fn unknown_is_medium_even_next_to_low() {
        let p = pkg("left-pad", "1.0.0");
        let f = run_one(
            &p,
            vec![
                group("GHSA-aaaa", &[], VulnSeverity::Unknown, None),
                group("GHSA-bbbb", &[], VulnSeverity::Low, None),
            ],
            &[],
            &[],
        );
        assert_eq!(f[0].severity, Severity::Medium);
    }

    #[test]
    fn all_fixed_keeps_plain_fix_text() {
        let p = pkg("left-pad", "1.0.0");
        let f = run_one(
            &p,
            vec![
                group("GHSA-aaaa", &[], VulnSeverity::High, Some("1.2.0")),
                group("GHSA-bbbb", &[], VulnSeverity::High, Some("1.3.0")),
            ],
            &[],
            &[],
        );
        assert_eq!(f[0].evidence[2], "고칠 버전: 1.3.0");
        assert_eq!(
            f[0].suggestion.as_deref(),
            Some("left-pad 을(를) 1.3.0 이상으로 올리세요")
        );
    }

    #[test]
    fn kev_or_high_epss_makes_it_urgent() {
        let p = pkg("left-pad", "1.0.0");
        let low = || {
            vec![group(
                "GHSA-aaaa",
                &["CVE-2026-0001"],
                VulnSeverity::Low,
                None,
            )]
        };
        // KEV에 있으면 urgent입니다.
        let f = run_one(&p, low(), &["CVE-2026-0001"], &[]);
        assert_eq!(f[0].severity, Severity::Urgent);
        // EPSS가 기준(0.5) 이상이면 urgent, 미만이면 원래 등급입니다.
        let f = run_one(&p, low(), &[], &[("CVE-2026-0001", 0.5)]);
        assert_eq!(f[0].severity, Severity::Urgent);
        let f = run_one(&p, low(), &[], &[("CVE-2026-0001", 0.49)]);
        assert_eq!(f[0].severity, Severity::Low);
        // 이 묶음의 cve가 아닌 CVE는 영향이 없습니다.
        let f = run_one(&p, low(), &["CVE-2026-9999"], &[("CVE-2026-8888", 0.9)]);
        assert_eq!(f[0].severity, Severity::Low);
    }

    #[test]
    fn malicious_package_is_urgent() {
        let p = pkg("evil-pkg", "1.0.0");
        // OSV의 악성 패키지 항목(MAL-)은 심각도를 몰라도 urgent입니다.
        let mal = VulnGroup {
            malicious: vec!["MAL-2026-0001".to_string()],
            ..group("MAL-2026-0001", &[], VulnSeverity::Unknown, None)
        };
        let f = run_one(&p, vec![mal], &[], &[]);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Urgent);
        // 악성 줄은 고칠 버전 줄 바로 앞에 옵니다.
        assert_eq!(
            f[0].evidence,
            vec![
                "evil-pkg 1.0.0 (package-lock.json)",
                "취약점 1건: MAL-2026-0001",
                "악성 패키지로 알려짐: MAL-2026-0001",
                "고칠 버전: 아직 없음",
            ]
        );
        assert_eq!(
            f[0].suggestion.as_deref(),
            Some("evil-pkg 을(를) 즉시 제거하고 설치된 장비의 비밀값을 교체하세요")
        );

        // MAL이 다른 묶음의 별칭으로만 있어도 같고, 고칠 버전이 있어도 올리라는 대신 제거하라고 안내합니다.
        let ghsa = VulnGroup {
            malicious: vec!["MAL-2026-0002".to_string(), "MAL-2026-0003".to_string()],
            ..group("GHSA-mmmm", &[], VulnSeverity::Low, Some("1.0.1"))
        };
        let other = group("GHSA-aaaa", &[], VulnSeverity::High, Some("1.2.0"));
        let f = run_one(&p, vec![other, ghsa], &[], &[]);
        assert_eq!(f[0].severity, Severity::Urgent);
        assert_eq!(
            f[0].evidence[2],
            "악성 패키지로 알려짐: MAL-2026-0002, MAL-2026-0003"
        );
        assert_eq!(f[0].evidence[3], "고칠 버전: 1.2.0");
        assert_eq!(
            f[0].suggestion.as_deref(),
            Some("evil-pkg 을(를) 즉시 제거하고 설치된 장비의 비밀값을 교체하세요")
        );
    }

    #[test]
    fn kev_and_epss_lines_are_sorted_deduped_and_exclusive() {
        let p = pkg("left-pad", "1.0.0");
        let groups = vec![
            group(
                "GHSA-aaaa",
                &["CVE-2026-0003", "CVE-2026-0001"],
                VulnSeverity::High,
                None,
            ),
            group(
                "GHSA-bbbb",
                &["CVE-2026-0001", "CVE-2026-0002", "CVE-2026-0004"],
                VulnSeverity::High,
                None,
            ),
        ];
        let f = run_one(
            &p,
            groups,
            &["CVE-2026-0003", "CVE-2026-0001"],
            &[
                ("CVE-2026-0001", 0.99),
                ("CVE-2026-0004", 0.75),
                ("CVE-2026-0002", 0.6),
                ("CVE-2026-0003", 0.1),
            ],
        );
        let evidence = &f[0].evidence;
        assert_eq!(evidence.len(), 5);
        // KEV에 이미 있는 CVE는 EPSS 줄에서 빠지고, 기준 미만도 빠집니다.
        assert_eq!(
            evidence[3],
            "실제 악용 확인(KEV): CVE-2026-0001, CVE-2026-0003"
        );
        assert_eq!(
            evidence[4],
            "악용 가능성 높음(EPSS): CVE-2026-0002 0.60, CVE-2026-0004 0.75"
        );
    }

    #[test]
    fn one_finding_per_package_even_with_alias_duplicates() {
        let p = pkg("left-pad", "1.0.0");
        // 같은 패키지가 입력에 두 번 나와도(다른 lock 파일) finding은 하나입니다.
        let mut vulns = HashMap::new();
        vulns.insert(
            p.key(),
            vec![
                group("GHSA-aaaa", &["CVE-2026-0001"], VulnSeverity::High, None),
                group("GHSA-bbbb", &[], VulnSeverity::Low, None),
            ],
        );
        let packages = vec![p.clone(), p.clone()];
        let f = vuln_findings(
            &app(),
            &packages,
            &vulns,
            &HashSet::new(),
            &HashMap::new(),
            now(),
        );
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, "vuln.package:app/npm/left-pad@1.0.0");
        assert_eq!(f[0].evidence[1], "취약점 2건: GHSA-aaaa, GHSA-bbbb");
    }

    #[test]
    fn finding_fields_are_filled() {
        let p = pkg("left-pad", "1.0.0");
        let f = run_one(
            &p,
            vec![group("GHSA-aaaa", &[], VulnSeverity::High, Some("1.2.0"))],
            &[],
            &[],
        );
        assert_eq!(f[0].category, Category::Security);
        assert_eq!(f[0].menu, Menu::Project);
        assert_eq!(f[0].scope, Scope::Personal);
        assert_eq!(f[0].project.as_deref(), Some("app"));
        assert_eq!(f[0].title, "의존성에 알려진 취약점이 있음");
        assert_eq!(f[0].first_seen, now());
        assert_eq!(
            f[0].evidence,
            vec![
                "left-pad 1.0.0 (package-lock.json)",
                "취약점 1건: GHSA-aaaa",
                "고칠 버전: 1.2.0"
            ]
        );
        assert_eq!(
            f[0].suggestion.as_deref(),
            Some("left-pad 을(를) 1.2.0 이상으로 올리세요")
        );
    }

    #[test]
    fn evidence_lists_ids_fixed_and_caps_at_five() {
        let p = pkg("left-pad", "1.0.0");
        let fixes = [
            Some("1.2.0"),
            Some("1.10.0"),
            None,
            Some("1.9.5"),
            None,
            None,
            Some("1.3.0"),
        ];
        let groups: Vec<VulnGroup> = fixes
            .iter()
            .enumerate()
            .map(|(i, fixed)| group(&format!("GHSA-{i}"), &[], VulnSeverity::High, *fixed))
            .collect();
        let f = run_one(&p, groups, &[], &[]);
        assert_eq!(
            f[0].evidence[1],
            "취약점 7건: GHSA-0, GHSA-1, GHSA-2, GHSA-3, GHSA-4 … 외 2건"
        );
        // 가장 높은 fixed는 문자열이 아니라 버전으로 비교합니다. (1.10.0 > 1.9.5)
        // 고칠 버전이 없는 묶음이 섞여 있어서 안내 문구가 붙습니다.
        assert_eq!(
            f[0].evidence[2],
            "고칠 버전: 1.10.0 (일부 취약점은 아직 고칠 버전 없음)"
        );
        assert_eq!(
            f[0].suggestion.as_deref(),
            Some(
                "left-pad 을(를) 1.10.0 이상으로 올리세요 (일부 취약점은 아직 고칠 버전이 없습니다)"
            )
        );
    }

    #[test]
    fn no_fixed_version_says_not_yet_and_has_no_suggestion() {
        let p = pkg("left-pad", "1.0.0");
        let f = run_one(
            &p,
            vec![group("GHSA-aaaa", &[], VulnSeverity::High, None)],
            &[],
            &[],
        );
        assert_eq!(f[0].evidence[2], "고칠 버전: 아직 없음");
        assert_eq!(f[0].suggestion, None);
    }

    #[test]
    fn packages_without_vulns_give_nothing() {
        let a = pkg("left-pad", "1.0.0");
        let mut vulns = HashMap::new();
        vulns.insert(a.key(), vec![]);
        let f = vuln_findings(
            &app(),
            &[a, pkg("right-pad", "2.0.0")],
            &vulns,
            &HashSet::new(),
            &HashMap::new(),
            now(),
        );
        assert!(f.is_empty());
    }

    #[test]
    fn findings_sort_by_severity_then_id() {
        let a = pkg("aaa", "1.0.0");
        let b = pkg("bbb", "1.0.0");
        let c = pkg("ccc", "1.0.0");
        let mut vulns = HashMap::new();
        vulns.insert(a.key(), vec![group("GHSA-1", &[], VulnSeverity::Low, None)]);
        vulns.insert(
            b.key(),
            vec![group("GHSA-2", &[], VulnSeverity::High, None)],
        );
        vulns.insert(
            c.key(),
            vec![group("GHSA-3", &[], VulnSeverity::High, None)],
        );
        let f = vuln_findings(
            &app(),
            &[a, b, c, private_pkg("@corp/ui")],
            &vulns,
            &HashSet::new(),
            &HashMap::new(),
            now(),
        );
        let ids: Vec<&str> = f.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "vuln.package:app/npm/bbb@1.0.0",
                "vuln.package:app/npm/ccc@1.0.0",
                "vuln.package:app/npm/aaa@1.0.0",
                "vuln.unverifiable:app",
            ]
        );
    }

    #[test]
    fn private_packages_only_counted() {
        let f = vuln_findings(
            &app(),
            &[private_pkg("@corp/ui")],
            &HashMap::new(),
            &HashSet::new(),
            &HashMap::new(),
            now(),
        );
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, "vuln.unverifiable:app");
        assert_eq!(f[0].severity, Severity::Low);
        assert_eq!(f[0].category, Category::Security);
        assert_eq!(f[0].title, "비공개 패키지는 취약점을 확인할 수 없음");
        assert_eq!(f[0].evidence, vec!["비공개 패키지 1개"]);
        assert!(!serde_json::to_string(&f).unwrap().contains("@corp"));
    }

    #[test]
    fn private_count_is_unique_keys() {
        let packages = vec![
            private_pkg("@corp/ui"),
            private_pkg("@corp/ui"),
            private_pkg("@corp/api"),
            pkg("left-pad", "1.0.0"),
        ];
        let f = vuln_findings(
            &app(),
            &packages,
            &HashMap::new(),
            &HashSet::new(),
            &HashMap::new(),
            now(),
        );
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].evidence, vec!["비공개 패키지 2개"]);
    }

    // 패키지 하나의 결과에 실린 fix입니다.
    fn fix_of(package: &Package, groups: Vec<VulnGroup>) -> Fix {
        run_one(package, groups, &[], &[]).remove(0).fix.unwrap()
    }

    fn high(id: &str, fixed: Option<&str>) -> VulnGroup {
        group(id, &[], VulnSeverity::High, fixed)
    }

    #[test]
    fn fix_carries_the_package_and_the_highest_fixed() {
        let found = run_one(
            &pkg("left-pad", "1.0.0"),
            vec![
                high("GHSA-cccc", Some("1.2.0")),
                high("GHSA-aaaa", Some("1.4.0")),
                high("GHSA-bbbb", Some("1.3.0")),
            ],
            &[],
            &[],
        );
        let want = Fix {
            ecosystem: Ecosystem::Npm,
            package: "left-pad".into(),
            version: "1.0.0".into(),
            source: "package-lock.json".into(),
            fixed: Some("1.4.0".into()),
            partial: false,
            malicious: false,
            ids: vec!["GHSA-aaaa".into(), "GHSA-bbbb".into(), "GHSA-cccc".into()],
            more_ids: 0,
            size: Some(FixSize::Minor),
        };
        assert_eq!((found.len(), found[0].fix.as_ref()), (1, Some(&want)));
        assert!(
            found[0].evidence.iter().any(|e| e == "고칠 버전: 1.4.0"),
            "{:?}",
            found[0].evidence
        );
    } // 글에 적는 그 하나다.

    #[test]
    fn fix_without_any_fixed_version_has_no_fixed_and_no_size() {
        let fix = fix_of(
            &pkg("left-pad", "1.0.0"),
            vec![high("GHSA-aaaa", None), high("GHSA-bbbb", None)],
        );
        assert_eq!((fix.fixed, fix.size, fix.partial), (None, None, false));
    }

    #[test]
    fn fix_is_partial_when_some_groups_have_no_fix() {
        let p = pkg("left-pad", "1.0.0");
        let found = run_one(
            &p,
            vec![high("GHSA-aaaa", Some("1.2.0")), high("GHSA-bbbb", None)],
            &[],
            &[],
        );
        let fix = found[0].fix.clone().unwrap();
        assert_eq!((fix.fixed.as_deref(), fix.partial), (Some("1.2.0"), true));
        assert!(
            found[0]
                .evidence
                .iter()
                .any(|e| e.ends_with("(일부 취약점은 아직 고칠 버전 없음)"))
        ); // 글의 꼬리와 같은 조건이다.
        assert!(!fix_of(&p, vec![high("GHSA-aaaa", Some("1.2.0"))]).partial);
    }

    #[test]
    fn fix_marks_a_malicious_package() {
        let bad = VulnGroup {
            malicious: vec!["MAL-2026-0001".to_string()],
            ..group("MAL-2026-0001", &[], VulnSeverity::Unknown, Some("1.0.1"))
        };
        let fix = fix_of(&pkg("left-pad", "1.0.0"), vec![bad]);
        assert_eq!(
            (fix.malicious, fix.fixed.as_deref(), fix.size),
            (true, Some("1.0.1"), Some(FixSize::Patch))
        );
        assert!(!fix_of(&pkg("left-pad", "1.0.0"), vec![high("GHSA-aaaa", None)]).malicious);
    }

    #[test]
    fn fix_ids_are_sorted_deduped_and_cut_at_50() {
        // 뒤집은 차례의 n개에 겹친 것 하나를 더한 묶음입니다.
        let groups = |n: usize| -> Vec<VulnGroup> {
            (0..n)
                .rev()
                .map(|i| high(&format!("GHSA-{i:04}"), None))
                .chain([high("GHSA-0000", None)])
                .collect()
        };
        let want: Vec<String> = (0..MAX_FIX_IDS).map(|i| format!("GHSA-{i:04}")).collect();
        let (all, cut) = (
            fix_of(&pkg("left-pad", "1.0.0"), groups(50)),
            fix_of(&pkg("left-pad", "1.0.0"), groups(51)),
        );
        assert_eq!((MAX_FIX_IDS, all.ids, all.more_ids), (50, want.clone(), 0));
        assert_eq!((cut.ids, cut.more_ids), (want, 1));
    }

    #[test]
    fn fix_size_is_patch_minor_or_major() {
        for (fixed, size) in [
            ("1.2.9", FixSize::Patch),
            ("1.4.0", FixSize::Minor),
            ("2.0.0", FixSize::Major),
        ] {
            assert_eq!(
                fix_of(
                    &pkg("left-pad", "1.2.3"),
                    vec![high("GHSA-aaaa", Some(fixed))]
                )
                .size,
                Some(size),
                "{fixed}"
            );
        }
    }

    // 지금의 조회는 숫자 마디로 견줘 더 높은 판만 고칠 버전으로 받으므로, 아래 두 시험의 꼴(숫자로 읽지 못하는 버전,
    // 숫자가 같은 사전 출시 판)에 고칠 버전이 있는 fix를 짓지 않습니다. 두 시험은 뒤의 조회가 그런 판을 고칠 버전으로
    // 받게 되면 규칙이 하는 일을 못 박습니다.
    #[test]
    fn fix_size_is_absent_when_it_cannot_be_measured() {
        let fix = fix_of(
            &pkg("left-pad", "latest"),
            vec![high("GHSA-aaaa", Some("1.0.0"))],
        );
        assert_eq!((fix.fixed.as_deref(), fix.size), (Some("1.0.0"), None));
    }

    // 위 주석과 같습니다: 지금의 조회는 이 꼴을 짓지 않고, 시험은 들어올 때의 규칙을 못 박습니다.
    #[test]
    fn fix_size_is_absent_for_a_prerelease_with_the_same_numbers() {
        let fix = fix_of(
            &pkg("left-pad", "2.0.0-rc.1"),
            vec![high("GHSA-aaaa", Some("2.0.0"))],
        );
        assert_eq!((fix.fixed.as_deref(), fix.size), (Some("2.0.0"), None));
    } // 나34

    #[test]
    fn adding_fix_leaves_evidence_suggestion_id_and_severity_as_they_were() {
        let f = run_one(
            &pkg("left-pad", "1.0.0"),
            vec![high("GHSA-aaaa", Some("1.2.0"))],
            &[],
            &[],
        )
        .remove(0);
        assert_eq!(
            (f.id.as_str(), f.severity),
            ("vuln.package:app/npm/left-pad@1.0.0", Severity::High)
        );
        assert_eq!(
            f.evidence,
            [
                "left-pad 1.0.0 (package-lock.json)",
                "취약점 1건: GHSA-aaaa",
                "고칠 버전: 1.2.0"
            ]
        );
        assert_eq!(
            f.suggestion.as_deref(),
            Some("left-pad 을(를) 1.2.0 이상으로 올리세요")
        );
    }

    #[test]
    fn only_package_findings_carry_fix() {
        let p = pkg("left-pad", "1.0.0");
        let vulns = HashMap::from([(p.key(), vec![high("GHSA-aaaa", Some("1.2.0"))])]);
        let found = vuln_findings(
            &app(),
            &[p, private_pkg("@demo/ui")],
            &vulns,
            &HashSet::new(),
            &HashMap::new(),
            now(),
        );
        let seen: Vec<(&str, bool)> = found
            .iter()
            .map(|f| (f.id.as_str(), f.fix.is_some()))
            .collect();
        assert_eq!(
            seen,
            [
                ("vuln.package:app/npm/left-pad@1.0.0", true),
                ("vuln.unverifiable:app", false)
            ]
        );
    }

    // 악성, 일부만 고친 버전, KEV, EPSS가 한 패키지에 함께 있는 묶음 여섯입니다.
    fn mixed() -> Vec<VulnGroup> {
        vec![
            group(
                "GHSA-demo-0003",
                &["CVE-2099-0002", "CVE-2099-0001"],
                VulnSeverity::High,
                Some("1.9.5"),
            ),
            group(
                "GHSA-demo-0001",
                &["CVE-2099-0001", "CVE-2099-0004"],
                VulnSeverity::Moderate,
                Some("1.10.0"),
            ),
            VulnGroup {
                malicious: vec!["MAL-2099-0002".to_string(), "MAL-2099-0001".to_string()],
                ..group("MAL-2099-0001", &[], VulnSeverity::Unknown, None)
            },
            group(
                "GHSA-demo-0002",
                &["CVE-2099-0003"],
                VulnSeverity::Low,
                None,
            ),
            group("GHSA-demo-0005", &[], VulnSeverity::Low, Some("1.2.0")),
            group("GHSA-demo-0004", &[], VulnSeverity::Critical, Some("1.3.0")),
        ]
    }

    // 0002는 KEV에 있어 EPSS 줄에서 빠지고, 0003은 기준(0.5)에 못 미칩니다. 0009는 이 패키지의 것이 아닙니다.
    const MIXED_KEV: [&str; 2] = ["CVE-2099-0002", "CVE-2099-0009"];
    const MIXED_EPSS: [(&str, f64); 4] = [
        ("CVE-2099-0001", 0.5),
        ("CVE-2099-0002", 0.99),
        ("CVE-2099-0003", 0.49),
        ("CVE-2099-0004", 0.75),
    ];

    // 등급 셈과 근거의 줄을 함수로 떼기 전의 출력입니다. 프로젝트 결과는 이 글자 그대로여야 합니다.
    #[test]
    fn a_package_finding_is_written_letter_for_letter_as_before() {
        let written = |groups: Vec<VulnGroup>| {
            let found = run_one(&pkg("demo-pkg", "1.0.0"), groups, &MIXED_KEV, &MIXED_EPSS);
            assert_eq!(found.len(), 1);
            serde_json::to_string(&found[0]).unwrap()
        };
        assert_eq!(
            written(mixed()),
            concat!(
                r#"{"id":"vuln.package:app/npm/demo-pkg@1.0.0","scope":"personal","menu":"project","#,
                r#""severity":"urgent","category":"security","project":"app","host":null,"#,
                r#""title":"의존성에 알려진 취약점이 있음","detail":"","evidence":["#,
                r#""demo-pkg 1.0.0 (package-lock.json)","#,
                r#""취약점 6건: GHSA-demo-0003, GHSA-demo-0001, MAL-2099-0001, GHSA-demo-0002, GHSA-demo-0005 … 외 1건","#,
                r#""악성 패키지로 알려짐: MAL-2099-0001, MAL-2099-0002","#,
                r#""고칠 버전: 1.10.0 (일부 취약점은 아직 고칠 버전 없음)","#,
                r#""실제 악용 확인(KEV): CVE-2099-0002","#,
                r#""악용 가능성 높음(EPSS): CVE-2099-0001 0.50, CVE-2099-0004 0.75"],"#,
                r#""suggestion":"demo-pkg 을(를) 즉시 제거하고 설치된 장비의 비밀값을 교체하세요","#,
                r#""firstSeen":"2026-11-03T00:00:00Z","lastSeen":"2026-11-03T00:00:00Z","#,
                r#""fix":{"ecosystem":"npm","package":"demo-pkg","version":"1.0.0","source":"package-lock.json","#,
                r#""fixed":"1.10.0","partial":true,"malicious":true,"#,
                r#""ids":["GHSA-demo-0001","GHSA-demo-0002","GHSA-demo-0003","GHSA-demo-0004","GHSA-demo-0005","MAL-2099-0001"],"#,
                r#""moreIds":0,"size":"minor"}}"#,
            )
        );
        // 악성 묶음만 뺀 것입니다. 안내 글이 올리라는 말이 됩니다.
        let mut plain = mixed();
        plain.remove(2);
        assert_eq!(
            written(plain),
            concat!(
                r#"{"id":"vuln.package:app/npm/demo-pkg@1.0.0","scope":"personal","menu":"project","#,
                r#""severity":"urgent","category":"security","project":"app","host":null,"#,
                r#""title":"의존성에 알려진 취약점이 있음","detail":"","evidence":["#,
                r#""demo-pkg 1.0.0 (package-lock.json)","#,
                r#""취약점 5건: GHSA-demo-0003, GHSA-demo-0001, GHSA-demo-0002, GHSA-demo-0005, GHSA-demo-0004","#,
                r#""고칠 버전: 1.10.0 (일부 취약점은 아직 고칠 버전 없음)","#,
                r#""실제 악용 확인(KEV): CVE-2099-0002","#,
                r#""악용 가능성 높음(EPSS): CVE-2099-0001 0.50, CVE-2099-0004 0.75"],"#,
                r#""suggestion":"demo-pkg 을(를) 1.10.0 이상으로 올리세요 (일부 취약점은 아직 고칠 버전이 없습니다)","#,
                r#""firstSeen":"2026-11-03T00:00:00Z","lastSeen":"2026-11-03T00:00:00Z","#,
                r#""fix":{"ecosystem":"npm","package":"demo-pkg","version":"1.0.0","source":"package-lock.json","#,
                r#""fixed":"1.10.0","partial":true,"malicious":false,"#,
                r#""ids":["GHSA-demo-0001","GHSA-demo-0002","GHSA-demo-0003","GHSA-demo-0004","GHSA-demo-0005"],"#,
                r#""moreIds":0,"size":"minor"}}"#,
            )
        );
    }

    // kev와 epss를 grade가 받는 꼴로 바꿔 셉니다.
    fn graded<'a>(groups: &'a [VulnGroup], kev: &[&str], epss: &[(&str, f64)]) -> Grade<'a> {
        let kev: HashSet<String> = kev.iter().map(|c| c.to_string()).collect();
        let epss: HashMap<String, f64> = epss.iter().map(|(c, s)| (c.to_string(), *s)).collect();
        grade(groups, &kev, &epss)
    }

    #[test]
    fn grade_holds_every_boundary() {
        use VulnSeverity::{Critical, High, Low, Moderate, Unknown};
        const CVE: &str = "CVE-2099-0001";
        type Case<'a> = (
            &'a str,
            Vec<VulnGroup>,
            &'a [&'a str],
            &'a [(&'a str, f64)],
            Severity,
            bool,
        );
        let of = |severity| group("GHSA-demo-0001", &[CVE], severity, None);
        let marked = |severity| VulnGroup {
            malicious: vec!["MAL-2099-0001".to_string()],
            ..of(severity)
        };
        let cases: [Case; 14] = [
            ("심각", vec![of(Critical)], &[], &[], Severity::High, false),
            ("높음", vec![of(High)], &[], &[], Severity::High, false),
            (
                "보통",
                vec![of(Moderate)],
                &[],
                &[],
                Severity::Medium,
                false,
            ),
            ("모름", vec![of(Unknown)], &[], &[], Severity::Medium, false),
            ("낮음", vec![of(Low)], &[], &[], Severity::Low, false),
            (
                "낮음과 모름",
                vec![of(Low), of(Unknown)],
                &[],
                &[],
                Severity::Medium,
                false,
            ),
            (
                "낮음과 심각",
                vec![of(Low), of(Critical)],
                &[],
                &[],
                Severity::High,
                false,
            ),
            ("KEV", vec![of(Low)], &[CVE], &[], Severity::Urgent, false),
            (
                "EPSS 0.5",
                vec![of(Low)],
                &[],
                &[(CVE, 0.5)],
                Severity::Urgent,
                false,
            ),
            (
                "EPSS 0.4999",
                vec![of(Low)],
                &[],
                &[(CVE, 0.4999)],
                Severity::Low,
                false,
            ),
            (
                "다른 것의 KEV와 EPSS",
                vec![of(Low)],
                &["CVE-2099-0009"],
                &[("CVE-2099-0008", 0.9)],
                Severity::Low,
                false,
            ),
            (
                "악성",
                vec![marked(Unknown)],
                &[],
                &[],
                Severity::Urgent,
                true,
            ),
            (
                "악성이 별칭",
                vec![of(High), marked(Low)],
                &[],
                &[],
                Severity::Urgent,
                true,
            ),
            // 빈 목록은 보통입니다. 부르는 쪽이 비어 있지 않은 것만 넘깁니다.
            ("빈 목록", vec![], &[], &[], Severity::Medium, false),
        ];
        for (why, groups, kev, epss, severity, malicious) in cases {
            let got = graded(&groups, kev, epss);
            assert_eq!(
                (got.severity, got.is_malicious()),
                (severity, malicious),
                "{why}"
            );
        }
    }

    // 프로젝트 결과의 근거는 첫 줄(패키지)과 vuln_lines의 줄들입니다.
    #[test]
    fn vuln_lines_are_the_evidence_after_the_first_line() {
        let inputs = [
            ("모두 섞임", mixed()),
            ("모두 고침", vec![high("GHSA-demo-0001", Some("1.2.0"))]),
            ("고친 버전 없음", vec![high("GHSA-demo-0001", None)]),
        ];
        for (why, groups) in inputs {
            let lines = vuln_lines(&groups, &graded(&groups, &MIXED_KEV, &MIXED_EPSS));
            let found = run_one(&pkg("demo-pkg", "1.0.0"), groups, &MIXED_KEV, &MIXED_EPSS);
            assert_eq!(lines.as_slice(), &found[0].evidence[1..], "{why}");
        }
        let none = [high("GHSA-demo-0001", None)];
        assert_eq!(
            vuln_lines(&none, &graded(&none, &[], &[])),
            ["취약점 1건: GHSA-demo-0001", "고칠 버전: 아직 없음"]
        );
    }

    #[test]
    fn highest_fixed_compares_numbers_and_skips_groups_without_a_fix() {
        assert_eq!(highest_fixed(&mixed()), Some("1.10.0"));
        assert_eq!(highest_fixed(&[high("GHSA-demo-0001", None)]), None);
        assert_eq!(highest_fixed(&[]), None);
    }

    #[test]
    fn opens_on_high_and_critical_only() {
        let none = HashSet::new();
        let of = |severity| {
            opens(
                &group("GHSA-demo-0001", &[], severity, Some("3.1.1")),
                &none,
            )
        };
        assert!(of(VulnSeverity::High) && of(VulnSeverity::Critical));
        assert!(
            !of(VulnSeverity::Moderate) && !of(VulnSeverity::Low) && !of(VulnSeverity::Unknown)
        );
    }

    #[test]
    fn opens_on_a_kev_listed_cve_whatever_the_severity() {
        let kev: HashSet<String> = ["CVE-2099-0001".to_string()].into();
        for severity in [
            VulnSeverity::Unknown,
            VulnSeverity::Low,
            VulnSeverity::Moderate,
        ] {
            assert!(opens(
                &group("GHSA-demo-0001", &["CVE-2099-0001"], severity, None),
                &kev
            ));
            assert!(!opens(
                &group("GHSA-demo-0002", &["CVE-2099-0002"], severity, None),
                &kev
            ));
        }
    }

    // 알리기 쪽은 EPSS만 높아도 긴급이지만 예외는 그것으로 열리지 않는다(설계 5절의 9번).
    #[test]
    fn a_high_epss_alone_is_urgent_for_the_notice_but_does_not_open() {
        let groups = [group(
            "GHSA-demo-0001",
            &["CVE-2099-0002"],
            VulnSeverity::Moderate,
            Some("3.1.1"),
        )];
        let epss: HashMap<String, f64> = [("CVE-2099-0002".to_string(), 0.9)].into();
        assert_eq!(
            grade(&groups, &HashSet::new(), &epss).severity,
            Severity::Urgent
        );
        assert!(!opens(&groups[0], &HashSet::new()));
    }

    #[test]
    fn a_malicious_record_alone_does_not_open() {
        let bad = VulnGroup {
            malicious: vec!["MAL-2099-0001".into()],
            ..group("MAL-2099-0001", &[], VulnSeverity::Unknown, None)
        };
        assert!(!opens(&bad, &HashSet::new()));
    }
}
