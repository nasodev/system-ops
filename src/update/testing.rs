//! 올리는 글을 돌리는 시험이 홈과 가짜 프로그램을 얻는 곳입니다. 시험 빌드에만 있습니다.
//! 모든 길은 임시 뿌리 아래입니다. 사용자의 홈, 설정, 데이터, 상태 폴더는 읽지도 쓰지도 않습니다.

use crate::config::{Config, DeviceEntry, ItemConfig, ItemKind, Loaded, Sources};
use crate::devices::{marker_path, write_marker};
use crate::model::{DeviceKind, Scope};
use crate::reach::update::UpItem;
use crate::reach::{DeviceAsks, Edge, Limits, ProgramAsk, RawRow, Target, read_device_raw};
use crate::rules::program::Method;
use std::ffi::OsString;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

// 표시 파일의 이름입니다. 올리는 글은 이 파일이 있는 홈에서만 돌립니다.
const MARKER_FILE: &str = ".fq-update-rig";
// 홈에서 본 상태 폴더와 그 안의 두 파일입니다. 장비의 글에 박힌 고정 경로와 같습니다.
const STATE_DIR: &str = ".local/state/system-ops";
const LOCK_FILE: &str = ".local/state/system-ops/lock";
const LOG_FILE: &str = ".local/state/system-ops/updates.log";
// 가짜 Claude가 놓이는 폴더와 그것을 가리키는 링크입니다.
const VERSIONS_DIR: &str = ".local/share/claude/versions";
const CLAUDE_LINK: &str = ".local/bin/claude";
// 기다리는 되풀이의 간격(ms)과 윗값(번)입니다. 30초입니다.
const WAIT_STEP_MS: u64 = 50;
const WAIT_TRIES: u32 = 600;

// 가짜 Claude 설치 프로그램입니다. 버전은 제 파일 이름에서 읽고, 받은 인자를 fq-args에 한 줄씩 적습니다.
// `install <버전>`을 받으면 그 버전의 파일을 놓고 링크를 바꿉니다. 홈의 손잡이 파일(fq-…)이 있으면 그 손잡이의 일을 합니다.
const FAKE_CLAUDE: &str = r##"#!/bin/sh
# fq-rig fake claude
PATH=/usr/bin:/bin
self=$(readlink "$0" 2>/dev/null || printf '%s' "$0")
printf '%s\n' "$*" >>"$HOME/fq-args"
case $1 in
--version) [ -e "$HOME/fq-mute" ] || echo "${self##*/} (Claude Code)" ;;
install)
  printf '%s\n' "$0" >>"$HOME/fq-ran-file"; pwd >>"$HOME/fq-cwd"
  [ -e "$HOME/fq-tick" ] && cp "$HOME/fq-tick" "$HOME/fq-now"
  [ -e "$HOME/fq-probe" ] && cat | wc -c | tr -d ' ' >"$HOME/fq-stdin"
  [ -e "$HOME/fq-peek" ] && cp "$HOME/.local/state/system-ops/updates.log" "$HOME/fq-log-at-install"
  [ -e "$HOME/fq-sig" ] && /usr/bin/perl -e 'print join(" ", map { "$_=" . ((defined $SIG{$_} && length $SIG{$_}) ? $SIG{$_} : "DEFAULT") } qw(HUP INT QUIT TERM PIPE)), "\n"' >"$HOME/fq-sig-out"
  [ -e "$HOME/fq-chatty" ] && echo "demo chatter"
  [ -e "$HOME/fq-fail" ] && { echo "demo failure text"; echo "demo error line" >&2; exit 7; }
  [ -e "$HOME/fq-sleep" ] && { echo $$ >"$HOME/fq-pid"; exec sleep 60; }
  [ -e "$HOME/fq-noise" ] && { head -c 100000 /dev/zero | tr '\000' x; /usr/bin/perl -MPOSIX -e 'exit if fork; POSIX::setsid(); open(F, ">", "$ENV{HOME}/fq-holder-pid"); print F $$; close F; sleep 60'; exit 0; }
  [ -e "$HOME/fq-daemon" ] && { /usr/bin/perl -MPOSIX -e 'exit if fork; POSIX::setsid(); close STDIN; close STDOUT; close STDERR; open(F, ">", "$ENV{HOME}/fq-daemon-pid"); print F $$; close F; sleep 60'; while [ ! -s "$HOME/fq-daemon-pid" ]; do sleep 0.1; done; }
  if [ -e "$HOME/fq-hold" ]; then : >"$HOME/fq-started"; while [ -e "$HOME/fq-hold" ]; do sleep 0.1; done; fi
  [ -e "$HOME/fq-noop" ] && exit 0
  [ -e "$HOME/fq-break" ] && : >"$HOME/fq-mute"
  d=$HOME/.local/share/claude/versions
  cp "$self" "$d/$2" && ln -sf "$d/$2" "$HOME/.local/bin/claude"
  ;;
esac
"##;

// 가짜 npm입니다. 받은 인자와 PATH, 어느 자리의 npm인지(WHICH 자리에 path나 prefix)를 적고,
// `install`이면 끝 인자의 `@` 뒤를 꾸러미의 버전으로 적습니다.
const FAKE_NPM: &str = r##"#!/bin/sh
# fq-rig fake npm
printf '%s\n' "$*" >>"$HOME/fq-npm-args"; printf '%s\n' "$PATH" >>"$HOME/fq-npm-path"; printf '%s\n' WHICH >>"$HOME/fq-npm-which"
for last; do :; done
case $1 in install) printf '%s\n' "${last##*@}" >"$HOME/fq-pkg-version" ;; esac
"##;

// 가짜 ssh입니다(ROOT는 임시 뿌리의 경로로 바꿔 씁니다). 받은 인자 줄을 ROOT/ssh-calls에 적고, 별칭마다 다른 임시 홈의 셸로 보냅니다.
// 모르는 별칭은 ssh가 이름을 풀지 못한 꼴로 끝납니다. 진짜 ssh를 부르지 않습니다.
const FAKE_SSH: &str = r##"#!/bin/sh
# fq-rig fake ssh
printf '%s\n' "$*" >>ROOT/ssh-calls
while [ $# -gt 0 ] && [ "$1" != -- ]; do shift; done
home=ROOT/remote-$2/home
[ -d "$home" ] || { echo "ssh: Could not resolve hostname $2: demo" >&2; exit 255; }
[ -e "$home/fq-ssh-down" ] && { echo "ssh: connect to host $2 port 22: Connection refused" >&2; exit 255; }
[ -e "$home/fq-ssh-mute" ] && exit 0
kill -0 -$$ 2>/dev/null && : >"$home/fq-own-group"
exec env -i HOME="$home" USER=demo-user LOGNAME=demo-user SHELL=/bin/sh PATH=/usr/bin:/bin /bin/sh -s
"##;

// new()의 .profile에 적는 PATH입니다.
const PLAIN_PATH: &str = "$HOME/bin:$HOME/.local/bin:/usr/bin:/bin";

/// 닫힌 조회 주소. 이 주소로 묻는 조회는 연결하지 못하고 끝난다.
pub const CLOSED: &str = "http://127.0.0.1:9";

/// 임시 뿌리 아래의 홈 하나와 그 안의 가짜 프로그램들. 올리는 글을 돌리는 시험은 홈과 가짜를 모두 여기서 얻는다.
pub struct Rig {
    /// 임시 뿌리(실제 경로). 글을 넣는 셸의 지금 폴더로 쓴다.
    pub root: PathBuf,
    /// 임시 홈 `root/home`.
    pub home: PathBuf,
    /// 가짜 프로그램의 폴더 `home/bin`. 사용자 셸의 PATH 맨 앞이다.
    pub bin: PathBuf,
    // 떨어질 때 임시 뿌리를 지운다. 읽지 않고 쥐고만 있다.
    _keep: Option<tempfile::TempDir>,
}

impl Rig {
    /// 임시 뿌리에 홈과 `bin`을 만든다. `.profile`의 PATH는 가짜 폴더 둘과 `/usr/bin:/bin`이고, `bin/npm`은 가짜 npm이다.
    pub fn new() -> Rig {
        Rig::build(PLAIN_PATH, "")
    }

    /// `new`와 같되 `.profile`의 PATH가 가짜 폴더 둘뿐이라 진짜 npm이 잡히지 않는다. 표시 파일에 그것을 적는다.
    pub fn fakes_only() -> Rig {
        Rig::build("$HOME/bin:$HOME/.local/bin", "path=fakes-only")
    }

    fn build(path: &str, marker: &str) -> Rig {
        let keep = tempfile::tempdir().unwrap();
        // 임시 폴더는 링크 아래에 있을 수 있다. 글이 푼 실제 경로와 글자 그대로 견주려고 실제 경로로 둔다.
        let root = std::fs::canonicalize(keep.path()).unwrap();
        Rig::make_home(root.clone(), root.join("home"), path, marker, Some(keep))
    }

    // home에 bin, .profile(그 PATH), 표시 파일(그 글), 가짜 npm을 둔 Rig입니다.
    fn make_home(
        root: PathBuf,
        home: PathBuf,
        path: &str,
        marker: &str,
        keep: Option<tempfile::TempDir>,
    ) -> Rig {
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            home.join(".profile"),
            format!("PATH=\"{path}\"; export PATH\n"),
        )
        .unwrap();
        std::fs::write(home.join(MARKER_FILE), marker).unwrap();
        let rig = Rig {
            root,
            home,
            bin,
            _keep: keep,
        };
        rig.write_exe("bin/npm", &FAKE_NPM.replace("WHICH", "path"));
        rig
    }

    /// 이 홈으로 올리는 글을 띄우는 `Edge`. 셸과 사용자 셸은 `/bin/sh`, 사용자는 `demo-user`, ssh는 `<root>/ssh`(가짜. 없으면 만든다),
    /// `ssh_config`는 없고 한도는 기본값이다.
    pub fn edge(&self) -> Edge {
        let ssh = self.root.join("ssh");
        if ssh.symlink_metadata().is_err() {
            let root = self.root.to_str().unwrap();
            std::fs::write(&ssh, FAKE_SSH.replace("ROOT", root)).unwrap();
            std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Edge {
            home: self.home.clone(),
            user: Some(OsString::from("demo-user")),
            user_shell: Some(OsString::from("/bin/sh")),
            ssh_config: None,
            sh: OsString::from("/bin/sh"),
            ssh: ssh.into_os_string(),
            limits: Limits::default(),
        }
    }

    /// 가짜 ssh가 그 별칭으로 보내는 다른 장비의 홈 `<root>/remote-<alias>/home`. `new()`와 같은 꼴로 만들고, 있으면 그대로 둔다.
    /// 뿌리는 같고, 떨어져도 뿌리를 지우지 않는다.
    pub fn remote(&self, alias: &str) -> Rig {
        let home = self.root.join(format!("remote-{alias}")).join("home");
        if home.symlink_metadata().is_ok() {
            return Rig {
                root: self.root.clone(),
                bin: home.join("bin"),
                home,
                _keep: None,
            };
        }
        Rig::make_home(self.root.clone(), home, PLAIN_PATH, "", None)
    }

    /// 가짜 ssh가 받은 인자 줄들(`<root>/ssh-calls`, 부름마다 한 줄). 파일이 없으면 빈 목록이다.
    pub fn ssh_calls(&self) -> Vec<String> {
        match std::fs::read(self.root.join("ssh-calls")) {
            Ok(bytes) => String::from_utf8_lossy(&bytes)
                .lines()
                .map(str::to_string)
                .collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => panic!("ssh-calls: {e}"),
        }
    }

    /// `read_device_raw`로 그 명령 하나를 읽어 real·stdout·stderr를 장비가 답한 바이트 그대로 채운 항목.
    /// method ClaudeNative, version "2.1.98", from "2.1.97", name은 command, route 'd', 나머지는 빈 글이다.
    pub fn read_item(&self, edge: &Edge, target: &Target, number: usize, command: &str) -> UpItem {
        let asks = DeviceAsks {
            programs: vec![ProgramAsk {
                name: command.to_string(),
                command: command.to_string(),
            }],
            deploy: false,
            uplog: false,
        };
        let (read, raw) = read_device_raw(target, &asks, edge);
        let Some(Some(RawRow {
            real,
            stdout,
            stderr,
            ..
        })) = raw.into_iter().next()
        else {
            panic!("{target:?}: {command}을 읽지 못했습니다: {read:?}");
        };
        UpItem {
            number,
            command: command.to_string(),
            real,
            stdout,
            stderr,
            method: Method::ClaudeNative,
            version: "2.1.98".into(),
            package: String::new(),
            prefix: String::new(),
            before: String::new(),
            name: command.to_string(),
            from: "2.1.97".into(),
            route: 'd',
            pieces: Vec::new(),
        }
    }

    /// `new` 뒤에 그 버전의 가짜 Claude를 놓는다.
    pub fn with_claude(version: &str) -> Rig {
        let rig = Rig::new();
        rig.claude(version);
        rig
    }

    /// 앞의 돌림이 남긴 것을 치우고 그 버전의 가짜 Claude를 다시 놓는다.
    /// 치우는 것은 `.local/state`(상태 폴더와 그 윗폴더), 홈의 `fq-`로 시작하는 파일, `versions/` 아래의 파일이다.
    pub fn again(&self, version: &str) {
        let state = self.home.join(".local/state");
        match state.symlink_metadata() {
            Ok(meta) if meta.is_dir() => {
                // 시험이 권한을 바꿔 둔 폴더도 지워지게 먼저 푼다.
                for folder in [state.clone(), self.home.join(STATE_DIR)] {
                    if folder.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700))
                            .unwrap();
                    }
                }
                std::fs::remove_dir_all(&state).unwrap();
            }
            Ok(_) => std::fs::remove_file(&state).unwrap(),
            Err(_) => {}
        }
        for entry in std::fs::read_dir(&self.home).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name().to_string_lossy().starts_with("fq-") {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        if let Ok(entries) = std::fs::read_dir(self.home.join(VERSIONS_DIR)) {
            for entry in entries {
                std::fs::remove_file(entry.unwrap().path()).unwrap();
            }
        }
        self.claude(version);
    }

    /// `home/<name>`에 적힌 프로세스 번호.
    pub fn pid(&self, name: &str) -> u32 {
        let text = std::fs::read_to_string(self.home.join(name)).unwrap();
        let pid: u32 = text.trim().parse().unwrap();
        // 0과 1은 프로세스 하나의 번호가 아니다. 신호가 묶음이나 init으로 가지 않게 여기서 멈춘다.
        assert!(pid > 1, "{name}: {text:?}");
        pid
    }

    /// 그 프로세스가 살아 있는가(`/bin/kill -0`).
    pub fn alive(pid: u32) -> bool {
        assert!(pid > 1, "{pid}");
        Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    /// 그 프로세스를 끝낸다(`/bin/kill -KILL`). 이미 끝났으면 아무 일도 없다.
    pub fn kill(pid: u32) {
        assert!(pid > 1, "{pid}");
        let _ = Command::new("/bin/kill")
            .args(["-KILL", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .unwrap();
    }

    /// `home/fq-now`에 `now`를 적고, 그 파일을 찍는 가짜 시계 `home/fq-clock`의 경로를 돌려준다.
    pub fn clock(&self, now: u64) -> PathBuf {
        std::fs::write(self.home.join("fq-now"), format!("{now}\n")).unwrap();
        self.fake("fq-clock", "cat \"$HOME/fq-now\"")
    }

    /// 홈의 주인이 root인가. 권한에 기대는 시험이 건너뛸 때 쓴다.
    pub fn is_root(&self) -> bool {
        std::fs::metadata(&self.home).unwrap().uid() == 0
    }

    /// `home/<rel>`에 `#!/bin/sh`와 `body`를 쓰고 실행 권한을 준다. 윗폴더가 없으면 만든다.
    pub fn fake(&self, rel: &str, body: &str) -> PathBuf {
        self.write_exe(rel, &format!("#!/bin/sh\n{body}\n"))
    }

    // home/<rel>에 글을 쓰고 0755로 둔다. 그 자리에 있던 것(링크 포함)은 먼저 지워, 링크가 가리키는 곳에 쓰지 않는다.
    fn write_exe(&self, rel: &str, text: &str) -> PathBuf {
        let path = self.home.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if path.symlink_metadata().is_ok() {
            std::fs::remove_file(&path).unwrap();
        }
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// `home/<rel>`을 `target`을 가리키는 링크로 둔다. 있으면 바꾼다.
    pub fn link(&self, target: &Path, rel: &str) {
        let path = self.home.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if path.symlink_metadata().is_ok() {
            std::fs::remove_file(&path).unwrap();
        }
        std::os::unix::fs::symlink(target, &path).unwrap();
    }

    /// `versions/<version>`에 가짜 Claude를 놓고 `.local/bin/claude`가 그것을 가리키게 한다. 놓은 파일의 경로를 돌려준다.
    pub fn claude(&self, version: &str) -> PathBuf {
        let file = self.write_exe(&format!("{VERSIONS_DIR}/{version}"), FAKE_CLAUDE);
        self.link(&file, CLAUDE_LINK);
        file
    }

    /// npm 전역 꼴의 가짜 꾸러미를 놓고 꾸러미 폴더 `<P>`(`home/prefix`)를 돌려준다.
    /// `<P>/lib/node_modules/<pkg>/cli`는 `home/fq-pkg-version`의 버전을 찍고, `home/bin/<pkg>`가 그것을 가리킨다. `<P>/bin/npm`은 가짜 npm이다.
    pub fn npm_pkg(&self, pkg: &str, version: &str) -> PathBuf {
        self.npm_pkg_as(pkg, pkg, version)
    }

    /// `npm_pkg`와 같되 명령 이름을 따로 받아 `home/bin/<command>`가 그 꾸러미를 가리킨다. scope가 붙은 꾸러미는 명령 이름이 따로여야 한다.
    pub fn npm_pkg_as(&self, pkg: &str, command: &str, version: &str) -> PathBuf {
        let cli = self.fake(
            &format!("prefix/lib/node_modules/{pkg}/cli"),
            "read v <\"$HOME/fq-pkg-version\"; echo \"$v\"",
        );
        self.link(&cli, &format!("bin/{command}"));
        self.write_exe("prefix/bin/npm", &FAKE_NPM.replace("WHICH", "prefix"));
        std::fs::write(self.home.join("fq-pkg-version"), format!("{version}\n")).unwrap();
        self.home.join("prefix")
    }

    /// `home/<rel>`에 판을 답하는 가짜 npm을 놓는다. 가짜 npm(`FAKE_NPM`)과 같은 일을 하고(받은 인자, PATH, 자리를 적음),
    /// 첫 인자가 `--version`이면 그 판을 한 줄로 찍는다. 자리는 `rel`이 `prefix/`로 시작하면 prefix, 아니면 path다.
    pub fn npm_says(&self, rel: &str, version: &str) {
        let which = if rel.starts_with("prefix/") {
            "prefix"
        } else {
            "path"
        };
        let says = format!("case $1 in --version) printf '%s\\n' '{version}' ;; esac\n");
        self.write_exe(rel, &(FAKE_NPM.replace("WHICH", which) + &says));
    }

    /// 손잡이 파일 `home/<name>`을 만든다.
    pub fn knob(&self, name: &str) {
        std::fs::write(self.home.join(name), "").unwrap();
    }

    /// 손잡이 파일 `home/<name>`을 지운다. 없으면 아무 일도 없다.
    pub fn release(&self, name: &str) {
        match std::fs::remove_file(self.home.join(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("{name}: {e}"),
            _ => {}
        }
    }

    /// `home/<name>`의 줄들. 파일이 없으면 빈 목록이다.
    pub fn lines(&self, name: &str) -> Vec<String> {
        match std::fs::read(self.home.join(name)) {
            Ok(bytes) => String::from_utf8_lossy(&bytes)
                .lines()
                .map(str::to_string)
                .collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => panic!("{name}: {e}"),
        }
    }

    /// 가짜 Claude가 받은 인자들(부름마다 한 줄).
    pub fn args(&self) -> Vec<String> {
        self.lines("fq-args")
    }

    /// 기록 파일의 줄들. 파일이 없으면 빈 목록이다.
    pub fn log(&self) -> Vec<String> {
        self.lines(LOG_FILE)
    }

    /// 상태 폴더(0700)를 만들고 그 줄들을 기록 파일에 쓴다.
    pub fn write_log(&self, lines: &[String]) {
        let dir = self.home.join(STATE_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(self.home.join(LOG_FILE), text).unwrap();
    }

    /// `home/<rel>` 폴더를 윗폴더까지 만든다.
    pub fn mkdir(&self, rel: &str) {
        std::fs::create_dir_all(self.home.join(rel)).unwrap();
    }

    /// `home/<rel>`의 권한을 바꾼다.
    pub fn chmod(&self, rel: &str, mode: u32) {
        std::fs::set_permissions(self.home.join(rel), std::fs::Permissions::from_mode(mode))
            .unwrap();
    }

    /// `home/<rel>`에 이름 있는 파이프를 만든다(`/usr/bin/mkfifo`).
    pub fn mkfifo(&self, rel: &str) {
        let status = Command::new("/usr/bin/mkfifo")
            .arg(self.home.join(rel))
            .status()
            .unwrap();
        assert!(status.success(), "{rel}");
    }

    /// 홈 아래의 모든 경로(홈에서 본 길, 글자 차례). 가짜와 이 도우미가 둔 것은 뺀다:
    /// `fq-`로 시작하는 것, `bin/`, `prefix/`, `.local` 폴더 자체, `.local/share/`, `.local/bin/`, `.profile`, 표시 파일.
    /// 링크는 따라가지 않고, 들여다볼 수 없는 폴더는 그 폴더까지만 적는다.
    pub fn files(&self) -> Vec<String> {
        let mut found = Vec::new();
        let mut folders = vec![self.home.clone()];
        while let Some(folder) = folders.pop() {
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                let rel = path
                    .strip_prefix(&self.home)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                if placed_by_the_rig(&rel) {
                    continue;
                }
                if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    folders.push(path);
                }
                if rel != ".local" {
                    found.push(rel);
                }
            }
        }
        found.sort();
        found
    }

    /// `home/<name>`이 생길 때까지 기다린다. 윗값을 넘으면 panic.
    pub fn wait_for(&self, name: &str) {
        let path = self.home.join(name);
        assert!(
            poll(|| path.symlink_metadata().is_ok()),
            "{name}이 생기지 않았습니다"
        );
    }

    /// `done`이 참이 될 때까지 기다린다. 윗값(`wait_for`와 같음)을 넘으면 panic.
    pub fn wait_until(&self, done: impl Fn() -> bool) {
        assert!(poll(done), "기다리던 일이 일어나지 않았습니다");
    }

    /// 잠금 파일을 새로 열어 기다리지 않는 잠금이 잡히는가. 잡히면 곧 놓는다. 파일이 없어도 참이다.
    /// 글이 거는 것과 같은 perl의 `flock`이고, 읽기로만 열어 파일을 만들거나 바꾸지 않는다.
    pub fn lock_is_free(&self) -> bool {
        let lock = self.home.join(LOCK_FILE);
        if lock.symlink_metadata().is_err() {
            return true;
        }
        let status = Command::new("/usr/bin/perl")
            .arg("-e")
            .arg(
                "use Fcntl qw(:flock); open(my $f, '<', $ARGV[0]) or exit 2; \
                 exit(flock($f, LOCK_EX | LOCK_NB) ? 0 : 1);",
            )
            .arg(&lock)
            .status()
            .unwrap();
        match status.code() {
            Some(0) => true,
            Some(1) => false,
            other => panic!("잠금 파일을 열지 못했습니다: {other:?}"),
        }
    }

    /// 임시 설정 파일 `<root>/config/config.toml`. 이 장비 표시 파일은 그 옆의 `this-device`다.
    pub fn cfg_path(&self) -> PathBuf {
        self.root.join("config").join("config.toml")
    }

    /// 설정 파일 옆에 권한이 mode인 토큰 파일을 둔다. 있으면 바꾼다.
    pub fn put_token(&self, text: &str, mode: u32) {
        let path = crate::net::token::beside(&self.cfg_path());
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// 임시 데이터 폴더 `<root>/data`. 만들지 않는다.
    pub fn data_dir(&self) -> PathBuf {
        self.root.join("data")
    }

    /// 표준 설정을 닫힌 조회 주소로 쓴다(`demo_at(CLOSED)`).
    pub fn demo(&self) {
        self.demo_at(CLOSED);
    }

    /// 표준 설정을 쓰고 표시 파일에 demo-book을 적는다. `[sources]`의 여덟 주소는 모두 `lookups`다.
    /// 장비는 이 차례다: demo-book(pc · 개인, 별칭 없음), demo-mini(pc · 개인, demo-mini-alias), demo-server(서버 · 개인, demo-server-alias),
    /// demo-legacy(서버 · 회사, demo-corp-alias), demo-old(pc · 개인, demo-corp-alias), demo-bare(pc · 개인, 별칭 없음).
    /// 항목은 장비 칸을 모두 적고 장비의 차례와 일부러 어긋나게 둔다.
    pub fn demo_at(&self, lookups: &str) {
        let device = |name: &str, kind: DeviceKind, scope: Scope, ssh: Option<&str>| DeviceEntry {
            name: name.to_string(),
            kind,
            scope,
            ssh: ssh.map(str::to_string),
        };
        let item = |on: &str, kind: ItemKind, name: &str, update: Option<&str>| {
            let mut item = ItemConfig::new(kind, name);
            item.device = Some(on.to_string());
            item.update = update.map(str::to_string);
            item
        };
        let mut tool = item("demo-mini", ItemKind::Tool, "demo-tool", None);
        tool.path = Some("~/demo-tool".to_string());
        let allow = Some("allow");
        let cfg = Config {
            devices: vec![
                device("demo-book", DeviceKind::Pc, Scope::Personal, None),
                device(
                    "demo-mini",
                    DeviceKind::Pc,
                    Scope::Personal,
                    Some("demo-mini-alias"),
                ),
                device(
                    "demo-server",
                    DeviceKind::Server,
                    Scope::Personal,
                    Some("demo-server-alias"),
                ),
                device(
                    "demo-legacy",
                    DeviceKind::Server,
                    Scope::Company,
                    Some("demo-corp-alias"),
                ),
                device(
                    "demo-old",
                    DeviceKind::Pc,
                    Scope::Personal,
                    Some("demo-corp-alias"),
                ),
                device("demo-bare", DeviceKind::Pc, Scope::Personal, None),
            ],
            items: vec![
                item("demo-mini", ItemKind::Program, "claude", allow),
                item("demo-book", ItemKind::Program, "claude", allow),
                item("demo-mini", ItemKind::Program, "gh", None),
                tool,
                item("demo-server", ItemKind::Program, "claude", allow),
                item("demo-legacy", ItemKind::Program, "node", allow),
                item("demo-old", ItemKind::Program, "claude", allow),
                item("demo-bare", ItemKind::Program, "claude", allow),
            ],
            sources: Sources {
                osv: lookups.to_string(),
                endoflife: lookups.to_string(),
                kev: lookups.to_string(),
                epss: lookups.to_string(),
                npm: lookups.to_string(),
                pypi: lookups.to_string(),
                packagist: lookups.to_string(),
                github_api: lookups.to_string(),
            },
            ..Config::default()
        };
        cfg.save(&self.cfg_path()).unwrap();
        write_marker(&self.cfg_path(), "demo-book").unwrap();
    }

    /// 설정을 `Config::load`로 읽어 고치고 같은 시험의 저장(`Config::save`)으로 쓴다.
    pub fn edit(&self, change: impl FnOnce(&mut Config)) {
        let mut cfg = Config::load(&self.cfg_path()).unwrap();
        change(&mut cfg);
        cfg.save(&self.cfg_path()).unwrap();
    }

    /// 표시 파일에 그 이름을 쓴다. `None`이면 표시 파일을 지운다(없으면 그대로).
    pub fn mark(&self, name: Option<&str>) {
        match name {
            Some(name) => write_marker(&self.cfg_path(), name).unwrap(),
            None => match std::fs::remove_file(marker_path(&self.cfg_path())) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("this-device: {e}"),
                _ => {}
            },
        }
    }

    /// 올리기가 쓰는 읽는 법으로 임시 설정을 읽는다(`Config::load_telling`).
    pub fn load(&self) -> anyhow::Result<Loaded> {
        Config::load_telling(&self.cfg_path())
    }

    /// 표시 파일을 지우고 그 자리에 폴더를 둔다. 표시 파일이 있는데 읽지 못하는 꼴이다.
    pub fn marker_dir(&self) {
        self.mark(None);
        std::fs::create_dir(marker_path(&self.cfg_path())).unwrap()
    }
}

/// 그 장비(`Config::item_device`)의 그 이름의 프로그램 항목의 자리. 없으면 panic.
pub fn item_at(c: &Config, device: &str, name: &str) -> usize {
    c.items
        .iter()
        .position(|item| {
            item.kind == ItemKind::Program
                && item.name == name
                && c.item_device(item) == Some(device)
        })
        .unwrap_or_else(|| panic!("{device} {name}"))
}

// 홈에서 본 길이 가짜나 이 도우미가 둔 것인가. 그 아래는 들여다보지 않는다.
fn placed_by_the_rig(rel: &str) -> bool {
    let under = |folder: &str| {
        rel == folder
            || rel
                .strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/'))
    };
    rel.starts_with("fq-")
        || rel == ".profile"
        || rel == MARKER_FILE
        || under("bin")
        || under("prefix")
        || under(".local/share")
        || under(".local/bin")
}

// 50ms마다 600번까지 본다. 그 안에 참이 되면 참이다.
fn poll(done: impl Fn() -> bool) -> bool {
    for _ in 0..WAIT_TRIES {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(WAIT_STEP_MS));
    }
    false
}

// 도우미가 말한 대로 놓고 치우는지 봅니다. 뒤의 일들이 이 도우미에 기대므로, 글의 잘못과 도우미의 잘못이 섞이지 않게 합니다.
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::FileTypeExt;

    // 가짜를 임시 홈에서 돌립니다. 환경은 비우고 HOME과 PATH만 줍니다. 지금 폴더는 임시 뿌리입니다.
    fn run(rig: &Rig, program: &Path, args: &[&str]) -> (Option<i32>, String, String) {
        assert!(program.starts_with(&rig.home), "{}", program.display());
        let out = Command::new(program)
            .args(args)
            .env_clear()
            .env("HOME", &rig.home)
            .env("PATH", "/usr/bin:/bin")
            .current_dir(&rig.root)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn text(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn the_two_kinds_of_home_differ_only_in_the_profile_and_the_mark() {
        let (plain, only) = (Rig::new(), Rig::fakes_only());
        assert_eq!(
            text(&plain.home.join(".profile")),
            "PATH=\"$HOME/bin:$HOME/.local/bin:/usr/bin:/bin\"; export PATH\n"
        );
        assert_eq!(
            text(&only.home.join(".profile")),
            "PATH=\"$HOME/bin:$HOME/.local/bin\"; export PATH\n"
        );
        assert_eq!(text(&plain.home.join(MARKER_FILE)), "");
        assert_eq!(text(&only.home.join(MARKER_FILE)), "path=fakes-only");
        for rig in [&plain, &only] {
            // 임시 뿌리는 링크를 푼 경로다. 글이 푼 실제 경로와 글자 그대로 견줄 수 있다.
            assert_eq!(rig.root, std::fs::canonicalize(&rig.root).unwrap());
            assert_eq!(
                (&rig.home, &rig.bin),
                (&rig.root.join("home"), &rig.root.join("home/bin"))
            );
            assert_eq!(rig.files(), Vec::<String>::new());
            let (code, out, err) = run(rig, &rig.bin.join("npm"), &["--version"]);
            assert_eq!((code, out.as_str(), err.as_str()), (Some(0), "", ""));
            assert_eq!(rig.lines("fq-npm-args"), ["--version"]);
            assert_eq!(rig.lines("fq-npm-which"), ["path"]);
            assert_eq!(rig.lines("fq-npm-path"), ["/usr/bin:/bin"]);
        }
    }

    #[test]
    fn the_fake_claude_prints_its_file_name_and_installs_the_version_it_is_given() {
        let rig = Rig::with_claude("2.1.97");
        let link = rig.home.join(CLAUDE_LINK);
        let old = rig.home.join(VERSIONS_DIR).join("2.1.97");
        let new = rig.home.join(VERSIONS_DIR).join("2.1.98");
        assert_eq!(std::fs::read_link(&link).unwrap(), old);
        // 링크로 불러도 실제 파일로 불러도 제 파일 이름을 버전으로 찍는다.
        for program in [&link, &old] {
            assert_eq!(
                run(&rig, program, &["--version"]),
                (Some(0), "2.1.97 (Claude Code)\n".to_string(), String::new())
            );
        }
        // 손잡이: 실패하면 7로 끝나고, 아무 일도 하지 않으면 0으로 끝난다. 어느 쪽도 파일을 놓지 않는다.
        rig.knob("fq-fail");
        assert_eq!(
            run(&rig, &old, &["install", "2.1.98"]),
            (
                Some(7),
                "demo failure text\n".to_string(),
                "demo error line\n".to_string()
            )
        );
        rig.release("fq-fail");
        rig.release("fq-fail");
        rig.knob("fq-noop");
        assert_eq!(
            run(&rig, &old, &["install", "2.1.98"]),
            (Some(0), String::new(), String::new())
        );
        rig.release("fq-noop");
        assert!(!new.exists());
        assert_eq!(std::fs::read_link(&link).unwrap(), old);
        // 손잡이가 없으면 그 버전의 파일을 놓고 링크를 바꾼다.
        assert_eq!(
            run(&rig, &old, &["install", "2.1.98"]),
            (Some(0), String::new(), String::new())
        );
        assert_eq!(std::fs::read_link(&link).unwrap(), new);
        assert_eq!(
            run(&rig, &link, &["--version"]),
            (Some(0), "2.1.98 (Claude Code)\n".to_string(), String::new())
        );
        assert_eq!(
            rig.args(),
            [
                "--version",
                "--version",
                "install 2.1.98",
                "install 2.1.98",
                "install 2.1.98",
                "--version"
            ]
        );
        let old = old.to_str().unwrap().to_string();
        assert_eq!(
            rig.lines("fq-ran-file"),
            [old.clone(), old.clone(), old.clone()]
        );
        let root = rig.root.to_str().unwrap().to_string();
        assert_eq!(rig.lines("fq-cwd"), [root.clone(), root.clone(), root]);
        // 입을 다물게 하는 손잡이
        rig.knob("fq-mute");
        assert_eq!(
            run(&rig, &link, &["--version"]),
            (Some(0), String::new(), String::new())
        );
    }

    #[test]
    fn the_fake_package_prints_the_version_the_fake_npm_wrote() {
        let rig = Rig::new();
        let prefix = rig.npm_pkg("demo-pkg", "1.0.0");
        assert_eq!(prefix, rig.home.join("prefix"));
        let command = rig.bin.join("demo-pkg");
        assert_eq!(
            std::fs::read_link(&command).unwrap(),
            prefix.join("lib/node_modules/demo-pkg/cli")
        );
        assert_eq!(
            run(&rig, &command, &["--version"]),
            (Some(0), "1.0.0\n".to_string(), String::new())
        );
        // 꾸러미 폴더의 npm은 제 자리를 prefix로 적고, 끝 인자의 @ 뒤를 꾸러미의 버전으로 적는다.
        assert_eq!(
            run(
                &rig,
                &prefix.join("bin/npm"),
                &[
                    "install",
                    "-g",
                    "--before=2026-12-15T03:04:05Z",
                    "demo-pkg@1.0.1"
                ]
            ),
            (Some(0), String::new(), String::new())
        );
        assert_eq!(
            rig.lines("fq-npm-args"),
            ["install -g --before=2026-12-15T03:04:05Z demo-pkg@1.0.1"]
        );
        assert_eq!(rig.lines("fq-npm-which"), ["prefix"]);
        assert_eq!(
            run(&rig, &command, &["--version"]),
            (Some(0), "1.0.1\n".to_string(), String::new())
        );
        // install이 아닌 부름은 버전을 바꾸지 않는다.
        run(&rig, &rig.bin.join("npm"), &["root", "-g"]);
        assert_eq!(rig.lines("fq-npm-which"), ["prefix", "path"]);
        assert_eq!(rig.lines("fq-pkg-version"), ["1.0.1"]);
    }

    #[test]
    fn again_removes_what_a_run_left_and_puts_the_fake_back() {
        let rig = Rig::with_claude("2.1.97");
        rig.write_log(&["u1 s demo".to_string(), "u1 e demo".to_string()]);
        assert_eq!(rig.log(), ["u1 s demo", "u1 e demo"]);
        let state = rig.home.join(STATE_DIR);
        assert_eq!(
            std::fs::metadata(&state).unwrap().permissions().mode() & 0o777,
            0o700
        );
        rig.knob("fq-noop");
        rig.claude("2.1.98");
        // 권한을 막아 둔 상태 폴더도 치운다.
        rig.chmod(STATE_DIR, 0o000);
        rig.again("2.1.97");
        assert!(rig.home.join(".local/state").symlink_metadata().is_err());
        assert_eq!(rig.log(), Vec::<String>::new());
        assert!(rig.home.join("fq-noop").symlink_metadata().is_err());
        let versions: Vec<_> = std::fs::read_dir(rig.home.join(VERSIONS_DIR))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(versions, ["2.1.97"]);
        assert_eq!(
            std::fs::read_link(rig.home.join(CLAUDE_LINK)).unwrap(),
            rig.home.join(VERSIONS_DIR).join("2.1.97")
        );
        assert_eq!(rig.files(), Vec::<String>::new());
        // 상태 폴더의 윗폴더 자리에 링크나 파일이 있어도 그것만 치운다. 링크가 가리키는 곳은 그대로다.
        rig.mkdir("demo-kept");
        rig.link(&rig.home.join("demo-kept"), ".local/state");
        rig.again("2.1.97");
        assert!(rig.home.join(".local/state").symlink_metadata().is_err());
        assert!(rig.home.join("demo-kept").is_dir());
        std::fs::write(rig.home.join(".local/state"), "").unwrap();
        rig.again("2.1.97");
        assert!(rig.home.join(".local/state").symlink_metadata().is_err());
    }

    #[test]
    fn files_lists_only_what_the_rig_did_not_place() {
        let rig = Rig::with_claude("2.1.97");
        rig.npm_pkg("demo-pkg", "1.0.0");
        rig.knob("fq-noop");
        rig.clock(1_766_000_000);
        assert_eq!(rig.files(), Vec::<String>::new());
        rig.write_log(&[]);
        std::fs::write(rig.home.join("pwned"), "").unwrap();
        rig.mkdir("demo/inner/deep");
        rig.mkfifo("demo/pipe");
        assert!(
            std::fs::metadata(rig.home.join("demo/pipe"))
                .unwrap()
                .file_type()
                .is_fifo()
        );
        // 링크는 따라가지 않는다.
        rig.link(&rig.root, "demo/link");
        // 들여다볼 수 없는 폴더는 그 폴더까지만 적는다.
        rig.chmod("demo/inner", 0o000);
        let found = rig.files();
        rig.chmod("demo/inner", 0o700);
        let mut expected = vec![
            ".local/state",
            ".local/state/system-ops",
            ".local/state/system-ops/updates.log",
            "demo",
            "demo/inner",
            "demo/link",
            "demo/pipe",
            "pwned",
        ];
        if rig.is_root() {
            // root는 막아 둔 폴더도 들여다본다.
            expected.insert(5, "demo/inner/deep");
        }
        assert_eq!(found, expected);
    }

    #[test]
    fn a_held_lock_is_not_free_until_its_holder_ends() {
        let rig = Rig::new();
        // 파일이 없어도 참이다.
        assert!(rig.lock_is_free());
        rig.write_log(&[]);
        let lock = rig.home.join(LOCK_FILE);
        std::fs::write(&lock, "").unwrap();
        assert!(rig.lock_is_free());
        // 글이 거는 것과 같은 잠금을 쥐고 제 번호를 적은 뒤 자는 프로세스
        let mut holder = Command::new("/usr/bin/perl")
            .arg("-e")
            .arg(
                "use Fcntl qw(:flock); open(my $f, '>>', $ARGV[0]) or exit 2; \
                 flock($f, LOCK_EX | LOCK_NB) or exit 3; \
                 open(my $p, '>', \"$ARGV[1].part\") or exit 4; print $p $$; close $p; \
                 rename(\"$ARGV[1].part\", $ARGV[1]) or exit 5; sleep 60;",
            )
            .arg(&lock)
            .arg(rig.home.join("fq-holder-pid"))
            .env_clear()
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        rig.wait_for("fq-holder-pid");
        let pid = rig.pid("fq-holder-pid");
        assert_eq!(pid, holder.id());
        assert!(Rig::alive(pid));
        assert!(!rig.lock_is_free());
        // 보는 일은 파일을 바꾸지 않는다.
        assert_eq!(std::fs::read(&lock).unwrap(), b"");
        Rig::kill(pid);
        holder.wait().unwrap();
        assert!(!Rig::alive(pid));
        rig.wait_until(|| rig.lock_is_free());
    }
}
