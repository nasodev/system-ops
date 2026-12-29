use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::is_github_repo;
use crate::model::Scope;
use crate::paths;

// 장비 항목의 종류입니다. (TOML과 JSON에서는 "program", "tool", "claude-plugin", "marketplace", "skill")
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum ItemKind {
    // 명령으로 실행하는 것
    Program,
    // git으로 받은 저장소 폴더
    Tool,
    // Claude가 설치한 플러그인
    ClaudePlugin,
    // Claude의 마켓플레이스
    Marketplace,
    // 스킬 설치 도구로 깐 스킬
    Skill,
}

impl ItemKind {
    // 보고서에서 이 순서로 보입니다.
    pub const ALL: [ItemKind; 5] = [
        ItemKind::Program,
        ItemKind::Tool,
        ItemKind::ClaudePlugin,
        ItemKind::Marketplace,
        ItemKind::Skill,
    ];

    // 설정 파일과 명령, API에서 쓰는 글입니다.
    pub fn as_str(self) -> &'static str {
        match self {
            ItemKind::Program => "program",
            ItemKind::Tool => "tool",
            ItemKind::ClaudePlugin => "claude-plugin",
            ItemKind::Marketplace => "marketplace",
            ItemKind::Skill => "skill",
        }
    }

    // 화면과 안내 글에 쓰는 말입니다.
    pub fn ko(self) -> &'static str {
        match self {
            ItemKind::Program => "프로그램",
            ItemKind::Tool => "도구",
            ItemKind::ClaudePlugin => "Claude 플러그인",
            ItemKind::Marketplace => "마켓플레이스",
            ItemKind::Skill => "스킬",
        }
    }
}

// 프로그램 항목의 업데이트 방식을 셋으로 나눈 값입니다. (설정 키 update) 올려도 됨("allow")도 잠금("never")도 아니면 Notify입니다.
// "auto"(런타임 꼴도 봇이 올리게 함)도 여기서는 Notify입니다. 봇이 올리는지의 갈래는 mode::mode_of가 정합니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Opinion {
    // 올려도 됨도 잠금도 아님(적지 않음, "auto")
    Notify,
    // 올려도 됨
    Allow,
    // 안내만 (잠금). 모든 꼴의 올리기가 거절합니다.
    Never,
}

// 등록한 장비 항목 하나입니다. (TOML의 [[items]]) 종류에 맞지 않는 칸은 읽을 때 비웁니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemConfig {
    // 이 항목이 있는 장비의 이름입니다. 종류와 상관없이 두고, 첫 칸이라 저장한 항목의 첫 줄이 됩니다.
    // 없으면 이 장비의 것으로 봅니다. (이 장비도 없으면 장비가 정해지지 않은 항목입니다. Config::item_device)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    pub kind: ItemKind,
    pub name: String,
    // 프로그램에는 없습니다. (그 항목이 있는 장비의 구분을 따릅니다) 나머지는 없으면 회사입니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    // 도구의 폴더입니다. 절대 경로 또는 `~/…`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    // 도구가 견줄 원격의 이름입니다. 없으면 origin입니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    // 프로그램의 실행 명령입니다. 없으면 이름입니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    // 프로그램의 최신을 읽는 곳입니다. (`npm:…`, `github:…`, `endoflife:…`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    // 프로그램의 업데이트 방식입니다. 프로그램에만 있고 "allow"면 올려도 됨, "never"면 안내만으로 잠금, "auto"면 런타임 꼴도
    // 봇이 올리게 함입니다. "auto"는 opinion()으로는 Notify이고, 갈래는 mode::mode_of가 정합니다. 없으면 런타임 꼴인지로 갈립니다.
    // 모르는 값은 설정 검사(validate_items)가 멈춥니다. 읽을 때 "notify"는 없는 것으로 바꿉니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<String>,
    // 기다리지 않음입니다. 프로그램에만 있고, 참이면 봇이 새 버전을 72시간 기다리지 않습니다. 업데이트 방식과는 따로입니다.
    // 거짓은 파일에 적지 않습니다. 읽는 곳은 skips_wait 하나입니다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_wait: bool,
}

impl ItemConfig {
    pub fn new(kind: ItemKind, name: &str) -> ItemConfig {
        ItemConfig {
            device: None,
            kind,
            name: name.to_string(),
            scope: None,
            path: None,
            remote: None,
            command: None,
            source: None,
            update: None,
            no_wait: false,
        }
    }

    // 봇의 길에서 72시간을 기다리지 않는 항목인가입니다. 프로그램이고 no_wait일 때만 참입니다.
    pub fn skips_wait(&self) -> bool {
        self.kind == ItemKind::Program && self.no_wait
    }

    // 이 항목의 업데이트 방식을 셋으로 나눈 값입니다. 프로그램이고 update가 "allow"일 때만 올려도 됨, "never"일 때만 잠금입니다.
    pub fn opinion(&self) -> Opinion {
        if self.kind != ItemKind::Program {
            return Opinion::Notify;
        }
        match self.update.as_deref() {
            Some("allow") => Opinion::Allow,
            Some("never") => Opinion::Never,
            _ => Opinion::Notify,
        }
    }

    // 읽을 때 종류에 맞지 않는 칸을 비웁니다.
    // 프로그램은 구분·폴더·원격이 없고, 도구는 명령·읽는 곳·업데이트 방식·기다리지 않음이 없고, 나머지는 구분만 남습니다.
    // 프로그램의 update "notify"는 없는 것으로 바꿉니다. 그 밖의 값("allow", "never", "auto")은 적힌 그대로 둡니다.
    // 프로그램의 기다리지 않음은 업데이트 방식이 무엇이든 적힌 그대로 둡니다.
    pub(super) fn drop_foreign_fields(&mut self) {
        match self.kind {
            ItemKind::Program => {
                self.scope = None;
                self.path = None;
                self.remote = None;
                if self.update.as_deref() == Some("notify") {
                    self.update = None;
                }
            }
            ItemKind::Tool => {
                self.command = None;
                self.source = None;
                self.update = None;
                self.no_wait = false;
            }
            ItemKind::ClaudePlugin | ItemKind::Marketplace | ItemKind::Skill => {
                self.path = None;
                self.remote = None;
                self.command = None;
                self.source = None;
                self.update = None;
                self.no_wait = false;
            }
        }
    }

    // path를 주어진 홈 폴더 기준의 실제 폴더 경로로 돌려줍니다. path가 없으면 None입니다.
    // 등록이 폴더를 견줄 때와 같은 꼴로 읽습니다(paths::stored_folder_path). `~//a`는 홈 아래의 a이고,
    // `.`과 `..`은 글자로 접습니다. 절대 경로도 `~`로 시작하지도 않는 값은 적힌 그대로입니다.
    pub fn root_with(&self, home: &Path) -> Option<PathBuf> {
        self.path
            .as_deref()
            .map(|path| paths::stored_folder_path(path, home))
    }

    // 도구가 견줄 원격의 이름입니다.
    pub fn remote_name(&self) -> &str {
        self.remote.as_deref().unwrap_or("origin")
    }

    // 프로그램을 실행할 명령입니다.
    pub fn command_name(&self) -> &str {
        self.command.as_deref().unwrap_or(&self.name)
    }

    // Claude 플러그인이 받은 마켓플레이스의 이름입니다. (이름의 마지막 `@` 뒤, 비어 있지 않을 때)
    // 마켓플레이스는 자기 이름이고, 그 밖의 종류는 None입니다.
    pub fn market(&self) -> Option<&str> {
        match self.kind {
            ItemKind::ClaudePlugin => self
                .name
                .rsplit_once('@')
                .map(|(_, market)| market)
                .filter(|market| !market.is_empty()),
            ItemKind::Marketplace => Some(&self.name),
            _ => None,
        }
    }
}

// 항목을 가리키는 글입니다. `<종류>/<이름>`
pub fn item_ref(kind: ItemKind, name: &str) -> String {
    format!("{}/{name}", kind.as_str())
}

// 프로그램의 최신을 읽는 곳입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceSpec {
    // npm 패키지 이름
    Npm(String),
    // GitHub 저장소(`주인/저장소`)의 릴리스
    Github(String),
    // 지원 기간 정보의 제품 이름
    EndOfLife(String),
}

const SOURCE_PROBLEM: &str = "최신을 읽는 곳은 npm:<패키지>, github:<주인>/<저장소>, endoflife:<제품> 가운데 하나로 적으세요";

// `npm:<패키지>`, `github:<주인>/<저장소>`, `endoflife:<제품>` 모양인지 봅니다.
// 패키지는 영문·숫자와 `.` `_` `-` `@` `/`만 쓰고 `..`가 없어야 합니다. 제품은 영문 소문자·숫자·`-`만 씁니다.
pub fn parse_source(text: &str) -> Result<SourceSpec, &'static str> {
    let (scheme, rest) = text.split_once(':').ok_or(SOURCE_PROBLEM)?;
    let ok = match scheme {
        "npm" => {
            !rest.is_empty()
                && !rest.contains("..")
                && rest
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@' | '/'))
        }
        "github" => is_github_repo(rest),
        "endoflife" => {
            !rest.is_empty()
                && rest
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        }
        _ => false,
    };
    if !ok {
        return Err(SOURCE_PROBLEM);
    }
    let rest = rest.to_string();
    Ok(match scheme {
        "npm" => SourceSpec::Npm(rest),
        "github" => SourceSpec::Github(rest),
        _ => SourceSpec::EndOfLife(rest),
    })
}

// 항목 후보를 찾는 설정입니다. (TOML의 [item_suggest])
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemSuggestConfig {
    // 도구를 찾을 폴더들입니다. (일반 배열을 표 배열보다 앞에 둡니다)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roots: Vec<String>,
    // 후보에서 숨긴 것들입니다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<HiddenItem>,
}

impl ItemSuggestConfig {
    pub(super) fn is_empty(&self) -> bool {
        self.roots.is_empty() && self.hidden.is_empty()
    }
}

// 숨긴 후보 하나입니다. key는 도구면 폴더(`~/…` 꼴), 그 밖은 이름입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HiddenItem {
    pub kind: ItemKind,
    pub key: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_text_round_trips() {
        assert_eq!(ItemKind::ALL.len(), 5);
        // as_str는 설정 파일과 API(serde)의 글과 같습니다.
        for kind in ItemKind::ALL {
            assert_eq!(serde_json::to_value(kind).unwrap(), kind.as_str());
            assert_eq!(
                serde_json::from_value::<ItemKind>(kind.as_str().into()).unwrap(),
                kind
            );
        }
        let texts: Vec<&str> = ItemKind::ALL.iter().map(|k| k.as_str()).collect();
        assert_eq!(
            texts,
            ["program", "tool", "claude-plugin", "marketplace", "skill"]
        );
        let ko: Vec<&str> = ItemKind::ALL.iter().map(|k| k.ko()).collect();
        assert_eq!(
            ko,
            [
                "프로그램",
                "도구",
                "Claude 플러그인",
                "마켓플레이스",
                "스킬"
            ]
        );
        assert!(serde_json::from_value::<ItemKind>("git".into()).is_err());
    }

    #[test]
    fn source_shapes() {
        assert!(matches!(
            parse_source("npm:@demo/cli"),
            Ok(SourceSpec::Npm(p)) if p == "@demo/cli"
        ));
        assert!(matches!(
            parse_source("github:demo/demo-cli"),
            Ok(SourceSpec::Github(r)) if r == "demo/demo-cli"
        ));
        assert!(matches!(
            parse_source("endoflife:nodejs"),
            Ok(SourceSpec::EndOfLife(p)) if p == "nodejs"
        ));
        let message = "최신을 읽는 곳은 npm:<패키지>, github:<주인>/<저장소>, endoflife:<제품> 가운데 하나로 적으세요";
        for bad in [
            "",
            "demo/demo-cli",
            "npm:",
            "npm:a/../b",
            "github:demo",
            "github:demo/a/b",
            "endoflife:Node JS",
            "pypi:demo",
        ] {
            assert_eq!(parse_source(bad).err(), Some(message), "{bad}");
        }
    }

    #[test]
    fn item_helpers() {
        let mut tool = ItemConfig::new(ItemKind::Tool, "demo-tools");
        assert_eq!(tool.remote_name(), "origin");
        assert_eq!(tool.command_name(), "demo-tools");
        assert_eq!(item_ref(tool.kind, &tool.name), "tool/demo-tools");
        assert_eq!(tool.root_with(Path::new("/fake-home")), None);
        tool.path = Some("~/tools/demo-tools".to_string());
        tool.remote = Some("upstream".to_string());
        tool.command = Some("demo".to_string());
        assert_eq!(tool.remote_name(), "upstream");
        assert_eq!(tool.command_name(), "demo");
        assert_eq!(
            tool.root_with(Path::new("/fake-home")),
            Some(PathBuf::from("/fake-home/tools/demo-tools"))
        );
        assert_eq!(tool.market(), None);
        assert_eq!(item_ref(ItemKind::ClaudePlugin, "a@b"), "claude-plugin/a@b");

        let plugin = ItemConfig::new(ItemKind::ClaudePlugin, "demo-plugin@demo-market");
        assert_eq!(plugin.market(), Some("demo-market"));
        assert_eq!(
            ItemConfig::new(ItemKind::ClaudePlugin, "a@b@c").market(),
            Some("c")
        );
        assert_eq!(
            ItemConfig::new(ItemKind::ClaudePlugin, "solo").market(),
            None
        );
        assert_eq!(
            ItemConfig::new(ItemKind::ClaudePlugin, "solo@").market(),
            None
        );
        assert_eq!(
            ItemConfig::new(ItemKind::Marketplace, "demo-market").market(),
            Some("demo-market")
        );
        assert_eq!(
            ItemConfig::new(ItemKind::Skill, "demo-skill").market(),
            None
        );
    }

    // 적어 둔 폴더는 등록이 폴더를 견줄 때와 같은 꼴(paths::folder_path)로 읽습니다.
    // 경로는 글자까지 같아야 합니다. (PathBuf끼리 견주면 겹친 `/`와 끝의 `/`가 달라도 같다고 나옵니다)
    #[test]
    fn root_is_read_the_way_registration_compares_folders() {
        let home = Path::new("/fake-home");
        let root = |raw: &str| {
            let mut tool = ItemConfig::new(ItemKind::Tool, "demo-tools");
            tool.path = Some(raw.to_string());
            tool.root_with(home).unwrap().into_os_string()
        };
        for raw in ["~//tools/x", "~/tools/a/../x", "/abs//y/", "~"] {
            assert_eq!(
                root(raw),
                paths::folder_path(raw, home, home).into_os_string(),
                "{raw}"
            );
        }
        // 겹친 `/`가 있어도 홈 아래이고, `..`은 글자로 접고, 끝의 `/`는 뗍니다.
        assert_eq!(root("~//tools/x"), "/fake-home/tools/x");
        assert_eq!(root("~/tools/a/../x"), "/fake-home/tools/x");
        assert_eq!(root("/abs//y/"), "/abs/y");
        assert_eq!(root("~"), "/fake-home");
        // 절대 경로도 아니고 `~`로 시작하지도 않는 값은 적힌 그대로입니다. (설정 검사가 거절하는 값입니다)
        for raw in ["tools/x", "./tools//x/../y/", "~x/y", ""] {
            assert_eq!(root(raw), raw, "{raw:?}");
        }
    }
}
