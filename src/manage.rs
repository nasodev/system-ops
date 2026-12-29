// 등록한 프로젝트, 장비, 장비 항목, 훑을 폴더, 숨긴 후보, 개인 계정 목록을 더하고 빼는 로직입니다.
// CLI(`project add` 등)와 화면 서버가 같이 씁니다. 모두 설정을 읽고, 고치고, 저장합니다.
// 설정 파일 위치(cfg_path), 데이터 폴더(data_dir), 홈 폴더(home), 지금 폴더(cwd)를 인자로 받아서
// 환경변수나 현재 폴더에 기대지 않으므로 테스트에서 임시 폴더로 그대로 돌릴 수 있습니다.

use std::path::Path;

use anyhow::{Context, bail};

use crate::agent::hands::hands;
use crate::check::{
    CheckError, check_running, purge_device, purge_item, purge_item_outside, purge_project,
    purge_unkept_devices, with_check_lock,
};
use crate::collect::base::{BaseRead, BaseUnreadable, base_problem, project_remotes, resolve_base};
use crate::collect::git::classify_remote;
use crate::config::{
    Config, ConfigError, DeviceEntry, HandoffConfig, HiddenItem, ItemConfig, ItemKind, Opinion,
    ProjectConfig, last_saved_path, parse_source,
};
use crate::copy::sync::{CopyEnd, drop_copy, odd_line};
use crate::devices::{
    MarkState, NOT_BOUND_TEXT, bound_text, deployed_on, deployed_problem, device_name_problem,
    mark_state, marker_path, read_marker, write_bound_held, write_marker_held,
};
use crate::folder::{FolderRemote, RemotePick, inspect_folder, inspect_git, pick_remote};
use crate::mode::{Mode, auto_value, mode_of, mode_text};
use crate::model::{DeviceKind, ProjectKind, Scope};
use crate::net::cache::write_private;
use crate::opinion::{self, NotSaved, PrintedValues, not_saved};
use crate::paths;
use crate::plugins::claude::scope_for;
use crate::reach::script::ask_problem;
use crate::registry::{check_register, login_in_use, name_problem};
use crate::repo_ref::same_repository;
use crate::report::ReportFile;
use crate::save_lock::{SaveLock, with_save_lock};
use crate::turn_on::{AgreedNoWait, Confirmed};

// 등록을 고치거나 지우는 일이 거절된 까닭 가운데 부르는 쪽이 따로 알아야 하는 것입니다.
// anyhow::Error에 담겨 나오며, `err.downcast_ref::<ManageError>()`로 꺼내 볼 수 있습니다. 화면 API는 404로 바꿉니다.
// 모두 "찾을 수 없음"이라 이름 끝이 같습니다. 부르는 쪽이 `ManageError::…NotFound`로 적으므로 그대로 둡니다.
#[allow(clippy::enum_variant_names)]
#[derive(Debug, thiserror::Error)]
pub enum ManageError {
    #[error("프로젝트를 찾을 수 없습니다: {0}")]
    ProjectNotFound(String),
    #[error("장비를 찾을 수 없습니다: {0}")]
    DeviceNotFound(String),
    // kind는 종류의 한국어 이름(ItemKind::ko)입니다. elsewhere는 같은 종류·이름의 항목이 있는 다른 장비입니다.
    // (장비가 정해진 항목만, 설정의 장비 차례) 있으면 글 끝에 --device로 가리키라는 말을 덧붙입니다. (elsewhere_hint)
    #[error("장비 항목을 찾을 수 없습니다: {kind} {name}{}", elsewhere_hint(.elsewhere))]
    ItemNotFound {
        kind: &'static str,
        name: String,
        elsewhere: Vec<String>,
    },
}

// 화면의 고치기가 안내만 (런타임 기본)인 항목을 자동 업데이트로 바꾸게 되어 거절한 것입니다. (edit_item_from_screen)
// "찾을 수 없음"이 아니라 ManageError에 넣지 않습니다. 화면 API는 이 글 그대로 400으로 답합니다.
#[derive(Debug, thiserror::Error)]
#[error(
    "화면에서는 이 고치기를 하지 못합니다. 이 항목이 언어 런타임이 아니게 되어 업데이트 방식이 안내만 (런타임 기본)에서 자동 업데이트로 바뀌기 때문입니다. 터미널에서 system-ops item edit program <이름> --device <장비> 로 고치세요"
)]
pub struct LeavesRuntime;

// 터미널의 고치기가 안내만 (런타임 기본)인 항목을 자동 업데이트로 바꾸었을 때 알리는 줄입니다. (edit_item_telling)
pub const LEFT_RUNTIME_LINE: &str = "언어 런타임이 아니게 되어 업데이트 방식이 안내만 (런타임 기본)에서 자동 업데이트로 바뀌었습니다. 봇이 올리지 않게 하려면 system-ops item edit program <이름> --device <장비> --update never를 쓰세요";

// 프로젝트를 등록하는 요청입니다.
// 폴더(path)가 있으면 원격과 하위 폴더는 폴더에서 읽고 remote는 쓰지 않습니다. 폴더가 없을 때만 remote를 적습니다.
pub struct AddProject {
    pub path: Option<String>,
    pub remote: Option<String>,
    // 폴더에 원격이 여럿이고 origin이 없을 때 쓸 원격의 이름입니다.
    pub remote_name: Option<String>,
    // 없으면 폴더 이름입니다.
    pub name: Option<String>,
    pub scope: Scope,
    pub kind: Option<ProjectKind>,
    // 떠 있는 곳입니다. ("container" 또는 등록한 서버의 이름) 빈 글은 적지 않은 것입니다.
    pub deployed: Option<String>,
    // 점검이 읽을 기준 가지의 이름입니다. (원격 이름은 붙이지 않습니다) 빈 글은 적지 않은 것입니다.
    pub base: Option<String>,
    // 봇이 고치는 데까지입니다. (개인 프로젝트만) 앞뒤 공백을 떼고 빈 글은 적지 않은 것입니다. 구분에 맞지 않으면 설정 검사가 거절합니다.
    pub auto_fix: Option<String>,
    // 넘길 곳의 이름입니다. (회사 프로젝트만) 앞뒤 공백을 떼고 빈 글은 적지 않은 것입니다. 구분에 맞지 않으면 설정 검사가 거절합니다.
    pub handoff: Option<String>,
    // 열쇠 파일입니다. (폴더 없이 원격 주소로 등록한 개인 프로젝트만) 앞뒤 공백을 떼고 빈 글은 적지 않은 것입니다.
    // `~/`는 풀지 않고 적힌 대로 저장합니다. 맞지 않으면 설정 검사가 거절합니다.
    pub key: Option<String>,
}

// 등록한 프로젝트를 고치는 요청입니다. None인 칸은 그대로 둡니다.
// kind, deployed, base, auto_fix, handoff, key는 Some(None)이면 지웁니다. reread면 폴더에서 원격과 하위 폴더를 다시 읽습니다.
pub struct EditProject {
    pub name: Option<String>,
    pub scope: Option<Scope>,
    pub path: Option<String>,
    pub kind: Option<Option<ProjectKind>>,
    pub reread: bool,
    pub deployed: Option<Option<String>>,
    pub base: Option<Option<String>>,
    // Some(None)이면 지웁니다.
    pub auto_fix: Option<Option<String>>,
    // Some(None)이면 지웁니다.
    pub handoff: Option<Option<String>>,
    // Some(None)이면 지웁니다.
    pub key: Option<Option<String>>,
}

// 고친 프로젝트, 구분을 바꿔 지운 칸의 이름("auto_fix", "handoff", "key"), 폴더를 적어 지운 칸의 이름("key")이다.
#[derive(Clone, Debug, PartialEq)]
pub struct EditedProject {
    pub project: ProjectConfig,
    pub cleared: Vec<&'static str>,
    pub folder_cleared: Vec<&'static str>,
    // 복사본의 줄입니다(copy_line이 지은 것). 알릴 것이 없으면 None입니다.
    pub copy: Option<String>,
}

// 장비를 더하는 요청입니다. this면 더하면서 이 장비로 정합니다.
pub struct AddDevice {
    pub name: String,
    pub kind: DeviceKind,
    pub scope: Scope,
    pub this: bool,
    // ssh 별칭입니다. 앞뒤 공백을 떼고, 빈 글은 적지 않은 것으로 봅니다.
    pub ssh: Option<String>,
}

// 등록한 장비를 고치는 요청입니다. None인 칸은 그대로 둡니다.
// this가 true면 이 장비로 정합니다. false는 "그대로"입니다. (표시를 푸는 길은 없습니다)
pub struct EditDevice {
    pub name: Option<String>,
    pub kind: Option<DeviceKind>,
    pub scope: Option<Scope>,
    pub this: bool,
    // None은 그대로, Some(None)은 지움, Some(Some(글))은 바꿈입니다. 빈 글은 그대로 둡니다.
    pub ssh: Option<Option<String>>,
}

// 장비 항목을 등록하는 요청입니다. 종류에 맞지 않는 칸에 값이 있으면 거절합니다.
#[derive(Clone)]
pub struct AddItem {
    pub kind: ItemKind,
    // 도구는 없으면 폴더 이름입니다. 그 밖의 종류는 꼭 있어야 합니다.
    pub name: Option<String>,
    // 프로그램에는 쓸 수 없습니다. 없으면 기본값입니다. (add_item)
    pub scope: Option<Scope>,
    // 도구의 폴더입니다.
    pub path: Option<String>,
    // 도구가 견줄 원격의 이름입니다.
    pub remote: Option<String>,
    // 프로그램의 실행 명령입니다.
    pub command: Option<String>,
    // 프로그램의 최신을 읽는 곳입니다.
    pub source: Option<String>,
    // 항목이 있는 장비입니다. 없거나 빈 글이면 이 장비입니다. (target_device)
    pub device: Option<String>,
    // 프로그램의 업데이트 방식입니다. Some이면 올려도 됨으로 등록하고, 설정 저장의 잠금 안에서 다시 지은 값이 켜는 걸음이
    // 찍은 값과 같을 때만 저장합니다. 그 값은 켜는 걸음만 짓습니다. 화면 API는 늘 None입니다.
    pub allow: Option<Confirmed>,
    // 프로그램의 기다리지 않음입니다. Some이면 켜서 등록합니다. 그 값은 묻는 걸음(turn_on::agree_no_wait)만 짓습니다.
    // 화면 API는 늘 None입니다.
    pub no_wait: Option<AgreedNoWait>,
}

// 고치거나 지울 항목입니다. device가 없거나 빈 글이면 이 장비, 이 장비도 없으면 장비가 정해지지 않은 항목입니다.
pub struct ItemRef {
    pub device: Option<String>,
    pub kind: ItemKind,
    pub name: String,
}

// 등록한 장비 항목을 고치는 요청입니다. None인 칸은 그대로 둡니다. command·source는 Some(None)이면 지웁니다.
// 빈 글은 등록할 때처럼 봅니다. 빈 폴더는 거절하고, 빈 원격 이름·명령·읽는 곳은 적지 않은 것이라 그대로 둡니다.
// 종류와 이름은 고치지 않습니다. (지우고 다시 등록합니다)
#[derive(Clone)]
pub struct EditItem {
    pub scope: Option<Scope>,
    pub path: Option<String>,
    pub remote: Option<String>,
    pub command: Option<Option<String>>,
    pub source: Option<Option<String>>,
    // 프로그램의 업데이트 방식입니다. None은 그대로입니다. 화면 API는 늘 None입니다.
    pub update: Option<SetOpinion>,
    // 프로그램의 기다리지 않음입니다. None은 그대로입니다. 화면 API는 늘 None입니다.
    pub no_wait: Option<SetWait>,
}

// 기다리지 않음을 고치는 요청입니다. 켜는 것은 묻는 걸음이 받아 낸 값(AgreedNoWait)과 함께만 줄 수 있고, 끄는 것(Wait)은
// 묻지 않으며 키를 지웁니다.
#[derive(Clone)]
pub enum SetWait {
    Wait,
    NoWait(AgreedNoWait),
}

// 기다리지 않음을 켜기 전에 찍을 것입니다. installs는 고친 뒤의 항목을 봇이 까는가(hands가 install)입니다.
pub struct NoWaitLook {
    pub device: Option<String>,
    pub name: String,
    pub installs: bool,
}

// 새 항목에 적을 업데이트 방식입니다. Unset은 --update를 적지 않은 것(화면에서 더한 것도)이라 칸을 적지 않습니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewMode {
    Unset,
    Auto,
    Allow,
    Never,
}

// 업데이트 방식을 고치는 요청입니다. 올려도 됨은 켜는 걸음이 찍고 받아 낸 값(Confirmed)과 함께만 줄 수 있고, 설정 저장의 잠금
// 안에서 다시 지은 값이 그 값과 같을 때만 저장합니다. Notify(`--update auto`)와 Never(잠금)는 견주지 않고 저장합니다
// (Notify는 런타임 꼴에만 "auto"를 적고, 그 밖에는 키를 지웁니다).
#[derive(Clone)]
pub enum SetOpinion {
    Notify,
    Allow(Confirmed),
    Never,
}

// 켜는 걸음의 차례 1이 지은 것입니다. 찍을 값과, 그 항목이 이미 올려도 됨이었는지입니다.
pub struct Preview {
    pub printed: PrintedValues,
    pub was_allowed: bool,
}

// 폴더 경로를 저장할 한 꼴로 맞춥니다. 폴더가 있는지는 보지 않습니다.
// 상대 경로는 cwd 기준의 절대 경로로 바꾸고(나중에 check를 다른 폴더에서 돌려도 같은 폴더를 가리키게),
// 글자만으로 다듬어(`.`과 `..`, 겹친 `/`와 끝의 `/`를 없앰, paths::folder_path) 홈 아래 경로는 `~/…`로 줄입니다.
// 링크는 풀지 않습니다. (링크를 지나는 경로는 적힌 그대로 저장하고, 견줄 때만 실제 경로로 봅니다. same_folder)
fn folder_form(path: &str, home: &Path, cwd: &Path) -> String {
    let folder = paths::folder_path(path.trim(), home, cwd);
    paths::collapse_home_with(&folder.to_string_lossy(), home)
}

// 적힌 폴더(어떤 꼴이든)를 견줄 꼴입니다. (paths::FolderKey)
fn folder_key(path: &str, home: &Path, cwd: &Path) -> paths::FolderKey {
    paths::FolderKey::new(&paths::folder_path(path.trim(), home, cwd))
}

// 폴더를 받는 일에서 빈 글이나 공백뿐인 글은 지금 폴더(cwd, 화면 API에서는 홈)로 읽지 않고 거절합니다.
fn need_folder(path: &str) -> anyhow::Result<()> {
    if path.trim().is_empty() {
        bail!("폴더를 입력하세요");
    }
    Ok(())
}

// folder_form과 같고, 그 폴더가 있어야 합니다.
fn stored_folder(path: &str, home: &Path, cwd: &Path) -> anyhow::Result<String> {
    let form = folder_form(path, home, cwd);
    if !paths::expand_tilde_with(&form, home).is_dir() {
        bail!("폴더를 찾을 수 없습니다: {form}");
    }
    Ok(form)
}

// 적어 둔 폴더(stored)가 form과 같은 폴더인지입니다. 적힌 꼴이 달라도(`~/…`와 절대 경로, `.`과 `..`, 겹친 `/`와 끝의 `/`,
// 링크를 지나는 경로) 같은 폴더면 같습니다. 둘 다 있는 폴더면 링크를 푼 실제 경로로, 아니면 다듬은 경로로 견줍니다.
// (옛 버전이나 손으로 적은 값도 고쳐 쓰지 않고 이렇게 견주기만 합니다)
fn same_folder(stored: Option<&str>, form: &str, home: &Path, cwd: &Path) -> bool {
    stored.is_some_and(|path| folder_key(path, home, cwd).same(&folder_key(form, home, cwd)))
}

// 그 폴더(folder_form의 꼴)를 쓰는 이 장비의 도구(Config::is_local_item)입니다. skip은 고치는 항목의 자리이고,
// 그 항목과는 견주지 않습니다. 다른 장비의 도구에 적힌 폴더는 그 장비의 것이라 견주지 않습니다.
// 프로젝트와 도구를 등록하거나 고칠 때 도구의 폴더를 견주는 곳은 모두 이 함수를 거칩니다(refuse_tool_folder,
// refuse_taken_folder). 그래서 이 장비의 도구만 보는 규칙을 여기 한 곳에 둡니다.
fn tool_at<'a>(
    cfg: &'a Config,
    skip: Option<usize>,
    form: &str,
    home: &Path,
    cwd: &Path,
) -> Option<&'a ItemConfig> {
    cfg.items
        .iter()
        .enumerate()
        .find(|(index, item)| {
            Some(*index) != skip
                && item.kind == ItemKind::Tool
                && cfg.is_local_item(item)
                && same_folder(item.path.as_deref(), form, home, cwd)
        })
        .map(|(_, item)| item)
}

// 프로젝트로 등록할 폴더(folder_form의 꼴)가 이 장비의 도구로 등록돼 있으면 거절합니다. (한 폴더는 프로젝트와 도구 가운데
// 하나로만 등록합니다) 다른 장비의 도구에 적힌 폴더는 그 장비의 것이라 견주지 않습니다.
fn refuse_tool_folder(cfg: &Config, form: &str, home: &Path, cwd: &Path) -> anyhow::Result<()> {
    if let Some(tool) = tool_at(cfg, None, form, home, cwd) {
        bail!("도구로 등록한 폴더입니다: {}", tool.name);
    }
    Ok(())
}

// 원격 이름들을 쉼표로 이은 글입니다.
fn remote_names(remotes: &[FolderRemote]) -> String {
    if remotes.is_empty() {
        return "없음".to_string();
    }
    let names: Vec<&str> = remotes.iter().map(|r| r.name.as_str()).collect();
    names.join(", ")
}

// 폴더의 원격 가운데 등록할 것을 골라 그 주소(사용자 정보를 가린 값)를 돌려줍니다. 원격이 없으면 None입니다.
// origin이 있으면 언제나 origin입니다. 그때 다른 원격을 이름(wanted)으로 고르면 거절합니다. (점검도 origin과 견줍니다)
// origin이 없으면 고른 이름의 원격, 없으면 하나뿐인 원격입니다.
// 원격이 여럿이고 origin이 없으면 지금 등록한 원격(current)과 같은 저장소를 쓰고, 그것도 없으면 이름들을 알려 주며 거절합니다.
fn chosen_remote(
    remotes: &[FolderRemote],
    wanted: Option<&str>,
    current: Option<&str>,
) -> anyhow::Result<Option<String>> {
    let has_origin = remotes.iter().any(|r| r.name == "origin");
    if has_origin && wanted.is_some_and(|name| name != "origin") {
        bail!("이 폴더에는 origin이 있어 다른 원격을 고를 수 없습니다");
    }
    if let Some(name) = wanted
        && !remotes.iter().any(|r| r.name == name)
    {
        bail!(
            "폴더에 그 이름의 원격이 없습니다: {name} (있는 원격: {})",
            remote_names(remotes)
        );
    }
    match pick_remote(remotes, wanted) {
        RemotePick::One(remote) => Ok(Some(remote.url)),
        RemotePick::None => Ok(None),
        RemotePick::Choose(list) => {
            if let Some(same) = list
                .iter()
                .find(|r| current.is_some() && same_repository(current, Some(&r.url)))
            {
                return Ok(Some(same.url.clone()));
            }
            bail!(
                "원격이 여럿이고 origin이 없습니다. 쓸 원격을 고르세요: {}",
                remote_names(&list)
            )
        }
    }
}

// 떠 있는 곳을 저장할 꼴로 맞춥니다. 앞뒤 공백을 떼고, 빈 글은 적지 않은 것(None)으로 봅니다.
fn deployed_form(deployed: Option<&str>) -> Option<String> {
    deployed
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_string)
}

// 떠 있는 곳이 `container`도, 등록한 같은 구분의 서버도 아니면 그 까닭(DeployedProblem의 글)으로 거절합니다.
fn check_deployed(devices: &[DeviceEntry], project: &ProjectConfig) -> anyhow::Result<()> {
    match deployed_problem(devices, project) {
        Some(problem) => Err(problem.into()),
        None => Ok(()),
    }
}

// 기준 가지를 저장할 꼴로 맞춥니다. 앞뒤 공백을 떼고, 빈 글은 적지 않은 것(None)으로 봅니다.
// 적은 이름은 base_problem으로 보고, 쓸 수 없으면 그 까닭으로 거절합니다.
fn base_form(base: Option<&str>) -> anyhow::Result<Option<String>> {
    let Some(base) = base.map(str::trim).filter(|b| !b.is_empty()) else {
        return Ok(None);
    };
    if let Some(problem) = base_problem(base) {
        bail!("{problem}");
    }
    Ok(Some(base.to_string()))
}

// 폴더가 있는 프로젝트의 기준 가지를 읽을 수 있어야 합니다. 읽을 수 없으면 그 까닭으로 거절합니다.
// 기준 가지를 적지 않았거나 폴더가 없는 프로젝트는 보지 않습니다. 이름은 base_form으로 미리 걸러 둡니다.
// 저장소는 읽기만 합니다. (받아 오지 않습니다)
fn check_base_readable(home: &Path, project: &ProjectConfig) -> anyhow::Result<()> {
    let (Some(_), Some(path)) = (project.base.as_deref(), project.path.as_deref()) else {
        return Ok(());
    };
    // 적어 둔 폴더는 점검이 여는 것과 같은 꼴로 엽니다. (손으로 적은 `~//a`도 홈 아래의 a입니다)
    let folder = paths::stored_folder_path(path, home);
    if let BaseRead::Unreadable { reason, branch } = resolve_base(&folder, project)? {
        // `origin/main`처럼 원격 이름을 붙여 적은 것은 받아 와도 읽히지 않으므로, 원격 이름을 빼라고 알립니다.
        if let Some(rest) = without_remote_name(&folder, project, &branch)? {
            bail!("원격 이름은 빼고 가지 이름만 적으세요: {rest}");
        }
        match reason {
            BaseUnreadable::NotFetched => bail!(
                "받아 둔 가지가 없습니다: {branch}. 그 폴더에서 git fetch를 한 뒤 다시 하세요"
            ),
            BaseUnreadable::NoLocalBranch => bail!("그 이름의 가지가 없습니다: {branch}"),
            BaseUnreadable::NotGit => {
                bail!("git 저장소가 아닌 폴더에는 기준 가지를 적을 수 없습니다")
            }
            BaseUnreadable::SubdirMissing => bail!("기준 가지에 이 폴더가 없습니다: {branch}"),
        }
    }
    Ok(())
}

// 기준 가지 branch가 `<원격>/<나머지>`이고, <원격>이 그 저장소의 원격이며, <나머지>를 기준 가지로 적으면 읽히면
// <나머지>를 돌려줍니다. 아니면 None입니다. 저장소는 읽기만 합니다.
fn without_remote_name(
    folder: &Path,
    project: &ProjectConfig,
    branch: &str,
) -> anyhow::Result<Option<String>> {
    for remote in project_remotes(folder, project)? {
        let Some(rest) = branch.strip_prefix(&format!("{}/", remote.name)) else {
            continue;
        };
        // 쓸 수 없는 이름은 git에 넘기지 않습니다. (resolve_base가 오류를 냅니다)
        if base_problem(rest).is_some() {
            continue;
        }
        let trial = ProjectConfig {
            base: Some(rest.to_string()),
            ..project.clone()
        };
        if let BaseRead::Tree { .. } = resolve_base(folder, &trial)? {
            return Ok(Some(rest.to_string()));
        }
    }
    Ok(None)
}

// 프로젝트를 등록하고 저장합니다. 등록한 프로젝트를 돌려줍니다.
// 폴더가 있으면 원격과 하위 폴더를 폴더에서 읽고, 폴더는 `~/…` 꼴로 저장합니다. 이름의 기본값은 폴더 이름입니다.
// 이름이 겹치거나, 이미 등록한 폴더·같은 저장소의 같은 위치이거나, 개인 구분이 원격 주소와 맞지 않으면
// 저장하지 않고 그 까닭(RegisterError의 글)으로 끝납니다. 떠 있는 곳이 맞지 않아도 그 까닭으로 끝납니다.
// 그 폴더가 도구로 등록돼 있어도 거절합니다. (refuse_tool_folder)
// 기준 가지를 적었고 폴더가 있으면 그 폴더에서 읽히는지 보고, 읽을 수 없으면 그 까닭으로 끝납니다. (check_base_readable)
// 폴더를 적었는데 빈 글이거나 공백뿐이면 설정을 읽기 전에 거절합니다. (need_folder)
// 점검 결과는 건드리지 않으므로 점검 잠금을 잡지 않습니다.
// 설정을 읽기 전부터 저장한 뒤까지 설정 저장의 잠금을 쥡니다. 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn add_project(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    req: AddProject,
) -> anyhow::Result<ProjectConfig> {
    if let Some(path) = &req.path {
        need_folder(path)?;
    }
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        let deployed = deployed_form(req.deployed.as_deref());
        let base = base_form(req.base.as_deref())?;
        let project = match &req.path {
            Some(path) => {
                let path = stored_folder(path, home, cwd)?;
                refuse_tool_folder(&cfg, &path, home, cwd)?;
                let folder = paths::expand_tilde_with(&path, home);
                let info = inspect_folder(&folder)?;
                let folder_name = folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                ProjectConfig {
                    name: req
                        .name
                        .as_deref()
                        .unwrap_or(&folder_name)
                        .trim()
                        .to_string(),
                    scope: req.scope,
                    remote: chosen_remote(&info.remotes, req.remote_name.as_deref(), None)?,
                    subdir: info.subdir,
                    base,
                    path: Some(path),
                    kind: req.kind,
                    deployed,
                    auto_fix: filled(req.auto_fix.as_deref()),
                    handoff: filled(req.handoff.as_deref()),
                    key: filled(req.key.as_deref()),
                }
            }
            // 폴더 없이 등록할 때만 원격 주소를 직접 적습니다. 토큰 같은 사용자 정보는 가려서 저장합니다.
            None => ProjectConfig {
                name: req.name.as_deref().unwrap_or_default().trim().to_string(),
                scope: req.scope,
                remote: req
                    .remote
                    .as_deref()
                    .map(str::trim)
                    .filter(|url| !url.is_empty())
                    .map(|url| classify_remote("", url).url),
                subdir: None,
                base,
                path: None,
                kind: req.kind,
                deployed,
                auto_fix: filled(req.auto_fix.as_deref()),
                handoff: filled(req.handoff.as_deref()),
                key: filled(req.key.as_deref()),
            },
        };
        check_register(&cfg.projects, &project, &cfg.identity)?;
        check_deployed(&cfg.devices, &project)?;
        check_base_readable(home, &project)?;
        cfg.projects.push(project.clone());
        cfg.validate()?;
        cfg.save_held(cfg_path, held)?;
        Ok(project)
    })
}

// 등록한 프로젝트를 고치고 저장합니다. 고친 프로젝트를 돌려줍니다.
// 폴더가 바뀌거나 reread면 원격과 하위 폴더를 폴더에서 다시 읽습니다. 등록할 때와 같은 규칙으로 검사합니다.
// 폴더를 다른 곳으로 옮길 때 그 폴더가 도구로 등록돼 있으면 거절합니다. (같은 폴더를 다시 적을 때는 보지 않습니다)
// 떠 있는 곳은 고친 뒤의 구분과 함께 다시 봅니다. 구분을 고쳐 떠 있는 서버와 어긋나도 거절합니다.
// 기준 가지는 새로 적거나 고칠 때, 그리고 기준 가지가 적힌 프로젝트의 폴더를 바꾸거나 다시 읽을 때 읽히는지 봅니다.
// 읽을 수 없으면 거절합니다. 이름, 구분, 종류, 떠 있는 곳만 고칠 때는 다시 보지 않고, 폴더가 없는 프로젝트는 보지 않습니다.
// 이름, 구분, 폴더, 등록한 원격, 기준 가지 가운데 하나라도 바뀌면 그 프로젝트의 지난 결과를 두 보고서에서 바로 지웁니다. (purge_project)
// 종류만 바꾸거나 다시 읽어도 원격이 그대로면 지우지 않습니다. 떠 있는 곳이 바뀌면 고친 설정의 남는 장비 목록으로 두 보고서를
// 다시 맞춰, 옛 서버의 그 프로젝트 줄과 떠 있는 것의 결과를 바로 지웁니다. (purge_unkept_devices)
// 폴더를 적었는데 빈 글이거나 공백뿐이면 잠금을 잡고 설정을 읽기 전에 거절합니다. (need_folder)
// 구분을 바꾸면 다른 구분의 칸(회사로 가면 auto_fix, 개인으로 가면 handoff)을 요청의 두 칸을 입히기 전·검사 전에 지우고 지운 칸의 이름을 돌려줍니다.
// 회사로 바꾸면 key도 지웁니다(auto_fix 다음).
// 요청의 폴더를 입힌 뒤 폴더가 있고 key가 남아 있으면 지워 folder_cleared로 돌려주고, 요청의 key는 그 뒤에 입힙니다.
// (그래서 --path와 --key를 함께 주면 검사가 거절합니다)
// auto_fix, handoff, key만 바꾸면 지난 결과를 지우지 않습니다.
// 이름, 구분, 기준 가지를 바꾸거나 없던 폴더를 적으면 옛 이름의 복사본을 지웁니다. 지우다 오류가 나면 저장하지 않습니다. (drop_copy)
// 점검 잠금 안에서 합니다. 점검이 돌고 있으면 아무것도 바꾸지 않고 CheckError::Busy로 끝납니다.
// 점검 잠금 안에서 설정 저장의 잠금을 쥐고 합니다(점검 잠금 → 설정 저장의 잠금). 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn edit_project(
    cfg_path: &Path,
    data_dir: &Path,
    home: &Path,
    cwd: &Path,
    name: &str,
    req: EditProject,
) -> anyhow::Result<EditedProject> {
    if let Some(path) = &req.path {
        need_folder(path)?;
    }
    with_check_lock(data_dir, move || {
        with_save_lock(cfg_path, |held| {
            let mut cfg = Config::load(cfg_path)?;
            let Some(index) = cfg.projects.iter().position(|p| p.name == name) else {
                return Err(ManageError::ProjectNotFound(name.to_string()).into());
            };
            let old = cfg.projects[index].clone();
            let was_copy = cfg.copy_projects().iter().any(|p| p.name == old.name);
            let mut project = old.clone();
            if let Some(new_name) = &req.name {
                project.name = new_name.trim().to_string();
            }
            if let Some(scope) = req.scope {
                project.scope = scope;
            }
            // 구분을 바꾸면 다른 구분의 칸을 지웁니다. 요청의 auto_fix·handoff를 입히기 전이라 한 번에 새 구분의 칸을 적을 수 있습니다.
            let mut cleared: Vec<&'static str> = Vec::new();
            if project.scope != old.scope {
                match project.scope {
                    Scope::Company => {
                        if project.auto_fix.take().is_some() {
                            cleared.push("auto_fix");
                        }
                        if project.key.take().is_some() {
                            cleared.push("key");
                        }
                    }
                    Scope::Personal => {
                        if project.handoff.take().is_some() {
                            cleared.push("handoff");
                        }
                    }
                }
            }
            if let Some(kind) = req.kind {
                project.kind = kind;
            }
            if let Some(deployed) = &req.deployed {
                project.deployed = deployed_form(deployed.as_deref());
            }
            if let Some(base) = &req.base {
                project.base = base_form(base.as_deref())?;
            }
            if let Some(path) = &req.path {
                let form = stored_folder(path, home, cwd)?;
                if !same_folder(old.path.as_deref(), &form, home, cwd) {
                    refuse_tool_folder(&cfg, &form, home, cwd)?;
                }
                project.path = Some(form);
            }
            if req.path.is_some() || req.reread {
                let Some(path) = project.path.as_deref() else {
                    bail!("폴더 없이 등록한 프로젝트라 폴더에서 원격을 다시 읽을 수 없습니다");
                };
                // 다시 읽기만 할 때는 적어 둔 글 그대로이므로, 점검이 여는 것과 같은 꼴로 엽니다.
                let info = inspect_folder(&paths::stored_folder_path(path, home))?;
                project.remote = chosen_remote(&info.remotes, None, old.remote.as_deref())?;
                project.subdir = info.subdir;
            }
            // 폴더가 있는데 key가 남아 있으면 지웁니다. 요청의 key는 이 뒤에 입혀, 폴더와 함께 주면 검사가 거절합니다.
            let mut folder_cleared: Vec<&'static str> = Vec::new();
            if project.path.is_some() && project.key.take().is_some() {
                folder_cleared.push("key");
            }
            project.auto_fix = edited_text(&project.auto_fix, &req.auto_fix);
            project.handoff = edited_text(&project.handoff, &req.handoff);
            project.key = edited_text(&project.key, &req.key);
            let mut others = cfg.projects.clone();
            others.remove(index);
            check_register(&others, &project, &cfg.identity)?;
            check_deployed(&cfg.devices, &project)?;
            // 기준 가지는 새로 적거나 고칠 때, 그리고 기준 가지가 적힌 프로젝트의 폴더를 바꾸거나 다시 읽을 때만 읽어 봅니다.
            if project.base != old.base || req.path.is_some() || req.reread {
                check_base_readable(home, &project)?;
            }
            cfg.projects[index] = project.clone();
            cfg.validate()?;
            // 복사본은 이름과 기준 가지에 매여 있고, 회사 구분과 폴더가 있는 프로젝트에는 두지 않습니다.
            // 지난 결과보다 먼저 지웁니다. 지우지 못하면 지난 결과를 지우지 않고 저장하지도 않습니다.
            let copy = if project.name != old.name
                || project.scope != old.scope
                || project.base != old.base
                || (old.path.is_none() && project.path.is_some())
            {
                let end = drop_copy(data_dir, cfg_path, &old.name, was_copy)?;
                let still_copy = cfg.copy_projects().iter().any(|p| p.name == project.name);
                copy_line(end, &old.name, &project.name, still_copy)
            } else {
                None
            };
            // 결과를 설정보다 먼저 지웁니다. 저장에 실패해도 회사로 바꾼 프로젝트의 결과가 개인 보고서에 남지 않게 합니다.
            // 폴더가 바뀌었거나 다시 읽어 원격이 바뀌었으면, 지난 결과는 다른 저장소의 것일 수 있어 같이 지웁니다.
            let changed = project.name != old.name
                || project.scope != old.scope
                || project.path != old.path
                || project.remote != old.remote
                || project.base != old.base;
            if changed {
                purge_project(data_dir, &old.name)?;
            }
            // 떠 있는 곳이 바뀌었으면 고친 설정의 남는 장비 목록으로 두 보고서를 다시 맞춥니다. 옛 서버의 그 프로젝트 줄과
            // 떠 있는 것의 결과(deploy.*)가 바로 사라지고, 이 서버로 적었으면 그 프로젝트를 같은 저장소로 가리키던 후보 줄도 빠집니다.
            if project.deployed != old.deployed {
                purge_unkept_devices(data_dir, &cfg)?;
            }
            cfg.save_held(cfg_path, held)?;
            Ok(EditedProject {
                project,
                cleared,
                folder_cleared,
                copy,
            })
        })
    })
}

// 구분을 바꿔 지운 칸을 알리는 한 줄입니다. 터미널과 화면이 함께 씁니다. 지운 것이 없으면 None입니다.
pub fn cleared_line(cleared: &[&str]) -> Option<String> {
    if cleared.is_empty() {
        return None;
    }
    Some(format!("구분을 바꿔 지운 칸: {}", cleared.join(", ")))
}

// 폴더를 적어 지운 칸을 알리는 한 줄입니다. 터미널과 화면이 함께 씁니다. 지운 것이 없으면 None입니다.
pub fn folder_cleared_line(cleared: &[&str]) -> Option<String> {
    if cleared.is_empty() {
        return None;
    }
    Some(format!("폴더를 적어 지운 칸: {}", cleared.join(", ")))
}

// 등록을 지우거나 고칠 때 복사본이 어떻게 됐는지 알리는 한 줄입니다(8.6). 터미널과 화면이 함께 씁니다. 알릴 것이 없으면 None입니다.
// still_copy는 고친 뒤에도 복사본을 두는 프로젝트인가입니다. 그때는 새 이름으로 다시 받는 명령까지 알립니다.
pub fn copy_line(end: CopyEnd, old_name: &str, new_name: &str, still_copy: bool) -> Option<String> {
    match end {
        CopyEnd::Removed if still_copy => Some(format!(
            "복사본을 지웠습니다. system-ops project sync {new_name} 으로 다시 받습니다"
        )),
        CopyEnd::Removed => Some("복사본을 지웠습니다".to_string()),
        CopyEnd::Kept => Some(
            "복사본은 지우지 않았습니다 (상태 파일이 다른 설정의 것이거나 읽지 못함)".to_string(),
        ),
        CopyEnd::Odd => Some(odd_line(old_name)),
        CopyEnd::Untouched => None,
    }
}

// 저장이 알리는 줄을 차례대로 돌려줍니다: 복사본의 줄 → 구분을 바꿔 지운 칸의 줄 → 폴더를 적어 지운 칸의 줄(있는 것만).
// 터미널은 줄마다 표준 오류에, 화면은 `\n`으로 이어 clearedLine에 싣습니다.
pub fn saved_lines(edited: &EditedProject) -> Vec<String> {
    [
        edited.copy.clone(),
        cleared_line(&edited.cleared),
        folder_cleared_line(&edited.folder_cleared),
    ]
    .into_iter()
    .flatten()
    .collect()
}

// 등록을 지우고 저장합니다. 그 프로젝트의 지난 결과도 두 보고서에서 바로 지웁니다. 프로젝트의 폴더와 파일은 건드리지 않습니다.
// 데이터 폴더의 복사본은 지우고 그 줄(copy_line)을 돌려줍니다. 지우다 오류가 나면 저장하지 않습니다. (drop_copy)
// 점검 잠금 안에서 합니다. 점검이 돌고 있으면 아무것도 바꾸지 않고 CheckError::Busy로 끝납니다.
// 점검 잠금 안에서 설정 저장의 잠금을 쥐고 합니다(점검 잠금 → 설정 저장의 잠금). 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn remove_project(
    cfg_path: &Path,
    data_dir: &Path,
    name: &str,
) -> anyhow::Result<Option<String>> {
    with_check_lock(data_dir, || {
        with_save_lock(cfg_path, |held| {
            let mut cfg = Config::load(cfg_path)?;
            if !cfg.projects.iter().any(|p| p.name == name) {
                return Err(ManageError::ProjectNotFound(name.to_string()).into());
            }
            let was_copy = cfg.copy_projects().iter().any(|p| p.name == name);
            cfg.projects.retain(|p| p.name != name);
            // 복사본을 먼저 지웁니다. 지우지 못하면 지난 결과와 설정은 그대로입니다.
            let end = drop_copy(data_dir, cfg_path, name, was_copy)?;
            purge_project(data_dir, name)?;
            cfg.save_held(cfg_path, held)?;
            Ok(copy_line(end, name, name, false))
        })
    })
}

// 장비 이름을 봅니다. 규칙(device_name_problem)에 걸리거나 다른 장비(others)와 겹치면 거절합니다. 이름은 앞뒤 공백을 뗀 것입니다.
fn check_device_name(others: &[DeviceEntry], name: &str) -> anyhow::Result<()> {
    if let Some(problem) = device_name_problem(name) {
        bail!("{problem}");
    }
    if others.iter().any(|d| d.name == name) {
        bail!("같은 이름의 장비가 이미 있습니다");
    }
    Ok(())
}

// 표시 파일에 적힌 이름입니다. 읽지 못한 표시 파일(UTF-8이 아니거나 보통 파일이 아님)은 적혀 있지 않은 것으로 봅니다.
// (Config::load가 안내를 남깁니다) 그래야 이 장비로 정할 때 그 파일을 새로 써서 고칠 수 있습니다.
// 설정을 고치는 쪽이 표시 파일의 글을 그대로 보는 것이고, 어디를 읽고 바꿀지는 정하지 않습니다(그것은 Config::way_to).
// 그래서 way_to로 합치지 않습니다.
// 표시가 이 기계에서 정한 것과 어긋나면(MarkState::Mismatch) 설정 읽기처럼 이 장비가 없는 것으로 보아 None입니다. (결정 9)
fn marked_name(cfg_path: &Path) -> Option<String> {
    let name = read_marker(cfg_path).ok().flatten()?;
    (mark_state(cfg_path, Some(&name)) != MarkState::Mismatch).then_some(name)
}

// 이 장비는 이 도구가 도는 장비라 ssh로 읽지 않습니다. 그래서 적는 것은 거절하고 지우는 것은 받습니다.
const NO_SSH_ON_THIS_DEVICE: &str = "이 장비에는 ssh 별칭을 적지 않습니다";

// 장비를 고친 설정(cfg)을 검사하고 저장합니다. 검사(Config::validate)가 ssh 별칭의 규칙도 봅니다.
// 고치기 전의 장비(devices_before)와 견주어 바뀐 장비의 지난 결과를 지웁니다. (purge_changed_devices)
// 순서는 결과 지우기 → 설정 저장 → 표시 파일 쓰기입니다. (edit_project처럼 저장에 실패해도 다른 구분이나 옛 이름의
// 장비 결과가 보고서에 남지 않게 합니다) 표시 파일은 새 표시(mark)가 지금 파일의 것(marked)과 다를 때만 씁니다.
// 그때 설정 파일 저장이나 표시 파일 쓰기가 실패하면 설정 파일과 마지막 저장 사본을 저장하기 전 그대로 되돌리고
// (없었으면 지우고) 그 오류로 끝납니다. 넘어오기 전 사본은 남깁니다. (put_config_back)
// 설정은 새 표시로 정한 이 장비로 옛 플러그인을 옮긴 것이라, 표시가 쓰이지 않았는데 남으면 안 되기 때문입니다.
// 먼저 지운 결과는 되돌리지 않습니다. (다음 점검이 다시 만듭니다)
// 결과를 지울 수 있으면 부르는 쪽이 점검 잠금을 잡습니다. locked는 부르는 쪽이 그 잠금을 잡고 있는지입니다.
// 잠금 안에서는 바뀐 장비의 지난 결과를 지우고, 그다음 남으면 안 되는 장비의 구역과 프로그램 결과를 두 보고서에서
// 지웁니다. (purge_unkept_devices) 장비의 구분이나 표시를 명령 밖에서 바꾼 뒤에도 장비 결과가 제 것이 아닌 보고서에
// 남지 않게 하려는 것입니다. 잠금 없이 하는 일(표시하지 않고 다른 장비를 더함)은 어느 보고서도 건드리지 않습니다.
// marks는 지금 파일의 표시(marked), 새 표시(mark), 묶을 때 쓸 이 기계의 값(bind)입니다. held는 설정 저장의 잠금을 쥐고 있다는 표입니다.
// bind가 있으면(묶기로 정함. bind_plan) 설정 → 표시(이름이 바뀔 때만) → 묶음 파일의 차례로 씁니다. 묶음 파일을 쓰지 못하면
// 표시 파일을 저장하기 전의 글로 되돌리고(없었으면 지움) 설정도 되돌립니다. 표시를 쓰지 못하면 묶음 파일은 쓰지 않습니다. (결정 7)
fn save_devices(
    cfg_path: &Path,
    data_dir: &Path,
    cfg: &Config,
    devices_before: &[DeviceEntry],
    marks: Marks,
    locked: bool,
    held: &SaveLock,
) -> anyhow::Result<()> {
    let Marks { marked, mark, bind } = marks;
    cfg.validate()?;
    if locked {
        purge_changed_devices(data_dir, cfg, devices_before, marked)?;
        purge_unkept_devices(data_dir, cfg)?;
    }
    let (name, bound) = (mark.filter(|_| mark != marked), mark.zip(bind));
    if name.is_none() && bound.is_none() {
        return cfg.save_held(cfg_path, held);
    }
    let (before, last_saved) = (
        config_text(cfg_path)?,
        config_text(&last_saved_path(cfg_path))?,
    );
    // 읽지 못한 표시는 없던 것으로 본다(되돌릴 때 지운다).
    let marker_before = std::fs::read_to_string(marker_path(cfg_path)).ok();
    // 닫힘이 잡는 것은 공유 참조뿐이라 Copy이고, 여러 번 넘길 수 있습니다.
    let put_back =
        |cause| put_config_back(cfg_path, before.as_deref(), last_saved.as_deref(), cause);
    cfg.save_held(cfg_path, held).map_err(put_back)?;
    if let Some(name) = name {
        write_marker_held(cfg_path, name, held).map_err(put_back)?;
    }
    let Some((name, machine)) = bound else {
        return Ok(());
    };
    write_bound_held(cfg_path, name, machine, held).map_err(|cause| {
        // 표시를 앞의 글로 되돌리고(이 저장이 쓰지 않았으면 같은 글이라 쓰지 않는다) 설정을 되돌린다.
        let marker = put_file_back(
            &marker_path(cfg_path),
            marker_before.as_deref(),
            "이 장비 표시 파일",
        );
        put_back(match marker {
            Ok(()) => cause,
            Err(failure) => anyhow::anyhow!(
                "{cause:#}. 이 장비 표시 파일도 저장하기 전으로 되돌리지 못했습니다: {failure:#}"
            ),
        })
    })
}

// save_devices에 넘기는 표시의 값들입니다. marked는 지금 파일의 표시(marked_name), mark는 이 저장이 남길 표시,
// bind는 묶기로 정했을 때(BindPlan::Bind) 쓸 이 기계의 값입니다.
#[derive(Clone, Copy)]
struct Marks<'a> {
    marked: Option<&'a str>,
    mark: Option<&'a str>,
    bind: Option<&'a str>,
}

// 이 장비 표시를 이 기계에 묶을지의 판정입니다. (결정 7)
// Keep: 묶음 파일을 건드리지 않음. Bind: 묶음 파일을 씀(revert면 설정의 올려도 됨을 모두 되돌림). Unbindable: 이 장비로
// 정하라 했는데 이 기계의 값을 읽지 못해 이름만 씀.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BindPlan {
    Keep,
    Bind { revert: bool },
    Unbindable,
}

// 묶을지를 정하는 순수한 판정입니다. state는 지금 표시의 상태, marked는 marked_name이 준 지금의 이름, mark는 이 저장이
// 남길 표시의 이름, this_asked는 이 장비로 정하라는 요청(EditDevice.this, AddDevice.this), machine_read는 이 기계의 값을
// 읽었는지입니다. 남길 표시가 없으면 그대로이고, 이 장비로 정하라 했으면 이미 같은 이름으로 묶였을 때만 그대로이며 그 밖은
// 값을 읽었으면 묶고 모두 되돌리고 못 읽었으면 묶지 못함입니다. 묶인 채 이 장비의 이름만 바뀌면 되돌리지 않고 다시 묶습니다.
fn bind_plan(
    state: MarkState,
    marked: Option<&str>,
    mark: Option<&str>,
    this_asked: bool,
    machine_read: bool,
) -> BindPlan {
    if mark.is_none() {
        return BindPlan::Keep;
    }
    let bound = state == MarkState::Bound;
    if this_asked {
        if bound && mark == marked {
            BindPlan::Keep
        } else if machine_read {
            BindPlan::Bind { revert: true }
        } else {
            BindPlan::Unbindable
        }
    } else if mark != marked && bound {
        BindPlan::Bind { revert: false }
    } else {
        BindPlan::Keep
    }
}

// 지금 설정 폴더를 읽어 bind_plan으로 정한 판정과, 묶을 때 쓸 이 기계의 값입니다.
// 상태는 표시의 날것 이름으로 정합니다(읽지 못한 표시는 없음). 이 기계의 값은 이 장비로 정하라 했거나 상태가 묶임일 때만
// 읽습니다. 값이 없는데 묶기로 나오면 그대로(Keep)로 돌려줍니다.
fn bind_of(
    cfg_path: &Path,
    marked: Option<&str>,
    mark: Option<&str>,
    this_asked: bool,
) -> (BindPlan, Option<String>) {
    let state = mark_state(cfg_path, read_marker(cfg_path).ok().flatten().as_deref());
    let machine = (this_asked || state == MarkState::Bound)
        .then(|| crate::machine::of(cfg_path))
        .flatten();
    match bind_plan(state, marked, mark, this_asked, machine.is_some()) {
        BindPlan::Bind { .. } if machine.is_none() => (BindPlan::Keep, None),
        plan => (plan, machine),
    }
}

// 장비를 더하거나 고친 한 번의 저장이 돌려주는 것입니다. reverted는 이 저장이 끈 올려도 됨의 모든 수(바탕이 달라진 것과
// 묶으며 되돌린 것)이고, plan은 묶을지의 판정입니다. (결정 8)
struct SavedDevice {
    device: DeviceEntry,
    notices: Vec<String>,
    reverted: usize,
    plan: BindPlan,
}

impl SavedDevice {
    // 터미널이 부르는 꼴입니다. 묶었으면 안내의 끝에 묶었다는 줄(되돌린 모든 수가 든)을 넣고 셋째 값은 0이라, 명령이 되돌린
    // 수의 줄을 겹쳐 찍지 않습니다. 묶지 못했으면 끝에 그 글을 넣고 셋째 값은 되돌린 수 그대로입니다.
    fn noted(self) -> (DeviceEntry, Vec<String>, usize) {
        let SavedDevice {
            device,
            mut notices,
            reverted,
            plan,
        } = self;
        match plan {
            BindPlan::Bind { .. } => {
                notices.push(bound_text(reverted));
                (device, notices, 0)
            }
            BindPlan::Unbindable => {
                notices.push(NOT_BOUND_TEXT.to_string());
                (device, notices, reverted)
            }
            BindPlan::Keep => (device, notices, reverted),
        }
    }
}

// 고치기 전(before)과 뒤(cfg)의 장비를 견주어, 바뀐 장비의 지난 결과를 두 보고서에서 지웁니다. 잠금은 부르는 쪽이 잡습니다.
// 이름이나 구분이 바뀐 장비는 옛 이름의 것을 모두 지웁니다. 명령이 끝났을 때 이 장비가 아닌 장비의 ssh 별칭이 바뀌거나
// 지워져도 모두 지웁니다. 다른 기계의 것일 수 있기 때문입니다. 명령이 끝났을 때 이 장비인 장비는 ssh로 읽지 않으므로
// 별칭이 바뀌어도 지우지 않습니다. (그 구역은 다음 점검이 바꿉니다)
// 이 장비였다가 아니게 된 장비는, 플러그인을 이 장비에서만 읽으므로 그 플러그인 줄과 결과를 지웁니다. 구역은 그 장비를
// 읽을 수 있을 때(ssh 별칭이 있고, 프로그램 항목이 있거나 떠 있는 것을 읽을 때)만 남깁니다.
fn purge_changed_devices(
    data_dir: &Path,
    cfg: &Config,
    before: &[DeviceEntry],
    marked: Option<&str>,
) -> anyhow::Result<()> {
    // 더하기는 끝에 붙이고 고치기는 그 자리를 바꾸므로 같은 자리끼리 견줍니다. marked는 고치기 전 표시 파일의 이름입니다.
    for (old, new) in before.iter().zip(&cfg.devices) {
        let was_this = marked == Some(old.name.as_str());
        let is_this = cfg.this_device.as_deref() == Some(new.name.as_str());
        if old.name != new.name || old.scope != new.scope || (old.ssh != new.ssh && !is_this) {
            purge_device(data_dir, &old.name)?;
        } else if was_this && !is_this {
            if cfg.is_readable_device(new) {
                // 플러그인 줄에는 장비 이름이 있어, 장비를 가리지 않고 돌아도 그 장비의 것만 지워집니다.
                for item in cfg.items.iter().filter(|i| i.kind != ItemKind::Program) {
                    purge_item(data_dir, &new.name, item.kind, &item.name)?;
                }
            } else {
                purge_device(data_dir, &new.name)?;
            }
        }
    }
    Ok(())
}

// 지금 설정 파일의 글입니다. 파일이 없으면 None입니다.
fn config_text(cfg_path: &Path) -> anyhow::Result<Option<String>> {
    match std::fs::read_to_string(cfg_path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => {
            Err(e).with_context(|| format!("설정 파일을 읽을 수 없습니다: {}", cfg_path.display()))
        }
    }
}

// 설정 저장이나 표시 파일 쓰기가 실패했을 때(cause) 마지막 저장 사본과 설정 파일을 저장하기 전의 글(last_saved, before)로
// 되돌리고, 돌려줄 오류를 만듭니다. 저장하기 전에 파일이 없었으면(None) 지웁니다. 넘어오기 전 사본은 되돌리지 않습니다.
// 사본을 먼저 되돌리고, 그것이 된 뒤에만 설정 파일을 되돌립니다. 설정 파일만 번호 줄이 없는 옛 글로 돌아가고 사본이 새 글로
// 남으면, 다음 읽기가 예전 실행 파일이 저장한 것으로 보고 멈추기 때문입니다. 사본을 되돌리지 못하면 설정 파일은 저장한 새 글
// (번호 줄이 있어 멈추지 않음) 그대로 둡니다.
// 되돌렸으면 cause 그대로이고, 되돌리지도 못했으면 두 실패를 함께 말합니다.
fn put_config_back(
    cfg_path: &Path,
    before: Option<&str>,
    last_saved: Option<&str>,
    cause: anyhow::Error,
) -> anyhow::Error {
    let put_back = put_file_back(&last_saved_path(cfg_path), last_saved, "설정 파일 사본")
        .and_then(|()| put_file_back(cfg_path, before, "설정 파일"));
    match put_back {
        Ok(()) => cause,
        Err(failure) => anyhow::anyhow!(
            "{cause:#}. 설정 파일도 저장하기 전으로 되돌리지 못했습니다: {failure:#}"
        ),
    }
}

// 파일을 저장하기 전의 글(text)로 되돌립니다. 저장하기 전에 없었으면(None) 지우고, 이미 없으면 할 일이 없습니다.
// 지금 파일이 같은 글로 읽히면 쓰지 않습니다. 아무것도 쓰기 전에 실패한 저장(쓸 수 없는 폴더)을 되돌리다가
// 없던 실패를 덧붙이지 않으려는 것입니다. what은 오류 글에 쓰는 이름입니다.
fn put_file_back(path: &Path, text: Option<&str>, what: &str) -> anyhow::Result<()> {
    match text {
        Some(text) => {
            if std::fs::read_to_string(path).is_ok_and(|now| now == text) {
                return Ok(());
            }
            write_private(path, text, what)
        }
        None => match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("{what}을 지울 수 없습니다: {}", path.display()))
            }
            _ => Ok(()),
        },
    }
}

// 장비를 더하고 저장합니다. 더한 장비와 끈 올려도 됨의 수를 돌려줍니다. 안내는 버립니다. (add_device_noted)
// 화면 API가 부릅니다. 화면은 안내를 /api/config에서 읽습니다.
// 올려도 됨인 항목 가운데 바탕이 바뀐 것을 적지 않은 것으로 돌리고 그 수를 돌려줍니다(opinion::revert_changed).
// 이 장비로 정하며 표시를 이 기계에 묶었으면 그때 되돌린 것도 더한 모든 수입니다. (결정 8)
pub fn add_device(
    cfg_path: &Path,
    data_dir: &Path,
    req: AddDevice,
) -> anyhow::Result<(DeviceEntry, usize)> {
    add_device_saved(cfg_path, data_dir, req).map(|saved| (saved.device, saved.reverted))
}

// 등록한 장비를 고치고 저장합니다. 고친 장비와 끈 올려도 됨의 수를 돌려줍니다. 안내는 버립니다. (edit_device_noted)
// 화면 API가 부릅니다. 화면은 안내를 /api/config에서 읽습니다.
// 올려도 됨인 항목 가운데 바탕이 바뀐 것을 적지 않은 것으로 돌리고 그 수를 돌려줍니다(opinion::revert_changed).
// 이 장비로 정하며 표시를 이 기계에 묶었으면 그때 되돌린 것도 더한 모든 수입니다. (결정 8)
pub fn edit_device(
    cfg_path: &Path,
    data_dir: &Path,
    name: &str,
    req: EditDevice,
) -> anyhow::Result<(DeviceEntry, usize)> {
    edit_device_saved(cfg_path, data_dir, name, req).map(|saved| (saved.device, saved.reverted))
}

// 장비를 더하고 저장합니다. 더한 장비와, 명령이 읽고 옮긴 설정의 안내와, 끈 올려도 됨의 수를 돌려줍니다.
// 올려도 됨인 항목 가운데 바탕이 바뀐 것을 적지 않은 것으로 돌리고 그 수를 돌려줍니다(opinion::revert_changed).
// 이름은 앞뒤 공백을 떼고, 규칙에 걸리거나 겹치면 거절합니다.
// this면 이 장비로 정합니다. 이 장비가 달라지므로 옛 이 장비의 지난 결과를 지우고(save_devices의 purge_changed_devices)
// 표시 파일을 씁니다.
// 그때는 점검 잠금 안에서 하고, 점검이 돌고 있으면 아무것도 바꾸지 않고 CheckError::Busy로 끝납니다.
// 표시 파일에 남은 이름(손으로 고친 설정에서 등록하지 않은 장비를 가리키는 표시)과 같은 이름을 더하면
// 표시하지 않아도 그 장비가 이 장비가 되므로 같습니다. 그 밖에는 보고서를 건드리지 않으므로 점검 잠금을 잡지 않습니다.
// 명령이 끝났을 때 이 장비가 될 장비에 ssh 별칭을 적으면 거절합니다.
// 옛 플러그인을 옮길지는 명령이 끝났을 때의 이 장비(더한 장비 목록과 새 표시)로 정하고, 안내도 그것으로 냅니다.
// 설정을 읽기 전부터 저장한 뒤까지 설정 저장의 잠금을 쥡니다(점검 잠금을 쥐는 때는 점검 잠금 → 설정 저장의 잠금).
// 점검 잠금 없이 들어갔는데 잠금 안에서 표시를 다시 보니 이 장비가 되면(밖에서 본 뒤 표시 파일이 바뀜), 아무것도 쓰지 않고
// 나와 점검 잠금 → 설정 저장의 잠금의 차례로 한 번 다시 합니다. (add_device_once)
// 이 장비로 정하며 표시를 이 기계에 묶었으면 안내의 끝에 묶었다는 줄을 넣고 셋째 값은 0이며, 묶지 못했으면 끝에 그 글을
// 넣습니다. (SavedDevice::noted)
pub fn add_device_noted(
    cfg_path: &Path,
    data_dir: &Path,
    req: AddDevice,
) -> anyhow::Result<(DeviceEntry, Vec<String>, usize)> {
    add_device_saved(cfg_path, data_dir, req).map(SavedDevice::noted)
}

// add_device_noted의 몸입니다. 안내 줄을 덧붙이기 전의 한 번의 저장(SavedDevice)을 돌려줍니다.
fn add_device_saved(
    cfg_path: &Path,
    data_dir: &Path,
    req: AddDevice,
) -> anyhow::Result<SavedDevice> {
    let device = DeviceEntry {
        name: req.name.trim().to_string(),
        kind: req.kind,
        scope: req.scope,
        ssh: filled(req.ssh.as_deref()),
    };
    let peek = req.this || marked_name(cfg_path).as_deref() == Some(device.name.as_str());
    if !peek {
        let once = with_save_lock(cfg_path, |held| {
            add_device_once(cfg_path, data_dir, &device, req.this, false, held)
        })?;
        if let Some(done) = once {
            return Ok(done);
        }
        // 잠금 밖에서 본 뒤 표시가 바뀌었다. 설정 저장의 잠금을 놓았으니 점검 잠금부터 차례대로 다시 쥔다.
    }
    with_check_lock(data_dir, || {
        with_save_lock(cfg_path, |held| {
            add_device_once(cfg_path, data_dir, &device, req.this, true, held)
        })
    })?
    .context("장비를 더하지 못했습니다")
}

// 장비 더하기의 한 번입니다. 설정 저장의 잠금은 부르는 쪽이 쥡니다. (이 함수는 쥐지 않습니다)
// 올려도 됨인 항목 가운데 바탕이 바뀐 것을 적지 않은 것으로 돌리고 그 수를 돌려줍니다(opinion::revert_changed).
// 견주는 앞의 설정은 이 잠금 안에서 먼저 읽은 것이고, 뒤의 설정은 새 표시로 마친 것입니다.
// locked는 점검 잠금을 잡고 부르는지입니다. (save_devices) 표시를 읽은 뒤 이 장비가 되는데(mark가 그 장비 이름)
// 점검 잠금 없이 들어왔으면 아무것도 쓰지 않고 None을 돌려줍니다. 부르는 쪽이 점검 잠금부터 다시 쥐고 부릅니다.
// 묶기로 정하면(bind_of) 표시를 이 기계에 묶고, 처음 묶거나 값이 바뀌면 설정의 올려도 됨을 모두 되돌립니다(opinion::revert_all).
fn add_device_once(
    cfg_path: &Path,
    data_dir: &Path,
    device: &DeviceEntry,
    this: bool,
    locked: bool,
    held: &SaveLock,
) -> anyhow::Result<Option<SavedDevice>> {
    let was = Config::load(cfg_path)?;
    let mut read = Config::load_unsettled(cfg_path)?;
    check_device_name(&read.cfg.devices, &device.name)?;
    let marked = marked_name(cfg_path);
    let before = read.cfg.devices.clone();
    read.cfg.devices.push(device.clone());
    let mark = if this {
        Some(device.name.as_str())
    } else {
        marked.as_deref()
    };
    let becomes_this = mark == Some(device.name.as_str());
    if becomes_this && !locked {
        return Ok(None);
    }
    if device.ssh.is_some() && becomes_this {
        bail!("{NO_SSH_ON_THIS_DEVICE}");
    }
    let mut cfg = read.settle(mark);
    let mut reverted = opinion::revert_changed(&was, &mut cfg, None);
    let (plan, machine) = bind_of(cfg_path, marked.as_deref(), mark, this);
    if plan == (BindPlan::Bind { revert: true }) {
        reverted += opinion::revert_all(&mut cfg);
    }
    let marks = Marks {
        marked: marked.as_deref(),
        mark,
        bind: machine
            .as_deref()
            .filter(|_| matches!(plan, BindPlan::Bind { .. })),
    };
    save_devices(cfg_path, data_dir, &cfg, &before, marks, locked, held)?;
    Ok(Some(SavedDevice {
        device: device.clone(),
        notices: cfg.notices,
        reverted,
        plan,
    }))
}

// 등록한 장비를 고치고 저장합니다. 고친 장비와, 명령이 읽고 옮긴 설정의 안내와, 끈 올려도 됨의 수를 돌려줍니다.
// 올려도 됨인 항목 가운데 바탕이 바뀐 것을 적지 않은 것으로 돌리고 그 수를 돌려줍니다(opinion::revert_changed).
// 견주는 앞의 설정은 설정 저장의 잠금 안에서 먼저 읽은 것이고, 뒤의 설정은 새 표시로 마친 것입니다.
// 없는 이름이면 ManageError::DeviceNotFound입니다.
// 이름을 고치면 그 장비에 떠 있다고 적은 프로젝트의 deployed와 표시 파일이 새 이름을 따라갑니다.
// 종류나 구분을 고쳐 떠 있다고 적은 프로젝트와 어긋나게 되면 거절합니다. this면 이 장비로 정합니다.
// 바뀐 장비의 지난 결과를 지웁니다. 이름이나 구분이 바뀐 장비와, 명령이 끝났을 때 이 장비가 아닌데 ssh 별칭이 달라진 장비는
// 모두 지우고, 이 장비였다가 아니게 된 장비는 플러그인 줄과 결과를(읽을 수 없는 장비면 구역도) 지웁니다.
// (save_devices의 purge_changed_devices)
// 이름을 고치면 그 장비의 항목(device)도 새 이름을 따라가고, 수용 목록에 적힌 옛 이름은 그대로 둡니다.
// 명령이 끝났을 때 이 장비가 될 장비에 ssh 별칭을 적는 것은 거절하고, 지우는 것은 받습니다.
// 점검 잠금 안에서 합니다. 점검이 돌고 있으면 아무것도 바꾸지 않고 CheckError::Busy로 끝납니다.
// 옛 플러그인을 옮길지는 명령이 끝났을 때의 이 장비(고친 장비 목록과 새 표시)로 정하고, 안내도 그것으로 냅니다.
// 점검 잠금 안에서 설정 저장의 잠금을 쥐고 합니다(점검 잠금 → 설정 저장의 잠금). 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
// 이 장비로 정하면 표시를 이 기계에 묶고 설정의 올려도 됨을 모두 되돌립니다. 묶인 채 이 장비의 이름만 바꾸면 새 이름으로 다시
// 묶고 되돌리지 않습니다. 묶었으면 안내의 끝에 묶었다는 줄을 넣고 셋째 값은 0이며, 묶지 못했으면 끝에 그 글을 넣습니다.
// (bind_of, SavedDevice::noted)
pub fn edit_device_noted(
    cfg_path: &Path,
    data_dir: &Path,
    name: &str,
    req: EditDevice,
) -> anyhow::Result<(DeviceEntry, Vec<String>, usize)> {
    edit_device_saved(cfg_path, data_dir, name, req).map(SavedDevice::noted)
}

// edit_device_noted의 몸입니다. 안내 줄을 덧붙이기 전의 한 번의 저장(SavedDevice)을 돌려줍니다.
fn edit_device_saved(
    cfg_path: &Path,
    data_dir: &Path,
    name: &str,
    req: EditDevice,
) -> anyhow::Result<SavedDevice> {
    with_check_lock(data_dir, move || {
        with_save_lock(cfg_path, |held| {
            let was = Config::load(cfg_path)?;
            let mut read = Config::load_unsettled(cfg_path)?;
            let cfg = &mut read.cfg;
            let Some(index) = cfg.devices.iter().position(|d| d.name == name) else {
                return Err(ManageError::DeviceNotFound(name.to_string()).into());
            };
            let old = cfg.devices[index].clone();
            let mut device = old.clone();
            if let Some(new_name) = &req.name {
                device.name = new_name.trim().to_string();
            }
            if let Some(kind) = req.kind {
                device.kind = kind;
            }
            if let Some(scope) = req.scope {
                device.scope = scope;
            }
            device.ssh = edited_text(&old.ssh, &req.ssh);
            if device.name != old.name {
                let mut others = cfg.devices.clone();
                others.remove(index);
                check_device_name(&others, &device.name)?;
            }
            let marked = marked_name(cfg_path);
            let before = cfg.devices.clone();
            cfg.devices[index] = device.clone();
            for project in &mut cfg.projects {
                if project.deployed.as_deref() == Some(old.name.as_str()) {
                    project.deployed = Some(device.name.clone());
                }
            }
            for item in &mut cfg.items {
                if item.device.as_deref() == Some(old.name.as_str()) {
                    item.device = Some(device.name.clone());
                }
            }
            let broken: Vec<&str> = cfg
                .projects
                .iter()
                .filter(|p| p.deployed.as_deref() == Some(device.name.as_str()))
                .filter(|p| deployed_problem(&cfg.devices, p).is_some())
                .map(|p| p.name.as_str())
                .collect();
            if !broken.is_empty() {
                bail!(
                    "이 장비에 떠 있다고 적은 프로젝트가 있어 종류나 구분을 바꿀 수 없습니다: {}",
                    broken.join(", ")
                );
            }
            // 이 장비를 고쳤거나 이 장비로 정하면 표시가 새 이름을 가리킵니다.
            let mark = if req.this || marked.as_deref() == Some(old.name.as_str()) {
                Some(device.name.as_str())
            } else {
                marked.as_deref()
            };
            let writes_ssh = req
                .ssh
                .as_ref()
                .is_some_and(|v| filled(v.as_deref()).is_some());
            if writes_ssh && mark == Some(device.name.as_str()) {
                bail!("{NO_SSH_ON_THIS_DEVICE}");
            }
            let mut cfg = read.settle(mark);
            let mut reverted = opinion::revert_changed(&was, &mut cfg, None);
            let (plan, machine) = bind_of(cfg_path, marked.as_deref(), mark, req.this);
            if plan == (BindPlan::Bind { revert: true }) {
                reverted += opinion::revert_all(&mut cfg);
            }
            let marks = Marks {
                marked: marked.as_deref(),
                mark,
                bind: machine
                    .as_deref()
                    .filter(|_| matches!(plan, BindPlan::Bind { .. })),
            };
            save_devices(cfg_path, data_dir, &cfg, &before, marks, true, held)?;
            Ok(SavedDevice {
                device,
                notices: cfg.notices,
                reverted,
                plan,
            })
        })
    })
}

// 등록한 장비를 지우고 저장합니다. 없는 이름이면 ManageError::DeviceNotFound입니다.
// 이 장비이거나, 그 장비에 떠 있다고 적은 프로젝트가 있거나, 그 장비의 항목이 있으면 거절합니다.
// 지우면 두 보고서에서 그 장비의 구역과 결과도 지웁니다. 그래서 몸 전체를 점검 잠금 안에서 하고, 점검이 돌고 있으면
// 아무것도 바꾸지 않고 CheckError::Busy로 끝납니다.
// 점검 잠금 안에서 설정 저장의 잠금을 쥐고 합니다(점검 잠금 → 설정 저장의 잠금). 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn remove_device(cfg_path: &Path, data_dir: &Path, name: &str) -> anyhow::Result<()> {
    with_check_lock(data_dir, || {
        with_save_lock(cfg_path, |held| {
            let mut cfg = Config::load(cfg_path)?;
            if !cfg.devices.iter().any(|d| d.name == name) {
                return Err(ManageError::DeviceNotFound(name.to_string()).into());
            }
            if cfg.this_device.as_deref() == Some(name) {
                bail!("이 장비로 정한 장비는 지울 수 없습니다");
            }
            let projects = deployed_on(&cfg.projects, name);
            if !projects.is_empty() {
                bail!(
                    "프로젝트가 떠 있다고 적은 장비라 지울 수 없습니다: {}",
                    projects.join(", ")
                );
            }
            let items: Vec<String> = cfg
                .items
                .iter()
                .filter(|i| cfg.item_device(i) == Some(name))
                .map(|i| format!("{} {}", i.kind.ko(), i.name))
                .collect();
            if !items.is_empty() {
                bail!(
                    "항목을 등록한 장비라 지울 수 없습니다. 먼저 항목을 지우세요: {}",
                    items.join(", ")
                );
            }
            cfg.devices.retain(|d| d.name != name);
            cfg.validate()?;
            purge_device(data_dir, name)?;
            cfg.save_held(cfg_path, held)
        })
    })
}

// 목록에 그 폴더가 있으면 그 자리입니다. 적힌 꼴이 달라도 같은 폴더면 찾습니다. (same_folder와 같은 규칙)
fn folder_index(list: &[String], form: &str, home: &Path, cwd: &Path) -> Option<usize> {
    let key = folder_key(form, home, cwd);
    list.iter()
        .position(|entry| folder_key(entry, home, cwd).same(&key))
}

// 훑을 폴더를 더하고 저장합니다. 폴더가 없거나 비었으면 거절합니다. 이미 있으면 그대로 둡니다.
// 설정을 읽기 전부터 저장한 뒤까지 설정 저장의 잠금을 쥡니다. 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn add_root(cfg_path: &Path, home: &Path, cwd: &Path, path: &str) -> anyhow::Result<()> {
    need_folder(path)?;
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        let root = stored_folder(path, home, cwd)?;
        if folder_index(&cfg.suggest.roots, &root, home, cwd).is_some() {
            return Ok(());
        }
        cfg.suggest.roots.push(root);
        cfg.save_held(cfg_path, held)
    })
}

// 훑을 폴더를 빼고 저장합니다. 폴더가 이미 없어졌어도 뺄 수 있습니다. 목록에 없거나 비었으면 오류입니다.
// 설정을 읽기 전부터 저장한 뒤까지 설정 저장의 잠금을 쥡니다. 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn remove_root(cfg_path: &Path, home: &Path, cwd: &Path, path: &str) -> anyhow::Result<()> {
    need_folder(path)?;
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        let form = folder_form(path, home, cwd);
        let Some(index) = folder_index(&cfg.suggest.roots, &form, home, cwd) else {
            bail!("훑을 폴더가 아닙니다: {form}");
        };
        cfg.suggest.roots.remove(index);
        cfg.save_held(cfg_path, held)
    })
}

// 추천 후보를 숨기고 저장합니다. 이미 숨겼으면 그대로 둡니다. 빈 폴더는 거절합니다.
// 설정을 읽기 전부터 저장한 뒤까지 설정 저장의 잠금을 쥡니다. 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn hide(cfg_path: &Path, home: &Path, cwd: &Path, path: &str) -> anyhow::Result<()> {
    need_folder(path)?;
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        let form = folder_form(path, home, cwd);
        if folder_index(&cfg.suggest.hidden, &form, home, cwd).is_some() {
            return Ok(());
        }
        cfg.suggest.hidden.push(form);
        cfg.save_held(cfg_path, held)
    })
}

// 숨긴 후보를 다시 보이게 하고 저장합니다. 숨긴 목록에 없거나 비었으면 오류입니다.
// 설정을 읽기 전부터 저장한 뒤까지 설정 저장의 잠금을 쥡니다. 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn unhide(cfg_path: &Path, home: &Path, cwd: &Path, path: &str) -> anyhow::Result<()> {
    need_folder(path)?;
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        let form = folder_form(path, home, cwd);
        let Some(index) = folder_index(&cfg.suggest.hidden, &form, home, cwd) else {
            bail!("숨긴 폴더가 아닙니다: {form}");
        };
        cfg.suggest.hidden.remove(index);
        cfg.save_held(cfg_path, held)
    })
}

// 개인 계정 목록에 더하고 저장합니다. 이미 있으면(대소문자 무시) 그대로 둡니다.
// 계정은 원격 주소의 첫 조각(주인)이라 `/`와 빈칸을 쓸 수 없습니다.
pub fn add_login(cfg_path: &Path, login: &str) -> anyhow::Result<()> {
    let login = login.trim();
    if login.is_empty() {
        bail!("계정 이름을 입력하세요");
    }
    if login.contains('/') || login.contains(char::is_whitespace) {
        bail!("계정 이름에는 `/`와 빈칸을 쓸 수 없습니다");
    }
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        let logins = &mut cfg.identity.personal_github_logins;
        if logins.iter().any(|l| l.eq_ignore_ascii_case(login)) {
            return Ok(());
        }
        logins.push(login.to_string());
        cfg.save_held(cfg_path, held)
    })
}

// 개인 계정 목록에서 빼고 저장합니다. 그 계정을 쓰는 개인 프로젝트가 있으면(빼면 막히게 되면) 거절합니다.
pub fn remove_login(cfg_path: &Path, login: &str) -> anyhow::Result<()> {
    let login = login.trim();
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        if let Some(name) = login_in_use(&cfg.projects, &cfg.identity, login) {
            bail!("개인 프로젝트 {name}이(가) 쓰고 있는 계정입니다");
        }
        let logins = &mut cfg.identity.personal_github_logins;
        let before = logins.len();
        logins.retain(|l| !l.eq_ignore_ascii_case(login));
        if logins.len() == before {
            bail!("개인 계정 목록에 없는 계정입니다: {login}");
        }
        cfg.save_held(cfg_path, held)
    })
}

// ---- 넘길 곳 ----

// 넘길 곳([[handoffs]])의 끝에 이름을 더하고 저장합니다. 이름은 앞뒤 공백을 뗀 것입니다.
// 빈 이름, 규칙에 걸리는 이름, 이미 있는 이름은 설정 검사(validate)의 글로 끝나고 저장하지 않습니다.
// 다만 검사가 더한 이름 말고 다른 이름을 두고 "등록돼 있지 않습니다"로 끝나면 저장합니다. 검사는 첫 오류에서 멈추고 그 오류는
// 더한 이름이 이름 규칙과 겹침을 지나고 장비와 프로젝트의 검사도 지난 뒤에야 나오므로, 더한 이름에는 탈이 없습니다.
// 그러지 않으면 손으로 적은 설정이 등록하지 않은 넘길 곳 둘을 적었을 때, 오류 글이 알려 주는 명령이 서로의 글로 막혀 고칠 수 없습니다.
// 그 밖의 오류는 그 글로 끝나고 저장하지 않습니다. 점검 결과는 건드리지 않으므로 점검 잠금을 잡지 않습니다.
pub fn add_handoff(cfg_path: &Path, name: &str) -> anyhow::Result<()> {
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        let name = name.trim().to_string();
        cfg.handoffs.push(HandoffConfig { name: name.clone() });
        match cfg.validate() {
            Ok(()) => {}
            Err(ConfigError::HandoffNotRegistered(other)) if other != name => {}
            Err(err) => return Err(err.into()),
        }
        cfg.save_held(cfg_path, held)
    })
}

// 넘길 곳을 빼고 저장합니다. 이름은 적힌 그대로의 글과 같은 이름이 있으면 그 글, 없으면 앞뒤 공백을 뗀 것입니다.
// 손으로 적은 앞뒤 공백 붙은 이름도 검사를 지나므로, 그 이름도 명령으로 뺄 수 있게 합니다. 한 번에 한 이름만 빠집니다.
// 없는 이름이면 거절하고, handoff가 그 이름인 프로젝트가 있으면 (구분과 상관없이, 설정의 차례로) 그 이름들을 적어 거절합니다.
// 설정 검사는 하지 않습니다. 점검 잠금은 잡지 않습니다.
pub fn remove_handoff(cfg_path: &Path, raw: &str) -> anyhow::Result<()> {
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        let name = if cfg.handoffs.iter().any(|h| h.name == raw) {
            raw
        } else {
            raw.trim()
        };
        if !cfg.handoffs.iter().any(|h| h.name == name) {
            bail!("넘길 곳을 찾을 수 없습니다: {name}");
        }
        let users: Vec<&str> = cfg
            .projects
            .iter()
            .filter(|p| p.handoff.as_deref() == Some(name))
            .map(|p| p.name.as_str())
            .collect();
        if !users.is_empty() {
            bail!(
                "이 넘길 곳을 쓰는 프로젝트가 있습니다: {}",
                users.join(", ")
            );
        }
        cfg.handoffs.retain(|h| h.name != name);
        cfg.save_held(cfg_path, held)
    })
}

// ---- 장비 항목 ----

// 앞뒤 공백을 뗀 글입니다. 빈 글은 적지 않은 것(None)으로 봅니다.
// 버전을 적은 올리기가 넘긴 것의 짝을 찾는 곳(main.rs)도 장비를 target_device와 같게 읽으려고 부릅니다.
pub fn filled(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

// 고치는 요청의 지울 수 있는 글 칸(edit)으로 정한 새 값입니다. 칸이 없으면 지금 값(current) 그대로, Some(None)이면 지우고,
// 글이 있으면 앞뒤 공백을 뗀 그 글입니다. 빈 글은 등록할 때처럼 적지 않은 것이라 지금 값 그대로입니다.
fn edited_text(current: &Option<String>, edit: &Option<Option<String>>) -> Option<String> {
    match edit {
        None => current.clone(),
        Some(None) => None,
        Some(Some(text)) => filled(Some(text)).or_else(|| current.clone()),
    }
}

// 종류에 맞지 않는 칸에 값이 있으면 거절합니다. given은 구분, 폴더, 원격 이름, 명령, 최신을 읽는 곳, 업데이트 방식, 기다리지
// 않음의 차례로 그 칸에 값이 있는지입니다. (고치는 요청의 Some(None)도, 기다리지 않음을 끄는 것도 값이 있는 것으로 봅니다)
// 프로그램은 구분·폴더·원격 이름을, 도구는 명령·읽는 곳·업데이트 방식·기다리지 않음을, Claude 플러그인·마켓플레이스·스킬은
// 구분 말고 모두를 쓸 수 없습니다. (설정을 읽을 때 비우는 칸과 같습니다)
fn refuse_foreign_fields(kind: ItemKind, given: [bool; 7]) -> anyhow::Result<()> {
    let program = kind == ItemKind::Program;
    let tool = kind == ItemKind::Tool;
    let fields = [
        ("구분", !program),
        ("폴더", tool),
        ("원격 이름", tool),
        ("명령", program),
        ("최신을 읽는 곳", program),
        ("업데이트 방식", program),
        ("기다리지 않음", program),
    ];
    for ((field, allowed), given) in fields.into_iter().zip(given) {
        if given && !allowed {
            bail!("{}에는 {field}을(를) 쓸 수 없습니다", kind.ko());
        }
    }
    Ok(())
}

// 새로 등록할 항목의 이름(앞뒤 공백을 뗀 것)을 봅니다. 도구와 프로그램은 프로젝트와 같은 글자 규칙(name_problem)에 더해
// 제어 문자가 있으면 거절하고, Claude 플러그인·마켓플레이스·스킬은 기록에 적힌 그대로 받되 200자를 넘거나 제어 문자가
// 있으면 거절합니다. (이름은 보고서와 터미널에 그대로 나갑니다) 같은 장비 안에서 같은 종류에 같은 이름이 있어도 거절합니다.
// (종류가 다르거나 장비가 다르면 이름이 같아도 됩니다) 그 장비(device)가 이 장비가 아니면 글에 그 장비 이름을 붙입니다.
// name_problem은 지난 설정의 이름에도 쓰이므로 여기서만 더 봅니다.
fn check_item_name(cfg: &Config, device: &str, kind: ItemKind, name: &str) -> anyhow::Result<()> {
    if name.is_empty() {
        bail!("이름을 입력하세요");
    }
    match kind {
        ItemKind::Tool | ItemKind::Program => {
            if name.chars().any(char::is_control) {
                bail!("이름이 올바르지 않습니다");
            }
            if let Some(problem) = name_problem(name) {
                bail!("{problem}");
            }
        }
        ItemKind::ClaudePlugin | ItemKind::Marketplace | ItemKind::Skill => {
            if name.chars().count() > 200 || name.chars().any(char::is_control) {
                bail!("이름이 올바르지 않습니다");
            }
        }
    }
    if cfg.find_item_on(Some(device), kind, name).is_some() {
        if cfg.this_device.as_deref() == Some(device) {
            bail!("같은 이름의 {}이(가) 이미 있습니다", kind.ko());
        }
        bail!(
            "{device} 장비에 같은 이름의 {}이(가) 이미 있습니다",
            kind.ko()
        );
    }
    Ok(())
}

// 도구의 폴더를 저장할 꼴(stored_folder)로 맞춥니다. 그 폴더가 제 git 저장소의 뿌리가 아니면 거절합니다.
// 조사와 같이 inspect_git으로 봅니다. 저장소 안이라도 뿌리가 아닌 하위 폴더, 그리고 `.git`이 있어도 git이 그것을 쓰지 못해
// 위쪽 저장소로 읽히는 폴더는 도구가 아닙니다. (`.git`이 파일인 연결된 작업 폴더의 뿌리는 저장소의 뿌리입니다)
fn tool_folder(path: &str, home: &Path, cwd: &Path) -> anyhow::Result<String> {
    let form = stored_folder(path, home, cwd)?;
    let git = inspect_git(&paths::expand_tilde_with(&form, home))?;
    if !git.is_git || git.subdir.is_some() {
        bail!("git 저장소가 아닌 폴더는 도구로 등록할 수 없습니다");
    }
    Ok(form)
}

// 도구로 등록할 폴더(folder_form의 꼴)가 프로젝트나 이 장비의 다른 도구로 등록돼 있으면 거절합니다. skip은 고치는 항목의
// 자리이고, 그 항목과는 견주지 않습니다. 다른 장비의 도구에 적힌 폴더는 그 장비의 것이라 견주지 않습니다.
fn refuse_taken_folder(
    cfg: &Config,
    skip: Option<usize>,
    form: &str,
    home: &Path,
    cwd: &Path,
) -> anyhow::Result<()> {
    if let Some(project) = cfg
        .projects
        .iter()
        .find(|p| same_folder(p.path.as_deref(), form, home, cwd))
    {
        bail!("프로젝트로 등록한 폴더입니다: {}", project.name);
    }
    if let Some(tool) = tool_at(cfg, skip, form, home, cwd) {
        bail!("이미 도구로 등록한 폴더입니다: {}", tool.name);
    }
    Ok(())
}

// 도구가 견줄 원격의 이름을 정합니다. 돌려주는 것은 저장할 값이고, origin이면 None입니다. (없음이 origin입니다)
// 적은 이름(wanted)은 그 저장소에 있어야 합니다. 적지 않았으면 origin과 견주므로 아무것도 적지 않고,
// 원격이 있는데 origin이 없는 저장소는 견줄 원격의 이름을 적으라고 거절합니다. (다른 원격을 몰래 고르지 않습니다)
// 원격이 하나도 없는 저장소는 견줄 것이 없어 None입니다. 저장소는 읽기만 합니다.
fn tool_remote(folder: &Path, wanted: Option<&str>) -> anyhow::Result<Option<String>> {
    remote_of(&inspect_git(folder)?.remotes, wanted)
}

// tool_remote와 같고, 저장소의 원격(이름 순)을 받습니다.
fn remote_of(remotes: &[FolderRemote], wanted: Option<&str>) -> anyhow::Result<Option<String>> {
    let has = |name: &str| remotes.iter().any(|r| r.name == name);
    match wanted {
        Some(name) if has(name) => Ok((name != "origin").then(|| name.to_string())),
        Some(name) => bail!("그 이름의 원격이 없습니다: {name}"),
        None if remotes.is_empty() || has("origin") => Ok(None),
        None => bail!(
            "origin 원격이 없습니다. 견줄 원격의 이름을 적으세요: {}",
            remote_names(remotes)
        ),
    }
}

// 원격 이름 없이 도구의 폴더만 옮길 때의 원격 이름입니다. 새 저장소에 원격이 하나도 없으면 견줄 것이 없어 None이고,
// 아니면 지금 견주는 원격(적어 둔 이름 current, 없으면 origin)이 새 저장소에 있어야 합니다. (tool_remote의 글로 거절)
fn moved_remote(folder: &Path, current: Option<&str>) -> anyhow::Result<Option<String>> {
    let remotes = inspect_git(folder)?.remotes;
    if remotes.is_empty() {
        return Ok(None);
    }
    remote_of(&remotes, current)
}

// 프로그램의 최신을 읽는 곳을 저장할 꼴로 맞춥니다. 앞뒤 공백을 떼고, 빈 글은 적지 않은 것(None)입니다.
// 모양이 틀리면 parse_source의 글로 거절합니다.
fn source_form(source: Option<&str>) -> anyhow::Result<Option<String>> {
    let Some(source) = filled(source) else {
        return Ok(None);
    };
    if let Err(problem) = parse_source(&source) {
        bail!("{problem}");
    }
    Ok(Some(source))
}

// 구분을 적지 않았을 때의 값입니다. 마켓플레이스가 있는 Claude 플러그인과 마켓플레이스는 마켓플레이스 목록으로 정하고
// (scope_for), 그 밖(도구, 스킬, 마켓플레이스가 없는 Claude 플러그인)은 회사입니다.
// 다만 설정에 그대로 둔 옛 git 플러그인의 폴더를 그 이름으로 등록하는 도구는 그 옛 항목에 적힌 구분입니다.
// (Config::kept_tool: 이름이 같고, 옛 항목의 path가 같은 폴더) 사용자가 그 폴더의 플러그인에 적어 둔 구분이라 잇습니다.
// 도구의 폴더는 folder_key로, 옛 항목의 path는 paths::FolderKey::stored로 견줄 꼴을 만듭니다. 그래서 옛 항목의 path가
// 상대 경로면 어느 폴더도 아니라서 구분을 물려주지 않습니다. 이름만 같은 다른 폴더는 보통의 기본값(회사)입니다.
// (옛 항목은 어느 폴더든 그 이름의 도구를 등록하는 저장에서 사라집니다) 조사의 후보도 같은 값을 보입니다. (survey::tool_candidate)
fn default_scope(cfg: &Config, item: &ItemConfig, home: &Path, cwd: &Path) -> Scope {
    let kept = match (item.kind, item.path.as_deref()) {
        (ItemKind::Tool, Some(path)) => cfg
            .kept_tool(&item.name, &folder_key(path, home, cwd), home)
            .and_then(|entry| entry.scope()),
        _ => None,
    };
    if let Some(scope) = kept {
        return scope;
    }
    match item.market() {
        Some(market) => scope_for(&cfg.claude, market),
        None => Scope::Company,
    }
}

// 회사 목록의 마켓플레이스이거나 거기서 받은 플러그인(Config::company_locked)을 개인으로 적었으면 거절합니다.
fn refuse_personal_company(cfg: &Config, item: &ItemConfig) -> anyhow::Result<()> {
    if item.scope == Some(Scope::Personal) && cfg.company_locked(item) {
        bail!("회사 마켓플레이스의 것은 개인으로 등록할 수 없습니다");
    }
    Ok(())
}

// 옮기지 않고 설정에 그대로 둔 옛 실행 파일 플러그인([[plugins]], Config::kept_plugin)과 같은 이름의 프로그램은 거절합니다.
// 등록하면 그 저장에서 옛 항목이 명령·github_repo와 함께 사라지기 때문입니다. (legacy::kept_text)
// 이 장비에 등록할 때만 봅니다(옛 항목은 이 장비의 항목만 대신합니다). 다른 장비의 같은 이름은 옛 항목을 지우지 않습니다.
// 도구는 거절하지 않습니다. 그대로 둔 git 플러그인은 같은 이름의 도구로 등록하라고 안내합니다.
fn refuse_kept_program(cfg: &Config, kind: ItemKind, name: &str) -> anyhow::Result<()> {
    if kind == ItemKind::Program && cfg.kept_plugin(kind, name).is_some() {
        bail!(
            "같은 이름의 옛 [[plugins]] 항목이 설정에 남아 있습니다: {name}. 이 장비를 회사 장비로 정하면 그 항목이 프로그램으로 옮겨집니다. 따로 등록하려면 먼저 설정 파일에서 그 [[plugins]] 항목을 지우세요"
        );
    }
    Ok(())
}

// 가리킨 장비(device, None이면 장비가 정해지지 않은 항목)에 없는 항목의 오류입니다. 같은 종류·이름의 항목이 있는
// 다른 장비를 설정의 장비 차례로 덧붙입니다. 장비가 정해지지 않은 항목은 --device로 가리킬 수 없어 세지 않습니다.
pub(crate) fn item_not_found(
    cfg: &Config,
    device: Option<&str>,
    kind: ItemKind,
    name: &str,
) -> anyhow::Error {
    let elsewhere = cfg
        .devices
        .iter()
        .map(|d| d.name.as_str())
        .filter(|&d| Some(d) != device && cfg.find_item_on(Some(d), kind, name).is_some())
        .map(str::to_string)
        .collect();
    ManageError::ItemNotFound {
        kind: kind.ko(),
        name: name.to_string(),
        elsewhere,
    }
    .into()
}

// 없는 항목의 글 끝에 덧붙이는 말입니다. 그 항목이 있는 다른 장비가 없으면 빈 글입니다.
fn elsewhere_hint(devices: &[String]) -> String {
    if devices.is_empty() {
        return String::new();
    }
    format!(
        ". 다른 장비의 항목이면 --device <장비>를 붙이세요 (있는 장비: {})",
        devices.join(", ")
    )
}

// 이 장비가 없는데 장비를 적지 않은 일을 거절하는 글입니다. `item add`와 올리는 명령(update::StartError)이 함께 씁니다.
pub const NO_THIS_DEVICE: &str = "이 장비를 등록하지 않았습니다. 이 장비를 먼저 등록하세요. 다른 장비의 프로그램이면 --device <장비 이름>을 붙이세요";

// 항목이 있는 장비를 정합니다. 적은 이름(wanted)은 앞뒤 공백을 떼고, 비었으면 적지 않은 것입니다.
// 적었으면 등록한 장비여야 하고(아니면 DeviceNotFound), 적지 않았으면 이 장비입니다. 이 장비가 없으면 None입니다.
// (Config.this_device는 표시가 등록한 장비를 가리킬 때만 채워지므로 늘 등록한 장비입니다)
pub fn target_device(cfg: &Config, wanted: Option<&str>) -> Result<Option<String>, ManageError> {
    match filled(wanted) {
        Some(name) if cfg.devices.iter().any(|d| d.name == name) => Ok(Some(name)),
        Some(name) => Err(ManageError::DeviceNotFound(name)),
        None => Ok(cfg.this_device.clone()),
    }
}

// 프로그램의 명령(적지 않았으면 이름)이 명령 규칙(ask_problem)에 어긋나면 그 까닭의 글로 거절합니다. 어느 장비든
// 읽을 때 명령을 스크립트에 그대로 보내는데, 규칙에 어긋난 명령은 보내지 않아 그 줄이 읽지 못함이 되기 때문입니다.
fn refuse_bad_command(command: &str) -> anyhow::Result<()> {
    if let Some(problem) = ask_problem(command) {
        bail!("{}", problem.text());
    }
    Ok(())
}

// 장비 항목을 등록하고 저장합니다. 등록한 항목을 돌려줍니다. 알림은 버립니다. (add_item_noted)
// 화면 API가 부릅니다.
pub fn add_item(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    req: AddItem,
) -> anyhow::Result<ItemConfig> {
    add_item_noted(cfg_path, home, cwd, req).map(|(item, _)| item)
}

// 장비 항목을 등록하고 저장합니다. 등록한 항목과 알림을 돌려줍니다. 거절하면 아무것도 저장하지 않습니다.
// 항목은 적은 장비(없거나 빈 글이면 이 장비, target_device)의 것입니다. 등록하지 않은 장비는 DeviceNotFound이고,
// 이 장비가 없는데 장비를 적지 않았으면 거절합니다. 다른 장비에는 아직 프로그램만 등록합니다.
// 도구의 폴더는 제 git 저장소의 뿌리여야 합니다. (tool_folder가 folder::inspect_git으로 봅니다) 그 폴더를 프로젝트처럼
// `~/…` 꼴로 저장하고, 이름의 기본값은 폴더 이름입니다.
// 그 폴더가 프로젝트나 다른 도구로 등록돼 있으면 거절하고, 원격 이름은 tool_remote로 정합니다.
// 그 밖의 종류는 이름이 꼭 있어야 하고, 프로그램의 명령(적지 않았으면 이름)은 명령 규칙(refuse_bad_command)을,
// 읽는 곳은 모양을 봅니다.
// 이 장비의 프로그램은 설정에 그대로 둔 옛 실행 파일 플러그인과 이름이 같으면 거절합니다. (refuse_kept_program)
// 구분을 적지 않았으면 기본값(default_scope)이고, 프로그램이 아닌 항목은 구분을 적어 둡니다. 프로그램에는 구분이 없습니다.
// ssh 별칭이 없는 다른 장비에 등록하면 저장하고, 아직 읽지 않는다는 알림 하나를 돌려줍니다. 읽을 때의 안내(cfg.notices)는
// 싣지 않습니다. (명령은 읽을 때 이미 찍습니다)
// 점검 결과는 건드리지 않으므로 점검 잠금을 잡지 않습니다.
// 설정을 읽기 전부터 저장한 뒤까지 설정 저장의 잠금을 쥡니다. 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
// allow(찍은 값)가 있으면 올려도 됨으로 더하되, 그 잠금 안에서 다시 지은 값이 찍은 값과 같을 때만 저장합니다.
// 아니면 아무것도 쓰지 않고 NotSaved로 끝납니다.
pub fn add_item_noted(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    req: AddItem,
) -> anyhow::Result<(ItemConfig, Vec<String>)> {
    let mode = if req.allow.is_some() {
        NewMode::Allow
    } else {
        NewMode::Unset
    };
    add_item_as(cfg_path, home, cwd, req, mode)
}

// add_item_noted와 같되 `--update auto`를 적은 프로그램 항목을 더합니다. 확인을 묻지 않습니다.
// 런타임 꼴에만 "auto"를 적고, 그 밖의 프로그램에는 칸을 적지 않습니다(mode::auto_value).
pub fn add_item_auto(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    req: AddItem,
) -> anyhow::Result<(ItemConfig, Vec<String>)> {
    // 올려도 됨의 찍은 값이 함께 와도 자동 업데이트일 뿐입니다.
    let req = AddItem { allow: None, ..req };
    add_item_as(cfg_path, home, cwd, req, NewMode::Auto)
}

// add_item_noted와 같되 안내만으로 잠근 프로그램 항목을 더합니다. 확인을 묻지 않습니다.
// 더한 뒤에 고치지 않고 한 번에 저장합니다. 둘째 저장이 실패해 잠금이 빠진 항목이 남는 일이 없게 하기 위해서입니다.
pub fn add_item_never(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    req: AddItem,
) -> anyhow::Result<(ItemConfig, Vec<String>)> {
    // 올려도 됨의 찍은 값이 함께 와도 잠급니다.
    let req = AddItem { allow: None, ..req };
    add_item_as(cfg_path, home, cwd, req, NewMode::Never)
}

// add_item_noted, add_item_auto, add_item_never의 몸입니다. mode가 새 항목에 적을 업데이트 방식입니다.
fn add_item_as(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    req: AddItem,
    mode: NewMode,
) -> anyhow::Result<(ItemConfig, Vec<String>)> {
    refuse_foreign_fields(
        req.kind,
        [
            req.scope.is_some(),
            req.path.is_some(),
            req.remote.is_some(),
            req.command.is_some(),
            req.source.is_some(),
            mode != NewMode::Unset,
            req.no_wait.is_some(),
        ],
    )?;
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        let Added {
            item,
            device,
            local,
        } = build_added(&mut cfg, home, cwd, &req, mode)?;
        // 올려도 됨으로 더하는 것은 이 잠금 안에서 다시 지은 값이 찍은 값과 같을 때뿐입니다. 새 항목이라 덧붙는 줄은 없습니다.
        if let Some(confirmed) = &req.allow
            && let Some(reason) = still_printed(&cfg, &item, confirmed.printed())
        {
            return Err(not_saved(reason, false));
        }
        cfg.save_held(cfg_path, held)?;
        let unaliased = cfg
            .devices
            .iter()
            .any(|d| d.name == device && d.ssh.is_none());
        let notices = if !local && unaliased {
            vec![format!(
                "{device}에는 ssh 별칭이 없어 아직 읽지 않습니다. `system-ops device edit {device} --ssh <별칭>`으로 정하세요"
            )]
        } else {
            Vec::new()
        };
        Ok((item, notices))
    })
}

// 더할 항목과 그 장비, 그 장비가 이 장비인지입니다. (build_added)
struct Added {
    item: ItemConfig,
    device: String,
    local: bool,
}

// 등록할 항목을 지어 설정(cfg)의 항목 끝에 넣고 설정 검사까지 합니다. 파일은 건드리지 않습니다.
// mode가 그 항목에 적을 업데이트 방식입니다. 종류에 맞지 않는 칸은 부르는 쪽이 먼저 거절합니다(refuse_foreign_fields).
fn build_added(
    cfg: &mut Config,
    home: &Path,
    cwd: &Path,
    req: &AddItem,
    mode: NewMode,
) -> anyhow::Result<Added> {
    let kind = req.kind;
    let Some(device) = target_device(cfg, req.device.as_deref())? else {
        bail!(NO_THIS_DEVICE);
    };
    let local = cfg.this_device.as_deref() == Some(device.as_str());
    if !local && kind != ItemKind::Program {
        bail!(
            "다른 장비에는 아직 프로그램만 등록할 수 있습니다. 도구, Claude 플러그인, 마켓플레이스, 스킬은 이 장비 것만 등록합니다"
        );
    }
    let mut item = ItemConfig::new(kind, "");
    item.device = Some(device.clone());
    if kind == ItemKind::Tool {
        let Some(path) = filled(req.path.as_deref()) else {
            bail!("폴더를 입력하세요");
        };
        let form = tool_folder(&path, home, cwd)?;
        let folder = paths::expand_tilde_with(&form, home);
        let folder_name = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        item.name = req
            .name
            .as_deref()
            .unwrap_or(&folder_name)
            .trim()
            .to_string();
        check_item_name(cfg, &device, kind, &item.name)?;
        refuse_taken_folder(cfg, None, &form, home, cwd)?;
        item.remote = tool_remote(&folder, filled(req.remote.as_deref()).as_deref())?;
        item.path = Some(form);
    } else {
        let Some(name) = filled(req.name.as_deref()) else {
            bail!("이름을 입력하세요");
        };
        check_item_name(cfg, &device, kind, &name)?;
        if local {
            refuse_kept_program(cfg, kind, &name)?;
        }
        item.name = name;
        item.command = filled(req.command.as_deref());
        if kind == ItemKind::Program {
            refuse_bad_command(item.command_name())?;
        }
        item.source = source_form(req.source.as_deref())?;
    }
    if kind != ItemKind::Program {
        item.scope = Some(
            req.scope
                .unwrap_or_else(|| default_scope(cfg, &item, home, cwd)),
        );
    }
    item.update = match mode {
        NewMode::Unset => None,
        NewMode::Auto => auto_value(&item),
        NewMode::Allow => Some("allow".to_string()),
        NewMode::Never => Some("never".to_string()),
    };
    item.no_wait = req.no_wait.is_some();
    refuse_personal_company(cfg, &item)?;
    cfg.items.push(item.clone());
    cfg.validate()?;
    Ok(Added {
        item,
        device,
        local,
    })
}

// 그 항목을 올려도 됨으로 둘 때 찍는 값입니다. 설정 검사를 마친 설정(build_edited, build_added가 지은 것)으로만 부릅니다.
// 그 항목의 장비(Config::item_device)가 정해지지 않았거나 등록되지 않았으면 NoDevice입니다.
// 미리 짓기와 잠금 안의 다시 견줌이 이 함수 하나를 써서 두 값이 같은 법으로 지어집니다.
fn printed_for(cfg: &Config, item: &ItemConfig) -> Result<PrintedValues, NotSaved> {
    let device = cfg
        .item_device(item)
        .and_then(|name| cfg.devices.iter().find(|d| d.name == name))
        .ok_or(NotSaved::NoDevice)?;
    Ok(PrintedValues::of(cfg, device, item))
}

// 설정 저장의 잠금 안에서 다시 지은 값을 찍은 값(printed)과 견줍니다. 다르면 Changed, 같은데 찍기만 하고 저장하지
// 않는 때에 걸리면 그 까닭, 장비가 정해지지 않았으면 NoDevice입니다. 저장해도 되면 None입니다.
fn still_printed(cfg: &Config, item: &ItemConfig, printed: &PrintedValues) -> Option<NotSaved> {
    match printed_for(cfg, item) {
        Ok(now) if now != *printed => Some(NotSaved::Changed),
        Ok(now) => now.refusal(),
        Err(reason) => Some(reason),
    }
}

// 켜는 걸음의 차례 1입니다. 그 항목을 올려도 됨으로 더할 때 찍을 값을 짓습니다. 어느 잠금도 쥐지 않고 아무것도 쓰지 않습니다.
// 등록의 검사에 걸리면 그 오류 그대로이고, 장비가 정해지지 않았으면 NoDevice입니다(새 항목이라 덧붙는 줄은 없습니다).
pub fn preview_add_item(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    req: &AddItem,
) -> anyhow::Result<PrintedValues> {
    refuse_foreign_fields(
        req.kind,
        [
            req.scope.is_some(),
            req.path.is_some(),
            req.remote.is_some(),
            req.command.is_some(),
            req.source.is_some(),
            true,
            req.no_wait.is_some(),
        ],
    )?;
    let mut cfg = Config::load(cfg_path)?;
    let Added { item, .. } = build_added(&mut cfg, home, cwd, req, NewMode::Allow)?;
    printed_for(&cfg, &item).map_err(|reason| not_saved(reason, false))
}

// 기다리지 않음을 켜기 전에 찍을 것을 그 항목(고치거나 더한 뒤의 것)에서 짓습니다. 봇이 까는지는 봇의 목록과 같은 함수
// (hands)에 묻고, 장비가 정해지지 않았거나 등록되지 않은 항목은 봇이 까는 것이 아닙니다.
fn no_wait_look(cfg: &Config, item: &ItemConfig) -> NoWaitLook {
    let device = cfg.item_device(item);
    NoWaitLook {
        device: device.map(str::to_string),
        name: item.name.clone(),
        installs: device
            .and_then(|name| cfg.devices.iter().find(|d| d.name == name))
            .is_some_and(|device| hands(cfg, device, item).hands == "install"),
    }
}

// 기다리지 않음을 켜서 그 업데이트 방식(mode)으로 더할 때 찍을 것입니다. 요청의 기다리지 않음 칸과 상관없이 켜려는 요청으로
// 봅니다. 어느 잠금도 쥐지 않고 아무것도 쓰지 않습니다. 등록의 검사에 걸리면 그 오류 그대로입니다.
pub fn look_no_wait_add(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    req: &AddItem,
    mode: NewMode,
) -> anyhow::Result<NoWaitLook> {
    refuse_foreign_fields(
        req.kind,
        [
            req.scope.is_some(),
            req.path.is_some(),
            req.remote.is_some(),
            req.command.is_some(),
            req.source.is_some(),
            mode != NewMode::Unset,
            true,
        ],
    )?;
    let mut cfg = Config::load(cfg_path)?;
    let Added { item, .. } = build_added(&mut cfg, home, cwd, req, mode)?;
    Ok(no_wait_look(&cfg, &item))
}

// 고친 항목(new)이 고치기 전(old)과 "설계가 맡긴 것" 11번의 칸(구분, 도구의 폴더·원격 이름, 프로그램의 명령·읽는 곳)에서
// 달라졌는지입니다. 적힌 꼴이 달라도 뜻이 같으면 같은 것으로 봅니다. 구분은 적힌 값(적지 않았으면 회사)과 결과가 들어갈
// 보고서(Config::item_scope) 가운데 하나라도 바뀌면 바뀐 것이고, 폴더는 같은 폴더인지(same_folder)로, 원격 이름과 명령은
// 비었을 때의 값(origin, 이름)으로 견줍니다.
// (회사 목록의 마켓플레이스 것은 적힌 구분과 상관없이 회사라, 적힌 구분을 고쳐도 보고서는 같을 수 있습니다. 그래도 지웁니다)
fn results_change(
    cfg: &Config,
    old: &ItemConfig,
    new: &ItemConfig,
    home: &Path,
    cwd: &Path,
) -> bool {
    let moved = match (old.path.as_deref(), new.path.as_deref()) {
        (None, None) => false,
        (old_path, Some(new_path)) => !same_folder(old_path, new_path, home, cwd),
        (Some(_), None) => true,
    };
    let stored = |item: &ItemConfig| item.scope.unwrap_or(Scope::Company);
    stored(old) != stored(new)
        || cfg.item_scope(old) != cfg.item_scope(new)
        || moved
        || old.remote_name() != new.remote_name()
        || old.command_name() != new.command_name()
        || old.source != new.source
}

// 그 구분의 결과가 들어가는 보고서입니다. (회사는 local.json, 개인은 personal.json)
fn report_of(scope: Scope) -> ReportFile {
    match scope {
        Scope::Company => ReportFile::Local,
        Scope::Personal => ReportFile::Personal,
    }
}

// 등록한 장비 항목을 고치고 저장합니다. 고친 항목을 돌려줍니다. 가리킨 장비의 항목(ItemRef, target_device)을 고치고,
// 그 장비에 없는 항목이면 ManageError::ItemNotFound입니다.
// 고칠 수 있는 것은 구분, 도구의 폴더와 원격 이름, 프로그램의 명령과 읽는 곳이고, 고친 칸은 등록할 때와 같은 검사를 합니다.
// 도구의 폴더를 적으면 그 폴더를 등록할 때처럼 다시 보고(tool_folder: 있는 폴더인지, folder::inspect_git으로 제 git 저장소의
// 뿌리인지), 다른 곳으로 옮기면 그 폴더가 프로젝트나 다른 도구로 등록돼 있지 않은지 봅니다. (자기 자신과는 견주지 않습니다)
// 폴더나 원격 이름을 적으면 원격 이름을 그 저장소에서 다시 정합니다(tool_remote). 원격 이름 없이 폴더만 옮기면 지금 견주는
// 원격(적어 둔 이름, 없으면 origin)을 새 저장소에서 찾고, 새 저장소에 원격이 하나도 없으면 비웁니다(moved_remote).
// 구분만 고칠 때는 폴더를 보지 않습니다.
// "설계가 맡긴 것" 11번의 칸이 바뀌면(results_change) 그 항목의 지난 결과를 두 보고서에서 바로 지웁니다. (purge_item)
// 바뀐 칸이 없어도 고친 뒤 그 항목의 보고서(Config::item_scope: 회사는 local.json, 개인은 personal.json)가 아닌 쪽에
// 남아 있는 그 항목의 줄과 결과는 지웁니다. (purge_item_outside) 구분 줄이나 회사 마켓플레이스 목록을 명령 밖에서 바꾼
// 뒤에도, 고치는 명령이 끝나면 그 항목의 결과가 제 것이 아닌 보고서에 남지 않습니다. 제 보고서의 줄은 그대로 둡니다.
// 결과를 설정보다 먼저 지워서, 저장에 실패해도 구분을 바꾼 항목의 결과가 다른 구분의 보고서에 남지 않게 합니다.
// 점검 잠금 안에서 합니다. 점검이 돌고 있으면 아무것도 바꾸지 않고 CheckError::Busy로 끝납니다.
// 지우는 것은 그 항목이 있는 장비(Config::item_device)의 줄과 결과뿐입니다.
// 점검 잠금 안에서 설정 저장의 잠금을 쥐고 합니다(점검 잠금 → 설정 저장의 잠금). 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
// 업데이트 방식을 올려도 됨(찍은 값)으로 고치는 요청은 두 잠금 안에서 다시 지은 값이 찍은 값과 같을 때만 저장합니다. 아니면 지난 줄도
// 설정도 건드리지 않고 NotSaved로 끝나고, 그 항목이 이미 올려도 됨이었으면 덧붙는 줄의 표시를 씌웁니다.
// 업데이트 방식이나 기다리지 않음만 고치면 지난 줄과 결과는 지우지 않습니다(results_change에 둘은 들지 않습니다).
// 올려도 됨인 항목 가운데 바탕이 바뀐 것을 적지 않은 것으로 돌리고 그 수를 돌려줍니다(opinion::revert_changed).
// 돌려주는 항목은 저장한 설정의 그 자리 것이라 꺼진 올려도 됨이 보입니다. 같은 요청에 올려도 됨(찍은 값)을 적은 항목은 돌리지 않습니다.
pub fn edit_item(
    cfg_path: &Path,
    data_dir: &Path,
    home: &Path,
    cwd: &Path,
    item: ItemRef,
    req: EditItem,
) -> anyhow::Result<(ItemConfig, usize)> {
    save_edit(cfg_path, data_dir, home, cwd, item, req, false).map(|(item, count, _)| (item, count))
}

// edit_item과 같이 저장하고, 알릴 것이 있는지를 셋째 값으로 함께 돌려줍니다. 안내만 (런타임 기본)이던 항목이 이 고치기로
// 봇이 올리는 자동 업데이트가 되었으면 참입니다(LEFT_RUNTIME_LINE). 봇이 올리지 않는 장비의 항목은 보이는 글이 그대로라 거짓입니다.
pub fn edit_item_telling(
    cfg_path: &Path,
    data_dir: &Path,
    home: &Path,
    cwd: &Path,
    item: ItemRef,
    req: EditItem,
) -> anyhow::Result<(ItemConfig, usize, bool)> {
    save_edit(cfg_path, data_dir, home, cwd, item, req, false)
}

// 화면 API의 고치기입니다. 안내만 (런타임 기본)이던 항목이 자동 업데이트가 되는 고치기는 어느 장비의 것이든 아무것도 쓰지 않고
// LeavesRuntime으로 끝납니다. 그 밖에는 edit_item과 같습니다.
pub fn edit_item_from_screen(
    cfg_path: &Path,
    data_dir: &Path,
    home: &Path,
    cwd: &Path,
    item: ItemRef,
    req: EditItem,
) -> anyhow::Result<(ItemConfig, usize)> {
    save_edit(cfg_path, data_dir, home, cwd, item, req, true).map(|(item, count, _)| (item, count))
}

// 위의 세 길이 함께 쓰는 몸입니다. from_screen이면 런타임 기본에서 자동 업데이트로 가는 고치기를 거절합니다.
// 셋째 값은 edit_item_telling의 것입니다.
fn save_edit(
    cfg_path: &Path,
    data_dir: &Path,
    home: &Path,
    cwd: &Path,
    item: ItemRef,
    req: EditItem,
    from_screen: bool,
) -> anyhow::Result<(ItemConfig, usize, bool)> {
    with_check_lock(data_dir, move || {
        with_save_lock(cfg_path, |held| {
            let mut cfg = Config::load(cfg_path)?;
            let before = cfg.clone();
            let allow = matches!(req.update, Some(SetOpinion::Allow(_)));
            let Edited { index, old, new } =
                build_edited(&mut cfg, home, cwd, &item, &req, allow, false)?;
            // 올려도 됨은 이 잠금 안에서 다시 지은 값이 찍은 값과 같을 때만 저장합니다. 지난 줄을 지우기 전에 견줍니다.
            // 이미 올려도 됨이었는지는 방금 읽은 설정으로 봅니다.
            if let Some(SetOpinion::Allow(confirmed)) = &req.update
                && let Some(reason) = still_printed(&cfg, &new, confirmed.printed())
            {
                return Err(not_saved(reason, old.opinion() == Opinion::Allow));
            }
            // 바탕(명령 낱말, 읽는 곳)이 바뀐 올려도 됨을 끕니다. 같은 요청에 올려도 됨을 적었으면 그 항목은 남깁니다.
            let reverted = opinion::revert_changed(&before, &mut cfg, allow.then_some(index));
            let saved = &cfg.items[index];
            // 업데이트 방식을 적지 않은 요청이 런타임 기본을 자동 업데이트로 바꾸는지입니다. 거절은 지난 줄을 지우기 전에 합니다.
            let leaves_runtime = req.update.is_none()
                && mode_of(&old) == Some(Mode::RuntimeDefault)
                && mode_of(saved) == Some(Mode::Auto);
            if from_screen && leaves_runtime {
                return Err(LeavesRuntime.into());
            }
            let tell = leaves_runtime && mode_text(&cfg, saved).as_deref() == Some("자동 업데이트");
            // 지울 줄과 결과는 설정에 넣은 그 항목(items의 그 자리)이 있는 장비의 것입니다. 장비가 정해지지 않은 항목은
            // 점검하지 않아 보고서에 줄이 없으므로 지우지 않습니다.
            if let Some(device) = cfg.item_device(saved) {
                if results_change(&cfg, &old, saved, home, cwd) {
                    purge_item(data_dir, device, saved.kind, &saved.name)?;
                } else if let Some(scope) = cfg.item_scope(saved) {
                    // 바뀐 칸이 없어도, 고친 뒤 그 항목의 보고서가 아닌 쪽에 남아 있는 줄과 결과는 지웁니다.
                    purge_item_outside(
                        data_dir,
                        device,
                        saved.kind,
                        &saved.name,
                        report_of(scope),
                    )?;
                }
            }
            cfg.save_held(cfg_path, held)?;
            Ok((cfg.items[index].clone(), reverted, tell))
        })
    })
}

// 고칠 항목의 items 안 자리와 고치기 전·뒤의 항목입니다. (build_edited)
struct Edited {
    index: usize,
    old: ItemConfig,
    new: ItemConfig,
}

// 가리킨 항목(item)을 그 요청으로 고쳐 설정(cfg)에 넣고 설정 검사까지 합니다. 파일과 보고서는 건드리지 않습니다.
// 업데이트 방식은 allow면 올려도 됨, 요청이 Notify(`--update auto`)면 런타임 꼴에 "auto"를 적고 그 밖에는 키를 지우고,
// Never면 "never"를 적고, 요청에 없으면 그대로 둡니다. allow면 요청에 업데이트 방식이 없어도 적은 것으로 보아 프로그램이 아닌
// 종류는 거절합니다. no_wait도 같습니다: 참이면 요청에 기다리지 않음이 없어도 켜려는 요청으로 봅니다(켜기 전의 미리 보기만
// 참을 줍니다). 거짓이면 요청의 칸대로 켜거나 끄고, 칸이 없으면 그대로 둡니다.
fn build_edited(
    cfg: &mut Config,
    home: &Path,
    cwd: &Path,
    item: &ItemRef,
    req: &EditItem,
    allow: bool,
    no_wait: bool,
) -> anyhow::Result<Edited> {
    let ItemRef { device, kind, name } = item;
    let kind = *kind;
    let device = target_device(cfg, device.as_deref())?;
    let Some(index) = cfg.item_index_on(device.as_deref(), kind, name) else {
        return Err(item_not_found(cfg, device.as_deref(), kind, name));
    };
    refuse_foreign_fields(
        kind,
        [
            req.scope.is_some(),
            req.path.is_some(),
            req.remote.is_some(),
            req.command.is_some(),
            req.source.is_some(),
            req.update.is_some() || allow,
            req.no_wait.is_some() || no_wait,
        ],
    )?;
    let old = cfg.items[index].clone();
    let mut item = old.clone();
    if let Some(scope) = req.scope {
        item.scope = Some(scope);
    }
    if let Some(path) = &req.path {
        // 빈 글을 지금 폴더(cwd)로 읽지 않습니다. 등록할 때와 같이 거절합니다.
        let Some(path) = filled(Some(path)) else {
            bail!("폴더를 입력하세요");
        };
        let form = tool_folder(&path, home, cwd)?;
        if !same_folder(old.path.as_deref(), &form, home, cwd) {
            refuse_taken_folder(cfg, Some(index), &form, home, cwd)?;
        }
        item.path = Some(form);
    }
    let wanted = filled(req.remote.as_deref());
    if req.path.is_some() || wanted.is_some() {
        // 폴더를 고치지 않았으면 적어 둔 폴더를 등록할 때처럼 다시 봅니다.
        let form = match (&req.path, item.path.as_deref()) {
            (Some(_), Some(path)) => path.to_string(),
            (None, Some(path)) => tool_folder(path, home, cwd)?,
            (_, None) => bail!("폴더를 입력하세요"),
        };
        let folder = paths::expand_tilde_with(&form, home);
        item.remote = match wanted {
            Some(name) => tool_remote(&folder, Some(&name))?,
            None => moved_remote(&folder, old.remote.as_deref())?,
        };
    }
    item.command = edited_text(&old.command, &req.command);
    // 명령은 바뀐 때만 봅니다. 그래야 파일에 이미 어긋난 명령이 든 항목의 다른 칸을 고칠 수 있습니다.
    if kind == ItemKind::Program && item.command_name() != old.command_name() {
        refuse_bad_command(item.command_name())?;
    }
    item.source = edited_text(&old.source, &req.source);
    if item.source != old.source {
        item.source = source_form(item.source.as_deref())?;
    }
    if allow {
        item.update = Some("allow".to_string());
    } else {
        match &req.update {
            // 명령 낱말과 읽는 곳을 고친 뒤의 항목으로 정합니다.
            Some(SetOpinion::Notify) => item.update = auto_value(&item),
            Some(SetOpinion::Never) => item.update = Some("never".to_string()),
            Some(SetOpinion::Allow(_)) | None => {}
        }
    }
    item.no_wait = match &req.no_wait {
        _ if no_wait => true,
        Some(SetWait::NoWait(_)) => true,
        Some(SetWait::Wait) => false,
        None => item.no_wait,
    };
    refuse_personal_company(cfg, &item)?;
    cfg.items[index] = item.clone();
    cfg.validate()?;
    Ok(Edited {
        index,
        old,
        new: item,
    })
}

// 켜는 걸음의 차례 1입니다. 그 항목을 그 요청으로 고치며 올려도 됨으로 둘 때 찍을 값과, 이미 올려도 됨이었는지를 짓습니다.
// 요청의 update 칸과 상관없이 올려도 됨을 켜려는 요청으로 봅니다. 어느 잠금도 쥐지 않고 아무것도 쓰지 않습니다.
// 고치기의 검사에 걸리면 그 오류 그대로이고, 장비가 정해지지 않았으면 NoDevice입니다(이미 올려도 됨이었으면 덧붙는 줄의 표시).
pub fn preview_edit_item(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    item: &ItemRef,
    req: &EditItem,
) -> anyhow::Result<Preview> {
    let mut cfg = Config::load(cfg_path)?;
    let Edited { old, new, .. } = build_edited(&mut cfg, home, cwd, item, req, true, false)?;
    let was_allowed = old.opinion() == Opinion::Allow;
    let printed = printed_for(&cfg, &new).map_err(|reason| not_saved(reason, was_allowed))?;
    Ok(Preview {
        printed,
        was_allowed,
    })
}

// 그 항목을 그 요청으로 고치며 기다리지 않음을 켤 때 찍을 것입니다. 요청의 기다리지 않음 칸과 상관없이 켜려는 요청으로 보고,
// allow는 같은 명령이 올려도 됨도 켜려는지입니다(요청의 update 칸은 찍은 값을 받기 전이라 비어 있습니다).
// 아무것도 쓰지 않습니다. 점검이 돌고 있으면 설정을 읽기 전에 CheckError::Busy이고, 고치기의 검사에 걸리면 그 오류 그대로입니다.
pub fn look_no_wait_edit(
    cfg_path: &Path,
    data_dir: &Path,
    home: &Path,
    cwd: &Path,
    item: &ItemRef,
    req: &EditItem,
    allow: bool,
) -> anyhow::Result<NoWaitLook> {
    if check_running(data_dir) {
        return Err(CheckError::Busy.into());
    }
    let mut cfg = Config::load(cfg_path)?;
    let Edited { new, .. } = build_edited(&mut cfg, home, cwd, item, req, allow, true)?;
    Ok(no_wait_look(&cfg, &new))
}

// 등록한 장비 항목을 지우고 저장합니다. 가리킨 장비의 항목(ItemRef, target_device) 하나만 지우고, 그 장비에 없는 항목이면
// ManageError::ItemNotFound입니다.
// 그 항목의 지난 결과를 두 보고서에서 먼저 지운 뒤(purge_item, 프로그램을 지운 뒤 그 장비를 읽을 수 없으면 그 장비의 구역째
// purge_device) 저장합니다. 장비의 폴더나 설치된 것은 건드리지 않습니다.
// 점검 잠금 안에서 합니다. 점검이 돌고 있으면 아무것도 바꾸지 않고 CheckError::Busy로 끝납니다.
// 점검 잠금 안에서 설정 저장의 잠금을 쥐고 합니다(점검 잠금 → 설정 저장의 잠금). 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn remove_item(cfg_path: &Path, data_dir: &Path, item: ItemRef) -> anyhow::Result<()> {
    let ItemRef { device, kind, name } = item;
    with_check_lock(data_dir, || {
        with_save_lock(cfg_path, |held| {
            let mut cfg = Config::load(cfg_path)?;
            // 장비를 고르지 않은 지우기는 이 장비의 항목을 지웁니다. 이 장비가 없으면 장비가 정해지지 않은 항목입니다.
            let device = target_device(&cfg, device.as_deref())?;
            let Some(index) = cfg.item_index_on(device.as_deref(), kind, &name) else {
                return Err(item_not_found(&cfg, device.as_deref(), kind, &name));
            };
            cfg.items.remove(index);
            // 지울 줄과 결과는 그 항목이 있는 장비의 것입니다. 장비가 정해지지 않은 항목은 점검하지 않아 보고서에 줄이 없으므로 지우지 않습니다.
            if let Some(device) = &device {
                // 프로그램을 지운 뒤 읽을 수 있는 장비가 아니면(떠 있는 것을 읽지 않는 다른 장비의 마지막 프로그램이었거나 ssh 별칭이 없으면)
                // 다음 점검도 그 장비를 읽지 않으므로 보고서에 그 장비의 구역을 남기지 않습니다.
                let unreadable = cfg
                    .devices
                    .iter()
                    .find(|d| &d.name == device)
                    .is_some_and(|d| !cfg.is_readable_device(d));
                if kind == ItemKind::Program && unreadable {
                    purge_device(data_dir, device)?;
                } else {
                    purge_item(data_dir, device, kind, &name)?;
                }
            }
            cfg.save_held(cfg_path, held)
        })
    })
}

// 도구를 찾을 폴더를 더하고 저장합니다. 폴더가 없거나 비었으면 거절합니다. 이미 있으면 그대로 둡니다. (add_root와 같은 규칙)
// 프로젝트의 훑을 폴더와는 따로입니다.
// 설정을 읽기 전부터 저장한 뒤까지 설정 저장의 잠금을 쥡니다. 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn add_tool_root(cfg_path: &Path, home: &Path, cwd: &Path, path: &str) -> anyhow::Result<()> {
    need_folder(path)?;
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        let root = stored_folder(path, home, cwd)?;
        if folder_index(&cfg.item_suggest.roots, &root, home, cwd).is_some() {
            return Ok(());
        }
        cfg.item_suggest.roots.push(root);
        cfg.save_held(cfg_path, held)
    })
}

// 도구를 찾을 폴더를 빼고 저장합니다. 폴더가 이미 없어졌어도 뺄 수 있습니다. 목록에 없거나 비었으면 오류입니다.
// (remove_root와 같은 규칙)
// 설정을 읽기 전부터 저장한 뒤까지 설정 저장의 잠금을 쥡니다. 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn remove_tool_root(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    path: &str,
) -> anyhow::Result<()> {
    need_folder(path)?;
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        let form = folder_form(path, home, cwd);
        let Some(index) = folder_index(&cfg.item_suggest.roots, &form, home, cwd) else {
            bail!("도구를 찾을 폴더가 아닙니다: {form}");
        };
        cfg.item_suggest.roots.remove(index);
        cfg.save_held(cfg_path, held)
    })
}

// 숨길 후보의 key가 비었거나 공백뿐이면 거절합니다. 도구는 폴더라 `폴더를 입력하세요`, 그 밖은 `이름을 입력하세요`입니다.
fn need_key(kind: ItemKind, key: &str) -> anyhow::Result<()> {
    if kind == ItemKind::Tool {
        return need_folder(key);
    }
    if key.trim().is_empty() {
        bail!("이름을 입력하세요");
    }
    Ok(())
}

// 숨긴 후보의 key를 적는 꼴입니다. 도구는 폴더라 folder_form의 꼴이고, 그 밖은 앞뒤 공백을 뗀 이름입니다.
fn hidden_key(kind: ItemKind, key: &str, home: &Path, cwd: &Path) -> String {
    match kind {
        ItemKind::Tool => folder_form(key, home, cwd),
        _ => key.trim().to_string(),
    }
}

// 숨긴 목록에서 그 후보(key는 hidden_key의 꼴)의 자리입니다. 도구는 적힌 꼴이 달라도 같은 폴더면 찾고(same_folder),
// 그 밖은 앞뒤 공백을 뗀 이름으로 견줍니다.
fn hidden_index(
    hidden: &[HiddenItem],
    kind: ItemKind,
    key: &str,
    home: &Path,
    cwd: &Path,
) -> Option<usize> {
    hidden.iter().position(|item| {
        item.kind == kind
            && match kind {
                ItemKind::Tool => same_folder(Some(&item.key), key, home, cwd),
                _ => hidden_key(kind, &item.key, home, cwd) == key,
            }
    })
}

// 장비 항목 후보를 숨기고 저장합니다. 이미 숨겼으면 그대로 둡니다. 숨긴 목록은 프로젝트의 것과 따로입니다.
// 빈 key는 거절합니다. (need_key) 도구는 폴더로 숨기므로 없는 폴더(도구 이름을 적은 경우 등)는 저장할 꼴을 보이며 거절합니다.
// 설정을 읽기 전부터 저장한 뒤까지 설정 저장의 잠금을 쥡니다. 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn hide_item(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    kind: ItemKind,
    key: &str,
) -> anyhow::Result<()> {
    need_key(kind, key)?;
    let key = hidden_key(kind, key, home, cwd);
    if kind == ItemKind::Tool && !paths::expand_tilde_with(&key, home).is_dir() {
        bail!("도구 후보는 폴더로 숨깁니다. 폴더를 찾을 수 없습니다: {key}");
    }
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        if hidden_index(&cfg.item_suggest.hidden, kind, &key, home, cwd).is_some() {
            return Ok(());
        }
        cfg.item_suggest.hidden.push(HiddenItem { kind, key });
        cfg.save_held(cfg_path, held)
    })
}

// 숨긴 장비 항목 후보를 다시 보이게 하고 저장합니다. 숨긴 목록에 없거나 key가 비었으면 오류입니다.
// 설정을 읽기 전부터 저장한 뒤까지 설정 저장의 잠금을 쥡니다. 쥐지 못하면 아무것도 쓰지 않고 SaveLockBusy로 끝납니다.
pub fn unhide_item(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    kind: ItemKind,
    key: &str,
) -> anyhow::Result<()> {
    need_key(kind, key)?;
    with_save_lock(cfg_path, |held| {
        let mut cfg = Config::load(cfg_path)?;
        let key = hidden_key(kind, key, home, cwd);
        let Some(index) = hidden_index(&cfg.item_suggest.hidden, kind, &key, home, cwd) else {
            bail!("숨긴 후보가 아닙니다");
        };
        cfg.item_suggest.hidden.remove(index);
        cfg.save_held(cfg_path, held)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::CheckError;
    use crate::collect::device::{ProgramStatus, ProgramVersion};
    use crate::collect::manifest::StackInfo;
    use crate::config::Opinion;
    use crate::config::{HiddenItem, item_ref};
    use crate::devices::marker_path;
    use crate::devices::write_marker;
    use crate::devices::{BOUND_TEXT, NOT_BOUND_TEXT, bound_text};
    use crate::devices::{MarkState, bound_path, mark_state, write_marker_only};
    use crate::machine::{
        bound_value,
        testing::{OTHER, VALUE},
    };
    use crate::model::{Category, Finding, Menu, Severity};
    use crate::net::UsedSources;
    use crate::opinion::{NotSaved, PrintedValues, reason_of, still_allowed};
    use crate::plugins::PluginStatus;
    use crate::report::{
        DeviceSection, ProjectResult, ReportFile, build_reports, read_report, write_report,
    };
    use crate::rules::plugin::plugin_findings;
    use crate::testutil::{commit_all, commit_file, git_cmd, git_out};

    // 임시 환경입니다. home 아래에 code 폴더가 있고, work는 홈 밖의 폴더입니다.
    struct Env {
        _dir: tempfile::TempDir,
        home: std::path::PathBuf,
        work: std::path::PathBuf,
        data: std::path::PathBuf,
        cfg: std::path::PathBuf,
    }

    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let work = dir.path().join("work");
        std::fs::create_dir_all(home.join("code/demo")).unwrap();
        std::fs::create_dir_all(work.join("projects")).unwrap();
        let cfg = dir.path().join("config/config.toml");
        Env {
            data: dir.path().join("data"),
            _dir: dir,
            home,
            work,
            cfg,
        }
    }

    impl Env {
        // 홈 아래에 저장소를 만들고 원격을 답니다.
        fn repo(&self, rel: &str, remotes: &[(&str, &str)]) -> std::path::PathBuf {
            let dir = self.home.join(rel);
            std::fs::create_dir_all(&dir).unwrap();
            git_cmd(&dir, &["init", "-q"]);
            for (name, url) in remotes {
                git_cmd(&dir, &["remote", "add", name, url]);
            }
            dir
        }

        fn add(&self, req: AddProject) -> anyhow::Result<ProjectConfig> {
            add_project(&self.cfg, &self.home, &self.home, req)
        }

        // edit_telling과 같고, 고친 프로젝트만 돌려줍니다.
        fn edit(&self, name: &str, req: EditProject) -> anyhow::Result<ProjectConfig> {
            self.edit_telling(name, req).map(|edited| edited.project)
        }

        // 고치기·지우기는 점검 잠금을 잡습니다. 다른 시험이 같은 순간에 자식 프로세스를 띄우면 그 자식이 exec 직전까지
        // 방금 놓은 잠금 파일을 잠깐 쥐고 있을 수 있어서, Busy면 조금 기다렸다 다시 합니다. (check의 run_when_free와 같은 까닭)
        // 구분을 바꿔 지운 칸의 이름도 함께 돌려줍니다.
        fn edit_telling(&self, name: &str, req: EditProject) -> anyhow::Result<EditedProject> {
            when_free(|| {
                let req = EditProject {
                    name: req.name.clone(),
                    path: req.path.clone(),
                    deployed: req.deployed.clone(),
                    base: req.base.clone(),
                    auto_fix: req.auto_fix.clone(),
                    handoff: req.handoff.clone(),
                    key: req.key.clone(),
                    ..req
                };
                edit_project(&self.cfg, &self.data, &self.home, &self.home, name, req)
            })
        }

        fn remove(&self, name: &str) -> anyhow::Result<Option<String>> {
            when_free(|| remove_project(&self.cfg, &self.data, name))
        }

        fn text(&self) -> String {
            std::fs::read_to_string(&self.cfg).unwrap_or_default()
        }

        fn logins(&self, logins: &[&str]) {
            for login in logins {
                add_login(&self.cfg, login).unwrap();
            }
        }

        // 그 프로젝트의 줄이 있는 보고서 둘(personal.json, local.json)을 씁니다. 점검을 돌리지 않고 줄만 둡니다.
        fn write_rows(&self, project: &ProjectConfig) {
            let result = ProjectResult {
                project: project.clone(),
                kind: ProjectKind::Internal,
                stack: StackInfo::default(),
                git: None,
                packages: Vec::new(),
                findings: Vec::new(),
                skipped: None,
                base: None,
            };
            let (personal, local) = build_reports(
                &[result],
                &[],
                &[],
                &[],
                &UsedSources::default(),
                &[],
                chrono::Utc::now(),
            );
            write_report(&self.data, &personal).unwrap();
            write_report(&self.data, &local).unwrap();
        }

        // 보고서 파일의 글입니다.
        fn report_text(&self, file: ReportFile) -> String {
            std::fs::read_to_string(self.data.join("reports").join(file.file_name())).unwrap()
        }

        // 두 보고서의 프로젝트 줄 이름입니다.
        fn row_names(&self) -> Vec<String> {
            [ReportFile::Personal, ReportFile::Local]
                .into_iter()
                .filter_map(|file| read_report(&self.data, file).unwrap())
                .flat_map(|report| report.projects)
                .map(|row| row.name)
                .collect()
        }
    }

    fn when_free<T>(work: impl Fn() -> anyhow::Result<T>) -> anyhow::Result<T> {
        let busy = |result: &anyhow::Result<T>| matches!(result, Err(err) if matches!(err.downcast_ref::<CheckError>(), Some(CheckError::Busy)));
        let mut result = work();
        for _ in 0..50 {
            if !busy(&result) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            result = work();
        }
        result
    }

    fn folder(path: &str, scope: Scope) -> AddProject {
        AddProject {
            path: Some(path.to_string()),
            remote: None,
            remote_name: None,
            name: None,
            scope,
            kind: None,
            deployed: None,
            base: None,
            auto_fix: None,
            handoff: None,
            key: None,
        }
    }

    fn no_change() -> EditProject {
        EditProject {
            name: None,
            scope: None,
            path: None,
            kind: None,
            reread: false,
            deployed: None,
            base: None,
            auto_fix: None,
            handoff: None,
            key: None,
        }
    }

    #[test]
    fn add_project_reads_the_folder_and_stores_a_home_path() {
        let e = env();
        e.logins(&["demo"]);
        let repo = e.repo("code/mono", &[("origin", "git@example.com:demo/mono.git")]);
        std::fs::create_dir_all(repo.join("web")).unwrap();
        crate::testutil::commit_file(&repo, "web/a.txt", "1");
        // 홈 아래 절대 경로는 `~/…`로 줄이고, 이름은 폴더 이름, 원격과 하위 폴더는 폴더에서 읽습니다.
        let mut req = folder(repo.join("web").to_str().unwrap(), Scope::Personal);
        req.remote = Some("git@example.com:acme/ignored.git".to_string());
        req.kind = Some(ProjectKind::Service);
        let added = e.add(req).unwrap();
        assert_eq!(added.name, "web");
        assert_eq!(added.path.as_deref(), Some("~/code/mono/web"));
        assert_eq!(
            added.remote.as_deref(),
            Some("git@example.com:demo/mono.git")
        );
        assert_eq!(added.subdir.as_deref(), Some("web"));
        assert_eq!(added.kind, Some(ProjectKind::Service));
        assert_eq!(Config::load(&e.cfg).unwrap().projects, vec![added]);

        // 상대 경로는 cwd 기준이고, 이름을 줄 수 있습니다. 원격이 없는 폴더도 등록됩니다.
        let mut req = folder("demo", Scope::Company);
        req.name = Some(" 데모 ".to_string());
        let plain = add_project(&e.cfg, &e.home, &e.home.join("code"), req).unwrap();
        assert_eq!(plain.name, "데모");
        assert_eq!(plain.path.as_deref(), Some("~/code/demo"));
        assert_eq!(plain.remote, None);

        // 홈 밖의 폴더는 절대 경로 그대로입니다.
        let outside = add_project(
            &e.cfg,
            &e.home,
            &e.work,
            folder("projects/", Scope::Company),
        )
        .unwrap();
        assert_eq!(
            outside.path,
            Some(e.work.join("projects").to_string_lossy().into_owned())
        );
    }

    #[test]
    fn add_project_refusals_save_nothing() {
        let e = env();
        e.logins(&["demo"]);
        e.repo(
            "code/acme-lib",
            &[("origin", "git@example.com:acme/lib.git")],
        );
        e.repo("code/blog", &[("origin", "git@example.com:demo/blog.git")]);
        e.add(folder("~/code/blog", Scope::Personal)).unwrap();
        let before = e.text();
        let refused = |req: AddProject| format!("{:#}", e.add(req).unwrap_err());

        assert_eq!(
            refused(folder("~/code/acme-lib", Scope::Personal)),
            "원격 주소의 주인(acme)이 개인 계정 목록에 없습니다"
        );
        assert_eq!(
            refused(folder("~/code/blog", Scope::Company)),
            "같은 이름의 프로젝트가 이미 있습니다"
        );
        let mut other_name = folder("~/code/blog", Scope::Personal);
        other_name.name = Some("blog2".to_string());
        assert_eq!(refused(other_name), "이미 등록한 폴더입니다: blog");
        let mut slash = folder("~/code/demo", Scope::Company);
        slash.name = Some("a/b".to_string());
        assert_eq!(refused(slash), "이름에는 `/`와 `:`를 쓸 수 없습니다");
        assert!(
            refused(folder("~/code/nope", Scope::Company)).starts_with("폴더를 찾을 수 없습니다: ")
        );
        // 폴더도 원격도 없으면 거절합니다.
        let nothing = AddProject {
            path: None,
            name: Some("x".to_string()),
            ..folder("", Scope::Company)
        };
        assert_eq!(
            refused(nothing),
            "폴더나 원격 주소 가운데 하나는 있어야 합니다"
        );
        assert_eq!(e.text(), before);
    }

    // 폴더 ~/code/<dir>(없으면 만든다)를 두 칸과 함께 더합니다. 이름은 폴더 이름입니다.
    fn keyed(
        e: &Env,
        dir: &str,
        scope: Scope,
        auto_fix: Option<&str>,
        handoff: Option<&str>,
    ) -> anyhow::Result<ProjectConfig> {
        std::fs::create_dir_all(e.home.join("code").join(dir)).unwrap();
        e.add(AddProject {
            auto_fix: auto_fix.map(str::to_string),
            handoff: handoff.map(str::to_string),
            ..folder(&format!("~/code/{dir}"), scope)
        })
    }

    fn keys(auto_fix: Option<Option<&str>>, handoff: Option<Option<&str>>) -> EditProject {
        EditProject {
            auto_fix: auto_fix.map(|v| v.map(str::to_string)),
            handoff: handoff.map(|v| v.map(str::to_string)),
            ..no_change()
        }
    }

    fn to_scope(scope: Scope) -> EditProject {
        EditProject {
            scope: Some(scope),
            ..no_change()
        }
    }

    const COMPANY_TEXT: &str = "회사 프로젝트에는 auto_fix를 적지 않습니다: ";

    #[test]
    fn add_project_writes_auto_fix_and_handoff() {
        let e = env();
        add_handoff(&e.cfg, "demo-service").unwrap();
        let blog = keyed(&e, "demo-blog", Scope::Personal, Some(" pr "), None).unwrap();
        let api = keyed(&e, "demo-api", Scope::Company, None, Some(" demo-service ")).unwrap();
        let bare = keyed(&e, "demo-lib", Scope::Personal, Some(""), Some("")).unwrap(); // 빈 글은 적지 않은 것
        assert_eq!(
            (
                blog.auto_fix.as_deref(),
                api.handoff.as_deref(),
                &bare.auto_fix,
                &bare.handoff
            ),
            (Some("pr"), Some("demo-service"), &None, &None)
        );
        assert_eq!(
            Config::load(&e.cfg).unwrap().projects,
            vec![blog, api, bare]
        );
    }

    #[test]
    fn add_project_with_a_key_of_the_other_scope_saves_nothing() {
        let e = env();
        add_handoff(&e.cfg, "demo-service").unwrap();
        let before = e.text();
        let refused = |scope: Scope, auto_fix: Option<&str>, handoff: Option<&str>| {
            format!(
                "{:#}",
                keyed(&e, "demo-x", scope, auto_fix, handoff).unwrap_err()
            )
        };
        assert_eq!(
            refused(Scope::Company, Some("pr"), None),
            format!("{COMPANY_TEXT}demo-x (넘길 곳 handoff를 적습니다)")
        );
        assert_eq!(
            refused(Scope::Personal, None, Some("demo-service")),
            "개인 프로젝트에는 넘길 곳을 적지 않습니다: demo-x"
        );
        assert_eq!(
            refused(Scope::Company, None, Some("demo-none")),
            "넘길 곳이 등록돼 있지 않습니다: demo-none (system-ops handoff add demo-none)"
        );
        assert_eq!(
            refused(Scope::Personal, Some("merge"), None),
            "이 값은 아직 쓸 수 없습니다: auto_fix = \"merge\" (머지와 반영은 뒤 단계에서 만듭니다)"
        );
        assert_eq!(e.text(), before);
    }

    #[test]
    fn edit_sets_and_clears_the_two_keys() {
        let e = env();
        add_handoff(&e.cfg, "demo-service").unwrap();
        keyed(&e, "demo-blog", Scope::Personal, None, None).unwrap();
        keyed(&e, "demo-api", Scope::Company, None, None).unwrap();
        let fix = |req| e.edit("demo-blog", req).unwrap().auto_fix;
        assert_eq!(
            [
                fix(keys(Some(Some("pr")), None)),
                fix(keys(None, None)),
                fix(keys(Some(Some(" ")), None)),
                fix(keys(Some(None), None))
            ],
            [
                Some("pr".to_string()),
                Some("pr".to_string()),
                Some("pr".to_string()),
                None
            ]
        ); // 바꿈, 그대로, 빈 글은 그대로, 지움
        let to = |req| e.edit("demo-api", req).unwrap().handoff;
        assert_eq!(
            [
                to(keys(None, Some(Some("demo-service")))),
                to(keys(None, Some(None)))
            ],
            [Some("demo-service".to_string()), None]
        );
        let text = e.text();
        assert!(
            !text.contains("auto_fix") && !text.contains("handoff = "),
            "{text}"
        );
    }

    #[test]
    fn changing_the_two_keys_keeps_the_past_results() {
        // 나4
        let e = env();
        add_handoff(&e.cfg, "demo-service").unwrap();
        let blog = keyed(&e, "demo-blog", Scope::Personal, None, None).unwrap();
        let api = keyed(&e, "demo-api", Scope::Company, None, None).unwrap();
        for (project, req) in [
            (&blog, keys(Some(Some("pr")), None)),
            (&api, keys(None, Some(Some("demo-service")))),
        ] {
            e.write_rows(project);
            let before = (
                e.report_text(ReportFile::Personal),
                e.report_text(ReportFile::Local),
            );
            e.edit(&project.name, req).unwrap();
            assert_eq!(
                (
                    e.report_text(ReportFile::Personal),
                    e.report_text(ReportFile::Local)
                ),
                before,
                "{}",
                project.name
            );
            assert_eq!(e.row_names(), std::slice::from_ref(&project.name));
        }
        // key만 바꾸면 지난 결과도 복사본도 그대로다
        let e = env();
        let project = self::blog(&e, None, None);
        let copy = copy_at(&e, "demo-blog");
        e.write_rows(&project);
        let reports = || {
            (
                e.report_text(ReportFile::Personal),
                e.report_text(ReportFile::Local),
            )
        };
        let before = reports();
        let edited = e.edit("demo-blog", key_to(Some(Some(BLOG_KEY)))).unwrap();
        assert_eq!(edited.key.as_deref(), Some(BLOG_KEY));
        assert_eq!(reports(), before);
        assert_eq!(e.row_names(), ["demo-blog"]);
        assert!(copy.join("marker").exists());
        assert_eq!(copies_of(&e), ["demo-blog"]);
    }

    #[test]
    fn changing_scope_to_company_clears_auto_fix_and_tells() {
        let e = env();
        keyed(&e, "demo-blog", Scope::Personal, Some("pr"), None).unwrap();
        let edited = e
            .edit_telling("demo-blog", to_scope(Scope::Company))
            .unwrap();
        assert_eq!(
            (
                edited.cleared,
                edited.project.auto_fix,
                edited.project.scope
            ),
            (vec!["auto_fix"], None, Scope::Company)
        );
        assert!(!e.text().contains("auto_fix"), "{}", e.text());
    }

    #[test]
    fn changing_scope_to_personal_clears_handoff_and_tells() {
        let e = env();
        add_handoff(&e.cfg, "demo-service").unwrap();
        keyed(&e, "demo-api", Scope::Company, None, Some("demo-service")).unwrap();
        let edited = e
            .edit_telling("demo-api", to_scope(Scope::Personal))
            .unwrap();
        assert_eq!(
            (edited.cleared, edited.project.handoff),
            (vec!["handoff"], None)
        );
        assert_eq!(
            Config::load(&e.cfg).unwrap().handoffs,
            [HandoffConfig {
                name: "demo-service".to_string()
            }]
        ); // 등록은 그대로
    }

    #[test]
    fn a_scope_change_with_nothing_to_clear_tells_nothing() {
        let e = env();
        keyed(&e, "demo-blog", Scope::Personal, None, None).unwrap();
        keyed(&e, "demo-site", Scope::Personal, Some("pr"), None).unwrap();
        assert!(
            e.edit_telling("demo-blog", to_scope(Scope::Company))
                .unwrap()
                .cleared
                .is_empty()
        );
        let same = e
            .edit_telling("demo-site", to_scope(Scope::Personal))
            .unwrap(); // 같은 구분을 적은 것은 바꾼 것이 아니다
        assert_eq!(
            (same.cleared.len(), same.project.auto_fix.as_deref()),
            (0, Some("pr"))
        );
    }

    // 구분을 바꾸지 않은 고치기는 손으로 적은 다른 구분의 칸을 지우지 않는다. 검사의 글로 거절하고 아무것도 쓰지 않는다.
    #[test]
    fn an_edit_that_keeps_the_scope_clears_nothing() {
        let e = env();
        keyed(&e, "demo-api", Scope::Company, None, None).unwrap();
        let plain = e.text();
        let hand = plain.replace(
            "scope = \"company\"\n",
            "scope = \"company\"\nauto_fix = \"pr\"\n",
        );
        assert_ne!(hand, plain);
        std::fs::write(&e.cfg, &hand).unwrap();
        let want = format!("{COMPANY_TEXT}demo-api (넘길 곳 handoff를 적습니다)");
        for req in [
            EditProject {
                kind: Some(Some(ProjectKind::Service)),
                ..no_change()
            },
            to_scope(Scope::Company),
        ] {
            let err = e.edit_telling("demo-api", req).unwrap_err();
            assert_eq!(format!("{err:#}"), want);
            assert_eq!(e.text(), hand);
        }
    }

    #[test]
    fn the_clearing_comes_before_the_requested_keys_and_the_check() {
        let e = env();
        add_handoff(&e.cfg, "demo-service").unwrap();
        keyed(&e, "demo-blog", Scope::Personal, Some("pr"), None).unwrap();
        let before = e.text();
        let err = e
            .edit_telling(
                "demo-blog",
                EditProject {
                    scope: Some(Scope::Company),
                    ..keys(Some(Some("pr")), None)
                },
            )
            .unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            format!("{COMPANY_TEXT}demo-blog (넘길 곳 handoff를 적습니다)")
        );
        assert_eq!(e.text(), before);
        let edited = e
            .edit_telling(
                "demo-blog",
                EditProject {
                    scope: Some(Scope::Company),
                    ..keys(None, Some(Some("demo-service")))
                },
            )
            .unwrap(); // 한 번에 된다
        assert_eq!(
            (
                edited.cleared,
                edited.project.auto_fix,
                edited.project.handoff.as_deref()
            ),
            (vec!["auto_fix"], None, Some("demo-service"))
        );
    }

    #[test]
    fn cleared_line_joins_the_names() {
        assert_eq!(cleared_line(&[]), None);
        assert_eq!(
            cleared_line(&["auto_fix"]).as_deref(),
            Some("구분을 바꿔 지운 칸: auto_fix")
        );
        assert_eq!(
            cleared_line(&["auto_fix", "handoff"]).as_deref(),
            Some("구분을 바꿔 지운 칸: auto_fix, handoff")
        );
    }

    // ---- 열쇠 파일(key) ----

    const BLOG_SSH: &str = "git@example.com:demo/demo-blog.git";
    const BLOG_KEY: &str = "~/.ssh/demo-blog-read";
    const NOT_FOR: &str = "열쇠 파일은 폴더 없이 등록한 개인 프로젝트에만 적습니다: demo-blog";

    // 폴더 없이 원격 주소로 등록하는 요청입니다.
    fn by_remote(url: &str, name: &str, scope: Scope, key: Option<&str>) -> AddProject {
        AddProject {
            path: None,
            remote: Some(url.into()),
            name: Some(name.into()),
            key: key.map(Into::into),
            ..folder("", scope)
        }
    }

    fn key_to(key: Option<Option<&str>>) -> EditProject {
        EditProject {
            key: key.map(|v| v.map(Into::into)),
            ..no_change()
        }
    }

    fn at_folder(path: &str) -> EditProject {
        EditProject {
            path: Some(path.into()),
            ..no_change()
        }
    }

    // 개인 계정 demo, 폴더 없이 등록한 개인 프로젝트 demo-blog, 폴더를 적는 시험이 쓸 저장소 ~/code/demo-blog(origin은 같은 주소).
    fn blog(e: &Env, auto_fix: Option<&str>, key: Option<&str>) -> ProjectConfig {
        e.logins(&["demo"]);
        e.repo("code/demo-blog", &[("origin", BLOG_SSH)]);
        e.add(AddProject {
            auto_fix: auto_fix.map(Into::into),
            ..by_remote(BLOG_SSH, "demo-blog", Scope::Personal, key)
        })
        .unwrap()
    }

    #[test]
    fn add_with_a_key_stores_it_on_a_folderless_personal_project() {
        let e = env();
        let added = blog(&e, None, Some(BLOG_KEY));
        assert_eq!(added.key.as_deref(), Some(BLOG_KEY)); // ~/를 풀지 않는다
        assert_eq!(Config::load(&e.cfg).unwrap().projects, vec![added]);
        assert!(
            e.text().contains("key = \"~/.ssh/demo-blog-read\"")
                && !e.text().contains(e.home.to_str().unwrap()),
            "{}",
            e.text()
        );
    }

    #[test]
    fn add_with_a_key_on_https_company_or_a_folder_is_refused_and_nothing_is_saved() {
        let e = env();
        e.logins(&["demo"]);
        e.repo("code/demo-blog", &[("origin", BLOG_SSH)]);
        let before = e.text();
        let refused = |req: AddProject| format!("{:#}", e.add(req).unwrap_err());
        assert_eq!(
            refused(by_remote(
                "https://example.com/demo/demo-site.git",
                "demo-site",
                Scope::Personal,
                Some(BLOG_KEY)
            )),
            "https 주소에는 열쇠 파일을 적지 않습니다: demo-site"
        );
        assert_eq!(
            refused(by_remote(
                "git@example.com:demo-corp/demo-api.git",
                "demo-api",
                Scope::Company,
                Some(BLOG_KEY)
            )),
            "열쇠 파일은 폴더 없이 등록한 개인 프로젝트에만 적습니다: demo-api"
        );
        assert_eq!(
            refused(AddProject {
                key: Some(BLOG_KEY.into()),
                ..folder("~/code/demo-blog", Scope::Personal)
            }),
            NOT_FOR
        );
        assert_eq!(
            refused(by_remote(
                BLOG_SSH,
                "demo-blog",
                Scope::Personal,
                Some("~/.ssh/id_ed25519")
            )),
            "기본 이름의 열쇠 파일은 적을 수 없습니다: demo-blog (이 프로젝트만 읽는 열쇠를 따로 만듭니다)"
        );
        assert_eq!(e.text(), before);
    }

    #[test]
    fn edit_sets_and_clears_the_key() {
        let e = env();
        blog(&e, None, None);
        let got = |req| e.edit("demo-blog", req).unwrap().key;
        assert_eq!(
            [
                got(key_to(Some(Some(BLOG_KEY)))),
                got(key_to(None)),
                got(key_to(Some(Some("~/.ssh/demo-blog-2")))),
                got(key_to(Some(None)))
            ],
            [
                Some(BLOG_KEY.to_string()),
                Some(BLOG_KEY.to_string()),
                Some("~/.ssh/demo-blog-2".to_string()),
                None
            ]
        ); // 적음, 그대로, 바꿈, 지움
        assert!(!e.text().contains("key ="), "{}", e.text());
    }

    #[test]
    fn a_scope_change_to_company_clears_the_key_in_the_scope_line() {
        let e = env();
        blog(&e, Some("pr"), Some(BLOG_KEY));
        let edited = e
            .edit_telling("demo-blog", to_scope(Scope::Company))
            .unwrap();
        assert_eq!(
            (
                edited.cleared.clone(),
                edited.folder_cleared.len(),
                edited.project.key.clone()
            ),
            (vec!["auto_fix", "key"], 0, None)
        );
        assert_eq!(
            cleared_line(&edited.cleared).as_deref(),
            Some("구분을 바꿔 지운 칸: auto_fix, key")
        );
        e.edit("demo-blog", to_scope(Scope::Personal)).unwrap();
        e.edit("demo-blog", key_to(Some(Some(BLOG_KEY)))).unwrap();
        assert_eq!(
            e.edit_telling("demo-blog", to_scope(Scope::Company))
                .unwrap()
                .cleared,
            ["key"]
        ); // 있던 칸만
    }

    #[test]
    fn writing_a_folder_clears_the_key_and_says_the_folder_line() {
        let e = env();
        blog(&e, None, Some(BLOG_KEY));
        let edited = e
            .edit_telling("demo-blog", at_folder("~/code/demo-blog"))
            .unwrap();
        assert_eq!(
            (
                edited.folder_cleared.clone(),
                edited.cleared.len(),
                edited.project.key.clone(),
                edited.project.path.as_deref()
            ),
            (vec!["key"], 0, None, Some("~/code/demo-blog"))
        );
        assert_eq!(saved_lines(&edited), ["폴더를 적어 지운 칸: key"]);
        assert!(!e.text().contains("key ="), "{}", e.text());
    }

    #[test]
    fn a_scope_change_with_a_folder_says_the_scope_line_only() {
        // 결정 5
        let e = env();
        blog(&e, None, Some(BLOG_KEY));
        let edited = e
            .edit_telling(
                "demo-blog",
                EditProject {
                    scope: Some(Scope::Company),
                    ..at_folder("~/code/demo-blog")
                },
            )
            .unwrap();
        assert_eq!(
            (edited.cleared.clone(), edited.folder_cleared.len()),
            (vec!["key"], 0)
        );
        assert_eq!(saved_lines(&edited), ["구분을 바꿔 지운 칸: key"]);
    }

    #[test]
    fn a_key_given_with_a_folder_is_refused_by_the_check() {
        // 결정 6
        let e = env();
        blog(&e, None, None);
        let copy = copy_at(&e, "demo-blog");
        let before = e.text();
        let err = e
            .edit(
                "demo-blog",
                EditProject {
                    key: Some(Some(BLOG_KEY.into())),
                    ..at_folder("~/code/demo-blog")
                },
            )
            .unwrap_err();
        assert_eq!(
            (format!("{err:#}"), e.text()),
            (NOT_FOR.to_string(), before)
        );
        assert!(copy.join("marker").exists()); // 거절한 고치기는 복사본도 그 줄도 건드리지 않는다
        assert_eq!(copies_of(&e), ["demo-blog"]);
        e.edit("demo-blog", at_folder("~/code/demo-blog")).unwrap();
        let before = e.text(); // 폴더가 적힌 프로젝트에 key만
        assert_eq!(
            format!(
                "{:#}",
                e.edit("demo-blog", key_to(Some(Some(BLOG_KEY))))
                    .unwrap_err()
            ),
            NOT_FOR
        );
        assert_eq!(e.text(), before);
    }

    #[test]
    fn folder_cleared_line_is_the_designed_text() {
        assert_eq!(folder_cleared_line(&[]), None);
        assert_eq!(
            folder_cleared_line(&["key"]).as_deref(),
            Some("폴더를 적어 지운 칸: key")
        );
    }

    #[test]
    fn saved_lines_come_in_the_fixed_order() {
        let project: ProjectConfig =
            toml::from_str("name = \"demo-blog\"\nscope = \"personal\"\n").unwrap();
        let edited = |cleared, folder_cleared| EditedProject {
            project: project.clone(),
            cleared,
            folder_cleared,
            copy: None,
        };
        assert_eq!(
            saved_lines(&edited(vec!["auto_fix", "key"], vec!["key"])),
            [
                "구분을 바꿔 지운 칸: auto_fix, key",
                "폴더를 적어 지운 칸: key"
            ]
        );
        assert_eq!(
            saved_lines(&edited(vec![], vec!["key"])),
            ["폴더를 적어 지운 칸: key"]
        );
        assert!(saved_lines(&edited(vec![], vec![])).is_empty());
    }

    // ---- 복사본 지우기 ----

    use crate::copy::sync::tests::{copy_names, put_copy};

    const SYNC_AGAIN: &str =
        "복사본을 지웠습니다. system-ops project sync demo-site 으로 다시 받습니다";
    const KEPT: &str = "복사본은 지우지 않았습니다 (상태 파일이 다른 설정의 것이거나 읽지 못함)";
    const ODD: &str = "demo-blog: 복사본 폴더를 지우지 않았습니다 (알 수 없는 꼴)";

    fn rename_to(name: &str) -> EditProject {
        EditProject {
            name: Some(name.into()),
            ..no_change()
        }
    }

    fn copy_at(e: &Env, name: &str) -> std::path::PathBuf {
        put_copy(&e.data, &e.cfg, name)
    }

    fn copies_of(e: &Env) -> Vec<String> {
        copy_names(&e.data, &e.cfg)
    }

    #[test]
    fn removing_a_copy_project_removes_its_copy_and_line() {
        let e = env();
        blog(&e, None, None);
        let copy = copy_at(&e, "demo-blog");
        copy_at(&e, "demo-site"); // 다른 이름의 줄과 폴더도 있다
        assert_eq!(
            e.remove("demo-blog").unwrap().as_deref(),
            Some("복사본을 지웠습니다")
        );
        assert!(!copy.exists());
        assert_eq!(copies_of(&e), ["demo-site"]); // 그 프로젝트의 폴더와 줄만
        assert_eq!(
            drop_copy(&e.data, &e.cfg, "demo-site", true).unwrap(),
            CopyEnd::Removed
        );
        assert!(
            copies_of(&e).is_empty()
                && std::fs::read_dir(e.data.join("copies")).unwrap().count() == 0
        );
    }

    #[test]
    fn renaming_or_rebasing_removes_the_copy_and_tells_to_sync_again() {
        let e = env();
        blog(&e, None, None);
        let copy = copy_at(&e, "demo-blog");
        assert_eq!(
            e.edit_telling("demo-blog", rename_to("demo-site"))
                .unwrap()
                .copy
                .as_deref(),
            Some(SYNC_AGAIN)
        ); // 새 이름으로 알린다
        assert!(!copy.exists() && copies_of(&e).is_empty());
        let copy = copy_at(&e, "demo-site");
        let edited = e
            .edit_telling(
                "demo-site",
                EditProject {
                    base: Some(Some("release".into())),
                    ..no_change()
                },
            )
            .unwrap();
        assert_eq!(saved_lines(&edited), [SYNC_AGAIN]);
        assert!(!copy.exists());
    }

    #[test]
    fn a_scope_change_or_a_written_folder_removes_the_copy() {
        let e = env();
        blog(&e, None, None);
        let copy = copy_at(&e, "demo-blog");
        assert_eq!(
            e.edit_telling("demo-blog", to_scope(Scope::Company))
                .unwrap()
                .copy
                .as_deref(),
            Some("복사본을 지웠습니다")
        ); // 다시 받으라는 말이 없다
        assert!(!copy.exists());
        assert_eq!(
            e.edit_telling("demo-blog", to_scope(Scope::Personal))
                .unwrap()
                .copy,
            None
        ); // 줄이 없으면 알릴 것도 없다
        let copy = copy_at(&e, "demo-blog");
        assert_eq!(
            e.edit_telling("demo-blog", at_folder("~/code/demo-blog"))
                .unwrap()
                .copy
                .as_deref(),
            Some("복사본을 지웠습니다")
        );
        assert!(!copy.exists() && copies_of(&e).is_empty());
    }

    #[test]
    fn a_project_without_a_line_leaves_the_folder() {
        let e = env();
        blog(&e, None, None);
        assert_eq!(
            drop_copy(&e.data, &e.cfg, "demo-blog", true).unwrap(),
            CopyEnd::Untouched
        ); // 상태 파일이 없다
        assert!(!e.data.join("copy-status.json").exists());
        copy_at(&e, "demo-site");
        let copy =
            crate::copy::place::copy_dir(&e.data, &crate::copy::place::folder_name("demo-blog"));
        std::fs::create_dir(&copy).unwrap(); // 줄 없이 폴더만 있다
        assert_eq!(
            drop_copy(&e.data, &e.cfg, "demo-blog", true).unwrap(),
            CopyEnd::Untouched
        );
        assert_eq!(e.remove("demo-blog").unwrap(), None);
        assert!(copy.exists());
        assert_eq!(copies_of(&e), ["demo-site"]);
    }

    #[test]
    fn a_trash_that_is_not_a_folder_stops_before_anything_is_deleted() {
        let e = env();
        let project = blog(&e, None, None);
        let copy = copy_at(&e, "demo-blog");
        // 지난 결과를 지우는 일이 두 보고서를 모두 고치게, 그 프로젝트의 줄을 두 보고서에 둡니다.
        e.write_rows(&project);
        let mut report = read_report(&e.data, ReportFile::Personal).unwrap().unwrap();
        report.file = ReportFile::Local;
        write_report(&e.data, &report).unwrap();
        assert_eq!(e.row_names(), ["demo-blog", "demo-blog"]);
        let trash = e.data.join("copies-trash");
        std::fs::write(&trash, "demo").unwrap(); // 옮겨 둘 자리에 파일이 있다
        let state = || {
            (
                e.text(),
                std::fs::read_to_string(e.data.join("copy-status.json")).unwrap(),
                std::fs::read_to_string(copy.join("marker")).unwrap(),
                e.report_text(ReportFile::Personal),
                e.report_text(ReportFile::Local),
                std::fs::read_to_string(&trash).unwrap(),
            )
        };
        let before = state();
        let text = format!(
            "지울 것을 옮겨 둘 자리가 폴더가 아닙니다: {}",
            trash.display()
        );
        assert_eq!(format!("{:#}", e.remove("demo-blog").unwrap_err()), text);
        assert_eq!(state(), before, "지우기");
        assert_eq!(
            format!(
                "{:#}",
                e.edit("demo-blog", rename_to("demo-site")).unwrap_err()
            ),
            text
        );
        assert_eq!(state(), before, "이름 바꾸기");
    }

    #[test]
    fn a_line_without_a_folder_is_dropped_without_a_word() {
        let e = env();
        blog(&e, None, None);
        std::fs::remove_dir_all(copy_at(&e, "demo-blog")).unwrap(); // 줄만 있다
        let edited = e.edit_telling("demo-blog", rename_to("demo-site")).unwrap();
        assert!(saved_lines(&edited).is_empty(), "{edited:?}");
        assert!(copies_of(&e).is_empty());
        assert_eq!(Config::load(&e.cfg).unwrap().projects, [edited.project]);
        std::fs::remove_dir_all(copy_at(&e, "demo-site")).unwrap();
        assert_eq!(e.remove("demo-site").unwrap(), None);
        assert!(copies_of(&e).is_empty());
        assert!(Config::load(&e.cfg).unwrap().projects.is_empty());
    }

    #[test]
    fn a_foreign_or_broken_status_is_left_and_said() {
        for text in [
            "not json",
            "{\"schema\":1,\"config\":\"/opt/demo-home/other/config.toml\",\"projects\":[]}",
        ] {
            let e = env();
            blog(&e, None, None);
            let copy = copy_at(&e, "demo-blog");
            std::fs::write(e.data.join("copy-status.json"), text).unwrap();
            // 복사본을 두지 않는 회사 프로젝트를 고치고 지울 때는 복사본의 줄이 없다
            e.add(by_remote(
                "git@example.com:demo-corp/demo-api.git",
                "demo-api",
                Scope::Company,
                None,
            ))
            .unwrap();
            let edited = e
                .edit_telling("demo-api", rename_to("demo-service"))
                .unwrap();
            assert!(saved_lines(&edited).is_empty(), "{text}: {edited:?}");
            assert_eq!(e.remove("demo-service").unwrap(), None, "{text}");
            assert!(
                copy.join("marker").exists()
                    && std::fs::read_dir(e.data.join("copies")).unwrap().count() == 1,
                "{text}"
            );
            assert_eq!(
                std::fs::read_to_string(e.data.join("copy-status.json")).unwrap(),
                text
            );
            assert_eq!(
                drop_copy(&e.data, &e.cfg, "demo-blog", false).unwrap(),
                CopyEnd::Untouched,
                "{text}"
            ); // 복사본을 두는 프로젝트가 아니었으면 줄이 없다
            assert_eq!(
                drop_copy(&e.data, &e.cfg, "demo-blog", true).unwrap(),
                CopyEnd::Kept,
                "{text}"
            );
            assert_eq!(
                e.edit_telling("demo-blog", rename_to("demo-site"))
                    .unwrap()
                    .copy
                    .as_deref(),
                Some(KEPT),
                "{text}"
            );
            assert_eq!(
                e.remove("demo-site").unwrap().as_deref(),
                Some(KEPT),
                "{text}"
            );
            assert!(copy.join("marker").exists());
            assert_eq!(
                std::fs::read_to_string(e.data.join("copy-status.json")).unwrap(),
                text
            ); // 복사본도 상태 파일도 그대로다
        }
    }

    #[test]
    fn other_edits_keep_the_copy() {
        let e = env();
        blog(&e, None, None);
        let copy = copy_at(&e, "demo-blog");
        for req in [
            key_to(Some(Some(BLOG_KEY))),
            EditProject {
                kind: Some(Some(ProjectKind::Service)),
                ..no_change()
            },
            EditProject {
                deployed: Some(Some("container".into())),
                ..no_change()
            },
            EditProject {
                auto_fix: Some(Some("pr".into())),
                ..no_change()
            },
            no_change(),
        ] {
            let edited = e.edit_telling("demo-blog", req).unwrap();
            assert!(
                edited.copy.is_none() && saved_lines(&edited).is_empty(),
                "{edited:?}"
            );
        }
        assert!(copy.join("marker").exists());
        assert_eq!(copies_of(&e), ["demo-blog"]);
    }

    #[test]
    fn the_copy_line_comes_before_the_cleared_lines() {
        let e = env();
        blog(&e, Some("pr"), Some(BLOG_KEY));
        copy_at(&e, "demo-blog");
        let edited = e
            .edit_telling("demo-blog", to_scope(Scope::Company))
            .unwrap();
        assert_eq!(
            saved_lines(&edited),
            ["복사본을 지웠습니다", "구분을 바꿔 지운 칸: auto_fix, key"]
        );
        let all = EditedProject {
            copy: Some(KEPT.into()),
            cleared: vec!["key"],
            folder_cleared: vec!["key"],
            ..edited.clone()
        }; // 셋이 다 있을 때의 차례
        assert_eq!(
            saved_lines(&all),
            [KEPT, "구분을 바꿔 지운 칸: key", "폴더를 적어 지운 칸: key"]
        );
        let line = |end, still_copy| copy_line(end, "demo-blog", "demo-site", still_copy);
        assert_eq!(
            [
                line(CopyEnd::Removed, true),
                line(CopyEnd::Removed, false),
                line(CopyEnd::Kept, true),
                line(CopyEnd::Odd, true),
                line(CopyEnd::Untouched, true)
            ],
            [
                Some(SYNC_AGAIN.to_string()),
                Some("복사본을 지웠습니다".to_string()),
                Some(KEPT.to_string()),
                Some(ODD.to_string()),
                None
            ]
        );
    }

    #[test]
    fn an_odd_folder_is_left_and_said_and_the_line_is_dropped() {
        let e = env();
        blog(&e, None, None);
        let (copy, outside) = (copy_at(&e, "demo-blog"), e.home.join("outside"));
        std::fs::rename(&copy, &outside).unwrap();
        std::os::unix::fs::symlink(&outside, &copy).unwrap(); // 폴더 자리에 바깥을 가리키는 링크
        assert_eq!(e.remove("demo-blog").unwrap().as_deref(), Some(ODD));
        assert!(copy.is_symlink() && outside.join("marker").exists() && copies_of(&e).is_empty()); // 링크도 링크 너머도 그대로이고 줄은 지워졌다
    }

    #[test]
    fn add_handoff_saves_in_order_and_trims() {
        let e = env();
        add_handoff(&e.cfg, " demo-b ").unwrap();
        add_handoff(&e.cfg, "demo-a").unwrap();
        let names: Vec<String> = Config::load(&e.cfg)
            .unwrap()
            .handoffs
            .into_iter()
            .map(|h| h.name)
            .collect();
        assert_eq!(names, ["demo-b", "demo-a"]);
    }

    #[test]
    fn add_handoff_refuses_empty_taken_and_bad_names() {
        let e = env();
        add_handoff(&e.cfg, "demo-a").unwrap();
        let before = e.text();
        let refused = |name: &str| format!("{:#}", add_handoff(&e.cfg, name).unwrap_err());
        assert_eq!(refused("  "), "넘길 곳 이름 \"\": 이름을 입력하세요");
        assert_eq!(refused(" demo-a "), "넘길 곳 이름이 중복됩니다: demo-a");
        assert_eq!(
            refused("a/b"),
            "넘길 곳 이름 \"a/b\": 이름에는 `/`와 `:`를 쓸 수 없습니다"
        );
        assert_eq!(e.text(), before);
    }

    // 손으로 적은 설정의 회사 프로젝트 둘이 등록하지 않은 서로 다른 넘길 곳을 적었어도, 오류 글이 알려 주는 명령으로 하나씩 고칠 수 있다.
    #[test]
    fn add_handoff_repairs_two_unregistered_names_one_by_one() {
        let e = env();
        std::fs::create_dir_all(e.cfg.parent().unwrap()).unwrap();
        std::fs::write(&e.cfg, "[[projects]]\nname = \"demo-api\"\nscope = \"company\"\nhandoff = \"demo-a\"\n\n[[projects]]\nname = \"demo-web\"\nscope = \"company\"\nhandoff = \"demo-b\"\n").unwrap();
        let names = || -> Vec<String> {
            Config::load(&e.cfg)
                .unwrap()
                .handoffs
                .into_iter()
                .map(|h| h.name)
                .collect()
        };
        add_handoff(&e.cfg, "demo-a").unwrap();
        assert_eq!(names(), ["demo-a"]);
        assert_eq!(
            Config::load(&e.cfg)
                .unwrap()
                .validate()
                .unwrap_err()
                .to_string(),
            "넘길 곳이 등록돼 있지 않습니다: demo-b (system-ops handoff add demo-b)"
        );
        add_handoff(&e.cfg, "demo-b").unwrap();
        assert_eq!(names(), ["demo-a", "demo-b"]);
        Config::load(&e.cfg).unwrap().validate().unwrap();
    }

    // 등록하지 않은 다른 넘길 곳 말고의 오류는 그대로 거절하고 아무것도 저장하지 않는다.
    #[test]
    fn add_handoff_still_refuses_other_errors_of_a_hand_written_config() {
        let e = env();
        std::fs::create_dir_all(e.cfg.parent().unwrap()).unwrap();
        let refused = |text: &str, name: &str| {
            std::fs::write(&e.cfg, text).unwrap();
            let err = format!("{:#}", add_handoff(&e.cfg, name).unwrap_err());
            assert_eq!(e.text(), text, "{name}");
            err
        };
        assert_eq!(
            refused(
                "[[projects]]\nname = \"demo-api\"\nscope = \"company\"\nauto_fix = \"pr\"\nhandoff = \"demo-a\"\n",
                "demo-a"
            ),
            format!("{COMPANY_TEXT}demo-api (넘길 곳 handoff를 적습니다)")
        );
        assert_eq!(
            refused(
                "[[projects]]\nname = \"demo-api\"\nscope = \"company\"\nhandoff = \"demo-b\"\n\n[[handoffs]]\nname = \"demo-a\"\n",
                "demo-a"
            ),
            "넘길 곳 이름이 중복됩니다: demo-a"
        );
    }

    #[test]
    fn remove_handoff_is_refused_while_projects_use_it() {
        // 구분과 상관없이 세고, 검사하지 않는다(개인 프로젝트의 손으로 적은 handoff).
        let e = env();
        std::fs::create_dir_all(e.cfg.parent().unwrap()).unwrap();
        std::fs::write(&e.cfg, "[[projects]]\nname = \"demo-api\"\nscope = \"company\"\nhandoff = \"demo-service\"\n\n[[projects]]\nname = \"demo-lib\"\nscope = \"company\"\n\n[[projects]]\nname = \"demo-blog\"\nscope = \"personal\"\nhandoff = \"demo-service\"\n\n[[handoffs]]\nname = \"demo-service\"\n").unwrap();
        let before = e.text();
        assert_eq!(
            format!("{:#}", remove_handoff(&e.cfg, "demo-service").unwrap_err()),
            "이 넘길 곳을 쓰는 프로젝트가 있습니다: demo-api, demo-blog"
        );
        assert_eq!(e.text(), before);
    }

    #[test]
    fn remove_handoff_of_an_unknown_name_says_so() {
        let e = env();
        add_handoff(&e.cfg, "demo-service").unwrap();
        let before = e.text();
        assert_eq!(
            format!("{:#}", remove_handoff(&e.cfg, "demo-none").unwrap_err()),
            "넘길 곳을 찾을 수 없습니다: demo-none"
        );
        assert_eq!(e.text(), before);
        remove_handoff(&e.cfg, " demo-service ").unwrap();
        assert!(Config::load(&e.cfg).unwrap().handoffs.is_empty());
    }

    // 손으로 적은 앞뒤 공백 붙은 이름은 적힌 그대로 부르면 그 이름이 빠지고, 그런 이름이 없으면 공백을 뗀 이름이 빠진다.
    #[test]
    fn remove_handoff_takes_a_name_with_spaces_as_written_first() {
        let e = env();
        std::fs::create_dir_all(e.cfg.parent().unwrap()).unwrap();
        let both =
            "[[handoffs]]\nname = \"demo-service\"\n\n[[handoffs]]\nname = \" demo-service \"\n";
        std::fs::write(&e.cfg, format!("[[projects]]\nname = \"demo-api\"\nscope = \"company\"\nhandoff = \" demo-service \"\n\n{both}")).unwrap();
        let before = e.text();
        assert_eq!(
            format!(
                "{:#}",
                remove_handoff(&e.cfg, " demo-service ").unwrap_err()
            ),
            "이 넘길 곳을 쓰는 프로젝트가 있습니다: demo-api"
        );
        assert_eq!(e.text(), before);

        std::fs::write(&e.cfg, both).unwrap();
        let names = || -> Vec<String> {
            Config::load(&e.cfg)
                .unwrap()
                .handoffs
                .into_iter()
                .map(|h| h.name)
                .collect()
        };
        assert_eq!(names(), ["demo-service", " demo-service "]);
        Config::load(&e.cfg).unwrap().validate().unwrap();
        remove_handoff(&e.cfg, " demo-service ").unwrap();
        assert_eq!(names(), ["demo-service"]);
        remove_handoff(&e.cfg, " demo-service ").unwrap();
        assert!(names().is_empty());
        assert_eq!(
            format!(
                "{:#}",
                remove_handoff(&e.cfg, " demo-service ").unwrap_err()
            ),
            "넘길 곳을 찾을 수 없습니다: demo-service"
        );
    }

    // 폴더를 적었는데 빈 글이거나 공백뿐이면 지금 폴더(cwd, 화면 API에서는 홈)로 읽지 않고 거절합니다. 등록도 고치기도 같습니다.
    // 설정을 읽기 전에 거절하므로 아무것도 저장하지 않고, 읽을 수 없는 설정이어도 같은 까닭입니다.
    // 폴더를 적지 않은 요청(None)의 뜻은 그대로입니다. (등록은 원격만으로, 고치기는 폴더를 그대로 둠)
    #[test]
    fn a_blank_project_folder_is_refused() {
        let e = env();
        e.repo(
            "code/blog",
            &[("origin", "https://example.com/acme/blog.git")],
        );
        e.add(folder("~/code/blog", Scope::Company)).unwrap();
        let before = e.text();
        let moved = |blank: &str| EditProject {
            path: Some(blank.to_string()),
            ..no_change()
        };
        for blank in ["", "  "] {
            let err = e.add(folder(blank, Scope::Company)).unwrap_err();
            assert_eq!(format!("{err:#}"), "폴더를 입력하세요", "add {blank:?}");
            let err = e.edit("blog", moved(blank)).unwrap_err();
            assert_eq!(format!("{err:#}"), "폴더를 입력하세요", "edit {blank:?}");
        }
        assert_eq!(e.text(), before);

        // 폴더를 적지 않으면 지금처럼 폴더를 그대로 두고 다른 칸만 고칩니다.
        let kept = EditProject {
            kind: Some(Some(ProjectKind::Service)),
            ..no_change()
        };
        let edited = e.edit("blog", kept).unwrap();
        assert_eq!(edited.path.as_deref(), Some("~/code/blog"));

        // 설정을 읽기 전에 거절합니다.
        std::fs::write(&e.cfg, "[[projects").unwrap();
        let err = e.add(folder(" ", Scope::Company)).unwrap_err();
        assert_eq!(format!("{err:#}"), "폴더를 입력하세요");
        let err = e.edit("blog", moved(" ")).unwrap_err();
        assert_eq!(format!("{err:#}"), "폴더를 입력하세요");
        assert_eq!(e.text(), "[[projects");
    }

    #[test]
    fn several_remotes_without_origin_need_a_name() {
        let e = env();
        e.repo(
            "code/two",
            &[
                ("up", "https://example.com/acme/up.git"),
                ("down", "https://example.com/acme/down.git"),
            ],
        );
        let err = e.add(folder("~/code/two", Scope::Company)).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "원격이 여럿이고 origin이 없습니다. 쓸 원격을 고르세요: down, up"
        );
        let mut wrong = folder("~/code/two", Scope::Company);
        wrong.remote_name = Some("nope".to_string());
        assert_eq!(
            format!("{:#}", e.add(wrong).unwrap_err()),
            "폴더에 그 이름의 원격이 없습니다: nope (있는 원격: down, up)"
        );
        assert!(!e.cfg.exists());
        let mut named = folder("~/code/two", Scope::Company);
        named.remote_name = Some("up".to_string());
        let added = e.add(named).unwrap();
        assert_eq!(
            added.remote.as_deref(),
            Some("https://example.com/acme/up.git")
        );
        // 다시 읽을 때는 등록한 원격과 같은 저장소를 고릅니다.
        let reread = e
            .edit(
                "two",
                EditProject {
                    reread: true,
                    ..no_change()
                },
            )
            .unwrap();
        assert_eq!(reread.remote, added.remote);
    }

    // origin이 있는 폴더는 origin을 씁니다. 다른 원격을 이름으로 고르면 저장하지 않고 거절합니다.
    #[test]
    fn a_folder_with_origin_always_uses_origin() {
        let e = env();
        e.repo(
            "code/forked",
            &[
                ("origin", "https://example.com/acme/forked.git"),
                ("up", "https://example.com/acme/upstream.git"),
            ],
        );
        let mut named = folder("~/code/forked", Scope::Company);
        named.remote_name = Some("up".to_string());
        assert_eq!(
            format!("{:#}", e.add(named).unwrap_err()),
            "이 폴더에는 origin이 있어 다른 원격을 고를 수 없습니다"
        );
        assert!(!e.cfg.exists());
        // origin을 이름으로 골라도 되고, 이름 없이 등록해도 origin의 주소가 들어갑니다.
        let mut origin = folder("~/code/forked", Scope::Company);
        origin.remote_name = Some("origin".to_string());
        origin.name = Some("forked-origin".to_string());
        let added = e.add(origin).unwrap();
        assert_eq!(
            added.remote.as_deref(),
            Some("https://example.com/acme/forked.git")
        );
        remove_project(&e.cfg, &e.data, "forked-origin").unwrap();
        let added = e.add(folder("~/code/forked", Scope::Company)).unwrap();
        assert_eq!(
            added.remote.as_deref(),
            Some("https://example.com/acme/forked.git")
        );
        // 다시 읽어도 origin 그대로입니다.
        let reread = e
            .edit(
                "forked",
                EditProject {
                    reread: true,
                    ..no_change()
                },
            )
            .unwrap();
        assert_eq!(reread.remote, added.remote);
    }

    #[test]
    fn a_remote_only_project_needs_a_name_and_hides_credentials() {
        let e = env();
        let req = AddProject {
            path: None,
            remote: Some("https://demo:secret-token@example.com/acme/svc.git".to_string()),
            remote_name: None,
            name: None,
            scope: Scope::Company,
            kind: None,
            deployed: None,
            base: None,
            auto_fix: None,
            handoff: None,
            key: None,
        };
        assert_eq!(
            format!("{:#}", e.add(req).unwrap_err()),
            "이름을 입력하세요"
        );
        let req = AddProject {
            path: None,
            remote: Some("https://demo:secret-token@example.com/acme/svc.git".to_string()),
            remote_name: None,
            name: Some("svc".to_string()),
            scope: Scope::Company,
            kind: None,
            deployed: None,
            base: None,
            auto_fix: None,
            handoff: None,
            key: None,
        };
        let added = e.add(req).unwrap();
        assert_eq!(added.path, None);
        assert!(!e.text().contains("secret-token"), "{}", e.text());
        assert!(added.remote.unwrap().contains("example.com/acme/svc.git"));
        // 폴더가 없으니 다시 읽을 수 없습니다.
        let err = e
            .edit(
                "svc",
                EditProject {
                    reread: true,
                    ..no_change()
                },
            )
            .unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "폴더 없이 등록한 프로젝트라 폴더에서 원격을 다시 읽을 수 없습니다"
        );
    }

    #[test]
    fn edit_changes_fields_rereads_the_folder_and_checks_like_add() {
        let e = env();
        e.logins(&["demo"]);
        let blog = e.repo("code/blog", &[("origin", "git@example.com:demo/blog.git")]);
        e.repo("code/acme", &[("origin", "git@example.com:acme/x.git")]);
        e.add(folder("~/code/blog", Scope::Personal)).unwrap();
        e.add(folder("~/code/demo", Scope::Company)).unwrap();

        let edited = e
            .edit(
                "blog",
                EditProject {
                    name: Some("데모 블로그".to_string()),
                    kind: Some(Some(ProjectKind::Service)),
                    ..no_change()
                },
            )
            .unwrap();
        assert_eq!(edited.name, "데모 블로그");
        assert_eq!(edited.kind, Some(ProjectKind::Service));
        // 종류를 지웁니다.
        let cleared = e
            .edit(
                "데모 블로그",
                EditProject {
                    kind: Some(None),
                    ..no_change()
                },
            )
            .unwrap();
        assert_eq!(cleared.kind, None);

        // 원격이 바뀐 폴더를 다시 읽으면 새 주소가 들어갑니다.
        git_cmd(
            &blog,
            &[
                "remote",
                "set-url",
                "origin",
                "git@example.com:demo/blog2.git",
            ],
        );
        let reread = e
            .edit(
                "데모 블로그",
                EditProject {
                    reread: true,
                    ..no_change()
                },
            )
            .unwrap();
        assert_eq!(
            reread.remote.as_deref(),
            Some("git@example.com:demo/blog2.git")
        );

        let before = e.text();
        // 다른 사람의 저장소로 폴더를 바꾸면 개인 구분과 맞지 않아 거절합니다.
        let err = e
            .edit(
                "데모 블로그",
                EditProject {
                    path: Some("~/code/acme".to_string()),
                    ..no_change()
                },
            )
            .unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "원격 주소의 주인(acme)이 개인 계정 목록에 없습니다"
        );
        // 다른 프로젝트의 이름은 쓸 수 없습니다.
        let err = e
            .edit(
                "데모 블로그",
                EditProject {
                    name: Some("demo".to_string()),
                    ..no_change()
                },
            )
            .unwrap_err();
        assert_eq!(format!("{err:#}"), "같은 이름의 프로젝트가 이미 있습니다");
        let err = e.edit("nope", no_change()).unwrap_err();
        assert_eq!(format!("{err:#}"), "프로젝트를 찾을 수 없습니다: nope");
        assert!(
            matches!(err.downcast_ref::<ManageError>(), Some(ManageError::ProjectNotFound(n)) if n == "nope")
        );
        assert_eq!(e.text(), before);
    }

    // 설정에 적힌 그 프로젝트의 폴더를 손으로 적은 꼴로 바꿉니다. (명령을 거치지 않고 설정의 path만 고쳐 씁니다)
    // 명령이 저장하는 꼴이 아닌 값을 두려는 것이라, 파일에 적은 그대로 들어갔는지도 봅니다.
    fn hand_path(e: &Env, name: &str, hand: &str) {
        let mut cfg = Config::load(&e.cfg).unwrap();
        let project = cfg.projects.iter_mut().find(|p| p.name == name).unwrap();
        project.path = Some(hand.to_string());
        cfg.save(&e.cfg).unwrap();
        let line = format!("path = \"{hand}\"\n");
        assert_eq!(e.text().matches(&line).count(), 1, "{}", e.text());
    }

    // 손으로 적은 폴더도 다시 읽을 때 점검이 여는 폴더(paths::stored_folder_path)를 엽니다.
    // `~//…`는 홈 아래입니다(`/…`가 아닙니다). 적어 둔 글은 고쳐 쓰지 않습니다.
    #[test]
    fn rereading_opens_a_hand_written_folder_the_way_the_check_does() {
        let hand = "~//code/demo-notes/web";
        let e = env();
        let repo = e.repo(
            "code/demo-notes",
            &[("origin", "git@example.com:demo/demo-notes.git")],
        );
        std::fs::create_dir_all(repo.join("web")).unwrap();
        commit_file(&repo, "web/a.txt", "1");
        let added = e
            .add(folder("~/code/demo-notes/web", Scope::Company))
            .unwrap();
        assert_eq!(added.name, "web");
        hand_path(&e, "web", hand);

        // 원격이 바뀐 그 저장소를 다시 읽으면 그 저장소의 새 주소와 하위 폴더가 들어갑니다.
        git_cmd(
            &repo,
            &[
                "remote",
                "set-url",
                "origin",
                "git@example.com:demo/demo-notes2.git",
            ],
        );
        let reread = e
            .edit(
                "web",
                EditProject {
                    reread: true,
                    ..no_change()
                },
            )
            .unwrap();
        assert_eq!(
            reread.remote.as_deref(),
            Some("git@example.com:demo/demo-notes2.git")
        );
        assert_eq!(reread.subdir.as_deref(), Some("web"));
        assert_eq!(reread.path.as_deref(), Some(hand));
        assert_eq!(Config::load(&e.cfg).unwrap().projects, vec![reread]);
    }

    // 회사로 등록한 프로젝트를 개인으로 고치려 해도 원격 주소의 주인이 개인 계정 목록에 없으면 거절합니다.
    // 설정도 그대로이고, 보고서에 남은 그 프로젝트의 결과도 지우지 않습니다.
    #[test]
    fn editing_a_company_project_to_personal_is_refused_for_a_foreign_owner() {
        let e = env();
        e.logins(&["demo"]);
        e.repo(
            "code/own-repo",
            &[("origin", "git@example.com:acme/own-repo.git")],
        );
        let added = e.add(folder("~/code/own-repo", Scope::Company)).unwrap();
        e.write_rows(&added);
        let config_before = e.text();
        let local_before = e.report_text(ReportFile::Local);
        assert!(local_before.contains("own-repo"));

        let err = e
            .edit(
                "own-repo",
                EditProject {
                    scope: Some(Scope::Personal),
                    ..no_change()
                },
            )
            .unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "원격 주소의 주인(acme)이 개인 계정 목록에 없습니다"
        );
        assert_eq!(e.text(), config_before);
        assert_eq!(e.report_text(ReportFile::Local), local_before);
        assert_eq!(Config::load(&e.cfg).unwrap().projects, vec![added]);
    }

    // 폴더를 바꾸거나, 다시 읽어 등록한 원격이 바뀌면 그 이름의 지난 결과(다른 저장소의 것일 수 있음)를
    // 두 보고서에서 바로 지웁니다. 종류만 바꾸거나 다시 읽어도 원격이 그대로면 지우지 않습니다.
    #[test]
    fn edit_purges_old_results_when_the_folder_or_the_remote_changes() {
        let e = env();
        e.logins(&["demo"]);
        e.repo("code/blog", &[("origin", "git@example.com:demo/blog.git")]);
        let blog2 = e.repo(
            "code/blog2",
            &[("origin", "git@example.com:demo/blog2.git")],
        );
        let added = e.add(folder("~/code/blog", Scope::Personal)).unwrap();
        e.write_rows(&added);

        let kind = EditProject {
            kind: Some(Some(ProjectKind::Service)),
            ..no_change()
        };
        e.edit("blog", kind).unwrap();
        let reread = || EditProject {
            reread: true,
            ..no_change()
        };
        e.edit("blog", reread()).unwrap();
        assert_eq!(e.row_names(), ["blog"]);

        let moved = e
            .edit(
                "blog",
                EditProject {
                    path: Some("~/code/blog2".to_string()),
                    ..no_change()
                },
            )
            .unwrap();
        assert_eq!(
            moved.remote.as_deref(),
            Some("git@example.com:demo/blog2.git")
        );
        assert!(e.row_names().is_empty(), "{:?}", e.row_names());

        e.write_rows(&moved);
        git_cmd(
            &blog2,
            &[
                "remote",
                "set-url",
                "origin",
                "git@example.com:demo/blog3.git",
            ],
        );
        e.edit("blog", reread()).unwrap();
        assert!(e.row_names().is_empty(), "{:?}", e.row_names());
    }

    // 더 쓰지 않는 [[server.projects]]에 이름이 적힌 프로젝트도 이름을 바꾸고 지울 수 있습니다.
    // 그 저장으로 설정 파일에서 server 키가 사라집니다.
    #[test]
    fn a_name_in_the_old_server_mapping_can_be_renamed_and_removed() {
        let e = env();
        e.add(folder("~/code/demo", Scope::Personal)).unwrap();
        let mapping = |name: &str| {
            format!("\n[[server.projects]]\nname = \"{name}\"\ncontainers = [\"{name}\"]\n")
        };
        let has_server_key = |text: &str| {
            let table: toml::Table = toml::from_str(text).unwrap();
            table.contains_key("server")
        };
        write_config(&e, &format!("{}{}", e.text(), mapping("demo")), None);
        assert!(has_server_key(&e.text()));

        let rename = EditProject {
            name: Some("demo-site".to_string()),
            ..no_change()
        };
        assert_eq!(e.edit("demo", rename).unwrap().name, "demo-site");
        let saved = e.text();
        assert!(saved.contains("name = \"demo-site\""), "{saved}");
        assert!(!has_server_key(&saved), "{saved}");

        write_config(&e, &format!("{saved}{}", mapping("demo-site")), None);
        e.remove("demo-site").unwrap();
        assert!(!has_server_key(&e.text()), "{}", e.text());
        assert!(Config::load(&e.cfg).unwrap().projects.is_empty());
    }

    #[test]
    fn edit_and_remove_change_nothing_while_a_check_runs() {
        let e = env();
        e.add(folder("~/code/demo", Scope::Personal)).unwrap();
        let before = e.text();
        std::fs::create_dir_all(&e.data).unwrap();
        let held = std::fs::File::create(e.data.join("check.lock")).unwrap();
        held.try_lock().unwrap();
        let busy =
            |err: anyhow::Error| matches!(err.downcast_ref::<CheckError>(), Some(CheckError::Busy));
        assert!(busy(remove_project(&e.cfg, &e.data, "demo").unwrap_err()));
        let scope = EditProject {
            scope: Some(Scope::Company),
            ..no_change()
        };
        assert!(busy(e.edit("demo", scope).unwrap_err()));
        assert_eq!(e.text(), before);
        held.unlock().unwrap();
        drop(held);
        // 잠금이 풀리면 지울 수 있습니다.
        e.remove("demo").unwrap();
        assert!(Config::load(&e.cfg).unwrap().projects.is_empty());
        let err = e.remove("demo").unwrap_err();
        assert_eq!(format!("{err:#}"), "프로젝트를 찾을 수 없습니다: demo");
        assert!(
            matches!(err.downcast_ref::<ManageError>(), Some(ManageError::ProjectNotFound(n)) if n == "demo")
        );
    }

    #[test]
    fn scan_folders_and_hidden_candidates_are_kept_in_one_form() {
        let e = env();
        let code = e.home.join("code");
        // 없는 폴더는 훑을 폴더로 더할 수 없습니다.
        let err = add_root(&e.cfg, &e.home, &e.home, "~/nope").unwrap_err();
        assert_eq!(format!("{err:#}"), "폴더를 찾을 수 없습니다: ~/nope");
        add_root(&e.cfg, &e.home, &e.home, code.to_str().unwrap()).unwrap();
        // 같은 폴더를 다른 꼴로 적어도 한 번만 들어갑니다.
        add_root(&e.cfg, &e.home, &e.home, "~/code/").unwrap();
        add_root(&e.cfg, &e.home, &e.home, "code").unwrap();
        // `..`, 겹친 `/`, 링크로 적어도 같은 폴더입니다.
        add_root(&e.cfg, &e.home, &e.home, "~/code/demo/..//").unwrap();
        std::os::unix::fs::symlink(&code, e.home.join("code-link")).unwrap();
        add_root(&e.cfg, &e.home, &e.home, "~/code-link").unwrap();
        hide(&e.cfg, &e.home, &e.home, "~/code/demo").unwrap();
        hide(&e.cfg, &e.home, &code, "demo").unwrap();
        hide(&e.cfg, &e.home, &e.home, "~/code//demo").unwrap();
        hide(&e.cfg, &e.home, &e.home, "~/code-link/demo").unwrap();
        // 숨기는 폴더는 없어도 됩니다.
        hide(&e.cfg, &e.home, &e.home, "~/code/gone").unwrap();
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(cfg.suggest.roots, ["~/code"]);
        assert_eq!(cfg.suggest.hidden, ["~/code/demo", "~/code/gone"]);

        unhide(&e.cfg, &e.home, &e.home, "~/code/./gone/").unwrap();
        let err = unhide(&e.cfg, &e.home, &e.home, "~/code/gone").unwrap_err();
        assert_eq!(format!("{err:#}"), "숨긴 폴더가 아닙니다: ~/code/gone");
        // 폴더가 없어진 뒤에도 훑을 폴더에서 뺄 수 있습니다.
        std::fs::remove_dir_all(&code).unwrap();
        remove_root(&e.cfg, &e.home, &e.home, code.to_str().unwrap()).unwrap();
        let err = remove_root(&e.cfg, &e.home, &e.home, "~/code").unwrap_err();
        assert_eq!(format!("{err:#}"), "훑을 폴더가 아닙니다: ~/code");
        let cfg = Config::load(&e.cfg).unwrap();
        assert!(cfg.suggest.roots.is_empty());
        assert_eq!(cfg.suggest.hidden, ["~/code/demo"]);
    }

    // 빈 폴더나 공백뿐인 폴더는 지금 폴더(cwd)로 읽지 않고 거절합니다. 설정은 그대로입니다.
    #[test]
    fn blank_scan_folders_and_hidden_folders_are_refused() {
        let e = env();
        add_root(&e.cfg, &e.home, &e.home, "~/code").unwrap();
        hide(&e.cfg, &e.home, &e.home, "~/code/demo").unwrap();
        let before = e.text();
        type Work = fn(&Path, &Path, &Path, &str) -> anyhow::Result<()>;
        let works: [(&str, Work); 4] = [
            ("add_root", add_root),
            ("remove_root", remove_root),
            ("hide", hide),
            ("unhide", unhide),
        ];
        for blank in ["", "  "] {
            for (name, work) in works {
                let err = work(&e.cfg, &e.home, &e.home, blank).unwrap_err();
                assert_eq!(format!("{err:#}"), "폴더를 입력하세요", "{name} {blank:?}");
            }
        }
        assert_eq!(e.text(), before);
    }

    #[test]
    fn a_login_used_by_a_personal_project_cannot_be_removed() {
        let e = env();
        let err = add_login(&e.cfg, " ").unwrap_err();
        assert_eq!(format!("{err:#}"), "계정 이름을 입력하세요");
        assert!(add_login(&e.cfg, "demo/x").is_err());
        e.logins(&["demo", "Demo", "other"]);
        assert_eq!(
            Config::load(&e.cfg)
                .unwrap()
                .identity
                .personal_github_logins,
            ["demo", "other"]
        );
        e.repo("code/blog", &[("origin", "git@example.com:demo/blog.git")]);
        e.add(folder("~/code/blog", Scope::Personal)).unwrap();
        let before = e.text();
        let err = remove_login(&e.cfg, "DEMO").unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "개인 프로젝트 blog이(가) 쓰고 있는 계정입니다"
        );
        assert_eq!(e.text(), before);
        remove_login(&e.cfg, "other").unwrap();
        let err = remove_login(&e.cfg, "other").unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "개인 계정 목록에 없는 계정입니다: other"
        );
    }

    // 잠금을 쥔 저장이 끝나기를 기다린 저장은 그 저장이 쓴 것을 읽어 고친다. (점검 잠금 없이 저장하는 길)
    #[test]
    fn a_login_added_while_another_save_holds_the_lock_keeps_what_that_save_wrote() {
        let e = env();
        e.logins(&["demo-first"]);
        // 잠금을 쥔 쪽의 저장이다. (잠금 안이므로 바로 읽어 저장한다)
        let holder_saves = || {
            let mut cfg = Config::load(&e.cfg).unwrap();
            cfg.identity
                .personal_github_logins
                .push("demo-holder".into());
            cfg.save(&e.cfg).unwrap();
        };
        crate::save_lock::testing::while_held(
            &e.cfg,
            || add_login(&e.cfg, "demo-waiter"),
            holder_saves,
        )
        .unwrap();
        let logins = Config::load(&e.cfg)
            .unwrap()
            .identity
            .personal_github_logins;
        assert_eq!(logins, ["demo-first", "demo-holder", "demo-waiter"]);
    }

    // ---- 장비 ----

    // 그 보고서에서 같은 장비의 것을 바꿔, 그 장비의 구역(node 22.1.0, 최신 24.0.0, ProgramStatus::Major)과
    // 결과 program.outdated:{device}/node(Menu::Program, host = 장비, 제목 "{device} 프로그램이 뒤처짐 (안내)")를 씁니다.
    // 보고서가 없으면 build_reports에 빈 입력을 넣어 만든 빈 보고서에서 시작합니다.
    // 다른 장비의 것은 그대로 두므로, 한 파일에 여러 장비를 차례로 심을 수 있습니다.
    fn seed_device_results(data: &Path, file: ReportFile, device: &str) {
        let now = chrono::Utc::now();
        let mut report = read_report(data, file).unwrap().unwrap_or_else(|| {
            let (personal, local) =
                build_reports(&[], &[], &[], &[], &UsedSources::default(), &[], now);
            match file {
                ReportFile::Local => local,
                ReportFile::Personal => personal,
            }
        });
        report.devices.retain(|d| d.name != device);
        report.devices.push(DeviceSection::read(
            device,
            now,
            None,
            vec![ProgramVersion {
                version: Some("22.1.0".into()),
                latest: Some("24.0.0".into()),
                ..ProgramVersion::new("node", ProgramStatus::Major)
            }],
        ));
        report
            .findings
            .retain(|f| !(f.menu == Menu::Program && f.host.as_deref() == Some(device)));
        let mut finding = Finding::new(
            &format!("program.outdated:{device}/node"),
            report.file.scope(),
            Menu::Program,
            Severity::Medium,
            Category::Version,
            &format!("{device} 프로그램이 뒤처짐 (안내)"),
            now,
        );
        finding.host = Some(device.to_string());
        report.findings.push(finding);
        write_report(data, &report).unwrap();
    }

    // 그 보고서에 장비 결과(장비 구역, 프로그램 결과)가 남아 있는지 봅니다.
    fn has_device_results(data: &Path, file: ReportFile) -> bool {
        read_report(data, file).unwrap().is_some_and(|report| {
            !report.devices.is_empty() || report.findings.iter().any(|f| f.menu == Menu::Program)
        })
    }

    fn add(
        e: &Env,
        name: &str,
        kind: DeviceKind,
        scope: Scope,
        this: bool,
    ) -> anyhow::Result<DeviceEntry> {
        when_free(|| {
            add_device(
                &e.cfg,
                &e.data,
                AddDevice {
                    name: name.into(),
                    kind,
                    scope,
                    this,
                    ssh: None,
                },
            )
            .map(|(device, _)| device)
        })
    }

    // 장비를 고칩니다. 점검 잠금을 잡으므로 Busy면 기다렸다 다시 합니다. (when_free)
    fn edit_dev(e: &Env, name: &str, req: EditDevice) -> anyhow::Result<DeviceEntry> {
        when_free(|| {
            let req = EditDevice {
                name: req.name.clone(),
                ssh: req.ssh.clone(),
                ..req
            };
            edit_device(&e.cfg, &e.data, name, req).map(|(device, _)| device)
        })
    }

    fn keep_device() -> EditDevice {
        EditDevice {
            name: None,
            kind: None,
            scope: None,
            this: false,
            ssh: None,
        }
    }

    // 떠 있는 곳을 적어 프로젝트를 등록합니다. 폴더는 홈 아래 code/<dir>이고, 없으면 원격 없이 만듭니다.
    fn deployed_project(
        e: &Env,
        name: &str,
        dir: &str,
        scope: Scope,
        deployed: &str,
    ) -> anyhow::Result<ProjectConfig> {
        std::fs::create_dir_all(e.home.join("code").join(dir)).unwrap();
        e.add(AddProject {
            name: Some(name.to_string()),
            deployed: Some(deployed.to_string()),
            ..folder(&format!("~/code/{dir}"), scope)
        })
    }

    fn device_names(e: &Env) -> Vec<String> {
        let cfg = Config::load(&e.cfg).unwrap();
        cfg.devices.into_iter().map(|d| d.name).collect()
    }

    fn mark_text(e: &Env) -> String {
        std::fs::read_to_string(marker_path(&e.cfg)).unwrap()
    }

    // 있는 보고서(없으면 빈 보고서)에 PluginStatus { device, ..PluginStatus::empty("demo-kit", ItemKind::Tool, file.scope()) } 한 줄과,
    // 그 줄 하나로 부른 plugin_findings의 결과만 더해 씁니다. 이미 있는 줄의 결과를 다시 넣지 않습니다.
    fn seed_plugin_row(data: &Path, file: ReportFile, device: &str) {
        let now = chrono::Utc::now();
        let mut report = read_report(data, file).unwrap().unwrap_or_else(|| {
            let (personal, local) =
                build_reports(&[], &[], &[], &[], &UsedSources::default(), &[], now);
            match file {
                ReportFile::Local => local,
                ReportFile::Personal => personal,
            }
        });
        let row = PluginStatus {
            device: device.to_string(),
            ..PluginStatus::empty("demo-kit", ItemKind::Tool, file.scope())
        };
        report
            .findings
            .extend(plugin_findings(std::slice::from_ref(&row), now));
        report.plugins.push(row);
        write_report(data, &report).unwrap();
    }

    // "<장비> 구역", "<host> 프로그램 결과", "<host> 플러그인 결과", "<장비> 플러그인 줄"을 정렬해 돌려줍니다. 보고서가 없으면 빈 목록입니다.
    fn left_in(data: &Path, file: ReportFile) -> Vec<String> {
        let Some(report) = read_report(data, file).unwrap() else {
            return Vec::new();
        };
        let host = |f: &Finding| f.host.clone().unwrap_or_default();
        let mut left: Vec<String> = report
            .devices
            .iter()
            .map(|d| format!("{} 구역", d.name))
            .chain(report.findings.iter().filter_map(|f| match f.menu {
                Menu::Program => Some(format!("{} 프로그램 결과", host(f))),
                Menu::Plugin => Some(format!("{} 플러그인 결과", host(f))),
                Menu::Project => None,
            }))
            .chain(
                report
                    .plugins
                    .iter()
                    .map(|p| format!("{} 플러그인 줄", p.device)),
            )
            .collect();
        left.sort();
        left
    }

    // 표시하지 않고 ssh 별칭을 적어 회사 개발 PC를 더합니다. (when_free)
    fn add_ssh(e: &Env, name: &str, ssh: &str) -> anyhow::Result<DeviceEntry> {
        when_free(|| {
            add_device(
                &e.cfg,
                &e.data,
                AddDevice {
                    name: name.into(),
                    kind: DeviceKind::Pc,
                    scope: Scope::Company,
                    this: false,
                    ssh: Some(ssh.into()),
                },
            )
            .map(|(device, _)| device)
        })
    }

    // ssh 별칭만 고치는 요청입니다. None은 지움(--no-ssh)입니다.
    fn ssh_edit(ssh: Option<&str>) -> EditDevice {
        EditDevice {
            ssh: Some(ssh.map(str::to_string)),
            ..keep_device()
        }
    }

    // THREE_DEVICES의 demo-mac 블록 끝에 ssh = "demo-alias"를 더한 글입니다. (이 장비에도 별칭이 적힌 설정)
    // 블록을 찾지 못해 글이 바뀌지 않았으면 멈춥니다.
    fn mac_alias() -> String {
        let block = "name = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n";
        let text = THREE_DEVICES.replace(block, &format!("{block}ssh = \"demo-alias\"\n"));
        assert_ne!(text, THREE_DEVICES);
        text
    }

    // 장비 셋(이 장비가 될 demo-mac, ssh 별칭이 있는 demo-mini와 demo-server)과 장비를 적은 항목입니다.
    // demo-mac에는 프로그램 node와 도구 demo-kit이, 다른 두 장비에는 프로그램 node가 있습니다.
    const THREE_DEVICES: &str = r#"config_version = 1

[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"

[[devices]]
name = "demo-mini"
kind = "pc"
scope = "company"
ssh = "demo-mini"

[[devices]]
name = "demo-server"
kind = "server"
scope = "personal"
ssh = "demo-server"

[[items]]
device = "demo-mac"
kind = "program"
name = "node"

[[items]]
device = "demo-mac"
kind = "tool"
name = "demo-kit"
path = "~/tools/demo-kit"

[[items]]
device = "demo-mini"
kind = "program"
name = "node"

[[items]]
device = "demo-server"
kind = "program"
name = "node"
"#;

    // 이 장비가 될 demo-mac(프로그램 node)과, ssh 별칭은 있지만 항목이 없는 demo-mini입니다.
    const MAC_AND_EMPTY_MINI: &str = r#"config_version = 1

[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"

[[devices]]
name = "demo-mini"
kind = "pc"
scope = "company"
ssh = "demo-mini"

[[items]]
device = "demo-mac"
kind = "program"
name = "node"
"#;

    #[test]
    fn add_device_saves_it_and_this_writes_the_mark() {
        let e = env();
        add(&e, " demo-mac ", DeviceKind::Pc, Scope::Company, true).unwrap();
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(cfg.devices[0].name, "demo-mac");
        assert_eq!(cfg.this_device.as_deref(), Some("demo-mac"));
        assert_eq!(mark_text(&e), "demo-mac\n");
        // 표시하지 않고 더한 장비는 표시를 옮기지 않습니다.
        add(&e, "demo-home", DeviceKind::Server, Scope::Personal, false).unwrap();
        assert_eq!(
            Config::load(&e.cfg).unwrap().this_device.as_deref(),
            Some("demo-mac")
        );
    }

    #[test]
    fn add_device_refuses_taken_and_reserved_names_and_saves_nothing() {
        let e = env();
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Company, false).unwrap();
        let before = std::fs::read_to_string(&e.cfg).unwrap();
        let taken = add(&e, "demo-mac", DeviceKind::Server, Scope::Personal, true).unwrap_err();
        assert_eq!(taken.to_string(), "같은 이름의 장비가 이미 있습니다");
        assert!(add(&e, "server", DeviceKind::Server, Scope::Personal, false).is_err());
        assert_eq!(std::fs::read_to_string(&e.cfg).unwrap(), before);
        assert_eq!(Config::load(&e.cfg).unwrap().this_device, None);
        assert!(!marker_path(&e.cfg).exists());
    }

    #[test]
    fn renaming_a_device_takes_its_projects_and_the_mark_along() {
        let e = env();
        add(&e, "demo-home", DeviceKind::Server, Scope::Personal, true).unwrap();
        deployed_project(&e, "demo-blog", "demo", Scope::Personal, "demo-home").unwrap();
        let rename = EditDevice {
            name: Some(" demo-home-2 ".into()),
            ..keep_device()
        };
        let renamed = edit_dev(&e, "demo-home", rename).unwrap();
        assert_eq!(renamed.name, "demo-home-2");
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(device_names(&e), ["demo-home-2"]);
        assert_eq!(cfg.projects[0].deployed.as_deref(), Some("demo-home-2"));
        assert_eq!(cfg.this_device.as_deref(), Some("demo-home-2"));
        assert_eq!(mark_text(&e), "demo-home-2\n");

        // 다른 장비의 이름으로는 고칠 수 없고, 없는 장비는 찾을 수 없습니다.
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Company, false).unwrap();
        let before = e.text();
        let taken = EditDevice {
            name: Some("demo-mac".into()),
            ..keep_device()
        };
        let err = edit_dev(&e, "demo-home-2", taken).unwrap_err();
        assert_eq!(err.to_string(), "같은 이름의 장비가 이미 있습니다");
        let err = edit_dev(&e, "nope", keep_device()).unwrap_err();
        assert_eq!(err.to_string(), "장비를 찾을 수 없습니다: nope");
        assert!(
            matches!(err.downcast_ref::<ManageError>(), Some(ManageError::DeviceNotFound(n)) if n == "nope")
        );
        assert_eq!(e.text(), before);
        assert_eq!(mark_text(&e), "demo-home-2\n");
    }

    #[test]
    fn a_server_with_projects_cannot_become_a_pc_or_change_scope() {
        let e = env();
        add(&e, "demo-home", DeviceKind::Server, Scope::Personal, false).unwrap();
        deployed_project(&e, "demo-blog", "demo", Scope::Personal, "demo-home").unwrap();
        let before = e.text();
        let refused = |req: EditDevice| edit_dev(&e, "demo-home", req).unwrap_err().to_string();
        let text =
            "이 장비에 떠 있다고 적은 프로젝트가 있어 종류나 구분을 바꿀 수 없습니다: demo-blog";
        let to_pc = EditDevice {
            kind: Some(DeviceKind::Pc),
            ..keep_device()
        };
        assert_eq!(refused(to_pc), text);
        assert_eq!(e.text(), before);
        let to_company = EditDevice {
            scope: Some(Scope::Company),
            ..keep_device()
        };
        assert_eq!(refused(to_company), text);
        assert_eq!(e.text(), before);
    }

    #[test]
    fn a_change_of_this_devices_name_or_scope_purges_device_results_at_once() {
        let e = env();
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Company, true).unwrap();
        seed_device_results(&e.data, ReportFile::Local, "demo-mac");
        assert!(has_device_results(&e.data, ReportFile::Local));
        let to_personal = EditDevice {
            scope: Some(Scope::Personal),
            ..keep_device()
        };
        edit_dev(&e, "demo-mac", to_personal).unwrap();
        assert!(!has_device_results(&e.data, ReportFile::Local));

        seed_device_results(&e.data, ReportFile::Personal, "demo-mac");
        let rename = EditDevice {
            name: Some("demo-mac-2".into()),
            ..keep_device()
        };
        edit_dev(&e, "demo-mac", rename).unwrap();
        assert!(!has_device_results(&e.data, ReportFile::Personal));

        // 종류만 고치면 (이름, 구분, ssh 별칭, 이 장비인지)가 그대로라 지우지 않습니다.
        seed_device_results(&e.data, ReportFile::Personal, "demo-mac-2");
        let to_server = EditDevice {
            kind: Some(DeviceKind::Server),
            ..keep_device()
        };
        edit_dev(&e, "demo-mac-2", to_server).unwrap();
        assert!(has_device_results(&e.data, ReportFile::Personal));

        // 이 장비가 아닌 장비를 고치면 그 장비의 결과만 지우고, 이 장비의 결과는 그대로입니다.
        add(&e, "demo-home", DeviceKind::Server, Scope::Personal, false).unwrap();
        let other = EditDevice {
            name: Some("demo-home-2".into()),
            scope: Some(Scope::Company),
            ..keep_device()
        };
        edit_dev(&e, "demo-home", other).unwrap();
        assert!(has_device_results(&e.data, ReportFile::Personal));
    }

    #[test]
    fn marking_a_device_as_this_purges_results_of_the_previous_one() {
        let e = env();
        // 등록하지 않은 장비의 지난 결과는 처음 표시하며 지웁니다.
        seed_device_results(&e.data, ReportFile::Local, "demo-old");
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Company, true).unwrap();
        assert!(!has_device_results(&e.data, ReportFile::Local));

        // 표시하지 않고 더하면 그대로이고, 표시를 다른 장비로 옮기면 지웁니다.
        seed_device_results(&e.data, ReportFile::Local, "demo-mac");
        add(&e, "demo-mac-2", DeviceKind::Pc, Scope::Company, false).unwrap();
        assert!(has_device_results(&e.data, ReportFile::Local));
        let mark = || EditDevice {
            this: true,
            ..keep_device()
        };
        edit_dev(&e, "demo-mac-2", mark()).unwrap();
        assert!(!has_device_results(&e.data, ReportFile::Local));
        assert_eq!(
            Config::load(&e.cfg).unwrap().this_device.as_deref(),
            Some("demo-mac-2")
        );
        assert_eq!(mark_text(&e), "demo-mac-2\n");

        // 이미 이 장비인 것을 다시 표시하면 그대로입니다.
        seed_device_results(&e.data, ReportFile::Local, "demo-mac-2");
        edit_dev(&e, "demo-mac-2", mark()).unwrap();
        assert!(has_device_results(&e.data, ReportFile::Local));
        assert_eq!(
            Config::load(&e.cfg).unwrap().this_device.as_deref(),
            Some("demo-mac-2")
        );
    }

    // 설정 파일에서 그 장비(개발 PC)의 구분 줄을 손으로 바꿉니다. (명령을 거치지 않고 파일의 글만 고칩니다)
    fn hand_device_scope(e: &Env, name: &str, from: &str, to: &str) {
        let head = format!("name = \"{name}\"\nkind = \"pc\"\nscope = ");
        let (old, new) = (format!("{head}\"{from}\""), format!("{head}\"{to}\""));
        let text = e.text();
        assert_eq!(text.matches(&old).count(), 1, "{text}");
        std::fs::write(&e.cfg, text.replace(&old, &new)).unwrap();
    }

    // 이 장비에 관한 명령이 끝나면 장비 결과가 이 장비의 보고서가 아닌 쪽에 남지 않습니다.
    // 점검이 옛 구분의 보고서에 프로그램을 쓴 뒤 [[devices]]의 구분 줄을 손으로 바꾸면, 파일이 지금 가진 구분으로 고치는
    // 명령도, 종류만 고치는 명령도, 이미 이 장비인 것을 다시 이 장비로 정하는 명령(device this)도 이 장비의 (이름, 구분)을
    // 바꾸지 않습니다. 그래도 옛 구분의 보고서에 남은 장비 구역과 프로그램 결과는 지웁니다.
    // 이 장비의 보고서 파일은 다시 쓰지 않습니다. 개인 → 회사도, 회사 → 개인도 같습니다.
    #[test]
    fn a_command_on_this_device_clears_device_results_from_the_other_report() {
        let personal = (Scope::Personal, "personal", ReportFile::Personal);
        let company = (Scope::Company, "company", ReportFile::Local);
        // 옛 구분의 보고서에 장비 결과가 남은 순서를 모읍니다. (어느 순서가 걸렸는지 한 번에 보이게)
        let mut left = Vec::new();
        for (from, to) in [(personal, company), (company, personal)] {
            for command in ["scope", "kind", "this"] {
                let e = env();
                add(&e, "demo-mac", DeviceKind::Pc, from.0, true).unwrap();
                e.item_add(new_item(ItemKind::Program, "node")).unwrap();
                // 두 보고서에 장비 결과를 둡니다. 옛 구분의 보고서의 것이 지난 점검이 남긴 것입니다.
                seed_device_results(&e.data, ReportFile::Personal, "demo-mac");
                seed_device_results(&e.data, ReportFile::Local, "demo-mac");
                hand_device_scope(&e, "demo-mac", from.1, to.1);
                let own = e.aged_report(to.2);

                let req = match command {
                    "scope" => EditDevice {
                        scope: Some(to.0),
                        ..keep_device()
                    },
                    "kind" => EditDevice {
                        kind: Some(DeviceKind::Server),
                        ..keep_device()
                    },
                    _ => EditDevice {
                        this: true,
                        ..keep_device()
                    },
                };
                let edited = edit_dev(&e, "demo-mac", req).unwrap();
                assert_eq!(edited.scope, to.0, "{command} {}", from.1);
                if has_device_results(&e.data, from.2) {
                    left.push(format!("{} → {}: {command}", from.1, to.1));
                }
                assert_eq!(e.report_stamp(to.2), own, "{command} {}", from.1);
                assert!(has_device_results(&e.data, to.2), "{command} {}", from.1);
            }
        }
        assert!(left.is_empty(), "{left:?}");
    }

    // 표시 파일을 손으로 다른 등록한 장비(구분이 다름)로 돌려 둔 뒤 그 장비를 이 장비로 정해도 같습니다.
    // 표시가 이미 그 이름이라 이 장비는 바뀌지 않지만, 그 장비의 보고서가 아닌 쪽에 남은 장비 결과는 지웁니다.
    #[test]
    fn marking_the_device_the_mark_already_names_clears_the_other_report() {
        let e = env();
        add(&e, "demo-home", DeviceKind::Pc, Scope::Personal, false).unwrap();
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Company, true).unwrap();
        e.item_add(AddItem {
            device: Some("demo-home".into()),
            ..new_item(ItemKind::Program, "node")
        })
        .unwrap();
        // 개인 보고서의 것은 표시가 가리키는 demo-home의 구역이고, 회사 보고서의 것은 옛 이 장비 demo-mac이 남긴 구역입니다.
        seed_device_results(&e.data, ReportFile::Personal, "demo-home");
        seed_device_results(&e.data, ReportFile::Local, "demo-mac");
        crate::devices::write_marker(&e.cfg, "demo-home").unwrap();
        let own = e.aged_report(ReportFile::Personal);
        let mark = EditDevice {
            this: true,
            ..keep_device()
        };
        edit_dev(&e, "demo-home", mark).unwrap();
        assert_eq!(mark_text(&e), "demo-home\n");
        assert!(!has_device_results(&e.data, ReportFile::Local));
        assert_eq!(e.report_stamp(ReportFile::Personal), own);
    }

    // 표시하지 않고 다른 장비를 더하는 일은 점검 잠금을 잡지 않으므로 어느 보고서도 다시 쓰지 않습니다.
    // (이 장비의 보고서가 아닌 쪽에 장비 결과가 남아 있어도 그대로 둡니다)
    // 다른 장비를 고치는 일은 점검 잠금 안에서 하므로, 이 장비의 보고서가 아닌 쪽에 남은 장비 결과를 지웁니다.
    // 이 장비의 보고서 파일은 그때도 다시 쓰지 않습니다.
    #[test]
    fn adding_another_device_rewrites_no_report() {
        let e = env();
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Personal, true).unwrap();
        e.item_add(new_item(ItemKind::Program, "node")).unwrap();
        seed_device_results(&e.data, ReportFile::Personal, "demo-mac");
        seed_device_results(&e.data, ReportFile::Local, "demo-mac");
        let personal = e.aged_report(ReportFile::Personal);
        let local = e.aged_report(ReportFile::Local);
        add(&e, "demo-home", DeviceKind::Server, Scope::Company, false).unwrap();
        assert_eq!(device_names(&e), ["demo-mac", "demo-home"]);
        assert_eq!(e.report_stamp(ReportFile::Personal), personal);
        assert_eq!(e.report_stamp(ReportFile::Local), local);

        let rename = EditDevice {
            name: Some("demo-home-2".into()),
            ..keep_device()
        };
        edit_dev(&e, "demo-home", rename).unwrap();
        assert!(!has_device_results(&e.data, ReportFile::Local));
        assert_eq!(e.report_stamp(ReportFile::Personal), personal);
    }

    // 표시 파일을 읽을 수 없어도(UTF-8이 아님) 등록한 장비를 이 장비로 정할 수 있고, 그러면 표시 파일이 새로 쓰입니다.
    #[test]
    fn marking_a_device_over_an_unreadable_mark_rewrites_it() {
        let e = env();
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Company, false).unwrap();
        std::fs::write(marker_path(&e.cfg), b"demo-\xff\xfe\n").unwrap();
        let mark = EditDevice {
            this: true,
            ..keep_device()
        };
        edit_dev(&e, "demo-mac", mark).unwrap();
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(cfg.this_device.as_deref(), Some("demo-mac"));
        assert!(cfg.notices.is_empty(), "{:?}", cfg.notices);
        assert_eq!(mark_text(&e), "demo-mac\n");
    }

    // 장비 둘과 두 장비의 올려도 됨 하나씩입니다. 번호 줄이 있어 첫 저장이 넘어오기 전 사본을 만들지 않습니다.
    const TWO_ALLOWS: &str = "config_version = 1\n\n[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"personal\"\n\n[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"personal\"\n\n[[items]]\ndevice = \"demo-mac\"\nkind = \"program\"\nname = \"demo-cli\"\nupdate = \"allow\"\n\n[[items]]\ndevice = \"demo-mini\"\nkind = \"program\"\nname = \"demo-cli\"\nupdate = \"allow\"\n";

    fn two_allows(mark: Option<&str>) -> Env {
        let e = env();
        write_config(&e, TWO_ALLOWS, mark);
        e
    }

    #[test]
    fn a_mismatched_marker_does_not_follow_a_rename() {
        let e = two_allows(None);
        write_marker_only(&e.cfg, "demo-mac").unwrap();
        // 다른 기계에서 정한 묶음이다(어긋남).
        let other = format!("machine {}\n", bound_value(OTHER, "demo-mac"));
        std::fs::write(bound_path(&e.cfg), &other).unwrap();
        assert_eq!(
            (mark_state(&e.cfg, Some("demo-mac")), marked_name(&e.cfg)),
            (MarkState::Mismatch, None)
        );
        edit_dev(
            &e,
            "demo-mac",
            EditDevice {
                name: Some("demo-mac-2".into()),
                ..keep_device()
            },
        )
        .unwrap();
        assert_eq!(
            (
                device_names(&e),
                mark_text(&e),
                std::fs::read_to_string(bound_path(&e.cfg)).unwrap()
            ),
            (
                vec!["demo-mac-2".to_string(), "demo-mini".to_string()],
                "demo-mac\n".to_string(),
                other
            )
        );
        // 거울: 어긋남이 아니면 지금처럼 표시의 이름이다(묶이지 않음, 묶임).
        std::fs::remove_file(bound_path(&e.cfg)).unwrap();
        let unbound = marked_name(&e.cfg);
        std::fs::write(
            bound_path(&e.cfg),
            format!("machine {}\n", bound_value(VALUE, "demo-mac")),
        )
        .unwrap();
        assert_eq!(
            (unbound.as_deref(), marked_name(&e.cfg).as_deref()),
            (Some("demo-mac"), Some("demo-mac"))
        );
    }

    // 이 장비로 정한다: (장비, 안내, 셋째 값)
    fn bind_this(e: &Env, name: &str) -> (DeviceEntry, Vec<String>, usize) {
        when_free(|| {
            edit_device_noted(
                &e.cfg,
                &e.data,
                name,
                EditDevice {
                    this: true,
                    ..keep_device()
                },
            )
        })
        .unwrap()
    }

    // 이름을 바꾼다
    fn bind_rename(e: &Env, name: &str, to: &str) -> (DeviceEntry, Vec<String>, usize) {
        when_free(|| {
            edit_device_noted(
                &e.cfg,
                &e.data,
                name,
                EditDevice {
                    name: Some(to.into()),
                    ..keep_device()
                },
            )
        })
        .unwrap()
    }

    // 이 장비로 정하다가 난 오류의 글
    fn bind_fails(e: &Env, name: &str) -> String {
        format!(
            "{:#}",
            when_free(|| edit_device_noted(
                &e.cfg,
                &e.data,
                name,
                EditDevice {
                    this: true,
                    ..keep_device()
                }
            ))
            .unwrap_err()
        )
    }

    // 설정에 남은 올려도 됨의 수
    fn allow_count(e: &Env) -> usize {
        Config::load(&e.cfg)
            .unwrap()
            .items
            .iter()
            .filter(|item| item.update.is_some())
            .count()
    }

    // 묶음 파일의 글
    fn bound_file(e: &Env) -> Option<String> {
        std::fs::read_to_string(bound_path(&e.cfg)).ok()
    }

    // 그 이름으로 묶은 글
    fn bound_for(name: &str) -> Option<String> {
        Some(format!("machine {}\n", bound_value(VALUE, name)))
    }

    // 묶었다거나 묶지 못했다는 줄이 있는가
    fn says_bind(notices: &[String]) -> bool {
        notices
            .iter()
            .any(|n| n.starts_with(BOUND_TEXT) || n == NOT_BOUND_TEXT)
    }

    #[test]
    fn bind_plan_follows_the_table() {
        use MarkState::{Absent, Bound, Mismatch, Unbound, Unverified};
        let (mac, mini, keep, bind, rebind, cannot) = (
            Some("demo-mac"),
            Some("demo-mini"),
            BindPlan::Keep,
            BindPlan::Bind { revert: true },
            BindPlan::Bind { revert: false },
            BindPlan::Unbindable,
        );
        // (상태, marked, mark, this_asked, machine_read) → 판정. 표의 줄 차례다: mark 없음, 묶인 같은 이름, 그 밖의 정하기(값을 읽음, 못 읽음), 묶인 이름 바꾸기, 나머지
        let table = [
            ((Bound, mac, None, true, true), keep),
            ((Absent, None, None, false, true), keep),
            ((Bound, mac, mac, true, true), keep),
            ((Bound, mac, mac, true, false), keep),
            ((Bound, mac, mini, true, true), bind),
            ((Unbound, mac, mac, true, true), bind),
            ((Mismatch, None, mac, true, true), bind),
            ((Unverified, mac, mac, true, true), bind),
            ((Absent, None, mac, true, true), bind),
            ((Unverified, mac, mac, true, false), cannot),
            ((Absent, None, mac, true, false), cannot),
            ((Bound, mac, mini, true, false), cannot),
            ((Bound, mac, mini, false, true), rebind),
            ((Bound, mac, mini, false, false), rebind),
            ((Unbound, mac, mini, false, true), keep),
            ((Unverified, mac, mini, false, true), keep),
            ((Bound, mac, mac, false, true), keep),
            ((Absent, None, mini, false, true), keep),
        ];
        for ((state, marked, mark, this_asked, machine_read), want) in table {
            assert_eq!(
                bind_plan(state, marked, mark, this_asked, machine_read),
                want,
                "{state:?} {marked:?} {mark:?} {this_asked} {machine_read}"
            );
        }
    }

    #[test]
    fn device_this_writes_the_bound_file_and_reverts_every_allow() {
        use std::os::unix::fs::PermissionsExt;
        let e = two_allows(None);
        let (device, _, _) = bind_this(&e, "demo-mac");
        assert_eq!(
            (device.name.as_str(), mark_text(&e).as_str(), bound_file(&e)),
            ("demo-mac", "demo-mac\n", bound_for("demo-mac"))
        );
        assert_eq!(
            (
                std::fs::metadata(bound_path(&e.cfg))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                allow_count(&e),
                mark_state(&e.cfg, Some("demo-mac"))
            ),
            (0o600, 0, MarkState::Bound)
        );
    }

    #[test]
    fn the_same_name_binds_again_when_not_bound() {
        // 묶이지 않음(묶음 파일 없음)과 어긋남(다른 기계의 묶음)
        for other in [None, Some(OTHER)] {
            let e = two_allows(None);
            write_marker_only(&e.cfg, "demo-mac").unwrap();
            if let Some(machine) = other {
                std::fs::write(
                    bound_path(&e.cfg),
                    format!("machine {}\n", bound_value(machine, "demo-mac")),
                )
                .unwrap();
            }
            let (_, notices, third) = bind_this(&e, "demo-mac");
            assert_eq!(
                (
                    bound_file(&e),
                    allow_count(&e),
                    notices.last().cloned(),
                    third
                ),
                (bound_for("demo-mac"), 0, Some(bound_text(2)), 0),
                "{other:?}"
            );
        }
    }

    #[test]
    fn an_already_bound_same_name_writes_nothing() {
        let e = two_allows(Some("demo-mac"));
        // 손으로 적은 글을 저장한 꼴로 한 번 맞춘다(아무것도 바꾸지 않는 고치기).
        edit_dev(&e, "demo-mini", keep_device()).unwrap();
        let before = (e.text(), mark_text(&e), bound_file(&e));
        let (_, notices, third) = bind_this(&e, "demo-mac");
        assert_eq!(
            (
                (e.text(), mark_text(&e), bound_file(&e)),
                says_bind(&notices),
                third,
                allow_count(&e)
            ),
            (before, false, 0, 2)
        );
    }

    #[test]
    fn moving_this_to_another_device_rewrites_the_bound_file_and_reverts_all() {
        let e = two_allows(Some("demo-mac"));
        let (_, notices, third) = bind_this(&e, "demo-mini");
        assert_eq!(
            (
                mark_text(&e).as_str(),
                bound_file(&e),
                allow_count(&e),
                notices.last().cloned(),
                third
            ),
            (
                "demo-mini\n",
                bound_for("demo-mini"),
                0,
                Some(bound_text(2)),
                0
            )
        );
        assert_ne!(bound_for("demo-mini"), bound_for("demo-mac"));
    }

    #[test]
    fn renaming_this_device_while_bound_rebinds_without_reverting() {
        let e = two_allows(Some("demo-mac"));
        let (device, notices, third) = bind_rename(&e, "demo-mac", "demo-mac-2");
        assert_eq!(
            (device.name.as_str(), mark_text(&e).as_str(), bound_file(&e)),
            ("demo-mac-2", "demo-mac-2\n", bound_for("demo-mac-2"))
        );
        // 묶음을 다시 썼으므로 그 줄은 있고, 되돌린 것이 없어 수는 없다.
        assert_eq!(
            (
                allow_count(&e),
                third,
                mark_state(&e.cfg, Some("demo-mac-2")),
                notices.last().map(String::as_str)
            ),
            (2, 0, MarkState::Bound, Some(BOUND_TEXT))
        );
    }

    #[test]
    fn renaming_this_device_while_unbound_moves_the_marker_only() {
        let e = two_allows(None);
        write_marker_only(&e.cfg, "demo-mac").unwrap();
        let (_, notices, third) = bind_rename(&e, "demo-mac", "demo-mac-2");
        assert_eq!(
            (
                mark_text(&e).as_str(),
                bound_file(&e),
                allow_count(&e),
                third,
                says_bind(&notices)
            ),
            ("demo-mac-2\n", None, 2, 0, false),
            "{notices:?}"
        );
    }

    #[test]
    fn an_unreadable_machine_writes_the_name_only_and_says_so() {
        let e = two_allows(None);
        // 다른 곳에서 온 묶음 파일이 있고, 이 기계는 값을 읽지 못한다.
        std::fs::write(bound_path(&e.cfg), "demo\n").unwrap();
        crate::machine::testing::set(&e.cfg, None);
        let (_, notices, third) = bind_this(&e, "demo-mac");
        assert_eq!(
            (
                mark_text(&e).as_str(),
                bound_file(&e).as_deref(),
                notices.last().map(String::as_str)
            ),
            ("demo-mac\n", Some("demo\n"), Some(NOT_BOUND_TEXT))
        );
        assert_eq!(
            NOT_BOUND_TEXT,
            "이 기계에서는 표시를 묶지 못해 올리기를 쓸 수 없습니다"
        );
        // 묶으며 되돌린 것은 없다: 다른 장비의 올려도 됨은 그대로이고, 셋째 값은 지금처럼 바탕이 달라진 수(이 장비가 된 demo-mac의 하나)다.
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(
            (
                cfg.items[0].update.as_deref(),
                cfg.items[1].update.as_deref(),
                third
            ),
            (None, Some("allow"), 1)
        );
    }

    #[test]
    fn an_unverified_bound_marker_leaves_the_binding_through_the_device_commands() {
        // 묶인 표시에서 이 프로세스만 이 기계의 값을 읽지 못한다(확인 못 함).
        let unverified = || {
            let e = two_allows(Some("demo-mac"));
            // 손으로 적은 글을 저장한 꼴로 한 번 맞춘다(아무것도 바꾸지 않는 고치기).
            edit_dev(&e, "demo-mini", keep_device()).unwrap();
            crate::machine::testing::set(&e.cfg, None);
            assert_eq!(mark_state(&e.cfg, Some("demo-mac")), MarkState::Unverified);
            e
        };
        // 같은 이름으로 이 장비로 정함: 아무것도 쓰지 않고 묶지 못했다고 알리며 올려도 됨은 그대로다.
        let e = unverified();
        let before = (e.text(), mark_text(&e), bound_file(&e));
        let (_, notices, third) = bind_this(&e, "demo-mac");
        assert_eq!(
            (
                (e.text(), mark_text(&e), bound_file(&e)),
                notices.last().map(String::as_str),
                third,
                allow_count(&e)
            ),
            (before, Some(NOT_BOUND_TEXT), 0, 2)
        );
        // 다른 이름으로 이 장비로 정함: 표시만 옮기고 묶음은 옛 이름의 것 그대로다.
        let e = unverified();
        let (_, notices, _) = bind_this(&e, "demo-mini");
        assert_eq!(
            (
                mark_text(&e).as_str(),
                bound_file(&e),
                notices.last().map(String::as_str)
            ),
            ("demo-mini\n", bound_for("demo-mac"), Some(NOT_BOUND_TEXT))
        );
        // 이 장비의 이름 바꾸기: 표시는 새 이름을 따라가고 묶음은 옛 이름의 것 그대로다.
        let e = unverified();
        let (_, notices, third) = bind_rename(&e, "demo-mac", "demo-mac-2");
        assert_eq!(
            (
                mark_text(&e).as_str(),
                bound_file(&e),
                allow_count(&e),
                third,
                says_bind(&notices)
            ),
            ("demo-mac-2\n", bound_for("demo-mac"), 2, 0, false),
            "{notices:?}"
        );
        // 값을 다시 읽을 수 있는 프로세스에서는 옛 이름의 묶음과 새 이름이 어긋난다.
        crate::machine::testing::set(&e.cfg, Some(VALUE));
        assert_eq!(mark_state(&e.cfg, Some("demo-mac-2")), MarkState::Mismatch);
    }

    #[test]
    fn device_add_this_binds() {
        let e = two_allows(Some("demo-mac"));
        let add = || AddDevice {
            name: "demo-new".into(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            this: true,
            ssh: None,
        };
        let (device, notices, third) =
            when_free(|| add_device_noted(&e.cfg, &e.data, add())).unwrap();
        assert_eq!(
            (device.name.as_str(), mark_text(&e).as_str(), bound_file(&e)),
            ("demo-new", "demo-new\n", bound_for("demo-new"))
        );
        assert_eq!(
            (allow_count(&e), notices.last().cloned(), third),
            (0, Some(bound_text(2)), 0)
        );
    }

    #[test]
    fn the_bind_line_carries_the_count_and_the_reverted_line_is_not_repeated() {
        let e = two_allows(None);
        assert_eq!(
            (bound_text(0).as_str(), bound_text(2).as_str()),
            (
                "이 장비 표시를 이 기계에 묶었습니다",
                "이 장비 표시를 이 기계에 묶었습니다 올려도 됨 2개를 껐습니다"
            )
        );
        // 셋째 값이 0이라 명령은 되돌린 수의 줄을 따로 찍지 않는다.
        let (_, notices, third) = bind_this(&e, "demo-mac");
        assert_eq!(
            (
                notices.last().cloned(),
                third,
                notices.iter().filter(|n| n.starts_with(BOUND_TEXT)).count()
            ),
            (Some(bound_text(2)), 0, 1)
        );
        // 되돌릴 것이 없으면 수 없이 한 줄이다.
        let (_, notices, third) = bind_this(&e, "demo-mini");
        assert_eq!(
            (notices.last().map(String::as_str), third),
            (Some(BOUND_TEXT), 0)
        );
    }

    #[test]
    fn a_failed_bound_write_puts_the_marker_and_the_config_back() {
        // 표시가 있던 때(다른 이름)와 없던 때다. 묶음의 자리에는 폴더가 있다.
        for marked in [Some("demo-mini"), None] {
            let e = two_allows(None);
            if let Some(name) = marked {
                write_marker_only(&e.cfg, name).unwrap();
            }
            std::fs::create_dir(bound_path(&e.cfg)).unwrap();
            let before = (
                e.text(),
                std::fs::read_to_string(marker_path(&e.cfg)).ok(),
                config_dir_names(&e),
            );
            let text = bind_fails(&e, "demo-mac");
            assert!(
                text.starts_with(&format!(
                    "이 장비 묶음 파일을 쓸 수 없습니다: {}",
                    bound_path(&e.cfg).display()
                )) && !text.contains("되돌리지 못했습니다"),
                "{text}"
            );
            assert_eq!(
                (
                    (
                        e.text(),
                        std::fs::read_to_string(marker_path(&e.cfg)).ok(),
                        config_dir_names(&e)
                    ),
                    allow_count(&e)
                ),
                (before, 2),
                "{marked:?}"
            );
        }
    }

    #[test]
    fn a_failed_marker_write_leaves_no_bound_file() {
        let e = two_allows(None);
        // 표시의 자리에 폴더가 있다.
        std::fs::create_dir(marker_path(&e.cfg)).unwrap();
        let (before, text) = (e.text(), bind_fails(&e, "demo-mac"));
        assert!(
            text.starts_with("이 장비 표시 파일을 쓸 수 없습니다: "),
            "{text}"
        );
        assert_eq!(
            (e.text(), bound_path(&e.cfg).exists(), allow_count(&e)),
            (before, false, 2)
        );
    }

    // 설정 폴더에 있는 것들의 이름입니다. (이름 순)
    fn config_dir_names(e: &Env) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(e.cfg.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            // 설정 저장의 잠금 파일은 빈 파일이고 설정이 아니다.
            .filter(|name| name != "save.lock")
            .collect();
        names.sort();
        names
    }

    // 표시 파일을 쓰지 못하면(표시 파일 자리가 폴더) 이 장비를 정하는 명령은 오류로 끝나고 설정 파일을 저장하기 전 그대로
    // 되돌립니다. 되돌리지 않으면 정하지 못한 이 장비(회사 장비)로 옮긴 옛 회사 플러그인이 프로그램 항목으로 파일에 남습니다.
    #[test]
    fn a_failed_mark_write_puts_the_config_back() {
        let e = env();
        write_config(&e, KEPT_CORP_CLI, None);
        std::fs::create_dir_all(marker_path(&e.cfg)).unwrap();
        let before = std::fs::read_to_string(&e.cfg).unwrap();
        let kept = Config::load(&e.cfg).unwrap().kept_plugins;
        assert_eq!(kept.len(), 1);
        let unchanged = |context: &str| {
            // 글이 같으면 바이트도 같습니다. (UTF-8이 아니면 읽기가 실패합니다)
            assert_eq!(
                std::fs::read_to_string(&e.cfg).unwrap(),
                before,
                "{context}"
            );
            let cfg = Config::load(&e.cfg).unwrap();
            assert_eq!(cfg.kept_plugins, kept, "{context}");
            assert!(cfg.items.is_empty(), "{context}");
            assert_eq!(cfg.this_device, None, "{context}");
            // 임시 파일도, 마지막 저장 사본도 남지 않습니다.
            assert_eq!(
                config_dir_names(&e),
                ["config.toml", "config.toml.before-version-1", "this-device"],
                "{context}"
            );
            // 넘어오기 전 사본은 되돌리지 않고 남습니다. 처음 저장하기 전의 글 그대로입니다.
            assert_eq!(
                std::fs::read_to_string(e.cfg.with_file_name("config.toml.before-version-1"))
                    .unwrap(),
                before,
                "{context}"
            );
            assert!(marker_path(&e.cfg).is_dir(), "{context}");
        };
        let mark_failure = "이 장비 표시 파일을 쓸 수 없습니다: ";

        // `device this demo-mac`이 부르는 것입니다. (등록한 회사 장비를 이 장비로 정합니다)
        let err = when_free(|| {
            let mark = EditDevice {
                this: true,
                ..keep_device()
            };
            edit_device_noted(&e.cfg, &e.data, "demo-mac", mark)
        })
        .unwrap_err();
        assert!(format!("{err:#}").starts_with(mark_failure), "{err:#}");
        unchanged("device this");

        // 새 회사 장비를 더하며 이 장비로 정할 때도 같습니다.
        let err = add(&e, "demo-new", DeviceKind::Pc, Scope::Company, true).unwrap_err();
        assert!(format!("{err:#}").starts_with(mark_failure), "{err:#}");
        unchanged("device add --this");
    }

    // 설정 파일이 아직 없을 때 표시 파일을 쓰지 못하면, 그 명령이 만든 설정 파일을 지워 없던 그대로 둡니다.
    #[test]
    fn a_failed_mark_write_leaves_no_new_config_file() {
        let e = env();
        std::fs::create_dir_all(marker_path(&e.cfg)).unwrap();
        assert!(!e.cfg.exists());
        let err = when_free(|| {
            let new_this = AddDevice {
                name: "demo-mac".into(),
                kind: DeviceKind::Pc,
                scope: Scope::Company,
                this: true,
                ssh: None,
            };
            add_device_noted(&e.cfg, &e.data, new_this)
        })
        .unwrap_err();
        assert!(
            format!("{err:#}").starts_with("이 장비 표시 파일을 쓸 수 없습니다: "),
            "{err:#}"
        );
        assert!(!e.cfg.exists());
        assert_eq!(config_dir_names(&e), ["this-device"]);
        assert!(Config::load(&e.cfg).unwrap().devices.is_empty());
    }

    // 설정 파일을 되돌리지도 못하면 오류가 표시 파일의 실패와 되돌리지 못한 실패를 함께 말합니다.
    // 되돌렸으면 표시 파일의 오류 그대로입니다.
    #[test]
    fn a_failed_put_back_is_named_together_with_the_mark_failure() {
        let e = env();
        let marker = || anyhow::anyhow!("demo 표시 실패");
        // 설정 폴더가 없어서 되돌려 쓸 수 없습니다.
        let err = put_config_back(&e.cfg, Some("demo = 1\n"), None, marker());
        let text = format!("{err:#}");
        assert!(
            text.starts_with(
                "demo 표시 실패. 설정 파일도 저장하기 전으로 되돌리지 못했습니다: 설정 파일을 쓸 수 없습니다: "
            ),
            "{text}"
        );
        // 지울 파일이 폴더라서 지울 수 없습니다.
        std::fs::create_dir_all(&e.cfg).unwrap();
        let err = put_config_back(&e.cfg, None, None, marker());
        let text = format!("{err:#}");
        assert!(
            text.starts_with(
                "demo 표시 실패. 설정 파일도 저장하기 전으로 되돌리지 못했습니다: 설정 파일을 지울 수 없습니다: "
            ),
            "{text}"
        );
        std::fs::remove_dir(&e.cfg).unwrap();

        // 되돌릴 수 있으면 글 그대로 되돌리고 표시 파일의 오류만 돌려줍니다. 없던 파일은 지우고, 이미 없어도 됩니다.
        std::fs::write(&e.cfg, "demo = 2\n").unwrap();
        let err = put_config_back(&e.cfg, Some("demo = 1\n"), None, marker());
        assert_eq!(format!("{err:#}"), "demo 표시 실패");
        assert_eq!(e.text(), "demo = 1\n");
        let err = put_config_back(&e.cfg, None, None, marker());
        assert_eq!(format!("{err:#}"), "demo 표시 실패");
        assert!(!e.cfg.exists());
        let err = put_config_back(&e.cfg, None, None, marker());
        assert_eq!(format!("{err:#}"), "demo 표시 실패");
    }

    // 표시 파일을 쓰지 못하면 마지막 저장 사본도 저장하기 전 그대로 되돌립니다. 설정 파일만 되돌리면 사본이 저장한 새 글로
    // 남아 둘이 어긋납니다. 번호 줄이 있는 설정이라 넘어오기 전 사본은 생기지 않고, 되돌린 설정은 멈추지 않고 읽힙니다.
    #[test]
    fn a_failed_mark_write_puts_last_saved_back_too() {
        let e = env();
        write_config(&e, &format!("config_version = 1\n{KEPT_CORP_CLI}"), None);
        let last = e.cfg.with_file_name("config.toml.last-saved");
        std::fs::write(&last, "config_version = 1\n# demo\n").unwrap();
        std::fs::create_dir_all(marker_path(&e.cfg)).unwrap();
        let before = e.text();

        let err = when_free(|| {
            let mark = EditDevice {
                this: true,
                ..keep_device()
            };
            edit_device_noted(&e.cfg, &e.data, "demo-mac", mark)
        })
        .unwrap_err();
        assert!(
            format!("{err:#}").starts_with("이 장비 표시 파일을 쓸 수 없습니다: "),
            "{err:#}"
        );
        assert_eq!(e.text(), before);
        assert_eq!(
            std::fs::read_to_string(&last).unwrap(),
            "config_version = 1\n# demo\n"
        );
        assert_eq!(
            config_dir_names(&e),
            ["config.toml", "config.toml.last-saved", "this-device"]
        );
        Config::load(&e.cfg).unwrap();
    }

    // 마지막 저장 사본을 되돌리지 못하면(사본 자리가 폴더) 설정 파일은 저장한 글 그대로 두고 두 실패를 함께 말합니다.
    // 설정 파일만 번호 줄이 없는 옛 글로 돌아가고 사본이 새 글로 남으면 다음 읽기가 멈추기 때문입니다.
    #[test]
    fn a_failed_last_saved_put_back_leaves_the_saved_config() {
        let e = env();
        write_config(&e, "demo = 2\n", None);
        std::fs::create_dir_all(e.cfg.with_file_name("config.toml.last-saved")).unwrap();
        let marker = || anyhow::anyhow!("demo 표시 실패");
        let failed = "demo 표시 실패. 설정 파일도 저장하기 전으로 되돌리지 못했습니다: ";

        // 저장하기 전에 없던 사본이라 지워야 하는데, 폴더라서 지울 수 없습니다.
        let err = put_config_back(&e.cfg, Some("demo = 1\n"), None, marker());
        let text = format!("{err:#}");
        assert!(
            text.starts_with(&format!("{failed}설정 파일 사본을 지울 수 없습니다: ")),
            "{text}"
        );
        assert_eq!(e.text(), "demo = 2\n");
        // 저장하기 전의 사본 글로 되돌려 써야 하는데, 폴더라서 쓸 수 없습니다.
        let err = put_config_back(&e.cfg, Some("demo = 1\n"), Some("demo = 0\n"), marker());
        let text = format!("{err:#}");
        assert!(
            text.starts_with(&format!("{failed}설정 파일 사본을 쓸 수 없습니다: ")),
            "{text}"
        );
        assert_eq!(e.text(), "demo = 2\n");
    }

    // 장비 명령은 설정 파일의 저장이 실패해도 되돌립니다. 설정 폴더에 쓸 수 없어 넘어오기 전 사본부터 쓰지 못하면
    // 아무것도 쓰지 않은 것이라, 되돌릴 때도 같은 글을 다시 쓰지 않아 없던 실패를 덧붙이지 않고 그 오류 그대로 끝납니다.
    #[test]
    fn a_failed_config_save_in_save_devices_is_put_back() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let e = env();
        write_config(&e, KEPT_CORP_CLI, None);
        let folder = e.cfg.parent().unwrap();
        // root는 폴더 권한과 상관없이 쓰므로 이 시험이 볼 것이 없습니다.
        if std::fs::metadata(folder).unwrap().uid() == 0 {
            return;
        }
        drop(crate::save_lock::testing::hold(&e.cfg));
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        let result = when_free(|| {
            let mark = EditDevice {
                this: true,
                ..keep_device()
            };
            edit_device_noted(&e.cfg, &e.data, "demo-mac", mark)
        });
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        let err = result.unwrap_err();
        let text = format!("{err:#}");
        assert!(
            text.starts_with(&format!(
                "설정 파일 사본을 쓸 수 없습니다: {}",
                folder.join("config.toml.before-version-1").display()
            )),
            "{text}"
        );
        assert!(!text.contains("되돌리지 못했습니다"), "{text}");
        assert_eq!(e.text(), KEPT_CORP_CLI);
        assert_eq!(config_dir_names(&e), ["config.toml"]);
    }

    // 손으로 고친 설정에 남은 표시(등록하지 않은 장비를 가리킴)와 같은 이름의 장비를 더하거나 그 이름으로 고치면
    // 그 장비가 이 장비가 되므로, 표시하지 않았어도 지난 장비 결과를 지웁니다. 그래서 점검 잠금 안에서 합니다.
    #[test]
    fn a_device_taking_the_name_of_a_leftover_mark_becomes_this_device() {
        let e = env();
        crate::devices::write_marker(&e.cfg, "demo-mac").unwrap();
        seed_device_results(&e.data, ReportFile::Local, "demo-mac");
        let held = std::fs::File::create(e.data.join("check.lock")).unwrap();
        held.try_lock().unwrap();
        let named = || AddDevice {
            name: "demo-mac".into(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            this: false,
            ssh: None,
        };
        let err = add_device(&e.cfg, &e.data, named()).unwrap_err();
        assert!(matches!(
            err.downcast_ref::<CheckError>(),
            Some(CheckError::Busy)
        ));
        assert!(!e.cfg.exists());
        held.unlock().unwrap();
        drop(held);
        when_free(|| add_device(&e.cfg, &e.data, named())).unwrap();
        assert_eq!(
            Config::load(&e.cfg).unwrap().this_device.as_deref(),
            Some("demo-mac")
        );
        assert!(!has_device_results(&e.data, ReportFile::Local));

        // 이름을 고쳐 남은 표시의 이름이 되어도 같습니다.
        crate::devices::write_marker(&e.cfg, "demo-home").unwrap();
        add(&e, "demo-server", DeviceKind::Server, Scope::Company, false).unwrap();
        // 회사 보고서에 남은 demo-mac(개인 장비이고 이제 이 장비가 아님)의 구역은 남으면 안 되는 구역이라 이 명령이 지웁니다.
        seed_device_results(&e.data, ReportFile::Local, "demo-mac");
        let rename = EditDevice {
            name: Some("demo-home".into()),
            ..keep_device()
        };
        edit_dev(&e, "demo-server", rename).unwrap();
        assert_eq!(
            Config::load(&e.cfg).unwrap().this_device.as_deref(),
            Some("demo-home")
        );
        assert!(!has_device_results(&e.data, ReportFile::Local));
    }

    #[test]
    fn edit_device_is_refused_while_a_check_is_running() {
        let e = env();
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Company, true).unwrap();
        add(&e, "demo-home", DeviceKind::Server, Scope::Personal, false).unwrap();
        seed_device_results(&e.data, ReportFile::Local, "demo-mac");
        let config_before = e.text();
        let mark_before = mark_text(&e);
        let report_before = e.report_text(ReportFile::Local);
        let held = std::fs::File::create(e.data.join("check.lock")).unwrap();
        // 앞의 add(this)가 이 잠금 파일을 잠갔다 풀었습니다. 다른 시험의 자식 프로세스가 잠깐 쥐고 있을 수 있어 기다렸다 겁니다.
        crate::testutil::lock_soon(&held);
        let busy =
            |err: anyhow::Error| matches!(err.downcast_ref::<CheckError>(), Some(CheckError::Busy));

        let mark = EditDevice {
            this: true,
            ..keep_device()
        };
        assert!(busy(
            edit_device(&e.cfg, &e.data, "demo-home", mark).unwrap_err()
        ));
        let rename = EditDevice {
            name: Some("demo-mac-2".into()),
            ..keep_device()
        };
        assert!(busy(
            edit_device(&e.cfg, &e.data, "demo-mac", rename).unwrap_err()
        ));
        let new_this = AddDevice {
            name: "demo-mac-2".into(),
            kind: DeviceKind::Pc,
            scope: Scope::Company,
            this: true,
            ssh: None,
        };
        assert!(busy(add_device(&e.cfg, &e.data, new_this).unwrap_err()));
        assert_eq!(e.text(), config_before);
        assert_eq!(mark_text(&e), mark_before);
        assert_eq!(e.report_text(ReportFile::Local), report_before);

        // 표시하지 않고 더하는 것은 보고서를 건드리지 않으므로 점검 중에도 됩니다.
        // 장비를 지우는 것은 그 장비의 결과를 지우므로 점검 중에는 거절됩니다.
        let other = AddDevice {
            name: "demo-legacy".into(),
            kind: DeviceKind::Server,
            scope: Scope::Company,
            this: false,
            ssh: None,
        };
        add_device(&e.cfg, &e.data, other).unwrap();
        assert_eq!(device_names(&e), ["demo-mac", "demo-home", "demo-legacy"]);
        assert!(busy(
            remove_device(&e.cfg, &e.data, "demo-legacy").unwrap_err()
        ));
        assert_eq!(device_names(&e), ["demo-mac", "demo-home", "demo-legacy"]);
        assert_eq!(mark_text(&e), mark_before);
        assert_eq!(e.report_text(ReportFile::Local), report_before);

        // 잠금이 풀리면 고칠 수 있습니다.
        drop(held);
        let mark = EditDevice {
            this: true,
            ..keep_device()
        };
        edit_dev(&e, "demo-home", mark).unwrap();
        assert_eq!(
            Config::load(&e.cfg).unwrap().this_device.as_deref(),
            Some("demo-home")
        );
    }

    #[test]
    fn remove_device_refuses_this_device_and_a_device_with_projects() {
        let e = env();
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Company, true).unwrap();
        add(&e, "demo-home", DeviceKind::Server, Scope::Personal, false).unwrap();
        add(&e, "demo-legacy", DeviceKind::Server, Scope::Company, false).unwrap();
        deployed_project(&e, "demo-blog", "demo", Scope::Personal, "demo-home").unwrap();
        let before = e.text();

        let err = when_free(|| remove_device(&e.cfg, &e.data, "demo-mac")).unwrap_err();
        assert_eq!(err.to_string(), "이 장비로 정한 장비는 지울 수 없습니다");
        let err = when_free(|| remove_device(&e.cfg, &e.data, "demo-home")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "프로젝트가 떠 있다고 적은 장비라 지울 수 없습니다: demo-blog"
        );
        assert_eq!(e.text(), before);

        when_free(|| remove_device(&e.cfg, &e.data, "demo-legacy")).unwrap();
        assert_eq!(device_names(&e), ["demo-mac", "demo-home"]);
        let err = when_free(|| remove_device(&e.cfg, &e.data, "nope")).unwrap_err();
        assert_eq!(err.to_string(), "장비를 찾을 수 없습니다: nope");
        assert!(
            matches!(err.downcast_ref::<ManageError>(), Some(ManageError::DeviceNotFound(n)) if n == "nope")
        );
    }

    // 규칙에 맞지 않는 ssh 별칭은 더할 때도 고칠 때도 설정 검사의 글로 거절하고, 설정과 보고서를 그대로 둡니다.
    // 앞뒤가 아닌 곳의 공백·탭, 한글, `-`로 시작하는 글은 글자 규칙의 문장이고, `@`와 길이에 걸리면 그 까닭이 덧붙습니다.
    #[test]
    fn an_ill_formed_ssh_alias_is_refused_and_nothing_is_saved() {
        let e = env();
        write_config(&e, THREE_DEVICES, Some("demo-mac"));
        seed_device_results(&e.data, ReportFile::Local, "demo-mini");
        let before = (e.text(), e.report_stamp(ReportFile::Local));
        for alias in ["demo mini", "-demo", "demo\tmini", "데모"] {
            assert_eq!(
                add_ssh(&e, "demo-new", alias).unwrap_err().to_string(),
                "장비 demo-new의 ssh 별칭이 올바르지 않습니다: 영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다.",
                "{alias:?}"
            );
        }
        assert_eq!(
            add_ssh(&e, "demo-new", "demo@").unwrap_err().to_string(),
            "장비 demo-new의 ssh 별칭이 올바르지 않습니다: 영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다. @는 한 번까지이고 맨 앞이나 맨 끝에 올 수 없습니다."
        );
        assert_eq!(
            add_ssh(&e, "demo-new", &"a".repeat(256))
                .unwrap_err()
                .to_string(),
            "장비 demo-new의 ssh 별칭이 올바르지 않습니다: 영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다. 255글자까지입니다."
        );
        assert_eq!(
            edit_dev(&e, "demo-mini", ssh_edit(Some("demo mini")))
                .unwrap_err()
                .to_string(),
            "장비 demo-mini의 ssh 별칭이 올바르지 않습니다: 영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다."
        );
        assert_eq!((e.text(), e.report_stamp(ReportFile::Local)), before);
    }

    // 명령이 끝났을 때 이 장비가 될 장비에 비지 않은 ssh 별칭을 적으면 거절합니다. 빈 글은 적지 않은 것이라 받습니다.
    // 지우는 것(--no-ssh)은 이 장비에도 됩니다. 이 장비로 정할 때 그 장비에 이미 적힌 별칭은 그대로 둡니다.
    #[test]
    fn this_device_takes_no_ssh_alias_but_no_ssh_is_allowed() {
        let refusal = "이 장비에는 ssh 별칭을 적지 않습니다";
        let e = env();
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Company, true).unwrap();
        let added = e.text();
        assert_eq!(
            edit_dev(&e, "demo-mac", ssh_edit(Some("demo-mini")))
                .unwrap_err()
                .to_string(),
            refusal
        );
        let new_this = when_free(|| {
            add_device(
                &e.cfg,
                &e.data,
                AddDevice {
                    name: "demo-mini".into(),
                    kind: DeviceKind::Pc,
                    scope: Scope::Company,
                    this: true,
                    ssh: Some("demo-mini".into()),
                },
            )
        });
        assert_eq!(new_this.unwrap_err().to_string(), refusal);
        assert_eq!(mark_text(&e), "demo-mac\n");
        edit_dev(&e, "demo-mac", ssh_edit(Some("  "))).unwrap();
        assert_eq!(e.text(), added);

        // 이 장비에 별칭이 적힌 설정이어도 지울 수 있고, 이 장비로 남으므로 그 구역은 지우지 않습니다.
        let e = env();
        write_config(&e, &mac_alias(), Some("demo-mac"));
        seed_device_results(&e.data, ReportFile::Local, "demo-mac");
        edit_dev(&e, "demo-mac", ssh_edit(None)).unwrap();
        let devices = || Config::load(&e.cfg).unwrap().devices;
        assert_eq!(devices()[0].ssh, None);
        assert_eq!(
            left_in(&e.data, ReportFile::Local),
            ["demo-mac 구역", "demo-mac 프로그램 결과"]
        );
        let mark = EditDevice {
            this: true,
            ..keep_device()
        };
        edit_dev(&e, "demo-mini", mark).unwrap();
        assert_eq!(mark_text(&e), "demo-mini\n");
        assert_eq!(devices()[1].ssh.as_deref(), Some("demo-mini"));
        assert_eq!(
            edit_dev(&e, "demo-mini", ssh_edit(Some("demo-mini")))
                .unwrap_err()
                .to_string(),
            refusal
        );
    }

    // 장비 이름을 고치면 그 장비를 적은 항목(device)과 표시가 새 이름을 따라갑니다. 수용 목록의 결과 이름은 그대로 둡니다.
    #[test]
    fn renaming_a_device_takes_its_items_along_and_leaves_the_accepted_list() {
        let e = env();
        let text = format!(
            "{THREE_DEVICES}\n[[accepted]]\nid = \"program.eol:demo-mac/node\"\nreason = \"demo\"\n"
        );
        write_config(&e, &text, Some("demo-mac"));
        let item_devices = || -> Vec<String> {
            let cfg = Config::load(&e.cfg).unwrap();
            cfg.items
                .into_iter()
                .map(|i| i.device.unwrap_or_default())
                .collect()
        };
        let rename = |name: &str| EditDevice {
            name: Some(name.into()),
            ..keep_device()
        };
        edit_dev(&e, "demo-mac", rename("demo-mac-2")).unwrap();
        assert_eq!(
            item_devices(),
            ["demo-mac-2", "demo-mac-2", "demo-mini", "demo-server"]
        );
        assert_eq!(mark_text(&e), "demo-mac-2\n");
        edit_dev(&e, "demo-mini", rename("demo-mini-2")).unwrap();
        assert_eq!(
            item_devices(),
            ["demo-mac-2", "demo-mac-2", "demo-mini-2", "demo-server"]
        );
        let accepted: Vec<String> = Config::load(&e.cfg)
            .unwrap()
            .accepted
            .into_iter()
            .map(|a| a.id)
            .collect();
        assert_eq!(accepted, ["program.eol:demo-mac/node"]);
    }

    // 다른 장비의 이름이나 구분을 고치면 그 장비의 지난 결과(구역, 프로그램 결과, 플러그인 줄과 결과)를 두 보고서에서 지웁니다.
    // 이 장비의 것은 남습니다.
    #[test]
    fn renaming_another_device_purges_its_section_and_plugin_rows() {
        let e = env();
        write_config(&e, THREE_DEVICES, Some("demo-mac"));
        for device in ["demo-mac", "demo-mini"] {
            seed_device_results(&e.data, ReportFile::Local, device);
            seed_plugin_row(&e.data, ReportFile::Local, device);
        }
        seed_device_results(&e.data, ReportFile::Personal, "demo-server");
        let mac = [
            "demo-mac 구역",
            "demo-mac 프로그램 결과",
            "demo-mac 플러그인 결과",
            "demo-mac 플러그인 줄",
        ];
        let rename = EditDevice {
            name: Some("demo-mini-2".into()),
            ..keep_device()
        };
        edit_dev(&e, "demo-mini", rename).unwrap();
        assert_eq!(left_in(&e.data, ReportFile::Local), mac);
        assert_eq!(
            left_in(&e.data, ReportFile::Personal),
            ["demo-server 구역", "demo-server 프로그램 결과"]
        );
        let to_company = EditDevice {
            scope: Some(Scope::Company),
            ..keep_device()
        };
        edit_dev(&e, "demo-server", to_company).unwrap();
        assert_eq!(left_in(&e.data, ReportFile::Personal), Vec::<String>::new());
        assert_eq!(left_in(&e.data, ReportFile::Local), mac);
    }

    // 다른 장비의 ssh 별칭을 다른 값으로 바꾸거나 지우면 그 장비의 구역과 결과를 지웁니다. (다른 기계의 것일 수 있습니다)
    // 앞뒤 공백만 다르거나 빈 글이면 별칭이 그대로라 지우지 않습니다.
    #[test]
    fn changing_or_clearing_the_ssh_alias_purges_that_devices_section() {
        let e = env();
        write_config(&e, THREE_DEVICES, Some("demo-mac"));
        seed_device_results(&e.data, ReportFile::Local, "demo-mac");
        seed_device_results(&e.data, ReportFile::Local, "demo-mini");
        seed_device_results(&e.data, ReportFile::Personal, "demo-server");
        let mac = ["demo-mac 구역", "demo-mac 프로그램 결과"];
        let devices = || Config::load(&e.cfg).unwrap().devices;
        for same in [" demo-mini ", ""] {
            edit_dev(&e, "demo-mini", ssh_edit(Some(same))).unwrap();
            assert_eq!(
                left_in(&e.data, ReportFile::Local),
                [
                    "demo-mac 구역",
                    "demo-mac 프로그램 결과",
                    "demo-mini 구역",
                    "demo-mini 프로그램 결과"
                ],
                "{same:?}"
            );
        }
        edit_dev(&e, "demo-mini", ssh_edit(Some("demo-alias"))).unwrap();
        assert_eq!(left_in(&e.data, ReportFile::Local), mac);
        assert_eq!(devices()[1].ssh.as_deref(), Some("demo-alias"));

        seed_device_results(&e.data, ReportFile::Local, "demo-mini");
        edit_dev(&e, "demo-mini", ssh_edit(None)).unwrap();
        assert_eq!(left_in(&e.data, ReportFile::Local), mac);
        assert_eq!(devices()[1].ssh, None);
        assert_eq!(
            left_in(&e.data, ReportFile::Personal),
            ["demo-server 구역", "demo-server 프로그램 결과"]
        );

        // 이 장비가 되면서 별칭을 지워도 그 구역은 남습니다. 명령이 끝났을 때 이 장비인 장비의 별칭은 쓰지 않습니다.
        edit_dev(
            &e,
            "demo-server",
            EditDevice {
                this: true,
                ..ssh_edit(None)
            },
        )
        .unwrap();
        assert_eq!(
            left_in(&e.data, ReportFile::Personal),
            ["demo-server 구역", "demo-server 프로그램 결과"]
        );
    }

    // 이 장비 표시를 옮기면 이 장비가 아니게 된 장비의 플러그인 줄과 결과를 지웁니다. 그 장비의 구역은 ssh 별칭과
    // 프로그램 항목이 있어(PC라 떠 있는 것은 읽지 않습니다) 다른 장비로 읽을 수 있을 때만 남습니다. 새 이 장비의 구역은 그대로 남습니다.
    #[test]
    fn moving_this_device_keeps_the_old_section_only_with_an_alias_and_programs() {
        let mini = ["demo-mini 구역", "demo-mini 프로그램 결과"];
        let cases = [
            (THREE_DEVICES.to_string(), mini.to_vec()),
            (
                mac_alias(),
                [["demo-mac 구역", "demo-mac 프로그램 결과"], mini].concat(),
            ),
        ];
        for (config, left) in cases {
            let e = env();
            write_config(&e, &config, Some("demo-mac"));
            seed_device_results(&e.data, ReportFile::Local, "demo-mac");
            seed_plugin_row(&e.data, ReportFile::Local, "demo-mac");
            seed_device_results(&e.data, ReportFile::Local, "demo-mini");
            let mark = EditDevice {
                this: true,
                ..keep_device()
            };
            edit_dev(&e, "demo-mini", mark).unwrap();
            assert_eq!(mark_text(&e), "demo-mini\n");
            assert_eq!(left_in(&e.data, ReportFile::Local), left);
        }
    }

    // 이 장비 표시가 별칭이 있는 개인 서버를 떠나면 그 서버는 프로그램 항목이 없어도 떠 있는 것을 읽는 장비라 구역이 남습니다.
    // 그 서버에 없는 프로그램의 결과는 남는 장비의 목록대로 지웁니다. 별칭이 없으면 다른 장비로 읽지 않으므로 구역째 지웁니다.
    #[test]
    fn moving_this_device_away_from_a_personal_server_keeps_its_section() {
        let server = "config_version = 1\n\n[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n\n[[devices]]\nname = \"demo-server\"\nkind = \"server\"\nscope = \"personal\"\n";
        let cases = [
            (
                format!("{server}ssh = \"demo-server\"\n"),
                vec!["demo-server 구역"],
            ),
            (server.to_string(), Vec::new()),
        ];
        for (config, left) in cases {
            let e = env();
            write_config(&e, &config, Some("demo-server"));
            seed_device_results(&e.data, ReportFile::Personal, "demo-server");
            let mark = EditDevice {
                this: true,
                ..keep_device()
            };
            edit_dev(&e, "demo-mac", mark).unwrap();
            assert_eq!(mark_text(&e), "demo-mac\n");
            assert_eq!(left_in(&e.data, ReportFile::Personal), left);
        }
    }

    // 항목을 등록한 장비는 지우지 않고, 그 장비의 항목을 설정 순서로 모두 말합니다.
    // 거절은 이 장비 → 떠 있는 프로젝트 → 항목의 차례로 보고, 설정과 보고서를 그대로 둡니다.
    #[test]
    fn a_device_with_items_is_not_removed_and_the_items_are_listed() {
        let e = env();
        let text = format!(
            "{THREE_DEVICES}\n[[items]]\ndevice = \"demo-mini\"\nkind = \"program\"\nname = \"demo-cli\"\n\n[[projects]]\nname = \"demo-blog\"\nscope = \"personal\"\npath = \"~/code/demo-blog\"\ndeployed = \"demo-server\"\n"
        );
        write_config(&e, &text, Some("demo-mac"));
        seed_device_results(&e.data, ReportFile::Local, "demo-mini");
        let report = e.report_text(ReportFile::Local);
        let refused = |name: &str| {
            when_free(|| remove_device(&e.cfg, &e.data, name))
                .unwrap_err()
                .to_string()
        };
        assert_eq!(
            refused("demo-mac"),
            "이 장비로 정한 장비는 지울 수 없습니다"
        );
        assert_eq!(
            refused("demo-server"),
            "프로젝트가 떠 있다고 적은 장비라 지울 수 없습니다: demo-blog"
        );
        assert_eq!(
            refused("demo-mini"),
            "항목을 등록한 장비라 지울 수 없습니다. 먼저 항목을 지우세요: 프로그램 node, 프로그램 demo-cli"
        );
        assert_eq!(e.text(), text);
        assert_eq!(e.report_text(ReportFile::Local), report);
    }

    // 장비를 지우는 일은 그 장비의 결과를 지우므로 점검 잠금 안에서 합니다. 점검이 돌고 있으면 없는 이름도 Busy이고
    // 아무것도 바꾸지 않습니다.
    #[test]
    fn remove_device_is_refused_while_a_check_is_running() {
        let e = env();
        write_config(&e, MAC_AND_EMPTY_MINI, Some("demo-mac"));
        seed_device_results(&e.data, ReportFile::Local, "demo-mini");
        let before = (e.text(), e.report_text(ReportFile::Local));
        let held = std::fs::File::create(e.data.join("check.lock")).unwrap();
        crate::testutil::lock_soon(&held);
        for name in ["demo-mini", "nope"] {
            let err = remove_device(&e.cfg, &e.data, name).unwrap_err();
            assert!(
                matches!(err.downcast_ref::<CheckError>(), Some(CheckError::Busy)),
                "{name}: {err:#}"
            );
        }
        assert_eq!((e.text(), e.report_text(ReportFile::Local)), before);
        drop(held);
        when_free(|| remove_device(&e.cfg, &e.data, "demo-mini")).unwrap();
        assert_eq!(device_names(&e), ["demo-mac"]);
    }

    // 다른 장비를 지우면 두 보고서에서 그 장비의 구역과 결과도 바로 지웁니다. 이 장비의 것은 남습니다.
    #[test]
    fn removing_a_device_drops_its_section() {
        let e = env();
        write_config(&e, MAC_AND_EMPTY_MINI, Some("demo-mac"));
        seed_device_results(&e.data, ReportFile::Local, "demo-mac");
        seed_device_results(&e.data, ReportFile::Local, "demo-mini");
        when_free(|| remove_device(&e.cfg, &e.data, "demo-mini")).unwrap();
        assert_eq!(device_names(&e), ["demo-mac"]);
        assert_eq!(
            left_in(&e.data, ReportFile::Local),
            ["demo-mac 구역", "demo-mac 프로그램 결과"]
        );
    }

    #[test]
    fn a_projects_deployed_is_checked_on_add_and_edit() {
        let e = env();
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Company, false).unwrap();
        add(&e, "demo-home", DeviceKind::Server, Scope::Personal, false).unwrap();
        add(&e, "demo-legacy", DeviceKind::Server, Scope::Company, false).unwrap();
        let before = e.text();
        let refused = |deployed: &str| {
            deployed_project(&e, "demo-api", "demo-api", Scope::Company, deployed)
                .unwrap_err()
                .to_string()
        };
        assert_eq!(refused("nope"), "등록하지 않은 장비입니다: nope");
        assert_eq!(refused("demo-mac"), "서버가 아닌 장비입니다: demo-mac");
        assert_eq!(
            refused("demo-home"),
            "구분이 다른 서버입니다: demo-home (개인 서버, 회사 프로젝트)"
        );
        assert_eq!(e.text(), before);

        let in_container =
            deployed_project(&e, "demo-api", "demo-api", Scope::Company, " container ").unwrap();
        assert_eq!(in_container.deployed.as_deref(), Some("container"));
        let on_legacy =
            deployed_project(&e, "demo-app", "demo-app", Scope::Company, "demo-legacy").unwrap();
        assert_eq!(on_legacy.deployed.as_deref(), Some("demo-legacy"));
        // 빈 글은 적지 않은 것입니다.
        let blank = deployed_project(&e, "demo-docs", "demo-docs", Scope::Company, " ").unwrap();
        assert_eq!(blank.deployed, None);

        let clear = EditProject {
            deployed: Some(None),
            ..no_change()
        };
        assert_eq!(e.edit("demo-api", clear).unwrap().deployed, None);
        assert_eq!(Config::load(&e.cfg).unwrap().projects[0].deployed, None);

        // 고칠 때도 같은 검사입니다. 구분을 고쳐 떠 있는 서버와 어긋나도 걸립니다.
        // (개인으로 바꾸려면 원격 주인 검사도 통과해야 하므로 원격이 없는 폴더로 등록해 두었습니다)
        let before = e.text();
        let unknown = EditProject {
            deployed: Some(Some("nope".into())),
            ..no_change()
        };
        let err = e.edit("demo-api", unknown).unwrap_err();
        assert_eq!(err.to_string(), "등록하지 않은 장비입니다: nope");
        let to_personal = EditProject {
            scope: Some(Scope::Personal),
            ..no_change()
        };
        let err = e.edit("demo-app", to_personal).unwrap_err();
        assert_eq!(
            err.to_string(),
            "구분이 다른 서버입니다: demo-legacy (회사 서버, 개인 프로젝트)"
        );
        assert_eq!(e.text(), before);
    }

    #[test]
    fn changing_only_deployed_keeps_the_projects_results() {
        let e = env();
        add(&e, "demo-legacy", DeviceKind::Server, Scope::Company, false).unwrap();
        let added = e.add(folder("~/code/demo", Scope::Company)).unwrap();
        e.write_rows(&added);
        let local_before = e.report_text(ReportFile::Local);
        assert_eq!(e.row_names(), ["demo"]);
        for deployed in [Some("demo-legacy"), Some("container"), None] {
            let req = EditProject {
                deployed: Some(deployed.map(str::to_string)),
                ..no_change()
            };
            let edited = e.edit("demo", req).unwrap();
            assert_eq!(edited.deployed.as_deref(), deployed);
            assert_eq!(e.row_names(), ["demo"]);
            assert_eq!(e.report_text(ReportFile::Local), local_before);
        }
    }

    // 개인 보고서(personal.json)에 그 서버의 구역(seed_device_results의 것)을 심고, 그 구역의 deploy 칸에 이어진 줄(rows)과
    // 후보 줄(unregistered)을, 결과에 줄마다 deploy.mismatch:<서버>/<프로젝트>(host는 서버, project는 프로젝트)를 더해 씁니다.
    fn seed_deploy(
        data: &Path,
        server: &str,
        rows: &[&str],
        unregistered: Vec<crate::report::UnregisteredDeploy>,
    ) {
        use crate::report::tests::{deploy_result, linked, section};
        seed_device_results(data, ReportFile::Personal, server);
        let mut report = read_report(data, ReportFile::Personal).unwrap().unwrap();
        let mut deploy = section(rows.iter().copied().map(linked).collect());
        deploy.unregistered = unregistered;
        if let Some(found) = report.devices.iter_mut().find(|d| d.name == server) {
            found.deploy = Some(deploy);
        }
        report.findings.extend(
            rows.iter()
                .map(|p| deploy_result(&format!("deploy.mismatch:{server}/{p}"), p)),
        );
        write_report(data, &report).unwrap();
    }

    // 개인 보고서의 떠 있는 것입니다. 구역마다 줄은 "<구역>: <프로젝트>", 후보 줄은 "<구역> 후보: <이름>"이고(보고서 차례),
    // 그 뒤에 deploy.* 결과의 이름이 정렬되어 옵니다.
    fn deploy_left(data: &Path) -> Vec<String> {
        let report = read_report(data, ReportFile::Personal).unwrap().unwrap();
        let mut left = Vec::new();
        for d in &report.devices {
            if let Some(deploy) = &d.deploy {
                left.extend(
                    deploy
                        .projects
                        .iter()
                        .map(|p| format!("{}: {}", d.name, p.name)),
                );
                left.extend(
                    deploy
                        .unregistered
                        .iter()
                        .map(|u| format!("{} 후보: {}", d.name, u.name)),
                );
            }
        }
        let mut ids: Vec<String> = report
            .findings
            .iter()
            .filter(|f| f.id.starts_with("deploy."))
            .map(|f| f.id.clone())
            .collect();
        ids.sort();
        left.extend(ids);
        left
    }

    // 떠 있는 곳만 다른 서버로, container로, 없음으로 바꿔도 옛 서버의 그 프로젝트 줄과 deploy.* 결과가 바로 사라집니다.
    // 서버의 구역과 프로그램 결과, 다른 프로젝트의 줄과 결과는 남습니다.
    #[test]
    fn changing_only_deployed_purges_the_old_servers_row_and_results() {
        let e = env();
        write_config(&e, THREE_DEVICES, Some("demo-mac"));
        add(&e, "demo-home", DeviceKind::Server, Scope::Personal, false).unwrap();
        deployed_project(&e, "demo-blog", "demo-blog", Scope::Personal, "demo-server").unwrap();
        deployed_project(&e, "demo-shop", "demo-shop", Scope::Personal, "demo-server").unwrap();
        let move_to = |deployed: Option<&str>| EditProject {
            deployed: Some(deployed.map(str::to_string)),
            ..no_change()
        };
        for deployed in [Some("demo-home"), Some("container"), None] {
            e.edit("demo-blog", move_to(Some("demo-server"))).unwrap();
            seed_deploy(&e.data, "demo-server", &["demo-blog", "demo-shop"], vec![]);
            assert_eq!(
                deploy_left(&e.data),
                [
                    "demo-server: demo-blog",
                    "demo-server: demo-shop",
                    "deploy.mismatch:demo-server/demo-blog",
                    "deploy.mismatch:demo-server/demo-shop"
                ]
            );
            let edited = e.edit("demo-blog", move_to(deployed)).unwrap();
            assert_eq!(edited.deployed.as_deref(), deployed);
            assert_eq!(
                deploy_left(&e.data),
                [
                    "demo-server: demo-shop",
                    "deploy.mismatch:demo-server/demo-shop"
                ],
                "{deployed:?}"
            );
            assert_eq!(
                e.sections_in(ReportFile::Personal),
                [("demo-server".to_string(), vec!["node".to_string()])],
                "{deployed:?}"
            );
            assert_eq!(
                e.ids_in(ReportFile::Personal),
                [
                    "deploy.mismatch:demo-server/demo-shop",
                    "program.outdated:demo-server/node"
                ],
                "{deployed:?}"
            );
        }
    }

    // 종류만 고치면 보고서는 그대로입니다. 설정을 손으로 고친 뒤처럼 보고서에 남은 demo-blog의 줄(demo-server)이 설정의
    // 떠 있는 곳(demo-home)과 어긋나 있어도, 그 줄과 deploy.* 결과는 다음 점검이 맞출 때까지 남습니다.
    #[test]
    fn changing_only_the_kind_leaves_the_deploy_row_until_the_next_check() {
        let e = env();
        write_config(&e, THREE_DEVICES, Some("demo-mac"));
        add(&e, "demo-home", DeviceKind::Server, Scope::Personal, false).unwrap();
        deployed_project(&e, "demo-blog", "demo-blog", Scope::Personal, "demo-home").unwrap();
        seed_deploy(&e.data, "demo-server", &["demo-blog"], vec![]);
        let before = [
            "demo-server: demo-blog",
            "deploy.mismatch:demo-server/demo-blog",
        ];
        assert_eq!(deploy_left(&e.data), before);
        let req = EditProject {
            kind: Some(Some(ProjectKind::Service)),
            ..no_change()
        };
        let edited = e.edit("demo-blog", req).unwrap();
        assert_eq!(edited.kind, Some(ProjectKind::Service));
        assert_eq!(deploy_left(&e.data), before);
    }

    // [Q1] 떠 있는 곳을 이 서버로 적으면 그 프로젝트를 같은 저장소로 가리키던 후보 줄이 바로 빠집니다. 다른 후보 줄과 구역은 남습니다.
    #[test]
    fn writing_deployed_drops_the_candidate_rows_naming_that_project() {
        use crate::report::tests::candidate;
        let e = env();
        write_config(&e, THREE_DEVICES, Some("demo-mac"));
        deployed_project(&e, "demo-blog", "demo-blog", Scope::Personal, "container").unwrap();
        let candidates = vec![
            candidate("demo-blog-stack", &["demo-blog"]),
            candidate("demo-tools-stack", &["demo-tools"]),
        ];
        seed_deploy(&e.data, "demo-server", &[], candidates);
        assert_eq!(
            deploy_left(&e.data),
            [
                "demo-server 후보: demo-blog-stack",
                "demo-server 후보: demo-tools-stack"
            ]
        );
        let req = EditProject {
            deployed: Some(Some("demo-server".into())),
            ..no_change()
        };
        e.edit("demo-blog", req).unwrap();
        assert_eq!(deploy_left(&e.data), ["demo-server 후보: demo-tools-stack"]);
        assert_eq!(
            e.sections_in(ReportFile::Personal),
            [("demo-server".to_string(), vec!["node".to_string()])]
        );
    }

    // 임시 폴더에 "원격"(bare 저장소)과 씨앗 저장소(seed)를 만들고, 씨앗의 main을 원격으로 보냅니다.
    fn remote_repo() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        git_cmd(
            t.path(),
            &["init", "-q", "--bare", "-b", "main", "remote.git"],
        );
        let seed = t.path().join("seed");
        std::fs::create_dir(&seed).unwrap();
        git_cmd(&seed, &["init", "-q"]);
        commit_file(&seed, "requirements.txt", "flask==3.0.0\n");
        git_cmd(&seed, &["push", "-q", "../remote.git", "main"]);
        t
    }

    // 원격을 name 폴더로 복제하고 그 경로를 돌려줍니다. 복제할 때 원격에 있던 가지는 받아 둔 것입니다.
    fn clone_of(t: &Path, name: &str) -> std::path::PathBuf {
        git_cmd(t, &["clone", "-q", "remote.git", name]);
        t.join(name)
    }

    // 원격에 가지 branch를 main에서 만들어 보냅니다. (복제본은 받아 오기 전까지 모릅니다)
    fn push_branch(t: &Path, branch: &str) {
        let seed = t.join("seed");
        git_cmd(&seed, &["checkout", "-q", "-b", branch, "main"]);
        commit_file(&seed, &format!("{branch}.txt"), branch);
        git_cmd(&seed, &["push", "-q", "../remote.git", branch]);
        git_cmd(&seed, &["checkout", "-q", "main"]);
    }

    fn with_base(path: &Path, base: &str) -> AddProject {
        AddProject {
            base: Some(base.to_string()),
            ..folder(path.to_str().unwrap(), Scope::Company)
        }
    }

    fn set_base(base: Option<&str>) -> EditProject {
        EditProject {
            base: Some(base.map(str::to_string)),
            ..no_change()
        }
    }

    #[test]
    fn a_base_is_saved_only_when_it_can_be_read() {
        let e = env();
        let t = remote_repo();
        let work = clone_of(t.path(), "work");
        let refused = |req: AddProject| format!("{:#}", e.add(req).unwrap_err());

        // 받아 둔 가지가 아니거나 이름을 쓸 수 없으면 거절하고, 설정은 그대로입니다.
        assert_eq!(
            refused(with_base(&work, "nope")),
            "받아 둔 가지가 없습니다: nope. 그 폴더에서 git fetch를 한 뒤 다시 하세요"
        );
        assert_eq!(
            refused(with_base(&work, "--x")),
            "가지 이름으로 쓸 수 없는 글자가 있습니다"
        );
        assert!(!e.cfg.exists(), "{}", e.text());

        // git이 아닌 폴더, 원격 없는 저장소.
        let plain = e.home.join("code/demo");
        assert_eq!(
            refused(with_base(&plain, "main")),
            "git 저장소가 아닌 폴더에는 기준 가지를 적을 수 없습니다"
        );
        let solo = e.repo("code/solo", &[]);
        commit_file(&solo, "a.txt", "1");
        assert_eq!(
            refused(with_base(&solo, "nope")),
            "그 이름의 가지가 없습니다: nope"
        );
        assert!(!e.cfg.exists(), "{}", e.text());

        // 하위 폴더가 그 가지에 없으면 거절합니다.
        // (복제본에서만 커밋한 폴더라 원격의 main에는 없습니다)
        commit_all(&work, &[("web/a.txt", "1")]);
        let sub = work.join("web");
        assert_eq!(
            refused(with_base(&sub, "main")),
            "기준 가지에 이 폴더가 없습니다: main"
        );
        assert!(!e.cfg.exists(), "{}", e.text());

        // 읽히는 가지는 저장됩니다. 앞뒤 공백은 뗍니다. 원격 없는 저장소는 이 저장소의 가지입니다.
        let added = e.add(with_base(&work, " main ")).unwrap();
        assert_eq!(added.base.as_deref(), Some("main"));
        assert_eq!(Config::load(&e.cfg).unwrap().projects, vec![added]);
        let local = e.add(with_base(&solo, "main")).unwrap();
        assert_eq!(local.base.as_deref(), Some("main"));
        // 빈 글은 적지 않은 것입니다.
        let blank = AddProject {
            base: Some(" ".to_string()),
            ..folder(plain.to_str().unwrap(), Scope::Company)
        };
        assert_eq!(e.add(blank).unwrap().base, None);

        // 폴더 없이 원격만으로 등록할 때는 읽어 볼 곳이 없어 그대로 저장합니다.
        let lib = AddProject {
            path: None,
            remote: Some("git@example.com:demo/lib.git".to_string()),
            name: Some("lib".to_string()),
            base: Some("anything".to_string()),
            ..folder("", Scope::Company)
        };
        assert_eq!(e.add(lib).unwrap().base.as_deref(), Some("anything"));
        // 이름은 폴더가 없어도 가려 냅니다.
        let bad = AddProject {
            path: None,
            remote: Some("git@example.com:demo/lib2.git".to_string()),
            name: Some("lib2".to_string()),
            base: Some("a b".to_string()),
            ..folder("", Scope::Company)
        };
        assert_eq!(refused(bad), "가지 이름으로 쓸 수 없는 글자가 있습니다");
    }

    // `origin/main`처럼 원격 이름을 붙여 적으면, 받아 와도 읽히지 않으므로 원격 이름을 빼라고 알립니다.
    #[test]
    fn a_base_written_with_the_remote_name_is_refused_with_advice() {
        let e = env();
        let t = remote_repo();
        let work = clone_of(t.path(), "work");
        let refused = |req: AddProject| format!("{:#}", e.add(req).unwrap_err());

        assert_eq!(
            refused(with_base(&work, "origin/main")),
            "원격 이름은 빼고 가지 이름만 적으세요: main"
        );
        assert!(!e.cfg.exists(), "{}", e.text());
        // 떼어도 읽히지 않거나, 앞부분이 이 저장소의 원격이 아니면 지금 글 그대로입니다.
        assert_eq!(
            refused(with_base(&work, "origin/nope")),
            "받아 둔 가지가 없습니다: origin/nope. 그 폴더에서 git fetch를 한 뒤 다시 하세요"
        );
        assert_eq!(
            refused(with_base(&work, "upstream/main")),
            "받아 둔 가지가 없습니다: upstream/main. 그 폴더에서 git fetch를 한 뒤 다시 하세요"
        );
        assert!(!e.cfg.exists(), "{}", e.text());

        // 고칠 때도 같고, 설정은 그대로입니다.
        e.add(folder(work.to_str().unwrap(), Scope::Company))
            .unwrap();
        let before = e.text();
        let err = e.edit("work", set_base(Some("origin/main"))).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "원격 이름은 빼고 가지 이름만 적으세요: main"
        );
        assert_eq!(e.text(), before);
        assert_eq!(Config::load(&e.cfg).unwrap().projects[0].base, None);
    }

    #[test]
    fn changing_or_clearing_the_base_purges_the_projects_results_at_once() {
        let e = env();
        let t = remote_repo();
        push_branch(t.path(), "release");
        let work = clone_of(t.path(), "work");
        let added = e
            .add(folder(work.to_str().unwrap(), Scope::Company))
            .unwrap();
        e.write_rows(&added);
        assert_eq!(e.row_names(), ["work"]);

        // 기준 가지를 새로 적으면 지난 결과가 사라집니다.
        let set = e.edit("work", set_base(Some("release"))).unwrap();
        assert_eq!(set.base.as_deref(), Some("release"));
        assert!(e.row_names().is_empty(), "{:?}", e.row_names());

        // 같은 값으로 고치면 그대로입니다.
        e.write_rows(&set);
        let same = e.edit("work", set_base(Some(" release "))).unwrap();
        assert_eq!(same.base.as_deref(), Some("release"));
        assert_eq!(e.row_names(), ["work"]);

        // 다른 가지로 고치면 사라집니다.
        let changed = e.edit("work", set_base(Some("main"))).unwrap();
        assert_eq!(changed.base.as_deref(), Some("main"));
        assert!(e.row_names().is_empty(), "{:?}", e.row_names());

        // 지워도 사라집니다.
        e.write_rows(&changed);
        assert_eq!(e.row_names(), ["work"]);
        let cleared = e.edit("work", set_base(None)).unwrap();
        assert_eq!(cleared.base, None);
        assert!(e.row_names().is_empty(), "{:?}", e.row_names());
        assert_eq!(Config::load(&e.cfg).unwrap().projects[0].base, None);

        // 적지 않은 것을 다시 지워도 그대로입니다.
        e.write_rows(&cleared);
        e.edit("work", set_base(None)).unwrap();
        assert_eq!(e.row_names(), ["work"]);
    }

    #[test]
    fn a_refused_base_edit_keeps_the_config_and_the_results() {
        let e = env();
        let t = remote_repo();
        let work = clone_of(t.path(), "work");
        let added = e
            .add(folder(work.to_str().unwrap(), Scope::Company))
            .unwrap();
        e.write_rows(&added);
        let config_before = e.text();
        let local_before = e.report_text(ReportFile::Local);

        let err = e.edit("work", set_base(Some("nope"))).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "받아 둔 가지가 없습니다: nope. 그 폴더에서 git fetch를 한 뒤 다시 하세요"
        );
        let err = e.edit("work", set_base(Some("a:b"))).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "가지 이름으로 쓸 수 없는 글자가 있습니다"
        );
        let err = e.edit("work", set_base(Some("-x"))).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "가지 이름으로 쓸 수 없는 글자가 있습니다"
        );
        assert_eq!(e.text(), config_before);
        assert_eq!(e.report_text(ReportFile::Local), local_before);
        assert_eq!(e.row_names(), ["work"]);
    }

    #[test]
    fn unrelated_edits_do_not_look_at_the_base_again() {
        let e = env();
        let t = remote_repo();
        push_branch(t.path(), "release");
        let work = clone_of(t.path(), "work");
        let added = e.add(with_base(&work, "release")).unwrap();
        assert_eq!(added.base.as_deref(), Some("release"));

        // 원격에서 그 가지가 사라진 것처럼 받아 둔 기록을 지웁니다.
        git_cmd(&work, &["update-ref", "-d", "refs/remotes/origin/release"]);
        assert!(
            git_out(&work, &["branch", "-r", "--list", "origin/release"])
                .trim()
                .is_empty()
        );

        // 종류, 떠 있는 곳, 구분만 고칠 때는 다시 보지 않습니다.
        let kind = EditProject {
            kind: Some(Some(ProjectKind::Service)),
            ..no_change()
        };
        let edited = e.edit("work", kind).unwrap();
        assert_eq!(edited.base.as_deref(), Some("release"));
        let deployed = EditProject {
            deployed: Some(Some("container".to_string())),
            ..no_change()
        };
        assert_eq!(
            e.edit("work", deployed).unwrap().base.as_deref(),
            Some("release")
        );
        // 이름을 고쳐도 같습니다.
        let rename = EditProject {
            name: Some("renamed".to_string()),
            ..no_change()
        };
        let renamed = e.edit("work", rename).unwrap();
        assert_eq!(renamed.name, "renamed");
        assert_eq!(renamed.base.as_deref(), Some("release"));

        // 폴더에서 다시 읽으면 기준 가지를 다시 봅니다.
        let reread = || EditProject {
            reread: true,
            ..no_change()
        };
        let err = e.edit("renamed", reread()).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "받아 둔 가지가 없습니다: release. 그 폴더에서 git fetch를 한 뒤 다시 하세요"
        );
        // 기준 가지를 지우면서 다시 읽는 것은 볼 것이 없습니다.
        let cleared = EditProject {
            reread: true,
            ..set_base(None)
        };
        assert_eq!(e.edit("renamed", cleared).unwrap().base, None);
        e.edit("renamed", reread()).unwrap();
    }

    #[test]
    fn moving_a_project_with_a_base_to_another_folder_checks_the_base_there() {
        let e = env();
        let t = remote_repo();
        let old = clone_of(t.path(), "old");
        // release가 생기기 전에 복제한 곳은 release를 받아 두지 않았습니다.
        let stale = clone_of(t.path(), "stale");
        push_branch(t.path(), "release");
        git_cmd(&old, &["fetch", "-q"]);
        let fresh = clone_of(t.path(), "fresh");
        e.add(with_base(&old, "release")).unwrap();
        let before = e.text();

        let to = |dir: &Path| EditProject {
            path: Some(dir.to_str().unwrap().to_string()),
            ..no_change()
        };
        let err = e.edit("old", to(&stale)).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "받아 둔 가지가 없습니다: release. 그 폴더에서 git fetch를 한 뒤 다시 하세요"
        );
        assert_eq!(e.text(), before);

        let moved = e.edit("old", to(&fresh)).unwrap();
        assert_eq!(moved.path.as_deref(), fresh.to_str());
        assert_eq!(moved.base.as_deref(), Some("release"));
    }

    #[test]
    fn a_base_set_on_an_existing_project_is_read_only_when_it_has_a_folder() {
        let e = env();
        let t = remote_repo();
        let work = clone_of(t.path(), "work");
        e.add(folder(work.to_str().unwrap(), Scope::Company))
            .unwrap();

        // 폴더 없이 등록한 프로젝트는 읽어 볼 곳이 없어 그대로 저장합니다.
        let lib = AddProject {
            path: None,
            remote: Some("git@example.com:demo/lib.git".to_string()),
            name: Some("lib".to_string()),
            ..folder("", Scope::Company)
        };
        e.add(lib).unwrap();
        let set = e.edit("lib", set_base(Some("anything"))).unwrap();
        assert_eq!(set.base.as_deref(), Some("anything"));

        // 폴더가 있으면 읽어 보고, git이 아닌 폴더는 거절합니다.
        let plain = e.home.join("code/demo");
        e.add(folder(plain.to_str().unwrap(), Scope::Company))
            .unwrap();
        let err = e.edit("demo", set_base(Some("main"))).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "git 저장소가 아닌 폴더에는 기준 가지를 적을 수 없습니다"
        );
        let projects = Config::load(&e.cfg).unwrap().projects;
        assert_eq!(projects[2].base, None);
        // 읽히는 곳은 저장됩니다.
        let ok = e.edit("work", set_base(Some("main"))).unwrap();
        assert_eq!(ok.base.as_deref(), Some("main"));
    }

    // 손으로 적은 폴더의 프로젝트에 기준 가지를 적을 때도 점검이 여는 폴더(paths::stored_folder_path)에서 읽어 봅니다.
    // `~//…`는 홈 아래입니다(`/…`가 아닙니다).
    // 그 저장소가 받아 둔 가지는 저장하고, 받아 두지 않은 가지는 거절하며 설정 파일은 그대로입니다.
    #[test]
    fn a_base_on_a_hand_written_folder_is_read_where_the_check_opens_it() {
        let hand = "~//code/demo-notes";
        let e = env();
        let t = remote_repo();
        // 원격을 홈 아래 code/demo-notes로 복제합니다. (절대 경로를 주면 그 자리에 복제합니다)
        clone_of(t.path(), e.home.join("code/demo-notes").to_str().unwrap());
        e.add(folder("~/code/demo-notes", Scope::Company)).unwrap();
        hand_path(&e, "demo-notes", hand);

        let set = e.edit("demo-notes", set_base(Some("main"))).unwrap();
        assert_eq!(set.base.as_deref(), Some("main"));
        assert_eq!(set.path.as_deref(), Some(hand));
        assert_eq!(Config::load(&e.cfg).unwrap().projects, vec![set]);

        let before = e.text();
        let err = e.edit("demo-notes", set_base(Some("nope"))).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "받아 둔 가지가 없습니다: nope. 그 폴더에서 git fetch를 한 뒤 다시 하세요"
        );
        assert_eq!(e.text(), before);
    }

    // ---- 장비 항목 ----

    const URL_ORIGIN: &str = "https://example.com/demo/demo-tools.git";
    const URL_BACKUP: &str = "https://example.com/demo/backup.git";

    // 이 장비(회사 PC demo-mac)를 등록한 임시 환경입니다. 이 장비가 없으면 장비를 적지 않은 등록이 거절되므로 항목 시험은 여기서 시작합니다.
    fn this_env() -> Env {
        let e = env();
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Company, true).unwrap();
        e
    }

    // 이름만 준 항목 등록 요청입니다.
    fn new_item(kind: ItemKind, name: &str) -> AddItem {
        AddItem {
            kind,
            name: Some(name.to_string()),
            scope: None,
            path: None,
            remote: None,
            command: None,
            source: None,
            device: None,
            allow: None,
            no_wait: None,
        }
    }

    // 이름만 준 프로그램 등록 요청입니다.
    fn prog(name: &str) -> AddItem {
        new_item(ItemKind::Program, name)
    }

    // 그 요청을 그 장비(device)에 등록하는 요청입니다.
    fn on(device: &str, req: AddItem) -> AddItem {
        AddItem {
            device: Some(device.into()),
            ..req
        }
    }

    // 폴더만 준 도구 등록 요청입니다. 이름은 폴더 이름이 됩니다.
    fn new_tool(path: &str) -> AddItem {
        AddItem {
            name: None,
            path: Some(path.to_string()),
            ..new_item(ItemKind::Tool, "")
        }
    }

    fn keep_item() -> EditItem {
        EditItem {
            scope: None,
            path: None,
            remote: None,
            command: None,
            source: None,
            update: None,
            no_wait: None,
        }
    }

    // 설정의 회사·개인 마켓플레이스 목록을 정합니다.
    fn markets(e: &Env, company: &[&str], personal: &[&str]) {
        let mut cfg = Config::load(&e.cfg).unwrap();
        cfg.claude.company_marketplaces = company.iter().map(|m| m.to_string()).collect();
        cfg.claude.personal_marketplaces = personal.iter().map(|m| m.to_string()).collect();
        cfg.save(&e.cfg).unwrap();
    }

    // 설정 파일에서 그 항목의 구분 줄을 손으로 바꿉니다. (명령을 거치지 않고 파일의 글만 고칩니다)
    fn hand_scope(e: &Env, kind: ItemKind, name: &str, from: &str, to: &str) {
        let head = format!("kind = \"{}\"\nname = \"{name}\"\nscope = ", kind.as_str());
        let (old, new) = (format!("{head}\"{from}\""), format!("{head}\"{to}\""));
        let text = e.text();
        assert_eq!(text.matches(&old).count(), 1, "{text}");
        std::fs::write(&e.cfg, text.replace(&old, &new)).unwrap();
    }

    impl Env {
        fn item_add(&self, req: AddItem) -> anyhow::Result<ItemConfig> {
            add_item(&self.cfg, &self.home, &self.home, req)
        }

        // 장비를 적지 않은 고치기입니다. (item_edit_on)
        fn item_edit(
            &self,
            kind: ItemKind,
            name: &str,
            req: EditItem,
        ) -> anyhow::Result<ItemConfig> {
            self.item_edit_on(None, kind, name, req)
        }

        // 고치기·지우기는 점검 잠금을 잡으므로 Busy면 기다렸다 다시 합니다. (when_free)
        // 다시 부를 수 있게 요청과 가리키는 항목(ItemRef)은 닫힘 안에서 매번 새로 만듭니다.
        fn item_edit_on(
            &self,
            device: Option<&str>,
            kind: ItemKind,
            name: &str,
            req: EditItem,
        ) -> anyhow::Result<ItemConfig> {
            when_free(|| {
                let req = EditItem {
                    scope: req.scope,
                    path: req.path.clone(),
                    remote: req.remote.clone(),
                    command: req.command.clone(),
                    source: req.source.clone(),
                    update: req.update.clone(),
                    no_wait: req.no_wait.clone(),
                };
                let item = ItemRef {
                    device: device.map(str::to_string),
                    kind,
                    name: name.to_string(),
                };
                edit_item(&self.cfg, &self.data, &self.home, &self.home, item, req)
                    .map(|(item, _)| item)
            })
        }

        // 장비를 적지 않은 지우기입니다. (item_remove_on)
        fn item_remove(&self, kind: ItemKind, name: &str) -> anyhow::Result<()> {
            self.item_remove_on(None, kind, name)
        }

        fn item_remove_on(
            &self,
            device: Option<&str>,
            kind: ItemKind,
            name: &str,
        ) -> anyhow::Result<()> {
            when_free(|| {
                let item = ItemRef {
                    device: device.map(str::to_string),
                    kind,
                    name: name.to_string(),
                };
                remove_item(&self.cfg, &self.data, item)
            })
        }

        // 두 보고서(personal.json, local.json)에 그 항목들의 줄과 결과를 씁니다. 점검을 돌리지 않고 줄만 둡니다.
        // 프로그램은 이 장비 demo-mac 구역의 줄과 결과(`program.outdated:demo-mac/<이름>`, host는 demo-mac)이고,
        // 그 밖은 이 장비(demo-mac)의 플러그인 줄(찾을 수 없음)과 그 결과(`plugin.missing:demo-mac/<종류>/<이름>`)입니다.
        fn write_item_rows(&self, items: &[(ItemKind, &str)]) {
            let now = chrono::Utc::now();
            for file in [ReportFile::Personal, ReportFile::Local] {
                let (personal, local) =
                    build_reports(&[], &[], &[], &[], &UsedSources::default(), &[], now);
                let mut report = match file {
                    ReportFile::Local => local,
                    ReportFile::Personal => personal,
                };
                let mut rows = Vec::new();
                for (kind, name) in items {
                    if *kind == ItemKind::Program {
                        rows.push(ProgramVersion {
                            version: Some("1.0.0".into()),
                            latest: Some("2.0.0".into()),
                            ..ProgramVersion::new(name, ProgramStatus::Major)
                        });
                        report.findings.push(Finding {
                            host: Some("demo-mac".to_string()),
                            ..Finding::new(
                                &format!("program.outdated:demo-mac/{name}"),
                                file.scope(),
                                Menu::Program,
                                Severity::Medium,
                                Category::Version,
                                "demo-mac 프로그램이 뒤처짐 (안내)",
                                now,
                            )
                        });
                    } else {
                        let mut row = PluginStatus::empty(name, *kind, file.scope());
                        row.device = "demo-mac".to_string();
                        report.plugins.push(row);
                    }
                }
                if !rows.is_empty() {
                    report
                        .devices
                        .push(DeviceSection::read("demo-mac", now, None, rows));
                }
                report
                    .findings
                    .extend(plugin_findings(&report.plugins, now));
                write_report(&self.data, &report).unwrap();
            }
        }

        // 두 보고서(personal.json, local.json)를 장비 구역들로 통째로 씁니다. 점검을 돌리지 않고 줄만 둡니다.
        // (장비, 프로그램 이름들)마다 그 장비의 구역과 줄을 두고, 이름마다 결과(`program.outdated:<장비>/<이름>`)를 둡니다.
        // 결과의 host가 그 장비여야 그 장비의 것을 지우는 일(purge_item, purge_device)이 지웁니다. 플러그인 줄은 없습니다.
        fn write_sections(&self, sections: &[(&str, &[&str])]) {
            let now = chrono::Utc::now();
            for file in [ReportFile::Personal, ReportFile::Local] {
                let (personal, local) =
                    build_reports(&[], &[], &[], &[], &UsedSources::default(), &[], now);
                let mut report = match file {
                    ReportFile::Local => local,
                    ReportFile::Personal => personal,
                };
                for (device, names) in sections {
                    let mut rows = Vec::new();
                    for name in *names {
                        rows.push(ProgramVersion {
                            version: Some("1.0.0".into()),
                            latest: Some("2.0.0".into()),
                            ..ProgramVersion::new(name, ProgramStatus::Major)
                        });
                        report.findings.push(Finding {
                            host: Some(device.to_string()),
                            ..Finding::new(
                                &format!("program.outdated:{device}/{name}"),
                                file.scope(),
                                Menu::Program,
                                Severity::Medium,
                                Category::Version,
                                &format!("{device} 프로그램이 뒤처짐 (안내)"),
                                now,
                            )
                        });
                    }
                    report
                        .devices
                        .push(DeviceSection::read(device, now, None, rows));
                }
                write_report(&self.data, &report).unwrap();
            }
        }

        // 그 보고서의 장비 구역 이름과 그 구역의 프로그램 이름들입니다. (보고서 차례)
        fn sections_in(&self, file: ReportFile) -> Vec<(String, Vec<String>)> {
            let report = read_report(&self.data, file).unwrap().unwrap();
            report
                .devices
                .iter()
                .map(|d| {
                    (
                        d.name.clone(),
                        d.programs.iter().map(|p| p.name.clone()).collect(),
                    )
                })
                .collect()
        }

        // 그 보고서의 결과 이름입니다. (정렬)
        fn ids_in(&self, file: ReportFile) -> Vec<String> {
            let report = read_report(&self.data, file).unwrap().unwrap();
            let mut ids: Vec<String> = report.findings.iter().map(|f| f.id.clone()).collect();
            ids.sort();
            ids
        }

        // 두 보고서 모두에 그 항목들의 줄과 결과만 남아 있는지 봅니다. (write_item_rows로 쓴 모양)
        fn assert_items_left(&self, items: &[(ItemKind, &str)]) {
            for file in [ReportFile::Personal, ReportFile::Local] {
                self.assert_items_in(file, items);
            }
        }

        // 그 보고서 하나에 그 항목들의 줄과 결과만 남아 있는지 봅니다. (write_item_rows로 쓴 모양)
        fn assert_items_in(&self, file: ReportFile, items: &[(ItemKind, &str)]) {
            let sorted = |mut list: Vec<String>| {
                list.sort();
                list
            };
            let want_rows = sorted(items.iter().map(|(k, n)| item_ref(*k, n)).collect());
            let want_ids = sorted(
                items
                    .iter()
                    .map(|(kind, name)| match kind {
                        ItemKind::Program => format!("program.outdated:demo-mac/{name}"),
                        _ => format!("plugin.missing:demo-mac/{}", item_ref(*kind, name)),
                    })
                    .collect(),
            );
            let report = read_report(&self.data, file).unwrap().unwrap();
            let rows = report
                .devices
                .iter()
                .flat_map(|d| &d.programs)
                .map(|p| item_ref(ItemKind::Program, &p.name))
                .chain(report.plugins.iter().map(|p| item_ref(p.kind, &p.name)))
                .collect();
            let ids = report.findings.iter().map(|f| f.id.clone()).collect();
            assert_eq!(sorted(rows), want_rows, "{file:?}");
            assert_eq!(sorted(ids), want_ids, "{file:?}");
        }

        // 보고서 파일의 글과 고친 때입니다. 앞뒤가 같으면 그 파일을 다시 쓰지 않은 것입니다.
        fn report_stamp(&self, file: ReportFile) -> (String, std::time::SystemTime) {
            let path = self.data.join("reports").join(file.file_name());
            let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
            (std::fs::read_to_string(&path).unwrap(), modified)
        }

        // report_stamp와 같고, 먼저 파일의 고친 때를 옛 시각으로 돌려 둡니다. (같은 글로 다시 써도 시각이 달라지게)
        fn aged_report(&self, file: ReportFile) -> (String, std::time::SystemTime) {
            let path = self.data.join("reports").join(file.file_name());
            let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
            let opened = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            opened.set_modified(old).unwrap();
            self.report_stamp(file)
        }
    }

    #[test]
    fn adds_each_kind_with_defaults() {
        let e = this_env();
        markets(&e, &[], &["demo-market"]);
        // 도구: 폴더만 주면 이름은 폴더 이름, 구분은 회사, 폴더는 `~/…` 꼴이고, origin이 있으면 원격 칸을 비웁니다.
        let tools = e.repo(
            "tools/demo-tools",
            &[("backup", URL_BACKUP), ("origin", URL_ORIGIN)],
        );
        let tool = e.item_add(new_tool(tools.to_str().unwrap())).unwrap();
        assert_eq!(tool.kind, ItemKind::Tool);
        assert_eq!(tool.name, "demo-tools");
        assert_eq!(tool.scope, Some(Scope::Company));
        assert_eq!(tool.path.as_deref(), Some("~/tools/demo-tools"));
        assert_eq!(tool.remote, None);
        assert_eq!((&tool.command, &tool.source), (&None, &None));
        // 원격 이름을 적지 않으면 origin과 견주므로, 원격이 있는데 origin이 없는 저장소는 원격 이름을 적으라고 거절합니다.
        // (원격 이름은 이름 순) 적으면 그 이름을 적어 둡니다.
        e.repo("tools/backup-only", &[("backup", URL_BACKUP)]);
        assert_eq!(
            format!(
                "{:#}",
                e.item_add(new_tool("~/tools/backup-only")).unwrap_err()
            ),
            "origin 원격이 없습니다. 견줄 원격의 이름을 적으세요: backup"
        );
        e.repo(
            "tools/two-others",
            &[("beta", URL_BACKUP), ("alpha", URL_ORIGIN)],
        );
        assert_eq!(
            format!(
                "{:#}",
                e.item_add(new_tool("~/tools/two-others")).unwrap_err()
            ),
            "origin 원격이 없습니다. 견줄 원격의 이름을 적으세요: alpha, beta"
        );
        let backup = e
            .item_add(AddItem {
                remote: Some("backup".into()),
                ..new_tool("~/tools/backup-only")
            })
            .unwrap();
        assert_eq!(backup.remote.as_deref(), Some("backup"));
        // 원격이 없는 저장소는 견줄 것이 없어 원격 칸을 비운 채 등록합니다.
        e.repo("tools/solo", &[]);
        let solo = e.item_add(new_tool("~/tools/solo")).unwrap();
        assert_eq!(solo.name, "solo");
        assert_eq!(solo.remote, None);

        // 프로그램: 구분이 없고, 명령과 읽는 곳은 준 대로입니다.
        let program = e
            .item_add(AddItem {
                command: Some("demo-cli-bin".into()),
                source: Some("github:demo/demo-cli".into()),
                ..new_item(ItemKind::Program, "demo-cli")
            })
            .unwrap();
        assert_eq!(program.scope, None);
        assert_eq!(program.command.as_deref(), Some("demo-cli-bin"));
        assert_eq!(program.source.as_deref(), Some("github:demo/demo-cli"));
        assert_eq!((&program.path, &program.remote), (&None, &None));

        // Claude 플러그인: 개인 목록의 마켓플레이스면 개인, 모르는 마켓플레이스와 마켓플레이스가 없는 이름은 회사입니다.
        let scope_of = |kind: ItemKind, name: &str| e.item_add(new_item(kind, name)).unwrap().scope;
        assert_eq!(
            scope_of(ItemKind::ClaudePlugin, "demo-plugin@demo-market"),
            Some(Scope::Personal)
        );
        assert_eq!(
            scope_of(ItemKind::ClaudePlugin, "demo-plugin@other-market"),
            Some(Scope::Company)
        );
        assert_eq!(
            scope_of(ItemKind::ClaudePlugin, "demo-solo"),
            Some(Scope::Company)
        );
        // 마켓플레이스도 목록을 따르고, 스킬은 회사입니다.
        assert_eq!(
            scope_of(ItemKind::Marketplace, "demo-market"),
            Some(Scope::Personal)
        );
        assert_eq!(
            scope_of(ItemKind::Marketplace, "other-market"),
            Some(Scope::Company)
        );
        assert_eq!(
            scope_of(ItemKind::Skill, "demo-skill"),
            Some(Scope::Company)
        );

        // 등록한 순서대로 설정에 남고, 프로그램이 아닌 항목은 구분을 적어 둡니다.
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(cfg.items[..4], [tool, backup, solo, program]);
        let saved: Vec<(ItemKind, &str, Option<Scope>)> = cfg.items[4..]
            .iter()
            .map(|i| (i.kind, i.name.as_str(), i.scope))
            .collect();
        assert_eq!(
            saved,
            [
                (
                    ItemKind::ClaudePlugin,
                    "demo-plugin@demo-market",
                    Some(Scope::Personal)
                ),
                (
                    ItemKind::ClaudePlugin,
                    "demo-plugin@other-market",
                    Some(Scope::Company)
                ),
                (ItemKind::ClaudePlugin, "demo-solo", Some(Scope::Company)),
                (ItemKind::Marketplace, "demo-market", Some(Scope::Personal)),
                (ItemKind::Marketplace, "other-market", Some(Scope::Company)),
                (ItemKind::Skill, "demo-skill", Some(Scope::Company)),
            ]
        );
    }

    #[test]
    fn refusals_use_the_planned_texts() {
        let e = this_env();
        markets(&e, &["corp-market"], &[]);
        e.repo("tools/demo-tools", &[("origin", URL_ORIGIN)]);
        e.repo("tools/x", &[]);
        e.repo("code/proj", &[]);
        e.add(folder("~/code/proj", Scope::Company)).unwrap();
        e.item_add(new_tool("~/tools/demo-tools")).unwrap();
        e.item_add(new_item(ItemKind::Program, "demo")).unwrap();
        let before = e.text();
        let refused = |req: AddItem| format!("{:#}", e.item_add(req).unwrap_err());

        // 이름이 없음(도구가 아닌 종류)
        assert_eq!(
            refused(AddItem {
                name: None,
                ..new_item(ItemKind::Program, "")
            }),
            "이름을 입력하세요"
        );
        assert_eq!(
            refused(new_item(ItemKind::Skill, "  ")),
            "이름을 입력하세요"
        );
        // 같은 종류에 같은 이름 (도구는 다른 폴더라도 폴더 이름이 같으면)
        assert_eq!(
            refused(new_item(ItemKind::Program, " demo ")),
            "같은 이름의 프로그램이(가) 이미 있습니다"
        );
        e.repo("tools/other/demo-tools", &[]);
        assert_eq!(
            refused(new_tool("~/tools/other/demo-tools")),
            "같은 이름의 도구이(가) 이미 있습니다"
        );
        // 도구·프로그램의 이름이 글자 규칙에 걸림 (name_problem의 글)
        assert_eq!(
            refused(new_item(ItemKind::Program, "a/b")),
            "이름에는 `/`와 `:`를 쓸 수 없습니다"
        );
        assert_eq!(
            refused(new_item(ItemKind::Program, "..")),
            "이름으로 `.`과 `..`은 쓸 수 없습니다"
        );
        assert_eq!(
            refused(AddItem {
                name: Some("a:b".into()),
                ..new_tool("~/tools/x")
            }),
            "이름에는 `/`와 `:`를 쓸 수 없습니다"
        );
        // Claude 플러그인·마켓플레이스·스킬의 이름이 200자를 넘거나 제어 문자가 있음
        assert_eq!(
            refused(new_item(ItemKind::Skill, &"a".repeat(201))),
            "이름이 올바르지 않습니다"
        );
        assert_eq!(
            refused(new_item(ItemKind::ClaudePlugin, "demo\u{7}@demo-market")),
            "이름이 올바르지 않습니다"
        );
        assert_eq!(
            refused(new_item(ItemKind::Marketplace, "demo\nmarket")),
            "이름이 올바르지 않습니다"
        );
        // 도구·프로그램의 이름에 제어 문자가 있음 (보고서와 터미널에 그대로 나가므로)
        assert_eq!(
            refused(AddItem {
                name: Some("demo\u{1b}[2Jtool".into()),
                ..new_tool("~/tools/x")
            }),
            "이름이 올바르지 않습니다"
        );
        assert_eq!(
            refused(new_item(ItemKind::Program, "demo\ncli")),
            "이름이 올바르지 않습니다"
        );
        // 종류에 맞지 않는 칸
        let program = || new_item(ItemKind::Program, "demo-x");
        assert_eq!(
            refused(AddItem {
                scope: Some(Scope::Company),
                ..program()
            }),
            "프로그램에는 구분을(를) 쓸 수 없습니다"
        );
        assert_eq!(
            refused(AddItem {
                path: Some("~/tools/x".into()),
                ..program()
            }),
            "프로그램에는 폴더을(를) 쓸 수 없습니다"
        );
        assert_eq!(
            refused(AddItem {
                remote: Some("origin".into()),
                ..program()
            }),
            "프로그램에는 원격 이름을(를) 쓸 수 없습니다"
        );
        assert_eq!(
            refused(AddItem {
                command: Some("x".into()),
                ..new_tool("~/tools/x")
            }),
            "도구에는 명령을(를) 쓸 수 없습니다"
        );
        assert_eq!(
            refused(AddItem {
                source: Some("npm:x".into()),
                ..new_tool("~/tools/x")
            }),
            "도구에는 최신을 읽는 곳을(를) 쓸 수 없습니다"
        );
        assert_eq!(
            refused(AddItem {
                path: Some("~/tools/x".into()),
                ..new_item(ItemKind::Skill, "demo-skill")
            }),
            "스킬에는 폴더을(를) 쓸 수 없습니다"
        );
        assert_eq!(
            refused(AddItem {
                command: Some("x".into()),
                ..new_item(ItemKind::ClaudePlugin, "demo@demo-market")
            }),
            "Claude 플러그인에는 명령을(를) 쓸 수 없습니다"
        );
        assert_eq!(
            refused(AddItem {
                remote: Some("origin".into()),
                ..new_item(ItemKind::Marketplace, "demo-market")
            }),
            "마켓플레이스에는 원격 이름을(를) 쓸 수 없습니다"
        );
        // 도구에 폴더가 없음
        assert_eq!(
            refused(AddItem {
                path: None,
                ..new_tool("")
            }),
            "폴더를 입력하세요"
        );
        assert_eq!(refused(new_tool(" ")), "폴더를 입력하세요");
        // 도구 폴더가 없음 (stored_folder의 글)
        assert_eq!(
            refused(new_tool("~/tools/nope")),
            "폴더를 찾을 수 없습니다: ~/tools/nope"
        );
        // 도구 폴더가 git 저장소가 아님. 저장소 안이라도 `.git`이 없는 하위 폴더는 같습니다.
        assert_eq!(
            refused(new_tool("~/code/demo")),
            "git 저장소가 아닌 폴더는 도구로 등록할 수 없습니다"
        );
        std::fs::create_dir_all(e.home.join("tools/demo-tools/sub")).unwrap();
        assert_eq!(
            refused(new_tool("~/tools/demo-tools/sub")),
            "git 저장소가 아닌 폴더는 도구로 등록할 수 없습니다"
        );
        // 그 폴더가 프로젝트로 등록돼 있음
        assert_eq!(
            refused(new_tool("~/code/proj")),
            "프로젝트로 등록한 폴더입니다: proj"
        );
        // 그 폴더가 다른 도구로 등록돼 있음
        assert_eq!(
            refused(AddItem {
                name: Some("other".into()),
                ..new_tool("~/tools/demo-tools")
            }),
            "이미 도구로 등록한 폴더입니다: demo-tools"
        );
        // 적은 원격 이름이 그 저장소에 없음 (origin을 적어도 없으면 같습니다)
        assert_eq!(
            refused(AddItem {
                remote: Some("nope".into()),
                ..new_tool("~/tools/x")
            }),
            "그 이름의 원격이 없습니다: nope"
        );
        assert_eq!(
            refused(AddItem {
                remote: Some("origin".into()),
                ..new_tool("~/tools/x")
            }),
            "그 이름의 원격이 없습니다: origin"
        );
        // 프로그램의 읽는 곳 모양이 틀림 (parse_source의 글)
        assert_eq!(
            refused(AddItem {
                source: Some("pypi:demo".into()),
                ..program()
            }),
            "최신을 읽는 곳은 npm:<패키지>, github:<주인>/<저장소>, endoflife:<제품> 가운데 하나로 적으세요"
        );
        // 회사 목록의 마켓플레이스나 그 플러그인을 개인으로
        assert_eq!(
            refused(AddItem {
                scope: Some(Scope::Personal),
                ..new_item(ItemKind::ClaudePlugin, "demo@corp-market")
            }),
            "회사 마켓플레이스의 것은 개인으로 등록할 수 없습니다"
        );
        // 거절하면 설정 파일이 그대로입니다.
        assert_eq!(e.text(), before);
        // 200자까지는 됩니다.
        let long = e
            .item_add(new_item(ItemKind::Skill, &"a".repeat(200)))
            .unwrap();
        assert_eq!(long.name.chars().count(), 200);
    }

    // 장비 둘(회사 demo-mac, 개인 demo-home)과 옛 회사 실행 파일 플러그인 corp-cli가 적힌 설정 글입니다.
    // 이 장비가 회사 장비가 아니면 그 플러그인은 옮기지 않고 설정에 그대로 둡니다.
    const KEPT_CORP_CLI: &str = r#"
[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"

[[devices]]
name = "demo-home"
kind = "pc"
scope = "personal"

[[plugins]]
name = "corp-cli"
kind = "binary"
scope = "company"
command = "/opt/demo/bin/corp-cli"
github_repo = "demo-org/corp-cli"
note = "demo"
"#;

    // 옛 git 플러그인 demo-tools(개인, 폴더 ~/tools/demo-tools)가 적힌 설정 글입니다. 견줄 원격(demo-remote)이 다른 장비와 맞추던
    // 원격과 같아, 이 장비와 상관없이 옮기지 않고 설정에 그대로 둡니다. (옮기면 도구가 될 옛 항목)
    const KEPT_GIT: &str = r#"
[[plugins]]
name = "demo-tools"
kind = "git"
scope = "personal"
path = "~/tools/demo-tools"
remote = "demo-remote"
sync_remote = "demo-remote"
"#;

    // 손으로 적는 설정 글 앞에 붙이는 이 장비입니다. write_config에 표시 Some("demo-mac")과 함께 씁니다.
    // 방금 만든 env()에 처음 쓰는 설정에만 씁니다. 명령이 한 번 저장한 뒤에 다시 쓰는 글에는 config_version = 1 줄을 적습니다.
    const THIS_DEVICE: &str =
        "[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n";

    // 설정 글을 손으로 적어 둡니다. mark가 있으면 이 장비 표시 파일도 씁니다.
    fn write_config(e: &Env, text: &str, mark: Option<&str>) {
        std::fs::create_dir_all(e.cfg.parent().unwrap()).unwrap();
        std::fs::write(&e.cfg, text).unwrap();
        if let Some(name) = mark {
            write_marker(&e.cfg, name).unwrap();
        }
    }

    // 그대로 둔 옛 회사 실행 파일 플러그인과 같은 이름의 프로그램은 등록하지 않습니다. 등록하면 그 저장에서 옛 항목이
    // 명령·github_repo와 함께 사라지기 때문입니다. 요청의 다른 칸이 무엇이든 같고, 설정 파일은 한 글자도 바뀌지 않습니다.
    #[test]
    fn a_kept_old_plugin_blocks_a_program_of_its_name() {
        let refusal = "같은 이름의 옛 [[plugins]] 항목이 설정에 남아 있습니다: corp-cli. 이 장비를 회사 장비로 정하면 그 항목이 프로그램으로 옮겨집니다. 따로 등록하려면 먼저 설정 파일에서 그 [[plugins]] 항목을 지우세요";
        let written: toml::Table = toml::from_str(KEPT_CORP_CLI).unwrap();
        let table = written["plugins"][0].as_table().unwrap().clone();
        // 이 장비가 회사 장비가 아닙니다: 표시가 없으면 장비를 정하지 못해 먼저 거절되고, 개인 장비이면 옛 항목에 걸립니다
        for mark in [None, Some("demo-home")] {
            let e = env();
            write_config(&e, KEPT_CORP_CLI, mark);
            let before = std::fs::read(&e.cfg).unwrap();
            let requests = [
                new_item(ItemKind::Program, "corp-cli"),
                AddItem {
                    command: Some("corp-cli-bin".into()),
                    source: Some("github:demo/corp-cli".into()),
                    ..new_item(ItemKind::Program, " corp-cli ")
                },
            ];
            for req in requests {
                let err = e.item_add(req).unwrap_err();
                assert_eq!(std::fs::read(&e.cfg).unwrap(), before, "{mark:?}");
                if mark.is_none() {
                    assert_eq!(format!("{err:#}"), NO_THIS_DEVICE);
                    continue;
                }
                assert_eq!(format!("{err:#}"), refusal, "{mark:?}");
                let cfg = Config::load(&e.cfg).unwrap();
                assert!(cfg.items.is_empty(), "{mark:?}");
                assert_eq!(cfg.kept_plugins.len(), 1, "{mark:?}");
                assert_eq!(cfg.kept_plugins[0].kind, ItemKind::Program, "{mark:?}");
                assert_eq!(cfg.kept_plugins[0].table, table, "{mark:?}");
            }
            if mark.is_none() {
                continue;
            }
            // 다른 이름의 프로그램과, 이름이 같아도 종류가 다른 항목은 등록되고, 옛 항목은 파일에 그대로 남습니다.
            e.item_add(new_item(ItemKind::Program, "corp-cli-2"))
                .unwrap();
            e.item_add(new_item(ItemKind::Skill, "corp-cli")).unwrap();
            let cfg = Config::load(&e.cfg).unwrap();
            assert_eq!(cfg.items.len(), 2, "{mark:?}");
            assert_eq!(cfg.kept_plugins[0].table, table, "{mark:?}");
            assert!(e.text().contains("[[plugins]]"), "{mark:?}: {}", e.text());
            // 옛 항목은 이 장비의 항목만 대신하므로, 다른 장비(demo-mac)에는 같은 이름의 프로그램이 등록되고 옛 항목도 남습니다.
            // 알림은 별칭이 없다는 것 하나뿐이고, 읽을 때의 옛 플러그인 안내는 싣지 않습니다.
            let (_, notices) = add_item_noted(
                &e.cfg,
                &e.home,
                &e.home,
                AddItem {
                    device: Some("demo-mac".into()),
                    ..new_item(ItemKind::Program, "corp-cli")
                },
            )
            .unwrap();
            assert_eq!(
                notices,
                [
                    "demo-mac에는 ssh 별칭이 없어 아직 읽지 않습니다. `system-ops device edit demo-mac --ssh <별칭>`으로 정하세요"
                ]
            );
            let cfg = Config::load(&e.cfg).unwrap();
            assert_eq!(cfg.kept_plugins[0].table, table);
            assert!(e.text().contains("[[plugins]]"), "{}", e.text());
        }
    }

    // 그대로 둔 옛 git 플러그인(옮기면 도구가 될 것)은 같은 이름의 프로그램을 막지 않습니다. 종류와 이름으로 견줍니다.
    // 프로그램은 거절 없이 등록되고, 옛 [[plugins]] 항목은 적힌 칸 그대로 파일에 남습니다. (그 항목을 대신하는 도구가 아닙니다)
    #[test]
    fn a_kept_git_plugin_does_not_block_a_program_of_its_name() {
        let written: toml::Table = toml::from_str(KEPT_GIT).unwrap();
        let table = written["plugins"][0].as_table().unwrap().clone();
        let e = env();
        write_config(&e, &format!("{THIS_DEVICE}{KEPT_GIT}"), Some("demo-mac"));
        let program = e
            .item_add(new_item(ItemKind::Program, "demo-tools"))
            .unwrap();
        assert_eq!(program.name, "demo-tools");
        assert!(e.text().contains("[[plugins]]"), "{}", e.text());
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(cfg.items, [program]);
        assert_eq!(cfg.kept_plugins.len(), 1);
        assert_eq!(cfg.kept_plugins[0].kind, ItemKind::Tool);
        assert_eq!(cfg.kept_plugins[0].table, table);
    }

    // 설정에 그대로 둔 옛 git 플러그인(견줄 원격이 다른 장비와 맞추던 원격과 같음)의 폴더를 안내대로 같은 이름의 도구로
    // 등록하면, 구분을 적지 않았을 때 옛 항목에 적힌 구분을 잇고 그 저장에서 옛 항목이 사라집니다. 적은 구분이 먼저입니다.
    // 옛 항목의 폴더는 옛 항목에 적힌 꼴과 달리 적어도 같은 폴더입니다.
    // 이름만 같은 다른 폴더의 도구는 보통의 기본값(회사)이고, 그 이름의 도구가 생기므로 옛 항목은 그래도 사라집니다.
    // 다른 이름으로 등록한 도구와, 이름이 같아도 도구가 아닌 항목(스킬)은 보통의 기본값(회사)이고 옛 항목이 파일에 남습니다.
    #[test]
    fn a_tool_replacing_a_kept_git_plugin_takes_its_scope() {
        let fixture = || {
            let e = env();
            e.repo(
                "tools/demo-tools",
                &[("demo-remote", URL_BACKUP), ("origin", URL_ORIGIN)],
            );
            e.repo("tools/demo-other", &[("origin", URL_ORIGIN)]);
            write_config(&e, &format!("{THIS_DEVICE}{KEPT_GIT}"), Some("demo-mac"));
            let cfg = Config::load(&e.cfg).unwrap();
            assert_eq!(cfg.kept_plugins.len(), 1);
            assert!(cfg.items.is_empty());
            e
        };
        let replace = |name: Option<&str>, scope: Option<Scope>| AddItem {
            name: name.map(str::to_string),
            remote: Some("origin".into()),
            scope,
            ..new_tool("~/tools/demo-tools")
        };

        // 구분을 적지 않으면 옛 항목의 구분(개인)입니다. 이름을 적지 않아 폴더 이름이 이름이 될 때도 같습니다.
        for name in [Some("demo-tools"), None] {
            let e = fixture();
            let tool = e.item_add(replace(name, None)).unwrap();
            assert_eq!(tool.name, "demo-tools", "{name:?}");
            assert_eq!(tool.scope, Some(Scope::Personal), "{name:?}");
            assert_eq!(tool.remote, None, "{name:?}");
            assert!(!e.text().contains("[[plugins]]"), "{name:?}: {}", e.text());
            let cfg = Config::load(&e.cfg).unwrap();
            assert_eq!(cfg.items, [tool], "{name:?}");
            assert!(cfg.kept_plugins.is_empty(), "{name:?}");
        }

        // 적은 구분이 먼저입니다.
        let e = fixture();
        let tool = e
            .item_add(replace(Some("demo-tools"), Some(Scope::Company)))
            .unwrap();
        assert_eq!(tool.scope, Some(Scope::Company));
        assert!(!e.text().contains("[[plugins]]"), "{}", e.text());

        // 이름이 같아도 도구가 아닌 항목(스킬)은 옛 항목의 구분을 잇지 않고 보통의 기본값(회사)입니다.
        // 옛 항목을 대신하지 않으므로 옛 항목은 파일에 남습니다.
        let e = fixture();
        let skill = e.item_add(new_item(ItemKind::Skill, "demo-tools")).unwrap();
        assert_eq!(skill.scope, Some(Scope::Company));
        assert!(e.text().contains("[[plugins]]"), "{}", e.text());
        assert_eq!(Config::load(&e.cfg).unwrap().kept_plugins.len(), 1);

        // 옛 항목의 폴더를 옛 항목에 적힌 꼴(`~/tools/demo-tools`)과 달리 적어도(홈 아래 절대 경로, `~//…`,
        // 링크를 지나는 경로) 같은 폴더라 옛 항목의 구분(개인)을 잇습니다.
        for spelling in [
            "{home}/tools/demo-tools",
            "~//tools/demo-tools",
            "~/tools-link/demo-tools",
        ] {
            let e = fixture();
            std::os::unix::fs::symlink(e.home.join("tools"), e.home.join("tools-link")).unwrap();
            let path = spelling.replace("{home}", &e.home.to_string_lossy());
            let tool = e.item_add(new_tool(&path)).unwrap();
            assert_eq!(tool.name, "demo-tools", "{spelling}");
            assert_eq!(tool.scope, Some(Scope::Personal), "{spelling}");
            assert!(
                !e.text().contains("[[plugins]]"),
                "{spelling}: {}",
                e.text()
            );
            assert!(Config::load(&e.cfg).unwrap().kept_plugins.is_empty());
        }

        // 이름만 같은 다른 폴더(`~/work/demo-tools`)의 저장소를 구분 없이 등록하면 보통의 기본값(회사)입니다.
        // 그 이름의 도구가 생기므로 옛 항목은 그 저장에서 사라집니다.
        let e = fixture();
        e.repo("work/demo-tools", &[("origin", URL_ORIGIN)]);
        let elsewhere = e.item_add(new_tool("~/work/demo-tools")).unwrap();
        assert_eq!(elsewhere.name, "demo-tools");
        assert_eq!(elsewhere.path.as_deref(), Some("~/work/demo-tools"));
        assert_eq!(elsewhere.scope, Some(Scope::Company));
        assert!(!e.text().contains("[[plugins]]"), "{}", e.text());
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(cfg.items, [elsewhere]);
        assert!(cfg.kept_plugins.is_empty());

        // 폴더(path)가 적혀 있지 않은 옛 항목은 어느 폴더에도 구분을 물려주지 않습니다.
        let e = fixture();
        write_config(
            &e,
            &format!(
                "{THIS_DEVICE}{}",
                KEPT_GIT.replace("path = \"~/tools/demo-tools\"\n", "")
            ),
            Some("demo-mac"),
        );
        assert_eq!(Config::load(&e.cfg).unwrap().kept_plugins[0].path(), None);
        let tool = e.item_add(new_tool("~/tools/demo-tools")).unwrap();
        assert_eq!(tool.scope, Some(Scope::Company));
        assert!(!e.text().contains("[[plugins]]"), "{}", e.text());

        // 폴더(path)가 상대 경로(`tools/demo-tools`)로 적힌 옛 항목도 어느 폴더도 아니라서(홈 아래로 읽지 않습니다)
        // 구분을 물려주지 않습니다. 구분 없이 등록한 도구는 회사로 저장됩니다.
        let e = fixture();
        write_config(
            &e,
            &format!(
                "{THIS_DEVICE}{}",
                KEPT_GIT.replace(
                    "path = \"~/tools/demo-tools\"",
                    "path = \"tools/demo-tools\"",
                )
            ),
            Some("demo-mac"),
        );
        assert_eq!(
            Config::load(&e.cfg).unwrap().kept_plugins[0].path(),
            Some("tools/demo-tools")
        );
        let tool = e.item_add(new_tool("~/tools/demo-tools")).unwrap();
        assert_eq!(tool.scope, Some(Scope::Company));
        assert_eq!(Config::load(&e.cfg).unwrap().items, [tool]);

        // 다른 이름(다른 폴더)으로 등록하면 보통의 기본값(회사)이고, 옛 항목은 파일에 그대로 남습니다.
        let e = fixture();
        let other = e.item_add(new_tool("~/tools/demo-other")).unwrap();
        assert_eq!(other.name, "demo-other");
        assert_eq!(other.scope, Some(Scope::Company));
        assert!(e.text().contains("[[plugins]]"), "{}", e.text());
        assert_eq!(Config::load(&e.cfg).unwrap().kept_plugins.len(), 1);
    }

    // 폴더 이름을 항목 이름으로 쓸 수 없는 저장소(이름에 `:`)는 조사가 알려 주는 대로 이름을 따로 정하면 도구로 등록됩니다.
    // 이름을 적지 않으면 폴더 이름이 이름이라 이름 규칙에 걸립니다.
    #[test]
    fn a_folder_whose_name_breaks_the_name_rule_registers_under_a_given_name() {
        let e = this_env();
        e.repo("tools/demo:kit", &[("origin", URL_ORIGIN)]);
        let before = e.text();
        assert_eq!(
            format!(
                "{:#}",
                e.item_add(new_tool("~/tools/demo:kit")).unwrap_err()
            ),
            "이름에는 `/`와 `:`를 쓸 수 없습니다"
        );
        assert_eq!(e.text(), before);
        let tool = e
            .item_add(AddItem {
                name: Some("demo-kit".into()),
                ..new_tool("~/tools/demo:kit")
            })
            .unwrap();
        assert_eq!(tool.name, "demo-kit");
        assert_eq!(tool.path.as_deref(), Some("~/tools/demo:kit"));
        assert_eq!(Config::load(&e.cfg).unwrap().items, [tool]);
    }

    // 도구 폴더는 제 git 저장소의 뿌리여야 합니다. (조사와 같은 inspect_git으로 봅니다)
    // 홈이 저장소일 때, git이 쓸 수 없는 빈 `.git` 폴더가 있는 폴더는 위쪽(홈) 저장소로 읽히므로 등록도, 폴더를 그리로
    // 옮기는 수정도 거절합니다. 보통의 클론과, `.git`이 파일인 연결된 작업 폴더(worktree)의 뿌리는 도구가 됩니다.
    #[test]
    fn a_tool_folder_must_be_the_root_of_its_own_repository() {
        let e = this_env();
        git_cmd(&e.home, &["init", "-q"]);
        commit_all(
            &e.home,
            &[("notes/a.txt", "demo"), ("tools/tracked/a.txt", "demo")],
        );
        // 홈 저장소가 안의 파일을 추적하는 폴더와 추적하지 않는 폴더에 빈 `.git` 폴더를 둡니다.
        for broken in ["tools/tracked", "tools/untracked"] {
            std::fs::create_dir_all(e.home.join(broken).join(".git")).unwrap();
        }
        let src = e.repo("src/demo-src", &[("origin", URL_ORIGIN)]);
        commit_file(&src, "a.txt", "demo");
        git_cmd(
            &e.home,
            &["clone", "-q", src.to_str().unwrap(), "tools/demo-clone"],
        );
        let worktree = e.home.join("tools/demo-wt");
        git_cmd(
            &src,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "demo-wt",
                worktree.to_str().unwrap(),
            ],
        );
        assert!(worktree.join(".git").is_file());
        let clone = e.item_add(new_tool("~/tools/demo-clone")).unwrap();
        assert_eq!(clone.path.as_deref(), Some("~/tools/demo-clone"));
        let before = e.text();

        for broken in ["~/tools/tracked", "~/tools/untracked"] {
            assert_eq!(
                format!("{:#}", e.item_add(new_tool(broken)).unwrap_err()),
                "git 저장소가 아닌 폴더는 도구로 등록할 수 없습니다",
                "{broken}"
            );
            let req = EditItem {
                path: Some(broken.to_string()),
                ..keep_item()
            };
            assert_eq!(
                format!(
                    "{:#}",
                    e.item_edit(ItemKind::Tool, "demo-clone", req).unwrap_err()
                ),
                "git 저장소가 아닌 폴더는 도구로 등록할 수 없습니다",
                "{broken}"
            );
        }
        assert_eq!(e.text(), before);
        let linked = e.item_add(new_tool("~/tools/demo-wt")).unwrap();
        assert_eq!(linked.path.as_deref(), Some("~/tools/demo-wt"));
        assert_eq!(linked.remote, None);
    }

    #[test]
    fn one_folder_is_a_project_or_a_tool() {
        let e = this_env();
        let proj = e.repo("code/proj", &[]);
        let tools = e.repo("tools/demo-tools", &[("origin", URL_ORIGIN)]);
        e.repo("tools/demo-2", &[]);
        e.add(folder("~/code/proj", Scope::Company)).unwrap();
        let tool = e
            .item_add(new_tool(&format!("{}/", tools.display())))
            .unwrap();
        assert_eq!(tool.path.as_deref(), Some("~/tools/demo-tools"));
        e.item_add(new_tool("~/tools/demo-2")).unwrap();
        let before = e.text();
        // 같은 폴더를 `~/…`, 절대 경로, 끝에 `/`를 붙인 꼴로 적어도 같은 폴더로 봅니다.
        let forms = |dir: &Path, home_form: &str| {
            [
                home_form.to_string(),
                dir.display().to_string(),
                format!("{}/", dir.display()),
                format!("{home_form}/"),
            ]
        };

        // 프로젝트로 등록한 폴더를 도구로 등록할 수 없습니다.
        for path in forms(&proj, "~/code/proj") {
            assert_eq!(
                format!("{:#}", e.item_add(new_tool(&path)).unwrap_err()),
                "프로젝트로 등록한 폴더입니다: proj",
                "{path}"
            );
        }
        // 도구로 등록한 폴더를 프로젝트로 등록할 수 없습니다.
        for path in forms(&tools, "~/tools/demo-tools") {
            let req = AddProject {
                name: Some("other".to_string()),
                ..folder(&path, Scope::Company)
            };
            assert_eq!(
                format!("{:#}", e.add(req).unwrap_err()),
                "도구로 등록한 폴더입니다: demo-tools",
                "{path}"
            );
        }
        // 프로젝트의 폴더를 그 폴더로 옮겨도 거절합니다.
        for path in forms(&tools, "~/tools/demo-tools") {
            let err = e
                .edit(
                    "proj",
                    EditProject {
                        path: Some(path.clone()),
                        ..no_change()
                    },
                )
                .unwrap_err();
            assert_eq!(
                format!("{err:#}"),
                "도구로 등록한 폴더입니다: demo-tools",
                "{path}"
            );
        }
        // 도구의 폴더를 프로젝트 폴더나 다른 도구의 폴더로 옮겨도 거절합니다.
        let move_tool = |path: &str| {
            let req = EditItem {
                path: Some(path.to_string()),
                ..keep_item()
            };
            format!(
                "{:#}",
                e.item_edit(ItemKind::Tool, "demo-tools", req).unwrap_err()
            )
        };
        assert_eq!(
            move_tool(proj.to_str().unwrap()),
            "프로젝트로 등록한 폴더입니다: proj"
        );
        assert_eq!(
            move_tool("~/tools/demo-2/"),
            "이미 도구로 등록한 폴더입니다: demo-2"
        );
        assert_eq!(e.text(), before);

        // 자기 폴더를 다른 꼴로 다시 적는 수정은 됩니다. (자기 자신과는 견주지 않습니다)
        let same = EditItem {
            path: Some(format!("{}/", tools.display())),
            ..keep_item()
        };
        let kept = e.item_edit(ItemKind::Tool, "demo-tools", same).unwrap();
        assert_eq!(kept.path.as_deref(), Some("~/tools/demo-tools"));
        let same = EditProject {
            path: Some(proj.to_str().unwrap().to_string()),
            ..no_change()
        };
        assert_eq!(
            e.edit("proj", same).unwrap().path.as_deref(),
            Some("~/code/proj")
        );
    }

    // 이 장비 표시를 demo-mini에서 demo-mac으로 옮긴 뒤처럼, 도구 넷이 다른 장비 demo-mini에 남은 설정 글입니다.
    const MINI_TOOLS: &str = r#"config_version = 1

[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"

[[devices]]
name = "demo-mini"
kind = "pc"
scope = "company"

[[items]]
device = "demo-mini"
kind = "tool"
name = "demo-old-a"
scope = "company"
path = "~/tools/demo-a"

[[items]]
device = "demo-mini"
kind = "tool"
name = "demo-old-b"
scope = "company"
path = "~/tools/demo-b"

[[items]]
device = "demo-mini"
kind = "tool"
name = "demo-old-c"
scope = "company"
path = "~/tools/demo-c"

[[items]]
device = "demo-mini"
kind = "tool"
name = "demo-old-d"
scope = "company"
path = "~/tools/demo-d"
"#;

    // 다른 장비의 도구에 적힌 폴더는 그 장비의 것이라, 이 장비에서 도구나 프로젝트로 등록하거나 그리로 옮길 수 있습니다.
    // 이 장비의 도구가 쓰는 폴더는 지금처럼 거절합니다.
    #[test]
    fn a_folder_written_on_another_devices_tool_is_free_on_this_device() {
        let e = env();
        for rel in [
            "tools/demo-a",
            "tools/demo-b",
            "tools/demo-c",
            "tools/demo-d",
        ] {
            e.repo(rel, &[]);
        }
        write_config(&e, MINI_TOOLS, Some("demo-mac"));
        let tool = e.item_add(new_tool("~/tools/demo-a")).unwrap();
        assert_eq!(tool.path.as_deref(), Some("~/tools/demo-a"));
        e.add(AddProject {
            name: Some("demo-proj".to_string()),
            ..folder("~/tools/demo-b", Scope::Company)
        })
        .unwrap();
        e.item_edit(
            ItemKind::Tool,
            "demo-a",
            EditItem {
                path: Some("~/tools/demo-c".to_string()),
                ..keep_item()
            },
        )
        .unwrap();
        e.edit(
            "demo-proj",
            EditProject {
                path: Some("~/tools/demo-d".to_string()),
                ..no_change()
            },
        )
        .unwrap();

        // 이 장비의 도구 demo-a가 쓰는 폴더입니다.
        let taken = AddItem {
            name: Some("demo-z".to_string()),
            ..new_tool("~/tools/demo-c")
        };
        assert_eq!(
            format!("{:#}", e.item_add(taken).unwrap_err()),
            "이미 도구로 등록한 폴더입니다: demo-a"
        );
        let project = AddProject {
            name: Some("demo-proj-2".to_string()),
            ..folder("~/tools/demo-c", Scope::Company)
        };
        assert_eq!(
            format!("{:#}", e.add(project).unwrap_err()),
            "도구로 등록한 폴더입니다: demo-a"
        );
    }

    // 같은 폴더를 `..`, 겹친 `/`, 링크를 지나는 경로로 달리 적어도 같은 폴더로 봅니다. (둘 다 있으면 실제 경로로 견줍니다)
    // 상대 경로는 그것이 가리키는 폴더로, `..` 없이 저장합니다. 링크를 지나는 경로는 적힌 그대로 저장합니다.
    #[test]
    fn respelled_folders_are_the_same_folder() {
        let e = this_env();
        let kit = e.repo("tools/demo-kit", &[("origin", URL_ORIGIN)]);
        let code = e.home.join("code");
        e.add(folder("~/code/demo", Scope::Company)).unwrap();
        // ~/code에서 `../tools/demo-kit`로 등록하면 `~/tools/demo-kit`로 저장합니다.
        let tool = add_item(&e.cfg, &e.home, &code, new_tool("../tools/demo-kit")).unwrap();
        assert_eq!(tool.path.as_deref(), Some("~/tools/demo-kit"));
        assert!(!e.text().contains(".."), "{}", e.text());
        std::os::unix::fs::symlink(&kit, e.home.join("kit-link")).unwrap();
        let before = e.text();

        // 그 폴더는 프로젝트로 등록할 수 없고, 프로젝트를 그리로 옮길 수도 없습니다.
        for path in ["~/tools/demo-kit", "~/tools//demo-kit", "~/kit-link"] {
            let req = AddProject {
                name: Some("other".to_string()),
                ..folder(path, Scope::Company)
            };
            assert_eq!(
                format!("{:#}", e.add(req).unwrap_err()),
                "도구로 등록한 폴더입니다: demo-kit",
                "{path}"
            );
            let req = EditProject {
                path: Some(path.to_string()),
                ..no_change()
            };
            assert_eq!(
                format!("{:#}", e.edit("demo", req).unwrap_err()),
                "도구로 등록한 폴더입니다: demo-kit",
                "{path}"
            );
        }
        // 다른 도구로도 등록할 수 없습니다. (`~/code/demo`에서 `../../tools/demo-kit`)
        let cwd_demo = code.join("demo");
        for (cwd, path) in [
            (e.home.as_path(), "~/tools//demo-kit"),
            (cwd_demo.as_path(), "../../tools/demo-kit"),
            (e.home.as_path(), "~/tools/./demo-kit/"),
            (e.home.as_path(), "~/kit-link"),
        ] {
            let req = AddItem {
                name: Some("demo-kit-2".into()),
                ..new_tool(path)
            };
            assert_eq!(
                format!("{:#}", add_item(&e.cfg, &e.home, cwd, req).unwrap_err()),
                "이미 도구로 등록한 폴더입니다: demo-kit",
                "{path}"
            );
        }
        // 거꾸로, 링크로 적은 프로젝트 폴더도 도구로 등록할 수 없습니다.
        std::os::unix::fs::symlink(e.home.join("code/demo"), e.home.join("demo-link")).unwrap();
        e.repo("code/demo", &[]);
        assert_eq!(
            format!("{:#}", e.item_add(new_tool("~/demo-link")).unwrap_err()),
            "프로젝트로 등록한 폴더입니다: demo"
        );
        assert_eq!(e.text(), before);
    }

    #[test]
    fn same_name_is_allowed_across_kinds() {
        let e = this_env();
        e.repo("tools/demo", &[]);
        let tool = e.item_add(new_tool("~/tools/demo")).unwrap();
        let program = e.item_add(new_item(ItemKind::Program, "demo")).unwrap();
        let skill = e.item_add(new_item(ItemKind::Skill, "demo")).unwrap();
        assert_eq!(
            [&tool.name, &program.name, &skill.name],
            ["demo", "demo", "demo"]
        );
        assert_eq!(
            Config::load(&e.cfg).unwrap().items,
            vec![tool, program, skill]
        );
    }

    #[test]
    fn company_marketplace_cannot_be_personal() {
        let e = this_env();
        markets(&e, &["corp-market"], &[]);
        let before = e.text();
        let text = "회사 마켓플레이스의 것은 개인으로 등록할 수 없습니다";
        let personal = |kind: ItemKind, name: &str| AddItem {
            scope: Some(Scope::Personal),
            ..new_item(kind, name)
        };
        let refused = |req: AddItem| format!("{:#}", e.item_add(req).unwrap_err());
        assert_eq!(
            refused(personal(ItemKind::ClaudePlugin, "demo@corp-market")),
            text
        );
        assert_eq!(
            refused(personal(ItemKind::Marketplace, "corp-market")),
            text
        );
        // 목록과는 앞뒤 공백·대소문자를 무시하고 견줍니다.
        assert_eq!(
            refused(personal(ItemKind::ClaudePlugin, "demo@Corp-Market")),
            text
        );
        assert_eq!(e.text(), before);

        // 회사로는 등록되고, 구분을 적지 않아도 회사입니다.
        let plugin = e
            .item_add(AddItem {
                scope: Some(Scope::Company),
                ..new_item(ItemKind::ClaudePlugin, "demo@corp-market")
            })
            .unwrap();
        assert_eq!(plugin.scope, Some(Scope::Company));
        let market = e
            .item_add(new_item(ItemKind::Marketplace, "corp-market"))
            .unwrap();
        assert_eq!(market.scope, Some(Scope::Company));

        // 고쳐서 개인으로 바꾸는 것도 거절합니다.
        let before = e.text();
        for (kind, name) in [
            (ItemKind::ClaudePlugin, "demo@corp-market"),
            (ItemKind::Marketplace, "corp-market"),
        ] {
            let req = EditItem {
                scope: Some(Scope::Personal),
                ..keep_item()
            };
            let err = e.item_edit(kind, name, req).unwrap_err();
            assert_eq!(format!("{err:#}"), text, "{name}");
        }
        assert_eq!(e.text(), before);
        // 회사 목록에 없는 마켓플레이스의 것은 개인으로 등록됩니다.
        let other = e
            .item_add(personal(ItemKind::ClaudePlugin, "demo@demo-market"))
            .unwrap();
        assert_eq!(other.scope, Some(Scope::Personal));
    }

    #[test]
    fn edit_changes_only_the_given_fields() {
        let e = this_env();
        e.repo(
            "tools/demo-tools",
            &[("backup", URL_BACKUP), ("origin", URL_ORIGIN)],
        );
        e.repo(
            "tools/moved",
            &[("backup", URL_BACKUP), ("origin", URL_ORIGIN)],
        );
        e.repo("tools/origin-only", &[("origin", URL_ORIGIN)]);
        let tool = e.item_add(new_tool("~/tools/demo-tools")).unwrap();
        e.item_add(AddItem {
            command: Some("demo".into()),
            source: Some("npm:demo-cli".into()),
            ..new_item(ItemKind::Program, "demo-cli")
        })
        .unwrap();
        let program = |req: EditItem| e.item_edit(ItemKind::Program, "demo-cli", req);
        let tool_edit = |req: EditItem| e.item_edit(ItemKind::Tool, "demo-tools", req);

        // 명령을 지우면 읽는 곳은 그대로입니다.
        let cleared = program(EditItem {
            command: Some(None),
            ..keep_item()
        })
        .unwrap();
        assert_eq!(cleared.command, None);
        assert_eq!(cleared.source.as_deref(), Some("npm:demo-cli"));
        // 읽는 곳을 바꾸면 명령은 (지운 채) 그대로입니다.
        let changed = program(EditItem {
            source: Some(Some("github:demo/demo-cli".into())),
            ..keep_item()
        })
        .unwrap();
        assert_eq!(changed.command, None);
        assert_eq!(changed.source.as_deref(), Some("github:demo/demo-cli"));
        // 명령을 다시 적고(앞뒤 공백은 뗍니다) 읽는 곳을 지웁니다.
        let again = program(EditItem {
            command: Some(Some(" demo-bin ".into())),
            source: Some(None),
            ..keep_item()
        })
        .unwrap();
        assert_eq!(again.command.as_deref(), Some("demo-bin"));
        assert_eq!(again.source, None);
        assert_eq!(again.scope, None);

        // 도구의 원격을 바꾸면 폴더와 구분은 그대로입니다. origin으로 돌리면 칸이 빕니다.
        let backup = tool_edit(EditItem {
            remote: Some("backup".into()),
            ..keep_item()
        })
        .unwrap();
        assert_eq!(backup.remote.as_deref(), Some("backup"));
        assert_eq!(backup.path, tool.path);
        assert_eq!(backup.scope, tool.scope);
        // 폴더를 옮기면 적어 둔 원격 이름을 새 저장소에서 다시 봅니다. 있으면 그대로입니다.
        let moved = tool_edit(EditItem {
            path: Some("~/tools/moved".into()),
            ..keep_item()
        })
        .unwrap();
        assert_eq!(moved.path.as_deref(), Some("~/tools/moved"));
        assert_eq!(moved.remote.as_deref(), Some("backup"));
        let origin = tool_edit(EditItem {
            remote: Some("origin".into()),
            ..keep_item()
        })
        .unwrap();
        assert_eq!(origin.remote, None);
        assert_eq!(origin.path.as_deref(), Some("~/tools/moved"));
        // 구분만 바꾸면 그것만 바뀝니다.
        let personal = tool_edit(EditItem {
            scope: Some(Scope::Personal),
            ..keep_item()
        })
        .unwrap();
        assert_eq!(
            personal,
            ItemConfig {
                scope: Some(Scope::Personal),
                ..origin.clone()
            }
        );
        // 바꾼 값이 설정에 남습니다.
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(
            cfg.find_local_item(ItemKind::Program, "demo-cli"),
            Some(&again)
        );
        assert_eq!(
            cfg.find_local_item(ItemKind::Tool, "demo-tools"),
            Some(&personal)
        );

        // 고칠 때도 등록할 때와 같은 검사이고, 거절하면 설정이 그대로입니다.
        tool_edit(EditItem {
            remote: Some("backup".into()),
            ..keep_item()
        })
        .unwrap();
        let before = e.text();
        let refused = |result: anyhow::Result<ItemConfig>| format!("{:#}", result.unwrap_err());
        assert_eq!(
            refused(tool_edit(EditItem {
                remote: Some("nope".into()),
                ..keep_item()
            })),
            "그 이름의 원격이 없습니다: nope"
        );
        // 적어 둔 원격(backup)이 없는 저장소로는 옮길 수 없습니다.
        assert_eq!(
            refused(tool_edit(EditItem {
                path: Some("~/tools/origin-only".into()),
                ..keep_item()
            })),
            "그 이름의 원격이 없습니다: backup"
        );
        assert_eq!(
            refused(tool_edit(EditItem {
                path: Some("~/code/demo".into()),
                ..keep_item()
            })),
            "git 저장소가 아닌 폴더는 도구로 등록할 수 없습니다"
        );
        assert_eq!(
            refused(tool_edit(EditItem {
                path: Some("~/tools/nope".into()),
                ..keep_item()
            })),
            "폴더를 찾을 수 없습니다: ~/tools/nope"
        );
        assert_eq!(
            refused(program(EditItem {
                source: Some(Some("pypi:demo".into())),
                ..keep_item()
            })),
            "최신을 읽는 곳은 npm:<패키지>, github:<주인>/<저장소>, endoflife:<제품> 가운데 하나로 적으세요"
        );
        // 종류에 맞지 않는 칸은 지우라는 요청이라도 거절합니다.
        assert_eq!(
            refused(program(EditItem {
                scope: Some(Scope::Company),
                ..keep_item()
            })),
            "프로그램에는 구분을(를) 쓸 수 없습니다"
        );
        assert_eq!(
            refused(program(EditItem {
                path: Some("~/tools/moved".into()),
                ..keep_item()
            })),
            "프로그램에는 폴더을(를) 쓸 수 없습니다"
        );
        assert_eq!(
            refused(tool_edit(EditItem {
                command: Some(None),
                ..keep_item()
            })),
            "도구에는 명령을(를) 쓸 수 없습니다"
        );
        assert_eq!(
            refused(tool_edit(EditItem {
                source: Some(Some("npm:demo".into())),
                ..keep_item()
            })),
            "도구에는 최신을 읽는 곳을(를) 쓸 수 없습니다"
        );
        assert_eq!(e.text(), before);
    }

    // 원격 이름 없이 도구의 폴더만 옮기면, 지금 견주는 원격(적어 둔 이름, 없으면 origin)을 새 저장소에서 찾습니다.
    // 새 저장소에 원격이 하나도 없으면 견줄 것이 없어 원격 칸을 비웁니다.
    #[test]
    fn moving_a_tool_keeps_its_remote_or_asks_for_one() {
        let e = this_env();
        e.repo(
            "tools/mini",
            &[("demo-remote", URL_BACKUP), ("origin", URL_ORIGIN)],
        );
        e.repo("tools/start", &[("origin", URL_ORIGIN)]);
        e.repo("tools/origin-only", &[("origin", URL_ORIGIN)]);
        e.repo("tools/backup-only", &[("backup", URL_BACKUP)]);
        e.repo(
            "tools/with-origin",
            &[("backup", URL_BACKUP), ("origin", URL_ORIGIN)],
        );
        e.repo("tools/bare-a", &[]);
        e.repo("tools/bare-b", &[]);
        let mini = e
            .item_add(AddItem {
                name: Some("demo-mini".into()),
                remote: Some("demo-remote".into()),
                ..new_tool("~/tools/mini")
            })
            .unwrap();
        assert_eq!(mini.remote.as_deref(), Some("demo-remote"));
        let plain = e
            .item_add(AddItem {
                name: Some("demo-plain".into()),
                ..new_tool("~/tools/start")
            })
            .unwrap();
        assert_eq!(plain.remote, None);
        let move_to = |name: &str, path: &str| {
            let req = EditItem {
                path: Some(path.to_string()),
                ..keep_item()
            };
            e.item_edit(ItemKind::Tool, name, req)
        };
        let before = e.text();

        // 적어 둔 이름(demo-remote)이 없는 저장소로는 옮길 수 없습니다.
        assert_eq!(
            format!(
                "{:#}",
                move_to("demo-mini", "~/tools/origin-only").unwrap_err()
            ),
            "그 이름의 원격이 없습니다: demo-remote"
        );
        // origin과 견주는 도구는 원격이 있는데 origin이 없는 저장소로 옮길 수 없습니다.
        assert_eq!(
            format!(
                "{:#}",
                move_to("demo-plain", "~/tools/backup-only").unwrap_err()
            ),
            "origin 원격이 없습니다. 견줄 원격의 이름을 적으세요: backup"
        );
        assert_eq!(e.text(), before);

        // origin이 있는 저장소로는 옮겨지고, 원격 칸은 빈 채입니다.
        let moved = move_to("demo-plain", "~/tools/with-origin").unwrap();
        assert_eq!(moved.path.as_deref(), Some("~/tools/with-origin"));
        assert_eq!(moved.remote, None);
        // 원격이 없는 저장소로는 어느 도구든 옮겨지고, 적어 둔 원격 이름은 지웁니다.
        let bare = move_to("demo-mini", "~/tools/bare-a").unwrap();
        assert_eq!(bare.path.as_deref(), Some("~/tools/bare-a"));
        assert_eq!(bare.remote, None);
        let bare = move_to("demo-plain", "~/tools/bare-b").unwrap();
        assert_eq!(bare.remote, None);
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(
            cfg.find_local_item(ItemKind::Tool, "demo-mini")
                .unwrap()
                .remote,
            None
        );
        // 원격 이름을 적으면 지금처럼 그 이름이 그 저장소에 있어야 합니다.
        let req = EditItem {
            path: Some("~/tools/backup-only".into()),
            remote: Some("backup".into()),
            ..keep_item()
        };
        let named = e.item_edit(ItemKind::Tool, "demo-mini", req).unwrap();
        assert_eq!(named.remote.as_deref(), Some("backup"));
    }

    // 빈 글은 고칠 때도 등록할 때와 같게 봅니다. 빈 폴더는 지금 폴더(cwd)로 읽지 않고 `폴더를 입력하세요`로 거절하고,
    // 빈 원격 이름·명령·읽는 곳은 적지 않은 것입니다. (등록할 때는 기본값이나 없음, 고칠 때는 지금 값 그대로)
    // 어느 쪽도 설정을 바꾸지 않고, 항목의 보고서에 있는 지난 결과를 지우지 않습니다.
    #[test]
    fn blank_values_on_edit_behave_as_on_add() {
        let e = this_env();
        e.repo(
            "tools/demo",
            &[("backup", URL_BACKUP), ("origin", URL_ORIGIN)],
        );
        // cwd로 쓸 다른 저장소입니다. (원격도 같습니다) 빈 폴더를 이곳으로 읽으면 도구가 조용히 이 폴더로 옮겨집니다.
        let other = e.repo(
            "tools/other",
            &[("backup", URL_BACKUP), ("origin", URL_ORIGIN)],
        );

        // 등록할 때: 빈 폴더는 거절하고, 빈 원격 이름은 기본값(origin → 칸을 비움), 빈 명령·읽는 곳은 없음입니다.
        assert_eq!(
            format!("{:#}", e.item_add(new_tool("  ")).unwrap_err()),
            "폴더를 입력하세요"
        );
        let tool = e
            .item_add(AddItem {
                remote: Some(" ".into()),
                ..new_tool("~/tools/demo")
            })
            .unwrap();
        assert_eq!(tool.remote, None);
        let program = e
            .item_add(AddItem {
                command: Some(" ".into()),
                source: Some("".into()),
                ..new_item(ItemKind::Program, "demo-cli")
            })
            .unwrap();
        assert_eq!((&program.command, &program.source), (&None, &None));

        // 고칠 값을 적어 두고 두 보고서에 두 항목의 줄과 결과를 둡니다.
        e.item_edit(
            ItemKind::Tool,
            "demo",
            EditItem {
                remote: Some("backup".into()),
                ..keep_item()
            },
        )
        .unwrap();
        e.item_edit(
            ItemKind::Program,
            "demo-cli",
            EditItem {
                command: Some(Some("demo-bin".into())),
                source: Some(Some("npm:demo-cli".into())),
                ..keep_item()
            },
        )
        .unwrap();
        let rows = [(ItemKind::Tool, "demo"), (ItemKind::Program, "demo-cli")];
        e.write_item_rows(&rows);
        let config_before = e.text();
        let personal = e.report_text(ReportFile::Personal);
        let local = e.report_text(ReportFile::Local);

        // 고칠 때 빈 폴더는 거절합니다. cwd가 홈이어도, 다른 저장소여도 같습니다.
        for cwd in [e.home.as_path(), other.as_path()] {
            for blank in ["", "  "] {
                let err = when_free(|| {
                    let req = EditItem {
                        path: Some(blank.to_string()),
                        ..keep_item()
                    };
                    let item = ItemRef {
                        device: None,
                        kind: ItemKind::Tool,
                        name: "demo".into(),
                    };
                    edit_item(&e.cfg, &e.data, &e.home, cwd, item, req)
                })
                .unwrap_err();
                assert_eq!(
                    format!("{err:#}"),
                    "폴더를 입력하세요",
                    "{blank:?} {}",
                    cwd.display()
                );
            }
        }
        // 거절된 수정은 설정도 두 보고서도 건드리지 않습니다.
        assert_eq!(e.text(), config_before);
        assert_eq!(e.report_text(ReportFile::Personal), personal);
        assert_eq!(e.report_text(ReportFile::Local), local);
        // 빈 원격 이름은 적지 않은 것이라 지금 값(backup) 그대로입니다.
        for blank in ["", "  "] {
            let req = EditItem {
                remote: Some(blank.to_string()),
                ..keep_item()
            };
            let kept = e.item_edit(ItemKind::Tool, "demo", req).unwrap();
            assert_eq!(kept.remote.as_deref(), Some("backup"), "{blank:?}");
            assert_eq!(kept.path.as_deref(), Some("~/tools/demo"));
        }
        // 빈 명령·읽는 곳도 적지 않은 것이라 지금 값 그대로입니다. (지우려면 Some(None))
        for blank in ["", "  "] {
            let req = EditItem {
                command: Some(Some(blank.to_string())),
                ..keep_item()
            };
            let kept = e.item_edit(ItemKind::Program, "demo-cli", req).unwrap();
            assert_eq!(kept.command.as_deref(), Some("demo-bin"), "{blank:?}");
            let req = EditItem {
                source: Some(Some(blank.to_string())),
                ..keep_item()
            };
            let kept = e.item_edit(ItemKind::Program, "demo-cli", req).unwrap();
            assert_eq!(kept.source.as_deref(), Some("npm:demo-cli"), "{blank:?}");
        }

        // 설정은 그대로이고, 바뀐 칸이 없으므로 두 항목의 보고서(회사) 파일은 다시 쓰지 않습니다.
        // 개인 보고서에서는 두 항목의 줄과 결과가 빠집니다. 프로그램도 이 장비(회사)의 보고서가 제 보고서입니다.
        assert_eq!(e.text(), config_before);
        assert_eq!(e.report_text(ReportFile::Local), local);
        e.assert_items_in(ReportFile::Local, &rows);
        e.assert_items_in(ReportFile::Personal, &[]);
    }

    #[test]
    fn edit_purges_previous_results_when_planned() {
        let e = env();
        add(&e, "demo-mac", DeviceKind::Pc, Scope::Personal, true).unwrap();
        e.repo(
            "tools/demo",
            &[("backup", URL_BACKUP), ("origin", URL_ORIGIN)],
        );
        e.repo(
            "tools/demo-moved",
            &[("backup", URL_BACKUP), ("origin", URL_ORIGIN)],
        );
        e.item_add(new_tool("~/tools/demo")).unwrap();
        e.item_add(AddItem {
            source: Some("npm:demo-cli".into()),
            ..new_item(ItemKind::Program, "demo-cli")
        })
        .unwrap();
        // 고치는 항목 말고도, 이름이 같은 다른 종류의 항목과 이름이 비슷한 프로그램의 줄을 둡니다.
        let all = [
            (ItemKind::Tool, "demo"),
            (ItemKind::Skill, "demo"),
            (ItemKind::Program, "demo-cli"),
            (ItemKind::Program, "demo"),
        ];
        let without = |gone: (ItemKind, &'static str)| -> Vec<(ItemKind, &'static str)> {
            all.iter().copied().filter(|item| *item != gone).collect()
        };
        let tool = |req: EditItem| e.item_edit(ItemKind::Tool, "demo", req).unwrap();
        let program = |req: EditItem| e.item_edit(ItemKind::Program, "demo-cli", req).unwrap();

        // 도구의 구분을 바꾸면 그 도구의 줄과 결과가 두 보고서에서 사라집니다.
        e.write_item_rows(&all);
        e.assert_items_left(&all);
        tool(EditItem {
            scope: Some(Scope::Personal),
            ..keep_item()
        });
        e.assert_items_left(&without((ItemKind::Tool, "demo")));
        // 원격 이름을 바꿔도 사라집니다.
        e.write_item_rows(&all);
        tool(EditItem {
            remote: Some("backup".into()),
            ..keep_item()
        });
        e.assert_items_left(&without((ItemKind::Tool, "demo")));
        // 폴더를 바꿔도 사라집니다.
        e.write_item_rows(&all);
        tool(EditItem {
            path: Some("~/tools/demo-moved".into()),
            ..keep_item()
        });
        e.assert_items_left(&without((ItemKind::Tool, "demo")));

        // 프로그램의 명령이나 읽는 곳을 바꾸면 그 프로그램의 줄과 결과만 사라집니다.
        e.write_item_rows(&all);
        program(EditItem {
            command: Some(Some("demo-bin".into())),
            ..keep_item()
        });
        e.assert_items_left(&without((ItemKind::Program, "demo-cli")));
        e.write_item_rows(&all);
        program(EditItem {
            source: Some(Some("github:demo/demo-cli".into())),
            ..keep_item()
        });
        e.assert_items_left(&without((ItemKind::Program, "demo-cli")));

        // 바뀐 것이 없는 수정은 그 항목의 보고서 파일(개인으로 고친 도구와 개인 이 장비의 프로그램은 personal.json)을 다시 쓰지 않습니다.
        // 빈 요청과, 지금과 같은 값을 다른 꼴로 적은 요청입니다. 다른 쪽 보고서에서는 그 도구와 프로그램의 줄과 결과만 빠집니다.
        e.write_item_rows(&all);
        let personal = e.report_text(ReportFile::Personal);
        tool(keep_item());
        program(keep_item());
        tool(EditItem {
            scope: Some(Scope::Personal),
            path: Some(format!("{}/", e.home.join("tools/demo-moved").display())),
            remote: Some(" backup ".into()),
            ..keep_item()
        });
        program(EditItem {
            command: Some(Some("demo-bin".into())),
            source: Some(Some("github:demo/demo-cli".into())),
            ..keep_item()
        });
        assert_eq!(e.report_text(ReportFile::Personal), personal);
        e.assert_items_in(ReportFile::Personal, &all);
        e.assert_items_in(
            ReportFile::Local,
            &[(ItemKind::Skill, "demo"), (ItemKind::Program, "demo")],
        );
    }

    // 개인으로 적은 Claude 플러그인과 마켓플레이스의 마켓플레이스를 나중에 회사 목록에 넣으면 둘 다 이미 회사로 셉니다.
    // 그 뒤 적힌 구분을 회사로 고치면, 결과가 들어갈 보고서는 그대로여도 적힌 구분이 바뀌었으므로 지난 결과를 지웁니다.
    // (먼저 한 점검이 개인 보고서에 남긴 회사 것이 다음 점검까지 남지 않게)
    #[test]
    fn changing_the_stored_scope_purges_even_when_the_report_stays() {
        let e = this_env();
        markets(&e, &[], &["demo-market"]);
        let rows = [
            (ItemKind::ClaudePlugin, "demo-plugin@demo-market"),
            (ItemKind::Marketplace, "demo-market"),
        ];
        for (kind, name) in rows {
            let req = AddItem {
                scope: Some(Scope::Personal),
                ..new_item(kind, name)
            };
            assert_eq!(e.item_add(req).unwrap().scope, Some(Scope::Personal));
        }
        e.write_item_rows(&rows);
        assert!(e.report_text(ReportFile::Personal).contains("demo-market"));
        markets(&e, &["demo-market"], &[]);

        for (kind, name) in rows {
            let req = EditItem {
                scope: Some(Scope::Company),
                ..keep_item()
            };
            let edited = e.item_edit(kind, name, req).unwrap();
            assert_eq!(edited.scope, Some(Scope::Company), "{name}");
        }
        e.assert_items_left(&[]);
        assert!(!e.report_text(ReportFile::Personal).contains("demo-market"));
    }

    // 구분을 적지 않은 항목(설정 파일에 손으로 적은 것)은 적힌 구분을 견줄 때도 회사로 셉니다.
    // 회사로 고치면 구분 줄이 생길 뿐 바뀌는 것이 없어 지난 결과를 지우지 않고(두 보고서 파일을 다시 쓰지 않음),
    // 개인으로 고치면 회사 보고서에 있던 그 항목의 줄과 결과를 지웁니다.
    #[test]
    fn an_unset_scope_counts_as_company_when_an_edit_decides_to_purge() {
        let e = env();
        let rows = [(ItemKind::Skill, "demo")];
        // 적지 않은 구분은 회사라, 점검은 그 항목의 줄과 결과를 회사 보고서(local.json)에만 씁니다.
        // 명령이 저장한 뒤에 다시 쓰는 글이라 번호 줄을 적습니다. 없으면 예전 실행 파일이 저장한 것으로 보고 멈춥니다.
        let by_hand = || {
            write_config(
                &e,
                "config_version = 1\n[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n\n[[items]]\nkind = \"skill\"\nname = \"demo\"\n",
                Some("demo-mac"),
            );
            assert_eq!(Config::load(&e.cfg).unwrap().items[0].scope, None);
            e.write_item_rows(&rows);
            let mut personal = read_report(&e.data, ReportFile::Personal).unwrap().unwrap();
            personal.plugins.clear();
            personal.findings.clear();
            write_report(&e.data, &personal).unwrap();
            e.assert_items_in(ReportFile::Personal, &[]);
            e.assert_items_in(ReportFile::Local, &rows);
        };
        let to = |scope: Scope| {
            let req = EditItem {
                scope: Some(scope),
                ..keep_item()
            };
            e.item_edit(ItemKind::Skill, "demo", req).unwrap()
        };

        by_hand();
        let before = (
            e.aged_report(ReportFile::Personal),
            e.aged_report(ReportFile::Local),
        );
        assert_eq!(to(Scope::Company).scope, Some(Scope::Company));
        assert!(
            e.text().contains("name = \"demo\"\nscope = \"company\""),
            "{}",
            e.text()
        );
        let after = (
            e.report_stamp(ReportFile::Personal),
            e.report_stamp(ReportFile::Local),
        );
        assert_eq!(after, before);
        e.assert_items_in(ReportFile::Local, &rows);

        by_hand();
        assert_eq!(to(Scope::Personal).scope, Some(Scope::Personal));
        e.assert_items_left(&[]);
    }

    // 고친 뒤에는 그 항목의 줄과 결과가 그 항목의 보고서가 아닌 쪽에 남지 않습니다.
    // 점검이 개인 보고서에 줄을 쓴 뒤 설정 파일의 구분 줄을 손으로 회사로 바꾸면, 구분을 회사로 고치는 명령은 바꾸는 칸이
    // 없습니다(results_change가 아님). 그래도 개인 보고서에 남은 그 항목의 줄과 결과는 지웁니다.
    // 제 보고서(회사) 파일은 다시 쓰지 않고, 다른 항목의 줄과 결과는 남습니다.
    #[test]
    fn an_edit_to_the_scope_the_file_already_holds_clears_the_other_report() {
        let e = this_env();
        e.repo(
            "tools/demo",
            &[("backup", URL_BACKUP), ("origin", URL_ORIGIN)],
        );
        let personal = AddItem {
            scope: Some(Scope::Personal),
            ..new_tool("~/tools/demo")
        };
        e.item_add(personal).unwrap();
        e.item_add(new_item(ItemKind::Skill, "demo")).unwrap();
        let rows = [(ItemKind::Tool, "demo"), (ItemKind::Skill, "demo")];
        e.write_item_rows(&rows);
        hand_scope(&e, ItemKind::Tool, "demo", "personal", "company");
        let local = e.aged_report(ReportFile::Local);

        let req = EditItem {
            scope: Some(Scope::Company),
            ..keep_item()
        };
        let edited = e.item_edit(ItemKind::Tool, "demo", req).unwrap();
        assert_eq!(edited.scope, Some(Scope::Company));
        e.assert_items_in(ReportFile::Personal, &[(ItemKind::Skill, "demo")]);
        assert_eq!(e.report_stamp(ReportFile::Local), local);
        e.assert_items_in(ReportFile::Local, &rows);

        // 이미 맞는 상태에서 다시 고치면 어느 보고서도 다시 쓰지 않습니다.
        let personal = e.aged_report(ReportFile::Personal);
        let req = EditItem {
            scope: Some(Scope::Company),
            ..keep_item()
        };
        e.item_edit(ItemKind::Tool, "demo", req).unwrap();
        assert_eq!(e.report_stamp(ReportFile::Personal), personal);
        assert_eq!(e.report_stamp(ReportFile::Local), local);

        // 다른 쪽 보고서가 없으면 지울 것이 없습니다. 고치기는 되고 파일을 만들지 않습니다.
        let gone = e.data.join("reports/personal.json");
        std::fs::remove_file(&gone).unwrap();
        e.item_edit(ItemKind::Tool, "demo", keep_item()).unwrap();
        assert!(!gone.exists());
        assert_eq!(e.report_stamp(ReportFile::Local), local);
    }

    // 구분 줄을 손으로 바꾼 뒤 다른 칸(도구의 원격 이름)을 지금 값 그대로 고쳐도 같습니다.
    // 반대 방향(회사 → 개인)도 같아서, 회사 보고서에 남은 줄과 결과를 지우고 개인 보고서 파일은 다시 쓰지 않습니다.
    #[test]
    fn an_edit_of_another_field_clears_the_report_of_the_old_scope() {
        let e = this_env();
        e.repo(
            "tools/demo",
            &[("backup", URL_BACKUP), ("origin", URL_ORIGIN)],
        );
        let personal = AddItem {
            scope: Some(Scope::Personal),
            ..new_tool("~/tools/demo")
        };
        e.item_add(personal).unwrap();
        e.item_add(new_item(ItemKind::Skill, "demo")).unwrap();
        let rows = [(ItemKind::Tool, "demo"), (ItemKind::Skill, "demo")];
        let origin = || EditItem {
            remote: Some("origin".into()),
            ..keep_item()
        };

        e.write_item_rows(&rows);
        hand_scope(&e, ItemKind::Tool, "demo", "personal", "company");
        let local = e.aged_report(ReportFile::Local);
        let edited = e.item_edit(ItemKind::Tool, "demo", origin()).unwrap();
        assert_eq!((edited.scope, edited.remote), (Some(Scope::Company), None));
        e.assert_items_in(ReportFile::Personal, &[(ItemKind::Skill, "demo")]);
        assert_eq!(e.report_stamp(ReportFile::Local), local);

        e.write_item_rows(&rows);
        hand_scope(&e, ItemKind::Tool, "demo", "company", "personal");
        let personal = e.aged_report(ReportFile::Personal);
        let edited = e.item_edit(ItemKind::Tool, "demo", origin()).unwrap();
        assert_eq!(edited.scope, Some(Scope::Personal));
        e.assert_items_in(ReportFile::Local, &[(ItemKind::Skill, "demo")]);
        assert_eq!(e.report_stamp(ReportFile::Personal), personal);
        e.assert_items_in(ReportFile::Personal, &rows);
    }

    // 마켓플레이스가 회사 목록에 있어서만 회사였던 항목입니다. (적힌 구분은 개인) 목록에서 그 마켓플레이스를 손으로 빼면
    // 개인이 되고, 그 뒤 지금 구분(개인) 그대로 고치면 회사 보고서에 남은 줄과 결과를 지웁니다. 개인 보고서 파일은 다시 쓰지 않습니다.
    #[test]
    fn an_edit_after_the_company_list_lost_the_marketplace_clears_the_company_report() {
        let e = this_env();
        markets(&e, &[], &["demo-market"]);
        let rows = [
            (ItemKind::ClaudePlugin, "demo-plugin@demo-market"),
            (ItemKind::Marketplace, "demo-market"),
            (ItemKind::Skill, "demo"),
        ];
        for (kind, name) in rows {
            let req = AddItem {
                scope: Some(Scope::Personal),
                ..new_item(kind, name)
            };
            e.item_add(req).unwrap();
        }
        // 회사 목록에 있는 동안 점검이 회사 보고서에 줄을 씁니다.
        markets(&e, &["demo-market"], &[]);
        e.write_item_rows(&rows);
        markets(&e, &[], &["demo-market"]);
        let personal = e.aged_report(ReportFile::Personal);

        for (kind, name) in &rows[..2] {
            let req = EditItem {
                scope: Some(Scope::Personal),
                ..keep_item()
            };
            let edited = e.item_edit(*kind, name, req).unwrap();
            assert_eq!(edited.scope, Some(Scope::Personal), "{name}");
        }
        e.assert_items_in(ReportFile::Local, &[(ItemKind::Skill, "demo")]);
        assert_eq!(e.report_stamp(ReportFile::Personal), personal);
        e.assert_items_in(ReportFile::Personal, &rows);
    }

    #[test]
    fn remove_purges_and_keeps_similar_names() {
        let e = this_env();
        let demo = e.repo("tools/demo", &[]);
        e.repo("tools/demo-2", &[]);
        e.item_add(new_tool("~/tools/demo")).unwrap();
        e.item_add(new_tool("~/tools/demo-2")).unwrap();
        e.item_add(new_item(ItemKind::Skill, "demo")).unwrap();
        e.item_add(new_item(ItemKind::Program, "demo")).unwrap();
        e.item_add(new_item(ItemKind::Program, "demo-cli")).unwrap();
        e.write_item_rows(&[
            (ItemKind::Tool, "demo"),
            (ItemKind::Tool, "demo-2"),
            (ItemKind::Skill, "demo"),
            (ItemKind::Program, "demo"),
            (ItemKind::Program, "demo-cli"),
        ]);
        let registered = || -> Vec<String> {
            Config::load(&e.cfg)
                .unwrap()
                .items
                .iter()
                .map(|i| item_ref(i.kind, &i.name))
                .collect()
        };

        // tool demo를 지우면 tool demo-2와 skill demo, 프로그램 demo의 줄과 결과는 남습니다.
        e.item_remove(ItemKind::Tool, "demo").unwrap();
        e.assert_items_left(&[
            (ItemKind::Tool, "demo-2"),
            (ItemKind::Skill, "demo"),
            (ItemKind::Program, "demo"),
            (ItemKind::Program, "demo-cli"),
        ]);
        assert_eq!(
            registered(),
            [
                "tool/demo-2",
                "skill/demo",
                "program/demo",
                "program/demo-cli"
            ]
        );
        // 폴더는 건드리지 않습니다.
        assert!(demo.join(".git").exists());

        // 프로그램 demo를 지우면 demo-cli의 것은 남습니다.
        e.item_remove(ItemKind::Program, "demo").unwrap();
        e.assert_items_left(&[
            (ItemKind::Tool, "demo-2"),
            (ItemKind::Skill, "demo"),
            (ItemKind::Program, "demo-cli"),
        ]);
        assert_eq!(
            registered(),
            ["tool/demo-2", "skill/demo", "program/demo-cli"]
        );
    }

    #[test]
    fn edit_and_remove_refuse_while_a_check_runs() {
        let e = this_env();
        e.item_add(new_item(ItemKind::Skill, "demo-skill")).unwrap();
        e.write_item_rows(&[(ItemKind::Skill, "demo-skill")]);
        let config_before = e.text();
        let local_before = e.report_text(ReportFile::Local);
        std::fs::create_dir_all(&e.data).unwrap();
        let held = std::fs::File::create(e.data.join("check.lock")).unwrap();
        held.try_lock().unwrap();
        let busy =
            |err: anyhow::Error| matches!(err.downcast_ref::<CheckError>(), Some(CheckError::Busy));
        let scope = EditItem {
            scope: Some(Scope::Personal),
            ..keep_item()
        };
        let skill = || ItemRef {
            device: None,
            kind: ItemKind::Skill,
            name: "demo-skill".into(),
        };
        assert!(busy(
            edit_item(&e.cfg, &e.data, &e.home, &e.home, skill(), scope).unwrap_err()
        ));
        assert!(busy(remove_item(&e.cfg, &e.data, skill()).unwrap_err()));
        assert_eq!(e.text(), config_before);
        assert_eq!(e.report_text(ReportFile::Local), local_before);
        // 잠금이 풀리면 지울 수 있습니다.
        held.unlock().unwrap();
        drop(held);
        e.item_remove(ItemKind::Skill, "demo-skill").unwrap();
        assert!(Config::load(&e.cfg).unwrap().items.is_empty());
    }

    #[test]
    fn unknown_item_is_not_found() {
        let e = this_env();
        e.item_add(new_item(ItemKind::Program, "demo")).unwrap();
        let before = e.text();
        let not_found = |err: anyhow::Error, kind: &str, name: &str| {
            assert_eq!(
                err.to_string(),
                format!("장비 항목을 찾을 수 없습니다: {kind} {name}")
            );
            assert!(
                matches!(err.downcast_ref::<ManageError>(), Some(ManageError::ItemNotFound { kind: k, name: n, elsewhere }) if *k == kind && n == name && elsewhere.is_empty()),
                "{err:#}"
            );
        };
        not_found(
            e.item_edit(ItemKind::Tool, "nope", keep_item())
                .unwrap_err(),
            "도구",
            "nope",
        );
        not_found(
            e.item_remove(ItemKind::Skill, "nope").unwrap_err(),
            "스킬",
            "nope",
        );
        // 이름이 같아도 종류가 다르면 없는 항목입니다.
        not_found(
            e.item_edit(ItemKind::Tool, "demo", keep_item())
                .unwrap_err(),
            "도구",
            "demo",
        );
        not_found(
            e.item_remove(ItemKind::ClaudePlugin, "demo").unwrap_err(),
            "Claude 플러그인",
            "demo",
        );
        assert_eq!(e.text(), before);
    }

    #[test]
    fn names_with_at_slash_and_spaces() {
        let e = this_env();
        let plugin_name = "my plugin@demo-market";
        let plugin = e
            .item_add(new_item(ItemKind::ClaudePlugin, plugin_name))
            .unwrap();
        assert_eq!(plugin.name, plugin_name);
        assert_eq!(plugin.scope, Some(Scope::Company));
        let skill = e.item_add(new_item(ItemKind::Skill, "a/b")).unwrap();
        assert_eq!(skill.name, "a/b");
        // 이름이 비슷한 항목의 줄도 둡니다.
        let rows = [
            (ItemKind::ClaudePlugin, plugin_name),
            (ItemKind::ClaudePlugin, "my plugin@demo-market-2"),
            (ItemKind::Skill, "a/b"),
            (ItemKind::Skill, "a/b/c"),
            (ItemKind::Skill, "a"),
        ];
        e.write_item_rows(&rows);

        // 고치면 그 항목의 줄과 결과만 사라집니다.
        let to_personal = || EditItem {
            scope: Some(Scope::Personal),
            ..keep_item()
        };
        let edited = e
            .item_edit(ItemKind::ClaudePlugin, plugin_name, to_personal())
            .unwrap();
        assert_eq!(edited.scope, Some(Scope::Personal));
        e.assert_items_left(&rows[1..]);
        let edited_skill = e.item_edit(ItemKind::Skill, "a/b", to_personal()).unwrap();
        assert_eq!(edited_skill.scope, Some(Scope::Personal));
        e.assert_items_left(&[rows[1], rows[3], rows[4]]);
        assert_eq!(
            Config::load(&e.cfg).unwrap().items,
            vec![edited, edited_skill]
        );

        // 지워도 그 항목의 줄과 결과만 사라집니다.
        e.write_item_rows(&rows);
        e.item_remove(ItemKind::ClaudePlugin, plugin_name).unwrap();
        e.item_remove(ItemKind::Skill, "a/b").unwrap();
        e.assert_items_left(&[rows[1], rows[3], rows[4]]);
        assert!(Config::load(&e.cfg).unwrap().items.is_empty());
    }

    // 도구 후보는 폴더로 숨깁니다. 없는 폴더(도구 이름을 적은 경우 등)는 저장할 꼴(`~/…`)을 보이며 거절하고,
    // 숨긴 뒤 없어진 폴더는 다시 보이게 할 수 있습니다.
    #[test]
    fn hiding_a_tool_needs_its_folder() {
        let e = env();
        let kit = e.home.join("tools/demo-kit");
        std::fs::create_dir_all(&kit).unwrap();
        hide_item(&e.cfg, &e.home, &e.home, ItemKind::Skill, "demo-skill").unwrap();
        let before = e.text();
        let tools = e.home.join("tools");
        for (cwd, key, shown) in [
            (e.home.as_path(), "demo-kit", "~/demo-kit"),
            (tools.as_path(), "gone", "~/tools/gone"),
            (e.home.as_path(), "~/tools/nope/../gone/", "~/tools/gone"),
        ] {
            let err = hide_item(&e.cfg, &e.home, cwd, ItemKind::Tool, key).unwrap_err();
            assert_eq!(
                format!("{err:#}"),
                format!("도구 후보는 폴더로 숨깁니다. 폴더를 찾을 수 없습니다: {shown}"),
                "{key}"
            );
        }
        assert_eq!(e.text(), before);
        // 그 밖의 종류는 이름이라 폴더를 보지 않습니다.
        hide_item(&e.cfg, &e.home, &e.home, ItemKind::Program, "demo-kit").unwrap();

        hide_item(&e.cfg, &e.home, &e.home, ItemKind::Tool, "~/tools/demo-kit").unwrap();
        std::fs::remove_dir_all(&kit).unwrap();
        unhide_item(&e.cfg, &e.home, &e.home, ItemKind::Tool, "~/tools/demo-kit").unwrap();
        let hidden = Config::load(&e.cfg).unwrap().item_suggest.hidden;
        assert!(
            !hidden.iter().any(|h| h.kind == ItemKind::Tool),
            "{hidden:?}"
        );
    }

    // 빈 폴더나 공백뿐인 폴더·이름은 지금 폴더(cwd)로 읽지 않고 거절합니다. 도구는 폴더로, 그 밖은 이름으로 숨기므로
    // 도구는 `폴더를 입력하세요`, 그 밖은 `이름을 입력하세요`입니다. 설정은 그대로입니다.
    #[test]
    fn blank_tool_roots_and_hidden_keys_are_refused() {
        let e = env();
        add_tool_root(&e.cfg, &e.home, &e.home, "~/code").unwrap();
        hide_item(&e.cfg, &e.home, &e.home, ItemKind::Skill, "demo-skill").unwrap();
        let before = e.text();
        type Roots = fn(&Path, &Path, &Path, &str) -> anyhow::Result<()>;
        type Hidden = fn(&Path, &Path, &Path, ItemKind, &str) -> anyhow::Result<()>;
        let roots: [(&str, Roots); 2] = [
            ("add_tool_root", add_tool_root),
            ("remove_tool_root", remove_tool_root),
        ];
        let hidden: [(&str, Hidden); 2] = [("hide_item", hide_item), ("unhide_item", unhide_item)];
        for blank in ["", "  "] {
            for (name, work) in roots {
                let err = work(&e.cfg, &e.home, &e.home, blank).unwrap_err();
                assert_eq!(format!("{err:#}"), "폴더를 입력하세요", "{name} {blank:?}");
            }
            for (name, work) in hidden {
                for kind in ItemKind::ALL {
                    let err = work(&e.cfg, &e.home, &e.home, kind, blank).unwrap_err();
                    let want = if kind == ItemKind::Tool {
                        "폴더를 입력하세요"
                    } else {
                        "이름을 입력하세요"
                    };
                    assert_eq!(format!("{err:#}"), want, "{name} {kind:?} {blank:?}");
                }
            }
        }
        assert_eq!(e.text(), before);
    }

    // 그 일이 거절한 글입니다. (`{:#}`)
    fn refused<T: std::fmt::Debug>(result: anyhow::Result<T>) -> String {
        format!("{:#}", result.unwrap_err())
    }

    // 그 장비의 ssh 별칭을 그 장비 이름으로 적습니다. (별칭을 정하는 명령을 거치지 않고 설정을 고칩니다)
    fn set_ssh(e: &Env, name: &str) {
        let mut cfg = Config::load(&e.cfg).unwrap();
        let device = cfg.devices.iter_mut().find(|d| d.name == name).unwrap();
        device.ssh = Some(name.into());
        cfg.save(&e.cfg).unwrap();
    }

    const NO_THIS_DEVICE: &str = "이 장비를 등록하지 않았습니다. 이 장비를 먼저 등록하세요. 다른 장비의 프로그램이면 --device <장비 이름>을 붙이세요";
    const PROGRAMS_ONLY: &str = "다른 장비에는 아직 프로그램만 등록할 수 있습니다. 도구, Claude 플러그인, 마켓플레이스, 스킬은 이 장비 것만 등록합니다";
    const ARGUMENTS: &str =
        "명령에는 프로그램 이름이나 경로 하나만 적습니다. 인자는 적을 수 없습니다.";

    // 이 장비가 없으면 장비를 적지 않은 등록(빈 글, 공백뿐인 글 포함)은 이름을 보기 전에 거절합니다. 종류에 맞지 않는 칸은 그보다 먼저 봅니다.
    // 등록하지 않은 장비를 적으면 종류를 보기 전에 DeviceNotFound입니다. 등록한 장비를 적으면(앞뒤 공백은 뗌) 그 장비의 항목이고,
    // 이 장비를 등록한 뒤에는 장비를 적지 않은 등록이 이 장비의 항목입니다.
    #[test]
    fn adding_without_this_device_is_refused_unless_a_device_is_named() {
        let e = env();
        add(&e, "demo-mini", DeviceKind::Pc, Scope::Personal, false).unwrap();
        let before = e.text();
        for req in [
            prog("node"),
            on("", prog("node")),
            on("  ", prog("node")),
            new_item(ItemKind::Skill, ""),
        ] {
            let device = req.device.clone();
            assert_eq!(refused(e.item_add(req)), NO_THIS_DEVICE, "{device:?}");
        }
        assert_eq!(
            refused(e.item_add(AddItem {
                scope: Some(Scope::Company),
                ..prog("node")
            })),
            "프로그램에는 구분을(를) 쓸 수 없습니다"
        );
        for wanted in ["demo-server".to_string(), "d".repeat(300)] {
            for kind in [ItemKind::Program, ItemKind::Skill] {
                let err = e.item_add(on(&wanted, new_item(kind, "node"))).unwrap_err();
                assert_eq!(
                    format!("{err:#}"),
                    format!("장비를 찾을 수 없습니다: {wanted}")
                );
                assert!(
                    matches!(err.downcast_ref::<ManageError>(), Some(ManageError::DeviceNotFound(n)) if *n == wanted),
                    "{err:#}"
                );
            }
        }
        assert_eq!(e.text(), before);

        let node = e.item_add(on(" demo-mini ", prog("node"))).unwrap();
        assert_eq!(node.device.as_deref(), Some("demo-mini"));
        assert!(e.text().contains("device = \"demo-mini\""), "{}", e.text());

        add(&e, "demo-mac", DeviceKind::Pc, Scope::Company, true).unwrap();
        for (name, device) in [
            ("demo-a", None),
            ("demo-b", Some("")),
            ("demo-c", Some(" ")),
        ] {
            let item = e
                .item_add(AddItem {
                    device: device.map(str::to_string),
                    ..prog(name)
                })
                .unwrap();
            assert_eq!(item.device.as_deref(), Some("demo-mac"), "{name}");
        }
    }

    // 다른 장비에는 아직 프로그램만 등록합니다. 이름과 폴더를 보기 전에 거절합니다.
    // 이 장비의 이름을 적은 것은 적지 않은 것과 같아 어느 종류든 됩니다.
    #[test]
    fn another_device_takes_programs_only() {
        let e = this_env();
        add(&e, "demo-mini", DeviceKind::Pc, Scope::Personal, false).unwrap();
        let before = e.text();
        for req in [
            new_tool("~/tools/nope"),
            new_item(ItemKind::ClaudePlugin, "demo@demo-market"),
            new_item(ItemKind::Marketplace, "demo-market"),
            new_item(ItemKind::Skill, ""),
        ] {
            let kind = req.kind;
            assert_eq!(
                refused(e.item_add(on("demo-mini", req))),
                PROGRAMS_ONLY,
                "{kind:?}"
            );
        }
        assert_eq!(e.text(), before);
        let node = e.item_add(on("demo-mini", prog("node"))).unwrap();
        assert_eq!(node.device.as_deref(), Some("demo-mini"));
        let skill = e
            .item_add(on("demo-mac", new_item(ItemKind::Skill, "demo-skill")))
            .unwrap();
        assert_eq!(skill.device.as_deref(), Some("demo-mac"));
    }

    // 같은 종류·이름의 프로그램을 장비마다 하나씩 둘 수 있습니다. 같은 장비 안에서는 거절하고, 다른 장비면 그 장비 이름을 붙여 말합니다.
    #[test]
    fn the_same_program_name_is_allowed_on_two_devices() {
        let e = this_env();
        add(&e, "demo-mini", DeviceKind::Pc, Scope::Personal, false).unwrap();
        e.item_add(prog("node")).unwrap();
        e.item_add(on("demo-mini", prog("node"))).unwrap();
        let before = e.text();
        assert_eq!(
            refused(e.item_add(on("demo-mini", prog(" node ")))),
            "demo-mini 장비에 같은 이름의 프로그램이(가) 이미 있습니다"
        );
        assert_eq!(
            refused(e.item_add(prog("node"))),
            "같은 이름의 프로그램이(가) 이미 있습니다"
        );
        assert_eq!(e.text(), before);
        let cfg = Config::load(&e.cfg).unwrap();
        let items: Vec<_> = cfg
            .items
            .iter()
            .map(|i| (i.device.as_deref(), i.kind, i.name.as_str()))
            .collect();
        assert_eq!(
            items,
            [
                (Some("demo-mac"), ItemKind::Program, "node"),
                (Some("demo-mini"), ItemKind::Program, "node")
            ]
        );
    }

    // ssh 별칭이 없는 다른 장비에 프로그램을 등록하면 저장하고 아직 읽지 않는다고 알립니다.
    // 별칭이 있는 다른 장비와 이 장비에는 알림이 없고, add_item은 알림을 버립니다.
    #[test]
    fn a_program_on_a_device_without_ssh_is_saved_with_a_notice() {
        let e = this_env();
        add(&e, "demo-mini", DeviceKind::Pc, Scope::Personal, false).unwrap();
        add(&e, "demo-server", DeviceKind::Server, Scope::Company, false).unwrap();
        set_ssh(&e, "demo-server");
        let noted = |device: Option<&str>, name: &str| {
            add_item_noted(
                &e.cfg,
                &e.home,
                &e.home,
                AddItem {
                    device: device.map(str::to_string),
                    ..prog(name)
                },
            )
            .unwrap()
        };
        let (item, notices) = noted(Some("demo-mini"), "node");
        assert_eq!(item.device.as_deref(), Some("demo-mini"));
        assert_eq!(
            notices,
            [
                "demo-mini에는 ssh 별칭이 없어 아직 읽지 않습니다. `system-ops device edit demo-mini --ssh <별칭>`으로 정하세요"
            ]
        );
        let cfg = Config::load(&e.cfg).unwrap();
        assert!(
            cfg.find_item_on(Some("demo-mini"), ItemKind::Program, "node")
                .is_some()
        );
        for device in [Some("demo-server"), None] {
            let (_, notices) = noted(device, "node");
            assert_eq!(notices, Vec::<String>::new(), "{device:?}");
        }
        let cli = e.item_add(on("demo-mini", prog("demo-cli"))).unwrap();
        assert_eq!(cli.device.as_deref(), Some("demo-mini"));
    }

    // 프로그램의 명령(적지 않았으면 이름)이 명령 규칙에 어긋나면 그 까닭의 글로 거절합니다. 어느 장비든 같고, 읽는 곳보다 먼저 봅니다.
    // 이름 하나, 절대 경로, `~/` 경로(경로 속 공백 포함)와 1024바이트까지는 됩니다. 고치기도 명령을 바꾸면 같은 규칙을 봅니다.
    #[test]
    fn a_command_that_breaks_the_rule_is_refused_with_its_text() {
        let e = this_env();
        add(&e, "demo-mini", DeviceKind::Pc, Scope::Personal, false).unwrap();
        let with = |command: &str| AddItem {
            command: Some(command.to_string()),
            ..prog("demo-cli")
        };
        let too_long = "a".repeat(1025);
        let before = e.text();
        for (req, want) in [
            (with(&too_long), "명령이 너무 깁니다. (1024바이트까지)"),
            (prog(&too_long), "명령이 너무 깁니다. (1024바이트까지)"),
            (with("demo\nbin"), "명령에 줄바꿈이나 제어 문자가 있습니다."),
            (with("demo\tbin"), "명령에 줄바꿈이나 제어 문자가 있습니다."),
            (with("-x"), "명령은 - 로 시작할 수 없습니다."),
            (prog("-demo"), "명령은 - 로 시작할 수 없습니다."),
            (with("bin/node"), "경로는 / 나 ~/ 로 시작해야 합니다."),
            (with("./node"), "경로는 / 나 ~/ 로 시작해야 합니다."),
            (with("node --version"), ARGUMENTS),
            (prog("demo cli"), ARGUMENTS),
            (on("demo-mini", with("node --version")), ARGUMENTS),
            (
                AddItem {
                    source: Some("pypi:demo".into()),
                    ..with("node --version")
                },
                ARGUMENTS,
            ),
        ] {
            let shown = format!("{:?} {:?}", req.name, req.command);
            assert_eq!(refused(e.item_add(req)), want, "{shown}");
        }
        assert_eq!(e.text(), before);
        for (name, command) in [
            ("demo-a", "demo-bin".to_string()),
            ("demo-b", "/opt/demo/bin/demo".to_string()),
            ("demo-c", "~/bin/demo".to_string()),
            (
                "demo-d",
                "/Applications/Demo App.app/Contents/MacOS/demo".to_string(),
            ),
            ("demo-e", "a".repeat(1024)),
        ] {
            let item = e
                .item_add(AddItem {
                    command: Some(command.clone()),
                    ..prog(name)
                })
                .unwrap();
            assert_eq!(item.command, Some(command), "{name}");
        }
        let before = e.text();
        assert_eq!(
            refused(e.item_edit(
                ItemKind::Program,
                "demo-a",
                EditItem {
                    command: Some(Some("demo-bin --x".into())),
                    ..keep_item()
                }
            )),
            ARGUMENTS
        );
        assert_eq!(e.text(), before);
    }

    // 파일에 손으로 적은 어긋난 명령은 설정 검사에 걸리지 않고, 명령을 바꾸지 않는 고치기는 그 명령을 그대로 둡니다.
    // 앞뒤 공백만 다른 명령은 바뀐 것이 아닙니다. 다른 어긋난 명령으로 바꾸면 거절하고, 명령을 지우는 것은 됩니다.
    #[test]
    fn editing_another_field_keeps_a_bad_command_already_in_the_file() {
        let e = this_env();
        e.item_add(prog("demo-cli")).unwrap();
        let text = e.text();
        assert_eq!(text.matches("name = \"demo-cli\"\n").count(), 1, "{text}");
        std::fs::write(
            &e.cfg,
            text.replace(
                "name = \"demo-cli\"\n",
                "name = \"demo-cli\"\ncommand = \"demo-cli --flag\"\n",
            ),
        )
        .unwrap();
        let edit = |req: EditItem| e.item_edit(ItemKind::Program, "demo-cli", req);
        let item = edit(EditItem {
            source: Some(Some("npm:demo-cli".into())),
            ..keep_item()
        })
        .unwrap();
        assert_eq!(
            (item.command.as_deref(), item.source.as_deref()),
            (Some("demo-cli --flag"), Some("npm:demo-cli"))
        );
        let item = edit(EditItem {
            command: Some(Some(" demo-cli --flag ".into())),
            ..keep_item()
        })
        .unwrap();
        assert_eq!(item.command.as_deref(), Some("demo-cli --flag"));
        let before = e.text();
        assert_eq!(
            refused(edit(EditItem {
                command: Some(Some("demo-cli --other".into())),
                ..keep_item()
            })),
            ARGUMENTS
        );
        assert_eq!(e.text(), before);
        let item = edit(EditItem {
            command: Some(None),
            ..keep_item()
        })
        .unwrap();
        assert_eq!(item.command, None);
    }

    // 고치기와 지우기는 가리킨 장비(적지 않았거나 빈 글이면 이 장비)의 항목만 찾습니다. 고치기는 그 장비의 줄과 결과만 지우고
    // 구역은 남깁니다. 등록하지 않은 장비를 가리키면 DeviceNotFound입니다.
    #[test]
    fn an_item_is_found_on_the_named_device_only() {
        let e = this_env();
        add(&e, "demo-mini", DeviceKind::Pc, Scope::Personal, false).unwrap();
        e.item_add(prog("node")).unwrap();
        e.item_add(on("demo-mini", prog("node"))).unwrap();
        e.write_sections(&[("demo-mac", &["node"]), ("demo-mini", &["node"])]);
        let src = |text: &str| EditItem {
            source: Some(Some(text.to_string())),
            ..keep_item()
        };
        let sources = || -> Vec<(String, Option<String>)> {
            Config::load(&e.cfg)
                .unwrap()
                .items
                .iter()
                .map(|i| (i.device.clone().unwrap_or_default(), i.source.clone()))
                .collect()
        };

        let edited = e
            .item_edit_on(
                Some("demo-mini"),
                ItemKind::Program,
                "node",
                src("endoflife:nodejs"),
            )
            .unwrap();
        assert_eq!(edited.device.as_deref(), Some("demo-mini"));
        assert_eq!(
            sources(),
            [
                ("demo-mac".to_string(), None),
                (
                    "demo-mini".to_string(),
                    Some("endoflife:nodejs".to_string())
                )
            ]
        );
        for file in [ReportFile::Personal, ReportFile::Local] {
            assert_eq!(
                e.sections_in(file),
                [
                    ("demo-mac".to_string(), vec!["node".to_string()]),
                    ("demo-mini".to_string(), vec![])
                ],
                "{file:?}"
            );
            assert_eq!(
                e.ids_in(file),
                ["program.outdated:demo-mac/node"],
                "{file:?}"
            );
        }

        e.item_edit_on(Some("  "), ItemKind::Program, "node", src("npm:node"))
            .unwrap();
        assert_eq!(sources()[0].1.as_deref(), Some("npm:node"));

        e.item_remove_on(Some("demo-mini"), ItemKind::Program, "node")
            .unwrap();
        let devices: Vec<Option<String>> = Config::load(&e.cfg)
            .unwrap()
            .items
            .into_iter()
            .map(|i| i.device)
            .collect();
        assert_eq!(devices, [Some("demo-mac".to_string())]);

        let err = e
            .item_remove_on(Some("demo-server"), ItemKind::Program, "node")
            .unwrap_err();
        assert!(
            matches!(err.downcast_ref::<ManageError>(), Some(ManageError::DeviceNotFound(n)) if n == "demo-server"),
            "{err:#}"
        );
    }

    // 가리킨 장비에 없는 항목이 다른 장비에 있으면 그 장비들(설정의 장비 차례)을 덧붙여 --device를 알려 줍니다.
    // 종류가 다르면 덧붙이지 않습니다.
    #[test]
    fn not_found_names_the_devices_that_have_it() {
        let e = this_env();
        add(&e, "demo-mini", DeviceKind::Pc, Scope::Personal, false).unwrap();
        add(&e, "demo-server", DeviceKind::Server, Scope::Company, false).unwrap();
        e.item_add(on("demo-server", prog("node"))).unwrap();
        e.item_add(on("demo-mini", prog("node"))).unwrap();
        e.item_add(prog("demo-cli")).unwrap();
        let before = e.text();
        let both = "장비 항목을 찾을 수 없습니다: 프로그램 node. 다른 장비의 항목이면 --device <장비>를 붙이세요 (있는 장비: demo-mini, demo-server)";

        let err = e
            .item_edit(ItemKind::Program, "node", keep_item())
            .unwrap_err();
        assert_eq!(format!("{err:#}"), both);
        assert!(
            matches!(err.downcast_ref::<ManageError>(), Some(ManageError::ItemNotFound { kind: "프로그램", name, elsewhere }) if name == "node" && *elsewhere == ["demo-mini", "demo-server"]),
            "{err:#}"
        );
        assert_eq!(refused(e.item_remove(ItemKind::Program, "node")), both);
        assert_eq!(
            refused(e.item_remove_on(Some("demo-mini"), ItemKind::Program, "demo-cli")),
            "장비 항목을 찾을 수 없습니다: 프로그램 demo-cli. 다른 장비의 항목이면 --device <장비>를 붙이세요 (있는 장비: demo-mac)"
        );
        assert_eq!(
            refused(e.item_remove(ItemKind::Skill, "node")),
            "장비 항목을 찾을 수 없습니다: 스킬 node"
        );
        assert_eq!(e.text(), before);
    }

    // 떠 있는 것을 읽지 않는 다른 장비(회사 PC)의 마지막 프로그램을 지우면 그 장비는 읽을 수 있는 장비가 아니게 되어 두 보고서에서 그 장비의 구역째 지웁니다.
    // 프로그램이 남으면 그 줄과 결과만 지우고, 이 장비의 구역은 마지막 프로그램을 지워도 남습니다.
    #[test]
    fn removing_the_last_program_of_another_device_drops_its_section() {
        let e = this_env();
        add(&e, "demo-mini", DeviceKind::Pc, Scope::Company, false).unwrap();
        set_ssh(&e, "demo-mini");
        e.item_add(prog("node")).unwrap();
        e.item_add(on("demo-mini", prog("node"))).unwrap();
        e.item_add(on("demo-mini", prog("demo-cli"))).unwrap();
        e.write_sections(&[
            ("demo-mac", &["node"]),
            ("demo-mini", &["node", "demo-cli"]),
        ]);
        let section = |name: &str, programs: &[&str]| {
            let programs: Vec<String> = programs.iter().map(|p| p.to_string()).collect();
            (name.to_string(), programs)
        };
        let assert_left = |sections: Vec<(String, Vec<String>)>, ids: &[&str]| {
            for file in [ReportFile::Personal, ReportFile::Local] {
                assert_eq!(e.sections_in(file), sections, "{file:?}");
                assert_eq!(e.ids_in(file), ids, "{file:?}");
            }
        };

        e.item_remove_on(Some("demo-mini"), ItemKind::Program, "node")
            .unwrap();
        assert_left(
            vec![
                section("demo-mac", &["node"]),
                section("demo-mini", &["demo-cli"]),
            ],
            &[
                "program.outdated:demo-mac/node",
                "program.outdated:demo-mini/demo-cli",
            ],
        );
        e.item_remove_on(Some("demo-mini"), ItemKind::Program, "demo-cli")
            .unwrap();
        assert_left(
            vec![section("demo-mac", &["node"])],
            &["program.outdated:demo-mac/node"],
        );
        e.item_remove(ItemKind::Program, "node").unwrap();
        assert_left(vec![section("demo-mac", &[])], &[]);
    }

    // 별칭이 있는 개인 서버는 마지막 프로그램을 지워도 떠 있는 것을 읽는 장비라, 그 줄과 결과만 지우고 구역은 남깁니다.
    #[test]
    fn removing_the_last_program_of_a_personal_server_keeps_its_section() {
        let e = this_env();
        add(
            &e,
            "demo-server",
            DeviceKind::Server,
            Scope::Personal,
            false,
        )
        .unwrap();
        set_ssh(&e, "demo-server");
        e.item_add(on("demo-server", prog("node"))).unwrap();
        e.write_sections(&[("demo-server", &["node"])]);
        e.item_remove_on(Some("demo-server"), ItemKind::Program, "node")
            .unwrap();
        for file in [ReportFile::Personal, ReportFile::Local] {
            let left = [("demo-server".to_string(), Vec::<String>::new())];
            assert_eq!(e.sections_in(file), left, "{file:?}");
            assert!(e.ids_in(file).is_empty(), "{file:?}");
        }
    }

    // 이 장비가 없으면 장비를 적지 않은 고치기·지우기는 장비가 정해지지 않은 항목을 찾습니다. 그 항목은 점검하지 않아 보고서에
    // 줄이 없으므로 보고서를 다시 쓰지 않습니다. 다른 장비의 같은 이름은 그 장비를 적어 가리킵니다.
    #[test]
    fn without_this_device_edit_and_remove_address_items_without_a_device() {
        let e = env();
        add(&e, "demo-mini", DeviceKind::Pc, Scope::Personal, false).unwrap();
        let text = e.text();
        std::fs::write(
            &e.cfg,
            format!("{text}\n[[items]]\nkind = \"skill\"\nname = \"demo-skill\"\n\n[[items]]\nkind = \"program\"\nname = \"node\"\n"),
        )
        .unwrap();
        e.item_add(on("demo-mini", prog("node"))).unwrap();
        e.write_sections(&[("demo-mini", &["node"])]);
        let before = (
            e.aged_report(ReportFile::Personal),
            e.aged_report(ReportFile::Local),
        );

        let skill = e
            .item_edit(
                ItemKind::Skill,
                "demo-skill",
                EditItem {
                    scope: Some(Scope::Personal),
                    ..keep_item()
                },
            )
            .unwrap();
        assert_eq!((skill.device, skill.scope), (None, Some(Scope::Personal)));
        let node = e
            .item_edit(
                ItemKind::Program,
                "node",
                EditItem {
                    source: Some(Some("endoflife:nodejs".into())),
                    ..keep_item()
                },
            )
            .unwrap();
        assert_eq!(node.device, None);
        e.item_remove(ItemKind::Skill, "demo-skill").unwrap();
        assert_eq!(
            (
                e.report_stamp(ReportFile::Personal),
                e.report_stamp(ReportFile::Local)
            ),
            before
        );

        e.item_remove_on(Some("demo-mini"), ItemKind::Program, "node")
            .unwrap();
        let items: Vec<_> = Config::load(&e.cfg)
            .unwrap()
            .items
            .into_iter()
            .map(|i| (i.device, i.name, i.source))
            .collect();
        assert_eq!(
            items,
            [(
                None,
                "node".to_string(),
                Some("endoflife:nodejs".to_string())
            )]
        );
        assert_eq!(
            refused(e.item_remove(ItemKind::Skill, "demo-skill")),
            "장비 항목을 찾을 수 없습니다: 스킬 demo-skill"
        );
    }

    // 이 장비를 바꾸면 앞 장비에 등록한 항목은 그 장비의 것으로 남습니다. 그 장비를 적으면 프로그램이 아니어도 고치고 지울 수 있습니다.
    // (다른 장비에 프로그램만 받는 것은 등록뿐입니다)
    #[test]
    fn items_left_on_another_device_can_be_edited_and_removed() {
        let e = this_env();
        add(&e, "demo-mini", DeviceKind::Pc, Scope::Personal, false).unwrap();
        e.item_add(new_item(ItemKind::Skill, "demo-skill")).unwrap();
        edit_dev(
            &e,
            "demo-mini",
            EditDevice {
                this: true,
                ..keep_device()
            },
        )
        .unwrap();
        let to_personal = || EditItem {
            scope: Some(Scope::Personal),
            ..keep_item()
        };
        assert_eq!(
            refused(e.item_edit(ItemKind::Skill, "demo-skill", to_personal())),
            "장비 항목을 찾을 수 없습니다: 스킬 demo-skill. 다른 장비의 항목이면 --device <장비>를 붙이세요 (있는 장비: demo-mac)"
        );
        let skill = e
            .item_edit_on(
                Some("demo-mac"),
                ItemKind::Skill,
                "demo-skill",
                to_personal(),
            )
            .unwrap();
        assert_eq!(
            (skill.device.as_deref(), skill.scope),
            (Some("demo-mac"), Some(Scope::Personal))
        );
        e.item_remove_on(Some("demo-mac"), ItemKind::Skill, "demo-skill")
            .unwrap();
        assert!(Config::load(&e.cfg).unwrap().items.is_empty());
    }

    #[test]
    fn tool_roots_and_hidden_items() {
        let e = env();
        let code = e.home.join("code");
        let (home, cwd) = (&e.home, &e.home);

        // 도구를 찾을 폴더: 없는 폴더는 더할 수 없고, 같은 폴더를 다른 꼴로 적어도 한 번만 들어갑니다.
        let err = add_tool_root(&e.cfg, home, cwd, "~/nope").unwrap_err();
        assert_eq!(format!("{err:#}"), "폴더를 찾을 수 없습니다: ~/nope");
        add_tool_root(&e.cfg, home, cwd, code.to_str().unwrap()).unwrap();
        add_tool_root(&e.cfg, home, cwd, "~/code/").unwrap();
        add_tool_root(&e.cfg, home, cwd, "code").unwrap();
        // `..`, 겹친 `/`, 링크로 적어도 같은 폴더입니다.
        add_tool_root(&e.cfg, home, cwd, "~/code/demo/..//").unwrap();
        std::os::unix::fs::symlink(&code, e.home.join("code-link")).unwrap();
        add_tool_root(&e.cfg, home, cwd, "~/code-link").unwrap();
        add_tool_root(&e.cfg, home, cwd, e.work.to_str().unwrap()).unwrap();
        let cfg = Config::load(&e.cfg).unwrap();
        let work = e.work.to_string_lossy().into_owned();
        assert_eq!(cfg.item_suggest.roots, ["~/code".to_string(), work.clone()]);
        // 프로젝트의 훑을 폴더와는 따로입니다.
        assert!(cfg.suggest.roots.is_empty());

        // 목록에 없는 것은 뺄 수 없습니다. 폴더가 없어진 뒤에도 뺄 수 있습니다.
        let err = remove_tool_root(&e.cfg, home, cwd, "~/nope").unwrap_err();
        assert_eq!(format!("{err:#}"), "도구를 찾을 폴더가 아닙니다: ~/nope");
        std::fs::remove_dir_all(&code).unwrap();
        remove_tool_root(&e.cfg, home, cwd, "~/code/").unwrap();
        let err = remove_tool_root(&e.cfg, home, cwd, "~/code").unwrap_err();
        assert_eq!(format!("{err:#}"), "도구를 찾을 폴더가 아닙니다: ~/code");
        assert_eq!(Config::load(&e.cfg).unwrap().item_suggest.roots, [work]);

        // 숨기기: 도구는 폴더(`~/…` 꼴)로, 그 밖은 앞뒤 공백을 뗀 이름으로 적습니다. 이미 숨긴 것은 그대로 둡니다.
        // 같은 폴더를 `..`나 링크로 달리 적어도 이미 숨긴 것입니다.
        let tool_dir = e.home.join("tools/demo");
        std::fs::create_dir_all(&tool_dir).unwrap();
        std::os::unix::fs::symlink(e.home.join("tools"), e.home.join("tools-link")).unwrap();
        hide_item(
            &e.cfg,
            home,
            cwd,
            ItemKind::Tool,
            tool_dir.to_str().unwrap(),
        )
        .unwrap();
        hide_item(&e.cfg, home, cwd, ItemKind::Tool, "~/tools/demo/").unwrap();
        hide_item(&e.cfg, home, cwd, ItemKind::Tool, "tools/demo").unwrap();
        hide_item(&e.cfg, home, cwd, ItemKind::Tool, "~/tools-link/demo").unwrap();
        hide_item(&e.cfg, home, cwd, ItemKind::Tool, "~/tools/x/../demo").unwrap();
        hide_item(&e.cfg, home, cwd, ItemKind::Skill, " demo-skill ").unwrap();
        hide_item(&e.cfg, home, cwd, ItemKind::Skill, "demo-skill").unwrap();
        hide_item(
            &e.cfg,
            home,
            cwd,
            ItemKind::ClaudePlugin,
            "my plugin@demo-market",
        )
        .unwrap();
        // 종류가 다르면 따로 숨깁니다.
        hide_item(&e.cfg, home, cwd, ItemKind::Program, "demo-skill").unwrap();
        let hidden = |kind: ItemKind, key: &str| HiddenItem {
            kind,
            key: key.to_string(),
        };
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(
            cfg.item_suggest.hidden,
            [
                hidden(ItemKind::Tool, "~/tools/demo"),
                hidden(ItemKind::Skill, "demo-skill"),
                hidden(ItemKind::ClaudePlugin, "my plugin@demo-market"),
                hidden(ItemKind::Program, "demo-skill"),
            ]
        );
        assert!(cfg.suggest.hidden.is_empty());

        // 다시 보이게 하기: 같은 꼴로 맞춰 찾습니다. (링크로 적어도 같은 폴더) 숨긴 목록에 없으면 거절합니다.
        unhide_item(&e.cfg, home, cwd, ItemKind::Tool, "~/tools-link/demo").unwrap();
        unhide_item(&e.cfg, home, cwd, ItemKind::Skill, " demo-skill").unwrap();
        for (kind, key) in [
            (ItemKind::Skill, "demo-skill"),
            (ItemKind::Tool, "~/tools/demo"),
            (ItemKind::Marketplace, "my plugin@demo-market"),
        ] {
            let err = unhide_item(&e.cfg, home, cwd, kind, key).unwrap_err();
            assert_eq!(format!("{err:#}"), "숨긴 후보가 아닙니다", "{key}");
        }
        assert_eq!(
            Config::load(&e.cfg).unwrap().item_suggest.hidden,
            [
                hidden(ItemKind::ClaudePlugin, "my plugin@demo-market"),
                hidden(ItemKind::Program, "demo-skill"),
            ]
        );
    }

    // ---- 설정 저장의 잠금 ----

    const SAVE_TEXT: &str = "저장하지 않았습니다. 다른 명령이나 화면 서버가 설정을 저장하고 있습니다. 잠시 뒤에 다시 하세요";

    // 설정을 저장하는 함수는 모두 설정 저장의 잠금을 쥔다. 쥐지 못하면 설계 6.14의 글로 끝나고 아무것도 쓰지 않는다.
    // 인자는 잠금 앞의 인자 검사만 지나면 된다. 표의 값이 그 검사에 걸리면 값만 고친다(단언은 그대로).
    #[test]
    fn every_saving_function_ends_with_the_save_text_while_the_lock_stays_held() {
        use crate::save_lock::{SaveLockBusy, testing};
        let e = this_env();
        let before = e.text();
        let _held = testing::hold(&e.cfg);
        testing::set_wait(&e.cfg, std::time::Duration::from_millis(30));
        let (c, d, h) = (e.cfg.as_path(), e.data.as_path(), e.home.as_path());
        let item = || ItemRef {
            device: None,
            kind: ItemKind::Program,
            name: "demo-cli".into(),
        };
        let device = |this| AddDevice {
            name: "demo-mini".into(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            this,
            ssh: None,
        };
        type Call<'a> = Box<dyn Fn() -> anyhow::Result<()> + 'a>;
        let calls: Vec<(&str, Call)> = vec![
            (
                "add_project",
                Box::new(|| add_project(c, h, h, folder("~/code/demo", Scope::Company)).map(drop)),
            ),
            (
                "edit_project",
                Box::new(|| {
                    edit_project(
                        c,
                        d,
                        h,
                        h,
                        "demo",
                        EditProject {
                            scope: Some(Scope::Personal),
                            ..no_change()
                        },
                    )
                    .map(drop)
                }),
            ),
            (
                "remove_project",
                Box::new(|| remove_project(c, d, "demo").map(drop)),
            ),
            (
                "add_device_noted",
                Box::new(|| add_device_noted(c, d, device(false)).map(drop)),
            ),
            (
                "add_device_noted(this)",
                Box::new(|| add_device_noted(c, d, device(true)).map(drop)),
            ),
            (
                "edit_device_noted",
                Box::new(|| {
                    edit_device_noted(
                        c,
                        d,
                        "demo-mac",
                        EditDevice {
                            scope: Some(Scope::Personal),
                            ..keep_device()
                        },
                    )
                    .map(drop)
                }),
            ),
            (
                "remove_device",
                Box::new(|| remove_device(c, d, "demo-mac")),
            ),
            ("add_root", Box::new(|| add_root(c, h, h, "~/code"))),
            ("remove_root", Box::new(|| remove_root(c, h, h, "~/code"))),
            ("hide", Box::new(|| hide(c, h, h, "~/code/demo"))),
            ("unhide", Box::new(|| unhide(c, h, h, "~/code/demo"))),
            ("add_login", Box::new(|| add_login(c, "demo-login"))),
            ("remove_login", Box::new(|| remove_login(c, "demo-login"))),
            ("add_handoff", Box::new(|| add_handoff(c, "demo-service"))),
            (
                "remove_handoff",
                Box::new(|| remove_handoff(c, "demo-service")),
            ),
            (
                "add_item_noted",
                Box::new(|| add_item_noted(c, h, h, prog("demo-cli")).map(drop)),
            ),
            (
                "edit_item",
                Box::new(|| {
                    edit_item(
                        c,
                        d,
                        h,
                        h,
                        item(),
                        EditItem {
                            command: Some(Some("demo".into())),
                            ..keep_item()
                        },
                    )
                    .map(drop)
                }),
            ),
            ("remove_item", Box::new(|| remove_item(c, d, item()))),
            (
                "add_tool_root",
                Box::new(|| add_tool_root(c, h, h, "~/code")),
            ),
            (
                "remove_tool_root",
                Box::new(|| remove_tool_root(c, h, h, "~/code")),
            ),
            (
                "hide_item",
                Box::new(|| hide_item(c, h, h, ItemKind::Skill, "demo-skill")),
            ),
            (
                "unhide_item",
                Box::new(|| unhide_item(c, h, h, ItemKind::Skill, "demo-skill")),
            ),
        ];
        // 함수 스물하나이고, 장비 더하기는 두 갈래(이 장비가 되지 않는 것과 되는 것)를 다 본다.
        assert_eq!(calls.len(), 22);
        for (name, call) in &calls {
            // 점검 잠금을 쥐는 길이 잇달아 오므로 when_free로 부른다.
            let err = when_free(call).unwrap_err();
            assert!(
                err.downcast_ref::<SaveLockBusy>().is_some(),
                "{name}: {err:#}"
            );
            assert_eq!(format!("{err:#}"), SAVE_TEXT, "{name}");
        }
        assert_eq!(e.text(), before);
        // 점검 잠금을 쥐었던 길은 그것을 놓았다.
        when_free(|| with_check_lock(&e.data, || Ok(()))).unwrap();
    }

    // src 아래 모든 .rs의 (src에서 본 길, `mod tests {` 앞의 글). 시험만 쓰는 파일(src/testutil.rs와 이름이 testing.rs인 것.
    // Task 10·15의 Rig가 시험만 쓰는 저장을 부른다)은 뺀다.
    fn own_texts() -> Vec<(String, String)> {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut own = Vec::new();
        let mut folders = vec![src.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs")
                    || path.file_name().is_some_and(|name| name == "testing.rs")
                {
                    continue;
                }
                let shown = path
                    .strip_prefix(&src)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if shown == "testutil.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let before_tests: Vec<&str> = text
                    .lines()
                    .take_while(|line| !line.contains("mod tests {"))
                    .collect();
                own.push((shown, before_tests.join("\n")));
            }
        }
        own.sort();
        own
    }

    // 그 글자가 있는 줄마다 (파일, 그 줄이나 그 위로 가장 가까운 fn·struct의 이름)을 모은다. 같은 모듈 안의 우회도 잡는다.
    fn sites_in(own: &[(String, String)], needle: &str) -> Vec<(String, String)> {
        own.iter()
            .flat_map(|(path, text)| {
                let lines: Vec<&str> = text.lines().collect();
                (0..lines.len())
                    .filter(|&at| lines[at].contains(needle))
                    .map(|at| {
                        let head = lines[..=at]
                            .iter()
                            .rev()
                            .find_map(|l| l.split_once("fn ").or_else(|| l.split_once("struct ")))
                            .map_or("", |(_, rest)| {
                                rest.split(['(', '<', ' ']).next().unwrap_or("")
                            });
                        (path.clone(), head.to_string())
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    // 잠금의 표(SaveLock)는 struct 정의와 with_save_lock의 한 곳에서만 짓는다. 칸 이름으로 찾아 `Self { … }`로 짓는 우회도 잡는다.
    #[test]
    fn the_lock_token_is_built_in_one_place_only() {
        let pair = |path: &str, head: &str| (path.to_string(), head.to_string());
        assert_eq!(
            sites_in(&own_texts(), "_held: ()"),
            vec![
                pair("save_lock.rs", "SaveLock"),
                pair("save_lock.rs", "with_save_lock")
            ]
        );
        // 거울: 지금의 찾는 글은 이 우회를 놓치고, 칸 이름으로 찾는 글은 잡는다.
        let forged = vec![(
            "demo.rs".to_string(),
            "impl SaveLock\n{\n    fn forged() -> Self {\n        Self { _held: () }\n    }\n}"
                .to_string(),
        )];
        assert_eq!(
            sites_in(&forged, "SaveLock {"),
            Vec::<(String, String)>::new()
        );
        assert_eq!(
            sites_in(&forged, "_held: ()"),
            vec![pair("demo.rs", "forged")]
        );
    }

    #[test]
    fn code_outside_tests_saves_only_with_the_token() {
        let own = own_texts();
        let count = |needle: &str, file: Option<&str>| -> usize {
            own.iter()
                .filter(|(path, _)| file.is_none_or(|f| path == f))
                .map(|(_, text)| {
                    text.lines()
                        .filter(|l| l.contains(needle) && !l.contains(&format!("fn {needle}")))
                        .count()
                })
                .sum()
        };
        assert_eq!(
            (count(".save(", None), count("write_marker(", None)),
            (0, 0)
        );
        assert_eq!(
            (
                count(".save_held(", Some("manage.rs")),
                count("write_marker_held(", None),
                count("write_bound_held(", None)
            ),
            (21, 1, 1)
        );
        // 설정 파일을 되돌려 쓰는 길(put_config_back → put_file_back → write_private)은 Config의 저장을 거치지 않아 표를 받지 않는다. 부르는 곳이 잠금을 쥔 save_devices 안의 한 곳뿐임을 수로 못 박는다.
        assert_eq!(
            (
                count("put_config_back(", Some("manage.rs")),
                count("write_private(", Some("manage.rs"))
            ),
            (1, 1)
        );
        for (file, def) in [
            ("config.rs", "pub fn save("),
            ("devices.rs", "pub fn write_marker("),
            ("devices.rs", "pub fn write_marker_only("),
        ] {
            let text = &own.iter().find(|(path, _)| path == file).unwrap().1;
            let lines: Vec<&str> = text.lines().collect();
            let at = lines.iter().position(|l| l.contains(def)).unwrap();
            assert_eq!(lines[at - 1].trim(), "#[cfg(test)]", "{file}");
        }
        let at = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter()
                .map(|(path, head)| (path.to_string(), head.to_string()))
                .collect()
        };
        // 안쪽 저장 함수는 정의와, 그것을 감싸는 두 함수에서만 부른다.
        assert_eq!(
            sites_in(&own, "write_file("),
            at(&[
                ("config.rs", "save_held"),
                ("config.rs", "save"),
                ("config.rs", "write_file")
            ])
        );
        assert_eq!(
            sites_in(&own, "put_marker("),
            at(&[
                ("devices.rs", "write_marker_held"),
                ("devices.rs", "write_marker"),
                ("devices.rs", "write_marker_only"),
                ("devices.rs", "put_marker")
            ])
        );
        assert_eq!(
            sites_in(&own, "put_bound("),
            at(&[
                ("devices.rs", "write_bound_held"),
                ("devices.rs", "write_marker"),
                ("devices.rs", "put_bound")
            ])
        );
    }

    // 잠금이 쥐어진 동안 시작한 저장은 기다렸다가 새 내용을 읽어 고친다. 점검 잠금을 쥐지 않는 길과 쥐는 길을 다 본다.
    #[test]
    fn a_save_that_waited_reads_what_the_holder_wrote() {
        use crate::save_lock::testing;
        let e = this_env();
        e.item_add(prog("demo-cli")).unwrap();
        // 잠금을 쥔 쪽의 저장이다. (잠금 안이므로 바로 읽어 저장한다)
        let holder_adds = |login: &str| {
            let mut cfg = Config::load(&e.cfg).unwrap();
            cfg.identity.personal_github_logins.push(login.into());
            cfg.save(&e.cfg).unwrap();
        };
        testing::while_held(
            &e.cfg,
            || e.item_add(prog("demo-tool")),
            || holder_adds("demo-one"),
        )
        .unwrap();
        let edit = || {
            e.item_edit(
                ItemKind::Program,
                "demo-cli",
                EditItem {
                    command: Some(Some("demo".into())),
                    ..keep_item()
                },
            )
        };
        testing::while_held(&e.cfg, edit, || holder_adds("demo-two")).unwrap();
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(
            cfg.identity.personal_github_logins,
            ["demo-one", "demo-two"]
        );
        let command = |name: &str| {
            cfg.find_item_on(Some("demo-mac"), ItemKind::Program, name)
                .map(|item| item.command.clone())
        };
        assert_eq!(
            (command("demo-tool"), command("demo-cli")),
            (Some(None), Some(Some("demo".to_string())))
        );
    }

    // 검사에 걸려 저장하지 않고 끝난 뒤에도 잠금이 풀려 다음 저장이 된다.
    #[test]
    fn the_save_lock_is_free_again_after_a_refused_save() {
        let e = this_env();
        e.item_add(prog("demo-cli")).unwrap();
        let before = e.text();
        // 설정을 읽은 뒤(잠금 안)의 거절 둘이다: 같은 이름을 다시 등록함, 없는 항목을 고침.
        assert!(e.item_add(prog("demo-cli")).is_err());
        assert!(
            e.item_edit(ItemKind::Program, "demo-none", keep_item())
                .is_err()
        );
        assert_eq!(e.text(), before);
        // 풀리지 않았다면 다음 저장은 3초 뒤 실패한다.
        e.item_add(prog("demo-tool")).unwrap();
    }

    // 점검 잠금 없이 들어온 장비 더하기가 설정 저장의 잠금 안에서 "이 장비가 된다"는 것을 알면, 아무것도 쓰지 않고 나온다.
    // (바깥에서 표시를 본 뒤 잠금을 쥐기 전에 표시 파일이 바뀐 때다. 부르는 쪽이 점검 잠금부터 다시 쥔다)
    #[test]
    fn adding_the_device_the_mark_names_without_the_check_lock_writes_nothing_and_asks_for_it() {
        let e = env();
        crate::devices::write_marker(&e.cfg, "demo-mac").unwrap();
        let device = DeviceEntry {
            name: "demo-mac".into(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: None,
        };
        assert!(
            with_save_lock(&e.cfg, |held| add_device_once(
                &e.cfg, &e.data, &device, false, false, held
            ))
            .unwrap()
            .is_none()
        );
        assert!(!e.cfg.exists());
        // 점검 잠금을 쥐고 부르면 저장하고 이 장비가 된다.
        let locked = || {
            with_check_lock(&e.data, || {
                with_save_lock(&e.cfg, |held| {
                    add_device_once(&e.cfg, &e.data, &device, false, true, held)
                })
            })
        };
        assert_eq!(when_free(locked).unwrap().unwrap().device.name, "demo-mac");
        assert_eq!(
            Config::load(&e.cfg).unwrap().this_device.as_deref(),
            Some("demo-mac")
        );
    }

    // 장비 더하기가 점검 잠금 없이 설정 저장의 잠금을 기다리는 동안 표시 파일이 그 장비를 가리키게 되면, 첫 시도는 아무것도
    // 쓰지 않고 나오고 점검 잠금 → 설정 저장의 잠금의 차례로 다시 해서 그 장비를 이 장비로 더한다.
    // 점검이 돌고 있으면 다시 하는 시도가 Busy로 끝나고, 설정은 부르기 전 그대로다. (첫 시도가 쓴 것이 없다)
    #[test]
    fn a_device_add_whose_mark_changes_while_it_waits_tries_again_with_both_locks() {
        use crate::save_lock::testing;
        let mini = || AddDevice {
            name: "demo-mini".into(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            this: false,
            ssh: None,
        };
        let e = this_env();
        // 다시 하는 시도는 점검 잠금을 쥐므로 when_free로 부른다.
        let added = testing::while_held(
            &e.cfg,
            || when_free(|| add_device_noted(&e.cfg, &e.data, mini())),
            || crate::devices::write_marker(&e.cfg, "demo-mini").unwrap(),
        )
        .unwrap();
        assert_eq!(added.0.name, "demo-mini");
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(
            cfg.devices
                .iter()
                .map(|d| d.name.as_str())
                .collect::<Vec<_>>(),
            ["demo-mac", "demo-mini"]
        );
        assert_eq!(cfg.this_device.as_deref(), Some("demo-mini"));

        let e = this_env();
        let before = e.text();
        std::fs::create_dir_all(&e.data).unwrap();
        let check = std::fs::File::create(e.data.join("check.lock")).unwrap();
        crate::testutil::lock_soon(&check);
        let err = testing::while_held(
            &e.cfg,
            || add_device_noted(&e.cfg, &e.data, mini()),
            || crate::devices::write_marker(&e.cfg, "demo-mini").unwrap(),
        )
        .unwrap_err();
        assert!(
            matches!(err.downcast_ref::<CheckError>(), Some(CheckError::Busy)),
            "{err:#}"
        );
        assert_eq!(e.text(), before);
    }

    // 두 잠금을 쥐는 일곱 길은 점검 잠금을 먼저 쥔다. 두 잠금이 다 쥐어져 있으면 설정 저장의 잠금에 닿지 않고 곧바로
    // 점검의 글(Busy)로 끝나며 아무것도 쓰지 않는다. 차례가 뒤집힌 길은 설정 저장의 잠금을 윗값까지 기다린 뒤 그 글로 끝난다.
    // 인자는 잠금 앞의 인자 검사만 지나면 된다.
    #[test]
    fn the_paths_that_take_both_locks_take_the_check_lock_first() {
        use crate::save_lock::testing;
        let e = this_env();
        let before = e.text();
        let _held = testing::hold(&e.cfg);
        std::fs::create_dir_all(&e.data).unwrap();
        let check = std::fs::File::create(e.data.join("check.lock")).unwrap();
        crate::testutil::lock_soon(&check);
        let blocked = testing::blocked(&e.cfg);
        let (c, d, h) = (e.cfg.as_path(), e.data.as_path(), e.home.as_path());
        let item = || ItemRef {
            device: None,
            kind: ItemKind::Program,
            name: "demo-cli".into(),
        };
        type Call<'a> = Box<dyn Fn() -> anyhow::Result<()> + 'a>;
        let calls: Vec<(&str, Call)> = vec![
            (
                "edit_project",
                Box::new(|| {
                    edit_project(
                        c,
                        d,
                        h,
                        h,
                        "demo",
                        EditProject {
                            scope: Some(Scope::Personal),
                            ..no_change()
                        },
                    )
                    .map(drop)
                }),
            ),
            (
                "remove_project",
                Box::new(|| remove_project(c, d, "demo").map(drop)),
            ),
            (
                "add_device_noted(this)",
                Box::new(|| {
                    add_device_noted(
                        c,
                        d,
                        AddDevice {
                            name: "demo-mini".into(),
                            kind: DeviceKind::Pc,
                            scope: Scope::Personal,
                            this: true,
                            ssh: None,
                        },
                    )
                    .map(drop)
                }),
            ),
            (
                "edit_device_noted",
                Box::new(|| {
                    edit_device_noted(
                        c,
                        d,
                        "demo-mac",
                        EditDevice {
                            scope: Some(Scope::Personal),
                            ..keep_device()
                        },
                    )
                    .map(drop)
                }),
            ),
            (
                "remove_device",
                Box::new(|| remove_device(c, d, "demo-mac")),
            ),
            (
                "edit_item",
                Box::new(|| {
                    edit_item(
                        c,
                        d,
                        h,
                        h,
                        item(),
                        EditItem {
                            command: Some(Some("demo".into())),
                            ..keep_item()
                        },
                    )
                    .map(drop)
                }),
            ),
            ("remove_item", Box::new(|| remove_item(c, d, item()))),
        ];
        assert_eq!(calls.len(), 7);
        for (name, call) in &calls {
            let err = call().unwrap_err();
            assert!(
                matches!(err.downcast_ref::<CheckError>(), Some(CheckError::Busy)),
                "{name}: {err:#}"
            );
            assert_eq!(
                format!("{err:#}"),
                "다른 점검이 이미 돌고 있습니다",
                "{name}"
            );
        }
        // 설정 저장의 잠금에서 막힌 길이 없다.
        assert_eq!(testing::blocked(&e.cfg), blocked);
        assert_eq!(e.text(), before);
    }

    // 설정 저장의 잠금을 기다린 저장은 잠금을 쥔 뒤에 설정을 읽는다. 갈래마다 하나씩 본다. 기다리는 동안 잠금을 쥔 쪽이
    // 더해 저장한 개인 계정과 그 함수가 바꾼 것이 함께 남는다. 줄마다 새 환경에서 한다.
    #[test]
    fn a_save_of_each_family_that_waited_keeps_what_the_holder_wrote() {
        use crate::save_lock::testing;
        type Row = (
            &'static str,
            fn() -> Env,
            fn(&Env) -> anyhow::Result<()>,
            fn(&Config) -> bool,
        );
        let rows: [Row; 5] = [
            (
                "add_project",
                this_env,
                |e| {
                    add_project(
                        &e.cfg,
                        &e.home,
                        &e.home,
                        folder("~/code/demo", Scope::Company),
                    )
                    .map(drop)
                },
                |cfg| cfg.projects.iter().any(|p| p.name == "demo"),
            ),
            (
                "add_device_noted",
                this_env,
                |e| {
                    add_device_noted(
                        &e.cfg,
                        &e.data,
                        AddDevice {
                            name: "demo-mini".into(),
                            kind: DeviceKind::Pc,
                            scope: Scope::Personal,
                            this: false,
                            ssh: None,
                        },
                    )
                    .map(drop)
                },
                |cfg| {
                    cfg.devices.iter().any(|d| d.name == "demo-mini")
                        && cfg.this_device.as_deref() == Some("demo-mac")
                },
            ),
            (
                "edit_device_noted",
                this_env,
                // 점검 잠금을 쥐는 길이므로 when_free로 부른다.
                |e| {
                    when_free(|| {
                        edit_device_noted(
                            &e.cfg,
                            &e.data,
                            "demo-mac",
                            EditDevice {
                                scope: Some(Scope::Personal),
                                ..keep_device()
                            },
                        )
                    })
                    .map(drop)
                },
                |cfg| {
                    cfg.devices
                        .iter()
                        .any(|d| d.name == "demo-mac" && d.scope == Scope::Personal)
                },
            ),
            (
                "add_root",
                this_env,
                |e| add_root(&e.cfg, &e.home, &e.home, "~/code"),
                |cfg| cfg.suggest.roots == ["~/code"],
            ),
            (
                "remove_item",
                || {
                    let e = this_env();
                    e.item_add(prog("demo-cli")).unwrap();
                    e
                },
                |e| {
                    when_free(|| {
                        remove_item(
                            &e.cfg,
                            &e.data,
                            ItemRef {
                                device: None,
                                kind: ItemKind::Program,
                                name: "demo-cli".into(),
                            },
                        )
                    })
                },
                |cfg| cfg.items.is_empty(),
            ),
        ];
        for (name, setup, save, saved) in rows {
            let e = setup();
            // 잠금을 쥔 쪽의 저장이다. (잠금 안이므로 바로 읽어 저장한다)
            let holder_adds = || {
                let mut cfg = Config::load(&e.cfg).unwrap();
                cfg.identity.personal_github_logins.push("demo-held".into());
                cfg.save(&e.cfg).unwrap();
            };
            testing::while_held(&e.cfg, || save(&e), holder_adds)
                .unwrap_or_else(|err| panic!("{name}: {err:#}"));
            let cfg = Config::load(&e.cfg).unwrap();
            assert_eq!(cfg.identity.personal_github_logins, ["demo-held"], "{name}");
            assert!(saved(&cfg), "{name}");
        }
    }

    // 이름은 정규화하지 않고 다듬지 않고 글자 그대로 견준다. (설계 6.12의 1)
    #[test]
    fn items_are_found_by_the_literal_name_only() {
        let e = this_env();
        e.item_add(prog("demo-\u{e9}")).unwrap();
        let before = e.text();
        let edit = || EditItem {
            command: Some(Some("demo".into())),
            ..keep_item()
        };
        let not_found = |err: anyhow::Error| {
            matches!(
                err.downcast_ref::<ManageError>(),
                Some(ManageError::ItemNotFound { .. })
            )
        };
        for other in ["demo-e\u{301}", "demo-\u{e9} "] {
            assert!(
                not_found(e.item_edit(ItemKind::Program, other, edit()).unwrap_err()),
                "{other:?}"
            );
            assert!(
                not_found(e.item_remove(ItemKind::Program, other).unwrap_err()),
                "{other:?}"
            );
        }
        assert_eq!(e.text(), before);
        e.item_edit(ItemKind::Program, "demo-\u{e9}", edit())
            .unwrap();
        assert!(e.text().contains("command = \"demo\""), "{}", e.text());
    }

    // ---- 업데이트 방식 ----

    // ssh 별칭이 demo-mini-alias인 개인 PC를 더합니다. this가 false라 점검 잠금을 쥐지 않습니다.
    fn twin(e: &Env, name: &str) {
        add_device(
            &e.cfg,
            &e.data,
            AddDevice {
                name: name.into(),
                kind: DeviceKind::Pc,
                scope: Scope::Personal,
                this: false,
                ssh: Some("demo-mini-alias".into()),
            },
        )
        .unwrap();
    }

    // 이 장비(demo-mac, 회사 PC)에 개인 PC demo-mini와 그 장비의 프로그램 demo-cli(명령 demo)를 더한 임시 환경입니다.
    fn allow_env() -> Env {
        let e = this_env();
        twin(&e, "demo-mini");
        e.item_add(AddItem {
            command: Some("demo".into()),
            ..on("demo-mini", prog("demo-cli"))
        })
        .unwrap();
        e
    }

    // demo-mini의 demo-cli를 그 요청으로 고칠 때 찍을 값입니다.
    fn preview(e: &Env, req: &EditItem) -> Preview {
        let item = ItemRef {
            device: Some("demo-mini".into()),
            kind: ItemKind::Program,
            name: "demo-cli".into(),
        };
        preview_edit_item(&e.cfg, &e.home, &e.home, &item, req).unwrap()
    }

    // 찍은 값으로 demo-mini의 demo-cli를 올려도 됨으로 두는 고치기입니다.
    fn allow(e: &Env, printed: &PrintedValues, req: EditItem) -> anyhow::Result<ItemConfig> {
        let req = EditItem {
            update: Some(SetOpinion::Allow(Confirmed::for_test(printed.clone()))),
            ..req
        };
        e.item_edit_on(Some("demo-mini"), ItemKind::Program, "demo-cli", req)
    }

    // 설정을 읽어 demo-mini의 demo-cli가 올려도 됨인지 봅니다.
    fn is_allowed(e: &Env) -> bool {
        Config::load(&e.cfg)
            .unwrap()
            .find_item_on(Some("demo-mini"), ItemKind::Program, "demo-cli")
            .is_some_and(|item| item.opinion() == Opinion::Allow)
    }

    #[test]
    fn the_preview_gives_the_values_the_edit_would_save_and_takes_no_lock() {
        let e = allow_env();
        let before = e.text();
        // 두 잠금이 모두 쥐어져 있어도 미리 짓기는 된다. (어느 잠금도 쥐지 않는다)
        let _save = crate::save_lock::testing::hold(&e.cfg);
        let check = std::fs::File::create(e.data.join("check.lock")).unwrap();
        crate::testutil::lock_soon(&check);
        // 같은 명령에 적은 명령과 읽는 곳은 고친 뒤의 값으로 온다.
        let req = EditItem {
            command: Some(None),
            source: Some(Some("github:demo/demo-cli".into())),
            ..keep_item()
        };
        let seen = preview(&e, &req);
        let lines = seen.printed.lines();
        assert_eq!(
            lines[1..3],
            [
                "  장비: demo-mini (개발 PC · 개인)",
                "  들어가는 길: ssh 별칭 demo-mini-alias"
            ]
        );
        assert_eq!(
            lines[3..],
            [
                "  프로그램: demo-cli",
                "  명령 낱말: demo-cli",
                "  읽는 곳: github:demo/demo-cli"
            ]
        );
        assert!(!seen.was_allowed);
        assert_eq!(e.text(), before);
    }

    // 업데이트 방식만 고치면 그 항목의 지난 줄과 결과가 남는다. (이 장비 demo-mac은 회사 장비라 그 항목의 보고서는 local.json이다)
    #[test]
    fn an_opinion_only_edit_saves_the_key_and_keeps_the_past_rows() {
        let e = this_env();
        e.item_add(prog("demo-cli")).unwrap();
        let rows = [(ItemKind::Program, "demo-cli")];
        e.write_item_rows(&rows);
        let item = ItemRef {
            device: None,
            kind: ItemKind::Program,
            name: "demo-cli".into(),
        };
        let seen = preview_edit_item(&e.cfg, &e.home, &e.home, &item, &keep_item()).unwrap();
        let on = EditItem {
            update: Some(SetOpinion::Allow(Confirmed::for_test(seen.printed))),
            ..keep_item()
        };
        assert_eq!(
            e.item_edit(ItemKind::Program, "demo-cli", on)
                .unwrap()
                .opinion(),
            Opinion::Allow
        );
        assert!(e.text().contains("update = \"allow\""), "{}", e.text());
        e.assert_items_in(ReportFile::Local, &rows);
        // 끄는 것은 견줌 없이 저장되고, 키가 파일에서 빠진다.
        let off = EditItem {
            update: Some(SetOpinion::Notify),
            ..keep_item()
        };
        e.item_edit(ItemKind::Program, "demo-cli", off).unwrap();
        assert!(!e.text().contains("update = \"allow\""), "{}", e.text());
        e.assert_items_in(ReportFile::Local, &rows);
    }

    #[test]
    fn a_change_between_the_preview_and_the_save_ends_with_changed_and_writes_nothing() {
        type Change = fn(&Env);
        let changes: [(&str, Change); 4] = [
            ("장비의 ssh 별칭", |e| {
                edit_dev(
                    e,
                    "demo-mini",
                    EditDevice {
                        ssh: Some(Some("demo-other-alias".into())),
                        ..keep_device()
                    },
                )
                .unwrap();
            }),
            ("장비의 구분", |e| {
                edit_dev(
                    e,
                    "demo-mini",
                    EditDevice {
                        scope: Some(Scope::Company),
                        ..keep_device()
                    },
                )
                .unwrap();
            }),
            ("항목의 명령 낱말", |e| {
                e.item_edit_on(
                    Some("demo-mini"),
                    ItemKind::Program,
                    "demo-cli",
                    EditItem {
                        command: Some(Some("demo2".into())),
                        ..keep_item()
                    },
                )
                .unwrap();
            }),
            ("같은 ssh 별칭의 장비를 더함", |e| {
                twin(e, "demo-twin")
            }),
        ];
        for (what, change) in changes {
            let e = allow_env();
            // 미리 짓기와 저장은 같은 요청이다. (읽는 곳을 함께 고친다)
            let req = || EditItem {
                source: Some(Some("github:demo/demo-cli".into())),
                ..keep_item()
            };
            let seen = preview(&e, &req());
            change(&e);
            let changed = e.text();
            let err = allow(&e, &seen.printed, req()).unwrap_err();
            assert_eq!(
                (reason_of(&err), still_allowed(&err)),
                (Some(NotSaved::Changed), false),
                "{what}: {err:#}"
            );
            // 함께 적은 다른 변경(읽는 곳)도 저장되지 않는다.
            assert_eq!(e.text(), changed, "{what}");
        }
        // 그사이 바뀐 것이 없으면 저장된다.
        let e = allow_env();
        let seen = preview(&e, &keep_item());
        allow(&e, &seen.printed, keep_item()).unwrap();
        assert!(is_allowed(&e));
    }

    // 장비를 적지 않은 프로그램이 찍은 뒤 이 장비 표시를 잃으면, 잠금 안의 다시 견줌이 장비가 정해지지 않은 끝으로 막는다.
    // (손으로 쓴 설정. 표시 파일을 손으로 지운 때다)
    #[test]
    fn a_mark_removed_between_the_preview_and_the_save_ends_with_no_device_and_writes_nothing() {
        let item = || ItemRef {
            device: None,
            kind: ItemKind::Program,
            name: "demo-cli".into(),
        };
        for (update, marked) in [("", false), ("update = \"allow\"\n", true)] {
            let e = env();
            std::fs::create_dir_all(e.cfg.parent().unwrap()).unwrap();
            let text = format!(
                "config_version = 1\n\n[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"personal\"\n\n[[items]]\nkind = \"program\"\nname = \"demo-cli\"\n{update}"
            );
            std::fs::write(&e.cfg, &text).unwrap();
            crate::devices::write_marker(&e.cfg, "demo-mac").unwrap();
            let seen = preview_edit_item(&e.cfg, &e.home, &e.home, &item(), &keep_item()).unwrap();
            assert_eq!(seen.printed.lines()[1], "  장비: demo-mac (개발 PC · 개인)");
            std::fs::remove_file(marker_path(&e.cfg)).unwrap();
            let on = EditItem {
                update: Some(SetOpinion::Allow(Confirmed::for_test(seen.printed))),
                ..keep_item()
            };
            let err = e.item_edit(ItemKind::Program, "demo-cli", on).unwrap_err();
            assert_eq!(
                (reason_of(&err), still_allowed(&err)),
                (Some(NotSaved::NoDevice), marked),
                "{update:?}: {err:#}"
            );
            assert_eq!(e.text(), text, "{update:?}");
        }
    }

    // 찍은 값을 묻지 않고 그대로 넘겨도, 회사 서버와 별칭이 같은 장비의 항목은 잠금 안의 판단이 저장하지 않는다.
    #[test]
    fn the_company_alias_is_refused_again_inside_the_lock() {
        let e = allow_env();
        add_device(
            &e.cfg,
            &e.data,
            AddDevice {
                name: "demo-legacy".into(),
                kind: DeviceKind::Server,
                scope: Scope::Company,
                this: false,
                ssh: Some("demo-mini-alias".into()),
            },
        )
        .unwrap();
        let before = e.text();
        let seen = preview(&e, &keep_item());
        let err = allow(&e, &seen.printed, keep_item()).unwrap_err();
        assert_eq!(
            (reason_of(&err), still_allowed(&err)),
            (Some(NotSaved::CompanyAlias), false),
            "{err:#}"
        );
        assert_eq!(e.text(), before);
    }

    // 견줌은 지난 줄을 지우기 전이다. 함께 적은 읽는 곳 고치기가 결과를 지울 요청이어도, Changed로 끝나면 줄과 결과가 남는다.
    // (이 장비 demo-mac은 회사 장비라 그 항목의 보고서는 local.json이다)
    #[test]
    fn a_change_between_the_preview_and_the_save_keeps_the_past_rows() {
        let e = this_env();
        e.item_add(prog("demo-cli")).unwrap();
        let item = ItemRef {
            device: None,
            kind: ItemKind::Program,
            name: "demo-cli".into(),
        };
        let req = || EditItem {
            source: Some(Some("github:demo/demo-cli".into())),
            ..keep_item()
        };
        let seen = preview_edit_item(&e.cfg, &e.home, &e.home, &item, &req()).unwrap();
        // 그사이 명령 낱말이 바뀐다. 그 고치기는 제 지난 줄을 지우므로 줄은 그 뒤에 적는다.
        e.item_edit(
            ItemKind::Program,
            "demo-cli",
            EditItem {
                command: Some(Some("demo2".into())),
                ..keep_item()
            },
        )
        .unwrap();
        let rows = [(ItemKind::Program, "demo-cli")];
        e.write_item_rows(&rows);
        let changed = e.text();
        let on = EditItem {
            update: Some(SetOpinion::Allow(Confirmed::for_test(seen.printed))),
            ..req()
        };
        let err = e.item_edit(ItemKind::Program, "demo-cli", on).unwrap_err();
        assert_eq!(reason_of(&err), Some(NotSaved::Changed), "{err:#}");
        assert_eq!(e.text(), changed);
        e.assert_items_in(ReportFile::Local, &rows);
    }

    #[test]
    fn endings_after_a_read_say_whether_the_item_was_already_allowed() {
        let e = allow_env();
        let seen = preview(&e, &keep_item());
        allow(&e, &seen.printed, keep_item()).unwrap();
        // 이미 올려도 됨인 항목: 미리 짓기가 그렇게 말하고, 다시 읽은 뒤의 끝에 덧붙는 줄의 표시가 붙는다.
        let again = preview(&e, &keep_item());
        assert!(again.was_allowed);
        twin(&e, "demo-twin");
        let err = allow(&e, &again.printed, keep_item()).unwrap_err();
        assert_eq!(
            (reason_of(&err), still_allowed(&err)),
            (Some(NotSaved::Changed), true)
        );
        assert!(is_allowed(&e));
        // 장비가 정해지지 않은 항목(장비를 적지 않았고 이 장비도 없음)은 값을 짓기 전에 거절된다. 손으로 쓴 설정이다.
        let bare = env();
        std::fs::create_dir_all(bare.cfg.parent().unwrap()).unwrap();
        let item = ItemRef {
            device: None,
            kind: ItemKind::Program,
            name: "demo-cli".into(),
        };
        for (update, marked) in [("update = \"allow\"\n", true), ("", false)] {
            let text = format!(
                "config_version = 1\n\n[[items]]\nkind = \"program\"\nname = \"demo-cli\"\n{update}"
            );
            std::fs::write(&bare.cfg, &text).unwrap();
            let err = preview_edit_item(&bare.cfg, &bare.home, &bare.home, &item, &keep_item())
                .err()
                .unwrap();
            assert_eq!(
                (reason_of(&err), still_allowed(&err)),
                (Some(NotSaved::NoDevice), marked)
            );
            assert_eq!(bare.text(), text);
        }
    }

    #[test]
    fn an_item_is_added_as_allowed_only_when_the_values_still_match() {
        let e = allow_env();
        let req = || on("demo-mini", prog("demo-new"));
        let printed = preview_add_item(&e.cfg, &e.home, &e.home, &req()).unwrap();
        assert_eq!(
            printed.lines()[3..5],
            ["  프로그램: demo-new", "  명령 낱말: demo-new"]
        );
        // 그사이 그 장비의 별칭이 바뀌면 더하지 않는다. 새 항목이라 덧붙는 줄의 표시는 없다.
        edit_dev(
            &e,
            "demo-mini",
            EditDevice {
                ssh: Some(Some("demo-other-alias".into())),
                ..keep_device()
            },
        )
        .unwrap();
        let changed = e.text();
        let err = add_item_noted(
            &e.cfg,
            &e.home,
            &e.home,
            AddItem {
                allow: Some(Confirmed::for_test(printed)),
                ..req()
            },
        )
        .unwrap_err();
        assert_eq!(
            (reason_of(&err), still_allowed(&err)),
            (Some(NotSaved::Changed), false)
        );
        assert_eq!(e.text(), changed);
        // 값이 같으면 올려도 됨으로 더한다.
        let printed = preview_add_item(&e.cfg, &e.home, &e.home, &req()).unwrap();
        let (item, _) = add_item_noted(
            &e.cfg,
            &e.home,
            &e.home,
            AddItem {
                allow: Some(Confirmed::for_test(printed)),
                ..req()
            },
        )
        .unwrap();
        assert_eq!(item.opinion(), Opinion::Allow);
    }

    #[test]
    fn the_opinion_is_refused_on_kinds_other_than_programs() {
        let e = this_env();
        e.item_add(new_item(ItemKind::Skill, "demo-skill")).unwrap();
        let before = e.text();
        let text = format!(
            "{}에는 업데이트 방식을(를) 쓸 수 없습니다",
            ItemKind::Skill.ko()
        );
        let off = EditItem {
            update: Some(SetOpinion::Notify),
            ..keep_item()
        };
        let err = e.item_edit(ItemKind::Skill, "demo-skill", off).unwrap_err();
        assert_eq!(format!("{err:#}"), text);
        // 미리 짓기는 늘 올려도 됨을 켜려는 요청의 것이다.
        let skill = ItemRef {
            device: None,
            kind: ItemKind::Skill,
            name: "demo-skill".into(),
        };
        let err = preview_edit_item(&e.cfg, &e.home, &e.home, &skill, &keep_item())
            .err()
            .unwrap();
        assert_eq!((format!("{err:#}"), e.text()), (text, before));
    }

    // 잠금을 기다린 저장이 그사이 꺼진 올려도 됨을 되살리지 않는다. 점검 잠금 없이 저장하는 길과 쥐는 길을 다 본다. (설계 6.14의 까닭)
    #[test]
    fn an_opinion_turned_off_by_the_holder_stays_off_after_the_waiting_saves() {
        use crate::save_lock::testing;
        let e = allow_env();
        e.item_add(prog("demo-tool")).unwrap();
        let turn_on = || {
            let seen = preview(&e, &keep_item());
            allow(&e, &seen.printed, keep_item()).unwrap();
            assert!(is_allowed(&e));
        };
        // 잠금을 쥔 쪽의 저장(`item edit … --update auto`)이 파일에 남긴 것이다.
        let turn_off = || {
            let mut cfg = Config::load(&e.cfg).unwrap();
            cfg.items.iter_mut().for_each(|item| item.update = None);
            cfg.save(&e.cfg).unwrap();
        };
        turn_on();
        testing::while_held(&e.cfg, || add_login(&e.cfg, "demo-login"), turn_off).unwrap();
        assert!(!is_allowed(&e));
        turn_on();
        let edit_other = || {
            e.item_edit(
                ItemKind::Program,
                "demo-tool",
                EditItem {
                    command: Some(Some("demo-t".into())),
                    ..keep_item()
                },
            )
        };
        testing::while_held(&e.cfg, edit_other, turn_off).unwrap();
        assert!(!is_allowed(&e));
        // 기다린 저장 둘은 제 변경을 남겼다.
        let cfg = Config::load(&e.cfg).unwrap();
        let tool = cfg
            .find_item_on(Some("demo-mac"), ItemKind::Program, "demo-tool")
            .unwrap();
        assert_eq!(
            (
                cfg.identity.personal_github_logins.len(),
                tool.command.as_deref()
            ),
            (1, Some("demo-t"))
        );
    }

    // demo-mini의 demo-cli를 설정에서 다시 읽는다.
    fn mini_cli(e: &Env) -> ItemConfig {
        Config::load(&e.cfg)
            .unwrap()
            .find_item_on(Some("demo-mini"), ItemKind::Program, "demo-cli")
            .unwrap()
            .clone()
    }

    // 잠금으로 고치는 것은 찍은 값 없이 저장되고, 바탕이 바뀌어도 꺼지지 않으며 돌린 수에도 들지 않는다.
    #[test]
    fn an_edit_to_never_needs_no_question_and_stays_when_the_basis_changes() {
        let e = allow_env();
        hand_allow_all(&e);
        let never = || EditItem {
            update: Some(SetOpinion::Never),
            ..keep_item()
        };
        assert_eq!(item_count(&e, "demo-cli", never), 0);
        let stays = |what: &str| {
            let item = mini_cli(&e);
            assert_eq!(
                (item.update.as_deref(), item.opinion()),
                (Some("never"), Opinion::Never),
                "{what}"
            );
        };
        stays("고친 뒤");
        let command = || EditItem {
            command: Some(Some("demo2".into())),
            ..keep_item()
        };
        assert_eq!(item_count(&e, "demo-cli", command), 0);
        assert_eq!(mini_cli(&e).command.as_deref(), Some("demo2"));
        stays("명령 낱말");
        let alias = || EditDevice {
            ssh: Some(Some("demo-other-alias".into())),
            ..keep_device()
        };
        assert_eq!(dev_count(&e, "demo-mini", alias), 0);
        stays("ssh 별칭");
        // 적지 않은 것으로 고치면 키가 빠진다.
        let notify = || EditItem {
            update: Some(SetOpinion::Notify),
            ..keep_item()
        };
        item_count(&e, "demo-cli", notify);
        assert_eq!(mini_cli(&e).update, None);
    }

    #[test]
    fn auto_is_written_only_when_asked_for_on_a_runtime() {
        let e = this_env();
        let saved = |name: &str| {
            Config::load(&e.cfg)
                .unwrap()
                .find_item_on(Some("demo-mac"), ItemKind::Program, name)
                .unwrap()
                .update
                .clone()
        };
        // 더하기: 적지 않으면 런타임이어도 칸이 없다
        e.item_add(prog("node")).unwrap();
        assert_eq!(saved("node"), None);
        for (name, want) in [("python3", Some("auto")), ("demo-cli", None)] {
            let (item, _) = add_item_auto(&e.cfg, &e.home, &e.home, prog(name)).unwrap();
            assert_eq!(
                (item.update.as_deref(), saved(name).as_deref()),
                (want, want),
                "{name}"
            );
        }
        // 고치기: 고친 뒤의 항목으로 정한다
        let to = |update, command: Option<&str>| EditItem {
            update,
            command: command.map(|word| Some(word.to_string())),
            ..keep_item()
        };
        let edit = |name: &str, req| e.item_edit(ItemKind::Program, name, req).unwrap();
        edit("node", to(Some(SetOpinion::Notify), None));
        assert_eq!(saved("node").as_deref(), Some("auto"));
        edit("node", to(Some(SetOpinion::Never), None));
        assert_eq!(saved("node").as_deref(), Some("never"));
        edit(
            "demo-cli",
            to(Some(SetOpinion::Notify), Some("/opt/demo-home/bin/python3")),
        );
        assert_eq!(saved("demo-cli").as_deref(), Some("auto"));
        // 업데이트 방식을 적지 않은 고치기는 값을 바꾸지 않는다
        edit("demo-cli", to(None, Some("demo2")));
        assert_eq!(saved("demo-cli").as_deref(), Some("auto"));
        // 런타임이 아니게 된 뒤의 auto는 칸을 지운다
        edit("demo-cli", to(Some(SetOpinion::Notify), None));
        assert_eq!(saved("demo-cli"), None);
        // 다른 종류는 거절하고 아무것도 쓰지 않는다
        let before = e.text();
        let skill = new_item(ItemKind::Skill, "demo-skill");
        let err = add_item_auto(&e.cfg, &e.home, &e.home, skill).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            format!(
                "{}에는 업데이트 방식을(를) 쓸 수 없습니다",
                ItemKind::Skill.ko()
            )
        );
        assert_eq!(e.text(), before);
    }

    // 올려도 됨이 저절로 꺼진 런타임은 봇도 올리지 않는 쪽(안내만)으로 간다.
    #[test]
    fn a_runtime_that_loses_allow_goes_back_to_tell_only() {
        let e = allow_env();
        hand_allow_all(&e);
        let command = || EditItem {
            command: Some(Some("python3".into())),
            ..keep_item()
        };
        assert_eq!(item_count(&e, "demo-cli", command), 1);
        let item = mini_cli(&e);
        assert_eq!(
            (item.update.as_deref(), crate::mode::mode_of(&item)),
            (None, Some(crate::mode::Mode::RuntimeDefault))
        );
    }

    // 읽는 곳만 고치는 요청입니다. (None이면 지웁니다)
    fn to_source(source: Option<&str>) -> EditItem {
        EditItem {
            source: Some(source.map(String::from)),
            ..keep_item()
        }
    }

    // 명령 낱말만 고치는 요청입니다. (None이면 지웁니다)
    fn to_command(command: Option<&str>) -> EditItem {
        EditItem {
            command: Some(command.map(String::from)),
            ..keep_item()
        }
    }

    // 그 장비(device)의 그 프로그램을 가리킵니다. 장비를 적지 않으면 이 장비의 것입니다.
    fn program_on(device: Option<&str>, name: &str) -> ItemRef {
        ItemRef {
            device: device.map(String::from),
            kind: ItemKind::Program,
            name: name.into(),
        }
    }

    // 이 장비의 그 프로그램을 화면의 길로 고칩니다. (when_free)
    fn screen_edit(e: &Env, name: &str, req: &EditItem) -> anyhow::Result<(ItemConfig, usize)> {
        when_free(|| {
            let item = program_on(None, name);
            edit_item_from_screen(&e.cfg, &e.data, &e.home, &e.home, item, req.clone())
        })
    }

    // 화면의 고치기는 런타임 기본이던 항목을 봇이 까는 항목으로 바꾸지 못하고, 거절하면 아무것도 쓰지 않는다.
    #[test]
    fn the_screen_cannot_take_an_item_out_of_the_runtime_default() {
        let worded = || AddItem {
            command: Some("python3".into()),
            ..prog("demo-tool")
        };
        let sourced = AddItem {
            source: Some("endoflife:demo-lang".into()),
            ..prog("demo-tool")
        };
        for (what, new, req) in [
            (
                "표의 읽는 곳",
                prog("docker"),
                to_source(Some("github:demo/docker")),
            ),
            ("명령 낱말 바꿈", worded(), to_command(Some("demo2"))),
            ("명령 낱말 지움", worded(), to_command(None)),
            ("적은 읽는 곳 지움", sourced, to_source(None)),
        ] {
            let e = this_env();
            let item = e.item_add(new).unwrap();
            assert_eq!(mode_of(&item), Some(Mode::RuntimeDefault), "{what}");
            let name = item.name.as_str();
            e.write_item_rows(&[(ItemKind::Program, name)]);
            let before = e.text();
            let err = screen_edit(&e, name, &req).unwrap_err();
            assert!(
                err.downcast_ref::<LeavesRuntime>().is_some(),
                "{what}: {err:#}"
            );
            assert_eq!(e.text(), before, "{what}");
            e.assert_items_left(&[(ItemKind::Program, name)]);
            // 화면의 것이 아닌 길은 같은 고치기를 저장한다.
            let saved = e.item_edit(ItemKind::Program, name, req).unwrap();
            assert_eq!(mode_of(&saved), Some(Mode::Auto), "{what}");
            assert_ne!(e.text(), before, "{what}");
        }
        // 거절은 보이는 글이 아니라 방식을 본다. 봇이 올리지 않는 장비라 글이 장비의 까닭인 항목도 거절한다.
        let e = this_env();
        add(&e, "demo-far", DeviceKind::Pc, Scope::Personal, false).unwrap();
        e.item_add(on("demo-far", prog("docker"))).unwrap();
        let cfg = Config::load(&e.cfg).unwrap();
        assert_eq!(
            mode_text(&cfg, &cfg.items[0]).as_deref(),
            Some("안내만 (ssh 별칭 없음)")
        );
        let before = e.text();
        let result = when_free(|| {
            let item = program_on(Some("demo-far"), "docker");
            let req = to_source(Some("github:demo/docker"));
            edit_item_from_screen(&e.cfg, &e.data, &e.home, &e.home, item, req)
        });
        let err = result.expect_err("봇이 올리지 않는 장비의 항목");
        assert!(err.downcast_ref::<LeavesRuntime>().is_some(), "{err:#}");
        assert_eq!(e.text(), before);
    }

    // 화면의 고치기는 그 바뀜이 아니면 저장한다. (이름, 등록할 때의 명령, 손으로 적은 값, 고치기, 뒤의 방식, 뒤의 값, 꺼진 수)
    #[test]
    fn the_screen_still_saves_edits_that_keep_or_narrow_the_mode() {
        let python = Some("python3");
        let demo2 = || to_command(Some("demo2"));
        let github = || to_source(Some("github:demo/docker"));
        for (name, command, written, req, mode, update, count) in [
            (
                "demo-tool",
                python,
                None,
                to_command(Some("node")),
                Mode::RuntimeDefault,
                None,
                0,
            ),
            ("demo-tool", None, None, github(), Mode::Auto, None, 0),
            (
                "demo-tool",
                None,
                None,
                to_command(Some("node")),
                Mode::RuntimeDefault,
                None,
                0,
            ),
            (
                "demo-tool",
                python,
                Some("never"),
                demo2(),
                Mode::Locked,
                Some("never"),
                0,
            ),
            (
                "docker",
                None,
                Some("auto"),
                github(),
                Mode::Auto,
                Some("auto"),
                0,
            ),
            (
                "demo-tool",
                python,
                Some("allow"),
                demo2(),
                Mode::Auto,
                None,
                1,
            ),
        ] {
            let what = format!("{name} {command:?} {written:?}");
            let e = this_env();
            e.item_add(AddItem {
                command: command.map(String::from),
                ..prog(name)
            })
            .unwrap();
            let mut cfg = Config::load(&e.cfg).unwrap();
            cfg.items[0].update = written.map(String::from);
            cfg.save(&e.cfg).unwrap();
            let (item, reverted) = screen_edit(&e, name, &req).unwrap();
            assert_eq!(
                (mode_of(&item), item.update.as_deref(), reverted),
                (Some(mode), update, count),
                "{what}"
            );
            // 고친 칸이 파일에 있다.
            assert_eq!(Config::load(&e.cfg).unwrap().items[0], item, "{what}");
            let kept = |new: &Option<Option<String>>, now: &Option<String>| {
                new.as_ref().is_none_or(|new| new == now)
            };
            assert!(
                kept(&req.command, &item.command) && kept(&req.source, &item.source),
                "{what}: {item:?}"
            );
        }
    }

    // 터미널의 고치기는 저장하고, 봇이 올리는 항목이 되었을 때만 알릴 것이 있다고 돌려준다.
    #[test]
    fn the_terminal_edit_tells_when_an_item_leaves_the_runtime_default() {
        let github = || to_source(Some("github:demo/docker"));
        let with = |update| EditItem {
            update: Some(update),
            ..github()
        };
        for (what, device, req, told, text) in [
            ("봇이 올리는 장비", None, github(), true, "자동 업데이트"),
            (
                "별칭이 없는 장비",
                Some("demo-far"),
                github(),
                false,
                "안내만 (ssh 별칭 없음)",
            ),
            (
                "잠금과 함께",
                None,
                with(SetOpinion::Never),
                false,
                "안내만 (잠금)",
            ),
            (
                "--update auto와 함께",
                None,
                with(SetOpinion::Notify),
                false,
                "자동 업데이트",
            ),
            (
                "여전히 런타임",
                None,
                to_command(Some("node")),
                false,
                "안내만 (런타임 기본)",
            ),
        ] {
            let e = this_env();
            add(&e, "demo-far", DeviceKind::Pc, Scope::Personal, false).unwrap();
            e.item_add(AddItem {
                device: device.map(String::from),
                ..prog("docker")
            })
            .unwrap();
            let (item, reverted, left) = when_free(|| {
                let item = program_on(device, "docker");
                edit_item_telling(&e.cfg, &e.data, &e.home, &e.home, item, req.clone())
            })
            .unwrap();
            assert_eq!((left, reverted), (told, 0), "{what}");
            let cfg = Config::load(&e.cfg).unwrap();
            assert_eq!(cfg.items, [item], "{what}");
            assert_eq!(
                mode_text(&cfg, &cfg.items[0]).as_deref(),
                Some(text),
                "{what}"
            );
        }
    }

    // 적어 둔 auto는 바탕(명령 낱말, ssh 별칭)이 바뀌어도 남고 돌린 수에도 들지 않는다.
    #[test]
    fn a_written_auto_stays_when_the_basis_changes() {
        let e = allow_env();
        let mut cfg = Config::load(&e.cfg).unwrap();
        cfg.items
            .iter_mut()
            .filter(|item| item.name == "demo-cli")
            .for_each(|item| item.update = Some("auto".into()));
        cfg.save(&e.cfg).unwrap();
        let command = || EditItem {
            command: Some(Some("demo2".into())),
            ..keep_item()
        };
        assert_eq!(item_count(&e, "demo-cli", command), 0);
        let item = mini_cli(&e);
        assert_eq!(
            (item.command.as_deref(), item.update.as_deref()),
            (Some("demo2"), Some("auto"))
        );
        let alias = || EditDevice {
            ssh: Some(Some("demo-other-alias".into())),
            ..keep_device()
        };
        assert_eq!(dev_count(&e, "demo-mini", alias), 0);
        assert_eq!(mini_cli(&e).update.as_deref(), Some("auto"));
    }

    // 기다리지 않음을 켜는 고치기입니다.
    fn no_wait_on() -> EditItem {
        EditItem {
            no_wait: Some(SetWait::NoWait(AgreedNoWait::for_test())),
            ..keep_item()
        }
    }

    #[test]
    fn no_wait_turns_on_and_off_and_stays_through_other_edits() {
        let e = this_env();
        e.item_add(prog("demo-cli")).unwrap();
        e.write_item_rows(&[(ItemKind::Program, "demo-cli")]);
        let reports = || {
            (
                e.report_text(ReportFile::Personal),
                e.report_text(ReportFile::Local),
            )
        };
        let edit = |req| {
            e.item_edit(ItemKind::Program, "demo-cli", req)
                .unwrap()
                .skips_wait()
        };
        let saved = || {
            Config::load(&e.cfg)
                .unwrap()
                .find_item_on(Some("demo-mac"), ItemKind::Program, "demo-cli")
                .unwrap()
                .skips_wait()
        };
        // 제 보고서가 아닌 쪽의 줄은 어떤 고치기든 지우므로, 그것을 먼저 지워 둔 글과 견준다.
        assert!(!edit(keep_item()));
        let before = reports();
        assert!(before.1.contains("demo-cli"), "{}", before.1);
        // 켜는 고치기는 지난 결과를 지우지 않는다.
        assert!(edit(no_wait_on()) && saved());
        assert_eq!(reports(), before);
        // 끄는 고치기도 지난 결과를 지우지 않고, 키가 파일에서 빠진다.
        let off = || EditItem {
            no_wait: Some(SetWait::Wait),
            ..keep_item()
        };
        assert!(!edit(off()) && !saved());
        assert!(!e.text().contains("no_wait"), "{}", e.text());
        assert_eq!(reports(), before);
        // 다른 칸을 고쳐도 켠 값은 그대로다.
        assert!(edit(no_wait_on()));
        for (what, req) in [
            (
                "명령",
                EditItem {
                    command: Some(Some("demo2".into())),
                    ..keep_item()
                },
            ),
            (
                "잠금",
                EditItem {
                    update: Some(SetOpinion::Never),
                    ..keep_item()
                },
            ),
            (
                "적지 않음",
                EditItem {
                    update: Some(SetOpinion::Notify),
                    ..keep_item()
                },
            ),
        ] {
            assert!(edit(req) && saved(), "{what}");
        }
        assert!(!edit(off()));
        assert!(!e.text().contains("no_wait"), "{}", e.text());
    }

    #[test]
    fn no_wait_is_refused_on_other_kinds_and_the_look_writes_nothing() {
        let e = this_env();
        e.item_add(new_item(ItemKind::Skill, "demo-skill")).unwrap();
        e.item_add(prog("demo-cli")).unwrap();
        add_item_never(&e.cfg, &e.home, &e.home, prog("demo-held")).unwrap();
        let before = e.text();
        let text = "스킬에는 기다리지 않음을(를) 쓸 수 없습니다";
        let off = EditItem {
            no_wait: Some(SetWait::Wait),
            ..keep_item()
        };
        for req in [no_wait_on(), off] {
            let err = e.item_edit(ItemKind::Skill, "demo-skill", req).unwrap_err();
            assert_eq!(format!("{err:#}"), text);
        }
        let look = |kind, name: &str, req: &EditItem, allow| {
            when_free(|| {
                let item = ItemRef {
                    device: None,
                    kind,
                    name: name.into(),
                };
                look_no_wait_edit(&e.cfg, &e.data, &e.home, &e.home, &item, req, allow)
            })
        };
        let refused = look(ItemKind::Skill, "demo-skill", &keep_item(), false);
        assert_eq!(format!("{:#}", refused.err().unwrap()), text);
        // 없는 항목이면 종류와 상관없이 그 오류가 먼저다.
        for kind in [ItemKind::Program, ItemKind::Skill] {
            let err = look(kind, "demo-nope", &keep_item(), false).err().unwrap();
            assert!(
                matches!(
                    err.downcast_ref::<ManageError>(),
                    Some(ManageError::ItemNotFound { .. })
                ),
                "{err:#}"
            );
        }
        let installs = |name: &str, req: &EditItem, allow| {
            let look = look(ItemKind::Program, name, req, allow).unwrap();
            assert_eq!(
                (look.device.as_deref(), look.name.as_str()),
                (Some("demo-mac"), name)
            );
            look.installs
        };
        assert!(installs("demo-cli", &keep_item(), false));
        assert!(!installs("demo-held", &keep_item(), false));
        assert!(installs("demo-held", &keep_item(), true));
        // 같은 명령에 적은 업데이트 방식은 고친 뒤의 것으로 본다.
        let to = |update| EditItem {
            update: Some(update),
            ..keep_item()
        };
        assert!(!installs("demo-cli", &to(SetOpinion::Never), false));
        assert!(installs("demo-held", &to(SetOpinion::Notify), false));
        // 더하기의 미리 보기도 같다.
        let add = |req: &AddItem, mode| look_no_wait_add(&e.cfg, &e.home, &e.home, req, mode);
        let skill = add(&new_item(ItemKind::Skill, "demo-other"), NewMode::Unset);
        assert_eq!(format!("{:#}", skill.err().unwrap()), text);
        // 적지 않은 런타임은 봇이 까는 항목이 아니다.
        for (mode, plain, runtime) in [
            (NewMode::Unset, true, false),
            (NewMode::Auto, true, true),
            (NewMode::Allow, true, true),
            (NewMode::Never, false, false),
        ] {
            for (name, installs) in [("demo-new", plain), ("node", runtime)] {
                let look = add(&prog(name), mode).unwrap();
                assert_eq!(look.installs, installs, "{name} {mode:?}");
            }
        }
        assert_eq!(e.text(), before);
    }

    // 점검이 돌고 있으면 설정을 읽기 전에 끝난다.
    #[test]
    fn the_no_wait_look_ends_with_busy_before_reading_the_config() {
        let e = this_env();
        std::fs::write(&e.cfg, "[[items").unwrap();
        std::fs::create_dir_all(&e.data).unwrap();
        let held = std::fs::File::create(e.data.join("check.lock")).unwrap();
        crate::testutil::lock_soon(&held);
        let item = ItemRef {
            device: None,
            kind: ItemKind::Program,
            name: "demo-cli".into(),
        };
        let err = look_no_wait_edit(
            &e.cfg,
            &e.data,
            &e.home,
            &e.home,
            &item,
            &keep_item(),
            false,
        )
        .err()
        .unwrap();
        assert!(
            matches!(err.downcast_ref::<CheckError>(), Some(CheckError::Busy)),
            "{err:#}"
        );
    }

    // 설정 파일을 쓰는 것이 꼭 한 번이므로, 더한 뒤에 고치는 둘째 저장이 없다.
    #[test]
    fn adding_a_never_item_saves_once() {
        let e = this_env();
        crate::config::testing::WRITES.set(0);
        let (item, notices) = add_item_never(&e.cfg, &e.home, &e.home, prog("demo-cli")).unwrap();
        assert_eq!(crate::config::testing::WRITES.get(), 1);
        assert_eq!(
            (item.update.as_deref(), item.opinion(), notices.len()),
            (Some("never"), Opinion::Never, 0)
        );
        let saved = Config::load(&e.cfg).unwrap();
        assert_eq!(
            saved.find_item_on(Some("demo-mac"), ItemKind::Program, "demo-cli"),
            Some(&item)
        );
        // 저장하지 못하면 항목도 남지 않는다. 프로그램이 아닌 종류도 거절한다.
        let before = e.text();
        crate::save_lock::testing::set_wait(&e.cfg, std::time::Duration::ZERO);
        let held = crate::save_lock::testing::hold(&e.cfg);
        add_item_never(&e.cfg, &e.home, &e.home, prog("demo-tool")).unwrap_err();
        drop(held);
        let skill = new_item(ItemKind::Skill, "demo-skill");
        let err = add_item_never(&e.cfg, &e.home, &e.home, skill).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            format!(
                "{}에는 업데이트 방식을(를) 쓸 수 없습니다",
                ItemKind::Skill.ko()
            )
        );
        assert_eq!(e.text(), before);
    }

    // ---- 올려도 됨이 저절로 꺼지는 규칙 ----

    // 설정을 읽어 모든 프로그램 항목을 올려도 됨으로 두고 저장합니다. (시험의 손 고침)
    fn hand_allow_all(e: &Env) {
        let mut cfg = Config::load(&e.cfg).unwrap();
        cfg.items
            .iter_mut()
            .filter(|item| item.kind == ItemKind::Program)
            .for_each(|item| item.update = Some("allow".into()));
        cfg.save(&e.cfg).unwrap();
    }

    // 올려도 됨인 항목을 설정의 차례로 `<장비>/<이름>`으로 봅니다. 장비가 정해지지 않은 항목의 장비는 `—`입니다.
    fn allowed(e: &Env) -> Vec<String> {
        let cfg = Config::load(&e.cfg).unwrap();
        cfg.items
            .iter()
            .filter(|item| item.opinion() == Opinion::Allow)
            .map(|item| format!("{}/{}", cfg.item_device(item).unwrap_or("—"), item.name))
            .collect()
    }

    // 그 장비를 고치고 돌린 수를 봅니다. (when_free)
    fn dev_count(e: &Env, name: &str, req: impl Fn() -> EditDevice) -> usize {
        when_free(|| edit_device(&e.cfg, &e.data, name, req()))
            .unwrap()
            .1
    }

    // 장비를 더하고 돌린 수를 봅니다. (when_free)
    fn add_count(e: &Env, req: impl Fn() -> AddDevice) -> usize {
        when_free(|| add_device(&e.cfg, &e.data, req())).unwrap().1
    }

    // demo-mini의 그 프로그램을 고치고 돌린 수를 봅니다. (when_free)
    fn item_count(e: &Env, name: &str, req: impl Fn() -> EditItem) -> usize {
        when_free(|| {
            let item = ItemRef {
                device: Some("demo-mini".into()),
                kind: ItemKind::Program,
                name: name.into(),
            };
            edit_item(&e.cfg, &e.data, &e.home, &e.home, item, req())
        })
        .unwrap()
        .1
    }

    // allow_env의 항목은 [demo-mini/demo-cli, (이 시험이 더한) demo-mac/demo-tool]이다.
    #[test]
    fn changing_the_kind_scope_or_alias_of_a_device_turns_its_opinions_off() {
        type Req = fn() -> EditDevice;
        let cases: [(&str, Req, usize, &[&str]); 4] = [
            (
                "종류",
                || EditDevice {
                    kind: Some(DeviceKind::Server),
                    ..keep_device()
                },
                1,
                &["demo-mac/demo-tool"],
            ),
            (
                "구분",
                || EditDevice {
                    scope: Some(Scope::Company),
                    ..keep_device()
                },
                1,
                &["demo-mac/demo-tool"],
            ),
            (
                "별칭",
                || EditDevice {
                    ssh: Some(Some("demo-other-alias".into())),
                    ..keep_device()
                },
                1,
                &["demo-mac/demo-tool"],
            ),
            (
                "이름",
                || EditDevice {
                    name: Some("demo-mini2".into()),
                    ..keep_device()
                },
                0,
                &["demo-mini2/demo-cli", "demo-mac/demo-tool"],
            ),
        ];
        for (what, req, count, left) in cases {
            let e = allow_env();
            e.item_add(prog("demo-tool")).unwrap();
            hand_allow_all(&e);
            assert_eq!(dev_count(&e, "demo-mini", req), count, "{what}");
            assert_eq!(allowed(&e), left, "{what}");
        }
    }

    #[test]
    fn renaming_this_device_keeps_its_opinions() {
        let e = this_env();
        e.item_add(prog("demo-tool")).unwrap();
        hand_allow_all(&e);
        // 장비를 적지 않은 항목. hand_allow_all을 먼저 불렀다. 뒤에 부르면 읽을 때 채운 장비 이름이 저장되어 장비를 적은 항목이 된다.
        let mut cfg = Config::load(&e.cfg).unwrap();
        let mut free = ItemConfig::new(ItemKind::Program, "demo-free");
        free.update = Some("allow".into());
        cfg.items.push(free);
        cfg.save(&e.cfg).unwrap();
        assert_eq!(
            dev_count(&e, "demo-mac", || EditDevice {
                name: Some("demo-mac2".into()),
                ..keep_device()
            }),
            0
        );
        assert_eq!(allowed(&e), ["demo-mac2/demo-tool", "demo-mac2/demo-free"]);
    }

    #[test]
    fn becoming_or_ceasing_to_be_this_device_turns_the_opinions_off() {
        let e = allow_env();
        e.item_add(prog("demo-tool")).unwrap();
        hand_allow_all(&e);
        assert_eq!(
            dev_count(&e, "demo-mini", || EditDevice {
                this: true,
                ..keep_device()
            }),
            2
        );
        assert!(allowed(&e).is_empty());
    }

    // 장비를 적지 않은 항목이 이 장비 표시를 따라 종류·구분이 같고 별칭이 없는 다른 장비로 옮겨 가도 꺼진다.
    // 두 장비에서 다른 것은 devices 안의 자리뿐이다. (손으로 쓴 설정)
    #[test]
    fn an_item_without_a_device_following_the_mark_to_a_like_device_turns_off() {
        let e = env();
        std::fs::create_dir_all(e.cfg.parent().unwrap()).unwrap();
        let text = "config_version = 1\n\n[[devices]]\nname = \"demo-book\"\nkind = \"pc\"\nscope = \"personal\"\n\n[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"personal\"\n\n[[items]]\nkind = \"program\"\nname = \"demo-free\"\nupdate = \"allow\"\n";
        std::fs::write(&e.cfg, text).unwrap();
        crate::devices::write_marker(&e.cfg, "demo-book").unwrap();
        assert_eq!(allowed(&e), ["demo-book/demo-free"]);
        assert_eq!(
            dev_count(&e, "demo-mini", || EditDevice {
                this: true,
                ..keep_device()
            }),
            1
        );
        assert!(allowed(&e).is_empty());
    }

    // 표시 파일은 그대로인데 그 이름의 장비가 생겨 이 장비가 되는 두 길이다. (손으로 쓴 설정)
    #[test]
    fn a_device_taking_the_name_the_mark_pointed_to_turns_the_opinions_off() {
        let text = "config_version = 1\n\n[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"personal\"\n\n[[items]]\ndevice = \"demo-mini\"\nkind = \"program\"\nname = \"demo-cli\"\nupdate = \"allow\"\n\n[[items]]\nkind = \"program\"\nname = \"demo-free\"\nupdate = \"allow\"\n";
        for rename in [false, true] {
            let e = env();
            std::fs::create_dir_all(e.cfg.parent().unwrap()).unwrap();
            std::fs::write(&e.cfg, text).unwrap();
            crate::devices::write_marker(&e.cfg, "demo-ghost").unwrap();
            let count = if rename {
                dev_count(&e, "demo-mini", || EditDevice {
                    name: Some("demo-ghost".into()),
                    ..keep_device()
                })
            } else {
                add_count(&e, || AddDevice {
                    name: "demo-ghost".into(),
                    kind: DeviceKind::Pc,
                    scope: Scope::Personal,
                    this: false,
                    ssh: None,
                })
            };
            // 더하면 장비를 적지 않은 항목이, 이름을 바꾸면 둘 다 이 장비의 항목이 된다.
            assert_eq!(count, if rename { 2 } else { 1 }, "{rename}");
            let left: &[&str] = if rename { &[] } else { &["demo-mini/demo-cli"] };
            assert_eq!(allowed(&e), left, "{rename}");
        }
    }

    #[test]
    fn changing_the_command_or_source_turns_the_opinion_off_unless_allow_is_given_again() {
        let e = allow_env();
        let turn_on = || {
            let seen = preview(&e, &keep_item());
            allow(&e, &seen.printed, keep_item()).unwrap();
        };
        type Req = fn() -> EditItem;
        let reqs: [Req; 2] = [
            || EditItem {
                command: Some(Some("demo2".into())),
                ..keep_item()
            },
            || EditItem {
                source: Some(Some("github:demo/demo-cli".into())),
                ..keep_item()
            },
        ];
        for req in reqs {
            turn_on();
            assert_eq!(item_count(&e, "demo-cli", req), 1);
            assert!(!is_allowed(&e));
        }
        turn_on();
        let req = || EditItem {
            command: Some(Some("demo3".into())),
            ..keep_item()
        };
        let seen = preview(&e, &req());
        let again = || EditItem {
            update: Some(SetOpinion::Allow(Confirmed::for_test(seen.printed.clone()))),
            ..req()
        };
        assert_eq!(item_count(&e, "demo-cli", again), 0);
        assert!(is_allowed(&e));
    }

    // 요청에 칸이 있었는지가 아니라 값이 바뀌었는지로 끈다. (Review Focus 3)
    #[test]
    fn giving_the_same_values_again_keeps_the_opinion() {
        let e = allow_env();
        e.item_add(on("demo-mini", prog("demo-tool"))).unwrap();
        hand_allow_all(&e);
        let same = || EditDevice {
            kind: Some(DeviceKind::Pc),
            scope: Some(Scope::Personal),
            ssh: Some(Some("demo-mini-alias".into())),
            ..keep_device()
        };
        assert_eq!(dev_count(&e, "demo-mini", same), 0);
        assert_eq!(
            item_count(&e, "demo-cli", || EditItem {
                command: Some(Some("demo".into())),
                ..keep_item()
            }),
            0
        );
        // 명령을 적지 않은 항목에 이름과 같은 명령을 적고, 없는 읽는 곳을 지운다.
        assert_eq!(
            item_count(&e, "demo-tool", || EditItem {
                command: Some(Some("demo-tool".into())),
                ..keep_item()
            }),
            0
        );
        assert_eq!(
            item_count(&e, "demo-tool", || EditItem {
                source: Some(None),
                ..keep_item()
            }),
            0
        );
        assert_eq!(allowed(&e), ["demo-mini/demo-cli", "demo-mini/demo-tool"]);
    }
}
