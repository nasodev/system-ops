// 개인 프로젝트의 고칠 것 목록(system-ops agent fixes)입니다. 검사를 지난 설정과 보이는 개인 보고서로 부를 때마다 만들고 저장하지 않습니다.
// 찍는 문자열은 rows의 규칙을 지난 값, 설정의 이름을 풀어 쓴 값(Name), 코드에 박힌 낱말뿐이고, 때는 초까지의 UTC(JSON)나
// 넘겨받은 시간대의 시각(글 꼴)입니다. 줄(Row)은 {:?}로 찍지 않습니다(차례의 끝 가름에 쓰는 결과 id는 규칙을 지나지 않은 글입니다).

use std::fmt::Display;
use std::io::Write;
use std::path::Path;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use serde::Serialize;

use crate::accept;
use crate::agent::list;
use crate::agent::model::Name;
use crate::agent::rows::{self, ListNote, ListWord, ManualWord, PersonalRow, Row};
use crate::config::{Config, Loaded};
use crate::model::{Menu, Scope};
use crate::report::{Report, ReportFile, project_of};
use crate::visible;

// 목록을 만드는 데 넘겨받는 것입니다. 시험은 때와 날짜와 설정 읽기를 값으로 넘깁니다.
pub struct Env<'a> {
    pub data_dir: &'a Path,
    // 설정 파일의 경로입니다. 복사본의 상태 파일이 이 설정의 것인지 가리는 데 씁니다.
    pub config_file: &'a Path,
    pub now: DateTime<Utc>,
    pub today: NaiveDate, // 이 장비의 지역 날짜(수용의 기한)
    pub load: &'a dyn Fn() -> anyhow::Result<Loaded>,
}

// 만든 목록입니다. 줄은 차례대로 세워 200줄에서 자른 것입니다. 줄(Row)을 담으므로 Debug는 시험 빌드에만 둡니다.
#[derive(PartialEq)]
#[cfg_attr(test, derive(Debug))]
pub struct Fixes {
    pub made_at: DateTime<Utc>,
    pub report_at: Option<DateTime<Utc>>,
    pub fixes: Vec<(Row, &'static str)>, // 줄과 autoFix의 낱말
    pub manual: Vec<(Row, &'static str, ManualWord)>,
    pub notes: Vec<ListNote>,
    pub others: u32,
    pub accepted: u32,
    pub cut: u32,
}

// 검사를 지난 설정과 그 자리의 보이는 보고서입니다. 설정을 읽지 못하거나 검사에 걸리면 Config(오류의 글은 버립니다),
// 보이는 보고서가 없거나 읽지 못하면 Report입니다. 파일을 쓰지 않습니다.
pub(crate) fn opened(env: &Env, at: ReportFile) -> Result<(Config, Report), ListWord> {
    let Ok(loaded) = (env.load)() else {
        return Err(ListWord::Config);
    };
    let cfg = loaded.cfg;
    match visible::read_visible(env.data_dir, env.config_file, at, &cfg) {
        Ok(Some(report)) => Ok((cfg, report)),
        Ok(None) | Err(_) => Err(ListWord::Report),
    }
}

// 프로젝트 하나의 쪽지입니다: not-checked, sync-failed, unverifiable, recheck의 차례로 참인 것마다 하나.
pub(crate) fn project_notes(project: &Name, got: &rows::Gathered) -> Vec<ListNote> {
    [
        (got.not_checked, ListWord::NotChecked),
        (got.sync_failed, ListWord::SyncFailed),
        (got.unverifiable, ListWord::Unverifiable),
        (got.recheck, ListWord::Recheck),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .map(|(_, word)| ListNote {
        word,
        project: Some(project.clone()),
    })
    .collect()
}

// 쪽지의 차례입니다(결정 16): 목록 전체의 것(project 없음)이 먼저이고, 그 뒤 프로젝트 이름, 그 안에서 낱말의 차례.
pub(crate) fn sort_notes(notes: &mut [ListNote]) {
    notes.sort_by(|a, b| {
        (a.project.as_ref().map(Name::as_str), a.word)
            .cmp(&(b.project.as_ref().map(Name::as_str), b.word))
    });
}

// 쪽지 한 줄의 JSON입니다: {"word":…} 또는 {"word":…,"project":…}.
#[derive(Serialize)]
pub(crate) struct NoteOut<'a> {
    word: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<&'a str>,
}

pub(crate) fn notes_out(notes: &[ListNote]) -> Vec<NoteOut<'_>> {
    notes
        .iter()
        .map(|note| NoteOut {
            word: note.word.as_str(),
            project: note.project.as_ref().map(Name::as_str),
        })
        .collect()
}

// 글 꼴의 쪽지 머리 줄과, 그 아래 쪽지마다 `  <낱말>`이나 `  <낱말> <프로젝트>`입니다.
pub(crate) fn note_lines(notes: &[ListNote]) -> Vec<String> {
    let mut lines = vec![format!("쪽지 {}개", notes.len())];
    for note in notes {
        lines.push(match &note.project {
            Some(project) => format!("  {} {}", note.word.as_str(), project.as_str()),
            None => format!("  {}", note.word.as_str()),
        });
    }
    lines
}

#[derive(Serialize)]
pub(crate) struct WithheldOut {
    pub(crate) accepted: u32,
}

fn to_u32(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

// 목록을 만듭니다. 읽기만 합니다(설정 파일과 개인 보고서). 네트워크와 ssh를 쓰지 않습니다.
pub fn build(env: &Env) -> Fixes {
    let mut list = Fixes {
        made_at: env.now,
        report_at: None,
        fixes: Vec::new(),
        manual: Vec::new(),
        notes: Vec::new(),
        others: 0,
        accepted: 0,
        cut: 0,
    };
    let (cfg, report) = match opened(env, ReportFile::Personal) {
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
            word: ListWord::Lookup,
            project: None,
        });
    }
    let blocked: Vec<&str> = cfg
        .blocked()
        .into_iter()
        .map(|(project, _)| project.name.as_str())
        .collect();
    // 담는 프로젝트의 이름과, 담는 프로젝트의 줄(줄, autoFix의 낱말, 손으로 볼 것이면 그 낱말)입니다.
    let mut taken: Vec<&str> = Vec::new();
    let mut gathered: Vec<(Row, &'static str, Option<ManualWord>)> = Vec::new();
    for project in &cfg.projects {
        // 낱말이 없는 값은 검사가 막습니다. 10단계가 값을 더할 때 낱말을 더합니다.
        let Some(word) = rows::auto_fix_word(cfg.auto_fix_of(project)) else {
            continue;
        };
        if project.scope != Scope::Personal
            || project.remote.is_none()
            || blocked.contains(&project.name.as_str())
        {
            continue;
        }
        taken.push(project.name.as_str());
        let got = rows::gather(&report, &project.name, &|id| {
            accept::accepts(&cfg.accepted, id, env.today)
        });
        for (finding, fix) in &got.rows {
            gathered.push(match rows::personal_row(&project.name, finding, fix) {
                PersonalRow::Fix(row) => (row, word, None),
                PersonalRow::Manual(row, manual) => (row, word, Some(manual)),
            });
        }
        list.notes
            .extend(project_notes(&Name::of(&project.name), &got));
        list.others = list.others.saturating_add(got.others);
        list.accepted = list.accepted.saturating_add(got.accepted);
    }
    // 담지 않는 프로젝트의 것과 프로젝트가 없는 것도 프로젝트 메뉴 결과면 센다(lookup.failed:는 빼고. 결정 19).
    let outside = report
        .findings
        .iter()
        .filter(|f| {
            f.menu == Menu::Project
                && !f.id.starts_with("lookup.failed:")
                && project_of(f).is_none_or(|name| !taken.contains(&name))
        })
        .count();
    list.others = list.others.saturating_add(to_u32(outside));
    // 두 갈래를 한 줄로 세워 앞의 200줄을 남긴 뒤 다시 둘로 나눈다(결정 20).
    gathered.sort_by(|a, b| rows::order(&a.0, &b.0));
    list.cut = to_u32(gathered.len().saturating_sub(rows::MAX_ROWS));
    gathered.truncate(rows::MAX_ROWS);
    for (row, word, manual) in gathered {
        match manual {
            None => list.fixes.push((row, word)),
            Some(manual) => list.manual.push((row, word, manual)),
        }
    }
    sort_notes(&mut list.notes);
    list
}

// JSON 한 줄의 꼴입니다. 칸의 차례가 키의 차례입니다(설계 7.6).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LineOut<'a> {
    schema: u32,
    made_at: String,
    report_at: Option<String>,
    fixes: Vec<RowOut<'a>>,
    manual: Vec<RowOut<'a>>,
    notes: Vec<NoteOut<'a>>,
    others: u32,
    withheld: WithheldOut,
    cut: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RowOut<'a> {
    key: &'a str,
    project: &'a str,
    ecosystem: &'static str,
    package: &'a str,
    version: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    fixed: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<&'static str>,
    severity: &'static str,
    partial: bool,
    ids: &'a [String],
    more_ids: u32,
    source: &'a str,
    auto_fix: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    word: Option<&'static str>,
}

fn row_out<'a>(row: &'a Row, auto_fix: &'static str, word: Option<ManualWord>) -> RowOut<'a> {
    RowOut {
        key: &row.key,
        project: row.project.as_str(),
        ecosystem: row.ecosystem,
        package: &row.package,
        version: &row.version,
        fixed: row.fixed.as_deref(),
        size: row.size,
        severity: list::severity_word(row.severity),
        partial: row.partial,
        ids: &row.ids,
        more_ids: row.more_ids,
        source: &row.source,
        auto_fix,
        word: word.map(ManualWord::as_str),
    }
}

// JSON 한 줄(줄바꿈 없음)입니다.
pub fn json_line(list: &Fixes) -> String {
    let out = LineOut {
        schema: rows::SCHEMA,
        made_at: list::utc(list.made_at),
        report_at: list.report_at.map(list::utc),
        fixes: list
            .fixes
            .iter()
            .map(|(row, auto_fix)| row_out(row, auto_fix, None))
            .collect(),
        manual: list
            .manual
            .iter()
            .map(|(row, auto_fix, word)| row_out(row, auto_fix, Some(*word)))
            .collect(),
        notes: notes_out(&list.notes),
        others: list.others,
        withheld: WithheldOut {
            accepted: list.accepted,
        },
        cut: list.cut,
    };
    // 칸은 글, 수, 참거짓뿐이라 풀어 쓰기가 실패하지 않습니다.
    serde_json::to_string(&out).expect("목록의 JSON을 짓지 못했습니다")
}

// 번호의 수입니다: 실은 ids와 moreIds의 합(넘치지 않게). 두 목록의 글 꼴이 함께 씁니다.
pub(crate) fn id_count(row: &Row) -> u64 {
    row.ids.len() as u64 + u64::from(row.more_ids)
}

// 줄 한 줄입니다. 빈칸 둘 뒤에 빈 글이 아닌 토막만 빈칸 하나로 잇습니다.
fn row_line(parts: &[String]) -> String {
    let parts: Vec<&str> = parts
        .iter()
        .map(String::as_str)
        .filter(|part| !part.is_empty())
        .collect();
    format!("  {}", parts.join(" "))
}

fn severity_part(row: &Row) -> String {
    format!("[{}]", list::severity_word(row.severity))
}

fn fixed_part(row: &Row) -> String {
    row.fixed
        .as_deref()
        .map(|fixed| format!("→ {fixed}"))
        .unwrap_or_default()
}

// 사람이 읽는 글 꼴입니다. 줄을 `\n`으로 잇고 끝에 줄바꿈을 두지 않습니다.
pub fn text<Tz: TimeZone>(list: &Fixes, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    let mut lines = vec![
        format!("만든 때: {}", list::stamp(list.made_at, tz)),
        format!(
            "개인 보고서를 만든 때: {}",
            match list.report_at {
                Some(at) => list::stamp(at, tz),
                None => "없음".to_string(),
            }
        ),
        format!("고칠 것 {}개", list.fixes.len()),
    ];
    for (row, auto_fix) in &list.fixes {
        lines.push(row_line(&[
            severity_part(row),
            row.project.as_str().to_string(),
            row.ecosystem.to_string(),
            row.package.clone(),
            row.version.clone(),
            fixed_part(row),
            row.size.map(|size| format!("({size})")).unwrap_or_default(),
            if row.partial { "일부만" } else { "" }.to_string(),
            format!("번호 {}개", id_count(row)),
            format!("auto_fix {auto_fix}"),
        ]));
    }
    lines.push(format!("손으로 볼 것 {}개", list.manual.len()));
    for (row, _, word) in &list.manual {
        lines.push(row_line(&[
            severity_part(row),
            word.as_str().to_string(),
            row.project.as_str().to_string(),
            row.ecosystem.to_string(),
            row.package.clone(),
            row.version.clone(),
            fixed_part(row),
            format!("번호 {}개", id_count(row)),
        ]));
    }
    lines.extend(note_lines(&list.notes));
    lines.push(format!(
        "싣지 않은 것: 그 밖의 결과 {}, 수용 {}, 잘림 {}",
        list.others, list.accepted, list.cut
    ));
    lines.join("\n")
}

// 넘겨받은 시간대에서 now의 날짜입니다. 두 목록의 run이 이 장비의 시간대를 넘겨 수용의 기한(지역 날짜)을 얻습니다.
pub(crate) fn today_at<Tz: TimeZone>(now: DateTime<Utc>, zone: &Tz) -> NaiveDate {
    now.with_timezone(zone).date_naive()
}

// 찍고 0을 돌려줍니다. 표준 오류에는 찍지 않습니다. 설정의 안내와 읽지 못한 까닭은 어디에도 찍지 않습니다.
pub fn run(json: bool) -> i32 {
    let data_dir = crate::paths::data_dir();
    let cfg_path = crate::paths::config_file();
    let now = Utc::now();
    let today = today_at(now, &chrono::Local);
    let load = || Config::load_telling(&cfg_path);
    let env = Env {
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
pub(crate) mod tests {
    use super::*;
    use crate::agent::rows::tests::{REPORT_AT, SENTENCE, at, fix, other, report, vuln};
    use crate::agent::rows::{ListNote, ListWord, ManualWord, PersonalRow, Row, personal_row};
    use crate::collect::lockfile::Ecosystem;
    use crate::config::Config;
    use crate::model::{Finding, Fix, FixSize, Menu, SCHEMA_VERSION, Scope, Severity};
    use crate::net::{LookupStatus, OFFLINE_ERROR};
    use crate::report::{Report, ReportFile, SkipReason, write_report};
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    pub(crate) const MADE: &str = "2026-12-21T07:03:10Z";
    const TODAY: &str = "2026-12-21";
    // 설정의 앞머리입니다. 개인 계정은 demo 하나입니다.
    pub(crate) const HEAD: &str =
        "config_version = 1\n\n[identity]\npersonal_github_logins = [\"demo\"]\n";
    // 원격과 폴더를 적은 [[projects]] 하나의 글입니다. extra는 그 표에 붙는 키 줄입니다(끝에 줄바꿈).
    pub(crate) fn project(name: &str, scope: &str, owner: &str, extra: &str) -> String {
        format!(
            "\n[[projects]]\nname = \"{name}\"\nscope = \"{scope}\"\nremote = \"git@example.com:{owner}/{name}.git\"\npath = \"/opt/demo-home/{name}\"\n{extra}"
        )
    }
    // 임시 폴더 하나에 든 설정 파일(config/config.toml)과 데이터 폴더(data)입니다.
    pub(crate) struct Rig {
        root: tempfile::TempDir,
    }
    impl Rig {
        pub(crate) fn new(config: &str) -> Rig {
            let root = tempfile::tempdir().unwrap();
            for dir in ["config", "data"] {
                std::fs::create_dir_all(root.path().join(dir)).unwrap();
            }
            std::fs::write(root.path().join("config/config.toml"), config).unwrap();
            Rig { root }
        }
        pub(crate) fn data(&self) -> PathBuf {
            self.root.path().join("data")
        }
        pub(crate) fn save(&self, report: &Report) {
            write_report(&self.data(), report).unwrap();
        }
        // 보고서 자리에 글을 그대로 씁니다(깨진 파일).
        pub(crate) fn raw(&self, file: ReportFile, text: &str) {
            let dir = self.data().join("reports");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(file.file_name()), text).unwrap();
        }
        // 만든 때는 MADE이고 today(이 장비의 지역 날짜)는 넘겨받은 글입니다.
        pub(crate) fn on<T>(&self, today: &str, work: impl FnOnce(&Env) -> T) -> T {
            let (data, cfg) = (self.data(), self.root.path().join("config/config.toml"));
            let load = || Config::load_telling(&cfg);
            work(&Env {
                data_dir: &data,
                config_file: &cfg,
                now: at(MADE),
                today: today.parse().unwrap(),
                load: &load,
            })
        }
        // 임시 폴더 아래 모든 것의 (길, 바이트)입니다. 폴더는 빈 바이트로 적습니다.
        pub(crate) fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
            fn walk(dir: &Path, found: &mut BTreeMap<PathBuf, Vec<u8>>) {
                for entry in std::fs::read_dir(dir).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        found.insert(path.clone(), Vec::new());
                        walk(&path, found);
                    } else {
                        let bytes = std::fs::read(&path).unwrap();
                        found.insert(path, bytes);
                    }
                }
            }
            let mut found = BTreeMap::new();
            walk(self.root.path(), &mut found);
            found
        }
    }
    fn built(rig: &Rig) -> Fixes {
        rig.on(TODAY, build)
    }
    // 개인 프로젝트 demo-blog 하나(tail은 설정 끝에 붙는 표)와, 그 줄과 findings를 담아 저장한 개인 보고서입니다.
    fn one(tail: &str, findings: Vec<Finding>) -> (Rig, Fixes) {
        let rig = Rig::new(&format!(
            "{HEAD}{}{tail}",
            project("demo-blog", "personal", "demo", "")
        ));
        rig.save(&report(ReportFile::Personal, &["demo-blog"], findings));
        let list = built(&rig);
        (rig, list)
    }
    fn v(package: &str, version: &str, fixed: Option<&str>) -> Finding {
        vuln(
            Scope::Personal,
            "demo-blog",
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
    // 쪽지 하나뿐인 빈 목록입니다.
    fn empty(word: ListWord) -> Fixes {
        Fixes {
            made_at: at(MADE),
            report_at: None,
            fixes: vec![],
            manual: vec![],
            notes: vec![note(word, None)],
            others: 0,
            accepted: 0,
            cut: 0,
        }
    }
    fn kst() -> chrono::FixedOffset {
        chrono::FixedOffset::east_opt(9 * 3600).unwrap()
    }
    // 글자로 못 박는 본보기입니다: 고칠 것 둘(하나는 크기가 없다), 손으로 볼 것 둘(하나는 악성이고 고칠 버전이 있다), 쪽지의 두 꼴.
    // 만든 때에는 초 아래가 있습니다.
    fn sample() -> Fixes {
        let row = |severity: Severity, fix: Fix| match personal_row(
            "demo-blog",
            &vuln(Scope::Personal, "demo-blog", severity, fix.clone()),
            &fix,
        ) {
            PersonalRow::Fix(row) | PersonalRow::Manual(row, _) => row,
        };
        let lodash = row(
            Severity::High,
            Fix {
                size: Some(FixSize::Patch),
                ..fix("lodash", "4.17.20", Some("4.17.21"))
            },
        );
        let left_pad = row(
            Severity::Medium,
            Fix {
                partial: true,
                ids: vec!["CVE-2026-0001".into(), "GHSA-bbbb".into()],
                more_ids: 1,
                source: "web/package-lock.json".into(),
                ..fix("left-pad", "2.0.0-rc.1", Some("2.0.0"))
            },
        );
        let demo_lib = row(
            Severity::Low,
            Fix {
                ecosystem: Ecosystem::PyPI,
                source: "requirements.txt".into(),
                ..fix("demo-lib", "1.0.0", None)
            },
        );
        let evil = row(
            Severity::Urgent,
            Fix {
                malicious: true,
                ..fix("demo-evil", "1.0.0", Some("1.0.1"))
            },
        );
        Fixes {
            made_at: at("2026-12-21T07:03:10.400Z"),
            report_at: Some(at(REPORT_AT)),
            fixes: vec![(lodash, "pr"), (left_pad, "pr")],
            manual: vec![
                (evil, "pr", ManualWord::Malicious),
                (demo_lib, "pr", ManualWord::NoFix),
            ],
            notes: vec![
                note(ListWord::Lookup, None),
                note(ListWord::Unverifiable, Some("demo-blog")),
            ],
            others: 3,
            accepted: 1,
            cut: 0,
        }
    }

    #[test]
    fn a_config_that_fails_the_check_gives_the_config_note_only() {
        let saved = report(
            ReportFile::Personal,
            &["demo-blog"],
            vec![v("lodash", "4.17.20", Some("4.17.21"))],
        );
        for config in [
            format!(
                "{HEAD}{}",
                project("demo-blog", "personal", "demo", "auto_fix = \"merge\"\n")
            ),
            "[[projects\n".to_string(),
        ] {
            let rig = Rig::new(&config);
            rig.save(&saved);
            let list = built(&rig);
            assert_eq!(list, empty(ListWord::Config), "{config}"); // 보고서가 있어도 읽지 않는다(나17).
            let line = json_line(&list);
            assert!(
                !line.contains("merge")
                    && !line.contains("lodash")
                    && line.contains(r#""reportAt":null"#),
                "{line}"
            );
        }
    }

    #[test]
    fn a_missing_report_gives_the_report_note() {
        let config = format!("{HEAD}{}", project("demo-blog", "personal", "demo", ""));
        let (none, old, broken) = (Rig::new(&config), Rig::new(&config), Rig::new(&config));
        old.save(&Report {
            schema_version: SCHEMA_VERSION - 1,
            ..report(
                ReportFile::Personal,
                &["demo-blog"],
                vec![v("lodash", "4.17.20", Some("4.17.21"))],
            )
        });
        broken.raw(ReportFile::Personal, "{");
        for rig in [&none, &old, &broken] {
            let list = built(rig);
            assert_eq!(list, empty(ListWord::Report)); // 프로젝트마다의 쪽지(not-checked)는 싣지 않는다.
            assert!(json_line(&list).starts_with(r#"{"schema":1,"madeAt":"2026-12-21T07:03:10Z","reportAt":null,"fixes":[],"manual":[],"notes":[{"word":"report"}],"#));
        }
    }

    #[test]
    fn an_offline_check_gives_the_lookup_note() {
        let rig = Rig::new(&format!(
            "{HEAD}{}",
            project("demo-blog", "personal", "demo", "")
        ));
        let missed = LookupStatus {
            source: "osv".into(),
            ok: false,
            error: Some(OFFLINE_ERROR.into()),
            at: at(REPORT_AT),
            cached: false,
        }; // 캐시에 없어 묻지 못한 기록
        let stale = LookupStatus {
            source: "osv".into(),
            ok: true,
            error: None,
            at: at(REPORT_AT) - chrono::Duration::hours(25),
            cached: true,
        }; // 캐시에 있던 오래된 답으로 채운 기록(결정 18)
        for offline in [missed, stale] {
            rig.save(&Report {
                lookups: vec![offline],
                ..report(
                    ReportFile::Personal,
                    &["demo-blog"],
                    vec![
                        v("lodash", "4.17.20", Some("4.17.21")),
                        other(
                            Scope::Personal,
                            "demo-blog",
                            "vuln.unverifiable:demo-blog",
                            Severity::Low,
                        ),
                    ],
                )
            });
            let list = built(&rig);
            assert_eq!(
                list.notes,
                [
                    note(ListWord::Lookup, None),
                    note(ListWord::Unverifiable, Some("demo-blog"))
                ]
            ); // 목록 전체의 쪽지가 맨 앞이다.
            assert_eq!((list.fixes.len(), list.report_at), (1, Some(at(REPORT_AT))));
        }
    } // 줄은 그대로 실린다.

    #[test]
    fn the_same_package_in_two_versions_is_two_rows_with_one_key() {
        let (_rig, list) = one(
            "",
            vec![
                v("lodash", "4.17.20", Some("4.17.21")),
                v("lodash", "3.10.0", Some("4.17.21")),
            ],
        );
        let seen: Vec<(&str, &str)> = list
            .fixes
            .iter()
            .map(|(row, _)| (row.key.as_str(), row.version.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("fix:demo-blog/npm/lodash", "3.10.0"),
                ("fix:demo-blog/npm/lodash", "4.17.20")
            ]
        );
    }

    #[test]
    fn an_old_finding_without_fix_is_no_row_and_gives_recheck() {
        let (_rig, list) = one(
            "",
            vec![other(
                Scope::Personal,
                "demo-blog",
                "vuln.package:demo-blog/npm/lodash@4.17.20",
                Severity::High,
            )],
        );
        assert_eq!(
            (list.fixes.len(), list.manual.len(), list.others, list.cut),
            (0, 0, 0, 0)
        );
        assert_eq!(list.notes, [note(ListWord::Recheck, Some("demo-blog"))]);
    }

    #[test]
    fn nothing_of_a_company_project_appears() {
        let rig = Rig::new(&format!(
            "{HEAD}{}{}",
            project("demo-blog", "personal", "demo", ""),
            project("demo-api", "company", "demo-corp", "")
        ));
        let theirs = || {
            vec![
                vuln(
                    Scope::Company,
                    "demo-api",
                    Severity::Urgent,
                    fix("demo-secret-pkg", "1.0.0", Some("1.0.1")),
                ),
                other(
                    Scope::Company,
                    "demo-api",
                    "runtime.eol:demo-api/node",
                    Severity::High,
                ),
            ]
        };
        rig.save(&report(ReportFile::Local, &["demo-api"], theirs()));
        rig.save(&report(ReportFile::Personal, &["demo-blog"], theirs())); // 개인 보고서에 손으로 끼워 넣어도 나오지 않는다.
        let list = built(&rig);
        assert_eq!(
            (
                list.fixes.len(),
                list.manual.len(),
                list.notes.len(),
                list.others,
                list.accepted,
                list.cut
            ),
            (0, 0, 0, 0, 0, 0)
        );
        for out in [json_line(&list), text(&list, &chrono::Utc)] {
            assert!(
                !out.contains("demo-api")
                    && !out.contains("demo-corp")
                    && !out.contains("demo-secret-pkg"),
                "{out}"
            );
        }
    }

    #[test]
    fn a_project_without_a_remote_is_left_out() {
        let rig = Rig::new(&format!(
            "{HEAD}\n[[projects]]\nname = \"demo-local\"\nscope = \"personal\"\npath = \"/opt/demo-home/demo-local\"\n"
        ));
        let mine = |id: &str| other(Scope::Personal, "demo-local", id, Severity::High);
        rig.save(&report(
            ReportFile::Personal,
            &["demo-local"],
            vec![
                vuln(
                    Scope::Personal,
                    "demo-local",
                    Severity::High,
                    fix("lodash", "4.17.20", Some("4.17.21")),
                ),
                mine("vuln.unverifiable:demo-local"),
                mine("runtime.eol:demo-local/node"),
            ],
        ));
        let list = built(&rig);
        assert_eq!(
            (
                list.fixes.len(),
                list.manual.len(),
                list.notes.len(),
                list.others
            ),
            (0, 0, 0, 3)
        );
    } // 취약점 결과까지 others에 센다(결정 19).

    #[test]
    fn a_blocked_project_is_left_out() {
        let rig = Rig::new(&format!(
            "{HEAD}{}",
            project("demo-blog", "personal", "demo-other", "")
        )); // 주인이 개인 계정 목록에 없다.
        rig.save(&report(
            ReportFile::Personal,
            &["demo-blog"],
            vec![
                v("lodash", "4.17.20", Some("4.17.21")),
                other(
                    Scope::Personal,
                    "demo-blog",
                    "runtime.eol:demo-blog/node",
                    Severity::High,
                ),
            ],
        ));
        let list = built(&rig);
        assert_eq!(
            (
                list.fixes.len(),
                list.manual.len(),
                list.notes.len(),
                list.others,
                list.accepted
            ),
            (0, 0, 0, 0, 0)
        );
    }

    #[test]
    fn a_planted_name_is_odd_name_with_an_empty_key() {
        let (_rig, list) = one("", vec![v(SENTENCE, "4.17.20", Some("4.17.21"))]);
        let line = json_line(&list);
        assert!(line.contains(r#""fixes":[],"manual":[{"key":"","project":"demo-blog","ecosystem":"npm","package":"","version":"","severity":"high","partial":false,"ids":["GHSA-aaaa"],"moreIds":0,"source":"package-lock.json","autoFix":"pr","word":"odd-name"}],"#), "{line}");
        assert!(!line.contains("approve"), "{line}"); // 결과 id에 든 이름도 나오지 않는다.
        assert!(text(&list, &chrono::Utc).contains("\n  [high] odd-name demo-blog npm 번호 1개\n"));
    }

    #[test]
    fn a_malicious_row_with_an_odd_version_is_malicious_with_a_blank_version() {
        let bad = Fix {
            malicious: true,
            ..fix("demo-evil", "1.0.0-canary.experimental.nightly", None)
        };
        let (_rig, list) = one(
            "",
            vec![vuln(Scope::Personal, "demo-blog", Severity::Urgent, bad)],
        );
        assert_eq!(
            (
                list.fixes.len(),
                list.manual.len(),
                list.manual[0].2,
                list.manual[0].0.version.as_str()
            ),
            (0, 1, ManualWord::Malicious, "")
        );
        assert!(
            json_line(&list).contains(r#""package":"demo-evil","version":"","severity":"urgent""#)
        );
    }

    #[test]
    fn fixes_and_manual_share_the_200_rows() {
        let mut findings: Vec<Finding> = (0..120)
            .map(|i| v(&format!("fix-{i:03}"), "1.0.0", Some("1.0.1")))
            .collect();
        findings.extend((0..80).map(|i| {
            vuln(
                Scope::Personal,
                "demo-blog",
                Severity::Medium,
                fix(&format!("man-{i:03}"), "1.0.0", None),
            )
        }));
        findings.push(vuln(
            Scope::Personal,
            "demo-blog",
            Severity::Low,
            fix("low-000", "1.0.0", Some("1.0.1")),
        ));
        let (_rig, list) = one("", findings);
        assert_eq!(
            (list.fixes.len(), list.manual.len(), list.cut),
            (120, 80, 1)
        );
        assert!(!json_line(&list).contains("low-000"));
    } // 등급이 낮은 줄이 잘린다.

    #[test]
    fn rows_come_in_severity_project_package_order() {
        let rig = Rig::new(&format!(
            "{HEAD}{}{}",
            project("demo-b", "personal", "demo", ""),
            project("demo-a", "personal", "demo", "")
        )); // 설정의 차례가 아니다.
        let f = |project: &str, severity: Severity, package: &str, fixed: Option<&str>| {
            vuln(
                Scope::Personal,
                project,
                severity,
                fix(package, "1.0.0", fixed),
            )
        };
        let mine = |project: &str, id: &str| other(Scope::Personal, project, id, Severity::Low);
        let mut saved = report(
            ReportFile::Personal,
            &["demo-a", "demo-b"],
            vec![
                f("demo-b", Severity::High, "aaa", Some("1.0.1")),
                f("demo-a", Severity::High, "bbb", Some("1.0.1")),
                f("demo-a", Severity::High, "aaa", Some("1.0.1")),
                f("demo-a", Severity::Low, "aaa2", None),
                f("demo-b", Severity::Urgent, "zzz", None),
                f("demo-a", Severity::Urgent, "ccc", None),
                mine("demo-b", "vuln.unverifiable:demo-b"),
                mine("demo-a", "vuln.package:demo-a/npm/old@1.0.0"), // fix가 없는 옛 꼴(recheck)
                mine("demo-a", "vuln.unverifiable:demo-a"),
            ],
        );
        saved.projects[1].skipped = Some(SkipReason::FolderMissing); // demo-b는 점검하지 못했다.
        saved.lookups = vec![LookupStatus {
            source: "osv".into(),
            ok: false,
            error: Some(OFFLINE_ERROR.into()),
            at: at(REPORT_AT),
            cached: false,
        }];
        rig.save(&saved);
        let (list, name) = (built(&rig), |row: &Row| {
            format!("{} {}", row.project.as_str(), row.package)
        });
        assert_eq!(
            list.fixes
                .iter()
                .map(|(row, _)| name(row))
                .collect::<Vec<_>>(),
            ["demo-a aaa", "demo-a bbb", "demo-b aaa"]
        );
        assert_eq!(
            list.manual
                .iter()
                .map(|(row, _, _)| name(row))
                .collect::<Vec<_>>(),
            ["demo-a ccc", "demo-b zzz", "demo-a aaa2"]
        );
        // 쪽지도 설정의 차례가 아니다: 목록 전체의 것이 먼저, 그 뒤 프로젝트 이름, 그 안에서 not-checked, unverifiable, recheck의 차례.
        assert_eq!(
            list.notes,
            [
                note(ListWord::Lookup, None),
                note(ListWord::Unverifiable, Some("demo-a")),
                note(ListWord::Recheck, Some("demo-a")),
                note(ListWord::NotChecked, Some("demo-b")),
                note(ListWord::Unverifiable, Some("demo-b"))
            ]
        );
    }

    #[test]
    fn an_accepted_result_is_left_out_and_counted() {
        let tail = "\n[[accepted]]\nid = \"vuln.package:demo-blog/npm/lodash\"\nreason = \"demo\"\nuntil = 2026-12-31\n"; // 버전 없이 적었다.
        let (rig, _) = one(
            tail,
            vec![
                v("lodash", "4.17.20", Some("4.17.21")),
                v("lodash", "3.10.0", None),
                v("left-pad", "1.0.0", Some("1.0.1")),
            ],
        );
        let count = |today: &str| {
            let list = rig.on(today, build);
            (list.fixes.len(), list.manual.len(), list.accepted)
        };
        assert_eq!(
            (count("2026-12-31"), count("2027-01-01")),
            ((1, 0, 2), (2, 1, 0))
        );
    } // until은 넘겨받은 날짜로 그 날까지다(Review Focus 5).

    #[test]
    fn results_the_config_no_longer_has_are_left_out() {
        // 점검 때는 개인 프로젝트 셋이었다. 그 뒤 demo-gone을 손으로 지우고 demo-moved를 회사로 바꿨다.
        let rig = Rig::new(&format!(
            "{HEAD}{}{}",
            project("demo-blog", "personal", "demo", ""),
            project("demo-moved", "company", "demo", "")
        ));
        let f = |project: &str| {
            vuln(
                Scope::Personal,
                project,
                Severity::High,
                fix("lodash", "4.17.20", Some("4.17.21")),
            )
        };
        rig.save(&report(
            ReportFile::Personal,
            &["demo-blog", "demo-gone", "demo-moved"],
            vec![
                f("demo-blog"),
                f("demo-gone"),
                f("demo-moved"),
                other(
                    Scope::Personal,
                    "demo-gone",
                    "runtime.eol:demo-gone/node",
                    Severity::High,
                ),
            ],
        ));
        let list = built(&rig);
        assert_eq!(
            list.fixes
                .iter()
                .map(|(row, _)| row.project.as_str())
                .collect::<Vec<_>>(),
            ["demo-blog"]
        );
        assert_eq!(
            (list.manual.len(), list.notes.len(), list.others),
            (0, 0, 0)
        );
    }

    #[test]
    fn a_project_not_checked_yet_or_skipped_gets_not_checked() {
        // demo-new는 폴더 없이 원격만 등록했다(보고서에 줄이 없다). demo-blog는 점검하지 못했다.
        let rig = Rig::new(&format!(
            "{HEAD}{}\n[[projects]]\nname = \"demo-new\"\nscope = \"personal\"\nremote = \"git@example.com:demo/demo-new.git\"\n",
            project("demo-blog", "personal", "demo", "")
        ));
        let mut saved = report(ReportFile::Personal, &["demo-blog"], vec![]);
        saved.projects[0].skipped = Some(SkipReason::FolderMissing);
        rig.save(&saved);
        assert_eq!(
            built(&rig).notes,
            [
                note(ListWord::NotChecked, Some("demo-blog")),
                note(ListWord::NotChecked, Some("demo-new"))
            ]
        );
    }

    #[test]
    fn an_unverifiable_result_becomes_a_note_not_a_count() {
        let (_rig, list) = one(
            "",
            vec![other(
                Scope::Personal,
                "demo-blog",
                "vuln.unverifiable:demo-blog",
                Severity::Low,
            )],
        );
        assert_eq!(
            (list.notes, list.others),
            (vec![note(ListWord::Unverifiable, Some("demo-blog"))], 0)
        );
    }

    #[test]
    fn others_counts_the_remaining_project_results() {
        let p = Scope::Personal;
        // ssh로 읽는 개인 장비 demo-mac과 그 장비의 프로그램 node: 아래의 프로그램 결과가 거르기를 지나 보고서에 남는다.
        let device = "\n[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"personal\"\nssh = \"demo-mac\"\n\n[[items]]\ndevice = \"demo-mac\"\nkind = \"program\"\nname = \"node\"\n";
        let (_rig, list) = one(
            device,
            vec![
                other(p, "demo-blog", "runtime.eol:demo-blog/node", Severity::High),
                other(
                    p,
                    "demo-blog",
                    "framework.outdated:demo-blog/next",
                    Severity::Low,
                ),
                Finding {
                    project: None,
                    ..other(p, "x", "demo.projectless:x", Severity::Low)
                }, // 프로젝트가 없는 프로젝트 메뉴 결과도 센다
                Finding {
                    project: None,
                    ..other(p, "x", "lookup.failed:osv", Severity::Medium)
                }, // 세지 않는다
                Finding {
                    menu: Menu::Program,
                    host: Some("demo-mac".into()),
                    project: None,
                    ..other(p, "x", "program.outdated:demo-mac/node", Severity::Low)
                },
            ],
        ); // 거르기를 지나 남지만 프로젝트 메뉴가 아니라 세지 않는다
        assert_eq!(
            (
                list.others,
                list.notes.len(),
                list.fixes.len() + list.manual.len()
            ),
            (3, 0, 0)
        );
    }

    #[test]
    fn auto_fix_is_pr_from_the_project_or_the_defaults() {
        let own = format!(
            "{HEAD}{}",
            project("demo-blog", "personal", "demo", "auto_fix = \"pr\"\n")
        );
        let defaults = format!(
            "{HEAD}\n[defaults]\nauto_fix = \"pr\"\n{}",
            project("demo-blog", "personal", "demo", "")
        );
        let bare = format!("{HEAD}{}", project("demo-blog", "personal", "demo", ""));
        for config in [own, defaults, bare] {
            let rig = Rig::new(&config);
            rig.save(&report(
                ReportFile::Personal,
                &["demo-blog"],
                vec![
                    v("lodash", "4.17.20", Some("4.17.21")),
                    v("left-pad", "1.0.0", None),
                ],
            ));
            let list = built(&rig);
            assert_eq!(
                (list.fixes[0].1, list.manual[0].1),
                ("pr", "pr"),
                "{config}"
            );
        }
    }

    #[test]
    fn the_json_line_has_the_keys_in_the_design_order() {
        assert_eq!(
            json_line(&sample()),
            r#"{"schema":1,"madeAt":"2026-12-21T07:03:10Z","reportAt":"2026-12-21T07:02:55Z","fixes":[{"key":"fix:demo-blog/npm/lodash","project":"demo-blog","ecosystem":"npm","package":"lodash","version":"4.17.20","fixed":"4.17.21","size":"patch","severity":"high","partial":false,"ids":["GHSA-aaaa"],"moreIds":0,"source":"package-lock.json","autoFix":"pr"},{"key":"fix:demo-blog/npm/left-pad","project":"demo-blog","ecosystem":"npm","package":"left-pad","version":"2.0.0-rc.1","fixed":"2.0.0","severity":"medium","partial":true,"ids":["CVE-2026-0001","GHSA-bbbb"],"moreIds":1,"source":"web/package-lock.json","autoFix":"pr"}],"manual":[{"key":"fix:demo-blog/npm/demo-evil","project":"demo-blog","ecosystem":"npm","package":"demo-evil","version":"1.0.0","fixed":"1.0.1","severity":"urgent","partial":false,"ids":["GHSA-aaaa"],"moreIds":0,"source":"package-lock.json","autoFix":"pr","word":"malicious"},{"key":"fix:demo-blog/PyPI/demo-lib","project":"demo-blog","ecosystem":"PyPI","package":"demo-lib","version":"1.0.0","severity":"low","partial":false,"ids":["GHSA-aaaa"],"moreIds":0,"source":"requirements.txt","autoFix":"pr","word":"no-fix"}],"notes":[{"word":"lookup"},{"word":"unverifiable","project":"demo-blog"}],"others":3,"withheld":{"accepted":1},"cut":0}"#
        );
    }

    #[test]
    fn the_text_form_prints_the_lines_of_the_plan() {
        let want = [
            "만든 때: 12월 21일 16:03",
            "개인 보고서를 만든 때: 12월 21일 16:02",
            "고칠 것 2개",
            "  [high] demo-blog npm lodash 4.17.20 → 4.17.21 (patch) 번호 1개 auto_fix pr",
            "  [medium] demo-blog npm left-pad 2.0.0-rc.1 → 2.0.0 일부만 번호 3개 auto_fix pr",
            "손으로 볼 것 2개",
            "  [urgent] malicious demo-blog npm demo-evil 1.0.0 → 1.0.1 번호 1개",
            "  [low] no-fix demo-blog PyPI demo-lib 1.0.0 번호 1개",
            "쪽지 2개",
            "  lookup",
            "  unverifiable demo-blog",
            "싣지 않은 것: 그 밖의 결과 3, 수용 1, 잘림 0",
        ];
        assert_eq!(text(&sample(), &kst()), want.join("\n"));
        let bare = [
            "만든 때: 12월 21일 07:03",
            "개인 보고서를 만든 때: 없음",
            "고칠 것 0개",
            "손으로 볼 것 0개",
            "쪽지 1개",
            "  report",
            "싣지 않은 것: 그 밖의 결과 0, 수용 0, 잘림 0",
        ];
        assert_eq!(
            text(&empty(ListWord::Report), &chrono::Utc),
            bare.join("\n")
        );
    }

    #[test]
    fn today_at_is_the_date_of_now_in_the_given_zone() {
        let day = |text: &str| text.parse::<NaiveDate>().unwrap();
        assert_eq!(
            (
                today_at(at("2026-12-31T15:30:00Z"), &kst()),
                today_at(at("2026-12-31T14:59:59Z"), &kst()),
                today_at(at("2026-12-31T15:30:00Z"), &chrono::Utc)
            ),
            (day("2027-01-01"), day("2026-12-31"), day("2026-12-31"))
        ); // +09:00에서는 UTC 15시부터 다음 날이다.
    }

    #[test]
    fn building_the_list_writes_nothing() {
        let (rig, _) = one("", vec![v("lodash", "4.17.20", Some("4.17.21"))]);
        let before = rig.files();
        let list = built(&rig);
        let _ = (json_line(&list), text(&list, &chrono::Utc));
        assert_eq!(rig.files(), before);
        let bare = Rig::new(HEAD); // 데이터 폴더가 없어도 만들지 않는다.
        std::fs::remove_dir_all(bare.data()).unwrap();
        assert_eq!(built(&bare), empty(ListWord::Report));
        assert!(!bare.data().exists());
    }

    // demo-copy는 폴더 없이 원격만 등록했다(복사본을 두는 프로젝트). 저장된 보고서에는 점검하지 못한 줄과 결과 넷이 있다
    #[test]
    fn sync_failed_is_a_note_right_after_not_checked_and_out_of_others() {
        use crate::copy::status::{Line, Status};
        let rig = Rig::new(&format!(
            "{HEAD}\n[[projects]]\nname = \"demo-copy\"\nscope = \"personal\"\nremote = \"git@example.com:demo/demo-copy.git\"\n"
        ));
        let ids = [
            "vuln.package:demo-copy/npm/demo-old@1.0.0",
            "vuln.unverifiable:demo-copy",
            "project.sync-failed:demo-copy",
            "project.copy-missing:demo-copy",
        ];
        let mut saved = report(
            ReportFile::Personal,
            &["demo-copy"],
            ids.iter()
                .map(|id| other(Scope::Personal, "demo-copy", id, Severity::Medium))
                .collect(),
        );
        saved.projects[0].skipped = Some(SkipReason::BaseNotFetched);
        rig.save(&saved);
        let (seen, alone) = (
            || {
                let list = built(&rig);
                (list.notes, list.others)
            },
            (vec![note(ListWord::NotChecked, Some("demo-copy"))], 0),
        );
        assert_eq!(seen(), alone); // 상태 파일이 없다: 그 줄과 결과는 보이는 보고서에서 빠진다
        let mut status = Status::new(&rig.root.path().join("config/config.toml"));
        crate::copy::status::write(&rig.data(), &status).unwrap();
        assert_eq!(seen(), alone); // 이 설정의 상태 파일이지만 줄이 없다: 그대로다(Env.config_file이 다른 경로였다면 다른 설정의 것으로 보여 아래의 넷이 나온다)
        status.projects.push(Line {
            name: "demo-copy".into(),
            folder: crate::copy::place::folder_name("demo-copy"),
            url: None,
            tried_at: at(MADE),
            ok_at: None,
            reason: Some(crate::copy::reason::Reason::NoKey),
            git_failures: 0,
        });
        crate::copy::status::write(&rig.data(), &status).unwrap();
        // 줄이 생기면 쪽지 넷이 이 차례로 실리고, others에는 copy-missing 하나만 든다(sync-failed는 쪽지로 나간다)
        assert_eq!(
            seen(),
            (
                [
                    ListWord::NotChecked,
                    ListWord::SyncFailed,
                    ListWord::Unverifiable,
                    ListWord::Recheck
                ]
                .map(|word| note(word, Some("demo-copy")))
                .to_vec(),
                1
            )
        );
    }
}
