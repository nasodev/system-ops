// 장비 구역의 botLog 칸입니다. 봇이 자기 명령으로 한 일을 적어 둔 것(agent did)을 점검이 이번에 읽은 버전과 견줘 표시를 붙입니다.
// 봇의 말은 그대로 믿지 않습니다: 깔았다고 적었어도 읽은 버전이 낮으면 어긋남이고, 읽지 못했으면 아직 모름입니다.

use std::cmp::{Ordering, Reverse};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{BotMark, BotResult};
use crate::agent::did::{Did, DidResult};
use crate::collect::device::{ProgramStatus, ProgramVersion};
use crate::update::line::shown_name;
use crate::versions::compare_versions;

// 장비마다 싣는 기록의 수입니다. 새 것부터입니다.
pub const BOT_LOG_MAX: usize = 30;

// 봇이 한 일 하나입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotRecord {
    // 봇이 적은 때입니다.
    pub at: DateTime<Utc>,
    // 프로그램의 이름입니다. 제어·서식 글자를 바꿔 적은 글입니다.
    pub name: String,
    // 앞의 버전입니다. 모르면 칸째 적지 않습니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from: Option<String>,
    // 봇이 정한 버전입니다.
    pub to: String,
    // 봇의 말입니다.
    pub result: BotResult,
    // 점검이 읽은 버전과 견준 표시입니다.
    pub mark: BotMark,
}

// 그 장비의 기록을 새 것부터 30개까지 담습니다. 때가 같으면 나중에 적은 것이 앞입니다. now보다 뒤인 기록은 싣지 않습니다.
// rows는 이번에 읽은 그 장비의 줄이고, 장비를 읽지 못했으면 None입니다. 그때는 last(지난 보고서의 이 칸)에서 때와 이름과 to가 같은
// 기록의 표시를 잇고, 없으면 아직 모름입니다.
pub fn bot_log(
    did: &[Did],
    device: &str,
    rows: Option<&[ProgramVersion]>,
    last: &[BotRecord],
    now: DateTime<Utc>,
) -> Vec<BotRecord> {
    let mut mine: Vec<&Did> = did
        .iter()
        .rev()
        .filter(|did| did.device == device && did.at <= now)
        .collect();
    mine.sort_by_key(|did| Reverse(did.at));
    mine.into_iter()
        .take(BOT_LOG_MAX)
        .map(|did| {
            let name = shown_name(&did.name);
            let compared = || match rows {
                Some(rows) => compared(did, rows),
                None => last
                    .iter()
                    .find(|old| old.at == did.at && old.name == name && old.to == did.to)
                    .map_or(BotMark::Pending, |old| old.mark),
            };
            let (result, mark) = match did.result {
                DidResult::Ok => (BotResult::Ok, compared()),
                DidResult::Failed => (BotResult::Failed, compared()),
                DidResult::Skipped => (BotResult::Skipped, BotMark::Skipped),
                DidResult::Unknown => (BotResult::Unknown, BotMark::Unknown),
            };
            BotRecord {
                at: did.at,
                from: did.from.clone(),
                to: did.to.clone(),
                name,
                result,
                mark,
            }
        })
        .collect()
}

// 이번에 읽은 줄과 견준 표시입니다. 줄이 없거나 버전을 읽지 못했으면 아직 모름입니다.
fn compared(did: &Did, rows: &[ProgramVersion]) -> BotMark {
    let row = rows.iter().find(|row| row.name == did.name);
    match row.and_then(read_version) {
        None => BotMark::Pending,
        Some(version) if reached(version, &did.to) => BotMark::Confirmed,
        Some(_) if did.result == DidResult::Failed => BotMark::Failed,
        Some(_) => BotMark::Mismatch,
    }
}

// 이번에 읽은 버전입니다. 없음과 읽지 못함 줄에는 없습니다.
pub(crate) fn read_version(row: &ProgramVersion) -> Option<&str> {
    match row.status {
        ProgramStatus::Absent | ProgramStatus::Unread => None,
        _ => row.version.as_deref(),
    }
}

// 버전이 to 이상인가입니다. 견줄 수 없으면 낮은 것으로 봅니다.
pub(crate) fn reached(version: &str, to: &str) -> bool {
    matches!(
        compare_versions(version, to),
        Some(Ordering::Equal | Ordering::Greater)
    )
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;
    use crate::report::DeviceSection;

    const MINI: &str = "demo-mini";

    fn now() -> DateTime<Utc> {
        "2026-12-21T08:00:00Z".parse().unwrap()
    }

    // now()에서 minutes분 전에 적은 demo-mini의 demo-tool 1.2.3 → 1.3.0입니다.
    fn said(result: DidResult, minutes: i64) -> Did {
        Did {
            device: MINI.into(),
            name: "demo-tool".into(),
            from: Some("1.2.3".into()),
            to: "1.3.0".into(),
            result,
            at: now() - Duration::minutes(minutes),
            early: false,
        }
    }

    fn row(status: ProgramStatus, version: Option<&str>) -> ProgramVersion {
        ProgramVersion {
            version: version.map(String::from),
            ..ProgramVersion::new("demo-tool", status)
        }
    }

    fn read(version: &str) -> Vec<ProgramVersion> {
        vec![row(ProgramStatus::Behind, Some(version))]
    }

    fn unread() -> Vec<ProgramVersion> {
        vec![row(ProgramStatus::Unread, None)]
    }

    // 기록 하나를 그 줄들과 견준 표시입니다.
    fn mark_of(did: Did, rows: &[ProgramVersion]) -> BotMark {
        let log = bot_log(&[did], MINI, Some(rows), &[], now());
        assert_eq!(log.len(), 1, "{log:?}");
        log[0].mark
    }

    #[test]
    fn the_five_rows_of_the_design_and_the_pending_ones() {
        use DidResult::{Failed, Ok, Skipped, Unknown};
        // 이름만 비슷한 줄은 그 항목의 줄이 아닙니다.
        let other = vec![ProgramVersion {
            version: Some("1.3.0".into()),
            ..ProgramVersion::new("demo-tool-2", ProgramStatus::Latest)
        }];
        for (result, rows, mark) in [
            (Ok, read("1.3.0"), BotMark::Confirmed),
            (Ok, read("1.3.1"), BotMark::Confirmed),
            (Failed, read("1.3.0"), BotMark::Confirmed),
            (Failed, read("1.3.1"), BotMark::Confirmed),
            (Ok, read("1.2.3"), BotMark::Mismatch),
            (Failed, read("1.2.3"), BotMark::Failed),
            // 견줄 수 없으면 낮은 것입니다
            (Ok, read("demo"), BotMark::Mismatch),
            (Failed, read("demo"), BotMark::Failed),
            (Ok, unread(), BotMark::Pending),
            (Failed, unread(), BotMark::Pending),
            // 읽지 못한 줄은 버전이 적혀 있어도 이번에 읽은 버전이 아닙니다
            (
                Ok,
                vec![row(ProgramStatus::Unread, Some("1.3.0"))],
                BotMark::Pending,
            ),
            (Ok, vec![row(ProgramStatus::Absent, None)], BotMark::Pending),
            (
                Failed,
                vec![row(ProgramStatus::Unknown, None)],
                BotMark::Pending,
            ),
            (Ok, vec![], BotMark::Pending),
            (Ok, other, BotMark::Pending),
            (Skipped, read("1.2.3"), BotMark::Skipped),
            (Skipped, read("1.3.0"), BotMark::Skipped),
            (Skipped, unread(), BotMark::Skipped),
            (Unknown, read("1.3.0"), BotMark::Unknown),
        ] {
            assert_eq!(mark_of(said(result, 5), &rows), mark, "{result:?} {rows:?}");
        }
        // 런타임처럼 두 마디인 버전도 견줍니다
        for (version, mark) in [
            ("3.13", BotMark::Confirmed),
            ("3.13.1", BotMark::Confirmed),
            ("3.12", BotMark::Mismatch),
        ] {
            let did = Did {
                from: Some("3.12".into()),
                to: "3.13".into(),
                ..said(Ok, 5)
            };
            assert_eq!(mark_of(did, &read(version)), mark, "{version}");
        }
    }

    #[test]
    fn the_log_is_newest_first_and_stops_at_30() {
        // 40분 전부터 1분 전까지를 적은 차례로 두고, 다른 장비의 것과 지금보다 뒤인 것을 섞습니다.
        let mut did: Vec<Did> = (1..=40).rev().map(|n| said(DidResult::Ok, n)).collect();
        did.push(Did {
            device: "demo-book".into(),
            ..said(DidResult::Ok, 0)
        });
        did.push(said(DidResult::Ok, -1));
        // 시계가 뒤로 가 순서가 어긋난 기록도 때로 세웁니다.
        did.swap(3, 38);
        let log = bot_log(&did, MINI, Some(&read("1.3.0")), &[], now());
        let ages: Vec<i64> = log.iter().map(|r| (now() - r.at).num_minutes()).collect();
        assert_eq!(BOT_LOG_MAX, 30);
        assert_eq!(ages, (1..=30).collect::<Vec<i64>>());
        // 때가 같으면 나중에 적은 것이 앞입니다. 지금과 같은 때의 것은 싣습니다.
        let twice = [said(DidResult::Failed, 0), said(DidResult::Skipped, 0)];
        let log = bot_log(&twice, MINI, Some(&read("1.2.3")), &[], now());
        assert_eq!(
            log.iter().map(|r| r.result).collect::<Vec<_>>(),
            [BotResult::Skipped, BotResult::Failed]
        );
        // 이름은 바꿔 적은 글이고, 견줄 줄은 적은 이름 그대로 찾습니다.
        let odd = Did {
            name: "de\u{1b}mo".into(),
            from: None,
            ..said(DidResult::Ok, 5)
        };
        let rows = [ProgramVersion {
            version: Some("1.3.0".into()),
            ..ProgramVersion::new("de\u{1b}mo", ProgramStatus::Latest)
        }];
        assert_eq!(
            bot_log(&[odd], MINI, Some(&rows), &[], now()),
            [BotRecord {
                at: now() - Duration::minutes(5),
                name: shown_name("de\u{1b}mo"),
                from: None,
                to: "1.3.0".into(),
                result: BotResult::Ok,
                mark: BotMark::Confirmed,
            }]
        );
    }

    #[test]
    fn an_unread_device_keeps_its_last_marks() {
        let did = [
            said(DidResult::Ok, 30),
            said(DidResult::Failed, 20),
            said(DidResult::Skipped, 10),
        ];
        let first = bot_log(&did, MINI, Some(&read("1.2.3")), &[], now());
        let marks = |log: &[BotRecord]| log.iter().map(|r| r.mark).collect::<Vec<_>>();
        assert_eq!(
            marks(&first),
            [BotMark::Skipped, BotMark::Failed, BotMark::Mismatch]
        );
        // 닿지 못한 날에 새로 적은 것만 아직 모름입니다.
        let mut later = did.to_vec();
        later.push(said(DidResult::Ok, 5));
        later.push(said(DidResult::Skipped, 4));
        let second = bot_log(&later, MINI, None, &first, now());
        assert_eq!(
            marks(&second),
            [
                BotMark::Skipped,
                BotMark::Pending,
                BotMark::Skipped,
                BotMark::Failed,
                BotMark::Mismatch
            ]
        );
        // 때, 이름, to 가운데 하나라도 다르면 같은 기록이 아닙니다.
        for last in [
            BotRecord {
                at: now(),
                ..first[2].clone()
            },
            BotRecord {
                name: "demo-other".into(),
                ..first[2].clone()
            },
            BotRecord {
                to: "1.3.1".into(),
                ..first[2].clone()
            },
        ] {
            let log = bot_log(&did[..1], MINI, None, std::slice::from_ref(&last), now());
            assert_eq!(marks(&log), [BotMark::Pending], "{last:?}");
        }
        // 읽은 장비에서는 지난 표시를 보지 않습니다.
        let read_now = bot_log(&did[..1], MINI, Some(&read("1.3.0")), &first, now());
        assert_eq!(marks(&read_now), [BotMark::Confirmed]);
    }

    #[test]
    fn an_old_report_without_the_field_reads_and_writes_back_the_same() {
        let old = r#"{"name":"demo-mini","state":"read","reason":null,"triedAt":"2026-12-21T08:00:00Z",
            "checkedAt":"2026-12-21T08:00:00Z","shellPath":"ok","programs":[]}"#;
        let mut section: DeviceSection = serde_json::from_str(old).unwrap();
        assert_eq!(section.bot_log, None);
        let want: serde_json::Value = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_value(&section).unwrap(), want);
        // 칸이 있으면 그 꼴로 적고, 전 버전이 없으면 그 열쇠가 없습니다.
        let bare = Did {
            from: None,
            ..said(DidResult::Skipped, 10)
        };
        section.bot_log = Some(bot_log(
            &[bare, said(DidResult::Ok, 5)],
            MINI,
            Some(&read("1.2.3")),
            &[],
            now(),
        ));
        let written = serde_json::to_value(&section).unwrap();
        assert_eq!(
            written["botLog"],
            serde_json::json!([
                {"at": "2026-12-21T07:55:00Z", "name": "demo-tool", "from": "1.2.3", "to": "1.3.0",
                 "result": "ok", "mark": "mismatch"},
                {"at": "2026-12-21T07:50:00Z", "name": "demo-tool", "to": "1.3.0",
                 "result": "skipped", "mark": "skipped"}
            ])
        );
        assert_eq!(
            serde_json::from_value::<DeviceSection>(written.clone()).unwrap(),
            section
        );
        // 이 실행 파일이 모르는 낱말이 있어도 보고서를 통째로 버리지 않습니다.
        let mut newer = written;
        newer["botLog"][0]["result"] = "brand-new".into();
        newer["botLog"][0]["mark"] = "brand-new".into();
        let section: DeviceSection = serde_json::from_value(newer).unwrap();
        let first = &section.bot_log.unwrap()[0];
        assert_eq!(
            (first.result, first.mark),
            (BotResult::Unknown, BotMark::Unknown)
        );
    }
}
