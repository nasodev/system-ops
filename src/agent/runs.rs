// 사람 없이 돈 점검(check --unattended)의 기록입니다. 데이터 폴더의 unattended.json(600)에 마지막 줄 둘만 둡니다:
// 예약이 띄운 것(schedule)과 손으로 친 것(hand). 짧은 잠금(unattended.lock) 아래에서 한 줄씩 바꿉니다.
// 때와 정해진 낱말만 담습니다. 오류의 글과 경로는 담지 않습니다.

use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::flock::{Flock, lock_within};
use crate::net::cache::write_private;

// 데이터 폴더 안의 기록 파일과 잠금 파일의 이름입니다.
pub const FILE: &str = "unattended.json";
pub const LOCK: &str = "unattended.lock";
// 끝난 지 이만큼 안의 점검만 agent wake가 씁니다(꼭 이만큼은 씁니다).
pub const FRESH: chrono::Duration = chrono::Duration::hours(3);

// 점검의 끝입니다. 잘 끝난 것과 그 밖의 것 둘뿐입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum End {
    Good,
    Failed,
}

// 누가 띄웠는지입니다. 파일에서는 자리(schedule, hand)로 갈립니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Schedule,
    Hand,
}

// 점검 하나입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub started: DateTime<Utc>,
    // 도는 중이거나 끊겼으면 둘 다 None입니다.
    pub ended: Option<DateTime<Utc>>,
    pub end: Option<End>,
    pub offline: bool,
    // agent wake가 이미 썼는지입니다.
    pub used: bool,
}

// 띄운 쪽마다의 마지막 점검입니다. 돈 적이 없는 자리는 None입니다.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Runs {
    pub schedule: Option<Row>,
    pub hand: Option<Row>,
}

// 잠금 없이 읽습니다(파일은 통째로 바뀝니다). 없거나 읽지 못하거나 깨졌으면 빈 것입니다. 아무 파일도 만들지 않습니다.
pub fn read(data_dir: &Path) -> Runs {
    std::fs::read_to_string(data_dir.join(FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

// 짧은 잠금 아래에서 그 자리의 줄만 바꿉니다. 다른 자리의 줄은 그대로 둡니다. 깨진 파일은 새로 씁니다.
// 잠금을 wait까지 쥐지 못했거나 쓰지 못하면 Err이고 있던 파일은 그대로입니다. 데이터 폴더는 만들지 않습니다.
pub fn put(data_dir: &Path, by: By, row: Row, wait: Duration) -> anyhow::Result<()> {
    let _held = hold(data_dir, wait)?;
    let mut runs = read(data_dir);
    match by {
        By::Schedule => runs.schedule = Some(row),
        By::Hand => runs.hand = Some(row),
    }
    write(data_dir, &runs)
}

// 쓸 수 있는 점검이 있으면 쓴 것으로 적고 그 끝난 때를 돌려줍니다. 쓸 수 없으면 Ok(None)이고 기록 파일을 고치지 않습니다.
// 기록이 없으면 아무 파일도 만들지 않습니다. 기록은 있는데 잠금 파일이 없던 때에는 잠금 파일이 생길 수 있습니다.
// 쓴 것으로 적지 못하면 Err입니다(부르는 쪽은 스스로 점검합니다).
// unchanged는 점검이 끝난 때를 받아, 보고서와 봇의 기록이 그 뒤로 바뀌지 않았는지 답합니다. 쓸 만한 줄이 있을 때만, 쓴 것으로 적기 바로 전에 한 번 부릅니다.
// 거짓이면 줄을 그대로 두고 Ok(None)입니다.
pub fn take(
    data_dir: &Path,
    now: DateTime<Utc>,
    wait: Duration,
    unchanged: &dyn Fn(DateTime<Utc>) -> bool,
) -> anyhow::Result<Option<DateTime<Utc>>> {
    // 잠금 파일을 만들지 않으려고 먼저 잠금 없이 봅니다. 기록이 없는 설치는 늘 여기서 끝납니다.
    if usable(&mut read(data_dir), now).is_none() {
        return Ok(None);
    }
    let _held = hold(data_dir, wait)?;
    let mut runs = read(data_dir);
    let Some((row, ended)) = usable(&mut runs, now) else {
        return Ok(None);
    };
    if !unchanged(ended) {
        return Ok(None);
    }
    row.used = true;
    write(data_dir, &runs)?;
    Ok(Some(ended))
}

// 가장 늦게 시작한 줄(같으면 예약의 줄)을 쓸 수 있으면 그 줄과 끝난 때입니다. 그 줄을 쓸 수 없으면 다른 줄은 보지 않습니다.
fn usable(runs: &mut Runs, now: DateTime<Utc>) -> Option<(&mut Row, DateTime<Utc>)> {
    let hand_is_last = match (&runs.schedule, &runs.hand) {
        (Some(schedule), Some(hand)) => hand.started > schedule.started,
        (schedule, _) => schedule.is_none(),
    };
    let last = if hand_is_last {
        &mut runs.hand
    } else {
        &mut runs.schedule
    };
    let row = last.as_mut()?;
    let ended = row.ended?;
    let counts = row.end == Some(End::Good)
        && !row.used
        && !row.offline
        && ended <= now
        && now - ended <= FRESH;
    counts.then_some((row, ended))
}

// 기록의 짧은 잠금을 wait까지 기다려 쥡니다.
fn hold(data_dir: &Path, wait: Duration) -> anyhow::Result<Flock> {
    let lock = data_dir.join(LOCK);
    lock_within(&lock, wait)
        .with_context(|| format!("잠금 파일을 잠글 수 없습니다: {}", lock.display()))?
        .context("사람 없이 돈 점검의 기록을 다른 명령이 쓰고 있습니다")
}

// 기록 파일을 통째로 바꿉니다. 잠금을 쥔 채로만 부릅니다.
fn write(data_dir: &Path, runs: &Runs) -> anyhow::Result<()> {
    let text = serde_json::to_string(runs)?;
    write_private(
        &data_dir.join(FILE),
        &format!("{text}\n"),
        "사람 없이 돈 점검의 기록",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn row(started: &str) -> Row {
        Row {
            started: at(started),
            ended: None,
            end: None,
            offline: false,
            used: false,
        }
    }

    #[test]
    fn each_starter_keeps_its_own_row() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (row("2001-01-02T06:00:00Z"), row("2001-01-02T06:30:00Z"));
        put(dir.path(), By::Schedule, first.clone(), Duration::ZERO).unwrap();
        put(dir.path(), By::Hand, second.clone(), Duration::ZERO).unwrap();
        assert_eq!(
            read(dir.path()),
            Runs {
                schedule: Some(first),
                hand: Some(second)
            }
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join(FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_missing_or_broken_file_reads_as_nothing_and_makes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path()), Runs::default());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        std::fs::write(dir.path().join(FILE), "demo {").unwrap();
        assert_eq!(read(dir.path()), Runs::default());
        let one = row("2001-01-02T06:00:00Z");
        put(dir.path(), By::Hand, one.clone(), Duration::ZERO).unwrap(); // 깨진 파일은 새로 씁니다
        assert_eq!(read(dir.path()).hand, Some(one));
    }

    #[test]
    fn put_fails_while_the_lock_is_held() {
        let dir = tempfile::tempdir().unwrap();
        let _held = lock_within(&dir.path().join(LOCK), Duration::ZERO)
            .unwrap()
            .unwrap();
        assert!(
            put(
                dir.path(),
                By::Hand,
                row("2001-01-02T06:00:00Z"),
                Duration::ZERO
            )
            .is_err()
        );
        assert!(!dir.path().join(FILE).exists());
    }

    fn good(now: DateTime<Utc>, ago: chrono::Duration) -> Row {
        let ended = now - ago;
        Row {
            started: ended - chrono::Duration::minutes(2),
            ended: Some(ended),
            end: Some(End::Good),
            offline: false,
            used: false,
        }
    }

    #[test]
    fn take_marks_the_row_used_and_gives_its_end_once() {
        let (dir, now) = (tempfile::tempdir().unwrap(), at("2001-01-02T07:00:00Z"));
        let row = good(now, FRESH); // 꼭 3시간
        put(dir.path(), By::Schedule, row.clone(), Duration::ZERO).unwrap();
        assert_eq!(
            take(dir.path(), now, Duration::ZERO, &|_| true).unwrap(),
            row.ended
        );
        assert_eq!(read(dir.path()).schedule, Some(Row { used: true, ..row }));
        assert_eq!(
            take(dir.path(), now, Duration::ZERO, &|_| true).unwrap(),
            None
        );
    }

    // 보고서를 묻는 것은 쓸 만한 줄이 있을 때뿐입니다(기록이 없는 설치는 보고서를 더 읽지 않습니다).
    #[test]
    fn take_asks_about_the_reports_only_for_a_usable_row() {
        let (dir, now) = (tempfile::tempdir().unwrap(), at("2001-01-02T07:00:00Z"));
        let asked = std::cell::RefCell::new(vec![]);
        let changed = |ended| {
            asked.borrow_mut().push(ended);
            false
        };
        let ask = || take(dir.path(), now, Duration::ZERO, &changed).unwrap();
        assert_eq!(ask(), None);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let row = good(now, chrono::Duration::hours(1));
        let used = Row {
            used: true,
            ..row.clone()
        };
        put(dir.path(), By::Schedule, used, Duration::ZERO).unwrap();
        assert_eq!(ask(), None);
        assert!(asked.borrow().is_empty());
        put(dir.path(), By::Schedule, row.clone(), Duration::ZERO).unwrap();
        assert_eq!(ask(), None);
        assert_eq!(*asked.borrow(), [row.ended.unwrap()]);
        assert_eq!(read(dir.path()).schedule, Some(row)); // 쓰지 않은 채입니다
    }

    #[test]
    fn take_looks_only_at_the_row_that_started_last() {
        let now = at("2001-01-02T07:00:00Z");
        let (old, new) = (
            good(now, chrono::Duration::hours(1)),
            good(now, chrono::Duration::minutes(5)),
        );
        let running = Row {
            ended: None,
            end: None,
            ..new.clone()
        };
        let failed = Row {
            end: Some(End::Failed),
            ..new.clone()
        };
        for (last, want) in [(new.clone(), new.ended), (running, None), (failed, None)] {
            for (first, second) in [(By::Schedule, By::Hand), (By::Hand, By::Schedule)] {
                let dir = tempfile::tempdir().unwrap();
                put(dir.path(), first, old.clone(), Duration::ZERO).unwrap();
                put(dir.path(), second, last.clone(), Duration::ZERO).unwrap();
                assert_eq!(
                    take(dir.path(), now, Duration::ZERO, &|_| true).unwrap(),
                    want
                );
            }
        }
    }

    // 시작한 때가 같으면 예약의 줄만 봅니다. 그 줄을 쓸 수 없으면 손으로 친 줄이 잘 끝났어도 쓰지 않습니다.
    #[test]
    fn take_looks_at_the_scheduled_row_when_both_started_together() {
        let now = at("2001-01-02T07:00:00Z");
        let hand = good(now, chrono::Duration::hours(1));
        let failed = Row {
            end: Some(End::Failed),
            ..hand.clone()
        };
        for (schedule, want) in [(hand.clone(), hand.ended), (failed, None)] {
            let dir = tempfile::tempdir().unwrap();
            put(dir.path(), By::Schedule, schedule, Duration::ZERO).unwrap();
            put(dir.path(), By::Hand, hand.clone(), Duration::ZERO).unwrap();
            assert_eq!(
                take(dir.path(), now, Duration::ZERO, &|_| true).unwrap(),
                want
            );
            assert_eq!(read(dir.path()).hand, Some(hand.clone()));
        }
    }

    #[test]
    fn take_is_an_error_when_the_mark_cannot_be_written() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, now) = (tempfile::tempdir().unwrap(), at("2001-01-02T07:00:00Z"));
        put(
            dir.path(),
            By::Hand,
            good(now, chrono::Duration::hours(1)),
            Duration::ZERO,
        )
        .unwrap();
        let before = std::fs::read(dir.path().join(FILE)).unwrap();
        let mode = |m| {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(m)).unwrap();
        };
        mode(0o500); // 잠금 파일은 이미 있어 쥘 수 있고, 새 파일만 만들지 못합니다
        let got = take(dir.path(), now, Duration::ZERO, &|_| true);
        mode(0o700);
        assert!(got.is_err());
        assert_eq!(std::fs::read(dir.path().join(FILE)).unwrap(), before);
    }
}
