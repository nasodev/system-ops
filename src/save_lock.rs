// 설정 저장의 잠금입니다. 설정 파일을 읽어 고쳐 저장하는 길 모두가 이것을 쥐어, 겹친 저장이 서로의 변경을 지우지 않게 합니다.
// 설정 파일 옆의 save.lock에 프로세스 사이의 파일 잠금을 겁니다. 점검 잠금(check.lock)과 다른 파일입니다.
// 점검 잠금과 달리 곧바로 거절하지 않고 윗값(SAVE_LOCK_WAIT)까지 기다리며, 그래도 쥐지 못하면 SaveLockBusy로 끝납니다.
// 점검 잠금도 쥐는 길은 점검 잠금을 먼저 쥐고 그다음 이 잠금을 쥡니다. 이 잠금을 쥔 채로는 다른 잠금을 쥐지 않고,
// ssh와 네트워크를 쓰지 않고, 사용자에게 묻지 않습니다. 같은 프로세스 안에서도 파일을 따로 연 것끼리는 서로 막으므로
// 쥔 채로 다시 쥐면 안쪽이 윗값에서 SaveLockBusy로 끝납니다. 저장하는 길 하나에서 한 번만 쥡니다.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Context;

use crate::flock::Flock;

// 잠금 파일의 이름입니다. 설정 파일과 같은 폴더에 둡니다. 내용은 쓰지 않고 지우지도 않습니다.
pub const SAVE_LOCK_FILE: &str = "save.lock";

// 잠금을 기다리는 윗값입니다. 저장은 보통 수십 밀리초에 끝납니다.
pub const SAVE_LOCK_WAIT: Duration = Duration::from_secs(3);

// 잠금이 잡혀 있을 때 다시 해 보는 간격입니다.
const RETRY_EVERY: Duration = Duration::from_millis(25);

// 윗값까지 기다려도 설정 저장의 잠금을 쥐지 못했습니다. 아무것도 쓰지 않았습니다. 화면 API는 409로 바꿉니다.
#[derive(Debug, thiserror::Error)]
#[error(
    "저장하지 않았습니다. 다른 명령이나 화면 서버가 설정을 저장하고 있습니다. 잠시 뒤에 다시 하세요"
)]
pub struct SaveLockBusy;

// 그 설정 파일의 잠금 파일 경로입니다.
pub fn lock_path(cfg_path: &Path) -> PathBuf {
    cfg_path.with_file_name(SAVE_LOCK_FILE)
}

// 설정 저장의 잠금을 쥐고 있다는 표입니다. with_save_lock 안에서만 만들어 work에 빌려줍니다.
// 설정을 저장하는 함수(Config::save_held, devices::write_marker_held)가 이것을 받아, 잠금 없이 부르는 저장은 컴파일되지 않습니다.
// 복사하거나 기본값으로 만들 수 없게 파생을 붙이지 않습니다.
pub struct SaveLock {
    _held: (),
}

// 설정 저장의 잠금을 쥐고 work를 돌립니다. 잠금은 work가 끝날 때(오류나 panic으로 끝나도) 풀립니다.
// work는 잠금을 쥐고 있다는 표(SaveLock)를 받습니다.
// 쥐지 못하면 work를 부르지 않고 SaveLockBusy로 끝납니다. 오류에 글을 덧붙이지 않습니다.
pub fn with_save_lock<T>(
    cfg_path: &Path,
    work: impl FnOnce(&SaveLock) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let _held = acquire(cfg_path, wait_for(cfg_path))?;
    work(&SaveLock { _held: () })
}

#[cfg(not(test))]
fn wait_for(_cfg_path: &Path) -> Duration {
    SAVE_LOCK_WAIT
}

// 시험에서는 testing::set_wait가 그 경로에 준 값이 이깁니다.
#[cfg(test)]
fn wait_for(cfg_path: &Path) -> Duration {
    testing::wait(cfg_path).unwrap_or(SAVE_LOCK_WAIT)
}

// 잠금 파일을 열어(없으면 600으로 만들어) 배타 잠금을 겁니다. 잡혀 있으면 wait까지 25밀리초마다 다시 해 봅니다.
// 돌려받은 가드를 들고 있는 동안 잠금이 유지되고, 버려지면 먼저 잠금을 푼 뒤 닫습니다(또는 프로세스가 끝나면 풀립니다).
// 닫기만 하면 그 순간 다른 스레드가 띄우는 자식이 쥔 서술자의 사본 때문에 잠금이 잠깐 남기 때문입니다(crate::flock).
fn acquire(cfg_path: &Path, wait: Duration) -> anyhow::Result<Flock> {
    use std::os::unix::fs::OpenOptionsExt;

    // 설정 폴더가 아직 없으면 저장(Config::save)처럼 먼저 만듭니다.
    if let Some(parent) = cfg_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("폴더를 만들 수 없습니다: {}", parent.display()))?;
    }
    let path = lock_path(cfg_path);
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)
        .with_context(|| format!("잠금 파일을 열 수 없습니다: {}", path.display()))?;
    let deadline = Instant::now() + wait;
    loop {
        // try_lock: 기다리지 않고 잠금을 시도합니다. 끝없이 기다리는 lock은 쓰지 않습니다.
        match file.try_lock() {
            Ok(()) => return Ok(crate::flock::holding(file)),
            Err(std::fs::TryLockError::WouldBlock) => {
                #[cfg(test)]
                testing::note_blocked(cfg_path);
                let now = Instant::now();
                if now >= deadline {
                    return Err(SaveLockBusy.into());
                }
                std::thread::sleep((deadline - now).min(RETRY_EVERY));
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(e)
                    .with_context(|| format!("잠금 파일을 잠글 수 없습니다: {}", path.display()));
            }
        }
    }
}

// 시험이 윗값을 짧게 주고, 기다리는 저장이 정말 막혔는지 보는 도구입니다. 설정 파일 경로마다 따로 둡니다.
#[cfg(test)]
pub mod testing {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

    // 설정 파일 경로 → (시험이 준 윗값, 잠금에서 막힌 횟수)
    type Registry = HashMap<PathBuf, (Option<Duration>, usize)>;

    static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(Default::default);

    // 다른 시험이 panic해 독이 든 자물쇠여도 안의 값을 꺼내 씁니다.
    fn registry() -> MutexGuard<'static, Registry> {
        REGISTRY.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // 그 설정 파일의 저장이 잠금을 기다리는 윗값을 바꿉니다.
    pub fn set_wait(cfg_path: &Path, wait: Duration) {
        registry().entry(cfg_path.to_path_buf()).or_default().0 = Some(wait);
    }

    pub(super) fn wait(cfg_path: &Path) -> Option<Duration> {
        registry().get(cfg_path).and_then(|entry| entry.0)
    }

    pub(super) fn note_blocked(cfg_path: &Path) {
        registry().entry(cfg_path.to_path_buf()).or_default().1 += 1;
    }

    // 그 설정 파일의 저장이 잠금에서 막힌 횟수입니다.
    pub fn blocked(cfg_path: &Path) -> usize {
        registry().get(cfg_path).map_or(0, |entry| entry.1)
    }

    // 잠금을 쥔 가드를 돌려줍니다. 등록부의 윗값과 상관없이 SAVE_LOCK_WAIT까지 기다립니다.
    pub fn hold(cfg_path: &Path) -> Flock {
        acquire(cfg_path, SAVE_LOCK_WAIT).expect("설정 저장의 잠금을 쥐지 못했습니다")
    }

    // 잠금을 쥔 채 waiter를 다른 스레드에서 띄우고, waiter가 잠금에서 막힌 것을 본 뒤 meanwhile을 돌리고 잠금을 놓습니다.
    // waiter가 돌려준 값을 돌려줍니다. waiter가 잠금에 닿지 않으면 panic합니다.
    pub fn while_held<T: Send>(
        cfg_path: &Path,
        waiter: impl FnOnce() -> T + Send,
        meanwhile: impl FnOnce(),
    ) -> T {
        let held = hold(cfg_path);
        std::thread::scope(|scope| {
            let before = blocked(cfg_path);
            let handle = scope.spawn(waiter);
            // 정해 둔 시간만큼 자는 것이 아니라, 막힌 것이 보이면(또는 waiter가 먼저 끝나면) 곧 그만 봅니다.
            for _ in 0..200 {
                if blocked(cfg_path) > before || handle.is_finished() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            if blocked(cfg_path) <= before {
                panic!("기다리는 저장이 잠금에 닿지 않았습니다");
            }
            meanwhile();
            drop(held);
            handle
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::time::{Duration, Instant};

    const TEXT: &str = "저장하지 않았습니다. 다른 명령이나 화면 서버가 설정을 저장하고 있습니다. 잠시 뒤에 다시 하세요";

    // 임시 폴더와 그 안의 config/config.toml 경로입니다. 설정 폴더는 만들지 않습니다.
    fn place() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("config/config.toml");
        (dir, cfg)
    }

    #[test]
    fn the_lock_file_is_private_and_the_lock_is_held_only_while_work_runs() {
        let (_dir, cfg) = place();
        assert_eq!(lock_path(&cfg), cfg.with_file_name("save.lock"));
        // 일이 도는 동안에는 같은 프로세스에서 파일을 따로 연 둘째도 쥐지 못한다.
        let inside = with_save_lock(&cfg, |_| {
            let second = std::fs::File::options().write(true).open(lock_path(&cfg))?;
            Ok(matches!(
                second.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ))
        });
        assert!(inside.unwrap());
        let mode = std::fs::metadata(lock_path(&cfg))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!cfg.exists()); // 설정 파일은 만들지 않는다.
        // 일이 실패해도 풀려 있어 다음 것이 쥔다. 일의 오류는 그대로 나온다.
        let failed: anyhow::Result<()> = with_save_lock(&cfg, |_| anyhow::bail!("demo failure"));
        assert_eq!(format!("{:#}", failed.unwrap_err()), "demo failure");
        assert_eq!(with_save_lock(&cfg, |_| Ok(7)).unwrap(), 7);
    }

    #[test]
    fn the_work_gets_the_token_while_the_lock_is_held() {
        let (_dir, cfg) = place();
        let inside = with_save_lock(&cfg, |held: &SaveLock| {
            let _: &SaveLock = held;
            let second = std::fs::File::options().write(true).open(lock_path(&cfg))?;
            Ok(matches!(
                second.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ))
        });
        assert!(inside.unwrap());
    }

    #[test]
    fn a_second_take_in_the_same_process_ends_at_the_bound() {
        let (_dir, cfg) = place();
        testing::set_wait(&cfg, Duration::from_millis(50));
        let (started, mut inner_ran) = (Instant::now(), false);
        let err = with_save_lock(&cfg, |_| {
            with_save_lock(&cfg, |_| {
                inner_ran = true;
                Ok(())
            })
        })
        .unwrap_err();
        assert!(err.downcast_ref::<SaveLockBusy>().is_some(), "{err:#}");
        assert_eq!(format!("{err:#}"), TEXT);
        // 안쪽 일은 돌지 않았고, 끝없이 기다리지도 않았다. (윗값은 50ms. 느린 기계를 봐서 넉넉히 본다)
        assert!(!inner_ran && started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_taker_waits_until_the_holder_lets_go() {
        let (_dir, cfg) = place();
        let note = cfg.with_file_name("note");
        let read = testing::while_held(
            &cfg,
            || with_save_lock(&cfg, |_| Ok(std::fs::read_to_string(&note)?)),
            || std::fs::write(&note, "written by the holder").unwrap(),
        );
        // 기다린 쪽은 쥔 쪽이 쓴 것을 본다.
        assert_eq!(read.unwrap(), "written by the holder");
        assert!(testing::blocked(&cfg) > 0);
    }

    #[test]
    fn past_the_bound_nothing_runs_and_the_error_is_the_save_text() {
        let (_dir, cfg) = place();
        let _held = testing::hold(&cfg);
        testing::set_wait(&cfg, Duration::from_millis(30));
        let mut ran = false;
        let err = with_save_lock(&cfg, |_| {
            ran = true;
            Ok(())
        })
        .unwrap_err();
        assert!(err.downcast_ref::<SaveLockBusy>().is_some(), "{err:#}");
        assert_eq!((format!("{err:#}").as_str(), ran), (TEXT, false));
    }

    #[test]
    fn the_save_lock_is_free_at_once_while_a_copy_of_its_descriptor_lives() {
        let (_dir, cfg) = place();
        // 자식 프로세스가 exec 전까지 쥔 서술자의 사본을 try_clone으로 흉내 냅니다.
        let held = testing::hold(&cfg);
        let copy = held.copy();
        drop(held);
        let again = acquire(&cfg, Duration::ZERO).unwrap_or_else(|e| panic!("{e:#}"));
        drop(again);
        drop(copy);
    }

    #[test]
    fn a_folder_that_cannot_hold_the_lock_file_ends_with_an_error_and_runs_nothing() {
        let (_dir, cfg) = place();
        let folder = cfg.parent().unwrap();
        std::fs::create_dir_all(folder).unwrap();
        // root는 폴더 권한과 상관없이 쓰므로 이 시험이 볼 것이 없다.
        if std::fs::metadata(folder).unwrap().uid() == 0 {
            return;
        }
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        let mut ran = false;
        let result = with_save_lock(&cfg, |_| {
            ran = true;
            Ok(())
        });
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        let text = format!("{:#}", result.unwrap_err());
        let head = format!("잠금 파일을 열 수 없습니다: {}", lock_path(&cfg).display());
        assert!(text.starts_with(&head) && !ran, "{text}");
    }
}
