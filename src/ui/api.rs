// 화면이 부르는 JSON API입니다. (/api 아래: 보고서·설정·점검·상태)
// 모든 오류는 {"error": "한국어 문구"}와 알맞은 상태 코드로 돌려줍니다.
// 브라우저로 나가는 오류·경고 글은 모두 scrub_paths를 거쳐, 홈·데이터·프로젝트·훑을 폴더의 실제 경로가 보이지 않게 합니다.
// 멈춘 설정의 글만은 사용자가 붙여 넣을 명령이라 가리지 않고 홈만 `~`로 줄입니다. (config_error_text)

use std::path::Path;
use std::sync::Arc;

use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::AppState;
use super::devices::{DeviceView, device_views};
use super::items::{ItemView, item_views};
use super::registration::{ProjectView, project_views};
use super::security::json_error;
use crate::check::{
    CheckError, CheckOptions, check_running, run_check_with, scrub_failure, scrub_outcome_warnings,
    scrub_paths, scrub_roots,
};
use crate::config::{Config, ConfigStop, IdentityConfig};
use crate::report::{InstallKind, Report, ReportFile, read_report};
use crate::rules::program::{KnownSource, known_sources};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/reports", get(get_reports))
        .route("/api/config", get(get_config))
        .route("/api/check", post(check))
        .route("/api/status", get(status))
        .merge(super::registration::routes())
        .merge(super::devices::routes())
        .merge(super::items::routes())
        .merge(super::picker::routes())
        .merge(super::update::routes())
}

// ---- 오류 ----

// 처리기가 돌려주는 오류입니다. 상태 코드와 한국어 문구를 {"error": …}로 바꿔 내보냅니다.
// (IntoResponse: 처리기가 이 값을 돌려주면 axum이 응답으로 바꿔 줍니다)
pub(super) struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    pub(super) fn new(status: StatusCode, message: impl Into<String>) -> ApiError {
        ApiError {
            status,
            message: message.into(),
        }
    }

    pub(super) fn bad_request(message: impl Into<String>) -> ApiError {
        ApiError::new(StatusCode::BAD_REQUEST, message)
    }

    pub(super) fn internal(message: impl Into<String>) -> ApiError {
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }

    pub(super) fn busy() -> ApiError {
        ApiError::new(StatusCode::CONFLICT, "이미 점검 중입니다")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        json_error(self.status, &self.message)
    }
}

// 본문을 JSON으로 읽지 못한 경우(JSON이 아님, 필드 누락, 모르는 필드 등)는 모두 같은 400입니다.
// (처리기 인자를 `Result<Json<T>, JsonRejection>`으로 받으면, 읽기 실패를 직접 다룰 수 있습니다)
pub(super) fn parse<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    match body {
        Ok(Json(value)) => Ok(value),
        Err(_) => Err(ApiError::bad_request("요청 형식이 맞지 않습니다")),
    }
}

// 브라우저로 나가는 글에서 홈·데이터·프로젝트·훑을 폴더의 실제 경로를 가립니다.
// roots는 (이름표, 실제 폴더) 목록입니다. (check::scrub_roots)
pub(super) fn scrub(
    state: &AppState,
    text: &str,
    roots: &[(String, std::path::PathBuf)],
) -> String {
    scrub_paths(text, &state.home, &state.data_dir, roots)
}

// 설정을 읽습니다. 못 읽으면 500이고, 글은 config_error_text가 정합니다.
// (멈춘 설정의 글은 그대로 보내고, 그 밖은 TOML 오류 글에 설정 파일의 줄 내용이 인용되므로 고정 문구로 바꿉니다)
pub(super) fn load_config(state: &AppState) -> Result<Config, ApiError> {
    Config::load(&state.config_path)
        .map_err(|error| ApiError::internal(config_error_text(&state.home, &error)))
}

// 설정을 읽지 못한 오류를 화면에 보일 글로 바꿉니다.
// 멈춘 설정(ConfigStop)의 글은 사용자가 할 일(고를 길과 붙여 넣을 명령)이라 그대로 보내고, 경로의 홈만 `~`로 줄입니다.
// 그 밖의 오류는 TOML 오류 글이 설정 파일의 줄 내용을 인용하므로 글을 그대로 내보내지 않고 고정 문구로 바꿉니다.
pub(super) fn config_error_text(home: &Path, error: &anyhow::Error) -> String {
    match error.downcast_ref::<ConfigStop>() {
        Some(stop) => stop.message(home),
        None => "설정 파일을 읽지 못했습니다".to_string(),
    }
}

// 설정을 고치는 작업을 별도 스레드에서 돌립니다. 설정 자물쇠를 잡은 채로 읽기 → 고치기 → 저장을 모두 마칩니다.
// (파일 입출력은 멈춰 기다리는 코드라 spawn_blocking에 맡기고, std Mutex의 guard는 이 스레드 안에서만 들고 있어 .await를 건너지 않습니다)
// (<T>: 작업이 돌려주는 값의 종류가 처리기마다 달라서 쓰는 자리 표시입니다)
pub(super) async fn with_config_lock<T: Send + 'static>(
    state: &AppState,
    work: impl FnOnce(&AppState) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let state = state.clone();
    let joined = tokio::task::spawn_blocking(move || {
        // 다른 요청이 자물쇠를 쥔 채 멈췄더라도(poison) 파일은 통째로 바뀌므로 그냥 이어서 씁니다.
        let _lock = state.config_lock.lock().unwrap_or_else(|e| e.into_inner());
        work(&state)
    })
    .await;
    joined.map_err(|_| ApiError::internal("내부 오류"))?
}

// ---- 보고서·상태 ----

#[derive(Serialize, TS)]
#[ts(export)]
struct ReportsResponse {
    personal: Option<Report>,
    local: Option<Report>,
    errors: Vec<String>,
}

// 보고서 하나를 지금 설정으로 걸러 읽습니다. 없으면 None이고, 깨졌으면 None과 함께 errors에 이름을 남깁니다.
// (오류 글에 파일 경로가 들어 있으므로 글 자체는 쓰지 않고 고정 문구만 씁니다)
fn read_or_note(
    state: &AppState,
    file: ReportFile,
    cfg: &Config,
    errors: &mut Vec<String>,
) -> Option<Report> {
    match crate::visible::read_visible(&state.data_dir, &state.config_path, file, cfg) {
        Ok(report) => report,
        Err(_) => {
            errors.push(format!("{}을 읽지 못했습니다", file.file_name()));
            None
        }
    }
}

async fn get_reports(State(state): State<AppState>) -> Json<ReportsResponse> {
    // 설정을 읽지 못하면(멈춘 설정도) 두 보고서를 보이지 않고 이 글 하나만 싣습니다. 설정을 읽지 못한 원인의 글은 싣지 않습니다.
    let Ok(cfg) = Config::load(&state.config_path) else {
        return Json(ReportsResponse {
            personal: None,
            local: None,
            errors: vec![crate::visible::NO_CONFIG_TEXT.to_string()],
        });
    };
    let mut errors = Vec::new();
    let personal = read_or_note(&state, ReportFile::Personal, &cfg, &mut errors);
    let local = read_or_note(&state, ReportFile::Local, &cfg, &mut errors);
    Json(ReportsResponse {
        personal,
        local,
        errors,
    })
}

#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
struct StatusResponse {
    checking: bool,
    // 이 화면 서버가 올리는 중인가입니다. 무엇을 올리는지와 지난 결과는 싣지 않습니다.
    updating: bool,
    personal_at: Option<DateTime<Utc>>,
    local_at: Option<DateTime<Utc>>,
}

// 점검 중인가입니다. 화면의 "점검 중"과 올리는 길의 거절이 같은 식을 씁니다.
// 자물쇠가 잡혀 있으면 점검 중입니다. 잡히면 guard가 바로 버려져(`.is_err()`는 값을 쓰지 않음) 점검을 막지 않습니다.
// 터미널에서 돌린 점검은 이 자물쇠가 아니라 check.lock을 잡으므로 그것도 봅니다.
// (||: 앞이 true면 뒤는 부르지 않습니다. 서버 자신의 점검 중에는 잠금 파일을 건드리지 않습니다)
pub(super) fn check_in_progress(state: &AppState) -> bool {
    state.checking.try_lock().is_err() || check_running(&state.data_dir)
}

async fn status(State(state): State<AppState>) -> Json<StatusResponse> {
    let checking = check_in_progress(&state);
    // 올리기 자물쇠가 잡혀 있으면 올리는 중입니다. 첫 Ctrl-C의 줄과 같은 함수로 묻습니다.
    let updating = super::update_in_progress(&state.updating);
    let generated_at = |file: ReportFile| {
        read_report(&state.data_dir, file)
            .ok()
            .flatten()
            .map(|report| report.generated_at)
    };
    Json(StatusResponse {
        checking,
        updating,
        personal_at: generated_at(ReportFile::Personal),
        local_at: generated_at(ReportFile::Local),
    })
}

// ---- 설정 ----

// 설정 화면에 보이는 개인 계정 목록입니다. (원격 주소의 주인이 여기 있는 저장소만 개인으로 등록할 수 있습니다)
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct IdentityView {
    pub personal_github_logins: Vec<String>,
}

impl IdentityView {
    fn new(identity: &IdentityConfig) -> IdentityView {
        IdentityView {
            personal_github_logins: identity.personal_github_logins.clone(),
        }
    }
}

// 코드가 이름으로 아는 프로그램 하나의 읽는 곳입니다. 항목의 `최신을 읽는 곳` 칸을 비우면 점검이 어디서 읽는지를 화면에 내려 줍니다.
// 읽는 곳의 글은 그 칸에 그대로 적을 수 있는 꼴(`npm:…`, `github:…`, `endoflife:…`)입니다.
#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
struct KnownSourceView {
    name: String,
    // 이름으로 정해지는 곳입니다.
    source: String,
    // 설치 방법에 따라 갈리는 곳입니다. 표에 적힌 차례 그대로이고, 갈래가 없으면 빈 목록입니다.
    by_install: Vec<InstallSourceView>,
}

// 설치 방법 하나와 그 설치 방법일 때 읽는 곳입니다. 설치 방법 낱말은 보고서의 설치 방법과 같은 타입입니다.
#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
struct InstallSourceView {
    kind: InstallKind,
    source: String,
}

impl KnownSourceView {
    fn new(row: KnownSource) -> KnownSourceView {
        KnownSourceView {
            name: row.name.to_string(),
            source: row.source,
            by_install: row
                .by_install
                .into_iter()
                .map(|(kind, source)| InstallSourceView { kind, source })
                .collect(),
        }
    }
}

#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
struct ConfigResponse {
    projects: Vec<ProjectView>,
    // 후보를 찾아볼 훑을 폴더입니다. (`~/…` 꼴)
    roots: Vec<String>,
    // 옛 설정을 읽어 옮기며 생긴 안내입니다.
    notices: Vec<String>,
    // 등록한 장비 항목입니다. 설정 순서 그대로입니다.
    items: Vec<ItemView>,
    // 도구를 찾을 폴더입니다. (`~/…` 꼴)
    item_roots: Vec<String>,
    identity: IdentityView,
    company_marketplaces: Vec<String>,
    // Claude 점검을 켰는지(`[claude] enabled`)입니다. 꺼져 있으면 Claude 플러그인·마켓플레이스의 줄이 생기지 않습니다.
    claude_enabled: bool,
    // 등록한 장비입니다. 설정 순서 그대로입니다.
    devices: Vec<DeviceView>,
    // 이 장비로 정한 장비의 이름입니다. 정하지 않았으면 null입니다.
    this_device: Option<String>,
    // 이 화면 서버가 폴더 고르는 창을 열 수 있는지입니다. (macOS에서만 true) false면 화면이 "폴더 고르기" 단추를 보이지 않습니다.
    folder_picker: bool,
    // 코드가 이름으로 아는 프로그램의 읽는 곳입니다. 점검이 쓰는 표에서 만들고(rules::program::known_sources) 표의 차례 그대로입니다.
    // 설정 파일에서 읽는 값이 아니라서 설정이 달라도 같습니다.
    known_sources: Vec<KnownSourceView>,
}

async fn get_config(State(state): State<AppState>) -> Result<Json<ConfigResponse>, ApiError> {
    let cfg = load_config(&state)?;
    // 도구에 딸린 스킬 수는 스킬 폴더를 읽어 알므로 별도 스레드에서 구합니다.
    let (items_state, items_cfg) = (state.clone(), cfg.clone());
    let items = tokio::task::spawn_blocking(move || item_views(&items_state, &items_cfg))
        .await
        .map_err(|_| ApiError::internal("내부 오류"))?;
    Ok(Json(ConfigResponse {
        projects: project_views(&cfg),
        roots: cfg.suggest.roots.clone(),
        notices: cfg.notices.clone(),
        items,
        item_roots: cfg.item_suggest.roots.clone(),
        identity: IdentityView::new(&cfg.identity),
        company_marketplaces: cfg.claude.company_marketplaces.clone(),
        claude_enabled: cfg.claude.enabled,
        devices: device_views(&cfg),
        this_device: cfg.this_device.clone(),
        folder_picker: state.picker.is_some(),
        known_sources: known_sources()
            .into_iter()
            .map(KnownSourceView::new)
            .collect(),
    }))
}

// ---- 점검 ----

// 점검 요청 본문입니다. 모두 생략할 수 있습니다. (`{}`)
// projects는 점검할 프로젝트 이름이고, 비어 있으면 모두 점검합니다. 모르는 칸(옛 groups·sync 등)이 있으면 400입니다.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct CheckBody {
    projects: Vec<String>,
    offline: bool,
}

#[derive(Serialize, TS)]
#[ts(export)]
struct CheckResponse {
    personal: Report,
    local: Report,
    warnings: Vec<String>,
}

// 점검처럼 오래 걸리고 멈춰 기다리는(blocking) 작업을, 웹 서버의 다른 요청을 막지 않게 별도 스레드에서 돌립니다.
// "점검 중" guard를 스레드 안으로 옮겨, 작업이 끝날 때까지 쥐고 있다가 놓습니다.
// 요청한 브라우저가 연결을 끊어도(처리기가 중간에 멈춰도) 스레드는 계속 돌므로 guard도 그대로 남습니다.
async fn run_while_checking<T: Send + 'static>(
    guard: tokio::sync::OwnedMutexGuard<()>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    tokio::task::spawn_blocking(move || {
        let _guard = guard; // 이 스레드의 작업이 끝나 변수가 버려질 때 자물쇠가 풀립니다.
        work()
    })
    .await
}

async fn check(
    State(state): State<AppState>,
    body: Result<Json<CheckBody>, JsonRejection>,
) -> Result<Json<CheckResponse>, ApiError> {
    let body = parse(body)?;
    // 점검은 한 번에 하나만 돕니다. 이미 누가 잡고 있으면 기다리지 않고 409입니다.
    // try_lock_owned: 자물쇠 guard가 빌린 값이 아니라 소유한 값이라서, 점검 스레드로 옮길 수 있습니다.
    // 브라우저가 중간에 연결을 끊어 이 처리기가 멈춰도, 점검이 끝날 때까지 guard가 남아 상태가 "점검 중"으로 보입니다.
    let guard = Arc::clone(&state.checking)
        .try_lock_owned()
        .map_err(|_| ApiError::busy())?;

    // 여기서 읽는 설정은 설정이 깨졌을 때 고정 문구로 알리고, 경로를 가릴 폴더를 정하는 데만 씁니다.
    // 점검은 아래의 load로 설정을 다시 읽습니다. (점검 잠금을 잡은 뒤에도 읽어, 그 사이에 고친 등록을 따릅니다)
    let cfg = load_config(&state)?;
    let roots = scrub_roots(&cfg, &state.home, std::env::var_os("CLAUDE_CONFIG_DIR"));
    let opts = CheckOptions {
        projects: body.projects,
        offline: body.offline,
        device: state.device,
        claude_config_env: std::env::var_os("CLAUDE_CONFIG_DIR"),
        ..CheckOptions::default()
    }
    .with_reach_env(std::env::var_os);

    let (config_path, data_dir, home) = (
        state.config_path.clone(),
        state.data_dir.clone(),
        state.home.clone(),
    );
    let joined = run_while_checking(guard, move || {
        // 읽기 오류의 글은 load_config처럼 config_error_text가 정합니다. 멈춘 설정의 글은 그대로 보내고, 그 밖은
        // TOML 오류 글에 설정 파일의 줄이 인용되므로 정해진 문구로 바꿉니다.
        // CLI처럼 설정을 검사하고, 걸리면 점검하지 않고 그 글을 오류로 돌려줍니다. (검사 글에는 이름만 있고 경로는 없습니다)
        let load = || {
            let cfg = Config::load(&config_path)
                .map_err(|error| anyhow::anyhow!(config_error_text(&home, &error)))?;
            cfg.validate()?;
            Ok(cfg)
        };
        run_check_with(load, &config_path, &data_dir, &home, &opts, Utc::now())
    })
    .await;

    let result = joined.map_err(|_| ApiError::internal("점검하지 못했습니다: 내부 오류"))?;
    match result {
        Ok(outcome) => {
            let warnings = scrub_outcome_warnings(&outcome, &state.home, &state.data_dir, &roots);
            Ok(Json(CheckResponse {
                personal: outcome.personal,
                local: outcome.local,
                warnings,
            }))
        }
        Err(failure) => {
            match failure.error.downcast_ref::<CheckError>() {
                // 다른 프로세스가 점검 중이면 같은 409입니다.
                Some(CheckError::Busy) => return Err(ApiError::busy()),
                // 모르는 프로젝트 이름은 요청이 틀린 것이라 400입니다. (글에는 요청에 적힌 이름뿐이고 경로가 없습니다)
                Some(error @ CheckError::UnknownProject(_)) => {
                    return Err(ApiError::bad_request(error.to_string()));
                }
                None => {}
            }
            // 오류 글에는 경로가 있을 수 있어 화면에만 보이고 로그에는 남기지 않습니다.
            let (error, _warnings) = scrub_failure(&failure, &state.home, &state.data_dir, &roots);
            Err(ApiError::internal(format!("점검하지 못했습니다: {error}")))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode};
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use std::sync::Arc;

    use super::super::testing::armed;
    use super::super::{AppState, router};
    use super::run_while_checking;
    use crate::config::{
        AcceptedItem, ClaudeConfig, Config, DeviceEntry, IdentityConfig, ItemConfig, ItemKind,
        ProjectConfig, Sources,
    };
    use crate::model::{DeviceKind, Scope};
    use crate::report::{Report, ReportFile, write_report};
    use crate::update::testing::Rig;
    use crate::visible::tests::{company, conf, personal};

    const TOKEN: &str = "test-token-0123";
    const PORT: u16 = 4321;

    // 임시 설정·데이터·홈 폴더로 만든 시험 환경입니다.
    // 홈 아래에는 code/mine, code/extra, work/office 폴더가 있습니다.
    struct Env {
        _dir: tempfile::TempDir,
        home: PathBuf,
        data: PathBuf,
        cfg_path: PathBuf,
        state: AppState,
    }

    // 폴더로 등록한 프로젝트 하나입니다. (원격 없음)
    fn project(name: &str, path: &str, scope: Scope) -> ProjectConfig {
        ProjectConfig {
            name: name.to_string(),
            scope,
            remote: None,
            subdir: None,
            base: None,
            path: Some(path.to_string()),
            kind: None,
            deployed: None,
            auto_fix: None,
            handoff: None,
            key: None,
        }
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

    fn env_with(cfg: Option<Config>) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        for sub in ["code/mine", "code/extra", "work/office"] {
            std::fs::create_dir_all(home.join(sub)).unwrap();
        }
        let data = dir.path().join("data");
        let cfg_path = dir.path().join("config/config.toml");
        if let Some(cfg) = cfg {
            cfg.save(&cfg_path).unwrap();
        }
        let mut state = AppState::new(cfg_path.clone(), data.clone(), home.clone()).unwrap();
        state.token = TOKEN.to_string();
        state.port = PORT;
        state.device = false; // 개발자 장비를 읽지 않습니다.
        Env {
            _dir: dir,
            home,
            data,
            cfg_path,
            state,
        }
    }

    // 개인 프로젝트 app(~/code/mine/app, 폴더는 시험이 만듭니다)과 회사 프로젝트 office(~/work/office)를 등록한 환경입니다.
    fn env() -> Env {
        let mut cfg = base_config();
        cfg.projects = vec![
            project("app", "~/code/mine/app", Scope::Personal),
            project("office", "~/work/office", Scope::Company),
        ];
        env_with(Some(cfg))
    }

    // 요청을 라우터에 바로 넣어 (상태 코드, JSON 본문)을 받습니다. 본문이 비면 Value::Null입니다.
    async fn call(
        state: &AppState,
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
        let response = router(state.clone())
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

    async fn get(env: &Env, path: &str) -> (StatusCode, Value) {
        call(&env.state, Method::GET, path, None).await
    }

    async fn post(env: &Env, path: &str, body: &str) -> (StatusCode, Value) {
        call(&env.state, Method::POST, path, Some(body)).await
    }

    // 프로젝트를 고치거나 지우는 요청은 점검 잠금 파일을 잠깐 잡습니다. 다른 시험의 자식 프로세스가 그 순간 잠금을
    // 물려받아 쥐고 있으면 409가 나올 수 있어(post_check와 같은 까닭), 잠시 기다렸다 다시 합니다.
    // 409를 확인하는 시험은 이 도우미를 쓰지 않고 call을 바로 부릅니다.
    async fn settled(
        env: &Env,
        method: Method,
        path: &str,
        body: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut result = call(&env.state, method.clone(), path, body).await;
        for _ in 0..50 {
            if result.0 != StatusCode::CONFLICT {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            result = call(&env.state, method.clone(), path, body).await;
        }
        result
    }

    async fn put(env: &Env, path: &str, body: &str) -> (StatusCode, Value) {
        settled(env, Method::PUT, path, Some(body)).await
    }

    async fn delete(env: &Env, path: &str) -> (StatusCode, Value) {
        settled(env, Method::DELETE, path, None).await
    }

    // 점검을 부릅니다. 다른 시험의 자식 프로세스가 잠금 파일을 잠깐 쥐고 있으면 409가 나올 수 있어, 잠시 기다렸다 다시 합니다.
    async fn post_check(env: &Env, body: &str) -> (StatusCode, Value) {
        let mut result = post(env, "/api/check", body).await;
        for _ in 0..50 {
            if result.0 != StatusCode::CONFLICT {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            result = post(env, "/api/check", body).await;
        }
        result
    }

    fn config_text(env: &Env) -> String {
        std::fs::read_to_string(&env.cfg_path).unwrap_or_default()
    }

    // 프로젝트(git 저장소 + .gitignore 커밋) 하나를 만듭니다.
    fn make_project(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        crate::testutil::git_cmd(dir, &["init", "-q"]);
        crate::testutil::commit_file(dir, "README.md", "demo\n");
    }

    #[tokio::test]
    async fn reports_endpoint_handles_missing_and_corrupt_files() {
        let env = env();
        // 파일이 없으면 null이고 오류도 없습니다.
        let (status, body) = get(&env, "/api/reports").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({ "personal": null, "local": null, "errors": [] })
        );

        // 깨진 파일은 그쪽만 null이고 errors에 이름이 들어갑니다. (파일 경로는 넣지 않습니다)
        std::fs::create_dir_all(env.data.join("reports")).unwrap();
        std::fs::write(env.data.join("reports/personal.json"), "{ not json").unwrap();
        let (status, body) = get(&env, "/api/reports").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({ "personal": null, "local": null, "errors": ["personal.json을 읽지 못했습니다"] })
        );

        std::fs::write(env.data.join("reports/local.json"), "[]").unwrap();
        let (_, body) = get(&env, "/api/reports").await;
        assert_eq!(
            body["errors"],
            json!([
                "personal.json을 읽지 못했습니다",
                "local.json을 읽지 못했습니다"
            ])
        );
    }

    // 예전 실행 파일이 데이터 폴더에 남긴 옛 보고서 파일을 흉내 냅니다. 이 파일을 읽는 곳은 없습니다.
    fn write_server_report(env: &Env, generated_at: &str) {
        std::fs::create_dir_all(env.data.join("reports")).unwrap();
        let text = format!(
            r#"{{"schemaVersion":7,"file":"server","generatedAt":"{generated_at}","projects":[],"devices":[],"findings":[]}}"#
        );
        std::fs::write(env.data.join("reports/server.json"), text).unwrap();
    }

    // 예전 실행 파일이 데이터 폴더에 남긴 옛 보고서 파일은 읽지 않습니다. 답에 그 키가 없고, 파일의 글도 오류도 실리지 않습니다.
    #[tokio::test]
    async fn reports_endpoint_ignores_an_old_server_report_file() {
        let env = env();
        // 표시가 되는 시각을 넣은 옛 파일입니다. 읽었다면 이 글이 답 어딘가에 실립니다.
        write_server_report(&env, "2026-11-04T04:17:00Z");
        let (status, body) = get(&env, "/api/reports").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({ "personal": null, "local": null, "errors": [] })
        );

        // 풀 수 없는 글이어도 같습니다. 읽지 않으므로 읽지 못했다는 오류도 없습니다.
        std::fs::write(env.data.join("reports/server.json"), "{ demo-old-report").unwrap();
        let (status, body) = get(&env, "/api/reports").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({ "personal": null, "local": null, "errors": [] })
        );
    }

    // conf()에 맞는 두 보고서(crate::visible::tests)를 써 둔 환경입니다.
    fn env_with_reports(cfg: Config) -> Env {
        let env = env_with(Some(cfg));
        for report in [personal(), company()] {
            write_report(&env.data, &report).unwrap();
        }
        env
    }

    // GET /api/reports의 답을 JSON 한 줄의 글로 받습니다.
    async fn reports_text(env: &Env) -> String {
        let (status, body) = get(env, "/api/reports").await;
        assert_eq!(status, StatusCode::OK);
        body.to_string()
    }

    fn report_bytes(env: &Env) -> [Vec<u8>; 2] {
        ["personal.json", "local.json"]
            .map(|name| std::fs::read(env.data.join("reports").join(name)).unwrap())
    }

    const BROKEN_CONFIG: &str = "[[projects]\nname = \"demo-secret\"\n";

    // 13.2의 일곱 경우입니다. 설정을 손으로 고친 뒤(검사 없이 저장) 지난 줄이 답에 없고 두 보고서 파일은 그대로입니다.
    #[tokio::test]
    async fn reports_endpoint_hides_what_the_config_no_longer_has() {
        type Edit = fn(&mut Config);
        let cases: [(&str, &str, Edit); 7] = [
            ("프로젝트를 지움", "demo-blog", |c| {
                c.projects.retain(|p| p.name != "demo-blog")
            }),
            ("막힘", "demo-blog", |c| {
                c.identity.personal_github_logins = vec!["demo-other".to_string()]
            }),
            ("개인→회사", "demo-blog", |c| {
                c.projects[0].scope = Scope::Company
            }),
            ("회사→개인", "demo-svc", |c| {
                c.projects[1].scope = Scope::Personal
            }),
            ("장비를 지움", "demo-work", |c| {
                c.devices.retain(|d| d.name != "demo-work")
            }), // 그 장비를 적은 항목은 남긴다
            ("항목을 지움", "demo-skill", |c| {
                c.items.retain(|i| i.name != "demo-skill")
            }),
            (
                "항목의 구분을 바꿈",
                "demo-mini/tool/demo-tools",
                |c| c.items[3].scope = Some(Scope::Company),
            ), // items[3]은 demo-mini의 도구다
        ];
        for (case, gone, edit) in cases {
            let env = env_with_reports(conf());
            let saved = report_bytes(&env);
            assert!(reports_text(&env).await.contains(gone), "{case}: 거울"); // 고치기 전에는 보인다
            let mut cfg = conf();
            edit(&mut cfg);
            cfg.save(&env.cfg_path).unwrap();
            let text = reports_text(&env).await;
            assert!(
                !text.contains(gone) && text.contains("\"errors\":[]"),
                "{case}: {text}"
            );
            assert_eq!(report_bytes(&env), saved, "{case}");
        }
    }

    // 깨진 설정과 더 새 판의 설정: 200이고 두 보고서가 null이고 errors는 그 글 하나입니다. 설정 파일의 글도 멈춤의 글도 싣지 않습니다.
    #[tokio::test]
    async fn reports_endpoint_shows_no_report_when_the_config_cannot_be_read() {
        let env = env_with_reports(conf());
        assert!(reports_text(&env).await.contains("demo-blog")); // 거울: 읽히는 설정에서는 보인다
        for broken in [BROKEN_CONFIG, "config_version = 99\n"] {
            std::fs::write(&env.cfg_path, broken).unwrap();
            assert_eq!(
                get(&env, "/api/reports").await,
                (
                    StatusCode::OK,
                    json!({ "personal": null, "local": null, "errors": ["설정을 읽지 못해 보고서를 보이지 않습니다"] })
                ),
                "{broken}"
            );
        }
    }

    #[tokio::test]
    async fn reports_endpoint_filters_with_a_config_that_only_fails_the_check() {
        let mut cfg = conf();
        cfg.projects.remove(0);
        let twice = cfg.projects[0].clone();
        cfg.projects.push(twice); // demo-blog를 지우고 demo-svc를 두 번 적는다
        assert!(matches!(
            cfg.validate(),
            Err(crate::config::ConfigError::DuplicateProject(_))
        )); // 거울: 이름이 겹쳐 검사에 걸리는 설정이다(conf()는 path 없는 도구 항목으로도 걸리므로 까닭까지 본다)
        let text = reports_text(&env_with_reports(cfg)).await;
        assert!(
            text.contains("\"errors\":[]")
                && text.contains("demo-svc")
                && !text.contains("demo-blog"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn reports_endpoint_still_shows_accepted_results() {
        let mut cfg = conf();
        cfg.accepted = vec![AcceptedItem {
            id: "program.outdated:demo-mini/demo".to_string(),
            reason: "demo".to_string(),
            until: None,
        }];
        let (_, body) = get(&env_with_reports(cfg), "/api/reports").await;
        assert_eq!(
            body["personal"],
            serde_json::to_value(personal()).unwrap(),
            "{body}"
        ); // 수용한 결과도 빠지지 않는다(나11)
        assert!(
            body.to_string()
                .contains("\"id\":\"program.outdated:demo-mini/demo\""),
            "{body}"
        );
    }

    // 상태의 답은 설정을 읽지 않습니다. 깨진 설정에서도 두 때가 파일의 것입니다(나21).
    #[tokio::test]
    async fn status_answers_with_times_when_the_config_cannot_be_read() {
        let env = env_with_reports(conf());
        std::fs::write(&env.cfg_path, BROKEN_CONFIG).unwrap();
        let at = "2026-12-21T07:00:00Z";
        assert_eq!(
            get(&env, "/api/status").await,
            (
                StatusCode::OK,
                json!({ "checking": false, "updating": false, "personalAt": at, "localAt": at })
            )
        );
    }

    // 개인 보고서의 구역에 든 deploy는 등록한 서버의 구역에만 실립니다. 답은 저장한 보고서를 지금 설정으로 거른 값입니다.
    #[tokio::test]
    async fn reports_endpoint_returns_the_deploy_section_of_registered_devices() {
        let device = |name: &str, kind: DeviceKind| DeviceEntry {
            name: name.to_string(),
            kind,
            scope: Scope::Personal,
            ssh: Some(name.to_string()),
        };
        let mut cfg = base_config();
        cfg.devices = vec![
            device("demo-server", DeviceKind::Server),
            device("demo-mini", DeviceKind::Pc),
        ];
        cfg.items = vec![ItemConfig {
            device: Some("demo-mini".to_string()),
            ..ItemConfig::new(ItemKind::Program, "demo")
        }]; // 프로그램 항목이 있어야 읽는 장비다
        let env = env_with(Some(cfg.clone()));
        let deploy: Value = serde_json::from_str(&crate::report::tests::deploy_example()).unwrap();
        let at = "2026-12-12T01:00:13Z";
        let mini = json!({
            "name": "demo-mini", "state": "read", "reason": null, "triedAt": at, "checkedAt": at,
            "shellPath": "ok", "programs": [],
        });
        let mut server = mini.clone();
        server["name"] = json!("demo-server");
        server["deploy"] = deploy.clone();
        let report = json!({
            "schemaVersion": 7, "file": "personal", "generatedAt": at, "projects": [],
            "devices": [server, mini], "findings": [],
        });
        std::fs::create_dir_all(env.data.join("reports")).unwrap();
        std::fs::write(env.data.join("reports/personal.json"), report.to_string()).unwrap();

        let (status, body) = get(&env, "/api/reports").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["errors"], json!([]), "{body}");
        let devices: Vec<(&str, bool)> = body["personal"]["devices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| (d["name"].as_str().unwrap(), d.get("deploy").is_some()))
            .collect();
        assert_eq!(
            devices,
            [("demo-server", true), ("demo-mini", false)],
            "{body}"
        ); // 구역 둘이 남고 deploy 키는 서버 구역에만 있다
        let saved: Report = serde_json::from_value(report).unwrap();
        assert_eq!(
            body["personal"],
            serde_json::to_value(
                crate::visible::visible(
                    saved,
                    ReportFile::Personal,
                    &cfg,
                    &crate::copy::status::Seen::Missing
                )
                .unwrap()
            )
            .unwrap(),
            "{body}"
        );
    }

    // 상태의 답에는 두 보고서의 시각만 있습니다. 예전 실행 파일이 남긴 옛 보고서 파일이 있어도 그 시각의 키가 생기지 않습니다.
    #[tokio::test]
    async fn status_has_no_server_report_time_even_with_the_old_file() {
        let env = env();
        write_server_report(&env, "2026-11-04T04:17:00Z");
        let (status, body) = get(&env, "/api/status").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({ "checking": false, "updating": false, "personalAt": null, "localAt": null })
        );

        // 풀 수 없는 글이어도 같습니다.
        std::fs::write(env.data.join("reports/server.json"), "{ demo-old-report").unwrap();
        let (status, body) = get(&env, "/api/status").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({ "checking": false, "updating": false, "personalAt": null, "localAt": null })
        );
    }

    #[tokio::test]
    async fn config_endpoint_lists_identity_and_marketplaces() {
        let mut cfg = base_config();
        cfg.identity = IdentityConfig {
            personal_github_logins: vec!["demo".to_string()],
        };
        cfg.claude.company_marketplaces = vec!["corp-market".to_string()];
        let env = env_with(Some(cfg));

        let (status, body) = get(&env, "/api/config").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["identity"],
            json!({ "personalGithubLogins": ["demo"] })
        );
        assert_eq!(body["companyMarketplaces"], json!(["corp-market"]));
        // Claude 점검을 끈 설정입니다. (화면이 Claude 항목을 아직 점검하지 않은 것으로 세지 않게 합니다)
        assert_eq!(body["claudeEnabled"], json!(false));
        // 그룹과 옛 플러그인 목록은 없어졌습니다.
        assert!(body.get("groups").is_none(), "{body}");
        assert!(body.get("plugins").is_none(), "{body}");

        // 설정 파일이 아직 없어도 빈 설정이 나옵니다.
        let env = env_with(None);
        let (status, body) = get(&env, "/api/config").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["items"], json!([]));
        assert_eq!(body["companyMarketplaces"], json!([]));
        // 기본값은 Claude 점검을 켠 것입니다.
        assert_eq!(body["claudeEnabled"], json!(true));
    }

    #[tokio::test]
    async fn config_endpoint_lists_the_known_sources() {
        let env = env_with(None);
        let (status, body) = get(&env, "/api/config").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["knownSources"],
            json!([
                { "name": "claude", "source": "npm:@anthropic-ai/claude-code",
                  "byInstall": [{ "kind": "claude-native", "source": "github:anthropics/claude-code" }] },
                { "name": "codex", "source": "npm:@openai/codex", "byInstall": [] },
                { "name": "pm2", "source": "npm:pm2", "byInstall": [] },
                { "name": "node", "source": "endoflife:nodejs", "byInstall": [] },
                { "name": "python3", "source": "endoflife:python", "byInstall": [] },
                { "name": "docker", "source": "endoflife:docker-engine", "byInstall": [] },
                { "name": "gh", "source": "github:cli/cli", "byInstall": [] },
                { "name": "rustc", "source": "github:rust-lang/rust", "byInstall": [] }
            ])
        );
    }

    // 옛 플러그인 경로는 없어졌습니다. 설정을 건드리지 않습니다.
    #[tokio::test]
    async fn the_old_plugin_routes_are_gone() {
        let env = env();
        let before = config_text(&env);
        let body =
            json!({ "name": "tool", "kind": "git", "path": "code/extra", "scope": "personal" })
                .to_string();
        let gone = json!({ "error": "없는 API입니다" });
        assert_eq!(
            post(&env, "/api/plugins", &body).await,
            (StatusCode::NOT_FOUND, gone.clone())
        );
        assert_eq!(
            delete(&env, "/api/plugins/tool").await,
            (StatusCode::NOT_FOUND, gone)
        );
        assert_eq!(config_text(&env), before);
    }

    #[tokio::test]
    async fn bad_request_bodies_are_400() {
        let env = env();
        let before = config_text(&env);
        let expected = json!({ "error": "요청 형식이 맞지 않습니다" });
        for body in [
            "not json",
            "{}",
            // 모르는 필드는 받지 않습니다.
            r#"{"kind":"tool","name":"p","scope":"personal","path":"~/code/extra","bogus":true}"#,
            // 범위 값이 틀렸습니다.
            r#"{"kind":"tool","name":"p","scope":"nobody","path":"~/code/extra"}"#,
        ] {
            let (status, got) = post(&env, "/api/items", body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(got, expected, "{body}");
        }
        let (status, got) = post(&env, "/api/check", r#"{"offline":true,"bogus":1}"#).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(got, expected);
        assert_eq!(config_text(&env), before);
    }

    #[tokio::test]
    async fn check_runs_offline_and_returns_reports() {
        let env = env();
        make_project(&env.home.join("code/mine/app"));
        make_project(&env.home.join("work/office/site"));

        let (status, body) = post_check(&env, r#"{"offline":true}"#).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["personal"]["file"], "personal");
        assert_eq!(body["local"]["file"], "local");
        assert_eq!(project_names(&body["personal"]), vec!["app"]);
        assert_eq!(project_names(&body["local"]), vec!["office"]);
        assert!(body["warnings"].is_array(), "{body}");
        // 보고서가 데이터 폴더에 써졌고, 화면이 다시 읽을 수 있습니다.
        assert!(env.data.join("reports/personal.json").exists());
        assert!(env.data.join("reports/local.json").exists());
        let (_, reports) = get(&env, "/api/reports").await;
        assert_eq!(
            reports["personal"]["generatedAt"],
            body["personal"]["generatedAt"]
        );
        assert_eq!(reports["errors"], json!([]));

        // 프로젝트를 지정하면 그 프로젝트만 점검하고, 나머지 줄은 지난 것을 그대로 둡니다.
        let site_before = reports["local"]["projects"][0].clone();
        let (status, body) = post_check(&env, r#"{"offline":true,"projects":["app"]}"#).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(project_names(&body["personal"]), vec!["app"]);
        assert_eq!(body["local"]["projects"][0], site_before);
    }

    // 폴더 없이 원격 주소로 등록해 복사본을 두는 개인 프로젝트 demo-copy를 더하고, 그 주인 demo를 개인 계정에 둡니다.
    fn with_copy_project(mut cfg: Config) -> Config {
        if !cfg
            .identity
            .personal_github_logins
            .iter()
            .any(|l| l == "demo")
        {
            cfg.identity.personal_github_logins.push("demo".to_string());
        }
        cfg.projects.push(ProjectConfig {
            path: None,
            remote: Some("git@example.com:demo/demo-copy.git".to_string()),
            ..project("demo-copy", "", Scope::Personal)
        });
        cfg
    }

    // 이 설정이 쓴, 줄이 하나도 없는 복사본의 상태 파일을 둡니다. 다른 설정의 경로로 읽으면 다른 설정의 것이 됩니다.
    fn write_empty_status(env: &Env) {
        let status = crate::copy::status::Status::new(&env.cfg_path);
        crate::copy::status::write(&env.data, &status).unwrap();
    }

    #[tokio::test]
    async fn the_check_reads_the_copy_status_of_its_own_config() {
        let mut cfg = base_config();
        cfg.projects = vec![project("app", "~/code/mine/app", Scope::Personal)];
        let env = env_with(Some(with_copy_project(cfg)));
        make_project(&env.home.join("code/mine/app"));
        write_empty_status(&env);
        let (status, body) = post_check(&env, r#"{"offline":true}"#).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(project_names(&body["personal"]), vec!["app"]);
        assert!(!body.to_string().contains("demo-copy"), "{body}"); // 상태 파일에 줄이 없으면 줄도 결과도 없다

        // 거울: 이 설정의 상태 파일에 줄이 생기면 점검한다
        crate::copy::sync::tests::put_copy(&env.data, &env.cfg_path, "demo-copy");
        let (_, body) = post_check(&env, r#"{"offline":true}"#).await;
        assert!(
            body.to_string().contains("project.copy-missing:demo-copy"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn reports_endpoint_reads_the_copy_status_of_its_own_config() {
        let env = env_with(Some(with_copy_project(conf())));
        let mut saved = personal();
        saved.projects.push(crate::report::tests::project_summary(
            "demo-copy",
            saved.generated_at,
        ));
        write_report(&env.data, &saved).unwrap();
        write_empty_status(&env);
        let text = reports_text(&env).await;
        assert!(
            text.contains("demo-blog") && !text.contains("demo-copy"),
            "{text}"
        ); // 상태 파일에 줄이 없으면 저장된 줄을 보이지 않는다

        // 거울: 이 설정의 상태 파일에 줄이 생기면 보인다
        crate::copy::sync::tests::put_copy(&env.data, &env.cfg_path, "demo-copy");
        assert!(reports_text(&env).await.contains("demo-copy"));
    }

    fn project_names(report: &Value) -> Vec<&str> {
        report["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect()
    }

    // 점검 본문은 프로젝트 이름(projects)을 받습니다. 모르는 이름도, 옛 칸 groups도 400입니다.
    #[tokio::test]
    async fn check_body_takes_project_names_and_rejects_groups() {
        let env = env();
        make_project(&env.home.join("code/mine/app"));
        let (status, body) = post_check(&env, r#"{"projects":["nope"]}"#).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            body,
            json!({ "error": "프로젝트를 찾을 수 없습니다: nope" })
        );
        let (status, body) = post_check(&env, r#"{"groups":["a"]}"#).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        // 있는 프로젝트 이름을 groups 칸에 넣어도 모르는 칸이라 받지 않습니다.
        let (status, body) = post_check(&env, r#"{"offline":true,"groups":["app"]}"#).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        // 아무 점검도 돌지 않았습니다.
        assert!(!env.data.join("reports").exists());
    }

    // 동기화 확인은 없어졌습니다. 옛 칸 sync는 값이 무엇이든 모르는 칸이라 400입니다.
    #[tokio::test]
    async fn check_body_rejects_the_old_sync_field() {
        let env = env();
        make_project(&env.home.join("code/mine/app"));
        for body in [r#"{"sync":true}"#, r#"{"offline":true,"sync":false}"#] {
            let (status, got) = post_check(&env, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(
                got,
                json!({ "error": "요청 형식이 맞지 않습니다" }),
                "{body}"
            );
        }
        // 아무 점검도 돌지 않았습니다.
        assert!(!env.data.join("reports").exists());
    }

    #[tokio::test]
    async fn second_check_while_running_is_409() {
        let env = env();
        // 점검이 돌고 있는 것처럼 자물쇠를 먼저 잡습니다.
        let guard = env.state.checking.try_lock().unwrap();
        let (status, body) = post(&env, "/api/check", r#"{"offline":true}"#).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body, json!({ "error": "이미 점검 중입니다" }));
        drop(guard);
    }

    #[tokio::test]
    async fn check_busy_from_another_process_is_409() {
        let env = env();
        // 다른 프로세스가 점검 잠금 파일을 잡은 경우입니다. 같은 프로세스여도 따로 연 파일의 잠금은 서로 막습니다.
        std::fs::create_dir_all(&env.data).unwrap();
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(env.data.join("check.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let (status, body) = post(&env, "/api/check", r#"{"offline":true}"#).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body, json!({ "error": "이미 점검 중입니다" }));
        drop(lock);
    }

    // 터미널의 점검이 잠금 파일을 쥐고 있으면, 화면 서버가 부른 점검이 아니어도 상태는 "점검 중"입니다.
    // (그래야 409를 받은 화면이 상태를 물으며 그 점검이 끝나기를 기다립니다)
    #[tokio::test]
    async fn status_is_checking_while_another_process_holds_the_lock() {
        let env = env();
        std::fs::create_dir_all(&env.data).unwrap();
        let path = env.data.join("check.lock");
        let open_lock = || {
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)
                .unwrap()
        };
        // 따로 연 File에 배타 잠금을 겁니다. 다른 프로세스의 점검과 같습니다.
        let held = open_lock();
        held.try_lock().unwrap();
        let (status, body) = get(&env, "/api/status").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["checking"], true);
        // 상태를 물은 뒤에도 서버 자신의 점검 자물쇠는 비어 있습니다.
        assert!(env.state.checking.try_lock().is_ok());

        // 잠금이 풀리면 다시 false입니다.
        held.unlock().unwrap();
        drop(held);
        let (_, body) = get(&env, "/api/status").await;
        assert_eq!(
            body["checking"], false,
            "잠금이 풀렸는데 점검 중으로 남아 있습니다"
        );
        // 상태 묻기는 잠금을 쥐고 있지 않아서 새 점검이 배타 잠금을 걸 수 있습니다.
        crate::testutil::lock_soon(&open_lock());
    }

    #[tokio::test]
    async fn check_failure_is_500_with_scrubbed_paths() {
        let env = env();
        // 데이터 폴더 자리에 일반 파일이 있으면 점검이 시작되지 못합니다.
        std::fs::write(&env.data, "x").unwrap();
        let (status, body) = post(&env, "/api/check", r#"{"offline":true}"#).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        let error = body["error"].as_str().unwrap();
        assert!(error.starts_with("점검하지 못했습니다: "), "{error}");
        assert!(error.contains("<데이터 폴더>"), "{error}");
        assert!(!error.contains(env.home.to_str().unwrap()), "{error}");
        assert!(!error.contains(env.data.to_str().unwrap()), "{error}");
    }

    // checking이 false가 될 때까지 상태를 다시 묻습니다(50번까지). 마지막에 받은 답을 돌려줍니다.
    // 다른 시험의 자식 프로세스가 방금 닫은 잠금을 잠깐 쥐고 있을 수 있어, 한 번만 물으면 점검 중으로 보일 수 있습니다.
    async fn status_when_idle(env: &Env) -> (StatusCode, Value) {
        let mut answer = get(env, "/api/status").await;
        for _ in 0..50 {
            if answer.1["checking"] == false {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            answer = get(env, "/api/status").await;
        }
        answer
    }

    #[tokio::test]
    async fn status_reports_generated_at() {
        let env = env();
        make_project(&env.home.join("code/mine/app"));
        let (status, body) = status_when_idle(&env).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({ "checking": false, "updating": false, "personalAt": null, "localAt": null })
        );

        let (status, _) = post_check(&env, r#"{"offline":true}"#).await;
        assert_eq!(status, StatusCode::OK);
        let (_, reports) = get(&env, "/api/reports").await;
        let (_, body) = status_when_idle(&env).await;
        assert_eq!(body["checking"], false);
        assert_eq!(body["personalAt"], reports["personal"]["generatedAt"]);
        assert_eq!(body["localAt"], reports["local"]["generatedAt"]);
        assert!(body["personalAt"].is_string());

        // 점검 중이면 checking이 true입니다. 확인한 뒤에는 자물쇠를 바로 놓아야 점검을 막지 않습니다.
        let guard = env.state.checking.try_lock().unwrap();
        let (_, body) = get(&env, "/api/status").await;
        assert_eq!(body["checking"], true);
        drop(guard);
        let (_, body) = status_when_idle(&env).await;
        assert_eq!(body["checking"], false);
        assert!(env.state.checking.try_lock().is_ok());
    }

    #[tokio::test]
    async fn status_tells_whether_an_update_is_running() {
        let env = env();
        let (status, body) = status_when_idle(&env).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["updating"], false);
        // 올리기 자물쇠를 쥔 동안에는 참이고, 점검 중이라고 답하지는 않는다.
        let held = Arc::clone(&env.state.updating).lock_owned().await;
        let (_, body) = get(&env, "/api/status").await;
        assert_eq!(
            body,
            json!({ "checking": false, "updating": true, "personalAt": null, "localAt": null })
        );
        drop(held);
        let (_, body) = get(&env, "/api/status").await;
        assert_eq!(body["updating"], false);
    }

    // 점검은 올리기를 보지 않는다(설계 7.4: 점검 쪽은 바꾸지 않는다).
    #[tokio::test]
    async fn a_check_runs_while_the_update_lock_is_held() {
        let env = env();
        let _held = Arc::clone(&env.state.updating).lock_owned().await;
        // 점검이 올리기 자물쇠를 기다리게 바뀌면 멈추지 않고 떨어지게 하는 윗값입니다.
        let (status, _) = tokio::time::timeout(
            std::time::Duration::from_secs(60),
            post_check(&env, r#"{"offline":true}"#),
        )
        .await
        .expect("점검이 올리기 자물쇠를 기다렸습니다");
        assert_eq!(status, StatusCode::OK);
    }

    // 장비 항목을 더하는 요청 두 개를 동시에 보내도 둘 다 남습니다. (한쪽이 다른 쪽의 저장을 덮어쓰거나, 쓰는 도중의 빈 파일을 읽어 설정을 날리면 안 됩니다)
    // multi_thread: 요청들이 실제로 여러 스레드에서 동시에 돌게 합니다.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn parallel_item_adds_keep_both() {
        let env = env();
        let (status, body) = settled(
            &env,
            Method::POST,
            "/api/devices",
            Some(r#"{"name":"demo-mac","kind":"pc","scope":"company","this":true}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        for round in 0..10 {
            // tokio::spawn: 요청마다 별도 작업으로 띄워, 여러 스레드에서 실제로 동시에 돌게 합니다.
            let add = |name: String| {
                let state = env.state.clone();
                let body = json!({ "kind": "program", "name": name }).to_string();
                tokio::spawn(
                    async move { call(&state, Method::POST, "/api/items", Some(&body)).await },
                )
            };
            let (first, second) = (add(format!("a{round}")), add(format!("b{round}")));
            // 저장하는 동안 읽어도 항상 온전한 설정이 보여야 합니다. (지난 판의 항목과 등록한 프로젝트가 그대로)
            let reader_state = env.state.clone();
            let reader = tokio::spawn(async move {
                for _ in 0..20 {
                    let (status, cfg) = call(&reader_state, Method::GET, "/api/config", None).await;
                    assert_eq!(status, StatusCode::OK, "{cfg}");
                    assert!(cfg["items"].as_array().unwrap().len() >= 2 * round, "{cfg}");
                }
            });
            for added in [first.await.unwrap(), second.await.unwrap()] {
                assert_eq!(added.0, StatusCode::CREATED, "{}", added.1);
            }
            reader.await.unwrap();
            let cfg = Config::load(&env.cfg_path).unwrap();
            assert_eq!(cfg.items.len(), 2 * (round + 1), "round {round}");
            assert_eq!(cfg.projects.len(), 2, "round {round}");
        }
    }

    // 설정 파일이 깨졌을 때 오류 글에 설정 파일의 내용(줄)이 실리지 않습니다.
    #[tokio::test]
    async fn corrupt_config_error_is_fixed_text() {
        let env = env_with(None);
        std::fs::create_dir_all(env.cfg_path.parent().unwrap()).unwrap();
        std::fs::write(&env.cfg_path, "[[projects]\nname = \"secret-line\"\n").unwrap();
        let expected = json!({ "error": "설정 파일을 읽지 못했습니다" });
        assert_eq!(
            get(&env, "/api/config").await,
            (StatusCode::INTERNAL_SERVER_ERROR, expected.clone())
        );
        let (status, body) = post(
            &env,
            "/api/items",
            &json!({ "kind": "program", "name": "n" }).to_string(),
        )
        .await;
        assert_eq!(
            (status, body),
            (StatusCode::INTERNAL_SERVER_ERROR, expected.clone())
        );
        let (status, body) = post(&env, "/api/check", "{}").await;
        assert_eq!(
            (status, body),
            (StatusCode::INTERNAL_SERVER_ERROR, expected)
        );
    }

    // 설정 폴더가 홈 아래일 때, 예전 실행 파일이 저장한 설정에서 멈추며 사용자에게 보이는 글입니다.
    const OLDER_STOP: &str = concat!(
        "설정 파일을 예전 system-ops가 저장했습니다 (config_version 줄이 없습니다). 새 판이 적어 둔 ssh 별칭과 항목의 장비 이름이 지워졌을 수 있어 이 파일을 읽지 않습니다.\n",
        "켜 둔 예전 system-ops(화면 포함)를 먼저 끄고, 둘 가운데 하나를 하세요.\n",
        "1) 새 판이 마지막으로 저장한 설정으로 되돌립니다. 예전 system-ops가 그 뒤에 바꾼 것은 사라집니다.\n",
        "   cp ~/.config/system-ops/config.toml.last-saved ~/.config/system-ops/config.toml\n",
        "2) 지금 파일 그대로 다시 시작합니다. 모든 항목이 이 장비의 것이 되고 ssh 별칭은 없어집니다.\n",
        "   rm ~/.config/system-ops/config.toml.last-saved",
    );

    // 멈춘 설정의 글은 사용자가 할 일이라 고정 문구로 바꾸지 않고 그대로(앞에 `오류: ` 없이) 보냅니다.
    // 설정을 읽는 요청은 모두 같습니다. 멈춤이 아닌 읽기 오류(번호가 0)는 지금처럼 고정 문구입니다.
    #[tokio::test]
    async fn a_stopped_config_is_passed_through_without_the_error_prefix() {
        let mut env = env_with(None);
        env.state.config_path = env.home.join(".config/system-ops/config.toml");
        let config = env.state.config_path.clone();
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, "[identity]\npersonal_github_logins = [\"demo\"]\n").unwrap();
        std::fs::write(
            config.with_file_name("config.toml.last-saved"),
            "config_version = 1\n",
        )
        .unwrap();
        let stopped = (
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": OLDER_STOP }),
        );
        assert_eq!(get(&env, "/api/config").await, stopped);
        assert_eq!(
            post(&env, "/api/items", r#"{"kind":"program","name":"n"}"#).await,
            stopped
        );
        assert_eq!(post(&env, "/api/check", "{}").await, stopped);

        std::fs::write(&config, "config_version = 2\n").unwrap();
        assert_eq!(
            get(&env, "/api/config").await,
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "error": "설정 파일을 더 새로운 system-ops가 저장했습니다 (config_version 2). 이 system-ops는 이 파일을 읽지 않습니다. system-ops를 새로 설치하세요" })
            )
        );
        std::fs::write(&config, "config_version = 0\n").unwrap();
        assert_eq!(
            get(&env, "/api/config").await,
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "error": "설정 파일을 읽지 못했습니다" })
            )
        );
    }

    // 프로젝트가 하나도 없어도 점검은 돌고 두 보고서를 씁니다. (이 시험은 장비 점검을 끈 환경입니다)
    #[tokio::test]
    async fn check_without_projects_still_runs() {
        let env = env_with(Some(base_config()));
        let (status, body) = post_check(&env, r#"{"offline":true}"#).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["personal"]["projects"], json!([]));
        assert_eq!(body["local"]["projects"], json!([]));
        assert!(env.data.join("reports/personal.json").exists());
        assert!(env.data.join("reports/local.json").exists());
    }

    // 화면 서버의 점검도 CLI처럼 설정을 검사합니다. 검사에 걸리면(이름이 같은 프로젝트 둘) 점검하지 않고
    // 그 글(이름만 있고 경로는 없음)을 오류로 돌려줍니다. 보고서도 데이터 폴더도 만들지 않습니다.
    #[tokio::test]
    async fn check_refuses_a_config_that_fails_validation() {
        let mut cfg = base_config();
        cfg.projects = vec![
            project("app", "~/code/mine", Scope::Personal),
            project("app", "~/work/office", Scope::Company),
        ];
        let env = env_with(Some(cfg));
        let (status, body) = post_check(&env, r#"{"offline":true}"#).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
        assert_eq!(
            body,
            json!({ "error": "점검하지 못했습니다: 프로젝트 이름이 중복됩니다: app" })
        );
        assert!(!env.data.exists());
    }

    // 브라우저가 연결을 끊어 처리기가 멈춰도, 점검 스레드가 도는 동안은 상태가 "점검 중"이어야 합니다.
    #[tokio::test]
    async fn status_stays_checking_after_client_disconnect() {
        let env = env();
        let guard = Arc::clone(&env.state.checking).try_lock_owned().unwrap();
        // 점검 스레드를 흉내 냅니다. 신호를 받을 때까지 멈춰 있는 작업입니다.
        let (finish, wait) = std::sync::mpsc::channel::<()>();
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let handler = tokio::spawn(run_while_checking(guard, move || {
            started_tx.send(()).unwrap();
            wait.recv().unwrap();
        }));
        // 작업이 실제로 시작될 때까지 기다린 뒤, 연결이 끊긴 것처럼 처리기를 멈춥니다.
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
            .await
            .unwrap();
        handler.abort();
        let _ = handler.await;

        let (_, body) = get(&env, "/api/status").await;
        assert_eq!(body["checking"], true);
        // 새 점검도 막힙니다.
        let (status, _) = post(&env, "/api/check", r#"{"offline":true}"#).await;
        assert_eq!(status, StatusCode::CONFLICT);

        // 작업이 끝나면 자물쇠가 풀립니다.
        finish.send(()).unwrap();
        for _ in 0..100 {
            let (_, body) = get(&env, "/api/status").await;
            if body["checking"] == false {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("작업이 끝났는데 점검 중으로 남아 있습니다");
    }

    // 머리글을 직접 정해 요청을 보냅니다. (call은 항상 맞는 Host·토큰을 붙입니다)
    async fn send_raw(
        env: &Env,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
    ) -> (StatusCode, Value) {
        send_to(&env.state, method, path, headers, "{}").await
    }

    // 머리글과 몸을 직접 정해 그 상태의 라우터에 보냅니다. (send_raw는 이것에 env의 상태와 몸 "{}"를 넘깁니다)
    async fn send_to(
        state: &AppState,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let response = router(state.clone())
            .oneshot(builder.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    // 보안 검사(Host·Origin·토큰)가 새 API 경로에도 걸려 있는지 못박아 둡니다.
    // 화면 서버가 내는 모든 경로를 적습니다. 경로를 더하면 여기에도 더합니다.
    // (장비 항목 등록은 다음 점검이 실행할 프로그램의 명령을 적을 수 있어서, 막이 빠지면 안 됩니다)
    #[tokio::test]
    async fn api_routes_are_protected() {
        let mut cfg = base_config();
        cfg.projects = vec![
            project("app", "~/code/mine/app", Scope::Personal),
            project("office", "~/work/office", Scope::Company),
        ];
        cfg.devices = vec![crate::config::DeviceEntry {
            name: "demo".to_string(),
            kind: crate::model::DeviceKind::Pc,
            scope: Scope::Company,
            ssh: None,
        }];
        cfg.identity = IdentityConfig {
            personal_github_logins: vec!["demo".to_string()],
        };
        cfg.suggest.roots = vec!["~/code".to_string()];
        cfg.suggest.hidden = vec!["~/code/extra".to_string()];
        let mut tool = crate::config::ItemConfig::new(crate::config::ItemKind::Tool, "demo");
        tool.path = Some("~/code/extra".to_string());
        cfg.items = vec![tool];
        cfg.item_suggest.roots = vec!["~/code".to_string()];
        let env = env_with(Some(cfg));
        let before = std::fs::read_to_string(&env.cfg_path).unwrap();
        let host = format!("127.0.0.1:{PORT}");
        let routes = [
            (Method::GET, "/api/health"),
            (Method::GET, "/api/reports"),
            (Method::GET, "/api/config"),
            (Method::POST, "/api/check"),
            (Method::GET, "/api/status"),
            // 프로젝트, 추천, 개인 계정
            (Method::POST, "/api/projects"),
            (Method::PUT, "/api/projects/app"),
            (Method::DELETE, "/api/projects/app"),
            (Method::GET, "/api/suggestions"),
            (Method::POST, "/api/suggest/roots"),
            (Method::DELETE, "/api/suggest/roots?path=~/code"),
            (Method::POST, "/api/suggest/hidden"),
            (Method::DELETE, "/api/suggest/hidden?path=~/code/extra"),
            (Method::POST, "/api/identity/logins"),
            (Method::DELETE, "/api/identity/logins/demo"),
            // 장비
            (Method::POST, "/api/devices"),
            (Method::PUT, "/api/devices/demo"),
            (Method::DELETE, "/api/devices/demo"),
            // 장비 항목과 항목 추천
            (Method::POST, "/api/items"),
            (Method::PUT, "/api/items?kind=tool&name=demo"),
            (Method::DELETE, "/api/items?kind=tool&name=demo"),
            (Method::GET, "/api/item-suggestions"),
            (Method::POST, "/api/item-suggest/roots"),
            (Method::DELETE, "/api/item-suggest/roots?path=~/code"),
            (Method::POST, "/api/item-suggest/hidden"),
            (
                Method::DELETE,
                "/api/item-suggest/hidden?kind=tool&key=~/code/extra",
            ),
            // 프로그램 올리기
            (Method::POST, "/api/update"),
            // 폴더 고르는 창
            (Method::POST, "/api/pick-folder"),
        ];
        for (method, path) in routes {
            // 토큰이 없거나 틀리면 401
            for headers in [
                vec![("host", host.as_str())],
                vec![("host", host.as_str()), ("x-system-ops-token", "wrong")],
            ] {
                let (status, body) = send_raw(&env, method.clone(), path, &headers).await;
                assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
                assert_eq!(
                    body,
                    json!({ "error": "토큰이 맞지 않습니다" }),
                    "{method} {path}"
                );
            }
            // 다른 Host는 토큰이 맞아도 403
            let (status, body) = send_raw(
                &env,
                method.clone(),
                path,
                &[("host", "evil.example"), ("x-system-ops-token", TOKEN)],
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
            assert_eq!(
                body,
                json!({ "error": "허용되지 않은 주소입니다" }),
                "{method} {path}"
            );
            // 다른 사이트의 Origin으로 오는 바꾸는 요청은 Host와 토큰이 맞아도 403
            if method != Method::GET {
                let (status, body) = send_raw(
                    &env,
                    method.clone(),
                    path,
                    &[
                        ("host", host.as_str()),
                        ("x-system-ops-token", TOKEN),
                        ("origin", "https://evil.example"),
                        ("content-type", "application/json"),
                    ],
                )
                .await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
                assert_eq!(
                    body,
                    json!({ "error": "허용되지 않은 출처입니다" }),
                    "{method} {path}"
                );
            }
        }
        // 처리기는 하나도 돌지 않았습니다. 설정은 그대로이고, 점검도 돌지 않았습니다.
        assert_eq!(std::fs::read_to_string(&env.cfg_path).unwrap(), before);
        assert!(!env.data.exists());
        // 켠 길: 올리기를 켜고 의견이 올려도 됨인 가짜 항목(demo-book의 claude)에 맞는 몸을 보내도 막에서 멈춘다.
        // 위의 목록은 올리기가 꺼진 상태에 몸 "{}"를 보내므로, 처리기가 돌았더라도 가짜 프로그램은 불리지 않는다.
        let rig = Rig::new();
        rig.demo();
        rig.claude("2.1.97");
        let armed_state = armed(&rig);
        let good = r#"{"device":"demo-book","kind":"program","name":"claude"}"#;
        let json = ("content-type", "application/json");
        for (headers, want) in [
            (
                vec![("host", host.as_str()), json],
                StatusCode::UNAUTHORIZED,
            ),
            (
                vec![
                    ("host", host.as_str()),
                    ("x-system-ops-token", "wrong"),
                    json,
                ],
                StatusCode::UNAUTHORIZED,
            ),
            (
                vec![
                    ("host", "evil.example"),
                    ("x-system-ops-token", TOKEN),
                    json,
                ],
                StatusCode::FORBIDDEN,
            ),
            (
                vec![
                    ("host", host.as_str()),
                    ("x-system-ops-token", TOKEN),
                    ("origin", "https://evil.example"),
                    json,
                ],
                StatusCode::FORBIDDEN,
            ),
        ] {
            let (status, _) =
                send_to(&armed_state, Method::POST, "/api/update", &headers, good).await;
            assert_eq!(status, want, "{headers:?}");
        }
        assert!(
            rig.args().is_empty(),
            "가짜 프로그램이 불렸습니다: {:?}",
            rig.args()
        );
        assert!(rig.ssh_calls().is_empty() && rig.log().is_empty());
        assert!(armed_state.updating.try_lock().is_ok());
        // 견줌: 같은 몸을 맞는 머리글로 보내면 막을 지나 이 장비의 가짜 Claude를 읽는다(조회가 닫혀 있어 올리지는 않는다).
        // 위의 넷이 막에서 멈춘 것이지 처리기가 몸을 버린 것이 아님을 이것으로 안다.
        let (status, body) = send_to(
            &armed_state,
            Method::POST,
            "/api/update",
            &[("host", host.as_str()), ("x-system-ops-token", TOKEN), json],
            good,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let args = rig.args();
        assert!(args.contains(&"--version".to_string()), "{args:?}");
        assert!(
            !args.iter().any(|a| a.starts_with("install")) && rig.log().is_empty(),
            "{args:?}"
        );
    }

    // ---- 프로젝트 등록·추천·개인 계정 ----

    // 폴더를 git 저장소로 만들고 origin을 붙입니다. (원격 주소는 지어낸 가짜 값입니다)
    fn make_repo_with_origin(dir: &Path, url: &str) {
        make_project(dir);
        crate::testutil::git_cmd(dir, &["remote", "add", "origin", url]);
    }

    // 개인 계정 demo가 있고 등록한 프로젝트가 없는 환경입니다.
    fn empty_env() -> Env {
        let mut cfg = base_config();
        cfg.identity = IdentityConfig {
            personal_github_logins: vec!["demo".to_string()],
        };
        env_with(Some(cfg))
    }

    #[tokio::test]
    async fn project_add_edit_delete_round_trip() {
        let env = empty_env();
        make_repo_with_origin(
            &env.home.join("code/demo-blog"),
            "git@example.com:demo/demo-blog.git",
        );
        let (s, body) = post(
            &env,
            "/api/projects",
            r#"{"path":"~/code/demo-blog","scope":"company"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["name"], "demo-blog");
        assert_eq!(body["scope"], "company");
        assert_eq!(body["path"], "~/code/demo-blog");
        assert_eq!(body["remote"], "git@example.com:demo/demo-blog.git");
        assert_eq!(body["noRemote"], false);
        assert!(body.get("blocked").is_none() && body.get("kind").is_none());

        let (s, body) = put(
            &env,
            "/api/projects/demo-blog",
            r#"{"name":"blog","kind":"service"}"#,
        )
        .await;
        assert_eq!(
            (s, body["name"].as_str(), body["kind"].as_str()),
            (StatusCode::OK, Some("blog"), Some("service")),
            "{body}"
        );

        // kind: null은 종류를 지웁니다. 칸을 생략하면 그대로입니다.
        let (s, body) = put(&env, "/api/projects/blog", r#"{"scope":"personal"}"#).await;
        assert_eq!(
            (s, body["kind"].as_str()),
            (StatusCode::OK, Some("service"))
        );
        let (s, body) = put(&env, "/api/projects/blog", r#"{"kind":null}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert!(body.get("kind").is_none(), "{body}");

        assert_eq!(
            delete(&env, "/api/projects/blog").await.0,
            StatusCode::NO_CONTENT
        );
        let (s, body) = delete(&env, "/api/projects/blog").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(
            body,
            json!({ "error": "프로젝트를 찾을 수 없습니다: blog" })
        );
        let (s, _) = put(&env, "/api/projects/blog", r#"{"scope":"company"}"#).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_project_without_a_remote_says_so_and_unknown_fields_are_refused() {
        let env = empty_env();
        make_project(&env.home.join("code/demo-tool"));
        let (s, body) = post(
            &env,
            "/api/projects",
            r#"{"path":"~/code/demo-tool","scope":"company"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["noRemote"], true);
        assert!(body.get("remote").is_none());

        let before = config_text(&env);
        for (method_post, path, text) in [
            (
                true,
                "/api/projects",
                r#"{"path":"~/code/mine","scope":"company","group":"a"}"#,
            ),
            (
                false,
                "/api/projects/demo-tool",
                r#"{"scope":"company","group":"a"}"#,
            ),
            (true, "/api/suggest/roots", r#"{"path":"~/code","extra":1}"#),
            (
                true,
                "/api/suggest/hidden",
                r#"{"path":"~/code","extra":1}"#,
            ),
            (true, "/api/identity/logins", r#"{"login":"x","extra":1}"#),
        ] {
            let (s, _) = if method_post {
                post(&env, path, text).await
            } else {
                put(&env, path, text).await
            };
            assert_eq!(s, StatusCode::BAD_REQUEST, "{path}");
        }
        assert_eq!(config_text(&env), before);
    }

    #[tokio::test]
    async fn a_refused_registration_explains_itself_and_saves_nothing() {
        let env = empty_env();
        make_repo_with_origin(
            &env.home.join("code/demo-lib"),
            "git@example.com:acme/demo-lib.git",
        );
        let before = config_text(&env);
        let (s, body) = post(
            &env,
            "/api/projects",
            r#"{"path":"~/code/demo-lib","scope":"personal"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .contains("개인 계정 목록에 없습니다"),
            "{body}"
        );
        assert_eq!(config_text(&env), before);
    }

    // 빈 폴더나 공백뿐인 폴더로 등록하거나 고치는 요청은 홈 폴더로 읽지 않고 manage의 글로 400입니다. 설정은 그대로입니다.
    #[tokio::test]
    async fn a_blank_project_folder_is_refused() {
        let env = empty_env();
        make_project(&env.home.join("code/demo-tool"));
        let (s, body) = post(
            &env,
            "/api/projects",
            r#"{"path":"~/code/demo-tool","scope":"company"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let before = config_text(&env);
        for blank in ["", "  "] {
            let (s, body) = post(
                &env,
                "/api/projects",
                &json!({ "path": blank, "scope": "company" }).to_string(),
            )
            .await;
            assert_eq!(s, StatusCode::BAD_REQUEST, "{blank:?} {body}");
            assert_eq!(body, json!({ "error": "폴더를 입력하세요" }), "{blank:?}");
            let (s, body) = put(
                &env,
                "/api/projects/demo-tool",
                &json!({ "path": blank }).to_string(),
            )
            .await;
            assert_eq!(s, StatusCode::BAD_REQUEST, "{blank:?} {body}");
            assert_eq!(body, json!({ "error": "폴더를 입력하세요" }), "{blank:?}");
        }
        assert_eq!(config_text(&env), before);
    }

    #[tokio::test]
    async fn names_with_korean_and_spaces_work_in_the_path() {
        let env = empty_env();
        make_project(&env.home.join("code/demo-blog"));
        let (s, body) = post(
            &env,
            "/api/projects",
            r#"{"path":"~/code/demo-blog","scope":"company","name":"데모 블로그"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["name"], "데모 블로그");

        let encoded = "/api/projects/%EB%8D%B0%EB%AA%A8%20%EB%B8%94%EB%A1%9C%EA%B7%B8";
        let (s, body) = put(&env, encoded, r#"{"kind":"internal"}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["name"], "데모 블로그");
        assert_eq!(delete(&env, encoded).await.0, StatusCode::NO_CONTENT);
        assert!(!config_text(&env).contains("데모 블로그"));
    }

    // 점검이 점검 잠금 파일을 쥔 채입니다. 화면 서버의 점검과 터미널의 점검이 같은 파일을 씁니다.
    #[tokio::test]
    async fn changes_are_refused_with_409_while_a_check_runs() {
        let env = env();
        std::fs::create_dir_all(&env.data).unwrap();
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(env.data.join("check.lock"))
            .unwrap();
        lock.lock().unwrap();
        let before = config_text(&env);

        let (s, body) = call(
            &env.state,
            Method::PUT,
            "/api/projects/app",
            Some(r#"{"scope":"company"}"#),
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert_eq!(body, json!({ "error": "이미 점검 중입니다" }));
        let (s, _) = call(&env.state, Method::DELETE, "/api/projects/app", None).await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert_eq!(config_text(&env), before); // 아무것도 바뀌지 않았다

        // 나머지는 점검 중에도 됩니다.
        let (s, body) = post(&env, "/api/identity/logins", r#"{"login":"demo"}"#).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{body}");
        let (s, _) = post(&env, "/api/suggest/hidden", r#"{"path":"~/code/extra"}"#).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        drop(lock);
    }

    #[tokio::test]
    async fn config_shows_blocked_projects_and_notices() {
        let mut cfg = base_config();
        cfg.identity = IdentityConfig {
            personal_github_logins: vec!["demo".to_string()],
        };
        cfg.projects = vec![
            ProjectConfig {
                remote: Some("git@example.com:demo/demo-blog.git".to_string()),
                ..project("demo-blog", "~/code/mine/app", Scope::Personal)
            },
            ProjectConfig {
                remote: Some("git@example.com:acme/demo-old.git".to_string()),
                ..project("demo-old", "~/code/extra", Scope::Personal)
            },
            project("demo-api", "~/work/office", Scope::Company),
        ];
        cfg.suggest.roots = vec!["~/code".to_string()];
        let env = env_with(Some(cfg));
        // 옛 모양(그룹)이 남은 설정을 읽으면 안내가 생깁니다.
        let mut text = config_text(&env);
        text.push_str("\n[[groups]]\nname = \"mine\"\npath = \"~/code\"\nscope = \"personal\"\n");
        std::fs::write(&env.cfg_path, text).unwrap();

        let (s, body) = get(&env, "/api/config").await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert!(body["projects"][0].get("blocked").is_none(), "{body}");
        assert!(
            body["projects"][1]["blocked"]
                .as_str()
                .unwrap()
                .contains("개인 계정 목록에 없습니다"),
            "{body}"
        );
        assert_eq!(body["projects"][1]["noRemote"], false);
        assert_eq!(body["projects"][2]["noRemote"], true);
        assert_eq!(body["projects"][2]["path"], "~/work/office");
        assert_eq!(body["roots"], json!(["~/code"]));
        assert!(!body["notices"].as_array().unwrap().is_empty(), "{body}");
        assert!(body.get("groups").is_none());
    }

    // 더 쓰지 않는 [server]·[github]가 남은 설정을 읽으면 안내 한 줄이 notices에 실립니다. 예전에 검사에서 멈추던 값이
    // 들어 있어도 설정을 보이고 점검도 돕니다. 읽기와 점검은 파일을 고치지 않고, 화면에서 저장하면 두 표가 사라져
    // 그 뒤로는 안내가 없습니다.
    #[tokio::test]
    async fn config_shows_the_old_table_notice_and_a_save_drops_the_tables() {
        let env = empty_env();
        let mut text = config_text(&env);
        text.push_str(
            "\n[server]\nscan_dirs = [\"~/demo-apps\"]\n\n[[server.projects]]\nname = \"demo-blog\"\npath = \"/srv/demo-blog\"\n\n[github]\ntoken_file = \"demo-token\"\n",
        );
        std::fs::write(&env.cfg_path, &text).unwrap();

        let (s, body) = get(&env, "/api/config").await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(
            body["notices"],
            json!(["[server]·[github]는 더 쓰지 않습니다. 다음에 저장할 때 지워집니다"]),
            "{body}"
        );
        let (s, body) = post_check(&env, r#"{"offline":true}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(config_text(&env), text);

        // 화면의 저장(개인 계정 더하기) 뒤에는 두 표가 없고 안내도 없습니다.
        let (s, body) = post(&env, "/api/identity/logins", r#"{"login":"demo-two"}"#).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{body}");
        let saved = config_text(&env);
        let table: toml::Table = toml::from_str(&saved).unwrap();
        assert!(
            !table.contains_key("server") && !table.contains_key("github"),
            "{saved}"
        );
        let (s, body) = get(&env, "/api/config").await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["notices"], json!([]), "{body}");
        assert_eq!(
            body["identity"]["personalGithubLogins"],
            json!(["demo", "demo-two"])
        );
    }

    #[tokio::test]
    async fn suggestions_list_candidates_and_hiding_flags_them() {
        let env = empty_env();
        let (status, body) = settled(
            &env,
            Method::POST,
            "/api/devices",
            Some(r#"{"name":"demo-mac","kind":"pc","scope":"company","this":true}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        make_repo_with_origin(
            &env.home.join("code/demo-notes"),
            "git@example.com:demo/demo-notes.git",
        );
        make_project(&env.home.join("code/demo-tool"));
        let (s, _) = post(&env, "/api/suggest/roots", r#"{"path":"~/code"}"#).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        let (s, _) = post(&env, "/api/suggest/roots", r#"{"path":"~/nowhere"}"#).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);

        let names = |body: &Value| -> Vec<(String, bool)> {
            body["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| {
                    (
                        c["name"].as_str().unwrap().to_string(),
                        c["hidden"].as_bool().unwrap(),
                    )
                })
                .collect()
        };
        let (s, body) = get(&env, "/api/suggestions").await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let found = names(&body);
        assert!(found.contains(&("demo-notes".to_string(), false)), "{body}");
        assert!(found.contains(&("demo-tool".to_string(), false)), "{body}");
        assert_eq!(body["missingRoots"], json!([]));
        let notes = body["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "demo-notes")
            .unwrap();
        assert_eq!(notes["path"], "~/code/demo-notes");
        assert_eq!(notes["guessedScope"], "personal");
        assert_eq!(notes["remoteChoices"], json!([]));

        // 숨기면 hidden: true로 그대로 나오고, 풀면 false입니다.
        let (s, _) = post(
            &env,
            "/api/suggest/hidden",
            r#"{"path":"~/code/demo-tool"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        let (_, body) = get(&env, "/api/suggestions").await;
        assert!(
            names(&body).contains(&("demo-tool".to_string(), true)),
            "{body}"
        );
        let (s, _) = delete(&env, "/api/suggest/hidden?path=~/code/demo-tool").await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        let (_, body) = get(&env, "/api/suggestions").await;
        assert!(
            names(&body).contains(&("demo-tool".to_string(), false)),
            "{body}"
        );

        // 훑을 폴더 아래의 저장소를 도구로 등록하면 프로젝트 추천에서 빠집니다. (한 폴더는 프로젝트나 도구 하나로만)
        make_repo_with_origin(
            &env.home.join("code/demo-kit"),
            "git@example.com:demo/demo-kit.git",
        );
        let (_, body) = get(&env, "/api/suggestions").await;
        assert!(
            names(&body).contains(&("demo-kit".to_string(), false)),
            "{body}"
        );
        let (s, body) = post(
            &env,
            "/api/items",
            r#"{"kind":"tool","path":"~/code/demo-kit","scope":"company"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::CREATED, "{body}");
        let (_, body) = get(&env, "/api/suggestions").await;
        let found = names(&body);
        assert!(!found.iter().any(|(name, _)| name == "demo-kit"), "{body}");
        assert!(found.contains(&("demo-notes".to_string(), false)), "{body}");

        // 없어진 훑을 폴더는 missingRoots에 나옵니다. 폴더가 없어도 뺄 수 있고, 퍼센트 부호화된 경로도 읽습니다.
        std::fs::remove_dir_all(env.home.join("code")).unwrap();
        let (_, body) = get(&env, "/api/suggestions").await;
        assert_eq!(body["missingRoots"], json!(["~/code"]));
        assert_eq!(body["candidates"], json!([]));
        let (s, _) = delete(&env, "/api/suggest/roots?path=%7E%2Fcode").await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        let (_, body) = get(&env, "/api/config").await;
        assert_eq!(body["roots"], json!([]));
    }

    #[tokio::test]
    async fn a_missing_path_query_or_unknown_entry_is_400() {
        let env = empty_env();
        for path in ["/api/suggest/roots", "/api/suggest/hidden"] {
            let (s, body) = delete(&env, path).await;
            assert_eq!(s, StatusCode::BAD_REQUEST, "{path}");
            assert!(body["error"].as_str().is_some());
        }
        let (s, _) = delete(&env, "/api/suggest/roots?path=~/code").await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let (s, _) = delete(&env, "/api/suggest/hidden?path=~/code").await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_candidate_with_several_remotes_lists_the_choices() {
        let env = empty_env();
        let dir = env.home.join("code/demo-multi");
        make_project(&dir);
        crate::testutil::git_cmd(
            &dir,
            &[
                "remote",
                "add",
                "mirror",
                "git@example.com:demo/demo-multi.git",
            ],
        );
        crate::testutil::git_cmd(
            &dir,
            &[
                "remote",
                "add",
                "backup",
                "git@example.com:demo/demo-backup.git",
            ],
        );
        post(&env, "/api/suggest/roots", r#"{"path":"~/code"}"#).await;
        let (_, body) = get(&env, "/api/suggestions").await;
        let multi = body["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "demo-multi")
            .unwrap();
        let choices = multi["remoteChoices"].as_array().unwrap();
        assert_eq!(choices.len(), 2, "{body}");
        assert!(
            choices
                .iter()
                .all(|c| c["name"].is_string() && c["url"].is_string())
        );
        assert_eq!(multi["remote"], Value::Null);

        // 원격 이름을 골라 등록합니다.
        let (s, body) = post(
            &env,
            "/api/projects",
            r#"{"path":"~/code/demo-multi","remoteName":"mirror","scope":"personal"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["remote"], "git@example.com:demo/demo-multi.git");
    }

    // 회사로 등록한 프로젝트를 개인으로 고치는 요청은, 원격 주소의 주인이 개인 계정 목록에 없으면
    // 400과 그 까닭입니다. 설정은 그대로입니다.
    #[tokio::test]
    async fn editing_a_company_project_to_personal_is_refused() {
        let env = empty_env();
        make_repo_with_origin(
            &env.home.join("code/own-repo"),
            "git@example.com:acme/own-repo.git",
        );
        let (s, body) = post(
            &env,
            "/api/projects",
            r#"{"path":"~/code/own-repo","scope":"company"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let before = config_text(&env);
        let (s, body) = put(&env, "/api/projects/own-repo", r#"{"scope":"personal"}"#).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(
            body,
            json!({ "error": "원격 주소의 주인(acme)이 개인 계정 목록에 없습니다" })
        );
        assert_eq!(config_text(&env), before);
    }

    #[tokio::test]
    async fn personal_logins_can_be_added_and_removed_unless_in_use() {
        let env = empty_env();
        let (s, _) = post(&env, "/api/identity/logins", r#"{"login":"demo-two"}"#).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        let (_, body) = get(&env, "/api/config").await;
        assert_eq!(
            body["identity"]["personalGithubLogins"],
            json!(["demo", "demo-two"])
        );
        let (s, body) = post(&env, "/api/identity/logins", r#"{"login":"a/b"}"#).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");

        make_repo_with_origin(
            &env.home.join("code/demo-blog"),
            "git@example.com:demo/demo-blog.git",
        );
        let (s, _) = post(
            &env,
            "/api/projects",
            r#"{"path":"~/code/demo-blog","scope":"personal"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        // 쓰고 있는 계정은 뺄 수 없습니다.
        let (s, body) = delete(&env, "/api/identity/logins/demo").await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(
            body["error"].as_str().unwrap().contains("demo-blog"),
            "{body}"
        );
        assert_eq!(
            delete(&env, "/api/identity/logins/demo-two").await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            delete(&env, "/api/identity/logins/demo-two").await.0,
            StatusCode::BAD_REQUEST
        );
    }

    #[tokio::test]
    async fn refusals_never_show_real_paths_outside_home() {
        let env = empty_env();
        let outside = env._dir.path().join("elsewhere/demo-ghost");
        let outside_text = outside.to_string_lossy().to_string();
        let tmp_text = env._dir.path().to_string_lossy().to_string();
        let encoded = outside_text.replace('/', "%2F");
        let cases = [
            post(
                &env,
                "/api/projects",
                &json!({ "path": outside_text, "scope": "company" }).to_string(),
            )
            .await,
            post(
                &env,
                "/api/suggest/roots",
                &json!({ "path": outside_text }).to_string(),
            )
            .await,
            delete(&env, &format!("/api/suggest/roots?path={encoded}")).await,
            delete(&env, &format!("/api/suggest/hidden?path={encoded}")).await,
        ];
        for (s, body) in cases {
            assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
            let text = body["error"].as_str().unwrap();
            assert!(!text.contains(&tmp_text), "{text}");
            assert!(!text.contains("elsewhere"), "{text}");
        }
        // 홈 아래의 경로는 ~ 꼴로 보입니다.
        let (_, body) = post(
            &env,
            "/api/projects",
            r#"{"path":"~/code/none","scope":"company"}"#,
        )
        .await;
        assert!(
            body["error"].as_str().unwrap().contains("~/code/none"),
            "{body}"
        );
    }

    // web/src/types의 .ts 파일(index.ts 제외)이 index.ts의 내보내기 줄과 같은지 봅니다.
    // 새 타입을 만들고 index.ts에 한 줄 넣는 것을 잊으면 여기서 걸립니다.
    #[test]
    fn types_index_lists_every_file() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/src/types");
        let mut files: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| {
                let name = entry.unwrap().file_name().to_string_lossy().to_string();
                let stem = name.strip_suffix(".ts")?;
                (stem != "index").then(|| stem.to_string())
            })
            .collect();
        files.sort();

        let index = std::fs::read_to_string(dir.join("index.ts")).unwrap();
        let mut exported: Vec<String> = index
            .lines()
            .filter_map(|line| {
                // `export type { Name } from "./Name";` 줄에서 파일 이름을 꺼냅니다.
                let rest = line.trim().strip_prefix("export type {")?;
                let file = rest.split("from \"./").nth(1)?;
                Some(file.split('"').next()?.to_string())
            })
            .collect();
        exported.sort();
        assert_eq!(files, exported, "web/src/types/index.ts를 맞춰 주세요");
    }
}
