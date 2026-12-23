// 등록한 장비(개발 PC, 서버)와 "이 장비" 표시, 프로젝트가 떠 있는 곳을 다룹니다.

use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::config::{Config, DeviceEntry, ProjectConfig, scope_ko};
use crate::model::{DeviceKind, Scope};
use crate::net::cache::write_private;
use crate::registry::{name_problem, scope_block};
use crate::save_lock::SaveLock;

// 프로젝트가 서버가 아닌 컨테이너에 떠 있다고 적는 값입니다. 장비 이름으로는 쓸 수 없습니다.
pub const CONTAINER: &str = "container";

// 장비 이름에 문제가 있으면 그 까닭을 돌려줍니다. 프로젝트 이름 규칙에 더해 `container`와 `server`를 막습니다.
// (`server`는 옛 보고서의 결과 이름에 장비 자리로 들어 있는 말입니다. 예: `program.eol:server/node`)
pub fn device_name_problem(name: &str) -> Option<&'static str> {
    if let Some(problem) = name_problem(name) {
        return Some(problem);
    }
    if matches!(name.trim(), "container" | "server") {
        return Some("`container`와 `server`는 장비 이름으로 쓸 수 없습니다");
    }
    None
}

// ssh 별칭에 문제가 있으면 그 까닭을 돌려줍니다. 설정 검사의 글에서 콜론 뒤에 오는 글입니다.
// 별칭은 `ssh` 명령에 그대로 들어가므로, ssh 옵션으로 읽히거나(`-`로 시작) ssh 설정을 거쳐 셸에 닿을 글자를 막습니다.
// 적힌 그대로 보고 다듬지 않습니다. 그래서 공백뿐인 글은 빈 글이 아니라 쓸 수 없는 글자입니다.
pub fn ssh_alias_problem(alias: &str) -> Option<&'static str> {
    if alias.is_empty() {
        return Some("비어 있습니다. 접속하지 않으려면 ssh 줄을 지우세요");
    }
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | '-');
    if alias.starts_with('-') || !alias.chars().all(allowed) {
        return Some("영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다.");
    }
    // `@`와 길이에 걸리면 글자 규칙의 문장 뒤에 그 까닭을 덧붙입니다.
    if alias.matches('@').count() > 1 || alias.starts_with('@') || alias.ends_with('@') {
        return Some(
            "영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다. @는 한 번까지이고 맨 앞이나 맨 끝에 올 수 없습니다.",
        );
    }
    // 여기까지 온 글은 ASCII뿐이라 바이트 수가 글자 수입니다.
    if alias.len() > 255 {
        return Some(
            "영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다. 255글자까지입니다.",
        );
    }
    None
}

// 프로젝트가 떠 있는 곳(deployed)이 맞지 않는 까닭입니다.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DeployedProblem {
    #[error("등록하지 않은 장비입니다: {0}")]
    Unknown(String),
    #[error("서버가 아닌 장비입니다: {0}")]
    NotServer(String),
    #[error("구분이 다른 서버입니다: {device} ({} 서버, {} 프로젝트)", scope_ko(.device_scope), scope_ko(.project_scope))]
    ScopeMismatch {
        device: String,
        device_scope: Scope,
        project_scope: Scope,
    },
}

// 떠 있는 곳이 없거나 `container`면 문제없습니다. 아니면 등록한 서버이고 프로젝트와 구분이 같아야 합니다.
pub fn deployed_problem(
    devices: &[DeviceEntry],
    project: &ProjectConfig,
) -> Option<DeployedProblem> {
    let deployed = project.deployed.as_deref()?;
    if deployed == CONTAINER {
        return None;
    }
    let Some(device) = devices.iter().find(|d| d.name == deployed) else {
        return Some(DeployedProblem::Unknown(deployed.to_string()));
    };
    if device.kind != DeviceKind::Server {
        return Some(DeployedProblem::NotServer(deployed.to_string()));
    }
    if device.scope != project.scope {
        return Some(DeployedProblem::ScopeMismatch {
            device: deployed.to_string(),
            device_scope: device.scope,
            project_scope: project.scope,
        });
    }
    None
}

// 그 장비에 떠 있다고 적은 프로젝트의 이름입니다. 설정에 적힌 순서입니다.
pub fn deployed_on<'a>(projects: &'a [ProjectConfig], device: &str) -> Vec<&'a str> {
    projects
        .iter()
        .filter(|p| p.deployed.as_deref() == Some(device))
        .map(|p| p.name.as_str())
        .collect()
}

// 그 서버에서 떠 있는 것을 이을 프로젝트입니다. 서버가 아니면 빈 목록이고, 그 서버에 떠 있다고 적었고 구분이 같고 막히지 않은
// (scope_block이 없는) 프로젝트를 설정 순서로 냅니다. 잇기와 보고서에 남길 줄의 목록(Config::device_keep_list)이 함께 씁니다.
// deployed_on은 구분과 막힘을 보지 않아 여기에 쓰지 않습니다.
pub fn linkable_projects<'a>(cfg: &'a Config, server: &DeviceEntry) -> Vec<&'a ProjectConfig> {
    if server.kind != DeviceKind::Server {
        return Vec::new();
    }
    cfg.projects
        .iter()
        .filter(|p| {
            p.deployed.as_deref() == Some(server.name.as_str())
                && p.scope == server.scope
                && scope_block(p, &cfg.identity).is_none()
        })
        .collect()
}

// 그 서버의 "등록하지 않은 것"의 줄이 가리키기만 하는 프로젝트입니다. 구분이 서버와 같고 막히지 않았으며(scope_block이
// 없는) 그 서버에 떠 있다고 적지 않은 것을 설정 순서로 냅니다. linkable_projects, guard_only_projects와 겹치지 않습니다.
pub fn other_projects<'a>(cfg: &'a Config, server: &DeviceEntry) -> Vec<&'a ProjectConfig> {
    cfg.projects
        .iter()
        .filter(|p| {
            p.scope == server.scope
                && scope_block(p, &cfg.identity).is_none()
                && p.deployed.as_deref() != Some(server.name.as_str())
        })
        .collect()
}

// 떠 있는 것을 거르는 거르개에서 가리는 데만 쓰는 프로젝트입니다. 구분이 scope와 다른 것과 막힌(scope_block이 있는)
// 것을 설정 순서로 냅니다. 이 프로젝트들의 이름과 저장소가 그 구분의 보고서에 남지 않게 합니다.
pub fn guard_only_projects(cfg: &Config, scope: Scope) -> Vec<&ProjectConfig> {
    cfg.projects
        .iter()
        .filter(|p| p.scope != scope || scope_block(p, &cfg.identity).is_some())
        .collect()
}

// "이 장비" 표시 파일의 자리입니다. 설정 파일과 같은 폴더에 둡니다. (설정 파일에는 쓰지 않습니다)
pub fn marker_path(cfg_path: &Path) -> PathBuf {
    cfg_path.with_file_name("this-device")
}

// 표시 파일의 장비 이름입니다. 파일이 없거나 비어 있으면 None입니다.
pub fn read_marker(cfg_path: &Path) -> anyhow::Result<Option<String>> {
    let path = marker_path(cfg_path);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let name = text.trim();
            Ok((!name.is_empty()).then(|| name.to_string()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => {
            Err(e).with_context(|| format!("이 장비 표시를 읽을 수 없습니다: {}", path.display()))
        }
    }
}

// "이 장비" 표시가 이 기계에 묶였는지의 상태 다섯입니다. (설계 6.8)
// 없음: 표시가 없거나 비었음(묶음 파일이 있어도). 묶임: 묶음의 값이 이 기계와 표시의 이름으로 셈한 것과 같음.
// 묶이지 않음: 묶음 파일이 없거나 꼴이 아님. 어긋남: 묶음의 값이 다름. 확인 못 함: 이 기계의 값을 지금 읽지 못함.
// 표시 파일을 읽지 못한 것(I/O 오류)은 이 다섯의 밖입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkState {
    Absent,
    Bound,
    Unbound,
    Mismatch,
    Unverified,
}

impl MarkState {
    // 그 상태에서 알리는 고정된 글입니다. 없음과 묶임은 None입니다.
    pub fn text(self) -> Option<&'static str> {
        match self {
            MarkState::Absent | MarkState::Bound => None,
            MarkState::Unbound => Some(UNBOUND_TEXT),
            MarkState::Mismatch => Some(MISMATCH_TEXT),
            MarkState::Unverified => Some(UNVERIFIED_TEXT),
        }
    }
}

pub const UNBOUND_TEXT: &str = "이 장비 표시가 이 기계에 묶여 있지 않습니다. system-ops device this <이름> 으로 다시 정하세요. 그때 올려도 됨은 모두 알리기만으로 돌아갑니다";
pub const MISMATCH_TEXT: &str = "이 장비 표시가 이 기계에서 정한 것과 다릅니다. system-ops device this <이름> 으로 이 기계의 것을 다시 정하세요. 그때 올려도 됨은 모두 알리기만으로 돌아갑니다";
pub const UNVERIFIED_TEXT: &str =
    "이 기계의 값을 읽지 못해 이 장비 표시를 확인하지 못했습니다. 올리지 않습니다";

// 이 장비를 정하며 표시를 이 기계에 묶었을 때와 묶지 못했을 때 장비 명령이 안내 줄들의 끝에 찍는 글입니다.
pub const BOUND_TEXT: &str = "이 장비 표시를 이 기계에 묶었습니다";
pub const NOT_BOUND_TEXT: &str = "이 기계에서는 표시를 묶지 못해 올리기를 쓸 수 없습니다";

// 묶었을 때의 줄입니다. 그 저장이 되돌린 올려도 됨이 있으면(reverted) 그 수를 이어 적습니다.
pub fn bound_text(reverted: usize) -> String {
    if reverted == 0 {
        BOUND_TEXT.to_string()
    } else {
        format!("{BOUND_TEXT} 올려도 됨 {reverted}개를 알리기만으로 되돌렸습니다")
    }
}

// 묶음 파일의 자리입니다. 표시 파일 옆에 둡니다.
pub fn bound_path(cfg_path: &Path) -> PathBuf {
    cfg_path.with_file_name("this-device.bound")
}

// 묶음 파일의 글이 `machine <16진 64자>` 한 줄(끝의 줄바꿈 하나는 있어도 됨)이면 그 16진이고, 아니면 None입니다.
pub fn parse_bound(text: &str) -> Option<&str> {
    let line = text.strip_suffix('\n').unwrap_or(text);
    let hex = line.strip_prefix("machine ")?;
    let shaped = hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    shaped.then_some(hex)
}

// 표시의 이름(marker), 묶음 파일의 글(bound), 이 기계의 값을 읽는 함수(machine)로 상태를 정합니다.
// machine은 표시와 꼴이 맞는 묶음이 둘 다 있을 때만 부릅니다.
pub fn mark_state_of(
    marker: Option<&str>,
    bound: Option<&str>,
    machine: impl FnOnce() -> Option<String>,
) -> MarkState {
    let Some(name) = marker else {
        return MarkState::Absent;
    };
    let Some(hex) = bound.and_then(parse_bound) else {
        return MarkState::Unbound;
    };
    match machine() {
        None => MarkState::Unverified,
        Some(value) if crate::machine::bound_value(&value, name) == hex => MarkState::Bound,
        Some(_) => MarkState::Mismatch,
    }
}

// 그 설정의 표시 상태입니다. marker는 read_marker가 읽은 이름입니다. 묶음 파일을 읽지 못한 것(없음, 폴더,
// UTF-8이 아님)은 없는 것으로 봅니다.
pub fn mark_state(cfg_path: &Path, marker: Option<&str>) -> MarkState {
    let bound = std::fs::read_to_string(bound_path(cfg_path)).ok();
    mark_state_of(marker, bound.as_deref(), || crate::machine::of(cfg_path))
}

// 표시 파일에 장비 이름을 씁니다. 폴더를 만들고 소유자만 읽고 쓰게(600) 씁니다.
// 설정 저장의 잠금을 쥐고 있다는 표(SaveLock)를 받아, 잠금 없이 부르는 쓰기는 컴파일되지 않습니다. 표는 받기만 합니다.
pub fn write_marker_held(cfg_path: &Path, name: &str, _held: &SaveLock) -> anyhow::Result<()> {
    put_marker(cfg_path, name)
}

// 묶음 파일에 표시의 이름(name)과 이 기계의 값(machine)으로 셈한 묶음의 값을 `machine <값>` 한 줄로 씁니다(600).
// 표시 쓰기처럼 설정 저장의 잠금을 쥐고 있다는 표를 받습니다. 고유 값 자체는 적지 않습니다.
pub fn write_bound_held(
    cfg_path: &Path,
    name: &str,
    machine: &str,
    _held: &SaveLock,
) -> anyhow::Result<()> {
    put_bound(cfg_path, name, machine)
}

// 시험만 쓰는 잠금 없는 표시 쓰기입니다. write_marker_held와 같은 안쪽 함수를 부르고,
// 시험의 기계 값(machine::testing::VALUE)으로 묶음 파일도 함께 써서 묶인 표시를 짓습니다.
#[cfg(test)]
pub fn write_marker(cfg_path: &Path, name: &str) -> anyhow::Result<()> {
    put_marker(cfg_path, name)?;
    put_bound(cfg_path, name, crate::machine::testing::VALUE)
}

// 시험만 쓰는 표시만의 쓰기입니다. 묶이지 않은 표시를 짓는 시험이 씁니다.
#[cfg(test)]
pub fn write_marker_only(cfg_path: &Path, name: &str) -> anyhow::Result<()> {
    put_marker(cfg_path, name)
}

// write_marker_held와 write_marker가 함께 쓰는 안쪽 쓰기입니다.
fn put_marker(cfg_path: &Path, name: &str) -> anyhow::Result<()> {
    let path = marker_path(cfg_path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("폴더를 만들 수 없습니다: {}", parent.display()))?;
    }
    write_private(&path, &format!("{name}\n"), "이 장비 표시 파일")
}

// write_bound_held와 write_marker가 함께 쓰는 묶음 파일의 안쪽 쓰기입니다.
fn put_bound(cfg_path: &Path, name: &str, machine: &str) -> anyhow::Result<()> {
    write_private(
        &bound_path(cfg_path),
        &format!("machine {}\n", crate::machine::bound_value(machine, name)),
        "이 장비 묶음 파일",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, DeviceEntry, IdentityConfig, ProjectConfig};
    use crate::model::{DeviceKind, Scope};

    fn dev(name: &str, kind: DeviceKind, scope: Scope) -> DeviceEntry {
        DeviceEntry {
            name: name.into(),
            kind,
            scope,
            ssh: None,
        }
    }
    fn project(scope: Scope, deployed: Option<&str>) -> ProjectConfig {
        ProjectConfig {
            name: "p".into(),
            scope,
            remote: None,
            subdir: None,
            base: None,
            path: Some("~/code/p".into()),
            kind: None,
            deployed: deployed.map(str::to_string),
            auto_fix: None,
            handoff: None,
            key: None,
        }
    }

    #[test]
    fn device_names_follow_the_project_rule_and_two_words_are_reserved() {
        assert_eq!(device_name_problem("demo 맥 1"), None);
        // 대소문자가 다르면 다른 이름입니다.
        assert_eq!(device_name_problem("Server"), None);
        for bad in ["", "  ", "a/b", "a:b", ".", "..", "container", " server "] {
            assert!(device_name_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn deployed_must_name_a_registered_server_of_the_same_scope() {
        use DeviceKind::{Pc, Server};
        use Scope::{Company, Personal};
        let devices = vec![
            dev("demo-mac", Pc, Company),
            dev("demo-home", Server, Personal),
            dev("demo-legacy", Server, Company),
        ];
        let ask = |scope, deployed| deployed_problem(&devices, &project(scope, deployed));
        assert_eq!(ask(Company, None), None);
        assert_eq!(ask(Company, Some("container")), None);
        assert_eq!(ask(Personal, Some("demo-home")), None);
        assert_eq!(ask(Company, Some("demo-legacy")), None);
        assert_eq!(
            ask(Company, Some("nope")),
            Some(DeployedProblem::Unknown("nope".into()))
        );
        assert_eq!(
            ask(Company, Some("demo-mac")),
            Some(DeployedProblem::NotServer("demo-mac".into()))
        );
        let mismatch = ask(Company, Some("demo-home")).unwrap();
        assert_eq!(
            mismatch.to_string(),
            "구분이 다른 서버입니다: demo-home (개인 서버, 회사 프로젝트)"
        );
    }

    #[test]
    fn marker_is_trimmed_and_missing_or_blank_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("config/config.toml");
        assert_eq!(read_marker(&cfg).unwrap(), None);
        write_marker(&cfg, "demo 맥").unwrap();
        assert_eq!(marker_path(&cfg), dir.path().join("config/this-device"));
        assert_eq!(
            std::fs::read_to_string(marker_path(&cfg)).unwrap(),
            "demo 맥\n"
        );
        assert_eq!(read_marker(&cfg).unwrap(), Some("demo 맥".to_string()));
        std::fs::write(marker_path(&cfg), " \n").unwrap();
        assert_eq!(read_marker(&cfg).unwrap(), None);
    }

    use crate::machine::{
        bound_value,
        testing::{OTHER, VALUE},
    };

    fn bound_of(machine: &str, name: &str) -> String {
        format!("machine {}\n", bound_value(machine, name))
    }

    fn temp_cfg() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("config/config.toml");
        (dir, cfg)
    }

    fn state_of(cfg: &Path) -> MarkState {
        mark_state(cfg, read_marker(cfg).unwrap().as_deref())
    }

    #[test]
    fn mark_state_of_covers_the_five_states() {
        let bound = bound_of(VALUE, "demo-book");
        // (표시의 이름, 묶음 파일의 글, 기계의 값) → 없음, 묶임, 묶이지 않음, 어긋남, 확인 못 함
        let cases = [
            (None, Some(bound.as_str()), Some(VALUE), MarkState::Absent),
            (
                Some("demo-book"),
                Some(bound.as_str()),
                Some(VALUE),
                MarkState::Bound,
            ),
            (Some("demo-book"), None, Some(VALUE), MarkState::Unbound),
            (
                Some("demo-book"),
                Some(bound.as_str()),
                Some(OTHER),
                MarkState::Mismatch,
            ),
            (
                Some("demo-book"),
                Some(bound.as_str()),
                None,
                MarkState::Unverified,
            ),
        ];
        for (marker, file, machine, want) in cases {
            assert_eq!(
                mark_state_of(marker, file, || machine.map(str::to_string)),
                want,
                "{marker:?} {machine:?}"
            );
        }
        assert_eq!(
            [
                MarkState::Absent,
                MarkState::Bound,
                MarkState::Unbound,
                MarkState::Mismatch,
                MarkState::Unverified
            ]
            .map(MarkState::text),
            [
                None,
                None,
                Some(UNBOUND_TEXT),
                Some(MISMATCH_TEXT),
                Some(UNVERIFIED_TEXT)
            ]
        );
        assert_eq!(
            (UNBOUND_TEXT, MISMATCH_TEXT, UNVERIFIED_TEXT),
            (
                "이 장비 표시가 이 기계에 묶여 있지 않습니다. system-ops device this <이름> 으로 다시 정하세요. 그때 올려도 됨은 모두 알리기만으로 돌아갑니다",
                "이 장비 표시가 이 기계에서 정한 것과 다릅니다. system-ops device this <이름> 으로 이 기계의 것을 다시 정하세요. 그때 올려도 됨은 모두 알리기만으로 돌아갑니다",
                "이 기계의 값을 읽지 못해 이 장비 표시를 확인하지 못했습니다. 올리지 않습니다"
            )
        );
    }

    #[test]
    fn a_malformed_bound_file_reads_as_unbound() {
        let (_dir, cfg) = temp_cfg();
        write_marker_only(&cfg, "demo-book").unwrap();
        let hex = bound_value(VALUE, "demo-book");
        // 묶음 파일이 없다. 아래는 빈 파일, 두 줄, 63자, 대문자, 다른 낱말, UTF-8이 아닌 것, 빈 줄이 더 붙은 것, 앞에 공백이 있는 것이다.
        assert_eq!(state_of(&cfg), MarkState::Unbound);
        let bad: [Vec<u8>; 8] = [
            vec![],
            format!("machine {hex}\nmachine {hex}\n").into(),
            format!("machine {}\n", &hex[..63]).into(),
            format!("machine {}\n", hex.to_uppercase()).into(),
            format!("device {hex}\n").into(),
            vec![b'm', 0xff, b'\n'],
            format!("machine {hex}\n\n").into(),
            format!(" machine {hex}\n").into(),
        ];
        for bytes in bad {
            std::fs::write(bound_path(&cfg), &bytes).unwrap();
            assert_eq!(
                (
                    state_of(&cfg),
                    std::str::from_utf8(&bytes).ok().and_then(parse_bound)
                ),
                (MarkState::Unbound, None),
                "{:?}",
                String::from_utf8_lossy(&bytes)
            );
        }
        // 폴더도 그렇다.
        std::fs::remove_file(bound_path(&cfg)).unwrap();
        std::fs::create_dir(bound_path(&cfg)).unwrap();
        assert_eq!(state_of(&cfg), MarkState::Unbound);
        // 거울: 꼴이 맞으면 묶임이고 끝의 줄바꿈 하나는 없어도 된다.
        std::fs::remove_dir(bound_path(&cfg)).unwrap();
        for good in [format!("machine {hex}\n"), format!("machine {hex}")] {
            std::fs::write(bound_path(&cfg), &good).unwrap();
            assert_eq!(
                (state_of(&cfg), parse_bound(&good)),
                (MarkState::Bound, Some(hex.as_str())),
                "{good:?}"
            );
        }
    }

    #[test]
    fn another_name_on_a_bound_machine_is_a_mismatch() {
        let (_dir, cfg) = temp_cfg();
        write_marker_only(&cfg, "demo-book").unwrap();
        std::fs::write(bound_path(&cfg), bound_of(VALUE, "demo-book")).unwrap();
        let mut seen = vec![state_of(&cfg)];
        // 묶인 기계에서 표시의 이름만 바꿔 넣는다.
        std::fs::write(marker_path(&cfg), "demo-mini\n").unwrap();
        seen.push(state_of(&cfg));
        // 다른 기계로 베껴 온 폴더도 어긋남이다.
        std::fs::write(marker_path(&cfg), "demo-book\n").unwrap();
        crate::machine::testing::set(&cfg, Some(OTHER));
        seen.push(state_of(&cfg));
        // 그 기계의 값을 읽지 못하면 확인 못 함이다.
        crate::machine::testing::set(&cfg, None);
        seen.push(state_of(&cfg));
        assert_eq!(
            seen,
            [
                MarkState::Bound,
                MarkState::Mismatch,
                MarkState::Mismatch,
                MarkState::Unverified
            ]
        );
    }

    #[test]
    fn a_bound_file_without_a_marker_is_absent() {
        let (_dir, cfg) = temp_cfg();
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(bound_path(&cfg), bound_of(VALUE, "demo-book")).unwrap();
        assert_eq!(
            (bound_path(&cfg), state_of(&cfg)),
            (cfg.with_file_name("this-device.bound"), MarkState::Absent)
        );
        // 빈 표시도 없는 것이다.
        std::fs::write(marker_path(&cfg), " \n").unwrap();
        assert_eq!(state_of(&cfg), MarkState::Absent);
    }

    #[test]
    fn the_machine_is_read_only_when_marker_and_bound_file_are_both_there() {
        let calls = std::cell::Cell::new(0);
        let good = bound_of(VALUE, "demo-book");
        let read = || {
            calls.set(calls.get() + 1);
            Some(VALUE.to_string())
        };
        for (marker, file) in [
            (None, None),
            (None, Some(good.as_str())),
            (Some("demo-book"), None),
            (Some("demo-book"), Some("machine demo\n")),
        ] {
            mark_state_of(marker, file, read);
        }
        // 둘 다 있을 때에만 한 번 불린다.
        assert_eq!(
            (
                calls.get(),
                mark_state_of(Some("demo-book"), Some(good.as_str()), read),
                calls.get()
            ),
            (0, MarkState::Bound, 1)
        );
    }

    #[test]
    fn deployed_on_lists_projects_in_config_order() {
        let mut a = project(Scope::Personal, Some("demo-home"));
        a.name = "a".into();
        let mut b = project(Scope::Personal, Some("container"));
        b.name = "b".into();
        let mut c = project(Scope::Personal, Some("demo-home"));
        c.name = "c".into();
        let projects = [a, b, c];
        assert_eq!(deployed_on(&projects, "demo-home"), ["a", "c"]);
        assert!(deployed_on(&projects, "demo-mac").is_empty());
    }

    // 그 서버에 떠 있다고 적었고 구분이 같고 막히지 않은 프로젝트만 설정 순서로 냅니다. 다른 서버·container·적지 않은 것,
    // 구분이 다른 것, 원격 주인이 개인 계정이 아닌 것은 빠지고, 서버가 아니면 빈 목록입니다.
    #[test]
    fn linkable_projects_skip_blocked_other_scope_and_other_places() {
        use DeviceKind::{Pc, Server};
        use Scope::{Company, Personal};
        let named = |name: &str, scope: Scope, deployed: Option<&str>| ProjectConfig {
            name: name.into(),
            ..project(scope, deployed)
        };
        let remote = |url: &str, p: ProjectConfig| ProjectConfig {
            remote: Some(url.into()),
            ..p
        };
        let cfg = Config {
            identity: IdentityConfig {
                personal_github_logins: vec!["demo".into()],
            },
            devices: vec![
                dev("demo-mac", Pc, Company),
                dev("demo-home", Server, Personal),
                dev("demo-legacy", Server, Company),
            ],
            projects: vec![
                named("demo-c", Personal, Some("demo-home")),
                named("demo-other", Personal, Some("demo-legacy")),
                named("demo-box", Personal, Some("container")),
                named("demo-none", Personal, None),
                named("demo-company", Company, Some("demo-home")),
                remote(
                    "git@example.com:acme/demo-x.git",
                    named("demo-blocked", Personal, Some("demo-home")),
                ),
                remote(
                    "git@example.com:demo/demo-a.git",
                    named("demo-a", Personal, Some("demo-home")),
                ),
            ],
            ..Config::default()
        };
        let names = |server: &DeviceEntry| -> Vec<String> {
            linkable_projects(&cfg, server)
                .into_iter()
                .map(|p| p.name.clone())
                .collect()
        };
        assert_eq!(names(&cfg.devices[1]), ["demo-c", "demo-a"]);
        // 회사 서버에 떠 있다고 적은 개인 프로젝트는 구분이 달라 빠집니다.
        assert!(names(&cfg.devices[2]).is_empty());
        // 서버가 아니면 이름이 같아도 빈 목록입니다.
        assert!(names(&dev("demo-home", Pc, Personal)).is_empty());
    }

    // 서버 하나에 대해 설정의 프로젝트는 잇는 목록, 가리키기만 하는 목록, 가리는 데만 쓰는 목록 가운데 꼭 하나에 듭니다.
    // 회사 프로젝트와 막힌 프로젝트는 그 서버에 떠 있다고 적지 않아도 가리는 데만 쓰는 목록에만 듭니다.
    #[test]
    fn every_project_falls_in_exactly_one_of_the_three_lists() {
        use DeviceKind::Server;
        use Scope::{Company, Personal};
        let named = |name: &str, scope: Scope, deployed: Option<&str>| ProjectConfig {
            name: name.into(),
            ..project(scope, deployed)
        };
        let cfg = Config {
            identity: IdentityConfig {
                personal_github_logins: vec!["demo".into()],
            },
            devices: vec![
                dev("demo-home", Server, Personal),
                dev("demo-legacy", Server, Company),
            ],
            projects: vec![
                named("demo-c", Personal, Some("demo-home")),
                named("demo-none", Personal, None),
                named("demo-box", Personal, Some("container")),
                named("demo-company", Company, None),
                ProjectConfig {
                    remote: Some("git@example.com:acme/demo-x.git".into()),
                    ..named("demo-blocked", Personal, Some("demo-legacy"))
                },
            ],
            ..Config::default()
        };
        let server = &cfg.devices[0];
        let lists = [
            linkable_projects(&cfg, server),
            other_projects(&cfg, server),
            guard_only_projects(&cfg, server.scope),
        ];
        let names = |list: &[&ProjectConfig]| -> Vec<String> {
            list.iter().map(|p| p.name.clone()).collect()
        };
        for p in &cfg.projects {
            let homes = lists
                .iter()
                .filter(|list| list.iter().any(|q| std::ptr::eq(*q, p)))
                .count();
            assert_eq!(homes, 1, "{}", p.name);
        }
        assert_eq!(names(&lists[0]), ["demo-c"]);
        assert_eq!(names(&lists[1]), ["demo-none", "demo-box"]);
        assert_eq!(names(&lists[2]), ["demo-company", "demo-blocked"]);
    }

    #[test]
    fn ssh_alias_takes_letters_digits_and_four_marks() {
        for alias in [
            "demo-mini",
            "demo-server",
            "demo_mini",
            "DEMO-Mini2",
            "a",
            "9",
            ".demo",
            "_demo",
            "a.b_c-d@e",
        ] {
            assert_eq!(ssh_alias_problem(alias), None, "{alias:?}");
        }
    }

    #[test]
    fn ssh_alias_refuses_a_leading_dash_and_other_characters() {
        let rule = "영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다.";
        for alias in [
            "-demo",
            "-oProxyCommand=x",
            // 맨 앞 `-`는 `@` 규칙보다 먼저 봅니다.
            "-a@b",
            "demo mini",
            " demo",
            "demo ",
            "demo/mini",
            "demo:22",
            "demo%h",
            "a;b",
            "$(x)",
            "`x`",
            "'demo'",
            "\"demo\"",
            "demo\n",
            "demo\t",
            "demo\u{1b}[2J",
            "데모",
            // 쓸 수 없는 글자도 `@` 규칙보다 먼저 봅니다.
            "@demo mini",
        ] {
            assert_eq!(ssh_alias_problem(alias), Some(rule), "{alias:?}");
        }
    }

    #[test]
    fn ssh_alias_takes_one_at_sign_not_at_an_end() {
        let at_rule = "영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다. @는 한 번까지이고 맨 앞이나 맨 끝에 올 수 없습니다.";
        for alias in ["demo@demo-server", "a@b"] {
            assert_eq!(ssh_alias_problem(alias), None, "{alias:?}");
        }
        for alias in [
            "@demo-mini",
            "demo@",
            "@",
            "@@",
            "a@b@c",
            "demo@@demo-mini",
            // 301글자입니다. `@` 규칙은 길이보다 먼저 봅니다.
            &format!("@{}", "a".repeat(300)),
        ] {
            assert_eq!(ssh_alias_problem(alias), Some(at_rule), "{alias:?}");
        }
    }

    #[test]
    fn ssh_alias_is_1_to_255_characters() {
        let rule = "영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다.";
        let length_rule =
            "영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다. 255글자까지입니다.";
        // 마지막은 `@`가 든 255글자입니다.
        for alias in ["a", &"a".repeat(255), &format!("demo@{}", "a".repeat(250))] {
            assert_eq!(ssh_alias_problem(alias), None, "{alias:?}");
        }
        for alias in [&"a".repeat(256), &"a".repeat(10_000)] {
            assert_eq!(ssh_alias_problem(alias), Some(length_rule), "{alias:?}");
        }
        // 쓸 수 없는 글자는 길이보다 먼저 봅니다.
        let alias = &"가".repeat(300);
        assert_eq!(ssh_alias_problem(alias), Some(rule), "{alias:?}");
    }

    #[test]
    fn an_empty_ssh_alias_says_to_remove_the_line() {
        let empty = "비어 있습니다. 접속하지 않으려면 ssh 줄을 지우세요";
        let rule = "영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다.";
        let alias = "";
        assert_eq!(ssh_alias_problem(alias), Some(empty), "{alias:?}");
        // 다듬지 않으므로 공백뿐인 글은 빈 글이 아닙니다.
        let alias = "   ";
        assert_eq!(ssh_alias_problem(alias), Some(rule), "{alias:?}");
    }
}
