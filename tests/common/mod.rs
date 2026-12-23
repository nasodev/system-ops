// 통합 테스트 파일들(tests 폴더의 *.rs)이 함께 쓰는 도구입니다.
// 각 테스트 파일이 이 모듈을 따로 컴파일하므로, 몇 파일만 쓰는 함수가 있어도 경고하지 않게 합니다.
#![allow(dead_code)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

// git이 자기 저장소를 가리키려고 내보내는 변수입니다. (src/testutil.rs의 GIT_LOCAL_ENV와 같은 목록입니다)
const GIT_LOCAL_ENV: [&str; 11] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_CEILING_DIRECTORIES",
];

// 프록시를 가리키는 환경변수입니다. (대문자와 소문자 모두 읽는 프로그램이 있습니다)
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

// 시험이 띄우는 실행 파일(디버그 빌드)에 넘기는 이 기계의 값입니다. hermetic_env가 환경 변수로 줍니다.
pub const TEST_MACHINE: &str = "0123456789abcdef0123456789abcdef";
// 다른 기계의 값입니다. 다른 기계에서 묶은 묶음 파일(어긋남)을 짓는 시험이 씁니다.
pub const OTHER_MACHINE: &str = "fedcba9876543210fedcba9876543210";

// 표시의 상태가 묶이지 않음·어긋남·확인 못 함일 때 실행 파일이 찍는 글입니다. 시험이 글자 그대로 견주도록
// 실행 파일의 상수를 쓰지 않고 여기에 그대로 적습니다.
pub const UNBOUND_TEXT: &str = "이 장비 표시가 이 기계에 묶여 있지 않습니다. system-ops device this <이름> 으로 다시 정하세요. 그때 올려도 됨은 모두 알리기만으로 돌아갑니다";
pub const MISMATCH_TEXT: &str = "이 장비 표시가 이 기계에서 정한 것과 다릅니다. system-ops device this <이름> 으로 이 기계의 것을 다시 정하세요. 그때 올려도 됨은 모두 알리기만으로 돌아갑니다";
pub const UNVERIFIED_TEXT: &str =
    "이 기계의 값을 읽지 못해 이 장비 표시를 확인하지 못했습니다. 올리지 않습니다";

// 묶음 파일의 한 줄 `machine <16진 64자>\n`입니다. 꼬리표, 기계의 값, 표시의 이름을 줄바꿈으로 이어 SHA-256 한 값을
// 실행 파일의 함수를 쓰지 않고 여기서 따로 셈합니다(파일의 꼴을 못 박습니다).
pub fn bound_line(machine: &str, name: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("system-ops this-device v1\n{machine}\n{name}").as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("machine {hex}\n")
}

// 테스트마다 따로 쓰는 임시 환경입니다. TempDir이 버려지면 폴더도 지워집니다.
pub struct TestEnv {
    pub dir: tempfile::TempDir,
}

impl TestEnv {
    pub fn new() -> TestEnv {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["config", "data", "home", "ghconfig"] {
            std::fs::create_dir(dir.path().join(sub)).unwrap();
        }
        // 진짜 ssh, scp, ssh-keyscan 대신 잡히는 스크립트를 둡니다. 막았다는 한 줄을 찍고 255로 끝납니다. (ssh_guard)
        let guard = dir.path().join("ssh-guard");
        std::fs::create_dir(&guard).unwrap();
        for name in ["ssh", "scp", "ssh-keyscan"] {
            use std::os::unix::fs::PermissionsExt;
            let file = guard.join(name);
            let script = format!(
                "#!/bin/sh\necho '{name}: 시험에서는 진짜 프로그램을 띄우지 않습니다' >&2\nexit 255\n"
            );
            std::fs::write(&file, script).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // "전역 git 설정 = 회사 계정" 상황을 흉내 냅니다.
        std::fs::write(
            dir.path().join("gitglobal"),
            // maintenance·gc 줄: fetch·commit·push 뒤에 git이 몰래 띄우는 자동 정리가 .git 안에 잠금 파일을 잠깐 남깁니다.
            // "앞뒤로 .git을 견주는" 시험이 그 파일을 보고 흔들리지 않게 끕니다. `-c`로 주면 push를 받는 쪽
            // (git-receive-pack)에는 닿지 않으므로, 자식이 물려받는 전역 설정 파일에 둡니다.
            // (system-ops도 이 파일을 읽지만 두 값은 system-ops의 동작과 상관없습니다)
            "[user]\n\temail = dev@corp.example\n[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n",
        )
        .unwrap();
        TestEnv { dir }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn data(&self) -> PathBuf {
        self.path("data")
    }

    // 이 장비 표시(config/this-device)와 그 이름을 이 기계(TEST_MACHINE)에 묶은 묶음 파일(config/this-device.bound)을 씁니다.
    pub fn bind_this_device(&self, name: &str) {
        std::fs::write(self.path("config/this-device"), format!("{name}\n")).unwrap();
        std::fs::write(
            self.path("config/this-device.bound"),
            bound_line(TEST_MACHINE, name),
        )
        .unwrap();
    }

    pub fn make_dir(&self, name: &str) -> PathBuf {
        let dir = self.path(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // 가짜 프로그램을 두는 임시 bin 폴더를 만들고, 그 폴더를 셸의 PATH 맨 앞에 붙이는 임시 홈의 .profile을 씁니다.
    // 점검은 이 장비의 프로그램을 셸 시작 파일이 정한 PATH에서 찾으므로, 이 파일이 있어야 이름만 적은 가짜 프로그램을 찾습니다.
    // 여러 번 불러도 같은 글을 씁니다.
    pub fn fixture_login_bin(&self) -> PathBuf {
        let bin = self.make_dir("bin");
        std::fs::write(
            self.path("home/.profile"),
            format!("PATH=\"{}:$PATH\"; export PATH\n", bin.display()),
        )
        .unwrap();
        bin
    }

    // 진짜 ssh, scp, ssh-keyscan을 막는 폴더입니다. TestEnv::new가 만듭니다. system-ops는 ssh를 프로세스의 PATH에서 찾으므로,
    // 이 폴더가 진짜 폴더들보다 앞에 있으면 시험이 가짜 ssh를 두지 않아도 진짜 ssh가 뜨지 않습니다.
    // 진짜 ssh는 임시 홈이 아니라 계정의 홈에서 설정과 키를 읽으므로, 임시 환경만으로는 막지 못합니다.
    pub fn ssh_guard(&self) -> PathBuf {
        self.path("ssh-guard")
    }

    // 자식에게 줄 PATH입니다. front(시험이 가짜 프로그램을 두는 폴더들), 막는 폴더(ssh_guard), 진짜 PATH에서 git이 있는
    // 폴더들의 차례입니다. (점검은 git이 없으면 멈춥니다) 가짜 ssh는 front의 폴더에 두면 막는 폴더보다 먼저 잡힙니다.
    pub fn child_path(&self, front: &[PathBuf]) -> OsString {
        let real = std::env::var_os("PATH").unwrap_or_default();
        let mut dirs = front.to_vec();
        dirs.push(self.ssh_guard());
        dirs.extend(std::env::split_paths(&real).filter(|dir| dir.join("git").is_file()));
        std::env::join_paths(dirs).unwrap()
    }

    // 테스트용 git 명령입니다. 환경은 자식 프로세스에만 줍니다.
    pub fn git(&self, dir: &Path, args: &[&str]) {
        self.git_out(dir, args);
    }

    // 테스트용 git 명령을 만듭니다. 실행하지는 않습니다. 환경은 자식 프로세스에만 줍니다.
    // GIT_DIR 같은 변수는 지웁니다: 훅·별칭·`git rebase -x`에서 시험을 돌려도 임시 저장소만 건드리게 하려는 것입니다.
    pub fn fixture_git_command(&self, dir: &Path) -> Command {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(dir);
        for name in GIT_LOCAL_ENV {
            cmd.env_remove(name);
        }
        cmd.env("GIT_CONFIG_GLOBAL", self.path("gitglobal"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0");
        cmd
    }

    // git과 같고, 표준 출력을 돌려줍니다.
    pub fn git_out(&self, dir: &Path, args: &[&str]) -> String {
        let output = self
            .fixture_git_command(dir)
            .args(args)
            .output()
            .expect("git을 실행하지 못했습니다");
        assert!(
            output.status.success(),
            "git {args:?} 실패: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    // 저장소 설정에 메일이 없는 저장소를 만들고 커밋 하나를 합니다.
    pub fn init_repo_with_commit(&self, dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        self.git(dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "demo").unwrap();
        self.git(dir, &["add", "a.txt"]);
        // 커밋할 때만 메일을 줍니다(저장소 설정에는 남지 않습니다).
        self.git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "init",
            ],
        );
    }

    // system-ops를 실행할 때 쓰는 환경을 모두 지정합니다. 개발자 장비의 설정·로그인 정보가 섞이지 않게 하는 곳입니다.
    pub fn hermetic_env(&self, cmd: &mut Command) {
        // 진짜 ssh, scp, ssh-keyscan을 막는 폴더를 물려받은 PATH의 맨 앞에 둡니다. (ssh_guard)
        // PATH를 따로 주는 시험은 child_path로 만들어, 거기서도 막는 폴더가 진짜 폴더들보다 앞입니다.
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let guarded = std::env::join_paths(
            std::iter::once(self.ssh_guard()).chain(std::env::split_paths(&inherited)),
        )
        .unwrap();
        cmd.env("PATH", guarded)
            .env("SYSTEM_OPS_CONFIG_DIR", self.path("config"))
            .env("SYSTEM_OPS_DATA_DIR", self.data())
            .env("HOME", self.path("home"))
            .env("GIT_CONFIG_GLOBAL", self.path("gitglobal"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            // SYSTEM_OPS_OFFLINE=1은 CLI의 `system-ops check`가 읽습니다(main.rs). 그래서 CLI 테스트는 기본이 오프라인입니다.
            // `system-ops ui`의 /api/check는 이 값을 보지 않고 요청 본문의 offline을 따릅니다.
            // 그래서 ui 테스트(tests/ui.rs)는 본문에 offline을 넣고, 설정의 조회 주소도 모두 닫힌 포트로 돌립니다.
            // `system-ops ui`의 /api/update는 켤 때 이 값을 한 번 읽어, 1이면 409(`오프라인으로 켠 화면 서버에서는 올리지 않습니다`)로 거절합니다.
            // 그래서 ui 테스트는 실행 파일로 올리는 길까지 가지 못합니다(tests/ui.rs의 an_offline_ui_refuses_the_update_with_409가 이것을 붙잡습니다).
            .env("SYSTEM_OPS_OFFLINE", "1")
            // 개발자의 Claude 플러그인 폴더 대신 빈 임시 폴더를 보게 합니다.
            .env("CLAUDE_CONFIG_DIR", self.path("claude"))
            // 시험을 돌리는 계정의 gh 설정·로그인 정보 대신 빈 임시 폴더를 보게 합니다.
            .env("GH_CONFIG_DIR", self.path("ghconfig"))
            // 점검이 이 장비를 읽을 셸입니다. 시험을 돌리는 계정의 셸과 그 시작 파일 대신 /bin/sh를 띄워,
            // 시스템의 /etc/profile과 임시 홈의 .profile만 읽게 합니다.
            .env("SYSTEM_OPS_USER_SHELL", "/bin/sh")
            // 이 기계의 값입니다. 디버그 빌드의 실행 파일만 이 값을 보고, 진짜 기계의 값을 읽지 않습니다.
            .env("SYSTEM_OPS_TEST_MACHINE", TEST_MACHINE)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GH_HOST")
            .env_remove("GH_ENTERPRISE_TOKEN")
            // 시험을 돌리는 계정에 이 변수가 있으면 시험의 ssh가 그 설정 파일을 읽으므로 지웁니다.
            .env_remove("SYSTEM_OPS_SSH_CONFIG")
            // 시험을 Claude Code 안에서 돌려도 agent list가 검사를 보는 갈래가 저절로 켜지지 않게 합니다.
            .env_remove("CLAUDECODE");
        // 개발자의 프록시 설정을 물려받지 않게 합니다. 물려받으면 로컬 모의 서버로 갈 요청이 프록시로 가 버리고,
        // "요청이 가지 않았다"는 검사도 요청을 보지 못합니다.
        for name in PROXY_ENV {
            cmd.env_remove(name);
        }
    }
}

// 가짜 Claude 설치 프로그램입니다. src/update/testing.rs의 글(`# fq-rig fake claude`)을 그대로 옮기고 설정 손잡이를 더했습니다.
// 버전은 제 파일 이름에서 읽고, 받은 인자를 fq-args에 한 줄씩 적습니다. `install <버전>`을 받으면 그 버전의 파일을 놓고 링크를 바꿉니다.
// 설정 손잡이(fq-cfg-…)는 `--version`을 받을 때 그 손잡이를 먼저 지우고 설정 폴더(CFGDIR, UpdateRig::new가 절대 경로로 박음)를 고칩니다.
// 가짜는 환경을 비운 셸에서 돌므로 설정 폴더를 환경에서 읽지 않습니다.
const UPDATE_FAKE_CLAUDE: &str = r##"#!/bin/sh
# fq-rig fake claude
PATH=/usr/bin:/bin
self=$(readlink "$0" 2>/dev/null || printf '%s' "$0")
printf '%s\n' "$*" >>"$HOME/fq-args"
if [ "$1" = --version ]; then
  c='CFGDIR'
  [ -e "$HOME/fq-cfg-break" ] && { rm -f "$HOME/fq-cfg-break"; printf '%s\n' '[[devices' >"$c/config.toml"; }
  [ -e "$HOME/fq-cfg-remove" ] && { rm -f "$HOME/fq-cfg-remove"; rm -f "$c/config.toml"; }
  [ -e "$HOME/fq-cfg-marker-dir" ] && { rm -f "$HOME/fq-cfg-marker-dir"; rm -f "$c/this-device"; mkdir "$c/this-device"; }
  [ -e "$HOME/fq-cfg-marker-gone" ] && { rm -f "$HOME/fq-cfg-marker-gone"; rm -f "$c/this-device"; }
  [ -e "$HOME/fq-cfg-allow-off" ] && { rm -f "$HOME/fq-cfg-allow-off"; /usr/bin/perl -i -ne 'print unless /^update = "allow"$/' "$c/config.toml"; }
fi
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

// 가짜 npm입니다. src/update/testing.rs의 글(`# fq-rig fake npm`)이고, 어느 자리의 npm인지는 path로 적습니다.
const UPDATE_FAKE_NPM: &str = r##"#!/bin/sh
# fq-rig fake npm
printf '%s\n' "$*" >>"$HOME/fq-npm-args"; printf '%s\n' "$PATH" >>"$HOME/fq-npm-path"; printf '%s\n' path >>"$HOME/fq-npm-which"
for last; do :; done
case $1 in install) printf '%s\n' "${last##*@}" >"$HOME/fq-pkg-version" ;; esac
"##;

// 가짜 ssh입니다(ROOT는 임시 뿌리). 받은 인자를 ROOT/ssh-calls에 한 줄로 적고 255로 끝납니다. 진짜 ssh를 부르지 않습니다.
const UPDATE_FAKE_SSH: &str = "#!/bin/sh\nprintf '%s\\n' \"$*\" >>'ROOT/ssh-calls'\nexit 255\n";

// project sync의 시험이 쓰는 가짜 ssh입니다(ROOT는 임시 뿌리). 받은 인자를 ROOT/copy-ssh-calls에 한 줄로 적고,
// 마지막 인자(`git-upload-pack '<경로>'`)를 이 기계의 git으로 돌립니다. 진짜 ssh도 네트워크도 쓰지 않습니다.
const COPY_FAKE_SSH: &str = "#!/bin/sh\nprintf '%s\\n' \"$*\" >>'ROOT/copy-ssh-calls'\nfor last in \"$@\"; do :; done\neval \"set -- $last\"\nshift\nexec git upload-pack \"$@\"\n";

impl TestEnv {
    // project sync의 시험이 쓰는 가짜 ssh를 놓고 그 폴더를 줍니다. child_path의 front로 넘기면 막는 폴더(ssh_guard)보다 먼저 잡힙니다.
    pub fn put_copy_ssh(&self) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = self.make_dir("copy-ssh");
        std::fs::write(
            dir.join("ssh"),
            COPY_FAKE_SSH.replace("ROOT", self.dir.path().to_str().unwrap()),
        )
        .unwrap();
        std::fs::set_permissions(dir.join("ssh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    // 가짜 ssh가 받은 인자의 줄들(불린 차례).
    pub fn copy_ssh_calls(&self) -> Vec<String> {
        lines_of(&self.path("copy-ssh-calls"))
    }
}

// UpdateRig의 설정입니다. 조회 주소는 tests/cli.rs가 쓰는 닫힌 포트이고, github_api만 with_dates가 바꿉니다.
const UPDATE_CONFIG: &str = r#"config_version = 1

[sources]
osv = "http://127.0.0.1:9"
endoflife = "http://127.0.0.1:9"
kev = "http://127.0.0.1:9/kev.json"
epss = "http://127.0.0.1:9/epss"
npm = "http://127.0.0.1:9"
pypi = "http://127.0.0.1:9"
packagist = "http://127.0.0.1:9"
github_api = "http://127.0.0.1:9"

[[devices]]
name = "demo-book"
kind = "pc"
scope = "personal"

[[devices]]
name = "demo-corp"
kind = "server"
scope = "company"
ssh = "demo-corp-alias"

[[items]]
device = "demo-book"
kind = "program"
name = "claude"
update = "allow"

[[items]]
device = "demo-book"
kind = "tool"
name = "demo-tool"
path = "~/demo-tool"

[[items]]
device = "demo-corp"
kind = "program"
name = "node"
"#;

// update 명령을 진짜 실행 파일로 돌리는 시험의 도우미입니다. update를 켜는(SYSTEM_OPS_OFFLINE을 빼는) 곳은 cmd 하나뿐입니다.
// 임시 홈에는 가짜 Claude 설치 프로그램(2.1.97)과 PATH 맨 앞의 가짜 npm이 있고, 가짜 ssh는 받은 인자를 적고 255로 끝납니다.
pub struct UpdateRig {
    pub env: TestEnv,
}

impl UpdateRig {
    // 임시 홈에 가짜 Claude(.local/share/claude/versions/2.1.97과 .local/bin/claude 링크), bin/npm의 가짜 npm,
    // .profile의 PATH, 임시 뿌리의 가짜 ssh, 닫힌 조회 주소의 설정, demo-book으로 묶은 표시를 둡니다.
    pub fn new() -> UpdateRig {
        use std::os::unix::fs::PermissionsExt;
        let env = TestEnv::new();
        let exe = |path: &Path, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let home = env.path("home");
        let config = env.path("config");
        let claude = home.join(".local/share/claude/versions/2.1.97");
        exe(
            &claude,
            &UPDATE_FAKE_CLAUDE.replace("CFGDIR", config.to_str().unwrap()),
        );
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::os::unix::fs::symlink(&claude, home.join(".local/bin/claude")).unwrap();
        exe(&home.join("bin/npm"), UPDATE_FAKE_NPM);
        std::fs::write(
            home.join(".profile"),
            "PATH=\"$HOME/bin:$HOME/.local/bin:/usr/bin:/bin\"; export PATH\n",
        )
        .unwrap();
        exe(
            &env.path("fake-ssh/ssh"),
            &UPDATE_FAKE_SSH.replace("ROOT", env.dir.path().to_str().unwrap()),
        );
        std::fs::write(config.join("config.toml"), UPDATE_CONFIG).unwrap();
        env.bind_this_device("demo-book");
        UpdateRig { env }
    }

    // 설정의 [sources]의 github_api만 그 가짜 조회 서버의 주소로 바꿉니다.
    pub fn with_dates(&mut self, server: &mockito::Server) {
        let path = self.env.path("config/config.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        let line = "github_api = \"http://127.0.0.1:9\"";
        assert!(text.contains(line), "github_api 줄이 없습니다");
        std::fs::write(
            &path,
            text.replace(line, &format!("github_api = \"{}\"", server.url())),
        )
        .unwrap();
    }

    // update를 돌리는 명령입니다. hermetic_env를 건 뒤 PATH 맨 앞에 가짜 ssh의 폴더를 두고 SYSTEM_OPS_OFFLINE을 뺍니다.
    pub fn cmd(&self) -> Command {
        if self.env.path("home/bin/npm").symlink_metadata().is_err() {
            panic!("UpdateRig: 가짜 npm이 없습니다");
        }
        let mut cmd = Command::new(assert_cmd::cargo::cargo_bin("system-ops"));
        self.env.hermetic_env(&mut cmd);
        let guarded = cmd
            .get_envs()
            .find(|(key, _)| *key == std::ffi::OsStr::new("PATH"))
            .and_then(|(_, value)| value)
            .expect("hermetic_env가 PATH를 주지 않았습니다")
            .to_os_string();
        let path = std::env::join_paths(
            std::iter::once(self.env.path("fake-ssh")).chain(std::env::split_paths(&guarded)),
        )
        .unwrap();
        cmd.env("PATH", path).env_remove("SYSTEM_OPS_OFFLINE");
        cmd
    }

    // 가짜 프로그램의 손잡이 파일 home/<name>을 만듭니다.
    pub fn knob(&self, name: &str) {
        std::fs::write(self.env.path("home").join(name), "").unwrap();
    }

    // 가짜 Claude가 받은 인자들(부름마다 한 줄).
    pub fn args(&self) -> Vec<String> {
        lines_of(&self.env.path("home/fq-args"))
    }

    // 장비의 기록 파일(home/.local/state/system-ops/updates.log)의 줄들. 없으면 빈 목록입니다.
    pub fn log(&self) -> Vec<String> {
        lines_of(&self.env.path("home/.local/state/system-ops/updates.log"))
    }

    // 가짜 ssh가 불린 수(ssh-calls의 줄 수).
    pub fn ssh_calls(&self) -> usize {
        lines_of(&self.env.path("ssh-calls")).len()
    }
}

// 가짜 조회: GET /repos/anthropics/claude-code/releases?per_page=30 → v2.1.98(지금에서 5일 전). 설정이 그것을 가리키는 도우미
// (tests/cli_update.rs와 tests/cli_agent.rs가 함께 씁니다)
pub fn online() -> (UpdateRig, mockito::ServerGuard) {
    let mut server = mockito::Server::new();
    let at = (chrono::Utc::now() - chrono::Duration::days(5))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let body = format!(
        r#"[{{"tag_name":"v2.1.98","published_at":"{at}","prerelease":false,"draft":false}}]"#
    );
    server
        .mock("GET", "/repos/anthropics/claude-code/releases?per_page=30")
        .with_body(body)
        .create();
    let mut rig = UpdateRig::new();
    rig.with_dates(&server);
    (rig, server)
}

// 파일의 줄들입니다. 파일이 없으면 빈 목록입니다.
fn lines_of(path: &Path) -> Vec<String> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes)
            .lines()
            .map(str::to_string)
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => panic!("{}: {e}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    // 명령이 이 이름의 환경변수를 지우도록 되어 있는지 봅니다. (값이 None = 지움)
    fn removes(cmd: &Command, name: &str) -> bool {
        cmd.get_envs()
            .any(|(k, v)| k == OsStr::new(name) && v.is_none())
    }

    #[test]
    fn fixture_git_does_not_follow_the_callers_repository() {
        let env = TestEnv::new();
        let cmd = env.fixture_git_command(env.dir.path());
        // 이름은 GIT_LOCAL_ENV에서 가져오지 않고 여기에 그대로 적습니다.
        // (그 목록을 돌면 목록의 이름 하나가 틀리거나 다른 이름으로 바뀌어도 통과합니다)
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_NAMESPACE",
            "GIT_PREFIX",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
            "GIT_CEILING_DIRECTORIES",
        ] {
            assert!(removes(&cmd, name), "{name}을 지우지 않았습니다");
        }
        assert_eq!(GIT_LOCAL_ENV.len(), 11);
    }

    // `git config --show-origin --get <키>`의 한 줄이 "file:…<탭>값"인지 봅니다. (-c로 준 값이면 "command line:"으로 나옵니다)
    fn assert_from_file(line: &str, key: &str, value: &str) {
        assert!(
            line.starts_with("file:"),
            "{key}의 출처가 파일이 아닙니다: {line:?}"
        );
        assert!(
            line.trim_end().ends_with(&format!("\t{value}")),
            "{key}의 값이 {value}가 아닙니다: {line:?}"
        );
    }

    #[test]
    fn fixture_git_turns_off_background_maintenance_through_the_global_file() {
        let env = TestEnv::new();
        let repo = env.make_dir("repo");
        env.git(&repo, &["init", "-q", "-b", "main"]);
        for (key, value) in [("maintenance.auto", "false"), ("gc.auto", "0")] {
            let line = env.git_out(&repo, &["config", "--show-origin", "--get", key]);
            assert_from_file(&line, key, value);
        }
    }

    #[test]
    fn fixture_git_maintenance_off_reaches_the_receiving_side_of_a_push() {
        use std::os::unix::fs::PermissionsExt;
        let env = TestEnv::new();
        let remote = env.make_dir("remote.git");
        env.git(&remote, &["init", "-q", "--bare", "-b", "main"]);
        // 받는 쪽(git-receive-pack)이 어떤 설정을 보는지 pre-receive 훅이 파일로 남깁니다.
        let seen = env.path("seen.txt");
        let hook = remote.join("hooks").join("pre-receive");
        std::fs::write(
            &hook,
            format!(
                "#!/bin/sh\n{{ git config --show-origin --get maintenance.auto || echo unset; }} > '{}'\n",
                seen.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let seed = env.path("seed");
        env.init_repo_with_commit(&seed);
        env.git(&seed, &["push", "-q", remote.to_str().unwrap(), "main"]);
        let line = std::fs::read_to_string(&seen).expect("훅이 돌지 않았습니다");
        assert_from_file(&line, "maintenance.auto", "false");
        // 도우미로 받는 저장소 안에서 읽어도 같습니다.
        for (key, value) in [("maintenance.auto", "false"), ("gc.auto", "0")] {
            let line = env.git_out(&remote, &["config", "--show-origin", "--get", key]);
            assert_from_file(&line, key, value);
        }
    }

    #[test]
    fn hermetic_env_removes_the_proxy_variables() {
        let env = TestEnv::new();
        let mut cmd = Command::new("system-ops");
        env.hermetic_env(&mut cmd);
        // 이름은 PROXY_ENV에서 가져오지 않고 여기에 그대로 적습니다. (까닭은 위의 git 변수 시험과 같습니다)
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
            assert!(removes(&cmd, name), "{name}을 지우지 않았습니다");
        }
        assert_eq!(PROXY_ENV.len(), 8);
    }

    // 그 PATH에서 그 이름으로 처음 잡히는 파일입니다.
    fn first_on_path(path: &OsStr, name: &str) -> Option<PathBuf> {
        std::env::split_paths(path)
            .map(|dir| dir.join(name))
            .find(|file| file.is_file())
    }

    // hermetic_env가 준 PATH에서도 child_path가 만든 PATH에서도 ssh, scp, ssh-keyscan으로 처음 잡히는 것은 막는 폴더의
    // 스크립트이고, 그 스크립트는 막았다는 한 줄을 찍고 255로 끝납니다. front에 둔 가짜 ssh는 그보다 먼저 잡힙니다.
    #[test]
    fn the_ssh_guard_comes_before_the_real_programs() {
        let env = TestEnv::new();
        let guard = env.path("ssh-guard");
        let mut cmd = Command::new("system-ops");
        env.hermetic_env(&mut cmd);
        let inherited = cmd
            .get_envs()
            .find(|(k, _)| *k == OsStr::new("PATH"))
            .and_then(|(_, v)| v)
            .expect("hermetic_env가 PATH를 주지 않았습니다")
            .to_os_string();
        let front = env.make_dir("bin");
        let built = env.child_path(std::slice::from_ref(&front));
        for name in ["ssh", "scp", "ssh-keyscan"] {
            for path in [&inherited, &built] {
                assert_eq!(
                    first_on_path(path, name),
                    Some(guard.join(name)),
                    "{name}: {path:?}"
                );
            }
            let out = Command::new(guard.join(name))
                .arg("demo-mini")
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(255), "{name}");
            assert_eq!(
                String::from_utf8_lossy(&out.stderr),
                format!("{name}: 시험에서는 진짜 프로그램을 띄우지 않습니다\n")
            );
            assert!(out.stdout.is_empty(), "{name}");
        }
        // 시험이 front에 둔 가짜 ssh는 막는 폴더보다 먼저 잡힙니다.
        std::fs::write(front.join("ssh"), "#!/bin/sh\n").unwrap();
        assert_eq!(first_on_path(&built, "ssh"), Some(front.join("ssh")));
        // git은 막지 않습니다. 임시 폴더 밖의 진짜 git이 잡힙니다.
        let git = first_on_path(&built, "git").expect("PATH에 git이 없습니다");
        assert!(!git.starts_with(env.dir.path()), "{git:?}");
    }

    // 점검이 이 장비를 읽을 셸은 /bin/sh이고, 시험을 돌리는 계정의 ssh 설정 파일 변수는 물려주지 않습니다.
    #[test]
    fn hermetic_env_sets_the_test_shell() {
        let env = TestEnv::new();
        let mut cmd = Command::new("system-ops");
        env.hermetic_env(&mut cmd);
        let shell = cmd
            .get_envs()
            .find(|(k, _)| *k == OsStr::new("SYSTEM_OPS_USER_SHELL"))
            .and_then(|(_, v)| v);
        assert_eq!(shell, Some(OsStr::new("/bin/sh")));
        assert!(
            removes(&cmd, "SYSTEM_OPS_SSH_CONFIG"),
            "SYSTEM_OPS_SSH_CONFIG 변수를 지우지 않았습니다"
        );
    }
}
