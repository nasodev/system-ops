// 장비 항목(프로그램·도구·Claude 플러그인·마켓플레이스·스킬)과 항목 추천을 다루는 JSON API입니다. (/api 아래)
// 오류는 api.rs와 같이 {"error": "한국어 문구"}이고, 글에서는 실제 경로를 가립니다. (registration.rs의 refusal·scrub_set)
// 설정을 고치는 처리기는 모두 설정 자물쇠 안에서 합니다. 고치기·지우기는 manage가 점검 잠금 파일을 직접 잡고,
// 점검이 돌고 있으면 409입니다. 조사(item-suggestions)는 읽기만 하므로 자물쇠를 잡지 않고 별도 스레드에서 돕니다.
// 항목 하나는 `?device=…&kind=…&name=…` 쿼리로 가리킵니다. device를 적지 않았거나 비었으면 이 장비의 항목이고, 이 장비도 없으면
// 장비가 정해지지 않은 항목입니다. (이름에 `@`, `/`, 빈칸이 있어도 axum이 퍼센트 부호를 풀어 줍니다)
// 항목을 고친 답(ItemSaved)에는 그 저장이 끈 올려도 됨의 수(opinionsReverted)가 실립니다.

use std::collections::HashMap;
use std::path::Path as FsPath;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::AppState;
use super::api::{ApiError, load_config, parse, with_config_lock};
use super::registration::{
    PathBody, PathQuery, change_path, present, query_path, refusal, scrub_set,
};
use crate::agent::orders::{self, Look, Why};
use crate::config::{Config, ItemConfig, ItemKind, Opinion};
use crate::manage::{self, AddItem, EditItem, ItemRef};
use crate::mode::{self, Mode};
use crate::model::Scope;
use crate::survey::{ItemCandidate, SurveyEnv, linked_skill_counts, survey};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/items",
            post(add_item).put(edit_item).merge(delete(delete_item)),
        )
        .route("/api/item-suggestions", get(get_item_suggestions))
        .route(
            "/api/item-suggest/roots",
            post(add_root).merge(delete(remove_root)),
        )
        .route("/api/item-suggest/hidden", post(hide).merge(delete(unhide)))
}

// ---- 보이는 모양 ----

// 등록 화면에 보이는 항목입니다. 경로는 설정에 적힌 `~/…` 꼴 그대로입니다.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ItemView {
    pub kind: ItemKind,
    pub name: String,
    // Config::item_scope입니다. 프로그램은 구분 칸이 없습니다. (그 항목이 있는 장비의 구분을 따릅니다)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scope: Option<Scope>,
    // 회사 마켓플레이스의 것이라 구분을 고를 수 없습니다. (Config::company_locked)
    pub scope_locked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remote: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<String>,
    // 프로그램에 적힌 업데이트 방식의 값입니다. (ItemConfig::opinion) 프로그램에만 있습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub update: Option<Opinion>,
    // 보이는 업데이트 방식의 글입니다. (mode::mode_text) 프로그램에만 있습니다. 화면은 이 글을 그대로 보이고 스스로 짓지 않습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub update_text: Option<String>,
    // 업데이트 방식을 바꾸는 터미널 명령입니다. 자동 업데이트면 올려도 됨(allow)으로, 그 밖(올려도 됨, 잠금, 런타임 기본)이면
    // 자동 업데이트(auto)로 바꿉니다. 장비가 정해진 프로그램에만 있고, 이름을 감쌀 수 없으면 없습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub opinion_command: Option<String>,
    // 봇도 올리지 않는 장비(회사 서버, 회사 서버와 같은 ssh 별칭, ssh 별칭 없음)의 프로그램이면 true입니다.
    // 업데이트 방식과 상관없이 장비만 봅니다. 그 밖에는 칸째 없습니다. (update::target::refuse_device)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tell_only: Option<bool>,
    // 봇이 새 버전을 72시간 기다리지 않는 프로그램이면 true입니다. (ItemConfig::skips_wait) 그 밖에는 칸째 없습니다.
    // 보이기만 합니다. 켜고 끄는 것은 터미널의 명령뿐이라 더하기와 고치기의 본문에는 이 칸이 없습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub no_wait: Option<bool>,
    // 도구에 딸린 스킬 수입니다. 도구가 아니거나 다른 장비의 도구면 0입니다.
    pub skills: u32,
    // 그 항목이 있는 장비입니다. (Config::item_device) 장비가 정해지지 않은 항목은 칸을 빼지 않고 null입니다.
    pub device: Option<String>,
    // 처리 봇에게 넘겨 기다리는 것입니다. 프로그램에만 있고, 없거나 넘긴 것을 읽지 못하면 칸째 없습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub order: Option<ItemOrder>,
}

// 넘겨 기다리는 것의 버전, 까닭, 넘긴 때입니다.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ItemOrder {
    pub to: String,
    pub why: OrderWhy,
    pub at: DateTime<Utc>,
}

// orders::Why에서 화면에 내보내는 두 낱말입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum OrderWhy {
    Settled,
    Urgent,
}

// 그 항목의 화면 칸입니다. 기다리는 것이고 지금도 봇이 깔 수 있는 것만, 그 장비의 같은 이름 프로그램에 붙습니다.
fn order_of(cfg: &Config, item: &ItemConfig, looks: &[Look]) -> Option<ItemOrder> {
    if item.kind != ItemKind::Program {
        return None;
    }
    let device = cfg.item_device(item)?;
    let order = &looks
        .iter()
        .find(|look| {
            look.state == orders::State::Waiting
                && look.yours
                && look.order.device == device
                && look.order.name == item.name
        })?
        .order;
    let why = match order.why {
        Why::Settled => OrderWhy::Settled,
        Why::Urgent => OrderWhy::Urgent,
        Why::Unknown => return None,
    };
    Some(ItemOrder {
        to: order.to.as_str().to_string(),
        why,
        at: order.at,
    })
}

// 넘긴 것을 지금 때로 봅니다. 읽지 못하면 빈 것이라 어느 항목에도 칸이 없습니다.
fn order_looks(state: &AppState, cfg: &Config) -> Vec<Look> {
    orders::look(cfg, &state.data_dir, &state.config_path, Utc::now()).unwrap_or_default()
}

impl ItemView {
    fn new(
        cfg: &Config,
        item: &ItemConfig,
        counts: &HashMap<String, u32>,
        looks: &[Look],
    ) -> ItemView {
        // 수는 도구 이름으로 찾지만 스킬 폴더의 링크는 이 장비의 것입니다. 그래서 이 장비의 도구에만 붙이고,
        // 다른 장비에 남은 같은 이름의 도구는 0입니다.
        let counted = item.kind == ItemKind::Tool && cfg.is_local_item(item);
        ItemView {
            kind: item.kind,
            name: item.name.clone(),
            scope: if item.kind == ItemKind::Program {
                None
            } else {
                cfg.item_scope(item)
            },
            scope_locked: cfg.company_locked(item),
            path: item.path.clone(),
            remote: item.remote.clone(),
            command: item.command.clone(),
            source: item.source.clone(),
            update: (item.kind == ItemKind::Program).then(|| item.opinion()),
            update_text: mode::mode_text(cfg, item),
            opinion_command: mode::mode_of(item).and_then(|mode| {
                let to = match mode {
                    Mode::Auto => Opinion::Allow,
                    Mode::AutoAllowed | Mode::Locked | Mode::RuntimeDefault => Opinion::Notify,
                };
                crate::guide::opinion_command(&item.name, cfg.item_device(item)?, to)
            }),
            tell_only: tell_only(cfg, item).then_some(true),
            no_wait: item.skips_wait().then_some(true),
            skills: if counted {
                counts.get(&item.name).copied().unwrap_or(0)
            } else {
                0
            },
            device: cfg.item_device(item).map(str::to_string),
            order: order_of(cfg, item, looks),
        }
    }
}

// 등록한 장비의 프로그램인데 그 장비 탓에 올리지 않는지입니다. 장비를 정할 수 없는 항목은 아닙니다.
fn tell_only(cfg: &Config, item: &ItemConfig) -> bool {
    item.kind == ItemKind::Program
        && cfg
            .item_device(item)
            .and_then(|name| cfg.devices.iter().find(|device| device.name == name))
            .is_some_and(|device| crate::update::target::refuse_device(cfg, device).is_some())
}

// 항목을 고친 답입니다. 그 항목의 보이는 모양에 칸 하나를 더한 꼴입니다.
#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ItemSaved {
    #[serde(flatten)]
    pub item: ItemView,
    // 이 저장이 끈 올려도 됨의 수입니다.
    pub opinions_reverted: u32,
}

// 조사가 읽는 환경 변수 값입니다. CLAUDE_CONFIG_DIR은 그때그때 읽고, CODEX_HOME과 PATH는 서버가 열 때 읽어 둔 값입니다.
fn survey_env(state: &AppState) -> SurveyEnv<'_> {
    SurveyEnv {
        home: &state.home,
        claude_env: std::env::var_os("CLAUDE_CONFIG_DIR"),
        codex_env: state.codex_home.clone(),
        path_env: state.path_env.clone(),
    }
}

// 도구 이름 → 딸린 스킬 수입니다. 도구가 하나도 없으면 스킬 폴더를 읽지 않습니다.
fn skill_counts(state: &AppState, cfg: &Config) -> HashMap<String, u32> {
    if cfg.items.iter().any(|item| item.kind == ItemKind::Tool) {
        linked_skill_counts(cfg, &survey_env(state))
    } else {
        HashMap::new()
    }
}

// 등록한 항목 전체를 설정 순서대로 보입니다. 스킬 폴더를 읽으므로 멈춰 기다리는 코드입니다.
// 처리 봇에게 넘긴 것의 파일도 읽고, 넘긴 것이 있으면 봇의 기록과 보고서도 읽습니다.
pub(super) fn item_views(state: &AppState, cfg: &Config) -> Vec<ItemView> {
    let counts = skill_counts(state, cfg);
    let looks = order_looks(state, cfg);
    cfg.items
        .iter()
        .map(|item| ItemView::new(cfg, item, &counts, &looks))
        .collect()
}

// 방금 등록하거나 고친 항목 하나를 보입니다. 설정을 다시 읽어, 회사 마켓플레이스 같은 지금의 규칙을 따릅니다.
fn view_of(state: &AppState, item: &ItemConfig) -> Result<ItemView, ApiError> {
    let cfg = load_config(state)?;
    let counts = skill_counts(state, &cfg);
    let looks = order_looks(state, &cfg);
    Ok(ItemView::new(&cfg, item, &counts, &looks))
}

#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
struct ItemSuggestionsResponse {
    // 숨긴 후보도 hidden: true로 모두 넣습니다. 거르는 것은 화면이 합니다.
    candidates: Vec<ItemCandidate>,
    // 찾을 수 없었던 도구를 찾을 폴더입니다. 적힌 그대로입니다.
    missing_roots: Vec<String>,
    // 조사 중 알린 것입니다. 경로가 없는 글입니다.
    warnings: Vec<String>,
}

// ---- 항목 ----

// POST /api/items 본문입니다. 종류에 맞지 않는 칸은 manage가 거절합니다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AddItemBody {
    kind: ItemKind,
    name: Option<String>,
    scope: Option<Scope>,
    path: Option<String>,
    remote: Option<String>,
    command: Option<String>,
    source: Option<String>,
    // 항목이 있는 장비입니다. 없거나 빈 글이면 이 장비입니다.
    device: Option<String>,
}

// PUT /api/items 본문입니다. 없는 칸은 그대로 두고, command·source가 null이면 지웁니다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct EditItemBody {
    scope: Option<Scope>,
    path: Option<String>,
    remote: Option<String>,
    #[serde(default, deserialize_with = "present")]
    command: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    source: Option<Option<String>>,
}

// 항목 하나를 가리키는 쿼리입니다. (?device=…&kind=…&name=…) device를 적지 않았거나 비었으면 이 장비의 항목이고,
// 이 장비도 없으면 장비가 정해지지 않은 항목입니다. 모르는 종류와 모르는 칸은 읽기 실패라 같은 400입니다.
// 모르는 칸을 그냥 넘기면, device를 잘못 적은 요청이 이 장비에 있는 같은 이름의 항목을 고치거나 지웁니다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemQuery {
    kind: Option<ItemKind>,
    name: Option<String>,
    device: Option<String>,
}

// 쿼리가 가리키는 항목입니다. 장비는 적힌 그대로 넘기고, 빈 글은 manage가 적지 않은 것으로 봅니다. (target_device)
fn query_item(query: Result<Query<ItemQuery>, QueryRejection>) -> Result<ItemRef, ApiError> {
    match query {
        Ok(Query(ItemQuery {
            kind: Some(kind),
            name,
            device,
        })) => filled(name).map(|name| ItemRef { device, kind, name }),
        _ => None,
    }
    .ok_or_else(|| ApiError::bad_request("kind와 name이 필요합니다"))
}

async fn add_item(
    State(state): State<AppState>,
    body: Result<Json<AddItemBody>, JsonRejection>,
) -> Result<(StatusCode, Json<ItemView>), ApiError> {
    let body = parse(body)?;
    let view = with_config_lock(&state, move |state| {
        let cfg = load_config(state)?;
        let roots = scrub_set(state, &cfg, &[body.path.as_deref().unwrap_or_default()]);
        let req = AddItem {
            kind: body.kind,
            name: body.name,
            scope: body.scope,
            path: body.path,
            remote: body.remote,
            command: body.command,
            source: body.source,
            device: body.device,
            allow: None,
            no_wait: None,
        };
        let item = manage::add_item(&state.config_path, &state.home, &state.home, req)
            .map_err(|e| refusal(state, e, &roots))?;
        view_of(state, &item)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn edit_item(
    State(state): State<AppState>,
    query: Result<Query<ItemQuery>, QueryRejection>,
    body: Result<Json<EditItemBody>, JsonRejection>,
) -> Result<Json<ItemSaved>, ApiError> {
    let target = query_item(query)?;
    let body = parse(body)?;
    let view = with_config_lock(&state, move |state| {
        let cfg = load_config(state)?;
        let roots = scrub_set(state, &cfg, &[body.path.as_deref().unwrap_or_default()]);
        let req = EditItem {
            scope: body.scope,
            path: body.path,
            remote: body.remote,
            command: body.command,
            source: body.source,
            update: None,
            no_wait: None,
        };
        let (item, reverted) = manage::edit_item_from_screen(
            &state.config_path,
            &state.data_dir,
            &state.home,
            &state.home,
            target,
            req,
        )
        .map_err(|e| refusal(state, e, &roots))?;
        Ok(ItemSaved {
            item: view_of(state, &item)?,
            opinions_reverted: reverted as u32,
        })
    })
    .await?;
    Ok(Json(view))
}

async fn delete_item(
    State(state): State<AppState>,
    query: Result<Query<ItemQuery>, QueryRejection>,
) -> Result<StatusCode, ApiError> {
    let target = query_item(query)?;
    with_config_lock(&state, move |state| {
        let cfg = load_config(state)?;
        let roots = scrub_set(state, &cfg, &[]);
        manage::remove_item(&state.config_path, &state.data_dir, target)
            .map_err(|e| refusal(state, e, &roots))
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- 추천 ----

async fn get_item_suggestions(
    State(state): State<AppState>,
) -> Result<Json<ItemSuggestionsResponse>, ApiError> {
    let cfg = load_config(&state)?;
    // 폴더를 읽는 일은 멈춰 기다리는 코드라 별도 스레드에서 합니다. 설정을 고치지 않으므로 자물쇠는 필요 없습니다.
    let found = tokio::task::spawn_blocking(move || survey(&cfg, &survey_env(&state)))
        .await
        .map_err(|_| ApiError::internal("내부 오류"))?;
    Ok(Json(ItemSuggestionsResponse {
        candidates: found.candidates,
        missing_roots: found.missing_roots,
        warnings: found.warnings,
    }))
}

// 값이 비었거나 공백뿐인 쿼리는 없는 것으로 봅니다.
fn filled(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

async fn add_root(
    State(state): State<AppState>,
    body: Result<Json<PathBody>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    change_path(&state, parse(body)?.path, manage::add_tool_root).await
}

async fn remove_root(
    State(state): State<AppState>,
    query: Result<Query<PathQuery>, QueryRejection>,
) -> Result<StatusCode, ApiError> {
    let path = query_path(query)?;
    if path.trim().is_empty() {
        return Err(ApiError::bad_request("path가 필요합니다"));
    }
    change_path(&state, path, manage::remove_tool_root).await
}

// 숨긴 후보를 더하는 본문입니다. key는 후보의 key 칸 그대로입니다. (도구는 폴더, 그 밖은 이름)
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HiddenBody {
    kind: ItemKind,
    key: String,
}

// 숨긴 후보를 빼는 요청의 쿼리입니다. (?kind=…&key=…)
#[derive(Deserialize)]
struct HiddenQuery {
    kind: Option<ItemKind>,
    key: Option<String>,
}

fn query_hidden(
    query: Result<Query<HiddenQuery>, QueryRejection>,
) -> Result<(ItemKind, String), ApiError> {
    match query {
        Ok(Query(HiddenQuery {
            kind: Some(kind),
            key,
        })) => filled(key).map(|key| (kind, key)),
        _ => None,
    }
    .ok_or_else(|| ApiError::bad_request("kind와 key가 필요합니다"))
}

// 숨긴 후보 하나를 manage 함수로 바꿉니다. 도구의 key는 폴더라 글에서 가릴 폴더에 더합니다.
async fn change_hidden(
    state: &AppState,
    kind: ItemKind,
    key: String,
    work: fn(&FsPath, &FsPath, &FsPath, ItemKind, &str) -> anyhow::Result<()>,
) -> Result<StatusCode, ApiError> {
    with_config_lock(state, move |state| {
        let cfg = load_config(state)?;
        let inputs: &[&str] = if kind == ItemKind::Tool { &[&key] } else { &[] };
        let roots = scrub_set(state, &cfg, inputs);
        work(&state.config_path, &state.home, &state.home, kind, &key)
            .map_err(|e| refusal(state, e, &roots))
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn hide(
    State(state): State<AppState>,
    body: Result<Json<HiddenBody>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let body = parse(body)?;
    change_hidden(&state, body.kind, body.key, manage::hide_item).await
}

async fn unhide(
    State(state): State<AppState>,
    query: Result<Query<HiddenQuery>, QueryRejection>,
) -> Result<StatusCode, ApiError> {
    let (kind, key) = query_hidden(query)?;
    change_hidden(&state, kind, key, manage::unhide_item).await
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};

    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode};
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::super::{AppState, router};
    use crate::collect::device::{ProgramStatus, ProgramVersion};
    use crate::config::{ClaudeConfig, Config, HiddenItem, ItemConfig, ItemKind, Sources};
    use crate::model::Scope;
    use crate::net::UsedSources;
    use crate::plugins::PluginStatus;
    use crate::report::{DeviceSection, ReportFile, build_reports, read_report, write_report};

    const TOKEN: &str = "test-token-0123";
    const PORT: u16 = 4321;

    // 임시 설정·데이터·홈 폴더로 만든 시험 환경입니다. Codex 폴더와 PATH는 개발자 장비를 읽지 않게 비워 둡니다.
    struct Env {
        _dir: tempfile::TempDir,
        home: PathBuf,
        data: PathBuf,
        cfg_path: PathBuf,
        state: AppState,
    }

    // 시험에서 쓰는 설정입니다. 프로그램 항목은 두지 않고 Claude 점검은 끄고, 모든 조회 주소는 닫힌 포트를 가리킵니다.
    fn base_config() -> Config {
        let closed = "http://127.0.0.1:9".to_string();
        Config {
            claude: ClaudeConfig {
                enabled: false,
                ..ClaudeConfig::default()
            },
            sources: Sources {
                osv: closed.clone(),
                endoflife: closed.clone(),
                kev: closed.clone(),
                epss: closed.clone(),
                npm: closed.clone(),
                pypi: closed.clone(),
                packagist: closed.clone(),
                github_api: closed,
            },
            ..Config::default()
        }
    }

    fn env_with(cfg: Config) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let data = dir.path().join("data");
        let cfg_path = dir.path().join("config/config.toml");
        cfg.save(&cfg_path).unwrap();
        let mut state = AppState::new(cfg_path.clone(), data.clone(), home.clone()).unwrap();
        state.token = TOKEN.to_string();
        state.port = PORT;
        state.device = false; // 개발자 장비를 읽지 않습니다.
        state.codex_home = None; // 홈의 .codex를 읽습니다.
        state.path_env = None; // 프로그램을 찾지 않습니다.
        Env {
            _dir: dir,
            home,
            data,
            cfg_path,
            state,
        }
    }

    fn item(kind: ItemKind, name: &str) -> ItemConfig {
        ItemConfig::new(kind, name)
    }

    // 요청을 라우터에 바로 넣어 (상태 코드, JSON 본문)을 받습니다. 본문이 비면 Value::Null입니다.
    async fn call(
        env: &Env,
        method: Method,
        path: &str,
        body: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("host", format!("127.0.0.1:{PORT}"))
            .header("x-system-ops-token", TOKEN);
        let body = match body {
            Some(text) => {
                builder = builder.header("content-type", "application/json");
                Body::from(text.to_string())
            }
            None => Body::empty(),
        };
        let response = router(env.state.clone())
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| panic!("JSON이 아닌 응답: {}", String::from_utf8_lossy(&bytes)))
        };
        (status, value)
    }

    // 점검 잠금 파일을 다른 시험의 자식 프로세스가 잠깐 쥐고 있으면 409가 나올 수 있어, 잠시 기다렸다 다시 합니다.
    // 409를 확인하는 시험은 이 도우미를 쓰지 않고 call을 바로 부릅니다.
    async fn settled(
        env: &Env,
        method: Method,
        path: &str,
        body: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut result = call(env, method.clone(), path, body).await;
        for _ in 0..50 {
            if result.0 != StatusCode::CONFLICT {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            result = call(env, method.clone(), path, body).await;
        }
        result
    }

    async fn get(env: &Env, path: &str) -> (StatusCode, Value) {
        call(env, Method::GET, path, None).await
    }

    async fn post(env: &Env, path: &str, body: &str) -> (StatusCode, Value) {
        settled(env, Method::POST, path, Some(body)).await
    }

    async fn put(env: &Env, path: &str, body: &str) -> (StatusCode, Value) {
        settled(env, Method::PUT, path, Some(body)).await
    }

    async fn delete(env: &Env, path: &str) -> (StatusCode, Value) {
        settled(env, Method::DELETE, path, None).await
    }

    fn config_text(env: &Env) -> String {
        std::fs::read_to_string(&env.cfg_path).unwrap_or_default()
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    // 폴더를 git 저장소(커밋 하나)로 만듭니다.
    fn make_repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        crate::testutil::git_cmd(dir, &["init", "-q"]);
        crate::testutil::commit_file(dir, "README.md", "demo\n");
    }

    // 이 장비를 회사 장비로 등록합니다. (설정의 [[devices]]와 표시 파일) 프로그램은 이 장비의 구분을 따르므로,
    // 이 장비가 있어야 "프로그램 줄에는 scope가 없다"는 단언이 틀릴 수 있습니다.
    fn register_company_device(env: &Env) {
        let mut cfg = Config::load(&env.cfg_path).unwrap();
        cfg.devices.push(crate::config::DeviceEntry {
            name: "demo-mac".to_string(),
            kind: crate::model::DeviceKind::Pc,
            scope: Scope::Company,
            ssh: None,
        });
        cfg.save(&env.cfg_path).unwrap();
        crate::devices::write_marker(&env.cfg_path, "demo-mac").unwrap();
        let cfg = Config::load(&env.cfg_path).unwrap();
        assert_eq!(cfg.this_device().map(|d| d.scope), Some(Scope::Company));
    }

    // /api/config의 items를 가져옵니다.
    async fn config_items(env: &Env) -> Value {
        let (status, body) = get(env, "/api/config").await;
        assert_eq!(status, StatusCode::OK);
        body["items"].clone()
    }

    #[tokio::test]
    async fn config_lists_items_with_effective_scope() {
        let mut cfg = base_config();
        cfg.claude.company_marketplaces = vec!["demo-market".to_string()];
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        let mut plugin = item(ItemKind::ClaudePlugin, "a@demo-market");
        plugin.scope = Some(Scope::Personal); // 회사 마켓플레이스라 적힌 값과 상관없이 회사입니다.
        let mut program = item(ItemKind::Program, "demo-cli");
        program.command = Some("democli".to_string());
        program.source = Some("npm:demo-cli".to_string());
        let mut tool = item(ItemKind::Tool, "demo-tools");
        tool.path = Some("~/tools/demo-tools".to_string());
        tool.remote = Some("backup".to_string());
        tool.scope = Some(Scope::Personal);
        cfg.items = vec![program, plugin, tool];
        let env = env_with(cfg);
        register_company_device(&env);
        // 도구 안을 가리키는 스킬 링크가 하나 있습니다. (Codex 폴더는 홈의 .codex)
        let repo = env.home.join("tools/demo-tools");
        make_repo(&repo);
        write(&repo.join("skills/a/SKILL.md"), "demo");
        std::fs::create_dir_all(env.home.join(".codex/skills")).unwrap();
        symlink(repo.join("skills/a"), env.home.join(".codex/skills/a")).unwrap();

        let (status, body) = get(&env, "/api/config").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["items"],
            json!([
                { "kind": "program", "name": "demo-cli", "scopeLocked": false,
                  "command": "democli", "source": "npm:demo-cli", "update": "notify", "updateText": "자동 업데이트", "opinionCommand": "system-ops item edit program 'demo-cli' --device 'demo-mac' --update allow", "skills": 0, "device": "demo-mac" },
                { "kind": "claude-plugin", "name": "a@demo-market", "scope": "company",
                  "scopeLocked": true, "skills": 0, "device": "demo-mac" },
                { "kind": "tool", "name": "demo-tools", "scope": "personal", "scopeLocked": false,
                  "path": "~/tools/demo-tools", "remote": "backup", "skills": 1, "device": "demo-mac" },
            ])
        );
        assert_eq!(body["itemRoots"], json!(["~/tools"]));
        // 프로그램 줄에는 scope 칸이 없습니다.
        assert!(body["items"][0].get("scope").is_none(), "{body}");
    }

    #[tokio::test]
    async fn item_view_carries_the_opinion_only_for_programs() {
        let mut cfg = base_config();
        let mut on = item(ItemKind::Program, "demo-on");
        on.update = Some("allow".into());
        let mut skill = item(ItemKind::Skill, "demo-skill");
        skill.scope = Some(Scope::Company);
        cfg.items = vec![item(ItemKind::Program, "demo-cli"), on, skill];
        let items = config_items(&env_with(cfg)).await;
        assert_eq!(
            (&items[0]["update"], &items[1]["update"]),
            (&json!("notify"), &json!("allow"))
        );
        assert!(items[2].get("update").is_none(), "{items}");
    }

    #[tokio::test]
    async fn item_view_carries_no_wait_only_when_it_is_on() {
        let mut cfg = base_config();
        let mut on = item(ItemKind::Program, "demo-on");
        on.no_wait = true;
        cfg.items = vec![item(ItemKind::Program, "demo-cli"), on];
        let items = config_items(&env_with(cfg)).await;
        assert!(items[0].get("noWait").is_none(), "{items}");
        assert_eq!(items[1]["noWait"], json!(true));
    }

    #[tokio::test]
    async fn the_screen_api_takes_no_wait_neither_on_add_nor_on_edit() {
        let mut cfg = base_config();
        let mut on = item(ItemKind::Program, "demo-cli");
        on.no_wait = true;
        cfg.items.push(on);
        let env = env_with(cfg);
        register_company_device(&env);
        let before = config_text(&env);
        let bad = json!({ "error": "요청 형식이 맞지 않습니다" });
        for body in [
            r#"{"noWait":true}"#,
            r#"{"noWait":false}"#,
            r#"{"no_wait":true}"#,
        ] {
            let edit = "/api/items?kind=program&name=demo-cli";
            assert_eq!(
                call(&env, Method::PUT, edit, Some(body)).await,
                (StatusCode::BAD_REQUEST, bad.clone()),
                "{body}"
            );
            let add = body.replacen('{', r#"{"kind":"program","name":"demo-new","#, 1);
            assert_eq!(
                call(&env, Method::POST, "/api/items", Some(&add)).await,
                (StatusCode::BAD_REQUEST, bad.clone()),
                "{add}"
            );
        }
        assert_eq!(config_text(&env), before);
        // 화면에서 다른 칸을 고쳐도 켠 값이 남는다
        let (status, _) = put(
            &env,
            "/api/items?kind=program&name=demo-cli",
            r#"{"command":"demo2"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(config_text(&env).contains("no_wait = true"));
    }

    #[tokio::test]
    async fn item_view_carries_the_command_toward_the_other_opinion() {
        let mut cfg = base_config();
        let mut on = item(ItemKind::Program, "demo-on");
        on.update = Some("allow".into());
        let mut skill = item(ItemKind::Skill, "demo-skill");
        skill.scope = Some(Scope::Company);
        cfg.items = vec![item(ItemKind::Program, "demo-cli"), on, skill];
        let env = env_with(cfg);
        register_company_device(&env);
        let items = config_items(&env).await;
        let off = "system-ops item edit program 'demo-cli' --device 'demo-mac' --update allow";
        assert_eq!(items[0]["opinionCommand"], json!(off));
        assert!(
            items[1]["opinionCommand"]
                .as_str()
                .unwrap()
                .ends_with("'demo-on' --device 'demo-mac' --update auto")
        );
        assert!(items[2].get("opinionCommand").is_none(), "{items}");
    }

    #[tokio::test]
    async fn a_locked_program_offers_the_auto_command() {
        let mut cfg = base_config();
        let mut held = item(ItemKind::Program, "demo-cli");
        held.update = Some("never".into());
        cfg.items = vec![held];
        let env = env_with(cfg);
        register_company_device(&env);
        let items = config_items(&env).await;
        assert_eq!(items[0]["update"], json!("never"));
        assert_eq!(
            items[0]["opinionCommand"],
            json!("system-ops item edit program 'demo-cli' --device 'demo-mac' --update auto")
        );
    }

    #[tokio::test]
    async fn tell_only_is_there_only_for_devices_the_bot_cannot_reach() {
        use crate::model::DeviceKind;
        let mut cfg = base_config();
        cfg.devices = [
            (
                "demo-corp",
                DeviceKind::Server,
                Scope::Company,
                Some("demo-corp-alias"),
            ),
            (
                "demo-old",
                DeviceKind::Pc,
                Scope::Personal,
                Some("demo-corp-alias"),
            ),
            ("demo-bare", DeviceKind::Pc, Scope::Personal, None),
            (
                "demo-mini",
                DeviceKind::Pc,
                Scope::Personal,
                Some("demo-mini-alias"),
            ),
        ]
        .map(|(name, kind, scope, ssh)| crate::config::DeviceEntry {
            name: name.into(),
            kind,
            scope,
            ssh: ssh.map(str::to_string),
        })
        .to_vec();
        let on = |device: Option<&str>, kind: ItemKind, update: Option<&str>| ItemConfig {
            device: device.map(str::to_string),
            update: update.map(str::to_string),
            ..item(kind, "demo-cli")
        };
        // 업데이트 방식과 상관없이 장비만 본다. 끝의 둘은 장비 칸이 빈 프로그램과 프로그램이 아닌 항목이다.
        cfg.items = vec![
            on(Some("demo-corp"), ItemKind::Program, None),
            on(Some("demo-old"), ItemKind::Program, Some("allow")),
            on(Some("demo-bare"), ItemKind::Program, Some("never")),
            on(Some("demo-mini"), ItemKind::Program, None),
            on(None, ItemKind::Program, None),
            on(Some("demo-corp"), ItemKind::Skill, None),
        ];
        let env = env_with(cfg);
        let seen = |items: &Value| -> Vec<Option<Value>> {
            (0..6)
                .map(|at| items[at].get("tellOnly").cloned())
                .collect()
        };
        let want = vec![
            Some(json!(true)),
            Some(json!(true)),
            Some(json!(true)),
            None,
            None,
            None,
        ];
        // 이 장비가 없으면 장비 칸이 빈 항목은 장비가 정해지지 않은 것이라 칸이 없다.
        let items = config_items(&env).await;
        assert_eq!(seen(&items), want, "{items}");
        // 이 장비(별칭 없음)를 등록하면 그 항목은 이 장비의 것이고, 이 장비에는 별칭이 없어도 칸이 없다.
        register_company_device(&env);
        let items = config_items(&env).await;
        assert_eq!(items[4]["device"], json!("demo-mac"));
        assert_eq!(seen(&items), want, "{items}");
    }

    #[tokio::test]
    async fn an_item_without_a_decided_device_or_a_quotable_name_has_no_command() {
        let mut cfg = base_config();
        cfg.devices = vec![crate::config::DeviceEntry {
            name: "demo-mini".into(),
            kind: crate::model::DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: None,
        }];
        let mut dash = item(ItemKind::Program, "-demo");
        dash.device = Some("demo-mini".into());
        // 0: 이 장비가 없어 장비가 정해지지 않음, 1: 장비는 정해졌는데 이름을 감쌀 수 없음
        cfg.items = vec![item(ItemKind::Program, "demo-cli"), dash];
        let items = config_items(&env_with(cfg)).await;
        for at in [0, 1] {
            assert!(
                items[at].get("opinionCommand").is_none() && items[at]["update"] == json!("notify"),
                "{items}"
            );
        }
    }

    #[tokio::test]
    async fn add_edit_delete_round_trip() {
        let env = env_with(base_config());
        register_company_device(&env);
        let (status, body) = post(
            &env,
            "/api/items",
            r#"{"kind":"program","name":"demo-cli","command":"democli","source":"npm:demo-cli"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(
            body,
            json!({ "kind": "program", "name": "demo-cli", "scopeLocked": false,
                    "command": "democli", "source": "npm:demo-cli", "update": "notify", "updateText": "자동 업데이트", "opinionCommand": "system-ops item edit program 'demo-cli' --device 'demo-mac' --update allow", "skills": 0, "device": "demo-mac" })
        );
        assert_eq!(config_items(&env).await, json!([body]));

        // command는 바꾸고, source는 null로 지웁니다. (칸을 적지 않은 것은 그대로)
        let (status, body) = put(
            &env,
            "/api/items?kind=program&name=demo-cli",
            r#"{"command":"other","source":null}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body,
            json!({ "kind": "program", "name": "demo-cli", "scopeLocked": false,
                    "command": "other", "update": "notify", "updateText": "자동 업데이트", "opinionCommand": "system-ops item edit program 'demo-cli' --device 'demo-mac' --update allow", "skills": 0, "device": "demo-mac", "opinionsReverted": 0 })
        );
        let (status, body) = put(
            &env,
            "/api/items?kind=program&name=demo-cli",
            r#"{"source":"github:demo/demo-cli"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["command"], "other");
        assert_eq!(body["source"], "github:demo/demo-cli");

        // 스킬은 구분으로 등록하고 구분을 고칩니다.
        let (status, body) = post(
            &env,
            "/api/items",
            r#"{"kind":"skill","name":"demo-skill"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["scope"], "company");
        let (status, body) = put(
            &env,
            "/api/items?kind=skill&name=demo-skill",
            r#"{"scope":"personal"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["scope"], "personal");

        let (status, body) = delete(&env, "/api/items?kind=program&name=demo-cli").await;
        assert_eq!((status, body), (StatusCode::NO_CONTENT, Value::Null));
        let (status, _) = delete(&env, "/api/items?kind=skill&name=demo-skill").await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(config_items(&env).await, json!([]));
    }

    #[tokio::test]
    async fn query_addresses_names_with_at_slash_and_spaces() {
        let mut cfg = base_config();
        cfg.items = vec![
            item(ItemKind::ClaudePlugin, "a b@demo-market"),
            item(ItemKind::Skill, "a/b"),
            item(ItemKind::Skill, "a"),
        ];
        let env = env_with(cfg);

        let (status, body) = put(
            &env,
            "/api/items?kind=claude-plugin&name=a%20b%40demo-market",
            r#"{"scope":"personal"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["name"], "a b@demo-market");
        assert_eq!(body["scope"], "personal");
        let (status, body) = put(
            &env,
            "/api/items?kind=skill&name=a%2Fb",
            r#"{"scope":"personal"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["name"], "a/b");

        // 지우면 그 항목만 사라집니다. (이름이 비슷한 스킬 a는 남습니다)
        let (status, _) = delete(&env, "/api/items?kind=skill&name=a%2Fb").await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = delete(
            &env,
            "/api/items?kind=claude-plugin&name=a%20b%40demo-market",
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let items = config_items(&env).await;
        assert_eq!(items.as_array().unwrap().len(), 1, "{items}");
        assert_eq!(items[0]["name"], "a");
    }

    #[tokio::test]
    async fn refusals_map_to_status_codes() {
        let mut cfg = base_config();
        cfg.items = vec![
            item(ItemKind::Program, "demo-cli"),
            item(ItemKind::Skill, "demo-skill"),
        ];
        let env = env_with(cfg);
        register_company_device(&env);
        let before = config_text(&env);

        // 같은 이름은 400이고, 글은 manage의 글 그대로입니다.
        let (status, body) = post(
            &env,
            "/api/items",
            r#"{"kind":"program","name":"demo-cli"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let text = body["error"].as_str().unwrap().to_string();
        assert_eq!(text, "같은 이름의 프로그램이(가) 이미 있습니다");
        let direct = crate::manage::add_item(
            &env.cfg_path,
            &env.home,
            &env.home,
            crate::manage::AddItem {
                kind: ItemKind::Program,
                name: Some("demo-cli".to_string()),
                scope: None,
                path: None,
                remote: None,
                command: None,
                source: None,
                device: None,
                allow: None,
                no_wait: None,
            },
        )
        .unwrap_err();
        assert_eq!(text, format!("{direct:#}"));

        // 없는 항목은 고치기·지우기 모두 404입니다.
        let (status, body) = put(
            &env,
            "/api/items?kind=program&name=nope",
            r#"{"command":"x"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body["error"].as_str().unwrap().contains("nope"), "{body}");
        let (status, _) = delete(&env, "/api/items?kind=skill&name=nope").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        // 이름이 같아도 종류가 다르면 다른 항목입니다.
        let (status, _) = delete(&env, "/api/items?kind=tool&name=demo-cli").await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // 종류에 맞지 않는 칸은 400입니다. (지우겠다는 null도 마찬가지입니다)
        let (status, body) = put(
            &env,
            "/api/items?kind=skill&name=demo-skill",
            r#"{"command":null}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(!body["error"].as_str().unwrap().is_empty());
        let (status, _) = put(
            &env,
            "/api/items?kind=skill&name=demo-skill",
            r#"{"source":null}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // 모르는 칸과 읽을 수 없는 본문은 400입니다.
        let unreadable = json!({ "error": "요청 형식이 맞지 않습니다" });
        let (status, body) = post(
            &env,
            "/api/items",
            r#"{"kind":"skill","name":"x","extra":1}"#,
        )
        .await;
        assert_eq!((status, &body), (StatusCode::BAD_REQUEST, &unreadable));
        let (status, body) = post(&env, "/api/items", r#"{"kind":"nope","name":"x"}"#).await;
        assert_eq!((status, &body), (StatusCode::BAD_REQUEST, &unreadable));
        let (status, body) = put(
            &env,
            "/api/items?kind=program&name=demo-cli",
            r#"{"kind":"skill"}"#,
        )
        .await;
        assert_eq!((status, &body), (StatusCode::BAD_REQUEST, &unreadable));

        // 쿼리가 모자라거나 종류를 모르면 400입니다.
        let need = json!({ "error": "kind와 name이 필요합니다" });
        for uri in [
            "/api/items",
            "/api/items?kind=program",
            "/api/items?name=demo-cli",
            "/api/items?kind=nope&name=demo-cli",
            "/api/items?kind=tool&name=",
            "/api/items?kind=tool&name=%20%20",
        ] {
            let (status, body) = delete(&env, uri).await;
            assert_eq!((status, &body), (StatusCode::BAD_REQUEST, &need), "{uri}");
            let (status, body) = put(&env, uri, "{}").await;
            assert_eq!((status, &body), (StatusCode::BAD_REQUEST, &need), "{uri}");
        }

        // 지금까지 설정은 바뀌지 않았습니다.
        assert_eq!(config_text(&env), before);

        // 점검 잠금을 쥔 채 고치기·지우기는 409이고, 아무것도 바뀌지 않습니다.
        std::fs::create_dir_all(&env.data).unwrap();
        let held = std::fs::File::create(env.data.join("check.lock")).unwrap();
        held.try_lock().unwrap();
        let (status, body) = call(
            &env,
            Method::DELETE,
            "/api/items?kind=skill&name=demo-skill",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body, json!({ "error": "이미 점검 중입니다" }));
        let (status, _) = call(
            &env,
            Method::PUT,
            "/api/items?kind=skill&name=demo-skill",
            Some(r#"{"scope":"personal"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(config_text(&env), before);
    }

    // 옮기지 않고 둔 옛 회사 실행 파일 플러그인([[plugins]])과 같은 이름의 프로그램은 400이고, 글은 manage의 글 그대로입니다.
    // 설정 파일은 바뀌지 않습니다. (옛 항목이 명령·github_repo와 함께 그대로 남습니다)
    #[tokio::test]
    async fn a_program_named_like_a_kept_old_plugin_is_refused() {
        let env = env_with(base_config());
        let (status, body) = post(
            &env,
            "/api/devices",
            r#"{"name":"demo-mac","kind":"pc","scope":"personal","this":true}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // 이 장비가 개인 장비라 회사 실행 파일 플러그인은 설정에 그대로 둡니다.
        let plugin = "\n[[plugins]]\nname = \"corp-cli\"\nkind = \"binary\"\nscope = \"company\"\ncommand = \"/opt/demo/bin/corp-cli\"\ngithub_repo = \"demo-org/corp-cli\"\n";
        std::fs::write(&env.cfg_path, format!("{}{plugin}", config_text(&env))).unwrap();
        let before = config_text(&env);
        assert_eq!(Config::load(&env.cfg_path).unwrap().kept_plugins.len(), 1);

        for body in [
            r#"{"kind":"program","name":"corp-cli"}"#,
            r#"{"kind":"program","name":"corp-cli","command":"corp-cli-bin","source":"github:demo/corp-cli"}"#,
        ] {
            let (status, answer) = post(&env, "/api/items", body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
            assert_eq!(
                answer,
                json!({ "error": "같은 이름의 옛 [[plugins]] 항목이 설정에 남아 있습니다: corp-cli. 이 장비를 회사 장비로 정하면 그 항목이 프로그램으로 옮겨집니다. 따로 등록하려면 먼저 설정 파일에서 그 [[plugins]] 항목을 지우세요" })
            );
            assert_eq!(config_text(&env), before);
        }
        assert_eq!(config_items(&env).await, json!([]));
    }

    // 원격 이름(remote) 없이 등록하는 도구는 origin과 견줍니다. 원격이 backup뿐인 저장소는 이름을 적으라고 400입니다.
    #[tokio::test]
    async fn a_tool_without_origin_needs_a_remote_name() {
        let env = env_with(base_config());
        register_company_device(&env);
        let repo = env.home.join("tools/demo-kit");
        make_repo(&repo);
        crate::testutil::git_cmd(
            &repo,
            &[
                "remote",
                "add",
                "backup",
                "https://example.com/demo/demo-kit.git",
            ],
        );
        let before = config_text(&env);
        let (status, body) = post(
            &env,
            "/api/items",
            r#"{"kind":"tool","path":"~/tools/demo-kit","scope":"company"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(
            body,
            json!({ "error": "origin 원격이 없습니다. 견줄 원격의 이름을 적으세요: backup" })
        );
        assert_eq!(config_text(&env), before);
        // 원격 이름을 적으면 등록됩니다.
        let (status, body) = post(
            &env,
            "/api/items",
            r#"{"kind":"tool","path":"~/tools/demo-kit","scope":"company","remote":"backup"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["remote"], "backup");
    }

    // 화면이 하는 대로, 추천에 나온 도구 후보를 그 path와 remoteName(remote로)으로 등록하고 원격을 고칩니다.
    // 등록한 도구는 다음 추천에서 빠집니다.
    #[tokio::test]
    async fn a_suggested_tool_is_registered_and_edited_through_the_api() {
        let mut cfg = base_config();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        let env = env_with(cfg);
        register_company_device(&env);
        let repo = env.home.join("tools/demo-kit");
        make_repo(&repo);
        for (name, url) in [
            ("backup", "https://example.com/demo/backup.git"),
            ("origin", "https://example.com/demo/demo-kit.git"),
        ] {
            crate::testutil::git_cmd(&repo, &["remote", "add", name, url]);
        }
        let tool_candidate = |found: &Value| -> Option<Value> {
            found["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["kind"] == "tool" && c["name"] == "demo-kit")
                .cloned()
        };

        let (status, found) = get(&env, "/api/item-suggestions").await;
        assert_eq!(status, StatusCode::OK, "{found}");
        let candidate = tool_candidate(&found).unwrap_or_else(|| panic!("{found}"));
        assert_eq!(candidate["path"], "~/tools/demo-kit");
        assert_eq!(candidate["remoteName"], "origin");

        let body = json!({
            "kind": "tool",
            "path": candidate["path"],
            "scope": "personal",
            "remote": candidate["remoteName"],
        });
        let (status, view) = post(&env, "/api/items", &body.to_string()).await;
        assert_eq!(status, StatusCode::CREATED, "{view}");
        // origin은 적어 두지 않으므로 remote 칸이 없습니다.
        assert_eq!(
            view,
            json!({ "kind": "tool", "name": "demo-kit", "scope": "personal", "scopeLocked": false,
                    "path": "~/tools/demo-kit", "skills": 0, "device": "demo-mac" })
        );
        assert!(view.get("remote").is_none(), "{view}");

        let (status, view) = put(
            &env,
            "/api/items?kind=tool&name=demo-kit",
            r#"{"remote":"backup"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["remote"], "backup");
        assert_eq!(view["path"], "~/tools/demo-kit");
        // 고친 답은 보이는 모양에 끈 올려도 됨의 수(opinionsReverted)를 더한 꼴입니다.
        let mut listed = view.clone();
        let reverted = listed.as_object_mut().unwrap().remove("opinionsReverted");
        assert_eq!(reverted, Some(json!(0)), "{view}");
        assert_eq!(config_items(&env).await, json!([listed]));

        let (status, found) = get(&env, "/api/item-suggestions").await;
        assert_eq!(status, StatusCode::OK, "{found}");
        assert_eq!(tool_candidate(&found), None, "{found}");
    }

    #[tokio::test]
    async fn error_text_hides_folders() {
        let mut cfg = base_config();
        let mut tool = item(ItemKind::Tool, "demo-tools");
        tool.path = Some("~/tools/demo-tools".to_string());
        cfg.items = vec![tool];
        let env = env_with(cfg);
        register_company_device(&env);
        make_repo(&env.home.join("tools/demo-tools"));
        // 홈 밖의 없는 폴더입니다.
        let outside_parent = env.home.parent().unwrap().join("outside");
        let outside = outside_parent.join("nowhere");
        let real = outside.to_str().unwrap();

        let body = format!(r#"{{"kind":"tool","path":"{real}"}}"#);
        let (status, body) = post(&env, "/api/items", &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let text = body["error"].as_str().unwrap();
        assert!(!text.contains(real), "{text}");
        // 글에는 폴더 자리가 이름표로 남습니다. (없으면 이 시험은 아무것도 가리지 않은 것입니다)
        assert!(text.contains("<입력한 폴더>"), "{text}");
        assert!(!text.contains(outside_parent.to_str().unwrap()), "{text}");

        // 고칠 때 적은 폴더도 가립니다.
        let body = format!(r#"{{"path":"{real}"}}"#);
        let (status, body) = put(&env, "/api/items?kind=tool&name=demo-tools", &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let text = body["error"].as_str().unwrap();
        assert!(!text.contains(real), "{text}");

        // 도구를 찾을 폴더로 적은 폴더도 가립니다.
        let body = format!(r#"{{"path":"{real}"}}"#);
        let (status, body) = post(&env, "/api/item-suggest/roots", &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(!body["error"].as_str().unwrap().contains(real), "{body}");

        // `..`과 겹친 `/`를 넣어 적은 폴더는 다듬은 꼴로 글에 나옵니다. 그 꼴도 가립니다.
        let dotted = format!("{}/x/..//nowhere/", outside_parent.display());
        for (uri, body) in [
            (
                "/api/items",
                format!(r#"{{"kind":"tool","path":"{dotted}"}}"#),
            ),
            (
                "/api/item-suggest/roots",
                format!(r#"{{"path":"{dotted}"}}"#),
            ),
            ("/api/suggest/roots", format!(r#"{{"path":"{dotted}"}}"#)),
        ] {
            let (status, body) = post(&env, uri, &body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {body}");
            let text = body["error"].as_str().unwrap();
            assert!(text.contains("<입력한 폴더>"), "{uri} {text}");
            assert!(
                !text.contains(outside_parent.to_str().unwrap()),
                "{uri} {text}"
            );
        }
    }

    #[tokio::test]
    async fn suggestions_come_from_the_fake_home() {
        let mut cfg = base_config();
        cfg.item_suggest.roots = vec!["~/tools".to_string(), "~/nowhere".to_string()];
        cfg.item_suggest.hidden = vec![HiddenItem {
            kind: ItemKind::Skill,
            key: "demo-skill".to_string(),
        }];
        let mut env = env_with(cfg);
        // 가짜 홈: 스킬 설치 기록, 도구를 찾을 폴더의 저장소 하나와 저장소가 아닌 폴더 하나, PATH의 가짜 프로그램 하나
        write(
            &env.home.join(".agents/.skill-lock.json"),
            r#"{"version":3,"skills":{"demo-skill":{"source":"demo/demo-skills","sourceType":"github",
 "skillPath":"skills/demo-skill/SKILL.md","skillFolderHash":"0123456789abcdef0123456789abcdef01234567"}}}"#,
        );
        make_repo(&env.home.join("tools/demo-kit"));
        std::fs::create_dir_all(env.home.join("tools/plain")).unwrap();
        let node = env.home.join("bin/node");
        write(&node, "#!/bin/sh\nexit 1\n");
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
        env.state.path_env = Some(std::env::join_paths([env.home.join("bin")]).unwrap());

        let (status, body) = get(&env, "/api/item-suggestions").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let found = |kind: &str, name: &str| -> Value {
            body["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["kind"] == kind && c["name"] == name)
                .unwrap_or_else(|| panic!("{kind} {name} 후보가 없습니다: {body}"))
                .clone()
        };
        // 숨긴 스킬도 hidden: true로 나옵니다.
        let skill = found("skill", "demo-skill");
        assert_eq!(skill["hidden"], true);
        assert_eq!(skill["key"], "demo-skill");
        let kit = found("tool", "demo-kit");
        assert_eq!(kit["hidden"], false);
        assert_eq!(kit["path"], "~/tools/demo-kit");
        assert_eq!(kit["key"], "~/tools/demo-kit");
        assert_eq!(found("tool", "plain")["group"], "notTarget");
        assert_eq!(found("program", "node")["hidden"], false);
        assert_eq!(body["missingRoots"], json!(["~/nowhere"]));
        assert_eq!(body["warnings"], json!([]));
        // 개발자의 장비를 읽지 않아 그 밖의 후보는 없습니다.
        assert_eq!(body["candidates"].as_array().unwrap().len(), 4, "{body}");
        // 조사는 아무것도 쓰지 않습니다.
        assert!(!env.data.join("check.lock").exists());
    }

    #[tokio::test]
    async fn roots_and_hidden_endpoints() {
        let env = env_with(base_config());
        std::fs::create_dir_all(env.home.join("tools")).unwrap();

        // 도구를 찾을 폴더를 더하고 뺍니다.
        let (status, body) = post(&env, "/api/item-suggest/roots", r#"{"path":"~/tools"}"#).await;
        assert_eq!((status, body), (StatusCode::NO_CONTENT, Value::Null));
        let (_, config) = get(&env, "/api/config").await;
        assert_eq!(config["itemRoots"], json!(["~/tools"]));
        // 프로젝트를 훑을 폴더와는 따로입니다.
        assert_eq!(config["roots"], json!([]));
        let (_, found) = get(&env, "/api/item-suggestions").await;
        assert_eq!(found["missingRoots"], json!([]));
        let (status, _) = delete(&env, "/api/item-suggest/roots?path=~%2Ftools").await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, config) = get(&env, "/api/config").await;
        assert_eq!(config["itemRoots"], json!([]));
        // 목록에 없는 폴더를 빼면 400이고, 폴더가 없으면 더할 수 없습니다.
        let (status, body) = delete(&env, "/api/item-suggest/roots?path=~%2Ftools").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (status, _) = post(&env, "/api/item-suggest/roots", r#"{"path":"~/missing"}"#).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // 요청이 틀린 경우입니다.
        let (status, body) = delete(&env, "/api/item-suggest/roots").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body, json!({ "error": "path가 필요합니다" }));
        for uri in [
            "/api/item-suggest/roots?path=",
            "/api/item-suggest/roots?path=%20",
        ] {
            let (status, body) = delete(&env, uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(body, json!({ "error": "path가 필요합니다" }), "{uri}");
        }
        let (status, body) = post(&env, "/api/item-suggest/roots", r#"{"folder":"x"}"#).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body, json!({ "error": "요청 형식이 맞지 않습니다" }));

        // 후보를 숨기고 다시 보이게 합니다. 도구의 key는 폴더, 스킬의 key는 이름입니다.
        make_repo(&env.home.join("tools/demo-kit"));
        write(
            &env.home.join(".agents/.skill-lock.json"),
            r#"{"version":3,"skills":{"demo skill":{"source":"demo/demo-skills","sourceType":"github",
 "skillPath":"skills/demo/SKILL.md","skillFolderHash":"0123456789abcdef0123456789abcdef01234567"}}}"#,
        );
        post(&env, "/api/item-suggest/roots", r#"{"path":"~/tools"}"#).await;
        let hidden_of = |found: &Value, kind: &str| -> bool {
            found["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["kind"] == kind)
                .unwrap_or_else(|| panic!("{kind} 후보가 없습니다: {found}"))["hidden"]
                .as_bool()
                .unwrap()
        };
        let (_, found) = get(&env, "/api/item-suggestions").await;
        assert!(!hidden_of(&found, "tool"));
        assert!(!hidden_of(&found, "skill"));
        let (status, body) = post(
            &env,
            "/api/item-suggest/hidden",
            r#"{"kind":"tool","key":"~/tools/demo-kit"}"#,
        )
        .await;
        assert_eq!((status, body), (StatusCode::NO_CONTENT, Value::Null));
        let (status, _) = post(
            &env,
            "/api/item-suggest/hidden",
            r#"{"kind":"skill","key":"demo skill"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, found) = get(&env, "/api/item-suggestions").await;
        assert!(hidden_of(&found, "tool"));
        assert!(hidden_of(&found, "skill"));

        let (status, _) = delete(
            &env,
            "/api/item-suggest/hidden?kind=tool&key=~%2Ftools%2Fdemo-kit",
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) =
            delete(&env, "/api/item-suggest/hidden?kind=skill&key=demo%20skill").await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, found) = get(&env, "/api/item-suggestions").await;
        assert!(!hidden_of(&found, "tool"));
        assert!(!hidden_of(&found, "skill"));
        // 숨기지 않은 후보를 다시 보이게 하면 400입니다.
        let (status, body) =
            delete(&env, "/api/item-suggest/hidden?kind=skill&key=demo%20skill").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        for uri in [
            "/api/item-suggest/hidden",
            "/api/item-suggest/hidden?kind=skill",
            "/api/item-suggest/hidden?key=demo",
            "/api/item-suggest/hidden?kind=nope&key=demo",
            "/api/item-suggest/hidden?kind=tool&key=",
            "/api/item-suggest/hidden?kind=tool&key=%20",
        ] {
            let (status, body) = delete(&env, uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(body, json!({ "error": "kind와 key가 필요합니다" }), "{uri}");
        }
        let (status, body) = post(
            &env,
            "/api/item-suggest/hidden",
            r#"{"kind":"skill","key":"x","extra":1}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body, json!({ "error": "요청 형식이 맞지 않습니다" }));
    }

    // 빈 폴더와 빈 이름을 더하는 요청은 홈 폴더로 읽지 않고 manage의 글로 400입니다. 설정은 그대로입니다.
    #[tokio::test]
    async fn blank_roots_and_hidden_keys_are_refused() {
        let mut cfg = base_config();
        cfg.item_suggest.roots = vec!["~/tools".to_string()];
        let env = env_with(cfg);
        let before = config_text(&env);
        for (uri, body, text) in [
            (
                "/api/item-suggest/roots",
                r#"{"path":" "}"#,
                "폴더를 입력하세요",
            ),
            (
                "/api/item-suggest/roots",
                r#"{"path":""}"#,
                "폴더를 입력하세요",
            ),
            (
                "/api/item-suggest/hidden",
                r#"{"kind":"tool","key":""}"#,
                "폴더를 입력하세요",
            ),
            (
                "/api/item-suggest/hidden",
                r#"{"kind":"skill","key":"  "}"#,
                "이름을 입력하세요",
            ),
            // 프로젝트의 훑을 폴더와 숨긴 후보도 같습니다.
            ("/api/suggest/roots", r#"{"path":" "}"#, "폴더를 입력하세요"),
            ("/api/suggest/hidden", r#"{"path":""}"#, "폴더를 입력하세요"),
        ] {
            let (status, answer) = post(&env, uri, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {body}");
            assert_eq!(answer, json!({ "error": text }), "{uri} {body}");
        }
        assert_eq!(config_text(&env), before);
    }

    // 등록하지 않은 장비를 적은 등록과 지우기는 404입니다(고치기는 장비를 적지 않은 요청만 봅니다). 이 장비가 없는데 장비를 적지 않은 등록과 다른 장비에 프로그램이 아닌
    // 등록은 400이고, 가리킨 장비에 없는 항목은 그 항목이 있는 다른 장비를 덧붙인 404입니다.
    // 장비가 정해지지 않은 항목은 device 칸을 빼지 않고 null로 보입니다.
    #[tokio::test]
    async fn post_items_with_an_unknown_device_is_404() {
        let mut cfg = base_config();
        cfg.items = vec![item(ItemKind::Skill, "demo-skill")];
        let env = env_with(cfg);
        let (status, body) = post(
            &env,
            "/api/devices",
            r#"{"name":"demo-mini","kind":"pc","scope":"personal"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let before = config_text(&env);

        let (status, body) = post(
            &env,
            "/api/items",
            r#"{"kind":"program","name":"node","device":"demo-server"}"#,
        )
        .await;
        assert_eq!(
            (status, body),
            (
                StatusCode::NOT_FOUND,
                json!({ "error": "장비를 찾을 수 없습니다: demo-server" })
            )
        );
        for request in [
            r#"{"kind":"program","name":"node"}"#,
            r#"{"kind":"program","name":"node","device":""}"#,
        ] {
            let (status, body) = post(&env, "/api/items", request).await;
            assert_eq!(
                (status, body),
                (
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "이 장비를 등록하지 않았습니다. 이 장비를 먼저 등록하세요. 다른 장비의 프로그램이면 --device <장비 이름>을 붙이세요" })
                ),
                "{request}"
            );
        }
        let (status, body) = post(
            &env,
            "/api/items",
            r#"{"kind":"skill","name":"demo-other","device":"demo-mini"}"#,
        )
        .await;
        assert_eq!(
            (status, body),
            (
                StatusCode::BAD_REQUEST,
                json!({ "error": "다른 장비에는 아직 프로그램만 등록할 수 있습니다. 도구, Claude 플러그인, 마켓플레이스, 스킬은 이 장비 것만 등록합니다" })
            )
        );
        assert_eq!(config_text(&env), before);

        let (status, body) = post(
            &env,
            "/api/items",
            r#"{"kind":"program","name":"node","device":"demo-mini"}"#,
        )
        .await;
        assert_eq!(
            (status, body),
            (
                StatusCode::CREATED,
                json!({ "kind": "program", "name": "node", "scopeLocked": false, "update": "notify", "updateText": "안내만 (ssh 별칭 없음)", "opinionCommand": "system-ops item edit program 'node' --device 'demo-mini' --update auto", "tellOnly": true, "skills": 0, "device": "demo-mini" })
            )
        );
        let items = config_items(&env).await;
        assert_eq!(items[0]["name"], "demo-skill", "{items}");
        assert_eq!(items[0].get("device"), Some(&Value::Null), "{items}");

        let (status, body) =
            delete(&env, "/api/items?device=demo-server&kind=program&name=node").await;
        assert_eq!(
            (status, body),
            (
                StatusCode::NOT_FOUND,
                json!({ "error": "장비를 찾을 수 없습니다: demo-server" })
            )
        );
        let (status, body) = put(
            &env,
            "/api/items?kind=program&name=node",
            r#"{"source":"endoflife:nodejs"}"#,
        )
        .await;
        assert_eq!(
            (status, body),
            (
                StatusCode::NOT_FOUND,
                json!({ "error": "장비 항목을 찾을 수 없습니다: 프로그램 node. 다른 장비의 항목이면 --device <장비>를 붙이세요 (있는 장비: demo-mini)" })
            )
        );
        let (status, body) =
            delete(&env, "/api/items?device=demo-mini&kind=program&name=node").await;
        assert_eq!((status, body), (StatusCode::NO_CONTENT, Value::Null));
        assert_eq!(config_items(&env).await.as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn delete_purges_report_rows() {
        let mut cfg = base_config();
        let mut tool = item(ItemKind::Tool, "demo");
        tool.path = Some("~/tools/demo".to_string());
        cfg.items = vec![
            tool,
            item(ItemKind::Skill, "demo"),
            item(ItemKind::Program, "demo"),
        ];
        let env = env_with(cfg);
        register_company_device(&env);
        std::fs::create_dir_all(env.home.join("tools/demo")).unwrap();
        // 두 보고서에 도구·스킬·프로그램 `demo`의 줄을 둡니다.
        let now = chrono::Utc::now();
        for file in [ReportFile::Personal, ReportFile::Local] {
            let (personal, local) =
                build_reports(&[], &[], &[], &[], &UsedSources::default(), &[], now);
            let mut report = if file == ReportFile::Local {
                local
            } else {
                personal
            };
            for kind in [ItemKind::Tool, ItemKind::Skill] {
                report.plugins.push(PluginStatus {
                    device: "demo-mac".to_string(),
                    ..PluginStatus::empty("demo", kind, file.scope())
                });
            }
            report.devices.push(DeviceSection::read(
                "demo-mac",
                now,
                None,
                vec![ProgramVersion {
                    version: Some("1.0.0".to_string()),
                    ..ProgramVersion::new("demo", ProgramStatus::Unknown)
                }],
            ));
            write_report(&env.data, &report).unwrap();
        }
        // 지우는 길이 파일을 고치는지를 보므로 /api/reports 대신 두 보고서 파일을 읽습니다.
        let saved = |file| read_report(&env.data, file).unwrap().unwrap();
        for file in [ReportFile::Personal, ReportFile::Local] {
            assert_eq!(saved(file).plugins.len(), 2, "{file:?}");
        }

        let (status, _) = delete(&env, "/api/items?kind=tool&name=demo").await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        // 도구의 줄만 사라지고, 같은 이름의 스킬과 프로그램의 줄은 남습니다.
        for file in [ReportFile::Personal, ReportFile::Local] {
            let after = saved(file);
            let plugins: Vec<(ItemKind, &str)> = after
                .plugins
                .iter()
                .map(|p| (p.kind, p.name.as_str()))
                .collect();
            assert_eq!(plugins, [(ItemKind::Skill, "demo")], "{file:?}");
            let programs: Vec<&str> = after.devices[0]
                .programs
                .iter()
                .map(|p| p.name.as_str())
                .collect();
            assert_eq!(programs, ["demo"], "{file:?}");
        }
    }

    // 쿼리의 칸 이름을 잘못 적은 요청은 400이고 아무것도 바꾸지 않습니다. 잘못 적은 device를 적지 않은 것으로 읽으면,
    // 다른 장비의 항목을 가리키려던 요청이 이 장비에 있는 같은 이름의 항목을 지우거나 고칩니다.
    #[tokio::test]
    async fn a_misspelled_query_key_is_400_and_changes_nothing() {
        let env = env_with(base_config());
        register_company_device(&env);
        let (status, body) = post(
            &env,
            "/api/devices",
            r#"{"name":"demo-mini","kind":"pc","scope":"personal"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // 이 장비(demo-mac)와 demo-mini에 같은 이름의 프로그램을 둡니다.
        for request in [
            r#"{"kind":"program","name":"node"}"#,
            r#"{"kind":"program","name":"node","device":"demo-mini"}"#,
        ] {
            let (status, body) = post(&env, "/api/items", request).await;
            assert_eq!(status, StatusCode::CREATED, "{request} {body}");
        }
        // 두 보고서에 두 장비의 node 줄을 둡니다.
        let now = chrono::Utc::now();
        for file in [ReportFile::Personal, ReportFile::Local] {
            let (personal, local) =
                build_reports(&[], &[], &[], &[], &UsedSources::default(), &[], now);
            let mut report = if file == ReportFile::Local {
                local
            } else {
                personal
            };
            for device in ["demo-mac", "demo-mini"] {
                report.devices.push(DeviceSection::read(
                    device,
                    now,
                    None,
                    vec![ProgramVersion {
                        version: Some("1.0.0".to_string()),
                        ..ProgramVersion::new("node", ProgramStatus::Unknown)
                    }],
                ));
            }
            write_report(&env.data, &report).unwrap();
        }
        let config_before = config_text(&env);
        // 고치는 길이 파일을 고치는지를 보므로 /api/reports 대신 두 보고서 파일을 읽습니다.
        let saved = || {
            [ReportFile::Personal, ReportFile::Local]
                .map(|file| read_report(&env.data, file).unwrap().unwrap())
        };
        let reports_before = saved();
        for report in &reports_before {
            assert_eq!(report.devices.len(), 2, "{report:?}");
        }

        let need = json!({ "error": "kind와 name이 필요합니다" });
        let (status, body) =
            delete(&env, "/api/items?devcie=demo-mini&kind=program&name=node").await;
        assert_eq!((status, body), (StatusCode::BAD_REQUEST, need.clone()));
        let (status, body) = put(
            &env,
            "/api/items?devcie=demo-mini&kind=program&name=node",
            r#"{"source":"endoflife:nodejs"}"#,
        )
        .await;
        assert_eq!((status, body), (StatusCode::BAD_REQUEST, need));
        assert_eq!(config_text(&env), config_before);
        assert_eq!(saved(), reports_before);
    }

    // 스킬 수는 이름으로 찾지만 스킬 폴더의 링크는 이 장비의 것이라, 다른 장비에 남은 같은 이름의 도구는 0입니다.
    #[test]
    fn a_tool_of_another_device_shows_no_skill_count() {
        let device = |name: &str| crate::config::DeviceEntry {
            name: name.to_string(),
            kind: crate::model::DeviceKind::Pc,
            scope: Scope::Company,
            ssh: None,
        };
        let local = ItemConfig {
            path: Some("~/tools/demo-kit".to_string()),
            ..item(ItemKind::Tool, "demo-kit")
        };
        let other = ItemConfig {
            device: Some("demo-mini".to_string()),
            ..local.clone()
        };
        let cfg = Config {
            devices: vec![device("demo-mac"), device("demo-mini")],
            this_device: Some("demo-mac".to_string()),
            items: vec![local.clone(), other.clone()],
            ..Config::default()
        };
        let counts = std::collections::HashMap::from([("demo-kit".to_string(), 2)]);
        assert_eq!(super::ItemView::new(&cfg, &local, &counts, &[]).skills, 2);
        assert_eq!(super::ItemView::new(&cfg, &other, &counts, &[]).skills, 0);
    }

    #[tokio::test]
    async fn a_save_that_cannot_take_the_save_lock_is_409_with_the_save_text() {
        let env = env_with(base_config());
        let before = config_text(&env);
        let _held = crate::save_lock::testing::hold(&env.cfg_path);
        crate::save_lock::testing::set_wait(&env.cfg_path, std::time::Duration::from_millis(30));
        let busy = json!({ "error": "저장하지 않았습니다. 다른 명령이나 화면 서버가 설정을 저장하고 있습니다. 잠시 뒤에 다시 하세요" });
        // 이 파일의 저장하는 길 모두다. 점검 잠금을 쥐지 않는 길(등록)과 쥐는 길(고치기, 지우기) 모두 409이고
        // 아무것도 바뀌지 않는다. 요청은 저장 함수까지 닿아야 한다(처리기가 먼저 거절하는 본문이나 쿼리가 아니다).
        let item = "/api/items?kind=skill&name=demo-skill";
        let requests = [
            (
                Method::POST,
                "/api/items",
                Some(r#"{"kind":"program","name":"demo-cli"}"#),
            ),
            (Method::PUT, item, Some(r#"{"scope":"personal"}"#)),
            (Method::DELETE, item, None),
            (
                Method::POST,
                "/api/item-suggest/roots",
                Some(r#"{"path":"~/code"}"#),
            ),
            (Method::DELETE, "/api/item-suggest/roots?path=~/code", None),
            (
                Method::POST,
                "/api/item-suggest/hidden",
                Some(r#"{"kind":"skill","key":"demo-skill"}"#),
            ),
            (
                Method::DELETE,
                "/api/item-suggest/hidden?kind=skill&key=demo-skill",
                None,
            ),
        ];
        for (method, path, body) in requests {
            let label = format!("{method} {path}");
            let (status, answer) = call(&env, method, path, body).await;
            assert_eq!(
                (status, answer),
                (StatusCode::CONFLICT, busy.clone()),
                "{label}"
            );
        }
        assert_eq!(config_text(&env), before);
    }

    #[tokio::test]
    async fn the_screen_api_takes_no_opinion_on_add_or_edit() {
        let env = env_with(base_config());
        let before = config_text(&env);
        for add in [
            r#"{"kind":"program","name":"demo-cli","update":"allow"}"#,
            r#"{"kind":"program","name":"demo-cli","update":"auto"}"#,
        ] {
            let (status, body) = call(&env, Method::POST, "/api/items", Some(add)).await;
            assert_eq!(
                (status, body),
                (
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "요청 형식이 맞지 않습니다" })
                ),
                "{add}"
            );
        }
        for request in [
            r#"{"update":"allow"}"#,
            r#"{"update":"notify"}"#,
            r#"{"update":"auto"}"#,
            r#"{"updateText":"자동 업데이트"}"#,
            r#"{"allow":true}"#,
        ] {
            let (status, body) = call(
                &env,
                Method::PUT,
                "/api/items?kind=skill&name=demo-skill",
                Some(request),
            )
            .await;
            assert_eq!(
                (status, body),
                (
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "요청 형식이 맞지 않습니다" })
                ),
                "{request}"
            );
        }
        // 업데이트 방식이 있는 종류(프로그램)를 가리켜도 같다.
        for request in [
            r#"{"update":"allow"}"#,
            r#"{"update":"notify"}"#,
            r#"{"update":"auto"}"#,
            r#"{"update":"never"}"#,
            r#"{"noWait":true}"#,
        ] {
            let (status, body) = call(
                &env,
                Method::PUT,
                "/api/items?kind=program&name=demo-cli",
                Some(request),
            )
            .await;
            assert_eq!(
                (status, body),
                (
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "요청 형식이 맞지 않습니다" })
                ),
                "{request}"
            );
        }
        assert_eq!(config_text(&env), before);
    }

    // 화면의 고치기는 안내만 (런타임 기본)을 자동 업데이트로 바꾸지 못한다. 그 바뀜이 아닌 고치기는 받는다.
    #[tokio::test]
    async fn the_screen_api_refuses_an_edit_that_leaves_the_runtime_default() {
        let mut cfg = base_config();
        cfg.items = vec![item(ItemKind::Program, "docker")];
        let env = env_with(cfg);
        register_company_device(&env);
        let before = config_text(&env);
        let path = "/api/items?kind=program&name=docker";
        let (status, body) = put(&env, path, r#"{"source":"github:demo/docker"}"#).await;
        assert_eq!(
            (status, body),
            (
                StatusCode::BAD_REQUEST,
                json!({ "error": "화면에서는 이 고치기를 하지 못합니다. 이 항목이 언어 런타임이 아니게 되어 업데이트 방식이 안내만 (런타임 기본)에서 자동 업데이트로 바뀌기 때문입니다. 터미널에서 system-ops item edit program <이름> --device <장비> 로 고치세요" })
            )
        );
        assert_eq!(config_text(&env), before);
        let (status, body) = put(&env, path, r#"{"command":"node"}"#).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            (&body["command"], &body["updateText"]),
            (&json!("node"), &json!("안내만 (런타임 기본)"))
        );
    }

    #[tokio::test]
    async fn an_item_edit_on_the_screen_api_answers_with_the_reverted_count() {
        let mut cfg = base_config();
        let mut cli = item(ItemKind::Program, "demo-cli");
        cli.update = Some("allow".into());
        cfg.items = vec![cli];
        let env = env_with(cfg);
        register_company_device(&env);
        let (status, body) = put(
            &env,
            "/api/items?kind=program&name=demo-cli",
            r#"{"command":"demo2"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            (&body["name"], &body["update"], &body["opinionsReverted"]),
            (&json!("demo-cli"), &json!("notify"), &json!(1))
        );
        assert_eq!(body["updateText"], json!("자동 업데이트"));
    }

    // 화면은 런타임인지 스스로 따지지 않는다. 글과 명령의 방향을 서버가 정해 준다.
    #[tokio::test]
    async fn the_view_carries_the_text_and_the_command_of_the_mode() {
        let mut cfg = base_config();
        let with = |name: &str, update: Option<&str>| ItemConfig {
            update: update.map(str::to_string),
            ..item(ItemKind::Program, name)
        };
        cfg.items = vec![
            with("demo-cli", None),
            with("demo-on", Some("allow")),
            with("demo-held", Some("never")),
            with("node", None),
            with("python3", Some("auto")),
        ];
        let env = env_with(cfg);
        register_company_device(&env);
        let items = config_items(&env).await;
        for (at, (update, text, word)) in [
            ("notify", "자동 업데이트", "allow"),
            ("allow", "자동 업데이트 (올려도 됨)", "auto"),
            ("never", "안내만 (잠금)", "auto"),
            ("notify", "안내만 (런타임 기본)", "auto"),
            ("notify", "자동 업데이트", "allow"),
        ]
        .into_iter()
        .enumerate()
        {
            let row = &items[at];
            assert_eq!(
                (&row["update"], &row["updateText"]),
                (&json!(update), &json!(text)),
                "{row}"
            );
            let command = row["opinionCommand"].as_str().unwrap();
            assert!(command.ends_with(&format!(" --update {word}")), "{command}");
        }
    }

    // 화면에서 더한 런타임은 칸이 없어 안내만이다.
    #[tokio::test]
    async fn a_runtime_added_on_the_screen_is_only_told() {
        let env = env_with(base_config());
        register_company_device(&env);
        let (status, body) = post(&env, "/api/items", r#"{"kind":"program","name":"node"}"#).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["updateText"], json!("안내만 (런타임 기본)"));
        assert!(!config_text(&env).contains("update ="));
    }

    // 넘겨 기다리는 것만, 그 장비의 그 이름 항목에 붙습니다. 끝난 것, 버린 것, 봇이 깔 수 없게 된 것, 다른 장비의 같은 이름,
    // 읽을 수 없는 파일은 칸째 없고 오류도 없습니다.
    #[tokio::test]
    async fn a_waiting_order_shows_on_its_item_only() {
        let device = |name: &str| crate::config::DeviceEntry {
            name: name.to_string(),
            kind: crate::model::DeviceKind::Pc,
            scope: Scope::Personal,
            ssh: Some(name.to_string()),
        };
        let program = |device: &str, name: &str| ItemConfig {
            device: Some(device.to_string()),
            ..item(ItemKind::Program, name)
        };
        let mut cfg = base_config();
        cfg.devices = vec![device("demo-mini"), device("demo-nas")];
        cfg.items = vec![
            program("demo-mini", "demo-tool"),
            program("demo-nas", "demo-tool"),
            program("demo-mini", "demo-done"),
            program("demo-mini", "demo-old"),
            ItemConfig {
                update: Some("never".into()),
                ..program("demo-mini", "demo-held")
            },
        ];
        let env = env_with(cfg);
        let at = chrono::Utc::now() - chrono::Duration::hours(1);
        let order = |name: &str, at: chrono::DateTime<chrono::Utc>, end: Option<&str>| {
            json!({
                "device": "demo-mini", "name": name, "to": "1.2.4", "why": "urgent",
                "early": true, "at": at, "version": "1.2.3", "install": "npm-global",
                "method": "run", "daemon": false, "end": end
            })
        };
        let file = env.data.join(crate::agent::orders::FILE);
        let text = json!({"schema": 1, "orders": [
            order("demo-tool", at, None),
            order("demo-done", at, Some("ok")),
            order("demo-old", at - chrono::Duration::days(8), None),
            order("demo-held", at, None),
        ]});
        write(&file, &text.to_string());
        // (장비, 이름)마다의 order 칸입니다. 칸이 없으면 None입니다.
        let orders = |items: Value| -> Vec<(String, String, Option<Value>)> {
            let text = |value: &Value| value.as_str().unwrap().to_string();
            items
                .as_array()
                .unwrap()
                .iter()
                .map(|item| {
                    let order = item.as_object().unwrap().get("order").cloned();
                    (text(&item["device"]), text(&item["name"]), order)
                })
                .collect()
        };
        let shown = orders(config_items(&env).await);
        let with: Vec<_> = shown
            .iter()
            .filter_map(|(device, name, order)| Some((device, name, order.as_ref()?)))
            .collect();
        assert_eq!(shown.len(), 5);
        assert_eq!(
            with,
            [(
                &"demo-mini".to_string(),
                &"demo-tool".to_string(),
                &json!({"to": "1.2.4", "why": "urgent", "at": at})
            )]
        );

        write(&file, "{");
        let broken = orders(config_items(&env).await);
        assert_eq!(broken.len(), 5);
        assert!(broken.iter().all(|(_, _, order)| order.is_none()));
    }
}
