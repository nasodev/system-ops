//! 사람 없이 올리지 못한 항목의 시도 기록입니다(설계 6.9의 R3, 가55~가59).
//! `update --allowed`의 진짜 실행이 보내기 바로 전에 보낼 항목마다 끝의 낱말 없이 적고, 답을 받은 뒤 `올림`이면 지우고
//! 그 밖이면 끝의 낱말(`failed`, `unknown`, `blocked`, `device`)을 적습니다. 도중에 끝나면 낱말 없는 기록이 남아 `cut`으로 읽힙니다.
//! 고르기는 시작한 때가 72시간 안인 기록이 있는 항목을 고르지 않습니다. 직접 꼴과 화면의 올리기는 이 기록을 읽지도 쓰지도 않습니다.
//! 파일은 데이터 폴더의 `allowed-attempts.json`(600)이고, 짧은 잠금(`allowed-attempts.lock`) 아래에서 읽고 고쳐 씁니다.
//! 찍지 않고, 시계와 데이터 폴더는 부르는 쪽이 값으로 넘깁니다.

use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::{Config, ItemKind, Opinion};
use crate::flock::lock_within;
use crate::net::cache::{create_private_dir, write_private};
use crate::update::version::Exact3;

/// 데이터 폴더 안의 기록 파일 이름.
pub const FILE: &str = "allowed-attempts.json";
/// 데이터 폴더 안의 잠금 파일 이름. 내용은 쓰지 않고 지우지도 않는다.
pub const LOCK: &str = "allowed-attempts.lock";
/// 쉬는 길이. 시작한 때부터 이만큼이 차기 전까지 그 항목을 고르지 않는다(`pick::WAIT`와 같은 길이).
pub const REST: chrono::Duration = chrono::Duration::hours(72);

/// 끝의 낱말: 실패, 결과를 모름, 하지 못함, 장비 줄(닿지 못함·읽지 못함·다른 올리기).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum End {
    Failed,
    Unknown,
    Blocked,
    Device,
}

/// 항목(장비·이름) 하나의 시도. 올리려던 버전과 시작한 때를 적는다. 끝의 낱말이 없으면 도중에 끊긴 것이다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub device: String,
    pub name: String,
    pub to: String,
    pub started: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<End>,
}

/// 기록 파일이 있는데 읽을 수 없다(읽기 오류, UTF-8이 아님, 풀리지 않음, 다른 판).
#[derive(Debug)]
pub struct Unreadable;

// 파일의 꼴: {"schema":1,"attempts":[…]}
#[derive(Serialize, Deserialize)]
struct Stored {
    schema: u32,
    attempts: Vec<Attempt>,
}

// 이 파일의 판 번호.
const SCHEMA: u32 = 1;

/// 기록을 읽는다. 파일이 없으면 빈 것이다. 잠금을 쥐지 않는다(쓰기는 이름 바꾸기라 반쯤 쓰인 파일은 보이지 않는다).
pub fn read(data_dir: &Path) -> Result<Vec<Attempt>, Unreadable> {
    let bytes = match std::fs::read(data_dir.join(FILE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(Unreadable),
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| Unreadable)?;
    let stored: Stored = serde_json::from_str(text).map_err(|_| Unreadable)?;
    if stored.schema != SCHEMA {
        return Err(Unreadable);
    }
    Ok(stored.attempts)
}

/// 짧은 잠금 아래에서 기록을 읽어 `work`로 고치고 한 줄로 다시 쓴다(600). 데이터 폴더가 없으면 만든다.
/// 잠금을 `wait`까지 쥐지 못함, 잠금의 오류, 읽을 수 없는 기록, 쓰기 실패는 모두 `Err`이고 그때는 쓰지 않는다.
pub fn change(
    data_dir: &Path,
    wait: Duration,
    work: impl FnOnce(&mut Vec<Attempt>),
) -> anyhow::Result<()> {
    create_private_dir(data_dir)
        .with_context(|| format!("폴더를 만들 수 없습니다: {}", data_dir.display()))?;
    let lock = data_dir.join(LOCK);
    let Some(_held) = lock_within(&lock, wait)
        .with_context(|| format!("잠금 파일을 잠글 수 없습니다: {}", lock.display()))?
    else {
        anyhow::bail!("시도 기록의 잠금을 쥐지 못했습니다");
    };
    let mut attempts = read(data_dir)
        .map_err(|Unreadable| anyhow::anyhow!("시도 기록 파일을 읽을 수 없습니다"))?;
    work(&mut attempts);
    let text = serde_json::to_string(&Stored {
        schema: SCHEMA,
        attempts,
    })?;
    write_private(&data_dir.join(FILE), &format!("{text}\n"), "시도 기록 파일")
}

/// 끝의 낱말. 없으면 `cut`(도중에 끊김)이다.
pub fn word(attempt: &Attempt) -> &'static str {
    match attempt.end {
        Some(End::Failed) => "failed",
        Some(End::Unknown) => "unknown",
        Some(End::Blocked) => "blocked",
        Some(End::Device) => "device",
        None => "cut",
    }
}

/// 그 장비·이름의 쉬는 기록: `started <= now < started + REST`. 시작한 때가 앞날인 기록은 쉬게 하지 않는다
/// (시계가 틀렸던 기록 하나가 그 항목을 끝없이 묶지 않게).
pub fn resting<'a>(
    attempts: &'a [Attempt],
    device: &str,
    name: &str,
    now: DateTime<Utc>,
) -> Option<&'a Attempt> {
    attempts.iter().find(|attempt| {
        attempt.device == device
            && attempt.name == name
            && attempt.started <= now
            && now < attempt.started + REST
    })
}

/// 치울 기록을 지우고 그 수를 돌려준다. 남은 것의 차례는 그대로다.
/// 그 장비·이름의 프로그램 항목이 등록에 없거나 의견이 올려도 됨이 아닌 기록, 그리고 `installed(장비, 이름)`이 준 버전과
/// 기록의 버전이 둘 다 `숫자.숫자.숫자`이고 앞의 것이 뒤의 것 이상인 기록을 지운다. 버전이 없거나 견줄 수 없으면 둔다.
pub fn sweep(
    attempts: &mut Vec<Attempt>,
    cfg: &Config,
    installed: &dyn Fn(&str, &str) -> Option<String>,
) -> usize {
    let before = attempts.len();
    attempts.retain(|attempt| {
        let allowed = cfg
            .find_item_on(Some(&attempt.device), ItemKind::Program, &attempt.name)
            .is_some_and(|item| item.opinion() == Opinion::Allow);
        let raised = installed(&attempt.device, &attempt.name)
            .and_then(|version| Exact3::parse(&version))
            .zip(Exact3::parse(&attempt.to))
            .is_some_and(|(have, to)| have >= to);
        allowed && !raised
    });
    before - attempts.len()
}

/// 같은 장비·이름의 기록을 지우고 끝에 넣는다.
pub fn put(attempts: &mut Vec<Attempt>, attempt: Attempt) {
    attempts.retain(|old| !(old.device == attempt.device && old.name == attempt.name));
    attempts.push(attempt);
}

/// 그 장비·이름의 기록을 닫는다: `None`이면 지우고, `Some`이면 끝의 낱말을 적는다. 기록이 없으면 아무것도 하지 않는다.
pub fn close(attempts: &mut Vec<Attempt>, device: &str, name: &str, end: Option<End>) {
    match end {
        None => attempts.retain(|attempt| !(attempt.device == device && attempt.name == name)),
        Some(end) => {
            for attempt in attempts.iter_mut() {
                if attempt.device == device && attempt.name == name {
                    attempt.end = Some(end);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ItemConfig, ItemKind};
    use std::os::unix::fs::PermissionsExt;

    const CUT: &str = r#"{"schema":1,"attempts":[{"device":"demo-book","name":"claude","to":"2.1.98","started":"2026-12-18T03:04:05Z"}]}"#;

    fn attempt(device: &str, to: &str, end: Option<End>) -> Attempt {
        Attempt {
            device: device.into(),
            name: "claude".into(),
            to: to.into(),
            started: "2026-12-18T03:04:05Z".parse().unwrap(),
            end,
        }
    }

    // demo-book의 프로그램 claude 하나(의견은 받은 값)인 설정, 그 설정에서 demo-book claude의 기록 하나가 치워진 수(0이나 1)
    fn cfg(opinion: Option<&str>) -> Config {
        let mut item = ItemConfig::new(ItemKind::Program, "claude");
        (item.device, item.update) = (Some("demo-book".into()), opinion.map(str::to_string));
        Config {
            items: vec![item],
            ..Config::default()
        }
    }

    fn swept(cfg: &Config, to: &str, installed: Option<&str>) -> usize {
        let mut list = vec![attempt("demo-book", to, Some(End::Failed))];
        let n = sweep(&mut list, cfg, &|device: &str, name: &str| {
            if (device, name) == ("demo-book", "claude") {
                installed.map(str::to_string)
            } else {
                None
            }
        });
        assert_eq!(n + list.len(), 1);
        n
    }

    #[test]
    fn a_missing_file_reads_as_no_attempts_and_a_broken_one_as_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        // 파일이 없거나 폴더째 없으면 빈 것
        assert!(
            read(dir.path()).unwrap().is_empty()
                && read(&dir.path().join("none")).unwrap().is_empty()
        );
        // 넷 밖의 낱말
        let done = CUT.replace("\"}]}", "\",\"end\":\"done\"}]}");
        for broken in [
            "",
            "{",
            "[]",
            r#"{"attempts":[]}"#,
            r#"{"schema":2,"attempts":[]}"#,
            r#"{"schema":1,"attempts":[{"device":"demo-book"}]}"#,
            done.as_str(),
        ] {
            std::fs::write(&file, broken).unwrap();
            // 깨진 기록 위에는 쓰지 않는다.
            assert!(
                read(dir.path()).is_err()
                    && change(dir.path(), Duration::ZERO, |all| all.clear()).is_err(),
                "{broken}"
            );
            assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
        }
        // UTF-8이 아닌 것, 그 자리의 폴더
        std::fs::write(&file, b"\xff\xfe").unwrap();
        assert!(read(dir.path()).is_err());
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(read(dir.path()).is_err());
    }

    #[test]
    fn the_record_file_is_private_and_written_whole() {
        let dir = tempfile::tempdir().unwrap();
        // 데이터 폴더가 없으면 만든다.
        let data = dir.path().join("data");
        change(&data, Duration::ZERO, |all| {
            put(all, attempt("demo-book", "2.1.98", Some(End::Failed)));
            put(all, attempt("demo-mini", "2.1.98", None));
        })
        .unwrap();
        // 결정 12의 꼴: 한 줄이고 끝의 낱말이 없으면 칸이 없다.
        let text = std::fs::read_to_string(data.join(FILE)).unwrap();
        assert_eq!(
            text.trim_end(),
            r#"{"schema":1,"attempts":[{"device":"demo-book","name":"claude","to":"2.1.98","started":"2026-12-18T03:04:05Z","end":"failed"},{"device":"demo-mini","name":"claude","to":"2.1.98","started":"2026-12-18T03:04:05Z"}]}"#
        );
        assert_eq!(
            std::fs::metadata(data.join(FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let mut names: Vec<String> = std::fs::read_dir(&data)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        // 임시 파일이 남지 않는다.
        assert_eq!(names, [FILE, LOCK]);
        change(&data, Duration::ZERO, |all| {
            put(all, attempt("demo-book", "2.1.99", None));
            close(all, "demo-mini", "claude", Some(End::Device));
            close(all, "demo-gone", "claude", Some(End::Failed));
        })
        .unwrap();
        // 한 항목에 하나(다시 넣으면 덮는다). 없는 기록의 끝은 적지 않는다.
        assert_eq!(
            read(&data).unwrap(),
            [
                attempt("demo-mini", "2.1.98", Some(End::Device)),
                attempt("demo-book", "2.1.99", None)
            ]
        );
        change(&data, Duration::ZERO, |all| {
            close(all, "demo-mini", "claude", None)
        })
        .unwrap();
        // 끝이 None이면 지운다.
        assert_eq!(read(&data).unwrap(), [attempt("demo-book", "2.1.99", None)]);
        // 쥔 잠금 아래에서는 쓰지 못한다(기다림 0).
        let held = crate::flock::lock_within(&data.join(LOCK), Duration::ZERO)
            .unwrap()
            .unwrap();
        assert!(
            change(&data, Duration::ZERO, |all| all.clear()).is_err()
                && read(&data).unwrap().len() == 1
        );
        drop(held);
    }

    #[test]
    fn an_attempt_without_an_end_reads_as_cut() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), CUT).unwrap();
        let list = read(dir.path()).unwrap();
        assert_eq!((list.len(), list[0].end, word(&list[0])), (1, None, "cut"));
        for (end, want) in [
            (End::Failed, "failed"),
            (End::Unknown, "unknown"),
            (End::Blocked, "blocked"),
            (End::Device, "device"),
        ] {
            // 낱말은 넷이고, 끝이 무엇이든 쉬게 한다(가56).
            let a = attempt("demo-book", "2.1.98", Some(end));
            assert_eq!(
                (
                    word(&a),
                    serde_json::to_string(&end).unwrap(),
                    resting(std::slice::from_ref(&a), "demo-book", "claude", a.started).is_some()
                ),
                (want, format!("\"{want}\""), true),
                "{want}"
            );
        }
    }

    #[test]
    fn a_raised_version_sweeps_the_attempt() {
        for (installed, n) in [
            ("2.1.98", 1),
            ("2.1.99", 1),
            ("2.2.0", 1),
            ("10.0.0", 1),
            ("2.1.97", 0),
            ("2.1.9", 0),
        ] {
            assert_eq!(
                swept(&cfg(Some("allow")), "2.1.98", Some(installed)),
                n,
                "{installed}"
            );
        }
    }

    #[test]
    fn an_incomparable_version_keeps_the_attempt() {
        for (installed, to) in [
            (None, "2.1.98"),
            (Some("2.1"), "2.1.98"),
            (Some("2.1.99-beta"), "2.1.98"),
            (Some("v2.1.99"), "2.1.98"),
            (Some(""), "2.1.98"),
            (Some("2.1.99"), "demo"),
            (Some("2.1.99"), "2.1"),
        ] {
            assert_eq!(
                swept(&cfg(Some("allow")), to, installed),
                0,
                "{installed:?} {to}"
            );
        }
    }

    #[test]
    fn an_unregistered_or_notify_only_item_sweeps_its_attempt() {
        let allow = cfg(Some("allow"));
        // 의견이 꺼짐(둘), 등록에 없음, 거울(올려도 됨이면 둔다)
        assert_eq!(
            [
                swept(&cfg(None), "2.1.98", None),
                swept(&cfg(Some("notify")), "2.1.98", None),
                swept(&Config::default(), "2.1.98", None),
                swept(&allow, "2.1.98", None)
            ],
            [1, 1, 1, 0]
        );
        // 다른 장비의 같은 이름과 같은 장비의 다른 이름은 등록에 없는 것이다.
        let mut list = vec![
            attempt("demo-book", "2.1.98", None),
            attempt("demo-mini", "2.1.98", None),
            Attempt {
                name: "gh".into(),
                ..attempt("demo-book", "1.0.0", None)
            },
        ];
        assert_eq!(
            (sweep(&mut list, &allow, &|_: &str, _: &str| None), list),
            (2, vec![attempt("demo-book", "2.1.98", None)])
        );
    }

    #[test]
    fn change_makes_a_missing_data_folder_private() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("data");
        assert!(change(&dir, Duration::ZERO, |all| all.clear()).is_ok());
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
}
