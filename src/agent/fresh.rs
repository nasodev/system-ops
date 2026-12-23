// 알림마다 새 것인지 정하고, 알린 키의 표에서 이어서 안 보인 키를 잊는 일과 주간 요약의 차례입니다.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, Utc};

use crate::agent::model::Notice;
use crate::agent::state::ToldEntry;

// 알린 키가 세는 실행에서 이만큼 이어서 안 보이면 표에서 지웁니다.
pub const FORGET_AFTER: u8 = 3;

// 주간 요약의 간격입니다.
pub const WEEK: chrono::Duration = chrono::Duration::days(7);

// 이번 실행이 무엇을 했는지입니다. good_check는 점검이 잘 끝남, planned는 고르기를 함입니다.
#[derive(Clone, Copy, Debug)]
pub struct RunFacts {
    pub good_check: bool,
    pub planned: bool,
}

// 표에 없는 키의 알림이 새 것입니다. 표에 있는 키가 이번에 보이면 그 줄의 missed를 0으로 하고,
// 보이지 않으면 이 실행이 그 키를 세는 실행일 때만 missed를 1 올려 FORGET_AFTER에 닿으면 지웁니다. 표에 줄을 넣지 않습니다.
pub fn settle_fresh(
    told: &mut BTreeMap<String, ToldEntry>,
    notices: &mut [Notice],
    facts: &RunFacts,
    uncompared: &BTreeSet<String>,
) {
    let mut seen = BTreeSet::new();
    for notice in notices.iter_mut() {
        match told.get_mut(&notice.key) {
            Some(entry) => {
                notice.fresh = false;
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
    last_weekly.is_none_or(|last| {
        day(last)
            .checked_add_signed(WEEK)
            .is_some_and(|due| day(now) >= due)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::model::{Kind, Name, Notice, Ver, Word};
    use crate::agent::state::ToldEntry;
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
        settle_fresh(&mut table, &mut notices, &GOOD, &BTreeSet::new());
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
}
