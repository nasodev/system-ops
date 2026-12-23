// 판정의 시험이 읽은 답을 짓는 도우미입니다. 시험에서만 컴파일됩니다.
// 찍는 매크로를 보는 정적 시험이 이 파일은 처음부터 끝까지 읽으므로 여기에는 찍는 매크로를 쓰지 않고 그 이름도 적지 않습니다.

use crate::config::{IdentityConfig, ProjectConfig};
use crate::model::Scope;
use crate::reach::deploy::{ContainerRead, DeployRead, RepoRead, RepoState, SeenRemote};
use crate::report::{ContainerHealth, ContainerStatus, DeployState};

// 이름만 있는 컨테이너입니다. 상태는 돌고 있음, 상태 확인은 없음이고 나머지 칸은 빈 값, partial은 거짓입니다.
pub(crate) fn ctr(name: &str) -> ContainerRead {
    ContainerRead {
        name: name.to_string(),
        image: None,
        status: ContainerStatus::Running,
        health: ContainerHealth::None,
        restarts: 0,
        exit_code: 0,
        compose_project: None,
        compose_service: None,
        working_dir: None,
        revision: None,
        source: SeenRemote::None,
        partial: false,
    }
}

// 서버가 줄여 보낸 "호스트 주인/이름" 열쇠입니다.
pub(crate) fn key(text: &str) -> SeenRemote {
    SeenRemote::Key(text.to_string())
}

// 읽은 폴더 기록입니다. 저장소의 맨 위 폴더이고 끝 커밋, 가지, 원격이 없습니다.
pub(crate) fn folder(path: &str) -> RepoRead {
    RepoRead {
        working_dir: path.to_string(),
        state: RepoState::Read,
        sub: false,
        head: None,
        branch: None,
        remote: SeenRemote::None,
        had_credentials: false,
    }
}

// 끝이 read인 답입니다.
pub(crate) fn answer(containers: Vec<ContainerRead>, repos: Vec<RepoRead>) -> DeployRead {
    DeployRead {
        state: DeployState::Read,
        containers,
        repos,
    }
}

// 이 서버(demo-server)에 떠 있다고 적은 개인 프로젝트입니다. 폴더 없이 등록했습니다.
pub(crate) fn project(name: &str, remote: Option<&str>) -> ProjectConfig {
    ProjectConfig {
        name: name.to_string(),
        scope: Scope::Personal,
        remote: remote.map(str::to_string),
        subdir: None,
        base: None,
        path: None,
        kind: None,
        deployed: Some("demo-server".to_string()),
        auto_fix: None,
        handoff: None,
        key: None,
    }
}

// 걸린 컨테이너가 없는 표시입니다.
pub(crate) fn nobody(read: &DeployRead) -> Vec<bool> {
    read.containers.iter().map(|_| false).collect()
}

// 이름이 names 가운데 하나인 컨테이너만 걸린 표시입니다. 거르개를 부르지 않고 손으로 짓습니다.
pub(crate) fn caught_by_name(read: &DeployRead, names: &[&str]) -> Vec<bool> {
    read.containers
        .iter()
        .map(|c| names.contains(&c.name.as_str()))
        .collect()
}

// 개인 계정 목록입니다.
pub(crate) fn logins(names: &[&str]) -> IdentityConfig {
    IdentityConfig {
        personal_github_logins: names.iter().map(|name| name.to_string()).collect(),
    }
}

impl ContainerRead {
    pub(crate) fn with_image(self, image: &str) -> Self {
        Self {
            image: Some(image.to_string()),
            ..self
        }
    }

    pub(crate) fn in_stack(self, project: &str) -> Self {
        Self {
            compose_project: Some(project.to_string()),
            ..self
        }
    }

    pub(crate) fn in_dir(self, path: &str) -> Self {
        Self {
            working_dir: Some(path.to_string()),
            ..self
        }
    }

    pub(crate) fn with_source(self, source: SeenRemote) -> Self {
        Self { source, ..self }
    }

    // 커밋 라벨입니다. 읽는 쪽이 거른 값이라고 보지 않고 받은 글을 그대로 넣습니다.
    pub(crate) fn with_revision(self, commit: &str) -> Self {
        Self {
            revision: Some(commit.to_string()),
            ..self
        }
    }

    // 잇는 데 쓰는 값이 윗값이나 거르기에 걸려 빠진 컨테이너입니다.
    pub(crate) fn dropped(self) -> Self {
        Self {
            partial: true,
            ..self
        }
    }
}

impl RepoRead {
    pub(crate) fn with_remote(self, remote: SeenRemote) -> Self {
        Self { remote, ..self }
    }

    // 그 폴더가 저장소의 아래 폴더입니다.
    pub(crate) fn under_parent(self) -> Self {
        Self { sub: true, ..self }
    }

    // 폴더의 끝 커밋입니다.
    pub(crate) fn with_head(self, commit: &str) -> Self {
        Self {
            head: Some(commit.to_string()),
            ..self
        }
    }

    // 폴더 기록의 끝입니다. 다른 칸은 그대로 둡니다.
    pub(crate) fn ended(self, state: RepoState) -> Self {
        Self { state, ..self }
    }
}
