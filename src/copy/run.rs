// git 한 번을 제 프로세스 묶음으로 띄우고, 시한이 되면 그 묶음을 끝냅니다. git이 찍은 글은 돌려줄 뿐 어디에도 찍지 않습니다.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

// TERM 뒤에 KILL까지 기다리는 때입니다(8.3).
pub const GRACE: Duration = Duration::from_secs(5);
// 출력의 줄기마다 쥐는 윗값입니다. 넘는 것은 읽어 버립니다.
pub const OUTPUT_CAP: usize = 64 * 1024;

// 띄운 git 한 번의 끝입니다. timed_out이면 부르는 쪽은 code를 보지 않습니다.
// stderr는 까닭을 가를 때만, stdout은 명령 2(ls-remote)의 답에서 가지 이름을 읽을 때만 봅니다.
pub struct Ran {
    pub code: Option<i32>,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
}

// 받아 오는 실행 한 번의 몫입니다. project_end와 total_end는 clock과 같은 축의 값이고, 그때가 되면 몫이 끝납니다.
pub struct Budget<'a> {
    pub clock: &'a dyn Fn() -> Duration,
    pub project_end: Option<Duration>,
    pub total_end: Duration,
}

// 호출의 한도, 그 프로젝트의 남은 몫, 전체의 남은 몫 가운데 가장 작은 것입니다. 남은 것이 없으면 None이고 부르는 쪽은 띄우지 않습니다.
pub fn smallest(
    call: Duration,
    project_left: Option<Duration>,
    total_left: Duration,
) -> Option<Duration> {
    let least = project_left
        .map_or(call, |left| call.min(left))
        .min(total_left);
    (!least.is_zero()).then_some(least)
}

impl Budget<'_> {
    // 지금 띄우는 호출에 줄 한도입니다. None이면 띄우지 않고 timeout입니다.
    pub fn allowed(&self, call: Duration) -> Option<Duration> {
        let now = (self.clock)();
        smallest(
            call,
            self.project_end.map(|end| end.saturating_sub(now)),
            self.total_end.saturating_sub(now),
        )
    }
}

const TICK: Duration = Duration::from_millis(20);
// 묶음을 끝낸 뒤 읽는 스레드를 기다리는 윗값입니다(묶음을 벗어난 프로세스가 출력을 쥐고 있을 때만 닿습니다).
const READER_WAIT: Duration = Duration::from_secs(2);

// cmd를 제 프로세스 묶음으로 띄웁니다. clock이 limit를 넘기면 그 묶음에 TERM, 두 출력이 닫히거나 grace가 지나면 KILL,
// 그다음 거둡니다. 끝났다는 것은 두 출력이 닫히고 자식이 끝난 것입니다: 출력이 열려 있는 동안에는 거두지 않습니다.
// 글은 Ran에 담아 돌려줄 뿐입니다.
pub fn run(
    mut cmd: Command,
    limit: Duration,
    grace: Duration,
    clock: &dyn Fn() -> Duration,
) -> std::io::Result<Ran> {
    cmd.process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let (done_tx, done_rx) = mpsc::channel();
    let stdout = reader(child.stdout.take().expect("stdout 파이프"), done_tx.clone());
    let stderr = reader(child.stderr.take().expect("stderr 파이프"), done_tx);
    let (start, mut open, mut exited, mut timed_out) = (clock(), 2usize, None, false);
    loop {
        open -= done_rx.try_iter().count();
        if open == 0
            && let Some(status) = child.try_wait()?
        {
            exited = Some(status);
            break;
        }
        if clock().saturating_sub(start) >= limit {
            timed_out = true;
            break;
        }
        thread::sleep(TICK);
    }
    if timed_out {
        signal(&mut child, "TERM");
        let asked = clock();
        while open > 0 && clock().saturating_sub(asked) < grace {
            thread::sleep(TICK);
            open -= done_rx.try_iter().count();
        }
        signal(&mut child, "KILL");
    }
    let status = match exited {
        Some(status) => status,
        None => child.wait()?,
    };
    let until = Instant::now() + READER_WAIT;
    while open > 0
        && done_rx
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .is_ok()
    {
        open -= 1;
    }
    let text = |held: &Mutex<Vec<u8>>| String::from_utf8_lossy(&held.lock().unwrap()).into_owned();
    Ok(Ran {
        code: status.code(),
        timed_out,
        stdout: text(&stdout),
        stderr: text(&stderr),
    })
}

// 자식이 이끄는 묶음에 신호를 보냅니다. 자식을 거두기 전에만 부릅니다. 띄우지 못하면 바로 아래 자식만 끝냅니다.
fn signal(child: &mut Child, name: &str) {
    let group = format!("-{}", child.id());
    let sent = Command::new("/bin/kill")
        .arg(format!("-{name}"))
        .arg("--")
        .arg(group)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if sent.is_err() {
        let _ = child.kill();
    }
}

// 출력 한 줄기를 닫힘이나 오류까지 8192바이트씩 읽어 OUTPUT_CAP까지만 담고 넘는 것은 읽어 버립니다. 다 읽으면 done에 보냅니다.
// 스레드는 기다리지 않습니다.
fn reader(mut pipe: impl Read + Send + 'static, done: mpsc::Sender<()>) -> Arc<Mutex<Vec<u8>>> {
    let held = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&held);
    thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut kept = into.lock().unwrap();
                    let room = OUTPUT_CAP.saturating_sub(kept.len());
                    kept.extend_from_slice(&buf[..n.min(room)]);
                }
            }
        }
        let _ = done.send(());
    });
    held
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    const LONG: Duration = Duration::from_secs(30); // 넉넉한 윗값: 떨어질 때만 닿는다
    fn real() -> impl Fn() -> Duration {
        let origin = Instant::now();
        move || origin.elapsed()
    }
    // #!/bin/sh 스크립트를 실행 파일로 놓는다(src/reach/mod.rs의 write_exe와 같은 꼴).
    fn exe(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
    fn beside(script: &Path, tail: &str) -> PathBuf {
        PathBuf::from(format!("{}.{tail}", script.display()))
    }
    // 표시 파일이 다 쓰인 뒤에만 흐르는 시계 부품(부를 때마다 1초). 표시가 끝내 없으면 LONG 뒤에 흐른다(시험이 멈춰 서지 않게).
    fn after<'a>(mark: &'a Path, ticks: &'a Cell<u64>) -> impl Fn() -> Duration + 'a {
        let origin = Instant::now();
        move || {
            if origin.elapsed() > LONG
                || std::fs::read_to_string(mark).is_ok_and(|text| text.ends_with('\n'))
            {
                ticks.set(ticks.get() + 1);
            }
            Duration::from_secs(ticks.get())
        }
    }
    // pid가 사라졌거나 좀비가 될 때까지 50ms마다 본다.
    fn gone_within(tries: u32, pid: u32) -> bool {
        (0..tries).any(|_| {
            let out = Command::new("/bin/ps")
                .args(["-o", "stat=", "-p", &pid.to_string()])
                .output()
                .unwrap();
            let state = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let gone = state.is_empty() || state.starts_with('Z');
            if !gone {
                thread::sleep(Duration::from_millis(50));
            }
            gone
        })
    }

    #[test]
    fn a_finished_child_gives_its_code_and_output() {
        let dir = tempfile::tempdir().unwrap();
        let ran = run(
            Command::new(exe(
                dir.path(),
                "demo-ok",
                "echo out-text\necho err-text >&2",
            )),
            LONG,
            GRACE,
            &real(),
        )
        .unwrap();
        assert_eq!(
            (
                ran.code,
                ran.timed_out,
                ran.stdout.as_str(),
                ran.stderr.as_str()
            ),
            (Some(0), false, "out-text\n", "err-text\n")
        );
        let ran = run(
            Command::new(exe(dir.path(), "demo-bad", "echo before >&2\nexit 3")),
            LONG,
            GRACE,
            &real(),
        )
        .unwrap();
        assert_eq!(
            (
                ran.code,
                ran.timed_out,
                ran.stdout.as_str(),
                ran.stderr.as_str()
            ),
            (Some(3), false, "", "before\n")
        );
        assert!(
            run(
                Command::new(dir.path().join("demo-none")),
                LONG,
                GRACE,
                &real()
            )
            .is_err()
        ); // 띄우지 못하면 Err
        assert_eq!((GRACE, OUTPUT_CAP), (Duration::from_secs(5), 64 * 1024));
    }

    #[test]
    fn a_child_past_its_limit_has_its_whole_group_ended() {
        let dir = tempfile::tempdir().unwrap();
        // 같은 묶음의 손자(sleep)가 두 출력을 쥔다. 자식은 TERM을 받으면 흔적을 남기고 7로 끝난다.
        let script = exe(
            dir.path(),
            "demo-child",
            "trap 'echo bye > \"$0.bye\"; exit 7' TERM\nsleep 120 &\necho $! > \"$0.pid\"\nwait",
        );
        let (pid_file, ticks) = (beside(&script, "pid"), Cell::new(0));
        let ran = run(
            Command::new(&script),
            Duration::from_secs(5),
            Duration::from_secs(600),
            &after(&pid_file, &ticks),
        )
        .unwrap();
        assert_eq!((ran.timed_out, ran.code), (true, Some(7))); // TERM을 받고 스스로 끝났다
        assert!(beside(&script, "bye").exists());
        let grandchild: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(gone_within(200, grandchild), "손자 {grandchild}가 남았다");
    } // 묶음에 보낸 TERM이 손자도 끝냈다

    #[test]
    fn a_child_that_ignores_term_is_killed_after_the_grace() {
        let dir = tempfile::tempdir().unwrap();
        let script = exe(
            dir.path(),
            "demo-child",
            "trap '' TERM\necho ready > \"$0.ready\"\ni=0\nwhile [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done",
        );
        let (ready, ticks) = (beside(&script, "ready"), Cell::new(0));
        let ran = run(
            Command::new(&script),
            Duration::from_secs(5),
            Duration::from_secs(3),
            &after(&ready, &ticks),
        )
        .unwrap();
        assert_eq!((ran.timed_out, ran.code), (true, None)); // KILL로 끝났다
        // 한도까지 다섯 번, TERM 뒤의 기준 한 번, 기다림 세 번: KILL은 기다림이 지난 뒤다(바로 보내면 이 수에 못 미친다).
        assert!(ticks.get() >= 9, "{}", ticks.get());
    }

    #[test]
    fn the_output_is_capped_and_still_drained() {
        let dir = tempfile::tempdir().unwrap();
        // 두 줄기에 128KiB씩(한도의 두 배) 쓰고 끝에 end를 쓴다. 읽어 주지 않으면 꽉 찬 파이프에서 멈춘다.
        let body = format!(
            "line={}\ni=0\nwhile [ $i -lt 2048 ]; do echo $line; echo $line >&2; i=$((i+1)); done\necho end",
            "a".repeat(63)
        );
        let ran = run(
            Command::new(exe(dir.path(), "demo-loud", &body)),
            LONG,
            GRACE,
            &real(),
        )
        .unwrap();
        assert_eq!(
            (ran.code, ran.timed_out, ran.stdout.len(), ran.stderr.len()),
            (Some(0), false, OUTPUT_CAP, OUTPUT_CAP)
        );
        assert!(ran.stdout.starts_with("aaaa") && !ran.stdout.contains("end"));
    }

    #[test]
    fn the_child_leads_its_own_group_and_gets_no_stdin() {
        let dir = tempfile::tempdir().unwrap();
        // 묶음의 번호가 제 pid와 같으면 묶음의 머리다. 표준 입력이 닫혀 있으면 read가 바로 실패한다.
        let script = exe(
            dir.path(),
            "demo-child",
            "set -- $(/bin/ps -o pgid= -p $$)\nif [ \"$1\" = \"$$\" ]; then echo own; else echo shared; fi\nif read line; then echo fed; else echo closed; fi",
        );
        let ran = run(Command::new(&script), LONG, GRACE, &real()).unwrap();
        assert_eq!((ran.code, ran.stdout.as_str()), (Some(0), "own\nclosed\n"));
        // 견줌: 그냥 띄우면 시험 프로세스의 묶음에 든다(이 스크립트가 차이를 본다).
        let plain = Command::new(&script).stdin(Stdio::null()).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&plain.stdout), "shared\nclosed\n");
    }

    #[test]
    fn the_allowed_time_is_the_smallest_of_the_three() {
        let s = Duration::from_secs;
        for (call, project, total, least) in [
            (30, None, 900, 30),
            (300, None, 100, 100),
            (300, Some(60), 120, 60),
            (30, Some(45), 20, 20),
            (30, Some(45), 900, 30),
            (30, Some(30), 30, 30),
        ] {
            assert_eq!(
                smallest(s(call), project.map(s), s(total)),
                Some(s(least)),
                "{call} {project:?} {total}"
            );
        }
        for (call, project, total) in [
            (0, None, 900),
            (30, Some(0), 900),
            (30, Some(60), 0),
            (30, None, 0),
        ] {
            assert_eq!(
                smallest(s(call), project.map(s), s(total)),
                None,
                "{call} {project:?} {total}"
            );
        }
        assert_eq!(
            smallest(s(30), Some(Duration::from_millis(1)), s(900)),
            Some(Duration::from_millis(1))
        );
    } // 조금이라도 남았으면 그만큼

    #[test]
    fn no_time_left_means_no_spawn() {
        let (s, now) = (Duration::from_secs, Cell::new(Duration::ZERO));
        let clock = || now.get();
        let wake = Budget {
            clock: &clock,
            project_end: Some(s(60)),
            total_end: s(120),
        };
        assert_eq!(wake.allowed(s(30)), Some(s(30)));
        now.set(s(45));
        assert_eq!(wake.allowed(s(30)), Some(s(15))); // 프로젝트의 몫이 15초 남았다
        now.set(s(60));
        assert_eq!(wake.allowed(s(30)), None); // 프로젝트의 끝에 닿았다: 부르는 쪽이 띄우지 않는다
        let human = Budget {
            clock: &clock,
            project_end: None,
            total_end: s(900),
        };
        now.set(s(700));
        assert_eq!(human.allowed(s(300)), Some(s(200)));
        for late in [s(900), s(5000)] {
            now.set(late);
            assert_eq!(human.allowed(s(30)), None, "{late:?}");
        }
    } // 끝이 지난 시계(빼기가 넘치지 않는다)

    #[test]
    fn signals_are_term_and_kill_through_bin_kill_before_the_reap() {
        let own = include_str!("run.rs").split("mod tests {").next().unwrap();
        // /bin/kill을 짓는 곳도, 띄우지 못한 때 물러나는 곳도 signal 안의 하나씩이고, 받는 쪽은 묶음(-<pid>)이다.
        assert_eq!(
            (
                own.matches("\"/bin/kill\"").count(),
                own.matches(".kill()").count()
            ),
            (1, 1)
        );
        assert!(own.contains(".arg(\"--\")") && own.contains("format!(\"-{}\", child.id())"));
        let names: Vec<&str> = own
            .split("signal(&mut child, \"")
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap())
            .collect();
        assert_eq!(names, ["TERM", "KILL"]);
        for banned in ["QUIT", "pkill", "killall", "kill 0", "kill -1"] {
            assert!(!own.contains(banned), "{banned}");
        }
        // git과 /bin/kill은 닫힌 표준 입력으로 띄운다(터미널이 없는 cargo test에서는 돌려 봐서는 드러나지 않는다).
        assert_eq!(own.matches(".stdin(Stdio::null())").count(), 2);
        // 거두기 전에만: TERM, KILL, 거두기(child.wait())의 차례이고 그 사이에 try_wait가 없다. 거두는 곳은 하나뿐이다.
        assert_eq!(own.matches("child.wait()").count(), 1);
        let (term, kill, reap) = (
            own.find("signal(&mut child, \"TERM\")").unwrap(),
            own.find("signal(&mut child, \"KILL\")").unwrap(),
            own.rfind("child.wait()").unwrap(),
        );
        assert!(term < kill && kill < reap && !own[term..reap].contains("try_wait"));
    }
}
