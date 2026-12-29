// 알렸음으로 적는 명령(told): 목록의 JSON 꼴이 내준 알림을 알렸음으로 적습니다(설계 6.5).
// 내준 기록(given)의 키 가운데 저장된 목록에 있는 것만 알린 키의 표에 넣고, 내준 목록이 주간 요약이었으면 주간의 때를 옮깁니다.
// 내준 뒤 목록이 바뀌었으면(madeAt이 다르면) 아무것도 적지 않습니다. 끝으로 내준 기록을 비웁니다.
// 줄의 last는 새 것으로 내준 알림과 주간 요약에서만 옮기고, 값은 이 명령이 도는 때가 아니라 그 목록을 만든 때입니다.
// 새 버전 알림이면 알린 버전과 그 버전을 처음 알린 때(이 명령이 도는 때)도 적고, 같은 버전을 다시 알리면 그대로 둡니다.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};

use crate::agent::model::{Kind, Notice, Ver};
use crate::agent::state::{self, Given, Read, State, ToldEntry};

pub const CHANGED_LINE: &str = "목록이 바뀌어 표시하지 않았습니다";
pub const WRITE_ERROR: &str = "상태 파일을 쓰지 못했습니다";

#[derive(Debug, PartialEq, Eq)]
pub enum Told {
    Marked { count: usize, weekly: bool },
    Changed,
    Nothing,
}

// 상태 파일을 쓰지 못함
#[derive(Debug)]
pub struct Unsaved;

// 새 버전 알림이 알리는 버전입니다. 다른 종류의 알림이나 버전을 읽지 못한 알림이면 None입니다.
// 봇이 깔지 않는 항목의 것도 적습니다(뒤에 봇이 올리게 바꿔도 이미 알린 버전으로 깨어나지 않게).
fn told_version(notice: &Notice) -> Option<Ver> {
    (notice.kind == Kind::Newer && !notice.latest.as_str().is_empty())
        .then(|| notice.latest.clone())
}

// 상태 파일을 고쳐 쓰는 일 안에서 다시 봅니다: 목록이나 내준 기록이 없으면 Nothing, madeAt이 다르면 Changed(바꾸지 않습니다).
fn mark(state: &mut State, now: DateTime<Utc>) -> Told {
    let (Some(list), Some(given)) = (state.list.as_mut(), state.given.as_ref()) else {
        return Told::Nothing;
    };
    if given.made_at != list.made_at {
        return Told::Changed;
    }
    let Given { keys, weekly, .. } = given.clone();
    let listed: BTreeMap<&str, &Notice> = list
        .notices
        .iter()
        .map(|notice| (notice.key.as_str(), notice))
        .collect();
    // 적을 키마다 새 것으로 내줬는지(주간 요약이면 모두)와 알린 버전입니다. 아래에서 fresh를 끄기 전에 읽습니다.
    let marked: BTreeMap<String, (bool, Option<Ver>)> = keys
        .into_iter()
        .filter_map(|key| {
            let notice = *listed.get(key.as_str())?;
            Some((key, (notice.fresh || weekly, told_version(notice))))
        })
        .collect();
    for (key, (as_new, version)) in &marked {
        let entry = state.told.entry(key.clone()).or_insert(ToldEntry {
            first: now,
            missed: 0,
            last: None,
            version: None,
            version_at: None,
        });
        entry.missed = 0;
        if *as_new {
            entry.last = Some(list.made_at);
        }
        if version.is_some() && entry.version != *version {
            entry.version = version.clone();
            entry.version_at = Some(now);
        }
    }
    for notice in &mut list.notices {
        if marked.contains_key(&notice.key) {
            notice.fresh = false;
        }
    }
    if !marked.is_empty() {
        state.last_told = Some(now);
    }
    if weekly {
        state.last_weekly = Some(now);
        list.weekly = false;
    }
    state.given = None;
    Told::Marked {
        count: marked.len(),
        weekly,
    }
}

// 내준 키를 알렸음으로 적습니다. 목록과 내준 기록이 둘 다 있을 때만 상태 파일을 고쳐 씁니다(깨진 파일을 덮지 않습니다).
// 적었는데 저장하지 못했으면 Err입니다. Changed와 Nothing은 저장의 성패와 상관없이 그대로 돌려줍니다.
pub fn told(data_dir: &Path, now: DateTime<Utc>, wait: Duration) -> Result<Told, Unsaved> {
    match state::read(data_dir, now) {
        Read::Found(state) if state.list.is_some() && state.given.is_some() => {}
        _ => return Ok(Told::Nothing),
    }
    let changed = state::change(data_dir, now, wait, |state, _| mark(state, now));
    match changed.out {
        Told::Marked { .. } if changed.saved.is_err() => Err(Unsaved),
        out => Ok(out),
    }
}

// 찍을 한 줄입니다. Nothing은 찍지 않습니다.
pub fn told_line(told: &Told) -> Option<String> {
    match told {
        Told::Marked { count, weekly } => Some(format!(
            "알렸음으로 표시했습니다: {count}개{}",
            if *weekly { ", 주간 요약" } else { "" }
        )),
        Told::Changed => Some(CHANGED_LINE.to_string()),
        Told::Nothing => None,
    }
}

// 찍고 종료 코드를 돌려줍니다. 쓰지 못했으면 표준 오류에 고정된 글만 찍습니다(경로를 찍지 않습니다).
pub fn run() -> i32 {
    match told(
        &crate::paths::data_dir(),
        Utc::now(),
        crate::flock::SHORT_WAIT,
    ) {
        Ok(out) => {
            if let Some(line) = told_line(&out) {
                let _ = writeln!(std::io::stdout(), "{line}");
            }
            0
        }
        Err(Unsaved) => {
            eprintln!("오류: {WRITE_ERROR}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::give::{Env, give_json, testing::*};
    use crate::agent::model::Word;

    const ZERO: Duration = Duration::ZERO;

    fn given(keys: &[&str], weekly: bool, made_at: DateTime<Utc>) -> Given {
        Given {
            made_at,
            keys: keys.iter().map(|k| k.to_string()).collect(),
            weekly,
        }
    }

    #[test]
    fn only_the_given_keys_are_marked() {
        let dir = tempfile::tempdir().unwrap();
        seed(
            dir.path(),
            list_of(vec![newer("gh"), newer("node")], vec![], false, now()),
        );
        edit(dir.path(), |s| {
            s.given = Some(given(&["newer:demo-book/gh:behind"], false, now()))
        });
        assert_eq!(
            told(dir.path(), now(), ZERO).unwrap(),
            Told::Marked {
                count: 1,
                weekly: false
            }
        );
        let s = saved(dir.path());
        assert_eq!(
            s.told.keys().collect::<Vec<_>>(),
            ["newer:demo-book/gh:behind"]
        );
        assert_eq!(
            s.list
                .unwrap()
                .notices
                .iter()
                .map(|n| n.fresh)
                .collect::<Vec<_>>(),
            [false, true]
        );
        assert_eq!((s.last_told, s.given), (Some(now()), None));
        assert_eq!(
            told_line(&Told::Marked {
                count: 3,
                weekly: false
            })
            .as_deref(),
            Some("알렸음으로 표시했습니다: 3개")
        );
        assert_eq!(
            told_line(&Told::Marked {
                count: 3,
                weekly: true
            })
            .as_deref(),
            Some("알렸음으로 표시했습니다: 3개, 주간 요약")
        );
        assert_eq!(
            (
                told_line(&Told::Changed).as_deref(),
                told_line(&Told::Nothing)
            ),
            (Some("목록이 바뀌어 표시하지 않았습니다"), None)
        );
    }

    #[test]
    fn a_changed_made_at_marks_nothing_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path(), list_of(vec![newer("gh")], vec![], true, now()));
        edit(dir.path(), |s| {
            s.given = Some(given(
                &["newer:demo-book/gh:behind"],
                true,
                now() - chrono::Duration::minutes(1),
            ))
        });
        let before = saved(dir.path());
        assert_eq!(told(dir.path(), now(), ZERO).unwrap(), Told::Changed);
        let after = saved(dir.path());
        assert!(after.told.is_empty() && after.last_weekly.is_none() && after.list == before.list);
    }

    #[test]
    fn marked_notices_and_weekly_turn_off_in_the_saved_list() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path(), list_of(vec![newer("gh")], vec![], true, now()));
        give_json(&env(dir.path()));
        told(dir.path(), now(), ZERO).unwrap();
        let v: serde_json::Value = serde_json::from_str(&give_json(&env(dir.path()))).unwrap();
        assert_eq!(
            (&v["weekly"], &v["notices"][0]["fresh"]),
            (&serde_json::json!(false), &serde_json::json!(false))
        );
    }

    #[test]
    fn a_stale_give_leaves_the_weekly_time_alone() {
        let dir = tempfile::tempdir().unwrap();
        seed(
            dir.path(),
            list_of(
                vec![newer("gh")],
                vec![],
                true,
                now() - chrono::Duration::minutes(30),
            ),
        );
        give_json(&env(dir.path()));
        let later = now() + chrono::Duration::minutes(31);
        give_json(&Env {
            now: later,
            ..env(dir.path())
        });
        assert_eq!(told(dir.path(), later, ZERO).unwrap(), Told::Nothing);
        assert!(saved(dir.path()).last_weekly.is_none());
    }

    #[test]
    fn the_weekly_time_moves_only_when_the_given_list_was_weekly() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path(), list_of(vec![newer("gh")], vec![], true, now()));
        edit(dir.path(), |s| {
            s.given = Some(given(&["newer:demo-book/gh:behind"], false, now()))
        });
        assert_eq!(
            told(dir.path(), now(), ZERO).unwrap(),
            Told::Marked {
                count: 1,
                weekly: false
            }
        );
        let s = saved(dir.path());
        assert_eq!((s.last_weekly, s.list.unwrap().weekly), (None, true));
    }

    #[test]
    fn last_told_moves_only_when_a_key_was_marked() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path(), list_of(vec![], vec![], true, now()));
        edit(dir.path(), |s| s.given = Some(given(&[], true, now())));
        assert_eq!(
            told(dir.path(), now(), ZERO).unwrap(),
            Told::Marked {
                count: 0,
                weekly: true
            }
        );
        let s = saved(dir.path());
        assert_eq!((s.last_told, s.last_weekly), (None, Some(now())));
    }

    #[test]
    fn no_list_or_no_given_record_does_nothing() {
        // 빈 폴더: agent.json이 생기지 않는다
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(told(empty.path(), now(), ZERO).unwrap(), Told::Nothing);
        assert!(!empty.path().join("agent.json").exists());
        // 목록만 있고 내준 기록이 없다: 파일의 바이트가 그대로다
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path(), list_of(vec![newer("gh")], vec![], true, now()));
        let file = dir.path().join("agent.json");
        let before = std::fs::read(&file).unwrap();
        assert_eq!(saved(dir.path()).given, None);
        assert_eq!(told(dir.path(), now(), ZERO).unwrap(), Told::Nothing);
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }

    #[test]
    fn a_second_told_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path(), list_of(vec![newer("gh")], vec![], true, now()));
        give_json(&env(dir.path()));
        assert_eq!(
            told(dir.path(), now(), ZERO).unwrap(),
            Told::Marked {
                count: 1,
                weekly: true
            }
        );
        let later = now() + chrono::Duration::minutes(1);
        assert_eq!(told(dir.path(), later, ZERO).unwrap(), Told::Nothing);
        assert_eq!(saved(dir.path()).last_weekly, Some(now()));
    }

    #[test]
    fn an_already_told_key_keeps_its_first_time() {
        let dir = tempfile::tempdir().unwrap();
        let key = "newer:demo-book/gh:behind";
        let first = now() - chrono::Duration::days(3);
        seed(dir.path(), list_of(vec![newer("gh")], vec![], false, now()));
        edit(dir.path(), |s| {
            s.told.insert(
                key.to_string(),
                ToldEntry {
                    first,
                    missed: 2,
                    last: None,
                    version: None,
                    version_at: None,
                },
            );
            s.given = Some(given(&[key], false, now()));
        });
        assert_eq!(
            told(dir.path(), now(), ZERO).unwrap(),
            Told::Marked {
                count: 1,
                weekly: false
            }
        );
        assert_eq!(
            saved(dir.path()).told.get(key),
            Some(&ToldEntry {
                first,
                missed: 0,
                last: Some(now()),
                version: Some(Ver::of(Some("2.1.4"))),
                version_at: Some(now())
            })
        );
    }

    #[test]
    fn a_failed_write_is_an_error_without_a_path() {
        let ready = |dir: &std::path::Path| {
            seed(dir, list_of(vec![newer("gh")], vec![], false, now()));
            edit(dir, |s| {
                s.given = Some(given(&["newer:demo-book/gh:behind"], false, now()))
            });
        };
        // 잠금을 남이 쥔 채 기다림 0
        let dir = tempfile::tempdir().unwrap();
        ready(dir.path());
        let _held = held(dir.path());
        assert!(matches!(told(dir.path(), now(), ZERO), Err(Unsaved)));
        // agent-state.lock을 지우고 그 자리에 폴더
        let dir = tempfile::tempdir().unwrap();
        ready(dir.path());
        let lock = dir.path().join("agent-state.lock");
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
        assert!(matches!(told(dir.path(), now(), ZERO), Err(Unsaved)));
        assert_eq!(WRITE_ERROR, "상태 파일을 쓰지 못했습니다");
        assert!(!WRITE_ERROR.contains('/'));
    }

    #[test]
    fn last_moves_only_for_a_notice_given_as_new_or_in_a_weekly_list() {
        let key = "newer:demo-book/gh:behind";
        let (old, mid) = (
            now() - chrono::Duration::days(5),
            now() - chrono::Duration::days(2),
        );
        let made = now() - chrono::Duration::minutes(5); // 목록을 만든 때. 알린 때(now())보다 앞입니다.
        let line = |last| {
            Some(ToldEntry {
                first: old,
                missed: 2,
                last,
                version: None,
                version_at: None,
            })
        };
        // (이름, 저장된 알림의 fresh, 내준 목록의 weekly, 앞의 줄, 뒤의 first, 뒤의 last)
        let cases = [
            ("새 것, 표에 없음", true, false, None, now(), Some(made)),
            (
                "다시 새 것이 된 알림",
                true,
                false,
                line(Some(mid)),
                old,
                Some(made),
            ),
            (
                "새 것이 아님(다른 알림 때문에 알린 날)",
                false,
                false,
                line(Some(mid)),
                old,
                Some(mid),
            ),
            (
                "새 것이 아님, last가 없는 옛 줄",
                false,
                false,
                line(None),
                old,
                None,
            ),
            (
                "새 것이 아님, 주간 요약",
                false,
                true,
                line(Some(mid)),
                old,
                Some(made),
            ),
            ("새 것이 아님, 표에 없음", false, false, None, now(), None),
        ];
        for (name, fresh, weekly, before, first, last) in cases {
            let dir = tempfile::tempdir().unwrap();
            seed(
                dir.path(),
                list_of(
                    vec![Notice {
                        fresh,
                        ..newer("gh")
                    }],
                    vec![],
                    weekly,
                    made,
                ),
            );
            edit(dir.path(), |s| {
                s.told.extend(before.map(|entry| (key.to_string(), entry)));
                s.given = Some(given(&[key], weekly, made));
            });
            told(dir.path(), now(), ZERO).unwrap();
            assert_eq!(
                saved(dir.path()).told.get(key),
                Some(&ToldEntry {
                    first,
                    missed: 0,
                    last,
                    version: Some(Ver::of(Some("2.1.4"))),
                    version_at: Some(now())
                }),
                "{name}"
            );
        }
    }

    // 한 목록을 두 번 내주고 두 번 알려도 두 번째는 last를 옮기지 않습니다(두 번째에는 새 것도 주간 요약도 아닙니다).
    // 옮기는 값은 늘 목록을 만든 때라, 두 번째가 옮기는지 보이게 사이에 last를 다른 지난 때로 바꿔 둡니다.
    #[test]
    fn a_second_give_of_the_same_list_does_not_move_last_again() {
        let dir = tempfile::tempdir().unwrap();
        let key = "newer:demo-book/gh:behind";
        let made = now() - chrono::Duration::minutes(5);
        seed(dir.path(), list_of(vec![newer("gh")], vec![], true, made));
        give_json(&env(dir.path()));
        told(dir.path(), now(), ZERO).unwrap();
        assert_eq!(saved(dir.path()).told[key].last, Some(made));
        let past = made - chrono::Duration::days(1);
        edit(dir.path(), |s| {
            s.told.get_mut(key).unwrap().last = Some(past)
        });
        let later = now() + chrono::Duration::minutes(10);
        give_json(&Env {
            now: later,
            ..env(dir.path())
        });
        assert_eq!(
            told(dir.path(), later, ZERO).unwrap(),
            Told::Marked {
                count: 1,
                weekly: false
            }
        );
        let want = ToldEntry {
            first: now(),
            missed: 0,
            last: Some(past),
            version: Some(Ver::of(Some("2.1.4"))),
            version_at: Some(now()),
        };
        assert_eq!(saved(dir.path()).told.get(key), Some(&want));
    }

    #[test]
    fn telling_a_newer_version_moves_its_version_time_only_when_it_changed() {
        let key = "newer:demo-book/gh:behind";
        let before = now() - chrono::Duration::days(2);
        let ver = |version: &str| Some(Ver::of(Some(version)));
        // 알림을 알린 뒤의 (버전, 그 버전을 처음 알린 때)입니다.
        let tell = |notice: Notice, version: Option<Ver>, version_at| {
            let dir = tempfile::tempdir().unwrap();
            seed(dir.path(), list_of(vec![notice], vec![], false, now()));
            edit(dir.path(), |s| {
                let entry = ToldEntry {
                    first: before,
                    missed: 0,
                    last: None,
                    version,
                    version_at,
                };
                s.told.insert(key.to_string(), entry);
                s.given = Some(given(&[key], false, now()));
            });
            told(dir.path(), now(), ZERO).unwrap();
            let entry = saved(dir.path()).told[key].clone();
            assert_eq!(entry.first, before);
            (entry.version, entry.version_at)
        };
        // 저장된 알림의 최신은 2.1.4입니다.
        for hands in ["install", "notify"] {
            let newer = || Notice {
                hands: Word::fixed(hands),
                ..newer("gh")
            };
            assert_eq!(
                tell(newer(), ver("2.1.3"), Some(before)),
                (ver("2.1.4"), Some(now()))
            );
            assert_eq!(
                tell(newer(), ver("2.1.4"), Some(before)),
                (ver("2.1.4"), Some(before))
            );
            // 언제 알렸는지 모르는 옛 줄은 같은 버전이면 모르는 채로 둔다
            assert_eq!(tell(newer(), ver("2.1.4"), None), (ver("2.1.4"), None));
            assert_eq!(tell(newer(), None, None), (ver("2.1.4"), Some(now())));
        }
        // 버전을 읽지 못한 알림과 다른 종류의 알림은 적지 않는다
        for notice in [
            Notice {
                latest: Ver::of(None),
                ..newer("gh")
            },
            Notice {
                kind: Kind::Ended,
                ..newer("gh")
            },
        ] {
            assert_eq!(
                tell(notice.clone(), ver("2.1.3"), Some(before)),
                (ver("2.1.3"), Some(before))
            );
            assert_eq!(tell(notice, None, None), (None, None));
        }
    }
}
