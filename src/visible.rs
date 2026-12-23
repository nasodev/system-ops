// 저장된 보고서를 지금 설정으로 걸러 보이는 한 곳이다(걸음 1~5). 저장된 보고서를 읽어 보이는 곳은 모두 visible이나 read_visible을 거친다.
// 읽기만 하고 파일을 고치지 않는다. 점검이 지난 보고서를 넘겨받을 때는 같은 걸음 2~5(carried)를 쓴다.

use std::path::Path;

use crate::check::{checkable_projects, guard_for, names_in};
use crate::config::{Config, ItemConfig, ItemKind, KeptDevice, item_ref};
use crate::copy::status::{self, Seen};
use crate::deploy::keep::keep_personal_deploy;
use crate::model::{Menu, Scope};
use crate::report::{
    Report, ReportFile, drop_unregistered, keep_devices, keep_personal_remotes, read_report,
};

pub const NO_CONFIG_TEXT: &str = "설정을 읽지 못해 보고서를 보이지 않습니다";

// 걸음 5: 플러그인 줄과 플러그인 결과 가운데, 그 장비가 지금 등록돼 있고 그 장비에 지금 등록된 항목의 것이며 지금의 구분(Config::item_scope)이
// 보고서의 구분(report.file.scope())과 같은 항목의 것만 남긴다. 맞는 항목을 찾지 못한 플러그인 결과는 뺀다.
// 결과는 host와 project로 같은 항목을 찾는다(결과 이름을 쪼개 읽지 않는다).
fn keep_items(mut report: Report, cfg: &Config) -> Report {
    let scope = report.file.scope();
    let registered = |device: &str| cfg.devices.iter().any(|d| d.name == device);
    let fits = |item: &ItemConfig| cfg.item_scope(item) == Some(scope);
    report.plugins.retain(|p| {
        registered(&p.device)
            && cfg
                .find_item_on(Some(p.device.as_str()), p.kind, &p.name)
                .is_some_and(fits)
    });
    report.findings.retain(|f| {
        f.menu != Menu::Plugin
            || f.host.as_deref().is_some_and(|host| {
                let item = cfg.items.iter().find(|item| {
                    item.kind != ItemKind::Program
                        && cfg.item_device(item) == Some(host)
                        && f.project.as_deref() == Some(item_ref(item.kind, &item.name).as_str())
                });
                registered(host) && item.is_some_and(fits)
            })
    });
    report
}

// 걸음 2 → 3 → 4 → 5. keep이 None이면 3번을 건너뛴다(옵션 device가 꺼진 점검이 넘겨받을 때만 None이다).
pub(crate) fn carried(
    report: Report,
    cfg: &Config,
    seen: &Seen,
    keep: Option<&[KeptDevice]>,
) -> Report {
    let scope = report.file.scope();
    let report = drop_unregistered(report, &names_in(&checkable_projects(cfg, seen), scope));
    let report = match keep {
        Some(keep) => keep_devices(report, keep),
        None => report,
    };
    keep_items(personal_steps(report, cfg), cfg)
}

// 걸음 4: 개인 보고서에만 대는 두 규칙(주인이 개인 계정 목록에 있는 원격만 남기기, 장비 구역의 deploy 칸을 그 서버의 거르개에 다시 대기).
// 회사 보고서는 그대로 돌려준다. 점검(check::merge_and_write)과 보이는 보고서(carried)가 함께 불러 두 곳이 같은 것을 거른다.
pub(crate) fn personal_steps(report: Report, cfg: &Config) -> Report {
    if report.file.scope() == Scope::Personal {
        keep_personal_deploy(
            keep_personal_remotes(report, &cfg.identity),
            &cfg.identity,
            &|server: &str| guard_for(cfg, server),
        )
    } else {
        report
    }
}

// 걸음 1~5. report.file이 at과 다르면 None. 3번은 늘 cfg.device_keep_list(at.scope())로 건다.
pub fn visible(report: Report, at: ReportFile, cfg: &Config, seen: &Seen) -> Option<Report> {
    if report.file != at {
        return None;
    }
    let keep = cfg.device_keep_list(at.scope());
    Some(carried(report, cfg, seen, Some(keep.as_slice())))
}

// read_report 뒤 visible. 파일이 없으면 Ok(None), 읽지 못하면 read_report의 Err 그대로. 파일을 쓰지 않는다.
pub fn read_visible(
    data_dir: &Path,
    config_file: &Path,
    at: ReportFile,
    cfg: &Config,
) -> anyhow::Result<Option<Report>> {
    // 복사본을 두는 프로젝트의 줄은 상태 파일에 그 프로젝트가 적혀 있을 때만 남깁니다(8.5). 상태 파일은 읽기만 합니다.
    let seen = status::read(data_dir, config_file);
    Ok(read_report(data_dir, at)?.and_then(|report| visible(report, at, cfg, &seen)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::collect::device::{ProgramStatus, ProgramVersion};
    use crate::collect::git::classify_remote;
    use crate::config::{DeviceEntry, ProjectConfig};
    use crate::copy::status::{Line, Status};
    use crate::deploy::testkit::{logins, project};
    use crate::model::{Category, DeviceKind, Finding, SCHEMA_VERSION, Severity};
    use crate::plugins::PluginStatus;
    use crate::report::tests::{candidate, linked, project_summary, section};
    use crate::report::{DeviceSection, GitSummary, ProjectSummary, write_report};
    use chrono::{DateTime, Utc};
    const MINI: &str = "demo-mini";
    const SERVER: &str = "demo-server";
    const WORK: &str = "demo-work";
    fn at() -> DateTime<Utc> {
        "2026-12-21T07:00:00Z".parse().unwrap()
    }
    fn device(name: &str, kind: DeviceKind, scope: Scope) -> DeviceEntry {
        DeviceEntry {
            name: name.to_string(),
            kind,
            scope,
            ssh: Some(name.to_string()),
        }
    }
    fn item(device: &str, kind: ItemKind, name: &str, scope: Option<Scope>) -> ItemConfig {
        ItemConfig {
            device: Some(device.to_string()),
            scope,
            ..ItemConfig::new(kind, name)
        }
    }
    // 개인 PC demo-mini(프로그램 demo·demo-node, 개인 구분의 도구·플러그인·마켓플레이스·스킬 하나씩), 개인 서버 demo-server, 회사 PC demo-work(프로그램 demo-cli, 회사 도구 demo-tools).
    // 개인 프로젝트 demo-blog(원격의 주인 demo, demo-server에 떠 있다고 적음)와 회사 프로젝트 demo-svc. 개인 계정은 demo 하나다.
    pub(crate) fn conf() -> Config {
        let own = Some(Scope::Personal);
        Config {
            identity: logins(&["demo"]),
            devices: vec![
                device(MINI, DeviceKind::Pc, Scope::Personal),
                device(SERVER, DeviceKind::Server, Scope::Personal),
                device(WORK, DeviceKind::Pc, Scope::Company),
            ],
            projects: vec![
                ProjectConfig {
                    path: Some("~/code/demo-blog".to_string()),
                    ..project("demo-blog", Some("https://github.com/demo/demo-blog.git"))
                },
                ProjectConfig {
                    scope: Scope::Company,
                    path: Some("~/work/demo-svc".to_string()),
                    deployed: None,
                    ..project("demo-svc", None)
                },
            ],
            items: vec![
                item(MINI, ItemKind::Program, "demo", None),
                item(MINI, ItemKind::Program, "demo-node", None),
                item(WORK, ItemKind::Program, "demo-cli", None),
                item(MINI, ItemKind::Tool, "demo-tools", own),
                item(MINI, ItemKind::ClaudePlugin, "demo@demo-market", own),
                item(MINI, ItemKind::Marketplace, "demo-market", own),
                item(MINI, ItemKind::Skill, "demo-skill", own),
                item(WORK, ItemKind::Tool, "demo-tools", Some(Scope::Company)),
            ],
            ..Config::default()
        }
    }
    fn found(id: &str, scope: Scope, menu: Menu, host: Option<&str>, of: Option<&str>) -> Finding {
        Finding {
            host: host.map(str::to_string),
            project: of.map(str::to_string),
            ..Finding::new(
                id,
                scope,
                menu,
                Severity::Low,
                Category::Version,
                "demo",
                at(),
            )
        }
    }
    // 그 장비의 플러그인 줄과 그 줄의 결과(점검이 만드는 꼴: host가 장비, project가 `<종류>/<이름>`)
    fn plugin(device: &str, kind: ItemKind, name: &str, scope: Scope) -> (PluginStatus, Finding) {
        let of = item_ref(kind, name);
        (
            PluginStatus {
                device: device.to_string(),
                ..PluginStatus::empty(name, kind, scope)
            },
            found(
                &format!("plugin.behind:{device}/{of}"),
                scope,
                Menu::Plugin,
                Some(device),
                Some(&of),
            ),
        )
    }
    fn programs(device: &str, names: &[&str]) -> DeviceSection {
        DeviceSection::read(
            device,
            at(),
            None,
            names
                .iter()
                .map(|name| ProgramVersion::new(name, ProgramStatus::Latest))
                .collect(),
        )
    }
    fn report(
        file: ReportFile,
        projects: Vec<ProjectSummary>,
        devices: Vec<DeviceSection>,
        findings: Vec<Finding>,
        plugins: Vec<PluginStatus>,
    ) -> Report {
        Report {
            schema_version: SCHEMA_VERSION,
            file,
            generated_at: at(),
            projects,
            devices,
            findings,
            plugins,
            lookups: vec![],
        }
    }
    // conf()에 맞는 개인 보고서: 프로젝트 줄 하나, 구역 둘(서버 구역에 떠 있는 줄 하나), 플러그인 줄 넷, 결과 일곱(플러그인 넷, 취약점, 프로그램, 떠 있는 것).
    pub(crate) fn personal() -> Report {
        let (lines, mut findings): (Vec<_>, Vec<_>) = [
            (ItemKind::Tool, "demo-tools"),
            (ItemKind::ClaudePlugin, "demo@demo-market"),
            (ItemKind::Marketplace, "demo-market"),
            (ItemKind::Skill, "demo-skill"),
        ]
        .into_iter()
        .map(|(kind, name)| plugin(MINI, kind, name, Scope::Personal))
        .unzip();
        findings.extend([
            found(
                "vuln.package:demo-blog/npm/lodash@4.17.20",
                Scope::Personal,
                Menu::Project,
                None,
                Some("demo-blog"),
            ),
            found(
                "program.outdated:demo-mini/demo",
                Scope::Personal,
                Menu::Program,
                Some(MINI),
                None,
            ),
            found(
                "deploy.mismatch:demo-server/demo-blog",
                Scope::Personal,
                Menu::Program,
                Some(SERVER),
                Some("demo-blog"),
            ),
        ]);
        let server = DeviceSection {
            deploy: Some(section(vec![linked("demo-blog")])),
            ..programs(SERVER, &[])
        };
        report(
            ReportFile::Personal,
            vec![project_summary("demo-blog", at())],
            vec![programs(MINI, &["demo", "demo-node"]), server],
            findings,
            lines,
        )
    }
    // conf()에 맞는 회사 보고서: 프로젝트 줄 하나, 구역 하나, 플러그인 줄 하나, 결과 셋(플러그인, 취약점, 프로그램).
    pub(crate) fn company() -> Report {
        let (line, finding) = plugin(WORK, ItemKind::Tool, "demo-tools", Scope::Company);
        let svc = ProjectSummary {
            scope: Scope::Company,
            ..project_summary("demo-svc", at())
        };
        report(
            ReportFile::Local,
            vec![svc],
            vec![programs(WORK, &["demo-cli"])],
            vec![
                finding,
                found(
                    "vuln.package:demo-svc/npm/lodash@4.17.20",
                    Scope::Company,
                    Menu::Project,
                    None,
                    Some("demo-svc"),
                ),
                found(
                    "program.outdated:demo-work/demo-cli",
                    Scope::Company,
                    Menu::Program,
                    Some(WORK),
                    None,
                ),
            ],
            vec![line],
        )
    }
    fn git(remotes: &[(&str, &str)]) -> GitSummary {
        GitSummary {
            branch: None,
            head: None,
            remotes: remotes
                .iter()
                .map(|(name, url)| classify_remote(name, url))
                .collect(),
            last_commit_at: None,
            from: Default::default(),
            fetched_at: None,
        }
    }
    // 그 보고서의 자리에서 본 보이는 보고서
    fn shown(report: Report, cfg: &Config) -> Report {
        let at = report.file;
        visible(report, at, cfg, &Seen::Missing).unwrap()
    }
    fn projects(r: &Report) -> Vec<&str> {
        r.projects.iter().map(|p| p.name.as_str()).collect()
    }
    fn ids(r: &Report) -> Vec<&str> {
        r.findings.iter().map(|f| f.id.as_str()).collect()
    }
    fn sections(r: &Report) -> Vec<&str> {
        r.devices.iter().map(|d| d.name.as_str()).collect()
    }
    fn rows(r: &Report) -> Vec<(&str, ItemKind, &str)> {
        r.plugins
            .iter()
            .map(|p| (p.device.as_str(), p.kind, p.name.as_str()))
            .collect()
    }
    // 보고서의 JSON 어디에든 그 글이 있는가(줄, 결과, 구역, 떠 있는 줄을 한 번에 본다)
    fn has(r: &Report, word: &str) -> bool {
        serde_json::to_string(r).unwrap().contains(word)
    }

    #[test]
    fn a_report_of_the_other_file_is_not_shown() {
        assert_eq!(
            visible(company(), ReportFile::Personal, &conf(), &Seen::Missing),
            None
        );
        assert_eq!(
            visible(personal(), ReportFile::Local, &conf(), &Seen::Missing),
            None
        );
    }

    #[test]
    fn a_removed_project_is_not_shown() {
        let mut cfg = conf();
        cfg.projects.retain(|p| p.name != "demo-blog");
        let seen = shown(personal(), &cfg);
        assert!(!has(&seen, "demo-blog"), "{seen:?}"); // 줄과 취약점 결과, 서버 구역의 떠 있는 줄과 그 결과까지
        assert_eq!(
            (sections(&seen), rows(&seen).len(), ids(&seen).len()),
            (vec![MINI, SERVER], 4, 5)
        );
    } // 그 밖의 것은 남는다

    #[test]
    fn a_blocked_project_is_not_shown() {
        let mut cfg = conf();
        cfg.identity = logins(&["demo-other"]); // 원격의 주인 demo가 개인 계정 목록에 없다
        let seen = shown(personal(), &cfg);
        assert!(!has(&seen, "demo-blog"), "{seen:?}");
        assert_eq!(ids(&seen).len(), 5);
    }

    #[test]
    fn a_project_moved_to_company_leaves_the_personal_report() {
        let mut cfg = conf();
        cfg.projects[0].scope = Scope::Company;
        let seen = shown(personal(), &cfg);
        assert!(!has(&seen, "demo-blog"), "{seen:?}");
        assert_eq!(ids(&seen).len(), 5);
    }

    #[test]
    fn a_project_moved_to_personal_leaves_the_company_report() {
        let mut cfg = conf();
        cfg.projects[1].scope = Scope::Personal;
        let seen = shown(company(), &cfg);
        assert!(!has(&seen, "demo-svc"), "{seen:?}");
        assert_eq!((sections(&seen), ids(&seen).len()), (vec![WORK], 2));
    }

    #[test]
    fn a_project_without_a_folder_is_not_shown() {
        let mut cfg = conf();
        cfg.projects[0].path = None;
        let seen = shown(personal(), &cfg);
        assert!(
            projects(&seen).is_empty()
                && !ids(&seen).contains(&"vuln.package:demo-blog/npm/lodash@4.17.20"),
            "{seen:?}"
        );
        assert_eq!(seen.devices, personal().devices);
    } // 서버에서 읽은 떠 있는 줄은 폴더와 상관없다(3번의 목록이 정한다)

    #[test]
    fn a_removed_device_is_not_shown() {
        let mut cfg = conf();
        cfg.devices.retain(|d| d.name != WORK); // 그 장비를 적은 항목은 남겨 둔다(검사에는 걸리지만 읽히는 설정이다)
        let seen = shown(company(), &cfg);
        assert!(!has(&seen, WORK), "{seen:?}");
        assert_eq!((projects(&seen), ids(&seen).len()), (vec!["demo-svc"], 1)); // 구역, 프로그램 결과, 플러그인 줄과 결과가 모두 빠진다
        let mut cfg = conf();
        cfg.devices.retain(|d| d.name != SERVER);
        let seen = shown(personal(), &cfg);
        assert!(!has(&seen, SERVER), "{seen:?}");
        assert_eq!(sections(&seen), [MINI]);
    }

    #[test]
    fn a_removed_program_item_is_not_shown() {
        let mut cfg = conf();
        cfg.items.retain(|i| i.name != "demo");
        let seen = shown(personal(), &cfg);
        assert_eq!(sections(&seen), [MINI, SERVER]);
        assert_eq!(
            seen.devices[0]
                .programs
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["demo-node"]
        );
        assert!(
            !ids(&seen).contains(&"program.outdated:demo-mini/demo"),
            "{seen:?}"
        );
    }

    #[test]
    fn a_removed_item_is_not_shown() {
        for (kind, name) in [
            (ItemKind::Tool, "demo-tools"),
            (ItemKind::ClaudePlugin, "demo@demo-market"),
            (ItemKind::Marketplace, "demo-market"),
            (ItemKind::Skill, "demo-skill"),
        ] {
            let mut cfg = conf();
            cfg.items.retain(|i| {
                !(i.kind == kind && i.name == name && i.device.as_deref() == Some(MINI))
            });
            let seen = shown(personal(), &cfg);
            let gone = format!("plugin.behind:demo-mini/{}", item_ref(kind, name));
            assert!(
                !rows(&seen).contains(&(MINI, kind, name)) && !ids(&seen).contains(&gone.as_str()),
                "{name}: {seen:?}"
            );
            assert_eq!((rows(&seen).len(), ids(&seen).len()), (3, 6), "{name}");
        }
    } // 다른 항목의 줄과 결과는 남는다

    #[test]
    fn an_item_moved_to_the_other_scope_is_not_shown() {
        let tool = |cfg: &mut Config, device: &str, scope: Option<Scope>| {
            cfg.items
                .iter_mut()
                .filter(|i| i.kind == ItemKind::Tool && i.device.as_deref() == Some(device))
                .for_each(|i| i.scope = scope)
        };
        let mut cfg = conf();
        tool(&mut cfg, MINI, Some(Scope::Company)); // 손으로 회사로 바꾼 도구
        let seen = shown(personal(), &cfg);
        assert!(
            !has(&seen, "tool/demo-tools")
                && !rows(&seen).contains(&(MINI, ItemKind::Tool, "demo-tools")),
            "{seen:?}"
        );
        let mut cfg = conf();
        tool(&mut cfg, MINI, None);
        assert_eq!(rows(&shown(personal(), &cfg)).len(), 3); // 구분을 지우면 회사다
        let mut cfg = conf();
        cfg.claude.company_marketplaces = vec!["Demo-Market".to_string()]; // 회사 목록에 넣은 마켓플레이스와 거기서 받은 플러그인(적힌 구분은 개인 그대로다)
        let seen = shown(personal(), &cfg);
        assert_eq!(
            rows(&seen),
            [
                (MINI, ItemKind::Tool, "demo-tools"),
                (MINI, ItemKind::Skill, "demo-skill")
            ]
        );
        assert!(!has(&seen, "demo-market"), "{seen:?}");
        let mut cfg = conf();
        tool(&mut cfg, WORK, Some(Scope::Personal)); // 반대 방향
        let seen = shown(company(), &cfg);
        assert!(
            rows(&seen).is_empty() && !has(&seen, "tool/demo-tools"),
            "{seen:?}"
        );
    }

    #[test]
    fn an_item_of_another_device_with_the_same_name_stays() {
        let own = Some(Scope::Personal);
        let mut cfg = conf();
        cfg.items = vec![
            item(MINI, ItemKind::Tool, "demo-tools", own),
            item(SERVER, ItemKind::Tool, "demo-tools", own),
            item(MINI, ItemKind::Skill, "demo-tools", own),
        ];
        let (lines, findings): (Vec<_>, Vec<_>) = [
            (MINI, ItemKind::Tool),
            (SERVER, ItemKind::Tool),
            (MINI, ItemKind::Skill),
        ]
        .into_iter()
        .map(|(device, kind)| plugin(device, kind, "demo-tools", Scope::Personal))
        .unzip();
        let saved = report(ReportFile::Personal, vec![], vec![], findings, lines);
        assert_eq!(shown(saved.clone(), &cfg), saved); // 셋 다 등록돼 있으면 그대로다
        let mut hostless = saved.clone();
        hostless.findings[0].host = None; // 등록돼 있고 구분이 맞는 항목의 결과라도 host가 없으면 뺀다
        assert_eq!(
            ids(&shown(hostless, &cfg)),
            [
                "plugin.behind:demo-server/tool/demo-tools",
                "plugin.behind:demo-mini/skill/demo-tools"
            ]
        );
        cfg.items.remove(0);
        let seen = shown(saved, &cfg); // demo-mini의 도구만 지운다
        assert_eq!(
            rows(&seen),
            [
                (SERVER, ItemKind::Tool, "demo-tools"),
                (MINI, ItemKind::Skill, "demo-tools")
            ]
        );
        assert_eq!(
            ids(&seen),
            [
                "plugin.behind:demo-server/tool/demo-tools",
                "plugin.behind:demo-mini/skill/demo-tools"
            ]
        );
    }

    #[test]
    fn the_personal_report_is_filtered_again_for_remotes_and_deploy() {
        let mut saved = personal();
        saved.projects[0].git = Some(git(&[
            ("origin", "https://github.com/demo/demo-blog.git"),
            ("upstream", "https://github.com/example-corp/demo-blog.git"),
        ]));
        let deploy = saved.devices[1].deploy.as_mut().unwrap();
        deploy.unregistered = vec![candidate("demo-svc", &[]), candidate("demo-else", &[])];
        deploy.withheld = 2;
        let seen = shown(saved, &conf());
        assert_eq!(
            seen.projects[0]
                .git
                .as_ref()
                .unwrap()
                .remotes
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["origin"]
        ); // 개인 계정 목록에 없는 주인의 원격은 이름째 빠진다
        let deploy = seen.devices[1].deploy.as_ref().unwrap();
        assert_eq!(
            deploy
                .unregistered
                .iter()
                .map(|row| row.name.as_str())
                .collect::<Vec<_>>(),
            ["demo-else"]
        ); // 회사 프로젝트 demo-svc의 이름을 가진 묶음은 가린다
        assert_eq!(deploy.withheld, 3);
    } // 저장된 2에 읽을 때 가린 컨테이너 하나를 더한다

    #[test]
    fn the_company_report_skips_the_personal_steps() {
        let mut saved = company();
        saved.projects[0].git = Some(git(&[(
            "origin",
            "https://github.com/example-corp/demo-svc.git",
        )]));
        assert_eq!(shown(saved.clone(), &conf()), saved); // 개인 계정 목록에 없는 주인의 원격이 그대로 남는다
        let mut odd = saved;
        odd.devices[0].deploy = Some(section(vec![]));
        odd.devices[0].deploy.as_mut().unwrap().unregistered = vec![candidate("demo-svc", &[])];
        assert_eq!(carried(odd.clone(), &conf(), &Seen::Missing, None), odd);
    } // 3번을 건너뛴 길에서도 회사 구역의 떠 있는 것은 개인 보고서의 거르개에 대지 않는다

    #[test]
    fn a_report_that_fits_the_config_comes_back_the_same() {
        assert_eq!(
            visible(personal(), ReportFile::Personal, &conf(), &Seen::Missing),
            Some(personal())
        );
        assert_eq!(
            visible(company(), ReportFile::Local, &conf(), &Seen::Missing),
            Some(company())
        );
    }

    #[test]
    fn filtering_twice_changes_nothing() {
        let mut cfg = conf();
        cfg.projects.remove(0);
        cfg.items.retain(|i| i.kind != ItemKind::Skill);
        cfg.devices.retain(|d| d.name != WORK);
        let mut saved = personal();
        saved.devices[1].deploy.as_mut().unwrap().unregistered = vec![candidate("demo-svc", &[])];
        for saved in [saved, company()] {
            let once = shown(saved.clone(), &cfg);
            assert_ne!(once, saved);
            assert_eq!(shown(once.clone(), &cfg), once);
        }
    } // 가린 수(withheld)도 두 번째에는 늘지 않는다

    #[test]
    fn a_config_without_this_device_hides_this_devices_rows() {
        let mut cfg = conf();
        cfg.devices.push(DeviceEntry {
            ssh: None,
            ..device("demo-mac", DeviceKind::Pc, Scope::Personal)
        });
        cfg.this_device = Some("demo-mac".to_string());
        cfg.items.extend([
            ItemConfig::new(ItemKind::Program, "demo-own"),
            ItemConfig {
                scope: Some(Scope::Personal),
                ..ItemConfig::new(ItemKind::Skill, "demo-own-skill")
            },
        ]); // 장비를 적지 않은 항목 둘
        let (line, finding) = plugin(
            "demo-mac",
            ItemKind::Skill,
            "demo-own-skill",
            Scope::Personal,
        );
        let mut saved = personal();
        saved.devices.push(programs("demo-mac", &["demo-own"]));
        saved.plugins.push(line);
        saved.findings.push(finding);
        assert_eq!(shown(saved.clone(), &cfg), saved); // 이 장비 표시가 있으면 모두 보인다
        cfg.this_device = None;
        assert_eq!(shown(saved, &cfg), personal());
    } // 표시가 없으면 이 장비의 구역과 장비를 적지 않은 항목의 줄만 빠진다(점검이 쓰는 것과 같다)

    #[test]
    fn carried_without_a_keep_list_leaves_the_device_sections() {
        let mut cfg = conf();
        cfg.devices.retain(|d| d.name != SERVER);
        cfg.projects.remove(0);
        cfg.items.retain(|i| i.kind != ItemKind::Skill);
        let mut saved = personal();
        saved.devices[1].deploy.as_mut().unwrap().unregistered = vec![candidate("demo-svc", &[])];
        let left = carried(saved.clone(), &cfg, &Seen::Missing, None);
        assert_eq!(sections(&left), [MINI, SERVER]);
        assert_eq!(left.devices[0], saved.devices[0]); // 3번을 건너뛴다: 설정에서 지운 서버의 구역도 남는다
        assert!(projects(&left).is_empty()); // 2번
        assert_eq!(
            left.devices[1]
                .deploy
                .as_ref()
                .map(|d| (d.withheld, d.unregistered.len())),
            Some((1, 0))
        ); // 4번
        assert!(!rows(&left).contains(&(MINI, ItemKind::Skill, "demo-skill"))); // 5번
        let keep = cfg.device_keep_list(Scope::Personal);
        assert_eq!(
            sections(&carried(saved, &cfg, &Seen::Missing, Some(keep.as_slice()))),
            [MINI]
        );
    } // keep을 넘기면 3번도 걸린다

    #[test]
    fn read_visible_leaves_the_file_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_report(dir.path(), &personal()).unwrap();
        let stamp = |path: &Path| {
            (
                std::fs::read(path).unwrap(),
                std::fs::metadata(path).unwrap().modified().unwrap(),
            )
        };
        let before = stamp(&path);
        let mut cfg = conf();
        cfg.projects.remove(0);
        let seen = read_visible(
            dir.path(),
            &dir.path().join("config.toml"),
            ReportFile::Personal,
            &cfg,
        )
        .unwrap()
        .unwrap();
        assert!(!has(&seen, "demo-blog"));
        assert_eq!(stamp(&path), before); // 걸러 낼 것이 있었어도 바이트와 고친 시각이 그대로다(나15)
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1
        );
    } // 옆에 다른 파일도 생기지 않는다

    #[test]
    fn read_visible_passes_on_a_missing_and_a_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        let read = || {
            read_visible(
                dir.path(),
                &dir.path().join("config.toml"),
                ReportFile::Personal,
                &conf(),
            )
        };
        assert_eq!(read().unwrap(), None);
        let path = write_report(dir.path(), &personal()).unwrap();
        assert!(read().unwrap().is_some()); // 거울: 있는 파일은 읽힌다
        std::fs::write(&path, "{").unwrap();
        assert!(read().is_err());
        std::fs::copy(write_report(dir.path(), &company()).unwrap(), &path).unwrap();
        assert_eq!(read().unwrap(), None);
    } // 개인 자리에 놓인 회사 보고서는 없는 것이다(1번)

    // 저장된 보고서를 읽는 곳을 못 박는다. src 아래의 .rs마다 `mod tests {` 앞의 줄 가운데 그 함수를 부르는 글이 든 줄을 센다(주석 줄도 센다).
    // 둘째 글(reports_dir)은 보고서 폴더를 스스로 이어 파일을 읽는 새 곳을, 셋째 글(read_previous)은 점검의 읽기 함수를 밖에서 부르는 곳을 막는다.
    // 다른 이름으로 가져와 부르는 곳은 글을 세는 시험으로 막지 못한다.
    #[test]
    fn only_the_listed_places_read_a_saved_report() {
        let needles = [
            concat!("read_report", "("),
            concat!("reports_dir", "("),
            concat!("read_previous", "("),
        ];
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut seen, mut folders) = (vec![Vec::new(); needles.len()], vec![src.clone()]);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for (needle, seen) in needles.iter().zip(&mut seen) {
                    let count = text
                        .lines()
                        .take_while(|line| !line.contains("mod tests {"))
                        .filter(|line| line.contains(needle))
                        .count();
                    if count > 0 {
                        seen.push((
                            path.strip_prefix(&src)
                                .unwrap()
                                .to_string_lossy()
                                .replace('\\', "/"),
                            count,
                        ));
                    }
                }
            }
        }
        seen.iter_mut().for_each(|seen| seen.sort());
        // 점검이 지난 것을 넘겨받고 지우는 두 곳(read_previous, rewrite_both_reports), 정의, 때만 읽는 GET /api/status, 보이는 보고서
        assert_eq!(
            seen[0],
            [
                ("check.rs".to_string(), 2),
                ("report.rs".to_string(), 1),
                ("ui/api.rs".to_string(), 1),
                ("visible.rs".to_string(), 1)
            ]
        );
        // 정의와 report_path
        assert_eq!(seen[1], [("report.rs".to_string(), 2)]);
        // 점검의 두 부름과 정의
        assert_eq!(seen[2], [("check.rs".to_string(), 3)]);
    }

    // demo-copy는 폴더 없이 원격으로 등록한 개인 프로젝트(복사본을 두는 프로젝트)이고, 저장된 보고서에 그 줄과 결과가 있다
    #[test]
    fn the_visible_report_keeps_a_listed_copy_project_and_drops_an_unlisted_one() {
        let mut cfg = conf();
        cfg.projects.push(project(
            "demo-copy",
            Some("git@example.com:demo/demo-copy.git"),
        ));
        let mut saved = personal();
        saved.projects.push(project_summary("demo-copy", at()));
        saved.findings.push(found(
            "project.sync-failed:demo-copy",
            Scope::Personal,
            Menu::Project,
            None,
            Some("demo-copy"),
        ));
        let line = |name: &str| Line {
            name: name.into(),
            folder: crate::copy::place::folder_name(name),
            url: None,
            tried_at: at(),
            ok_at: None,
            reason: None,
            git_failures: 0,
        };
        let ours = |listed: &[&str]| {
            Seen::Ours(Status {
                config: "/opt/demo-home/config.toml".into(),
                projects: listed.iter().map(|n| line(n)).collect(),
            })
        };
        // (demo-copy의 줄, 그 결과, 폴더 있는 demo-blog의 줄)이 보이는가
        let see = |seen: &Seen| {
            let r = visible(saved.clone(), ReportFile::Personal, &cfg, seen).unwrap();
            (
                projects(&r).contains(&"demo-copy"),
                ids(&r).contains(&"project.sync-failed:demo-copy"),
                projects(&r).contains(&"demo-blog"),
            )
        };
        assert_eq!(see(&ours(&["demo-copy"])), (true, true, true));
        for seen in [Seen::Missing, ours(&[]), ours(&["demo-other"])] {
            assert_eq!(see(&seen), (false, false, true), "{seen:?}");
        } // 줄이 없으면 빠진다
        for seen in [Seen::Foreign, Seen::Broken] {
            assert_eq!(see(&seen), (true, true, true), "{seen:?}");
        } // 점검이 낸 copy-missing의 줄이 보이게
        assert!(
            !projects(&carried(saved.clone(), &cfg, &Seen::Missing, None)).contains(&"demo-copy")
        ); // 넘겨받는 길도 같은 목록이다
        // read_visible은 받은 설정 파일의 경로로 상태 파일을 읽는다: 없으면 빠지고, 그 경로의 줄이 생기면 보이고, 다른 경로로 읽으면(다른 설정의 것) 줄이 없어도 보인다
        let dir = tempfile::tempdir().unwrap();
        write_report(dir.path(), &saved).unwrap();
        let read = |file: &str| {
            projects(
                &read_visible(
                    dir.path(),
                    &dir.path().join(file),
                    ReportFile::Personal,
                    &cfg,
                )
                .unwrap()
                .unwrap(),
            )
            .contains(&"demo-copy")
        };
        assert!(!read("config.toml"));
        let mut status = Status::new(&dir.path().join("config.toml"));
        crate::copy::status::write(dir.path(), &status).unwrap();
        assert!(!read("config.toml") && read("other.toml"));
        status.projects.push(line("demo-copy"));
        crate::copy::status::write(dir.path(), &status).unwrap();
        assert!(read("config.toml"));
    }
}
