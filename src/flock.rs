// 파일 잠금(flock)을 쥔 File을 감싸는 가드입니다. 점검 잠금(check.lock), 설정 저장의 잠금(save.lock), 올리기의
// 시도 기록의 잠금(allowed-attempts.lock), 에이전트를 깨우는 한 번의 잠금(agent.lock), 에이전트 상태 파일의
// 잠금(agent-state.lock), 봇이 한 일의 기록의 잠금(agent-did.lock), 처리 봇에게 넘긴 것의 잠금(agent-orders.lock),
// 사람 없이 돈 점검의 기록의 잠금(unattended.lock)이 씁니다.
// flock은 서술자가 아니라 열린 파일 설명에 붙습니다. 다른 스레드가 자식 프로세스를 띄우는 순간에는 그 자식이
// exec하기 전까지 서술자의 사본을 쥐고 있어, File을 닫기만 하면 그 사본이 살아 있는 동안 잠금이 남습니다.
// 그래서 버려질 때 먼저 잠금을 풀고(unlock) 그다음 닫습니다. panic으로 끝나도 풀립니다.

use std::fs::File;
use std::path::Path;
use std::time::{Duration, Instant};

// 짧은 잠금을 기다리는 윗값입니다. 시도 기록 파일처럼 잠깐 읽고 고쳐 쓰는 파일의 잠금이 씁니다.
pub const SHORT_WAIT: Duration = Duration::from_secs(3);

// 짧은 잠금이 잡혀 있을 때 다시 해 보는 간격입니다.
const RETRY_EVERY: Duration = Duration::from_millis(25);

// 잠금을 쥔 File입니다. 들고 있는 동안 잠금이 유지되고, 버려지면 풀린 뒤 닫힙니다.
pub struct Flock(File);

// 부르는 쪽이 이미 잠금을 건 파일을 받아 가드로 감쌉니다.
pub fn holding(file: File) -> Flock {
    Flock(file)
}

// 그 경로의 잠금 파일을 열어(없으면 600으로 만들어) 배타 잠금을 겁니다. 잡혀 있으면 wait까지 25밀리초마다 다시 해 봅니다.
// wait까지 쥐지 못하면 Ok(None)이고, 파일을 열거나 잠그지 못한 것은 Err입니다. 윗폴더는 만들지 않습니다.
pub fn lock_within(path: &Path, wait: Duration) -> std::io::Result<Option<Flock>> {
    use std::os::unix::fs::OpenOptionsExt;

    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    let deadline = Instant::now() + wait;
    loop {
        // try_lock: 기다리지 않고 잠금을 시도합니다. 끝없이 기다리는 lock은 쓰지 않습니다.
        match file.try_lock() {
            Ok(()) => return Ok(Some(holding(file))),
            Err(std::fs::TryLockError::WouldBlock) => {
                let now = Instant::now();
                if now >= deadline {
                    return Ok(None);
                }
                std::thread::sleep((deadline - now).min(RETRY_EVERY));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

impl Drop for Flock {
    // 보통은 뒤따라 닫는 것으로도 풀리므로 unlock의 오류는 알리지 않습니다.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Flock {
    // 같은 열린 파일 설명을 가리키는 사본입니다. 자식 프로세스가 쥔 사본을 흉내 내는 시험이 씁니다.
    #[cfg(test)]
    pub fn copy(&self) -> File {
        self.0
            .try_clone()
            .expect("잠금 파일의 사본을 만들지 못했습니다")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::TryLockError;

    // 임시 폴더 안의 잠금 파일을 만들어 엽니다.
    fn open(dir: &tempfile::TempDir) -> File {
        File::create(dir.path().join("demo.lock")).unwrap()
    }

    #[test]
    fn a_lock_closed_without_unlocking_stays_while_a_copy_lives() {
        let dir = tempfile::tempdir().unwrap();
        let file = open(&dir);
        file.try_lock().unwrap();
        let copy = file.try_clone().unwrap();
        // 가드 없이 닫기만 한다. 사본이 같은 열린 파일 설명을 쥐고 있어 잠금이 남는다.
        drop(file);
        let second = open(&dir);
        assert!(matches!(second.try_lock(), Err(TryLockError::WouldBlock)));
        // 사본까지 닫힌 뒤에 풀리는지는 여기서 보지 않는다. 다른 시험이 그 사이에 띄운 자식이 같은 열린 파일 설명의 사본을
        // exec 전까지 쥐고 있을 수 있어, 그 단언은 때에 따라 떨어진다(가드가 닫기 전에 먼저 푸는 까닭이 바로 그것이다).
        drop(copy);
    }

    #[test]
    fn dropping_the_guard_frees_the_lock_while_a_copy_lives() {
        let dir = tempfile::tempdir().unwrap();
        let file = open(&dir);
        file.try_lock().unwrap();
        let guard = holding(file);
        let copy = guard.copy();
        drop(guard);
        // 사본이 살아 있어도 가드가 먼저 풀었으므로 곧바로 쥔다.
        let second = open(&dir);
        assert!(second.try_lock().is_ok());
        drop(copy);
    }

    #[test]
    fn lock_within_takes_a_free_lock_and_gives_up_on_a_held_one() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.lock");
        let held = lock_within(&path, Duration::ZERO)
            .unwrap()
            .expect("빈 잠금은 곧바로 쥔다");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // 쥔 채로 기다림 0: 오류가 아니라 못 쥔 것이다.
        assert!(lock_within(&path, Duration::ZERO).unwrap().is_none());
        drop(held);
        // 풀면 쥔다.
        assert!(lock_within(&path, Duration::ZERO).unwrap().is_some());
        // 폴더는 잠금 파일로 열지 못한다: I/O 오류
        assert!(lock_within(dir.path(), Duration::ZERO).is_err());
    }
}
