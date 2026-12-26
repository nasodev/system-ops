// 이 장비와 다른 장비(ssh)의 프로그램을 같은 스크립트로 읽습니다.
// 이 장비의 셸과 다른 장비에 닿는 ssh를 띄워 스크립트를 넣습니다.
pub mod answer;
pub mod classify;
pub mod deploy;
pub mod interpret;
pub mod script;
pub mod ssh;
pub mod update;
pub mod uplog;

use crate::collect::device::has_version_tail;
use crate::devices::ssh_alias_problem;
use crate::exec::{ExecError, FedLimits, run_fed};
use crate::report::{DeviceReason, Install, OtherCopy, ProgramProblem, ShellPath};
use answer::parse_answer;
use interpret::{Interpreted, interpret, version_text};
use script::{Script, build_script, end_marker, new_nonce};
use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

// 읽을 프로그램 하나입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramAsk {
    // 설정의 이름입니다. 답의 줄 이름이 됩니다.
    pub name: String,
    // 설정의 명령(없으면 이름)입니다. 적힌 그대로이고 `~/`도 풀지 않습니다.
    pub command: String,
}

// 장비 하나에 물을 것의 묶음입니다. 물을 것이 늘면 읽는 함수의 인자를 늘리지 않고 여기에 칸을 더합니다.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceAsks {
    // 읽을 프로그램입니다. 설정의 차례 그대로입니다.
    pub programs: Vec<ProgramAsk>,
    // 떠 있는 것(컨테이너와 compose 폴더의 저장소)을 묻는지입니다.
    pub deploy: bool,
    // 올리기의 기록(그 장비의 상태 폴더에 올리는 글이 남긴 updates.log)을 묻는지입니다.
    pub uplog: bool,
}

impl DeviceAsks {
    // 셸을 띄우는 묶음인지입니다. 물을 프로그램이 있거나 떠 있는 것을 물으면 띄웁니다.
    pub fn needs_shell(&self) -> bool {
        !self.programs.is_empty() || self.deploy
    }
}

// 장비 하나를 읽을 때의 시간(초)과 답 크기(바이트)의 한도입니다. deploy와 deploy_command는 떠 있는 것을 묻는 장비에만,
// uplog는 올리기의 기록을 묻는 장비에만 씁니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    // ssh 연결입니다.
    pub connect: u64,
    // 셸이 떠서 스크립트를 받기까지입니다.
    pub start: u64,
    // 사용자 셸의 PATH 읽기(스크립트의 @TI@)입니다.
    pub path: u64,
    // 여유입니다.
    pub spare: u64,
    // 프로그램 하나의 --version(스크립트의 @TP@)입니다.
    pub program: u64,
    // 프로그램마다, 그리고 떠 있는 것을 읽는 걸음과 올리기의 기록을 읽는 걸음에 한 번씩, TERM 뒤 KILL까지입니다. 기다릴 시간을 셀 때만 씁니다.
    pub kill: u64,
    // 떠 있는 것을 읽는 걸음 전체(스크립트의 @TD@)입니다. 묻는 장비를 기다릴 시간에 더합니다.
    pub deploy: u64,
    // 그 걸음이 부르는 명령 하나(스크립트의 @TC@)입니다. 걸음 전체 안에 들어 있어 기다릴 시간에는 더하지 않습니다.
    pub deploy_command: u64,
    // 올리기의 기록을 읽는 명령 하나(스크립트의 @TR@)입니다. 묻는 장비를 기다릴 시간에 더합니다.
    pub uplog: u64,
    // end 레코드를 본 뒤 더 기다리는 시간입니다.
    pub after_end: u64,
    // 받는 답의 크기입니다.
    pub answer: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            connect: 10,
            start: 3,
            path: 60,
            spare: 5,
            program: 10,
            kill: 2,
            deploy: 40,
            deploy_command: 10,
            uplog: 5,
            after_end: 2,
            answer: 1 << 20,
        }
    }
}

impl Limits {
    // 장비 하나를 기다리는 시간입니다. 보낸 프로그램 수와 떠 있는 것을 묻는지, 올리기의 기록을 묻는지로 정해집니다.
    // connect + start + path + spare + 보낸 수 × (program + kill)초이고, 떠 있는 것을 물으면 deploy + kill초를,
    // 올리기의 기록을 물으면 uplog + kill초를 더합니다. 셈이 넘치면 가장 큰 값입니다.
    pub fn device_limit(&self, sent: usize, deploy: bool, uplog: bool) -> Duration {
        let programs = u64::try_from(sent)
            .unwrap_or(u64::MAX)
            .saturating_mul(self.program.saturating_add(self.kill));
        let deploys = if deploy {
            self.deploy.saturating_add(self.kill)
        } else {
            0
        };
        let uplogs = if uplog {
            self.uplog.saturating_add(self.kill)
        } else {
            0
        };
        let secs = self
            .connect
            .saturating_add(self.start)
            .saturating_add(self.path)
            .saturating_add(self.spare)
            .saturating_add(programs)
            .saturating_add(deploys)
            .saturating_add(uplogs);
        Duration::from_secs(secs)
    }
}

// 스크립트가 고른 시간 제한 장치입니다. 보고서에는 적지 않고, sh일 때 경고하는 데만 씁니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limiter {
    // lim=perl입니다. 프로세스 묶음째 끝냅니다.
    Perl,
    // lim=timeout입니다.
    Timeout,
    // lim=sh입니다. 셸만으로 지켜 프로그램의 자식이 남을 수 있습니다.
    Sh,
}

// 장비 하나를 읽은 답입니다. 경로 값은 그 장비의 절대 경로입니다. 쓸 수 없는 값은 홈 둘(home, real_home)과 고른 파일(Place.file)이면
// 빈 글로, 파일의 실제 경로(Place.real)면 None으로 두고, 파일을 모르는 다른 사본은 버립니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceAnswer {
    // hello의 os입니다. UTF-8이 아니면 ""입니다.
    pub os: String,
    // hello의 home을 clean_path로 다듬은 값입니다.
    pub home: String,
    // hello의 realhome을 clean_path로 다듬은 값입니다.
    pub real_home: String,
    // path 레코드의 i입니다. 레코드가 없으면 Failed입니다.
    pub shell_path: ShellPath,
    // hello의 lim입니다.
    pub limiter: Limiter,
    // asks.programs와 같은 차례와 길이입니다.
    pub programs: Vec<ProgramRead>,
    // 떠 있는 것을 읽은 답입니다. 떠 있는 것을 묻지 않은 장비는 None입니다.
    pub deploy: Option<deploy::DeployRead>,
    // 올리기의 기록을 읽은 답입니다. 그 기록을 묻지 않은 장비는 None입니다.
    pub uplog: Option<uplog::LogRead>,
}

// 프로그램 줄 하나를 읽은 끝입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramRead {
    // ProgramAsk.name 그대로입니다.
    pub name: String,
    // 그 줄의 결과 하나입니다.
    pub outcome: ProgramOutcome,
}

// 줄 하나의 결과입니다. 줄마다 결과는 하나뿐입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgramOutcome {
    // parse_version이 찾은 글과 실행한 파일입니다.
    Version {
        version: String,
        place: Place,
    },
    // 파일이 없습니다.
    Absent,
    // 읽지 못했습니다.
    Unread {
        // 읽지 못한 까닭입니다.
        problem: ProgramProblem,
        // Failed일 때만 Some(N)입니다.
        exit_code: Option<i32>,
        // 파일을 찾았을 때만 Some입니다.
        place: Option<Place>,
    },
}

// 찾은 파일의 자리입니다. 실제 경로와 설치 방법, 같은 이름의 다른 사본을 함께 담습니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    // 고른 파일입니다. ""는 모름입니다.
    pub file: String,
    // 실제 경로입니다. 모르면 None이고 file과 같아도 그대로 둡니다.
    pub real: Option<String>,
    // classify가 가른 설치 방법입니다.
    pub install: Install,
    // 뒤 폴더의 같은 이름입니다. 같은 실제 경로는 하나로 치고 MAX_OTHERS개까지입니다.
    pub others: Vec<OtherCopy>,
}

// 읽을 장비입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    // 환경을 비운 셸에 스크립트를 넣습니다.
    ThisDevice,
    // ssh 별칭으로 닿는 다른 장비입니다.
    Ssh { alias: String },
}

// 읽기가 바깥과 만나는 값입니다. 가장자리(점검)가 채우고 시험이 바꿉니다.
#[derive(Clone, Debug)]
pub struct Edge {
    // 이 장비의 셸에 HOME으로 줄 점검의 홈입니다.
    pub home: PathBuf,
    // USER와 LOGNAME입니다. 없거나 비면 주지 않습니다.
    pub user: Option<OsString>,
    // 이 장비의 셸에 줄 SHELL(SYSTEM_OPS_USER_SHELL)입니다. 없거나 비면 주지 않습니다.
    pub user_shell: Option<OsString>,
    // ssh의 -F 값(SYSTEM_OPS_SSH_CONFIG)입니다. 없거나 비면 -F 없이 띄웁니다.
    pub ssh_config: Option<OsString>,
    // 이 장비에서 띄울 셸입니다. 환경을 비워도 찾게 절대 경로입니다.
    pub sh: OsString,
    // 띄울 ssh입니다. 이름이면 system-ops 프로세스의 PATH에서 찾습니다.
    pub ssh: OsString,
    // 기다리는 시간과 받는 양입니다.
    pub limits: Limits,
}

impl Edge {
    // 가장자리의 값이 아직 없는 Edge입니다. user·user_shell·ssh_config는 None, 셸은 /bin/sh,
    // ssh는 PATH에서 찾는 ssh, 한도는 Limits::default()입니다.
    pub fn new(home: PathBuf) -> Edge {
        Edge {
            home,
            user: None,
            user_shell: None,
            ssh_config: None,
            sh: OsString::from("/bin/sh"),
            ssh: OsString::from("ssh"),
            limits: Limits::default(),
        }
    }
}

// Some("")를 없는 것으로 봅니다(가장자리가 빈 환경 변수를 넘겨도 같게).
fn non_empty(value: &Option<OsString>) -> Option<&OsStr> {
    value.as_deref().filter(|v| !v.is_empty())
}

// 장비가 보낸 글에서 그대로 보이면 안 되는 글자인지 봅니다. 제어 문자(char::is_control)와, 글의 방향을 바꾸는 문자,
// 아래 목록의 보이지 않는 서식 문자, 줄·문단 나눔 문자입니다. 화면이나 터미널에서 경로와 경고가 적힌 것과 다르게 읽히게 할 수 있기
// 때문입니다. (파일 이름의 끝이 뒤집혀 보이거나, 없는 줄이 생깁니다)
// 보이지 않는 서식 문자를 모두 거르지는 않습니다. U+00AD, U+180E, U+206A~U+206F, U+FFF9~U+FFFB, U+E0001, U+E0020~U+E007F 같은 것은 지나갑니다.
pub(crate) fn unsafe_to_show(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

// 이 장비의 `<sh> -s`입니다. 환경을 비우고 HOME, PATH와 (있을 때) USER, LOGNAME, SHELL만 줍니다.
// 누가 system-ops를 띄웠든 같은 답이 나오게 합니다. SHELL을 주지 않으면 스크립트가 계정 기록에서 셸을 찾습니다.
pub fn this_device_command(edge: &Edge) -> Command {
    let mut cmd = Command::new(&edge.sh);
    cmd.arg("-s")
        .env_clear()
        .env("HOME", &edge.home)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
    if let Some(user) = non_empty(&edge.user) {
        cmd.env("USER", user).env("LOGNAME", user);
    }
    if let Some(shell) = non_empty(&edge.user_shell) {
        cmd.env("SHELL", shell);
    }
    cmd
}

// 띄운 셸이나 ssh가 끝난 모습입니다. run_fed의 출력에서 읽기와 올리기가 쓰는 것만 옮깁니다.
#[derive(Debug)]
pub(in crate::reach) struct Launched {
    // 종료 코드입니다. 신호로 끝났거나 기다리지 못했으면 None입니다.
    pub(in crate::reach) code: Option<i32>,
    // 장비 제한에 걸려 끝냈는지입니다.
    pub(in crate::reach) timed_out: bool,
    // 받은 답입니다.
    pub(in crate::reach) stdout: Vec<u8>,
    // 셸이나 ssh가 찍은 글입니다.
    pub(in crate::reach) stderr: Vec<u8>,
}

// 읽는 스크립트를 넣습니다. 기다리는 시간은 보낸 줄 수와 떠 있는 것을 묻는지, 올리기의 기록을 묻는지로 셉니다. 띄우지 못하면 ExecError입니다.
fn launch(
    target: &Target,
    script: &Script,
    nonce: &str,
    edge: &Edge,
) -> Result<Launched, ExecError> {
    let limits = FedLimits {
        total: edge
            .limits
            .device_limit(script.sent, script.deploy, script.uplog),
        cap: edge.limits.answer,
        end_marker: Some(end_marker(nonce)),
        after_end: Duration::from_secs(edge.limits.after_end),
    };
    launch_with(target, &script.text, &limits, edge)
}

// target에 맞는 명령을 제 프로세스 묶음으로 띄우고 글(text)을 limits 안에서 넣습니다. 읽는 글과 올리는 글이 함께 씁니다.
// 띄우지 못하면 ExecError입니다.
pub(in crate::reach) fn launch_with(
    target: &Target,
    text: &str,
    limits: &FedLimits,
    edge: &Edge,
) -> Result<Launched, ExecError> {
    let (mut cmd, program) = match target {
        Target::ThisDevice => (this_device_command(edge), edge.sh.to_string_lossy()),
        Target::Ssh { alias } => (ssh::ssh_command(edge, alias), edge.ssh.to_string_lossy()),
    };
    // 터미널의 Ctrl-C가 읽던 셸과 ssh까지 끝내지 않게 따로 묶습니다. 그 대신 system-ops가 Ctrl-C나 다른 까닭으로 읽는 도중에
    // 끝나면 이들을 끝내 주는 것이 없습니다. 장비를 기다리는 시간과 end 레코드 뒤의 시간은 system-ops가 재는 것이라 함께
    // 사라지기 때문입니다. 읽던 셸과 ssh는 스크립트가 걸음마다 스스로 건 제한(PATH 읽기, 프로그램 하나, 떠 있는 것을 읽는 걸음, 올리기의 기록을 읽는 걸음)이 끝낼 때까지 돌고,
    // ssh에는 전체를 재는 제한이 없습니다. (ConnectTimeout은 연결할 때만 재고, ServerAlive는 답하지 않는 상대만 끊습니다)
    // 올리는 글이면 지난 시간에 항목 하나의 예산(340초)을 더해 장비 하나의 윗값(1200초)을 넘을 때 새 항목을 시작하지 않고,
    // 항목마다 올리는 명령의 제한(300초 뒤 TERM, 그 10초 뒤 KILL)과 그 출력을 읽는 쪽이 스스로 끝나는 때(300 + 10 + 5초)까지 돕니다.
    cmd.process_group(0);
    let out = run_fed(&program, cmd, text.as_bytes(), limits)?;
    Ok(Launched {
        code: out.status.and_then(|s| s.code()),
        timed_out: out.timed_out,
        stdout: out.stdout,
        stderr: out.stderr,
    })
}

// 장비 하나를 읽은 결과입니다. 장비마다 하나이고, 점검이 보고서의 state·reason으로 바꿉니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceRead {
    // 닿지 못함입니다. detail은 ssh stderr의 비지 않은 마지막 줄이고 경고에만 붙습니다. 보고서에는 적지 않습니다.
    Unreachable {
        reason: DeviceReason,
        detail: Option<String>,
    },
    // 장비를 읽지 못함입니다. 까닭은 no-shell, no-tools, no-answer 가운데 하나입니다.
    Unread {
        reason: DeviceReason,
    },
    // 읽음입니다. 줄마다의 결과는 그 안에 있습니다.
    Read(DeviceAnswer),
}

// 읽은 프로그램 줄 하나의 날것입니다. 올리는 글이 장비에서 다시 견줄 값으로, 장비가 답한 바이트 그대로입니다.
// 꼬리가 붙었는가(tail)만은 장비가 답한 것이 아니라, 이 맥이 버전을 뽑은 글에서 가린 값입니다.
// 보고서와 화면, 터미널에는 내보내지 않습니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawRow {
    // 실제 경로입니다.
    pub real: Vec<u8>,
    // --version의 표준 출력입니다.
    pub stdout: Vec<u8>,
    // --version의 표준 오류입니다.
    pub stderr: Vec<u8>,
    // --version의 글에서 뽑은 버전에 꼬리가 붙었는가입니다(설계가 맡긴 것 결정 19). 붙었으면 깔린 버전과 견줄 수 없습니다.
    pub tail: bool,
}

// 장비 하나를 읽어 결과 하나로 돌려줍니다. 프로세스를 띄우는 곳은 여기뿐이고 여러 스레드에서 함께 불러도 됩니다.
pub fn read_device(target: &Target, asks: &DeviceAsks, edge: &Edge) -> DeviceRead {
    read_device_raw(target, asks, edge).0
}

// read_device와 같이 읽고, 줄마다의 날것을 함께 돌려줍니다. 둘째 값은 asks.programs와 같은 차례·같은 길이이고,
// st=ran이고 두 흐름이 나뉜 줄만 Some입니다. 장비를 읽지 못한 갈래에서는 모두 None입니다.
pub fn read_device_raw(
    target: &Target,
    asks: &DeviceAsks,
    edge: &Edge,
) -> (DeviceRead, Vec<Option<RawRow>>) {
    let none = || vec![None; asks.programs.len()];
    // 별칭은 ssh의 명령 줄에 들어가므로, 설정 검사와 따로 띄우기 바로 전에 다시 봅니다.
    if let Target::Ssh { alias } = target
        && ssh_alias_problem(alias).is_some()
    {
        let read = DeviceRead::Unreachable {
            reason: DeviceReason::BadName,
            detail: None,
        };
        return (read, none());
    }
    // 일어나지 않는 갈래입니다. 점검 스레드를 멈추지 않으려고 장비 하나의 읽지 못함으로 돌려줍니다.
    let Ok(nonce) = new_nonce() else {
        let read = DeviceRead::Unread {
            reason: DeviceReason::NoAnswer,
        };
        return (read, none());
    };
    let script = build_script(&nonce, asks, &edge.limits);
    let launched = match launch(target, &script, &nonce, edge) {
        Ok(launched) => launched,
        // 띄우지 못한 것이 이 장비의 셸이면 장비를 읽지 못한 것이고, ssh면 다른 장비에 닿지 못한 것입니다.
        Err(_) => {
            let read = match target {
                Target::ThisDevice => DeviceRead::Unread {
                    reason: DeviceReason::NoShell,
                },
                Target::Ssh { .. } => DeviceRead::Unreachable {
                    reason: DeviceReason::NoSsh,
                    detail: None,
                },
            };
            return (read, none());
        }
    };
    let answer = parse_answer(&launched.stdout, &nonce);
    let read = match interpret(asks, &answer) {
        Interpreted::Read(found) => {
            // 답의 item 번호는 asks.programs 안의 차례입니다.
            let raw = (0..asks.programs.len())
                .map(|index| match answer.items.get(&index) {
                    Some(answer::ItemRecord::Ran {
                        real,
                        mix: Some(mix),
                        ..
                    }) => Some(RawRow {
                        real: real.clone(),
                        stdout: mix.stdout.clone(),
                        stderr: mix.stderr.clone(),
                        tail: version_text(mix).is_some_and(|text| has_version_tail(&text)),
                    }),
                    _ => None,
                })
                .collect();
            return (DeviceRead::Read(*found), raw);
        }
        Interpreted::NotOk => DeviceRead::Unread {
            reason: DeviceReason::NoTools,
        },
        Interpreted::NoItems => DeviceRead::Unread {
            reason: DeviceReason::NoAnswer,
        },
        // hello가 없을 때입니다. ssh는 제 실패를 255로 알리고 그 밖의 종료 코드는 장비의 셸이 낸 것이라,
        // 255로 끝났거나 hello도 없이 장비 제한까지 멈춘 ssh만 닿지 못한 것으로 봅니다.
        // 이 장비의 셸과 ssh의 다른 끝(신호 포함)은 장비를 읽지 못한 것입니다. 이 장비는 닿지 못함이 되지 않습니다.
        Interpreted::NoHello => match target {
            Target::Ssh { .. } if launched.code == Some(255) || launched.timed_out => {
                DeviceRead::Unreachable {
                    reason: ssh::unreachable_reason(
                        &launched.stderr,
                        launched.timed_out,
                        launched.code,
                    ),
                    detail: ssh::last_line(&launched.stderr),
                }
            }
            _ => DeviceRead::Unread {
                reason: DeviceReason::NoAnswer,
            },
        },
    };
    (read, none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    const NONCE: &str = "00112233445566778899aabbccddeeff";

    // body를 `#!/bin/sh` 스크립트로 쓰고 실행 권한을 줍니다.
    pub(super) fn write_exe(path: &Path, body: &str) {
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // 받은 인자를 `<경로>.args`에 한 줄에 하나씩 적고 body를 도는 가짜 프로그램을 만듭니다.
    // (src/ui/picker.rs의 가짜와 같은 꼴입니다)
    pub(super) fn fake(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        write_exe(
            &path,
            &format!("printf '%s\\n' \"$@\" > \"$0.args\"\n{body}"),
        );
        path
    }

    // 가짜가 본 것을 적는 파일 `<경로>.<ext>`입니다.
    pub(super) fn beside(program: &Path, ext: &str) -> PathBuf {
        let mut name = program.as_os_str().to_owned();
        name.push(".");
        name.push(ext);
        PathBuf::from(name)
    }

    // 가짜가 `<경로>.env`에 적은 환경을 이름 차례로 돌려줍니다.
    // 셸이 스스로 더하는 PWD·OLDPWD·SHLVL·_는 우리 코드가 주는 이름이 아니라 뺍니다.
    pub(super) fn env_dump(program: &Path) -> Vec<(String, String)> {
        let text = std::fs::read_to_string(beside(program, "env")).unwrap();
        let mut pairs: Vec<(String, String)> = text
            .lines()
            .filter_map(|line| line.split_once('='))
            .filter(|(name, _)| !matches!(*name, "PWD" | "OLDPWD" | "SHLVL" | "_"))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        pairs.sort();
        pairs
    }

    // Command에 준 인자입니다.
    pub(super) fn command_args(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    // 프로그램만 묻는 묶음입니다. 떠 있는 것도 올리기의 기록도 묻지 않습니다.
    pub(super) fn only_programs(programs: &[ProgramAsk]) -> DeviceAsks {
        DeviceAsks {
            programs: programs.to_vec(),
            deploy: false,
            uplog: false,
        }
    }

    // 물을 프로그램이 있거나 떠 있는 것을 묻는 묶음만 셸을 띄웁니다.
    #[test]
    fn only_programs_or_deploy_need_a_shell() {
        let ask = ProgramAsk {
            name: "demo-cli".into(),
            command: "demo-cli".into(),
        };
        assert!(!DeviceAsks::default().needs_shell());
        assert!(only_programs(&[ask]).needs_shell());
        let deploy = DeviceAsks {
            deploy: true,
            ..DeviceAsks::default()
        };
        assert!(deploy.needs_shell());
    }

    #[test]
    fn device_limit_is_78_plus_12_per_program_by_default() {
        let limits = Limits::default();
        assert_eq!(
            limits,
            Limits {
                connect: 10,
                start: 3,
                path: 60,
                spare: 5,
                program: 10,
                kill: 2,
                deploy: 40,
                deploy_command: 10,
                uplog: 5,
                after_end: 2,
                answer: 1_048_576,
            }
        );
        assert_eq!(
            limits.device_limit(0, false, false),
            Duration::from_secs(78)
        );
        assert_eq!(
            limits.device_limit(1, false, false),
            Duration::from_secs(90)
        );
        // 칸마다 따로 더해지는지 봅니다: 1 + 1 + 2 + 0 + 2 × (2 + 1)
        let each = Limits {
            connect: 1,
            start: 1,
            path: 2,
            spare: 0,
            program: 2,
            kill: 1,
            ..Limits::default()
        };
        assert_eq!(each.device_limit(2, false, false), Duration::from_secs(10));
    }

    #[test]
    fn nine_programs_wait_at_most_186_seconds() {
        assert_eq!(
            Limits::default().device_limit(9, false, false),
            Duration::from_secs(186)
        );
    }

    // 떠 있는 것을 묻는 장비는 걸음 40초와 KILL까지의 2초를 더 기다립니다. 묻지 않는 장비는 그대로입니다.
    #[test]
    fn device_limit_adds_42_seconds_when_deploy_is_asked() {
        let limits = Limits::default();
        assert_eq!(
            limits.device_limit(0, true, false),
            Duration::from_secs(120)
        );
        assert_eq!(
            limits.device_limit(1, true, false),
            Duration::from_secs(132)
        );
        assert_eq!(
            limits.device_limit(9, true, false),
            Duration::from_secs(228)
        );
        assert_eq!(
            limits.device_limit(0, false, false),
            Duration::from_secs(78)
        );
        assert_eq!(
            limits.device_limit(9, false, false),
            Duration::from_secs(186)
        );
        // 칸마다 따로 더해지는지 봅니다: 1 + 1 + 2 + 0 + 2 × (2 + 1) + (7 + 1). 명령 하나의 제한(3)은 걸음 안에 들어 있어 더하지 않습니다.
        let each = Limits {
            connect: 1,
            start: 1,
            path: 2,
            spare: 0,
            program: 2,
            kill: 1,
            deploy: 7,
            deploy_command: 3,
            ..Limits::default()
        };
        assert_eq!(each.device_limit(2, true, false), Duration::from_secs(18));
        assert_eq!(each.device_limit(2, false, false), Duration::from_secs(10));
        // 셈이 넘치면 가장 큰 값입니다.
        let huge = Limits {
            deploy: u64::MAX,
            ..Limits::default()
        };
        assert_eq!(
            huge.device_limit(0, true, false),
            Duration::from_secs(u64::MAX)
        );
        // 물을 프로그램이 없어도 묻는 묶음으로 지은 스크립트는 120초를, 묻지 않는 묶음으로 지은 것은 78초를 받습니다. launch가 같은 세 칸으로 셉니다.
        let asked = build_script(
            NONCE,
            &DeviceAsks {
                programs: Vec::new(),
                deploy: true,
                uplog: false,
            },
            &limits,
        );
        assert_eq!(
            limits.device_limit(asked.sent, asked.deploy, asked.uplog),
            Duration::from_secs(120)
        );
        let plain = build_script(NONCE, &only_programs(&[]), &limits);
        assert_eq!(
            limits.device_limit(plain.sent, plain.deploy, plain.uplog),
            Duration::from_secs(78)
        );
    }

    // 올리기의 기록을 묻는 장비는 읽는 명령 5초와 KILL까지의 2초를 더 기다립니다. 묻지 않는 장비는 그대로입니다.
    #[test]
    fn device_limit_adds_7_seconds_when_the_log_is_asked() {
        let limits = Limits::default();
        assert_eq!(limits.device_limit(0, false, true), Duration::from_secs(85));
        assert_eq!(limits.device_limit(1, false, true), Duration::from_secs(97));
        assert_eq!(limits.device_limit(0, true, true), Duration::from_secs(127));
        assert_eq!(limits.device_limit(9, true, true), Duration::from_secs(235));
        assert_eq!(
            limits.device_limit(0, false, false),
            Duration::from_secs(78)
        );
        // 칸마다 따로 더해지는지 봅니다: 1 + 1 + 2 + 0 + 2 × (2 + 1) + (4 + 1). 떠 있는 것까지 물으면 (7 + 1)을 더합니다.
        let each = Limits {
            connect: 1,
            start: 1,
            path: 2,
            spare: 0,
            program: 2,
            kill: 1,
            deploy: 7,
            uplog: 4,
            ..Limits::default()
        };
        assert_eq!(each.device_limit(2, false, true), Duration::from_secs(15));
        assert_eq!(each.device_limit(2, true, true), Duration::from_secs(23));
        // 셈이 넘치면 가장 큰 값입니다.
        let huge = Limits {
            uplog: u64::MAX,
            ..Limits::default()
        };
        assert_eq!(
            huge.device_limit(0, false, true),
            Duration::from_secs(u64::MAX)
        );
        assert_eq!(huge.device_limit(0, false, false), Duration::from_secs(78));
        // 기록을 묻는 묶음으로 지은 스크립트는 85초를 받습니다. launch가 지은 글의 세 칸으로 셉니다.
        let asked = build_script(
            NONCE,
            &DeviceAsks {
                programs: Vec::new(),
                deploy: false,
                uplog: true,
            },
            &limits,
        );
        assert_eq!(
            (asked.sent, asked.deploy, asked.uplog),
            (0, false, true),
            "{}",
            asked.text
        );
        assert_eq!(
            limits.device_limit(asked.sent, asked.deploy, asked.uplog),
            Duration::from_secs(85)
        );
    }

    // 누가 system-ops를 띄웠든 같은 답이 나오게, 이 장비의 셸은 HOME, PATH와 (있을 때) USER, LOGNAME만 받습니다.
    #[test]
    fn this_device_shell_gets_only_home_user_logname_and_path() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let edge = Edge::new(home.clone());
        assert_eq!(edge.home, home);
        assert_eq!(edge.sh, "/bin/sh");
        assert_eq!(edge.ssh, "ssh");
        assert!(
            edge.user.is_none() && edge.user_shell.is_none() && edge.ssh_config.is_none(),
            "{edge:?}"
        );
        assert_eq!(
            edge.limits.device_limit(9, false, false),
            Duration::from_secs(186)
        );
        assert_eq!(edge.limits.after_end, 2);
        assert_eq!(edge.limits.answer, 1_048_576);

        let sh = fake(dir.path(), "sh", "/usr/bin/env > \"$0.env\"");
        let home_text = home.to_str().unwrap();
        for user in [Some("demo-user"), Some(""), None] {
            let mut edge = Edge::new(home.clone());
            edge.sh = sh.clone().into_os_string();
            edge.user = user.map(OsString::from);
            let mut cmd = this_device_command(&edge);
            assert_eq!(cmd.get_program(), sh.as_os_str());
            assert_eq!(command_args(&cmd), ["-s"]);
            let out = cmd.output().unwrap();
            assert!(out.status.success(), "{out:?}");
            let expected: Vec<(&str, &str)> = if user == Some("demo-user") {
                vec![
                    ("HOME", home_text),
                    ("LOGNAME", "demo-user"),
                    ("PATH", "/usr/bin:/bin:/usr/sbin:/sbin"),
                    ("USER", "demo-user"),
                ]
            } else {
                vec![
                    ("HOME", home_text),
                    ("PATH", "/usr/bin:/bin:/usr/sbin:/sbin"),
                ]
            };
            let expected: Vec<(String, String)> = expected
                .into_iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect();
            assert_eq!(env_dump(&sh), expected, "{user:?}");
        }
    }

    // SHELL은 사용자 셸 값이 있고 비지 않을 때만 줍니다. 없으면 스크립트가 계정 기록에서 셸을 찾습니다.
    #[test]
    fn this_device_gets_shell_only_from_the_user_shell_value() {
        let dir = tempfile::tempdir().unwrap();
        let sh = fake(dir.path(), "sh", "/usr/bin/env > \"$0.env\"");
        for (user_shell, expected) in [
            (None, None),
            (Some(""), None),
            (Some("/bin/dash"), Some("/bin/dash")),
        ] {
            let mut edge = Edge::new(dir.path().join("home"));
            edge.sh = sh.clone().into_os_string();
            edge.user_shell = user_shell.map(OsString::from);
            let out = this_device_command(&edge).output().unwrap();
            assert!(out.status.success(), "{out:?}");
            let shell = env_dump(&sh)
                .into_iter()
                .find(|(name, _)| name == "SHELL")
                .map(|(_, value)| value);
            assert_eq!(shell.as_deref(), expected, "{user_shell:?}");
        }
    }

    // 띄운 셸과 ssh는 저마다 제 프로세스 묶음의 우두머리입니다(터미널의 Ctrl-C가 닿지 않게). ps 없이 봅니다.
    // `kill -0 -$$`는 제 pid와 같은 번호의 묶음이 있을 때만 되고, 신호 0은 아무것도 보내지 않습니다.
    #[test]
    fn spawned_shells_get_their_own_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let body = "if kill -0 -$$ 2>/dev/null; then echo own > \"$0.group\"; else echo shared > \"$0.group\"; fi";
        let sh = fake(dir.path(), "sh", body);
        let ssh = fake(dir.path(), "ssh", body);
        let mut edge = Edge::new(dir.path().join("home"));
        edge.sh = sh.clone().into_os_string();
        edge.ssh = ssh.clone().into_os_string();
        let script = build_script(NONCE, &only_programs(&[]), &edge.limits);
        for target in [
            Target::ThisDevice,
            Target::Ssh {
                alias: "demo-mini".to_string(),
            },
        ] {
            let launched = launch(&target, &script, NONCE, &edge).unwrap();
            assert_eq!(
                (launched.code, launched.timed_out),
                (Some(0), false),
                "{target:?}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(beside(&sh, "group")).unwrap(),
            "own\n"
        );
        assert_eq!(
            std::fs::read_to_string(beside(&ssh, "group")).unwrap(),
            "own\n"
        );
        // 대조: 묶음을 따로 두지 않고 띄우면 shared입니다. 이 시험이 늘 own만 보는 것이 아님을 보입니다.
        let plain = fake(dir.path(), "plain", body);
        let status = Command::new(&plain).status().unwrap();
        assert!(status.success(), "{status:?}");
        assert_eq!(
            std::fs::read_to_string(beside(&plain, "group")).unwrap(),
            "shared\n"
        );
    }

    // launch는 Limits의 answer를 받는 양으로, 끝 표시와 after_end를 run_fed에 넘깁니다.
    // 끝 표시가 담지 않고 버리는 부분에 있어도 찾고, 그 뒤 after_end(1초)에 끝내므로 장비 제한(78초)에 걸린 것이 아닙니다.
    #[test]
    fn launch_hands_the_answer_size_and_the_end_marker_to_run_fed() {
        let dir = tempfile::tempdir().unwrap();
        let body = format!(
            "head -c 2000000 /dev/zero | tr '\\0' a\nprintf '\\nFQ1 {NONCE} end n=0\\n'\nexec sleep 120"
        );
        let mut edge = Edge::new(dir.path().join("home"));
        edge.sh = fake(dir.path(), "sh", &body).into_os_string();
        edge.limits = Limits {
            after_end: 1,
            answer: 4096,
            ..Limits::default()
        };
        let script = build_script(NONCE, &only_programs(&[]), &edge.limits);
        let launched = launch(&Target::ThisDevice, &script, NONCE, &edge).unwrap();
        assert!(
            !launched.timed_out,
            "끝 표시를 보고도 장비 제한까지 기다렸습니다: {:?}",
            launched.code
        );
        assert_eq!(
            (
                launched.stdout.len(),
                launched.stdout.iter().all(|&b| b == b'a')
            ),
            (4096, true)
        );
    }

    // 가짜가 받은 인자입니다. 한 번도 돌지 않았으면 None입니다.
    fn args_of(program: &Path) -> Option<Vec<String>> {
        let text = std::fs::read_to_string(beside(program, "args")).ok()?;
        Some(text.lines().map(str::to_string).collect())
    }

    // 읽을 프로그램 하나입니다. 두 칸을 받은 그대로 둡니다.
    fn ask(name: &str, command: &str) -> ProgramAsk {
        ProgramAsk {
            name: name.to_string(),
            command: command.to_string(),
        }
    }

    // 진짜 셸로 읽는 시험의 제한입니다. PATH 읽기와 프로그램이 2초라 장비 제한은 20 + 4n초입니다. 떠 있는 것도 물으면 42초가 더해집니다.
    // 시간에 기대는 곳입니다. 바쁜 기계에서는 셸이 PATH를 답하는 데 2초를 넘겨, 이 제한을 쓰는 시험이 PATH를 읽지 못한 것으로 흔들릴 수 있습니다.
    fn short_limits() -> Limits {
        Limits {
            path: 2,
            program: 2,
            ..Limits::default()
        }
    }

    // 스크립트를 돌리지 않는 가짜가 멈출 때 씁니다. 몇 줄을 보내든 장비 제한이 1초입니다. 떠 있는 것도 물으면 deploy의 40초가 더해집니다.
    fn hang_limits() -> Limits {
        Limits {
            connect: 1,
            start: 0,
            path: 0,
            spare: 0,
            program: 0,
            kill: 0,
            ..Limits::default()
        }
    }

    // root/home과 root/bin을 만들고, 홈의 .profile이 bin을 PATH 앞에 붙이게 합니다. (홈, bin)을 돌려줍니다.
    fn home_with_bin(root: &Path) -> (PathBuf, PathBuf) {
        let home = root.join("home");
        let bin = root.join("bin");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            home.join(".profile"),
            format!("PATH='{}':\"$PATH\"; export PATH\n", bin.display()),
        )
        .unwrap();
        (home, bin)
    }

    // 가짜 ssh가 표준 입력을 넘길 다른 장비의 셸입니다. 환경을 비우고 임시 홈을 주어 개발자의 홈과 셸 시작 파일을 쓰지 않습니다.
    fn remote_sh(home: &Path) -> String {
        format!(
            "env -i HOME='{}' USER=demo-user LOGNAME=demo-user SHELL=/bin/sh PATH=/usr/bin:/bin /bin/sh -s",
            home.display()
        )
    }

    // 이 장비를 shell로 읽는 Edge입니다. 띄우는 셸과 SHELL이 같습니다.
    fn local_edge(home: &Path, shell: &str) -> Edge {
        let mut edge = Edge::new(home.to_path_buf());
        edge.sh = OsString::from(shell);
        edge.user_shell = Some(OsString::from(shell));
        edge.user = Some(OsString::from("demo-user"));
        edge.limits = short_limits();
        edge
    }

    // 실제 경로의 글입니다. 임시 폴더는 링크 아래에 있을 수 있어, 스크립트가 찾은 실제 경로와 이것으로 견줍니다.
    fn canonical(path: &Path) -> String {
        std::fs::canonicalize(path)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string()
    }

    // 맞는 글 없이 255로 끝났고 stderr가 공백뿐이면 closed입니다(LogLevel=ERROR가 낮은 단계의 글을 감출 수 있습니다).
    // ssh의 다른 종료와 신호는 닿지 못함이 아니라 no-answer입니다.
    #[test]
    fn exit_255_with_empty_stderr_is_closed() {
        let dir = tempfile::tempdir().unwrap();
        let closed: [(&[u8], Option<i32>); 2] = [(b"", Some(255)), (b" \n\t\n", Some(255))];
        for (stderr, code) in closed {
            assert_eq!(
                ssh::unreachable_reason(stderr, false, code),
                DeviceReason::Closed,
                "{:?} {code:?}",
                String::from_utf8_lossy(stderr)
            );
        }
        let other: [(&[u8], Option<i32>); 3] = [
            (b"", Some(1)),
            (b"", None),
            (b"demo-mini: odd words\n", Some(255)),
        ];
        for (stderr, code) in other {
            assert_eq!(
                ssh::unreachable_reason(stderr, false, code),
                DeviceReason::Other,
                "{:?} {code:?}",
                String::from_utf8_lossy(stderr)
            );
        }
        for (name, body, expected) in [
            (
                "ssh-255",
                "exit 255",
                DeviceRead::Unreachable {
                    reason: DeviceReason::Closed,
                    detail: None,
                },
            ),
            (
                "ssh-1",
                "exit 1",
                DeviceRead::Unread {
                    reason: DeviceReason::NoAnswer,
                },
            ),
            (
                "ssh-term",
                "kill -TERM $$",
                DeviceRead::Unread {
                    reason: DeviceReason::NoAnswer,
                },
            ),
        ] {
            let mut edge = Edge::new(dir.path().join("home"));
            edge.ssh = fake(dir.path(), name, body).into_os_string();
            edge.limits = short_limits();
            let read = read_device(
                &Target::Ssh {
                    alias: "demo-mini".to_string(),
                },
                &only_programs(&[ask("demo-tool", "demo-tool")]),
                &edge,
            );
            assert_eq!(read, expected, "{name}: {body}");
        }
    }

    // 규칙에 어긋난 별칭은 ssh를 띄우지 않고 bad-name입니다. 별칭이 ssh의 옵션이나 다른 명령이 되지 않습니다.
    #[test]
    fn a_bad_alias_never_starts_ssh() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake(dir.path(), "ssh", "exit 0");
        let long = "a".repeat(256);
        for alias in [
            "",
            "-oProxyCommand=sh",
            "demo mini",
            "demo;reboot",
            "demo@@mini",
            "@demo-mini",
            long.as_str(),
        ] {
            let mut edge = Edge::new(dir.path().join("home"));
            edge.ssh = ssh.clone().into_os_string();
            edge.limits = short_limits();
            let read = read_device(
                &Target::Ssh {
                    alias: alias.to_string(),
                },
                &only_programs(&[ask("demo-tool", "demo-tool")]),
                &edge,
            );
            assert_eq!(
                read,
                DeviceRead::Unreachable {
                    reason: DeviceReason::BadName,
                    detail: None,
                },
                "{alias:?}"
            );
        }
        assert_eq!(args_of(&ssh), None, "가짜 ssh가 불렸습니다");
        // 맞는 별칭이면 띄웁니다. 불리면 인자를 적는 가짜라는 것을 보입니다.
        let mut edge = Edge::new(dir.path().join("home"));
        edge.ssh = ssh.clone().into_os_string();
        edge.limits = short_limits();
        let read = read_device(
            &Target::Ssh {
                alias: "demo-mini".to_string(),
            },
            &only_programs(&[ask("demo-tool", "demo-tool")]),
            &edge,
        );
        // 가짜는 아무것도 찍지 않고 0으로 끝나 답이 없습니다.
        assert_eq!(
            read,
            DeviceRead::Unread {
                reason: DeviceReason::NoAnswer,
            }
        );
        let args = args_of(&ssh).expect("가짜 ssh가 불려야 합니다");
        assert_eq!(args[args.len() - 4..], ["--", "demo-mini", "/bin/sh", "-s"]);
    }

    // ssh를 띄우지 못하면(없음, 실행 권한 없음, PATH에 없는 이름) no-ssh로 닿지 못합니다.
    #[test]
    fn a_missing_ssh_is_no_ssh() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("ssh-plain");
        std::fs::write(&plain, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        for ssh in [
            dir.path().join("no-such-ssh").into_os_string(),
            plain.into_os_string(),
            OsString::from("system-ops-no-such-ssh"),
        ] {
            let mut edge = Edge::new(dir.path().join("home"));
            edge.ssh = ssh;
            let read = read_device(
                &Target::Ssh {
                    alias: "demo-mini".to_string(),
                },
                &only_programs(&[ask("demo-tool", "demo-tool")]),
                &edge,
            );
            assert_eq!(
                read,
                DeviceRead::Unreachable {
                    reason: DeviceReason::NoSsh,
                    detail: None,
                },
                "{:?}",
                edge.ssh
            );
        }
    }

    // 멈춘 ssh는 장비 제한에 끝나고, 맞는 글이 없으면 timeout으로 닿지 못합니다. 찍은 글이 있으면 그 마지막 줄이 붙습니다.
    #[test]
    fn a_hung_ssh_ends_at_the_device_limit_as_timeout() {
        let dir = tempfile::tempdir().unwrap();
        for (name, body, detail) in [
            ("ssh-quiet", "exec sleep 60", None),
            (
                "ssh-said",
                "echo 'demo-mini is slow today' >&2\nexec sleep 60",
                Some("demo-mini is slow today".to_string()),
            ),
        ] {
            let mut edge = Edge::new(dir.path().join("home"));
            edge.ssh = fake(dir.path(), name, body).into_os_string();
            edge.limits = hang_limits();
            let read = read_device(
                &Target::Ssh {
                    alias: "demo-mini".to_string(),
                },
                &only_programs(&[ask("demo-tool", "demo-tool")]),
                &edge,
            );
            assert_eq!(
                read,
                DeviceRead::Unreachable {
                    reason: DeviceReason::Timeout,
                    detail,
                },
                "{name}: {body}"
            );
        }
    }

    // 올리기의 기록을 물으면 장비 제한에 기록을 읽는 걸음의 제한이 더해집니다. 멈춘 ssh는 그 더한 때까지 기다린 뒤에 끝납니다.
    // 장비 제한 1초에 기록 1초를 더한 2초보다 일찍 돌아오지 않는지만 봅니다(느린 기계에서도 깨지지 않는 아래쪽 값).
    #[test]
    fn a_hung_ssh_waits_for_the_log_step_too_when_the_log_is_asked() {
        let dir = tempfile::tempdir().unwrap();
        let mut edge = Edge::new(dir.path().join("home"));
        edge.ssh = fake(dir.path(), "ssh-quiet", "exec sleep 60").into_os_string();
        edge.limits = Limits {
            uplog: 1,
            ..hang_limits()
        };
        let asks = DeviceAsks {
            uplog: true,
            ..only_programs(&[ask("demo-tool", "demo-tool")])
        };
        let started = std::time::Instant::now();
        let read = read_device(
            &Target::Ssh {
                alias: "demo-mini".to_string(),
            },
            &asks,
            &edge,
        );
        let took = started.elapsed();
        assert_eq!(
            read,
            DeviceRead::Unreachable {
                reason: DeviceReason::Timeout,
                detail: None,
            }
        );
        assert!(took >= Duration::from_secs(2), "{took:?}");
    }

    // 답이 중간에 끊기면 온 줄은 읽고 오지 않은 줄은 cut입니다.
    // 답의 줄 차례는 빈 줄, hello, path, item…이고 가짜 프로그램이 PATH의 한 폴더에만 있어 oth는 없습니다.
    // head -n 3은 빈 줄과 hello, path만 남겨 no-answer가 되므로, 온 줄을 읽는 것은 head -n 4(넷째 줄이 첫 item)로 봅니다.
    #[test]
    fn a_cut_answer_reads_the_rows_that_came() {
        let dir = tempfile::tempdir().unwrap();
        let (remote_home, remote_bin) = home_with_bin(&dir.path().join("remote"));
        write_exe(&remote_bin.join("demo-one"), "echo 'demo-one 1.0.0'");
        write_exe(&remote_bin.join("demo-two"), "echo 'demo-two 2.0.0'");
        let asks = [ask("demo-one", "demo-one"), ask("demo-two", "demo-two")];
        let target = Target::Ssh {
            alias: "demo-mini".to_string(),
        };

        let mut edge = Edge::new(dir.path().join("home"));
        let body = format!("{} | head -n 4\nexit 255", remote_sh(&remote_home));
        edge.ssh = fake(dir.path(), "ssh-four", &body).into_os_string();
        edge.limits = short_limits();
        let read = read_device(&target, &only_programs(&asks), &edge);
        let DeviceRead::Read(answer) = &read else {
            panic!("ssh-four: {read:?}")
        };
        assert!(
            matches!(&answer.programs[0].outcome, ProgramOutcome::Version { version, .. } if version == "1.0.0"),
            "ssh-four: {:?}",
            answer.programs[0]
        );
        assert_eq!(
            answer.programs[1].outcome,
            ProgramOutcome::Unread {
                problem: ProgramProblem::Cut,
                exit_code: None,
                place: None,
            },
            "ssh-four"
        );

        let mut edge = Edge::new(dir.path().join("home"));
        let body = format!("{} | head -n 3\nexit 255", remote_sh(&remote_home));
        edge.ssh = fake(dir.path(), "ssh-three", &body).into_os_string();
        edge.limits = short_limits();
        let read = read_device(&target, &only_programs(&asks), &edge);
        assert_eq!(
            read,
            DeviceRead::Unread {
                reason: DeviceReason::NoAnswer,
            },
            "ssh-three"
        );
    }

    // hello ok=0(스크립트가 쓸 도구가 없음)이면 no-tools이고 이 장비와 ssh가 같습니다.
    // nonce가 매번 달라 미리 만든 답은 쓸 수 없어, 가짜가 받은 스크립트에서 nonce를 읽어 그 한 줄만 찍습니다.
    #[test]
    fn hello_ok_0_is_no_tools() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"n=$(sed -n 's/^.*FQ_N=\([0-9a-f][0-9a-f]*\).*$/\1/p')
printf 'FQ1 %s hello v=1 ok=0\n' "$n""#;
        let ssh = fake(dir.path(), "ssh", body);
        let sh = fake(dir.path(), "sh", body);
        for target in [
            Target::Ssh {
                alias: "demo-mini".to_string(),
            },
            Target::ThisDevice,
        ] {
            let mut edge = Edge::new(dir.path().join("home"));
            edge.ssh = ssh.clone().into_os_string();
            edge.sh = sh.clone().into_os_string();
            edge.limits = short_limits();
            let read = read_device(
                &target,
                &only_programs(&[ask("demo-tool", "demo-tool")]),
                &edge,
            );
            assert_eq!(
                read,
                DeviceRead::Unread {
                    reason: DeviceReason::NoTools,
                },
                "{target:?}"
            );
        }
    }

    // 비밀번호·암호 걸린 키·2단계 인증을 물을 계정은 묻지 않고(BatchMode=yes, SSH_ASKPASS_REQUIRE=never) 곧바로 auth로 닿지 못합니다.
    #[test]
    fn a_password_prompt_account_is_auth_without_asking() {
        let dir = tempfile::tempdir().unwrap();
        let mut edge = Edge::new(dir.path().join("home"));
        let ssh = fake(
            dir.path(),
            "ssh",
            "printf '%s\\n' \"${SSH_ASKPASS_REQUIRE-unset}\" > \"$0.askpass\"\necho 'Permission denied (publickey,password).' >&2\nexit 255",
        );
        edge.ssh = ssh.clone().into_os_string();
        edge.limits = short_limits();
        let read = read_device(
            &Target::Ssh {
                alias: "demo-mini".to_string(),
            },
            &only_programs(&[ask("demo-tool", "demo-tool")]),
            &edge,
        );
        assert_eq!(
            read,
            DeviceRead::Unreachable {
                reason: DeviceReason::Auth,
                detail: Some("Permission denied (publickey,password).".to_string())
            }
        );
        let args = args_of(&ssh).expect("가짜 ssh가 불려야 합니다");
        assert!(
            args.windows(2).any(|pair| pair == ["-o", "BatchMode=yes"]),
            "{args:?}"
        );
        assert_eq!(
            std::fs::read_to_string(beside(&ssh, "askpass")).unwrap(),
            "never\n"
        );
    }

    // 이 장비는 hello가 없으면 늘 no-answer입니다. 255로 끝나거나 ssh 같은 글을 찍어도, 장비 제한에 걸려도 닿지 못함이 되지 않습니다.
    #[test]
    fn this_device_without_hello_is_no_answer() {
        let dir = tempfile::tempdir().unwrap();
        for (name, body, limits) in [
            (
                "sh-noisy",
                "echo 'demo noise'\necho 'Connection refused' >&2\nexit 255",
                short_limits(),
            ),
            ("sh-hung", "exec sleep 60", hang_limits()),
        ] {
            let mut edge = Edge::new(dir.path().join("home"));
            edge.sh = fake(dir.path(), name, body).into_os_string();
            edge.limits = limits;
            let read = read_device(
                &Target::ThisDevice,
                &only_programs(&[ask("demo-tool", "demo-tool")]),
                &edge,
            );
            assert_eq!(
                read,
                DeviceRead::Unread {
                    reason: DeviceReason::NoAnswer,
                },
                "{name}: {body}"
            );
        }
    }

    // 이 장비의 셸을 띄우지 못하면(없음, 실행 권한 없음) no-shell로 읽지 못합니다.
    #[test]
    fn a_missing_sh_is_no_shell() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("sh-plain");
        std::fs::write(&plain, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        for sh in [dir.path().join("no-such-sh"), plain] {
            let mut edge = Edge::new(dir.path().join("home"));
            edge.sh = sh.into_os_string();
            let read = read_device(
                &Target::ThisDevice,
                &only_programs(&[ask("demo-tool", "demo-tool")]),
                &edge,
            );
            assert_eq!(
                read,
                DeviceRead::Unread {
                    reason: DeviceReason::NoShell,
                },
                "{:?}",
                edge.sh
            );
        }
    }

    // 이 장비를 진짜 셸로 읽어 버전, 없음, 읽지 못함의 줄을 저마다 맞게 냅니다. 스크립트를 돌리는 셸과 SHELL이 같습니다.
    // 버전을 stderr에만 찍는 프로그램, 실행 권한이 없는 파일, 없는 파일은 경로로 적습니다.
    #[test]
    fn this_device_reads_versions_absent_and_unread_rows_under_sh_and_dash() {
        assert!(Path::new("/bin/sh").exists(), "/bin/sh가 있어야 합니다");
        for shell in ["/bin/sh", "/bin/dash"] {
            if !Path::new(shell).exists() {
                eprintln!("{shell}가 없어 이 셸은 건너뜁니다");
                continue;
            }
            let dir = tempfile::tempdir().unwrap();
            let (home, bin) = home_with_bin(dir.path());
            let side = dir.path().join("side");
            std::fs::create_dir_all(&side).unwrap();
            write_exe(&bin.join("demo-named"), "echo 'demo-named 1.2.3'");
            write_exe(&side.join("demo-stderr"), "echo 'demo-stderr 4.5.6' >&2");
            write_exe(&bin.join("demo-fail"), "echo 'demo-fail 7.8.9'\nexit 3");
            std::fs::write(
                side.join("demo-flat"),
                "#!/bin/sh\necho 'demo-flat 1.0.0'\n",
            )
            .unwrap();
            std::fs::set_permissions(
                side.join("demo-flat"),
                std::fs::Permissions::from_mode(0o644),
            )
            .unwrap();
            let locked = dir.path().join("locked");
            std::fs::create_dir_all(&locked).unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            // 권한을 넘어 들어가는 계정(root)에서는 no-access가 생기지 않습니다.
            let enters = std::fs::read_dir(&locked).is_ok();
            let asks = [
                ask("demo-named", "demo-named"),
                ask("demo-stderr", side.join("demo-stderr").to_str().unwrap()),
                ask("demo-gone", "demo-gone"),
                ask("demo-fail", "demo-fail"),
                ask("demo-flat", side.join("demo-flat").to_str().unwrap()),
                ask("demo-bad", "demo bad"),
                ask("demo-missing", side.join("demo-missing").to_str().unwrap()),
                ask("demo-locked", locked.join("demo-locked").to_str().unwrap()),
            ];
            let read = read_device(
                &Target::ThisDevice,
                &only_programs(&asks),
                &local_edge(&home, shell),
            );
            // 단언이 지더라도 임시 폴더를 지울 수 있게 먼저 돌려놓습니다.
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            let DeviceRead::Read(answer) = &read else {
                panic!("{shell}: {read:?}")
            };
            assert_eq!(answer.shell_path, ShellPath::Ok, "{shell}");
            assert_eq!(answer.home, home.to_str().unwrap(), "{shell}");
            assert_eq!(answer.real_home, canonical(&home), "{shell}");
            let names: Vec<&str> = answer
                .programs
                .iter()
                .map(|row| row.name.as_str())
                .collect();
            assert_eq!(
                names,
                [
                    "demo-named",
                    "demo-stderr",
                    "demo-gone",
                    "demo-fail",
                    "demo-flat",
                    "demo-bad",
                    "demo-missing",
                    "demo-locked"
                ],
                "{shell}"
            );
            let rows: Vec<&ProgramOutcome> =
                answer.programs.iter().map(|row| &row.outcome).collect();
            let named = bin.join("demo-named");
            assert!(
                matches!(rows[0], ProgramOutcome::Version { version, place }
                    if version == "1.2.3"
                        && place.file == named.to_str().unwrap()
                        && place.real.as_deref() == Some(canonical(&named).as_str())),
                "{shell}: {:?}",
                rows[0]
            );
            assert!(
                matches!(rows[1], ProgramOutcome::Version { version, .. } if version == "4.5.6"),
                "{shell}: {:?}",
                rows[1]
            );
            assert!(
                matches!(rows[2], ProgramOutcome::Absent),
                "{shell}: {:?}",
                rows[2]
            );
            assert!(
                matches!(
                    rows[3],
                    ProgramOutcome::Unread {
                        problem: ProgramProblem::Failed,
                        exit_code: Some(3),
                        place: Some(_)
                    }
                ),
                "{shell}: {:?}",
                rows[3]
            );
            assert!(
                matches!(
                    rows[4],
                    ProgramOutcome::Unread {
                        problem: ProgramProblem::NotExecutable,
                        exit_code: None,
                        place: Some(_)
                    }
                ),
                "{shell}: {:?}",
                rows[4]
            );
            assert!(
                matches!(
                    rows[5],
                    ProgramOutcome::Unread {
                        problem: ProgramProblem::BadCommand,
                        exit_code: None,
                        place: None
                    }
                ),
                "{shell}: {:?}",
                rows[5]
            );
            assert!(
                matches!(rows[6], ProgramOutcome::Absent),
                "{shell}: {:?}",
                rows[6]
            );
            if enters {
                eprintln!("{shell}: 권한을 넘어 들어가는 계정이라 no-access는 보지 않습니다");
            } else {
                assert!(
                    matches!(
                        rows[7],
                        ProgramOutcome::Unread {
                            problem: ProgramProblem::NoAccess,
                            exit_code: None,
                            place: None
                        }
                    ),
                    "{shell}: {:?}",
                    rows[7]
                );
            }
            // 보낸 줄이 하나도 없어도(모두 bad-command) 띄우고 end n=0을 받으면 읽음입니다.
            let read = read_device(
                &Target::ThisDevice,
                &only_programs(&[ask("demo-bad", "demo bad")]),
                &local_edge(&home, shell),
            );
            let DeviceRead::Read(answer) = &read else {
                panic!("{shell}: {read:?}")
            };
            assert!(
                matches!(
                    answer.programs[0].outcome,
                    ProgramOutcome::Unread {
                        problem: ProgramProblem::BadCommand,
                        ..
                    }
                ),
                "{shell}: {read:?}"
            );
        }
    }

    // 멈추는 프로그램과 TERM을 무시하는 프로그램은 저마다 제한(2초)과 KILL 유예(2초) 뒤에 timeout입니다.
    #[test]
    fn a_hung_or_term_ignoring_program_reads_timeout() {
        assert!(Path::new("/bin/sh").exists(), "/bin/sh가 있어야 합니다");
        for shell in ["/bin/sh", "/bin/dash"] {
            if !Path::new(shell).exists() {
                eprintln!("{shell}가 없어 이 셸은 건너뜁니다");
                continue;
            }
            let dir = tempfile::tempdir().unwrap();
            let (home, bin) = home_with_bin(dir.path());
            write_exe(&bin.join("demo-hang"), "exec sleep 60");
            write_exe(
                &bin.join("demo-stubborn"),
                "trap '' TERM\nwhile :; do sleep 1; done",
            );
            let asks = [
                ask("demo-hang", "demo-hang"),
                ask("demo-stubborn", "demo-stubborn"),
            ];
            let read = read_device(
                &Target::ThisDevice,
                &only_programs(&asks),
                &local_edge(&home, shell),
            );
            let DeviceRead::Read(answer) = &read else {
                panic!("{shell}: {read:?}")
            };
            for row in &answer.programs {
                assert!(
                    matches!(
                        &row.outcome,
                        ProgramOutcome::Unread {
                            problem: ProgramProblem::Timeout,
                            exit_code: None,
                            place: Some(_)
                        }
                    ),
                    "{shell}: {row:?}"
                );
            }
        }
    }

    // 5MB를 찍는 프로그램도 앞에 찍은 버전을 읽습니다. 스크립트가 stdout 4096·stderr 1024바이트만 받고, 다 찬 stdout은 종료 코드를 보지 않고 읽습니다.
    #[test]
    fn a_program_printing_five_megabytes_still_gives_its_version() {
        assert!(Path::new("/bin/sh").exists(), "/bin/sh가 있어야 합니다");
        for shell in ["/bin/sh", "/bin/dash"] {
            if !Path::new(shell).exists() {
                eprintln!("{shell}가 없어 이 셸은 건너뜁니다");
                continue;
            }
            let dir = tempfile::tempdir().unwrap();
            let (home, bin) = home_with_bin(dir.path());
            write_exe(
                &bin.join("demo-flood"),
                "echo 'demo-flood 2.0.0'\nhead -c 5000000 /dev/zero | tr '\\0' b >&2\nhead -c 5000000 /dev/zero | tr '\\0' a",
            );
            let read = read_device(
                &Target::ThisDevice,
                &only_programs(&[ask("demo-flood", "demo-flood")]),
                &local_edge(&home, shell),
            );
            let DeviceRead::Read(answer) = &read else {
                panic!("{shell}: {read:?}")
            };
            let ProgramOutcome::Version { version, .. } = &answer.programs[0].outcome else {
                panic!("{shell}: {read:?}")
            };
            assert_eq!(version, "2.0.0", "{shell}");
        }
    }

    // 경로에 공백·한글·작은따옴표가 든 프로그램도 적힌 그대로 읽습니다. 절대 경로와 ~/ 경로를 함께 봅니다.
    #[test]
    fn paths_with_spaces_korean_and_quotes_are_read_as_written() {
        assert!(Path::new("/bin/sh").exists(), "/bin/sh가 있어야 합니다");
        for shell in ["/bin/sh", "/bin/dash"] {
            if !Path::new(shell).exists() {
                eprintln!("{shell}가 없어 이 셸은 건너뜁니다");
                continue;
            }
            let dir = tempfile::tempdir().unwrap();
            let (home, _bin) = home_with_bin(dir.path());
            let odd = dir
                .path()
                .join("my tools")
                .join("데모's bin")
                .join("demo-odd");
            let tilde = home.join("도구 모음").join("it's").join("demo-tilde");
            for (file, body) in [
                (&odd, "echo 'demo-odd 3.1.4'"),
                (&tilde, "echo 'demo-tilde 2.7.1'"),
            ] {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                write_exe(file, body);
            }
            let asks = [
                ask("demo-odd", odd.to_str().unwrap()),
                ask("demo-tilde", "~/도구 모음/it's/demo-tilde"),
            ];
            let read = read_device(
                &Target::ThisDevice,
                &only_programs(&asks),
                &local_edge(&home, shell),
            );
            let DeviceRead::Read(answer) = &read else {
                panic!("{shell}: {read:?}")
            };
            for (row, file, expected) in [(0, &odd, "3.1.4"), (1, &tilde, "2.7.1")] {
                assert!(
                    matches!(&answer.programs[row].outcome, ProgramOutcome::Version { version, place }
                        if version == expected
                            && place.file == file.to_str().unwrap()
                            && place.real.as_deref() == Some(canonical(file).as_str())),
                    "{shell}: {:?}",
                    answer.programs[row]
                );
            }
        }
    }

    // read_device는 함께 쓰는 상태가 없어 여러 스레드에서 함께 불러도 됩니다. 이 장비 둘과 가짜 ssh 둘을 한꺼번에 읽습니다.
    #[test]
    fn read_device_can_be_called_from_many_threads_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut jobs: Vec<(Target, Edge)> = Vec::new();
        for i in 0..4 {
            let root = dir.path().join(format!("job{i}"));
            let (home, bin) = home_with_bin(&root);
            write_exe(&bin.join("demo-par"), &format!("echo 'demo-par 1.0.{i}'"));
            if i < 2 {
                jobs.push((Target::ThisDevice, local_edge(&home, "/bin/sh")));
            } else {
                let mut edge = Edge::new(root.join("local-home"));
                edge.ssh =
                    fake(&root, "ssh", &format!("exec {}", remote_sh(&home))).into_os_string();
                edge.limits = short_limits();
                jobs.push((
                    Target::Ssh {
                        alias: "demo-mini".to_string(),
                    },
                    edge,
                ));
            }
        }
        let asks = only_programs(&[ask("demo-par", "demo-par")]);
        let asks = &asks;
        let reads: Vec<DeviceRead> = std::thread::scope(|s| {
            let handles: Vec<_> = jobs
                .iter()
                .map(|(target, edge)| s.spawn(move || read_device(target, asks, edge)))
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect()
        });
        for (i, read) in reads.iter().enumerate() {
            let DeviceRead::Read(answer) = read else {
                panic!("{i}: {read:?}")
            };
            let ProgramOutcome::Version { version, .. } = &answer.programs[0].outcome else {
                panic!("{i}: {read:?}")
            };
            assert_eq!(version, &format!("1.0.{i}"));
        }
    }

    // 걸음의 끝 기록(dend)은 답의 끝 표시에 맞지 않습니다. 끝 표시는 end 줄에만 맞습니다.
    #[test]
    fn the_step_end_record_is_not_the_end_marker() {
        let marker = end_marker(NONCE);
        let holds = |text: &str| {
            text.as_bytes()
                .windows(marker.len())
                .any(|window| window == marker.as_slice())
        };
        let words = [
            "ok", "nopath", "nodocker", "noperm", "nodaemon", "fail", "timeout", "toomany",
        ];
        for word in words {
            let dend = format!("\nFQ1 {NONCE} dend st={word} c=0 r=0\n");
            assert!(!holds(&dend), "{word}");
        }
        assert!(holds(&format!("\nFQ1 {NONCE} end n=0\n")));
    }

    // 떠 있는 것을 물은 장비는 읽은 답에 그 답을 함께 돌려줍니다. 묻지 않은 묶음이면 None입니다.
    #[test]
    fn read_device_hands_back_the_deploy_answer() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"n=$(sed -n 's/^.*FQ_N=\([0-9a-f][0-9a-f]*\).*$/\1/p')
printf 'FQ1 %s hello v=1 ok=1 lim=sh\n' "$n"
printf 'FQ1 %s dend st=nodocker c=0 r=0\n' "$n"
printf 'FQ1 %s end n=0\n' "$n""#;
        let ssh = fake(dir.path(), "ssh", body);
        let sh = fake(dir.path(), "sh", body);
        let asked = DeviceAsks {
            programs: vec![],
            deploy: true,
            uplog: false,
        };
        for target in [
            Target::Ssh {
                alias: "demo-mini".to_string(),
            },
            Target::ThisDevice,
        ] {
            let mut edge = Edge::new(dir.path().join("home"));
            edge.ssh = ssh.clone().into_os_string();
            edge.sh = sh.clone().into_os_string();
            edge.limits = short_limits();
            let DeviceRead::Read(found) = read_device(&target, &asked, &edge) else {
                panic!("물은 묶음이 읽음이 아님: {target:?}");
            };
            assert_eq!(
                found.deploy,
                Some(deploy::DeployRead {
                    state: crate::report::DeployState::NoDocker,
                    containers: vec![],
                    repos: vec![],
                }),
                "{target:?}"
            );
            let DeviceRead::Read(plain) = read_device(&target, &only_programs(&[]), &edge) else {
                panic!("묻지 않은 묶음이 읽음이 아님: {target:?}");
            };
            assert_eq!(plain.deploy, None, "{target:?}");
        }
    }

    #[test]
    fn read_device_raw_hands_back_the_streams_and_the_real_path_as_answered() {
        for shell in ["/bin/sh", "/bin/dash"]
            .into_iter()
            .filter(|shell| Path::new(shell).exists())
        {
            let dir = tempfile::tempdir().unwrap();
            let (home, bin) = home_with_bin(dir.path());
            write_exe(
                &bin.join("demo-real"),
                "printf 'demo 1.2.3\\n'; printf 'warn\\n' >&2",
            );
            std::os::unix::fs::symlink(bin.join("demo-real"), bin.join("demo-tool")).unwrap();
            write_exe(&bin.join("demo-quiet"), "exit 3");
            write_exe(&bin.join("demo-rc"), "printf 'demo 1.2.3-rc\\n' >&2");
            let asks = only_programs(&[
                ask("demo-tool", "demo-tool"),
                ask("demo-none", "demo-none"),
                ask("demo-quiet", "demo-quiet"),
                ask("demo-rc", "demo-rc"),
            ]);
            let mut edge = local_edge(&home, shell);
            let (read, raw) = read_device_raw(&Target::ThisDevice, &asks, &edge);
            assert_eq!(
                read,
                read_device(&Target::ThisDevice, &asks, &edge),
                "{shell}"
            );
            // 두 흐름은 따로, 실제 경로는 장비가 답한 바이트 그대로다. 없는 프로그램은 None이고, 돌았으면 버전을 읽지 못한 줄도 날것은 있다.
            // 꼬리는 버전을 뽑은 글에서 가린다: 표준 오류에만 찍은 버전의 꼬리도 붙은 것이다.
            let want = |name: &str, stdout: &[u8], stderr: &[u8], tail: bool| {
                Some(RawRow {
                    real: canonical(&bin.join(name)).into_bytes(),
                    stdout: stdout.to_vec(),
                    stderr: stderr.to_vec(),
                    tail,
                })
            };
            assert_eq!(
                raw,
                [
                    want("demo-real", b"demo 1.2.3\n", b"warn\n", false),
                    None,
                    want("demo-quiet", b"", b"", false),
                    want("demo-rc", b"", b"demo 1.2.3-rc\n", true)
                ],
                "{shell}"
            );
            // 닿지 못한 장비는 줄마다 None이다.
            edge.ssh = fake(dir.path(), "ssh", "exit 255").into_os_string();
            let (read, raw) = read_device_raw(
                &Target::Ssh {
                    alias: "demo-mini".to_string(),
                },
                &asks,
                &edge,
            );
            assert!(
                matches!(read, DeviceRead::Unreachable { .. }) && raw == [None, None, None, None],
                "{shell}: {read:?}"
            );
        }
    }
}
