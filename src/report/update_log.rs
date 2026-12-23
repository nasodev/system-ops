// 장비 구역의 updateLog 칸입니다. 점검이 장비의 기록 파일(updates.log)을 읽어 채우고 합치기가 잇습니다.
// 기록의 이름은 장비의 파일에서 온 글을 바꿔 적은 것입니다. 있을 때만 쓰는 칸은 키째 적지 않습니다.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{UpdateKind, UpdateLogState, UpdateResult, UpdateRoute};

// 그 장비의 올리기 기록입니다. 장비 구역의 updateLog 칸에 들어갑니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UpdateLog {
    // 마지막으로 읽으려 해 본 끝입니다. 읽음(read), 없음(absent), 읽지 못함(unread)입니다.
    pub state: UpdateLogState,
    // 마지막으로 읽으려 해 본 때입니다.
    pub tried_at: DateTime<Utc>,
    // 목록을 마지막으로 읽은 때입니다. 아래의 버린 수와 목록은 이때의 값입니다. 읽은 적이 없으면 null입니다.
    pub read_at: Option<DateTime<Utc>>,
    // 그때 버린 줄의 수입니다.
    pub dropped: u32,
    // 기록입니다. 새 것부터 30개까지입니다.
    pub records: Vec<UpdateRecord>,
}

// 올리기 하나의 기록입니다. 시작 줄과 끝 줄을 짝 표시로 맞춰 만듭니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UpdateRecord {
    // 올리기를 시작한 때입니다.
    pub at: DateTime<Utc>,
    // 올리기를 시작한 길입니다.
    pub route: UpdateRoute,
    // 올린 것의 종류입니다.
    pub kind: UpdateKind,
    // 올린 것의 이름입니다. 제어·서식 글자를 바꿔 적은 글입니다.
    pub name: String,
    // 올리기 앞의 버전입니다.
    pub from: String,
    // 찍은 버전입니다.
    pub to: String,
    // 올린 뒤의 버전입니다. 버전 풀이가 버전을 뽑았을 때만 있습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after: Option<String>,
    // 종료 코드입니다. 실패이고 끝 줄의 코드가 숫자일 때만 있습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub code: Option<u16>,
    // 시간을 넘겨 끝났는지입니다. 끝 줄의 코드가 시간 초과일 때만 적습니다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
    // 결과입니다.
    pub result: UpdateResult,
}

#[cfg(test)]
mod tests {
    use super::*;

    // 그림 2의 두 기록을 담은 칸이다. 읽어 다시 쓰면 같은 글이다.
    const EXAMPLE: &str = r#"{"state":"read","triedAt":"2026-12-17T00:02:00Z","readAt":"2026-12-17T00:02:00Z","dropped":0,
  "records":[
    {"at":"2026-12-16T18:00:00Z","route":"allowed","kind":"program","name":"claude","from":"2.1.98","to":"2.1.100",
     "after":"2.1.98","code":0,"result":"failed"},
    {"at":"2026-12-16T12:40:00Z","route":"direct","kind":"program","name":"claude","from":"2.1.97","to":"2.1.98",
     "after":"2.1.98","result":"done"}]}"#;

    #[test]
    fn the_example_log_reads_and_writes_back_the_same() {
        let log: UpdateLog = serde_json::from_str(EXAMPLE).unwrap();
        assert_eq!(
            (log.state, log.dropped, log.records.len()),
            (UpdateLogState::Read, 0, 2)
        );
        assert_eq!(
            (
                log.records[0].route,
                log.records[0].result,
                log.records[0].code
            ),
            (UpdateRoute::Allowed, UpdateResult::Failed, Some(0))
        );
        assert_eq!(log.records[1].after.as_deref(), Some("2.1.98"));
        let want: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        assert_eq!(serde_json::to_value(&log).unwrap(), want);
        let keys: Vec<&str> = want
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys.len(), 5);
        for key in ["state", "triedAt", "readAt", "dropped", "records"] {
            assert!(keys.contains(&key), "{key}");
        }
    }

    // 뒤 버전·코드·시간 초과가 없는 기록은 그 열쇠를 쓰지 않는다(열쇠 일곱).
    #[test]
    fn a_record_writes_its_optional_keys_only_when_set() {
        let record = UpdateRecord {
            at: "2026-12-16T12:40:00Z".parse().unwrap(),
            route: UpdateRoute::Direct,
            kind: UpdateKind::Program,
            name: "claude".into(),
            from: "2.1.97".into(),
            to: "2.1.98".into(),
            after: None,
            code: None,
            timed_out: false,
            result: UpdateResult::Running,
        };
        let written = serde_json::to_value(&record).unwrap();
        assert_eq!(written.as_object().unwrap().len(), 7, "{written}");
        for key in ["after", "code", "timedOut"] {
            assert!(written.get(key).is_none(), "{key}");
        }
        let timed = UpdateRecord {
            timed_out: true,
            result: UpdateResult::Failed,
            ..record.clone()
        };
        assert_eq!(serde_json::to_value(&timed).unwrap()["timedOut"], true);
        assert_eq!(
            serde_json::from_value::<UpdateRecord>(written).unwrap(),
            record
        );
    }

    // 이 실행 파일이 모르는 낱말은 저마다 받아 주는 낱말로 읽는다.
    #[test]
    fn a_log_with_words_this_build_does_not_know_still_reads() {
        let text = EXAMPLE
            .replacen("\"read\"", "\"later\"", 1)
            .replacen("\"failed\"", "\"paused\"", 1)
            .replacen("\"allowed\"", "\"robot\"", 1)
            .replacen("\"program\"", "\"tool\"", 1);
        let log: UpdateLog = serde_json::from_str(&text).unwrap();
        assert_eq!(log.state, UpdateLogState::Unknown);
        let first = &log.records[0];
        assert_eq!(
            (first.result, first.route, first.kind),
            (
                UpdateResult::Unknown,
                UpdateRoute::Unknown,
                UpdateKind::Unknown
            )
        );
    }

    // 칸과 기록 안의 모르는 열쇠는 건너뛴다(판 번호를 올리지 않고 칸을 더할 수 있다).
    #[test]
    fn a_log_with_a_key_this_build_does_not_know_still_reads() {
        let text = EXAMPLE
            .replacen("\"dropped\":0,", "\"dropped\":0,\"later\":{\"x\":[1]},", 1)
            .replacen(
                "\"kind\":\"program\",",
                "\"kind\":\"program\",\"later\":\"brand-new\",",
                1,
            );
        assert_eq!(text.matches("\"later\"").count(), 2, "{text}");
        let plain: UpdateLog = serde_json::from_str(EXAMPLE).unwrap();
        assert_eq!(serde_json::from_str::<UpdateLog>(&text).unwrap(), plain);
    }
}
