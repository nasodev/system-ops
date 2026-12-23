// 외부 명령(git 등)을 실행하고 결과(성공 여부, 출력)를 돌려줍니다.
// 명령 출력은 영어(LC_ALL=C)로 받아서 파싱하기 쉽게 합니다.
// run_fed는 표준 입력에 글을 넣는 길입니다. 환경(LC_ALL 포함)은 부르는 쪽이 정합니다.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use thiserror::Error;

// 명령 실행 결과입니다. ok는 종료 코드가 성공(0)이었는지입니다.
#[derive(Debug)]
pub struct CmdOutput {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

// CmdOutput과 같지만 출력을 바이트 그대로 담습니다. (파일 내용처럼 UTF-8인지 직접 가려야 할 때 씁니다)
#[derive(Debug)]
pub struct RawOutput {
    pub ok: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

// 모듈 경계의 오류입니다. (#[from]: io::Error를 자동으로 이 타입으로 바꿔 줍니다)
#[derive(Debug, Error)]
pub enum ExecError {
    #[error("명령을 찾을 수 없습니다: {0}")]
    NotFound(String),
    #[error("명령을 실행하지 못했습니다: {0}")]
    Io(#[from] std::io::Error),
    #[error("명령이 시간 안에 끝나지 않았습니다: {0}")]
    Timeout(String),
}

// 로컬 명령(git, --version 등)과 원격 git 명령(ls-remote)의 시간 제한입니다.
pub const LOCAL_TIMEOUT: Duration = Duration::from_secs(60);
pub const REMOTE_TIMEOUT: Duration = Duration::from_secs(30);

// 프로그램을 실행합니다. cwd가 Some이면 그 폴더에서 실행합니다. 시간 제한은 LOCAL_TIMEOUT입니다.
pub fn run(program: &str, args: &[&str], cwd: Option<&Path>) -> Result<CmdOutput, ExecError> {
    run_with_timeout(program, args, cwd, LOCAL_TIMEOUT)
}

// run과 같지만 시간 제한을 직접 정합니다. 시간이 지나면 프로세스를 끝내고 Timeout을 돌려줍니다.
pub fn run_with_timeout(
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<CmdOutput, ExecError> {
    let mut cmd = Command::new(program);
    cmd.args(args).env("LC_ALL", "C");
    // if let: cwd가 Some(dir)일 때만 실행 폴더를 바꿉니다.
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    collect(program, cmd, timeout)
}

// 물려받으면 git이 dir 대신 다른 저장소·색인·설정을 보게 되는 환경변수입니다.
// (git 훅이나 alias 안에서 실행될 때 이런 값이 들어옵니다)
const REDIRECTING_GIT_ENV: [&str; 4] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_CONFIG_PARAMETERS",
];

// 프록시를 가리키는 환경변수입니다. (대문자와 소문자 모두 읽는 프로그램이 있습니다)
// 이 크레이트의 단위 시험에서만 git에 넘기지 않습니다(git_base_command). 제품은 그대로 물려줍니다.
const PROXY_ENV: [&str; 8] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

// `git -C <dir> -c core.fsmonitor=false <args…>`를 만듭니다. 대화형 입력과 잠금 파일 쓰기를 끕니다.
// 점검하는 저장소에 아무것도 쓰지 않도록, fsmonitor 데몬(.git 안에 파일을 만듦)과 lazy fetch도 끕니다.
// GIT_CONFIG_GLOBAL·GIT_CONFIG_NOSYSTEM은 그대로 물려받습니다(통합 시험이 실행 파일에 넘깁니다).
// 이 크레이트의 단위 시험에서만은 개발자의 전역·시스템 git 설정을 읽지 않도록 둘 다 막습니다.
// 단위 시험에서만은 프록시 환경변수도 지웁니다. 개발자의 프록시가 있으면 시험의 로컬 주소로 갈 git 연결이
// 프록시로 가 버리고, "git이 연결하지 않았다"는 검사도 그 연결을 보지 못하기 때문입니다. (src/net/http.rs의 builder와 같은 까닭)
// git과 git_remote가 함께 쓰는 공통 부분입니다.
// 복사본 폴더(…/copies/<32자 16진>)에서는 GIT_CEILING_DIRECTORIES로 그 윗폴더를 넘어 저장소를 찾지 않게 합니다(결정 16).
fn git_base_command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.fsmonitor=false"])
        .args(args)
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1");
    // 복사본 폴더(…/copies/<32자 16진>)면 그 윗폴더를 넘어 저장소를 찾지 않게 합니다.
    // .git이 없는 복사본 폴더에서 바깥 저장소를 읽지 않습니다. 그 밖의 폴더에서는 물려받은 값 그대로입니다.
    if let Some(ceiling) = crate::copy::place::ceiling_for(dir) {
        cmd.env("GIT_CEILING_DIRECTORIES", ceiling);
    }
    // env_remove: 이 프로세스의 환경은 그대로 두고, 자식 프로세스에서만 변수를 뺍니다.
    for name in REDIRECTING_GIT_ENV {
        cmd.env_remove(name);
    }
    if cfg!(test) {
        cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        for name in PROXY_ENV {
            cmd.env_remove(name);
        }
    }
    cmd
}

// 로컬 git 명령(git, git_raw)을 만듭니다. 공통 부분에 더해, 쓸 수 있는 전송 방식을 하나도 두지 않습니다.
// GIT_NO_LAZY_FETCH는 git 2.44부터 읽어서, 그보다 오래된 git(macOS 기본 git 등)은 부분 복제에서 빠진 내용을
// 몰래 받아 옵니다(네트워크를 쓰고 .git/objects에 씁니다). GIT_ALLOW_PROTOCOL이 빈 값이면 file·ssh·https 등
// 어떤 전송도 허락되지 않아, 받아 오려는 순간 바로 실패합니다.
fn git_command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = git_base_command(dir, args);
    cmd.env("GIT_ALLOW_PROTOCOL", "");
    cmd
}

// 로컬 git 명령을 실행합니다. 시간 제한은 LOCAL_TIMEOUT입니다.
pub fn git(dir: &Path, args: &[&str]) -> Result<CmdOutput, ExecError> {
    collect("git", git_command(dir, args), LOCAL_TIMEOUT)
}

// git과 같고(환경·시간 제한도 같습니다), 출력을 바이트 그대로 돌려줍니다.
pub fn git_raw(dir: &Path, args: &[&str]) -> Result<RawOutput, ExecError> {
    collect_raw("git", git_command(dir, args), LOCAL_TIMEOUT)
}

// 공통 부분에 네트워크용 설정을 더합니다. ssh는 묻지 않고 10초 안에 연결하고,
// HTTP는 20초 동안 초당 1000바이트보다 느리면 포기합니다. (전송을 막는 GIT_ALLOW_PROTOCOL은 두지 않습니다)
fn git_remote_command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = git_base_command(dir, args);
    cmd.env(
        "GIT_SSH_COMMAND",
        "ssh -o BatchMode=yes -o ConnectTimeout=10",
    )
    .env("GIT_HTTP_LOW_SPEED_LIMIT", "1000")
    .env("GIT_HTTP_LOW_SPEED_TIME", "20");
    cmd
}

// 네트워크를 쓰는 읽기 전용 git 명령(ls-remote 등)용입니다. 시간 제한은 REMOTE_TIMEOUT입니다.
pub fn git_remote(dir: &Path, args: &[&str]) -> Result<CmdOutput, ExecError> {
    collect("git", git_remote_command(dir, args), REMOTE_TIMEOUT)
}

// 프로세스가 끝난 뒤 읽기 스레드가 남은 출력을 마저 읽도록 기다려 주는 최대 시간입니다.
const READER_GRACE: Duration = Duration::from_millis(500);

// 파이프를 EOF(닫힘)까지 읽어서 buf에 덧붙이는 스레드를 띄웁니다. 끝나면 done으로 신호를 보냅니다.
// impl Read: 읽을 수 있는 것이면 무엇이든(stdout, stderr) 받습니다. 'static: 스레드가 빌린 값 없이 값을 소유한다는 뜻입니다.
// Arc<Mutex<..>>: Arc는 여러 스레드가 함께 소유하는 포인터, Mutex는 한 번에 한 스레드만 내용을 고치게 하는 자물쇠입니다.
fn spawn_reader(
    mut pipe: impl Read + Send + 'static,
    buf: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Sender<()>,
) {
    // 스레드 핸들은 일부러 버립니다(detach). 아래 collect의 설명을 보세요.
    thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        // 오류가 나면 거기까지 읽은 내용만 남기고 끝냅니다.
        while let Ok(n) = pipe.read(&mut chunk) {
            if n == 0 {
                break;
            }
            buf.lock().unwrap().extend_from_slice(&chunk[..n]);
        }
        let _ = done.send(());
    });
}

// 명령을 실행하고 출력을 글자로 모읍니다. (collect_raw의 출력을 글자로 바꿉니다)
// from_utf8_lossy: 잘못된 UTF-8 바이트는 �로 바꿉니다(오류로 멈추지 않습니다).
fn collect(program: &str, cmd: Command, timeout: Duration) -> Result<CmdOutput, ExecError> {
    let raw = collect_raw(program, cmd, timeout)?;
    Ok(CmdOutput {
        ok: raw.ok,
        stdout: String::from_utf8_lossy(&raw.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&raw.stderr).into_owned(),
    })
}

// 명령을 실행하고 출력을 바이트 그대로 모읍니다. 실행 파일이 없으면 NotFound, 시간이 지나면 Timeout입니다.
// stdout·stderr를 각각 스레드에서 읽습니다. 안 그러면 파이프가 가득 차서 명령이 멈춥니다.
// stdin은 비어 있습니다(/dev/null).
// map_err: 오류 값만 골라서 바꿔 줍니다. match로 종류(kind)에 따라 나눕니다.
fn collect_raw(program: &str, mut cmd: Command, timeout: Duration) -> Result<RawOutput, ExecError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => ExecError::NotFound(program.to_string()),
        _ => ExecError::Io(e),
    })?;
    // take: 파이프 소유권을 꺼내서 읽기 스레드로 넘깁니다. piped로 만들었으니 항상 Some입니다.
    let stdout = child.stdout.take().expect("stdout 파이프");
    let stderr = child.stderr.take().expect("stderr 파이프");
    let stdout_buf = Arc::new(Mutex::new(Vec::new()));
    let stderr_buf = Arc::new(Mutex::new(Vec::new()));
    let (done_tx, done_rx) = mpsc::channel();
    spawn_reader(stdout, Arc::clone(&stdout_buf), done_tx.clone());
    spawn_reader(stderr, Arc::clone(&stderr_buf), done_tx);

    // 20ms마다 끝났는지 보면서 시한을 확인합니다. 끝났으면 Some(종료 상태), 시한 초과면 None입니다.
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(Some(status)),
            Ok(None) if started.elapsed() >= timeout => break Ok(None),
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(e) => break Err(e),
        }
    };

    // 정상 종료가 아니면(시한 초과·대기 오류) 프로세스를 끝내고 수거(wait)합니다.
    if !matches!(status, Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }

    // 읽기 스레드 둘이 EOF에 닿길 READER_GRACE까지만 기다립니다.
    // 명령이 띄운 뒤 남아 있는 프로세스(ssh 연결 유지 등)가 파이프를 쥐고 있으면 EOF가 오지 않는데,
    // 그때는 스레드를 기다리지 않고 버려 둡니다(드문 경우이고, 파이프가 닫히면 스레드는 스스로 끝납니다).
    let deadline = Instant::now() + READER_GRACE;
    for _ in 0..2 {
        let left = deadline.saturating_duration_since(Instant::now());
        if done_rx.recv_timeout(left).is_err() {
            break;
        }
    }
    // mem::take: 버퍼 안의 내용을 꺼내고 자리에는 빈 Vec을 둡니다.
    let stdout = std::mem::take(&mut *stdout_buf.lock().unwrap());
    let stderr = std::mem::take(&mut *stderr_buf.lock().unwrap());

    match status? {
        Some(status) => Ok(RawOutput {
            ok: status.success(),
            stdout,
            stderr,
        }),
        None => Err(ExecError::Timeout(program.to_string())),
    }
}

// run_fed의 제한입니다. 시간과 양은 부르는 쪽이 정합니다.
#[derive(Debug)]
pub struct FedLimits {
    // 이 시간이 지나면 바로 띄운 자식을 끝내고 timed_out으로 알립니다.
    pub total: Duration,
    // stdout·stderr를 저마다 이만큼 담습니다. 넘는 것은 읽어서 버립니다.
    pub cap: usize,
    // stdout에서 이 바이트열을 보면 after_end만 더 기다립니다.
    pub end_marker: Option<Vec<u8>>,
    // 끝 표시 뒤에 기다리는 시간입니다. 지나서 끝낸 것은 timed_out이 아닙니다.
    pub after_end: Duration,
}

// run_fed가 받은 것입니다. 제한에 걸려도 그때까지 받은 것을 담습니다(collect_raw는 버립니다).
#[derive(Debug)]
pub struct FedOutput {
    // try_wait나 끝낸 뒤 wait의 상태입니다. 기다리기가 오류일 때만 None입니다.
    pub status: Option<ExitStatus>,
    // total에 걸려 끝냈는지입니다.
    pub timed_out: bool,
    // 받은 stdout입니다. cap까지 담습니다.
    pub stdout: Vec<u8>,
    // 받은 stderr입니다. cap까지 담습니다.
    pub stderr: Vec<u8>,
}

// cmd를 띄워 input을 표준 입력에 넣고 닫은 뒤 출력을 limits 안에서 모읍니다.
// 환경은 부르는 쪽이 cmd에 정합니다(이 함수는 더하지 않습니다). 띄우지 못하면 NotFound(program)나 Io입니다.
// 제한에 걸리면 바로 띄운 자식만 끝냅니다. 손주가 파이프를 쥐고 있으면 EOF가 오지 않아,
// collect_raw와 같은 까닭으로 READER_GRACE 뒤에 읽기 스레드를 버려 둡니다.
// 띄우기 자체와 첫 try_wait 앞은 곧 끝나는 호출이라 제한 밖입니다.
// 장비 제한에 걸려 셸만 끝내면, 셸이 띄운 제한 장치와 프로그램은 스크립트 안의 제한(프로그램 12초, PATH 읽기 15초, 떠 있는 것을 읽는 걸음이 부르는 명령 하나 12초, 올리기의 기록을 읽는 명령 하나 7초)까지 남습니다. 스크립트가 파일을 보는 호출은 그 제한 밖이라 장비 제한만 덮습니다.
// 올리는 글에서는 올리는 명령이 그 제한(300초 뒤 TERM, 그 10초 뒤 KILL)까지, 그 출력을 읽는 쪽이 길어도 300 + 10 + 5초까지 남고, 글 자체는 지난 시간에 항목 하나의 예산(340초)을 더해 장비 하나의 윗값(1200초)을 넘으면 새 항목을 시작하지 않습니다.
pub fn run_fed(
    program: &str,
    mut cmd: Command,
    input: &[u8],
    limits: &FedLimits,
) -> Result<FedOutput, ExecError> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => ExecError::NotFound(program.to_string()),
        _ => ExecError::Io(e),
    })?;
    // 넣기는 따로 스레드가 합니다. 자식이 입력을 읽지 않고 멈춰 있어도(연결을 기다리는 ssh 등) 아래에서
    // 제한 시간을 재야 하기 때문입니다. 다 넣으면 스레드가 끝나며 파이프가 닫히고(자식은 EOF를 봄),
    // 자식이 다 읽기 전에 끝나면 쓰기가 오류(보통 BrokenPipe)로 풀립니다. 그 오류는 모두 버리고,
    // 이 스레드는 기다리지 않습니다.
    let mut stdin = child.stdin.take().expect("stdin 파이프");
    let input = input.to_vec();
    thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let stdout = child.stdout.take().expect("stdout 파이프");
    let stderr = child.stderr.take().expect("stderr 파이프");
    let stdout_buf = Arc::new(Mutex::new(Vec::new()));
    let stderr_buf = Arc::new(Mutex::new(Vec::new()));
    // stdout에서 끝 표시를 처음 본 때입니다. 빈 표시는 없는 것으로 봅니다.
    let seen = Arc::new(Mutex::new(None));
    let marker = limits
        .end_marker
        .clone()
        .filter(|marker| !marker.is_empty());
    let (done_tx, done_rx) = mpsc::channel();
    spawn_fed_reader(
        stdout,
        Arc::clone(&stdout_buf),
        limits.cap,
        marker,
        Arc::clone(&seen),
        done_tx.clone(),
    );
    spawn_fed_reader(
        stderr,
        Arc::clone(&stderr_buf),
        limits.cap,
        None,
        Arc::clone(&seen),
        done_tx,
    );

    // 20ms마다 끝났는지 봅니다. 아직이면 먼저 끝 표시 뒤의 after_end를, 다음에 처음부터의 total을 봅니다.
    // 끝낸 자식은 기다려서 상태를 받습니다. try_wait가 오류면 끝내고 기다리되 timed_out은 아닙니다.
    let started = Instant::now();
    let (status, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (Some(status), false),
            Ok(None) => {
                let marked = *seen.lock().unwrap();
                if marked.is_some_and(|at| at.elapsed() >= limits.after_end) {
                    let _ = child.kill();
                    break (child.wait().ok(), false);
                }
                if started.elapsed() >= limits.total {
                    let _ = child.kill();
                    break (child.wait().ok(), true);
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                break (child.wait().ok(), false);
            }
        }
    };

    // 읽기 스레드 둘이 EOF에 닿길 READER_GRACE까지만 기다립니다.
    let deadline = Instant::now() + READER_GRACE;
    for _ in 0..2 {
        let left = deadline.saturating_duration_since(Instant::now());
        if done_rx.recv_timeout(left).is_err() {
            break;
        }
    }
    let stdout = std::mem::take(&mut *stdout_buf.lock().unwrap());
    let stderr = std::mem::take(&mut *stderr_buf.lock().unwrap());
    Ok(FedOutput {
        status,
        timed_out,
        stdout,
        stderr,
    })
}

// spawn_reader처럼 파이프를 EOF(닫힘)나 오류까지 읽는 스레드를 띄웁니다. 끝나면 done으로 신호를 보냅니다.
// buf에는 cap까지만 담고 넘는 것은 읽어서 버립니다(읽지 않으면 자식이 꽉 찬 파이프에서 멈춥니다).
// marker를 처음 보면 seen에 그때를 적습니다. 담지 않고 버리는 부분에서도 찾습니다.
// marker는 비어 있지 않습니다(run_fed가 빈 표시를 None으로 바꿉니다).
fn spawn_fed_reader(
    mut pipe: impl Read + Send + 'static,
    buf: Arc<Mutex<Vec<u8>>>,
    cap: usize,
    marker: Option<Vec<u8>>,
    seen: Arc<Mutex<Option<Instant>>>,
    done: mpsc::Sender<()>,
) {
    // 스레드 핸들은 일부러 버립니다(detach). run_fed의 설명을 보세요.
    thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        // 앞 조각들의 끝 marker.len() - 1바이트입니다. 새 조각을 여기에 이어 찾으면 두 조각에 걸친 표시도 찾고,
        // 받은 것을 매번 처음부터 다시 훑지 않습니다.
        let mut tail: Vec<u8> = Vec::new();
        while let Ok(n) = pipe.read(&mut chunk) {
            if n == 0 {
                break;
            }
            let piece = &chunk[..n];
            {
                let mut buf = buf.lock().unwrap();
                let room = cap.saturating_sub(buf.len());
                buf.extend_from_slice(&piece[..n.min(room)]);
            }
            if let Some(marker) = &marker
                && seen.lock().unwrap().is_none()
            {
                tail.extend_from_slice(piece);
                if tail.windows(marker.len()).any(|w| w == marker.as_slice()) {
                    *seen.lock().unwrap() = Some(Instant::now());
                }
                let old = tail.len().saturating_sub(marker.len() - 1);
                tail.drain(..old);
            }
        }
        let _ = done.send(());
    });
}

// PATH의 폴더들에 그 이름의 실행 파일이 있는지 봅니다. 실행하지 않습니다. name에 `/`가 있으면 false입니다.
// 파일 정보(종류와 실행 권한)만 봅니다. 링크는 따라가서 그 끝의 파일을 봅니다.
// 빈 항목이나 상대 경로인 항목(실행한 폴더에 따라 바뀜)은 보지 않습니다.
pub fn find_in_path(name: &str, path_env: Option<&OsStr>) -> bool {
    if name.is_empty() || name.contains('/') {
        return false;
    }
    let Some(path_env) = path_env else {
        return false;
    };
    std::env::split_paths(path_env)
        .filter(|dir| dir.is_absolute())
        .any(|dir| {
            std::fs::metadata(dir.join(name))
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_git_version() {
        let out = run("git", &["--version"], None).unwrap();
        assert!(out.ok && out.stdout.starts_with("git version"));
    }

    #[test]
    fn missing_program_is_not_found() {
        assert!(matches!(
            run("system-ops-no-such-cmd", &[], None),
            Err(ExecError::NotFound(_))
        ));
    }

    #[test]
    fn slow_command_times_out() {
        let started = std::time::Instant::now();
        let r = run_with_timeout("sleep", &["5"], None, std::time::Duration::from_millis(300));
        assert!(matches!(r, Err(ExecError::Timeout(_))));
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    fn large_output_does_not_deadlock() {
        // 파이프 버퍼(64KB)보다 큰 출력도 끝까지 읽어야 합니다.
        let out = run_with_timeout(
            "sh",
            &["-c", "head -c 300000 /dev/zero | tr '\\0' 'a'"],
            None,
            std::time::Duration::from_secs(10),
        )
        .unwrap();
        assert!(out.ok && out.stdout.len() == 300000);
    }

    #[test]
    fn timeout_returns_even_if_grandchild_holds_pipes() {
        // sh가 sleep(손자 프로세스)을 띄웁니다. sh만 죽으면 sleep이 파이프를 쥔 채 남지만,
        // 읽기 스레드를 오래 기다리지 않고 Timeout을 돌려줘야 합니다.
        let started = std::time::Instant::now();
        let r = run_with_timeout(
            "sh",
            &["-c", "sleep 5; echo done"],
            None,
            std::time::Duration::from_millis(300),
        );
        assert!(matches!(r, Err(ExecError::Timeout(_))));
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    fn lingering_descendant_does_not_block() {
        // 명령은 바로 끝나지만, 뒤에 남은 sleep이 파이프를 쥐고 있습니다.
        // 그래도 시한(10초)이나 sleep(5초)을 기다리지 않고 받은 출력으로 돌아와야 합니다.
        let started = std::time::Instant::now();
        let out = run_with_timeout(
            "sh",
            &["-c", "sleep 5 & echo hi"],
            None,
            std::time::Duration::from_secs(10),
        )
        .unwrap();
        assert!(out.ok && out.stdout.contains("hi"), "{out:?}");
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    fn timeout_error_message_names_the_program() {
        let e = ExecError::Timeout("git".to_string());
        assert_eq!(e.to_string(), "명령이 시간 안에 끝나지 않았습니다: git");
    }

    #[test]
    fn run_with_timeout_keeps_not_found() {
        let r = run_with_timeout(
            "system-ops-no-such-cmd",
            &[],
            None,
            std::time::Duration::from_secs(1),
        );
        assert!(matches!(r, Err(ExecError::NotFound(_))));
    }

    #[test]
    fn timeouts_are_60s_local_and_30s_remote() {
        assert_eq!(LOCAL_TIMEOUT, std::time::Duration::from_secs(60));
        assert_eq!(REMOTE_TIMEOUT, std::time::Duration::from_secs(30));
    }

    // Command가 자식에게 줄 환경변수 하나를 찾습니다. Some(None)이면 "제거"입니다.
    fn env_of(cmd: &Command, name: &str) -> Option<Option<String>> {
        cmd.get_envs()
            .find(|(k, _)| *k == std::ffi::OsStr::new(name))
            .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
    }

    #[test]
    fn git_remote_command_keeps_git_hardening_and_adds_network_env() {
        let cmd = git_remote_command(Path::new("."), &["ls-remote"]);
        // git과 같은 강화 설정
        for (name, value) in [
            ("LC_ALL", "C"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_OPTIONAL_LOCKS", "0"),
            ("GIT_NO_LAZY_FETCH", "1"),
        ] {
            assert_eq!(env_of(&cmd, name), Some(Some(value.to_string())), "{name}");
        }
        for name in REDIRECTING_GIT_ENV {
            assert_eq!(env_of(&cmd, name), Some(None), "{name}은 제거돼야 합니다");
        }
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["-C", ".", "-c", "core.fsmonitor=false", "ls-remote"]);
        // 원격 전용 설정
        assert_eq!(
            env_of(&cmd, "GIT_SSH_COMMAND"),
            Some(Some(
                "ssh -o BatchMode=yes -o ConnectTimeout=10".to_string()
            ))
        );
        assert_eq!(
            env_of(&cmd, "GIT_HTTP_LOW_SPEED_LIMIT"),
            Some(Some("1000".to_string()))
        );
        assert_eq!(
            env_of(&cmd, "GIT_HTTP_LOW_SPEED_TIME"),
            Some(Some("20".to_string()))
        );
    }

    // 복사본 폴더(…/copies/<32자 16진>)에서 읽는 git은 그 윗폴더를 넘어 바깥 저장소를 찾지 않습니다(결정 16).
    #[test]
    fn git_in_a_copy_without_a_repository_does_not_reach_the_outer_one() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        crate::testutil::git_cmd(&root, &["init", "-q"]);
        crate::testutil::commit_file(&root, "a.txt", "demo"); // 바깥 저장소
        let head = crate::testutil::git_out(&root, &["rev-parse", "HEAD"]);
        let (copy, plain) = (
            root.join("copies").join("0123456789abcdef0123456789abcdef"),
            root.join("copies").join("plain"),
        );
        for dir in [&copy, &plain] {
            std::fs::create_dir_all(dir).unwrap();
        } // 둘 다 .git이 없다
        let seen = git(&plain, &["rev-parse", "HEAD"]).unwrap();
        assert!(seen.ok && seen.stdout.trim() == head.trim(), "{seen:?}"); // 보통 폴더에서는 지금처럼 바깥 저장소를 푼다
        let out = git(&copy, &["rev-parse", "HEAD"]).unwrap();
        assert!(!out.ok && !out.stdout.contains(head.trim()), "{out:?}");
        assert_eq!(
            env_of(&git_base_command(&copy, &[]), "GIT_CEILING_DIRECTORIES"),
            Some(Some(root.join("copies").to_string_lossy().into_owned()))
        );
        assert_eq!(
            env_of(&git_base_command(&plain, &[]), "GIT_CEILING_DIRECTORIES"),
            None
        );
    }

    // 시험 안에서는 개발자의 전역·시스템 git 설정을 읽지 않습니다. (로컬 명령과 원격 명령 모두)
    #[test]
    fn git_commands_ignore_global_and_system_config_in_tests() {
        for cmd in [
            git_command(Path::new("."), &["status"]),
            git_remote_command(Path::new("."), &["ls-remote"]),
        ] {
            assert_eq!(
                env_of(&cmd, "GIT_CONFIG_GLOBAL"),
                Some(Some("/dev/null".to_string()))
            );
            assert_eq!(
                env_of(&cmd, "GIT_CONFIG_NOSYSTEM"),
                Some(Some("1".to_string()))
            );
        }
    }

    // 시험 안에서는 개발자의 프록시 환경변수도 git에 넘기지 않습니다. (로컬 명령과 원격 명령 모두)
    // 이름은 제품의 목록(PROXY_ENV)에서 가져오지 않고 여기에 그대로 적습니다.
    // (그 목록을 돌면 목록의 이름 하나가 틀려도 통과합니다)
    #[test]
    fn git_commands_drop_the_proxy_variables_in_tests() {
        for cmd in [
            git_command(Path::new("."), &["status"]),
            git_remote_command(Path::new("."), &["ls-remote"]),
        ] {
            for name in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "NO_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
                "no_proxy",
            ] {
                assert_eq!(env_of(&cmd, name), Some(None), "{name}은 제거돼야 합니다");
            }
        }
    }

    #[test]
    fn local_git_command_has_no_remote_env() {
        let cmd = git_command(Path::new("."), &["status"]);
        assert_eq!(env_of(&cmd, "GIT_SSH_COMMAND"), None);
        assert_eq!(env_of(&cmd, "GIT_HTTP_LOW_SPEED_LIMIT"), None);
        // 로컬 명령은 어떤 전송 방식도 쓰지 못합니다. 원격 명령에는 이 값을 두지 않습니다.
        assert_eq!(
            env_of(&cmd, "GIT_ALLOW_PROTOCOL"),
            Some(Some(String::new()))
        );
        let remote = git_remote_command(Path::new("."), &["ls-remote"]);
        assert_eq!(env_of(&remote, "GIT_ALLOW_PROTOCOL"), None);
    }

    #[test]
    fn local_git_cannot_reach_another_repository_but_git_remote_can() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir(&work).unwrap();
        crate::testutil::git_cmd(&work, &["init", "-q"]);
        crate::testutil::commit_file(&work, "a.txt", "hello");
        crate::testutil::git_cmd(dir.path(), &["clone", "-q", "--bare", "work", "bare.git"]);
        let bare = dir.path().join("bare.git");
        let bare = bare.to_str().unwrap();
        // 다른 저장소를 보는 명령(받아 오기와 같은 전송이 필요함)은 로컬 명령으로는 바로 실패합니다.
        let local = git(&work, &["ls-remote", bare]).unwrap();
        assert!(!local.ok, "{local:?}");
        assert!(local.stderr.contains("not allowed"), "{local:?}");
        let raw = git_raw(&work, &["ls-remote", bare]).unwrap();
        assert!(!raw.ok, "{raw:?}");
        // 같은 명령이 git_remote로는 됩니다.
        let remote = git_remote(&work, &["ls-remote", bare]).unwrap();
        assert!(remote.ok && remote.stdout.contains("HEAD"), "{remote:?}");
    }

    #[test]
    fn git_remote_runs_ls_remote_on_a_local_repo() {
        let dir = tempfile::tempdir().unwrap();
        crate::testutil::git_cmd(dir.path(), &["init", "-q"]);
        crate::testutil::commit_file(dir.path(), "a.txt", "hello");
        let out = git_remote(dir.path(), &["ls-remote", "."]).unwrap();
        assert!(out.ok && out.stdout.contains("HEAD"), "{out:?}");
    }

    #[test]
    fn find_in_path_looks_without_running() {
        let t = tempfile::tempdir().unwrap();
        let (first, second) = (t.path().join("bin1"), t.path().join("bin2"));
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        // 실행되면 표시 파일을 만드는 스크립트입니다.
        let marker = t.path().join("ran");
        let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
        let runnable = second.join("demo-tool");
        std::fs::write(&runnable, &script).unwrap();
        std::fs::set_permissions(&runnable, std::fs::Permissions::from_mode(0o755)).unwrap();
        let plain = first.join("demo-plain");
        std::fs::write(&plain, &script).unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::create_dir(first.join("demo-dir")).unwrap();
        let path_env = std::env::join_paths([&first, &second]).unwrap();
        let path_env = Some(path_env.as_os_str());

        assert!(find_in_path("demo-tool", path_env));
        assert!(!find_in_path("demo-plain", path_env));
        assert!(!find_in_path("demo-dir", path_env));
        assert!(!find_in_path("demo-none", path_env));
        assert!(!find_in_path("a/b", path_env));
        assert!(!find_in_path("bin2/demo-tool", path_env));
        assert!(!find_in_path("demo-tool", None));
        assert!(!marker.exists(), "찾기만 하고 실행하지 않아야 합니다");
    }

    // `sh -c <script>` 명령입니다.
    fn sh_c(script: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(script);
        cmd
    }

    // 입력을 끝까지 넣고 닫아야 cat이 끝납니다.
    #[test]
    fn run_fed_feeds_the_input_and_closes_it() {
        let limits = FedLimits {
            total: Duration::from_secs(10),
            cap: 1 << 20,
            end_marker: None,
            after_end: Duration::from_secs(2),
        };
        let out = run_fed("sh", sh_c("cat; echo done"), b"hello\nworld\n", &limits).unwrap();
        assert_eq!(out.stdout, b"hello\nworld\ndone\n", "{out:?}");
        assert_eq!(out.stderr, b"", "{out:?}");
        assert!(!out.timed_out, "{out:?}");
        assert_eq!(out.status.and_then(|s| s.code()), Some(0), "{out:?}");
        // 파이프 버퍼보다 큰 입력도 끝까지 넣습니다.
        let big = vec![b'a'; 300_000];
        let out = run_fed("sh", sh_c("cat"), &big, &limits).unwrap();
        assert_eq!(out.stdout.len(), 300_000, "{:?}", out.status);
        // 자식이 읽지 않고 끝나 넣기가 BrokenPipe로 끝나도 오류가 아닙니다.
        let out = run_fed("sh", sh_c("exit 0"), &big, &limits).unwrap();
        assert!(!out.timed_out, "{out:?}");
        assert_eq!(out.status.and_then(|s| s.code()), Some(0), "{out:?}");
    }

    // 제한에 걸려도 오류가 아니고, 그때까지 받은 stdout·stderr를 돌려줍니다.
    #[test]
    fn run_fed_returns_what_came_before_the_time_limit() {
        let limits = FedLimits {
            total: Duration::from_secs(1),
            cap: 1 << 20,
            end_marker: None,
            after_end: Duration::from_secs(2),
        };
        let out = run_fed(
            "sh",
            sh_c("echo first; echo err >&2; exec sleep 60"),
            b"",
            &limits,
        )
        .unwrap();
        assert!(out.timed_out, "{out:?}");
        assert_eq!(out.stdout, b"first\n", "{out:?}");
        assert_eq!(out.stderr, b"err\n", "{out:?}");
        // 끝낸 자식을 기다렸으니 상태는 있고, 신호로 끝나 코드는 없습니다.
        assert!(out.status.is_some_and(|s| s.code().is_none()), "{out:?}");
    }

    // 넘는 것을 읽지 않으면 자식이 꽉 찬 파이프에서 멈춰 total에 걸리므로, timed_out과 코드 0이 그것을 가립니다.
    #[test]
    fn run_fed_keeps_the_first_mib_and_still_drains_the_rest() {
        let limits = FedLimits {
            total: Duration::from_secs(30),
            cap: 1 << 20,
            end_marker: None,
            after_end: Duration::from_secs(2),
        };
        let out = run_fed(
            "sh",
            sh_c(
                "head -c 3000000 /dev/zero | tr '\\0' a; head -c 2000000 /dev/zero | tr '\\0' b >&2",
            ),
            b"",
            &limits,
        )
        .unwrap();
        assert!(!out.timed_out, "{:?}", out.status);
        assert_eq!(
            out.status.and_then(|s| s.code()),
            Some(0),
            "{:?}",
            out.status
        );
        assert_eq!(out.stdout.len(), 1_048_576, "{:?}", out.status);
        assert!(out.stdout.iter().all(|&b| b == b'a'), "{:?}", out.status);
        assert_eq!(out.stderr.len(), 1_048_576, "{:?}", out.status);
        assert!(out.stderr.iter().all(|&b| b == b'b'), "{:?}", out.status);
    }

    // 끝 표시 뒤 after_end에 끝낸 것은 timed_out이 아닙니다.
    #[test]
    fn run_fed_waits_only_two_seconds_after_the_end_marker() {
        let marker = b"\nFQ1 n end ".to_vec();
        // 표시 뒤에 바로 온 글도 받습니다.
        let limits = FedLimits {
            total: Duration::from_secs(30),
            cap: 1 << 20,
            end_marker: Some(marker.clone()),
            after_end: Duration::from_secs(2),
        };
        let out = run_fed(
            "sh",
            sh_c("printf 'x\\nFQ1 n end n=0\\nlate\\n'; exec sleep 60"),
            b"",
            &limits,
        )
        .unwrap();
        assert!(!out.timed_out, "{out:?}");
        assert_eq!(out.stdout, b"x\nFQ1 n end n=0\nlate\n", "{out:?}");
        assert!(out.status.is_some_and(|s| s.code().is_none()), "{out:?}");
        // sleep 1이 표시를 두 조각으로 가릅니다. 한 조각으로 읽혀도 단언은 맞습니다.
        let limits = FedLimits {
            total: Duration::from_secs(30),
            cap: 1 << 20,
            end_marker: Some(marker.clone()),
            after_end: Duration::from_secs(1),
        };
        let out = run_fed(
            "sh",
            sh_c("printf 'x\\nFQ1 n e'; sleep 1; printf 'nd n=0\\n'; exec sleep 60"),
            b"",
            &limits,
        )
        .unwrap();
        assert!(!out.timed_out, "{out:?}");
        assert_eq!(out.stdout, b"x\nFQ1 n end n=0\n", "{out:?}");
        // stderr의 표시는 보지 않습니다.
        let limits = FedLimits {
            total: Duration::from_secs(1),
            cap: 1 << 20,
            end_marker: Some(marker),
            after_end: Duration::from_secs(2),
        };
        let out = run_fed(
            "sh",
            sh_c("printf 'x\\nFQ1 n end n=0\\n' >&2; exec sleep 60"),
            b"",
            &limits,
        )
        .unwrap();
        assert!(out.timed_out, "{out:?}");
    }

    // 띄우지 못하면 collect_raw와 같은 갈래입니다.
    #[test]
    fn run_fed_reports_a_missing_program_as_not_found() {
        let limits = FedLimits {
            total: Duration::from_secs(5),
            cap: 1 << 20,
            end_marker: None,
            after_end: Duration::from_secs(2),
        };
        match run_fed(
            "system-ops-no-such-cmd",
            Command::new("system-ops-no-such-cmd"),
            b"",
            &limits,
        ) {
            Err(ExecError::NotFound(name)) => assert_eq!(name, "system-ops-no-such-cmd"),
            other => panic!("{other:?}"),
        }
        // 실행 권한이 없는 파일은 Io입니다.
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("demo-plain");
        std::fs::write(&plain, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        let r = run_fed("demo-plain", Command::new(&plain), b"", &limits);
        assert!(matches!(r, Err(ExecError::Io(_))), "{r:?}");
    }
}
