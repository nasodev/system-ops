// TOML 설정 파일(~/.config/system-ops/config.toml)을 읽고 쓰고 검사합니다.
// 옛 모양(그룹, 종류 지정, 플러그인, 프로그램 목록)은 읽을 때 새 모양으로 옮깁니다. (legacy.rs) 저장은 새 모양으로 하고,
// 옮기면 안 돼 그대로 둔 옛 플러그인([[plugins]])만 적힌 그대로 다시 씁니다.
// 모양 번호(config_version)를 보는 문은 version.rs가 맡습니다.

mod item;
mod legacy;
mod version;

use std::path::Path;

use anyhow::Context;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::collect::base::base_problem;
use crate::devices::{
    MISMATCH_TEXT, MarkState, deployed_problem, device_name_problem, linkable_projects, mark_state,
    read_marker, ssh_alias_problem,
};
use crate::model::{DeviceKind, ProjectKind, Scope};
use crate::net::cache::write_private;
use crate::opinion::lands_on_company_server;
use crate::paths;
use crate::registry::{Block, name_problem, scope_block};
use crate::save_lock::SaveLock;

pub use item::*;
pub use version::{ConfigStop, last_saved_path};

// 개인 계정 목록입니다. 원격 주소의 주인이 여기 있는 저장소만 개인으로 등록할 수 있습니다.
// (옛 설정의 personal_emails, company_email_patterns 칸은 읽을 때 무시하고 저장하면 사라집니다)
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IdentityConfig {
    pub personal_github_logins: Vec<String>,
}

// 등록한 프로젝트 하나입니다. (TOML의 [[projects]])
// 원격 주소나 폴더 가운데 하나는 있어야 합니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectConfig {
    pub name: String,
    pub scope: Scope,
    // git 원격 주소입니다. 폴더가 있으면 폴더에서 읽은 값(사용자 정보를 가린 주소)입니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    // 한 저장소 안의 하위 폴더입니다. 저장소 전체가 프로젝트면 없습니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdir: Option<String>,
    // 점검할 때 읽을 기준 가지입니다. 원격 이름을 붙이지 않은 가지 이름입니다(`main`, `release/2026`).
    // 없으면 원격의 기본 가지를 읽고, 그것도 모르면 폴더 그대로 읽습니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    // 내 컴퓨터의 폴더입니다. 절대 경로 또는 `~/…`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    // 프로젝트 종류를 직접 지정할 때만 씁니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ProjectKind>,
    // 떠 있는 곳입니다. "container"이거나 등록한 서버 장비의 이름입니다. 없으면 모릅니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployed: Option<String>,
    // 개인 프로젝트에서 봇이 고치는 데까지입니다. 9단계가 받는 값은 `pr` 하나이고 값은 validate가 거릅니다.
    // 없으면 [defaults]의 값입니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_fix: Option<String>,
    // 회사 프로젝트를 넘길 곳의 이름입니다. [[handoffs]]에 등록한 이름이어야 합니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<String>,
    // ssh 주소의 깨끗한 복사본을 받아 올 열쇠 파일입니다. 폴더 없이 원격 주소로 등록한 개인 프로젝트만 적고 적힌 글 그대로 둡니다
    // (`~/`는 받아 올 때 풉니다). 파일이 있는지는 받아 올 때 봅니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

// TOML의 [defaults]입니다. 비면 파일에 쓰지 않습니다.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DefaultsConfig {
    // 프로젝트에 auto_fix를 적지 않은 개인 프로젝트가 쓰는 값입니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_fix: Option<String>,
}

impl DefaultsConfig {
    fn is_empty(&self) -> bool {
        self.auto_fix.is_none()
    }
}

// TOML의 [[handoffs]] 하나입니다. 칸은 이름뿐이고 넣는 방법과 다른 칸은 11단계에서 정합니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HandoffConfig {
    pub name: String,
}

// 등록한 장비 하나입니다. (TOML의 [[devices]]) 옛 [device](단수, 프로그램 목록)는 읽을 때 장비 항목으로 옮깁니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceEntry {
    pub name: String,
    pub kind: DeviceKind,
    pub scope: Scope,
    // ssh 별칭입니다. 터미널에서 `ssh` 뒤에 적어 그 장비에 들어가는 낱말 하나입니다. 없으면 파일에 쓰지 않습니다.
    // 적힌 그대로 두고 다듬지 않습니다. `ssh` 명령에 그대로 들어갈 글이라, 설정 검사가 다듬지 않은 채 별칭 규칙
    // (devices::ssh_alias_problem)에 대어 봅니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<String>,
}

impl DeviceEntry {
    // 회사 서버인지입니다. (company_server)
    pub fn is_company_server(&self) -> bool {
        company_server(self.kind, self.scope)
    }
}

// 종류 서버·구분 회사인 장비, 곧 회사 서버입니다. 올려도 됨을 켜는 걸음과 올리기의 거절이 같은 선을 보도록 여기 한 곳에만 적습니다.
// 두 칸의 사본만 지닌 쪽(opinion::Named)도 이것을 부릅니다.
pub fn company_server(kind: DeviceKind, scope: Scope) -> bool {
    kind == DeviceKind::Server && scope == Scope::Company
}

// 보고서 하나에 남아도 되는 장비 하나입니다. (Config::device_keep_list가 만들고, 합치기와 지우기가 씁니다)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptDevice {
    pub name: String,          // 장비 이름입니다.
    pub programs: Vec<String>, // 그 장비의 프로그램 항목 이름입니다. 설정 순서입니다.
    // 떠 있는 것을 읽는 장비면 Some이고, 그 장비에서 이을 프로젝트(linkable_projects)의 이름입니다(설정 순서).
    // None이면 그 장비 구역의 deploy 칸과 deploy.* 결과를 모두 지웁니다.
    pub deployed: Option<Vec<String>>,
    // 그 장비의 올리기 기록을 읽는지입니다. 거짓이면(회사 서버와 그 ssh 별칭의 장비. 결정 25) 그 장비 구역의 update_log를 지웁니다.
    pub uplog: bool,
}

// 프로젝트 후보를 찾는 설정입니다. (TOML의 [suggest])
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SuggestConfig {
    // 후보를 찾아볼 폴더들입니다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roots: Vec<String>,
    // 후보에서 숨긴 폴더들입니다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<String>,
}

impl SuggestConfig {
    fn is_empty(&self) -> bool {
        self.roots.is_empty() && self.hidden.is_empty()
    }
}

// 설정 파일의 모양 번호입니다. 저장할 때 파일의 첫 줄(config_version)로 적습니다.
// 파일의 모양이 바뀌어, 그 전의 system-ops가 읽고 저장하면 모르는 칸이 사라지게 될 때 올립니다.
// 다만 장비 항목의 업데이트 방식 키(update)는 "allow"가 사라져도 올려도 됨이 꺼질 뿐이라 번호를 올리지 않습니다.
// 그 키의 값 "never"(잠금)는 이 값을 모르는 실행 파일이 설정 검사에서 거절하므로 조용히 사라지지 않습니다.
// "auto"도 "never"처럼 옛 실행 파일이 읽지 못합니다. 말없이 다르게 읽히지 않게 일부러 그렇게 둡니다.
// 장비 항목의 no_wait(기다리지 않음)도 사라지면 72시간을 기다리는 쪽으로 돌아가 안전하므로 번호를 올리지 않습니다.
// 프로젝트의 auto_fix와 handoff, [defaults], [[handoffs]]도 사라지면 auto_fix는 pr로, handoff는 넘기지 않음으로 돌아가 안전하므로 번호를 올리지 않습니다. pr 말고 다른 값을 처음 더하는 단계에서 올립니다.
// 프로젝트의 key도 사라지면 다음 받아 오기가 no-key로 끝나 받아 오지 않는 쪽이라 안전하므로 번호를 올리지 않습니다.
pub const CONFIG_VERSION: u32 = 1;

// 프로젝트에도 [defaults]에도 auto_fix를 적지 않았을 때의 값입니다.
pub const AUTO_FIX_DEFAULT: &str = "pr";

// OpenSSH의 기본 열쇠 파일 이름입니다. 장비의 다른 계정 열쇠일 수 있어 key로 적지 못합니다.
pub const DEFAULT_KEY_NAMES: [&str; 7] = [
    "id_rsa",
    "id_ecdsa",
    "id_ecdsa_sk",
    "id_ed25519",
    "id_ed25519_sk",
    "id_xmss",
    "id_dsa",
];

// auto_fix의 값 가운데 검사를 지나는 것입니다. 개인 목록(agent fixes)의 낱말도 이 값 그대로라, 검사와 목록이 이 하나를 함께 읽습니다.
pub const AUTO_FIX_VALUES: [&str; 1] = ["pr"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    // 이 파일의 모양 번호입니다. 첫 칸이라 저장한 파일의 첫 줄이 됩니다. 번호 줄이 없는 파일은 CONFIG_VERSION으로 읽습니다.
    #[serde(default = "default_config_version")]
    pub config_version: u32,
    pub identity: IdentityConfig,
    // 프로젝트에 적지 않은 값의 기본값입니다. (TOML의 [defaults]) 비어 있으면 파일에 쓰지 않습니다.
    #[serde(skip_serializing_if = "DefaultsConfig::is_empty")]
    pub defaults: DefaultsConfig,
    // 등록한 장비입니다. 비어 있으면 파일에 쓰지 않습니다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub devices: Vec<DeviceEntry>,
    // 등록한 프로젝트입니다. 비어 있으면 파일에 쓰지 않습니다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<ProjectConfig>,
    // 회사 프로젝트를 넘길 곳입니다. (TOML의 [[handoffs]]) 비어 있으면 파일에 쓰지 않습니다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub handoffs: Vec<HandoffConfig>,
    // 등록한 장비 항목입니다. (TOML의 [[items]]) 비어 있으면 파일에 쓰지 않습니다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<ItemConfig>,
    // 추천을 찾는 폴더와 숨긴 후보입니다. 비어 있으면 파일에 쓰지 않습니다.
    #[serde(skip_serializing_if = "SuggestConfig::is_empty")]
    pub suggest: SuggestConfig,
    // 장비 항목 후보를 찾는 폴더와 숨긴 후보입니다. 비어 있으면 파일에 쓰지 않습니다.
    #[serde(skip_serializing_if = "ItemSuggestConfig::is_empty")]
    pub item_suggest: ItemSuggestConfig,
    // 기본값 그대로면 파일에 쓰지 않습니다. (기본 주소를 코드에서 바꿀 때 저장된 옛 값에 묶이지 않게 합니다)
    #[serde(skip_serializing_if = "Sources::is_default")]
    pub sources: Sources,
    // 비어 있으면 파일에 쓰지 않습니다.
    #[serde(skip_serializing_if = "SecurityConfig::is_empty")]
    pub security: SecurityConfig,
    // Claude Code 플러그인 점검 설정입니다. 기본값 그대로면 파일에 쓰지 않습니다.
    #[serde(skip_serializing_if = "ClaudeConfig::is_default")]
    pub claude: ClaudeConfig,
    // 날짜까지 알림을 끄는 수용 목록입니다. (TOML의 [[accepted]]) 비어 있으면 파일에 쓰지 않습니다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub accepted: Vec<AcceptedItem>,
    // 옮기지 않고 설정 파일에 그대로 두는 옛 플러그인([[plugins]])입니다. 읽을 때 채우고, 저장할 때 적힌 그대로 다시 씁니다.
    // 장비 항목이 아닙니다. 점검하지 않고, 목록에 없고, 설정 검사도 보지 않습니다. (legacy.rs)
    #[serde(skip)]
    pub kept_plugins: Vec<legacy::KeptPlugin>,
    // 옛 모양을 옮기며 알릴 글입니다. 읽을 때만 채우고 파일에는 쓰지 않습니다.
    #[serde(skip)]
    pub notices: Vec<String>,
    // 이 장비입니다. 표시 파일(this-device)에서 읽은, 등록돼 있는 장비의 이름입니다. 읽을 때만 채우고 파일에는 쓰지 않습니다.
    #[serde(skip)]
    pub this_device: Option<String>,
}

// derive 대신 손으로 적습니다. 모양 번호만은 0이 아니라 CONFIG_VERSION이어야 하기 때문입니다.
// 그래야 파일이 없을 때의 빈 설정도 저장하면 첫 줄이 모양 번호입니다. 나머지 칸은 그 타입의 기본값입니다.
impl Default for Config {
    fn default() -> Config {
        Config {
            config_version: CONFIG_VERSION,
            identity: IdentityConfig::default(),
            defaults: DefaultsConfig::default(),
            devices: Vec::new(),
            projects: Vec::new(),
            handoffs: Vec::new(),
            items: Vec::new(),
            suggest: SuggestConfig::default(),
            item_suggest: ItemSuggestConfig::default(),
            sources: Sources::default(),
            security: SecurityConfig::default(),
            claude: ClaudeConfig::default(),
            accepted: Vec::new(),
            kept_plugins: Vec::new(),
            notices: Vec::new(),
            this_device: None,
        }
    }
}

// 모양 번호 줄(config_version)이 없는 파일도 이 번호(CONFIG_VERSION)로 읽습니다.
fn default_config_version() -> u32 {
    CONFIG_VERSION
}

fn default_true() -> bool {
    true
}

// Claude Code 플러그인 점검 설정입니다. (TOML의 [claude])
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClaudeConfig {
    // false면 Claude 플러그인을 점검하지 않습니다.
    #[serde(default = "default_true")]
    pub enabled: bool,
    // Claude 설정 폴더입니다. 없으면 환경변수 CLAUDE_CONFIG_DIR, 그것도 없으면 ~/.claude 입니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    // 회사 마켓플레이스 이름입니다. 여기 있는 마켓플레이스와 거기서 받은 플러그인은 언제나 회사입니다.
    // 개인으로 등록할 수 없고, 설정에 개인으로 적혀 있어도 회사로 봅니다. (Config::company_locked)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub company_marketplaces: Vec<String>,
    // 개인 마켓플레이스 이름입니다. 등록할 때(추천 포함) 구분을 고르지 않으면 쓸 기본값만 정합니다.
    // 회사 목록에 없고 여기 있으면 개인, 어느 목록에도 없으면 회사가 기본값입니다. (plugins::claude::scope_for)
    // 기본값일 뿐이라, 회사 목록에 없는 마켓플레이스의 것은 개인으로 골라 등록할 수 있습니다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub personal_marketplaces: Vec<String>,
}

impl Default for ClaudeConfig {
    fn default() -> ClaudeConfig {
        ClaudeConfig {
            enabled: true,
            config_dir: None,
            company_marketplaces: Vec::new(),
            personal_marketplaces: Vec::new(),
        }
    }
}

impl ClaudeConfig {
    fn is_default(&self) -> bool {
        *self == ClaudeConfig::default()
    }
}

// 보안 점검 설정입니다.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SecurityConfig {
    // 이름이 이 글자로 시작하면 비공개 패키지로 봅니다. (예: "@corp/") 대소문자는 가리지 않습니다.
    #[serde(default)]
    pub private_name_patterns: Vec<String>,
}

impl SecurityConfig {
    fn is_empty(&self) -> bool {
        self.private_name_patterns.is_empty()
    }
}

// 공개 정보를 조회하는 주소입니다. 끝에 `/`는 붙이지 않습니다.
// 필드마다 기본값 함수가 있어서, 일부만 적어도 나머지는 기본 주소를 씁니다.
// (#[serde(default = "함수 이름")]: 설정에 없으면 그 함수의 반환값을 씁니다)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sources {
    #[serde(default = "default_osv")]
    pub osv: String,
    #[serde(default = "default_endoflife")]
    pub endoflife: String,
    #[serde(default = "default_kev")]
    pub kev: String,
    #[serde(default = "default_epss")]
    pub epss: String,
    #[serde(default = "default_npm")]
    pub npm: String,
    #[serde(default = "default_pypi")]
    pub pypi: String,
    #[serde(default = "default_packagist")]
    pub packagist: String,
    #[serde(default = "default_github_api")]
    pub github_api: String,
}

fn default_osv() -> String {
    "https://api.osv.dev".to_string()
}

fn default_endoflife() -> String {
    "https://endoflife.date".to_string()
}

fn default_kev() -> String {
    "https://www.cisa.gov/sites/default/files/feeds/known_exploited_vulnerabilities.json"
        .to_string()
}

fn default_epss() -> String {
    "https://api.first.org/data/v1/epss".to_string()
}

fn default_npm() -> String {
    "https://registry.npmjs.org".to_string()
}

fn default_pypi() -> String {
    "https://pypi.org".to_string()
}

fn default_packagist() -> String {
    "https://repo.packagist.org".to_string()
}

fn default_github_api() -> String {
    "https://api.github.com".to_string()
}

impl Default for Sources {
    fn default() -> Sources {
        Sources {
            osv: default_osv(),
            endoflife: default_endoflife(),
            kev: default_kev(),
            epss: default_epss(),
            npm: default_npm(),
            pypi: default_pypi(),
            packagist: default_packagist(),
            github_api: default_github_api(),
        }
    }
}

impl Sources {
    fn is_default(&self) -> bool {
        *self == Sources::default()
    }

    // 취약점 조회의 두 주소(osv, kev)가 기본값인지입니다. 끝의 `/`만 떼고 글자 그대로 견줍니다.
    // 다른 주소는 보지 않습니다.
    pub fn vuln_sources_are_default(&self) -> bool {
        let normalized = self.normalized();
        normalized.osv == default_osv() && normalized.kev == default_kev()
    }

    // npm 레지스트리의 주소가 기본값인지입니다. 끝의 `/`만 떼고 글자 그대로 견줍니다.
    // 다른 주소는 보지 않습니다.
    pub fn npm_source_is_default(&self) -> bool {
        self.normalized().npm == default_npm()
    }

    // 주소 끝의 `/`를 모두 뗀 복사본을 돌려줍니다. 조회 코드가 `{주소}/경로`로 이어 붙이기 때문입니다.
    pub fn normalized(&self) -> Sources {
        // 클로저: 주소 하나를 받아 끝의 `/`를 뗀 새 문자열을 만듭니다.
        let trim = |url: &String| url.trim_end_matches('/').to_string();
        Sources {
            osv: trim(&self.osv),
            endoflife: trim(&self.endoflife),
            kev: trim(&self.kev),
            epss: trim(&self.epss),
            npm: trim(&self.npm),
            pypi: trim(&self.pypi),
            packagist: trim(&self.packagist),
            github_api: trim(&self.github_api),
        }
    }
}

// 수용 목록 한 항목입니다. until 날짜까지(그 날 포함) 그 결과를 세 목록(agent list, agent fixes, agent handoffs)에 싣지 않습니다.
// 화면과 report에는 그대로 보입니다. until 이 없으면 기간 제한이 없습니다. 맞추는 곳은 src/accept.rs입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AcceptedItem {
    pub id: String,
    #[serde(default)]
    pub reason: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "toml_or_string_date"
    )]
    pub until: Option<NaiveDate>,
}

// until 은 TOML 날짜(2026-12-31)와 따옴표 문자열("2026-12-31") 둘 다 읽고, 저장할 때는 TOML 날짜로 씁니다.
// `with = "모듈"`: 이 모듈의 serialize·deserialize 함수로 필드를 바꿉니다.
mod toml_or_string_date {
    use std::fmt;
    use std::str::FromStr;

    use chrono::NaiveDate;
    use serde::de::{self, MapAccess, Visitor};
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(
        value: &Option<NaiveDate>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            // skip_serializing_if 가 None 을 걸러 주지만, 다른 곳에서 불려도 안전하게 둡니다.
            None => serializer.serialize_none(),
            Some(date) => {
                let datetime =
                    toml::value::Datetime::from_str(&date.format("%Y-%m-%d").to_string())
                        .map_err(serde::ser::Error::custom)?;
                serde::Serialize::serialize(&datetime, serializer)
            }
        }
    }

    // TOML 날짜는 serde 에 특별한 map 으로 전달되고, 따옴표 문자열은 str 로 전달됩니다.
    struct DateVisitor;

    impl<'de> Visitor<'de> for DateVisitor {
        type Value = NaiveDate;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "YYYY-MM-DD 모양의 날짜")
        }

        fn visit_str<E: de::Error>(self, text: &str) -> Result<NaiveDate, E> {
            NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
                .map_err(|_| E::custom(format!("날짜가 올바르지 않습니다: {text}")))
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<NaiveDate, A::Error> {
            let datetime = <toml::value::Datetime as serde::Deserialize>::deserialize(
                de::value::MapAccessDeserializer::new(map),
            )?;
            self.visit_str(&datetime.to_string())
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<NaiveDate>, D::Error> {
        deserializer.deserialize_any(DateVisitor).map(Some)
    }
}

pub fn scope_ko(scope: &Scope) -> &'static str {
    match scope {
        Scope::Personal => "개인",
        Scope::Company => "회사",
    }
}

// 장비 종류를 화면과 안내 글에 쓰는 말로 바꿉니다.
pub fn kind_ko(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Pc => "개발 PC",
        DeviceKind::Server => "서버",
    }
}

// thiserror: #[error("...")] 문구로 Display를 자동으로 만들어 줍니다.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("장비 이름이 중복됩니다: {0}")]
    DuplicateDevice(String),
    #[error("장비 이름 \"{name}\": {problem}")]
    BadDeviceName { name: String, problem: &'static str },
    #[error("장비 {device}의 ssh 별칭이 올바르지 않습니다: {problem}")]
    BadSshAlias {
        device: String,
        problem: &'static str,
    },
    #[error("프로젝트 \"{project}\"의 떠 있는 곳: {problem}")]
    BadDeployed { project: String, problem: String },
    #[error("프로젝트 \"{project}\"의 기준 가지: {problem}")]
    BadBase {
        project: String,
        problem: &'static str,
    },
    #[error("프로젝트 이름이 중복됩니다: {0}")]
    DuplicateProject(String),
    #[error("프로젝트 이름 \"{name}\": {problem}")]
    BadProjectName { name: String, problem: &'static str },
    #[error("{0}: 프로젝트 폴더는 절대 경로(/…) 또는 ~/… 여야 합니다")]
    RelativeProjectPath(String),
    #[error("등록하지 않은 장비의 항목입니다: {kind} {name} (device = {device})")]
    UnknownItemDevice {
        kind: &'static str,
        name: String,
        device: String,
    },
    #[error("장비 항목이 중복됩니다: {kind} {name}")]
    DuplicateItem { kind: &'static str, name: String },
    #[error("장비 항목이 중복됩니다: {device} {kind} {name}")]
    DuplicateDeviceItem {
        device: String,
        kind: &'static str,
        name: String,
    },
    #[error("{0}: 도구에는 path 가 필요합니다")]
    ItemMissingPath(String),
    #[error("{0}: 도구 폴더는 절대 경로(/…) 또는 ~/… 여야 합니다")]
    RelativeItemPath(String),
    #[error("프로그램 \"{name}\"의 source: {problem}")]
    BadItemSource { name: String, problem: &'static str },
    #[error("프로그램 \"{name}\"의 update: auto, allow, notify, never만 쓸 수 있습니다")]
    BadItemUpdate { name: String },
    #[error("수용 목록의 id 가 비어 있습니다")]
    EmptyAcceptedId,
    #[error("{0}: 수용 목록 id 가 겹칩니다")]
    DuplicateAcceptedId(String),
    #[error("이 값은 아직 쓸 수 없습니다: auto_fix = \"{0}\" (머지와 반영은 뒤 단계에서 만듭니다)")]
    AutoFixNotYet(String),
    #[error("모르는 값입니다: auto_fix = \"{0}\" (쓸 수 있는 값: pr)")]
    AutoFixUnknown(String),
    #[error("회사 프로젝트에는 auto_fix를 적지 않습니다: {0} (넘길 곳 handoff를 적습니다)")]
    AutoFixOnCompany(String),
    #[error("개인 프로젝트에는 넘길 곳을 적지 않습니다: {0}")]
    HandoffOnPersonal(String),
    #[error("넘길 곳이 등록돼 있지 않습니다: {0} (system-ops handoff add {0})")]
    HandoffNotRegistered(String),
    #[error("넘길 곳 이름이 중복됩니다: {0}")]
    DuplicateHandoff(String),
    #[error("넘길 곳 이름 \"{name}\": {problem}")]
    BadHandoffName { name: String, problem: &'static str },
    #[error("열쇠 파일은 폴더 없이 등록한 개인 프로젝트에만 적습니다: {0}")]
    KeyNotForProject(String),
    #[error("https 주소에는 열쇠 파일을 적지 않습니다: {0}")]
    KeyOnHttps(String),
    #[error(
        "열쇠 파일의 경로가 맞지 않습니다: {0} (/ 나 ~/ 로 시작하고 영문자, 숫자, . _ - / 만 쓴 경로를 적습니다)"
    )]
    BadKeyPath(String),
    #[error(
        "기본 이름의 열쇠 파일은 적을 수 없습니다: {0} (이 프로젝트만 읽는 열쇠를 따로 만듭니다)"
    )]
    DefaultKeyName(String),
}

// auto_fix의 값 하나를 봅니다. [defaults]와 프로젝트가 함께 씁니다.
// 적힌 글 그대로 견줍니다: AUTO_FIX_VALUES에 있는 값("pr")만 지나고, "merge"·"deploy"는 아직 쓸 수 없는 값,
// 그 밖(빈 글, 대소문자만 다른 것, 앞뒤 공백이 붙은 것)은 모르는 값입니다.
fn auto_fix_value(value: &str) -> Result<(), ConfigError> {
    match value {
        _ if AUTO_FIX_VALUES.contains(&value) => Ok(()),
        "merge" | "deploy" => Err(ConfigError::AutoFixNotYet(value.to_string())),
        _ => Err(ConfigError::AutoFixUnknown(value.to_string())),
    }
}

// 열쇠 파일의 마지막 이름(마지막 `/` 뒤의 글)이 OpenSSH의 기본 이름(DEFAULT_KEY_NAMES)인지 봅니다.
// 대소문자를 가리지 않는 파일 시스템에서는 `ID_RSA`도 같은 파일이라 ASCII 대소문자를 가리지 않고 견줍니다.
fn default_key_name(key: &str) -> bool {
    let last = key.rsplit('/').next().unwrap_or(key);
    DEFAULT_KEY_NAMES
        .iter()
        .any(|name| name.eq_ignore_ascii_case(last))
}

// 열쇠 파일의 경로 글이 글자 규칙에 맞는지 봅니다. `/`나 `~/`로 시작하고, 그 뒤가 영문자·숫자·`.`·`_`·`-`·`/`뿐이고,
// 300자를 넘지 않아야 합니다. 이 글은 ssh 명령의 글에 따옴표 없이 들어가므로 공백·따옴표·`%`·제어 문자를 받지 않습니다.
pub fn key_path_ok(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix('/')) else {
        return false;
    };
    text.chars().count() <= 300
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
}

// `owner/name` 모양인지 봅니다. 두 조각 모두 비어 있지 않고 영문·숫자와 `-`, `_`, `.`만 씁니다.
pub fn is_github_repo(text: &str) -> bool {
    let mut parts = text.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let ok = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    ok(owner) && ok(name)
}

// 읽기만 한 설정입니다. 이 장비를 아직 정하지 않았고, 옛 모양도 아직 옮기지 않았습니다. (Config::load_unsettled)
// 마치는 일(settle)은 이 장비를 정한 뒤 옛 모양을 옮기고, 그다음 장비를 적지 않은 항목(옮겨 온 것 포함)을 이 장비의 것으로 정합니다.
// 이 장비를 바꾸는 장비 명령은 장비 목록(cfg)을 고친 뒤, 명령이 끝났을 때의 표시로 마칩니다(settle).
// 그래야 옛 플러그인을 옮길지(회사 실행 파일 플러그인)와 항목을 어느 장비의 것으로 정할지를 명령이 남기는 이 장비로 정합니다.
pub struct Unsettled {
    pub cfg: Config,
    // 표시 파일에서 읽은 것입니다. (설정 파일이 없으면 읽지 않고 Ok(None)입니다)
    marker: anyhow::Result<Option<String>>,
    // 읽은 표시가 이 기계에 묶였는지의 상태입니다. 설정 파일이 없거나 표시 파일을 읽지 못했으면 없음입니다.
    mark: MarkState,
    old: legacy::OldEntries,
    // 다음 저장이 넘어오기 전 사본(config.toml.before-version-1)을 남기는지입니다. 항목을 이 장비의 것으로 정했다는 안내의
    // 꼴(사본을 말하는 긴 안내, 말하지 않는 짧은 안내)을 정합니다. 저장할 것이 아니라 읽을 때 안 것이라 Config에 두지 않습니다.
    copy_on_next_save: bool,
}

impl Unsettled {
    // load_unsettled가 정한 표시의 상태입니다. 표시 파일을 읽지 못했으면 없음(Absent)입니다.
    pub fn mark(&self) -> MarkState {
        self.mark
    }

    // 이 장비를 정하고, 옛 모양을 옮기고, 장비를 적지 않은 항목(옮겨 온 것 포함)을 이 장비의 것으로 정해 설정을 마칩니다.
    // mark는 명령이 끝났을 때 표시 파일에 적혀 있을 이름입니다. None이면 읽은 표시 그대로입니다.
    // 옛 항목은 이 장비를 정한 뒤에 옮깁니다. 회사 실행 파일 플러그인은 이 장비가 회사 장비일 때만 옮기기 때문입니다.
    // 항목은 옮긴 뒤에 이 장비의 것으로 정합니다. 그래야 옮겨 온 항목도 정합니다. 그래서 정했다는 안내는 옮긴 안내 뒤에
    // 옵니다. 안내의 차례가 이 한 곳에서 보이도록, 채우기(version::fill_this_device)는 글만 돌려주고 안내에 넣는 일은
    // 여기서 합니다.
    // 그다음 수용 목록의 옛 플러그인 결과 이름에 이 장비 이름을 넣습니다.
    // 읽은 표시(None)는 그 상태도 함께 봅니다. 명령이 남길 이름(Some)은 받은 그대로 쓰고 표시의 상태에 관한 줄을 넣지 않습니다.
    pub fn settle(self, mark: Option<&str>) -> Config {
        let mut cfg = self.cfg;
        let (marker, state) = match mark {
            Some(name) => (Ok(Some(name.to_string())), MarkState::Absent),
            None => (self.marker, self.mark),
        };
        cfg.set_this_device(marker, state);
        self.old.move_into(&mut cfg);
        if let Some(notice) = version::fill_this_device(&mut cfg, self.copy_on_next_save) {
            cfg.notices.push(notice);
        }
        if let Some(notice) = version::put_this_device_in_accepted_ids(&mut cfg) {
            cfg.notices.push(notice);
        }
        cfg
    }
}

// 읽고 검사한 설정과, 그 읽기에서 안 것 셋(설정 파일이 없었는지, 표시 파일을 읽지 못했는지, 표시의 상태)입니다. (Config::load_telling)
// 올리기는 이 셋으로 멈출지를 가립니다. 읽기는 없는 파일을 빈 설정으로, 읽지 못한 표시 파일과 어긋난 표시를 이 장비 없음으로
// 돌려주기 때문입니다.
pub struct Loaded {
    pub cfg: Config,
    // 읽을 때 설정 파일이 없었는지입니다. 없으면 cfg는 빈 설정입니다.
    pub file_missing: bool,
    // 이 장비 표시 파일이 있는데 읽지 못했는지입니다. 표시 파일이 없는 것은 읽지 못한 것이 아닙니다.
    pub marker_unreadable: bool,
    // 읽은 표시가 이 기계에 묶였는지의 상태입니다. 올리기는 묶임이 아니면 하지 않습니다(없음은 지금 그대로).
    pub mark: MarkState,
}

// 그 장비를 다루는 길입니다. 이 장비(셸로 바로), 다른 장비(그 별칭으로 ssh), 별칭이 없는 다른 장비.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way<'a> {
    This,
    Ssh(&'a str),
    NoAlias,
}

impl Config {
    // 파일이 없으면 빈 설정을 돌려줍니다. 옛 모양은 메모리에서만 옮기고 파일은 바꾸지 않습니다.
    pub fn load(path: &Path) -> anyhow::Result<Config> {
        Ok(Config::load_unsettled(path)?.settle(None))
    }

    // 설정 파일과 이 장비 표시 파일을 읽기만 하고, 이 장비를 정하거나 옛 모양을 옮기기 전에 돌려줍니다.
    // 마치는 일(Unsettled::settle)은 부르는 쪽이 합니다. 파일이 없으면 빈 설정입니다.
    pub fn load_unsettled(path: &Path) -> anyhow::Result<Unsettled> {
        if !path.exists() {
            return Ok(Unsettled {
                cfg: Config::default(),
                marker: Ok(None),
                mark: MarkState::Absent,
                old: legacy::OldEntries::default(),
                copy_on_next_save: false,
            });
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("설정 파일을 읽을 수 없습니다: {}", path.display()))?;
        // 모양 번호는 Config로 바꾸기 전에 봅니다(version.rs). 더 새로운 판의 칸은 Config로 바뀌지 않을 수 있고,
        // 예전 실행 파일이 저장한 글은 바뀌어도 새 칸이 지워진 것이라 읽으면 안 되기 때문입니다.
        // 그래서 글을 표로 한 번 읽어 문을 지난 뒤, parse가 다시 읽습니다.
        // 멈춤은 형식 오류 글을 붙이지 않고 돌려줘, 가장자리(CLI의 main, 화면 서버)가 ConfigStop으로 알아봅니다.
        let malformed = || format!("설정 파일 형식이 올바르지 않습니다: {}", path.display());
        let table = toml::from_str::<toml::Table>(&text).with_context(malformed)?;
        let written = version::written_version(&table).with_context(malformed)?;
        version::refuse_stopped(path, written)?;
        let (cfg, old) = Config::parse(&text).with_context(malformed)?;
        // 번호 줄이 없는 파일 위의 다음 저장은 넘어오기 전 사본을 남깁니다. 사본이 이미 있으면 남기지 않습니다.
        // 사본 자리를 보지 못하면 남긴다고 하지 않습니다. 있지도 않을 사본을 안내에서 말하지 않으려는 것입니다.
        let copy_on_next_save = written.is_none()
            && matches!(version::before_version_path(path).try_exists(), Ok(false));
        // 표시의 상태는 읽은 이름으로 정합니다. 표시 파일을 읽지 못했으면 없음입니다(그 갈래는 marker가 알립니다).
        let marker = read_marker(path);
        let mark = match &marker {
            Ok(name) => mark_state(path, name.as_deref()),
            Err(_) => MarkState::Absent,
        };
        Ok(Unsettled {
            cfg,
            marker,
            mark,
            old,
            copy_on_next_save,
        })
    }

    // 설정을 읽고 검사하고, 설정 파일이 없었는지와 이 장비 표시 파일을 읽지 못했는지와 표시의 상태(묶임 등)를 함께 알립니다.
    // (올리기가 씁니다)
    // 읽기와 마치는 일은 load와 같고, 검사의 오류는 load_config가 돌려주는 꼴 그대로입니다.
    pub fn load_telling(path: &Path) -> anyhow::Result<Loaded> {
        let file_missing = !path.exists();
        let unsettled = Config::load_unsettled(path)?;
        let marker_unreadable = unsettled.marker.is_err();
        let mark = unsettled.mark();
        let cfg = unsettled.settle(None);
        cfg.validate()?;
        Ok(Loaded {
            cfg,
            file_missing,
            marker_unreadable,
            mark,
        })
    }

    // 표시 파일의 이름이 등록한 장비면 이 장비로 삼습니다. 등록하지 않은 이름이면 적혀 있지 않은 것으로 보고 안내만 남깁니다.
    // 표시 파일을 읽지 못해도(UTF-8이 아니거나 보통 파일이 아님) 멈추지 않고 같게 합니다.
    // 그래야 `device this <이름>`이 설정을 읽고 표시 파일을 다시 쓸 수 있습니다.
    // 표시에 관한 줄은 한 번 읽기에 하나입니다: 읽지 못함 → 어긋남 → 등록하지 않은 장비 → 묶이지 않음·확인 못 함의 차례로
    // 먼저 맞는 것 하나입니다. 어긋남(state)이면 이 장비를 두지 않습니다. 이 장비 없음을 정하는 곳은 여기 하나입니다.
    fn set_this_device(&mut self, marker: anyhow::Result<Option<String>>, state: MarkState) {
        let name = match marker {
            Ok(Some(name)) => name,
            Ok(None) => return,
            Err(_) => {
                self.notices.push(
                    "이 장비 표시 파일을 읽지 못했습니다. `system-ops device this <이름>`으로 다시 정하세요"
                        .to_string(),
                );
                return;
            }
        };
        if state == MarkState::Mismatch {
            self.notices.push(MISMATCH_TEXT.to_string());
            return;
        }
        if self.devices.iter().any(|d| d.name == name) {
            self.this_device = Some(name);
            if let Some(text) = state.text() {
                self.notices.push(text.to_string());
            }
        } else {
            self.notices.push(format!(
                "이 장비 표시가 등록하지 않은 장비를 가리킵니다: {name}. `system-ops device this <이름>`으로 다시 정하세요"
            ));
        }
    }

    // 이 장비의 등록 항목입니다. 표시가 없거나, 표시 파일을 읽지 못했거나, 표시가 등록하지 않은 장비를 가리키거나,
    // 표시가 이 기계에서 정한 것과 어긋나면(MarkState::Mismatch) None입니다. 묶이지 않음과 확인 못 함은 None이 아니라서,
    // 올려도 되는지는 이 값이 아니라 표시의 상태로 가립니다.
    pub fn this_device(&self) -> Option<&DeviceEntry> {
        let name = self.this_device.as_deref()?;
        self.devices.iter().find(|d| d.name == name)
    }

    // 그 장비를 바로 다룰지 ssh로 다룰지를 정하는 함수는 이것 하나입니다. 읽는 길과 올려도 됨(켜는 걸음이 찍는 값, 저절로 꺼지는 규칙의 바탕)이 함께 씁니다.
    // 이 장비는 적힌 별칭이 있어도 This입니다. 다른 장비는 적힌 별칭이 있으면 Ssh, 없으면 NoAlias입니다.
    pub fn way_to<'a>(&self, device: &'a DeviceEntry) -> Way<'a> {
        if self.this_device.as_deref() == Some(device.name.as_str()) {
            Way::This
        } else {
            match device.ssh.as_deref() {
                Some(alias) => Way::Ssh(alias),
                None => Way::NoAlias,
            }
        }
    }

    // 그 장비를 ssh로 읽을 때의 별칭입니다. 이 장비는 셸로 읽으므로 별칭이 적혀 있어도 None입니다.
    pub fn ssh_alias_of<'a>(&'a self, device: &'a DeviceEntry) -> Option<&'a str> {
        match self.way_to(device) {
            Way::Ssh(alias) => Some(alias),
            _ => None,
        }
    }

    // 떠 있는 것을 읽는 장비인지입니다. 종류가 서버이고 구분이 개인이며, ssh 별칭이 있고 이 장비가 아닙니다.
    // 적힌 ssh 별칭이 등록한 회사 서버에 적힌 것과 글자 그대로 같지도 않아야 합니다. 그 별칭으로 가는 접속은 회사 서버에 닿습니다(lands_on_company_server).
    pub fn reads_deploy(&self, device: &DeviceEntry) -> bool {
        device.kind == DeviceKind::Server
            && device.scope == Scope::Personal
            && self.ssh_alias_of(device).is_some()
            && !lands_on_company_server(self, device)
    }

    // 읽을 수 있는 장비인지입니다. 이 장비이거나, ssh 별칭이 있고 (프로그램 항목이 하나라도 있거나 떠 있는 것을 읽는) 다른 장비입니다.
    pub fn is_readable_device(&self, device: &DeviceEntry) -> bool {
        self.this_device()
            .is_some_and(|this| this.name == device.name)
            || (device.ssh.is_some()
                && (self.reads_deploy(device)
                    || self.items.iter().any(|item| {
                        item.kind == ItemKind::Program
                            && self.item_device(item) == Some(device.name.as_str())
                    })))
    }

    // 그 구분의 보고서에 남아도 되는 장비입니다. 등록돼 있고, 구분이 같고, 읽을 수 있는 장비를 설정 순서로 냅니다. 떠 있는 것을 읽는 장비(reads_deploy)에는 그 장비에 이을 프로젝트(linkable_projects)의 이름도 적습니다.
    // 올리기의 기록을 읽는지(uplog)는 회사 서버와 그 ssh 별칭의 장비가 아닌지입니다(lands_on_company_server. 결정 25).
    pub fn device_keep_list(&self, scope: Scope) -> Vec<KeptDevice> {
        self.devices
            .iter()
            .filter(|device| device.scope == scope && self.is_readable_device(device))
            .map(|device| KeptDevice {
                name: device.name.clone(),
                programs: self
                    .items
                    .iter()
                    .filter(|item| {
                        item.kind == ItemKind::Program
                            && self.item_device(item) == Some(device.name.as_str())
                    })
                    .map(|item| item.name.clone())
                    .collect(),
                deployed: self.reads_deploy(device).then(|| {
                    linkable_projects(self, device)
                        .into_iter()
                        .map(|p| p.name.clone())
                        .collect()
                }),
                uplog: !lands_on_company_server(self, device),
            })
            .collect()
    }

    // 설정 글을 읽습니다. 옛 모양의 항목(그룹, 종류 지정, 플러그인, 프로그램 목록)은 떼어 내 따로 돌려줍니다.
    // 부르는 쪽이 이 장비를 정한 뒤 새 모양으로 옮기고 안내(notices)를 남깁니다. (Unsettled::settle)
    // 새 모양과 옛 모양이 한 파일에 섞여 있어도 읽습니다. 같은 글을 몇 번 읽어도 결과가 같습니다.
    fn parse(text: &str) -> anyhow::Result<(Config, legacy::OldEntries)> {
        let mut table: toml::Table = toml::from_str(text)?;
        let old = legacy::take_old_entries(&mut table)?;
        let mut cfg: Config = toml::Value::Table(table).try_into()?;
        for item in &mut cfg.items {
            item.drop_foreign_fields();
        }
        Ok((cfg, old))
    }

    // 폴더를 만들고, 소유자만 읽고 쓰는 권한(600)으로 저장합니다. 새 모양으로 쓰고, 옮기지 않고 둔 옛 플러그인만 그대로 다시 씁니다.
    // 같은 폴더의 임시 파일에 먼저 쓰고 rename으로 바꿔서, 동시에 읽는 쪽이 반쯤 쓰인(빈) 파일을 보지 않게 합니다.
    // 번호 줄이 없는 파일을 처음 덮어쓸 때 그 글을 config.toml.before-version-1로 남깁니다. 저장한 글은 config.toml.last-saved로도 씁니다.
    // 예전 실행 파일이 이 파일을 다시 저장하면 번호 줄이 없어지는데, 이 사본(last-saved)이 있어야 그것을 알아보고 멈춥니다.
    // 설정 저장의 잠금을 쥐고 있다는 표(SaveLock)를 받아, 잠금 없이 부르는 저장은 컴파일되지 않습니다. 표는 받기만 합니다.
    pub fn save_held(&self, path: &Path, _held: &SaveLock) -> anyhow::Result<()> {
        self.write_file(path)
    }

    // 시험만 쓰는 잠금 없는 저장입니다. save_held와 같은 안쪽 함수를 부릅니다.
    #[cfg(test)]
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        self.write_file(path)
    }

    // save_held와 save가 함께 쓰는 안쪽 저장입니다.
    fn write_file(&self, path: &Path) -> anyhow::Result<()> {
        #[cfg(test)]
        testing::WRITES.set(testing::WRITES.get() + 1);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("폴더를 만들 수 없습니다: {}", parent.display()))?;
        }
        let text = self.to_text()?;
        version::keep_before_version_1(path)?;
        write_private(path, &text, "설정 파일")?;
        write_private(&last_saved_path(path), &text, "설정 파일 사본")
    }

    // 파일에 쓸 글입니다. 새 모양 뒤에, 옮기지 않고 둔 옛 플러그인을 [[plugins]]로 붙입니다. (legacy::kept_text)
    // 새 모양에는 plugins 칸이 없어서, 뒤에 붙여도 한 TOML 글로 읽힙니다.
    fn to_text(&self) -> anyhow::Result<String> {
        let mut text = toml::to_string(self).context("설정을 TOML로 바꿀 수 없습니다")?;
        let kept = legacy::kept_text(self).context("설정을 TOML로 바꿀 수 없습니다")?;
        if !kept.is_empty() {
            text.push('\n');
            text.push_str(&kept);
        }
        Ok(text)
    }

    // 장비, 프로젝트, auto_fix와 넘길 곳, 장비 항목, 수용 목록, 열쇠 파일을 검사합니다. (손으로 고친 설정도 여기서 걸러집니다)
    // 구분 대조에 걸린 프로젝트(blocked)는 설정 전체를 거절하지 않습니다. 그 프로젝트만 점검에서 빠집니다.
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.validate_devices()?;
        self.validate_projects()?;
        self.validate_fix_keys()?;
        self.validate_items()?;
        self.validate_accepted()?;
        self.validate_keys()
    }

    // 프로젝트의 열쇠 파일(key)을 봅니다. 프로젝트는 설정의 차례로, 한 프로젝트 안에서는
    // 구분과 폴더 → https 주소 → 경로의 글자 → 기본 이름의 차례로 보고 첫 오류에서 멈춥니다.
    // 파일이 있는지는 보지 않습니다(받아 올 때 봅니다).
    fn validate_keys(&self) -> Result<(), ConfigError> {
        for project in &self.projects {
            let Some(key) = &project.key else {
                continue;
            };
            let name = || project.name.clone();
            if project.scope == Scope::Company || project.path.is_some() {
                return Err(ConfigError::KeyNotForProject(name()));
            }
            if project
                .remote
                .as_deref()
                .is_some_and(|remote| remote.starts_with("https://"))
            {
                return Err(ConfigError::KeyOnHttps(name()));
            }
            if !key_path_ok(key) {
                return Err(ConfigError::BadKeyPath(name()));
            }
            if default_key_name(key) {
                return Err(ConfigError::DefaultKeyName(name()));
            }
        }
        Ok(())
    }

    // 깨끗한 복사본을 두는 프로젝트입니다: 개인이고, 폴더(path) 없이 원격 주소(remote)로 등록했고, 막히지 않은(blocked()에 없는) 것.
    // 설정의 차례입니다. 복사본을 두는 프로젝트의 판정은 이 함수 하나입니다. 맞추기, 쓸기, 등록을 고칠 때, 점검, agent wake가 부릅니다.
    pub fn copy_projects(&self) -> Vec<&ProjectConfig> {
        self.projects
            .iter()
            .filter(|p| {
                p.scope == Scope::Personal
                    && p.path.is_none()
                    && p.remote.is_some()
                    && scope_block(p, &self.identity).is_none()
            })
            .collect()
    }

    // [defaults]의 auto_fix → [[handoffs]]를 적힌 차례로(이름 규칙 → 겹침) → 프로젝트를 적힌 차례로 봅니다. 첫 오류에서 멈춥니다.
    // 프로젝트 하나에서는 구분에 맞지 않는 칸(회사의 auto_fix, 개인의 handoff)을 값보다 먼저 봅니다.
    fn validate_fix_keys(&self) -> Result<(), ConfigError> {
        if let Some(value) = &self.defaults.auto_fix {
            auto_fix_value(value)?;
        }
        for (i, handoff) in self.handoffs.iter().enumerate() {
            if let Some(problem) = name_problem(&handoff.name) {
                return Err(ConfigError::BadHandoffName {
                    name: handoff.name.clone(),
                    problem,
                });
            }
            if self.handoffs[..i].iter().any(|h| h.name == handoff.name) {
                return Err(ConfigError::DuplicateHandoff(handoff.name.clone()));
            }
        }
        for project in &self.projects {
            match project.scope {
                Scope::Company if project.auto_fix.is_some() => {
                    return Err(ConfigError::AutoFixOnCompany(project.name.clone()));
                }
                Scope::Personal if project.handoff.is_some() => {
                    return Err(ConfigError::HandoffOnPersonal(project.name.clone()));
                }
                _ => {}
            }
            if let Some(value) = &project.auto_fix {
                auto_fix_value(value)?;
            }
            if let Some(name) = &project.handoff
                && !self.handoffs.iter().any(|h| &h.name == name)
            {
                return Err(ConfigError::HandoffNotRegistered(name.clone()));
            }
        }
        Ok(())
    }

    // 개인 프로젝트가 쓰는 auto_fix의 값입니다. 프로젝트에 적은 값, 없으면 [defaults]의 값, 그것도 없으면 AUTO_FIX_DEFAULT입니다.
    // 값을 거르지 않습니다. 검사를 지난 설정에서만 부르고, project list의 글 꼴처럼 검사를 거치지 않는 곳은 적힌 글을 그대로 보입니다.
    pub fn auto_fix_of<'a>(&'a self, project: &'a ProjectConfig) -> &'a str {
        project
            .auto_fix
            .as_deref()
            .or(self.defaults.auto_fix.as_deref())
            .unwrap_or(AUTO_FIX_DEFAULT)
    }

    // 장비 이름은 규칙을 지키고 겹치지 않아야 합니다. 프로젝트의 떠 있는 곳은 등록한 같은 구분의 서버여야 합니다.
    // ssh 별칭이 있으면 적힌 그대로(다듬지 않고) 별칭 규칙(ssh_alias_problem: 영문·숫자와 . _ @ -만, `-`로 시작하지 않음,
    // `@`는 한 번까지이고 맨 앞이나 맨 끝이 아님, 1~255글자)에 맞아야 합니다.
    // 장비는 설정 순서로 하나씩, 이름 → 겹침 → 별칭 차례로 봅니다.
    // 이 장비의 별칭도 봅니다. 이 장비 표시는 옮겨 갈 수 있어, 그때 그 별칭이 그 장비의 별칭이 되기 때문입니다.
    // 같은 까닭으로, 이 장비에 별칭이 적혀 있는 것만으로는 거절하지 않습니다.
    fn validate_devices(&self) -> Result<(), ConfigError> {
        for (i, device) in self.devices.iter().enumerate() {
            if let Some(problem) = device_name_problem(&device.name) {
                return Err(ConfigError::BadDeviceName {
                    name: device.name.clone(),
                    problem,
                });
            }
            if self.devices[..i].iter().any(|d| d.name == device.name) {
                return Err(ConfigError::DuplicateDevice(device.name.clone()));
            }
            if let Some(alias) = &device.ssh
                && let Some(problem) = ssh_alias_problem(alias)
            {
                return Err(ConfigError::BadSshAlias {
                    device: device.name.clone(),
                    problem,
                });
            }
        }
        for project in &self.projects {
            if let Some(problem) = deployed_problem(&self.devices, project) {
                return Err(ConfigError::BadDeployed {
                    project: project.name.clone(),
                    problem: problem.to_string(),
                });
            }
        }
        Ok(())
    }

    // 프로젝트 이름은 겹치면 안 되고 `/`와 `:`를 쓸 수 없습니다. (결과 이름을 나누는 글자입니다)
    // 폴더는 절대 경로나 `~/…`여야 합니다. 상대 경로는 check를 실행한 폴더 기준으로 풀려, 엉뚱한 폴더를 점검하게 됩니다.
    // 기준 가지는 git이 옵션이나 다른 뜻으로 읽을 글자가 없는 가지 이름이어야 합니다.
    fn validate_projects(&self) -> Result<(), ConfigError> {
        for (i, project) in self.projects.iter().enumerate() {
            if let Some(problem) = name_problem(&project.name) {
                return Err(ConfigError::BadProjectName {
                    name: project.name.clone(),
                    problem,
                });
            }
            if self.projects[..i].iter().any(|p| p.name == project.name) {
                return Err(ConfigError::DuplicateProject(project.name.clone()));
            }
            if let Some(path) = &project.path
                && !paths::is_absolute_or_home(path)
            {
                return Err(ConfigError::RelativeProjectPath(project.name.clone()));
            }
            if let Some(base) = &project.base
                && let Some(problem) = base_problem(base)
            {
                return Err(ConfigError::BadBase {
                    project: project.name.clone(),
                    problem,
                });
            }
        }
        Ok(())
    }

    // 개인으로 등록했지만 원격 주소의 주인이 개인 계정 목록에 없어 막힌 프로젝트와 그 까닭입니다.
    // 막힌 프로젝트는 점검하지 않고 어느 보고서에도 넣지 않습니다. 등록 목록에는 까닭과 함께 보입니다.
    pub fn blocked(&self) -> Vec<(&ProjectConfig, Block)> {
        self.projects
            .iter()
            .filter_map(|p| scope_block(p, &self.identity).map(|block| (p, block)))
            .collect()
    }

    // 수용 목록의 id 는 비어 있거나 겹치면 안 됩니다. (reason 은 비어도 됩니다)
    fn validate_accepted(&self) -> Result<(), ConfigError> {
        for (i, item) in self.accepted.iter().enumerate() {
            if item.id.trim().is_empty() {
                return Err(ConfigError::EmptyAcceptedId);
            }
            if self.accepted[..i].iter().any(|other| other.id == item.id) {
                return Err(ConfigError::DuplicateAcceptedId(item.id.clone()));
            }
        }
        Ok(())
    }

    // 항목은 파일 순서로 하나씩, 장비 → 겹침 → 종류의 규칙 차례로 봅니다.
    // 적힌 장비(device)는 등록한 장비여야 합니다. 같은 장비(`item_device`)의 같은 종류 안에서 같은 이름은 겹치면 안 됩니다.
    // 장비가 정해지지 않은 항목끼리 겹치면 장비 이름 없이 알립니다(DuplicateItem). 도구에는 절대 경로나 `~/…`인 path가 있어야 하고,
    // 프로그램의 source는 정해진 모양이어야 합니다. (이름의 글자 규칙은 새로 등록할 때만 봅니다)
    // 프로그램의 update(업데이트 방식)는 "allow", "never", "auto"만 적을 수 있습니다. (읽을 때 "notify"는 이미 없는 것으로 바꿨습니다)
    // 등록한 다른 장비에 있는 프로그램이 아닌 항목도 거절하지 않습니다. 이 장비 표시를 옮기면 그런 항목이 생기기 때문입니다.
    // 프로그램의 명령(command)은 보지 않습니다. 명령 규칙에 어긋난 명령 하나로 설정 전체를 거절하지 않게 하기 위해서입니다.
    fn validate_items(&self) -> Result<(), ConfigError> {
        for (i, item) in self.items.iter().enumerate() {
            if let Some(device) = &item.device
                && !self.devices.iter().any(|d| &d.name == device)
            {
                return Err(ConfigError::UnknownItemDevice {
                    kind: item.kind.ko(),
                    name: item.name.clone(),
                    device: device.clone(),
                });
            }
            let device = self.item_device(item);
            if self.items[..i].iter().any(|other| {
                other.kind == item.kind
                    && other.name == item.name
                    && self.item_device(other) == device
            }) {
                return Err(match device {
                    Some(device) => ConfigError::DuplicateDeviceItem {
                        device: device.to_string(),
                        kind: item.kind.ko(),
                        name: item.name.clone(),
                    },
                    None => ConfigError::DuplicateItem {
                        kind: item.kind.ko(),
                        name: item.name.clone(),
                    },
                });
            }
            match item.kind {
                ItemKind::Tool => match &item.path {
                    None => return Err(ConfigError::ItemMissingPath(item.name.clone())),
                    Some(path) if !paths::is_absolute_or_home(path) => {
                        return Err(ConfigError::RelativeItemPath(item.name.clone()));
                    }
                    Some(_) => {}
                },
                ItemKind::Program => {
                    if let Some(source) = &item.source
                        && let Err(problem) = parse_source(source)
                    {
                        return Err(ConfigError::BadItemSource {
                            name: item.name.clone(),
                            problem,
                        });
                    }
                    if item
                        .update
                        .as_deref()
                        .is_some_and(|update| !matches!(update, "allow" | "never" | "auto"))
                    {
                        return Err(ConfigError::BadItemUpdate {
                            name: item.name.clone(),
                        });
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    // 항목의 구분입니다. 프로그램은 그 항목이 있는 장비(item_device)의 구분입니다. (그 장비가 정해지지 않았거나 등록돼 있지 않으면 None)
    // Claude 플러그인·마켓플레이스는 그 마켓플레이스가 회사 목록에 있으면 적힌 값과 상관없이 회사입니다.
    // 그 밖에는 적힌 값이고, 없으면 회사입니다.
    pub fn item_scope(&self, item: &ItemConfig) -> Option<Scope> {
        if item.kind == ItemKind::Program {
            let device = self.item_device(item)?;
            return self
                .devices
                .iter()
                .find(|entry| entry.name == device)
                .map(|entry| entry.scope);
        }
        if self.company_locked(item) {
            return Some(Scope::Company);
        }
        Some(item.scope.unwrap_or(Scope::Company))
    }

    // 회사 목록의 마켓플레이스이거나 거기서 받은 플러그인인지입니다. (앞뒤 공백·대소문자를 무시하고 견줍니다)
    pub fn company_locked(&self, item: &ItemConfig) -> bool {
        item.market().is_some_and(|market| {
            self.claude
                .company_marketplaces
                .iter()
                .any(|listed| listed.trim().eq_ignore_ascii_case(market.trim()))
        })
    }

    // 그 항목이 있는 장비의 이름입니다. 적힌 장비(device), 없으면 이 장비, 이 장비도 없으면 None(장비가 정해지지 않은 항목)입니다.
    // 항목의 장비를 묻는 곳은 이것을 거치거나 이것과 같은 규칙을 씁니다. 그래야 장비를 적지 않은 항목을 어디서나 같게 봅니다.
    pub fn item_device<'a>(&'a self, item: &'a ItemConfig) -> Option<&'a str> {
        item.device
            .as_deref()
            .or_else(|| self.this_device().map(|device| device.name.as_str()))
    }

    // 이 장비의 항목인지입니다. 장비를 적지 않았거나(이 장비가 없어도) 이 장비의 이름을 적은 항목입니다.
    pub fn is_local_item(&self, item: &ItemConfig) -> bool {
        let this = self.this_device().map(|device| device.name.as_str());
        item.device
            .as_deref()
            .is_none_or(|device| Some(device) == this)
    }

    // 종류와 이름이 같고 그 항목이 있는 장비(item_device)가 device인 첫 항목의 items 안 자리입니다.
    // 장비를 정해 항목을 찾는 규칙은 이 함수 하나입니다. 이름은 정규화하지 않고 다듬지 않고 글자 그대로 견줍니다
    // (NFC와 NFD가 다른 이름, 끝에 공백을 붙인 이름은 찾지 못합니다). 이 장비의 항목만 보는 find_local_item은 옛 플러그인 옮기기와
    // 조사가 쓰는 따로 있는 함수이고, 이름은 같은 식으로 글자 그대로 견줍니다.
    // device가 None이면 장비가 정해지지 않은 항목(이 장비가 없을 때 장비를 적지 않은 항목)을 찾습니다.
    pub fn item_index_on(&self, device: Option<&str>, kind: ItemKind, name: &str) -> Option<usize> {
        self.items.iter().position(|item| {
            item.kind == kind && item.name == name && self.item_device(item) == device
        })
    }

    // item_index_on이 가리키는 항목입니다.
    pub fn find_item_on(
        &self,
        device: Option<&str>,
        kind: ItemKind,
        name: &str,
    ) -> Option<&ItemConfig> {
        self.item_index_on(device, kind, name)
            .map(|i| &self.items[i])
    }

    // 종류와 이름이 같은 이 장비의 첫 항목입니다. (is_local_item)
    pub fn find_local_item(&self, kind: ItemKind, name: &str) -> Option<&ItemConfig> {
        self.items
            .iter()
            .find(|item| item.kind == kind && item.name == name && self.is_local_item(item))
    }

    // 점검할 항목입니다. 이 장비가 있을 때, 그 항목의 장비(item_device)가 이 장비인 것만 설정 순서로 돌려줍니다.
    // 이 장비가 없으면 빈 목록입니다. 장비가 정해지지 않은 항목도, 다른 장비의 항목도 이 장비에서 점검하지 않기 때문입니다.
    pub fn checked_items(&self) -> Vec<&ItemConfig> {
        let Some(this) = self.this_device() else {
            return Vec::new();
        };
        self.items
            .iter()
            .filter(|item| self.item_device(item) == Some(this.name.as_str()))
            .collect()
    }

    // 옮기지 않고 설정에 그대로 둔 옛 플러그인(kept_plugins) 가운데, 옮기면 그 종류와 이름의 항목이 될 것입니다.
    // (종류와 이름으로 견줍니다) 읽기만 합니다.
    pub fn kept_plugin(&self, kind: ItemKind, name: &str) -> Option<&legacy::KeptPlugin> {
        self.kept_plugins
            .iter()
            .find(|entry| entry.kind == kind && entry.name == name)
    }

    // 그대로 둔 옛 git 플러그인 가운데, 옮기면 그 이름(name)의 도구가 되고 적힌 폴더(path)가 folder인 것입니다.
    // 폴더는 등록이 이미 등록한 폴더인지 볼 때처럼 견줍니다(paths::FolderKey: `~/…`와 절대 경로, `.`과 `..`, 겹친 `/`,
    // 링크를 지나는 경로). path가 없거나 글이 아니거나 상대 경로면(FolderKey::stored) 어느 폴더도 아닙니다.
    // 이것만 그 도구에 옛 항목의 구분을 물려줍니다. (manage::add_item, 조사의 도구 후보) 읽기만 합니다.
    pub fn kept_tool(
        &self,
        name: &str,
        folder: &paths::FolderKey,
        home: &Path,
    ) -> Option<&legacy::KeptPlugin> {
        self.kept_plugins.iter().find(|entry| {
            entry.kind == ItemKind::Tool
                && entry.name == name
                && entry
                    .path()
                    .and_then(|path| paths::FolderKey::stored(path, home))
                    .is_some_and(|key| key.same(folder))
        })
    }
}

// 시험만 쓰는 값입니다.
#[cfg(test)]
pub mod testing {
    thread_local! {
        // 이 스레드에서 설정 파일을 쓴(write_file) 수입니다. 재는 시험이 먼저 0으로 되돌립니다.
        pub static WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    // 예시 설정은 그대로도, 주석을 푼 것도 읽혀야 합니다. (예시와 실제 설정 모양이 어긋나지 않게)
    #[test]
    fn example_config_parses_as_is_and_with_comments_enabled() {
        let text = include_str!("../config.example.toml");
        let cfg = load_str(text);
        assert!(cfg.accepted.is_empty());
        // 예시 그대로도 검사를 통과하고, 막히거나 안내가 붙는 항목이 없어야 합니다.
        cfg.validate().unwrap();
        assert!(cfg.blocked().is_empty());
        assert!(cfg.notices.is_empty(), "{:?}", cfg.notices);
        let names: Vec<&str> = cfg.projects.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["demo-blog", "demo-api", "demo-site"]);
        assert_eq!(cfg.projects[0].scope, Scope::Personal);
        assert_eq!(cfg.projects[1].scope, Scope::Company);
        assert_eq!(cfg.suggest.roots, ["~/code"]);
        assert_eq!(cfg.identity.personal_github_logins, ["demo"]);
        assert_example_fix_keys(&cfg);

        // `# [섹션]` 과 `# 키 = 값` 모양의 줄만 주석을 풉니다. (설명 글은 그대로 둡니다)
        let uncommented: Vec<String> = text
            .lines()
            .map(|line| match line.strip_prefix("# ") {
                Some(rest) if is_toml_line(rest) => rest.to_string(),
                _ => line.to_string(),
            })
            .collect();
        let cfg = load_str(&uncommented.join("\n"));
        cfg.validate().unwrap();
        assert_eq!(cfg.accepted.len(), 1);
        assert_eq!(cfg.accepted[0].id, "program.eol:demo-home/node");
        assert!(cfg.accepted[0].until.is_some());
    }

    fn is_toml_line(rest: &str) -> bool {
        if rest.starts_with('[') {
            return true;
        }
        let key: String = rest
            .chars()
            .take_while(|c| c.is_ascii_lowercase() || *c == '_')
            .collect();
        !key.is_empty() && rest[key.len()..].starts_with(" = ")
    }

    // 예시 설정의 [defaults] auto_fix, 개인 프로젝트의 auto_fix, 회사 프로젝트의 handoff, [[handoffs]]의 이름입니다.
    // 모르는 키는 말없이 버려지므로, 키 이름이 틀리면 여기서 걸립니다.
    fn assert_example_fix_keys(cfg: &Config) {
        assert_eq!(cfg.defaults.auto_fix.as_deref(), Some("pr"));
        assert_eq!(cfg.projects[0].auto_fix.as_deref(), Some("pr"));
        assert_eq!(cfg.projects[1].handoff.as_deref(), Some("demo-service"));
        let names: Vec<&str> = cfg.handoffs.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["demo-service"]);
    }

    // 예시 설정은 사용자가 처음 보는 설정이라 모양 번호, 항목마다의 장비, 개인 서버 하나의 ssh 별칭을 보여 줘야 합니다.
    // 회사 서버에는 ssh 별칭을 적지 않아, 등록돼 있어도 읽지 않는 장비로 남습니다.
    #[test]
    fn example_config_has_config_version_and_device_on_every_item() {
        let text = include_str!("../config.example.toml");
        // 모양 번호는 메모리에서 늘 1이라, 파일에 그 줄이 있는지는 TOML 표로 봅니다.
        let table: toml::Table = toml::from_str(text).unwrap();
        assert_eq!(table.get("config_version"), Some(&toml::Value::Integer(1)));
        let cfg = load_on(text, Some("demo-mac"));
        cfg.validate().unwrap();
        assert_example_fix_keys(&cfg);
        // 모든 항목에 장비가 적혀 있어 이 장비로 채웠다는 안내가 없어야 합니다.
        assert!(cfg.notices.is_empty(), "{:?}", cfg.notices);
        let items: Vec<(Option<&str>, ItemKind, &str)> = cfg
            .items
            .iter()
            .map(|i| (i.device.as_deref(), i.kind, i.name.as_str()))
            .collect();
        assert_eq!(
            items,
            [
                (Some("demo-mac"), ItemKind::Program, "node"),
                (Some("demo-mac"), ItemKind::Program, "demo-cli"),
                (Some("demo-home"), ItemKind::Program, "node"),
                (Some("demo-mac"), ItemKind::Tool, "demo-tools"),
                (
                    Some("demo-mac"),
                    ItemKind::ClaudePlugin,
                    "demo-plugin@demo-market"
                ),
                (Some("demo-mac"), ItemKind::Marketplace, "demo-market"),
                (Some("demo-mac"), ItemKind::Skill, "demo-skill"),
            ]
        );
        assert_eq!(cfg.items[2].source.as_deref(), Some("endoflife:nodejs"));
        // 올려도 됨인 프로그램 항목은 demo-cli 하나이고, 나머지 프로그램 항목은 아닙니다.
        assert_eq!(cfg.items[1].opinion(), Opinion::Allow);
        for (at, item) in cfg.items.iter().enumerate() {
            if at != 1 && item.kind == ItemKind::Program {
                assert_eq!(item.opinion(), Opinion::Notify, "{}", item.name);
            }
        }
        let devices: Vec<(&str, DeviceKind, Scope, Option<&str>, bool)> = cfg
            .devices
            .iter()
            .map(|d| {
                (
                    d.name.as_str(),
                    d.kind,
                    d.scope,
                    d.ssh.as_deref(),
                    cfg.is_readable_device(d),
                )
            })
            .collect();
        assert_eq!(
            devices,
            [
                ("demo-mac", DeviceKind::Pc, Scope::Company, None, true),
                (
                    "demo-home",
                    DeviceKind::Server,
                    Scope::Personal,
                    Some("demo-home"),
                    true
                ),
                (
                    "demo-legacy",
                    DeviceKind::Server,
                    Scope::Company,
                    None,
                    false
                ),
            ]
        );
        // 예시의 개인 서버는 별칭이 있어 떠 있는 것도 묻습니다. 이 장비와 별칭이 없는 회사 서버에는 묻지 않습니다.
        let deploys: Vec<bool> = cfg.devices.iter().map(|d| cfg.reads_deploy(d)).collect();
        assert_eq!(deploys, [false, true, false]);
    }

    #[test]
    fn save_then_load_roundtrip_with_mode_600() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub/config.toml");
        let mut cfg = Config::default();
        cfg.identity.personal_github_logins.push("demo".into());
        cfg.save(&file).unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(
            Config::load(&file).unwrap().identity.personal_github_logins,
            vec!["demo"]
        );
    }

    #[test]
    fn save_tightens_existing_loose_file_to_600() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, "old").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        Config::default().save(&file).unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn save_replaces_file_atomically_without_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        // 여러 스레드가 동시에 저장해도 파일은 항상 온전한 설정이고, 임시 파일이 남지 않습니다.
        // 남는 것은 설정 파일과 마지막 저장 사본뿐입니다.
        std::thread::scope(|scope| {
            for i in 0..8 {
                let file = &file;
                scope.spawn(move || {
                    let mut cfg = Config::default();
                    cfg.identity.personal_github_logins.push(format!("demo{i}"));
                    for _ in 0..20 {
                        cfg.save(file).unwrap();
                        let loaded = Config::load(file).unwrap();
                        assert_eq!(loaded.identity.personal_github_logins.len(), 1);
                    }
                });
            }
        });
        let mut names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        assert_eq!(names, ["config.toml", "config.toml.last-saved"]);
    }

    #[test]
    fn missing_sources_table_uses_default_urls() {
        let cfg: Config = toml::from_str("").unwrap();
        assert_eq!(cfg.sources, Sources::default());
        assert_eq!(cfg.sources.osv, "https://api.osv.dev");
        assert_eq!(cfg.sources.endoflife, "https://endoflife.date");
        assert_eq!(
            cfg.sources.kev,
            "https://www.cisa.gov/sites/default/files/feeds/known_exploited_vulnerabilities.json"
        );
        assert_eq!(cfg.sources.epss, "https://api.first.org/data/v1/epss");
        assert_eq!(cfg.sources.npm, "https://registry.npmjs.org");
        assert_eq!(cfg.sources.pypi, "https://pypi.org");
        assert_eq!(cfg.sources.packagist, "https://repo.packagist.org");
        assert_eq!(cfg.sources.github_api, "https://api.github.com");
    }

    // 조회 주소는 여덟 칸 그대로입니다.
    #[test]
    fn sources_has_the_eight_addresses() {
        let value = serde_json::to_value(Sources::default()).unwrap();
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "endoflife",
                "epss",
                "github_api",
                "kev",
                "npm",
                "osv",
                "packagist",
                "pypi"
            ]
        );
    }

    #[test]
    fn overriding_one_source_keeps_other_defaults() {
        let cfg: Config = toml::from_str("[sources]\nosv = \"http://127.0.0.1:1234\"\n").unwrap();
        assert_eq!(cfg.sources.osv, "http://127.0.0.1:1234");
        let defaults = Sources::default();
        assert_eq!(
            Sources {
                osv: defaults.osv.clone(),
                ..cfg.sources
            },
            defaults
        );
    }

    #[test]
    fn default_sources_are_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        Config::default().save(&file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("[sources]"), "{text}");
        assert!(!text.contains("api.osv.dev"), "{text}");
        // 바꾼 값은 저장되고 다시 읽힙니다.
        let mut cfg = Config::default();
        cfg.sources.osv = "http://127.0.0.1:1234".to_string();
        cfg.save(&file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("[sources]"), "{text}");
        let back = Config::load(&file).unwrap();
        assert_eq!(back.sources.osv, "http://127.0.0.1:1234");
        assert_eq!(back.sources.npm, Sources::default().npm);
    }

    #[test]
    fn security_private_name_patterns_roundtrip_and_default_empty() {
        // [security]가 없으면 빈 목록입니다.
        let cfg: Config = toml::from_str("").unwrap();
        assert!(cfg.security.private_name_patterns.is_empty());
        // 표만 있고 필드가 없어도 빈 목록입니다.
        let cfg: Config = toml::from_str("[security]\n").unwrap();
        assert!(cfg.security.private_name_patterns.is_empty());

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        // 비어 있으면 저장할 때 [security]를 더하지 않습니다.
        Config::default().save(&file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("security"), "{text}");
        // 값이 있으면 저장되고 다시 읽힙니다.
        let mut cfg = Config::default();
        cfg.security.private_name_patterns = vec!["@corp/".to_string(), "corp-".to_string()];
        cfg.save(&file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("[security]"), "{text}");
        let back = Config::load(&file).unwrap();
        assert_eq!(back.security.private_name_patterns, vec!["@corp/", "corp-"]);
    }

    #[test]
    fn claude_section_defaults_roundtrip_and_not_written_when_default() {
        // [claude]가 없거나 비어 있으면 켜져 있고 나머지는 비어 있습니다.
        let cfg: Config = toml::from_str("").unwrap();
        assert_eq!(cfg.claude, ClaudeConfig::default());
        assert!(cfg.claude.enabled);
        let cfg: Config = toml::from_str("[claude]\n").unwrap();
        assert!(cfg.claude.enabled);
        assert_eq!(cfg.claude.config_dir, None);
        assert!(cfg.claude.company_marketplaces.is_empty());
        assert!(cfg.claude.personal_marketplaces.is_empty());

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        // 기본값 그대로면 저장할 때 [claude]를 더하지 않습니다.
        Config::default().save(&file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("claude"), "{text}");

        // 바꾼 값은 저장되고 다시 읽힙니다.
        let mut cfg = Config::default();
        cfg.claude.enabled = false;
        cfg.claude.config_dir = Some("~/demo-claude".to_string());
        cfg.claude.company_marketplaces = vec!["corp-market".to_string()];
        cfg.claude.personal_marketplaces = vec!["demo-market".to_string()];
        cfg.save(&file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("[claude]"), "{text}");
        let back = Config::load(&file).unwrap();
        assert_eq!(back.claude, cfg.claude);

        // enabled만 적어도 나머지는 기본값입니다.
        let cfg: Config = toml::from_str("[claude]\nenabled = false\n").unwrap();
        assert!(!cfg.claude.enabled);
        assert_eq!(cfg.claude.config_dir, None);
    }

    #[test]
    fn normalized_sources_drop_trailing_slashes() {
        let sources = Sources {
            osv: "http://localhost:1/".to_string(),
            kev: "http://localhost:1/kev.json".to_string(),
            epss: "http://localhost:1/epss//".to_string(),
            ..Sources::default()
        };
        let fixed = sources.normalized();
        assert_eq!(fixed.osv, "http://localhost:1");
        assert_eq!(fixed.kev, "http://localhost:1/kev.json");
        assert_eq!(fixed.epss, "http://localhost:1/epss");
        // 슬래시가 없는 기본 주소는 그대로입니다.
        assert_eq!(Sources::default().normalized(), Sources::default());
    }

    // 문자열을 설정 파일로 써서 Config::load로 읽습니다. (옛 모양도 옮깁니다) 이 장비 표시 파일은 없습니다.
    fn load_str(text: &str) -> Config {
        load_on(text, None)
    }

    // 문자열을 설정 파일로 쓰고, this가 있으면 이 장비 표시 파일도 써서 Config::load로 읽습니다.
    fn load_on(text: &str, this: Option<&str>) -> Config {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        if let Some(name) = this {
            crate::devices::write_marker(&path, name).unwrap();
        }
        Config::load(&path).unwrap()
    }

    // owner/name 모양만 받습니다. 조각이 하나이거나 셋 이상인 것, 빈 조각, 공백이나 줄바꿈이 든 것, 주소 꼴은 받지 않습니다.
    #[test]
    fn is_github_repo_takes_owner_name_and_refuses_other_shapes() {
        for (text, ok) in [
            ("demo-owner/demo", true),
            ("Demo_Owner/demo.app", true),
            ("a/b", true),
            ("demo", false),
            ("demo-owner/", false),
            ("/demo", false),
            ("a/b/c", false),
            ("demo owner/demo", false),
            ("https://github.com/a/b", false),
            ("demo-owner/demo\n", false),
            ("", false),
        ] {
            assert_eq!(is_github_repo(text), ok, "{text:?}");
        }
    }

    #[test]
    fn old_config_without_new_sections_loads_and_saves_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(
            &file,
            "[[groups]]\nname = \"mine\"\npath = \"/srv/mine\"\nscope = \"personal\"\n",
        )
        .unwrap();
        // 프로젝트 등록(불러오기 -> 더하기 -> 검사 -> 저장)을 흉내 냅니다.
        let mut cfg = Config::load(&file).unwrap();
        cfg.projects.push(ProjectConfig {
            name: "work".to_string(),
            scope: Scope::Company,
            remote: None,
            subdir: None,
            base: None,
            path: Some("/srv/work".to_string()),
            kind: None,
            deployed: None,
            auto_fix: None,
            handoff: None,
            key: None,
        });
        cfg.validate().unwrap();
        cfg.save(&file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("[[groups]]"), "{text}");
        assert!(text.contains("name = \"work\""), "{text}");
        // 옛 그룹의 폴더는 훑을 폴더로 남았습니다.
        assert_eq!(Config::load(&file).unwrap().suggest.roots, ["/srv/mine"]);
    }

    #[test]
    fn load_missing_file_returns_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Config::load(&dir.path().join("none.toml")).unwrap(),
            Config::default()
        );
    }

    // ---- auto_fix와 넘길 곳 ----

    // [[projects]] 하나의 글입니다. extra는 그 아래에 붙는 키 줄입니다.
    fn proj(name: &str, scope: &str, extra: &str) -> String {
        format!("[[projects]]\nname = \"{name}\"\nscope = \"{scope}\"\n{extra}\n")
    }

    // 글을 검사 없이 읽어 검사의 첫 오류 글을 돌려줍니다.
    fn fix_error(text: &str) -> String {
        toml::from_str::<Config>(text)
            .unwrap()
            .validate()
            .unwrap_err()
            .to_string()
    }

    const HANDOFFS: &str = "[[handoffs]]\nname = \"demo-service\"\n";
    const NOT_YET_MERGE: &str =
        "이 값은 아직 쓸 수 없습니다: auto_fix = \"merge\" (머지와 반영은 뒤 단계에서 만듭니다)";
    const COMPANY_API: &str =
        "회사 프로젝트에는 auto_fix를 적지 않습니다: demo-api (넘길 곳 handoff를 적습니다)";
    // 설계 7.1의 본보기 글 그대로입니다(주석 포함).
    const DESIGN_SAMPLE: &str = "[defaults]\nauto_fix = \"pr\"            # 적지 않으면 pr\n\n[[projects]]\nname = \"demo-blog\"\nscope = \"personal\"\nremote = \"git@example.com:demo/demo-blog.git\"\nauto_fix = \"pr\"            # 적지 않으면 [defaults]의 값\n\n[[projects]]\nname = \"demo-api\"\nscope = \"company\"\npath = \"~/work/demo-api\"\nhandoff = \"demo-service\"   # 회사 프로젝트만\n\n[[handoffs]]\nname = \"demo-service\"      # 이름만. 넣는 방법은 11단계\n";

    #[test]
    fn auto_fix_pr_passes_on_a_personal_project_and_in_defaults() {
        let text = format!(
            "[defaults]\nauto_fix = \"pr\"\n\n{}",
            proj("demo-blog", "personal", "auto_fix = \"pr\"")
        );
        toml::from_str::<Config>(&text).unwrap().validate().unwrap();
    }

    #[test]
    fn auto_fix_values_are_pr_alone_and_hold_the_default() {
        assert_eq!(AUTO_FIX_VALUES, ["pr"]);
        assert!(AUTO_FIX_VALUES.contains(&AUTO_FIX_DEFAULT));
    }

    #[test]
    fn auto_fix_merge_and_deploy_are_not_yet() {
        for v in ["merge", "deploy"] {
            assert_eq!(
                fix_error(&proj(
                    "demo-blog",
                    "personal",
                    &format!("auto_fix = \"{v}\"")
                )),
                format!(
                    "이 값은 아직 쓸 수 없습니다: auto_fix = \"{v}\" (머지와 반영은 뒤 단계에서 만듭니다)"
                )
            );
        }
    }

    #[test]
    fn auto_fix_with_any_other_value_is_unknown() {
        for v in ["off", "PR", " pr", ""] {
            // 적힌 글 그대로 견준다(다듬지 않는다).
            assert_eq!(
                fix_error(&proj(
                    "demo-blog",
                    "personal",
                    &format!("auto_fix = \"{v}\"")
                )),
                format!("모르는 값입니다: auto_fix = \"{v}\" (쓸 수 있는 값: pr)")
            );
        }
    }

    #[test]
    fn defaults_auto_fix_gets_the_same_value_check() {
        // 프로젝트가 하나도 없어도 본다.
        assert_eq!(
            fix_error("[defaults]\nauto_fix = \"merge\"\n"),
            NOT_YET_MERGE
        );
        assert_eq!(
            fix_error("[defaults]\nauto_fix = \"off\"\n"),
            "모르는 값입니다: auto_fix = \"off\" (쓸 수 있는 값: pr)"
        );
    }

    #[test]
    fn auto_fix_on_a_company_project_is_refused() {
        assert_eq!(
            fix_error(&proj("demo-api", "company", "auto_fix = \"pr\"")),
            COMPANY_API
        );
    }

    #[test]
    fn handoff_on_a_personal_project_is_refused() {
        assert_eq!(
            fix_error(&format!(
                "{HANDOFFS}\n{}",
                proj("demo-blog", "personal", "handoff = \"demo-service\"")
            )),
            "개인 프로젝트에는 넘길 곳을 적지 않습니다: demo-blog"
        );
    }

    #[test]
    fn a_handoff_that_is_not_registered_is_refused() {
        let api = proj("demo-api", "company", "handoff = \"demo-service\"");
        let want =
            "넘길 곳이 등록돼 있지 않습니다: demo-service (system-ops handoff add demo-service)";
        assert_eq!(fix_error(&api), want);
        // 대소문자만 다른 이름은 다른 이름이다.
        assert_eq!(
            fix_error(&format!("[[handoffs]]\nname = \"Demo-Service\"\n\n{api}")),
            want
        );
        toml::from_str::<Config>(&format!("{HANDOFFS}\n{api}"))
            .unwrap()
            .validate()
            .unwrap();
    }

    #[test]
    fn handoff_names_follow_the_project_name_rule() {
        for (name, want) in [
            ("", "넘길 곳 이름 \"\": 이름을 입력하세요"),
            ("  ", "넘길 곳 이름 \"  \": 이름을 입력하세요"),
            (
                "a/b",
                "넘길 곳 이름 \"a/b\": 이름에는 `/`와 `:`를 쓸 수 없습니다",
            ),
            (
                "a:b",
                "넘길 곳 이름 \"a:b\": 이름에는 `/`와 `:`를 쓸 수 없습니다",
            ),
            (
                ".",
                "넘길 곳 이름 \".\": 이름으로 `.`과 `..`은 쓸 수 없습니다",
            ),
        ] {
            assert_eq!(
                fix_error(&format!("[[handoffs]]\nname = \"{name}\"\n")),
                want
            );
        }
    }

    #[test]
    fn duplicate_handoff_names_are_refused() {
        assert_eq!(
            fix_error(&format!("{HANDOFFS}\n{HANDOFFS}")),
            "넘길 곳 이름이 중복됩니다: demo-service"
        );
    }

    #[test]
    fn a_project_caught_by_two_rows_gets_the_scope_text_first() {
        assert_eq!(
            fix_error(&proj("demo-api", "company", "auto_fix = \"merge\"")),
            COMPANY_API
        );
        assert_eq!(
            fix_error(&proj("demo-blog", "personal", "handoff = \"demo-none\"")),
            "개인 프로젝트에는 넘길 곳을 적지 않습니다: demo-blog"
        );
    }

    #[test]
    fn the_new_checks_run_after_the_project_checks_and_in_file_order() {
        let merge = proj("demo-blog", "personal", "auto_fix = \"merge\"");
        // 프로젝트 검사가 먼저
        assert_eq!(
            fix_error(&format!("{merge}\n{merge}")),
            "프로젝트 이름이 중복됩니다: demo-blog"
        );
        let unknown_device =
            "[[items]]\ndevice = \"demo-none\"\nkind = \"program\"\nname = \"node\"\n";
        // 항목 검사보다 먼저
        assert_eq!(
            fix_error(&format!("{merge}\n{unknown_device}")),
            NOT_YET_MERGE
        );
        let bad_handoff = "[[handoffs]]\nname = \"a/b\"\n";
        assert_eq!(
            fix_error(&format!(
                "[defaults]\nauto_fix = \"off\"\n\n{bad_handoff}\n{merge}"
            )),
            "모르는 값입니다: auto_fix = \"off\" (쓸 수 있는 값: pr)"
        );
        assert!(
            fix_error(&format!("{bad_handoff}\n{merge}")).starts_with("넘길 곳 이름 \"a/b\": ")
        );
        // 걸린 프로젝트가 둘이면 앞의 것
        let first = proj("demo-api", "company", "handoff = \"demo-none\"");
        assert_eq!(
            fix_error(&format!("{first}\n{merge}")),
            "넘길 곳이 등록돼 있지 않습니다: demo-none (system-ops handoff add demo-none)"
        );
    }

    #[test]
    fn a_config_with_bad_new_keys_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, proj("demo-blog", "personal", "auto_fix = \"merge\"")).unwrap();
        assert_eq!(
            Config::load(&path).unwrap().projects[0].auto_fix.as_deref(),
            Some("merge")
        );
        // Loaded는 Debug가 없어 unwrap_err를 쓰지 않는다.
        let err = Config::load_telling(&path).err().unwrap();
        assert_eq!(format!("{err:#}"), NOT_YET_MERGE);
    }

    #[test]
    fn a_handoffs_entry_without_a_name_fails_to_read() {
        assert!(toml::from_str::<Config>("[[handoffs]]\n").is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[[handoffs]]\n").unwrap();
        let err = Config::load(&path).unwrap_err();
        // 검사 오류가 아니다.
        assert!(
            format!("{err:#}").starts_with("설정 파일 형식이 올바르지 않습니다: "),
            "{err:#}"
        );
    }

    #[test]
    fn the_new_keys_survive_load_and_save() {
        let cfg = load_str(DESIGN_SAMPLE);
        assert_eq!(cfg.defaults.auto_fix.as_deref(), Some("pr"));
        assert_eq!(
            (
                cfg.projects[0].auto_fix.as_deref(),
                cfg.projects[0].handoff.as_deref()
            ),
            (Some("pr"), None)
        );
        assert_eq!(
            (
                cfg.projects[1].auto_fix.as_deref(),
                cfg.projects[1].handoff.as_deref()
            ),
            (None, Some("demo-service"))
        );
        assert_eq!(
            cfg.handoffs,
            [HandoffConfig {
                name: "demo-service".to_string()
            }]
        );
        let saved = save_to_string(&cfg);
        let again = load_str(&saved);
        assert_eq!(
            (&again.defaults, &again.projects, &again.handoffs),
            (&cfg.defaults, &cfg.projects, &cfg.handoffs)
        );
        let at = |needle: &str| {
            saved
                .find(needle)
                .unwrap_or_else(|| panic!("{needle}: {saved}"))
        };
        assert!(
            at("[defaults]") < at("[[projects]]") && at("[[projects]]") < at("[[handoffs]]"),
            "{saved}"
        );
    }

    #[test]
    fn a_config_without_the_new_keys_saves_the_same_text() {
        let text = format!(
            "{}\n{}",
            proj("demo-blog", "personal", "path = \"~/code/demo-blog\""),
            proj("demo-api", "company", "path = \"~/work/demo-api\"")
        );
        let saved = save_to_string(&load_str(&text));
        for key in ["auto_fix", "handoff", "defaults"] {
            assert!(!saved.contains(key), "{key}: {saved}");
        }
        assert_eq!(save_to_string(&load_str(&saved)), saved);
    }

    #[test]
    fn auto_fix_of_falls_back_to_defaults_then_pr() {
        // 값을 거르지 않으므로 지어낸 글로 차례만 본다.
        let cfg = load_str(&format!(
            "[defaults]\nauto_fix = \"demo-b\"\n\n{}\n{}",
            proj("demo-x", "personal", "auto_fix = \"demo-a\""),
            proj("demo-y", "personal", "")
        ));
        assert_eq!(
            (
                cfg.auto_fix_of(&cfg.projects[0]),
                cfg.auto_fix_of(&cfg.projects[1])
            ),
            ("demo-a", "demo-b")
        );
        let bare = load_str(&proj("demo-y", "personal", ""));
        assert_eq!(
            (bare.auto_fix_of(&bare.projects[0]), AUTO_FIX_DEFAULT),
            ("pr", "pr")
        );
    }

    // ---- 열쇠 파일(key) ----

    const BLOG_SSH: &str = "remote = \"git@example.com:demo/demo-blog.git\"";
    const KEY: &str = "~/.ssh/demo-blog-read";
    const NOT_FOR: &str = "열쇠 파일은 폴더 없이 등록한 개인 프로젝트에만 적습니다: demo-blog";
    const ON_HTTPS: &str = "https 주소에는 열쇠 파일을 적지 않습니다: demo-blog";
    const BAD_PATH: &str = "열쇠 파일의 경로가 맞지 않습니다: demo-blog (/ 나 ~/ 로 시작하고 영문자, 숫자, . _ - / 만 쓴 경로를 적습니다)";
    const DEFAULT_NAME: &str = "기본 이름의 열쇠 파일은 적을 수 없습니다: demo-blog (이 프로젝트만 읽는 열쇠를 따로 만듭니다)";

    // 프로젝트 demo-blog 하나를 검사 없이 읽고 key를 넣어 검사합니다. place는 remote·path 줄입니다.
    fn key_check(scope: &str, place: &str, key: &str) -> Result<(), String> {
        let mut cfg = toml::from_str::<Config>(&proj("demo-blog", scope, place)).unwrap();
        cfg.projects[0].key = Some(key.to_string());
        cfg.validate().map_err(|e| e.to_string())
    }

    fn refused(text: &str) -> Result<(), String> {
        Err(text.to_string())
    }

    #[test]
    fn key_is_kept_through_a_save_and_left_out_when_absent() {
        let cfg = load_str(&proj(
            "demo-blog",
            "personal",
            &format!("{BLOG_SSH}\nkey = \"{KEY}\""),
        ));
        assert_eq!(cfg.projects[0].key.as_deref(), Some(KEY));
        let saved = save_to_string(&cfg);
        assert!(saved.contains("key = \"~/.ssh/demo-blog-read\""), "{saved}"); // 적힌 글 그대로(~/를 풀지 않는다)
        assert_eq!(load_str(&saved).projects, cfg.projects);
        let bare = save_to_string(&load_str(&proj("demo-blog", "personal", BLOG_SSH)));
        assert!(!bare.contains("key ="), "{bare}");
    }

    #[test]
    fn a_key_on_a_company_or_folder_project_is_refused() {
        assert_eq!(key_check("company", BLOG_SSH, KEY), refused(NOT_FOR));
        assert_eq!(
            key_check(
                "personal",
                &format!("{BLOG_SSH}\npath = \"~/code/demo-blog\""),
                KEY
            ),
            refused(NOT_FOR)
        );
        assert_eq!(
            key_check("company", "path = \"~/work/demo-blog\"", KEY),
            refused(NOT_FOR)
        );
    }

    #[test]
    fn a_key_on_an_https_address_is_refused() {
        assert_eq!(
            key_check(
                "personal",
                "remote = \"https://example.com/demo/demo-blog.git\"",
                KEY
            ),
            refused(ON_HTTPS)
        );
    }

    #[test]
    fn a_key_path_outside_the_letters_is_refused() {
        let long = format!("~/{}", "a".repeat(299)); // 301자
        for key in [
            "demo-blog-read",
            ".ssh/demo-blog-read",
            "./demo-blog-read",
            "~demo/.ssh/k",
            "",
            "~/my key",
            "~/\"k\"",
            "~/'k'",
            "~/k%h",
            "~/열쇠",
            "~/k\n",
            "~/k\t",
            "~/k\u{7f}",
            "/opt/demo-home/.ssh/k\0",
            long.as_str(),
        ] {
            assert!(!key_path_ok(key), "{key:?}");
            assert_eq!(
                key_check("personal", BLOG_SSH, key),
                refused(BAD_PATH),
                "{key:?}"
            );
        }
    }

    #[test]
    fn a_default_key_file_name_is_refused() {
        assert_eq!(
            DEFAULT_KEY_NAMES,
            [
                "id_rsa",
                "id_ecdsa",
                "id_ecdsa_sk",
                "id_ed25519",
                "id_ed25519_sk",
                "id_xmss",
                "id_dsa"
            ]
        );
        for name in DEFAULT_KEY_NAMES {
            for key in [
                format!("~/.ssh/{name}"),
                format!("/opt/demo-home/.ssh/{name}"),
            ] {
                assert_eq!(
                    key_check("personal", BLOG_SSH, &key),
                    refused(DEFAULT_NAME),
                    "{key}"
                );
            }
        }
        assert_eq!(
            key_check("personal", BLOG_SSH, "~/.ssh/ID_ED25519"),
            refused(DEFAULT_NAME)
        ); // 대소문자를 가리지 않는 파일 시스템에서 같은 파일
        for key in [
            "~/.ssh/id_ed25519.pub",
            "~/.ssh/id_ed25519-demo",
            "~/.ssh/id_rsa/demo",
        ] {
            assert_eq!(key_check("personal", BLOG_SSH, key), Ok(()), "{key}");
        }
    }

    #[test]
    fn a_proper_key_passes_and_the_file_need_not_exist() {
        // 파일이 있는지는 받아 올 때 본다
        let longest = format!("~/{}", "a".repeat(298)); // 300자
        for key in [
            KEY,
            "/opt/demo-home/.ssh/demo-blog-read",
            "~/.ssh/Demo_Blog.read-2",
            longest.as_str(),
        ] {
            assert_eq!(key_check("personal", BLOG_SSH, key), Ok(()), "{key}");
        }
        assert_eq!(
            key_check(
                "personal",
                "remote = \"ssh://git@example.com:2222/demo/demo-blog.git\"",
                KEY
            ),
            Ok(())
        );
    }

    #[test]
    fn the_key_checks_run_in_the_table_order() {
        let https = "remote = \"https://example.com/demo/demo-blog.git\"";
        assert_eq!(
            key_check("company", https, "~/.ssh x/id_rsa"),
            refused(NOT_FOR)
        ); // 네 줄 모두에 걸린다
        assert_eq!(
            key_check("personal", https, "~/.ssh x/id_rsa"),
            refused(ON_HTTPS)
        );
        assert_eq!(
            key_check("personal", BLOG_SSH, "~/.ssh x/id_rsa"),
            refused(BAD_PATH)
        );
        // 프로젝트는 설정의 차례: 앞의 것이 넷째 줄에, 뒤의 것이 첫 줄에 걸리면 앞의 것의 글이다.
        let first = proj(
            "demo-blog",
            "personal",
            &format!("{BLOG_SSH}\nkey = \"~/.ssh/id_rsa\""),
        );
        let second = proj(
            "demo-api",
            "company",
            "path = \"~/work/demo-api\"\nkey = \"~/.ssh/demo-api-read\"",
        );
        assert_eq!(fix_error(&format!("{first}\n{second}")), DEFAULT_NAME);
        let dup = proj(
            "demo-blog",
            "company",
            &format!("{BLOG_SSH}\nkey = \"{KEY}\""),
        ); // 지금의 검사가 먼저다
        assert_eq!(
            fix_error(&format!("{dup}\n{dup}")),
            "프로젝트 이름이 중복됩니다: demo-blog"
        );
    }

    #[test]
    fn config_version_stays_1_and_an_old_config_reads_as_before() {
        assert_eq!(CONFIG_VERSION, 1);
        let cfg = load_str(&format!(
            "{}\n{}",
            proj("demo-blog", "personal", BLOG_SSH),
            proj("demo-api", "company", "path = \"~/work/demo-api\"")
        ));
        assert!(cfg.projects.iter().all(|p| p.key.is_none()));
        cfg.validate().unwrap();
        let saved = save_to_string(&cfg);
        assert!(
            saved.starts_with("config_version = 1\n") && !saved.contains("key ="),
            "{saved}"
        );
        assert_eq!(save_to_string(&load_str(&saved)), saved);
    }

    #[test]
    fn copy_projects_are_the_unblocked_personal_folderless_remote_ones() {
        let text = format!(
            "[identity]\npersonal_github_logins = [\"demo\"]\n\n{}\n{}\n{}\n{}\n{}\n{}",
            proj("demo-blog", "personal", BLOG_SSH),
            proj(
                "demo-api",
                "company",
                "remote = \"https://example.com/demo-corp/demo-api.git\""
            ),
            proj(
                "demo-notes",
                "personal",
                "remote = \"git@example.com:demo/demo-notes.git\"\npath = \"~/code/demo-notes\""
            ),
            proj("demo-lib", "personal", ""), // 원격도 폴더도 없음(손으로 적은 것)
            proj(
                "demo-other",
                "personal",
                "remote = \"git@example.com:acme/demo-other.git\""
            ), // 주인이 목록에 없어 막힘
            proj(
                "demo-site",
                "personal",
                "remote = \"https://example.com/demo/demo-site.git\""
            )
        );
        let cfg = load_str(&text);
        let names: Vec<&str> = cfg
            .copy_projects()
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(names, ["demo-blog", "demo-site"]); // 설정의 차례
        assert!(
            load_str(&proj("demo-blog", "personal", BLOG_SSH))
                .copy_projects()
                .is_empty()
        ); // 개인 계정 목록이 비면 막힌다
    }

    // ---- [[accepted]] ----

    fn accepted_error(toml_text: &str) -> ConfigError {
        let cfg: Config = toml::from_str(toml_text).unwrap();
        cfg.validate().unwrap_err()
    }

    #[test]
    fn accepted_roundtrip() {
        let text = r#"
[[accepted]]
id = "vuln.package:demo/app/npm/left-pad"
reason = "곧 교체 예정"
until = 2026-12-31

[[accepted]]
id = "server.disk"
"#;
        let cfg: Config = toml::from_str(text).unwrap();
        assert_eq!(cfg.accepted.len(), 2);
        assert_eq!(cfg.accepted[0].id, "vuln.package:demo/app/npm/left-pad");
        assert_eq!(cfg.accepted[0].reason, "곧 교체 예정");
        assert_eq!(
            cfg.accepted[0].until,
            chrono::NaiveDate::from_ymd_opt(2026, 12, 31)
        );
        assert_eq!(cfg.accepted[1].reason, "");
        assert_eq!(cfg.accepted[1].until, None);
        cfg.validate().unwrap();

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        cfg.save(&file).unwrap();
        let saved = std::fs::read_to_string(&file).unwrap();
        // 날짜는 TOML 날짜로 다시 써집니다.
        assert!(saved.contains("until = 2026-12-31"), "{saved}");
        assert_eq!(Config::load(&file).unwrap(), cfg);
    }

    #[test]
    fn accepted_until_also_accepts_quoted_iso_string() {
        let cfg: Config =
            toml::from_str("[[accepted]]\nid = \"a\"\nuntil = \"2026-12-31\"\n").unwrap();
        assert_eq!(
            cfg.accepted[0].until,
            chrono::NaiveDate::from_ymd_opt(2026, 12, 31)
        );
        let bad = toml::from_str::<Config>("[[accepted]]\nid = \"a\"\nuntil = \"내일\"\n");
        assert!(bad.is_err());
    }

    #[test]
    fn accepted_empty_id_is_rejected() {
        for id in ["", "   ", "\t"] {
            let mut cfg = Config::default();
            cfg.accepted.push(AcceptedItem {
                id: id.to_string(),
                reason: String::new(),
                until: None,
            });
            let err = cfg.validate().unwrap_err();
            assert!(matches!(err, ConfigError::EmptyAcceptedId), "{id:?}: {err}");
            assert_eq!(err.to_string(), "수용 목록의 id 가 비어 있습니다");
        }
    }

    #[test]
    fn accepted_duplicate_id_is_rejected() {
        let err = accepted_error(
            "[[accepted]]\nid = \"server.disk\"\n\n[[accepted]]\nid = \"server.disk\"\nreason = \"x\"\n",
        );
        assert!(
            matches!(&err, ConfigError::DuplicateAcceptedId(id) if id == "server.disk"),
            "{err}"
        );
        assert_eq!(err.to_string(), "server.disk: 수용 목록 id 가 겹칩니다");
    }

    // 뺀 [remote] 항목이 설정에 남아 있어도(예전 검사에 걸리던 값이어도) 읽기와 검사가 멈추지 않고, 저장하면 사라집니다.
    #[test]
    fn leftover_remote_section_is_ignored() {
        let text = "[remote]\nhost = \"-oProxyCommand=x\"\nupload_key = \"relative/key\"\n";
        let cfg: Config = toml::from_str(text).unwrap();
        cfg.validate().unwrap();
        assert!(!toml::to_string(&cfg).unwrap().contains("remote"));
    }

    // 뺀 [linear]·sources.linear 가 남아 있어도(예전 검사에 걸리던 값이어도) 멈추지 않고, 저장하면 사라집니다.
    // 수용 목록은 그대로 읽고, 검사하고, 저장합니다.
    #[test]
    fn leftover_linear_section_is_ignored_and_accepted_is_still_checked() {
        let text = "[linear]\nenabled = true\nmax_create = 0\n\n[sources]\nlinear = \"http://127.0.0.1:9\"\n\n[[accepted]]\nid = \"a\"\n";
        let cfg: Config = toml::from_str(text).unwrap();
        cfg.validate().unwrap();
        let saved = toml::to_string(&cfg).unwrap();
        assert!(!saved.contains("linear"), "{saved}");
        assert!(saved.contains("[[accepted]]"), "{saved}");

        let dup: Config =
            toml::from_str("[[accepted]]\nid = \"a\"\n\n[[accepted]]\nid = \"a\"\n").unwrap();
        assert!(matches!(dup.validate(), Err(ConfigError::DuplicateAcceptedId(id)) if id == "a"));
    }

    // 그룹의 tracker 는 뺀 항목입니다. 예전에는 막던 조합이 남아 있어도 읽고 검사하고, 저장하면 사라집니다.
    #[test]
    fn leftover_group_tracker_is_ignored() {
        let text = "[[groups]]\nname = \"w\"\npath = \"/srv/w\"\nscope = \"company\"\ntracker = \"linear\"\n";
        let cfg = load_str(text);
        cfg.validate().unwrap();
        assert!(!save_to_string(&cfg).contains("tracker"));
    }

    // ---- 옛 모양에서 옮기기 ----

    // 저장할 때와 같은 글로 바꿉니다.
    fn save_to_string(cfg: &Config) -> String {
        cfg.to_text().unwrap()
    }

    const OLD: &str = r#"
[[groups]]
name = "mine"
path = "~/code"
scope = "personal"
exclude = ["archive"]
tracker = "linear"

[[groups]]
name = "work"
path = "~/work"
scope = "company"

[[projects]]
group = "mine"
project = "demo-api"
kind = "service"

[[accepted]]
id = "vuln.package:mine/demo-api/npm/lodash"
reason = "demo"
"#;

    #[test]
    fn old_groups_become_scan_folders_and_nothing_is_registered() {
        let cfg = load_str(OLD);
        assert!(cfg.projects.is_empty());
        assert_eq!(cfg.suggest.roots, ["~/code", "~/work"]);
        assert_eq!(cfg.suggest.hidden, ["~/code/archive"]);
        assert_eq!(cfg.notices.len(), 3);
    }

    #[test]
    fn loading_an_old_file_twice_without_saving_gives_the_same_result() {
        assert_eq!(load_str(OLD), load_str(OLD));
    }

    #[test]
    fn saving_writes_the_new_shape_and_keeps_every_folder() {
        let text = save_to_string(&load_str(OLD));
        assert!(!text.contains("[[groups]]") && text.contains("[suggest]"));
        let again = load_str(&text);
        assert_eq!(again.suggest, load_str(OLD).suggest);
        assert!(again.notices.iter().all(|n| !n.contains("옛 그룹")));
    }

    #[test]
    fn old_and_new_entries_in_one_file_both_load() {
        let mixed = format!(
            "{OLD}\n[[projects]]\nname = \"blog\"\nscope = \"company\"\npath = \"~/code/blog\"\n"
        );
        assert_eq!(load_str(&mixed).projects.len(), 1);
    }

    #[test]
    fn a_hand_edited_personal_project_with_a_foreign_owner_is_blocked_not_fatal() {
        let cfg = load_str(
            "[identity]\npersonal_github_logins = [\"demo\"]\n[[projects]]\nname = \"x\"\nscope = \"personal\"\nremote = \"git@example.com:acme/x.git\"\npath = \"~/code/x\"\n",
        );
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.blocked().len(), 1);
    }

    // 안내 글은 브리프에 적힌 그대로입니다. 같은 폴더를 두 그룹이 써도 훑을 폴더에는 한 번만 들어갑니다.
    #[test]
    fn old_shape_notices_say_how_many_and_folders_are_not_repeated() {
        let cfg = load_str(&format!(
            "{OLD}\n[[groups]]\nname = \"again\"\npath = \"~/code\"\nscope = \"company\"\nexclude = [\"archive\", \"tmp\"]\n"
        ));
        assert_eq!(cfg.suggest.roots, ["~/code", "~/work"]);
        assert_eq!(cfg.suggest.hidden, ["~/code/archive", "~/code/tmp"]);
        assert_eq!(
            cfg.notices,
            [
                "옛 그룹 3개의 폴더를 훑을 폴더로 옮겼습니다. 등록한 프로젝트는 0개에서 시작합니다. 추천에서 골라 등록하세요",
                "옛 종류 지정 1개는 옮기지 않았습니다. 등록할 때 종류를 다시 적으세요",
                "수용 항목 1개가 옛 모양입니다. 새 결과 이름과 맞지 않습니다",
            ]
        );
        // 수용 항목은 그대로 남습니다.
        assert_eq!(cfg.accepted.len(), 1);
        // 새 모양만 있는 설정에는 안내가 없습니다.
        assert!(
            load_str("[[accepted]]\nid = \"vuln.package:demo/npm/x\"\n")
                .notices
                .is_empty()
        );
    }

    // 파일에서 읽어도 같은 결과이고, 읽기만 해서는 파일이 바뀌지 않습니다.
    #[test]
    fn loading_an_old_file_does_not_rewrite_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, OLD).unwrap();
        assert_eq!(Config::load(&file).unwrap(), load_str(OLD));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), OLD);
    }

    // 프로젝트 이름은 하나뿐이고 `/`·`:`를 쓸 수 없으며, 폴더는 절대 경로나 `~/…`여야 합니다.
    #[test]
    fn project_entries_are_checked_for_names_and_folders() {
        let project = |name: &str, path: &str| {
            format!("[[projects]]\nname = \"{name}\"\nscope = \"company\"\npath = \"{path}\"\n")
        };
        let err = load_str(&format!("{}{}", project("a", "~/a"), project("a", "~/b")))
            .validate()
            .unwrap_err();
        assert_eq!(err.to_string(), "프로젝트 이름이 중복됩니다: a");
        let err = load_str(&project("a/b", "~/a")).validate().unwrap_err();
        assert_eq!(
            err.to_string(),
            "프로젝트 이름 \"a/b\": 이름에는 `/`와 `:`를 쓸 수 없습니다"
        );
        let err = load_str(&project("a", "code/a")).validate().unwrap_err();
        assert_eq!(
            err.to_string(),
            "a: 프로젝트 폴더는 절대 경로(/…) 또는 ~/… 여야 합니다"
        );
        assert!(
            load_str(&project("데모 블로그", "/srv/demo"))
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn projects_and_scan_folders_roundtrip_and_are_not_written_when_empty() {
        let text = save_to_string(&Config::default());
        assert!(
            !text.contains("projects") && !text.contains("suggest"),
            "{text}"
        );
        let cfg = load_str(
            "[[projects]]\nname = \"blog\"\nscope = \"personal\"\nremote = \"git@example.com:demo/blog.git\"\nsubdir = \"web\"\npath = \"~/code/blog/web\"\nkind = \"service\"\n[suggest]\nroots = [\"~/code\"]\nhidden = [\"~/code/old\"]\n",
        );
        assert_eq!(cfg.projects[0].kind, Some(ProjectKind::Service));
        assert_eq!(load_str(&save_to_string(&cfg)), cfg);
    }

    // 옛 신원 칸(메일 목록)은 읽을 때 무시하고, 저장하면 남지 않습니다.
    #[test]
    fn old_identity_mail_keys_are_ignored() {
        let cfg = load_str(
            "[identity]\npersonal_emails = [\"me@personal.example\"]\npersonal_github_logins = [\"demo\"]\ncompany_email_patterns = [\"@corp.example\"]\n",
        );
        assert_eq!(cfg.identity.personal_github_logins, ["demo"]);
        let text = save_to_string(&cfg);
        assert!(!text.contains("email"), "{text}");
    }

    const OLD_IDENTITY_NOTICE: &str = "[identity]의 personal_emails·company_email_patterns는 더 쓰지 않습니다. 다음에 저장할 때 지워집니다";

    // 옛 신원 칸이 있으면 더 쓰지 않는다고 알립니다. 둘 중 하나만 있어도 알리고, 두 번 읽어도 결과가 같습니다.
    // 저장한 뒤 다시 읽거나, 처음부터 그 칸이 없는 설정에는 이 안내가 없습니다.
    #[test]
    fn old_identity_mail_keys_get_a_notice() {
        for text in [
            "[identity]\npersonal_emails = [\"me@personal.example\"]\npersonal_github_logins = [\"demo\"]\ncompany_email_patterns = [\"@corp.example\"]\n",
            "[identity]\npersonal_emails = [\"me@personal.example\"]\n",
            "[identity]\ncompany_email_patterns = [\"@corp.example\"]\n",
        ] {
            let cfg = load_str(text);
            assert_eq!(cfg.notices, [OLD_IDENTITY_NOTICE], "{text}");
            assert_eq!(load_str(text), cfg, "{text}");
            assert!(load_str(&save_to_string(&cfg)).notices.is_empty(), "{text}");
        }
        assert!(
            load_str("[identity]\npersonal_github_logins = [\"demo\"]\n")
                .notices
                .is_empty()
        );
        assert!(load_str("").notices.is_empty());
    }

    const OLD_SERVER_NOTICE: &str = "[server]는 더 쓰지 않습니다. 다음에 저장할 때 지워집니다";
    const OLD_GITHUB_NOTICE: &str = "[github]는 더 쓰지 않습니다. 다음에 저장할 때 지워집니다";
    const OLD_BOTH_NOTICE: &str =
        "[server]·[github]는 더 쓰지 않습니다. 다음에 저장할 때 지워집니다";

    // 글(TOML)의 맨 위에 server나 github 키가 있는지입니다.
    fn has_old_tables(text: &str) -> bool {
        let table: toml::Table = toml::from_str(text).unwrap();
        table.contains_key("server") || table.contains_key("github")
    }

    // 맨 위에 server나 github 키가 있으면 더 쓰지 않는다고 한 줄로 알립니다. 값이 표가 아니어도, 안이 비어 있어도,
    // 그 아래의 표만 있어도 있는 것입니다. 두 번 읽어도 결과가 같고, 저장한 글에는 두 키가 없어 다시 읽으면 안내가 없습니다.
    // 두 키가 없는 설정에는 이 안내가 없습니다. 같은 낱말이 맨 위가 아닌 곳에 있는 것은 세지 않습니다.
    #[test]
    fn old_server_and_github_tables_get_one_notice_and_are_dropped_on_save() {
        for (text, notice) in [
            (
                "[server]\nscan_dirs = [\"~/demo-apps\"]\n",
                OLD_SERVER_NOTICE,
            ),
            ("[github]\nowner = \"demo-owner\"\n", OLD_GITHUB_NOTICE),
            (
                "[server]\nscan_dirs = [\"~/demo-apps\"]\n\n[github]\nowner = \"demo-owner\"\n",
                OLD_BOTH_NOTICE,
            ),
            (
                "[github]\nowner = \"demo-owner\"\n\n[server]\nscan_dirs = [\"~/demo-apps\"]\n",
                OLD_BOTH_NOTICE,
            ),
            ("[server]\n", OLD_SERVER_NOTICE),
            ("[github]\n", OLD_GITHUB_NOTICE),
            ("[server]\n[github]\n", OLD_BOTH_NOTICE),
            ("server = 3\n", OLD_SERVER_NOTICE),
            (
                "[[server.projects]]\nname = \"demo-blog\"\ncontainers = [\"demo-blog\"]\n",
                OLD_SERVER_NOTICE,
            ),
            (
                "[server.tools]\npm2 = \"/opt/demo/bin/pm2\"\n",
                OLD_SERVER_NOTICE,
            ),
        ] {
            let cfg = load_str(text);
            assert_eq!(cfg.notices, [notice], "{text}");
            assert_eq!(load_str(text), cfg, "{text}");
            let saved = save_to_string(&cfg);
            assert!(!has_old_tables(&saved), "{text}: {saved}");
            assert!(load_str(&saved).notices.is_empty(), "{text}");
        }
        for text in [
            "",
            "[identity]\npersonal_github_logins = [\"demo\"]\n",
            "[[devices]]\nname = \"demo-home\"\nkind = \"server\"\nscope = \"personal\"\n\n[[items]]\ndevice = \"demo-home\"\nkind = \"program\"\nname = \"demo-cli\"\nsource = \"github:demo/demo-cli\"\n\n[sources]\ngithub_api = \"http://127.0.0.1:9\"\n",
            // 두 키가 꼭 그 이름으로, 맨 위가 아니라 표 안에 있습니다.
            "[identity]\npersonal_github_logins = [\"demo\"]\nserver = \"demo\"\ngithub = \"demo\"\n",
        ] {
            let cfg = load_str(text);
            assert!(cfg.notices.is_empty(), "{text}: {:?}", cfg.notices);
        }
    }

    // 더 쓰지 않는 두 표의 값은 검사하지 않습니다. 예전에 검사에서 멈추던 값이나 타입이 틀린 값이 있어도 읽기와 검사가
    // 멈추지 않고, 안내는 같은 한 줄이며, 저장한 글에는 두 표가 없습니다. 두 표와 상관없는 검사는 그대로 멈춥니다.
    #[test]
    fn values_in_the_old_tables_are_not_checked() {
        for (text, notice) in [
            // 예전에 검사에서 멈추던 값입니다.
            (
                "[[server.projects]]\nname = \"demo-blog\"\npath = \"/etc/demo-blog\"\n",
                OLD_SERVER_NOTICE,
            ),
            (
                "[[server.projects]]\nname = \"demo-blog\"\nrepos = [\"demo owner/demo-blog\"]\n",
                OLD_SERVER_NOTICE,
            ),
            ("[server]\nignore_github = [\"demo\"]\n", OLD_SERVER_NOTICE),
            (
                "[[server.auto_update_allow]]\nname = \"demo-cli\"\npath = \"bin/demo-cli\"\n",
                OLD_SERVER_NOTICE,
            ),
            (
                "[[server.auto_update_allow]]\nname = \"demo-cli\"\npath = \"~/bin/demo-cli\"\n\n[[server.auto_update_allow]]\nname = \"demo-cli\"\npath = \"~/bin/demo-cli\"\n",
                OLD_SERVER_NOTICE,
            ),
            ("[github]\ntoken_file = \"demo-token\"\n", OLD_GITHUB_NOTICE),
            // 타입이 틀린 값입니다.
            ("server = 3\n", OLD_SERVER_NOTICE),
            ("github = \"demo\"\n", OLD_GITHUB_NOTICE),
            ("[server]\nauto_update = \"yes\"\n", OLD_SERVER_NOTICE),
            (
                "[[server.projects]]\ncontainers = [\"demo-blog\"]\n",
                OLD_SERVER_NOTICE,
            ),
            ("[github]\ntoken_file = 3\n", OLD_GITHUB_NOTICE),
            (
                "[[server]]\nname = \"demo-blog\"\n\n[[github]]\nowner = \"demo-owner\"\n",
                OLD_BOTH_NOTICE,
            ),
        ] {
            let cfg = load_str(text);
            cfg.validate().unwrap();
            assert_eq!(cfg.notices, [notice], "{text}");
            let saved = save_to_string(&cfg);
            assert!(!has_old_tables(&saved), "{text}: {saved}");
            assert!(load_str(&saved).notices.is_empty(), "{text}");
        }
        // 짝: 두 표와 상관없는 검사는 그대로 멈춥니다. 안내는 그때도 한 줄입니다.
        let cfg = load_str(
            "[[server.projects]]\nname = \"demo-blog\"\npath = \"/etc/demo-blog\"\n\n[[accepted]]\nid = \"demo-id\"\n\n[[accepted]]\nid = \"demo-id\"\n",
        );
        assert_eq!(cfg.notices, [OLD_SERVER_NOTICE]);
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(&err, ConfigError::DuplicateAcceptedId(id) if id == "demo-id"),
            "{err}"
        );
        assert_eq!(err.to_string(), "demo-id: 수용 목록 id 가 겹칩니다");
    }

    // 다른 안내와 함께 있을 때의 자리입니다. 이 장비 표시, 옛 그룹, 옛 종류 지정, 옛 모양의 수용 항목, [identity]의 옛 칸
    // 다음이고, 항목을 옮긴 안내보다 앞입니다. 저장하면 저장으로 사라지는 것만 사라집니다.
    #[test]
    fn the_old_table_notice_keeps_its_place_among_the_other_notices() {
        let text = r#"
[identity]
personal_emails = ["me@personal.example"]

[[groups]]
name = "demo-group"
path = "~/code"
scope = "personal"

[[projects]]
group = "demo-group"
project = "demo-api"
kind = "service"

[[accepted]]
id = "vuln.package:demo-group/demo-api/npm/lodash"

[[accepted]]
id = "plugin.dirty:demo-tools"

[server]
scan_dirs = ["~/demo-apps"]

[github]
owner = "demo-owner"

[device]
programs = ["demo-cli"]
"#;
        let mark = "이 장비 표시가 등록하지 않은 장비를 가리킵니다: demo-gone. `system-ops device this <이름>`으로 다시 정하세요";
        let old_plugin_id =
            "수용 항목 1개가 옛 플러그인 결과 이름입니다. 새 결과 이름과 맞지 않습니다";
        let cfg = load_on(text, Some("demo-gone"));
        assert_eq!(
            cfg.notices,
            [
                mark,
                "옛 그룹 1개의 폴더를 훑을 폴더로 옮겼습니다. 등록한 프로젝트는 0개에서 시작합니다. 추천에서 골라 등록하세요",
                "옛 종류 지정 1개는 옮기지 않았습니다. 등록할 때 종류를 다시 적으세요",
                "수용 항목 1개가 옛 모양입니다. 새 결과 이름과 맞지 않습니다",
                OLD_IDENTITY_NOTICE,
                OLD_BOTH_NOTICE,
                "[device] programs의 프로그램 1개를 등록한 프로그램으로 옮겼습니다",
                old_plugin_id,
                REGISTER_FROM_SUGGESTIONS,
            ]
        );
        // 저장하면 옛 모양과 두 표가 사라지고, 저장으로 사라지지 않는 안내 둘만 남습니다.
        let saved = save_to_string(&cfg);
        assert!(!has_old_tables(&saved), "{saved}");
        assert_eq!(
            load_on(&saved, Some("demo-gone")).notices,
            [mark, old_plugin_id]
        );
    }

    // ---- [[devices]] ----

    const DEVICES: &str = r#"
[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"

[[devices]]
name = "demo-home"
kind = "server"
scope = "personal"

[[projects]]
name = "demo-blog"
scope = "personal"
path = "~/code/demo-blog"
deployed = "demo-home"
"#;

    #[test]
    fn a_config_without_devices_still_loads_and_saves_no_device_keys() {
        let cfg = load_str("[[projects]]\nname = \"a\"\nscope = \"company\"\npath = \"~/a\"\n");
        assert!(cfg.devices.is_empty());
        assert_eq!(cfg.this_device, None);
        assert_eq!(cfg.projects[0].deployed, None);
        cfg.validate().unwrap();
        let text = toml::to_string(&cfg).unwrap();
        assert!(
            !text.contains("devices") && !text.contains("deployed"),
            "{text}"
        );
    }

    #[test]
    fn devices_and_deployed_round_trip_and_the_mark_stays_out_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, DEVICES).unwrap();
        crate::devices::write_marker(&path, "demo-mac").unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(
            cfg.this_device().map(|d| (d.name.as_str(), d.scope)),
            Some(("demo-mac", Scope::Company))
        );
        assert_eq!(cfg.projects[0].deployed.as_deref(), Some("demo-home"));
        cfg.validate().unwrap();
        cfg.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("this"), "{saved}");
        assert_eq!(Config::load(&path).unwrap(), cfg);
    }

    #[test]
    fn a_mark_naming_an_unregistered_device_is_dropped_with_a_notice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, DEVICES).unwrap();
        crate::devices::write_marker(&path, "gone").unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.this_device, None);
        assert!(cfg.this_device().is_none());
        assert!(
            cfg.notices
                .iter()
                .any(|n| n.contains("이 장비 표시가 등록하지 않은 장비를 가리킵니다: gone")),
            "{:?}",
            cfg.notices
        );
    }

    use crate::{devices as dv, machine::testing as mt};

    const GONE_LINE: &str = "이 장비 표시가 등록하지 않은 장비를 가리킵니다: gone. `system-ops device this <이름>`으로 다시 정하세요";

    // DEVICES를 쓴 임시 설정과 demo-mac으로 묶은 표시
    fn marked() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, DEVICES).unwrap();
        dv::write_marker(&path, "demo-mac").unwrap();
        (dir, path)
    }

    // 묶음 파일 지우기
    fn unbind(path: &Path) {
        std::fs::remove_file(dv::bound_path(path)).unwrap();
    }

    // 표시에 관한 안내 줄들
    fn marker_lines(cfg: &Config) -> Vec<&str> {
        cfg.notices
            .iter()
            .map(String::as_str)
            .filter(|n| n.contains("이 장비 표시"))
            .collect()
    }

    #[test]
    fn settle_keeps_this_device_when_unbound_and_adds_the_guide_line() {
        let (_dir, path) = marked();
        unbind(&path);
        let cfg = Config::load(&path).unwrap();
        assert_eq!(
            (
                cfg.this_device().map(|d| d.name.as_str()),
                marker_lines(&cfg)
            ),
            (Some("demo-mac"), vec![dv::UNBOUND_TEXT])
        );
    }

    #[test]
    fn settle_hides_this_device_on_a_mismatch_and_adds_the_warning() {
        let (_dir, path) = marked();
        mt::set(&path, Some(mt::OTHER));
        let cfg = Config::load(&path).unwrap();
        assert_eq!(
            (
                cfg.this_device().is_none(),
                cfg.this_device.as_deref(),
                marker_lines(&cfg)
            ),
            (true, None, vec![dv::MISMATCH_TEXT])
        );
    }

    #[test]
    fn settle_keeps_this_device_when_unverified_and_adds_the_warning() {
        let (_dir, path) = marked();
        mt::set(&path, None);
        let cfg = Config::load(&path).unwrap();
        assert_eq!(
            (
                cfg.this_device().map(|d| d.name.as_str()),
                marker_lines(&cfg)
            ),
            (Some("demo-mac"), vec![dv::UNVERIFIED_TEXT])
        );
    }

    #[test]
    fn a_bound_or_absent_marker_adds_no_line() {
        let (_dir, path) = marked();
        let bound = Config::load(&path).unwrap();
        std::fs::remove_file(dv::marker_path(&path)).unwrap();
        // 표시가 없으면 묶음 파일이 남아 있어도 없음이다.
        let absent = Config::load(&path).unwrap();
        assert_eq!(
            (
                bound.this_device.as_deref(),
                marker_lines(&bound).len(),
                absent.this_device.as_deref(),
                marker_lines(&absent).len()
            ),
            (Some("demo-mac"), 0, None, 0)
        );
    }

    #[test]
    fn settle_says_one_line_about_the_marker() {
        let (_dir, path) = marked();
        let lines = |path: &Path| {
            let cfg = Config::load(path).unwrap();
            (
                cfg.this_device.clone(),
                marker_lines(&cfg)
                    .into_iter()
                    .map(str::to_string)
                    .collect::<Vec<_>>(),
            )
        };
        // 등록하지 않은 이름이면서 묶이지 않음: 지금의 글 하나
        dv::write_marker_only(&path, "gone").unwrap();
        unbind(&path);
        assert_eq!(lines(&path), (None, vec![GONE_LINE.to_string()]));
        // 묶인 기계에서 이름만 등록하지 않은 것으로 바꿔 적음: 어긋남의 글 하나
        dv::write_marker(&path, "demo-mac").unwrap();
        dv::write_marker_only(&path, "gone").unwrap();
        assert_eq!(lines(&path), (None, vec![dv::MISMATCH_TEXT.to_string()]));
        // 읽지 못한 표시: 묶음 파일이 있어도 지금의 글 하나
        std::fs::write(dv::marker_path(&path), b"demo-\xff\xfe\n").unwrap();
        assert_eq!(
            lines(&path),
            (
                None,
                vec![
                    "이 장비 표시 파일을 읽지 못했습니다. `system-ops device this <이름>`으로 다시 정하세요"
                        .to_string()
                ]
            )
        );
    }

    #[test]
    fn settle_with_a_given_mark_takes_it_as_is() {
        let (_dir, path) = marked();
        // 어긋난 표시 위에서 장비 명령이 남길 이름을 준다.
        mt::set(&path, Some(mt::OTHER));
        let read = Config::load_unsettled(&path).unwrap();
        let state = read.mark();
        let cfg = read.settle(Some("demo-home"));
        assert_eq!(
            (state, cfg.this_device.as_deref(), marker_lines(&cfg).len()),
            (dv::MarkState::Mismatch, Some("demo-home"), 0)
        );
        // 등록하지 않은 이름은 지금의 글이다.
        let cfg = Config::load_unsettled(&path).unwrap().settle(Some("gone"));
        assert_eq!(
            (cfg.this_device.as_deref(), marker_lines(&cfg)),
            (None, vec![GONE_LINE])
        );
    }

    #[test]
    fn load_telling_carries_the_mark_state() {
        let (_dir, path) = marked();
        let mac = || Some("demo-mac".to_string());
        let told = |path: &Path| {
            let l = Config::load_telling(path).unwrap();
            (
                l.mark,
                l.marker_unreadable,
                l.file_missing,
                l.cfg.this_device,
            )
        };
        // 묶임 → 확인 못 함 → 어긋남 → 묶이지 않음 → 없음. 뒤의 둘(읽지 못한 표시, 없는 설정 파일)은 다섯 밖이고 상태는 없음으로 온다.
        let mut seen = vec![told(&path)];
        mt::set(&path, None);
        seen.push(told(&path));
        mt::set(&path, Some(mt::OTHER));
        seen.push(told(&path));
        unbind(&path);
        seen.push(told(&path));
        std::fs::remove_file(dv::marker_path(&path)).unwrap();
        seen.push(told(&path));
        std::fs::create_dir(dv::marker_path(&path)).unwrap();
        seen.push(told(&path));
        std::fs::remove_file(&path).unwrap();
        seen.push(told(&path));
        assert_eq!(
            seen,
            [
                (dv::MarkState::Bound, false, false, mac()),
                (dv::MarkState::Unverified, false, false, mac()),
                (dv::MarkState::Mismatch, false, false, None),
                (dv::MarkState::Unbound, false, false, mac()),
                (dv::MarkState::Absent, false, false, None),
                (dv::MarkState::Absent, true, false, None),
                (dv::MarkState::Absent, false, true, None)
            ]
        );
    }

    // 읽을 수 없는 표시 파일(UTF-8이 아님)도 멈추지 않습니다. 적혀 있지 않은 것으로 보고 안내만 남깁니다.
    #[test]
    fn an_unreadable_mark_is_treated_as_not_set_with_a_notice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, DEVICES).unwrap();
        std::fs::write(crate::devices::marker_path(&path), b"demo-\xff\xfe\n").unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.this_device, None);
        assert!(cfg.this_device().is_none());
        assert_eq!(
            cfg.notices,
            [
                "이 장비 표시 파일을 읽지 못했습니다. `system-ops device this <이름>`으로 다시 정하세요"
            ]
        );
    }

    #[test]
    fn validate_rejects_bad_device_names_duplicates_and_bad_deployed() {
        let with = |extra: &str| load_str(&format!("{DEVICES}{extra}")).validate();
        let dup = "\n[[devices]]\nname = \"demo-mac\"\nkind = \"server\"\nscope = \"company\"\n";
        assert!(matches!(with(dup), Err(ConfigError::DuplicateDevice(name)) if name == "demo-mac"));
        let reserved =
            "\n[[devices]]\nname = \"container\"\nkind = \"server\"\nscope = \"company\"\n";
        assert!(matches!(
            with(reserved),
            Err(ConfigError::BadDeviceName { .. })
        ));
        // 회사 프로젝트를 개인 서버에 떠 있다고 손으로 적은 설정입니다.
        let company_on_personal = "\n[[projects]]\nname = \"demo-api\"\nscope = \"company\"\npath = \"~/work/demo-api\"\ndeployed = \"demo-home\"\n";
        let err = with(company_on_personal).unwrap_err();
        assert_eq!(
            err.to_string(),
            "프로젝트 \"demo-api\"의 떠 있는 곳: 구분이 다른 서버입니다: demo-home (개인 서버, 회사 프로젝트)"
        );
    }

    // ---- 기준 가지 ----

    #[test]
    fn base_round_trips_and_a_bad_name_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let with_base = "[[projects]]\nname = \"demo\"\nscope = \"company\"\npath = \"~/work/demo\"\nbase = \"release/2026\"\n";
        let cfg = load_str(with_base);
        assert_eq!(cfg.projects[0].base.as_deref(), Some("release/2026"));
        cfg.validate().unwrap();
        cfg.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded, cfg);
        assert_eq!(loaded.projects[0].base.as_deref(), Some("release/2026"));

        // 기준 가지가 없으면 저장한 글에 "base"가 없습니다.
        let mut without = cfg.clone();
        without.projects[0].base = None;
        without.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("base"), "{saved}");
        assert_eq!(Config::load(&path).unwrap().projects[0].base, None);

        let mut bad = cfg;
        bad.projects[0].base = Some("--x".to_string());
        let err = bad.validate().unwrap_err();
        assert!(
            matches!(&err, ConfigError::BadBase { project, .. } if project == "demo"),
            "{err}"
        );
        assert_eq!(
            err.to_string(),
            "프로젝트 \"demo\"의 기준 가지: 가지 이름으로 쓸 수 없는 글자가 있습니다"
        );
    }

    // 설계 7.1의 본보기 네 항목입니다.
    const ITEMS_EXAMPLE: &str = r#"
[[items]]
kind = "program"
name = "node"

[[items]]
kind = "program"
name = "demo-cli"
source = "github:demo/demo-cli"

[[items]]
kind = "tool"
name = "demo-tools"
scope = "personal"
path = "~/tools/demo-tools"

[[items]]
kind = "claude-plugin"
name = "demo-plugin@demo-market"
scope = "company"
"#;

    #[test]
    fn reads_the_design_example() {
        let cfg = load_str(ITEMS_EXAMPLE);
        assert_eq!(cfg.items.len(), 4);
        let kinds: Vec<ItemKind> = cfg.items.iter().map(|i| i.kind).collect();
        assert_eq!(
            kinds,
            [
                ItemKind::Program,
                ItemKind::Program,
                ItemKind::Tool,
                ItemKind::ClaudePlugin
            ]
        );
        let names: Vec<&str> = cfg.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(
            names,
            ["node", "demo-cli", "demo-tools", "demo-plugin@demo-market"]
        );
        let scopes: Vec<Option<Scope>> = cfg.items.iter().map(|i| i.scope).collect();
        assert_eq!(
            scopes,
            [None, None, Some(Scope::Personal), Some(Scope::Company)]
        );
        assert_eq!(cfg.items[0].source, None);
        assert_eq!(cfg.items[1].source.as_deref(), Some("github:demo/demo-cli"));
        assert_eq!(cfg.items[2].path.as_deref(), Some("~/tools/demo-tools"));
        assert_eq!(cfg.items[3].path, None);
        cfg.validate().unwrap();

        // 저장했다 다시 읽어도 같습니다.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        cfg.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.items, cfg.items);
        assert_eq!(loaded.item_suggest, cfg.item_suggest);
    }

    #[test]
    fn unknown_item_kind_is_a_read_error() {
        assert!(Config::parse("[[items]]\nkind = \"git\"\nname = \"demo\"\n").is_err());
    }

    #[test]
    fn fields_of_another_kind_are_dropped_on_read() {
        let cfg = load_str(
            r#"
[[items]]
kind = "program"
name = "demo-cli"
scope = "personal"
path = "~/x"
remote = "upstream"
command = "demo"
source = "npm:demo-cli"

[[items]]
kind = "tool"
name = "demo-tools"
scope = "personal"
path = "~/tools/demo-tools"
remote = "upstream"
command = "demo"
source = "npm:demo-cli"

[[items]]
kind = "claude-plugin"
name = "demo-plugin@demo-market"
scope = "personal"
path = "~/x"
remote = "upstream"
command = "demo"
source = "npm:demo-cli"
"#,
        );
        let program = &cfg.items[0];
        assert_eq!(
            (&program.scope, &program.path, &program.remote),
            (&None, &None, &None)
        );
        assert_eq!(program.command.as_deref(), Some("demo"));
        assert_eq!(program.source.as_deref(), Some("npm:demo-cli"));
        let tool = &cfg.items[1];
        assert_eq!((&tool.command, &tool.source), (&None, &None));
        assert_eq!(tool.scope, Some(Scope::Personal));
        assert_eq!(tool.path.as_deref(), Some("~/tools/demo-tools"));
        assert_eq!(tool.remote.as_deref(), Some("upstream"));
        let plugin = &cfg.items[2];
        assert_eq!(
            (
                &plugin.path,
                &plugin.remote,
                &plugin.command,
                &plugin.source
            ),
            (&None, &None, &None, &None)
        );
        assert_eq!(plugin.scope, Some(Scope::Personal));
    }

    const ALLOW_PROGRAM: &str =
        "[[items]]\nkind = \"program\"\nname = \"demo-cli\"\nupdate = \"allow\"\n";

    #[test]
    fn an_update_key_is_kept_only_on_programs() {
        let text = format!(
            "{ALLOW_PROGRAM}\n[[items]]\nkind = \"tool\"\nname = \"demo-tools\"\npath = \"~/tools/demo-tools\"\nupdate = \"allow\"\n\n[[items]]\nkind = \"skill\"\nname = \"demo-skill\"\nupdate = \"allow\"\n"
        );
        let cfg = load_str(&text);
        let updates: Vec<Option<&str>> = cfg.items.iter().map(|i| i.update.as_deref()).collect();
        assert_eq!(updates, [Some("allow"), None, None]);
        assert_eq!(
            cfg.items
                .iter()
                .map(ItemConfig::opinion)
                .collect::<Vec<_>>(),
            [Opinion::Allow, Opinion::Notify, Opinion::Notify]
        );
        let saved = save_to_string(&cfg);
        assert_eq!(saved.matches("update = \"allow\"").count(), 1, "{saved}");
    }

    #[test]
    fn notify_reads_as_no_key() {
        let cfg = load_str(&ALLOW_PROGRAM.replace("allow", "notify"));
        let bare = load_str("[[items]]\nkind = \"program\"\nname = \"demo-cli\"\n");
        assert_eq!(
            (cfg.items[0].update.as_deref(), cfg.items[0].opinion()),
            (None, Opinion::Notify)
        );
        assert_eq!(cfg.items, bare.items);
        assert!(!save_to_string(&cfg).contains("update"));
    }

    #[test]
    fn an_unknown_update_value_stops_at_validation_and_names_the_item() {
        let cfg = load_str(&ALLOW_PROGRAM.replace("allow", "always")); // 읽기는 된다
        assert_eq!(cfg.items[0].opinion(), Opinion::Notify);
        let err = cfg.validate().unwrap_err();
        assert_eq!(
            err.to_string(),
            "프로그램 \"demo-cli\"의 update: auto, allow, notify, never만 쓸 수 있습니다"
        );
    }

    #[test]
    fn auto_is_kept_only_on_programs_and_reads_as_notify() {
        let text = format!(
            "{}\n[[items]]\nkind = \"skill\"\nname = \"demo-skill\"\nupdate = \"auto\"\n",
            ALLOW_PROGRAM.replace("allow", "auto")
        );
        let cfg = load_str(&text);
        cfg.validate().unwrap();
        assert_eq!(
            (cfg.items[0].update.as_deref(), cfg.items[0].opinion()),
            (Some("auto"), Opinion::Notify)
        );
        assert_eq!(cfg.items[1].update, None);
        let saved = save_to_string(&cfg);
        assert_eq!(saved.matches("update = \"auto\"").count(), 1, "{saved}");
        assert_eq!(load_str(&saved).items, cfg.items);
    }

    // 옛 값은 런타임 항목에서도 읽고 저장하는 것만으로 바뀌지 않는다.
    #[test]
    fn saving_does_not_write_auto_by_itself() {
        let node = "[[items]]\nkind = \"program\"\nname = \"node\"\n";
        for (line, want) in [
            ("", None),
            ("update = \"notify\"\n", None),
            ("update = \"allow\"\n", Some("allow")),
            ("update = \"never\"\n", Some("never")),
        ] {
            let cfg = load_str(&format!("{node}{line}"));
            cfg.validate().unwrap();
            let saved = save_to_string(&cfg);
            assert!(!saved.contains("\"auto\""), "{saved}");
            assert_eq!(
                load_str(&saved).items[0].update.as_deref(),
                want,
                "{line:?}"
            );
        }
    }

    #[test]
    fn never_is_kept_and_read_as_never() {
        let text = format!(
            "{}\n[[items]]\nkind = \"skill\"\nname = \"demo-skill\"\nupdate = \"never\"\n",
            ALLOW_PROGRAM.replace("allow", "never")
        );
        let cfg = load_str(&text);
        cfg.validate().unwrap();
        assert_eq!(
            (cfg.items[0].update.as_deref(), cfg.items[0].opinion()),
            (Some("never"), Opinion::Never)
        );
        // 프로그램이 아닌 종류에는 업데이트 방식이 없다.
        assert_eq!(
            (cfg.items[1].update.as_deref(), cfg.items[1].opinion()),
            (None, Opinion::Notify)
        );
        // 저장하고 다시 읽어도 그대로다.
        let saved = save_to_string(&cfg);
        assert_eq!(saved.matches("update = \"never\"").count(), 1, "{saved}");
        let again = load_str(&saved);
        assert_eq!(
            (again.items[0].update.as_deref(), again.items[0].opinion()),
            (Some("never"), Opinion::Never)
        );
    }

    const NO_WAIT_PROGRAM: &str =
        "[[items]]\nkind = \"program\"\nname = \"demo-cli\"\nno_wait = true\n";

    #[test]
    fn no_wait_is_kept_only_on_programs_and_false_is_not_written() {
        let text = format!(
            "{NO_WAIT_PROGRAM}\n[[items]]\nkind = \"skill\"\nname = \"demo-skill\"\nno_wait = true\n"
        );
        let cfg = load_str(&text);
        cfg.validate().unwrap();
        assert_eq!(
            cfg.items
                .iter()
                .map(ItemConfig::skips_wait)
                .collect::<Vec<_>>(),
            [true, false]
        );
        let saved = save_to_string(&cfg);
        assert_eq!(saved.matches("no_wait = true").count(), 1, "{saved}");
        let off = load_str(&NO_WAIT_PROGRAM.replace("true", "false"));
        assert!(!off.items[0].skips_wait() && !save_to_string(&off).contains("no_wait"));
        // 업데이트 방식이 무엇이든 그대로 둔다
        let held = load_str(&format!("{NO_WAIT_PROGRAM}update = \"never\"\n"));
        assert!(held.items[0].skips_wait());
    }

    // 옛 실행 파일이 update를 모르는 꼴의 대리다. 모르는 키는 읽히고 저장하면 사라진다.
    #[test]
    fn a_key_the_reader_does_not_know_is_dropped_on_save() {
        let cfg =
            load_str("[[items]]\nkind = \"program\"\nname = \"demo-cli\"\ndemo_new_key = \"x\"\n");
        assert_eq!(cfg.items[0].name, "demo-cli");
        assert!(!save_to_string(&cfg).contains("demo_new_key"));
    }

    #[test]
    fn empty_item_tables_are_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        Config::default().save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("items"), "{saved}");
        assert!(!saved.contains("item_suggest"), "{saved}");
    }

    #[test]
    fn item_suggest_round_trips() {
        let mut cfg = Config::default();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        cfg.item_suggest.hidden = vec![
            HiddenItem {
                kind: ItemKind::Tool,
                key: "~/tools/demo-kit".to_string(),
            },
            HiddenItem {
                kind: ItemKind::ClaudePlugin,
                key: "demo@demo-market".to_string(),
            },
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        cfg.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.item_suggest, cfg.item_suggest);
        assert_eq!(loaded, cfg);

        // 한쪽만 있어도 저장하고 읽을 수 있고, 빈 쪽은 쓰지 않습니다.
        let mut only_roots = Config::default();
        only_roots.item_suggest.roots = vec!["~/tools".to_string()];
        only_roots.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("hidden"), "{saved}");
        assert_eq!(Config::load(&path).unwrap(), only_roots);
    }

    #[test]
    fn validate_rejects_duplicate_kind_and_name_only_within_a_kind() {
        let mut cfg = Config::default();
        for kind in [ItemKind::Tool, ItemKind::Marketplace, ItemKind::Program] {
            let mut item = ItemConfig::new(kind, "demo");
            if kind == ItemKind::Tool {
                item.path = Some("~/tools/demo".to_string());
            }
            cfg.items.push(item);
        }
        cfg.validate().unwrap();

        let mut twice = ItemConfig::new(ItemKind::Tool, "demo");
        twice.path = Some("~/tools/other".to_string());
        cfg.items.push(twice);
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(&err, ConfigError::DuplicateItem { kind: "도구", name } if name == "demo"),
            "{err}"
        );
        assert_eq!(err.to_string(), "장비 항목이 중복됩니다: 도구 demo");
    }

    // 이 장비 demo-mac과 ssh 별칭이 있는 다른 장비 demo-mini를 등록한 설정입니다. 항목은 받은 그대로이고 장비를 채우지 않습니다.
    fn mac_and_mini(items: Vec<ItemConfig>) -> Config {
        Config {
            devices: vec![
                DeviceEntry {
                    name: "demo-mac".to_string(),
                    kind: DeviceKind::Pc,
                    scope: Scope::Personal,
                    ssh: None,
                },
                DeviceEntry {
                    name: "demo-mini".to_string(),
                    kind: DeviceKind::Pc,
                    scope: Scope::Company,
                    ssh: Some("demo-mini".to_string()),
                },
            ],
            this_device: Some("demo-mac".to_string()),
            items,
            ..Config::default()
        }
    }

    // 항목은 (장비, 종류, 이름)으로 가리키므로, 같은 종류와 이름을 두 장비에 두어도 설정 검사를 지납니다.
    // 장비를 적지 않은 항목은 이 장비(demo-mac)의 것입니다.
    #[test]
    fn the_same_kind_and_name_on_two_devices_is_valid() {
        let node = ItemConfig::new(ItemKind::Program, "node");
        let on = |device: &str| ItemConfig {
            device: Some(device.to_string()),
            ..node.clone()
        };
        mac_and_mini(vec![node.clone(), on("demo-mini")])
            .validate()
            .unwrap();
        mac_and_mini(vec![on("demo-mac"), on("demo-mini")])
            .validate()
            .unwrap();
        let kit = ItemConfig {
            path: Some("~/tools/demo-kit".to_string()),
            ..ItemConfig::new(ItemKind::Tool, "demo-kit")
        };
        let mini_kit = ItemConfig {
            device: Some("demo-mini".to_string()),
            ..kit.clone()
        };
        mac_and_mini(vec![kit, mini_kit]).validate().unwrap();
    }

    // 한 장비 안에서 겹치면 그 장비 이름을 함께 알립니다. 장비를 적지 않은 항목은 이 장비의 것으로 셉니다.
    #[test]
    fn a_duplicate_on_one_device_names_the_device() {
        let node = ItemConfig::new(ItemKind::Program, "node");
        let on = |device: &str| ItemConfig {
            device: Some(device.to_string()),
            ..node.clone()
        };
        let err = mac_and_mini(vec![on("demo-mini"), on("demo-mini")])
            .validate()
            .unwrap_err();
        assert!(
            matches!(&err, ConfigError::DuplicateDeviceItem { device, kind: "프로그램", name } if device == "demo-mini" && name == "node"),
            "{err}"
        );
        assert_eq!(
            err.to_string(),
            "장비 항목이 중복됩니다: demo-mini 프로그램 node"
        );
        let err = mac_and_mini(vec![node.clone(), on("demo-mac")])
            .validate()
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "장비 항목이 중복됩니다: demo-mac 프로그램 node"
        );
    }

    // 이 장비가 없으면 장비를 적지 않은 항목은 장비가 정해지지 않은 것입니다. 그런 항목끼리 겹치면 장비 이름 없이 알리고,
    // 장비가 정해지지 않은 항목과 demo-mini의 항목은 장비가 달라 겹치지 않습니다.
    #[test]
    fn a_duplicate_among_undecided_items_keeps_the_old_text() {
        let node = ItemConfig::new(ItemKind::Program, "node");
        let undecided = |items: Vec<ItemConfig>| Config {
            this_device: None,
            ..mac_and_mini(items)
        };
        let err = undecided(vec![node.clone(), node.clone()])
            .validate()
            .unwrap_err();
        assert!(
            matches!(&err, ConfigError::DuplicateItem { kind: "프로그램", name } if name == "node"),
            "{err}"
        );
        assert_eq!(err.to_string(), "장비 항목이 중복됩니다: 프로그램 node");
        let mini_node = ItemConfig {
            device: Some("demo-mini".to_string()),
            ..node.clone()
        };
        undecided(vec![node, mini_node]).validate().unwrap();
    }

    #[test]
    fn validate_checks_tool_path_and_program_source() {
        let mut cfg = Config::default();
        cfg.items.push(ItemConfig::new(ItemKind::Tool, "demo"));
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(&err, ConfigError::ItemMissingPath(n) if n == "demo"),
            "{err}"
        );
        assert_eq!(err.to_string(), "demo: 도구에는 path 가 필요합니다");

        cfg.items[0].path = Some("tools/demo".to_string());
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(&err, ConfigError::RelativeItemPath(n) if n == "demo"),
            "{err}"
        );
        assert_eq!(
            err.to_string(),
            "demo: 도구 폴더는 절대 경로(/…) 또는 ~/… 여야 합니다"
        );

        cfg.items[0].path = Some("~/tools/demo".to_string());
        cfg.validate().unwrap();

        let mut program = ItemConfig::new(ItemKind::Program, "demo-cli");
        program.source = Some("demo".to_string());
        cfg.items.push(program);
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(&err, ConfigError::BadItemSource { name, .. } if name == "demo-cli"),
            "{err}"
        );
        assert_eq!(
            err.to_string(),
            "프로그램 \"demo-cli\"의 source: 최신을 읽는 곳은 npm:<패키지>, github:<주인>/<저장소>, endoflife:<제품> 가운데 하나로 적으세요"
        );
    }

    #[test]
    fn validate_accepts_names_that_break_the_name_rule() {
        let mut cfg = Config::default();
        let mut tool = ItemConfig::new(ItemKind::Tool, "a/b");
        tool.path = Some("~/a".to_string());
        cfg.items.push(tool);
        cfg.items.push(ItemConfig::new(ItemKind::Program, "x:y"));
        cfg.validate().unwrap();
    }

    #[test]
    fn item_scope_follows_the_rules() {
        let mut cfg = Config::default();
        let mut program = ItemConfig::new(ItemKind::Program, "node");
        // 이 장비가 없으면 프로그램의 구분은 없습니다.
        assert_eq!(cfg.item_scope(&program), None);
        cfg.devices = vec![DeviceEntry {
            name: "demo-pc".to_string(),
            kind: DeviceKind::Pc,
            scope: Scope::Company,
            ssh: None,
        }];
        cfg.this_device = Some("demo-pc".to_string());
        assert_eq!(cfg.item_scope(&program), Some(Scope::Company));
        cfg.devices[0].scope = Scope::Personal;
        assert_eq!(cfg.item_scope(&program), Some(Scope::Personal));
        // 프로그램에는 적힌 구분이 있을 수 없어, 있어도 이 장비의 구분을 따릅니다.
        program.scope = Some(Scope::Company);
        assert_eq!(cfg.item_scope(&program), Some(Scope::Personal));

        for kind in [ItemKind::Tool, ItemKind::Skill] {
            let mut item = ItemConfig::new(kind, "demo");
            assert_eq!(cfg.item_scope(&item), Some(Scope::Company));
            item.scope = Some(Scope::Personal);
            assert_eq!(cfg.item_scope(&item), Some(Scope::Personal));
            assert!(!cfg.company_locked(&item));
        }

        cfg.claude.company_marketplaces = vec!["Demo-Market ".to_string()];
        let mut plugin = ItemConfig::new(ItemKind::ClaudePlugin, "demo-plugin@demo-market");
        plugin.scope = Some(Scope::Personal);
        assert_eq!(cfg.item_scope(&plugin), Some(Scope::Company));
        assert!(cfg.company_locked(&plugin));
        let mut market = ItemConfig::new(ItemKind::Marketplace, "demo-market");
        market.scope = Some(Scope::Personal);
        assert_eq!(cfg.item_scope(&market), Some(Scope::Company));
        assert!(cfg.company_locked(&market));
        let mut free = ItemConfig::new(ItemKind::ClaudePlugin, "other@free-market");
        free.scope = Some(Scope::Personal);
        assert_eq!(cfg.item_scope(&free), Some(Scope::Personal));
        assert!(!cfg.company_locked(&free));
        let solo = ItemConfig::new(ItemKind::ClaudePlugin, "solo");
        assert_eq!(cfg.item_scope(&solo), Some(Scope::Company));
        assert!(!cfg.company_locked(&solo));
    }

    #[test]
    fn find_item_matches_kind_and_name() {
        let cfg = load_str(ITEMS_EXAMPLE);
        assert_eq!(
            cfg.find_local_item(ItemKind::Tool, "demo-tools")
                .map(|i| i.kind),
            Some(ItemKind::Tool)
        );
        assert!(cfg.find_local_item(ItemKind::Skill, "demo-tools").is_none());
        assert!(cfg.find_local_item(ItemKind::Tool, "nope").is_none());
    }

    // ---- 모양 번호, 장비의 ssh 별칭, 항목의 장비 ----

    // 이 장비가 될 demo-mac(회사 PC), 별칭이 없는 demo-mini(회사 PC), 별칭이 있는 demo-server(개인 서버)입니다.
    const THREE_DEVICES: &str = r#"
[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"

[[devices]]
name = "demo-mini"
kind = "pc"
scope = "company"

[[devices]]
name = "demo-server"
kind = "server"
scope = "personal"
ssh = "demo-server"
"#;

    // demo-server의 프로그램, demo-mac을 적은 스킬(장비 줄이 맨 앞이 아니고 스킬에 맞지 않는 path가 있음), 장비를 적지 않은 도구입니다.
    const ITEMS_ON_DEVICES: &str = r#"
[[items]]
device = "demo-server"
kind = "program"
name = "node"
source = "endoflife:nodejs"

[[items]]
kind = "skill"
name = "demo-skill"
device = "demo-mac"
path = "~/skills/demo-skill"

[[items]]
kind = "tool"
name = "demo-tools"
path = "~/tools/demo-tools"
"#;

    // 모양 번호는 빈 설정에도, 번호 줄이 없는 파일에도 1입니다. 저장한 글의 첫 줄은 언제나 `config_version = 1`이고
    // 그 줄은 한 번만 있습니다(뒤에 붙는 옛 [[plugins]]에도 없습니다). 저장한 글을 다시 읽으면 같은 설정입니다.
    #[test]
    fn the_first_line_of_a_saved_config_is_config_version_1() {
        assert_eq!(Config::default().config_version, 1);
        assert_eq!(load_str("").config_version, 1);
        assert_eq!(load_str(ITEMS_EXAMPLE).config_version, 1);
        for text in [
            String::new(),
            format!("{THREE_DEVICES}{ITEMS_EXAMPLE}"),
            format!("config_version = 1\n{DEVICES}"),
            // 옛 [[plugins]]가 뒤에 붙는 설정입니다.
            format!("{DEVICES}{CORP_CLI}"),
        ] {
            let cfg = load_str(&text);
            let saved = save_to_string(&cfg);
            assert_eq!(
                saved.lines().next(),
                Some("config_version = 1"),
                "{text}\n---\n{saved}"
            );
            assert_eq!(
                saved.matches("config_version").count(),
                1,
                "{text}\n---\n{saved}"
            );
            assert_eq!(load_str(&saved), cfg, "{text}\n---\n{saved}");
        }
        // 파일이 없을 때의 빈 설정도 저장하면 첫 줄이 모양 번호입니다.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        Config::load(&path).unwrap().save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert_eq!(saved.lines().next(), Some("config_version = 1"), "{saved}");
    }

    // ssh 별칭은 장비의 scope 다음 줄에 쓰고, 별칭이 없는 장비에는 ssh 줄을 쓰지 않습니다.
    #[test]
    fn ssh_is_written_after_scope_and_left_out_when_absent() {
        let cfg = load_str(THREE_DEVICES);
        let aliases: Vec<Option<&str>> = cfg.devices.iter().map(|d| d.ssh.as_deref()).collect();
        assert_eq!(aliases, [None, None, Some("demo-server")]);
        let saved = save_to_string(&cfg);
        assert!(
            saved.contains(
                "[[devices]]\nname = \"demo-server\"\nkind = \"server\"\nscope = \"personal\"\nssh = \"demo-server\"\n"
            ),
            "{saved}"
        );
        assert_eq!(saved.matches("ssh = ").count(), 1, "{saved}");
        assert_eq!(load_str(&saved), cfg, "{saved}");
    }

    // 항목의 장비는 저장한 항목의 첫 줄이고, 장비가 없는 항목에는 쓰지 않습니다.
    // 읽을 때 종류에 맞지 않는 칸을 비워도 장비는 남습니다.
    #[test]
    fn device_is_the_first_key_of_a_saved_item() {
        let cfg = load_str(&format!("{THREE_DEVICES}{ITEMS_ON_DEVICES}"));
        let devices: Vec<Option<&str>> = cfg.items.iter().map(|i| i.device.as_deref()).collect();
        assert_eq!(devices, [Some("demo-server"), Some("demo-mac"), None]);
        assert_eq!(cfg.items[1].path, None);
        let saved = save_to_string(&cfg);
        for item in [
            "[[items]]\ndevice = \"demo-server\"\nkind = \"program\"\nname = \"node\"\nsource = \"endoflife:nodejs\"\n",
            "[[items]]\ndevice = \"demo-mac\"\nkind = \"skill\"\nname = \"demo-skill\"\n",
            "[[items]]\nkind = \"tool\"\nname = \"demo-tools\"\n",
        ] {
            assert!(saved.contains(item), "{item}\n---\n{saved}");
        }
        assert_eq!(saved.matches("device = ").count(), 2, "{saved}");
        assert_eq!(load_str(&saved), cfg, "{saved}");
    }

    // 장비를 적지 않은 항목은 이 장비의 것으로 봅니다. 이 장비가 없으면 장비가 정해지지 않은 항목(None)이고,
    // 그래도 이 장비의 항목으로 셉니다. 장비를 적은 항목은 이 장비가 무엇이든 적힌 장비의 것입니다.
    #[test]
    fn an_item_without_device_counts_as_this_devices() {
        let text = format!("{THREE_DEVICES}{ITEMS_ON_DEVICES}");
        for (cfg, devices, local) in [
            (
                load_on(&text, Some("demo-mac")),
                [Some("demo-server"), Some("demo-mac"), Some("demo-mac")],
                [false, true, true],
            ),
            (
                load_on(&text, Some("demo-server")),
                [Some("demo-server"), Some("demo-mac"), Some("demo-server")],
                [true, false, true],
            ),
            (
                load_str(&text),
                [Some("demo-server"), Some("demo-mac"), None],
                [false, false, true],
            ),
        ] {
            let seen: Vec<Option<&str>> = cfg.items.iter().map(|i| cfg.item_device(i)).collect();
            assert_eq!(seen, devices, "이 장비: {:?}", cfg.this_device);
            let seen: Vec<bool> = cfg.items.iter().map(|i| cfg.is_local_item(i)).collect();
            assert_eq!(seen, local, "이 장비: {:?}", cfg.this_device);
        }
    }

    // 프로그램의 구분은 그 항목이 있는 장비의 구분입니다. 장비가 정해지지 않았거나 등록하지 않은 장비면 없습니다.
    // 프로그램이 아닌 항목은 장비와 상관없이 적힌 구분(없으면 회사)입니다.
    #[test]
    fn a_program_follows_the_scope_of_its_own_device() {
        let mut cfg = load_on(THREE_DEVICES, Some("demo-mac"));
        let mut program = ItemConfig::new(ItemKind::Program, "node");
        let mut tool = ItemConfig::new(ItemKind::Tool, "demo-tools");
        assert_eq!(
            cfg.item_scope(&program),
            Some(Scope::Company),
            "{program:?}"
        );
        program.device = Some("demo-server".to_string());
        assert_eq!(
            cfg.item_scope(&program),
            Some(Scope::Personal),
            "{program:?}"
        );
        program.device = Some("demo-mini".to_string());
        assert_eq!(
            cfg.item_scope(&program),
            Some(Scope::Company),
            "{program:?}"
        );
        tool.device = Some("demo-server".to_string());
        assert_eq!(cfg.item_scope(&tool), Some(Scope::Company), "{tool:?}");
        tool.scope = Some(Scope::Personal);
        assert_eq!(cfg.item_scope(&tool), Some(Scope::Personal), "{tool:?}");
        // 이 장비가 없어도 장비를 적은 프로그램은 그 장비의 구분이고, 장비를 적지 않은 프로그램은 구분이 없습니다.
        cfg.this_device = None;
        program.device = Some("demo-server".to_string());
        assert_eq!(
            cfg.item_scope(&program),
            Some(Scope::Personal),
            "{program:?}"
        );
        program.device = None;
        assert_eq!(cfg.item_scope(&program), None, "{program:?}");
        // 등록하지 않은 장비의 프로그램은 구분이 없습니다.
        cfg.devices.retain(|device| device.name != "demo-server");
        program.device = Some("demo-server".to_string());
        assert_eq!(cfg.item_scope(&program), None, "{program:?}");
    }

    // find_item_on은 종류와 이름에 더해 그 항목이 있는 장비(item_device)까지 같은 항목을 찾습니다.
    // find_local_item은 이 장비의 항목(장비를 적지 않은 것도)만 찾습니다.
    #[test]
    fn find_item_on_tells_devices_apart() {
        // 찾은 항목을 (적힌 장비, 이름)으로 보입니다.
        fn seen(item: Option<&ItemConfig>) -> Option<(Option<&str>, &str)> {
            item.map(|item| (item.device.as_deref(), item.name.as_str()))
        }
        let text = format!("{THREE_DEVICES}{ITEMS_ON_DEVICES}");

        let mut cfg = load_on(&text, Some("demo-mac"));
        // 읽을 때 장비를 적지 않은 항목은 이 장비로 채워지므로, 명령이 장비 없이 더한 항목처럼 장비가 빈 항목을
        // 찾는지 보려고 비웁니다.
        cfg.items[2].device = None;
        assert_eq!(
            seen(cfg.find_item_on(Some("demo-server"), ItemKind::Program, "node")),
            Some((Some("demo-server"), "node"))
        );
        assert_eq!(
            seen(cfg.find_item_on(Some("demo-mac"), ItemKind::Program, "node")),
            None
        );
        assert_eq!(
            seen(cfg.find_item_on(Some("demo-mini"), ItemKind::Program, "node")),
            None
        );
        assert_eq!(
            seen(cfg.find_item_on(None, ItemKind::Program, "node")),
            None
        );
        assert_eq!(
            seen(cfg.find_item_on(Some("demo-mac"), ItemKind::Tool, "demo-tools")),
            Some((None, "demo-tools"))
        );
        assert_eq!(
            seen(cfg.find_item_on(None, ItemKind::Tool, "demo-tools")),
            None
        );
        assert_eq!(
            seen(cfg.find_item_on(Some("demo-mac"), ItemKind::Skill, "demo-skill")),
            Some((Some("demo-mac"), "demo-skill"))
        );
        assert_eq!(
            seen(cfg.find_item_on(Some("demo-mac"), ItemKind::Skill, "demo-tools")),
            None
        );
        assert_eq!(
            seen(cfg.find_item_on(Some("demo-mac"), ItemKind::Tool, "nope")),
            None
        );
        assert_eq!(seen(cfg.find_local_item(ItemKind::Program, "node")), None);
        assert_eq!(
            seen(cfg.find_local_item(ItemKind::Skill, "demo-skill")),
            Some((Some("demo-mac"), "demo-skill"))
        );
        assert_eq!(
            seen(cfg.find_local_item(ItemKind::Tool, "demo-tools")),
            Some((None, "demo-tools"))
        );

        // 이 장비가 없으면 장비를 적지 않은 항목은 장비가 정해지지 않은 항목입니다.
        let cfg = load_str(&text);
        assert_eq!(
            seen(cfg.find_item_on(None, ItemKind::Tool, "demo-tools")),
            Some((None, "demo-tools"))
        );
        assert_eq!(
            seen(cfg.find_item_on(Some("demo-mac"), ItemKind::Tool, "demo-tools")),
            None
        );
        assert_eq!(
            seen(cfg.find_item_on(Some("demo-mac"), ItemKind::Skill, "demo-skill")),
            Some((Some("demo-mac"), "demo-skill"))
        );
        assert_eq!(
            seen(cfg.find_local_item(ItemKind::Tool, "demo-tools")),
            Some((None, "demo-tools"))
        );
        assert_eq!(
            seen(cfg.find_local_item(ItemKind::Skill, "demo-skill")),
            None
        );
    }

    // 규칙에 맞지 않는 ssh 별칭은 그 장비의 이름과 까닭을 말하며 거절합니다. 별칭은 적힌 그대로 봅니다.
    // 이 장비의 별칭도 같은 규칙으로 봅니다. 장비는 설정 순서로 하나씩, 이름 → 겹침 → 별칭 차례로 봅니다.
    #[test]
    fn validate_refuses_a_bad_ssh_alias_naming_the_device() {
        let rule = "영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다.";
        let at_rule = "영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다. @는 한 번까지이고 맨 앞이나 맨 끝에 올 수 없습니다.";
        let length_rule =
            "영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다. 255글자까지입니다.";
        // demo-mini에 별칭을 적은 설정의 검사 결과입니다.
        let on_mini = |alias: &str| {
            let mut cfg = load_str(THREE_DEVICES);
            cfg.devices[1].ssh = Some(alias.to_string());
            cfg.validate().map_err(|e| e.to_string())
        };
        let too_long = "a".repeat(256);
        for (alias, problem) in [
            ("-demo-mini", rule),
            ("demo mini", rule),
            ("demo-mini:22", rule),
            ("demo/mini", rule),
            ("데모", rule),
            ("demo@demo@demo-mini", at_rule),
            ("@demo-mini", at_rule),
            ("demo-mini@", at_rule),
            (too_long.as_str(), length_rule),
        ] {
            assert_eq!(
                on_mini(alias),
                Err(format!(
                    "장비 demo-mini의 ssh 별칭이 올바르지 않습니다: {problem}"
                )),
                "{alias:?}"
            );
        }
        let longest = "a".repeat(255);
        for alias in [
            "demo-mini",
            "demo-alias",
            "demo@demo-mini",
            "demo_mini.example",
            longest.as_str(),
        ] {
            assert_eq!(on_mini(alias), Ok(()), "{alias:?}");
        }

        // 이 장비의 별칭도 같은 규칙으로 보고, 규칙에 맞으면 적혀 있는 것만으로는 거절하지 않습니다.
        let on_mac = |alias: &str| {
            let mut cfg = load_on(THREE_DEVICES, Some("demo-mac"));
            cfg.devices[0].ssh = Some(alias.to_string());
            cfg.validate().map_err(|e| e.to_string())
        };
        assert_eq!(on_mac("demo-mac"), Ok(()));
        assert_eq!(
            on_mac("-demo-mac"),
            Err(format!(
                "장비 demo-mac의 ssh 별칭이 올바르지 않습니다: {rule}"
            ))
        );

        // 한 장비에서는 이름의 겹침이 별칭보다 먼저 걸립니다.
        let mut cfg = load_str(THREE_DEVICES);
        cfg.devices[2].name = "demo-mini".to_string();
        cfg.devices[2].ssh = Some("-x".to_string());
        assert_eq!(
            cfg.validate().map_err(|e| e.to_string()),
            Err("장비 이름이 중복됩니다: demo-mini".to_string()),
            "{:?}",
            cfg.devices
        );
        // 앞 장비의 별칭은 뒤 장비의 겹침보다 먼저 걸립니다.
        cfg.devices[1].ssh = Some("-x".to_string());
        assert_eq!(
            cfg.validate().map_err(|e| e.to_string()),
            Err(format!(
                "장비 demo-mini의 ssh 별칭이 올바르지 않습니다: {rule}"
            )),
            "{:?}",
            cfg.devices
        );
    }

    // 빈 ssh 별칭은 그 줄을 지우라고 말하며 거절합니다. 별칭은 다듬지 않고 적힌 그대로 읽고 봅니다.
    #[test]
    fn validate_refuses_an_empty_ssh_alias() {
        // demo-mini의 scope 다음 줄이 line인 설정입니다.
        let with_ssh = |line: &str| {
            format!(
                "[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n\n[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"company\"\n{line}\n"
            )
        };
        let empty = "장비 demo-mini의 ssh 별칭이 올바르지 않습니다: 비어 있습니다. 접속하지 않으려면 ssh 줄을 지우세요";
        let rule = "장비 demo-mini의 ssh 별칭이 올바르지 않습니다: 영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다.";
        for (line, alias, result) in [
            ("ssh = \"\"", Some(""), Err(empty.to_string())),
            ("ssh = \" \"", Some(" "), Err(rule.to_string())),
            (
                "ssh = \" demo-mini\"",
                Some(" demo-mini"),
                Err(rule.to_string()),
            ),
            ("", None, Ok(())),
        ] {
            let text = with_ssh(line);
            let cfg = load_str(&text);
            assert_eq!(cfg.devices[1].ssh.as_deref(), alias, "{text}");
            assert_eq!(cfg.validate().map_err(|e| e.to_string()), result, "{text}");
        }
    }

    // 등록하지 않은 장비를 적은 항목은 그 종류와 이름, 적힌 장비를 말하며 거절합니다.
    // 항목은 파일 순서로 하나씩, 장비 → 겹침 → 종류의 규칙 차례로 봅니다. 등록한 다른 장비의 도구는 거절하지 않습니다.
    #[test]
    fn validate_refuses_an_item_of_an_unregistered_device() {
        let check = |text: &str| load_str(text).validate().map_err(|e| e.to_string());
        let two_devices = "[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n\n[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"company\"\n";
        let node_on_server =
            "\n[[items]]\ndevice = \"demo-server\"\nkind = \"program\"\nname = \"node\"\n";
        let node_here = "\n[[items]]\nkind = \"program\"\nname = \"node\"\n";
        let pathless_on_server =
            "\n[[items]]\ndevice = \"demo-server\"\nkind = \"tool\"\nname = \"demo-tools\"\n";
        let pathless_here = "\n[[items]]\nkind = \"tool\"\nname = \"demo-kit\"\n";
        let tool_on_mini = "\n[[items]]\ndevice = \"demo-mini\"\nkind = \"tool\"\nname = \"demo-tools\"\npath = \"~/tools/demo-tools\"\n";
        let node_unknown = "등록하지 않은 장비의 항목입니다: 프로그램 node (device = demo-server)";
        for (text, result) in [
            (
                format!("{two_devices}{node_on_server}"),
                Err(node_unknown.to_string()),
            ),
            (format!("{THREE_DEVICES}{node_on_server}"), Ok(())),
            // 장비가 겹침보다 먼저 걸립니다.
            (
                format!("{two_devices}{node_here}{node_on_server}"),
                Err(node_unknown.to_string()),
            ),
            // 장비가 도구의 path보다 먼저 걸립니다.
            (
                format!("{two_devices}{pathless_on_server}"),
                Err(
                    "등록하지 않은 장비의 항목입니다: 도구 demo-tools (device = demo-server)"
                        .to_string(),
                ),
            ),
            // 앞 항목의 종류 규칙이 뒤 항목의 장비보다 먼저 걸립니다.
            (
                format!("{two_devices}{pathless_here}{node_on_server}"),
                Err("demo-kit: 도구에는 path 가 필요합니다".to_string()),
            ),
            // 등록한 다른 장비의 도구입니다.
            (format!("{two_devices}{tool_on_mini}"), Ok(())),
        ] {
            assert_eq!(check(&text), result, "{text}");
        }
    }

    // 설정 검사는 프로그램의 명령을 보지 않습니다. 명령 규칙에 어긋난 명령이 든 항목도(이 장비의 것이든 다른 장비의 것이든)
    // 거절하지 않고, 저장하고 다시 읽어도 적힌 그대로입니다.
    #[test]
    fn a_program_command_that_breaks_the_rule_still_passes_validation() {
        let too_long = format!("/opt/{}", "a".repeat(1020));
        for command in [
            "",
            "node --version",
            "bin/node",
            "./node",
            "~node/x",
            "-x",
            "node\nx",
            too_long.as_str(),
        ] {
            let mut cfg = load_on(THREE_DEVICES, Some("demo-mac"));
            cfg.items = vec![
                // 읽을 때 장비를 적지 않은 항목은 이 장비로 채워지므로, 다시 읽은 것과 견줄 이쪽에도 장비를 적습니다.
                on_device("demo-mac", program("node", Some(command), None)),
                ItemConfig {
                    device: Some("demo-server".to_string()),
                    ..program("demo-cli", Some(command), None)
                },
            ];
            assert_eq!(
                cfg.validate().map_err(|e| e.to_string()),
                Ok(()),
                "{command:?}"
            );
            let saved = save_to_string(&cfg);
            assert_eq!(
                load_on(&saved, Some("demo-mac")).items,
                cfg.items,
                "{saved}"
            );
        }
    }

    // ---- 옛 플러그인과 프로그램 목록에서 옮기기 ----

    fn tool(name: &str, scope: Scope, path: &str, remote: Option<&str>) -> ItemConfig {
        let mut item = ItemConfig::new(ItemKind::Tool, name);
        item.scope = Some(scope);
        item.path = Some(path.to_string());
        item.remote = remote.map(str::to_string);
        item
    }

    fn program(name: &str, command: Option<&str>, source: Option<&str>) -> ItemConfig {
        let mut item = ItemConfig::new(ItemKind::Program, name);
        item.command = command.map(str::to_string);
        item.source = source.map(str::to_string);
        item
    }

    fn moved(n: usize, tools: usize, programs: usize) -> String {
        format!(
            "옛 플러그인 {n}개를 장비 항목으로 옮겼습니다 (도구 {tools}개, 프로그램 {programs}개). 다음에 저장할 때 설정 파일이 새 모양이 됩니다"
        )
    }

    // 장비를 적은 항목입니다. 읽을 때 이 장비로 채워진 항목을 견줄 때 씁니다.
    fn on_device(name: &str, item: ItemConfig) -> ItemConfig {
        ItemConfig {
            device: Some(name.to_string()),
            ..item
        }
    }

    // 장비를 적지 않은 항목 n개를 그 장비의 것으로 정했다는 안내입니다. (번호 줄도 넘어오기 전 사본도 없는 파일을 읽을 때)
    fn filled_notice(n: usize, name: &str) -> String {
        format!(
            "항목 {n}개를 이 장비({name})의 것으로 정했습니다. 다음에 저장할 때 설정 파일에 장비 이름이 적히고, 그 전의 설정 파일은 config.toml.before-version-1 로 남습니다"
        )
    }

    const BECAME_PROGRAMS: &str = "실행 파일 플러그인은 프로그램이 됐습니다. 결과는 이 장비의 구분인 보고서에 program.… 이름으로 들어가고, 이 장비를 등록해야 점검되며, 명령이 없을 때는 결과 없이 상태만 보입니다";
    const SYNC_IGNORED: &str = "다른 장비와 맞추는 원격(sync_remote)은 더 쓰지 않아 무시합니다";
    const REGISTER_FROM_SUGGESTIONS: &str = "프로그램과 Claude 플러그인은 등록한 것만 점검합니다. 등록 화면의 항목 추천이나 system-ops item suggest 에서 골라 등록하세요";

    #[test]
    fn git_plugins_become_tools() {
        let cfg = load_str(
            r#"
[[plugins]]
name = "demo-tools"
kind = "git"
scope = "personal"
path = "~/tools/demo-tools"
remote = "backup"
sync_remote = "demo-remote"

[[plugins]]
name = "demo-kit"
kind = "git"
scope = "company"
path = "/srv/demo/demo-kit"
remote = "origin"

[[plugins]]
name = "demo-lib"
kind = "git"
scope = "personal"
path = "~/tools/demo-lib"
"#,
        );
        assert_eq!(
            cfg.items,
            [
                tool(
                    "demo-tools",
                    Scope::Personal,
                    "~/tools/demo-tools",
                    Some("backup")
                ),
                tool("demo-kit", Scope::Company, "/srv/demo/demo-kit", None),
                tool("demo-lib", Scope::Personal, "~/tools/demo-lib", None),
            ]
        );
        assert_eq!(
            cfg.notices,
            [
                moved(3, 3, 0),
                SYNC_IGNORED.to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string()
            ]
        );
        cfg.validate().unwrap();
    }

    #[test]
    fn personal_binary_plugin_becomes_a_program() {
        let cfg = load_str(
            r#"
[[plugins]]
name = "demo-cli"
kind = "binary"
scope = "personal"
command = "demo-cli"
github_repo = "demo/demo-cli"

[[plugins]]
name = "demo"
kind = "binary"
scope = "personal"
command = "/opt/demo/bin/demo"
"#,
        );
        // 이 장비 표시 파일이 없어도 옮깁니다.
        assert!(cfg.this_device().is_none());
        assert_eq!(
            cfg.items,
            [
                program("demo-cli", None, Some("github:demo/demo-cli")),
                program("demo", Some("/opt/demo/bin/demo"), None),
            ]
        );
        assert_eq!(
            cfg.notices,
            [
                moved(2, 0, 2),
                BECAME_PROGRAMS.to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string()
            ]
        );
        cfg.validate().unwrap();
    }

    // 회사 실행 파일 플러그인은 이 장비가 회사 장비로 등록돼 있을 때만 프로그램이 됩니다.
    // 회사 git 플러그인은 구분이 적힌 도구라 어느 장비에서나 옮깁니다.
    #[test]
    fn company_binary_plugin_moves_only_on_a_company_device() {
        let text = format!(
            r#"{DEVICES}
[[plugins]]
name = "corp-cli"
kind = "binary"
scope = "company"
command = "corp-cli"
github_repo = "demo-org/corp-cli"

[[plugins]]
name = "corp-tools"
kind = "git"
scope = "company"
path = "~/work/corp-tools"

[[plugins]]
name = "corp-kit"
kind = "binary"
scope = "company"
command = "/opt/corp/bin/kit"
"#
        );
        let corp_tools = tool("corp-tools", Scope::Company, "~/work/corp-tools", None);

        // 회사 장비(demo-mac)
        let cfg = load_on(&text, Some("demo-mac"));
        assert_eq!(cfg.this_device().map(|d| d.scope), Some(Scope::Company));
        assert_eq!(
            cfg.items,
            [
                on_device(
                    "demo-mac",
                    program("corp-cli", None, Some("github:demo-org/corp-cli"))
                ),
                on_device("demo-mac", corp_tools.clone()),
                on_device(
                    "demo-mac",
                    program("corp-kit", Some("/opt/corp/bin/kit"), None)
                ),
            ]
        );
        assert_eq!(
            cfg.notices,
            [
                moved(3, 1, 2),
                BECAME_PROGRAMS.to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string(),
                filled_notice(3, "demo-mac"),
            ]
        );
        cfg.validate().unwrap();

        // 개인 장비(demo-home)와 이 장비 표시 파일이 없는 설정 사본에서는 옮기지 않고 설정에 그대로 두며 그 이름을 알립니다.
        // 옮긴 도구는 이 장비가 있을 때만(demo-home) 그 장비의 것으로 정해지고 그 안내가 붙습니다.
        for this in [Some("demo-home"), None] {
            let cfg = load_on(&text, this);
            assert_ne!(
                cfg.this_device().map(|d| d.scope),
                Some(Scope::Company),
                "{this:?}"
            );
            let mut tools = corp_tools.clone();
            tools.device = this.map(str::to_string);
            assert_eq!(cfg.items, std::slice::from_ref(&tools), "{this:?}");
            let mut notices = vec![
                moved(1, 1, 0),
                kept_company(&["corp-cli", "corp-kit"]),
                REGISTER_FROM_SUGGESTIONS.to_string(),
            ];
            notices.extend(this.map(|name| filled_notice(1, name)));
            assert_eq!(cfg.notices, notices, "{this:?}");
            cfg.validate().unwrap();
            // 옮기지 않은 회사 플러그인은 저장할 글에 [[plugins]]로 적힌 그대로 남습니다. (옮긴 git 플러그인은 남지 않습니다)
            let saved = save_to_string(&cfg);
            let all = plugin_tables(&text);
            assert_eq!(
                plugin_tables(&saved),
                [all[0].clone(), all[2].clone()],
                "{saved}"
            );
        }
    }

    // 설정 글의 [[plugins]] 표들입니다. (적힌 그대로)
    fn plugin_tables(text: &str) -> Vec<toml::Table> {
        let table: toml::Table = toml::from_str(text).unwrap();
        match table.get("plugins") {
            Some(toml::Value::Array(entries)) => entries
                .iter()
                .map(|entry| entry.as_table().unwrap().clone())
                .collect(),
            _ => Vec::new(),
        }
    }

    // 옮기지 않고 둔 옛 플러그인의 표들입니다.
    fn kept_tables(cfg: &Config) -> Vec<toml::Table> {
        cfg.kept_plugins.iter().map(|k| k.table.clone()).collect()
    }

    fn kept_company(names: &[&str]) -> String {
        format!(
            "회사로 적어 둔 실행 파일 플러그인 {}개는 옮기지 않고 설정에 그대로 두었습니다: {}. 이 장비가 회사 장비로 정해져 있지 않기 때문입니다. 이 장비를 회사 장비로 정하면 프로그램으로 옮겨집니다. 필요 없으면 설정 파일에서 그 [[plugins]] 항목을 지우세요",
            names.len(),
            names.join(", ")
        )
    }

    fn kept_sync(names: &[&str]) -> String {
        format!(
            "git 플러그인 {}개는 견줄 원격이 다른 장비와 맞추는 원격(sync_remote)과 같아 옮기지 않고 설정에 그대로 두었습니다: {}. 도구로 옮기면 점검할 때마다 그 원격에 접속하게 됩니다. 그래도 도구로 쓰려면 system-ops item add tool <폴더> --name <이름> --remote <원격 이름> 으로 같은 이름으로 등록하세요. 그러면 옛 항목은 사라집니다. 다른 이름으로 등록했거나 필요 없으면 설정 파일에서 그 [[plugins]] 항목을 지우세요",
            names.len(),
            names.join(", ")
        )
    }

    // 명령과 저장소가 적힌 회사 실행 파일 플러그인입니다. 이 판이 모르는 칸(note)도 있습니다.
    const CORP_CLI: &str = r#"
[[plugins]]
name = "corp-cli"
kind = "binary"
scope = "company"
command = "/opt/demo/bin/corp-cli"
github_repo = "demo-org/corp-cli"
note = "demo"
"#;

    // 회사로 적어 둔 실행 파일 플러그인은 이 장비가 회사 장비로 정해질 때까지 옮기지 않고 설정에 그대로 둡니다.
    // 저장할 때 적힌 그대로(모르는 칸까지) [[plugins]]로 다시 쓰고, 읽을 때마다 다시 봅니다.
    #[test]
    fn company_binary_plugin_is_kept_until_this_device_is_a_company_device() {
        let text = format!("{DEVICES}{CORP_CLI}");
        let written = plugin_tables(CORP_CLI);
        let unregistered = "이 장비 표시가 등록하지 않은 장비를 가리킵니다: demo-gone. `system-ops device this <이름>`으로 다시 정하세요";
        // 개인 장비, 이 장비 없음, 등록하지 않은 장비를 가리키는 표시
        for (this, mut notices) in [
            (Some("demo-home"), vec![]),
            (None, vec![]),
            (Some("demo-gone"), vec![unregistered.to_string()]),
        ] {
            notices.push(kept_company(&["corp-cli"]));
            let cfg = load_on(&text, this);
            assert!(cfg.items.is_empty(), "{this:?}: {:?}", cfg.items);
            assert_eq!(kept_tables(&cfg), written, "{this:?}");
            assert_eq!(cfg.notices, notices, "{this:?}");
            cfg.validate().unwrap();

            let saved = save_to_string(&cfg);
            assert!(
                saved.contains("[[plugins]]") && saved.contains("/opt/demo/bin/corp-cli"),
                "{saved}"
            );
            // 저장한 글을 다시 읽어도 같은 것을 그대로 두고 같은 안내만 냅니다. (옮겼다는 안내 등은 없습니다)
            let again = load_on(&saved, this);
            assert!(again.items.is_empty(), "{this:?}");
            assert_eq!(kept_tables(&again), written, "{this:?}");
            assert_eq!(again.notices, notices, "{this:?}");
            assert_eq!(again, cfg, "{this:?}");
        }

        // 회사 장비에서는 지금처럼 옮기고, 저장한 글에 [[plugins]]가 없습니다. 옮긴 프로그램은 이 장비의 것이 됩니다.
        let cfg = load_on(&text, Some("demo-mac"));
        assert_eq!(
            cfg.items,
            [on_device(
                "demo-mac",
                program(
                    "corp-cli",
                    Some("/opt/demo/bin/corp-cli"),
                    Some("github:demo-org/corp-cli")
                )
            )]
        );
        assert!(cfg.kept_plugins.is_empty());
        assert_eq!(
            cfg.notices,
            [
                moved(1, 0, 1),
                BECAME_PROGRAMS.to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string(),
                filled_notice(1, "demo-mac"),
            ]
        );
        let saved = save_to_string(&cfg);
        assert!(!saved.contains("[[plugins]]"), "{saved}");
    }

    // 그대로 둔 옛 플러그인은 이 장비의 것이라, 다른 장비에 같은 이름의 프로그램이 있어도 저장할 때 그대로 다시 씁니다.
    // 그 프로그램이 이 장비의 것(장비를 적지 않은 것)이 되면 그 저장에서 옛 플러그인이 사라집니다.
    #[test]
    fn a_kept_plugin_stays_when_another_device_has_a_program_of_its_name() {
        // 이 장비가 없는 설정이라 회사 실행 파일 플러그인 corp-cli는 그대로 남습니다.
        let mut cfg = load_str(&format!("{THREE_DEVICES}{CORP_CLI}"));
        assert_eq!(kept_tables(&cfg), plugin_tables(CORP_CLI));
        cfg.items.push(ItemConfig {
            device: Some("demo-server".to_string()),
            ..program("corp-cli", None, None)
        });
        let saved = save_to_string(&cfg);
        assert_eq!(plugin_tables(&saved), plugin_tables(CORP_CLI), "{saved}");
        cfg.items[0].device = None;
        let saved = save_to_string(&cfg);
        assert!(plugin_tables(&saved).is_empty(), "{saved}");
    }

    // git 플러그인의 견줄 원격(적은 remote, 없으면 origin)이 다른 장비와 맞추는 원격과 같으면 옮기지 않고 그대로 둡니다.
    // 옮기면 점검할 때마다 그 원격에 접속하게 되기 때문입니다. 두 값은 앞뒤 공백을 떼고 견줍니다.
    #[test]
    fn git_plugin_whose_compare_remote_is_its_sync_remote_is_kept() {
        let git = |extra: &str| {
            format!(
                "[[plugins]]\nname = \"demo-tools\"\nkind = \"git\"\nscope = \"personal\"\npath = \"~/tools/demo-tools\"\n{extra}"
            )
        };
        for extra in [
            "remote = \"demo-remote\"\nsync_remote = \"demo-remote\"\n",
            "sync_remote = \"origin\"\n",
            // 빈 remote는 적지 않은 것이라 견줄 원격이 origin입니다.
            "remote = \"\"\nsync_remote = \"origin\"\n",
            "remote = \" demo-remote\"\nsync_remote = \"demo-remote \"\n",
        ] {
            let text = git(extra);
            let cfg = load_str(&text);
            assert!(cfg.items.is_empty(), "{extra}: {:?}", cfg.items);
            assert_eq!(kept_tables(&cfg), plugin_tables(&text), "{extra}");
            assert_eq!(cfg.kept_plugins[0].kind, ItemKind::Tool, "{extra}");
            assert_eq!(cfg.notices, [kept_sync(&["demo-tools"])], "{extra}");
        }

        // 견줄 원격이 origin이고 맞추는 원격이 다르면 지금처럼 원격 없이 도구로 옮기고 알립니다.
        let cfg = load_str(&git("remote = \"origin\"\nsync_remote = \"demo-remote\"\n"));
        assert_eq!(
            cfg.items,
            [tool(
                "demo-tools",
                Scope::Personal,
                "~/tools/demo-tools",
                None
            )]
        );
        assert!(cfg.kept_plugins.is_empty());
        assert_eq!(
            cfg.notices,
            [
                moved(1, 1, 0),
                SYNC_IGNORED.to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string()
            ]
        );

        // 맞추는 원격이 비어 있으면 적지 않은 것이라 원격 demo-remote인 도구로 옮기고, 무시한다는 안내도 없습니다.
        let cfg = load_str(&git("remote = \"demo-remote\"\nsync_remote = \"\"\n"));
        assert_eq!(
            cfg.items,
            [tool(
                "demo-tools",
                Scope::Personal,
                "~/tools/demo-tools",
                Some("demo-remote")
            )]
        );
        assert!(cfg.kept_plugins.is_empty());
        assert_eq!(
            cfg.notices,
            [moved(1, 1, 0), REGISTER_FROM_SUGGESTIONS.to_string()]
        );
    }

    // 옮기지 않고 둔 옛 플러그인은 옮기면 될 종류와 이름의 항목이 생기면 더 두지 않습니다.
    #[test]
    fn a_kept_entry_is_dropped_once_an_item_of_that_kind_and_name_exists() {
        // 이미 그 이름의 프로그램이 등록돼 있으면 읽을 때 두지 않고, 이름이 겹친 것으로 알립니다.
        let cfg = load_str(&format!(
            "[[items]]\nkind = \"program\"\nname = \"corp-cli\"\n{CORP_CLI}"
        ));
        assert_eq!(cfg.items, [program("corp-cli", None, None)]);
        assert!(cfg.kept_plugins.is_empty());
        assert_eq!(
            cfg.notices,
            [
                "이름이 겹쳐 옮기지 않은 옛 항목: corp-cli".to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string()
            ]
        );

        // 읽은 뒤 그 이름의 프로그램을 등록해 저장하면, 그 저장에서 옛 항목이 사라집니다.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, CORP_CLI).unwrap();
        let mut cfg = Config::load(&path).unwrap();
        assert_eq!(kept_tables(&cfg), plugin_tables(CORP_CLI));
        cfg.items.push(program("corp-cli", None, None));
        cfg.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("[[plugins]]"), "{saved}");
        // 다른 종류(도구)의 같은 이름은 겹치지 않습니다.
        let mut cfg = load_str(CORP_CLI);
        cfg.items
            .push(tool("corp-cli", Scope::Company, "~/corp-cli", None));
        assert!(save_to_string(&cfg).contains("[[plugins]]"));
    }

    // [device] programs에도 같은 이름이 있으면, 그대로 둘 회사 플러그인도 이름이 겹친 것입니다.
    // 한 번 읽은 안내가 "그대로 두었다"와 "옮겼다"를 함께 말하지 않고, 읽고 저장하고 다시 읽어도 같습니다.
    #[test]
    fn a_kept_candidate_also_named_in_device_programs_is_a_name_clash() {
        let text = format!("{DEVICES}\n[device]\nprograms = [\"corp-cli\"]\n{CORP_CLI}");
        // 옮긴 프로그램은 이 장비가 있을 때만(demo-home) 그 장비의 것으로 정해지고 그 안내가 붙습니다.
        // 저장하면 장비 이름이 적히므로 다시 읽을 때는 그 안내도 없습니다.
        for this in [Some("demo-home"), None] {
            let cfg = load_on(&text, this);
            let mut corp_cli = program("corp-cli", None, None);
            corp_cli.device = this.map(str::to_string);
            assert_eq!(cfg.items, [corp_cli], "{this:?}");
            assert!(cfg.kept_plugins.is_empty(), "{this:?}");
            let mut notices = vec![
                "[device] programs의 프로그램 1개를 등록한 프로그램으로 옮겼습니다".to_string(),
                "이름이 겹쳐 옮기지 않은 옛 항목: corp-cli".to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string(),
            ];
            notices.extend(this.map(|name| filled_notice(1, name)));
            assert_eq!(cfg.notices, notices, "{this:?}");
            let again = load_on(&save_to_string(&cfg), this);
            assert_eq!(again.items, cfg.items, "{this:?}");
            assert!(again.kept_plugins.is_empty(), "{this:?}");
            assert!(again.notices.is_empty(), "{this:?}: {:?}", again.notices);
        }

        // 회사 장비에서는 지금처럼 플러그인을 명령·읽는 곳과 함께 옮기고, 목록의 같은 이름을 알립니다.
        let cfg = load_on(&text, Some("demo-mac"));
        assert_eq!(
            cfg.items,
            [on_device(
                "demo-mac",
                program(
                    "corp-cli",
                    Some("/opt/demo/bin/corp-cli"),
                    Some("github:demo-org/corp-cli")
                )
            )]
        );
        assert!(cfg.kept_plugins.is_empty());
        assert_eq!(
            cfg.notices,
            [
                moved(1, 0, 1),
                BECAME_PROGRAMS.to_string(),
                "이름이 겹쳐 옮기지 않은 옛 항목: corp-cli".to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string(),
                filled_notice(1, "demo-mac"),
            ]
        );
    }

    // 그대로 둔 옛 플러그인에 표 값인 칸이 있어도 저장되고, 다시 읽으면 같습니다.
    #[test]
    fn a_kept_entry_round_trips_with_table_valued_unknown_keys() {
        let entry = format!("{CORP_CLI}extra = {{ a = 1 }}\n");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, &entry).unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(kept_tables(&cfg), plugin_tables(&entry));
        cfg.save(&path).unwrap();
        let again = Config::load(&path).unwrap();
        assert_eq!(kept_tables(&again), plugin_tables(&entry));
        assert_eq!(again, cfg);
    }

    // 그대로 둔 옛 플러그인의 모르는 칸에 날짜·시각 값이 있으면 그 종류 그대로(따옴표 없이) 다시 씁니다.
    // 안쪽 표의 값도 같습니다. 저장한 글을 다시 읽으면 같은 표입니다.
    #[test]
    fn a_kept_entry_keeps_date_and_time_values_as_written() {
        let entry = format!(
            "{CORP_CLI}since = 2026-12-01\nchecked = 2026-12-01T10:00:00Z\nextra = {{ when = 2026-12-02T10:00:00Z }}\n"
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, &entry).unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(kept_tables(&cfg), plugin_tables(&entry));
        cfg.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        for line in [
            "since = 2026-12-01\n",
            "checked = 2026-12-01T10:00:00Z\n",
            "when = 2026-12-02T10:00:00Z\n",
        ] {
            assert!(saved.contains(line), "{line}: {saved}");
        }
        assert!(!saved.contains("\"2026-12-0"), "{saved}");
        let again = Config::load(&path).unwrap();
        assert_eq!(kept_tables(&again), plugin_tables(&entry));
        assert_eq!(again, cfg);
    }

    // 읽을 수 없는 옛 플러그인 항목이 하나라도 있으면 읽기 전체가 실패합니다. (오류 글은 serde가 내는 그대로입니다)
    // 표가 아닌 항목(배열로 적은 것 등)도 같습니다.
    #[test]
    fn an_unreadable_old_plugin_entry_fails_the_whole_read() {
        let readable = "[[plugins]]\nname = \"demo-tools\"\nkind = \"git\"\nscope = \"personal\"\n";
        for (bad, message) in [
            (
                "[[plugins]]\nname = \"demo-x\"\nkind = \"nope\"\nscope = \"company\"\n",
                "unknown variant `nope`, expected `git` or `binary`\nin `kind`\n",
            ),
            (
                "[[plugins]]\nname = \"demo-x\"\nkind = \"git\"\n",
                "missing field `scope`\n",
            ),
            (
                "plugins = \"demo-x\"\n",
                "invalid type: string \"demo-x\", expected a sequence\n",
            ),
            (
                "plugins = [[\"demo-x\", \"git\", \"personal\"]]\n",
                "invalid type: sequence, expected a map\n",
            ),
            (
                "plugins = [\"demo-x\"]\n",
                "invalid type: string \"demo-x\", expected struct OldPlugin\n",
            ),
        ] {
            // 표 배열로 적은 것은 읽히는 항목 뒤에 둡니다.
            let text = if bad.starts_with("plugins") {
                bad.to_string()
            } else {
                format!("{readable}{bad}")
            };
            let err = Config::parse(&text).err().map(|e| format!("{e:#}"));
            assert_eq!(err.as_deref(), Some(message), "{bad}");
        }
    }

    // 옛 내용이 그대로 둔 플러그인뿐이면 "등록한 것만 점검합니다" 안내도 내지 않습니다.
    #[test]
    fn kept_entries_alone_do_not_announce_registration_only() {
        assert_eq!(load_str(CORP_CLI).notices, [kept_company(&["corp-cli"])]);
        let git = "[[plugins]]\nname = \"demo-tools\"\nkind = \"git\"\nscope = \"personal\"\npath = \"~/tools/demo-tools\"\nremote = \"demo-remote\"\nsync_remote = \"demo-remote\"\n";
        assert_eq!(load_str(git).notices, [kept_sync(&["demo-tools"])]);
    }

    // 그대로 둔 옛 플러그인은 장비 항목이 아니라 설정 검사가 보지 않습니다.
    #[test]
    fn validate_ignores_kept_entries() {
        let no_command =
            "[[plugins]]\nname = \"corp-kit\"\nkind = \"binary\"\nscope = \"company\"\n";
        let relative = "[[plugins]]\nname = \"demo-tools\"\nkind = \"git\"\nscope = \"personal\"\npath = \"tools/demo-tools\"\nremote = \"demo-remote\"\nsync_remote = \"demo-remote\"\n";
        for text in [no_command, relative] {
            let cfg = load_str(text);
            assert!(cfg.items.is_empty(), "{text}");
            assert_eq!(cfg.kept_plugins.len(), 1, "{text}");
            cfg.validate().unwrap();
        }
    }

    #[test]
    fn custom_program_list_becomes_programs() {
        let cfg = load_str("[device]\nprograms = [\"node\", \"demo\", \"node\"]\n");
        assert_eq!(
            cfg.items,
            [program("node", None, None), program("demo", None, None)]
        );
        assert_eq!(
            cfg.notices,
            [
                "[device] programs의 프로그램 2개를 등록한 프로그램으로 옮겼습니다",
                REGISTER_FROM_SUGGESTIONS
            ]
        );
        cfg.validate().unwrap();

        // 빈 목록이거나 programs 칸이 없으면 옮길 것이 없습니다.
        for text in ["[device]\nprograms = []\n", "[device]\n"] {
            let cfg = load_str(text);
            assert!(cfg.items.is_empty(), "{text}");
            assert_eq!(cfg.notices, [REGISTER_FROM_SUGGESTIONS], "{text}");
        }
        // [device]가 없으면 프로그램도 안내도 없습니다.
        let cfg = load_str("[claude]\nenabled = false\n");
        assert!(cfg.items.is_empty());
        assert!(cfg.notices.is_empty(), "{:?}", cfg.notices);
    }

    #[test]
    fn duplicate_names_keep_the_first() {
        // 실행 파일 플러그인과 [device] programs에 같은 이름이 있으면 플러그인의 것(읽는 곳이 있음)이 남습니다.
        let cfg = load_str(
            r#"
[device]
programs = ["demo"]

[[plugins]]
name = "demo"
kind = "binary"
scope = "personal"
command = "demo"
github_repo = "demo/demo"
"#,
        );
        assert_eq!(cfg.items, [program("demo", None, Some("github:demo/demo"))]);
        assert_eq!(
            cfg.notices,
            [
                moved(1, 0, 1),
                BECAME_PROGRAMS.to_string(),
                "이름이 겹쳐 옮기지 않은 옛 항목: demo".to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string()
            ]
        );
        cfg.validate().unwrap();

        // [[items]]에 이미 있는 도구가 남고, 같은 이름의 git 플러그인은 옮기지 않습니다.
        // 종류가 다르면(실행 파일 플러그인 → 프로그램) 이름이 같아도 옮깁니다.
        let cfg = load_str(
            r#"
[[items]]
kind = "tool"
name = "demo-tools"
scope = "company"
path = "~/work/demo-tools"

[[plugins]]
name = "demo-tools"
kind = "git"
scope = "personal"
path = "~/tools/demo-tools"

[[plugins]]
name = "demo-tools"
kind = "binary"
scope = "personal"
command = "demo-tools"
"#,
        );
        assert_eq!(
            cfg.items,
            [
                tool("demo-tools", Scope::Company, "~/work/demo-tools", None),
                program("demo-tools", None, None),
            ]
        );
        assert_eq!(
            cfg.notices,
            [
                moved(1, 0, 1),
                BECAME_PROGRAMS.to_string(),
                "이름이 겹쳐 옮기지 않은 옛 항목: demo-tools".to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string()
            ]
        );
        cfg.validate().unwrap();
    }

    #[test]
    fn malformed_github_repo_is_not_a_source() {
        let cfg = load_str(
            "[[plugins]]\nname = \"demo-cli\"\nkind = \"binary\"\nscope = \"personal\"\ncommand = \"demo-cli\"\ngithub_repo = \"not a repo\"\n",
        );
        assert_eq!(cfg.items, [program("demo-cli", None, None)]);
        assert_eq!(
            cfg.notices,
            [
                moved(1, 0, 1),
                BECAME_PROGRAMS.to_string(),
                "demo-cli: github_repo가 owner/name 모양이 아니라 최신을 읽는 곳으로 옮기지 않았습니다"
                    .to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string()
            ]
        );
        cfg.validate().unwrap();
    }

    // 이름의 글자 규칙과 "한 폴더는 프로젝트나 도구 하나로만"은 새로 등록할 때만 봅니다.
    #[test]
    fn legacy_names_and_shared_folders_do_not_stop() {
        let cfg = load_str(
            r#"
[[projects]]
name = "demo-app"
scope = "personal"
path = "~/code/demo-app"

[[plugins]]
name = "a/b"
kind = "git"
scope = "personal"
path = "~/tools/a-b"

[[plugins]]
name = "demo-app-tools"
kind = "git"
scope = "personal"
path = "~/code/demo-app"
"#,
        );
        assert_eq!(
            cfg.items,
            [
                tool("a/b", Scope::Personal, "~/tools/a-b", None),
                tool("demo-app-tools", Scope::Personal, "~/code/demo-app", None),
            ]
        );
        assert_eq!(cfg.projects.len(), 1);
        cfg.validate().unwrap();
    }

    // 4단계 모양의 설정입니다. (장비 항목 이전)
    const STAGE4: &str = r#"
[[projects]]
name = "demo-app"
scope = "personal"
path = "~/code/demo-app"

[device]
programs = ["node", "git"]

[[plugins]]
name = "demo-tools"
kind = "git"
scope = "personal"
path = "~/tools/demo-tools"
remote = "origin"
sync_remote = "demo-remote"

[[plugins]]
name = "demo-cli"
kind = "binary"
scope = "personal"
command = "demo-cli"
github_repo = "demo/demo-cli"

[claude]
enabled = false
company_marketplaces = ["corp-market"]
personal_marketplaces = ["demo-market"]
"#;

    #[test]
    fn reading_twice_gives_the_same_config() {
        let first = load_str(STAGE4);
        assert_eq!(load_str(STAGE4), first);
        assert_eq!(first.items.len(), 4);
        // 저장한 글은 새 모양입니다.
        let saved = save_to_string(&first);
        for old in ["[[plugins]]", "[device]", "sync_remote"] {
            assert!(!saved.contains(old), "{old}: {saved}");
        }
        assert!(saved.contains("[[items]]"), "{saved}");
        // 저장한 글을 다시 읽으면 항목이 같고 안내가 없습니다.
        let again = load_str(&saved);
        assert_eq!(again.items, first.items);
        assert!(again.notices.is_empty(), "{:?}", again.notices);
    }

    // 이 장비가 없으면 수용 목록은 건드리지 않습니다. 옛 플러그인 결과 이름(`:` 뒤에 `/`가 없음)만 세어 알립니다.
    #[test]
    fn old_accepted_plugin_ids_are_noted_not_changed() {
        let text = r#"
[[plugins]]
name = "demo-tools"
kind = "git"
scope = "personal"
path = "~/tools/demo-tools"

[[accepted]]
id = "plugin.dirty:demo-tools"
reason = "demo"

[[accepted]]
id = "plugin.dirty:tool/demo-tools"

[[accepted]]
id = "program.eol:demo"
"#;
        let cfg = load_str(text);
        let note = "수용 항목 1개가 옛 플러그인 결과 이름입니다. 새 결과 이름과 맞지 않습니다";
        assert_eq!(
            cfg.notices,
            [
                moved(1, 1, 0),
                note.to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string()
            ]
        );
        let ids: Vec<&str> = cfg.accepted.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "plugin.dirty:demo-tools",
                "plugin.dirty:tool/demo-tools",
                "program.eol:demo"
            ]
        );
        assert_eq!(cfg.accepted[0].reason, "demo");
        cfg.validate().unwrap();
        // 옛 플러그인이 없어도 그런 수용 항목이 있으면 알립니다. (옛 Claude 플러그인 결과 이름)
        let cfg = load_str("[[accepted]]\nid = \"plugin.behind:demo-plugin@demo-market\"\n");
        assert_eq!(cfg.notices, [note]);
    }

    // 이 장비가 있으면 읽을 때 장비 없이 적은 플러그인 결과 이름(`plugin.<규칙>:<종류>/<이름>`)의 수용 항목에 이 장비 이름을
    // 넣고 알립니다. 이유와 기한은 그대로입니다.
    #[test]
    fn old_accepted_plugin_ids_get_this_devices_name_on_read() {
        let text = r#"
[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"

[[accepted]]
id = "plugin.behind:tool/demo-tools"
reason = "demo"

[[accepted]]
id = "plugin.dirty:claude-plugin/demo-plugin@demo-market"
until = 2026-12-31
"#;
        let cfg = load_on(text, Some("demo-mac"));
        let ids: Vec<&str> = cfg.accepted.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "plugin.behind:demo-mac/tool/demo-tools",
                "plugin.dirty:demo-mac/claude-plugin/demo-plugin@demo-market"
            ]
        );
        assert_eq!(cfg.accepted[0].reason, "demo");
        assert_eq!(cfg.accepted[1].until, NaiveDate::from_ymd_opt(2026, 12, 31));
        let notice = "수용 항목 2개의 결과 이름에 이 장비 이름을 넣었습니다 (예: plugin.behind:tool/demo-tools → plugin.behind:demo-mac/tool/demo-tools). 다음에 저장할 때 설정 파일에 적힙니다";
        assert_eq!(cfg.notices, [notice]);
        cfg.validate().unwrap();
    }

    // 프로그램 id, 더 옛 모양의 id(`:` 뒤에 `/`가 없음), 이미 장비가 든 id는 그대로입니다.
    // 고친 id가 이미 목록에 있으면 고치지도 세지도 않습니다. 고치면 id가 겹쳐 설정 검사가 명령을 모두 멈추기 때문입니다.
    // 더 옛 모양의 id만 지금처럼 알립니다.
    #[test]
    fn program_ids_and_older_ids_are_left_as_they_are() {
        let text = r#"
[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"

[[devices]]
name = "demo-mini"
kind = "pc"
scope = "company"

[[accepted]]
id = "program.eol:demo-mac/node"

[[accepted]]
id = "plugin.dirty:demo-tools"

[[accepted]]
id = "plugin.behind:demo-mini/tool/demo-tools"

[[accepted]]
id = "plugin.behind:tool/demo-kit"

[[accepted]]
id = "plugin.behind:demo-mac/tool/demo-kit"
"#;
        let cfg = load_on(text, Some("demo-mac"));
        let ids: Vec<&str> = cfg.accepted.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "program.eol:demo-mac/node",
                "plugin.dirty:demo-tools",
                "plugin.behind:demo-mini/tool/demo-tools",
                "plugin.behind:tool/demo-kit",
                "plugin.behind:demo-mac/tool/demo-kit"
            ]
        );
        assert_eq!(
            cfg.notices,
            ["수용 항목 1개가 옛 플러그인 결과 이름입니다. 새 결과 이름과 맞지 않습니다"]
        );
        cfg.validate().unwrap();
    }

    // `:` 뒤 첫 조각이 종류 낱말이어도 등록한 장비의 이름이면 이미 장비가 든 id라 그대로 둡니다.
    // 이 시험만 종류 낱말(tool)을 장비 이름으로 씁니다. 그런 장비가 이 시험이 보는 조건이기 때문입니다.
    #[test]
    fn an_id_that_starts_with_a_registered_device_name_is_left() {
        let text = r#"
[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"

[[devices]]
name = "tool"
kind = "pc"
scope = "company"

[[accepted]]
id = "plugin.behind:tool/demo-tools"

[[accepted]]
id = "plugin.behind:skill/demo-skill"
"#;
        let cfg = load_on(text, Some("demo-mac"));
        let ids: Vec<&str> = cfg.accepted.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "plugin.behind:tool/demo-tools",
                "plugin.behind:demo-mac/skill/demo-skill"
            ]
        );
        assert_eq!(
            cfg.notices,
            [
                "수용 항목 1개의 결과 이름에 이 장비 이름을 넣었습니다 (예: plugin.behind:skill/demo-skill → plugin.behind:demo-mac/skill/demo-skill). 다음에 저장할 때 설정 파일에 적힙니다"
            ]
        );
        cfg.validate().unwrap();
    }

    // 수용 목록의 안내는 장비를 적지 않은 항목을 이 장비의 것으로 정했다는 안내 뒤에 옵니다.
    #[test]
    fn accepted_ids_notice_comes_after_the_item_device_notice() {
        let text = r#"
[[devices]]
name = "demo-mac"
kind = "pc"
scope = "company"

[[items]]
kind = "tool"
name = "demo-tools"
scope = "personal"
path = "~/tools/demo-tools"

[[accepted]]
id = "plugin.behind:tool/demo-tools"
"#;
        let cfg = load_on(text, Some("demo-mac"));
        assert_eq!(
            cfg.notices,
            [
                "항목 1개를 이 장비(demo-mac)의 것으로 정했습니다. 다음에 저장할 때 설정 파일에 장비 이름이 적히고, 그 전의 설정 파일은 config.toml.before-version-1 로 남습니다",
                "수용 항목 1개의 결과 이름에 이 장비 이름을 넣었습니다 (예: plugin.behind:tool/demo-tools → plugin.behind:demo-mac/tool/demo-tools). 다음에 저장할 때 설정 파일에 적힙니다"
            ]
        );
    }

    // 옮기는 일의 안내가 모두 나오는 설정 하나입니다. 안내는 legacy::move_items가 적은 순서 그대로 나옵니다.
    // (옮김, 프로그램이 됨, 그대로 둔 회사 실행 파일 플러그인, 그대로 둔 git 플러그인, [device] programs,
    // 겹친 이름, 틀린 github_repo, 무시하는 sync_remote, 옛 수용 항목, 등록한 것만 점검)
    #[test]
    fn every_notice_of_the_item_move_comes_in_the_documented_order() {
        // 이 장비 표시 파일이 없어 회사 실행 파일 플러그인(corp-cli)은 그대로 둡니다.
        let cfg = load_str(
            r#"
[device]
programs = ["node", "demo-cli"]

[[plugins]]
name = "demo-tools"
kind = "git"
scope = "personal"
path = "~/tools/demo-tools"
sync_remote = "demo-remote"

[[plugins]]
name = "demo-cli"
kind = "binary"
scope = "personal"
command = "demo-cli"
github_repo = "not a repo"

[[plugins]]
name = "corp-cli"
kind = "binary"
scope = "company"
command = "/opt/demo/bin/corp-cli"

[[plugins]]
name = "demo-kit"
kind = "git"
scope = "personal"
path = "~/tools/demo-kit"
remote = "demo-remote"
sync_remote = "demo-remote"

[[accepted]]
id = "plugin.dirty:demo-tools"
"#,
        );
        assert_eq!(
            cfg.notices,
            [
                moved(2, 1, 1),
                BECAME_PROGRAMS.to_string(),
                kept_company(&["corp-cli"]),
                kept_sync(&["demo-kit"]),
                "[device] programs의 프로그램 1개를 등록한 프로그램으로 옮겼습니다".to_string(),
                "이름이 겹쳐 옮기지 않은 옛 항목: demo-cli".to_string(),
                "demo-cli: github_repo가 owner/name 모양이 아니라 최신을 읽는 곳으로 옮기지 않았습니다"
                    .to_string(),
                SYNC_IGNORED.to_string(),
                "수용 항목 1개가 옛 플러그인 결과 이름입니다. 새 결과 이름과 맞지 않습니다".to_string(),
                REGISTER_FROM_SUGGESTIONS.to_string(),
            ]
        );
    }

    #[test]
    fn marketplace_lists_and_claude_enabled_are_kept() {
        let cfg = load_str(&format!(
            "{STAGE4}\n[[plugins]]\nname = \"corp-tools\"\nkind = \"git\"\nscope = \"company\"\npath = \"~/work/corp-tools\"\n"
        ));
        assert_eq!(
            cfg.claude,
            ClaudeConfig {
                enabled: false,
                config_dir: None,
                company_marketplaces: vec!["corp-market".to_string()],
                personal_marketplaces: vec!["demo-market".to_string()],
            }
        );
        // Claude 플러그인과 마켓플레이스는 등록한 것으로 옮기지 않습니다.
        assert!(
            cfg.items
                .iter()
                .all(|i| matches!(i.kind, ItemKind::Tool | ItemKind::Program)),
            "{:?}",
            cfg.items
        );
        let again = load_str(&save_to_string(&cfg));
        assert_eq!(again.claude, cfg.claude);
    }

    // 점검할 항목은 이 장비가 있을 때 그 장비의 것뿐이고, 장비를 적지 않은 항목은 이 장비의 것으로 셉니다.
    #[test]
    fn checked_items_need_this_device() {
        // 읽을 때 장비를 적지 않은 항목을 이 장비로 채우는 일과 섞이지 않게 설정을 메모리에서 만듭니다.
        let devices = vec![
            DeviceEntry {
                name: "demo-mac".to_string(),
                kind: DeviceKind::Pc,
                scope: Scope::Company,
                ssh: None,
            },
            DeviceEntry {
                name: "demo-mini".to_string(),
                kind: DeviceKind::Pc,
                scope: Scope::Personal,
                ssh: None,
            },
        ];
        let items = [
            (None, ItemKind::Tool, "demo-a"),
            (Some("demo-mini"), ItemKind::Program, "node"),
            (Some("demo-mac"), ItemKind::Skill, "demo-b"),
            (Some("demo-mini"), ItemKind::Tool, "demo-c"),
            (None, ItemKind::Program, "gh"),
        ]
        .into_iter()
        .map(|(device, kind, name)| ItemConfig {
            device: device.map(str::to_string),
            ..ItemConfig::new(kind, name)
        })
        .collect();
        let mut cfg = Config {
            devices,
            items,
            ..Config::default()
        };
        let names = |cfg: &Config| -> Vec<String> {
            cfg.checked_items().iter().map(|i| i.name.clone()).collect()
        };
        assert!(names(&cfg).is_empty());
        cfg.this_device = Some("demo-server".to_string()); // 등록하지 않은 장비를 가리키는 표시도 같습니다.
        assert!(names(&cfg).is_empty());
        cfg.this_device = Some("demo-mac".to_string());
        assert_eq!(names(&cfg), ["demo-a", "demo-b", "gh"]);
        cfg.this_device = Some("demo-mini".to_string());
        assert_eq!(names(&cfg), ["demo-a", "node", "demo-c", "gh"]);
    }

    #[test]
    fn the_way_to_a_device_is_this_ssh_or_no_alias() {
        fn ways(cfg: &Config) -> Vec<Way<'_>> {
            cfg.devices.iter().map(|d| cfg.way_to(d)).collect()
        }
        let device = |name: &str, ssh: Option<&str>| DeviceEntry {
            name: name.into(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: ssh.map(str::to_string),
        };
        let mut cfg = Config {
            devices: vec![
                device("demo-mac", None),
                device("demo-mini", Some("demo-mini-alias")),
                device("demo-server", None),
            ],
            this_device: Some("demo-mac".into()),
            ..Config::default()
        };
        assert_eq!(
            ways(&cfg),
            [Way::This, Way::Ssh("demo-mini-alias"), Way::NoAlias]
        );
        // 이 장비는 별칭이 적혀 있어도 This이고, ssh_alias_of는 Ssh일 때만 값을 준다.
        cfg.devices[0].ssh = Some("demo-mac-alias".into());
        assert_eq!(
            ways(&cfg),
            [Way::This, Way::Ssh("demo-mini-alias"), Way::NoAlias]
        );
        let aliases: Vec<Option<&str>> = cfg.devices.iter().map(|d| cfg.ssh_alias_of(d)).collect();
        assert_eq!(aliases, [None, Some("demo-mini-alias"), None]);
        // 이 장비가 정해지지 않았으면 모두 다른 장비다.
        cfg.this_device = None;
        assert_eq!(
            ways(&cfg),
            [
                Way::Ssh("demo-mac-alias"),
                Way::Ssh("demo-mini-alias"),
                Way::NoAlias
            ]
        );
    }

    #[test]
    fn ssh_alias_of_skips_this_device() {
        let device = |name: &str, ssh: Option<&str>| DeviceEntry {
            name: name.into(),
            kind: DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: ssh.map(str::to_string),
        };
        let mut cfg = Config {
            devices: vec![
                device("demo-mac", Some("demo-alias")),
                device("demo-mini", Some("demo-alias")),
                device("demo-server", None),
            ],
            this_device: Some("demo-mac".into()),
            ..Config::default()
        };
        let aliases: Vec<Option<&str>> = cfg.devices.iter().map(|d| cfg.ssh_alias_of(d)).collect();
        assert_eq!(aliases, [None, Some("demo-alias"), None]);
        cfg.this_device = None;
        assert_eq!(cfg.ssh_alias_of(&cfg.devices[0]), Some("demo-alias"));
    }

    // 떠 있는 것을 읽는 장비는 ssh 별칭이 있는 개인 서버이고 프로그램 항목이 없어도 됩니다. 별칭이 없는 개인 서버는 읽지 않습니다.
    #[test]
    fn a_personal_server_with_an_alias_reads_deploys_without_programs() {
        let cfg = load_on(THREE_DEVICES, Some("demo-mac"));
        assert!(cfg.items.is_empty());
        let server = cfg
            .devices
            .iter()
            .find(|d| d.name == "demo-server")
            .unwrap();
        assert!(cfg.reads_deploy(server));
        // 프로그램 항목이 없어도 읽을 수 있는 장비이고, 남아도 되는 장비의 목록에 듭니다.
        assert!(cfg.is_readable_device(server));
        let personal = cfg.device_keep_list(Scope::Personal);
        assert_eq!(personal.len(), 1);
        assert_eq!(personal[0].name, "demo-server");
        assert!(personal[0].programs.is_empty());
        assert_eq!(personal[0].deployed, Some(Vec::new()));
        let cfg = load_on(DEVICES, Some("demo-mac"));
        let home = cfg.devices.iter().find(|d| d.name == "demo-home").unwrap();
        assert!(!cfg.reads_deploy(home));
        assert!(!cfg.is_readable_device(home));
    }

    // 회사 서버와 개인 PC는 별칭이 있어도 떠 있는 것을 읽지 않고, 별칭이 있는 개인 서버도 이 장비이면 읽지 않습니다.
    #[test]
    fn a_company_server_and_this_device_do_not_read_deploys() {
        let text = format!(
            "{THREE_DEVICES}\n[[devices]]\nname = \"demo-legacy\"\nkind = \"server\"\nscope = \"company\"\nssh = \"demo-legacy\"\n\n[[devices]]\nname = \"demo-laptop\"\nkind = \"pc\"\nscope = \"personal\"\nssh = \"demo-laptop\"\n"
        );
        let reads = |this: &str| -> Vec<bool> {
            let cfg = load_on(&text, Some(this));
            cfg.devices.iter().map(|d| cfg.reads_deploy(d)).collect()
        };
        // 차례는 demo-mac, demo-mini, demo-server, demo-legacy, demo-laptop입니다.
        assert_eq!(reads("demo-mac"), [false, false, true, false, false]);
        assert_eq!(reads("demo-server"), [false, false, false, false, false]);
        // 회사 서버와 개인 PC는 별칭이 있어도 프로그램 항목이 없으면 읽지 않습니다. 이 장비는 늘 읽습니다.
        let readable = |this: &str| -> Vec<bool> {
            let cfg = load_on(&text, Some(this));
            cfg.devices
                .iter()
                .map(|d| cfg.is_readable_device(d))
                .collect()
        };
        assert_eq!(readable("demo-mac"), [true, false, true, false, false]);
        assert_eq!(readable("demo-server"), [false, false, true, false, false]);
    }

    // 개인 서버에 적힌 ssh 별칭이 회사 서버에 적힌 것과 글자 그대로 같으면 그 서버의 떠 있는 것을 읽지 않습니다(그 별칭으로 가는 접속은 회사 서버에 닿습니다).
    // 같은 별칭의 다른 장비가 회사 서버가 아니거나, 별칭이 한 글자나 대소문자만 달라도 읽습니다. 별칭이 없거나 빈 글인 회사 서버는 아무것도 막지 않습니다.
    #[test]
    fn a_personal_server_on_a_company_servers_alias_does_not_read_deploys() {
        let device = |name: &str, kind: DeviceKind, scope: Scope, ssh: Option<&str>| DeviceEntry {
            name: name.into(),
            kind,
            scope,
            ssh: ssh.map(str::to_string),
        };
        // 차례는 이 장비 demo-mac(회사 PC), 별칭 demo-work의 개인 서버 demo-twin, 그리고 other입니다.
        let with_other = |other: DeviceEntry| Config {
            devices: vec![
                device("demo-mac", DeviceKind::Pc, Scope::Company, None),
                device(
                    "demo-twin",
                    DeviceKind::Server,
                    Scope::Personal,
                    Some("demo-work"),
                ),
                other,
            ],
            this_device: Some("demo-mac".into()),
            ..Config::default()
        };
        let twin_reads = |cfg: &Config| cfg.reads_deploy(&cfg.devices[1]);
        let company =
            |ssh: Option<&str>| device("demo-work", DeviceKind::Server, Scope::Company, ssh);

        // 프로그램 항목이 없으면 읽을 장비가 아니고, 남아도 되는 장비의 목록에도 들지 않습니다.
        let mut cfg = with_other(company(Some("demo-work")));
        assert!(!twin_reads(&cfg));
        assert!(!cfg.is_readable_device(&cfg.devices[1]));
        assert!(cfg.device_keep_list(Scope::Personal).is_empty());
        // 회사 서버 자신도 떠 있는 것을 읽지 않습니다.
        assert!(!cfg.reads_deploy(&cfg.devices[2]));
        // 프로그램 항목이 하나 있으면 그 프로그램만 읽고, 목록의 deployed는 None, uplog는 거짓입니다.
        let mut item = ItemConfig::new(ItemKind::Program, "demo-cli");
        item.device = Some("demo-twin".into());
        cfg.items.push(item);
        assert!(!twin_reads(&cfg));
        assert!(cfg.is_readable_device(&cfg.devices[1]));
        let kept = cfg.device_keep_list(Scope::Personal);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].name, "demo-twin");
        assert_eq!(kept[0].programs, ["demo-cli"]);
        assert_eq!(kept[0].deployed, None);
        assert!(!kept[0].uplog);

        // 같은 별칭의 다른 장비가 회사 PC, 개인 서버, 개인 PC이면 읽습니다.
        for (kind, scope) in [
            (DeviceKind::Pc, Scope::Company),
            (DeviceKind::Server, Scope::Personal),
            (DeviceKind::Pc, Scope::Personal),
        ] {
            let cfg = with_other(device("demo-other", kind, scope, Some("demo-work")));
            assert!(twin_reads(&cfg), "{kind:?} {scope:?}");
        }
        // 글자 그대로 견줍니다. 한 글자나 대소문자만 달라도, 회사 서버에 별칭이 없거나 빈 글이어도 막지 않습니다.
        for alias in [
            Some("demo-wark"),
            Some("demo-work2"),
            Some("Demo-Work"),
            None,
            Some(""),
        ] {
            assert!(twin_reads(&with_other(company(alias))), "{alias:?}");
        }
        // 두 장비에 모두 빈 글이 적혀 있어도 빈 글끼리는 견주지 않습니다.
        let mut cfg = with_other(company(Some("")));
        cfg.devices[1].ssh = Some(String::new());
        assert!(twin_reads(&cfg));
    }

    // 떠 있는 것을 읽는 서버의 deployed는 그 서버에 이을 프로젝트의 이름(설정 순서)이고, 다른 곳에 떠 있는 것과 막힌 것은 빠집니다.
    // 그 밖의 장비는 None입니다.
    #[test]
    fn the_keep_list_names_the_linkable_projects_of_a_deploy_reading_server() {
        // 개인 프로젝트 하나의 글입니다. more는 path 아래에 넣을 줄입니다.
        let project = |name: &str, more: &str, deployed: &str| {
            format!(
                "\n[[projects]]\nname = \"{name}\"\nscope = \"personal\"\npath = \"~/code/{name}\"\n{more}deployed = \"{deployed}\"\n"
            )
        };
        let text = [
            THREE_DEVICES.to_string(),
            "\n[identity]\npersonal_github_logins = [\"demo\"]\n\n[[items]]\ndevice = \"demo-server\"\nkind = \"program\"\nname = \"node\"\n".to_string(),
            project("demo-blog", "", "demo-server"),
            project("demo-shop", "remote = \"git@example.com:acme/demo-shop.git\"\n", "demo-server"),
            project("demo-docs", "", "container"),
            project("demo-wiki", "remote = \"git@example.com:demo/demo-wiki.git\"\n", "demo-server"),
        ]
        .concat();
        let cfg = load_on(&text, Some("demo-mac"));
        let personal = cfg.device_keep_list(Scope::Personal);
        assert_eq!(personal.len(), 1);
        assert_eq!(personal[0].name, "demo-server");
        assert_eq!(personal[0].programs, ["node"]);
        assert_eq!(
            personal[0].deployed,
            Some(vec!["demo-blog".to_string(), "demo-wiki".to_string()])
        );
        let company = cfg.device_keep_list(Scope::Company);
        assert_eq!(company.len(), 1);
        assert_eq!(company[0].name, "demo-mac");
        assert_eq!(company[0].deployed, None);
    }

    #[test]
    fn the_index_points_at_the_item_the_finder_returns() {
        use ItemKind::{Program, Skill};
        let node = || ItemConfig::new(Program, "node");
        // 0: 장비를 적지 않음(이 장비 demo-mac의 것), 1: demo-mini의 같은 이름, 2: demo-mac을 적은 스킬
        let mut cfg = mac_and_mini(vec![
            node(),
            on_device("demo-mini", node()),
            on_device("demo-mac", ItemConfig::new(Skill, "node")),
        ]);
        let asks = [
            (Some("demo-mac"), Program),
            (Some("demo-mini"), Program),
            (Some("demo-mac"), Skill),
            (None, Program),
        ];
        for (device, kind) in asks {
            let at = cfg.item_index_on(device, kind, "node");
            assert_eq!(
                at.map(|i| &cfg.items[i]),
                cfg.find_item_on(device, kind, "node"),
                "{device:?} {kind:?}"
            );
        }
        let at = |cfg: &Config, device| cfg.item_index_on(device, Program, "node");
        assert_eq!(
            (
                at(&cfg, Some("demo-mac")),
                at(&cfg, Some("demo-mini")),
                at(&cfg, None)
            ),
            (Some(0), Some(1), None)
        );
        // 이 장비가 없으면 장비를 적지 않은 항목은 장비가 정해지지 않은 항목이다.
        cfg.this_device = None;
        assert_eq!(
            (at(&cfg, None), at(&cfg, Some("demo-mac"))),
            (Some(0), None)
        );
    }

    #[test]
    fn npm_source_is_default_looks_at_npm_only() {
        let with = |npm: &str| Sources {
            npm: npm.into(),
            ..Sources::default()
        };
        assert!(Sources::default().npm_source_is_default());
        assert!(with(&format!("{}/", default_npm())).npm_source_is_default());
        assert!(with(&format!("{}//", default_npm())).npm_source_is_default());
        for other in ["https://demo.invalid", "", "http://127.0.0.1:9"] {
            assert!(!with(other).npm_source_is_default(), "{other}");
        }
        assert!(!with(&default_npm().to_uppercase()).npm_source_is_default());
        assert!(!with(&format!("{}/demo", default_npm())).npm_source_is_default());
        // 다른 주소는 보지 않고, 취약점 쪽의 검사도 npm을 보지 않는다
        let osv = Sources {
            osv: "https://demo.invalid".into(),
            ..Sources::default()
        };
        assert!(osv.npm_source_is_default() && !osv.vuln_sources_are_default());
        assert!(with("https://demo.invalid").vuln_sources_are_default());
    }

    #[test]
    fn vuln_sources_are_default_looks_at_osv_and_kev_only() {
        let base = Sources::default();
        assert!(base.vuln_sources_are_default());
        // 다른 여섯 주소는 보지 않는다
        let others = Sources {
            endoflife: "http://127.0.0.1:9".into(),
            epss: "http://127.0.0.1:9".into(),
            npm: "http://127.0.0.1:9".into(),
            pypi: "http://127.0.0.1:9".into(),
            packagist: "http://127.0.0.1:9".into(),
            github_api: "http://127.0.0.1:9".into(),
            ..Sources::default()
        };
        assert!(others.vuln_sources_are_default());
        // 끝의 /는 뗀 뒤 견준다
        let slashed = Sources {
            osv: format!("{}//", base.osv),
            kev: format!("{}/", base.kev),
            ..Sources::default()
        };
        assert!(slashed.vuln_sources_are_default());
        // 둘 가운데 하나라도 다르면 기본이 아니다. 대소문자와 공백도 다른 것이다.
        for osv in [
            "http://127.0.0.1:9".to_string(),
            base.osv.to_uppercase(),
            format!(" {}", base.osv),
            String::new(),
        ] {
            assert!(
                !Sources {
                    osv,
                    ..Sources::default()
                }
                .vuln_sources_are_default()
            );
        }
        for kev in [
            "http://127.0.0.1:9/kev.json".to_string(),
            format!("{}?x=1", base.kev),
        ] {
            assert!(
                !Sources {
                    kev,
                    ..Sources::default()
                }
                .vuln_sources_are_default()
            );
        }
    }
}
