// 등록한 Claude 플러그인과 마켓플레이스를 점검해 PluginStatus로 만듭니다.
// 읽는 것은 installed_plugins.json, 마켓플레이스의 marketplace.json과 git 저장소뿐이고, 아무것도 쓰지 않습니다.
// installPath 같은 경로 값은 읽지도, 보관하지도 않습니다. 등록하지 않은 플러그인과 마켓플레이스는 줄을 내지 않습니다.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::config::{ClaudeConfig, Config, ItemConfig, ItemKind};
use crate::model::Scope;
use crate::paths;
use crate::plugins::tool::{
    GitEntry, MARKETPLACE_LABEL, RemoteGate, check_named_remote, git_entry, git_text,
    git_unreadable_warning, is_absent, is_own_repository, read_capped, unreachable_warning,
    usable_version,
};
use crate::plugins::{PluginStatus, compare_with_latest};

// 설치 기록이 없을 때 한 번 남기는 경고입니다. (경로는 넣지 않습니다)
const RECORD_MISSING: &str = "경고: Claude 설치 기록(installed_plugins.json)이 없어 등록한 Claude 플러그인을 확인하지 못했습니다";
// 설치 기록을 읽지 못했을 때 한 번 남기는 경고입니다.
const RECORD_UNREADABLE: &str = "경고: Claude 설치 기록(installed_plugins.json)을 읽을 수 없어 등록한 Claude 플러그인을 확인하지 못했습니다";

// Claude 설정 폴더를 정합니다. 순서: 설정의 config_dir(`~` 풀기) → 환경변수 CLAUDE_CONFIG_DIR → `~/.claude`
// env와 home을 인자로 받는 순수 함수라서, 테스트에서 환경변수를 바꾸지 않아도 됩니다.
pub fn claude_dir(cfg: &ClaudeConfig, env: Option<OsString>, home: &Path) -> PathBuf {
    // 빈 값은 없는 것으로 봅니다.
    if let Some(dir) = cfg.config_dir.as_deref().filter(|dir| !dir.is_empty()) {
        return paths::expand_tilde_with(dir, home);
    }
    match env {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => home.join(".claude"),
    }
}

// installed_plugins.json에서 쓰는 필드만 적었습니다. (installPath는 일부러 뺐습니다)
// serde는 구조체에 없는 필드를 그냥 건너뜁니다.
#[derive(Deserialize)]
struct InstalledFile {
    #[serde(default)]
    plugins: HashMap<String, Vec<Installation>>,
}

#[derive(Deserialize)]
struct Installation {
    version: Option<String>,
    // #[serde(rename)]: JSON의 camelCase 이름을 Rust 필드 이름에 연결합니다.
    #[serde(rename = "gitCommitSha")]
    git_commit_sha: Option<String>,
}

#[derive(Deserialize)]
struct MarketplaceFile {
    #[serde(default)]
    plugins: Vec<MarketplacePlugin>,
}

#[derive(Deserialize)]
struct MarketplacePlugin {
    name: Option<String>,
    version: Option<String>,
}

// 넘겨받은 항목(items) 가운데 Claude 플러그인·마켓플레이스의 줄입니다. 그 순서 그대로이고, [claude] enabled = false면 빈 목록입니다.
// (점검할 항목은 부르는 쪽 check::check_items가 고릅니다)
// 줄의 구분은 항목의 구분(Config::item_scope)입니다. 회사 목록의 마켓플레이스와 거기서 받은 플러그인은 언제나 회사입니다.
// 설치 기록은 넘겨받은 항목에 Claude 플러그인이 있을 때만 엽니다. 기록이 없거나 읽지 못하면 경고를 한 번 남기고 그 플러그인들은
// "알 수 없음"(PluginStatus::unknown)으로 둡니다. "찾을 수 없음"은 기록을 읽었는데 거기 없을 때만입니다.
// env는 CLAUDE_CONFIG_DIR 값, home은 `~`를 풀 홈 폴더입니다. (둘 다 부르는 쪽이 넘깁니다) 경고에는 경로를 쓰지 않습니다.
// 마켓플레이스는 gate가 허락할 때만 원본과 견줍니다. (도구와 같은 gate를 씁니다)
pub fn check_claude_items(
    cfg: &Config,
    items: &[&ItemConfig],
    env: Option<OsString>,
    home: &Path,
    gate: &mut RemoteGate,
    warnings: &mut Vec<String>,
) -> Vec<PluginStatus> {
    if !cfg.claude.enabled {
        return Vec::new();
    }
    let items: Vec<&ItemConfig> = items
        .iter()
        .copied()
        .filter(|item| matches!(item.kind, ItemKind::ClaudePlugin | ItemKind::Marketplace))
        .collect();
    if items.is_empty() {
        return Vec::new();
    }
    let dir = claude_dir(&cfg.claude, env, home);
    // then: 조건이 참일 때만 기록을 읽어 Some으로 담습니다.
    let has_plugins = items.iter().any(|item| item.kind == ItemKind::ClaudePlugin);
    let record = has_plugins.then(|| read_install_record(&dir));
    match &record {
        Some(InstallRecord::Missing) => warnings.push(RECORD_MISSING.to_string()),
        Some(InstallRecord::Unreadable) => warnings.push(RECORD_UNREADABLE.to_string()),
        _ => {}
    }
    items
        .into_iter()
        .map(|item| {
            // 프로그램이 아닌 항목의 구분은 언제나 있습니다. (없으면 회사로 봅니다)
            let scope = cfg.item_scope(item).unwrap_or(Scope::Company);
            match item.kind {
                ItemKind::Marketplace => marketplace_row(&dir, item, scope, gate, warnings),
                _ => plugin_row(&dir, item, scope, record.as_ref()),
            }
        })
        .collect()
}

// 등록한 Claude 플러그인 하나의 줄입니다. record는 읽어 둔 설치 기록입니다.
fn plugin_row(
    dir: &Path,
    item: &ItemConfig,
    scope: Scope,
    record: Option<&InstallRecord>,
) -> PluginStatus {
    let Some(InstallRecord::Read { plugins, skipped }) = record else {
        // 기록이 없거나 읽지 못했으면 있는지 없는지 모릅니다.
        return PluginStatus::unknown(&item.name, ItemKind::ClaudePlugin, scope);
    };
    match plugins.iter().find(|plugin| plugin.key == item.name) {
        Some(plugin) => installed_row(dir, plugin, scope),
        // 읽을 때 건너뛴(쓸 수 없는) 키가 있었고 이 이름도 쓸 수 없는 모양이면, 그 가운데 하나일 수 있어 모릅니다.
        None if *skipped > 0 && !is_usable_key(&item.name) => {
            PluginStatus::unknown(&item.name, ItemKind::ClaudePlugin, scope)
        }
        // 기록을 읽었는데 거기 없으니 찾을 수 없음입니다.
        None => PluginStatus::empty(&item.name, ItemKind::ClaudePlugin, scope),
    }
}

// 플러그인 키로 쓸 수 있는지 봅니다. 비어 있지 않고, 200자 이하이고, 제어 문자가 없어야 합니다.
fn is_usable_key(key: &str) -> bool {
    !key.is_empty() && key.chars().count() <= 200 && !key.chars().any(char::is_control)
}

// 마켓플레이스의 범위입니다. 순서는 이렇습니다.
// 1) 회사 마켓플레이스 목록에 있으면 회사 2) 개인 마켓플레이스 목록에 있으면 개인 3) 어디에도 없으면 회사
// 모르는 마켓플레이스는 회사로 봐서(fail closed) 회사 플러그인이 개인 보고서로 새지 않게 합니다.
// 목록과는 앞뒤 공백·대소문자를 무시하고 견줍니다. 설정을 조금 틀리게 적어도 같은 이름으로 봅니다.
// 점검은 이제 등록한 항목의 구분을 씁니다. 이 함수는 추천과 등록이 구분의 기본값으로 씁니다.
// 마켓플레이스가 없는 키(`@`가 없음)는 이 함수를 부르지 않고, 부르는 쪽이 모르는 것으로 봐서 회사로 둡니다.
pub(crate) fn scope_for(cfg: &ClaudeConfig, market: &str) -> Scope {
    // 클로저: 목록에 이 마켓플레이스 이름이 있는지 봅니다.
    let listed = |names: &[String]| {
        names
            .iter()
            .any(|m| m.trim().eq_ignore_ascii_case(market.trim()))
    };
    if listed(&cfg.company_marketplaces) {
        Scope::Company
    } else if listed(&cfg.personal_marketplaces) {
        Scope::Personal
    } else {
        Scope::Company
    }
}

// installed_plugins.json에 적힌 플러그인 하나입니다. 첫 설치 정보만 씁니다. (installPath 같은 경로 값은 읽지 않습니다)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledPlugin {
    // `이름@마켓플레이스`
    pub key: String,
    // usable_version을 거친 값입니다.
    pub version: Option<String>,
    // 커밋 해시 앞 7자입니다.
    pub head: Option<String>,
}

// installed_plugins.json을 읽은 결과입니다.
#[derive(Debug)]
pub enum InstallRecord {
    // 파일이 없습니다. (그 자리에 아무것도 없다고 확인했을 때만)
    Missing,
    // 있는데 읽거나 해석하지 못했습니다. (보통 파일이 아니거나 1 MiB를 넘거나 JSON 모양이 다르거나 닿지 못하거나 끊어진 링크인 경우 포함)
    Unreadable,
    // plugins는 쓸 수 있는 키만 키 순서로 담습니다. skipped는 건너뛴(쓸 수 없는) 키의 수입니다.
    Read {
        plugins: Vec<InstalledPlugin>,
        skipped: usize,
    },
}

// {dir}/plugins/installed_plugins.json을 읽습니다. dir은 claude_dir의 결과입니다.
// 일반 파일이고 1 MiB 이하일 때만 읽고, 아무것도 쓰지 않습니다.
pub fn read_install_record(dir: &Path) -> InstallRecord {
    let file = dir.join("plugins/installed_plugins.json");
    if is_absent(&file) {
        return InstallRecord::Missing;
    }
    let Some(installed) =
        read_capped(&file).and_then(|text| serde_json::from_str::<InstalledFile>(&text).ok())
    else {
        return InstallRecord::Unreadable;
    };

    // 키는 JSON에서 오고 보고서와 finding id에 들어가므로, 비었거나 길거나 제어 문자가 있으면 건너뜁니다.
    let total = installed.plugins.len();
    let mut plugins: Vec<InstalledPlugin> = installed
        .plugins
        .into_iter()
        .filter(|(key, _)| is_usable_key(key))
        .map(|(key, installs)| {
            let first = installs.into_iter().next();
            InstalledPlugin {
                key,
                version: first
                    .as_ref()
                    .and_then(|i| i.version.clone())
                    .and_then(usable_version),
                head: first
                    .as_ref()
                    .and_then(|i| i.git_commit_sha.as_deref())
                    .and_then(short_sha),
            }
        })
        .collect();
    plugins.sort_by(|a, b| a.key.cmp(&b.key));
    let skipped = total - plugins.len();
    InstallRecord::Read { plugins, skipped }
}

// `name@marketplace`에서 마지막 `@` 뒤가 마켓플레이스입니다. `@`가 없거나 뒤가 비면 없습니다.
pub fn split_key(key: &str) -> (&str, Option<&str>) {
    match key.rsplit_once('@') {
        Some((name, market)) if !market.is_empty() => (name, Some(market)),
        _ => (key, None),
    }
}

// 설치 기록에 있는 플러그인의 줄입니다. 버전·커밋은 기록에서, 최신은 그 마켓플레이스의 목록에서 읽습니다.
fn installed_row(dir: &Path, plugin: &InstalledPlugin, scope: Scope) -> PluginStatus {
    let (plain_name, marketplace) = split_key(&plugin.key);
    let mut status = PluginStatus::empty(&plugin.key, ItemKind::ClaudePlugin, scope);
    status.found = true;
    status.marketplace = marketplace.map(str::to_string);
    status.version = plugin.version.clone();
    status.head = plugin.head.clone();
    status.latest = marketplace.and_then(|market| marketplace_latest(dir, market, plain_name));
    status.upstream = compare_with_latest(status.version.as_deref(), status.latest.as_deref());
    status
}

// 16진수로만 된 커밋 해시의 앞 7자입니다. 해시처럼 보이지 않으면 None입니다.
fn short_sha(sha: &str) -> Option<String> {
    let valid = sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit());
    valid.then(|| sha[..7].to_string())
}

// 마켓플레이스 이름은 JSON 키에서 오고 경로에 쓰이므로, `[A-Za-z0-9._-]`만 허용하고 `.`으로 시작할 수 없습니다.
// (`..`, `a/b`, 숨김 폴더 이름이 걸러집니다)
fn is_valid_marketplace_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

// {dir}/plugins/marketplaces/{name} 폴더입니다. 이름이 규칙에 맞지 않으면 None입니다.
pub(crate) fn marketplace_dir(dir: &Path, name: &str) -> Option<PathBuf> {
    is_valid_marketplace_name(name).then(|| dir.join("plugins/marketplaces").join(name))
}

// 마켓플레이스 목록(marketplace.json)에서 이름이 같은 플러그인의 version입니다.
fn marketplace_latest(dir: &Path, market: &str, plugin: &str) -> Option<String> {
    let file = marketplace_dir(dir, market)?.join(".claude-plugin/marketplace.json");
    let file: MarketplaceFile = serde_json::from_str(&read_capped(&file)?).ok()?;
    file.plugins
        .into_iter()
        .find(|p| p.name.as_deref() == Some(plugin))
        .and_then(|p| p.version)
        .and_then(usable_version)
}

// 등록한 마켓플레이스 하나의 줄입니다. 이름이 규칙에 맞지 않거나, 그 폴더나 `.git`이 없다는 것을 확인했으면 찾을 수 없음입니다.
// 닿지 못해 있는지 알 수 없거나, `.git`은 있는데 그 폴더의 저장소를 읽지 못하면 알 수 없음(found=true, upstream=Unknown)입니다.
// (도구와 같은 규칙. 둘 다 그 까닭을 경로 없는 경고로 남깁니다)
// 있으면 끝 커밋을 읽고, gate가 허락할 때만 원본과 견줍니다. (오프라인이거나 시한이 지났으면 원본은 NotChecked이고 줄은 있습니다)
fn marketplace_row(
    dir: &Path,
    item: &ItemConfig,
    scope: Scope,
    gate: &mut RemoteGate,
    warnings: &mut Vec<String>,
) -> PluginStatus {
    let mut status = PluginStatus::empty(&item.name, ItemKind::Marketplace, scope);
    let Some(path) = marketplace_dir(dir, &item.name) else {
        return status;
    };
    match git_entry(&path) {
        GitEntry::Present => {}
        GitEntry::Absent => return status,
        GitEntry::Unknown => {
            warnings.push(unreachable_warning(MARKETPLACE_LABEL, &item.name));
            return PluginStatus::unknown(&item.name, ItemKind::Marketplace, scope);
        }
    }
    // 도구와 같은 규칙: `.git`이 있어도 그 폴더를 뿌리로 읽지 못하면 둘러싼 저장소를 보지 않고 더 묻지 않습니다.
    if !is_own_repository(&path) {
        warnings.push(git_unreadable_warning(MARKETPLACE_LABEL, &item.name));
        return PluginStatus::unknown(&item.name, ItemKind::Marketplace, scope);
    }
    status.found = true;
    status.head = git_text(&path, &["rev-parse", "--short", "HEAD"]);
    status.version = status.head.clone();
    // 도구와 같은 규칙으로 origin 하나와만 견줍니다. origin이 없으면 접속하지 않습니다.
    if gate.may_compare() {
        status.upstream = check_named_remote(&path, "origin");
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Scope;
    use crate::plugins::UpstreamState;
    use crate::rules::plugin::plugin_findings;
    use crate::testutil::{commit_file, git_cmd};

    const MISSING: &str = "경고: Claude 설치 기록(installed_plugins.json)이 없어 등록한 Claude 플러그인을 확인하지 못했습니다";
    const UNREADABLE: &str = "경고: Claude 설치 기록(installed_plugins.json)을 읽을 수 없어 등록한 Claude 플러그인을 확인하지 못했습니다";

    const INSTALLED: &str = r#"{
        "version": 2,
        "plugins": {
            "demo-tool@demo-market": [
                {"scope": "user", "installPath": "/fake/install/path/demo-tool",
                 "version": "6.9.0", "gitCommitSha": "abcdef1234567890abcdef1234567890abcdef12"}
            ]
        }
    }"#;

    const MARKETPLACE: &str = r#"{
        "name": "demo-market",
        "plugins": [
            {"name": "other", "version": "1.0.0"},
            {"name": "demo-tool", "version": "7.0.1"}
        ]
    }"#;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    // 가짜 Claude 폴더입니다. installed가 Some이면 installed_plugins.json을 만듭니다.
    fn fake_dir(installed: Option<&str>, marketplaces: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        if let Some(text) = installed {
            write(&dir.path().join("plugins/installed_plugins.json"), text);
        }
        for (name, json) in marketplaces {
            let file = format!("plugins/marketplaces/{name}/.claude-plugin/marketplace.json");
            write(&dir.path().join(file), json);
        }
        dir
    }

    // 실제 CLAUDE_CONFIG_DIR을 읽지 않도록 항상 config_dir을 지정합니다.
    fn cfg_for(dir: &Path) -> ClaudeConfig {
        ClaudeConfig {
            config_dir: Some(dir.to_str().unwrap().to_string()),
            ..ClaudeConfig::default()
        }
    }

    // 개인으로 등록한 Claude 플러그인 항목입니다.
    fn plugin(name: &str) -> ItemConfig {
        let mut item = ItemConfig::new(ItemKind::ClaudePlugin, name);
        item.scope = Some(Scope::Personal);
        item
    }

    // 개인으로 등록한 마켓플레이스 항목입니다.
    fn market(name: &str) -> ItemConfig {
        let mut item = ItemConfig::new(ItemKind::Marketplace, name);
        item.scope = Some(Scope::Personal);
        item
    }

    // 그 Claude 폴더를 쓰고 그 항목들을 등록한 설정입니다.
    fn config(dir: &Path, items: Vec<ItemConfig>) -> Config {
        Config {
            claude: cfg_for(dir),
            items,
            ..Config::default()
        }
    }

    // 시험은 항상 config_dir을 지정하므로 환경변수와 홈 폴더는 쓰이지 않습니다. (줄, 경고)를 돌려줍니다.
    fn check(cfg: &Config, network: bool) -> (Vec<PluginStatus>, Vec<String>) {
        let mut warnings = Vec::new();
        let list = check_claude_items(
            cfg,
            &cfg.items.iter().collect::<Vec<_>>(),
            None,
            Path::new("/nonexistent-home"),
            &mut RemoteGate::new(network, None),
            &mut warnings,
        );
        (list, warnings)
    }

    fn row<'a>(list: &'a [PluginStatus], name: &str) -> &'a PluginStatus {
        list.iter()
            .find(|p| p.name == name)
            .unwrap_or_else(|| panic!("{name} 줄이 없습니다: {list:?}"))
    }

    #[test]
    fn only_registered_claude_items_are_reported() {
        // 기록에는 a@m과 b@m이 있고, 두 플러그인이 쓰는 마켓플레이스 m은 git 저장소입니다.
        let dir = fake_dir(
            Some(r#"{"plugins": {"a@m": [{"version": "1.0.0"}], "b@m": [{"version": "1.0.0"}]}}"#),
            &[],
        );
        let m = dir.path().join("plugins/marketplaces/m");
        std::fs::create_dir_all(&m).unwrap();
        git_cmd(&m, &["init", "-q"]);
        commit_file(&m, "one.txt", "1");

        let cfg = config(dir.path(), vec![plugin("a@m")]);
        for network in [false, true] {
            let (list, warnings) = check(&cfg, network);
            // 등록한 a@m 하나뿐이고, 등록하지 않은 마켓플레이스 m의 줄은 없습니다.
            assert_eq!(list.len(), 1, "{list:?}");
            assert_eq!(list[0].name, "a@m");
            assert_eq!(list[0].kind, ItemKind::ClaudePlugin);
            assert!(list[0].found);
            assert!(warnings.is_empty(), "{warnings:?}");
        }
    }

    // 등록한 Claude 항목이 하나도 없으면(4단계에서 올라온 설정이 이 상태입니다) 설치 기록이 읽히고
    // 거기 플러그인이 있어도 줄도 경고도 없습니다. 줄이 없으니 결과도 없고, 기록의 플러그인은 어디에도 나오지 않습니다.
    // (점검 전체에서 보는 시험은 check.rs의 records_without_registered_items_put_nothing_in_the_outcome입니다)
    #[test]
    fn a_readable_record_without_registered_claude_items_reports_nothing() {
        // 기록에는 a@m과 b@m이 있고, 마켓플레이스 m은 더 새 버전을 적은 목록이 있는 git 저장소입니다.
        // (줄이 생긴다면 뒤처짐 결과도 함께 생기는 상태입니다)
        let dir = fake_dir(
            Some(r#"{"plugins": {"a@m": [{"version": "1.0.0"}], "b@m": [{"version": "1.0.0"}]}}"#),
            &[(
                "m",
                r#"{"name": "m", "plugins": [{"name": "a", "version": "2.0.0"}, {"name": "b", "version": "2.0.0"}]}"#,
            )],
        );
        let m = dir.path().join("plugins/marketplaces/m");
        git_cmd(&m, &["init", "-q"]);
        commit_file(&m, "one.txt", "1");
        // 전제: 기록은 읽히고 플러그인 둘이 있으며, 등록했다면 뒤처짐 결과가 나옵니다.
        let InstallRecord::Read { plugins, skipped } = read_install_record(dir.path()) else {
            panic!("기록이 읽혀야 합니다");
        };
        assert_eq!((plugins.len(), skipped), (2, 0));
        let (registered, _) = check(&config(dir.path(), vec![plugin("a@m")]), false);
        assert_eq!(registered[0].upstream, UpstreamState::Behind);
        assert_eq!(plugin_findings(&registered, chrono::Utc::now()).len(), 1);

        // 등록한 항목이 아예 없는 설정과, Claude 것이 아닌 항목(도구)만 있는 설정입니다.
        let mut tool = ItemConfig::new(ItemKind::Tool, "demo-tools");
        tool.scope = Some(Scope::Personal);
        for items in [Vec::new(), vec![tool]] {
            let cfg = config(dir.path(), items);
            for network in [false, true] {
                assert_eq!(check(&cfg, network), (Vec::new(), Vec::new()), "{network}");
            }
        }
    }

    #[test]
    fn registered_plugin_absent_from_the_record_is_missing() {
        let dir = fake_dir(Some(INSTALLED), &[]);
        let cfg = config(
            dir.path(),
            vec![plugin("gone@m"), plugin("demo-tool@demo-market")],
        );
        let (list, warnings) = check(&cfg, false);
        // 기록을 읽었는데 거기 없으니 찾을 수 없음입니다.
        assert_eq!(
            row(&list, "gone@m"),
            &PluginStatus::empty("gone@m", ItemKind::ClaudePlugin, Scope::Personal)
        );
        assert!(row(&list, "demo-tool@demo-market").found);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    // 기록이 없거나 읽지 못하면 등록한 플러그인은 모두 "알 수 없음"이고 경고는 한 번입니다.
    // 찾을 수 없음 결과(plugin.missing)가 생기지 않습니다.
    #[test]
    fn unreadable_or_missing_record_is_unknown_with_one_warning() {
        let now = chrono::Utc::now();
        let items = || vec![plugin("a@m"), plugin("demo-tool@demo-market")];
        let assert_unknown = |list: &[PluginStatus], label: &str| {
            assert_eq!(list.len(), 2, "{label}: {list:?}");
            for p in list {
                assert!(p.found, "{label}: {p:?}");
                assert_eq!(p.upstream, UpstreamState::Unknown, "{label}");
                assert_eq!(p.version, None, "{label}");
                assert_eq!(
                    p,
                    &PluginStatus::unknown(&p.name, ItemKind::ClaudePlugin, Scope::Personal),
                    "{label}"
                );
            }
            let findings = plugin_findings(list, now);
            assert!(
                findings.iter().all(|f| !f.id.starts_with("plugin.missing")),
                "{label}: {findings:?}"
            );
            assert!(findings.is_empty(), "{label}: {findings:?}");
        };

        // 읽을 수 없는 꼴: JSON이 아님, 빈 파일, 모양이 다른 JSON, 1 MiB 넘음
        let big = format!(
            r#"{{"plugins": {{}}, "pad": "{}"}}"#,
            "x".repeat(1024 * 1024 + 1)
        );
        for (label, text) in [
            ("JSON이 아님", "{"),
            ("빈 파일", ""),
            ("모양이 다름", r#"{"plugins": []}"#),
            ("1 MiB 넘음", big.as_str()),
        ] {
            let dir = fake_dir(Some(text), &[]);
            let (list, warnings) = check(&config(dir.path(), items()), false);
            assert_unknown(&list, label);
            assert_eq!(warnings, [UNREADABLE], "{label}");
        }
        // 보통 파일이 아닌 것(폴더, FIFO)과 끊어진 링크도 읽을 수 없음입니다.
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder.path().join("plugins/installed_plugins.json")).unwrap();
        let fifo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(fifo.path().join("plugins")).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(fifo.path().join("plugins/installed_plugins.json"))
            .status()
            .unwrap();
        assert!(made.success());
        let broken = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(broken.path().join("plugins")).unwrap();
        std::os::unix::fs::symlink(
            broken.path().join("gone.json"),
            broken.path().join("plugins/installed_plugins.json"),
        )
        .unwrap();
        for (label, dir) in [("폴더", &folder), ("FIFO", &fifo), ("끊어진 링크", &broken)] {
            let (list, warnings) = check(&config(dir.path(), items()), false);
            assert_unknown(&list, label);
            assert_eq!(warnings, [UNREADABLE], "{label}");
        }

        // 파일이 없으면 같은 줄에 경고는 "없어" 하나입니다. Claude 폴더 자체가 없어도 같습니다.
        let dir = fake_dir(None, &[]);
        let (list, warnings) = check(&config(dir.path(), items()), false);
        assert_unknown(&list, "파일 없음");
        assert_eq!(warnings, [MISSING]);
        let gone = dir.path().join("none");
        let (list, warnings) = check(&config(&gone, items()), true);
        assert_unknown(&list, "폴더 없음");
        assert_eq!(warnings, [MISSING]);
    }

    #[test]
    fn disabled_claude_reports_nothing() {
        let fx = MarketFixture::new("demo-market");
        write(
            &fx.claude().join("plugins/installed_plugins.json"),
            INSTALLED,
        );
        let mut cfg = config(
            &fx.claude(),
            vec![plugin("demo-tool@demo-market"), market("demo-market")],
        );
        cfg.claude.enabled = false;
        for network in [false, true] {
            assert_eq!(check(&cfg, network), (Vec::new(), Vec::new()));
        }
        // 기록 파일을 읽을 수 없어도 열지 않으니 경고가 없습니다.
        write(&fx.claude().join("plugins/installed_plugins.json"), "{");
        assert_eq!(check(&cfg, false), (Vec::new(), Vec::new()));
    }

    #[test]
    fn registered_marketplace_states() {
        let fx = MarketFixture::new("demo-market");
        std::fs::create_dir_all(fx.claude().join("plugins/marketplaces/plain-market")).unwrap();
        // `../x`가 가리킬 git 저장소를 마켓플레이스 폴더 밖에 둡니다.
        let outside = fx.claude().join("plugins/x");
        std::fs::create_dir_all(&outside).unwrap();
        git_cmd(&outside, &["init", "-q"]);
        // 등록한 Claude 플러그인이 없으니 읽을 수 없는 기록이 있어도 열지 않습니다.
        write(&fx.claude().join("plugins/installed_plugins.json"), "{");
        let cfg = config(
            &fx.claude(),
            vec![
                market("gone-market"),
                market("plain-market"),
                market("../x"),
                market("demo-market"),
            ],
        );
        let (list, warnings) = check(&cfg, false);
        assert!(warnings.is_empty(), "{warnings:?}");
        // 설정 순서 그대로입니다.
        let names: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            ["gone-market", "plain-market", "../x", "demo-market"]
        );
        // 폴더 없음, git이 아닌 폴더, 규칙에 맞지 않는 이름은 찾을 수 없음입니다.
        for name in ["gone-market", "plain-market", "../x"] {
            assert_eq!(
                row(&list, name),
                &PluginStatus::empty(name, ItemKind::Marketplace, Scope::Personal)
            );
        }
        // git 저장소면 찾았고 끝 커밋을 읽습니다. 오프라인이면 원본은 확인하지 않습니다. (줄은 있습니다)
        let m = row(&list, "demo-market");
        assert!(m.found);
        assert_eq!(m.kind, ItemKind::Marketplace);
        assert!(m.head.as_deref().is_some_and(|h| h.len() >= 7));
        assert_eq!(m.version, m.head);
        assert_eq!(m.upstream, UpstreamState::NotChecked);
    }

    // 닿을 수 없는 마켓플레이스 폴더(위 폴더의 권한이 000)는 없다는 것을 확인하지 못했으니 "알 수 없음"입니다.
    // 찾을 수 없음 결과(plugin.missing)가 생기지 않고, 마켓플레이스마다 확인하지 못했다는 경고(경로 없음)를 하나씩 남깁니다.
    #[cfg(unix)]
    #[test]
    fn unreachable_marketplace_folder_is_unknown_not_missing() {
        use std::os::unix::fs::PermissionsExt;

        let fx = MarketFixture::new("demo-market");
        let locked = fx.claude().join("plugins/marketplaces");
        let cfg = config(
            &fx.claude(),
            vec![market("demo-market"), market("other-market")],
        );
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // root는 권한과 상관없이 읽으므로 이 경우는 건너뜁니다.
        let reachable = std::fs::read_dir(&locked).is_ok();
        let (list, warnings) = check(&cfg, true);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !reachable {
            assert_eq!(
                warnings,
                [
                    "경고: 마켓플레이스 demo-market의 폴더에 닿지 못해 확인하지 못했습니다",
                    "경고: 마켓플레이스 other-market의 폴더에 닿지 못해 확인하지 못했습니다",
                ]
            );
            assert!(
                !warnings
                    .iter()
                    .any(|w| w.contains(fx.dir.path().to_str().unwrap())),
                "{warnings:?}"
            );
            assert_eq!(
                list,
                [
                    PluginStatus::unknown("demo-market", ItemKind::Marketplace, Scope::Personal),
                    PluginStatus::unknown("other-market", ItemKind::Marketplace, Scope::Personal)
                ]
            );
            let findings = plugin_findings(&list, chrono::Utc::now());
            assert!(
                findings.iter().all(|f| !f.id.starts_with("plugin.missing")),
                "{findings:?}"
            );
        }
    }

    // 마켓플레이스 폴더의 `.git`을 git이 쓸 수 없으면(빈 폴더) 둘러싼 저장소(git으로 둔 Claude 폴더)를 보지 않습니다.
    // 더 묻지 않고 "알 수 없음"과 경고 하나를 냅니다. 연결된 작업 폴더(worktree)의 뿌리는 그대로 점검합니다.
    #[test]
    fn a_marketplace_whose_git_cannot_be_used_is_not_checked_as_the_enclosing_repository() {
        let fx = MarketFixture::new("demo-market");
        // Claude 폴더를 원격(bare)이 있는 git 저장소로 만들고, 원본에는 한 커밋을 더 올려 둡니다.
        let claude = fx.claude();
        let origin = fx.dir.path().join("claude-origin.git");
        std::fs::create_dir(&origin).unwrap();
        git_cmd(&origin, &["init", "-q", "--bare"]);
        git_cmd(&claude, &["init", "-q"]);
        commit_file(&claude, "settings.json", "{}");
        git_cmd(
            &claude,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git_cmd(&claude, &["push", "-q", "-u", "origin", "main"]);
        git_cmd(
            fx.dir.path(),
            &["clone", "-q", origin.to_str().unwrap(), "claude-other"],
        );
        let other = fx.dir.path().join("claude-other");
        commit_file(&other, "two.txt", "2");
        git_cmd(&other, &["push", "-q", "origin", "main"]);
        assert_eq!(check_named_remote(&claude, "origin"), UpstreamState::Behind);
        // .git이 빈 폴더인 마켓플레이스입니다.
        let broken = claude.join("plugins/marketplaces/broken-market");
        std::fs::create_dir_all(broken.join(".git")).unwrap();
        std::fs::write(broken.join("note.txt"), "x").unwrap();
        // demo-market에서 만든 연결된 작업 폴더입니다. (그 가지는 origin/main을 따릅니다)
        let clone = claude.join("plugins/marketplaces/demo-market");
        let worktree = claude.join("plugins/marketplaces/wt-market");
        git_cmd(
            &clone,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "side",
                worktree.to_str().unwrap(),
                "origin/main",
            ],
        );

        let cfg = config(&claude, vec![market("broken-market"), market("wt-market")]);
        let (list, warnings) = check(&cfg, true);
        assert_eq!(
            row(&list, "broken-market"),
            &PluginStatus::unknown("broken-market", ItemKind::Marketplace, Scope::Personal)
        );
        assert_eq!(
            warnings,
            [
                "경고: 마켓플레이스 broken-market의 폴더에서 git 저장소를 읽지 못해 확인하지 못했습니다"
            ]
        );
        let wt = row(&list, "wt-market");
        assert!(wt.found && wt.head.is_some());
        assert_eq!(wt.upstream, UpstreamState::UpToDate);
        let findings = plugin_findings(&list, chrono::Utc::now());
        assert!(findings.is_empty(), "{findings:?}");
    }

    // 위와 같은데, 둘러싼 저장소(git으로 둔 Claude 폴더)가 그 마켓플레이스 폴더의 파일을 추적합니다.
    // 이때 git은 그 폴더를 둘러싼 저장소의 하위 폴더로 읽으므로, "이 폴더가 뿌리인 저장소가 아니다"로만 걸러집니다.
    // 둘러싼 저장소의 커밋과 원격은 읽지 않습니다.
    #[test]
    fn a_marketplace_whose_git_cannot_be_used_and_whose_files_are_tracked_above_is_not_checked() {
        let fx = MarketFixture::new("demo-market");
        // Claude 폴더를 원격(bare)이 있는 git 저장소로 만들고, 마켓플레이스 폴더의 파일을 커밋해 올립니다.
        let claude = fx.claude();
        let origin = fx.dir.path().join("claude-origin.git");
        std::fs::create_dir(&origin).unwrap();
        git_cmd(&origin, &["init", "-q", "--bare"]);
        git_cmd(&claude, &["init", "-q"]);
        let tracked = claude.join("plugins/marketplaces/tracked-market");
        std::fs::create_dir(&tracked).unwrap();
        commit_file(&claude, "plugins/marketplaces/tracked-market/note.txt", "x");
        git_cmd(
            &claude,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git_cmd(&claude, &["push", "-q", "-u", "origin", "main"]);
        // 원본에는 한 커밋을 더 올려 둡니다.
        git_cmd(
            fx.dir.path(),
            &["clone", "-q", origin.to_str().unwrap(), "claude-other"],
        );
        let other = fx.dir.path().join("claude-other");
        commit_file(&other, "two.txt", "2");
        git_cmd(&other, &["push", "-q", "origin", "main"]);
        // 커밋한 뒤에 그 폴더의 .git을 빈 폴더로 둡니다.
        std::fs::create_dir(tracked.join(".git")).unwrap();
        // 전제: git은 이 폴더를 둘러싼 저장소가 추적하는 하위 폴더로 읽고, 둘러싼 저장소로 견줬다면 커밋이 있고 뒤처졌습니다.
        let seen = crate::folder::inspect_git(&tracked).unwrap();
        assert!(seen.is_git);
        assert_eq!(
            seen.subdir.as_deref(),
            Some("plugins/marketplaces/tracked-market")
        );
        assert!(git_text(&claude, &["rev-parse", "--short", "HEAD"]).is_some());
        assert_eq!(check_named_remote(&claude, "origin"), UpstreamState::Behind);

        let cfg = config(&claude, vec![market("tracked-market")]);
        let (list, warnings) = check(&cfg, true);
        assert_eq!(
            list,
            [PluginStatus::unknown(
                "tracked-market",
                ItemKind::Marketplace,
                Scope::Personal
            )]
        );
        assert_eq!(
            (list[0].head.as_deref(), list[0].version.as_deref()),
            (None, None)
        );
        assert_eq!(
            warnings,
            [
                "경고: 마켓플레이스 tracked-market의 폴더에서 git 저장소를 읽지 못해 확인하지 못했습니다"
            ]
        );
        let findings = plugin_findings(&list, chrono::Utc::now());
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn registered_marketplace_is_compared_with_origin_only_online() {
        let fx = MarketFixture::new("demo-market");
        let cfg = config(&fx.claude(), vec![market("demo-market")]);
        let (list, _) = check(&cfg, true);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].upstream, UpstreamState::UpToDate);

        // 원본에 새 커밋이 생기면 Behind입니다.
        fx.push_new_commit();
        assert_eq!(check(&cfg, true).0[0].upstream, UpstreamState::Behind);

        // 마켓플레이스는 origin하고만 견줍니다. 원격 이름이 origin이 아니면 접속하지 않습니다.
        let folder = fx.claude().join("plugins/marketplaces/demo-market");
        git_cmd(&folder, &["remote", "rename", "origin", "hub"]);
        assert_eq!(check(&cfg, true).0[0].upstream, UpstreamState::NotChecked);
    }

    // 점검의 시한이 지났으면 마켓플레이스도 원본에 접속하지 않고 "확인 안 함"이며, 건너뛴 것이 gate에 남습니다.
    #[test]
    fn a_passed_deadline_skips_the_marketplace_comparison() {
        let fx = MarketFixture::new("demo-market");
        // 원본에 새 커밋이 있습니다. 견줬다면 Behind였습니다.
        fx.push_new_commit();
        let cfg = config(&fx.claude(), vec![market("demo-market")]);
        let mut gate = RemoteGate::new(true, Some(std::time::Instant::now()));
        let mut warnings = Vec::new();
        let list = check_claude_items(
            &cfg,
            &cfg.items.iter().collect::<Vec<_>>(),
            None,
            Path::new("/nonexistent-home"),
            &mut gate,
            &mut warnings,
        );
        assert_eq!(list[0].upstream, UpstreamState::NotChecked);
        assert!(list[0].found && list[0].head.is_some());
        assert!(gate.skipped());
        // 오프라인은 시한 때문에 건너뛴 것이 아닙니다.
        let mut offline = RemoteGate::new(false, Some(std::time::Instant::now()));
        let list = check_claude_items(
            &cfg,
            &cfg.items.iter().collect::<Vec<_>>(),
            None,
            Path::new("/nonexistent-home"),
            &mut offline,
            &mut warnings,
        );
        assert_eq!(list[0].upstream, UpstreamState::NotChecked);
        assert!(!offline.skipped());
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn company_marketplace_item_is_company_even_if_written_personal() {
        let fx = MarketFixture::new("demo-market");
        write(
            &fx.claude().join("plugins/installed_plugins.json"),
            r#"{"plugins": {"a@demo-market": [{"version": "1.0.0"}]}}"#,
        );
        let mut cfg = config(
            &fx.claude(),
            vec![plugin("a@demo-market"), market("demo-market")],
        );
        cfg.claude.company_marketplaces = vec!["demo-market".to_string()];
        let (list, _) = check(&cfg, false);
        assert_eq!(list.len(), 2);
        for p in &list {
            assert_eq!(p.scope, Scope::Company, "{p:?}");
        }
        // 회사 목록에서 빼면 적은 구분을 따릅니다. 구분을 적지 않은 항목은 회사입니다.
        cfg.claude.company_marketplaces.clear();
        cfg.items[0].scope = None;
        let (list, _) = check(&cfg, false);
        assert_eq!(row(&list, "a@demo-market").scope, Scope::Company);
        assert_eq!(row(&list, "demo-market").scope, Scope::Personal);
    }

    #[test]
    fn reads_installed_plugins_and_compares_marketplace_version() {
        let dir = fake_dir(Some(INSTALLED), &[("demo-market", MARKETPLACE)]);
        let (list, _) = check(
            &config(dir.path(), vec![plugin("demo-tool@demo-market")]),
            false,
        );
        assert_eq!(list.len(), 1);
        let p = &list[0];
        assert_eq!(p.name, "demo-tool@demo-market");
        assert_eq!(p.kind, ItemKind::ClaudePlugin);
        assert_eq!(p.version.as_deref(), Some("6.9.0"));
        assert_eq!(p.head.as_deref(), Some("abcdef1"));
        assert_eq!(p.latest.as_deref(), Some("7.0.1"));
        assert_eq!(p.upstream, UpstreamState::Behind);
        assert_eq!(p.marketplace.as_deref(), Some("demo-market"));
        assert_eq!(p.scope, Scope::Personal);
        assert!(p.found);
        assert_eq!(p.dirty, 0);
    }

    #[test]
    fn same_or_newer_version_is_up_to_date_and_missing_latest_is_unknown() {
        let installed = r#"{"plugins": {
            "same@demo-market": [{"version": "1.0.0"}],
            "newer@demo-market": [{"version": "3.0.0"}],
            "nolatest@demo-market": [{"version": "1.0.0"}],
            "nomarket@gone-market": [{"version": "1.0.0"}]
        }}"#;
        let listing = r#"{"plugins": [
            {"name": "same", "version": "1.0.0"},
            {"name": "newer", "version": "2.0.0"},
            {"name": "nolatest"}
        ]}"#;
        let dir = fake_dir(Some(installed), &[("demo-market", listing)]);
        let names = [
            "same@demo-market",
            "newer@demo-market",
            "nolatest@demo-market",
            "nomarket@gone-market",
        ];
        let cfg = config(dir.path(), names.iter().map(|n| plugin(n)).collect());
        let (list, _) = check(&cfg, false);
        let state = |name: &str| row(&list, name).upstream;
        assert_eq!(state("same@demo-market"), UpstreamState::UpToDate);
        assert_eq!(state("newer@demo-market"), UpstreamState::UpToDate);
        assert_eq!(state("nolatest@demo-market"), UpstreamState::Unknown);
        assert_eq!(state("nomarket@gone-market"), UpstreamState::Unknown);
        assert_eq!(row(&list, "nolatest@demo-market").latest, None);
    }

    // 회사·개인 마켓플레이스 목록으로 정하는 구분의 기본값입니다. (추천과 등록이 씁니다)
    #[test]
    fn scope_for_follows_the_marketplace_lists() {
        let cfg = ClaudeConfig {
            company_marketplaces: vec![" corp-MARKET ".to_string()],
            personal_marketplaces: vec![" Demo-Market ".to_string(), "corp-market".to_string()],
            ..ClaudeConfig::default()
        };
        // 회사 목록을 먼저 봅니다. 두 목록에 모두 있으면 회사입니다. 앞뒤 공백·대소문자는 무시합니다.
        assert_eq!(scope_for(&cfg, "Corp-Market"), Scope::Company);
        assert_eq!(scope_for(&cfg, "demo-market"), Scope::Personal);
        // 어느 목록에도 없으면 회사입니다. 모르는 마켓플레이스가 개인 보고서로 새지 않게 합니다.
        assert_eq!(scope_for(&cfg, "new-market"), Scope::Company);
        let empty = ClaudeConfig::default();
        assert_eq!(scope_for(&empty, "demo-market"), Scope::Company);
    }

    // 기록에 쓸 수 없는 키가 있어도 등록한 플러그인만 보므로 경고하지 않습니다.
    // 등록한 이름이 쓸 수 없는 모양이면, 읽을 때 건너뛴 키일 수 있어 찾을 수 없음으로 알리지 않습니다.
    #[test]
    fn unusable_keys_in_the_record_do_not_warn_or_count_as_missing() {
        let long_key = format!("{}@demo-market", "a".repeat(300));
        let installed = format!(
            r#"{{"plugins": {{
                "good@demo-market": [{{"version": "1.0.0"}}],
                "{long_key}": [{{"version": "1.0.0"}}],
                "bad\nname@demo-market": [{{"version": "1.0.0"}}],
                "": [{{"version": "1.0.0"}}]
            }}}}"#
        );
        let dir = fake_dir(Some(&installed), &[]);
        let cfg = config(
            dir.path(),
            vec![plugin("good@demo-market"), plugin(&long_key)],
        );
        let (list, warnings) = check(&cfg, false);
        assert_eq!(list.len(), 2);
        assert!(row(&list, "good@demo-market").found);
        assert_eq!(
            row(&list, &long_key),
            &PluginStatus::unknown(&long_key, ItemKind::ClaudePlugin, Scope::Personal)
        );
        assert!(warnings.is_empty(), "{warnings:?}");

        // 건너뛴 키가 없는 기록이면 쓸 수 없는 이름도 없다고 확인한 것입니다.
        let dir = fake_dir(Some(INSTALLED), &[]);
        let (list, _) = check(&config(dir.path(), vec![plugin(&long_key)]), false);
        assert!(!list[0].found);
    }

    #[test]
    fn marketplace_is_text_after_last_at() {
        let installed = r#"{"plugins": {"x@y@demo-market": [{"version": "1.0.0"}]}}"#;
        let dir = fake_dir(Some(installed), &[]);
        let (list, _) = check(&config(dir.path(), vec![plugin("x@y@demo-market")]), false);
        assert_eq!(list[0].name, "x@y@demo-market");
        assert_eq!(list[0].marketplace.as_deref(), Some("demo-market"));
    }

    #[test]
    fn install_path_never_appears() {
        let fx = MarketFixture::new("demo-market");
        write(
            &fx.claude().join("plugins/installed_plugins.json"),
            INSTALLED,
        );
        let cfg = config(
            &fx.claude(),
            vec![plugin("demo-tool@demo-market"), market("demo-market")],
        );
        let (list, _) = check(&cfg, true);
        assert_eq!(list.len(), 2);
        let json = serde_json::to_string(&list).unwrap();
        assert!(!json.contains("/fake/install/path"), "{json}");
        assert!(!json.contains("installPath"), "{json}");
        assert!(!json.contains(fx.dir.path().to_str().unwrap()), "{json}");
    }

    #[test]
    fn warnings_have_no_path_and_home_env_are_used_for_the_claude_dir() {
        // 홈 폴더 아래 기본 위치(`.claude`)의 깨진 기록은 경고로 모입니다. 경고에 경로는 없습니다.
        let home = tempfile::tempdir().unwrap();
        write(
            &home.path().join(".claude/plugins/installed_plugins.json"),
            "{ not json",
        );
        let cfg = Config {
            items: vec![plugin("demo-tool@demo-market")],
            ..Config::default()
        };
        let mut warnings = Vec::new();
        let list = check_claude_items(
            &cfg,
            &cfg.items.iter().collect::<Vec<_>>(),
            None,
            home.path(),
            &mut RemoteGate::new(false, None),
            &mut warnings,
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].upstream, UpstreamState::Unknown);
        assert_eq!(warnings, [UNREADABLE]);
        assert!(!warnings[0].contains(home.path().to_str().unwrap()));

        // env가 있으면 그 폴더를 읽습니다. (홈의 .claude는 읽지 않음)
        let other = fake_dir(Some(INSTALLED), &[]);
        let mut warnings = Vec::new();
        let list = check_claude_items(
            &cfg,
            &cfg.items.iter().collect::<Vec<_>>(),
            Some(other.path().as_os_str().to_owned()),
            home.path(),
            &mut RemoteGate::new(false, None),
            &mut warnings,
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].version.as_deref(), Some("6.9.0"));
        assert!(warnings.is_empty());
    }

    #[test]
    fn rows_follow_the_config_order_and_an_empty_install_list_is_still_found() {
        let installed = r#"{"plugins": {
            "zeta@demo-market": [{"version": "1.0.0"}],
            "alpha@demo-market": [],
            "mid@demo-market": [{"version": "1.0.0"}, {"version": "9.9.9"}]
        }}"#;
        let dir = fake_dir(Some(installed), &[]);
        let names = ["zeta@demo-market", "alpha@demo-market", "mid@demo-market"];
        let cfg = config(dir.path(), names.iter().map(|n| plugin(n)).collect());
        let (list, _) = check(&cfg, false);
        let got: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(got, names);
        assert!(list.iter().all(|p| p.found));
        assert_eq!(row(&list, "alpha@demo-market").version, None);
        // 첫 설치 정보만 씁니다.
        assert_eq!(
            row(&list, "mid@demo-market").version.as_deref(),
            Some("1.0.0")
        );
    }

    #[test]
    fn head_comes_from_commit_sha_when_it_looks_like_one() {
        let installed = r#"{"plugins": {
            "good@demo-market": [{"gitCommitSha": "abcdef1234567890abcdef1234567890abcdef12"}],
            "bad@demo-market": [{"gitCommitSha": "not a sha\n"}]
        }}"#;
        let dir = fake_dir(Some(installed), &[]);
        let cfg = config(
            dir.path(),
            vec![plugin("good@demo-market"), plugin("bad@demo-market")],
        );
        let (list, _) = check(&cfg, false);
        assert_eq!(
            row(&list, "good@demo-market").head.as_deref(),
            Some("abcdef1")
        );
        assert_eq!(row(&list, "bad@demo-market").head, None);
    }

    #[test]
    fn install_record_states() {
        // 폴더에 파일이 없으면 Missing입니다.
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            read_install_record(dir.path()),
            InstallRecord::Missing
        ));
        // 폴더 자체가 없어도 Missing입니다.
        let gone = dir.path().join("none");
        assert!(matches!(read_install_record(&gone), InstallRecord::Missing));

        // 해석하지 못하는 내용, 빈 파일은 Unreadable입니다.
        let dir = fake_dir(Some("{"), &[]);
        assert!(matches!(
            read_install_record(dir.path()),
            InstallRecord::Unreadable
        ));
        let dir = fake_dir(Some(""), &[]);
        assert!(matches!(
            read_install_record(dir.path()),
            InstallRecord::Unreadable
        ));
        // 모양이 다른 JSON도 Unreadable입니다.
        let dir = fake_dir(Some(r#"{"plugins": []}"#), &[]);
        assert!(matches!(
            read_install_record(dir.path()),
            InstallRecord::Unreadable
        ));
        // 1 MiB를 넘으면 Unreadable입니다.
        let big = format!(
            r#"{{"plugins": {{}}, "pad": "{}"}}"#,
            "x".repeat(1024 * 1024 + 1)
        );
        let dir = fake_dir(Some(&big), &[]);
        assert!(matches!(
            read_install_record(dir.path()),
            InstallRecord::Unreadable
        ));

        // 폴더 이름이 installed_plugins.json인 경우도 Unreadable입니다.
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("plugins/installed_plugins.json")).unwrap();
        assert!(matches!(
            read_install_record(dir.path()),
            InstallRecord::Unreadable
        ));

        // 쓸 수 없는 키(빈 키, 줄바꿈 같은 제어 문자가 있는 키, 200자를 넘는 키)는 세어서 건너뛰고,
        // 나머지는 키 순서로 냅니다.
        let long_key = format!("{}@m", "a".repeat(199));
        assert_eq!(long_key.chars().count(), 201);
        let installed = format!(
            r#"{{"plugins": {{
            "b@m": [{{"version": "2.0.0"}}],
            "a@m": [{{"version": "1.2.3", "gitCommitSha": "0123456789abcdef0123456789abcdef01234567"}}],
            "": [{{"version": "9.9.9"}}],
            "bad\nname@m": [{{"version": "9.9.9"}}],
            "{long_key}": [{{"version": "9.9.9"}}]
        }}}}"#
        );
        let dir = fake_dir(Some(&installed), &[]);
        let InstallRecord::Read { plugins, skipped } = read_install_record(dir.path()) else {
            panic!("읽혀야 합니다");
        };
        assert_eq!(skipped, 3);
        let keys: Vec<&str> = plugins.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["a@m", "b@m"]);
        assert_eq!(plugins[0].version.as_deref(), Some("1.2.3"));
        assert_eq!(plugins[0].head.as_deref(), Some("0123456"));
        assert_eq!(plugins[1].version.as_deref(), Some("2.0.0"));
        assert_eq!(plugins[1].head, None);
    }

    // 기록이 있는데 닿지 못하면 없음(Missing)이 아니라 읽지 못함(Unreadable)입니다.
    #[cfg(unix)]
    #[test]
    fn install_record_that_cannot_be_reached_is_unreadable() {
        use std::os::unix::fs::PermissionsExt;

        // 끊어진 링크
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("plugins")).unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("gone.json"),
            dir.path().join("plugins/installed_plugins.json"),
        )
        .unwrap();
        assert!(matches!(
            read_install_record(dir.path()),
            InstallRecord::Unreadable
        ));
        // 경고가 나지만 경로는 없고, 등록한 플러그인은 알 수 없음입니다.
        let (list, warnings) = check(&config(dir.path(), vec![plugin("a@m")]), false);
        assert_eq!(list.len(), 1);
        assert!(list[0].found);
        assert_eq!(warnings, [UNREADABLE]);

        // 닿을 수 없는 폴더(권한 000) 아래의 기록
        let dir = fake_dir(Some(INSTALLED), &[]);
        let locked = dir.path().join("plugins");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // root는 권한과 상관없이 읽으므로 이 경우는 건너뜁니다.
        let reachable = std::fs::read_dir(&locked).is_ok();
        let record = read_install_record(dir.path());
        let (list, warnings) = check(&config(dir.path(), vec![plugin("a@m")]), false);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !reachable {
            assert!(matches!(record, InstallRecord::Unreadable), "{record:?}");
            assert!(list[0].found);
            assert_eq!(warnings, [UNREADABLE]);
        }
    }

    #[test]
    fn split_key_takes_the_last_at() {
        assert_eq!(split_key("demo@demo-market"), ("demo", Some("demo-market")));
        assert_eq!(split_key("a@b@c"), ("a@b", Some("c")));
        assert_eq!(split_key("solo"), ("solo", None));
        assert_eq!(split_key("x@"), ("x@", None));
    }

    #[test]
    fn claude_dir_precedence() {
        let home = Path::new("/fake-home");
        let mut cfg = ClaudeConfig::default();
        // 아무것도 없으면 ~/.claude
        assert_eq!(
            claude_dir(&cfg, None, home),
            PathBuf::from("/fake-home/.claude")
        );
        // 환경변수
        assert_eq!(
            claude_dir(&cfg, Some(OsString::from("/env/claude")), home),
            PathBuf::from("/env/claude")
        );
        // 빈 환경변수는 없는 것으로 봅니다.
        assert_eq!(
            claude_dir(&cfg, Some(OsString::new()), home),
            PathBuf::from("/fake-home/.claude")
        );
        // 설정이 환경변수보다 먼저이고, `~`는 풀립니다.
        cfg.config_dir = Some("~/custom-claude".to_string());
        assert_eq!(
            claude_dir(&cfg, Some(OsString::from("/env/claude")), home),
            PathBuf::from("/fake-home/custom-claude")
        );
        cfg.config_dir = Some("/abs/claude".to_string());
        assert_eq!(claude_dir(&cfg, None, home), PathBuf::from("/abs/claude"));
    }

    // 원본(bare) → 작업 저장소(work) → 마켓플레이스 폴더(clone) 순으로 만듭니다.
    struct MarketFixture {
        dir: tempfile::TempDir,
    }

    impl MarketFixture {
        fn new(market: &str) -> MarketFixture {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            std::fs::create_dir(root.join("origin.git")).unwrap();
            git_cmd(&root.join("origin.git"), &["init", "-q", "--bare"]);
            std::fs::create_dir(root.join("work")).unwrap();
            git_cmd(&root.join("work"), &["init", "-q"]);
            commit_file(&root.join("work"), "one.txt", "1");
            let origin = root.join("origin.git");
            git_cmd(
                &root.join("work"),
                &["remote", "add", "origin", origin.to_str().unwrap()],
            );
            git_cmd(&root.join("work"), &["push", "-q", "-u", "origin", "main"]);
            // Claude 폴더는 claude/ 아래에 둡니다.
            let marketplaces = root.join("claude/plugins/marketplaces");
            std::fs::create_dir_all(&marketplaces).unwrap();
            git_cmd(
                &marketplaces,
                &["clone", "-q", origin.to_str().unwrap(), market],
            );
            MarketFixture { dir }
        }

        fn claude(&self) -> PathBuf {
            self.dir.path().join("claude")
        }

        fn push_new_commit(&self) {
            let work = self.dir.path().join("work");
            commit_file(&work, "two.txt", "2");
            git_cmd(&work, &["push", "-q", "origin", "main"]);
        }
    }

    #[test]
    fn invalid_marketplace_name_never_reads_outside_the_marketplaces_folder() {
        let dir = tempfile::tempdir().unwrap();
        // `../escape`가 가리킬 파일을 폴더 밖에 둡니다.
        write(
            &dir.path()
                .join("plugins/escape/.claude-plugin/marketplace.json"),
            r#"{"plugins": [{"name": "x", "version": "9.0.0"}]}"#,
        );
        write(
            &dir.path().join("plugins/installed_plugins.json"),
            r#"{"plugins": {"x@../escape": [{"version": "1.0.0"}]}}"#,
        );
        let (list, _) = check(&config(dir.path(), vec![plugin("x@../escape")]), false);
        assert_eq!(list.len(), 1);
        assert!(list[0].found);
        assert_eq!(list[0].latest, None);
        assert_eq!(list[0].upstream, UpstreamState::Unknown);
    }
}
