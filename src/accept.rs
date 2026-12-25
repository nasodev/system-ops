// 수용 목록([[accepted]])을 결과 id에 맞추는 한 곳이다. 맞는지(accepts), 맞지 않는 항목(unmatched), 그것을 알리는 글을 여기서만 정한다.
// 어떤 종류의 결과를 수용할 수 있는지는 부르는 쪽이 가린다.

use chrono::NaiveDate;

use crate::config::{AcceptedItem, Config, ItemKind, item_ref};
use crate::update::line::shown_name;

const PACKAGE: &str = "vuln.package:";

// 나9. 버전을 떼는 것은 vuln.package의 id뿐이고 마지막 @에서 뗀다(npm의 범위 이름 @demo/pkg에도 @가 있다).
fn same(item_id: &str, id: &str) -> bool {
    item_id == id
        || (id.starts_with(PACKAGE)
            && id
                .rsplit_once('@')
                .is_some_and(|(front, _)| front == item_id))
}

// 나36, 결정 10. 설정에서 id를 지어 글자 그대로 견준다. 장비가 정해지지 않은 항목(item_device가 None)과
// 장비가 [[devices]]에 없는 항목(검사에만 걸리는 설정에서 생긴다. 보이는 보고서의 걸음 5와 같은 물음)은 가리키는 id가 없다.
fn points_at_a_registration(cfg: &Config, id: &str) -> bool {
    let registered = |device: &str| cfg.devices.iter().any(|d| d.name == device);
    cfg.items.iter().any(|item| {
        let device = cfg.item_device(item).filter(|device| registered(device));
        device.is_some_and(|device| match item.kind {
            ItemKind::Program => ["outdated", "eol", "vuln"]
                .iter()
                .any(|rule| id == format!("program.{rule}:{device}/{}", item.name)),
            kind => ["missing", "behind", "unpushed", "dirty"]
                .iter()
                .any(|rule| id == format!("plugin.{rule}:{device}/{}", item_ref(kind, &item.name))),
        })
    }) || cfg.projects.iter().any(|p| {
        id.strip_prefix(PACKAGE)
            .and_then(|rest| rest.strip_prefix(p.name.as_str()))
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(|rest| !rest.is_empty())
    })
}

// 수용 항목 가운데 이 결과 id와 맞고(나9) 기한이 남은(나10: until이 없거나 today <= until) 것이 하나라도 있는가.
// today는 부르는 쪽이 넘기는 이 장비의 지역 날짜다. 어떤 종류를 수용할 수 있는지는 부르는 쪽이 가린다(나12).
pub fn accepts(accepted: &[AcceptedItem], id: &str, today: NaiveDate) -> bool {
    accepted
        .iter()
        .any(|a| same(&a.id, id) && a.until.is_none_or(|until| today <= until))
}

// 맞지 않는 항목(나36)의 id를 설정의 차례로 준다. until과 지금의 결과는 보지 않는다.
pub fn unmatched(cfg: &Config) -> Vec<&str> {
    cfg.accepted
        .iter()
        .map(|a| a.id.as_str())
        .filter(|id| !points_at_a_registration(cfg, id))
        .collect()
}

// report의 글 꼴 끝에 붙는 줄들: 빈 줄, 머리, id마다 한 줄. 맞지 않는 항목이 없으면 빈 Vec.
pub fn report_lines(unmatched: &[&str]) -> Vec<String> {
    if unmatched.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![
        String::new(),
        format!(
            "수용 목록에 지금의 결과 이름과 맞지 않는 항목 {}개",
            unmatched.len()
        ),
    ];
    lines.extend(unmatched.iter().map(|id| format!("  {}", shown_name(id))));
    lines
}

// agent wake가 표준 오류에 찍는 고정된 글(wake::wake_line과 다른 것이다)
pub fn count_line(count: usize) -> String {
    format!("수용 목록에 지금의 결과 이름과 맞지 않는 항목 {count}개 (자세한 것은 agent-wake.log)")
}

// agent-wake.log에 적는 한 줄
pub fn log_line(id: &str) -> String {
    format!("수용 목록의 맞지 않는 항목: {}", shown_name(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DeviceEntry, ItemConfig};
    use crate::model::{DeviceKind, Scope};

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn entry(id: &str, until: Option<&str>) -> AcceptedItem {
        AcceptedItem {
            id: id.to_string(),
            reason: String::new(),
            until: until.map(day),
        }
    }

    // 12월 21일에 그 결과 id를 가리는가
    fn hit(items: &[AcceptedItem], id: &str) -> bool {
        accepts(items, id, day("2026-12-21"))
    }

    // 이 맥 demo-mac과 다른 장비 demo-mini. 장비를 적지 않은 프로그램 demo·도구 demo-tools·스킬 demo-org/demo-skill, demo-mini의 프로그램 demo-cli와 플러그인 demo@demo-market, 폴더 없이 등록한 프로젝트 demo-blog.
    fn conf(ids: &[&str]) -> Config {
        let device = |name: &str| DeviceEntry {
            name: name.to_string(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: None,
        };
        let on = |device: Option<&str>, kind, name: &str| ItemConfig {
            device: device.map(str::to_string),
            ..ItemConfig::new(kind, name)
        };
        Config {
            devices: vec![device("demo-mac"), device("demo-mini")],
            this_device: Some("demo-mac".to_string()),
            items: vec![
                on(None, ItemKind::Program, "demo"),
                on(None, ItemKind::Tool, "demo-tools"),
                on(None, ItemKind::Skill, "demo-org/demo-skill"),
                on(Some("demo-mini"), ItemKind::Program, "demo-cli"),
                on(
                    Some("demo-mini"),
                    ItemKind::ClaudePlugin,
                    "demo@demo-market",
                ),
            ],
            projects: vec![crate::deploy::testkit::project("demo-blog", None)],
            accepted: ids.iter().map(|id| entry(id, None)).collect(),
            ..Config::default()
        }
    }

    // 그 id들을 수용 목록에 적은 설정에서 맞지 않는 항목
    fn left(ids: &[&str]) -> Vec<String> {
        unmatched(&conf(ids))
            .into_iter()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn an_item_matches_the_same_id() {
        for id in [
            "program.outdated:demo-mac/demo",
            "plugin.behind:demo-mac/tool/demo-tools",
            "vuln.package:demo-blog/npm/lodash@4.17.20",
        ] {
            assert!(hit(&[entry(id, None)], id), "{id}");
        }
        assert!(!hit(&[], "program.outdated:demo-mac/demo"));
        assert!(!hit(
            &[entry("program.outdated:demo-mac/demo", None)],
            "program.eol:demo-mac/demo"
        ));
    }

    #[test]
    fn a_package_item_without_the_version_matches_every_version() {
        let lodash = [entry("vuln.package:demo-blog/npm/lodash", None)];
        for version in ["4.17.20", "4.17.21"] {
            assert!(
                hit(
                    &lodash,
                    &format!("vuln.package:demo-blog/npm/lodash@{version}")
                ),
                "{version}"
            );
        }
        assert!(!hit(
            &lodash,
            "vuln.package:demo-blog/npm/lodash-es@4.17.21"
        ));
    } // 이름의 앞머리만 같은 다른 패키지

    #[test]
    fn a_package_item_with_a_version_matches_that_version_only() {
        let pinned = [entry("vuln.package:demo-blog/npm/lodash@4.17.20", None)];
        assert!(hit(&pinned, "vuln.package:demo-blog/npm/lodash@4.17.20"));
        assert!(!hit(&pinned, "vuln.package:demo-blog/npm/lodash@4.17.21"));
    }

    #[test]
    fn only_package_ids_drop_the_version() {
        assert!(!hit(
            &[entry("program.outdated:demo-mac/demo", None)],
            "program.outdated:demo-mac/demo@1"
        ));
        assert!(!hit(
            &[entry("plugin.behind:demo-mini/claude-plugin/demo", None)],
            "plugin.behind:demo-mini/claude-plugin/demo@demo-market"
        ));
    } // 플러그인 이름의 @ 뒤는 버전이 아니다

    #[test]
    fn a_scoped_npm_name_keeps_its_own_at_sign() {
        let id = "vuln.package:demo-blog/npm/@demo/pkg@1.2.3";
        assert!(hit(
            &[entry("vuln.package:demo-blog/npm/@demo/pkg", None)],
            id
        ));
        assert!(hit(&[entry(id, None)], id));
        // 첫 @에서 자르면 이 항목이 그 프로젝트의 npm 범위 패키지 모두에 맞는다(Review Focus 3).
        let bare = [entry("vuln.package:demo-blog/npm/", None)];
        assert!(!hit(&bare, id));
        assert!(!hit(&bare, "vuln.package:demo-blog/npm/lodash@4.17.21"));
    }

    #[test]
    fn until_covers_that_day_and_not_the_next() {
        let items = [entry("program.eol:demo-mac/demo", Some("2026-12-31"))];
        let on = |today: &str| accepts(&items, "program.eol:demo-mac/demo", day(today));
        assert_eq!(
            (on("2026-12-30"), on("2026-12-31"), on("2027-01-01")),
            (true, true, false)
        );
    }

    #[test]
    fn an_item_without_until_never_ends() {
        let items = [entry("program.eol:demo-mac/demo", None)];
        for today in ["2026-12-21", "2099-12-31"] {
            assert!(
                accepts(&items, "program.eol:demo-mac/demo", day(today)),
                "{today}"
            );
        }
    }

    #[test]
    fn any_live_item_is_enough() {
        let id = "vuln.package:demo-blog/npm/lodash@4.17.20";
        let items = [
            entry(id, Some("2026-12-01")),
            entry("vuln.package:demo-blog/npm/lodash", Some("2027-01-31")),
        ];
        assert!(hit(&items, id));
        assert!(!hit(&items[..1], id));
    } // 기한이 지난 항목뿐이면 가리지 않는다

    #[test]
    fn ids_of_unregistered_devices_and_projects_are_unmatched() {
        // 끝의 것은 항목의 이름을 demo로 바꾸기 전의 id다
        let ids = [
            "program.outdated:demo-gone/demo",
            "plugin.dirty:demo-gone/tool/demo-tools",
            "vuln.package:demo-gone/npm/lodash",
            "program.eol:demo-mac/demo-old",
        ];
        assert_eq!(left(&ids), ids);
        // 항목이 적은 장비가 [[devices]]에 없으면(검사에만 걸리는 설정) 그 항목의 id도 맞지 않는다. 장비를 등록하면 맞는다.
        let id = "program.outdated:demo-gone/demo-gone-cli";
        let mut cfg = conf(&[id]);
        cfg.items.push(ItemConfig {
            device: Some("demo-gone".to_string()),
            ..ItemConfig::new(ItemKind::Program, "demo-gone-cli")
        });
        assert_eq!(unmatched(&cfg), [id]);
        cfg.devices.push(DeviceEntry {
            name: "demo-gone".to_string(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: None,
        });
        assert!(unmatched(&cfg).is_empty());
    }

    #[test]
    fn ids_of_kinds_that_cannot_be_accepted_are_unmatched() {
        // 끝의 둘은 옛 결과 이름(장비가 없던 꼴)과 수용하지 않는 종류다
        let ids = [
            "program.unread:demo-mac/demo",
            "program.update-failed:demo-mac/demo",
            "lookup.failed:npm",
            "vuln.unverifiable:demo-blog",
            "plugin.missing:tool/demo-tools",
            "deploy.gone:demo-mac/demo-blog",
        ];
        assert_eq!(left(&ids), ids);
    }

    #[test]
    fn a_registered_item_with_no_result_now_is_matched() {
        // 보고서를 보지 않는다
        assert!(
            left(&[
                "program.eol:demo-mac/demo",
                "plugin.unpushed:demo-mac/tool/demo-tools",
                "vuln.package:demo-blog/npm/lodash"
            ])
            .is_empty()
        );
    }

    #[test]
    fn an_expired_item_is_still_matched() {
        let mut cfg = conf(&[]);
        cfg.accepted = vec![entry("program.eol:demo-mac/demo", Some("2020-01-01"))];
        assert!(unmatched(&cfg).is_empty());
    }

    #[test]
    fn plugin_ids_are_matched_by_device_kind_and_name_for_the_four_rules() {
        let four: Vec<String> = ["missing", "behind", "unpushed", "dirty"]
            .iter()
            .flat_map(|rule| {
                [
                    format!("plugin.{rule}:demo-mini/claude-plugin/demo@demo-market"),
                    format!("plugin.{rule}:demo-mac/skill/demo-org/demo-skill"),
                ]
            })
            .collect();
        assert!(left(&four.iter().map(String::as_str).collect::<Vec<_>>()).is_empty()); // 이름에 /와 @가 들어도 지은 id와 글자 그대로 견준다
        let off = [
            "plugin.sync:demo-mini/claude-plugin/demo@demo-market",
            "plugin.behind:demo-mac/claude-plugin/demo@demo-market",
            "plugin.behind:demo-mini/tool/demo@demo-market",
            "plugin.behind:demo-mini/claude-plugin/demo",
            "plugin.behind:demo-mini/tool/demo-tools",
            "plugin.behind:demo-mac/skill/demo-org",
        ];
        assert_eq!(left(&off), off); // 모르는 규칙, 다른 장비의 같은 이름, 다른 종류, @ 앞까지만, 장비를 적지 않은 도구는 이 맥의 것, / 앞까지만
        assert!(left(&["plugin.behind:demo-mac/tool/demo-tools"]).is_empty());
    }

    #[test]
    fn program_ids_are_matched_for_outdated_eol_and_vuln_only() {
        assert!(
            left(&[
                "program.outdated:demo-mac/demo",
                "program.eol:demo-mac/demo",
                "program.vuln:demo-mac/demo",
                "program.outdated:demo-mini/demo-cli",
                "program.eol:demo-mini/demo-cli",
                "program.vuln:demo-mini/demo-cli"
            ])
            .is_empty()
        );
        let off = [
            "program.outdated:demo-mini/demo",
            "program.missing:demo-mac/demo",
            "plugin.behind:demo-mac/program/demo",
            "program.outdated:demo-mac/demo-tools",
            "program.vuln:demo-mini/demo",
            "program.vuln:demo-mac/demo-tools",
        ];
        assert_eq!(left(&off), off); // 다른 장비, 모르는 규칙, 프로그램을 플러그인의 꼴로, 도구를 프로그램의 꼴로
        let mut unbound = conf(&[
            "program.outdated:demo-mac/demo",
            "program.outdated:demo-mini/demo-cli",
        ]);
        unbound.this_device = None;
        assert_eq!(unmatched(&unbound), ["program.outdated:demo-mac/demo"]);
    } // 장비가 정해지지 않은 항목은 가리키는 id가 없다

    // 기한이 지난 수용은 취약점 결과를 가리지 않습니다. 다른 규칙이나 다른 장비의 것도 가리지 않습니다.
    #[test]
    fn a_program_vuln_item_hides_only_that_program_until_its_day() {
        let items = [entry("program.vuln:demo-mac/demo", Some("2026-12-31"))];
        for (id, today, hidden) in [
            ("program.vuln:demo-mac/demo", "2026-12-31", true),
            ("program.vuln:demo-mac/demo", "2027-01-01", false),
            ("program.outdated:demo-mac/demo", "2026-12-31", false),
            ("program.vuln:demo-mini/demo", "2026-12-31", false),
            ("program.vuln:demo-mac/demo-cli", "2026-12-31", false),
        ] {
            assert_eq!(accepts(&items, id, day(today)), hidden, "{id} {today}");
        }
    }

    #[test]
    fn package_ids_are_matched_by_the_registered_project_prefix() {
        assert!(
            left(&[
                "vuln.package:demo-blog/npm/lodash",
                "vuln.package:demo-blog/npm/lodash@4.17.20",
                "vuln.package:demo-blog/npm/@demo/pkg",
                "vuln.package:demo-blog/x"
            ])
            .is_empty()
        );
        let off = [
            "vuln.package:demo/npm/lodash",
            "vuln.package:demo-blog/",
            "vuln.package:demo-blog",
            "vuln.package:demo-blog-old/npm/lodash",
        ];
        assert_eq!(left(&off), off);
    } // 앞머리만 같은 이름과 앞머리뿐인 id

    #[test]
    fn unmatched_keeps_the_config_order() {
        assert_eq!(
            left(&[
                "lookup.failed:npm",
                "program.eol:demo-mac/demo",
                "program.eol:demo-gone/demo",
                "vuln.package:demo-blog/npm/lodash",
                "lookup.failed:github"
            ]),
            [
                "lookup.failed:npm",
                "program.eol:demo-gone/demo",
                "lookup.failed:github"
            ]
        );
    }

    #[test]
    fn the_count_line_counts_the_unmatched_items() {
        assert_eq!(
            count_line(2),
            "수용 목록에 지금의 결과 이름과 맞지 않는 항목 2개 (자세한 것은 agent-wake.log)"
        );
    }

    #[test]
    fn the_report_and_log_lines_show_ids_as_shown_names() {
        let raw = "program.eol:demo-gone/de\nmo\u{1b}[2J";
        assert_eq!(
            report_lines(&["lookup.failed:npm", raw]),
            [
                "",
                "수용 목록에 지금의 결과 이름과 맞지 않는 항목 2개",
                "  lookup.failed:npm",
                "  program.eol:demo-gone/de\\nmo\\u{1b}[2J"
            ]
        );
        assert_eq!(
            log_line(raw),
            "수용 목록의 맞지 않는 항목: program.eol:demo-gone/de\\nmo\\u{1b}[2J"
        );
        assert_eq!(report_lines(&[]), Vec::<String>::new());
    }
}
