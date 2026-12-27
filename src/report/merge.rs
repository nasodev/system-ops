// 보고서의 장비 것을 지우는 규칙과, 이전 보고서와 이번 점검의 장비 것을 장비마다 합치는 일입니다. 파일을 읽거나 쓰지 않습니다.

use std::collections::HashSet;

use super::{
    BotMark, DeploySection, DeployState, DeviceSection, DeviceState, Report, UPDATE_FAILED,
    UpdateLog, UpdateLogState, carry, drop_section, is_deploy, program_of,
};
use crate::collect::device::ProgramStatus;
use crate::config::KeptDevice;
use crate::model::{Finding, Menu};
use crate::rules::program::{Try, latest_try};

// 지우는 규칙 하나입니다. 목록 밖 장비의 구역과 그 프로그램 결과, 목록의 장비에서 항목이 없어진 줄과 그 결과,
// host가 목록에 없는 프로그램 결과를 지우고, 구역은 목록 순서로, 줄은 그 장비의 프로그램 순서로 놓습니다. 떠 있는 것의 결과(deploy.*)는 프로그램 이름을 읽기 전에 가려 그 장비의 deployed 목록에 project가 있을 때만 남기고, 구역의 deploy는 deployed가 None이면 지우고 목록이 있으면 목록의 줄만 목록의 차례로 둡니다.
// 구역을 지워 프로젝트 줄·플러그인·구역이 하나도 남지 않으면 조회 기록도 지웁니다(drop_section).
// 올리기의 기록을 묻지 않는 장비(uplog가 거짓)는 그 구역의 기록 칸과 봇이 한 일의 칸(bot_log)을 지웁니다(결정 25).
// 기록을 묻지 않는 장비의 실패한 올리기 결과(program.update-failed)도 지웁니다(결정 25).
pub fn keep_devices(report: Report, keep: &[KeptDevice]) -> Report {
    let kept = |name: &str| keep.iter().find(|k| k.name == name);
    // 목록 밖의 구역은 drop_section으로 지웁니다. 조회 기록을 지우는 규칙도 거기 있어, 지울 구역이 없으면 조회 기록은 그대로입니다.
    let gone: Vec<String> = report
        .devices
        .iter()
        .filter(|d| kept(&d.name).is_none())
        .map(|d| d.name.clone())
        .collect();
    let mut report = gone
        .iter()
        .fold(report, |report, name| drop_section(report, name));
    // 프로그램 결과는 host가 목록의 장비이고 그 장비의 프로그램 항목의 것만 남깁니다(떠 있는 것의 결과는 deployed 목록으로 봅니다).
    // 구역 없이 결과만 남은 목록 밖 장비의 것과 host가 없는 것도 여기서 빠집니다.
    report.findings.retain(|f| {
        f.menu != Menu::Program
            || f.host.as_deref().and_then(kept).is_some_and(|k| {
                if is_deploy(&f.id) {
                    k.deployed
                        .as_ref()
                        .is_some_and(|names| f.project.as_ref().is_some_and(|p| names.contains(p)))
                } else if !k.uplog && f.id.starts_with(UPDATE_FAILED) {
                    false
                } else {
                    program_of(&f.id).is_some_and(|name| k.programs.iter().any(|p| p == name))
                }
            })
    });
    for section in &mut report.devices {
        if let Some(k) = kept(&section.name) {
            if !k.uplog {
                section.update_log = None;
                section.bot_log = None;
            }
            section
                .programs
                .retain(|row| k.programs.contains(&row.name));
            section
                .programs
                .sort_by_key(|row| k.programs.iter().position(|p| *p == row.name));
            match &k.deployed {
                None => section.deploy = None,
                Some(names) => {
                    if let Some(deploy) = &mut section.deploy {
                        deploy.projects.retain(|row| names.contains(&row.name));
                        deploy
                            .projects
                            .sort_by_key(|row| names.iter().position(|n| *n == row.name));
                        // [Q1] 목록의 프로젝트를 같은 저장소로 가리키는 후보 줄은 다음 점검에서 이어질 묶음이라 뺍니다.
                        deploy
                            .unregistered
                            .retain(|row| !row.same_repo_as.iter().any(|p| names.contains(p)));
                    }
                }
            }
        }
    }
    report
        .devices
        .sort_by_key(|d| keep.iter().position(|k| k.name == d.name));
    report
}

// 장비마다 합친 구역과 프로그램 메뉴의 결과(menu Program. 떠 있는 것의 결과 deploy.*도 듭니다)입니다. keep이 있으면 이전 보고서와 이번 보고서 모두에 keep_devices를
// 먼저 댑니다. None이면 지우는 규칙을 대지 않습니다. 결과의 차례는 정하지 않습니다.
pub fn merge_devices(
    previous: Option<&Report>,
    fresh: &Report,
    keep: Option<&[KeptDevice]>,
) -> (Vec<DeviceSection>, Vec<Finding>) {
    // 남으면 안 되는 장비의 것을 두 보고서에서 먼저 지워, 아래의 합치기는 남아도 되는 것만 봅니다.
    let kept_previous;
    let kept_fresh;
    let (previous, fresh) = match keep {
        Some(keep) => {
            kept_previous = previous.map(|p| keep_devices(p.clone(), keep));
            kept_fresh = keep_devices(fresh.clone(), keep);
            (kept_previous.as_ref(), &kept_fresh)
        }
        None => (previous, fresh),
    };
    // 이름의 차례는 keep이 있으면 그 차례이고, 없으면 이번 구역 다음에 지난 보고서에만 있는 구역입니다.
    let names: Vec<&str> = match keep {
        Some(keep) => keep.iter().map(|k| k.name.as_str()).collect(),
        None => {
            let mut names: Vec<&str> = fresh.devices.iter().map(|d| d.name.as_str()).collect();
            for section in previous.iter().flat_map(|p| &p.devices) {
                if !names.contains(&section.name.as_str()) {
                    names.push(&section.name);
                }
            }
            names
        }
    };
    // 이어 가는 지난 결과는 이번에 같은 이름의 결과가 없을 때만 둡니다.
    let fresh_ids: HashSet<&str> = fresh.findings.iter().map(|f| f.id.as_str()).collect();
    let mut sections = Vec::new();
    let mut findings = Vec::new();
    for &name in &names {
        let now = fresh.devices.iter().find(|d| d.name == name);
        let last = previous.and_then(|p| p.devices.iter().find(|d| d.name == name));
        let last_results = previous.into_iter().flat_map(|p| results_of(p, name));
        let (section, carried): (DeviceSection, Vec<Finding>) = match (now, last) {
            // 읽었으면 구역과 줄은 이번 것입니다. 지난 값을 가져온 줄의 지난 eol·outdated·vuln만 표시를 붙여 둡니다.
            // 떠 있는 것의 지난 결과(deploy.*)는 묻지 않았으면 표시 없이 두고, 물었는데 읽지 못했으면 모두 표시를 붙여 둡니다.
            // 떠 있는 것도 읽었으면 여기서 잇지 않습니다(이번 결과가 대신합니다).
            // 실패한 올리기의 지난 결과(program.update-failed)도 기록 칸과 같은 가름입니다: 묻지 않았으면 표시 없이, 읽지 못했으면 표시를 붙여 두고(마지막이 확인된 봇의 것이면 빼고), 그 밖(읽음·없음·모르는 낱말)이면 잇지 않습니다.
            (Some(now), _) if now.state == DeviceState::Read => {
                let (section, filled) = read_section(now, last);
                let last_results: Vec<&Finding> = last_results.collect();
                let mut carried: Vec<Finding> = last_results
                    .iter()
                    .copied()
                    .filter(|f| program_of(&f.id).is_some_and(|p| filled.iter().any(|n| n == p)))
                    .filter(|f| {
                        f.id.starts_with("program.eol:")
                            || f.id.starts_with("program.outdated:")
                            || f.id.starts_with("program.vuln:")
                    })
                    .cloned()
                    .map(carry)
                    .collect();
                let past_deploys = last_results
                    .iter()
                    .copied()
                    .filter(|f| is_deploy(&f.id))
                    .cloned();
                match &now.deploy {
                    None => carried.extend(past_deploys),
                    Some(deploy) if deploy.state != DeployState::Read => {
                        carried.extend(past_deploys.map(carry))
                    }
                    Some(_) => {}
                }
                let past_failures = last_results
                    .iter()
                    .copied()
                    .filter(|f| f.id.starts_with(UPDATE_FAILED))
                    .cloned();
                match &now.update_log {
                    None => carried.extend(past_failures),
                    // 읽지 못했어도 마지막으로 올려 본 것이 봇의 것이고 이번에 확인됐으면 그 실패는 끝난 것입니다. 기록은 이어 온 목록까지 봅니다.
                    Some(log) if log.state == UpdateLogState::Unread => {
                        let bot = section.bot_log.as_deref().unwrap_or_default();
                        let confirmed = |f: &Finding| {
                            let last = program_of(&f.id).and_then(|name| {
                                latest_try(
                                    name,
                                    section.update_log.as_ref(),
                                    bot,
                                    fresh.generated_at,
                                )
                            });
                            matches!(last, Some(Try::Bot(record)) if record.mark == BotMark::Confirmed)
                        };
                        carried.extend(past_failures.filter(|f| !confirmed(f)).map(carry))
                    }
                    Some(_) => {}
                }
                (section, carried)
            }
            // 닿지 못했거나 닿았지만 읽지 못했으면 지난 줄을 두고, 지난 결과는 모두 표시를 붙여 둡니다.
            (Some(now), _) => (
                tried_section(now, last),
                last_results.cloned().map(carry).collect(),
            ),
            // 이번에 읽으려 하지 않았으면 지난 구역과 결과를 표시 없이 그대로 둡니다.
            (None, Some(last)) => (last.clone(), last_results.cloned().collect()),
            // 읽으려 해 본 적이 없는 장비는 구역이 없습니다.
            (None, None) => continue,
        };
        sections.push(section);
        findings.extend(results_of(fresh, name).cloned());
        findings.extend(
            carried
                .into_iter()
                .filter(|f| !fresh_ids.contains(f.id.as_str())),
        );
    }
    // 지우는 규칙을 대지 않을 때는 구역이 없는 host(host가 없는 것 포함)의 이번 결과도 그대로 냅니다.
    // 위의 합치기는 구역이 있는 장비의 결과만 내므로, 이렇게 하지 않으면 그 결과가 사라집니다.
    if keep.is_none() {
        findings.extend(
            fresh
                .findings
                .iter()
                .filter(|f| f.menu == Menu::Program)
                .filter(|f| !f.host.as_deref().is_some_and(|host| names.contains(&host)))
                .cloned(),
        );
    }
    (sections, findings)
}

// 그 장비의 프로그램 결과입니다. (host가 그 장비인 menu Program 결과. deploy.*도 듭니다)
fn results_of<'a>(report: &'a Report, name: &'a str) -> impl Iterator<Item = &'a Finding> {
    report
        .findings
        .iter()
        .filter(move |f| f.menu == Menu::Program && f.host.as_deref() == Some(name))
}

// 읽은 장비의 구역입니다. 구역과 줄(차례도)은 이번 것이고, 읽지 못한(unread) 줄은 같은 이름의 지난 줄에서 버전·최신·읽은 때와 취약점을 다 확인하지 못했다는 표시(vuln_missed)를
// 가져옵니다. 파일을 찾지 못했으면(file이 None) 파일·실제 파일·설치 방법·다른 사본도 가져옵니다.
// deploy는 묻지 않았으면(None) 지난 것, 읽었으면 이번 것이고, 읽지 못했으면 state·tried_at만 이번 것이고 읽은 때·두 수·두 목록은 지난 것입니다(지난 것이 없으면 없음, 0, 빈 목록).
// update_log는 묻지 않았으면(None) 지난 것, unread가 아니면(읽음·없음) 이번 것이고, unread면 state·tried_at만 이번 것이고 읽은 때·버린 수·목록은 지난 것입니다(지난 것이 없으면 없음, 0, 빈 목록).
// bot_log는 늘 이번 것입니다. 장비가 아니라 이 설치의 파일에서 오고, 이어 갈 표시는 점검이 이미 이어 두었습니다.
// 지난 값을 가져온 줄의 이름도 돌려줍니다. 그 줄의 지난 결과를 이어 가는 데 씁니다.
fn read_section(now: &DeviceSection, last: Option<&DeviceSection>) -> (DeviceSection, Vec<String>) {
    let mut section = now.clone();
    let mut filled = Vec::new();
    for row in &mut section.programs {
        if row.status != ProgramStatus::Unread {
            continue;
        }
        let Some(old) = last.and_then(|last| last.programs.iter().find(|p| p.name == row.name))
        else {
            continue;
        };
        row.version = old.version.clone();
        row.latest = old.latest.clone();
        row.read_at = old.read_at;
        row.vuln_missed = old.vuln_missed;
        if row.file.is_none() {
            row.file = old.file.clone();
            row.real = old.real.clone();
            row.install = old.install.clone();
            row.others = old.others.clone();
        }
        filled.push(row.name.clone());
    }
    // 묻지 않았으면 지난 것 그대로, 읽었으면 이번 것, 읽지 못했으면 끝과 해 본 때만 이번 것입니다.
    section.deploy = match (&now.deploy, last.and_then(|last| last.deploy.as_ref())) {
        (None, last) => last.cloned(),
        (Some(d), _) if d.state == DeployState::Read => Some(d.clone()),
        (Some(d), last) => Some(DeploySection {
            state: d.state,
            tried_at: d.tried_at,
            read_at: last.and_then(|last| last.read_at),
            unsorted: last.map_or(0, |last| last.unsorted),
            withheld: last.map_or(0, |last| last.withheld),
            projects: last.map(|last| last.projects.clone()).unwrap_or_default(),
            unregistered: last
                .map(|last| last.unregistered.clone())
                .unwrap_or_default(),
        }),
    };
    // 기록 칸도 같은 가름입니다. 읽지 못했을 때만 끝과 해 본 때가 이번 것이고 읽은 때·버린 수·목록은 지난 것입니다.
    section.update_log = match (
        &now.update_log,
        last.and_then(|last| last.update_log.as_ref()),
    ) {
        (None, last) => last.cloned(),
        (Some(u), _) if u.state != UpdateLogState::Unread => Some(u.clone()),
        (Some(u), last) => Some(UpdateLog {
            state: u.state,
            tried_at: u.tried_at,
            read_at: last.and_then(|last| last.read_at),
            dropped: last.map_or(0, |last| last.dropped),
            records: last.map(|last| last.records.clone()).unwrap_or_default(),
        }),
    };
    (section, filled)
}

// 닿지 못했거나 닿았지만 읽지 못한 장비의 구역입니다. 읽으려 해 본 끝(state·reason·tried_at)과 bot_log만 이번 것이고,
// 마지막으로 읽은 때·PATH·줄·deploy·update_log는 지난 구역의 것입니다. 지난 구역이 없으면 읽은 적이 없는 것으로 둡니다.
fn tried_section(now: &DeviceSection, last: Option<&DeviceSection>) -> DeviceSection {
    DeviceSection {
        name: now.name.clone(),
        state: now.state,
        reason: now.reason,
        tried_at: now.tried_at,
        checked_at: last.and_then(|last| last.checked_at),
        shell_path: last.and_then(|last| last.shell_path),
        programs: last.map(|last| last.programs.clone()).unwrap_or_default(),
        deploy: last.and_then(|last| last.deploy.clone()),
        update_log: last.and_then(|last| last.update_log.clone()),
        bot_log: now.bot_log.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::device::{AheadOf, ProgramEnded, ProgramStatus, ProgramVersion, Updatable};
    use crate::config::{Config, DeviceEntry, ItemConfig, ItemKind, KeptDevice};
    use crate::model::{Category, DeviceKind, Finding, Menu, ProgramVuln, Scope, Severity};
    use crate::net::{LookupStatus, UsedSources};
    use crate::report::tests::{candidate, deploy_result, linked, section};
    use crate::report::{
        BotMark, BotRecord, BotResult, DeploySection, DeployState, DeviceReason, DeviceSection,
        DeviceState, Install, InstallKind, OtherCopy, ProgramProblem, Report, ShellPath,
        UpdateKind, UpdateLog, UpdateLogState, UpdateRecord, UpdateResult, UpdateRoute,
        build_reports, drop_item, merge_reports,
    };
    use chrono::{DateTime, TimeZone, Utc};

    const NOTE: &str = "이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다";

    fn day(n: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, n, 0, 0, 0).unwrap()
    }

    // 회사 보고서(local.json)에 구역과 결과만 채웁니다.
    fn local(at: DateTime<Utc>, devices: Vec<DeviceSection>, findings: Vec<Finding>) -> Report {
        let (_, mut report) = build_reports(&[], &[], &[], &[], &UsedSources::default(), &[], at);
        report.devices = devices;
        report.findings = findings;
        report
    }

    fn read_row(name: &str, version: &str, latest: &str, at: DateTime<Utc>) -> ProgramVersion {
        ProgramVersion {
            version: Some(version.to_string()),
            latest: Some(latest.to_string()),
            read_at: Some(at),
            file: Some(format!("~/bin/{name}")),
            real: Some(format!("~/opt/{name}/bin/{name}")),
            install: Some(Install {
                kind: InstallKind::PlainFile,
                detail: None,
            }),
            others: vec![OtherCopy {
                file: format!("/opt/{name}/bin/{name}"),
                real: None,
                install: Install {
                    kind: InstallKind::Unknown,
                    detail: None,
                },
            }],
            ..ProgramVersion::new(name, ProgramStatus::Major)
        }
    }

    fn read(name: &str, at: DateTime<Utc>, rows: Vec<ProgramVersion>) -> DeviceSection {
        DeviceSection::read(name, at, Some(ShellPath::Ok), rows)
    }

    // 그 장비의 프로그램 결과입니다. (점검이 만드는 꼴: id에 장비, host가 장비)
    fn result(rule: &str, device: &str, name: &str, at: DateTime<Utc>) -> Finding {
        let id = format!("program.{rule}:{device}/{name}");
        let finding = Finding::new(
            &id,
            Scope::Company,
            Menu::Program,
            Severity::Medium,
            Category::Version,
            "프로그램 결과",
            at,
        );
        Finding {
            host: Some(device.to_string()),
            ..finding
        }
    }

    // demo-mac이 node 22.1.0(최신 24.0.0)을 읽은 지난 보고서입니다. 결과는 eol과 outdated입니다.
    fn node_before() -> Report {
        let rows = vec![read_row("node", "22.1.0", "24.0.0", day(1))];
        let findings = vec![
            result("eol", "demo-mac", "node", day(1)),
            result("outdated", "demo-mac", "node", day(1)),
        ];
        local(day(1), vec![read("demo-mac", day(1), rows)], findings)
    }

    fn kept(name: &str, programs: &[&str]) -> KeptDevice {
        KeptDevice {
            name: name.to_string(),
            programs: programs.iter().map(|p| p.to_string()).collect(),
            deployed: None,
            uplog: true,
        }
    }

    fn device(name: &str, scope: Scope, ssh: Option<&str>) -> DeviceEntry {
        DeviceEntry {
            name: name.to_string(),
            kind: DeviceKind::Pc,
            scope,
            ssh: ssh.map(str::to_string),
        }
    }

    fn program_on(device: &str, name: &str) -> ItemConfig {
        ItemConfig {
            device: Some(device.to_string()),
            ..ItemConfig::new(ItemKind::Program, name)
        }
    }

    // 이 장비 demo-mac(회사, 프로그램 node)과 다른 장비 demo-mini(회사, ssh 별칭 demo-mini, 프로그램 git)입니다.
    fn config() -> Config {
        Config {
            devices: vec![
                device("demo-mac", Scope::Company, None),
                device("demo-mini", Scope::Company, Some("demo-mini")),
            ],
            items: vec![
                ItemConfig::new(ItemKind::Program, "node"),
                program_on("demo-mini", "git"),
            ],
            this_device: Some("demo-mac".to_string()),
            ..Config::default()
        }
    }

    // 결과 id를 정렬해 봅니다. (merge_devices는 결과의 차례를 정하지 않습니다)
    fn ids(findings: &[Finding]) -> Vec<String> {
        let mut ids: Vec<String> = findings.iter().map(|f| f.id.clone()).collect();
        ids.sort();
        ids
    }

    fn names(devices: &[DeviceSection]) -> Vec<&str> {
        devices.iter().map(|d| d.name.as_str()).collect()
    }

    // 구역마다 "<구역>: <줄>"입니다.
    fn rows(devices: &[DeviceSection]) -> Vec<String> {
        devices
            .iter()
            .flat_map(|d| {
                d.programs
                    .iter()
                    .map(move |p| format!("{}: {}", d.name, p.name))
            })
            .collect()
    }

    // 서버의 읽은 구역(day(1))입니다. 프로그램 줄은 programs이고, deploy 칸에는 이어진 줄 rows가 있습니다.
    fn server(name: &str, programs: &[&str], rows: &[&str]) -> DeviceSection {
        let lines = programs
            .iter()
            .map(|p| read_row(p, "1.0.0", "2.0.0", day(1)))
            .collect();
        let mut found = read(name, day(1), lines);
        found.deploy = Some(section(rows.iter().copied().map(linked).collect()));
        found
    }

    // 이름이 같은 프로그램 항목과 프로젝트(demo-blog)가 한 서버에 있습니다. deploy.*는 프로그램 이름을 읽기 전에 가려,
    // 프로그램 목록에서 빼도 남고, deployed 목록에서 빼도 같은 이름의 프로그램 결과는 남습니다.
    #[test]
    fn deploy_results_are_sorted_out_before_program_names_are_read() {
        let report = local(
            day(1),
            vec![server("demo-home", &["demo-blog"], &["demo-blog"])],
            vec![
                result("outdated", "demo-home", "demo-blog", day(1)),
                deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog"),
            ],
        );
        let keep = |programs: &[&str], deployed: &[&str]| {
            let mut k = kept("demo-home", programs);
            k.deployed = Some(deployed.iter().map(|p| p.to_string()).collect());
            k
        };
        let mismatch = "deploy.mismatch:demo-home/demo-blog";
        let outdated = "program.outdated:demo-home/demo-blog";
        let cases = [
            (keep(&[], &["demo-blog"]), vec![mismatch]),
            (keep(&["demo-blog"], &[]), vec![outdated]),
            (
                keep(&["demo-blog"], &["demo-blog"]),
                vec![mismatch, outdated],
            ),
        ];
        for (k, expected) in cases {
            let left = keep_devices(report.clone(), &[k]);
            assert_eq!(names(&left.devices), ["demo-home"]);
            assert_eq!(ids(&left.findings), expected);
        }
    }

    // 떠 있는 것을 읽지 않는 장비(deployed가 None)는 구역의 deploy 칸과 deploy.* 결과를 모두 잃습니다.
    // 프로그램 줄과 그 결과는 프로그램 목록대로 남습니다.
    #[test]
    fn a_device_that_reads_no_deploys_loses_the_deploy_and_its_results() {
        let report = local(
            day(1),
            vec![server("demo-home", &["node"], &["demo-blog"])],
            vec![
                result("outdated", "demo-home", "node", day(1)),
                deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog"),
                deploy_result("deploy.gone:demo-home/demo-shop", "demo-shop"),
            ],
        );
        let left = keep_devices(report, &[kept("demo-home", &["node"])]);
        assert_eq!(rows(&left.devices), ["demo-home: node"]);
        assert_eq!(left.devices[0].deploy, None);
        assert_eq!(ids(&left.findings), ["program.outdated:demo-home/node"]);
    }

    // [Q1] 구역의 deploy는 deployed 목록의 줄만 목록의 차례로 두고, 목록의 프로젝트를 같은 저장소로 가리키는 후보 줄은 뺍니다.
    // 두 수(unsorted, withheld)는 그대로이고, 목록이 비어도 deploy 칸은 남으며 결과는 목록에 project가 있는 것만 남습니다.
    #[test]
    fn deploy_rows_follow_the_deployed_list() {
        let mut home = server("demo-home", &[], &["demo-c", "demo-b", "demo-a"]);
        if let Some(deploy) = &mut home.deploy {
            deploy.unsorted = 2;
            deploy.withheld = 1;
            deploy.unregistered = vec![
                candidate("demo-stack-a", &["demo-a"]),
                candidate("demo-stack-x", &["demo-x"]),
                candidate("demo-stack-none", &[]),
            ];
        }
        let report = local(
            day(1),
            vec![home],
            vec![
                deploy_result("deploy.mismatch:demo-home/demo-a", "demo-a"),
                deploy_result("deploy.mismatch:demo-home/demo-b", "demo-b"),
            ],
        );
        let mut keep = kept("demo-home", &[]);
        keep.deployed = Some(vec!["demo-a".to_string(), "demo-c".to_string()]);
        let left = keep_devices(report.clone(), std::slice::from_ref(&keep));
        let deploy = left.devices[0].deploy.as_ref().unwrap();
        let projects: Vec<&str> = deploy.projects.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(projects, ["demo-a", "demo-c"]);
        let unregistered: Vec<&str> = deploy
            .unregistered
            .iter()
            .map(|u| u.name.as_str())
            .collect();
        assert_eq!(unregistered, ["demo-stack-x", "demo-stack-none"]);
        assert_eq!((deploy.unsorted, deploy.withheld), (2, 1));
        assert_eq!(ids(&left.findings), ["deploy.mismatch:demo-home/demo-a"]);

        keep.deployed = Some(vec![]);
        let left = keep_devices(report, std::slice::from_ref(&keep));
        let deploy = left.devices[0].deploy.as_ref().unwrap();
        assert!(deploy.projects.is_empty());
        assert_eq!(deploy.unregistered.len(), 3);
        assert_eq!((deploy.unsorted, deploy.withheld), (2, 1));
        assert!(left.findings.is_empty());
    }

    #[test]
    fn a_device_that_may_not_stay_loses_its_section_and_program_results() {
        let previous = local(
            day(1),
            vec![
                read(
                    "demo-mac",
                    day(1),
                    vec![read_row("node", "22.1.0", "24.0.0", day(1))],
                ),
                read(
                    "demo-mini",
                    day(1),
                    vec![read_row("git", "2.40.0", "2.50.0", day(1))],
                ),
            ],
            vec![
                result("outdated", "demo-mac", "node", day(1)),
                result("outdated", "demo-mini", "git", day(1)),
            ],
        );
        let fresh = local(day(2), vec![], vec![]);
        let changes: [(_, fn(&mut Config)); 4] = [
            ("등록돼 있지 않음", |cfg| cfg.devices.truncate(1)),
            ("구분이 다름", |cfg| {
                cfg.devices[1].scope = Scope::Personal
            }),
            ("ssh 별칭 없음", |cfg| cfg.devices[1].ssh = None),
            ("프로그램 항목 없음", |cfg| cfg.items.truncate(1)),
        ];
        for (why, change) in changes {
            let mut cfg = config();
            change(&mut cfg);
            let keep = cfg.device_keep_list(Scope::Company);
            assert_eq!(keep, [kept("demo-mac", &["node"])], "{why}");
            let left = keep_devices(previous.clone(), &keep);
            assert_eq!(rows(&left.devices), ["demo-mac: node"], "{why}");
            assert_eq!(
                ids(&left.findings),
                ["program.outdated:demo-mac/node"],
                "{why}"
            );
            let (devices, findings) = merge_devices(Some(&previous), &fresh, Some(&keep));
            assert_eq!(
                (devices, ids(&findings)),
                (left.devices.clone(), ids(&left.findings)),
                "{why}"
            );
        }
        // 이 장비를 등록하지 않았어도 읽을 수 있는 다른 장비는 남습니다.
        let cfg = Config {
            this_device: None,
            ..config()
        };
        assert_eq!(
            cfg.device_keep_list(Scope::Company),
            [kept("demo-mini", &["git"])]
        );
        // 남는 것이 하나도 없으면 조회 기록과 조회 실패 결과도 지웁니다.
        let failed = Finding::new(
            "lookup.failed:npm",
            Scope::Company,
            Menu::Project,
            Severity::Medium,
            Category::Ops,
            "공개 정보 조회 실패",
            day(1),
        );
        let mut bare = local(
            day(1),
            vec![read("demo-mini", day(1), vec![])],
            vec![failed],
        );
        bare.lookups = vec![LookupStatus {
            source: "npm".into(),
            ok: false,
            error: Some("응답 오류 (500)".into()),
            at: day(1),
            cached: false,
        }];
        let left = keep_devices(bare, &[]);
        assert!(
            left.devices.is_empty() && left.lookups.is_empty() && left.findings.is_empty(),
            "{left:?}"
        );
    }

    #[test]
    fn rows_of_removed_items_go_with_their_results() {
        let mut cfg = config();
        cfg.items.push(program_on("demo-mini", "docker"));
        let previous = local(
            day(1),
            vec![
                read(
                    "demo-mac",
                    day(1),
                    vec![read_row("node", "22.1.0", "24.0.0", day(1))],
                ),
                read(
                    "demo-mini",
                    day(1),
                    vec![
                        read_row("git", "2.40.0", "2.50.0", day(1)),
                        read_row("docker", "27.0.0", "28.0.0", day(1)),
                    ],
                ),
            ],
            vec![
                result("outdated", "demo-mac", "node", day(1)),
                result("outdated", "demo-mini", "git", day(1)),
                result("eol", "demo-mini", "docker", day(1)),
            ],
        );
        cfg.items.retain(|item| item.name != "git");
        let keep = cfg.device_keep_list(Scope::Company);
        assert_eq!(
            keep,
            [kept("demo-mac", &["node"]), kept("demo-mini", &["docker"])]
        );
        let left = keep_devices(previous.clone(), &keep);
        assert_eq!(rows(&left.devices), ["demo-mac: node", "demo-mini: docker"]);
        assert_eq!(
            ids(&left.findings),
            [
                "program.eol:demo-mini/docker",
                "program.outdated:demo-mac/node"
            ]
        );
        // 이 장비만 읽은 점검(demo-mini는 읽지 않음)에서도 같습니다.
        let fresh = local(
            day(2),
            vec![read(
                "demo-mac",
                day(2),
                vec![read_row("node", "24.0.0", "24.0.0", day(2))],
            )],
            vec![],
        );
        let (devices, findings) = merge_devices(Some(&previous), &fresh, Some(&keep));
        assert_eq!(rows(&devices), ["demo-mac: node", "demo-mini: docker"]);
        assert_eq!(ids(&findings), ["program.eol:demo-mini/docker"]);
    }

    #[test]
    fn kept_sections_and_rows_follow_the_config_order() {
        let cfg = Config {
            devices: vec![
                device("demo-mini", Scope::Company, Some("demo-mini")),
                device("demo-mac", Scope::Company, None),
            ],
            items: vec![
                program_on("demo-mini", "git"),
                ItemConfig::new(ItemKind::Program, "docker"),
                program_on("demo-mini", "node"),
            ],
            ..config()
        };
        let previous = local(
            day(1),
            vec![
                read(
                    "demo-mac",
                    day(1),
                    vec![read_row("docker", "27.0.0", "28.0.0", day(1))],
                ),
                read(
                    "demo-mini",
                    day(1),
                    vec![
                        read_row("node", "22.1.0", "24.0.0", day(1)),
                        read_row("git", "2.40.0", "2.50.0", day(1)),
                    ],
                ),
            ],
            vec![],
        );
        let keep = cfg.device_keep_list(Scope::Company);
        assert_eq!(
            keep,
            [
                kept("demo-mini", &["git", "node"]),
                kept("demo-mac", &["docker"])
            ]
        );
        let left = keep_devices(previous.clone(), &keep);
        assert_eq!(
            rows(&left.devices),
            ["demo-mini: git", "demo-mini: node", "demo-mac: docker"]
        );
        let (devices, _) =
            merge_devices(Some(&previous), &local(day(2), vec![], vec![]), Some(&keep));
        assert_eq!(devices, left.devices);
    }

    #[test]
    fn a_read_device_takes_the_new_section_rows_and_results() {
        let keep = config().device_keep_list(Scope::Company);
        let fresh = local(
            day(2),
            vec![read(
                "demo-mac",
                day(2),
                vec![read_row("node", "24.0.0", "26.0.0", day(2))],
            )],
            vec![result("outdated", "demo-mac", "node", day(2))],
        );
        let (devices, findings) = merge_devices(Some(&node_before()), &fresh, Some(&keep));
        assert_eq!(
            (devices, findings),
            (fresh.devices.clone(), fresh.findings.clone())
        );
        // merge_reports로 합치면 같은 id는 처음 발견한 때를 이어 가고, 지난 eol은 없어지며, 표시가 없습니다.
        let merged = merge_reports(Some(node_before()), fresh.clone(), &[], Some(&keep));
        assert_eq!(merged.devices, fresh.devices);
        assert_eq!(ids(&merged.findings), ["program.outdated:demo-mac/node"]);
        assert_eq!(
            (merged.findings[0].first_seen, merged.findings[0].last_seen),
            (day(1), day(2))
        );
        assert!(
            merged.findings[0].evidence.is_empty(),
            "{:?}",
            merged.findings[0].evidence
        );
    }

    #[test]
    fn an_unread_row_keeps_the_last_version_latest_and_read_time() {
        let keep = config().device_keep_list(Scope::Company);
        // 파일은 찾았지만 버전을 묻는 명령이 시간 안에 끝나지 않은 줄입니다.
        let unread = ProgramVersion {
            problem: Some(ProgramProblem::Timeout),
            file: Some("~/bin/node".into()),
            install: Some(Install {
                kind: InstallKind::PlainFile,
                detail: None,
            }),
            ..ProgramVersion::new("node", ProgramStatus::Unread)
        };
        let fresh = local(
            day(2),
            vec![read("demo-mac", day(2), vec![unread.clone()])],
            vec![],
        );
        let (devices, findings) = merge_devices(Some(&node_before()), &fresh, Some(&keep));
        let expected = ProgramVersion {
            version: Some("22.1.0".into()),
            latest: Some("24.0.0".into()),
            read_at: Some(day(1)),
            ..unread
        };
        assert_eq!(devices, [read("demo-mac", day(2), vec![expected])]);
        assert_eq!(
            ids(&findings),
            [
                "program.eol:demo-mac/node",
                "program.outdated:demo-mac/node"
            ]
        );
        for f in &findings {
            assert_eq!(f.evidence, [NOTE], "{}", f.id);
            assert_eq!((f.first_seen, f.last_seen), (day(1), day(1)), "{}", f.id);
        }
    }

    // 읽지 못한 줄은 지난 줄에 세 칸(ended, aheadOf, latestMissed)이 있었어도 가져오지 않습니다.
    #[test]
    fn an_unread_row_does_not_take_ended_or_ahead_of_from_the_last_row() {
        let keep = config().device_keep_list(Scope::Company);
        let last = ProgramVersion {
            ended: Some(ProgramEnded {
                cycle: "22".into(),
                on: Some("2026-10-01".into()),
                newest: Some("24.0.0".into()),
            }),
            ahead_of: Some(AheadOf::Endoflife),
            latest_missed: true,
            ..read_row("node", "22.1.0", "24.0.0", day(1))
        };
        let previous = local(
            day(1),
            vec![read("demo-mac", day(1), vec![last.clone()])],
            vec![],
        );
        let unread = ProgramVersion {
            problem: Some(ProgramProblem::Timeout),
            ..ProgramVersion::new("node", ProgramStatus::Unread)
        };
        let fresh = local(day(2), vec![read("demo-mac", day(2), vec![unread])], vec![]);
        let (devices, _) = merge_devices(Some(&previous), &fresh, Some(&keep));
        let merged = &devices[0].programs[0];
        // 지금 가져오던 칸은 그대로 가져옵니다.
        assert_eq!(
            (&merged.version, &merged.latest, merged.read_at),
            (&last.version, &last.latest, last.read_at)
        );
        assert_eq!((merged.ended.clone(), merged.ahead_of), (None, None));
        assert!(!merged.latest_missed);
    }

    // 읽지 못해 지난 값으로 채운 줄에는 올릴 수 있는지의 칸을 잇지 않는다(설계 6.10).
    #[test]
    fn a_row_filled_from_the_last_report_gets_no_updatable_field() {
        let last = ProgramVersion {
            updatable: Some(Updatable {
                ok: true,
                why: None,
            }),
            ..read_row("demo-cli", "1.0.0", "2.0.0", day(1))
        };
        let previous = local(day(1), vec![read("demo-mac", day(1), vec![last])], vec![]);
        let unread = ProgramVersion {
            problem: Some(ProgramProblem::Timeout),
            ..ProgramVersion::new("demo-cli", ProgramStatus::Unread)
        };
        let fresh = local(day(2), vec![read("demo-mac", day(2), vec![unread])], vec![]);
        let (devices, _) = merge_devices(Some(&previous), &fresh, None);
        let merged = &devices[0].programs[0];
        assert_eq!(merged.version.as_deref(), Some("1.0.0"));
        assert_eq!(merged.updatable, None);
    }

    #[test]
    fn an_unread_row_without_a_file_also_keeps_the_last_place() {
        let keep = config().device_keep_list(Scope::Company);
        // PATH를 읽지 못해 찾지 않은 줄입니다. 파일을 모릅니다.
        let no_path = ProgramVersion {
            problem: Some(ProgramProblem::NoPath),
            ..ProgramVersion::new("node", ProgramStatus::Unread)
        };
        let fresh = local(
            day(2),
            vec![DeviceSection::read(
                "demo-mac",
                day(2),
                Some(ShellPath::Failed),
                vec![no_path],
            )],
            vec![],
        );
        let (devices, findings) = merge_devices(Some(&node_before()), &fresh, Some(&keep));
        let expected = ProgramVersion {
            status: ProgramStatus::Unread,
            problem: Some(ProgramProblem::NoPath),
            ..read_row("node", "22.1.0", "24.0.0", day(1))
        };
        assert_eq!(devices[0].programs, [expected]);
        assert_eq!(
            ids(&findings),
            [
                "program.eol:demo-mac/node",
                "program.outdated:demo-mac/node"
            ]
        );
    }

    // 읽은 장비에서 지난 값을 가져온 줄이 이어 가는 지난 결과는 지원 종료(eol), 뒤처짐(outdated), 취약점(vuln)뿐입니다.
    // 지난 점검의 program.unread는 그때 버전을 묻는 명령이 실패했다는 것이라, PATH를 읽지 못한 이번 줄에 이어 가면
    // 지난 까닭이 이번 까닭처럼 보입니다.
    #[test]
    fn a_filled_row_carries_only_its_past_eol_outdated_and_vuln_results() {
        let keep = config().device_keep_list(Scope::Company);
        // 지난 점검(1일)에서는 버전을 묻는 명령이 실패했습니다. 줄은 그 전에 읽은 값을 가진 unread이고 결과가 넷입니다.
        let mut before = node_before();
        before.devices[0].programs[0].status = ProgramStatus::Unread;
        before.devices[0].programs[0].problem = Some(ProgramProblem::Failed);
        before
            .findings
            .push(result("unread", "demo-mac", "node", day(1)));
        before
            .findings
            .push(result("vuln", "demo-mac", "node", day(1)));
        // 이번(2일)에는 PATH를 읽지 못해 찾지 않았습니다.
        let no_path = ProgramVersion {
            problem: Some(ProgramProblem::NoPath),
            ..ProgramVersion::new("node", ProgramStatus::Unread)
        };
        let fresh = local(
            day(2),
            vec![DeviceSection::read(
                "demo-mac",
                day(2),
                Some(ShellPath::Failed),
                vec![no_path],
            )],
            vec![],
        );
        let (_, findings) = merge_devices(Some(&before), &fresh, Some(&keep));
        assert_eq!(
            ids(&findings),
            [
                "program.eol:demo-mac/node",
                "program.outdated:demo-mac/node",
                "program.vuln:demo-mac/node"
            ]
        );
    }

    // demo-mac의 node 22.1.0에 있는 취약점 결과입니다.
    fn node_vuln(at: DateTime<Utc>) -> Finding {
        Finding {
            category: Category::Security,
            evidence: vec!["node 22.1.0".to_string()],
            program_vuln: Some(ProgramVuln {
                count: 2,
                unfixed: 0,
                fixed: Some("22.1.4".to_string()),
                mark: "0a1b2c3d".to_string(),
                malicious: false,
            }),
            ..result("vuln", "demo-mac", "node", at)
        }
    }

    fn unread_node() -> ProgramVersion {
        ProgramVersion {
            problem: Some(ProgramProblem::Timeout),
            ..ProgramVersion::new("node", ProgramStatus::Unread)
        }
    }

    // 버전을 읽지 못한 날(줄만 못 읽음, 장비에 닿지 못함)이 이틀 이어져도 취약점 결과가 칸째 남고 표시는 하나입니다.
    #[test]
    fn a_past_vuln_result_is_carried_whole_while_the_version_is_unread() {
        type Now = fn(DateTime<Utc>) -> DeviceSection;
        let keep = config().device_keep_list(Scope::Company);
        let ways: [(&str, Now); 2] = [
            ("줄", |at| read("demo-mac", at, vec![unread_node()])),
            ("장비", |at| {
                DeviceSection::not_read(
                    "demo-mac",
                    at,
                    DeviceState::Unreachable,
                    DeviceReason::Timeout,
                )
            }),
        ];
        for (why, now) in ways {
            let mut before = node_before();
            before.findings = vec![node_vuln(day(1))];
            for n in [2, 3] {
                let fresh = local(day(n), vec![now(day(n))], vec![]);
                let (devices, findings) = merge_devices(Some(&before), &fresh, Some(&keep));
                let mut want = node_vuln(day(1));
                want.evidence.push(NOTE.to_string());
                assert_eq!(findings, [want], "{why} {n}일");
                before = local(day(n), devices, findings);
            }
        }
    }

    // 이번에 읽은 줄은 버전이 바뀌었든 아니든 지난 취약점 결과를 잇지 않습니다. 올린 뒤에 옛 취약점이 남아 보이면 안 됩니다.
    #[test]
    fn a_row_read_this_time_never_carries_a_past_vuln_result() {
        let keep = config().device_keep_list(Scope::Company);
        let mut before = node_before();
        before.findings = vec![node_vuln(day(1))];
        for (why, row) in [
            ("같은 버전", read_row("node", "22.1.0", "24.0.0", day(2))),
            ("올린 버전", read_row("node", "24.0.0", "24.0.0", day(2))),
            ("없어짐", ProgramVersion::new("node", ProgramStatus::Absent)),
        ] {
            let fresh = local(day(2), vec![read("demo-mac", day(2), vec![row])], vec![]);
            let (_, findings) = merge_devices(Some(&before), &fresh, Some(&keep));
            assert!(findings.is_empty(), "{why}: {findings:?}");
        }
    }

    // 새 칸이 있는 보고서는 쓰고 읽으면 같고, 칸이 없는 옛 보고서는 거짓과 없음으로 읽힙니다.
    #[test]
    fn a_report_with_the_vuln_fields_reads_back_and_an_old_one_reads_as_empty() {
        let mut report = node_before();
        report.devices[0].programs[0].vuln_missed = true;
        report.findings = vec![node_vuln(day(1))];
        let mut json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["schemaVersion"], 7);
        assert_eq!(
            serde_json::from_value::<Report>(json.clone()).unwrap(),
            report
        );
        // 두 칸을 빼면 고치기 전의 판이 쓴 보고서와 같은 꼴입니다.
        let row = json["devices"][0]["programs"][0].as_object_mut().unwrap();
        assert_eq!(row.remove("vulnMissed"), Some(serde_json::json!(true)));
        let finding = json["findings"][0].as_object_mut().unwrap();
        assert!(finding.remove("programVuln").is_some());
        let old: Report = serde_json::from_value(json.clone()).unwrap();
        assert!(!old.devices[0].programs[0].vuln_missed);
        assert_eq!(old.findings[0].program_vuln, None);
        // 거짓과 없음은 다시 쓸 때도 칸째 없습니다.
        assert_eq!(serde_json::to_value(&old).unwrap(), json);
    }

    // vuln_missed는 이번에 읽은 줄은 이번 값, 버전을 읽지 못한 줄은 지난 줄의 값(그 버전을 마지막으로 읽은 점검의 것),
    // 지난 줄을 통째로 두는 장비(닿지 못함, 이번에 읽지 않음)는 지난 값입니다. latest_missed는 읽지 못한 줄에서 늘 거짓입니다.
    #[test]
    fn an_unread_row_keeps_the_vuln_mark_of_its_last_row() {
        let keep = config().device_keep_list(Scope::Company);
        let node = |missed, at| ProgramVersion {
            latest_missed: missed,
            vuln_missed: missed,
            ..read_row("node", "22.1.0", "24.0.0", at)
        };
        let unreachable = DeviceSection::not_read(
            "demo-mac",
            day(2),
            DeviceState::Unreachable,
            DeviceReason::Timeout,
        );
        for (why, last, now, want_latest, want_vuln) in [
            (
                "읽음, 이번에 참",
                false,
                vec![read("demo-mac", day(2), vec![node(true, day(2))])],
                true,
                true,
            ),
            (
                "읽음, 이번에 거짓",
                true,
                vec![read("demo-mac", day(2), vec![node(false, day(2))])],
                false,
                false,
            ),
            (
                "줄을 읽지 못함",
                true,
                vec![read("demo-mac", day(2), vec![unread_node()])],
                false,
                true,
            ),
            (
                "줄을 읽지 못함, 지난 것이 거짓",
                false,
                vec![read("demo-mac", day(2), vec![unread_node()])],
                false,
                false,
            ),
            ("장비에 닿지 못함", true, vec![unreachable], true, true),
            ("이번에 읽지 않음", true, vec![], true, true),
        ] {
            let before = local(
                day(1),
                vec![read("demo-mac", day(1), vec![node(last, day(1))])],
                vec![],
            );
            let fresh = local(day(2), now, vec![]);
            let (devices, _) = merge_devices(Some(&before), &fresh, Some(&keep));
            let row = &devices[0].programs[0];
            assert_eq!(
                (row.latest_missed, row.vuln_missed),
                (want_latest, want_vuln),
                "{why}"
            );
        }
    }

    #[test]
    fn an_absent_row_clears_the_last_values_and_results() {
        let keep = config().device_keep_list(Scope::Company);
        let absent = ProgramVersion::new("node", ProgramStatus::Absent);
        let fresh = local(
            day(2),
            vec![read("demo-mac", day(2), vec![absent.clone()])],
            vec![],
        );
        let (devices, findings) = merge_devices(Some(&node_before()), &fresh, Some(&keep));
        assert_eq!(devices[0].programs, [absent]);
        assert!(findings.is_empty(), "{:?}", ids(&findings));
    }

    // 합치기 표: 읽었고 떠 있는 것도 읽었으면 deploy와 deploy.*는 이번 것입니다. 이번 결과는 표시가 붙은 것까지 그대로이고,
    // 이번에 없는 지난 deploy.*는 남지 않습니다.
    #[test]
    fn a_read_deploy_takes_this_runs_section_and_results() {
        let previous = local(
            day(1),
            vec![server("demo-home", &[], &["demo-old"])],
            vec![deploy_result("deploy.gone:demo-home/demo-old", "demo-old")],
        );
        let now = server("demo-home", &[], &["demo-blog"]);
        let token = carry(deploy_result(
            "deploy.repo-token:demo-home/demo-blog",
            "demo-blog",
        ));
        let mismatch = deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog");
        let fresh = local(day(2), vec![now.clone()], vec![mismatch, token.clone()]);
        let (devices, findings) = merge_devices(Some(&previous), &fresh, None);
        assert_eq!(devices[0].deploy, now.deploy);
        assert_eq!(
            ids(&findings),
            [
                "deploy.mismatch:demo-home/demo-blog",
                "deploy.repo-token:demo-home/demo-blog"
            ]
        );
        assert!(findings.contains(&token));
    }

    // 합치기 표: 읽었는데 떠 있는 것은 읽지 못했으면 deploy의 끝(state·tried_at)만 이번 것이고, 마지막으로 읽은 때·두 수·두 목록은
    // 지난 것입니다. 지난 deploy.*는 모두 표시를 붙여 둡니다. 지난 deploy가 없으면 읽은 때가 없고 두 수는 0, 두 목록은 빕니다.
    #[test]
    fn an_unread_deploy_keeps_the_last_lists_and_marks_every_past_result() {
        let mut before = server("demo-home", &[], &["demo-blog"]);
        if let Some(deploy) = before.deploy.as_mut() {
            deploy.unsorted = 2;
            deploy.withheld = 1;
            deploy.unregistered = vec![candidate("demo-stack", &[])];
        }
        let last = before.deploy.clone().unwrap();
        let previous = local(
            day(1),
            vec![before],
            vec![
                deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog"),
                deploy_result("deploy.gone:demo-home/demo-shop", "demo-shop"),
            ],
        );
        let mut now = read("demo-home", day(2), vec![]);
        now.deploy = Some(DeploySection {
            state: DeployState::NoDaemon,
            tried_at: day(2),
            read_at: None,
            unsorted: 0,
            withheld: 0,
            projects: vec![],
            unregistered: vec![],
        });
        let fresh = local(day(2), vec![now], vec![]);
        let (devices, findings) = merge_devices(Some(&previous), &fresh, None);
        let deploy = devices[0].deploy.as_ref().unwrap();
        assert_eq!(
            (deploy.state, deploy.tried_at),
            (DeployState::NoDaemon, day(2))
        );
        assert!(last.read_at.is_some());
        assert_eq!(deploy.read_at, last.read_at);
        assert_eq!((deploy.unsorted, deploy.withheld), (2, 1));
        assert_eq!(deploy.projects, last.projects);
        assert_eq!(deploy.unregistered, last.unregistered);
        assert_eq!(
            ids(&findings),
            [
                "deploy.gone:demo-home/demo-shop",
                "deploy.mismatch:demo-home/demo-blog"
            ]
        );
        assert!(
            findings.iter().all(|f| f.evidence == [NOTE]),
            "{findings:?}"
        );
        // 지난 보고서가 없거나 지난 구역에 deploy가 없으면 읽은 적이 없는 것으로 둡니다.
        let bare = local(day(1), vec![read("demo-home", day(1), vec![])], vec![]);
        for previous in [None, Some(&bare)] {
            let (devices, findings) = merge_devices(previous, &fresh, None);
            let deploy = devices[0].deploy.as_ref().unwrap();
            assert_eq!(deploy.state, DeployState::NoDaemon);
            assert_eq!(
                (deploy.read_at, deploy.unsorted, deploy.withheld),
                (None, 0, 0)
            );
            assert!(deploy.projects.is_empty() && deploy.unregistered.is_empty());
            assert!(findings.is_empty());
        }
    }

    // 합치기 표: 읽었는데 떠 있는 것은 묻지 않았으면(이번 구역의 deploy가 None) 지난 deploy와 지난 deploy.*를 표시 없이 그대로 둡니다.
    #[test]
    fn a_deploy_not_asked_stays_with_its_results_unmarked() {
        let before = server("demo-home", &[], &["demo-blog"]);
        let previous = local(
            day(1),
            vec![before.clone()],
            vec![deploy_result(
                "deploy.mismatch:demo-home/demo-blog",
                "demo-blog",
            )],
        );
        let fresh = local(day(2), vec![read("demo-home", day(2), vec![])], vec![]);
        let (devices, findings) = merge_devices(Some(&previous), &fresh, None);
        assert_eq!(devices[0].tried_at, day(2));
        assert_eq!(devices[0].deploy, before.deploy);
        assert_eq!(findings, previous.findings);
    }

    // 합치기 표: 닿지 못했거나 닿았지만 읽지 못했으면 구역의 끝만 이번 것이고 deploy는 지난 것이며, 지난 결과(프로그램과
    // deploy.*) 모두에 표시를 붙여 둡니다.
    #[test]
    fn an_unreachable_server_keeps_its_deploy_and_marks_every_result() {
        let before = server("demo-home", &["node"], &["demo-blog"]);
        let previous = local(
            day(1),
            vec![before.clone()],
            vec![
                result("outdated", "demo-home", "node", day(1)),
                deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog"),
            ],
        );
        let tries = [
            ("닿지 못함", DeviceState::Unreachable, DeviceReason::Timeout),
            ("읽지 못함", DeviceState::Unread, DeviceReason::NoTools),
        ];
        for (why, state, reason) in tries {
            let tried = DeviceSection::not_read("demo-home", day(2), state, reason);
            let fresh = local(day(2), vec![tried], vec![]);
            let (devices, findings) = merge_devices(Some(&previous), &fresh, None);
            assert_eq!(
                (devices[0].state, devices[0].tried_at),
                (state, day(2)),
                "{why}"
            );
            assert_eq!(devices[0].deploy, before.deploy, "{why}");
            assert_eq!(
                ids(&findings),
                [
                    "deploy.mismatch:demo-home/demo-blog",
                    "program.outdated:demo-home/node"
                ],
                "{why}"
            );
            assert!(
                findings.iter().all(|f| f.evidence == [NOTE]),
                "{why}: {findings:?}"
            );
        }
    }

    // 합치기 표: 이번에 읽으려 하지 않았으면 지난 구역(deploy째)과 지난 결과(deploy.*째)를 표시 없이 그대로 둡니다.
    #[test]
    fn a_server_not_read_this_time_keeps_its_deploy_unmarked() {
        let before = server("demo-home", &["node"], &["demo-blog"]);
        let previous = local(
            day(1),
            vec![before.clone()],
            vec![
                result("outdated", "demo-home", "node", day(1)),
                deploy_result("deploy.mismatch:demo-home/demo-blog", "demo-blog"),
            ],
        );
        let fresh = local(day(2), vec![], vec![]);
        let (devices, findings) = merge_devices(Some(&previous), &fresh, None);
        assert_eq!(devices, [before]);
        assert_eq!(findings, previous.findings);
    }

    #[test]
    fn an_unreachable_device_keeps_its_rows_and_marks_every_program_result() {
        let keep = config().device_keep_list(Scope::Company);
        let last_rows = vec![ProgramVersion {
            ended: Some(ProgramEnded {
                cycle: "2.40".into(),
                on: None,
                newest: None,
            }),
            ..read_row("git", "2.40.0", "2.50.0", day(1))
        }];
        let previous = local(
            day(1),
            vec![read("demo-mini", day(1), last_rows.clone())],
            vec![
                result("eol", "demo-mini", "git", day(1)),
                result("outdated", "demo-mini", "git", day(1)),
            ],
        );
        let tries = [
            ("닿지 못함", DeviceState::Unreachable, DeviceReason::Timeout),
            ("읽지 못함", DeviceState::Unread, DeviceReason::NoTools),
        ];
        for (why, state, reason) in tries {
            let tried = DeviceSection {
                name: "demo-mini".into(),
                state,
                reason: Some(reason),
                tried_at: day(2),
                checked_at: None,
                shell_path: None,
                programs: vec![],
                deploy: None,
                update_log: None,
                bot_log: None,
            };
            let fresh = local(day(2), vec![tried.clone()], vec![]);
            let (devices, findings) = merge_devices(Some(&previous), &fresh, Some(&keep));
            let expected = DeviceSection {
                checked_at: Some(day(1)),
                shell_path: Some(ShellPath::Ok),
                programs: last_rows.clone(),
                ..tried.clone()
            };
            assert_eq!(devices, [expected], "{why}");
            assert!(devices[0].programs[0].ended.is_some(), "{why}");
            assert_eq!(
                ids(&findings),
                [
                    "program.eol:demo-mini/git",
                    "program.outdated:demo-mini/git"
                ],
                "{why}"
            );
            assert!(
                findings.iter().all(|f| f.evidence == [NOTE]),
                "{why}: {findings:?}"
            );
            // 지난 구역이 없으면 읽은 때·PATH가 없고 줄도 결과도 없습니다.
            let (devices, findings) = merge_devices(None, &fresh, Some(&keep));
            assert_eq!((devices, findings.len()), (vec![tried], 0), "{why}");
        }
    }

    // 닿지 못했거나 닿았지만 읽지 못한 장비의 구역은 지난 구역의 deploy를 그대로 잇습니다. 지난 구역이 없으면 deploy도 없습니다.
    #[test]
    fn an_unreachable_device_keeps_the_deploy_it_had() {
        let deploy: DeploySection =
            serde_json::from_str(&crate::report::tests::deploy_example()).unwrap();
        let mut last = read("demo-server", day(1), vec![]);
        last.deploy = Some(deploy.clone());
        let previous = local(day(1), vec![last], vec![]);
        let tries = [
            ("닿지 못함", DeviceState::Unreachable, DeviceReason::Timeout),
            ("읽지 못함", DeviceState::Unread, DeviceReason::NoTools),
        ];
        for (why, state, reason) in tries {
            let tried = DeviceSection::not_read("demo-server", day(2), state, reason);
            let fresh = local(day(2), vec![tried.clone()], vec![]);
            let (devices, _) = merge_devices(Some(&previous), &fresh, None);
            assert_eq!(devices.len(), 1, "{why}");
            assert_eq!(devices[0].state, state, "{why}");
            assert_eq!(devices[0].tried_at, day(2), "{why}");
            assert_eq!(devices[0].checked_at, Some(day(1)), "{why}");
            assert_eq!(devices[0].deploy.as_ref(), Some(&deploy), "{why}");
            // 지난 구역이 없으면 deploy도 없습니다.
            let (devices, _) = merge_devices(None, &fresh, None);
            assert_eq!(devices, [tried], "{why}");
        }
    }

    #[test]
    fn a_device_not_read_this_time_stays_as_it_was_without_the_mark() {
        let keep = config().device_keep_list(Scope::Company);
        let previous = local(
            day(1),
            vec![
                read(
                    "demo-mac",
                    day(1),
                    vec![read_row("node", "22.1.0", "24.0.0", day(1))],
                ),
                read(
                    "demo-mini",
                    day(1),
                    vec![read_row("git", "2.40.0", "2.50.0", day(1))],
                ),
            ],
            vec![
                result("outdated", "demo-mac", "node", day(1)),
                result("outdated", "demo-mini", "git", day(1)),
            ],
        );
        // 이번 점검은 demo-mac만 읽었습니다.
        let fresh = local(
            day(2),
            vec![read(
                "demo-mac",
                day(2),
                vec![read_row("node", "24.0.0", "24.0.0", day(2))],
            )],
            vec![],
        );
        let (devices, findings) = merge_devices(Some(&previous), &fresh, Some(&keep));
        assert_eq!(
            devices,
            [fresh.devices[0].clone(), previous.devices[1].clone()]
        );
        assert_eq!(findings, [previous.findings[1].clone()]);
    }

    #[test]
    fn a_device_never_tried_has_no_section() {
        let keep = config().device_keep_list(Scope::Company);
        // demo-mini는 남아도 되는 장비지만 읽으려 한 적이 없습니다.
        assert_eq!(keep.len(), 2);
        let previous = local(day(1), vec![read("demo-mac", day(1), vec![])], vec![]);
        let fresh = local(day(2), vec![read("demo-mac", day(2), vec![])], vec![]);
        for previous in [Some(&previous), None] {
            let (devices, _) = merge_devices(previous, &fresh, Some(&keep));
            assert_eq!(names(&devices), ["demo-mac"]);
        }
    }

    #[test]
    fn the_note_is_not_added_twice() {
        let keep = config().device_keep_list(Scope::Company);
        let noted = |device: &str, name: &str| Finding {
            evidence: vec![NOTE.to_string()],
            ..result("outdated", device, name, day(1))
        };
        let previous = local(
            day(1),
            vec![
                read(
                    "demo-mac",
                    day(1),
                    vec![read_row("node", "22.1.0", "24.0.0", day(1))],
                ),
                read(
                    "demo-mini",
                    day(1),
                    vec![read_row("git", "2.40.0", "2.50.0", day(1))],
                ),
            ],
            vec![noted("demo-mac", "node"), noted("demo-mini", "git")],
        );
        // demo-mac은 읽지 못한 줄(6과 같은 no-path)로, demo-mini는 닿지 못해 다시 이어 갑니다.
        let no_path = ProgramVersion {
            problem: Some(ProgramProblem::NoPath),
            ..ProgramVersion::new("node", ProgramStatus::Unread)
        };
        let unreachable = DeviceSection {
            name: "demo-mini".into(),
            state: DeviceState::Unreachable,
            reason: Some(DeviceReason::Timeout),
            tried_at: day(2),
            checked_at: None,
            shell_path: None,
            programs: vec![],
            deploy: None,
            update_log: None,
            bot_log: None,
        };
        let fresh = local(
            day(2),
            vec![
                DeviceSection::read("demo-mac", day(2), Some(ShellPath::Failed), vec![no_path]),
                unreachable,
            ],
            vec![],
        );
        let (_, findings) = merge_devices(Some(&previous), &fresh, Some(&keep));
        assert_eq!(
            ids(&findings),
            [
                "program.outdated:demo-mac/node",
                "program.outdated:demo-mini/git"
            ]
        );
        assert!(
            findings.iter().all(|f| f.evidence == [NOTE]),
            "{findings:?}"
        );
    }

    // 기록 칸입니다. 해 본 때는 at이고, 읽은 때는 읽지 못했으면(Unread) 없고 그 밖이면 at입니다. 버린 줄은 0이고,
    // 이름마다 올림(done)으로 끝난 기록이 하나씩 있습니다.
    fn ulog(state: UpdateLogState, at: DateTime<Utc>, names: &[&str]) -> UpdateLog {
        UpdateLog {
            state,
            tried_at: at,
            read_at: if state == UpdateLogState::Unread {
                None
            } else {
                Some(at)
            },
            dropped: 0,
            records: names
                .iter()
                .map(|name| UpdateRecord {
                    at,
                    route: UpdateRoute::Direct,
                    kind: UpdateKind::Program,
                    name: name.to_string(),
                    from: "1.0.0".into(),
                    to: "2.0.0".into(),
                    after: Some("2.0.0".into()),
                    code: None,
                    timed_out: false,
                    result: UpdateResult::Done,
                })
                .collect(),
        }
    }

    // 구역의 기록 칸을 log로 바꿉니다.
    fn with_log(mut section: DeviceSection, log: Option<UpdateLog>) -> DeviceSection {
        section.update_log = log;
        section
    }

    // 합치기 표 1: 이번에 묻지 않았으면(칸 없음) 지난 칸 그대로다.
    #[test]
    fn a_log_not_asked_keeps_the_last_log() {
        let last = ulog(UpdateLogState::Read, day(1), &["claude"]);
        let previous = local(
            day(1),
            vec![with_log(
                read("demo-mac", day(1), vec![]),
                Some(last.clone()),
            )],
            vec![],
        );
        let fresh = local(day(2), vec![read("demo-mac", day(2), vec![])], vec![]);
        let (devices, _) = merge_devices(Some(&previous), &fresh, None);
        assert_eq!(devices[0].update_log, Some(last));
    }

    // 합치기 표 2: 이번에 읽었으면(있음·없음) 이번 칸 그대로다. 없음이면 지난 목록이 남지 않는다.
    // 모르는 낱말의 칸도 읽지 못함(Unread)이 아니므로 이번 칸 그대로다.
    #[test]
    fn a_log_read_or_absent_this_time_replaces_the_last_one() {
        let last = ulog(UpdateLogState::Read, day(1), &["claude"]);
        let previous = local(
            day(1),
            vec![with_log(read("demo-mac", day(1), vec![]), Some(last))],
            vec![],
        );
        let read_now = ulog(UpdateLogState::Read, day(2), &["demo-new"]);
        let absent_now = ulog(UpdateLogState::Absent, day(2), &[]);
        let unknown_now = ulog(UpdateLogState::Unknown, day(2), &[]);
        for now in [read_now, absent_now.clone(), unknown_now] {
            let fresh = local(
                day(2),
                vec![with_log(
                    read("demo-mac", day(2), vec![]),
                    Some(now.clone()),
                )],
                vec![],
            );
            let (devices, _) = merge_devices(Some(&previous), &fresh, None);
            assert_eq!(devices[0].update_log, Some(now.clone()), "{:?}", now.state);
        }
        // 없음이면 합친 칸도 없음이고 목록이 빈다.
        let fresh = local(
            day(2),
            vec![with_log(read("demo-mac", day(2), vec![]), Some(absent_now))],
            vec![],
        );
        let (devices, _) = merge_devices(Some(&previous), &fresh, None);
        let log = devices[0].update_log.clone().unwrap();
        assert_eq!(log.state, UpdateLogState::Absent);
        assert!(log.records.is_empty(), "{log:?}");
    }

    // 합치기 표 3: 읽지 못했으면 끝과 해 본 때만 이번 것이고 읽은 때·버린 수·목록은 지난 것이다.
    #[test]
    fn an_unread_log_takes_this_state_and_time_but_keeps_the_last_list() {
        let mut last = ulog(UpdateLogState::Read, day(1), &["claude", "demo-other"]);
        last.dropped = 2;
        let previous = local(
            day(1),
            vec![with_log(
                read("demo-mac", day(1), vec![]),
                Some(last.clone()),
            )],
            vec![],
        );
        let fresh = local(
            day(2),
            vec![with_log(
                read("demo-mac", day(2), vec![]),
                Some(ulog(UpdateLogState::Unread, day(2), &[])),
            )],
            vec![],
        );
        let (devices, _) = merge_devices(Some(&previous), &fresh, None);
        let log = devices[0].update_log.clone().unwrap();
        assert_eq!(
            (log.state, log.tried_at, log.read_at, log.dropped),
            (UpdateLogState::Unread, day(2), Some(day(1)), 2)
        );
        assert_eq!(log.records, last.records);
    }

    // 합치기 표 3: 읽지 못했는데 지난 칸이 없으면(지난 보고서가 없거나 지난 구역에 칸이 없음) 읽은 때가 없고 버린 수는 0, 목록은 빈다.
    #[test]
    fn an_unread_log_with_no_past_has_an_empty_list_and_no_read_time() {
        let fresh = local(
            day(2),
            vec![with_log(
                read("demo-mac", day(2), vec![]),
                Some(ulog(UpdateLogState::Unread, day(2), &[])),
            )],
            vec![],
        );
        let bare = local(day(1), vec![read("demo-mac", day(1), vec![])], vec![]);
        for previous in [None, Some(&bare)] {
            let (devices, _) = merge_devices(previous, &fresh, None);
            let log = devices[0].update_log.clone().unwrap();
            assert_eq!(
                (log.state, log.tried_at, log.read_at, log.dropped),
                (UpdateLogState::Unread, day(2), None, 0)
            );
            assert!(log.records.is_empty(), "{log:?}");
        }
    }

    // 합치기 표 4: 장비에 닿지 못했거나 닿았지만 읽지 못했으면 지난 구역 그대로라 기록 칸도 지난 것이다(tried_section).
    // 이번에 읽으려 하지 않은 장비(이번 보고서에 구역이 없음)도 지난 칸 그대로다.
    #[test]
    fn an_unreachable_device_keeps_its_last_log() {
        let mut last_log = ulog(UpdateLogState::Read, day(1), &["claude"]);
        last_log.dropped = 3;
        let previous = local(
            day(1),
            vec![with_log(
                read("demo-mac", day(1), vec![]),
                Some(last_log.clone()),
            )],
            vec![],
        );
        let tries = [
            ("닿지 못함", DeviceState::Unreachable, DeviceReason::Timeout),
            ("읽지 못함", DeviceState::Unread, DeviceReason::NoTools),
        ];
        for (why, state, reason) in tries {
            let tried = DeviceSection::not_read("demo-mac", day(2), state, reason);
            let fresh = local(day(2), vec![tried], vec![]);
            let (devices, _) = merge_devices(Some(&previous), &fresh, None);
            assert_eq!(devices[0].state, state, "{why}");
            assert_eq!(devices[0].update_log, Some(last_log.clone()), "{why}");
        }
        let fresh = local(day(2), vec![], vec![]);
        let (devices, _) = merge_devices(Some(&previous), &fresh, None);
        assert_eq!(devices[0].update_log, Some(last_log));
    }

    // 기록을 묻는 장비(uplog가 true)에서는 지우는 규칙과 항목 빼기가 기록 칸을 건드리지 않는다. 등록하지 않은 이름(demo-other)의
    // 기록도 목록에 남는다. 지우는 규칙의 목록에서 장비가 빠지면 구역째 사라진다.
    #[test]
    fn keep_devices_and_drop_item_leave_the_log_alone() {
        let log = ulog(UpdateLogState::Read, day(1), &["claude", "demo-other"]);
        let report = local(
            day(1),
            vec![with_log(
                read(
                    "demo-mac",
                    day(1),
                    vec![read_row("claude", "1.0.0", "2.0.0", day(1))],
                ),
                Some(log.clone()),
            )],
            vec![],
        );
        let left = keep_devices(report.clone(), &[kept("demo-mac", &["claude"])]);
        assert_eq!(left.devices[0].update_log, Some(log.clone()));
        assert_eq!(
            left.devices[0].update_log.as_ref().unwrap().records.len(),
            2
        );
        let dropped = drop_item(report.clone(), "demo-mac", ItemKind::Program, "claude");
        assert!(dropped.devices[0].programs.is_empty());
        assert_eq!(dropped.devices[0].update_log, Some(log.clone()));
        assert_eq!(
            dropped.devices[0]
                .update_log
                .as_ref()
                .unwrap()
                .records
                .len(),
            2
        );
        let gone = keep_devices(report, &[kept("demo-other-device", &["claude"])]);
        assert!(gone.devices.is_empty(), "{:?}", names(&gone.devices));
    }

    // 기록을 묻지 않는 장비(결정 25)의 지난 칸은 이번에 읽음·닿지 못함·읽으려 하지 않음의 어느 갈래에서도 사라진다.
    // 옆의 보통 장비(이름이 demo-twin으로 시작하는 demo-twin2)의 지난 칸은 남는다.
    #[test]
    fn the_log_of_a_device_that_is_not_asked_is_dropped_on_every_path() {
        let twin_log = ulog(UpdateLogState::Read, day(1), &["claude"]);
        let twin2_log = ulog(UpdateLogState::Read, day(1), &["node"]);
        let previous = local(
            day(1),
            vec![
                with_log(read("demo-twin", day(1), vec![]), Some(twin_log.clone())),
                with_log(read("demo-twin2", day(1), vec![]), Some(twin2_log.clone())),
            ],
            vec![],
        );
        let keep = [
            KeptDevice {
                uplog: false,
                ..kept("demo-twin", &[])
            },
            kept("demo-twin2", &[]),
        ];
        let log_of = |devices: &[DeviceSection], name: &str| {
            devices
                .iter()
                .find(|d| d.name == name)
                .unwrap_or_else(|| panic!("{name} 구역이 없습니다: {:?}", names(devices)))
                .update_log
                .clone()
        };
        let fresh = [
            (
                "읽음",
                local(day(2), vec![read("demo-twin", day(2), vec![])], vec![]),
            ),
            (
                "닿지 못함",
                local(
                    day(2),
                    vec![DeviceSection::not_read(
                        "demo-twin",
                        day(2),
                        DeviceState::Unreachable,
                        DeviceReason::Timeout,
                    )],
                    vec![],
                ),
            ),
            ("구역 없음", local(day(2), vec![], vec![])),
        ];
        for (why, fresh) in &fresh {
            let (devices, _) = merge_devices(Some(&previous), fresh, Some(&keep));
            assert_eq!(log_of(&devices, "demo-twin"), None, "{why}");
            assert_eq!(
                log_of(&devices, "demo-twin2"),
                Some(twin2_log.clone()),
                "{why}"
            );
        }
        let left = keep_devices(previous.clone(), &keep);
        assert_eq!(log_of(&left.devices, "demo-twin"), None);
        assert_eq!(log_of(&left.devices, "demo-twin2"), Some(twin2_log.clone()));
        // 견줌: 목록의 demo-twin이 기록을 묻는 장비(uplog: true)이고 이번 보고서에 구역이 없으면 지난 칸이 그대로 남는다.
        let plain = [kept("demo-twin", &[]), kept("demo-twin2", &[])];
        let (devices, _) = merge_devices(
            Some(&previous),
            &local(day(2), vec![], vec![]),
            Some(&plain),
        );
        assert_eq!(log_of(&devices, "demo-twin"), Some(twin_log));
    }

    // 봇이 한 일의 칸입니다. claude를 2.0.0으로 깔았다는 기록 하나이고 표시는 mark입니다.
    fn with_bot(mut section: DeviceSection, mark: BotMark) -> DeviceSection {
        section.bot_log = Some(vec![BotRecord {
            at: day(1),
            name: "claude".into(),
            from: Some("1.0.0".into()),
            to: "2.0.0".into(),
            result: BotResult::Ok,
            mark,
        }]);
        section
    }

    // 이번에 읽지 않은 장비는 지난 칸 그대로이고, 읽으려 한 장비는 읽었든 닿지 못했든 이번 칸(없으면 없음)이다.
    // 회사 서버처럼 기록을 묻지 않는 장비는 어느 갈래에서도 칸을 버린다.
    #[test]
    fn the_bot_log_of_a_device_that_was_not_read_is_kept() {
        let marks = |devices: &[DeviceSection]| -> Option<Vec<BotMark>> {
            let log = devices[0].bot_log.as_ref()?;
            Some(log.iter().map(|record| record.mark).collect())
        };
        let previous = local(
            day(1),
            vec![with_bot(
                read("demo-mini", day(1), vec![]),
                BotMark::Mismatch,
            )],
            vec![],
        );
        let unreachable = || {
            DeviceSection::not_read(
                "demo-mini",
                day(2),
                DeviceState::Unreachable,
                DeviceReason::Timeout,
            )
        };
        let cases = [
            ("읽지 않음", vec![], Some(vec![BotMark::Mismatch])),
            (
                "읽음",
                vec![with_bot(
                    read("demo-mini", day(2), vec![]),
                    BotMark::Confirmed,
                )],
                Some(vec![BotMark::Confirmed]),
            ),
            (
                "읽음, 기록 없음",
                vec![read("demo-mini", day(2), vec![])],
                None,
            ),
            (
                "닿지 못함",
                vec![with_bot(unreachable(), BotMark::Pending)],
                Some(vec![BotMark::Pending]),
            ),
            ("닿지 못함, 기록 없음", vec![unreachable()], None),
        ];
        let asked = [kept("demo-mini", &["claude"])];
        let refused = [KeptDevice {
            uplog: false,
            ..kept("demo-mini", &["claude"])
        }];
        for (why, devices, want) in cases {
            let fresh = local(day(2), devices, vec![]);
            for keep in [None, Some(&asked[..])] {
                let (merged, _) = merge_devices(Some(&previous), &fresh, keep);
                assert_eq!(marks(&merged), want, "{why}");
            }
            let (merged, _) = merge_devices(Some(&previous), &fresh, Some(&refused));
            assert_eq!(marks(&merged), None, "{why}");
        }
        assert_eq!(
            marks(&keep_devices(previous.clone(), &asked).devices),
            Some(vec![BotMark::Mismatch])
        );
        assert_eq!(marks(&keep_devices(previous, &refused).devices), None);
    }

    // demo-mini 구역(Read 칸)과 그 장비의 실패 결과 하나가 든 지난 보고서입니다.
    fn failed_before() -> Report {
        local(
            day(1),
            vec![with_log(
                read("demo-mini", day(1), vec![]),
                Some(ulog(UpdateLogState::Read, day(1), &["claude"])),
            )],
            vec![result("update-failed", "demo-mini", "claude", day(1))],
        )
    }

    // 이름이 id인 결과입니다.
    fn finding_named<'a>(findings: &'a [Finding], id: &str) -> Option<&'a Finding> {
        findings.iter().find(|f| f.id == id)
    }

    const MINI_FAILED: &str = "program.update-failed:demo-mini/claude";

    // 이번 구역은 읽음이고 기록 칸이 없으면(묻지 않음) 지난 실패 결과를 표시 없이 그대로 둡니다.
    #[test]
    fn a_past_failure_stays_unmarked_when_the_log_is_not_asked() {
        let previous = failed_before();
        let fresh = local(day(2), vec![read("demo-mini", day(2), vec![])], vec![]);
        let (_, findings) = merge_devices(Some(&previous), &fresh, None);
        let past = finding_named(&previous.findings, MINI_FAILED).unwrap();
        let kept =
            finding_named(&findings, MINI_FAILED).unwrap_or_else(|| panic!("{:?}", ids(&findings)));
        assert_eq!(kept.evidence, past.evidence);
        assert!(!kept.evidence.iter().any(|e| e == NOTE), "{kept:?}");
    }

    // 이번 칸이 읽지 못함(Unread)이면 지난 실패 결과를 표시를 붙여 잇습니다.
    #[test]
    fn a_past_failure_is_carried_marked_when_the_log_is_unread() {
        let previous = failed_before();
        let fresh = local(
            day(2),
            vec![with_log(
                read("demo-mini", day(2), vec![]),
                Some(ulog(UpdateLogState::Unread, day(2), &[])),
            )],
            vec![],
        );
        let (_, findings) = merge_devices(Some(&previous), &fresh, None);
        let kept =
            finding_named(&findings, MINI_FAILED).unwrap_or_else(|| panic!("{:?}", ids(&findings)));
        assert_eq!(kept.evidence, [NOTE]);
    }

    // 지난 실패 뒤에, 기록 칸은 읽지 못하고(Unread) 봇이 한 일(day(1), 표시 mark)만 있는 day(3)의 점검을 합친 결과입니다.
    // logged는 지난 칸의 claude 기록의 때입니다.
    fn merged_with_bot(logged: DateTime<Utc>, mark: BotMark) -> Vec<Finding> {
        let mut previous = failed_before();
        previous.devices[0].update_log = Some(ulog(UpdateLogState::Read, logged, &["claude"]));
        let unread = with_log(
            read("demo-mini", day(3), vec![]),
            Some(ulog(UpdateLogState::Unread, day(3), &[])),
        );
        let fresh = local(day(3), vec![with_bot(unread, mark)], vec![]);
        merge_devices(Some(&previous), &fresh, None).1
    }

    // 기록 칸을 읽지 못해도 마지막으로 올려 본 것이 봇의 것이고 확인됐으면 지난 실패 결과를 잇지 않습니다.
    #[test]
    fn a_confirmed_bot_record_ends_the_past_failure_when_the_log_is_unread() {
        // 이어 온 기록이 더 이르거나 같은 때(같은 때면 봇의 것)
        for logged in [day(1) - chrono::Duration::hours(1), day(1)] {
            let findings = merged_with_bot(logged, BotMark::Confirmed);
            assert!(
                finding_named(&findings, MINI_FAILED).is_none(),
                "{logged}: {:?}",
                ids(&findings)
            );
        }
    }

    // 확인된 봇의 것보다 이어 온 기록이 더 늦으면 지난 실패 결과를 표시를 붙여 잇습니다.
    #[test]
    fn a_later_carried_record_keeps_the_past_failure_despite_a_confirmed_bot_record() {
        let findings = merged_with_bot(day(2), BotMark::Confirmed);
        let kept =
            finding_named(&findings, MINI_FAILED).unwrap_or_else(|| panic!("{:?}", ids(&findings)));
        assert_eq!(kept.evidence, [NOTE]);
    }

    // 봇의 것이 마지막이어도 확인되지 않았으면 지난 실패 결과를 표시를 붙여 잇습니다.
    #[test]
    fn an_unconfirmed_bot_record_keeps_the_past_failure_when_the_log_is_unread() {
        for mark in [BotMark::Pending, BotMark::Skipped, BotMark::Unknown] {
            let findings = merged_with_bot(day(1) - chrono::Duration::hours(1), mark);
            let kept = finding_named(&findings, MINI_FAILED)
                .unwrap_or_else(|| panic!("{mark:?}: {:?}", ids(&findings)));
            assert_eq!(kept.evidence, [NOTE], "{mark:?}");
        }
    }

    // 이번 칸이 읽음·없음·모르는 낱말이면 이번 판정이 대신하므로, 이번 점검이 내지 않은 실패 결과는 사라집니다.
    #[test]
    fn a_past_failure_is_gone_when_the_log_is_read_and_this_check_made_none() {
        let previous = failed_before();
        for state in [
            UpdateLogState::Read,
            UpdateLogState::Absent,
            UpdateLogState::Unknown,
        ] {
            let fresh = local(
                day(2),
                vec![with_log(
                    read("demo-mini", day(2), vec![]),
                    Some(ulog(state, day(2), &[])),
                )],
                vec![],
            );
            let (_, findings) = merge_devices(Some(&previous), &fresh, None);
            assert!(
                finding_named(&findings, MINI_FAILED).is_none(),
                "{state:?}: {:?}",
                ids(&findings)
            );
        }
    }

    // 이번 칸이 읽지 못함이어도 이번 결과에 같은 이름이 있으면 이번 것 하나뿐입니다.
    #[test]
    fn a_fresh_failure_replaces_the_past_one() {
        let previous = failed_before();
        let fresh = local(
            day(2),
            vec![with_log(
                read("demo-mini", day(2), vec![]),
                Some(ulog(UpdateLogState::Unread, day(2), &[])),
            )],
            vec![result("update-failed", "demo-mini", "claude", day(2))],
        );
        let (_, findings) = merge_devices(Some(&previous), &fresh, None);
        let same: Vec<&Finding> = findings.iter().filter(|f| f.id == MINI_FAILED).collect();
        assert_eq!(same.len(), 1, "{:?}", ids(&findings));
        assert_eq!(same[0].first_seen, day(2));
        assert!(!same[0].evidence.iter().any(|e| e == NOTE), "{:?}", same[0]);
    }

    // 닿지 못한 장비는 지금의 규칙대로 지난 결과를 모두 표시해 잇습니다.
    #[test]
    fn an_unreachable_device_marks_its_past_failure() {
        let previous = failed_before();
        let fresh = local(
            day(2),
            vec![DeviceSection::not_read(
                "demo-mini",
                day(2),
                DeviceState::Unreachable,
                DeviceReason::Timeout,
            )],
            vec![],
        );
        let (_, findings) = merge_devices(Some(&previous), &fresh, None);
        let kept =
            finding_named(&findings, MINI_FAILED).unwrap_or_else(|| panic!("{:?}", ids(&findings)));
        assert_eq!(kept.evidence, [NOTE]);
    }

    // 기록을 묻지 않는 장비(결정 25)의 지난 실패 결과는 이번에 읽음·닿지 못함·읽으려 하지 않음의 어느 갈래에서도 사라집니다.
    // 그 장비의 다른 프로그램 결과와, 옆의 보통 장비(이름이 demo-twin으로 시작하는 demo-twin2)의 실패 결과는 남습니다.
    #[test]
    fn the_failures_of_a_device_that_is_not_asked_are_dropped_on_every_path() {
        let twin_failed = "program.update-failed:demo-twin/claude";
        let twin_outdated = "program.outdated:demo-twin/claude";
        let twin2_failed = "program.update-failed:demo-twin2/claude";
        let previous = local(
            day(1),
            vec![
                read("demo-twin", day(1), vec![]),
                read("demo-twin2", day(1), vec![]),
            ],
            vec![
                result("update-failed", "demo-twin", "claude", day(1)),
                result("outdated", "demo-twin", "claude", day(1)),
                result("update-failed", "demo-twin2", "claude", day(1)),
            ],
        );
        let keep = [
            KeptDevice {
                uplog: false,
                ..kept("demo-twin", &["claude"])
            },
            kept("demo-twin2", &["claude"]),
        ];
        let unreachable = || {
            local(
                day(2),
                vec![DeviceSection::not_read(
                    "demo-twin",
                    day(2),
                    DeviceState::Unreachable,
                    DeviceReason::Timeout,
                )],
                vec![],
            )
        };
        let fresh = [
            (
                "읽음",
                local(day(2), vec![read("demo-twin", day(2), vec![])], vec![]),
            ),
            ("닿지 못함", unreachable()),
            ("구역 없음", local(day(2), vec![], vec![])),
        ];
        for (why, fresh) in &fresh {
            let (_, findings) = merge_devices(Some(&previous), fresh, Some(&keep));
            let found = ids(&findings);
            assert!(
                !found.iter().any(|id| id == twin_failed),
                "{why}: {found:?}"
            );
            assert!(
                found.iter().any(|id| id == twin2_failed),
                "{why}: {found:?}"
            );
            if *why != "읽음" {
                assert!(
                    found.iter().any(|id| id == twin_outdated),
                    "{why}: {found:?}"
                );
            }
        }
        let left = keep_devices(previous.clone(), &keep);
        assert_eq!(ids(&left.findings), [twin_outdated, twin2_failed]);
        // 견줌: 목록의 demo-twin이 기록을 묻는 장비(uplog: true)이면 닿지 못함에서 실패 결과가 표시를 붙여 남습니다.
        let plain = [
            kept("demo-twin", &["claude"]),
            kept("demo-twin2", &["claude"]),
        ];
        let (_, findings) = merge_devices(Some(&previous), &unreachable(), Some(&plain));
        let carried =
            finding_named(&findings, twin_failed).unwrap_or_else(|| panic!("{:?}", ids(&findings)));
        assert_eq!(carried.evidence, [NOTE]);
    }

    // 지우는 규칙을 대지 않으면(keep이 None) 이번 보고서의 프로그램 결과는 하나도 빠지지 않습니다.
    // 구역이 없는 장비(demo-box)의 결과와 host가 없는 결과도 그대로 나오고, 구역이 있는 장비의 결과는 한 번만 나옵니다.
    #[test]
    fn without_a_keep_list_a_program_result_of_an_unlisted_host_stays() {
        let hostless = Finding {
            host: None,
            ..result("outdated", "demo-none", "rustc", day(2))
        };
        let fresh = local(
            day(2),
            vec![read(
                "demo-mac",
                day(2),
                vec![read_row("node", "22.1.0", "24.0.0", day(2))],
            )],
            vec![
                result("outdated", "demo-mac", "node", day(2)),
                result("eol", "demo-box", "node", day(2)),
                hostless,
            ],
        );
        let before = node_before();
        for previous in [Some(&before), None] {
            let (devices, findings) = merge_devices(previous, &fresh, None);
            assert_eq!(names(&devices), ["demo-mac"]);
            assert_eq!(
                ids(&findings),
                [
                    "program.eol:demo-box/node",
                    "program.outdated:demo-mac/node",
                    "program.outdated:demo-none/rustc"
                ]
            );
            // 결과는 이번 보고서의 것 그대로입니다. (표시를 붙이거나 고치지 않습니다)
            for finding in &fresh.findings {
                assert!(findings.contains(finding), "{}", finding.id);
            }
        }
        // 같은 보고서에 지우는 규칙을 대면 목록의 장비와 그 프로그램 항목의 결과만 남습니다.
        let keep = config().device_keep_list(Scope::Company);
        let (_, findings) = merge_devices(None, &fresh, Some(&keep));
        assert_eq!(ids(&findings), ["program.outdated:demo-mac/node"]);
    }
}
