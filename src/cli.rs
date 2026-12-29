// 명령줄 인자 모양입니다. (clap derive: 구조체와 enum 정의만으로 인자 해석기를 만들어 줍니다)

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

use crate::agent::did::DidResult;
use crate::agent::init::Role;
use crate::agent::orders::Why;
use crate::config::ItemKind;
use crate::model::{DeviceKind, ProjectKind, Scope};
use crate::report::ReportFile;

#[derive(Parser, Debug)]
// version: Cargo.toml의 버전을 `--version`으로 보여 줍니다. (scripts/build-linux.sh가 지은 파일이 도는지 볼 때 씁니다)
#[command(
    name = "system-ops",
    version,
    about = "내 프로젝트 폴더를 점검하는 도구"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// 프로젝트와 장비를 점검하고 보고서를 씁니다
    Check {
        /// 점검할 프로젝트 이름 (여러 번 쓸 수 있고, 없으면 모든 프로젝트)
        #[arg(long = "project", value_name = "NAME")]
        projects: Vec<String>,
        /// 글 대신 JSON으로 출력합니다
        #[arg(long)]
        json: bool,
        /// 네트워크를 쓰지 않습니다 (캐시만 쓰고, git ls-remote도 다른 장비 읽기도 하지 않습니다)
        #[arg(long)]
        offline: bool,
        /// 사람 없이 돌립니다: 깨끗한 복사본을 맞추고 점검합니다. 경고와 자세한 오류 글은 데이터 폴더의 unattended.log에만 남깁니다
        #[arg(long, conflicts_with_all = ["projects", "json", "offline"])]
        unattended: bool,
    },
    /// 저장된 보고서를 출력합니다
    Report {
        /// 보고서 하나만 봅니다 (없으면 있는 것 모두)
        #[arg(long)]
        file: Option<ReportFileArg>,
        #[arg(long)]
        json: bool,
    },
    /// 점검할 프로젝트를 등록하고 고칩니다 (추천과 훑을 폴더도 여기서)
    #[command(subcommand)]
    Project(ProjectCmd),
    /// 회사 프로젝트를 넘길 곳의 이름을 등록합니다 (넣는 방법은 뒤 단계에서 만듭니다)
    #[command(subcommand)]
    Handoff(HandoffCmd),
    /// 장비를 등록하고 고칩니다 (이 장비 정하기도 여기서)
    #[command(subcommand)]
    Device(DeviceCmd),
    /// 점검할 장비 항목(프로그램, 도구, Claude 플러그인, 마켓플레이스, 스킬)을 등록하고 고칩니다 (추천과 찾을 폴더도 여기서)
    #[command(subcommand)]
    Item(ItemCmd),
    /// 등록한 프로그램을 올립니다: update <종류> <이름>은 그 항목 하나, update --allowed는 올려도 됨인 프로그램 모두
    // 두 꼴(<종류> <이름>, --allowed) 가운데 꼭 하나만 씁니다. 어기면 clap의 인자 오류(종료 코드 2)입니다.
    #[command(group(clap::ArgGroup::new("form").required(true).args(["kind", "allowed"])))]
    Update {
        #[arg(requires = "name")]
        kind: Option<ItemKindArg>,
        name: Option<String>,
        /// 올려도 됨(allow)인 프로그램 항목을 모두 올립니다
        #[arg(long, conflicts_with_all = ["kind", "name"])]
        allowed: bool,
        /// 장비 이름. 없으면 직접 시킨 꼴은 이 장비, --allowed는 이 장비와 읽을 수 있는 다른 장비 모두. 읽을 수 없는 장비의 올려도 됨 항목은 접속하지 않고 올리지 않음 줄로 알립니다
        #[arg(long)]
        device: Option<String>,
        /// 이 버전을 올립니다 (3일이 지나지 않았어도 기다리지 않습니다)
        #[arg(
            long,
            value_name = "버전",
            requires = "kind",
            conflicts_with = "allowed"
        )]
        to: Option<String>,
        /// 읽고 고르기까지만 하고 무엇을 올릴지 찍습니다. 장비에 쓰는 글을 보내지 않습니다
        #[arg(long)]
        dry_run: bool,
        /// 오프라인이면 올리지 않고 끝납니다 (종료 코드 1)
        #[arg(long)]
        offline: bool,
    },
    /// 정해진 시각에 도는 에이전트가 쓰는 명령입니다
    #[command(subcommand)]
    Agent(AgentCmd),
    /// 날마다 정해진 시각의 점검을 예약합니다 (macOS만)
    #[command(subcommand)]
    Schedule(ScheduleCmd),
    /// 개인 계정 목록을 관리합니다 (원격 주소의 주인이 여기 있어야 개인으로 등록됩니다)
    #[command(subcommand)]
    Identity(IdentityCmd),
    /// 옛 명령입니다. item 명령으로 바뀌어, 어떤 인자를 받아도 그 안내로 끝납니다
    #[command(hide = true, disable_help_flag = true)]
    Plugin {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// 이 맥에서만 열리는 화면(웹 UI)을 엽니다 (Ctrl-C로 끝냅니다)
    Ui {
        /// 서버 포트 (0이면 빈 포트를 자동으로 고릅니다)
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// 브라우저를 자동으로 열지 않고 주소만 출력합니다
        #[arg(long)]
        no_open: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum ProjectCmd {
    /// 등록한 프로젝트를 보여 줍니다 (막힌 까닭, 원격 없음, 이 장비에 폴더 없음도 함께)
    List {
        #[arg(long)]
        json: bool,
    },
    /// 프로젝트를 등록합니다 (폴더의 원격은 폴더에서 읽습니다)
    Add {
        /// 프로젝트 폴더 (폴더 없이 등록하려면 --remote)
        #[arg(required_unless_present = "remote")]
        path: Option<String>,
        #[arg(long)]
        scope: ScopeArg,
        /// 이름 (없으면 폴더 이름)
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        kind: Option<KindArg>,
        /// 폴더에 원격이 여럿이고 origin이 없을 때 쓸 원격 이름
        #[arg(long, conflicts_with = "remote")]
        remote_name: Option<String>,
        /// 폴더 없이 원격 주소만으로 등록합니다 (--name 필요)
        #[arg(long, conflicts_with = "path")]
        remote: Option<String>,
        /// 떠 있는 곳 (container 또는 등록한 서버 이름)
        #[arg(long)]
        deployed: Option<String>,
        /// 기준 가지 (없으면 원격의 기본 가지를 읽습니다)
        #[arg(long)]
        base: Option<String>,
        /// 봇이 고치는 데까지 (개인 프로젝트만. 쓸 수 있는 값: pr)
        #[arg(long = "auto-fix")]
        auto_fix: Option<String>,
        /// 넘길 곳 (회사 프로젝트만. handoff add로 등록한 이름)
        #[arg(long)]
        handoff: Option<String>,
        /// 열쇠 파일 (폴더 없이 원격 주소로 등록한 개인 프로젝트의 ssh 주소만. 그 저장소만 읽는 열쇠)
        #[arg(long)]
        key: Option<String>,
    },
    /// 등록한 프로젝트를 고칩니다 (이름이나 구분을 바꾸면 지난 결과를 바로 지웁니다)
    Edit {
        name: String,
        /// 새 이름
        #[arg(long = "name", value_name = "NEW")]
        new_name: Option<String>,
        #[arg(long)]
        scope: Option<ScopeArg>,
        /// 새 폴더 (원격과 하위 폴더를 다시 읽습니다)
        #[arg(long)]
        path: Option<String>,
        /// 종류 (none이면 지웁니다)
        #[arg(long)]
        kind: Option<EditKindArg>,
        /// 폴더에서 원격과 하위 폴더를 다시 읽습니다
        #[arg(long)]
        reread: bool,
        /// 떠 있는 곳 (container 또는 등록한 서버 이름)
        #[arg(long, conflicts_with = "no_deployed")]
        deployed: Option<String>,
        /// 떠 있는 곳을 지웁니다
        #[arg(long)]
        no_deployed: bool,
        /// 기준 가지 (없으면 원격의 기본 가지를 읽습니다)
        #[arg(long, conflicts_with = "no_base")]
        base: Option<String>,
        /// 기준 가지를 지웁니다
        #[arg(long)]
        no_base: bool,
        /// 봇이 고치는 데까지 (개인 프로젝트만. 쓸 수 있는 값: pr)
        #[arg(long = "auto-fix", conflicts_with = "no_auto_fix")]
        auto_fix: Option<String>,
        /// auto_fix를 지웁니다 ([defaults]의 값을 씁니다)
        #[arg(long = "no-auto-fix")]
        no_auto_fix: bool,
        /// 넘길 곳 (회사 프로젝트만. handoff add로 등록한 이름)
        #[arg(long, conflicts_with = "no_handoff")]
        handoff: Option<String>,
        /// 넘길 곳을 지웁니다
        #[arg(long = "no-handoff")]
        no_handoff: bool,
        /// 열쇠 파일 (폴더 없이 원격 주소로 등록한 개인 프로젝트의 ssh 주소만. 그 저장소만 읽는 열쇠)
        #[arg(long, conflicts_with = "no_key")]
        key: Option<String>,
        /// 열쇠 파일을 지웁니다
        #[arg(long = "no-key")]
        no_key: bool,
    },
    /// 등록을 지웁니다 (폴더와 파일은 지우지 않고, 지난 결과와 받아 둔 깨끗한 복사본은 바로 지웁니다)
    Remove { name: String },
    /// 복사본을 받아 옵니다 (폴더 없이 원격 주소로 등록한 개인 프로젝트. 이름을 주면 그 프로젝트만)
    Sync {
        /// 받아 올 프로젝트의 이름들 (없으면 모두)
        names: Vec<String>,
    },
    /// 훑을 폴더에서 등록할 만한 프로젝트를 보여 줍니다
    Suggest {
        #[arg(long)]
        json: bool,
        /// 숨긴 후보도 보여 줍니다
        #[arg(long)]
        hidden: bool,
    },
    /// 추천을 찾을 폴더(훑을 폴더)를 관리합니다
    #[command(subcommand)]
    Root(RootCmd),
    /// 추천 후보를 숨깁니다
    Hide { path: String },
    /// 숨긴 추천 후보를 다시 보이게 합니다
    Unhide { path: String },
}

#[derive(Subcommand, Debug)]
pub enum DeviceCmd {
    /// 등록한 장비를 보여 줍니다 (이 장비 표시나 ssh 별칭, 항목 수, 떠 있는 프로젝트 수도 함께)
    List {
        #[arg(long)]
        json: bool,
    },
    /// 장비를 등록합니다
    Add {
        name: String,
        #[arg(long)]
        kind: DeviceKindArg,
        #[arg(long)]
        scope: ScopeArg,
        /// 이 도구가 돌고 있는 장비로 정합니다
        #[arg(long)]
        this: bool,
        /// 그 장비에 ssh로 들어갈 때 쓰는 별칭입니다 (~/.ssh/config의 Host 이름)
        #[arg(long)]
        ssh: Option<String>,
    },
    /// 등록한 장비를 고칩니다 (이름, 구분, ssh 별칭을 바꾸면 그 장비의 지난 결과를 바로 지웁니다)
    Edit {
        name: String,
        /// 새 이름
        #[arg(long = "name", value_name = "NEW")]
        new_name: Option<String>,
        #[arg(long)]
        kind: Option<DeviceKindArg>,
        #[arg(long)]
        scope: Option<ScopeArg>,
        /// 그 장비에 ssh로 들어갈 때 쓰는 별칭입니다 (~/.ssh/config의 Host 이름)
        #[arg(long, conflicts_with = "no_ssh")]
        ssh: Option<String>,
        /// ssh 별칭을 지웁니다 (그 장비를 읽지 않습니다)
        #[arg(long)]
        no_ssh: bool,
    },
    /// 등록을 지웁니다 (이 장비, 항목을 등록한 장비, 프로젝트가 떠 있는 장비는 지울 수 없습니다)
    Remove { name: String },
    /// 이 도구가 돌고 있는 장비로 정합니다
    This { name: String },
}

#[derive(Subcommand, Debug)]
pub enum ItemCmd {
    /// 등록한 장비 항목을 보여 줍니다
    List {
        #[arg(long)]
        json: bool,
        /// 그 장비의 항목만 보여 줍니다 (적지 않으면 모든 장비)
        #[arg(long)]
        device: Option<String>,
    },
    /// 이 장비를 조사해 등록할 만한 항목을 보여 줍니다 (아무것도 바꾸지 않고 네트워크를 쓰지 않습니다)
    Suggest {
        #[arg(long)]
        json: bool,
        /// 숨긴 후보도 보여 줍니다
        #[arg(long)]
        hidden: bool,
    },
    /// 장비 항목을 등록합니다 (종류마다 쓸 수 있는 옵션이 다릅니다)
    #[command(subcommand)]
    Add(ItemAddCmd),
    /// 등록한 장비 항목을 고칩니다 (구분, 폴더, 원격, 명령, 읽는 곳을 바꾸면 지난 결과를 바로 지웁니다)
    // --yes는 물을 것(--update나 --no-wait)이 하나라도 있어야 줄 수 있습니다. 둘을 함께 줄 수 있어 multiple입니다.
    #[command(group = clap::ArgGroup::new("asks").args(["update", "no_wait"]).multiple(true))]
    Edit {
        kind: ItemKindArg,
        name: String,
        /// 항목이 있는 장비입니다 (적지 않으면 이 장비)
        #[arg(long)]
        device: Option<String>,
        #[arg(long)]
        scope: Option<ScopeArg>,
        /// 새 도구 폴더 (원격을 다시 읽습니다)
        #[arg(long)]
        path: Option<String>,
        /// 도구가 견줄 원격 이름
        #[arg(long)]
        remote: Option<String>,
        /// 프로그램의 실행 명령
        #[arg(long, conflicts_with = "no_command")]
        command: Option<String>,
        /// 프로그램의 실행 명령을 지웁니다 (이름으로 실행합니다)
        #[arg(long)]
        no_command: bool,
        /// 프로그램의 최신을 읽는 곳 (npm:<패키지>, github:<주인>/<저장소>, endoflife:<제품>)
        #[arg(long, conflicts_with = "no_source")]
        source: Option<String>,
        /// 프로그램의 최신을 읽는 곳을 지웁니다 (이름으로 정해진 곳에서 읽고, 그런 곳이 없으면 깔린 버전만 보입니다)
        #[arg(long)]
        no_source: bool,
        /// 프로그램의 업데이트 방식을 정합니다: auto(봇이 올립니다)나 never(알리기만 하고, 어떤 꼴의 update도 올리지 않게 잠급니다)는 묻지 않고 저장합니다. allow(봇에 더해 update --allowed와 화면의 단추도 올립니다)는 무엇에 주는지 찍고 y나 --yes를 받아야 저장합니다
        #[arg(long, value_enum)]
        update: Option<UpdateArg>,
        /// 봇이 새 버전을 72시간 기다리지 않고 바로 올리게 합니다. 무엇을 뜻하는지 찍고 y나 --yes를 받아야 저장합니다. 사람이 치는 update와 update --allowed는 그대로 기다립니다
        #[arg(long)]
        no_wait: bool,
        /// 다시 72시간을 기다리게 합니다 (묻지 않습니다)
        #[arg(long, conflicts_with = "no_wait")]
        wait: bool,
        /// --update allow와 --no-wait가 묻지 않고 저장하게 합니다 (값은 그대로 찍습니다)
        #[arg(long, requires = "asks")]
        yes: bool,
    },
    /// 등록을 지웁니다 (폴더와 설치된 것은 지우지 않고, 지난 결과는 바로 지웁니다)
    Remove {
        kind: ItemKindArg,
        name: String,
        /// 항목이 있는 장비입니다 (적지 않으면 이 장비)
        #[arg(long)]
        device: Option<String>,
    },
    /// 추천 후보를 숨깁니다 (도구는 폴더, 그 밖은 이름)
    Hide { kind: ItemKindArg, key: String },
    /// 숨긴 추천 후보를 다시 보이게 합니다
    Unhide { kind: ItemKindArg, key: String },
    /// 도구를 찾을 폴더를 관리합니다
    #[command(subcommand)]
    Root(ItemRootCmd),
}

#[derive(Subcommand, Debug)]
pub enum ItemAddCmd {
    /// 도구(git 저장소 폴더)를 등록합니다
    Tool {
        /// 도구 폴더
        path: String,
        /// 이름 (없으면 폴더 이름)
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        scope: Option<ScopeArg>,
        /// 견줄 원격 이름 (없으면 origin)
        #[arg(long)]
        remote: Option<String>,
        /// 항목이 있는 장비입니다 (적지 않으면 이 장비)
        #[arg(long)]
        device: Option<String>,
    },
    /// 프로그램을 등록합니다 (구분은 항목이 있는 장비를 따릅니다)
    // 묶음은 item edit의 것과 같습니다.
    #[command(group = clap::ArgGroup::new("asks").args(["update", "no_wait"]).multiple(true))]
    Program {
        name: String,
        /// 실행 명령 (없으면 이름)
        #[arg(long)]
        command: Option<String>,
        /// 최신을 읽는 곳 (npm:<패키지>, github:<주인>/<저장소>, endoflife:<제품>). 적지 않으면 이름으로 정해진 곳에서 읽고, 그런 곳이 없으면 깔린 버전만 보입니다
        #[arg(long)]
        source: Option<String>,
        /// 항목이 있는 장비입니다 (적지 않으면 이 장비)
        #[arg(long)]
        device: Option<String>,
        /// 업데이트 방식을 정합니다: auto(봇이 올립니다)나 never(알리기만 하고, 어떤 꼴의 update도 올리지 않게 잠급니다)는 묻지 않고 저장합니다. allow(봇에 더해 update --allowed와 화면의 단추도 올립니다)는 무엇에 주는지 찍고 y나 --yes를 받아야 저장합니다. 적지 않으면 자동 업데이트이고, 언어 런타임은 안내만입니다
        #[arg(long, value_enum)]
        update: Option<UpdateArg>,
        /// 봇이 새 버전을 72시간 기다리지 않고 바로 올리게 합니다. 무엇을 뜻하는지 찍고 y나 --yes를 받아야 저장합니다. 사람이 치는 update와 update --allowed는 그대로 기다립니다
        #[arg(long)]
        no_wait: bool,
        /// --update allow와 --no-wait가 묻지 않고 저장하게 합니다 (값은 그대로 찍습니다)
        #[arg(long, requires = "asks")]
        yes: bool,
    },
    /// Claude 플러그인을 등록합니다 (이름은 <이름>@<마켓플레이스>)
    ClaudePlugin {
        name: String,
        #[arg(long)]
        scope: Option<ScopeArg>,
        /// 항목이 있는 장비입니다 (적지 않으면 이 장비)
        #[arg(long)]
        device: Option<String>,
    },
    /// Claude 마켓플레이스를 등록합니다
    Marketplace {
        name: String,
        #[arg(long)]
        scope: Option<ScopeArg>,
        /// 항목이 있는 장비입니다 (적지 않으면 이 장비)
        #[arg(long)]
        device: Option<String>,
    },
    /// 스킬을 등록합니다
    Skill {
        name: String,
        #[arg(long)]
        scope: Option<ScopeArg>,
        /// 항목이 있는 장비입니다 (적지 않으면 이 장비)
        #[arg(long)]
        device: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum RootCmd {
    /// 훑을 폴더를 더합니다
    Add { path: String },
    /// 훑을 폴더를 뺍니다
    Remove { path: String },
}

#[derive(Subcommand, Debug)]
pub enum ItemRootCmd {
    /// 도구를 찾을 폴더를 더합니다
    Add { path: String },
    /// 도구를 찾을 폴더를 뺍니다
    Remove { path: String },
}

#[derive(Subcommand, Debug)]
pub enum HandoffCmd {
    /// 등록한 넘길 곳을 보여 줍니다
    List {
        #[arg(long)]
        json: bool,
    },
    /// 넘길 곳의 이름을 더합니다
    Add { name: String },
    /// 넘길 곳을 뺍니다 (쓰는 프로젝트가 있으면 거절합니다)
    Remove { name: String },
}

#[derive(Subcommand, Debug)]
pub enum IdentityCmd {
    /// 개인 계정 목록을 보여 줍니다
    List {
        #[arg(long)]
        json: bool,
    },
    /// 개인 계정을 더합니다
    Add { login: String },
    /// 개인 계정을 뺍니다 (쓰는 개인 프로젝트가 있으면 거절합니다)
    Remove { login: String },
}

#[derive(Subcommand, Debug)]
pub enum AgentCmd {
    /// 조회 봇의 Claude Code가 부르는 훅입니다: 표준 입력의 도구 호출 하나를 보고 허용(0)이나 거절(2)을 찍습니다
    #[command(hide = true, disable_help_flag = true)]
    Guard,
    /// 봇 폴더에 그 봇의 Claude Code 설정을 씁니다 (다른 설정이 있으면 거절합니다)
    Init {
        /// watch(조회 봇: 정한 명령과 웹 읽기만 지나가는 훅), work(처리 봇: 웹 도구를 막음)
        #[arg(long, value_enum)]
        role: Option<RoleArg>,
        /// 봇이 도는 폴더. 이미 있어야 합니다
        bot: PathBuf,
    },
    /// 에이전트에게 줄 지침 글을 찍습니다
    Prompt {
        /// watch(조회 봇의 글), work(처리 봇의 글)
        #[arg(long, value_enum)]
        role: Option<RoleArg>,
    },
    /// 점검을 돌리고 에이전트가 읽을 목록을 저장합니다. 종료 코드로 깨울지를 알립니다 (0 깨움, 10·11 건너뜀)
    Wake,
    /// 저장된 목록을 찍습니다 (네트워크와 ssh를 쓰지 않습니다)
    List {
        /// 에이전트가 읽는 JSON 한 줄로 찍습니다
        #[arg(long)]
        json: bool,
    },
    /// agent list --json 이 내준 알림을 알렸음으로 적습니다
    Told,
    /// 에이전트가 자기 명령으로 한 일을 받아 적습니다 (등록한 프로그램만. 다음 점검이 읽은 버전과 견줍니다)
    Did {
        kind: ItemKindArg,
        name: String,
        /// 항목이 있는 장비입니다
        #[arg(long)]
        device: String,
        /// 깔기 전의 버전 (적지 않으면 지난 점검이 읽은 버전)
        #[arg(long, value_name = "버전")]
        from: Option<String>,
        /// 깔았거나 깔려던 버전
        #[arg(long, value_name = "버전")]
        to: String,
        /// ok(깔았음), failed(깔지 못함), skipped(깔지 않기로 함)
        #[arg(long, value_enum)]
        result: DidArg,
    },
    /// 조회 봇이 정한 버전을 처리 봇에게 넘깁니다 (등록한 프로그램만. 설정과 저장된 목록으로 검사하고 깔지는 않습니다)
    Order {
        kind: ItemKindArg,
        name: String,
        /// 항목이 있는 장비입니다
        #[arg(long)]
        device: String,
        /// 깔 버전 (숫자와 점만)
        #[arg(long, value_name = "버전")]
        to: String,
        /// settled(나온 지 72시간이 지남), urgent(급함)
        #[arg(long, value_enum)]
        why: WhyArg,
    },
    /// 처리 봇이 깔 것(넘겨져 기다리는 것)만 찍습니다. 네트워크와 ssh를 쓰지 않습니다 (종료 코드 0 있음, 10 없음, 1 읽지 못함)
    Orders {
        /// 에이전트가 읽는 JSON 한 줄로 찍습니다
        #[arg(long)]
        json: bool,
    },
    /// 개인 프로젝트의 고칠 것 목록을 찍습니다 (뒤 단계의 봇이 읽습니다)
    Fixes {
        /// 뒤 단계의 봇이 읽는 JSON 한 줄로 찍습니다
        #[arg(long)]
        json: bool,
    },
    /// 회사 프로젝트의 넘길 것 목록을 찍습니다 (회사 장비 밖으로 내보내지 않습니다)
    Handoffs {
        /// 뒤 단계의 회사 쪽 넘김이 읽는 JSON 한 줄로 찍습니다
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum ScheduleCmd {
    /// 날마다 그 시각에 check --unattended를 돌리도록 launchd에 등록합니다 (이미 켜져 있으면 새 시각으로 바꿉니다)
    On {
        /// 이 장비의 지역 시각 (00:00부터 23:59까지)
        #[arg(long, value_name = "HH:MM", default_value = "06:00")]
        at: crate::schedule::At,
    },
    /// 예약한 점검을 지금 한 번 돌리라고 launchd에게 시키고 바로 끝납니다
    Run,
    /// 켜져 있는지, 시각, 예약이 띄운 마지막 실행의 때와 끝을 봅니다
    Status,
    /// 예약을 지웁니다
    Off,
}

// ValueEnum: 명령줄 값("personal" 등)을 enum으로 바꿔 줍니다.
// 설정 파일용 타입과 따로 두어, 명령줄 쪽 이름이 설정 형식에 묶이지 않게 합니다.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ScopeArg {
    Personal,
    Company,
}

impl From<ScopeArg> for Scope {
    fn from(arg: ScopeArg) -> Scope {
        match arg {
            ScopeArg::Personal => Scope::Personal,
            ScopeArg::Company => Scope::Company,
        }
    }
}

// 장비 항목의 종류입니다. (명령줄 값은 설정 파일과 같은 글)
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ItemKindArg {
    Program,
    Tool,
    ClaudePlugin,
    Marketplace,
    Skill,
}

impl From<ItemKindArg> for ItemKind {
    fn from(arg: ItemKindArg) -> ItemKind {
        match arg {
            ItemKindArg::Program => ItemKind::Program,
            ItemKindArg::Tool => ItemKind::Tool,
            ItemKindArg::ClaudePlugin => ItemKind::ClaudePlugin,
            ItemKindArg::Marketplace => ItemKind::Marketplace,
            ItemKindArg::Skill => ItemKind::Skill,
        }
    }
}

// 프로그램 항목의 업데이트 방식입니다. auto는 자동 업데이트, never는 안내만(잠금), allow는 자동 업데이트에 더해 올려도 됨입니다.
// notify는 더 받지 않는 옛 낱말입니다. auto를 가리키는 오류(NOTIFY_GONE)로 끝내려고 읽기만 하고 도움말에는 내지 않습니다.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum UpdateArg {
    Auto,
    Never,
    Allow,
    #[value(hide = true)]
    Notify,
}

// `--update notify`의 오류 글입니다. (cmd_item)
pub const NOTIFY_GONE: &str = "--update notify는 더 받지 않습니다. 봇이 올리게 하려면 --update auto, 알리기만 하려면 --update never를 쓰세요";

// 에이전트가 자기 명령으로 한 일의 끝입니다.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum DidArg {
    Ok,
    Failed,
    Skipped,
}

impl From<DidArg> for DidResult {
    fn from(arg: DidArg) -> DidResult {
        match arg {
            DidArg::Ok => DidResult::Ok,
            DidArg::Failed => DidResult::Failed,
            DidArg::Skipped => DidResult::Skipped,
        }
    }
}

// 봇의 역할입니다. watch는 조회 봇, work는 처리 봇입니다.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum RoleArg {
    Watch,
    Work,
}

impl From<RoleArg> for Role {
    fn from(arg: RoleArg) -> Role {
        match arg {
            RoleArg::Watch => Role::Watch,
            RoleArg::Work => Role::Work,
        }
    }
}

// 처리 봇에게 넘기는 까닭의 낱말입니다.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum WhyArg {
    Settled,
    Urgent,
}

impl From<WhyArg> for Why {
    fn from(arg: WhyArg) -> Why {
        match arg {
            WhyArg::Settled => Why::Settled,
            WhyArg::Urgent => Why::Urgent,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum DeviceKindArg {
    Pc,
    Server,
}

impl From<DeviceKindArg> for DeviceKind {
    fn from(arg: DeviceKindArg) -> DeviceKind {
        match arg {
            DeviceKindArg::Pc => DeviceKind::Pc,
            DeviceKindArg::Server => DeviceKind::Server,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum KindArg {
    Service,
    Internal,
}

impl From<KindArg> for ProjectKind {
    fn from(arg: KindArg) -> ProjectKind {
        match arg {
            KindArg::Service => ProjectKind::Service,
            KindArg::Internal => ProjectKind::Internal,
        }
    }
}

// 고칠 때의 종류입니다. none은 지정한 종류를 지웁니다.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum EditKindArg {
    Service,
    Internal,
    None,
}

impl From<EditKindArg> for Option<ProjectKind> {
    fn from(arg: EditKindArg) -> Option<ProjectKind> {
        match arg {
            EditKindArg::Service => Some(ProjectKind::Service),
            EditKindArg::Internal => Some(ProjectKind::Internal),
            EditKindArg::None => None,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ReportFileArg {
    Personal,
    Local,
}

impl From<ReportFileArg> for ReportFile {
    fn from(arg: ReportFileArg) -> ReportFile {
        match arg {
            ReportFileArg::Personal => ReportFile::Personal,
            ReportFileArg::Local => ReportFile::Local,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_auto_and_never_parse_on_add_and_edit() {
        let parse =
            |args: &[&str]| Cli::try_parse_from([&["system-ops", "item"][..], args].concat());
        // 더하기와 고치기에서 읽힌 (--update의 값, --yes)입니다.
        let both = |tail: &[&str]| {
            let add = parse(&[&["add", "program", "demo-cli"], tail].concat()).unwrap();
            let Commands::Item(ItemCmd::Add(ItemAddCmd::Program { update, yes, .. })) = add.command
            else {
                panic!("add")
            };
            let added = (update, yes);
            let edit = parse(&[&["edit", "program", "demo-cli"], tail].concat()).unwrap();
            let Commands::Item(ItemCmd::Edit { update, yes, .. }) = edit.command else {
                panic!("edit")
            };
            [added, (update, yes)]
        };
        for (yes, more) in [(false, &[][..]), (true, &["--yes"])] {
            for (update, got) in both(&[&["--update", "auto"], more].concat()) {
                assert!(matches!(update, Some(UpdateArg::Auto)) && got == yes);
            }
            for (update, got) in both(&[&["--update", "never"], more].concat()) {
                assert!(matches!(update, Some(UpdateArg::Never)) && got == yes);
            }
            // notify도 읽히기는 한다. 거절은 명령(cmd_item)이 NOTIFY_GONE으로 한다.
            for (update, got) in both(&[&["--update", "notify"], more].concat()) {
                assert!(matches!(update, Some(UpdateArg::Notify)) && got == yes);
            }
        }
    }

    #[test]
    fn no_wait_and_wait_parse_and_yes_needs_something_to_ask() {
        let parse =
            |args: &[&str]| Cli::try_parse_from([&["system-ops", "item"][..], args].concat());
        for tail in [
            &["--no-wait"][..],
            &["--no-wait", "--yes"],
            &["--no-wait", "--update", "allow", "--yes"],
        ] {
            for head in [
                ["add", "program", "demo-cli"],
                ["edit", "program", "demo-cli"],
            ] {
                assert!(
                    parse(&[&head[..], tail].concat()).is_ok(),
                    "{head:?} {tail:?}"
                );
            }
        }
        assert!(parse(&["edit", "program", "demo-cli", "--wait"]).is_ok());
        for args in [
            &["edit", "program", "demo-cli", "--no-wait", "--wait"][..],
            &["edit", "program", "demo-cli", "--wait", "--yes"],
            &["edit", "program", "demo-cli", "--yes"],
            &["add", "program", "demo-cli", "--yes"],
            &["add", "program", "demo-cli", "--wait"],
            &["add", "skill", "demo-skill", "--no-wait"],
        ] {
            assert_eq!(parse(args).unwrap_err().exit_code(), 2, "{args:?}");
        }
    }

    // --to는 항목을 하나 적은 꼴에서만 받는다. --allowed와 함께거나 항목이 없으면 인자 오류(종료 코드 2)다.
    #[test]
    fn to_needs_one_item_and_refuses_allowed() {
        let parse =
            |args: &[&str]| Cli::try_parse_from([&["system-ops", "update"][..], args].concat());
        for args in [
            &["--allowed", "--to", "1.2.3"][..],
            &["--to", "1.2.3"],
            &["program", "--to", "1.2.3"],
            &["program", "demo-cli", "--allowed", "--to", "1.2.3"],
            &["program", "demo-cli", "--to"],
        ] {
            assert_eq!(parse(args).unwrap_err().exit_code(), 2, "{args:?}");
        }
        let Commands::Update {
            name,
            allowed,
            dry_run,
            to,
            ..
        } = parse(&["program", "demo-cli", "--to", "1.2.3", "--dry-run"])
            .unwrap()
            .command
        else {
            panic!("update")
        };
        assert_eq!(
            (name.as_deref(), allowed, dry_run, to.as_deref()),
            (Some("demo-cli"), false, true, Some("1.2.3"))
        );
        let Commands::Update { to, .. } = parse(&["program", "demo-cli"]).unwrap().command else {
            panic!("update")
        };
        assert_eq!(to, None);
    }

    // 훅이 부르는 agent guard는 읽히지만 도움말에 없다. agent init은 도움말에 있고, 역할이 없는 것은 코드가 본다.
    #[test]
    fn agent_guard_is_hidden_and_init_takes_a_role() {
        let parse =
            |args: &[&str]| Cli::try_parse_from([&["system-ops", "agent"][..], args].concat());
        assert!(matches!(
            parse(&["guard"]).unwrap().command,
            Commands::Agent(AgentCmd::Guard)
        ));
        // 도움말 옵션도 받지 않는다: 훅에 무엇을 붙여 두었든 0으로 끝나지 않는다
        for args in [&["guard", "--help"][..], &["guard", "-h"]] {
            assert_eq!(parse(args).unwrap_err().exit_code(), 2, "{args:?}");
        }
        let folder = "/opt/demo-home/bot";
        for (args, want) in [
            (&["init", "--role", "watch", folder][..], Some(Role::Watch)),
            (&["init", folder, "--role", "work"], Some(Role::Work)),
            (&["init", folder], None),
        ] {
            let Commands::Agent(AgentCmd::Init { role, bot }) = parse(args).unwrap().command else {
                panic!("agent init")
            };
            assert_eq!(
                (role.map(Role::from), bot.to_str()),
                (want, Some(folder)),
                "{args:?}"
            );
        }
        for args in [
            &["init"][..],
            &["init", "--role", "watch"],
            &["init", "--role", "other", folder],
            &["init", "--role", folder],
        ] {
            assert_eq!(parse(args).unwrap_err().exit_code(), 2, "{args:?}");
        }
        let help = parse(&["--help"]).unwrap_err().to_string();
        let first: Vec<&str> = help
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        assert!(first.contains(&"prompt"), "{help}");
        assert!(
            !first.contains(&"guard") && first.contains(&"init"),
            "{help}"
        );
    }

    // agent did는 장비와 버전과 결과의 낱말을 꼭 받고, 까닭 같은 다른 글을 받는 자리가 없다.
    #[test]
    fn agent_did_needs_a_device_a_version_and_one_of_three_words() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from([&["system-ops", "agent", "did"][..], args].concat())
        };
        let item = ["program", "demo-cli"];
        let device = ["--device", "demo-mini"];
        let to = ["--to", "1.2.4"];
        let ok = ["--result", "ok"];
        let from = ["--from", "1.2.3"];
        for args in [
            [&item[..], &to, &ok].concat(),
            [&item[..], &device, &ok].concat(),
            [&item[..], &device, &to].concat(),
            [&device[..], &to, &ok].concat(),
            [&["program"][..], &device, &to, &ok].concat(),
            [&item[..], &device, &to, &["--result", "unknown"]].concat(),
            [&item[..], &device, &to, &["--result", "done"]].concat(),
            [&item[..], &device, &to, &ok, &["--reason", "demo"]].concat(),
            [&item[..], &device, &to, &ok, &["demo"]].concat(),
        ] {
            assert_eq!(parse(&args).unwrap_err().exit_code(), 2, "{args:?}");
        }
        for (word, want) in [
            ("ok", DidResult::Ok),
            ("failed", DidResult::Failed),
            ("skipped", DidResult::Skipped),
        ] {
            for given in [None, Some("1.2.3")] {
                let mut args = [&item[..], &device, &to, &["--result", word]].concat();
                if given.is_some() {
                    args.extend(from);
                }
                let Commands::Agent(AgentCmd::Did {
                    kind,
                    name,
                    device,
                    from,
                    to,
                    result,
                }) = parse(&args).unwrap().command
                else {
                    panic!("did")
                };
                assert_eq!(
                    (
                        ItemKind::from(kind),
                        name.as_str(),
                        device.as_str(),
                        from.as_deref(),
                        to.as_str(),
                        DidResult::from(result)
                    ),
                    (
                        ItemKind::Program,
                        "demo-cli",
                        "demo-mini",
                        given,
                        "1.2.4",
                        want
                    )
                );
            }
        }
    }

    // agent order는 장비와 버전과 까닭의 낱말을 꼭 받고, 자유로운 글을 받는 자리가 없다.
    #[test]
    fn agent_order_needs_a_device_a_version_and_one_of_two_words() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from([&["system-ops", "agent", "order"][..], args].concat())
        };
        let item = ["program", "demo-cli"];
        let device = ["--device", "demo-mini"];
        let to = ["--to", "1.2.4"];
        let why = ["--why", "urgent"];
        for args in [
            [&item[..], &to, &why].concat(),
            [&item[..], &device, &why].concat(),
            [&item[..], &device, &to].concat(),
            [&device[..], &to, &why].concat(),
            [&["program"][..], &device, &to, &why].concat(),
            [&item[..], &device, &to, &["--why", "now"]].concat(),
            [&item[..], &device, &to, &["--why", "unknown"]].concat(),
            [&item[..], &device, &to, &why, &["--reason", "demo"]].concat(),
            [&item[..], &device, &to, &why, &["demo"]].concat(),
        ] {
            assert_eq!(parse(&args).unwrap_err().exit_code(), 2, "{args:?}");
        }
        for (word, want) in [("settled", Why::Settled), ("urgent", Why::Urgent)] {
            let args = [&item[..], &device, &to, &["--why", word]].concat();
            let Commands::Agent(AgentCmd::Order {
                kind,
                name,
                device,
                to,
                why,
            }) = parse(&args).unwrap().command
            else {
                panic!("order")
            };
            assert_eq!(
                (
                    ItemKind::from(kind),
                    name.as_str(),
                    device.as_str(),
                    to.as_str(),
                    Why::from(why)
                ),
                (ItemKind::Program, "demo-cli", "demo-mini", "1.2.4", want)
            );
        }
    }

    // project add·edit의 --key와 edit의 --no-key가 읽히고, edit에 둘을 함께 주면 clap이 거절한다(종료 코드 2).
    #[test]
    fn the_key_flags_parse_and_conflict() {
        let parse =
            |args: &[&str]| Cli::try_parse_from([&["system-ops", "project"][..], args].concat());
        let Commands::Project(ProjectCmd::Add { key, .. }) = parse(&[
            "add",
            "--remote",
            "git@example.com:demo/demo-blog.git",
            "--name",
            "demo-blog",
            "--scope",
            "personal",
            "--key",
            "~/.ssh/demo-blog-read",
        ])
        .unwrap()
        .command
        else {
            panic!("add")
        };
        assert_eq!(key.as_deref(), Some("~/.ssh/demo-blog-read"));
        let Commands::Project(ProjectCmd::Edit { key, no_key, .. }) =
            parse(&["edit", "demo-blog", "--no-key"]).unwrap().command
        else {
            panic!("edit")
        };
        assert_eq!((key, no_key), (None, true));
        let err = parse(&[
            "edit",
            "demo-blog",
            "--key",
            "~/.ssh/demo-blog-read",
            "--no-key",
        ])
        .unwrap_err();
        assert_eq!(
            (err.kind(), err.exit_code()),
            (clap::error::ErrorKind::ArgumentConflict, 2)
        );
    }
}
