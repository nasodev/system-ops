// 장비를 읽은 결과와 서버에 떠 있는 것을 보고서와 화면에 적는 낱말입니다. JSON에서는 "no-host"처럼 씁니다.
// 아무것도 가져오지 않는 잎 모듈이라, 읽기(src/reach)가 가져다 써도 모듈 사이에 고리가 생기지 않습니다.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

// 장비 하나를 읽으려 해 본 끝입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum DeviceState {
    // 읽었습니다.
    Read,
    // 닿지 못했습니다.
    Unreachable,
    // 닿았지만 읽지 못했습니다.
    Unread,
}

// 닿지 못한 까닭(앞의 열)과 닿았지만 읽지 못한 까닭(뒤의 셋)입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum DeviceReason {
    // 시간 안에 닿지 못했습니다. (장비 제한에 걸린 것도 포함합니다)
    Timeout,
    // 호스트 이름을 풀지 못했습니다.
    NoHost,
    // 연결을 거절당했습니다.
    Refused,
    // 장비까지 가는 길이 없습니다.
    NoRoute,
    // 호스트 키를 확인하지 못했습니다.
    HostKey,
    // 인증하지 못했습니다.
    Auth,
    // 연결이 닫혔습니다.
    Closed,
    // `ssh`를 띄우지 못했습니다.
    NoSsh,
    // ssh 별칭이 규칙에 어긋납니다.
    BadName,
    // 그 밖의 까닭입니다.
    Other,
    // 답이 없습니다. (`hello`가 없거나, 물었는데 `item`이 하나도 없습니다)
    NoAnswer,
    // 점검에 필요한 기본 명령(od, tr, head)이 돌지 않습니다. (`hello ok=0`)
    NoTools,
    // 이 장비의 `/bin/sh`를 띄우지 못했습니다.
    NoShell,
}

impl DeviceReason {
    // 경고와 명령의 장비 줄이 <까닭> 자리에 쓰는 한 문장입니다. 마침표까지 들어 있습니다.
    pub fn sentence(self) -> &'static str {
        match self {
            DeviceReason::Timeout => "시간 안에 답이 없었습니다.",
            DeviceReason::NoHost => "ssh 별칭으로 장비를 찾지 못했습니다.",
            DeviceReason::Refused => "장비가 연결을 받지 않았습니다.",
            DeviceReason::NoRoute => {
                "장비까지 가는 길이 없습니다. (꺼져 있거나 다른 네트워크에 있을 수 있습니다)"
            }
            DeviceReason::HostKey => "ssh가 그 장비의 호스트 키를 확인하지 못했습니다.",
            DeviceReason::Auth => "ssh 인증에 실패했습니다.",
            DeviceReason::Closed => "연결이 중간에 끊겼습니다.",
            DeviceReason::NoSsh => "system-ops를 켠 장비에 ssh 명령이 없습니다.",
            DeviceReason::BadName => "ssh 별칭에 쓸 수 없는 글자가 있습니다.",
            DeviceReason::Other => "ssh가 실패했습니다.",
            DeviceReason::NoAnswer => "장비에 닿았지만 점검 답을 끝까지 받지 못했습니다.",
            DeviceReason::NoTools => "그 장비에 점검에 필요한 기본 명령(od, tr, head)이 없습니다.",
            DeviceReason::NoShell => "/bin/sh를 실행하지 못했습니다.",
        }
    }
}

// 프로그램 줄을 읽지 못한 까닭입니다. (`unread` 줄에만 있습니다)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum ProgramProblem {
    // 명령이 규칙에 어긋나 보내지 않았습니다.
    BadCommand,
    // 셸의 PATH를 읽지 못해 이름을 찾지 않았습니다.
    NoPath,
    // 들여다볼 수 없는 곳입니다.
    NoAccess,
    // 실행할 수 없는 파일입니다.
    NotExecutable,
    // 제한 시간을 넘겼습니다. (코드 124)
    Timeout,
    // 띄우지 못했습니다. (코드 126·127. stdout이 다 찬 줄은 여기 오지 않습니다)
    NotStarted,
    // 0·124·126·127이 아닌 코드로 끝났습니다. 출력이 가득 차 끝 상태를 보지 않은 줄(stdout이 다 찼거나, stderr가 다 차고 141)은 여기 오지 않습니다.
    Failed,
    // 버전을 찾지 못했습니다. 0으로 끝났거나, 출력이 가득 차 끝 상태를 보지 않은 줄입니다.
    NoVersion,
    // 답이 끊겼습니다.
    Cut,
}

// 셸의 PATH를 읽었는지입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum ShellPath {
    // 읽었습니다.
    Ok,
    // 읽지 못했습니다.
    Failed,
    // sh 꼴이 아닌 셸(fish 등)이라 읽지 않았습니다.
    Unsupported,
}

// 설치 방법입니다. 실제 경로로 정합니다(위부터 먼저 맞는 것).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum InstallKind {
    // Homebrew입니다. (detail: 포뮬러)
    BrewFormula,
    // Homebrew cask입니다. (detail: cask)
    BrewCask,
    // Claude 예전 설치(npm)입니다.
    ClaudeNpmLocal,
    // Claude 설치 프로그램입니다. (detail: 버전)
    ClaudeNative,
    // Codex 설치 프로그램입니다. (detail: 버전)
    CodexStandalone,
    // npm 전역입니다. (detail: 패키지)
    NpmGlobal,
    // nvm입니다. (detail: 버전)
    Nvm,
    // pyenv입니다. (detail: 버전, shims는 없음)
    Pyenv,
    // rustup입니다.
    Rustup,
    // cargo install입니다.
    Cargo,
    // 앱입니다. (detail: 앱 이름)
    App,
    // snap입니다.
    Snap,
    // macOS에 들어 있습니다.
    System,
    // 시스템 패키지(apt 등)입니다.
    Package,
    // 직접 둔 파일입니다.
    PlainFile,
    // 알 수 없습니다. (실제 경로를 모름)
    Unknown,
}

// 값이 없는 칸은 빼지 않고 null로 씁니다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Install {
    // 설치 방법입니다.
    pub kind: InstallKind,
    // 포뮬러·cask·버전·패키지·앱 이름입니다. 없으면 null입니다.
    pub detail: Option<String>,
}

// PATH의 뒤 폴더에 있는 같은 이름의 파일입니다(실행하지 않습니다). 값이 없는 칸은 null로 씁니다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OtherCopy {
    // 그 사본의 파일입니다. (홈은 `~`)
    pub file: String,
    // 실제 파일입니다. `file`과 같거나 모르면 null입니다.
    pub real: Option<String>,
    // 그 사본의 설치 방법입니다.
    pub install: Install,
}

// 아래는 서버에 떠 있는 것(장비 구역의 deploy)의 낱말입니다. 타입마다 맨 끝 변형이 이 실행 파일이 모르는 글을 받아 줍니다.
// 더 새 실행 파일이 낱말을 더해 쓴 보고서도 통째로 버리지 않고 읽으려는 것입니다.

// 받아 주는 변형이 있는 낱말 타입의 읽는 쪽을 만듭니다. 목록에 적은 글이면 그 변형으로, 그 밖의 글이면 받아 주는 변형으로 읽고,
// 글이 아닌 값(수, null, 목록, 객체)은 읽지 않습니다. 목록에는 받아 주는 변형까지 모든 변형을 적습니다.
// derive가 만드는 읽는 쪽과 serde의 other 속성은 쓰지 않습니다. 타입 파일을 만드는 도구(ts-rs)가 그 속성을 풀지 못한다는 경고 글을 찍습니다.
macro_rules! read_with_catch_all {
    ($name:ident, $catch_all:ident, { $($text:literal => $variant:ident),+ $(,)? }) => {
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                Ok(match text.as_str() {
                    $($text => $name::$variant,)+
                    _ => $name::$catch_all,
                })
            }
        }

        // 시험만 쓰는 둘입니다. 쓰는 쪽(derive)의 글과 이 목록의 글이 어긋나지 않는지 시험이 변형마다 견줍니다.
        #[cfg(test)]
        impl $name {
            // 목록에 적은 변형 모두입니다. (적은 차례)
            pub(crate) const ALL: &'static [$name] = &[$($name::$variant),+];

            // 목록에 적은 글입니다. 변형을 더하고 목록에 적지 않으면 여기서 컴파일이 멈춥니다. (`_` 갈래가 없습니다)
            pub(crate) fn written(self) -> &'static str {
                match self {
                    $($name::$variant => $text,)+
                }
            }
        }
    };
}

// 서버에 떠 있는 것을 마지막으로 읽으려 해 본 끝입니다. read만 읽은 것입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum DeployState {
    // 읽었습니다.
    Read,
    // 셸의 PATH는 읽었는데 docker 명령을 찾지 못했습니다.
    NoDocker,
    // 셸의 PATH를 읽지 못해 docker를 찾지 못했습니다. (없다고 할 수 없습니다)
    NoPath,
    // 그 계정으로는 docker를 쓸 수 없습니다.
    NoPermission,
    // docker가 켜져 있지 않습니다.
    NoDaemon,
    // docker 명령이 그 밖의 까닭으로 실패했습니다.
    Failed,
    // 그 걸음의 제한 시간을 넘겼습니다.
    Timeout,
    // 끝 기록이 없거나 개수가 맞지 않습니다. 같은 이름의 컨테이너가 둘일 때도 이 낱말입니다.
    Cut,
    // 컨테이너나 폴더가 윗값을 넘었습니다.
    TooMany,
    // 이 실행 파일이 모르는 낱말입니다. 읽지 못한 것으로 다룹니다.
    Unknown,
}

read_with_catch_all!(DeployState, Unknown, {
    "read" => Read,
    "no-docker" => NoDocker,
    "no-path" => NoPath,
    "no-permission" => NoPermission,
    "no-daemon" => NoDaemon,
    "failed" => Failed,
    "timeout" => Timeout,
    "cut" => Cut,
    "too-many" => TooMany,
    "unknown" => Unknown,
});

impl DeployState {
    // 경고와 글 출력이 떠 있는 것을 읽지 못한 까닭 자리에 쓰는 한 문장입니다. 마침표까지 들어 있습니다.
    // read는 읽은 것이라 빈 글이고, 부르는 쪽은 read가 아닐 때만 부릅니다.
    pub fn sentence(self) -> &'static str {
        match self {
            DeployState::Read => "",
            DeployState::NoDocker => "그 서버에서 docker 명령을 찾지 못했습니다.",
            DeployState::NoPath => "셸의 PATH를 읽지 못해 docker를 찾지 못했습니다.",
            DeployState::NoPermission => "그 계정으로는 docker를 쓸 권한이 없습니다.",
            DeployState::NoDaemon => "docker가 켜져 있지 않습니다.",
            DeployState::Failed => "docker 명령이 실패했습니다.",
            DeployState::Timeout => "시간 안에 다 읽지 못했습니다.",
            DeployState::Cut => "답이 중간에 끊겨 다 읽지 못했습니다.",
            DeployState::TooMany => "컨테이너가 너무 많아 다 읽지 못했습니다.",
            DeployState::Unknown => "읽지 못한 까닭을 알 수 없습니다.",
        }
    }
}

// 컨테이너의 상태입니다. docker가 답하는 낱말입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum ContainerStatus {
    // 만들어 두었습니다.
    Created,
    // 돌고 있습니다.
    Running,
    // 잠시 멈췄습니다.
    Paused,
    // 다시 시작을 되풀이하고 있습니다.
    Restarting,
    // 지우는 중입니다.
    Removing,
    // 끝났습니다.
    Exited,
    // 죽은 상태입니다.
    Dead,
    // 서버가 답한 글이 아는 글이 아니거나 이 실행 파일이 모르는 낱말입니다. 알 수 없음으로 다룹니다.
    Other,
}

read_with_catch_all!(ContainerStatus, Other, {
    "created" => Created,
    "running" => Running,
    "paused" => Paused,
    "restarting" => Restarting,
    "removing" => Removing,
    "exited" => Exited,
    "dead" => Dead,
    "other" => Other,
});

// 컨테이너의 상태 확인(healthcheck)이 낸 끝입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum ContainerHealth {
    // 상태 확인 설정이 없습니다. (Option의 None이 아니라 이 열거형의 값입니다)
    None,
    // 시작하는 중입니다.
    Starting,
    // 건강합니다.
    Healthy,
    // 건강하지 않습니다.
    Unhealthy,
    // 서버가 답한 글이 아는 글이 아니거나 이 실행 파일이 모르는 낱말입니다. 알 수 없음으로 다룹니다.
    Other,
}

read_with_catch_all!(ContainerHealth, Other, {
    "none" => None,
    "starting" => Starting,
    "healthy" => Healthy,
    "unhealthy" => Unhealthy,
    "other" => Other,
});

// 떠 있는 것을 프로젝트에 무엇으로 이었는지입니다. 여럿이면 가장 센 것입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum LinkedBy {
    // 이미지의 소스 라벨입니다.
    SourceLabel,
    // ghcr.io 이미지 이름입니다.
    ImageName,
    // 서버 폴더의 원격 주소입니다.
    FolderRemote,
    // compose 묶음의 이름입니다. (이름으로만 이은 것입니다)
    ComposeName,
    // 컨테이너 이름입니다. (이름으로만 이은 것입니다)
    ContainerName,
    // 이 실행 파일이 모르는 낱말입니다.
    Other,
}

read_with_catch_all!(LinkedBy, Other, {
    "source-label" => SourceLabel,
    "image-name" => ImageName,
    "folder-remote" => FolderRemote,
    "compose-name" => ComposeName,
    "container-name" => ContainerName,
    "other" => Other,
});

// 반영된 커밋을 어디서 읽었는지입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum CommitSource {
    // 이미지 라벨입니다.
    ImageLabel,
    // 커밋 꼴의 이미지 꼬리표입니다.
    ImageTag,
    // 서버 폴더의 끝 커밋입니다.
    ServerFolder,
    // 컨테이너마다 다릅니다.
    Mixed,
    // 알 수 없습니다. 이 실행 파일이 모르는 낱말도 이것으로 읽습니다.
    Unknown,
}

read_with_catch_all!(CommitSource, Unknown, {
    "image-label" => ImageLabel,
    "image-tag" => ImageTag,
    "server-folder" => ServerFolder,
    "mixed" => Mixed,
    "unknown" => Unknown,
});

// 반영된 커밋을 받아 둔 기준 가지와 견준 끝입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum CompareResult {
    // 같습니다.
    Same,
    // 뒤처졌습니다.
    Behind,
    // 앞섰습니다.
    Ahead,
    // 갈라졌습니다.
    Diverged,
    // system-ops를 켠 장비에 없는 커밋입니다.
    MissingCommit,
    // 견줄 수 없습니다.
    NotComparable,
    // 알 수 없습니다. 이 실행 파일이 모르는 낱말도 이것으로 읽습니다.
    Unknown,
}

read_with_catch_all!(CompareResult, Unknown, {
    "same" => Same,
    "behind" => Behind,
    "ahead" => Ahead,
    "diverged" => Diverged,
    "missing-commit" => MissingCommit,
    "not-comparable" => NotComparable,
    "unknown" => Unknown,
});

// 견줄 수 없는 까닭(앞의 다섯)과 알 수 없는 까닭(그다음 넷)입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum CompareReason {
    // 이 장비에 폴더 없이 등록했습니다.
    NoFolder,
    // 기준 가지가 없습니다.
    NoBase,
    // 이번 점검에서 그 프로젝트를 읽지 못했습니다.
    NotRead,
    // 짧은 커밋이 여럿에 맞습니다.
    Ambiguous,
    // 이 장비의 저장소가 얕은 복제입니다.
    Shallow,
    // 반영된 커밋을 알 수 없습니다. (못 찾은 줄도 이 낱말입니다)
    NoCommit,
    // 컨테이너마다 커밋이 다릅니다.
    MixedCommits,
    // 이 장비의 git이 답하지 못했습니다.
    GitFailed,
    // 서버 폴더를 이번에 읽지 못했습니다.
    FolderUnread,
    // 이 실행 파일이 모르는 낱말입니다.
    Other,
}

read_with_catch_all!(CompareReason, Other, {
    "no-folder" => NoFolder,
    "no-base" => NoBase,
    "not-read" => NotRead,
    "ambiguous" => Ambiguous,
    "shallow" => Shallow,
    "no-commit" => NoCommit,
    "mixed-commits" => MixedCommits,
    "git-failed" => GitFailed,
    "folder-unread" => FolderUnread,
    "other" => Other,
});

// 가르지 못한 묶음에서 읽지 못한 것입니다. 여럿이 걸리면 위의 것 하나를 적습니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum UnreadReason {
    // 폴더의 git을 읽으려 했는데 서버에서 git을 찾지 못했습니다.
    NoGit,
    // git이 소유자가 다른 폴더를 거절했습니다.
    Unsafe,
    // git이 그 밖의 까닭으로 실패했습니다.
    Failed,
    // 시간 안에 읽지 못했습니다.
    Timeout,
    // 잇는 데 쓰는 값이 윗값이나 거르기에 걸려 빠졌습니다.
    Dropped,
    // 이 실행 파일이 모르는 낱말입니다.
    Other,
}

read_with_catch_all!(UnreadReason, Other, {
    "no-git" => NoGit,
    "unsafe" => Unsafe,
    "failed" => Failed,
    "timeout" => Timeout,
    "dropped" => Dropped,
    "other" => Other,
});

// 아래는 올리기의 기록(장비 구역의 updateLog)의 낱말입니다. 떠 있는 것의 낱말처럼 맨 끝 변형이 이 실행 파일이 모르는 글을 받아 줍니다.

// 그 장비의 기록 파일을 마지막으로 읽으려 해 본 끝입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum UpdateLogState {
    // 기록 파일을 읽었습니다.
    Read,
    // 기록 파일이 없습니다.
    Absent,
    // 기록 파일을 읽지 못했습니다.
    Unread,
    // 이 실행 파일이 모르는 낱말입니다. 어느 규칙에서도 올림으로 세지 않습니다.
    Unknown,
}

read_with_catch_all!(UpdateLogState, Unknown, {
    "read" => Read,
    "absent" => Absent,
    "unread" => Unread,
    "unknown" => Unknown,
});

// 올리기 하나의 결과입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum UpdateResult {
    // 올렸습니다. 끝 줄이 있고 종료 코드가 0이고 올린 뒤 버전이 찍은 버전 이상입니다.
    Done,
    // 실패했습니다. 끝 줄이 있고 올림이 아닙니다.
    Failed,
    // 도는 중입니다. 끝 줄이 없고 시작한 지 30분이 안 되었습니다(장비의 시각으로).
    Running,
    // 끝을 모릅니다. 끝 줄이 없고 시작한 지 30분이 넘었습니다. 실패로 셉니다.
    Lost,
    // 이 실행 파일이 모르는 낱말입니다. 어느 규칙에서도 올림으로 세지 않습니다.
    Unknown,
}

read_with_catch_all!(UpdateResult, Unknown, {
    "done" => Done,
    "failed" => Failed,
    "running" => Running,
    "lost" => Lost,
    "unknown" => Unknown,
});

// 올리기를 시작한 길입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum UpdateRoute {
    // 터미널에서 직접 올렸습니다.
    Direct,
    // `update --allowed`로 올렸습니다.
    Allowed,
    // 화면에서 올렸습니다.
    Screen,
    // 이 실행 파일이 모르는 낱말입니다. 어느 규칙에서도 올림으로 세지 않습니다.
    Unknown,
}

read_with_catch_all!(UpdateRoute, Unknown, {
    "direct" => Direct,
    "allowed" => Allowed,
    "screen" => Screen,
    "unknown" => Unknown,
});

// 올린 것의 종류입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum UpdateKind {
    // 프로그램입니다.
    Program,
    // 이 실행 파일이 모르는 낱말입니다. 어느 규칙에서도 올림으로 세지 않습니다.
    Unknown,
}

read_with_catch_all!(UpdateKind, Unknown, {
    "program" => Program,
    "unknown" => Unknown,
});

// 아래 둘은 봇이 자기 명령으로 한 일(장비 구역의 botLog)의 낱말입니다. 맨 끝 변형이 이 실행 파일이 모르는 글을 받아 줍니다.

// 봇이 적은 끝입니다. 봇의 말일 뿐이고, 정말 깔렸는지는 BotMark가 말합니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum BotResult {
    // 깔았다고 적었습니다.
    Ok,
    // 깔지 못했다고 적었습니다.
    Failed,
    // 깔지 않기로 했습니다.
    Skipped,
    // 이 실행 파일이 모르는 낱말입니다.
    Unknown,
}

read_with_catch_all!(BotResult, Unknown, {
    "ok" => Ok,
    "failed" => Failed,
    "skipped" => Skipped,
    "unknown" => Unknown,
});

// 봇의 말을 점검이 읽은 버전과 견준 표시입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum BotMark {
    // 읽은 버전이 봇이 정한 버전 이상입니다.
    Confirmed,
    // 봇은 깔았다고 적었지만 읽은 버전이 그보다 낮습니다.
    Mismatch,
    // 봇이 깔지 못했다고 적었고 읽은 버전도 낮습니다.
    Failed,
    // 버전을 읽지 못해 아직 모릅니다. 다음 점검이 다시 봅니다.
    Pending,
    // 봇이 깔지 않기로 해 견주지 않습니다.
    Skipped,
    // 이 실행 파일이 모르는 낱말입니다. 어느 규칙에서도 깔린 것으로 세지 않습니다.
    Unknown,
}

read_with_catch_all!(BotMark, Unknown, {
    "confirmed" => Confirmed,
    "mismatch" => Mismatch,
    "failed" => Failed,
    "pending" => Pending,
    "skipped" => Skipped,
    "unknown" => Unknown,
});

// 이 장비에서 system-ops가 그 프로그램을 올리지 못하는 까닭입니다(프로그램 줄의 updatable). update가 늘 거절하는 일곱 가지입니다.
// 떠 있는 것의 낱말처럼 맨 끝 변형이 이 실행 파일이 모르는 글을 받아 줍니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum NoUpdateReason {
    // 설치 방법이 system-ops가 올리는 방법이 아닙니다.
    Method,
    // 데몬을 지닌 프로그램입니다.
    Daemon,
    // 읽는 곳이 깔린 것의 배포처와 다릅니다.
    OtherSource,
    // 꾸러미 폴더가 홈 밖입니다.
    OutsideHome,
    // 회사 서버입니다.
    CompanyServer,
    // 회사 서버와 ssh 별칭이 같습니다.
    CompanyAlias,
    // ssh 별칭이 없습니다.
    NoAlias,
    // 이 실행 파일이 모르는 낱말입니다.
    Unknown,
}

read_with_catch_all!(NoUpdateReason, Unknown, {
    "method" => Method,
    "daemon" => Daemon,
    "other-source" => OtherSource,
    "outside-home" => OutsideHome,
    "company-server" => CompanyServer,
    "company-alias" => CompanyAlias,
    "no-alias" => NoAlias,
    "unknown" => Unknown,
});

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use std::fmt::Debug;

    // 낱말들을 JSON으로 쓴 값이 설계의 글자와 같고, 그 글자를 읽으면 같은 낱말이 되는지 봅니다.
    fn spelled<T: Serialize + DeserializeOwned + PartialEq + Debug>(words: &[T], texts: &[&str]) {
        assert_eq!(
            serde_json::to_value(words).unwrap(),
            serde_json::json!(texts)
        );
        let back: Vec<T> = serde_json::from_value(serde_json::json!(texts)).unwrap();
        assert_eq!(back, words);
    }

    #[test]
    fn words_serialize_as_the_design_spells_them() {
        spelled(
            &[
                DeviceState::Read,
                DeviceState::Unreachable,
                DeviceState::Unread,
            ],
            &["read", "unreachable", "unread"],
        );
        spelled(
            &[
                DeviceReason::Timeout,
                DeviceReason::NoHost,
                DeviceReason::Refused,
                DeviceReason::NoRoute,
                DeviceReason::HostKey,
                DeviceReason::Auth,
                DeviceReason::Closed,
                DeviceReason::NoSsh,
                DeviceReason::BadName,
                DeviceReason::Other,
                DeviceReason::NoAnswer,
                DeviceReason::NoTools,
                DeviceReason::NoShell,
            ],
            &[
                "timeout",
                "no-host",
                "refused",
                "no-route",
                "host-key",
                "auth",
                "closed",
                "no-ssh",
                "bad-name",
                "other",
                "no-answer",
                "no-tools",
                "no-shell",
            ],
        );
        spelled(
            &[
                ProgramProblem::BadCommand,
                ProgramProblem::NoPath,
                ProgramProblem::NoAccess,
                ProgramProblem::NotExecutable,
                ProgramProblem::Timeout,
                ProgramProblem::NotStarted,
                ProgramProblem::Failed,
                ProgramProblem::NoVersion,
                ProgramProblem::Cut,
            ],
            &[
                "bad-command",
                "no-path",
                "no-access",
                "not-executable",
                "timeout",
                "not-started",
                "failed",
                "no-version",
                "cut",
            ],
        );
        spelled(
            &[ShellPath::Ok, ShellPath::Failed, ShellPath::Unsupported],
            &["ok", "failed", "unsupported"],
        );
        spelled(
            &[
                InstallKind::BrewFormula,
                InstallKind::BrewCask,
                InstallKind::ClaudeNpmLocal,
                InstallKind::ClaudeNative,
                InstallKind::CodexStandalone,
                InstallKind::NpmGlobal,
                InstallKind::Nvm,
                InstallKind::Pyenv,
                InstallKind::Rustup,
                InstallKind::Cargo,
                InstallKind::App,
                InstallKind::Snap,
                InstallKind::System,
                InstallKind::Package,
                InstallKind::PlainFile,
                InstallKind::Unknown,
            ],
            &[
                "brew-formula",
                "brew-cask",
                "claude-npm-local",
                "claude-native",
                "codex-standalone",
                "npm-global",
                "nvm",
                "pyenv",
                "rustup",
                "cargo",
                "app",
                "snap",
                "system",
                "package",
                "plain-file",
                "unknown",
            ],
        );
        // 다른 꼴로 적은 낱말은 읽지 않습니다.
        assert!(serde_json::from_value::<DeviceReason>(serde_json::json!("no_host")).is_err());
        assert!(serde_json::from_value::<InstallKind>(serde_json::json!("BrewFormula")).is_err());
    }

    #[test]
    fn each_reason_has_the_designed_sentence() {
        let expected = [
            (DeviceReason::Timeout, "시간 안에 답이 없었습니다."),
            (DeviceReason::NoHost, "ssh 별칭으로 장비를 찾지 못했습니다."),
            (DeviceReason::Refused, "장비가 연결을 받지 않았습니다."),
            (
                DeviceReason::NoRoute,
                "장비까지 가는 길이 없습니다. (꺼져 있거나 다른 네트워크에 있을 수 있습니다)",
            ),
            (
                DeviceReason::HostKey,
                "ssh가 그 장비의 호스트 키를 확인하지 못했습니다.",
            ),
            (DeviceReason::Auth, "ssh 인증에 실패했습니다."),
            (DeviceReason::Closed, "연결이 중간에 끊겼습니다."),
            (
                DeviceReason::NoSsh,
                "system-ops를 켠 장비에 ssh 명령이 없습니다.",
            ),
            (
                DeviceReason::BadName,
                "ssh 별칭에 쓸 수 없는 글자가 있습니다.",
            ),
            (DeviceReason::Other, "ssh가 실패했습니다."),
            (
                DeviceReason::NoAnswer,
                "장비에 닿았지만 점검 답을 끝까지 받지 못했습니다.",
            ),
            (
                DeviceReason::NoTools,
                "그 장비에 점검에 필요한 기본 명령(od, tr, head)이 없습니다.",
            ),
            (DeviceReason::NoShell, "/bin/sh를 실행하지 못했습니다."),
        ];
        for (reason, text) in expected {
            assert_eq!(reason.sentence(), text, "{reason:?}");
        }
    }

    #[test]
    fn install_and_other_copy_use_camel_case_and_null() {
        let brew = Install {
            kind: InstallKind::BrewFormula,
            detail: Some("docker".to_string()),
        };
        assert_eq!(
            serde_json::to_value(&brew).unwrap(),
            serde_json::json!({"kind": "brew-formula", "detail": "docker"})
        );

        let linked = OtherCopy {
            file: "/opt/homebrew/bin/docker".to_string(),
            real: Some("/opt/homebrew/Cellar/docker/29.1.3/bin/docker".to_string()),
            install: brew,
        };
        let linked_json = serde_json::json!({
            "file": "/opt/homebrew/bin/docker",
            "real": "/opt/homebrew/Cellar/docker/29.1.3/bin/docker",
            "install": {"kind": "brew-formula", "detail": "docker"},
        });
        assert_eq!(serde_json::to_value(&linked).unwrap(), linked_json);
        assert_eq!(
            serde_json::from_value::<OtherCopy>(linked_json).unwrap(),
            linked
        );

        // 값이 없는 칸은 빼지 않고 null로 씁니다.
        let plain = OtherCopy {
            file: "~/.local/bin/docker".to_string(),
            real: None,
            install: Install {
                kind: InstallKind::PlainFile,
                detail: None,
            },
        };
        let plain_json = serde_json::json!({
            "file": "~/.local/bin/docker",
            "real": null,
            "install": {"kind": "plain-file", "detail": null},
        });
        assert_eq!(serde_json::to_value(&plain).unwrap(), plain_json);
        assert_eq!(
            serde_json::from_value::<OtherCopy>(plain_json).unwrap(),
            plain
        );
    }

    // 글 하나를 낱말로 읽습니다.
    fn word<T: DeserializeOwned>(text: &str) -> T {
        serde_json::from_value(serde_json::json!(text)).unwrap()
    }

    // 낱말 타입 열다섯마다, 이 실행 파일이 모르는 글을 읽으면 그 타입의 받아 주는 낱말이 됩니다.
    #[test]
    fn a_word_this_build_does_not_know_reads_as_the_catch_all() {
        assert_eq!(word::<DeployState>("new-word"), DeployState::Unknown);
        assert_eq!(word::<ContainerStatus>("new-word"), ContainerStatus::Other);
        assert_eq!(word::<ContainerHealth>("new-word"), ContainerHealth::Other);
        assert_eq!(word::<LinkedBy>("new-word"), LinkedBy::Other);
        assert_eq!(word::<CommitSource>("new-word"), CommitSource::Unknown);
        assert_eq!(word::<CompareResult>("new-word"), CompareResult::Unknown);
        assert_eq!(word::<CompareReason>("new-word"), CompareReason::Other);
        assert_eq!(word::<UnreadReason>("new-word"), UnreadReason::Other);
        assert_eq!(word::<UpdateLogState>("new-word"), UpdateLogState::Unknown);
        assert_eq!(word::<UpdateResult>("new-word"), UpdateResult::Unknown);
        assert_eq!(word::<UpdateRoute>("new-word"), UpdateRoute::Unknown);
        assert_eq!(word::<UpdateKind>("new-word"), UpdateKind::Unknown);
        assert_eq!(word::<NoUpdateReason>("new-word"), NoUpdateReason::Unknown);
        assert_eq!(word::<BotResult>("new-word"), BotResult::Unknown);
        assert_eq!(word::<BotMark>("new-word"), BotMark::Unknown);
        // 아는 글은 그 낱말로 읽습니다. (받아 주는 갈래가 모든 글을 삼키지 않습니다)
        assert_eq!(word::<DeployState>("no-docker"), DeployState::NoDocker);
        // 모르던 글은 다시 쓰면 받아 주는 낱말의 글이 됩니다.
        let wrote = serde_json::to_value(word::<LinkedBy>("new-word")).unwrap();
        assert_eq!(wrote, serde_json::json!("other"));
    }

    // 떠 있는 것의 낱말 여덟을 JSON으로 쓴 값이 설계의 글자와 같고, 그 글자를 읽으면 같은 낱말이 되는지 봅니다.
    #[test]
    fn deploy_words_serialize_as_the_design_spells_them() {
        spelled(
            &[
                DeployState::Read,
                DeployState::NoDocker,
                DeployState::NoPath,
                DeployState::NoPermission,
                DeployState::NoDaemon,
                DeployState::Failed,
                DeployState::Timeout,
                DeployState::Cut,
                DeployState::TooMany,
                DeployState::Unknown,
            ],
            &[
                "read",
                "no-docker",
                "no-path",
                "no-permission",
                "no-daemon",
                "failed",
                "timeout",
                "cut",
                "too-many",
                "unknown",
            ],
        );
        spelled(
            &[
                ContainerStatus::Created,
                ContainerStatus::Running,
                ContainerStatus::Paused,
                ContainerStatus::Restarting,
                ContainerStatus::Removing,
                ContainerStatus::Exited,
                ContainerStatus::Dead,
                ContainerStatus::Other,
            ],
            &[
                "created",
                "running",
                "paused",
                "restarting",
                "removing",
                "exited",
                "dead",
                "other",
            ],
        );
        spelled(
            &[
                ContainerHealth::None,
                ContainerHealth::Starting,
                ContainerHealth::Healthy,
                ContainerHealth::Unhealthy,
                ContainerHealth::Other,
            ],
            &["none", "starting", "healthy", "unhealthy", "other"],
        );
        spelled(
            &[
                LinkedBy::SourceLabel,
                LinkedBy::ImageName,
                LinkedBy::FolderRemote,
                LinkedBy::ComposeName,
                LinkedBy::ContainerName,
                LinkedBy::Other,
            ],
            &[
                "source-label",
                "image-name",
                "folder-remote",
                "compose-name",
                "container-name",
                "other",
            ],
        );
        spelled(
            &[
                CommitSource::ImageLabel,
                CommitSource::ImageTag,
                CommitSource::ServerFolder,
                CommitSource::Mixed,
                CommitSource::Unknown,
            ],
            &[
                "image-label",
                "image-tag",
                "server-folder",
                "mixed",
                "unknown",
            ],
        );
        spelled(
            &[
                CompareResult::Same,
                CompareResult::Behind,
                CompareResult::Ahead,
                CompareResult::Diverged,
                CompareResult::MissingCommit,
                CompareResult::NotComparable,
                CompareResult::Unknown,
            ],
            &[
                "same",
                "behind",
                "ahead",
                "diverged",
                "missing-commit",
                "not-comparable",
                "unknown",
            ],
        );
        spelled(
            &[
                CompareReason::NoFolder,
                CompareReason::NoBase,
                CompareReason::NotRead,
                CompareReason::Ambiguous,
                CompareReason::Shallow,
                CompareReason::NoCommit,
                CompareReason::MixedCommits,
                CompareReason::GitFailed,
                CompareReason::FolderUnread,
                CompareReason::Other,
            ],
            &[
                "no-folder",
                "no-base",
                "not-read",
                "ambiguous",
                "shallow",
                "no-commit",
                "mixed-commits",
                "git-failed",
                "folder-unread",
                "other",
            ],
        );
        spelled(
            &[
                UnreadReason::NoGit,
                UnreadReason::Unsafe,
                UnreadReason::Failed,
                UnreadReason::Timeout,
                UnreadReason::Dropped,
                UnreadReason::Other,
            ],
            &["no-git", "unsafe", "failed", "timeout", "dropped", "other"],
        );
    }

    // 떠 있는 것의 낱말은 다른 꼴로 적은 글도 받아 주는 낱말로 읽지만, 글이 아닌 값은 낱말로 읽지 않습니다.
    #[test]
    fn a_word_spelled_another_way_is_caught_but_a_number_is_not_a_word() {
        // 6단계의 낱말은 다른 꼴의 글을 읽지 않지만 이 열다섯은 받아 줍니다.
        for text in ["no_docker", "NoDocker", ""] {
            assert_eq!(word::<DeployState>(text), DeployState::Unknown, "{text}");
        }
        for text in ["Done", "DONE", "done ", ""] {
            assert_eq!(word::<UpdateResult>(text), UpdateResult::Unknown, "{text}");
        }
        for text in ["Method", "no_alias", "method "] {
            assert_eq!(
                word::<NoUpdateReason>(text),
                NoUpdateReason::Unknown,
                "{text}"
            );
        }
        assert!(serde_json::from_value::<NoUpdateReason>(serde_json::json!(1)).is_err());
        let not_words = [
            serde_json::json!(5),
            serde_json::json!(true),
            serde_json::json!(null),
            serde_json::json!([]),
            serde_json::json!(["read"]),
            serde_json::json!({"read": null}),
        ];
        for value in not_words {
            assert!(
                serde_json::from_value::<DeployState>(value.clone()).is_err(),
                "{value}"
            );
            assert!(
                serde_json::from_value::<UpdateResult>(value.clone()).is_err(),
                "{value}"
            );
        }
        // Option으로 감싼 칸은 모르는 글을 받아 주는 낱말로, null을 없는 값으로 읽습니다.
        assert_eq!(
            word::<Option<DeployState>>("new-word"),
            Some(DeployState::Unknown)
        );
        assert_eq!(
            serde_json::from_value::<Option<DeployState>>(serde_json::json!(null)).unwrap(),
            None
        );
    }

    // 낱말 하나의 모든 변형에서 쓰는 쪽(derive)의 글과 읽는 쪽(매크로의 목록)의 글이 같은지 봅니다.
    fn alike<T>(all: &[T], written: fn(T) -> &'static str, count: usize)
    where
        T: Serialize + DeserializeOwned + PartialEq + Debug + Copy,
    {
        assert_eq!(all.len(), count, "{all:?}");
        for &variant in all {
            assert_eq!(
                serde_json::to_value(variant).unwrap(),
                serde_json::json!(written(variant)),
                "{variant:?}"
            );
            assert_eq!(word::<T>(written(variant)), variant, "{variant:?}");
        }
    }

    // 낱말 열다섯 모두에서 읽는 쪽과 쓰는 쪽이 모든 변형을 같은 글로 적습니다.
    #[test]
    fn the_reader_and_the_writer_spell_every_word_alike() {
        alike(DeployState::ALL, DeployState::written, 10);
        alike(ContainerStatus::ALL, ContainerStatus::written, 8);
        alike(ContainerHealth::ALL, ContainerHealth::written, 5);
        alike(LinkedBy::ALL, LinkedBy::written, 6);
        alike(CommitSource::ALL, CommitSource::written, 5);
        alike(CompareResult::ALL, CompareResult::written, 7);
        alike(CompareReason::ALL, CompareReason::written, 10);
        alike(UnreadReason::ALL, UnreadReason::written, 6);
        alike(UpdateLogState::ALL, UpdateLogState::written, 4);
        alike(UpdateResult::ALL, UpdateResult::written, 5);
        alike(UpdateRoute::ALL, UpdateRoute::written, 4);
        alike(UpdateKind::ALL, UpdateKind::written, 2);
        alike(NoUpdateReason::ALL, NoUpdateReason::written, 8);
        alike(BotResult::ALL, BotResult::written, 4);
        alike(BotMark::ALL, BotMark::written, 6);
    }

    // 올리기의 기록에 쓰는 낱말 넷의 글자다(결정 11).
    #[test]
    fn update_words_serialize_as_the_plan_spells_them() {
        use UpdateLogState as S;
        use UpdateResult as R;
        use UpdateRoute as W;
        spelled(
            &[S::Read, S::Absent, S::Unread, S::Unknown],
            &["read", "absent", "unread", "unknown"],
        );
        spelled(
            &[R::Done, R::Failed, R::Running, R::Lost, R::Unknown],
            &["done", "failed", "running", "lost", "unknown"],
        );
        spelled(
            &[W::Direct, W::Allowed, W::Screen, W::Unknown],
            &["direct", "allowed", "screen", "unknown"],
        );
        spelled(
            &[UpdateKind::Program, UpdateKind::Unknown],
            &["program", "unknown"],
        );
    }

    #[test]
    fn each_deploy_state_has_the_designed_sentence() {
        let expected = [
            (
                DeployState::NoDocker,
                "그 서버에서 docker 명령을 찾지 못했습니다.",
            ),
            (
                DeployState::NoPath,
                "셸의 PATH를 읽지 못해 docker를 찾지 못했습니다.",
            ),
            (
                DeployState::NoPermission,
                "그 계정으로는 docker를 쓸 권한이 없습니다.",
            ),
            (DeployState::NoDaemon, "docker가 켜져 있지 않습니다."),
            (DeployState::Failed, "docker 명령이 실패했습니다."),
            (DeployState::Timeout, "시간 안에 다 읽지 못했습니다."),
            (DeployState::Cut, "답이 중간에 끊겨 다 읽지 못했습니다."),
            (
                DeployState::TooMany,
                "컨테이너가 너무 많아 다 읽지 못했습니다.",
            ),
            (DeployState::Unknown, "읽지 못한 까닭을 알 수 없습니다."),
        ];
        for (state, text) in expected {
            assert_eq!(state.sentence(), text, "{state:?}");
        }
    }

    // read는 읽은 것이라 문장이 없고, 나머지 아홉은 모두 마침표로 끝나는 문장이 있습니다.
    #[test]
    fn the_read_state_has_an_empty_sentence() {
        assert_eq!(DeployState::Read.sentence(), "");
        let others: Vec<DeployState> = DeployState::ALL
            .iter()
            .copied()
            .filter(|state| *state != DeployState::Read)
            .collect();
        for state in &others {
            assert!(state.sentence().ends_with('.'), "{state:?}");
        }
        assert_eq!(others.len(), 9);
    }
}
