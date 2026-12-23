// 보고서를 터미널에 보여 줄 글로 바꿉니다.

use chrono::{DateTime, Utc};

use crate::collect::device::ProgramStatus;
use crate::collect::git::ReadFrom;
use crate::model::{Finding, Menu, Severity};
use crate::net::LookupStatus;
use crate::report::{
    CompareReason, CompareResult, DeployCompare, DeploySection, DeployState, DeployedProject,
    DeviceReason, DeviceSection, DeviceState, ProjectSummary, Report, ShellPath, fetch_age,
    is_carried, program_of,
};

fn severity_label(severity: Severity) -> &'static str {
    match severity {
        Severity::Urgent => "urgent",
        Severity::High => "high",
        Severity::Medium => "medium",
        Severity::Low => "low",
    }
}

// 조회 기록을 한 줄로 만듭니다. 예: `조회: endoflife ok · osv ok · kev 실패`
// 기록 순서(처음 쓴 순서)를 그대로 따릅니다. 오프라인이라 조회하지 않은 출처는 `오프라인`,
// 네트워크 없이 캐시로만 채운 출처는 `캐시`입니다.
fn lookups_line(lookups: &[LookupStatus]) -> String {
    let items: Vec<String> = lookups
        .iter()
        .map(|l| {
            let state = if l.ok && l.cached {
                "캐시"
            } else if l.ok {
                "ok"
            } else if l.is_offline() {
                "오프라인"
            } else {
                "실패"
            };
            format!("{} {state}", l.source)
        })
        .collect();
    format!("조회: {}", items.join(" · "))
}

// 결과의 이름 부분입니다. 프로젝트 이름이나 플러그인 결과의 가리킴(`<종류>/<이름>`)이 있으면 그것을 씁니다.
// 프로그램 결과는 id(`program.<규칙>:<장비>/<이름>`)의 첫 `:` 뒤 첫 `/` 다음 전부입니다. (지난 설정의 이름에는 `/`·`:`가 있을 수 있습니다)
// 그 밖에는 id 끝 조각을 씁니다.
// 예: `program.eol:demo-mac/node` → `node`, `program.eol:demo-mac/x:y` → `x:y`, `lookup.failed:osv` → `osv`
fn finding_name(f: &Finding) -> &str {
    if let Some(project) = &f.project {
        return project;
    }
    if f.menu == Menu::Program
        && let Some(program) = program_of(&f.id)
    {
        return program;
    }
    f.id.rsplit([':', '/']).next().unwrap_or(&f.id)
}

// 점검한 프로젝트 하나에서 무엇을 읽었는지를 한 줄로 만듭니다. 점검하지 못한 줄은 None입니다.
// 기준 가지를 읽었으면 `{이름}: 기준 {가지} · {짧은 커밋}`이고, 받아 둔 원격 가지면 받아 온 때를 뒤에 붙입니다.
// (STALE_FETCH_DAYS일이 넘었으면 ` · 받아 둔 지 N일`, 모르면 ` · 받아 온 때를 알 수 없음`)
// 폴더 그대로 읽었으면 `폴더 그대로`이고, git 저장소인데 기준 가지를 몰라 폴더를 읽었으면 기준 가지를 적으라고 덧붙입니다.
// now는 받아 온 지 며칠인지 셀 때 씁니다.
fn read_line(project: &ProjectSummary, now: DateTime<Utc>) -> Option<String> {
    if project.skipped.is_some() {
        return None;
    }
    let name = &project.name;
    let Some(git) = &project.git else {
        return Some(format!("{name}: 폴더 그대로"));
    };
    if git.from == ReadFrom::Folder {
        return Some(format!(
            "{name}: 폴더 그대로 (기준 가지를 알 수 없습니다. 기준 가지를 적으세요)"
        ));
    }
    let mut line = format!(
        "{name}: 기준 {} · {}",
        git.branch.as_deref().unwrap_or("?"),
        git.head.as_deref().unwrap_or("?")
    );
    // 받아 온 때는 받아 둔 원격 가지를 읽었을 때만 봅니다. (원격이 없는 저장소의 가지는 받아 오지 않습니다)
    match fetch_age(git.from, git.fetched_at, now) {
        Some(Some(days)) => line.push_str(&format!(" · 받아 둔 지 {days}일")),
        Some(None) => line.push_str(" · 받아 온 때를 알 수 없음"),
        None => {}
    }
    Some(line)
}

// 명령의 글 출력만 쓰는 글이라 낱말 모듈(report/words.rs)이 아니라 여기 둡니다.
impl DeviceReason {
    // 장비 줄의 `<까닭>`입니다. sentence()에서 " (" 앞까지만 쓰고 끝의 마침표를 떼어, 한 줄의 괄호 안에 넣기 좋게 합니다.
    // 괄호 앞에 빈칸이 없는 괄호(no-tools의 `명령(od, tr, head)`)는 문장의 일부라 자르지 않습니다.
    pub fn brief(self) -> &'static str {
        let sentence = self.sentence();
        let head = sentence.split_once(" (").map_or(sentence, |(head, _)| head);
        head.strip_suffix('.').unwrap_or(head)
    }
}

// 떠 있는 것의 첫 줄의 `<까닭>`입니다. DeviceReason::brief처럼 명령의 글 출력만 쓰는 글이라 여기 둡니다.
// sentence()에서 끝의 마침표 하나만 뗍니다. 아홉 문장에는 " (" 덧붙임이 없어 자르지 않습니다. read의 문장은 빈 글이라 부르지 않습니다.
impl DeployState {
    pub fn brief(self) -> &'static str {
        let sentence = self.sentence();
        sentence.strip_suffix('.').unwrap_or(sentence)
    }
}

// 지난 때를 화면(web/src/lib/findings.ts의 timeAgo)과 같은 꼴로 씁니다. 지금보다 뒤인 때도 방금입니다.
// 화면과 규칙이 같아야 명령과 화면이 같은 장비에 같은 때를 보입니다. 지금보다 뒤인 때는 시계가 다른 장비가 쓴 보고서라
// 지났다고 할 수 없어 방금으로 씁니다. 나눗셈은 다 찬 단위만 셉니다(59분 59초는 59분 전).
// check는 점검과 출력에 같은 now를 쓰므로 이번에 읽은 구역은 0초 지난 방금입니다.
fn time_ago(then: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = (now - then).num_seconds();
    if seconds < 60 {
        "방금".to_string()
    } else if seconds < 3600 {
        format!("{}분 전", seconds / 60)
    } else if seconds < 86400 {
        format!("{}시간 전", seconds / 3600)
    } else {
        format!("{}일 전", seconds / 86400)
    }
}

// 장비 구역 하나를 한 줄로 만듭니다. 꼴은 아래 표와 같습니다.
//   읽음       `장비 <이름>: 프로그램 N개 읽음 · 없음 A · 읽지 못함 B · PATH를 읽지 못함 (<읽은 때>)`
//   닿지 못함  `장비 <이름>: 닿지 못함 (<해 본 때>, <까닭>) · 지난 결과는 <읽은 때>`
//   읽지 못함  `장비 <이름>: 읽지 못함 (<해 본 때>, <까닭>) · 지난 결과는 <읽은 때>`
// 없음과 읽지 못함은 0보다 클 때만, PATH는 셸의 PATH를 읽지 못했거나 읽어 올 수 없는 셸일 때만 붙습니다.
// 닿지 못함과 읽지 못함은 읽어 둔 것이 없으면 끝이 ` · 읽어 둔 결과 없음`입니다.
// N은 없음·읽지 못함이 아닌 줄의 수이고 버전으로 세지 않습니다. 읽지 못한 줄도 지난 버전을 지니고 있기 때문입니다.
// 닿지 못했거나 읽지 못한 줄은 남아 있는 줄의 수를 적지 않습니다. 그 줄들은 지난번에 읽은 것이고, 그때를 적는 것으로 알립니다.
fn device_line(section: &DeviceSection, now: DateTime<Utc>) -> String {
    let name = &section.name;
    // 읽은 구역은 줄의 꼴이 달라(위 표의 첫 줄) 그 갈래 안에서 줄을 다 만들어 바로 돌려줍니다. what은 나머지 두 상태의 낱말입니다.
    let what = match section.state {
        DeviceState::Read => {
            let count = |status: ProgramStatus| {
                section
                    .programs
                    .iter()
                    .filter(|p| p.status == status)
                    .count()
            };
            let absent = count(ProgramStatus::Absent);
            let unread = count(ProgramStatus::Unread);
            let read = section.programs.len() - absent - unread;
            let mut line = format!("장비 {name}: 프로그램 {read}개 읽음");
            if absent > 0 {
                line.push_str(&format!(" · 없음 {absent}"));
            }
            if unread > 0 {
                line.push_str(&format!(" · 읽지 못함 {unread}"));
            }
            if matches!(
                section.shell_path,
                Some(ShellPath::Failed | ShellPath::Unsupported)
            ) {
                line.push_str(" · PATH를 읽지 못함");
            }
            // 읽은 때가 없는 읽은 구역(손으로 고친 보고서)은 해 본 때를 씁니다.
            let at = section.checked_at.unwrap_or(section.tried_at);
            line.push_str(&format!(" ({})", time_ago(at, now)));
            return line;
        }
        DeviceState::Unreachable => "닿지 못함",
        DeviceState::Unread => "읽지 못함",
    };
    let tried = time_ago(section.tried_at, now);
    // 까닭이 없는 구역(손으로 고친 보고서)은 해 본 때만 씁니다.
    let mut line = match section.reason {
        Some(reason) => format!("장비 {name}: {what} ({tried}, {})", reason.brief()),
        None => format!("장비 {name}: {what} ({tried})"),
    };
    match section.checked_at {
        Some(at) => line.push_str(&format!(" · 지난 결과는 {}", time_ago(at, now))),
        None => line.push_str(" · 읽어 둔 결과 없음"),
    }
    line
}

// 견준 끝을 한 마디로 적습니다. 화면의 견줌 칸과 같은 글입니다. 괄호 안은 견준 기준 가지(있는 값만)이고,
// 견주지 못한 끝은 까닭만 적습니다. missing-commit만 받아 오라는 말을 한 줄에 이어 적습니다.
fn compare_text(compare: &DeployCompare) -> String {
    let base = compare.base_text();
    // 기준 가지가 있으면 ` (main a1b2c3d)`, 없으면 빈 글입니다. 다섯 끝이 함께 씁니다.
    let base_part = base
        .as_deref()
        .map_or(String::new(), |base| format!(" ({base})"));
    match compare.result {
        CompareResult::Same => format!("같음{base_part}"),
        CompareResult::Behind => match compare.behind {
            Some(n) => format!("{n}커밋 뒤{base_part}"),
            None => format!("뒤처짐{base_part}"),
        },
        CompareResult::Ahead => match compare.ahead {
            Some(n) => format!("{n}커밋 앞{base_part}"),
            None => format!("앞섬{base_part}"),
        },
        CompareResult::Diverged => {
            let mut parts: Vec<String> = base.into_iter().collect();
            if let (Some(ahead), Some(behind)) = (compare.ahead, compare.behind) {
                parts.push(format!("앞 {ahead}, 뒤 {behind}"));
            }
            if parts.is_empty() {
                "갈라짐".to_string()
            } else {
                format!("갈라짐 ({})", parts.join(" · "))
            }
        }
        CompareResult::MissingCommit => {
            format!("system-ops를 켠 장비에 없는 커밋{base_part}. 받아 온 뒤 다시 점검하세요")
        }
        CompareResult::NotComparable => {
            let reason = match compare.reason {
                Some(CompareReason::NoFolder) => "system-ops를 켠 장비에 폴더 없음",
                Some(CompareReason::NoBase) => "기준 가지 없음",
                Some(CompareReason::NotRead) => "이번 점검에서 프로젝트를 읽지 못함",
                Some(CompareReason::Ambiguous) => "짧은 커밋이 여럿에 맞음",
                Some(CompareReason::Shallow) => "system-ops를 켠 장비의 저장소가 얕은 복제",
                _ => return "견줄 수 없음".to_string(),
            };
            format!("견줄 수 없음 ({reason})")
        }
        CompareResult::Unknown => {
            let reason = match compare.reason {
                Some(CompareReason::NoCommit) => "반영된 커밋을 알 수 없음",
                Some(CompareReason::MixedCommits) => "컨테이너마다 커밋이 다름",
                Some(CompareReason::GitFailed) => "system-ops를 켠 장비의 git이 답하지 못함",
                Some(CompareReason::FolderUnread) => "서버 폴더를 읽지 못함",
                _ => return "알 수 없음".to_string(),
            };
            format!("알 수 없음 ({reason})")
        }
    }
}

// 떠 있는 것의 첫 줄입니다(들임 없이). 읽은 칸은 이어진 줄의 수와 못 찾은 줄·등록하지 않은 것·가르지 못한 묶음·가린 컨테이너의 수,
// 읽지 못한 칸은 장비 줄처럼 해 본 때와 까닭, 지난번에 읽은 때입니다. read인데 읽은 때가 없는 값은 까닭을 알 수 없는 읽지 못함으로 적습니다.
fn deploy_head(deploy: &DeploySection, now: DateTime<Utc>) -> String {
    if deploy.state == DeployState::Read
        && let Some(at) = deploy.read_at
    {
        let current = deploy
            .projects
            .iter()
            .filter(|row| deploy.is_current(row))
            .count();
        let missing = deploy.projects.len() - current;
        let mut line = format!("떠 있는 프로젝트 {current}개");
        if missing > 0 {
            if deploy.unsorted == 0 {
                line.push_str(&format!(" · 찾지 못함 {missing}"));
            } else {
                line.push_str(&format!(" · 찾지 못했을 수 있음 {missing}"));
            }
        }
        if !deploy.unregistered.is_empty() {
            line.push_str(&format!(
                " · 등록하지 않은 것 {}",
                deploy.unregistered.len()
            ));
        }
        if deploy.unsorted > 0 {
            line.push_str(&format!(" · 가르지 못한 묶음 {}", deploy.unsorted));
        }
        if deploy.withheld > 0 {
            line.push_str(&format!(" · 가린 컨테이너 {}", deploy.withheld));
        }
        line.push_str(&format!(" ({})", time_ago(at, now)));
        return line;
    }
    // read인데 읽은 때가 없는 값(손으로 고친 보고서)은 read의 빈 문장 대신 까닭을 알 수 없다는 문장을 씁니다.
    let reason = match deploy.state {
        DeployState::Read => DeployState::Unknown.brief(),
        state => state.brief(),
    };
    let mut line = format!(
        "떠 있는 것: 읽지 못함 ({}, {reason})",
        time_ago(deploy.tried_at, now)
    );
    match deploy.read_at {
        Some(at) => {
            line.push_str(&format!(" · 지난 결과는 {}", time_ago(at, now)));
            if deploy.withheld > 0 {
                line.push_str(&format!(" · 가린 컨테이너 {}", deploy.withheld));
            }
        }
        None => line.push_str(" · 읽어 둔 결과 없음"),
    }
    line
}

// 프로젝트 줄 하나입니다(들임 없이). 이번에 이어진 줄은 견준 글·반영된 커밋·컨테이너 수이고,
// 그 밖의 줄(못 찾은 줄, 지난 줄을 그대로 둔 줄)은 찾지 못했다는 글입니다. 가르지 못한 묶음이 있으면 "찾지 못했을 수 있음"입니다.
fn deploy_row(deploy: &DeploySection, row: &DeployedProject, now: DateTime<Utc>) -> String {
    let name = &row.name;
    if deploy.is_current(row) {
        let mut line = format!("{name}: {}", compare_text(&row.compare));
        if let Some(commit) = row.commit.short_with_source() {
            line.push_str(&format!(" · 반영 {commit}"));
        }
        if row.commit.partial {
            line.push_str(" · 일부 컨테이너에서만 읽음");
        }
        line.push_str(&format!(" · 컨테이너 {}개", row.containers.len()));
        return line;
    }
    let seen = row.last_seen_at.map(|t| time_ago(t, now));
    if deploy.unsorted == 0 {
        let mut line = format!("{name}: 이 서버에서 찾지 못함");
        if let Some(seen) = seen {
            line.push_str(&format!(" (마지막으로 본 때 {seen})"));
        }
        line
    } else {
        let mut line = format!(
            "{name}: 이 서버에서 찾지 못했을 수 있음 (가르지 못한 묶음 {}개",
            deploy.unsorted
        );
        if let Some(seen) = seen {
            line.push_str(&format!(", 마지막으로 본 때 {seen}"));
        }
        line.push(')');
        line
    }
}

// 장비 줄 아래에 잇는 떠 있는 것의 줄들입니다. 첫 줄과, 읽어 둔 결과가 있으면 프로젝트마다 한 줄(보고서의 차례)이고 줄마다 앞에 빈칸 둘을 붙입니다.
// 등록하지 않은 것은 첫 줄에 수만 적고 줄은 적지 않습니다.
fn deploy_lines(deploy: &DeploySection, now: DateTime<Utc>) -> Vec<String> {
    let mut lines = vec![format!("  {}", deploy_head(deploy, now))];
    // 읽어 둔 결과가 없는 칸의 줄은 읽은 적이 없는 값이라 적지 않습니다.
    if deploy.read_at.is_some() {
        for row in &deploy.projects {
            lines.push(format!("  {}", deploy_row(deploy, row, now)));
        }
    }
    lines
}

// 보고서를 글로 만듭니다. 첫 줄은 등급별 개수, 조회 기록이 있으면 그다음 줄에 조회 줄,
// 그다음은 점검한 프로젝트마다 무엇을 읽었는지 한 줄씩(이름 순, 점검하지 못한 줄은 빼고),
// 그다음은 장비 구역마다 한 줄씩(보고서의 차례)과 떠 있는 것을 읽는 구역이면 그 아래에 두 칸 들인 떠 있는 것의 줄,
// 그다음은 등급 높은 순 → id 순 목록입니다.
// 지난 결과 표시가 붙은 프로그램 결과와 떠 있는 것의 결과(deploy.*)는 줄 끝에 ` (지난 결과)`를 붙입니다. report는 경고를 찍지 않으므로
// 장비 줄과 이 표시가 닿지 못한 장비를 알립니다. now는 받아 온 지 며칠인지와 장비 줄·떠 있는 것의 줄의 때를 셀 때 씁니다.
pub fn render_text(report: &Report, now: DateTime<Utc>) -> String {
    let count = |severity: Severity| {
        report
            .findings
            .iter()
            .filter(|f| f.severity == severity)
            .count()
    };
    let mut text = format!(
        "urgent {} · high {} · medium {} · low {}",
        count(Severity::Urgent),
        count(Severity::High),
        count(Severity::Medium),
        count(Severity::Low)
    );
    if !report.lookups.is_empty() {
        text.push('\n');
        text.push_str(&lookups_line(&report.lookups));
    }
    let mut projects: Vec<&ProjectSummary> = report.projects.iter().collect();
    projects.sort_by(|a, b| a.name.cmp(&b.name));
    for line in projects.iter().filter_map(|p| read_line(p, now)) {
        text.push('\n');
        text.push_str(&line);
    }
    // 구역은 보고서에 설정의 장비 순서로 들어 있어 다시 놓지 않습니다.
    for section in &report.devices {
        text.push('\n');
        text.push_str(&device_line(section, now));
        // 떠 있는 것을 읽는 서버면 장비 줄 아래에 두 칸 들인 그 줄들을 잇습니다. deploy가 없는 구역은 장비 줄뿐입니다.
        if let Some(deploy) = &section.deploy {
            for line in deploy_lines(deploy, now) {
                text.push('\n');
                text.push_str(&line);
            }
        }
    }

    // 원본 순서를 건드리지 않도록 참조 목록을 만들어 정렬합니다.
    let mut findings: Vec<&Finding> = report.findings.iter().collect();
    findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
    for f in findings {
        // 장비(host)가 있으면 `{장비}/{이름}`, 없으면 이름만 씁니다. (프로젝트 결과는 프로젝트 이름, 플러그인 결과는 `{장비}/{종류}/{이름}`)
        let name = match f.host.as_deref() {
            Some(host) => format!("{host}/{}", finding_name(f)),
            None => finding_name(f).to_string(),
        };
        text.push_str(&format!(
            "\n[{}] {name}  {}",
            severity_label(f.severity),
            f.title
        ));
        // 장비나 그 줄을 이번에 읽지 못해 그대로 둔 프로그램 결과와, 떠 있는 것을 이번에 확인하지 못해 그대로 둔 deploy 결과입니다.
        // 표시는 증거 끝에만 있어 줄에서는 보이지 않습니다.
        if (f.id.starts_with("program.") || f.id.starts_with("deploy.")) && is_carried(f) {
            text.push_str(" (지난 결과)");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::device::ProgramVersion;
    use crate::report::carry;
    use crate::report::tests::{
        candidate, container, linked, missing, project_summary, report_with_severities, section,
    };
    use crate::report::{CommitSource, DeployedCommit, GitSummary, SkipReason};
    use chrono::{Duration, TimeZone};

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 10, 0, 0, 0).unwrap()
    }

    // report_with_severities의 프로젝트 x(git 요약 없음)의 줄입니다.
    const ROW_X: &str = "x: 폴더 그대로";

    #[test]
    fn render_text_counts_and_orders_by_severity() {
        let text = render_text(
            &report_with_severities(&[Severity::Low, Severity::Urgent]),
            now(),
        );
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "urgent 1 · high 0 · medium 0 · low 1");
        assert_eq!(lines[1], ROW_X);
        assert!(lines[2].starts_with("[urgent]") && lines[3].starts_with("[low]"));
    }

    fn status(source: &str, ok: bool, error: Option<&str>) -> LookupStatus {
        LookupStatus {
            source: source.to_string(),
            ok,
            error: error.map(str::to_string),
            at: chrono::Utc::now(),
            cached: false,
        }
    }

    #[test]
    fn render_text_puts_lookup_line_after_the_header() {
        let mut report = report_with_severities(&[Severity::Low]);
        report.lookups = vec![
            status("endoflife", true, None),
            status("osv", true, None),
            status("kev", false, Some("응답 오류 (500)")),
            status("npm", false, Some(crate::net::OFFLINE_ERROR)),
            LookupStatus {
                cached: true,
                ..status("epss", true, None)
            },
        ];
        let text = render_text(&report, now());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "urgent 0 · high 0 · medium 0 · low 1");
        assert_eq!(
            lines[1],
            "조회: endoflife ok · osv ok · kev 실패 · npm 오프라인 · epss 캐시"
        );
        assert_eq!(lines[2], ROW_X);
        assert!(lines[3].starts_with("[low]"));
        // 조회 기록이 없으면 줄을 만들지 않습니다.
        report.lookups.clear();
        assert!(!render_text(&report, now()).contains("조회:"));
    }

    // 프로젝트 줄 하나입니다. git 요약이 있으면 답니다.
    fn row(name: &str, git: Option<GitSummary>) -> ProjectSummary {
        ProjectSummary {
            git,
            ..project_summary(name, now())
        }
    }

    // 가지 release, 짧은 커밋 a1b2c3d를 읽은 git 요약입니다.
    fn read(from: ReadFrom, fetched_at: Option<DateTime<Utc>>) -> GitSummary {
        GitSummary {
            branch: Some("release".to_string()),
            head: Some("a1b2c3d".to_string()),
            remotes: Vec::new(),
            last_commit_at: None,
            from,
            fetched_at,
        }
    }

    fn days_ago(days: i64) -> Option<DateTime<Utc>> {
        Some(now() - Duration::days(days))
    }

    // 조회 줄 뒤, 결과 줄 앞에 점검한 프로젝트마다 무엇을 읽었는지 한 줄씩 씁니다. 이름 순이고, 점검하지 못한 줄은 쓰지 않습니다.
    #[test]
    fn the_text_says_what_was_read_for_each_project() {
        let mut report = report_with_severities(&[Severity::Low]);
        report.lookups = vec![status("osv", true, None)];
        report.projects = vec![
            row("demo-tool", None),
            row("demo-shop", Some(read(ReadFrom::RemoteBase, days_ago(9)))),
            ProjectSummary {
                skipped: Some(SkipReason::BaseNotFetched),
                ..row("demo-gone", None)
            },
            row("demo-notes", Some(read(ReadFrom::Folder, None))),
        ];
        let text = render_text(&report, now());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[..5],
            [
                "urgent 0 · high 0 · medium 0 · low 1",
                "조회: osv ok",
                "demo-notes: 폴더 그대로 (기준 가지를 알 수 없습니다. 기준 가지를 적으세요)",
                "demo-shop: 기준 release · a1b2c3d · 받아 둔 지 9일",
                "demo-tool: 폴더 그대로",
            ]
        );
        assert!(lines[5].starts_with("[low]"), "{text}");
        assert_eq!(lines.len(), 6, "{text}");

        // 받아 온 때에 따라 붙는 글입니다. 꼭 7일은 붙지 않고, 받아 온 때는 받아 둔 원격 가지에만 봅니다.
        let mut line = |git: GitSummary| {
            report.projects = vec![row("demo-shop", Some(git))];
            render_text(&report, now())
                .lines()
                .nth(2)
                .unwrap()
                .to_string()
        };
        assert_eq!(
            line(read(ReadFrom::RemoteBase, days_ago(8))),
            "demo-shop: 기준 release · a1b2c3d · 받아 둔 지 8일"
        );
        assert_eq!(
            line(read(ReadFrom::RemoteBase, days_ago(7))),
            "demo-shop: 기준 release · a1b2c3d"
        );
        assert_eq!(
            line(read(ReadFrom::RemoteBase, None)),
            "demo-shop: 기준 release · a1b2c3d · 받아 온 때를 알 수 없음"
        );
        assert_eq!(
            line(read(ReadFrom::LocalBase, None)),
            "demo-shop: 기준 release · a1b2c3d"
        );
        assert_eq!(
            line(read(ReadFrom::LocalBase, days_ago(30))),
            "demo-shop: 기준 release · a1b2c3d"
        );
    }

    #[test]
    fn render_text_names_findings_by_host_and_name() {
        use crate::model::{Category, Menu, Scope};
        let now = chrono::Utc::now();
        let make = |id: &str| {
            Finding::new(
                id,
                Scope::Company,
                Menu::Program,
                Severity::Medium,
                Category::Version,
                "제목",
                now,
            )
        };
        // 장비(host)가 있으면 `{host}/{이름}`
        let mut program = make("program.eol:demo-mac/node");
        program.host = Some("demo-mac".to_string());
        // 플러그인 결과는 host(장비)와 project(가리킴 `<종류>/<이름>`)가 있어 `{장비}/{종류}/{이름}`
        let mut plugin = make("plugin.dirty:demo-mac/tool/tool-a");
        plugin.host = Some("demo-mac".to_string());
        plugin.project = Some("tool/tool-a".to_string());
        let project = make("git.token-in-remote:demo-api").with_project("demo-api");
        // 장비도 이름도 없으면 id 끝 조각
        let lookup = make("lookup.failed:osv");
        let mut report = report_with_severities(&[]);
        report.findings = vec![program, plugin, project, lookup];
        let text = render_text(&report, now);
        assert!(text.contains("\n[medium] demo-mac/node  제목"), "{text}");
        assert!(
            text.contains("\n[medium] demo-mac/tool/tool-a  제목"),
            "{text}"
        );
        assert!(text.contains("\n[medium] demo-api  제목"), "{text}");
        assert!(text.contains("\n[medium] osv  제목"), "{text}");
    }

    // 플러그인 결과의 줄은 `{장비}/{종류}/{이름}`입니다. 규칙(plugin_findings)이 만든 결과를 그대로 씁니다.
    #[test]
    fn render_text_names_plugin_findings_by_device_and_item() {
        use crate::config::ItemKind;
        use crate::model::Scope;
        use crate::plugins::{PluginStatus, UpstreamState};
        use crate::rules::plugin::plugin_findings;
        let mut row = PluginStatus::empty("demo-tools", ItemKind::Tool, Scope::Personal);
        row.device = "demo-mac".to_string();
        row.found = true;
        row.upstream = UpstreamState::Behind;
        let mut report = report_with_severities(&[]);
        report.findings = plugin_findings(&[row], now());
        let text = render_text(&report, now());
        assert!(
            text.contains("\n[low] demo-mac/tool/demo-tools  원본에 새 버전이 있음"),
            "{text}"
        );
    }

    // 프로그램 결과의 이름은 id(`program.<규칙>:<장비>/<이름>`)에서 장비 뒤 전부입니다.
    // 지난 설정에서 옮겨 온 프로그램은 이름에 `/`나 `:`가 있을 수 있습니다.
    #[test]
    fn program_names_with_a_slash_or_a_colon_are_printed_whole() {
        use crate::model::{Category, Menu, Scope};
        let now = chrono::Utc::now();
        let program = |id: &str| {
            let mut f = Finding::new(
                id,
                Scope::Personal,
                Menu::Program,
                Severity::Medium,
                Category::Version,
                "제목",
                now,
            );
            f.host = Some("demo mac".to_string());
            f
        };
        let mut report = report_with_severities(&[]);
        report.findings = vec![
            program("program.outdated:demo mac/team/alpha"),
            program("program.outdated:demo mac/other/alpha"),
            program("program.eol:demo mac/x:y"),
        ];
        let text = render_text(&report, now);
        assert!(
            text.contains("\n[medium] demo mac/team/alpha  제목"),
            "{text}"
        );
        assert!(
            text.contains("\n[medium] demo mac/other/alpha  제목"),
            "{text}"
        );
        assert!(text.contains("\n[medium] demo mac/x:y  제목"), "{text}");
    }

    // 상태마다 한 줄입니다. 이름은 demo-0, demo-1, … 이고 버전은 없습니다.
    // (읽은 줄 수를 버전이 아니라 상태로 세는지 보려고 버전을 비워 둡니다)
    fn rows(statuses: &[ProgramStatus]) -> Vec<ProgramVersion> {
        statuses
            .iter()
            .enumerate()
            .map(|(i, status)| ProgramVersion::new(&format!("demo-{i}"), *status))
            .collect()
    }

    // 닿지 못했거나 읽지 못한 구역입니다. last는 지난번에 읽은 때이고, None이면 읽어 둔 것이 없습니다.
    fn not_read(
        name: &str,
        tried: DateTime<Utc>,
        state: DeviceState,
        reason: DeviceReason,
        last: Option<DateTime<Utc>>,
    ) -> DeviceSection {
        DeviceSection {
            checked_at: last,
            ..DeviceSection::not_read(name, tried, state, reason)
        }
    }

    // 구역 하나만 든 보고서를 글로 만들어 장비 줄을 꺼냅니다.
    fn line_of(section: DeviceSection) -> String {
        let mut report = report_with_severities(&[]);
        report.devices = vec![section];
        let text = render_text(&report, now());
        let line = text.lines().find(|l| l.starts_with("장비 "));
        line.unwrap_or_else(|| panic!("장비 줄이 없습니다: {text}"))
            .to_string()
    }

    // 떠 있는 것의 시험이 쓰는 때입니다. 보고서 쪽 도우미(section, linked, missing)가 칸에 적은 때를 글자로 적지 않고 꺼냅니다.
    fn deploy_now() -> DateTime<Utc> {
        section(Vec::new()).tried_at
    }

    // 본보기의 장비 줄 `장비 demo-home: 프로그램 2개 읽음 (방금)`이 되는, at에 읽은 구역입니다.
    fn home_read(at: DateTime<Utc>) -> DeviceSection {
        DeviceSection::read(
            "demo-home",
            at,
            None,
            rows(&[ProgramStatus::Latest, ProgramStatus::Latest]),
        )
    }

    // 구역에 떠 있는 것의 칸을 붙입니다.
    fn with_deploy(device: DeviceSection, deploy: DeploySection) -> DeviceSection {
        DeviceSection {
            deploy: Some(deploy),
            ..device
        }
    }

    // 칸을 last에 읽은 것으로 바꿉니다. 읽은 때와, 이은 방법이 있는 줄의 마지막으로 본 때를 last로 둡니다(해 본 때는 그대로입니다).
    fn aged(mut deploy: DeploySection, last: DateTime<Utc>) -> DeploySection {
        deploy.read_at = Some(last);
        for row in &mut deploy.projects {
            if row.linked_by.is_some() {
                row.last_seen_at = Some(last);
            }
        }
        deploy
    }

    // 구역 하나만 든 보고서를 at에 글로 만들어 장비 줄부터 끝까지를 꺼냅니다. 결과가 없는 보고서라 그 구역의 줄 모두입니다.
    fn device_block(device: DeviceSection, at: DateTime<Utc>) -> Vec<String> {
        let mut report = report_with_severities(&[]);
        report.devices = vec![device];
        let text = render_text(&report, at);
        let block: Vec<String> = text
            .lines()
            .skip_while(|l| !l.starts_with("장비 "))
            .map(str::to_string)
            .collect();
        assert!(!block.is_empty(), "장비 줄이 없습니다: {text}");
        block
    }

    // 본보기의 읽은 구역에 deploy를 붙여 떠 있는 것의 첫 줄(들인 채)을 꺼냅니다.
    fn head_of(deploy: DeploySection, at: DateTime<Utc>) -> String {
        let block = device_block(with_deploy(home_read(at), deploy), at);
        assert!(block.len() > 1, "떠 있는 것의 줄이 없습니다: {block:?}");
        block[1].clone()
    }

    // 줄 하나만 든 읽은 칸을 at에 적어 그 프로젝트 줄(들인 채)을 꺼냅니다.
    fn row_of(row: DeployedProject, at: DateTime<Utc>) -> String {
        let block = device_block(with_deploy(home_read(at), section(vec![row])), at);
        assert_eq!(block.len(), 3, "{block:?}");
        block[2].clone()
    }

    // 본보기의 demo-blog 줄을 짓습니다. 기준 가지보다 3커밋 뒤이고 이미지 라벨에서 읽었으며 컨테이너가 둘입니다.
    fn demo_blog() -> DeployedProject {
        let mut row = linked("demo-blog");
        row.commit.value = Some("4f2a9c1".to_string());
        row.compare = compare_of(
            CompareResult::Behind,
            None,
            Some("main"),
            Some("a1b2c3d"),
            Some(3),
            Some(0),
        );
        row.containers.push(container("demo-blog-db-1"));
        row
    }

    // 본보기의 demo-api 줄을 짓습니다. 서버 폴더에서 읽은 커밋이 기준 가지와 같고 컨테이너가 하나입니다.
    fn demo_api() -> DeployedProject {
        let mut row = linked("demo-api");
        row.commit = DeployedCommit {
            value: Some("9e8d7c6".to_string()),
            source: CommitSource::ServerFolder,
            partial: false,
        };
        row.compare.base_commit = Some("9e8d7c6".to_string());
        row
    }

    // 본보기의 demo-wiki 줄을 짓습니다. 서버에서 찾지 못했고 본 적도 없는 줄입니다.
    fn demo_wiki() -> DeployedProject {
        missing("demo-wiki", None)
    }

    // 받은 값을 칸마다 그대로 넣은 견준 끝을 짓습니다.
    fn compare_of(
        result: CompareResult,
        reason: Option<CompareReason>,
        base: Option<&str>,
        base_commit: Option<&str>,
        behind: Option<u32>,
        ahead: Option<u32>,
    ) -> DeployCompare {
        DeployCompare {
            result,
            reason,
            base: base.map(str::to_string),
            base_commit: base_commit.map(str::to_string),
            behind,
            ahead,
        }
    }

    // [Q1] 읽은 떠 있는 것은 장비 줄 아래에 두 칸 들여 첫 줄과 프로젝트마다 한 줄을 잇습니다(설계의 본보기, 가르지 못한 묶음이 하나).
    // 이어진 줄은 견준 글·반영된 커밋·컨테이너 수이고, 등록하지 않은 것은 첫 줄에 수만 적고 줄은 적지 않습니다.
    #[test]
    fn a_read_deploy_prints_its_head_and_a_line_for_each_project() {
        let at = deploy_now();
        let mut deploy = section(vec![demo_blog(), demo_api(), demo_wiki()]);
        deploy.unsorted = 1;
        deploy.unregistered = vec![
            candidate("demo-stack-a", &[]),
            candidate("demo-stack-b", &[]),
        ];
        assert_eq!(
            device_block(with_deploy(home_read(at), deploy), at),
            [
                "장비 demo-home: 프로그램 2개 읽음 (방금)",
                "  떠 있는 프로젝트 2개 · 찾지 못했을 수 있음 1 · 등록하지 않은 것 2 · 가르지 못한 묶음 1 (방금)",
                "  demo-blog: 3커밋 뒤 (main a1b2c3d) · 반영 4f2a9c1 (이미지 라벨) · 컨테이너 2개",
                "  demo-api: 같음 (main 9e8d7c6) · 반영 9e8d7c6 (서버 폴더, 도는 것과 다를 수 있음) · 컨테이너 1개",
                "  demo-wiki: 이 서버에서 찾지 못했을 수 있음 (가르지 못한 묶음 1개)",
            ]
        );
    }

    // [Q1] 가르지 못한 묶음이 없으면 첫 줄은 `찾지 못함`이고 못 찾은 줄은 `이 서버에서 찾지 못함`입니다.
    // 가르지 못한 묶음의 마디는 붙지 않습니다.
    #[test]
    fn without_unsorted_bundles_the_head_and_the_missing_line_say_not_found() {
        let at = deploy_now();
        let mut deploy = section(vec![demo_blog(), demo_api(), demo_wiki()]);
        deploy.unregistered = vec![
            candidate("demo-stack-a", &[]),
            candidate("demo-stack-b", &[]),
        ];
        assert_eq!(
            device_block(with_deploy(home_read(at), deploy), at),
            [
                "장비 demo-home: 프로그램 2개 읽음 (방금)",
                "  떠 있는 프로젝트 2개 · 찾지 못함 1 · 등록하지 않은 것 2 (방금)",
                "  demo-blog: 3커밋 뒤 (main a1b2c3d) · 반영 4f2a9c1 (이미지 라벨) · 컨테이너 2개",
                "  demo-api: 같음 (main 9e8d7c6) · 반영 9e8d7c6 (서버 폴더, 도는 것과 다를 수 있음) · 컨테이너 1개",
                "  demo-wiki: 이 서버에서 찾지 못함",
            ]
        );
    }

    // 이번에 떠 있는 것을 읽지 못한 칸은 첫 줄에 해 본 때와 까닭, 지난번에 읽은 때를 적고
    // 그 아래에 지난번에 읽은 프로젝트 줄을 그대로 잇습니다(설계의 본보기).
    #[test]
    fn an_unread_deploy_keeps_the_last_list_under_the_reason() {
        let at = deploy_now();
        let last = at - Duration::days(2);
        let mut deploy = aged(section(vec![demo_blog()]), last);
        deploy.state = DeployState::NoPermission;
        assert_eq!(
            device_block(with_deploy(home_read(at), deploy), at),
            [
                "장비 demo-home: 프로그램 2개 읽음 (방금)",
                "  떠 있는 것: 읽지 못함 (방금, 그 계정으로는 docker를 쓸 권한이 없습니다) · 지난 결과는 2일 전",
                "  demo-blog: 3커밋 뒤 (main a1b2c3d) · 반영 4f2a9c1 (이미지 라벨) · 컨테이너 2개",
            ]
        );
    }

    // 닿지 못한 장비는 지난번에 읽은 떠 있는 것을 읽은 꼴 그대로 적고, 첫 줄의 때가 지난번에 읽은 때입니다(설계의 본보기).
    #[test]
    fn an_unreachable_device_prints_the_last_deploy_in_the_read_shape() {
        let at = deploy_now();
        let last = at - Duration::days(2);
        let deploy = aged(section(vec![demo_blog()]), last);
        let device = not_read(
            "demo-home",
            at,
            DeviceState::Unreachable,
            DeviceReason::Timeout,
            Some(last),
        );
        assert_eq!(
            device_block(with_deploy(device, deploy), at),
            [
                "장비 demo-home: 닿지 못함 (방금, 시간 안에 답이 없었습니다) · 지난 결과는 2일 전",
                "  떠 있는 프로젝트 1개 (2일 전)",
                "  demo-blog: 3커밋 뒤 (main a1b2c3d) · 반영 4f2a9c1 (이미지 라벨) · 컨테이너 2개",
            ]
        );
    }

    // [Q1] 가린 컨테이너의 수는 0이 아닐 때만 첫 줄의 때 앞에 붙습니다. 읽지 못한 첫 줄에는 지난 결과가 있을 때만 끝에 붙습니다.
    // 붙는 마디 다섯이 모두 있으면 찾지 못함 → 등록하지 않은 것 → 가르지 못한 묶음 → 가린 컨테이너 → 때의 차례입니다.
    #[test]
    fn withheld_containers_show_on_the_head_only_when_there_are_some() {
        let at = deploy_now();
        let last = at - Duration::days(2);

        let mut some = section(vec![demo_blog()]);
        some.withheld = 3;
        assert_eq!(
            head_of(some, at),
            "  떠 있는 프로젝트 1개 · 가린 컨테이너 3 (방금)"
        );

        let none = section(vec![demo_blog()]);
        assert_eq!(head_of(none, at), "  떠 있는 프로젝트 1개 (방금)");

        let mut all = section(vec![demo_blog(), demo_wiki()]);
        all.unsorted = 2;
        all.unregistered = vec![candidate("demo-stack-a", &[])];
        all.withheld = 3;
        assert_eq!(
            head_of(all, at),
            "  떠 있는 프로젝트 1개 · 찾지 못했을 수 있음 1 · 등록하지 않은 것 1 · 가르지 못한 묶음 2 · 가린 컨테이너 3 (방금)"
        );

        let mut unread = aged(section(vec![demo_blog()]), last);
        unread.state = DeployState::NoDaemon;
        unread.withheld = 3;
        assert_eq!(
            head_of(unread.clone(), at),
            "  떠 있는 것: 읽지 못함 (방금, docker가 켜져 있지 않습니다) · 지난 결과는 2일 전 · 가린 컨테이너 3"
        );

        unread.read_at = None;
        assert_eq!(
            head_of(unread, at),
            "  떠 있는 것: 읽지 못함 (방금, docker가 켜져 있지 않습니다) · 읽어 둔 결과 없음"
        );
    }

    // 읽어 둔 결과가 없는 칸은 첫 줄이 ` · 읽어 둔 결과 없음`으로 끝나고, 칸에 줄이 남아 있어도 프로젝트 줄을 적지 않습니다.
    #[test]
    fn an_unread_deploy_with_nothing_read_before_ends_the_head() {
        let at = deploy_now();
        let mut deploy = section(vec![demo_blog()]);
        deploy.state = DeployState::Timeout;
        deploy.tried_at = at - Duration::minutes(5);
        deploy.read_at = None;
        assert_eq!(
            device_block(with_deploy(home_read(at), deploy), at),
            [
                "장비 demo-home: 프로그램 2개 읽음 (방금)",
                "  떠 있는 것: 읽지 못함 (5분 전, 시간 안에 다 읽지 못했습니다) · 읽어 둔 결과 없음",
            ]
        );
    }

    // 읽지 못한 아홉 끝마다 첫 줄에 쓰는 까닭의 글입니다. 글은 문장에서 만들어 견주지 않고 그대로 적습니다.
    #[test]
    fn each_deploy_state_gives_its_sentence_without_the_period() {
        let at = deploy_now();
        for (state, brief) in [
            (
                DeployState::NoDocker,
                "그 서버에서 docker 명령을 찾지 못했습니다",
            ),
            (
                DeployState::NoPath,
                "셸의 PATH를 읽지 못해 docker를 찾지 못했습니다",
            ),
            (
                DeployState::NoPermission,
                "그 계정으로는 docker를 쓸 권한이 없습니다",
            ),
            (DeployState::NoDaemon, "docker가 켜져 있지 않습니다"),
            (DeployState::Failed, "docker 명령이 실패했습니다"),
            (DeployState::Timeout, "시간 안에 다 읽지 못했습니다"),
            (DeployState::Cut, "답이 중간에 끊겨 다 읽지 못했습니다"),
            (
                DeployState::TooMany,
                "컨테이너가 너무 많아 다 읽지 못했습니다",
            ),
            (DeployState::Unknown, "읽지 못한 까닭을 알 수 없습니다"),
        ] {
            assert_eq!(state.brief(), brief, "{state:?}");
            let mut deploy = section(Vec::new());
            deploy.state = state;
            deploy.read_at = None;
            assert_eq!(
                head_of(deploy, at),
                format!("  떠 있는 것: 읽지 못함 (방금, {brief}) · 읽어 둔 결과 없음"),
                "{state:?}"
            );
        }
    }

    // 지난 줄을 그대로 둔 줄과 마지막으로 본 때가 없는 이어진 줄은 이번에 이어진 줄이 아니라 못 찾은 줄로 세고 그 꼴로 적습니다.
    #[test]
    fn a_row_kept_from_the_last_check_is_counted_and_printed_as_missing() {
        let at = deploy_now();
        let last = at - Duration::days(2);
        let mut kept = demo_blog();
        kept.last_seen_at = Some(last);
        let mut timeless = linked("demo-wiki");
        timeless.last_seen_at = None;
        let mut deploy = section(vec![kept, timeless, demo_api()]);
        deploy.unsorted = 1;
        assert_eq!(
            device_block(with_deploy(home_read(at), deploy), at),
            [
                "장비 demo-home: 프로그램 2개 읽음 (방금)",
                "  떠 있는 프로젝트 1개 · 찾지 못했을 수 있음 2 · 가르지 못한 묶음 1 (방금)",
                "  demo-blog: 이 서버에서 찾지 못했을 수 있음 (가르지 못한 묶음 1개, 마지막으로 본 때 2일 전)",
                "  demo-wiki: 이 서버에서 찾지 못했을 수 있음 (가르지 못한 묶음 1개)",
                "  demo-api: 같음 (main 9e8d7c6) · 반영 9e8d7c6 (서버 폴더, 도는 것과 다를 수 있음) · 컨테이너 1개",
            ]
        );
    }

    // 못 찾은 줄은 마지막으로 본 때가 있으면 괄호에 적고, 없으면 괄호 없이 끝납니다.
    #[test]
    fn a_missing_line_tells_when_the_project_was_last_seen() {
        let at = deploy_now();
        let last = at - Duration::days(2);
        let deploy = section(vec![missing("demo-blog", Some(last)), demo_wiki()]);
        assert_eq!(
            device_block(with_deploy(home_read(at), deploy), at),
            [
                "장비 demo-home: 프로그램 2개 읽음 (방금)",
                "  떠 있는 프로젝트 0개 · 찾지 못함 2 (방금)",
                "  demo-blog: 이 서버에서 찾지 못함 (마지막으로 본 때 2일 전)",
                "  demo-wiki: 이 서버에서 찾지 못함",
            ]
        );
    }

    // read인데 읽은 때가 없는 맞지 않는 칸(손으로 고친 보고서)은 까닭을 알 수 없는 읽지 못함으로 적고,
    // 프로젝트 줄도 가린 컨테이너의 수도 적지 않습니다.
    #[test]
    fn a_read_state_without_a_read_time_is_printed_as_unread() {
        let at = deploy_now();
        let mut deploy = section(vec![demo_blog()]);
        deploy.read_at = None;
        deploy.withheld = 3;
        assert_eq!(
            device_block(with_deploy(home_read(at), deploy), at),
            [
                "장비 demo-home: 프로그램 2개 읽음 (방금)",
                "  떠 있는 것: 읽지 못함 (방금, 읽지 못한 까닭을 알 수 없습니다) · 읽어 둔 결과 없음",
            ]
        );
    }

    // 견준 끝의 글은 화면의 견줌 칸과 같은 글이라, 화면 쪽 시험이 이 표와 같은 글을 봅니다.
    // 괄호에는 있는 값만 적고, 견주지 못한 두 끝은 제 끝의 까닭에만 괄호를 달며 기준 가지를 적지 않습니다.
    #[test]
    fn compare_text_follows_the_screen_table() {
        use CompareReason::*;
        use CompareResult::*;
        let b = (Some("main"), Some("a1b2c3d"));
        let cases = [
            (
                compare_of(Same, None, b.0, b.1, Some(0), Some(0)),
                "같음 (main a1b2c3d)",
            ),
            (
                compare_of(Same, None, None, Some("a1b2c3d"), Some(0), Some(0)),
                "같음 (a1b2c3d)",
            ),
            (
                compare_of(Same, None, Some("main"), None, Some(0), Some(0)),
                "같음 (main)",
            ),
            (compare_of(Same, None, None, None, Some(0), Some(0)), "같음"),
            (
                compare_of(Behind, None, b.0, b.1, Some(3), Some(0)),
                "3커밋 뒤 (main a1b2c3d)",
            ),
            (
                compare_of(Behind, None, b.0, b.1, None, Some(0)),
                "뒤처짐 (main a1b2c3d)",
            ),
            (
                compare_of(Ahead, None, b.0, b.1, Some(0), Some(2)),
                "2커밋 앞 (main a1b2c3d)",
            ),
            (
                compare_of(Ahead, None, b.0, b.1, Some(0), None),
                "앞섬 (main a1b2c3d)",
            ),
            (
                compare_of(Diverged, None, b.0, b.1, Some(3), Some(2)),
                "갈라짐 (main a1b2c3d · 앞 2, 뒤 3)",
            ),
            (
                compare_of(Diverged, None, b.0, b.1, None, Some(2)),
                "갈라짐 (main a1b2c3d)",
            ),
            (
                compare_of(Diverged, None, None, None, Some(3), Some(2)),
                "갈라짐 (앞 2, 뒤 3)",
            ),
            (
                compare_of(Diverged, None, None, None, Some(3), None),
                "갈라짐",
            ),
            (
                compare_of(MissingCommit, None, b.0, b.1, None, None),
                "system-ops를 켠 장비에 없는 커밋 (main a1b2c3d). 받아 온 뒤 다시 점검하세요",
            ),
            (
                compare_of(MissingCommit, None, Some("main"), None, None, None),
                "system-ops를 켠 장비에 없는 커밋 (main). 받아 온 뒤 다시 점검하세요",
            ),
            (
                compare_of(MissingCommit, None, None, None, None, None),
                "system-ops를 켠 장비에 없는 커밋. 받아 온 뒤 다시 점검하세요",
            ),
            (
                compare_of(NotComparable, Some(NoFolder), b.0, b.1, None, None),
                "견줄 수 없음 (system-ops를 켠 장비에 폴더 없음)",
            ),
            (
                compare_of(NotComparable, Some(NoBase), None, None, None, None),
                "견줄 수 없음 (기준 가지 없음)",
            ),
            (
                compare_of(NotComparable, Some(NotRead), None, None, None, None),
                "견줄 수 없음 (이번 점검에서 프로젝트를 읽지 못함)",
            ),
            (
                compare_of(NotComparable, Some(Ambiguous), None, None, None, None),
                "견줄 수 없음 (짧은 커밋이 여럿에 맞음)",
            ),
            (
                compare_of(NotComparable, Some(Shallow), None, None, None, None),
                "견줄 수 없음 (system-ops를 켠 장비의 저장소가 얕은 복제)",
            ),
            (
                compare_of(NotComparable, None, None, None, None, None),
                "견줄 수 없음",
            ),
            (
                compare_of(NotComparable, Some(Other), None, None, None, None),
                "견줄 수 없음",
            ),
            (
                compare_of(NotComparable, Some(NoCommit), None, None, None, None),
                "견줄 수 없음",
            ),
            (
                compare_of(Unknown, Some(NoCommit), None, None, None, None),
                "알 수 없음 (반영된 커밋을 알 수 없음)",
            ),
            (
                compare_of(Unknown, Some(MixedCommits), None, None, None, None),
                "알 수 없음 (컨테이너마다 커밋이 다름)",
            ),
            (
                compare_of(Unknown, Some(GitFailed), None, None, None, None),
                "알 수 없음 (system-ops를 켠 장비의 git이 답하지 못함)",
            ),
            (
                compare_of(Unknown, Some(FolderUnread), None, None, None, None),
                "알 수 없음 (서버 폴더를 읽지 못함)",
            ),
            (
                compare_of(Unknown, None, b.0, b.1, None, None),
                "알 수 없음",
            ),
            (
                compare_of(Unknown, Some(Other), b.0, b.1, None, None),
                "알 수 없음",
            ),
            (
                compare_of(Unknown, Some(NoFolder), b.0, b.1, None, None),
                "알 수 없음",
            ),
        ];
        assert_eq!(cases.len(), 30);
        for (c, text) in cases {
            assert_eq!(compare_text(&c), text, "{c:?}");
        }
    }

    // 이어진 줄은 반영된 커밋을 알 때만 ` · 반영 …`을, 일부 컨테이너에서만 읽었을 때만 ` · 일부 컨테이너에서만 읽음`을 붙입니다.
    // 커밋은 앞 7자이고 근원의 글이 없는 근원(mixed)은 괄호 없이 적으며, 같음에도 근원의 글이 붙습니다.
    #[test]
    fn a_row_adds_the_commit_and_the_partial_words_only_when_known() {
        let at = deploy_now();

        let mut unknown = demo_blog();
        unknown.commit.value = None;
        unknown.commit.source = CommitSource::Unknown;
        assert_eq!(
            row_of(unknown, at),
            "  demo-blog: 3커밋 뒤 (main a1b2c3d) · 컨테이너 2개"
        );

        let mut partial = demo_blog();
        partial.commit.partial = true;
        assert_eq!(
            row_of(partial, at),
            "  demo-blog: 3커밋 뒤 (main a1b2c3d) · 반영 4f2a9c1 (이미지 라벨) · 일부 컨테이너에서만 읽음 · 컨테이너 2개"
        );

        let mut tag = demo_blog();
        tag.commit.source = CommitSource::ImageTag;
        assert_eq!(
            row_of(tag, at),
            "  demo-blog: 3커밋 뒤 (main a1b2c3d) · 반영 4f2a9c1 (이미지 꼬리표) · 컨테이너 2개"
        );

        let mut mixed = demo_blog();
        mixed.commit.source = CommitSource::Mixed;
        assert_eq!(
            row_of(mixed, at),
            "  demo-blog: 3커밋 뒤 (main a1b2c3d) · 반영 4f2a9c1 · 컨테이너 2개"
        );

        let mut long = demo_blog();
        long.commit.value = Some(format!("4f2a9c1{}", "0".repeat(33)));
        assert_eq!(
            row_of(long, at),
            "  demo-blog: 3커밋 뒤 (main a1b2c3d) · 반영 4f2a9c1 (이미지 라벨) · 컨테이너 2개"
        );

        assert_eq!(
            row_of(demo_api(), at),
            "  demo-api: 같음 (main 9e8d7c6) · 반영 9e8d7c6 (서버 폴더, 도는 것과 다를 수 있음) · 컨테이너 1개"
        );
    }

    // [Q1] 떠 있는 것의 줄은 제 장비 줄 바로 아래에 오고, 다음 장비의 줄과 결과 줄은 그 뒤에 옵니다.
    // 등록하지 않은 묶음은 첫 줄에 수만 적어 그 이름이 어느 줄에도 없습니다.
    #[test]
    fn deploy_lines_come_right_under_their_own_device_line() {
        let at = deploy_now();
        let mut deploy = section(vec![demo_blog()]);
        deploy.unregistered = vec![
            candidate("demo-stack-a", &[]),
            candidate("demo-stack-b", &[]),
        ];
        let mut report = report_with_severities(&[Severity::Low]);
        report.devices = vec![
            with_deploy(home_read(at), deploy),
            DeviceSection::read("demo-mac", at, None, Vec::new()),
        ];
        let text = render_text(&report, at);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "urgent 0 · high 0 · medium 0 · low 1",
                ROW_X,
                "장비 demo-home: 프로그램 2개 읽음 (방금)",
                "  떠 있는 프로젝트 1개 · 등록하지 않은 것 2 (방금)",
                "  demo-blog: 3커밋 뒤 (main a1b2c3d) · 반영 4f2a9c1 (이미지 라벨) · 컨테이너 2개",
                "장비 demo-mac: 프로그램 0개 읽음 (방금)",
                "[low] x  테스트 결과",
            ],
            "{text}"
        );
        assert!(!text.contains("demo-stack-"), "{text}");
    }

    // 떠 있는 것을 읽지 않는 구역의 글 출력을 못 박습니다. 읽은 구역, 닿지 못한 구역, 읽지 못한 구역이 든 보고서의 글 전체가
    // 아래 여섯 줄과 글자까지 같습니다. (장비 줄 아래에 더 붙는 줄이 없습니다)
    #[test]
    fn sections_without_deploy_print_exactly_as_before() {
        use crate::collect::device::ProgramStatus::*;
        let mut report = report_with_severities(&[Severity::Low]);
        report.devices = vec![
            DeviceSection::read(
                "demo-mac",
                now(),
                Some(ShellPath::Ok),
                rows(&[Latest, Behind, Absent]),
            ),
            not_read(
                "demo-server",
                now() - Duration::minutes(5),
                DeviceState::Unreachable,
                DeviceReason::Timeout,
                Some(now() - Duration::hours(3)),
            ),
            not_read(
                "demo-mini",
                now(),
                DeviceState::Unread,
                DeviceReason::NoAnswer,
                None,
            ),
        ];
        let text = render_text(&report, now());
        let want = [
            "urgent 0 · high 0 · medium 0 · low 1",
            "x: 폴더 그대로",
            "장비 demo-mac: 프로그램 2개 읽음 · 없음 1 (방금)",
            "장비 demo-server: 닿지 못함 (5분 전, 시간 안에 답이 없었습니다) · 지난 결과는 3시간 전",
            "장비 demo-mini: 읽지 못함 (방금, 장비에 닿았지만 점검 답을 끝까지 받지 못했습니다) · 읽어 둔 결과 없음",
            "[low] x  테스트 결과",
        ];
        assert_eq!(text, want.join("\n"));
    }

    // 프로젝트 줄 다음, 결과 줄 앞에 구역마다 한 줄을 씁니다. 이름 순으로 다시 놓지 않고 보고서의 차례를 따릅니다.
    #[test]
    fn render_text_prints_a_line_per_device_section_after_the_project_lines() {
        let mac = "장비 demo-mac: 프로그램 0개 읽음 (방금)";
        let server =
            "장비 demo-server: 닿지 못함 (방금, 시간 안에 답이 없었습니다) · 지난 결과는 3시간 전";
        let mut report = report_with_severities(&[Severity::Low]);
        report.lookups = vec![status("osv", true, None)];
        report.devices = vec![
            DeviceSection::read("demo-mac", now(), None, Vec::new()),
            not_read(
                "demo-server",
                now(),
                DeviceState::Unreachable,
                DeviceReason::Timeout,
                Some(now() - Duration::hours(3)),
            ),
        ];
        let text = render_text(&report, now());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[..5],
            [
                "urgent 0 · high 0 · medium 0 · low 1",
                "조회: osv ok",
                ROW_X,
                mac,
                server
            ],
            "{text}"
        );
        assert!(lines[5].starts_with("[low]"), "{text}");
        assert_eq!(lines.len(), 6, "{text}");

        report.devices.reverse();
        let text = render_text(&report, now());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[3..5], [server, mac], "{text}");
    }

    // 읽은 줄의 수는 없음·읽지 못함이 아닌 줄이고, 없음과 읽지 못함은 0보다 클 때만 붙습니다.
    #[test]
    fn a_read_line_counts_absent_and_unread_rows() {
        use crate::collect::device::ProgramStatus::*;
        let line = |statuses: &[ProgramStatus], at: DateTime<Utc>| {
            line_of(DeviceSection::read(
                "demo-mini",
                at,
                Some(ShellPath::Ok),
                rows(statuses),
            ))
        };
        assert_eq!(
            line(
                &[
                    Eol, Major, Behind, Latest, Unknown, Latest, Absent, Absent, Unread
                ],
                now()
            ),
            "장비 demo-mini: 프로그램 6개 읽음 · 없음 2 · 읽지 못함 1 (방금)"
        );
        assert_eq!(
            line(&[Unread], now()),
            "장비 demo-mini: 프로그램 0개 읽음 · 읽지 못함 1 (방금)"
        );
        assert_eq!(
            line(&[Absent], now()),
            "장비 demo-mini: 프로그램 0개 읽음 · 없음 1 (방금)"
        );
        assert_eq!(line(&[], now()), "장비 demo-mini: 프로그램 0개 읽음 (방금)");
        assert_eq!(
            line(&[Latest], now() - Duration::minutes(5)),
            "장비 demo-mini: 프로그램 1개 읽음 (5분 전)"
        );
    }

    // 셸의 PATH를 읽지 못했으면 때 앞에 붙고, 읽었거나 실행한 것이 없으면(null) 붙지 않습니다.
    #[test]
    fn a_path_failure_shows_before_the_time() {
        use crate::collect::device::ProgramStatus::*;
        let line = |shell_path: Option<ShellPath>| {
            line_of(DeviceSection::read(
                "demo-mini",
                now(),
                shell_path,
                rows(&[Latest, Unread, Unread]),
            ))
        };
        for failed in [ShellPath::Failed, ShellPath::Unsupported] {
            assert_eq!(
                line(Some(failed)),
                "장비 demo-mini: 프로그램 1개 읽음 · 읽지 못함 2 · PATH를 읽지 못함 (방금)",
                "{failed:?}"
            );
        }
        for fine in [Some(ShellPath::Ok), None] {
            assert_eq!(
                line(fine),
                "장비 demo-mini: 프로그램 1개 읽음 · 읽지 못함 2 (방금)",
                "{fine:?}"
            );
        }
    }

    // 닿지 못한 줄은 해 본 때와 까닭, 지난번에 읽은 때입니다. 남아 있는 지난 줄의 수는 적지 않습니다.
    #[test]
    fn an_unreachable_device_line_gives_the_reason_and_the_age_of_the_last_result() {
        assert_eq!(
            line_of(not_read(
                "demo-server",
                now() - Duration::minutes(5),
                DeviceState::Unreachable,
                DeviceReason::Timeout,
                Some(now() - Duration::hours(3))
            )),
            "장비 demo-server: 닿지 못함 (5분 전, 시간 안에 답이 없었습니다) · 지난 결과는 3시간 전"
        );
        let mut kept = not_read(
            "demo-server",
            now(),
            DeviceState::Unreachable,
            DeviceReason::Auth,
            Some(now() - Duration::days(2)),
        );
        kept.programs = rows(&[ProgramStatus::Latest]);
        assert_eq!(
            line_of(kept),
            "장비 demo-server: 닿지 못함 (방금, ssh 인증에 실패했습니다) · 지난 결과는 2일 전"
        );
    }

    // 읽어 둔 것이 없으면(checkedAt이 null) 끝이 ` · 읽어 둔 결과 없음`입니다.
    #[test]
    fn nothing_read_before_ends_the_line() {
        assert_eq!(
            line_of(not_read(
                "demo-server",
                now(),
                DeviceState::Unreachable,
                DeviceReason::Timeout,
                None
            )),
            "장비 demo-server: 닿지 못함 (방금, 시간 안에 답이 없었습니다) · 읽어 둔 결과 없음"
        );
        assert_eq!(
            line_of(not_read(
                "demo-mini",
                now(),
                DeviceState::Unread,
                DeviceReason::NoAnswer,
                None
            )),
            "장비 demo-mini: 읽지 못함 (방금, 장비에 닿았지만 점검 답을 끝까지 받지 못했습니다) · 읽어 둔 결과 없음"
        );
    }

    // 닿았지만 읽지 못한 줄은 `읽지 못함`이고, 까닭은 마침표를 뗀 문장입니다.
    // 괄호 앞에 빈칸이 없는 no-tools의 괄호는 그대로 둡니다.
    #[test]
    fn an_unread_device_line_uses_the_brief_reason() {
        let last = Some(now() - Duration::hours(3));
        assert_eq!(
            line_of(not_read(
                "demo-mini",
                now(),
                DeviceState::Unread,
                DeviceReason::NoAnswer,
                last
            )),
            "장비 demo-mini: 읽지 못함 (방금, 장비에 닿았지만 점검 답을 끝까지 받지 못했습니다) · 지난 결과는 3시간 전"
        );
        assert_eq!(
            line_of(not_read(
                "demo-mini",
                now(),
                DeviceState::Unread,
                DeviceReason::NoTools,
                last
            )),
            "장비 demo-mini: 읽지 못함 (방금, 그 장비에 점검에 필요한 기본 명령(od, tr, head)이 없습니다) · 지난 결과는 3시간 전"
        );
        assert_eq!(
            line_of(not_read(
                "demo-mac",
                now(),
                DeviceState::Unread,
                DeviceReason::NoShell,
                last
            )),
            "장비 demo-mac: 읽지 못함 (방금, /bin/sh를 실행하지 못했습니다) · 지난 결과는 3시간 전"
        );
    }

    // no-route의 문장은 괄호 안의 덧붙임을 떼고 앞 문장만 씁니다.
    #[test]
    fn no_route_uses_only_the_sentence_before_the_parenthesis() {
        assert_eq!(DeviceReason::NoRoute.brief(), "장비까지 가는 길이 없습니다");
        assert_eq!(
            line_of(not_read(
                "demo-server",
                now(),
                DeviceState::Unreachable,
                DeviceReason::NoRoute,
                Some(now() - Duration::days(1))
            )),
            "장비 demo-server: 닿지 못함 (방금, 장비까지 가는 길이 없습니다) · 지난 결과는 1일 전"
        );
    }

    // 열세 까닭마다 줄에 쓰는 글입니다. 글은 문장에서 만들어 견주지 않고 그대로 적습니다.
    #[test]
    fn each_reason_gives_its_sentence_without_the_period() {
        use crate::report::DeviceReason::*;
        for (reason, brief) in [
            (Timeout, "시간 안에 답이 없었습니다"),
            (NoHost, "ssh 별칭으로 장비를 찾지 못했습니다"),
            (Refused, "장비가 연결을 받지 않았습니다"),
            (NoRoute, "장비까지 가는 길이 없습니다"),
            (HostKey, "ssh가 그 장비의 호스트 키를 확인하지 못했습니다"),
            (Auth, "ssh 인증에 실패했습니다"),
            (Closed, "연결이 중간에 끊겼습니다"),
            (NoSsh, "system-ops를 켠 장비에 ssh 명령이 없습니다"),
            (BadName, "ssh 별칭에 쓸 수 없는 글자가 있습니다"),
            (Other, "ssh가 실패했습니다"),
            (NoAnswer, "장비에 닿았지만 점검 답을 끝까지 받지 못했습니다"),
            (
                NoTools,
                "그 장비에 점검에 필요한 기본 명령(od, tr, head)이 없습니다",
            ),
            (NoShell, "/bin/sh를 실행하지 못했습니다"),
        ] {
            assert_eq!(reason.brief(), brief, "{reason:?}");
        }
    }

    // 지난 결과 표시가 붙은 프로그램 결과와 떠 있는 것의 결과(deploy.*)만 줄 끝에 ` (지난 결과)`가 붙습니다.
    // 플러그인 결과는 표시가 있어도 그대로입니다. (설계의 글 출력 예와 같은 줄입니다)
    #[test]
    fn a_carried_program_finding_ends_with_the_carried_mark() {
        use crate::model::{Category, Scope};
        let finding = |id: &str, menu: Menu, severity: Severity, title: &str, host: &str| {
            let mut f = Finding::new(
                id,
                Scope::Personal,
                menu,
                severity,
                Category::Version,
                title,
                now(),
            );
            f.host = Some(host.to_string());
            f
        };
        let mut plugin = carry(finding(
            "plugin.behind:demo-mac/tool/demo-tools",
            Menu::Plugin,
            Severity::Low,
            "원본에 새 버전이 있음",
            "demo-mac",
        ));
        plugin.project = Some("tool/demo-tools".to_string());
        let mut report = report_with_severities(&[]);
        report.findings = vec![
            carry(finding(
                "program.eol:demo-server/docker",
                Menu::Program,
                Severity::Medium,
                "demo-server 프로그램 지원이 끝남 (안내)",
                "demo-server",
            )),
            finding(
                "program.outdated:demo-mac/gh",
                Menu::Program,
                Severity::Low,
                "demo-mac 프로그램이 뒤처짐 (안내)",
                "demo-mac",
            ),
            plugin,
        ];
        let text = render_text(&report, now());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "urgent 0 · high 0 · medium 1 · low 2",
                ROW_X,
                "[medium] demo-server/docker  demo-server 프로그램 지원이 끝남 (안내) (지난 결과)",
                "[low] demo-mac/tool/demo-tools  원본에 새 버전이 있음",
                "[low] demo-mac/gh  demo-mac 프로그램이 뒤처짐 (안내)",
            ],
            "{text}"
        );
    }

    // 떠 있는 것의 결과(deploy.*)도 지난 결과 표시가 붙으면 줄 끝에 ` (지난 결과)`가 붙고, 표시가 없으면 그대로입니다.
    // 이름 자리에는 프로젝트 이름이 오고, 첫 줄의 등급별 개수에도 세어집니다. (설계의 결과 줄 예와 같은 줄입니다)
    #[test]
    fn a_carried_deploy_finding_ends_with_the_carried_mark() {
        use crate::model::{Category, Scope};
        let finding = |id: &str, severity: Severity, title: &str| {
            let mut f = Finding::new(
                id,
                Scope::Personal,
                Menu::Program,
                severity,
                Category::Deploy,
                title,
                now(),
            )
            .with_project("demo-blog");
            f.host = Some("demo-home".to_string());
            f
        };
        let mut report = report_with_severities(&[]);
        report.findings = vec![
            carry(finding(
                "deploy.mismatch:demo-home/demo-blog",
                Severity::Medium,
                "떠 있는 것이 기준 가지보다 뒤처짐",
            )),
            finding(
                "deploy.container:demo-home/demo-blog/demo-blog-web-1",
                Severity::Urgent,
                "컨테이너 demo-blog-web-1: 상태 확인 실패 (unhealthy)",
            ),
        ];
        let text = render_text(&report, now());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "urgent 1 · high 0 · medium 1 · low 0",
                ROW_X,
                "[urgent] demo-home/demo-blog  컨테이너 demo-blog-web-1: 상태 확인 실패 (unhealthy)",
                "[medium] demo-home/demo-blog  떠 있는 것이 기준 가지보다 뒤처짐 (지난 결과)",
            ],
            "{text}"
        );
    }

    // 때는 화면(web/src/lib/findings.ts의 timeAgo)과 같은 꼴입니다. 1분이 안 됐거나 지금보다 뒤면 `방금`입니다.
    #[test]
    fn ages_follow_the_screen_rule() {
        let ago = |elapsed: Duration| time_ago(now() - elapsed, now());
        assert_eq!(time_ago(now() + Duration::minutes(5), now()), "방금");
        assert_eq!(ago(Duration::zero()), "방금");
        assert_eq!(ago(Duration::seconds(59)), "방금");
        assert_eq!(ago(Duration::seconds(60)), "1분 전");
        assert_eq!(
            ago(Duration::minutes(59) + Duration::seconds(59)),
            "59분 전"
        );
        assert_eq!(ago(Duration::hours(1)), "1시간 전");
        assert_eq!(
            ago(Duration::hours(23) + Duration::minutes(59)),
            "23시간 전"
        );
        assert_eq!(ago(Duration::hours(24)), "1일 전");
        assert_eq!(ago(Duration::days(3) + Duration::hours(5)), "3일 전");
    }
}
