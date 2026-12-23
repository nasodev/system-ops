// 옛 모양의 설정을 읽어 새 모양으로 옮깁니다. 읽기 전용이고, 파일에 쓰는 일은 부르는 쪽이 저장할 때 합니다.
// 옛 모양: 그룹([[groups]])과 종류 지정([[projects]]에 group·project·kind만 있는 항목)
// - 그룹의 폴더는 훑을 폴더(suggest.roots)가 되고, 제외 목록은 숨긴 후보(suggest.hidden)가 됩니다.
//   그룹의 이름과 구분, 그 밖의 칸(tracker 등)은 버립니다. 등록한 프로젝트는 0개에서 시작합니다.
// - 종류 지정은 옮기지 않고 몇 개인지만 알립니다.
// - 수용 항목 가운데 결과 이름이 옛 모양(`<종류>:<그룹>/…`)인 것은 그대로 두고 알립니다.
// - [identity]의 옛 메일 칸(personal_emails, company_email_patterns)은 읽을 때 무시하고, 다음 저장에서 지워진다고 알립니다.
// - 맨 위 키 server와 github(더 쓰지 않는 [server], [github])는 값을 보지 않고 읽을 때 무시하고, 다음 저장에서 지워진다고 알립니다.
// 옛 모양: 플러그인([[plugins]])과 프로그램 목록([device] programs) — 장비 항목([[items]])이 됩니다.
// - git 플러그인은 도구, 실행 파일 플러그인은 프로그램, [device] programs의 이름은 프로그램(이름만)이 됩니다.
// - 같은 종류의 같은 이름이 이미 있으면 먼저 있는 것을 두고, 옮기지 않은 것은 이름을 알립니다.
// - 옮기면 안 되는 플러그인은 옮기지 않고 설정 파일에 그대로 둡니다. (KeptPlugin) 저장할 때마다 [[plugins]]로 다시 쓰고,
//   읽을 때마다 다시 봐서 까닭이 없어지면 그때 옮깁니다. 그 종류와 이름의 항목이 생기면 더 두지 않습니다.
//   - 회사로 적어 둔 실행 파일 플러그인인데 이 장비가 회사 장비로 정해져 있지 않을 때 (개인 보고서에 회사 것이 들어가지 않게)
//     그래서 이 일은 이 장비를 읽은 뒤에 합니다.
//   - git 플러그인의 견줄 원격이 다른 장비와 맞추던 원격(sync_remote)과 같을 때
//     (옮기면 점검할 때마다 그 원격에 접속하게 됩니다. 4단계의 점검은 그 원격에 접속하지 않았습니다)
//   그대로 둔 실행 파일 플러그인과 같은 이름의 프로그램은 등록이 거절합니다. (manage::add_item, Config::kept_plugin)
//   그대로 둔 git 플러그인에 적힌 구분은 그 옛 항목의 폴더(path)를 그 이름의 도구로 구분 없이 등록할 때만 씁니다.
//   이름만 같은 다른 폴더는 보통의 기본값입니다. (Config::kept_tool: manage::add_item, survey::tool_candidate)
// - 옮긴 git 플러그인의 다른 장비와 맞추던 원격은 버리고 알립니다. 수용 목록은 건드리지 않습니다.

use serde::{Deserialize, Serialize};

use super::{Config, ItemConfig, ItemKind, is_github_repo};
use crate::model::Scope;

// 옛 그룹 하나입니다. 이름은 수용 항목이 옛 모양인지 볼 때만 씁니다.
#[derive(Deserialize)]
struct OldGroup {
    #[serde(default)]
    name: String,
    path: String,
    #[serde(default)]
    exclude: Vec<String>,
}

// 옛 플러그인 종류입니다. (TOML에서는 "git", "binary")
#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum OldPluginKind {
    Git,
    Binary,
}

// 옛 플러그인 하나입니다. (TOML의 [[plugins]]) 칸의 모양은 4단계 그대로라, 그때 읽히던 설정은 그대로 읽힙니다.
#[derive(Deserialize)]
struct OldPlugin {
    name: String,
    kind: OldPluginKind,
    scope: Scope,
    // git 플러그인의 폴더입니다.
    #[serde(default)]
    path: Option<String>,
    // git 플러그인이 견주던 원격의 이름입니다. 없으면 origin이었습니다.
    #[serde(default)]
    remote: Option<String>,
    // 다른 장비와 맞추던 원격입니다. 옮기지 않습니다.
    #[serde(default)]
    sync_remote: Option<String>,
    // 실행 파일 플러그인의 명령입니다.
    #[serde(default)]
    command: Option<String>,
    // 최신 릴리스를 보던 GitHub 저장소(`owner/name`)입니다.
    #[serde(default)]
    github_repo: Option<String>,
}

// 옮기지 않고 설정 파일에 그대로 두는 옛 플러그인([[plugins]]) 하나입니다. (Config.kept_plugins)
// 장비 항목이 아닙니다. 점검하지 않고, 목록에 없고, 설정 검사도 보지 않습니다.
#[derive(Clone, Debug, PartialEq)]
pub struct KeptPlugin {
    // 옮기면 될 종류(도구·프로그램)와 이름입니다. 이 종류와 이름의 항목이 생기면 더 두지 않습니다.
    pub kind: ItemKind,
    pub name: String,
    // 파일에 적힌 표 그대로입니다. (이 판이 모르는 칸까지) 저장할 때 이것을 다시 씁니다.
    pub table: toml::Table,
}

impl KeptPlugin {
    // 옛 항목에 적힌 구분(표의 scope 칸)입니다. 읽힌 항목에는 언제나 있습니다.
    // 그대로 둔 git 플러그인의 폴더(path)를 같은 이름의 도구로 다시 등록할 때 구분의 기본값으로 씁니다. (Config::kept_tool)
    pub fn scope(&self) -> Option<Scope> {
        self.table.get("scope")?.clone().try_into().ok()
    }

    // 옛 항목에 적힌 폴더(표의 path 칸)입니다. 없거나 글이 아니면 None입니다.
    pub fn path(&self) -> Option<&str> {
        self.table.get("path")?.as_str()
    }
}

// 옛 [device]입니다. programs 칸이 없으면 None입니다. (그때는 코드에 든 목록을 썼고, 옮기지 않습니다)
#[derive(Deserialize)]
struct OldDevice {
    #[serde(default)]
    programs: Option<Vec<String>>,
}

// 설정 표에서 떼어 낸 옛 모양 항목입니다. (기본값은 옛 항목이 없는 것입니다)
#[derive(Default)]
pub(super) struct OldEntries {
    groups: Vec<OldGroup>,
    // 옮기지 않은 종류 지정의 개수입니다.
    kinds: usize,
    // [identity]에 옛 메일 칸이 있었는지입니다.
    old_identity_keys: bool,
    // 더 쓰지 않는 맨 위 키 server가 있었는지입니다. (값이 표가 아니어도, 안이 비어 있어도 있는 것입니다)
    old_server_key: bool,
    // 더 쓰지 않는 맨 위 키 github가 있었는지입니다.
    old_github_key: bool,
    // 옛 플러그인과, 파일에 적힌 그 표입니다. (설정 순서)
    plugins: Vec<(OldPlugin, toml::Table)>,
    // [device]의 programs입니다.
    device_programs: Option<Vec<String>>,
    // [device]가 있었는지입니다.
    device_table: bool,
}

// 더 쓰지 않는 [identity]의 옛 칸입니다.
const OLD_IDENTITY_KEYS: [&str; 2] = ["personal_emails", "company_email_patterns"];

// 설정 표(table)에서 옛 모양 항목을 떼어 냅니다. 남은 표는 새 모양의 Config로 읽을 수 있습니다.
// [[projects]]에는 새 등록 항목과 옛 종류 지정이 섞여 있을 수 있어서, 옛 것만 골라 뺍니다.
pub(super) fn take_old_entries(table: &mut toml::Table) -> anyhow::Result<OldEntries> {
    let groups = match table.remove("groups") {
        Some(value) => value.try_into()?,
        None => Vec::new(),
    };
    let mut kinds = 0;
    if let Some(toml::Value::Array(entries)) = table.get_mut("projects") {
        let before = entries.len();
        entries.retain(|entry| !is_old_kind(entry));
        kinds = before - entries.len();
    }
    // 옛 칸은 표에 그대로 둡니다. 새 모양의 IdentityConfig가 모르는 칸이라 읽을 때 무시되고, 저장하면 남지 않습니다.
    let old_identity_keys = table
        .get("identity")
        .and_then(toml::Value::as_table)
        .is_some_and(|identity| {
            OLD_IDENTITY_KEYS
                .iter()
                .any(|key| identity.contains_key(*key))
        });
    // 더 쓰지 않는 맨 위 키 server와 github는 있는지만 봅니다. 값이 표가 아니어도, 안이 비어 있어도 있는 것입니다.
    // 표에 그대로 둡니다. 새 모양의 Config가 모르는 키라 읽을 때 무시되고, 저장하면 남지 않습니다.
    let old_server_key = table.contains_key("server");
    let old_github_key = table.contains_key("github");
    let device_table = table.contains_key("device");
    let plugins = match table.remove("plugins") {
        Some(value) => old_plugins(value)?,
        None => Vec::new(),
    };
    let device_programs = match table.remove("device") {
        Some(value) => value.try_into::<OldDevice>()?.programs,
        None => None,
    };
    Ok(OldEntries {
        groups,
        kinds,
        old_identity_keys,
        old_server_key,
        old_github_key,
        plugins,
        device_programs,
        device_table,
    })
}

// 옛 플러그인을 읽고, 그대로 둘 때 다시 쓸 수 있게 적힌 표도 함께 돌려줍니다.
// 읽을 수 없는 항목(name·kind·scope가 없거나, 모르는 종류이거나, 값의 모양이 틀림)이 있으면 읽기 전체가 실패합니다.
// 표는 읽은 값에서 그대로 꺼냅니다. serde로 다시 바꾸면 날짜·시각 값이 글이 되어, 저장할 때 따옴표가 붙기 때문입니다.
// 표가 아닌 것(배열이 아닌 plugins, 표가 아닌 항목)은 전처럼 serde로 바꿔 그 오류로 실패합니다.
fn old_plugins(value: toml::Value) -> anyhow::Result<Vec<(OldPlugin, toml::Table)>> {
    let plugins: Vec<OldPlugin> = value.clone().try_into()?;
    let tables: Vec<toml::Table> = match value {
        toml::Value::Array(entries) => entries
            .into_iter()
            .map(|entry| match entry {
                toml::Value::Table(table) => Ok(table),
                other => other.try_into(),
            })
            .collect::<Result<_, _>>()?,
        other => other.try_into()?,
    };
    Ok(plugins.into_iter().zip(tables).collect())
}

// group과 project가 있고 name이 없으면 옛 종류 지정입니다.
fn is_old_kind(entry: &toml::Value) -> bool {
    entry.as_table().is_some_and(|t| {
        t.contains_key("group") && t.contains_key("project") && !t.contains_key("name")
    })
}

impl OldEntries {
    // 떼어 낸 항목을 새 모양의 설정에 옮기고 안내를 남깁니다. 이미 있는 폴더는 다시 넣지 않습니다.
    // 이 장비(cfg.this_device)를 정한 뒤에 부릅니다. (move_items)
    pub(super) fn move_into(self, cfg: &mut Config) {
        for group in &self.groups {
            push_new(&mut cfg.suggest.roots, &group.path);
            for name in &group.exclude {
                let hidden = format!("{}/{name}", group.path.trim_end_matches('/'));
                push_new(&mut cfg.suggest.hidden, &hidden);
            }
        }
        if !self.groups.is_empty() {
            cfg.notices.push(format!(
                "옛 그룹 {}개의 폴더를 훑을 폴더로 옮겼습니다. 등록한 프로젝트는 0개에서 시작합니다. 추천에서 골라 등록하세요",
                self.groups.len()
            ));
        }
        if self.kinds > 0 {
            cfg.notices.push(format!(
                "옛 종류 지정 {}개는 옮기지 않았습니다. 등록할 때 종류를 다시 적으세요",
                self.kinds
            ));
        }
        let old_accepted = cfg
            .accepted
            .iter()
            .filter(|item| self.names_old_group(&item.id))
            .count();
        if old_accepted > 0 {
            cfg.notices.push(format!(
                "수용 항목 {old_accepted}개가 옛 모양입니다. 새 결과 이름과 맞지 않습니다"
            ));
        }
        if self.old_identity_keys {
            cfg.notices.push(
                "[identity]의 personal_emails·company_email_patterns는 더 쓰지 않습니다. 다음에 저장할 때 지워집니다"
                    .to_string(),
            );
        }
        // 더 쓰지 않는 [server]와 [github]의 안내는 한 줄입니다. 있는 키에 따라 글 셋 가운데 하나입니다.
        let old_tables = match (self.old_server_key, self.old_github_key) {
            (true, true) => {
                Some("[server]·[github]는 더 쓰지 않습니다. 다음에 저장할 때 지워집니다")
            }
            (true, false) => Some("[server]는 더 쓰지 않습니다. 다음에 저장할 때 지워집니다"),
            (false, true) => Some("[github]는 더 쓰지 않습니다. 다음에 저장할 때 지워집니다"),
            (false, false) => None,
        };
        if let Some(notice) = old_tables {
            cfg.notices.push(notice.to_string());
        }
        self.move_items(cfg);
    }

    // 결과 이름의 `:` 뒤가 옛 그룹 이름과 `/`로 시작하는지 봅니다. (`vuln.package:mine/demo-api/…`)
    fn names_old_group(&self, id: &str) -> bool {
        let Some((_, rest)) = id.split_once(':') else {
            return false;
        };
        self.groups.iter().any(|g| {
            !g.name.is_empty()
                && rest
                    .strip_prefix(g.name.as_str())
                    .is_some_and(|after| after.starts_with('/'))
        })
    }

    // 옛 플러그인(설정 순서)과 [device] programs(적은 순서)를 이미 있는 [[items]] 뒤에 장비 항목으로 옮기고 안내를 남깁니다.
    // 옛 플러그인 하나는 이 순서로 정합니다.
    // 1. 옮기면 될 종류와 이름의 이 장비 항목(Config::find_local_item)이 이미 있으면(적힌 [[items]]이거나 앞서 옮긴 것) 옮기지도 두지도 않고 이름을 알립니다.
    // 2. 옮기면 안 되는 것(OldPlugin::kept)은 설정에 그대로 둡니다. (cfg.kept_plugins)
    // 3. 나머지는 옮깁니다.
    // [device] programs를 옮긴 뒤, 그대로 두려던 것 가운데 그 종류와 이름의 항목이 생긴 것은 1처럼 두지 않습니다.
    // (한 번 읽은 안내가 "그대로 두었다"와 "옮겼다"를 함께 말하지 않게. 읽고 저장하고 다시 읽어도 같게)
    // 옛 플러그인과 [device] programs는 이 장비의 것이라, 다른 장비에 적힌 같은 종류와 이름의 항목과는 견주지 않습니다.
    fn move_items(self, cfg: &mut Config) {
        let company_device = cfg
            .this_device()
            .is_some_and(|device| device.scope == Scope::Company);
        let (mut tools, mut programs) = (0, 0);
        // 이름이 겹쳐 옮기지 않은 것, 읽는 곳으로 옮기지 않은 github_repo의 플러그인 이름입니다.
        let (mut taken, mut bad_repos) = (Vec::new(), Vec::new());
        let mut kept = Vec::new();
        // 옮긴 git 플러그인에 다른 장비와 맞추던 원격이 적혀 있었는지입니다.
        let mut sync_dropped = false;
        for (plugin, table) in self.plugins {
            let kind = plugin.item_kind();
            if cfg.find_local_item(kind, &plugin.name).is_some() {
                push_new(&mut taken, &plugin.name);
                continue;
            }
            if plugin.kept(company_device) {
                kept.push(KeptPlugin {
                    kind,
                    name: plugin.name,
                    table,
                });
                continue;
            }
            match plugin.kind {
                OldPluginKind::Git => {
                    cfg.items.push(plugin.tool());
                    tools += 1;
                    sync_dropped |= written(&plugin.sync_remote).is_some();
                }
                OldPluginKind::Binary => {
                    cfg.items.push(plugin.program());
                    programs += 1;
                    if plugin.repo().is_some_and(|repo| !is_github_repo(repo)) {
                        bad_repos.push(plugin.name);
                    }
                }
            }
        }
        let mut listed = 0;
        let names = self.device_programs.as_deref().unwrap_or_default();
        for (i, name) in names.iter().enumerate() {
            // 같은 목록 안에서 되풀이한 이름은 한 번만 봅니다.
            if names[..i].contains(name) {
                continue;
            }
            if push_item(cfg, ItemConfig::new(ItemKind::Program, name)) {
                listed += 1;
            } else {
                push_new(&mut taken, name);
            }
        }
        kept.retain(|entry| {
            let clash = cfg.find_local_item(entry.kind, &entry.name).is_some();
            if clash {
                push_new(&mut taken, &entry.name);
            }
            !clash
        });
        // 그대로 둔 회사 실행 파일 플러그인(프로그램이 될 것)과 git 플러그인(도구가 될 것)의 이름입니다.
        let kept_names = |kind: ItemKind| {
            let mut names = Vec::new();
            for entry in kept.iter().filter(|entry| entry.kind == kind) {
                push_new(&mut names, &entry.name);
            }
            names
        };
        let (kept_company, kept_sync) = (kept_names(ItemKind::Program), kept_names(ItemKind::Tool));

        // 이 일이 남기는 안내입니다. 설정의 안내(notices)에 더합니다.
        let mut notes = Vec::new();
        let moved = tools + programs;
        if moved > 0 {
            notes.push(format!(
                "옛 플러그인 {moved}개를 장비 항목으로 옮겼습니다 (도구 {tools}개, 프로그램 {programs}개). 다음에 저장할 때 설정 파일이 새 모양이 됩니다"
            ));
        }
        if programs > 0 {
            notes.push(
                "실행 파일 플러그인은 프로그램이 됐습니다. 결과는 이 장비의 구분인 보고서에 program.… 이름으로 들어가고, 이 장비를 등록해야 점검되며, 명령이 없을 때는 결과 없이 상태만 보입니다"
                    .to_string(),
            );
        }
        if !kept_company.is_empty() {
            notes.push(format!(
                "회사로 적어 둔 실행 파일 플러그인 {}개는 옮기지 않고 설정에 그대로 두었습니다: {}. 이 장비가 회사 장비로 정해져 있지 않기 때문입니다. 이 장비를 회사 장비로 정하면 프로그램으로 옮겨집니다. 필요 없으면 설정 파일에서 그 [[plugins]] 항목을 지우세요",
                kept_company.len(),
                kept_company.join(", ")
            ));
        }
        if !kept_sync.is_empty() {
            notes.push(format!(
                "git 플러그인 {}개는 견줄 원격이 다른 장비와 맞추는 원격(sync_remote)과 같아 옮기지 않고 설정에 그대로 두었습니다: {}. 도구로 옮기면 점검할 때마다 그 원격에 접속하게 됩니다. 그래도 도구로 쓰려면 system-ops item add tool <폴더> --name <이름> --remote <원격 이름> 으로 같은 이름으로 등록하세요. 그러면 옛 항목은 사라집니다. 다른 이름으로 등록했거나 필요 없으면 설정 파일에서 그 [[plugins]] 항목을 지우세요",
                kept_sync.len(),
                kept_sync.join(", ")
            ));
        }
        if listed > 0 {
            notes.push(format!(
                "[device] programs의 프로그램 {listed}개를 등록한 프로그램으로 옮겼습니다"
            ));
        }
        if !taken.is_empty() {
            notes.push(format!(
                "이름이 겹쳐 옮기지 않은 옛 항목: {}",
                taken.join(", ")
            ));
        }
        for name in bad_repos {
            notes.push(format!(
                "{name}: github_repo가 owner/name 모양이 아니라 최신을 읽는 곳으로 옮기지 않았습니다"
            ));
        }
        if sync_dropped {
            notes
                .push("다른 장비와 맞추는 원격(sync_remote)은 더 쓰지 않아 무시합니다".to_string());
        }
        let old_ids = cfg
            .accepted
            .iter()
            .filter(|item| is_old_plugin_id(&item.id))
            .count();
        if old_ids > 0 {
            notes.push(format!(
                "수용 항목 {old_ids}개가 옛 플러그인 결과 이름입니다. 새 결과 이름과 맞지 않습니다"
            ));
        }
        // 그대로 둔 플러그인만 있는 설정에는 알리지 않습니다. (옮긴 것도 겹친 것도 없음)
        if self.device_table || moved > 0 || !taken.is_empty() {
            notes.push(
                "프로그램과 Claude 플러그인은 등록한 것만 점검합니다. 등록 화면의 항목 추천이나 system-ops item suggest 에서 골라 등록하세요"
                    .to_string(),
            );
        }
        cfg.notices.extend(notes);
        cfg.kept_plugins = kept;
    }
}

impl OldPlugin {
    // 옮기면 될 종류입니다. git 플러그인은 도구, 실행 파일 플러그인은 프로그램입니다.
    fn item_kind(&self) -> ItemKind {
        match self.kind {
            OldPluginKind::Git => ItemKind::Tool,
            OldPluginKind::Binary => ItemKind::Program,
        }
    }

    // 옮기지 않고 설정에 그대로 둘 플러그인인지입니다. (company_device: 이 장비가 등록한 회사 장비인지)
    // - 회사로 적어 둔 실행 파일 플러그인인데 이 장비가 회사 장비가 아닐 때
    // - git 플러그인의 견줄 원격(적은 remote, 없으면 origin)이 다른 장비와 맞추던 원격(sync_remote)과 같을 때
    //   (두 값은 앞뒤 공백을 떼고 견줍니다. 빈 sync_remote는 적지 않은 것입니다)
    fn kept(&self, company_device: bool) -> bool {
        match self.kind {
            OldPluginKind::Binary => self.scope == Scope::Company && !company_device,
            OldPluginKind::Git => written(&self.sync_remote).is_some_and(|sync| {
                let remote = written(&self.remote).unwrap_or_else(|| "origin".to_string());
                sync.trim() == remote.trim()
            }),
        }
    }

    // git 플러그인 → 도구입니다. 이름, 구분, 폴더가 그대로이고 원격은 origin이 아닐 때만 적습니다.
    fn tool(&self) -> ItemConfig {
        let mut item = ItemConfig::new(ItemKind::Tool, &self.name);
        item.scope = Some(self.scope);
        item.path = self.path.clone();
        item.remote = written(&self.remote).filter(|remote| remote != "origin");
        item
    }

    // 실행 파일 플러그인 → 프로그램입니다. 구분은 없어집니다. (이 장비의 구분을 따릅니다)
    // 명령은 이름과 다를 때만 적고, github_repo가 `owner/name` 모양이면 최신을 읽는 곳(`github:…`)이 됩니다.
    fn program(&self) -> ItemConfig {
        let mut item = ItemConfig::new(ItemKind::Program, &self.name);
        item.command = written(&self.command).filter(|command| *command != self.name);
        item.source = self
            .repo()
            .filter(|repo| is_github_repo(repo))
            .map(|repo| format!("github:{repo}"));
        item
    }

    // 적어 둔 github_repo입니다.
    fn repo(&self) -> Option<&str> {
        self.github_repo
            .as_deref()
            .filter(|repo| !repo.trim().is_empty())
    }
}

// 적어 둔 값 그대로입니다. 빈 글은 적지 않은 것(None)으로 봅니다. (새로 등록할 때와 같게)
fn written(value: &Option<String>) -> Option<String> {
    value.clone().filter(|v| !v.trim().is_empty())
}

// 저장할 때 다시 쓸 옛 플러그인([[plugins]])의 글입니다. 다시 쓸 것이 없으면 빈 글입니다.
// 이 장비에 옮기면 될 종류와 이름의 항목이 생긴 것은 빼서, 그 항목을 등록하는 저장에서 옛 항목이 사라지게 합니다.
pub(super) fn kept_text(cfg: &Config) -> Result<String, toml::ser::Error> {
    #[derive(Serialize)]
    struct Kept<'a> {
        plugins: Vec<&'a toml::Table>,
    }
    let plugins: Vec<&toml::Table> = cfg
        .kept_plugins
        .iter()
        .filter(|entry| cfg.find_local_item(entry.kind, &entry.name).is_none())
        .map(|entry| &entry.table)
        .collect();
    if plugins.is_empty() {
        return Ok(String::new());
    }
    toml::to_string(&Kept { plugins })
}

// 이 장비에 같은 종류의 같은 이름이 없을 때만 더하고 true를 돌려줍니다.
fn push_item(cfg: &mut Config, item: ItemConfig) -> bool {
    if cfg.find_local_item(item.kind, &item.name).is_some() {
        return false;
    }
    cfg.items.push(item);
    true
}

// 옛 플러그인 결과 이름(`plugin.<규칙>:<이름>`)인지 봅니다. 그 뒤의 결과 이름은 `:` 뒤에 `/`가 있습니다(`<종류>/<이름>`, 지금은 `<장비>/<종류>/<이름>`).
fn is_old_plugin_id(id: &str) -> bool {
    id.starts_with("plugin.")
        && id
            .split_once(':')
            .is_some_and(|(_, rest)| !rest.contains('/'))
}

fn push_new(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|v| v == value) {
        list.push(value.to_string());
    }
}
