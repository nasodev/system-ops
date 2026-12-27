use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{BotRecord, DeploySection, DeviceReason, DeviceState, ShellPath, UpdateLog};
use crate::collect::device::ProgramVersion;

// 보고서의 장비 구역입니다. 장비마다 하나이고 그 장비의 구분인 보고서(회사 local.json, 개인 personal.json)에만 들어갑니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DeviceSection {
    // 설정에 등록한 장비 이름입니다.
    pub name: String,
    // 마지막으로 읽으려 해 본 끝입니다. 읽음(read), 닿지 못함(unreachable), 닿았지만 읽지 못함(unread)입니다.
    pub state: DeviceState,
    // 읽지 못한 까닭입니다. state가 read면 null입니다.
    pub reason: Option<DeviceReason>,
    // 마지막으로 읽으려 해 본 때입니다.
    pub tried_at: DateTime<Utc>,
    // 마지막으로 읽은 때입니다. 읽은 적이 없으면 null입니다.
    pub checked_at: Option<DateTime<Utc>>,
    // 셸의 PATH를 읽었는지입니다. PATH를 읽어 보지 않았으면 null입니다.
    pub shell_path: Option<ShellPath>,
    // 마지막으로 읽었을 때의 프로그램 줄입니다. 설정 순서입니다.
    pub programs: Vec<ProgramVersion>,
    // 봇이 자기 명령으로 한 일과, 점검이 읽은 버전과 견준 표시입니다. 새 것부터 30개까지이고, 하나도 없으면 칸째 적지 않습니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_log: Option<Vec<BotRecord>>,
    // 그 서버에 떠 있는 것입니다. 읽으려 해 본 적이 없거나 떠 있는 것을 읽지 않는 장비면 칸째 적지 않습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deploy: Option<DeploySection>,
    // 그 장비의 올리기 기록입니다. 묻지 않았으면 칸째 적지 않습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub update_log: Option<UpdateLog>,
}

impl DeviceSection {
    // 읽은 장비의 구역입니다. state는 read, reason은 null, 두 시각은 at이고 deploy와 update_log, bot_log는 비웁니다.
    pub fn read(
        name: &str,
        at: DateTime<Utc>,
        shell_path: Option<ShellPath>,
        programs: Vec<ProgramVersion>,
    ) -> DeviceSection {
        DeviceSection {
            name: name.to_string(),
            state: DeviceState::Read,
            reason: None,
            tried_at: at,
            checked_at: Some(at),
            shell_path,
            programs,
            deploy: None,
            update_log: None,
            bot_log: None,
        }
    }

    // 닿지 못했거나(unreachable) 닿았지만 읽지 못한(unread) 장비의 구역입니다. 읽으려 해 본 때만 at이고
    // 읽은 때·PATH·줄·deploy·update_log·bot_log는 비웁니다. 그 장비의 지난 것은 보고서를 합칠 때 지난 구역에서 가져옵니다.
    // (bot_log는 장비가 아니라 이 설치의 파일에서 오므로, 읽지 못한 장비의 것도 점검이 채웁니다)
    pub fn not_read(
        name: &str,
        at: DateTime<Utc>,
        state: DeviceState,
        reason: DeviceReason,
    ) -> DeviceSection {
        DeviceSection {
            name: name.to_string(),
            state,
            reason: Some(reason),
            tried_at: at,
            checked_at: None,
            shell_path: None,
            programs: Vec::new(),
            deploy: None,
            update_log: None,
            bot_log: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::device::ProgramStatus;
    use crate::report::{ProgramProblem, UpdateLogState};
    use chrono::TimeZone;

    // 설계의 본보기 구역입니다. 기록 칸(updateLog)이 없는 글입니다.
    const DESIGN_EXAMPLE: &str = r#"{ "name": "demo-mini",
  "state": "read", "reason": null,
  "triedAt": "2026-12-06T01:00:13Z", "checkedAt": "2026-12-06T01:00:13Z",
  "shellPath": "ok",
  "programs": [
    { "name": "gh", "status": "behind", "problem": null, "version": "2.85.0", "latest": "2.106.1",
      "readAt": "2026-12-06T01:00:13Z", "file": "/opt/homebrew/bin/gh",
      "real": "/opt/homebrew/Cellar/gh/2.85.0/bin/gh",
      "install": { "kind": "brew-formula", "detail": "gh" }, "others": [] },
    { "name": "claude", "status": "unread", "problem": "failed", "version": "2.1.3", "latest": "2.1.5",
      "readAt": "2026-12-05T08:35:00Z", "file": "~/.local/bin/claude", "real": "~/.local/share/claude/versions/2.1.3",
      "install": { "kind": "claude-native", "detail": "2.1.3" }, "others": [] } ] }"#;

    // update_log.rs 시험의 본보기와 같은 기록 칸입니다. (그림 2의 두 기록)
    const UPDATE_LOG_EXAMPLE: &str = r#"{"state":"read","triedAt":"2026-12-17T00:02:00Z","readAt":"2026-12-17T00:02:00Z","dropped":0,
  "records":[
    {"at":"2026-12-16T18:00:00Z","route":"allowed","kind":"program","name":"claude","from":"2.1.98","to":"2.1.100",
     "after":"2.1.98","code":0,"result":"failed"},
    {"at":"2026-12-16T12:40:00Z","route":"direct","kind":"program","name":"claude","from":"2.1.97","to":"2.1.98",
     "after":"2.1.98","result":"done"}]}"#;

    // 설계의 본보기 구역을 읽어 다시 쓰면 같은 글이 되고, read로 만든 구역과도 같습니다.
    #[test]
    fn the_design_example_section_reads_and_writes_back_the_same() {
        let text = DESIGN_EXAMPLE;
        let section: DeviceSection = serde_json::from_str(text).unwrap();
        assert_eq!(section.state, DeviceState::Read);
        assert_eq!(section.shell_path, Some(ShellPath::Ok));
        assert_eq!(section.programs[1].status, ProgramStatus::Unread);
        assert_eq!(section.programs[1].problem, Some(ProgramProblem::Failed));
        let want: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(serde_json::to_value(&section).unwrap(), want);
        let at = Utc.with_ymd_and_hms(2026, 12, 6, 1, 0, 13).unwrap();
        assert_eq!(
            DeviceSection::read(
                "demo-mini",
                at,
                Some(ShellPath::Ok),
                section.programs.clone()
            ),
            section
        );
    }

    // 이 실행 파일이 모르는 키가 든 구역도 읽힙니다. 키 안의 모르는 낱말까지 통째로 건너뛰고, 다시 쓰면 그 키가 빠집니다.
    // 보고서의 판 번호를 올리지 않고 구역에 칸을 더할 수 있다는 것을 못 박습니다. 모르는 키는 하나입니다.
    //   later: 어느 단계도 쓰지 않을 이름입니다. 값은 이 실행 파일이 모르는 낱말이 든 묶음입니다.
    // 아는 키 updateLog(없음, 빈 목록)는 구역에 그대로 들고 다시 쓴 값에도 남습니다.
    #[test]
    fn a_section_with_a_key_this_build_does_not_know_still_reads() {
        // 끝의 `}`를 뺀 구역의 글입니다. 모르는 키는 그 뒤에 붙입니다.
        let known = r#"{ "name": "demo-server",
  "state": "read", "reason": null,
  "triedAt": "2026-12-12T01:00:13Z", "checkedAt": "2026-12-12T01:00:13Z",
  "shellPath": "ok",
  "programs": [
    { "name": "node", "status": "major", "problem": null, "version": "22.1.0", "latest": "24.0.0",
      "readAt": null, "file": null, "real": null, "install": null, "others": [] } ],
  "updateLog": { "state": "absent", "triedAt": "2026-12-12T01:00:13Z", "readAt": "2026-12-12T01:00:13Z",
    "dropped": 0, "records": [] }"#;
        let later = r#"{ "state": "brand-new", "rows": [ { "kind": "brand-new" } ] }"#;
        let unknown = [("later", later.to_string())];
        let plain: DeviceSection = serde_json::from_str(&format!("{known} }}")).unwrap();
        assert_eq!(plain.programs[0].status, ProgramStatus::Major);
        let log = plain.update_log.as_ref().unwrap();
        assert_eq!((log.state, log.records.len()), (UpdateLogState::Absent, 0));
        let want = serde_json::to_value(&plain).unwrap();
        for (key, value) in unknown {
            let text = format!("{known},\n  \"{key}\": {value} }}");
            // 이 글에는 그 키가 있습니다. (자료가 맞는지 먼저 봅니다)
            let raw: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert!(raw.get(key).is_some_and(|v| v.is_object()), "{key}");
            let section: DeviceSection = serde_json::from_str(&text).expect(key);
            // 그 키가 없는 글을 읽은 것과 같고, 다시 쓴 값에 그 키가 없습니다.
            assert_eq!(section, plain, "{key}");
            let written = serde_json::to_value(&section).unwrap();
            assert_eq!(written, want, "{key}");
            assert!(written.get(key).is_none(), "{key}: {written}");
        }
    }

    // deploy가 없는 구역은 그 키를 쓰지 않습니다. 읽은 구역도 읽지 못한 구역도 같고, 쓴 글을 다시 읽으면 같은 구역입니다.
    #[test]
    fn a_section_without_deploy_writes_no_deploy_key() {
        let at = Utc.with_ymd_and_hms(2026, 12, 12, 1, 0, 13).unwrap();
        let sections = [
            DeviceSection::read("demo-mini", at, Some(ShellPath::Ok), Vec::new()),
            DeviceSection::not_read(
                "demo-server",
                at,
                DeviceState::Unreachable,
                DeviceReason::Timeout,
            ),
        ];
        for section in sections {
            let written = serde_json::to_value(&section).unwrap();
            // 있는 것: 구역의 다른 칸은 그대로 적힙니다.
            assert_eq!(written["name"], section.name.as_str(), "{written}");
            assert_eq!(written["triedAt"], "2026-12-12T01:00:13Z", "{written}");
            // 없는 것: deploy 키가 없고, 쓴 글 어디에도 그 낱말이 없습니다.
            assert!(written.get("deploy").is_none(), "{written}");
            let text = serde_json::to_string(&section).unwrap();
            assert!(!text.contains("deploy"), "{text}");
            let back: DeviceSection = serde_json::from_str(&text).unwrap();
            assert_eq!(back, section);
        }
    }

    // 기록 칸이 없는 구역은 updateLog 키를 쓰지 않습니다. 두 생성 함수는 칸을 비워 짓고, 쓴 글을 다시 읽으면 같은 구역입니다.
    #[test]
    fn a_section_without_an_update_log_writes_no_update_log_key() {
        let at = Utc.with_ymd_and_hms(2026, 12, 12, 1, 0, 13).unwrap();
        let sections = [
            DeviceSection::read("demo-mini", at, Some(ShellPath::Ok), Vec::new()),
            DeviceSection::not_read(
                "demo-server",
                at,
                DeviceState::Unreachable,
                DeviceReason::Timeout,
            ),
        ];
        for section in sections {
            assert_eq!(section.update_log, None, "{}", section.name);
            let written = serde_json::to_value(&section).unwrap();
            // 있는 것: 구역의 다른 칸은 그대로 적힙니다.
            assert_eq!(written["name"], section.name.as_str(), "{written}");
            assert_eq!(written["triedAt"], "2026-12-12T01:00:13Z", "{written}");
            // 없는 것: updateLog 키가 없고, 쓴 글 어디에도 그 낱말이 없습니다.
            assert!(written.get("updateLog").is_none(), "{written}");
            let text = serde_json::to_string(&section).unwrap();
            assert!(!text.contains("updateLog"), "{text}");
            let back: DeviceSection = serde_json::from_str(&text).unwrap();
            assert_eq!(back, section);
        }
    }

    // 새 실행 파일이 옛 보고서를 읽습니다. 기록 칸이 없는 구역의 update_log는 None입니다.
    #[test]
    fn an_old_section_without_the_key_reads_with_none() {
        let section: DeviceSection = serde_json::from_str(DESIGN_EXAMPLE).unwrap();
        assert_eq!(section.update_log, None);
    }

    // 기록 칸이 든 구역을 읽어 다시 쓰면 같은 글이 됩니다.
    #[test]
    fn a_section_with_an_update_log_reads_and_writes_back_the_same() {
        let body = DESIGN_EXAMPLE.trim_end().strip_suffix('}').unwrap();
        let text = format!("{body},\n  \"updateLog\": {UPDATE_LOG_EXAMPLE} }}");
        let section: DeviceSection = serde_json::from_str(&text).unwrap();
        assert_eq!(section.update_log.as_ref().unwrap().records.len(), 2);
        let want: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(serde_json::to_value(&section).unwrap(), want);
    }
}
