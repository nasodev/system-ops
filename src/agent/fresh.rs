// 알림마다 새 것인지 정하고, 알린 키의 표에서 이어서 안 보인 키를 잊는 일과 주간 요약의 차례입니다.
// 이미 알린 취약점 알림도 긴급은 다음 날짜부터, 높음은 사흘 뒤 날짜부터 다시 새 것입니다. 취약점 조회(OSV)의 실패도 다음 날짜부터 다시 새 것입니다.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, Utc};

use crate::agent::model::{Kind, Notice};
use crate::agent::state::ToldEntry;
use crate::lookup::OSV;
use crate::model::Severity;

// 알린 키가 세는 실행에서 이만큼 이어서 안 보이면 표에서 지웁니다.
pub const FORGET_AFTER: u8 = 3;

// 주간 요약의 간격입니다.
pub const WEEK: chrono::Duration = chrono::Duration::days(7);

// 이미 알린 취약점 알림이 다시 새 것이 되는 간격입니다(긴급, 높음). 긴급의 것은 OSV 조회의 실패에도 씁니다.
const AGAIN_URGENT: chrono::Duration = chrono::Duration::days(1);
const AGAIN_HIGH: chrono::Duration = chrono::Duration::days(3);

// 이번 실행이 무엇을 했는지입니다. good_check는 점검이 잘 끝남, planned는 고르기를 함입니다.
#[derive(Clone, Copy, Debug)]
pub struct RunFacts {
    pub good_check: bool,
    pub planned: bool,
}

// 표에 없는 키의 알림이 새 것입니다. 표에 있는 키가 이번에 보이면 그 줄의 missed를 0으로 하고,
// 보이지 않으면 이 실행이 그 키를 세는 실행일 때만 missed를 1 올려 FORGET_AFTER에 닿으면 지웁니다. 표에 줄을 넣지 않습니다.
// 표에 있는 키라도 취약점의 긴급·높음과 OSV 조회의 실패는 마지막으로 알린 날짜에서 간격이 지났으면 다시 새 것입니다. first와 last는 바꾸지 않습니다.
pub fn settle_fresh(
    told: &mut BTreeMap<String, ToldEntry>,
    notices: &mut [Notice],
    facts: &RunFacts,
    uncompared: &BTreeSet<String>,
    now: DateTime<Utc>,
    day: &dyn Fn(DateTime<Utc>) -> NaiveDate,
) {
    let mut seen = BTreeSet::new();
    for notice in notices.iter_mut() {
        match told.get_mut(&notice.key) {
            Some(entry) => {
                notice.fresh = again_after(notice)
                    .is_some_and(|gap| reached(entry.last_said(), gap, now, day));
                entry.missed = 0;
            }
            None => notice.fresh = true,
        }
        seen.insert(notice.key.clone());
    }
    told.retain(|key, entry| {
        if seen.contains(key) || !counts(key, facts, uncompared) {
            return true;
        }
        entry.missed = entry.missed.saturating_add(1);
        entry.missed < FORGET_AFTER
    });
}

// 이미 알린 알림이 다시 새 것이 되는 간격입니다. 없으면 주간 요약 때만 다시 실립니다.
// 실패한 올리기의 알림도 높음이라 종류를 먼저 봅니다.
// OSV 조회의 실패는 이어지는 동안 새 취약점을 통째로 놓칠 수 있어 등급과 상관없이 긴급과 같은 간격입니다. 다른 조회의 실패는 다시 오지 않습니다.
fn again_after(notice: &Notice) -> Option<chrono::Duration> {
    if notice.kind == Kind::Lookup && notice.word.as_str() == OSV {
        return Some(AGAIN_URGENT);
    }
    if notice.kind != Kind::Vuln {
        return None;
    }
    match notice.severity {
        Some(Severity::Urgent) => Some(AGAIN_URGENT),
        Some(Severity::High) => Some(AGAIN_HIGH),
        Some(Severity::Medium | Severity::Low) | None => None,
    }
}

// 오늘이 last의 날에서 gap만큼 뒤의 날이거나 그 뒤인지입니다. 날은 이 장비의 시간대로 셉니다(day).
fn reached(
    last: DateTime<Utc>,
    gap: chrono::Duration,
    now: DateTime<Utc>,
    day: &dyn Fn(DateTime<Utc>) -> NaiveDate,
) -> bool {
    day(last)
        .checked_add_signed(gap)
        .is_some_and(|due| day(now) >= due)
}

// 그 키가 안 보인 것을 이번 실행이 셀 수 있는지입니다. 점검이 잘 끝나지 않았거나, 견주지 않은 항목의 item 키이거나,
// 고르기를 하지 않은 실행의 plan·unfit 키이면 세지 않습니다.
fn counts(key: &str, facts: &RunFacts, uncompared: &BTreeSet<String>) -> bool {
    let item_left = key.starts_with("plugin.")
        && key
            .split_once(':')
            .is_some_and(|(_, rest)| uncompared.contains(rest));
    let unplanned = (key.starts_with("plan:") || key.starts_with("unfit:")) && !facts.planned;
    facts.good_check && !item_left && !unplanned
}

// 주간 요약의 차례인지입니다. 지난 요약이 없거나, 오늘이 지난 요약을 알린 날에서 7일 뒤의 날이거나 그 뒤이면 참입니다.
// 날은 이 장비의 시간대로 셉니다(day). 시각으로 7일을 재면 날마다 같은 때에 도는 일정에서 8일 뒤의 날에야 차례가 됩니다.
pub fn weekly_due(
    last_weekly: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    day: &dyn Fn(DateTime<Utc>) -> NaiveDate,
) -> bool {
    last_weekly.is_none_or(|last| reached(last, WEEK, now, day))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::model::{Kind, Name, Notice, Ver, Word};
    use crate::agent::notice::LOOKUPS;
    use crate::agent::state::ToldEntry;
    use crate::model::Severity;
    use chrono::{DateTime, Utc};
    use std::collections::{BTreeMap, BTreeSet};
    const GOOD: RunFacts = RunFacts {
        good_check: true,
        planned: true,
    };
    const FAILED: RunFacts = RunFacts {
        good_check: false,
        planned: false,
    };
    fn notice(key: &str, fresh: bool) -> Notice {
        Notice {
            key: key.into(),
            kind: Kind::Newer,
            fresh,
            device: Name::of("demo-mini"),
            item: None,
            item_kind: None,
            word: Word::none(),
            severity: None,
            version: Ver::of(None),
            latest: Ver::of(None),
            since: "2026-12-21T07:03:10Z".parse().unwrap(),
            count: None,
        }
    }
    fn told(keys: &[&str]) -> BTreeMap<String, ToldEntry> {
        keys.iter()
            .map(|key| {
                (
                    key.to_string(),
                    ToldEntry {
                        first: "2026-12-20T07:00:00Z".parse().unwrap(),
                        missed: 0,
                        last: None,
                    },
                )
            })
            .collect()
    }
    fn run(
        table: &mut BTreeMap<String, ToldEntry>,
        keys: &[&str],
        facts: &RunFacts,
        uncompared: &[&str],
    ) -> Vec<bool> {
        let mut notices: Vec<Notice> = keys.iter().map(|key| notice(key, true)).collect();
        settle_fresh(
            table,
            &mut notices,
            facts,
            &uncompared.iter().map(|name| name.to_string()).collect(),
            local(SAID),
            &kst,
        );
        notices.iter().map(|notice| notice.fresh).collect()
    }
    fn missed(table: &BTreeMap<String, ToldEntry>, key: &str) -> Option<u8> {
        table.get(key).map(|entry| entry.missed)
    }

    #[test]
    fn a_key_outside_the_table_is_fresh() {
        let mut table = told(&["newer:demo-mini/gh:behind"]);
        let mut notices = [
            notice("newer:demo-mini/gh:behind", true),
            notice("ended:demo-mini/node", false),
        ];
        settle_fresh(
            &mut table,
            &mut notices,
            &GOOD,
            &BTreeSet::new(),
            local(SAID),
            &kst,
        );
        assert_eq!([notices[0].fresh, notices[1].fresh], [false, true]);
        assert_eq!(
            table.keys().collect::<Vec<_>>(),
            ["newer:demo-mini/gh:behind"]
        );
    }

    #[test]
    fn a_told_key_is_forgotten_only_after_three_good_checks_in_a_row() {
        let key = "newer:demo-mini/gh:behind";
        let mut table = told(&[key]);
        for left in [Some(1), Some(2), None] {
            run(&mut table, &[], &GOOD, &[]);
            assert_eq!(missed(&table, key), left);
        }
        assert_eq!(
            (run(&mut table, &[key], &GOOD, &[]), FORGET_AFTER),
            (vec![true], 3)
        );
    }

    #[test]
    fn a_flapping_notice_does_not_turn_fresh_again() {
        let shown = ["unread:demo-mini/gh:absent"];
        let mut table = told(&shown);
        for round in 0..8 {
            let keys: &[&str] = if round % 2 == 0 { &[] } else { &shown };
            assert!(
                run(&mut table, keys, &GOOD, &[]).iter().all(|fresh| !fresh),
                "{round}"
            );
        }
        assert_eq!(missed(&table, shown[0]), Some(0));
    }

    #[test]
    fn runs_without_a_good_check_do_not_count() {
        let keys = [
            "newer:demo-mini/gh:behind",
            "plan:demo-mini/claude:dates",
            "plugin.behind:demo-book/tool/demo-tools",
            "note:check@2026-12-20T07:00:00Z",
        ];
        let mut table = told(&keys);
        for planned in [false, true, false, true] {
            run(
                &mut table,
                &[],
                &RunFacts {
                    good_check: false,
                    planned,
                },
                &[],
            );
        }
        assert_eq!(keys.map(|key| missed(&table, key)), [Some(0); 4]);
    }

    #[test]
    fn item_keys_do_not_count_while_the_row_is_not_compared() {
        let (left, compared) = (
            "plugin.behind:demo-book/tool/demo/tools",
            "plugin.dirty:demo-book/skill/demo-skill",
        );
        let mut table = told(&[left, compared]);
        for _ in 0..3 {
            run(&mut table, &[], &GOOD, &["demo-book/tool/demo/tools"]);
        }
        assert_eq!(
            (missed(&table, left), missed(&table, compared)),
            (Some(0), None)
        );
        run(&mut table, &[], &GOOD, &[]);
        assert_eq!(missed(&table, left), Some(1));
    }

    #[test]
    fn plan_and_unfit_keys_do_not_count_without_choosing() {
        let keys = [
            "plan:demo-mini/claude:dates",
            "plan:demo-server:unreachable",
            "unfit:demo-mini/gh:method",
            "newer:demo-mini/gh:behind",
        ];
        let mut table = told(&keys);
        for _ in 0..2 {
            run(
                &mut table,
                &[],
                &RunFacts {
                    good_check: true,
                    planned: false,
                },
                &[],
            );
        }
        assert_eq!(
            keys.map(|key| missed(&table, key)),
            [Some(0), Some(0), Some(0), Some(2)]
        );
        run(&mut table, &[], &GOOD, &[]);
        assert_eq!(
            keys.map(|key| missed(&table, key)),
            [Some(1), Some(1), Some(1), None]
        );
    }

    #[test]
    fn a_note_follows_the_same_rule() {
        let (old, new) = (
            "note:check@2026-12-20T07:00:00Z",
            "note:check@2026-12-21T07:00:00Z",
        );
        let mut table = told(&[old]);
        assert_eq!(
            (
                run(&mut table, &[old], &FAILED, &[]),
                run(&mut table, &[new], &FAILED, &[]),
                missed(&table, old)
            ),
            (vec![false], vec![true], Some(0))
        );
        for _ in 0..3 {
            run(&mut table, &[new], &GOOD, &[]);
        }
        assert_eq!(missed(&table, old), None);
    }

    #[test]
    fn weekly_is_due_on_the_seventh_local_day_or_with_no_record() {
        // 이 장비의 시간대 대신 +09:00을 넘깁니다. 때는 모두 +09:00의 지역 시각으로 적습니다.
        let kst = chrono::FixedOffset::east_opt(9 * 3600).unwrap();
        let day = |t: DateTime<Utc>| t.with_timezone(&kst).date_naive();
        let local = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let due = |last: Option<&str>, now: &str| weekly_due(last.map(local), local(now), &day);
        // 날마다 07:00에 도는 일정: 지난 요약에서 6일 23시간 56분 55초 뒤인, 7일 뒤의 날의 실행
        assert!(due(
            Some("2026-12-14T07:03:10+09:00"),
            "2026-12-21T07:00:05+09:00"
        ));
        // UTC의 날로는 7일 뒤이지만 지역의 날로는 6일 뒤
        assert!(!due(
            Some("2026-12-14T07:03:10+09:00"),
            "2026-12-20T23:30:00+09:00"
        ));
        assert!(due(
            Some("2026-12-14T23:59:00+09:00"),
            "2026-12-21T00:00:10+09:00"
        ));
        assert!(due(None, "2026-12-21T07:00:05+09:00"));
        // 지난 요약의 날이 오늘보다 뒤
        assert!(!due(
            Some("2026-12-22T07:03:10+09:00"),
            "2026-12-21T07:00:05+09:00"
        ));
        assert_eq!(WEEK, chrono::Duration::days(7));
    }

    fn kst(t: DateTime<Utc>) -> NaiveDate {
        t.with_timezone(&chrono::FixedOffset::east_opt(9 * 3600).unwrap())
            .date_naive()
    }
    fn local(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }
    const SAID: &str = "2026-12-21T07:03:10+09:00"; // 마지막으로 알린 때
    const BEFORE: &str = "2026-12-18T07:03:10+09:00"; // 처음 알린 때(그 사흘 전)
    // 알린 줄 하나와 그 키의 알림 하나로 settle_fresh를 돌려 새 것인지를 답합니다. 줄이 그대로인지도 봅니다(last를 옮기지 않음).
    fn again(
        kind: Kind,
        severity: Option<Severity>,
        first: &str,
        last: Option<&str>,
        now: &str,
    ) -> bool {
        let said = Notice {
            kind,
            severity,
            ..notice("vuln:demo-mini/codex", false)
        };
        settled(said, first, last, now)
    }
    // SAID에 알린 조회 실패의 알림이 now에 새 것인지입니다. 등급은 조회 실패 결과의 것(보통)입니다.
    fn lookup_again(word: &'static str, key: &str, now: &str) -> bool {
        let said = Notice {
            kind: Kind::Lookup,
            word: Word::fixed(word),
            severity: Some(Severity::Medium),
            ..notice(key, false)
        };
        settled(said, BEFORE, Some(SAID), now)
    }
    fn settled(said: Notice, first: &str, last: Option<&str>, now: &str) -> bool {
        let key = said.key.clone();
        let entry = ToldEntry {
            first: local(first),
            missed: 0,
            last: last.map(local),
        };
        let mut table = BTreeMap::from([(key.clone(), entry.clone())]);
        let mut notices = [said];
        settle_fresh(
            &mut table,
            &mut notices,
            &GOOD,
            &BTreeSet::new(),
            local(now),
            &kst,
        );
        assert_eq!(table[&key], entry, "{now}");
        notices[0].fresh
    }

    #[test]
    fn an_urgent_vuln_is_new_again_from_the_next_local_date() {
        let urgent = |last: &str, now: &str| {
            again(Kind::Vuln, Some(Severity::Urgent), BEFORE, Some(last), now)
        };
        for (now, want) in [
            ("2026-12-21T07:03:10+09:00", false), // 알린 그때
            ("2026-12-21T23:59:50+09:00", false), // 같은 날짜의 끝(UTC의 날로는 이미 다음 날)
            ("2026-12-22T00:00:10+09:00", true),  // 다음 날짜의 처음. 16시간 57분 뒤
            ("2026-12-22T07:00:05+09:00", true),  // 다음 날 아침. 24시간에서 3분 5초 모자람
            ("2026-12-24T07:00:05+09:00", true),  // 알리지 못한 채 사흘이 지나도 새 것
            ("2026-12-20T07:00:05+09:00", false), // 오늘이 알린 날짜보다 앞이면 새 것이 아님(이 함수만의 값. 파일에서 읽을 때는 지금보다 뒤인 last가 없음이 됩니다)
        ] {
            assert_eq!(urgent(SAID, now), want, "{now}");
        }
        assert!(urgent(
            "2026-12-21T23:59:00+09:00",
            "2026-12-22T00:00:10+09:00"
        )); // 자정 앞뒤: 23:59:00에 알리고 70초 뒤
    }

    #[test]
    fn a_high_vuln_is_new_again_from_the_third_local_date() {
        let high = |first: &str, last: Option<&str>, now: &str| {
            again(Kind::Vuln, Some(Severity::High), first, last, now)
        };
        for (now, want) in [
            ("2026-12-22T07:00:05+09:00", false), // 다음 날
            ("2026-12-23T23:59:50+09:00", false), // 이틀 뒤 날짜의 끝
            ("2026-12-24T00:00:10+09:00", true),  // 사흘 뒤 날짜의 처음. 64시간 57분 뒤
            ("2026-12-24T07:00:05+09:00", true),  // 사흘 뒤 아침. 72시간에서 3분 5초 모자람
        ] {
            assert_eq!(high(BEFORE, Some(SAID), now), want, "{now}"); // first가 아니라 last에서 셉니다
            assert_eq!(high(SAID, None, now), want, "옛 줄 {now}"); // L13: last가 없으면 first에서 셉니다
        }
        assert_eq!(
            (AGAIN_URGENT, AGAIN_HIGH),
            (chrono::Duration::days(1), chrono::Duration::days(3))
        );
    }

    #[test]
    fn a_failed_osv_lookup_is_new_again_from_the_next_local_date() {
        for (now, want) in [
            ("2026-12-21T07:03:10+09:00", false), // 알린 그때
            ("2026-12-21T23:59:50+09:00", false), // 같은 날짜의 끝
            ("2026-12-22T00:00:10+09:00", true),  // 다음 날짜의 처음
            ("2026-12-22T07:00:05+09:00", true),  // 다음 날 아침. 24시간에서 3분 5초 모자람
            ("2026-12-24T07:00:05+09:00", true),  // 알리지 못한 채 사흘이 지나도 새 것
        ] {
            assert_eq!(lookup_again("osv", "lookup:osv", now), want, "{now}");
        }
    }

    #[test]
    fn the_other_failed_lookups_do_not_come_again() {
        let month = "2027-01-20T07:00:05+09:00";
        let again: Vec<&str> = LOOKUPS
            .into_iter()
            .filter(|(_, word, key)| lookup_again(word, key, month))
            .map(|(_, word, _)| word)
            .collect();
        assert_eq!((again, LOOKUPS.len()), (vec!["osv"], 7)); // 나머지 여섯은 한 달이 지나도 새 것이 아님
    }

    // 낱말이 없는 조회 실패는 등급이 긴급이어도 다시 오지 않습니다(osv의 것은 위의 시험).
    #[test]
    fn only_urgent_and_high_vulns_come_again() {
        let month = "2027-01-20T07:00:05+09:00";
        for (kind, severity) in [
            (Kind::Vuln, Some(Severity::Medium)),
            (Kind::Vuln, Some(Severity::Low)),
            (Kind::Vuln, None),
            (Kind::Failed, Some(Severity::High)), // 실패한 올리기의 알림
            (Kind::Lookup, Some(Severity::Urgent)),
            (Kind::Newer, Some(Severity::High)),
        ] {
            assert!(
                !again(kind, severity, SAID, None, month),
                "{kind:?} {severity:?}"
            );
        }
        assert!(again(Kind::Vuln, Some(Severity::High), SAID, None, month)); // 거울
    }
}
