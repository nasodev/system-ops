// 회사 프로젝트의 넘길 것 목록(system-ops agent handoffs)입니다. 회사 보고서만 읽고, 부를 때마다 만들고 저장하지 않습니다.
// 찍는 문자열은 rows의 규칙을 지난 값, 설정의 이름을 풀어 쓴 값(Name), 코드에 박힌 낱말뿐이고, 때는 초까지의 UTC(JSON)나
// 넘겨받은 시간대의 시각(글 꼴)입니다. 줄(Row)은 {:?}로 찍지 않습니다(차례의 끝 가름에 쓰는 결과 id는 규칙을 지나지 않은 글입니다).
// 개인 프로젝트의 것은 어느 칸에도 싣지 않습니다.

use std::fmt::Display;
use std::io::Write;

use chrono::{DateTime, TimeZone, Utc};
use serde::Serialize;

use crate::accept;
use crate::agent::fixes::{self, NoteOut, WithheldOut};
use crate::agent::list;
use crate::agent::model::Name;
use crate::agent::rows::{self, ListNote, Row};
use crate::config::Config;
use crate::model::Scope;
use crate::report::ReportFile;

// 글 꼴의 첫 줄입니다. 설정이나 보고서를 읽지 못한 때에도 찍습니다.
pub const FIRST_LINE: &str = "회사 프로젝트의 목록입니다. 회사 장비 밖으로 내보내지 않습니다.";

// 만든 목록입니다. 줄은 차례대로 세워 200줄에서 자른 것입니다. 줄(Row)을 담으므로 Debug는 시험 빌드에만 둡니다.
#[derive(PartialEq)]
#[cfg_attr(test, derive(Debug))]
pub struct Handoffs {
    pub made_at: DateTime<Utc>,
    pub report_at: Option<DateTime<Utc>>,
    pub rows: Vec<(Row, Name)>, // 줄과 그 프로젝트의 넘길 곳 이름
    pub notes: Vec<ListNote>,
    pub no_handoff: u32,
    pub accepted: u32,
    pub cut: u32,
}

fn to_u32(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

// 목록을 만듭니다. 읽기만 합니다(설정 파일과 회사 보고서. 개인 보고서는 열지 않습니다). 네트워크와 ssh를 쓰지 않습니다.
pub fn build(env: &fixes::Env) -> Handoffs {
    let mut list = Handoffs {
        made_at: env.now,
        report_at: None,
        rows: Vec::new(),
        notes: Vec::new(),
        no_handoff: 0,
        accepted: 0,
        cut: 0,
    };
    let (cfg, report) = match fixes::opened(env, ReportFile::Local) {
        Ok(opened) => opened,
        Err(word) => {
            list.notes.push(ListNote {
                word,
                project: None,
            });
            return list;
        }
    };
    list.report_at = Some(report.generated_at);
    if rows::lookup_failed(&report.lookups, report.generated_at) {
        list.notes.push(ListNote {
            word: rows::ListWord::Lookup,
            project: None,
        });
    }
    let mut gathered: Vec<(Row, Name)> = Vec::new();
    for project in cfg.projects.iter().filter(|p| p.scope == Scope::Company) {
        let got = rows::gather(&report, &project.name, &|id| {
            accept::accepts(&cfg.accepted, id, env.today)
        });
        // 넘길 곳이 없는 프로젝트는 수용이 가리지 않은 취약점 결과가 있을 때만 세고, 줄·쪽지·수용의 수는 싣지 않습니다.
        let Some(handoff) = &project.handoff else {
            if !got.rows.is_empty() || got.recheck {
                list.no_handoff = list.no_handoff.saturating_add(1);
            }
            continue;
        };
        let to = Name::of(handoff);
        for (finding, fix) in &got.rows {
            match rows::company_row(&project.name, finding, fix) {
                Some(row) => gathered.push((row, to.clone())),
                None => list.cut = list.cut.saturating_add(1), // 패키지 이름이 규칙에 걸렸습니다.
            }
        }
        list.notes
            .extend(fixes::project_notes(&Name::of(&project.name), &got));
        list.accepted = list.accepted.saturating_add(got.accepted);
    }
    gathered.sort_by(|a, b| rows::order(&a.0, &b.0));
    list.cut = list
        .cut
        .saturating_add(to_u32(gathered.len().saturating_sub(rows::MAX_ROWS)));
    gathered.truncate(rows::MAX_ROWS);
    list.rows = gathered;
    fixes::sort_notes(&mut list.notes);
    list
}

// JSON 한 줄의 꼴입니다. 칸의 차례가 키의 차례입니다(설계 7.7).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LineOut<'a> {
    schema: u32,
    made_at: String,
    report_at: Option<String>,
    scope: &'static str,
    handoffs: Vec<RowOut<'a>>,
    notes: Vec<NoteOut<'a>>,
    skipped: SkippedOut,
    withheld: WithheldOut,
    cut: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SkippedOut {
    no_handoff: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RowOut<'a> {
    key: &'a str,
    project: &'a str,
    handoff: &'a str,
    ecosystem: &'static str,
    package: &'a str,
    version: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    fixed: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<&'static str>,
    severity: &'static str,
    partial: bool,
    malicious: bool,
    ids: &'a [String],
    more_ids: u32,
    source: &'a str,
}

fn row_out<'a>(row: &'a Row, handoff: &'a Name) -> RowOut<'a> {
    RowOut {
        key: &row.key,
        project: row.project.as_str(),
        handoff: handoff.as_str(),
        ecosystem: row.ecosystem,
        package: &row.package,
        version: &row.version,
        fixed: row.fixed.as_deref(),
        size: row.size,
        severity: list::severity_word(row.severity),
        partial: row.partial,
        malicious: row.malicious,
        ids: &row.ids,
        more_ids: row.more_ids,
        source: &row.source,
    }
}

// JSON 한 줄(줄바꿈 없음)입니다.
pub fn json_line(list: &Handoffs) -> String {
    let out = LineOut {
        schema: rows::SCHEMA,
        made_at: list::utc(list.made_at),
        report_at: list.report_at.map(list::utc),
        scope: "company",
        handoffs: list.rows.iter().map(|(row, to)| row_out(row, to)).collect(),
        notes: fixes::notes_out(&list.notes),
        skipped: SkippedOut {
            no_handoff: list.no_handoff,
        },
        withheld: WithheldOut {
            accepted: list.accepted,
        },
        cut: list.cut,
    };
    // 칸은 글, 수, 참거짓뿐이라 풀어 쓰기가 실패하지 않습니다.
    serde_json::to_string(&out).expect("목록의 JSON을 짓지 못했습니다")
}

// 사람이 읽는 글 꼴입니다. 줄을 `\n`으로 잇고 끝에 줄바꿈을 두지 않습니다. 첫 줄은 늘 FIRST_LINE입니다.
pub fn text<Tz: TimeZone>(list: &Handoffs, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    let mut lines = vec![
        FIRST_LINE.to_string(),
        format!("만든 때: {}", list::stamp(list.made_at, tz)),
        format!(
            "회사 보고서를 만든 때: {}",
            match list.report_at {
                Some(at) => list::stamp(at, tz),
                None => "없음".to_string(),
            }
        ),
        format!("넘길 것 {}개", list.rows.len()),
    ];
    for (row, to) in &list.rows {
        // 빈칸 둘 뒤에 빈 글이 아닌 토막만 빈칸 하나로 잇습니다.
        let parts = [
            format!("[{}]", list::severity_word(row.severity)),
            row.project.as_str().to_string(),
            to.as_str().to_string(),
            row.ecosystem.to_string(),
            row.package.clone(),
            row.version.clone(),
            row.fixed
                .as_deref()
                .map(|fixed| format!("→ {fixed}"))
                .unwrap_or_default(),
            row.size.map(|size| format!("({size})")).unwrap_or_default(),
            if row.partial { "일부만" } else { "" }.to_string(),
            if row.malicious { "악성" } else { "" }.to_string(),
            format!("번호 {}개", fixes::id_count(row)),
        ];
        let parts: Vec<&str> = parts
            .iter()
            .map(String::as_str)
            .filter(|part| !part.is_empty())
            .collect();
        lines.push(format!("  {}", parts.join(" ")));
    }
    lines.extend(fixes::note_lines(&list.notes));
    lines.push(format!(
        "싣지 않은 것: 넘길 곳 없는 프로젝트 {}, 수용 {}, 잘림 {}",
        list.no_handoff, list.accepted, list.cut
    ));
    lines.join("\n")
}

// 찍고 0을 돌려줍니다. 표준 오류에는 찍지 않습니다. 설정의 안내와 읽지 못한 까닭은 어디에도 찍지 않습니다.
pub fn run(json: bool) -> i32 {
    let data_dir = crate::paths::data_dir();
    let cfg_path = crate::paths::config_file();
    let now = Utc::now();
    let today = fixes::today_at(now, &chrono::Local);
    let load = || Config::load_telling(&cfg_path);
    let env = fixes::Env {
        data_dir: &data_dir,
        config_file: &cfg_path,
        now,
        today,
        load: &load,
    };
    let list = build(&env);
    let out = if json {
        json_line(&list)
    } else {
        text(&list, &chrono::Local)
    };
    let _ = writeln!(std::io::stdout(), "{out}");
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::fixes::tests::{HEAD, MADE, Rig, project};
    use crate::agent::model::Name;
    use crate::agent::rows::tests::{REPORT_AT, SENTENCE, at, fix, other, report, vuln};
    use crate::agent::rows::{ListNote, ListWord, company_row};
    use crate::model::{Finding, Fix, FixSize, SCHEMA_VERSION, Scope, Severity};
    use crate::net::{LookupStatus, OFFLINE_ERROR};
    use crate::report::{Report, ReportFile, SkipReason};

    const TODAY: &str = "2026-12-21";
    // 넘길 곳 demo-service와, 그곳으로 넘기는 회사 프로젝트 demo-api의 설정입니다. tail은 설정 끝에 붙는 표입니다.
    fn api_config(tail: &str) -> String {
        format!(
            "{HEAD}\n[[handoffs]]\nname = \"demo-service\"\n{}{tail}",
            project(
                "demo-api",
                "company",
                "demo-corp",
                "handoff = \"demo-service\"\n"
            )
        )
    }
    fn built(rig: &Rig) -> Handoffs {
        rig.on(TODAY, build)
    }
    // 그 설정과, demo-api의 줄과 findings를 담아 저장한 회사 보고서입니다.
    fn one(tail: &str, findings: Vec<Finding>) -> (Rig, Handoffs) {
        let rig = Rig::new(&api_config(tail));
        rig.save(&report(ReportFile::Local, &["demo-api"], findings));
        let list = built(&rig);
        (rig, list)
    }
    fn v(package: &str, version: &str, fixed: Option<&str>) -> Finding {
        vuln(
            Scope::Company,
            "demo-api",
            Severity::High,
            fix(package, version, fixed),
        )
    }
    fn note(word: ListWord, project: Option<&str>) -> ListNote {
        ListNote {
            word,
            project: project.map(Name::of),
        }
    }
    fn empty(word: ListWord) -> Handoffs {
        Handoffs {
            made_at: at(MADE),
            report_at: None,
            rows: vec![],
            notes: vec![note(word, None)],
            no_handoff: 0,
            accepted: 0,
            cut: 0,
        }
    }
    const ODD: &str = "1.0.0-canary.experimental.nightly";
    // 글자로 못 박는 본보기입니다: 악성이고 고칠 버전이 없는 줄 하나, 고칠 버전과 크기가 있고 일부만 고치며 번호가 넘친 줄 하나, 쪽지의 두 꼴.
    fn sample() -> Handoffs {
        let row = |severity: Severity, fix: Fix| {
            company_row(
                "demo-api",
                &vuln(Scope::Company, "demo-api", severity, fix.clone()),
                &fix,
            )
            .unwrap()
        };
        let evil = row(
            Severity::Urgent,
            Fix {
                malicious: true,
                ids: vec!["MAL-2026-0001".into()],
                ..fix("demo-evil", "1.0.0", None)
            },
        );
        let lodash = row(
            Severity::High,
            Fix {
                size: Some(FixSize::Patch),
                partial: true,
                more_ids: 1,
                ..fix("lodash", "4.17.20", Some("4.17.21"))
            },
        );
        let to = Name::of("demo-service");
        Handoffs {
            made_at: at("2026-12-21T07:03:10.400Z"),
            report_at: Some(at(REPORT_AT)),
            rows: vec![(evil, to.clone()), (lodash, to)],
            notes: vec![
                note(ListWord::Lookup, None),
                note(ListWord::Recheck, Some("demo-api")),
            ],
            no_handoff: 1,
            accepted: 2,
            cut: 3,
        }
    }

    #[test]
    fn a_company_project_without_a_handoff_is_skipped_and_counted() {
        // 넘길 곳을 적지 않은 회사 프로젝트 다섯: 취약점 결과가 있는 것, 옛 꼴만 있는 것, 취약점 결과가 없는 것, 모두 수용한 것,
        // 보고서에 줄이 없는 것(demo-e. 쪽지 not-checked도 받지 않는다).
        let names = ["demo-a", "demo-b", "demo-c", "demo-d"];
        let rig = Rig::new(&format!(
            "{HEAD}{}\n[[accepted]]\nid = \"vuln.package:demo-d/npm/lodash\"\nreason = \"demo\"\n",
            ["demo-a", "demo-b", "demo-c", "demo-d", "demo-e"]
                .map(|name| project(name, "company", "demo-corp", ""))
                .concat()
        ));
        let c = Scope::Company;
        rig.save(&report(
            ReportFile::Local,
            &names,
            vec![
                vuln(
                    c,
                    "demo-a",
                    Severity::High,
                    fix("lodash", "4.17.20", Some("4.17.21")),
                ),
                other(c, "demo-a", "vuln.unverifiable:demo-a", Severity::Low),
                other(
                    c,
                    "demo-b",
                    "vuln.package:demo-b/npm/lodash@4.17.20",
                    Severity::High,
                ),
                other(c, "demo-c", "runtime.eol:demo-c/node", Severity::High),
                vuln(
                    c,
                    "demo-d",
                    Severity::High,
                    fix("lodash", "4.17.20", Some("4.17.21")),
                ),
            ],
        ));
        let list = built(&rig);
        assert_eq!(
            (
                list.rows.len(),
                list.notes.len(),
                list.no_handoff,
                list.accepted,
                list.cut
            ),
            (0, 0, 2, 0, 0)
        ); // 줄, 쪽지, 수용의 수는 싣지 않는다.
        assert!(
            !list
                .notes
                .contains(&note(ListWord::NotChecked, Some("demo-e")))
        );
        let line = json_line(&list);
        assert!(line.ends_with(r#""handoffs":[],"notes":[],"skipped":{"noHandoff":2},"withheld":{"accepted":0},"cut":0}"#) && !line.contains("demo-a"), "{line}");
    }

    #[test]
    fn nothing_of_a_personal_project_appears() {
        let rig = Rig::new(&format!(
            "{}{}",
            api_config(""),
            project("demo-blog", "personal", "demo", "")
        ));
        let theirs = || {
            vec![
                vuln(
                    Scope::Personal,
                    "demo-blog",
                    Severity::Urgent,
                    fix("demo-own-pkg", "1.0.0", Some("1.0.1")),
                ),
                other(
                    Scope::Personal,
                    "demo-blog",
                    "vuln.unverifiable:demo-blog",
                    Severity::Low,
                ),
            ]
        };
        rig.save(&report(ReportFile::Personal, &["demo-blog"], theirs()));
        rig.save(&report(ReportFile::Local, &["demo-api"], theirs())); // 회사 보고서에 손으로 끼워 넣어도 나오지 않는다.
        let list = built(&rig);
        assert_eq!(
            (
                list.rows.len(),
                list.notes.len(),
                list.no_handoff,
                list.accepted,
                list.cut
            ),
            (0, 0, 0, 0, 0)
        );
        for out in [json_line(&list), text(&list, &chrono::Utc)] {
            assert!(
                !out.contains("demo-blog") && !out.contains("demo-own-pkg"),
                "{out}"
            );
        }
    }

    #[test]
    fn a_project_that_was_not_checked_gets_not_checked() {
        let rig = Rig::new(&format!(
            "{}{}",
            api_config(""),
            project(
                "demo-web",
                "company",
                "demo-corp",
                "handoff = \"demo-service\"\n"
            )
        ));
        let mut saved = report(ReportFile::Local, &["demo-web"], vec![]); // demo-api는 줄이 없고 demo-web은 점검하지 못했다.
        saved.projects[0].skipped = Some(SkipReason::Unreadable);
        rig.save(&saved);
        assert_eq!(
            built(&rig).notes,
            [
                note(ListWord::NotChecked, Some("demo-api")),
                note(ListWord::NotChecked, Some("demo-web"))
            ]
        );
    }

    #[test]
    fn a_missing_report_gives_the_report_note() {
        let (none, old, broken) = (
            Rig::new(&api_config("")),
            Rig::new(&api_config("")),
            Rig::new(&api_config("")),
        );
        none.save(&report(ReportFile::Personal, &[], vec![])); // 개인 보고서만 있다(열지 않는다).
        old.save(&Report {
            schema_version: SCHEMA_VERSION - 1,
            ..report(
                ReportFile::Local,
                &["demo-api"],
                vec![v("lodash", "4.17.20", None)],
            )
        });
        broken.raw(ReportFile::Local, "{");
        for rig in [&none, &old, &broken] {
            let list = built(rig);
            assert_eq!(list, empty(ListWord::Report)); // 프로젝트마다의 쪽지는 싣지 않는다(나37).
            assert!(json_line(&list).starts_with(r#"{"schema":1,"madeAt":"2026-12-21T07:03:10Z","reportAt":null,"scope":"company","handoffs":[],"notes":[{"word":"report"}],"#));
        }
    }

    #[test]
    fn rows_are_cut_at_200_and_cut_adds_the_odd_names() {
        let mut findings: Vec<Finding> = (0..200)
            .map(|i| v(&format!("pkg-{i:03}"), "1.0.0", Some("1.0.1")))
            .collect();
        findings.push(vuln(
            Scope::Company,
            "demo-api",
            Severity::Low,
            fix("low-000", "1.0.0", None),
        ));
        findings.extend([v(SENTENCE, "1.0.0", None), v("lo dash", "1.0.0", None)]); // 이름이 걸린 둘
        findings.reverse();
        let (_rig, list) = one("", findings);
        assert_eq!((list.rows.len(), list.cut), (200, 3));
        assert_eq!(
            (
                list.rows[0].0.package.as_str(),
                list.rows[199].0.package.as_str()
            ),
            ("pkg-000", "pkg-199")
        ); // 등급, 프로젝트, 패키지의 차례
        assert!(!json_line(&list).contains("low-000") && !json_line(&list).contains("approve"));
    }

    #[test]
    fn no_fix_and_malicious_packages_are_rows() {
        let bad = Fix {
            malicious: true,
            ids: vec!["MAL-2026-0001".into()],
            ..fix("demo-evil", "1.0.0", None)
        };
        let (_rig, list) = one(
            "",
            vec![
                v("lodash", "4.17.20", None),
                vuln(Scope::Company, "demo-api", Severity::Urgent, bad),
            ],
        );
        let line = json_line(&list);
        assert_eq!(list.rows.len(), 2);
        assert!(line.contains(r#""package":"demo-evil","version":"1.0.0","severity":"urgent","partial":false,"malicious":true,"#), "{line}");
        assert!(line.contains(r#""package":"lodash","version":"4.17.20","severity":"high","partial":false,"malicious":false,"#), "{line}");
    } // fixed와 size 키가 없다.

    #[test]
    fn an_odd_version_blanks_the_field_and_keeps_the_row() {
        let (_rig, list) = one(
            "",
            vec![v("aaa", ODD, Some("1.0.1")), v("bbb", "1.0.0", Some(ODD))],
        );
        let line = json_line(&list);
        assert_eq!((list.rows.len(), list.cut), (2, 0));
        assert!(
            line.contains(r#""package":"aaa","version":"","fixed":"1.0.1","severity""#)
                && line.contains(r#""package":"bbb","version":"1.0.0","severity""#),
            "{line}"
        );
    }

    #[test]
    fn the_same_package_in_two_versions_is_two_rows_with_one_key() {
        let (_rig, list) = one(
            "",
            vec![
                v("lodash", "4.17.20", Some("4.17.21")),
                v("lodash", "3.10.0", Some("4.17.21")),
            ],
        );
        let seen: Vec<(&str, &str, &str)> = list
            .rows
            .iter()
            .map(|(row, to)| (row.key.as_str(), row.version.as_str(), to.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("handoff:demo-api/npm/lodash", "3.10.0", "demo-service"),
                ("handoff:demo-api/npm/lodash", "4.17.20", "demo-service")
            ]
        );
    }

    #[test]
    fn an_old_finding_without_fix_gives_recheck() {
        let (_rig, list) = one(
            "",
            vec![other(
                Scope::Company,
                "demo-api",
                "vuln.package:demo-api/npm/lodash@4.17.20",
                Severity::High,
            )],
        );
        assert_eq!(
            (list.rows.len(), list.notes, list.no_handoff, list.cut),
            (0, vec![note(ListWord::Recheck, Some("demo-api"))], 0, 0)
        );
    }

    #[test]
    fn an_unverifiable_result_becomes_a_note() {
        let (_rig, list) = one(
            "",
            vec![
                other(
                    Scope::Company,
                    "demo-api",
                    "vuln.unverifiable:demo-api",
                    Severity::Low,
                ),
                other(
                    Scope::Company,
                    "demo-api",
                    "runtime.eol:demo-api/node",
                    Severity::High,
                ),
            ],
        );
        assert_eq!(
            (list.rows.len(), list.notes),
            (0, vec![note(ListWord::Unverifiable, Some("demo-api"))])
        );
    } // 그 밖의 결과는 세지도 싣지도 않는다.

    #[test]
    fn a_config_that_fails_the_check_gives_the_config_note_only() {
        let unregistered = format!(
            "{HEAD}{}",
            project(
                "demo-api",
                "company",
                "demo-corp",
                "handoff = \"demo-service\"\n"
            )
        ); // [[handoffs]]에 없는 이름
        for config in [unregistered, "[[projects\n".to_string()] {
            let rig = Rig::new(&config);
            rig.save(&report(
                ReportFile::Local,
                &["demo-api"],
                vec![v("lodash", "4.17.20", Some("4.17.21"))],
            ));
            let list = built(&rig);
            assert_eq!(list, empty(ListWord::Config), "{config}");
            assert!(
                !json_line(&list).contains("demo-service")
                    && text(&list, &chrono::Utc).starts_with(FIRST_LINE)
            );
        }
    }

    #[test]
    fn an_offline_check_gives_the_lookup_note() {
        let offline = || {
            vec![LookupStatus {
                source: "osv".into(),
                ok: false,
                error: Some(OFFLINE_ERROR.into()),
                at: at(REPORT_AT),
                cached: false,
            }]
        };
        let rig = Rig::new(&api_config(""));
        rig.save(&Report {
            lookups: offline(),
            ..report(ReportFile::Personal, &[], vec![])
        }); // 개인 보고서의 기록은 보지 않는다.
        rig.save(&report(
            ReportFile::Local,
            &["demo-api"],
            vec![v("lodash", "4.17.20", None)],
        ));
        assert!(built(&rig).notes.is_empty());
        rig.save(&Report {
            lookups: offline(),
            ..report(
                ReportFile::Local,
                &["demo-api"],
                vec![v("lodash", "4.17.20", None)],
            )
        });
        let list = built(&rig);
        assert_eq!(
            (list.notes, list.rows.len()),
            (vec![note(ListWord::Lookup, None)], 1)
        );
        let stale = vec![LookupStatus {
            source: "osv".into(),
            ok: true,
            error: None,
            at: at(REPORT_AT) - chrono::Duration::hours(25),
            cached: true,
        }]; // 캐시에 있던 오래된 답으로 채운 오프라인 점검(결정 18)
        rig.save(&Report {
            lookups: stale,
            ..report(
                ReportFile::Local,
                &["demo-api"],
                vec![v("lodash", "4.17.20", None)],
            )
        });
        assert_eq!(built(&rig).notes, vec![note(ListWord::Lookup, None)]);
    }

    #[test]
    fn an_accepted_result_is_left_out_and_counted() {
        let tail = "\n[[accepted]]\nid = \"vuln.package:demo-api/npm/lodash@4.17.20\"\nreason = \"demo\"\nuntil = 2026-12-31\n"; // 버전까지 적었다.
        let (rig, _) = one(
            tail,
            vec![
                v("lodash", "4.17.20", Some("4.17.21")),
                v("lodash", "3.10.0", Some("4.17.21")),
            ],
        );
        let count = |today: &str| {
            let list = rig.on(today, build);
            (list.rows.len(), list.accepted)
        };
        assert_eq!((count("2026-12-31"), count("2027-01-01")), ((1, 1), (2, 0)));
        // 날짜를 값으로 받는 시험은 두 목록의 run이 어느 날짜를 넘기는지 보지 못한다. 진짜 실행이 이 장비의 시간대로 today_at을 부르는 줄을 못 박는다(wake.rs의 정적 시험과 같은 꼴). today_at이 그 시간대의 날짜를 짓는 것은 fixes.rs의 값 시험이 본다.
        for own in [include_str!("fixes.rs"), include_str!("handoffs.rs")] {
            assert!(
                own.split("mod tests {")
                    .next()
                    .unwrap()
                    .lines()
                    .any(|line| line.contains("today_at(") && line.contains("&chrono::Local"))
            );
        }
    }

    #[test]
    fn results_the_config_no_longer_has_are_left_out() {
        // 점검 때는 회사 프로젝트 셋이었다. 그 뒤 demo-gone을 손으로 지우고 demo-moved를 개인으로 바꿨다.
        let rig = Rig::new(&format!(
            "{}{}",
            api_config(""),
            project("demo-moved", "personal", "demo", "")
        ));
        let f = |project: &str| {
            vuln(
                Scope::Company,
                project,
                Severity::High,
                fix("lodash", "4.17.20", Some("4.17.21")),
            )
        };
        rig.save(&report(
            ReportFile::Local,
            &["demo-api", "demo-gone", "demo-moved"],
            vec![f("demo-api"), f("demo-gone"), f("demo-moved")],
        ));
        let list = built(&rig);
        assert_eq!(
            list.rows
                .iter()
                .map(|(row, _)| row.project.as_str())
                .collect::<Vec<_>>(),
            ["demo-api"]
        );
        assert_eq!((list.notes.len(), list.no_handoff, list.cut), (0, 0, 0));
    }

    #[test]
    fn the_json_and_text_forms_are_as_planned() {
        assert_eq!(
            json_line(&sample()),
            r#"{"schema":1,"madeAt":"2026-12-21T07:03:10Z","reportAt":"2026-12-21T07:02:55Z","scope":"company","handoffs":[{"key":"handoff:demo-api/npm/demo-evil","project":"demo-api","handoff":"demo-service","ecosystem":"npm","package":"demo-evil","version":"1.0.0","severity":"urgent","partial":false,"malicious":true,"ids":["MAL-2026-0001"],"moreIds":0,"source":"package-lock.json"},{"key":"handoff:demo-api/npm/lodash","project":"demo-api","handoff":"demo-service","ecosystem":"npm","package":"lodash","version":"4.17.20","fixed":"4.17.21","size":"patch","severity":"high","partial":true,"malicious":false,"ids":["GHSA-aaaa"],"moreIds":1,"source":"package-lock.json"}],"notes":[{"word":"lookup"},{"word":"recheck","project":"demo-api"}],"skipped":{"noHandoff":1},"withheld":{"accepted":2},"cut":3}"#
        );
        assert_eq!(
            FIRST_LINE,
            "회사 프로젝트의 목록입니다. 회사 장비 밖으로 내보내지 않습니다."
        );
        let want = [
            FIRST_LINE,
            "만든 때: 12월 21일 16:03",
            "회사 보고서를 만든 때: 12월 21일 16:02",
            "넘길 것 2개",
            "  [urgent] demo-api demo-service npm demo-evil 1.0.0 악성 번호 1개",
            "  [high] demo-api demo-service npm lodash 4.17.20 → 4.17.21 (patch) 일부만 번호 2개",
            "쪽지 2개",
            "  lookup",
            "  recheck demo-api",
            "싣지 않은 것: 넘길 곳 없는 프로젝트 1, 수용 2, 잘림 3",
        ];
        assert_eq!(
            text(&sample(), &chrono::FixedOffset::east_opt(9 * 3600).unwrap()),
            want.join("\n")
        );
        let bare = [
            FIRST_LINE,
            "만든 때: 12월 21일 07:03",
            "회사 보고서를 만든 때: 없음",
            "넘길 것 0개",
            "쪽지 1개",
            "  report",
            "싣지 않은 것: 넘길 곳 없는 프로젝트 0, 수용 0, 잘림 0",
        ];
        assert_eq!(
            text(&empty(ListWord::Report), &chrono::Utc),
            bare.join("\n")
        );
    }
}
