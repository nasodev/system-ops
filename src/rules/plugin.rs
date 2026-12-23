// 플러그인 상태(PluginStatus)에서 finding을 만드는 규칙입니다.
// 안내만 하고 실행은 하지 않습니다.

use chrono::{DateTime, Utc};

use crate::config::{ItemKind, item_ref};
use crate::model::{Category, Finding, Menu, Severity};
use crate::plugins::{PluginStatus, UpstreamState};

// 등급 내림차순, 같은 등급은 id 순으로 돌려줍니다.
pub fn plugin_findings(statuses: &[PluginStatus], now: DateTime<Utc>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for status in statuses {
        // 못 찾은 플러그인은 다른 값이 모두 기본값이라, 찾지 못한 것만 알립니다.
        if !status.found {
            findings.push(
                base_finding(
                    "plugin.missing",
                    status,
                    Severity::Medium,
                    "플러그인을 찾을 수 없음",
                    now,
                )
                .with_suggestion(missing_suggestion(status.kind)),
            );
            continue;
        }

        match status.upstream {
            UpstreamState::Behind => {
                let mut finding = base_finding(
                    "plugin.behind",
                    status,
                    Severity::Low,
                    "원본에 새 버전이 있음",
                    now,
                )
                .with_suggestion(behind_suggestion(status.kind));
                // `if let`: latest가 있을 때만 근거를 붙입니다.
                if let Some(latest) = &status.latest {
                    let current = status
                        .version
                        .as_deref()
                        .or(status.head.as_deref())
                        .unwrap_or("버전 모름");
                    finding = finding.with_evidence(vec![format!("{current} → {latest}")]);
                }
                findings.push(finding);
            }
            UpstreamState::Ahead | UpstreamState::Diverged => findings.push(
                base_finding(
                    "plugin.unpushed",
                    status,
                    Severity::Medium,
                    "올리지 않은 커밋이 있음",
                    now,
                )
                .with_suggestion("git push 로 올리세요"),
            ),
            _ => {}
        }

        if status.dirty > 0 {
            findings.push(
                base_finding(
                    "plugin.dirty",
                    status,
                    Severity::Low,
                    "커밋하지 않은 변경이 있음",
                    now,
                )
                .with_evidence(vec![format!("변경 {}개", status.dirty)]),
            );
        }
    }
    findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
    findings
}

// 공통 값: 줄의 구분, 플러그인 메뉴, 버전 분류, 그 줄의 장비(host)입니다.
// 결과 이름은 `<규칙>:<장비>/<가리킴>`이고 project는 가리킴(`<종류>/<이름>`)입니다. 장비나 종류가 다르면 이름이 같아도 겹치지 않습니다.
// 이름에 `/`가 들 수 있어, 결과를 맞출 때는 결과 이름을 쪼개 읽지 않고 host와 project를 봅니다.
fn base_finding(
    rule: &str,
    status: &PluginStatus,
    severity: Severity,
    title: &str,
    now: DateTime<Utc>,
) -> Finding {
    let item = item_ref(status.kind, &status.name);
    let mut finding = Finding::new(
        &format!("{rule}:{}/{item}", status.device),
        status.scope,
        Menu::Plugin,
        severity,
        Category::Version,
        title,
        now,
    );
    finding.host = Some(status.device.clone());
    finding.project = Some(item);
    finding
}

// 찾을 수 없을 때 할 일도 항목 종류마다 다릅니다. 폴더를 적는 것은 도구뿐이고, 나머지는 설치된 것을 이름으로 찾습니다.
fn missing_suggestion(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Tool => "등록한 폴더를 확인하세요",
        // 프로그램은 이 줄이 되지 않습니다.
        ItemKind::ClaudePlugin | ItemKind::Marketplace | ItemKind::Skill | ItemKind::Program => {
            "설치돼 있는지 확인하고, 더 쓰지 않으면 등록을 지우세요"
        }
    }
}

// 새 버전을 받는 방법은 항목 종류마다 다릅니다.
fn behind_suggestion(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::ClaudePlugin => "Claude Code에서 /plugin 으로 업데이트하세요",
        ItemKind::Skill => "스킬 설치 도구로 업데이트하세요",
        // 도구와 마켓플레이스는 둘 다 git 저장소입니다. (프로그램은 이 줄이 되지 않습니다)
        ItemKind::Tool | ItemKind::Marketplace | ItemKind::Program => "git pull 로 받으세요",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Category, Menu, Scope, Severity};
    use crate::plugins::UpstreamState;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    // 문제가 없는 이 장비(demo-mac)의 줄입니다.
    fn ok_status(name: &str, kind: ItemKind) -> PluginStatus {
        let mut s = PluginStatus::empty(name, kind, Scope::Personal);
        s.found = true;
        s.version = Some("1.0.0".to_string());
        s.head = Some("abc1234".to_string());
        s.upstream = UpstreamState::UpToDate;
        s.device = "demo-mac".to_string();
        s
    }

    // 찾을 수 없는 이 장비(demo-mac)의 줄입니다.
    fn not_found(name: &str, kind: ItemKind, scope: Scope) -> PluginStatus {
        let mut s = PluginStatus::empty(name, kind, scope);
        s.device = "demo-mac".to_string();
        s
    }

    fn only(statuses: &[PluginStatus]) -> Finding {
        let found = plugin_findings(statuses, now());
        assert_eq!(found.len(), 1, "{found:?}");
        found.into_iter().next().unwrap()
    }

    // 공통 값입니다. project는 그 줄의 가리킴(`<종류>/<이름>`)입니다. host는 그 줄의 장비입니다.
    fn assert_common(f: &Finding, item: &str, scope: Scope) {
        assert_eq!(f.scope, scope);
        assert_eq!(f.menu, Menu::Plugin);
        assert_eq!(f.category, Category::Version);
        assert_eq!(f.project.as_deref(), Some(item));
        assert_eq!(f.host.as_deref(), Some("demo-mac"));
        assert_eq!(f.first_seen, now());
        assert_eq!(f.last_seen, now());
    }

    #[test]
    fn healthy_plugins_give_no_findings() {
        let list = [
            ok_status("a", ItemKind::Tool),
            ok_status("b@m", ItemKind::ClaudePlugin),
        ];
        assert!(plugin_findings(&list, now()).is_empty());
        // 확인하지 못한 상태(Unknown·NotChecked)도 finding이 아닙니다.
        for state in [UpstreamState::Unknown, UpstreamState::NotChecked] {
            let mut s = ok_status("c", ItemKind::Tool);
            s.upstream = state;
            assert!(plugin_findings(&[s], now()).is_empty(), "{state:?}");
        }
        // 기록을 읽지 못한 "알 수 없음" 줄도 finding이 아닙니다.
        let unknown = PluginStatus::unknown("d@m", ItemKind::ClaudePlugin, Scope::Personal);
        assert!(plugin_findings(&[unknown], now()).is_empty());
    }

    // 다른 장비와 맞지 않는다는 결과(plugin.sync)는 없어졌습니다. 어떤 상태의 줄에서도 나오지 않습니다.
    #[test]
    fn no_sync_finding_exists() {
        let states = [
            UpstreamState::UpToDate,
            UpstreamState::Behind,
            UpstreamState::Ahead,
            UpstreamState::Diverged,
            UpstreamState::Unknown,
            UpstreamState::NotChecked,
        ];
        let mut statuses = Vec::new();
        for kind in [
            ItemKind::Tool,
            ItemKind::ClaudePlugin,
            ItemKind::Marketplace,
            ItemKind::Skill,
        ] {
            for state in states {
                for (found, dirty) in [(true, 0), (true, 3), (false, 0), (false, 3)] {
                    let mut s = ok_status(&format!("{state:?}-{found}-{dirty}"), kind);
                    s.upstream = state;
                    s.found = found;
                    s.dirty = dirty;
                    statuses.push(s);
                }
            }
        }
        let findings = plugin_findings(&statuses, now());
        // 줄마다 다른 규칙의 결과는 나옵니다. (빈 목록이라 지나가는 일이 없게)
        assert!(!findings.is_empty());
        for f in &findings {
            assert!(!f.id.starts_with("plugin.sync"), "{}", f.id);
            assert_ne!(f.title, "다른 장비와 맞지 않음");
        }
    }

    #[test]
    fn ids_carry_the_device_and_the_kind() {
        // 뒤처진 도구
        let mut s = ok_status("demo", ItemKind::Tool);
        s.upstream = UpstreamState::Behind;
        let f = only(&[s]);
        assert_eq!(f.id, "plugin.behind:demo-mac/tool/demo");
        assert_eq!(f.project.as_deref(), Some("tool/demo"));

        // 찾을 수 없는 Claude 플러그인
        let s = not_found("demo@demo-market", ItemKind::ClaudePlugin, Scope::Personal);
        let f = only(&[s]);
        assert_eq!(
            f.id,
            "plugin.missing:demo-mac/claude-plugin/demo@demo-market"
        );
        assert_eq!(f.project.as_deref(), Some("claude-plugin/demo@demo-market"));

        // 이름이 같은 도구와 마켓플레이스의 dirty 결과 둘은 id가 다릅니다.
        let mut tool = ok_status("same", ItemKind::Tool);
        tool.dirty = 1;
        let mut market = ok_status("same", ItemKind::Marketplace);
        market.dirty = 1;
        let ids: Vec<String> = plugin_findings(&[tool, market], now())
            .into_iter()
            .map(|f| f.id)
            .collect();
        assert_eq!(
            ids,
            [
                "plugin.dirty:demo-mac/marketplace/same",
                "plugin.dirty:demo-mac/tool/same"
            ]
        );
    }

    // 결과 이름의 장비와 host는 그 줄의 장비입니다. 같은 항목이 두 장비에 있으면 결과도 둘이고 project(가리킴)는 같습니다.
    #[test]
    fn plugin_findings_carry_the_device_as_host() {
        let row = |device: &str| {
            let mut s = ok_status("demo-tools", ItemKind::Tool);
            s.upstream = UpstreamState::Behind;
            s.device = device.to_string();
            s
        };
        let findings = plugin_findings(&[row("demo-mini"), row("demo-mac")], now());
        let seen: Vec<(&str, Option<&str>, Option<&str>)> = findings
            .iter()
            .map(|f| (f.id.as_str(), f.host.as_deref(), f.project.as_deref()))
            .collect();
        assert_eq!(
            seen,
            [
                (
                    "plugin.behind:demo-mac/tool/demo-tools",
                    Some("demo-mac"),
                    Some("tool/demo-tools")
                ),
                (
                    "plugin.behind:demo-mini/tool/demo-tools",
                    Some("demo-mini"),
                    Some("tool/demo-tools")
                ),
            ]
        );
    }

    // 등급·제목·안내는 그대로입니다. 뒤처짐과 찾을 수 없음의 안내만 종류마다 다릅니다.
    #[test]
    fn severities_titles_and_suggestions_are_unchanged() {
        // plugin.missing
        let mut s = not_found("gone", ItemKind::Tool, Scope::Company);
        s.dirty = 3; // 못 찾았으면 다른 규칙은 내지 않습니다.
        let f = only(&[s]);
        assert_eq!(f.id, "plugin.missing:demo-mac/tool/gone");
        assert_eq!(f.severity, Severity::Medium);
        assert_eq!(f.title, "플러그인을 찾을 수 없음");
        assert_eq!(f.suggestion.as_deref(), Some("등록한 폴더를 확인하세요"));
        assert_common(&f, "tool/gone", Scope::Company);

        // 찾을 수 없음의 안내는 종류마다 다릅니다. 폴더가 없는 종류는 설치를 확인하거나 등록을 지우라고 합니다.
        for kind in [
            ItemKind::ClaudePlugin,
            ItemKind::Marketplace,
            ItemKind::Skill,
        ] {
            let f = only(&[not_found("gone", kind, Scope::Personal)]);
            assert_eq!(
                f.id,
                format!("plugin.missing:demo-mac/{}/gone", kind.as_str())
            );
            assert_eq!(f.severity, Severity::Medium);
            assert_eq!(f.title, "플러그인을 찾을 수 없음");
            assert_eq!(
                f.suggestion.as_deref(),
                Some("설치돼 있는지 확인하고, 더 쓰지 않으면 등록을 지우세요"),
                "{kind:?}"
            );
        }

        // plugin.behind (version과 latest가 있으면 evidence)
        let mut s = ok_status("demo@m", ItemKind::ClaudePlugin);
        s.upstream = UpstreamState::Behind;
        s.latest = Some("2.0.0".to_string());
        let f = only(&[s]);
        assert_eq!(f.id, "plugin.behind:demo-mac/claude-plugin/demo@m");
        assert_eq!(f.severity, Severity::Low);
        assert_eq!(f.title, "원본에 새 버전이 있음");
        assert_eq!(f.evidence, vec!["1.0.0 → 2.0.0"]);
        assert_common(&f, "claude-plugin/demo@m", Scope::Personal);

        // plugin.unpushed (Ahead와 Diverged)
        for state in [UpstreamState::Ahead, UpstreamState::Diverged] {
            let mut s = ok_status("repo", ItemKind::Tool);
            s.upstream = state;
            let f = only(&[s]);
            assert_eq!(f.id, "plugin.unpushed:demo-mac/tool/repo");
            assert_eq!(f.severity, Severity::Medium);
            assert_eq!(f.title, "올리지 않은 커밋이 있음");
            assert_eq!(f.suggestion.as_deref(), Some("git push 로 올리세요"));
            assert_common(&f, "tool/repo", Scope::Personal);
        }

        // plugin.dirty
        let mut s = ok_status("repo", ItemKind::Tool);
        s.dirty = 2;
        let f = only(&[s]);
        assert_eq!(f.id, "plugin.dirty:demo-mac/tool/repo");
        assert_eq!(f.severity, Severity::Low);
        assert_eq!(f.title, "커밋하지 않은 변경이 있음");
        assert_eq!(f.evidence, vec!["변경 2개"]);
        assert_eq!(f.suggestion, None);
        assert_common(&f, "tool/repo", Scope::Personal);

        // 뒤처짐의 안내: Claude 플러그인, 도구와 마켓플레이스, 스킬
        let cases = [
            (
                ItemKind::ClaudePlugin,
                "Claude Code에서 /plugin 으로 업데이트하세요",
            ),
            (ItemKind::Tool, "git pull 로 받으세요"),
            (ItemKind::Marketplace, "git pull 로 받으세요"),
            (ItemKind::Skill, "스킬 설치 도구로 업데이트하세요"),
        ];
        for (kind, expected) in cases {
            let mut s = ok_status("p", kind);
            s.upstream = UpstreamState::Behind;
            let f = only(&[s]);
            assert_eq!(f.id, format!("plugin.behind:demo-mac/{}/p", kind.as_str()));
            assert_eq!(f.severity, Severity::Low);
            assert_eq!(f.title, "원본에 새 버전이 있음");
            assert_eq!(f.suggestion.as_deref(), Some(expected), "{kind:?}");
        }
    }

    #[test]
    fn evidence_uses_head_when_there_is_no_version_and_is_empty_without_latest() {
        let mut s = ok_status("repo", ItemKind::Marketplace);
        s.version = None;
        s.upstream = UpstreamState::Behind;
        s.latest = Some("def5678".to_string());
        assert_eq!(only(&[s]).evidence, vec!["abc1234 → def5678"]);

        // latest가 없으면(git 원본 비교) 근거 문장도 없습니다.
        let mut s = ok_status("repo", ItemKind::Tool);
        s.upstream = UpstreamState::Behind;
        assert!(only(&[s]).evidence.is_empty());
    }

    #[test]
    fn several_rules_can_fire_for_one_plugin_and_are_sorted() {
        let mut a = ok_status("a", ItemKind::Tool);
        a.dirty = 1; // low
        a.upstream = UpstreamState::Behind; // low
        let mut b = ok_status("b", ItemKind::Tool);
        b.upstream = UpstreamState::Ahead; // medium
        let c = not_found("c", ItemKind::Tool, Scope::Personal); // medium

        let ids: Vec<String> = plugin_findings(&[a, b, c], now())
            .into_iter()
            .map(|f| f.id)
            .collect();
        assert_eq!(
            ids,
            [
                "plugin.missing:demo-mac/tool/c",
                "plugin.unpushed:demo-mac/tool/b",
                "plugin.behind:demo-mac/tool/a",
                "plugin.dirty:demo-mac/tool/a"
            ]
        );
    }
}
