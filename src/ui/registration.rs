// 프로젝트 등록, 추천(훑을 폴더·숨긴 후보), 개인 계정 목록을 다루는 JSON API입니다. (/api 아래)
// 오류는 api.rs와 같이 {"error": "한국어 문구"}이고, 글에서는 실제 경로를 가립니다.
// 설정을 고치는 처리기는 모두 설정 자물쇠 안에서 합니다. 점검 자물쇠(state.checking)는 잡지 않습니다.
// 프로젝트를 고치거나 지우는 일은 manage가 점검 잠금 파일을 직접 잡고, 점검이 돌고 있으면 CheckError::Busy로 끝납니다.
// 프로젝트를 고친 답(ProjectSaved)에는 구분을 바꿔 지운 칸의 줄(clearedLine)이 실리고, 화면은 auto_fix와 넘길 곳을 보이지도 고치지도 않습니다.

use std::path::{Path as FsPath, PathBuf};

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use super::AppState;
use super::api::{ApiError, load_config, parse, scrub, with_config_lock};
use crate::check::{CheckError, scrub_roots};
use crate::config::{Config, ProjectConfig};
use crate::manage::{self, AddProject, EditProject, ManageError};
use crate::model::{ProjectKind, Scope};
use crate::paths;
use crate::save_lock::SaveLockBusy;
use crate::suggest::{Candidate, suggest, tool_folders};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects", post(add_project))
        .route(
            "/api/projects/{name}",
            axum::routing::put(edit_project).merge(delete(delete_project)),
        )
        .route("/api/suggestions", get(get_suggestions))
        .route(
            "/api/suggest/roots",
            post(add_root).merge(delete(remove_root)),
        )
        .route("/api/suggest/hidden", post(hide).merge(delete(unhide)))
        .route("/api/identity/logins", post(add_login))
        .route("/api/identity/logins/{login}", delete(remove_login))
}

// ---- 보이는 모양 ----

// 설정 화면에 보이는 등록한 프로젝트입니다. 경로는 설정에 적힌 `~/…` 꼴 그대로입니다.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectView {
    pub name: String,
    pub scope: Scope,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remote: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subdir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kind: Option<ProjectKind>,
    // 개인 구분이 원격 주소와 맞지 않아 막힌 까닭입니다. 막히지 않았으면 없습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked: Option<String>,
    pub no_remote: bool,
    // 프로젝트가 떠 있는 곳입니다. `container`나 등록한 서버 이름이고, 적혀 있지 않으면 없습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deployed: Option<String>,
    // 점검이 읽는 기준 가지입니다. (원격 이름을 붙이지 않은 이름) 적혀 있지 않으면 없습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base: Option<String>,
}

impl ProjectView {
    fn new(project: &ProjectConfig, blocked: Option<String>) -> ProjectView {
        ProjectView {
            name: project.name.clone(),
            scope: project.scope,
            remote: project.remote.clone(),
            subdir: project.subdir.clone(),
            path: project.path.clone(),
            kind: project.kind,
            blocked,
            no_remote: project.remote.is_none(),
            deployed: project.deployed.clone(),
            base: project.base.clone(),
        }
    }
}

// PUT /api/projects/{name}의 답입니다. 그 프로젝트의 보이는 모양에 칸 하나를 더한 꼴입니다.
#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectSaved {
    #[serde(flatten)]
    pub project: ProjectView,
    // 이 저장이 알리는 복사본의 줄과 지운 칸의 줄입니다(`saved_lines`의 줄을 `\n`으로 이은 것). 알릴 것이 없으면 키가 없습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cleared_line: Option<String>,
}

// 등록한 프로젝트 전체를 설정 순서대로 보입니다. 막힌 것에는 까닭을 답니다.
pub(super) fn project_views(cfg: &Config) -> Vec<ProjectView> {
    let blocked = cfg.blocked();
    cfg.projects
        .iter()
        .map(|project| {
            let reason = blocked
                .iter()
                .find(|(p, _)| p.name == project.name)
                .map(|(_, block)| block.message());
            ProjectView::new(project, reason)
        })
        .collect()
}

// 폴더에 있는 원격 하나입니다. (원격이 여럿이고 origin이 없을 때 사용자가 고릅니다)
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct RemoteChoiceView {
    pub name: String,
    pub url: String,
}

// 등록할 만한 폴더 하나입니다. suggest::Candidate와 칸이 같습니다.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CandidateView {
    pub name: String,
    pub path: String,
    pub remote: Option<String>,
    pub remote_choices: Vec<RemoteChoiceView>,
    pub subdir: Option<String>,
    pub stack: Vec<String>,
    pub guessed_scope: Scope,
    pub same_repo_as: Option<String>,
    pub cannot_register: Option<String>,
    pub hidden: bool,
}

impl CandidateView {
    fn new(candidate: Candidate) -> CandidateView {
        CandidateView {
            name: candidate.name,
            path: candidate.path,
            remote: candidate.remote,
            remote_choices: candidate
                .remote_choices
                .into_iter()
                .map(|r| RemoteChoiceView {
                    name: r.name,
                    url: r.url,
                })
                .collect(),
            subdir: candidate.subdir,
            stack: candidate.stack,
            guessed_scope: candidate.guessed_scope,
            same_repo_as: candidate.same_repo_as,
            cannot_register: candidate.cannot_register,
            hidden: candidate.hidden,
        }
    }
}

#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
struct SuggestionsResponse {
    // 숨긴 후보도 hidden: true로 모두 넣습니다. 거르는 것은 화면이 합니다.
    candidates: Vec<CandidateView>,
    // 찾을 수 없었던 훑을 폴더입니다. 적힌 그대로입니다.
    missing_roots: Vec<String>,
}

// ---- 오류 ----

// 사용자가 적은 폴더 경로가 홈 밖이면, 그 실제 경로를 가릴 이름표입니다. 홈 아래는 `~`로 가려지므로 따로 두지 않습니다.
// (오류 글에는 사용자가 적은 폴더가 적힌 그대로, 또는 저장할 꼴로 다듬어져(`..`, 겹친 `/`를 없앰) 들어 있을 수 있어서
// 두 꼴을 모두 둡니다. 상대 경로는 홈 기준입니다)
fn input_roots(home: &FsPath, raw: &str) -> Vec<(String, PathBuf)> {
    let raw = raw.trim();
    let form = if paths::is_absolute_or_home(raw) {
        raw.to_string()
    } else {
        paths::absolute_from(home, raw)
    };
    let typed = paths::expand_tilde_with(form.trim_end_matches('/'), home);
    let cleaned = paths::folder_path(raw, home, home);
    let mut folders = vec![typed];
    if !folders.contains(&cleaned) {
        folders.push(cleaned);
    }
    folders
        .into_iter()
        .filter(|folder| !folder.starts_with(home))
        .map(|folder| ("<입력한 폴더>".to_string(), folder))
        .collect()
}

// 글에서 가릴 폴더들입니다. 설정에 있는 폴더와, 이번 요청에 사용자가 적은 폴더입니다.
pub(super) fn scrub_set(state: &AppState, cfg: &Config, inputs: &[&str]) -> Vec<(String, PathBuf)> {
    let mut roots = scrub_roots(cfg, &state.home, std::env::var_os("CLAUDE_CONFIG_DIR"));
    roots.extend(inputs.iter().flat_map(|raw| input_roots(&state.home, raw)));
    roots
}

// manage가 돌려준 오류를 응답으로 바꿉니다. 글을 비교하지 않고 오류의 종류로 가립니다.
// 점검 중이면 409, 없는 프로젝트는 404, 그 밖의 거절(RegisterError 등)은 글 그대로 400입니다.
// 설정 저장의 잠금을 쥐지 못했으면(SaveLockBusy) 409와 그 고정된 글입니다. 가릴 경로가 없어 scrub을 거치지 않습니다.
pub(super) fn refusal(
    state: &AppState,
    err: anyhow::Error,
    roots: &[(String, PathBuf)],
) -> ApiError {
    if err.downcast_ref::<SaveLockBusy>().is_some() {
        return ApiError::new(StatusCode::CONFLICT, SaveLockBusy.to_string());
    }
    if matches!(err.downcast_ref::<CheckError>(), Some(CheckError::Busy)) {
        return ApiError::busy();
    }
    let text = scrub(state, &format!("{err:#}"), roots);
    if err.downcast_ref::<ManageError>().is_some() {
        return ApiError::new(StatusCode::NOT_FOUND, text);
    }
    ApiError::bad_request(text)
}

// ---- 프로젝트 ----

// POST /api/projects 본문입니다. 폴더(path)가 있으면 원격은 폴더에서 읽으므로 remote는 폴더 없이 등록할 때만 씁니다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AddProjectBody {
    path: Option<String>,
    remote: Option<String>,
    remote_name: Option<String>,
    name: Option<String>,
    scope: Scope,
    kind: Option<ProjectKind>,
    deployed: Option<String>,
    base: Option<String>,
}

async fn add_project(
    State(state): State<AppState>,
    body: Result<Json<AddProjectBody>, JsonRejection>,
) -> Result<Json<ProjectView>, ApiError> {
    let body = parse(body)?;
    let project = with_config_lock(&state, move |state| {
        let cfg = load_config(state)?;
        let roots = scrub_set(state, &cfg, &[body.path.as_deref().unwrap_or_default()]);
        let req = AddProject {
            path: body.path,
            remote: body.remote,
            remote_name: body.remote_name,
            name: body.name,
            scope: body.scope,
            kind: body.kind,
            deployed: body.deployed,
            base: body.base,
            auto_fix: None,
            handoff: None,
            key: None,
        };
        manage::add_project(&state.config_path, &state.home, &state.home, req)
            .map_err(|e| refusal(state, e, &roots))
    })
    .await?;
    Ok(Json(ProjectView::new(&project, None)))
}

// 칸이 없으면 None, null이면 Some(None), 값이 있으면 Some(Some(값))으로 읽습니다. (종류 지우기를 나타내려는 것입니다)
pub(super) fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

// PUT /api/projects/{name} 본문입니다. 없는 칸은 그대로 두고, kind가 null이면 종류를, deployed가 null이면 떠 있는 곳을, base가 null이면 기준 가지를 지웁니다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct EditProjectBody {
    name: Option<String>,
    scope: Option<Scope>,
    path: Option<String>,
    #[serde(default, deserialize_with = "present")]
    kind: Option<Option<ProjectKind>>,
    #[serde(default)]
    reread: bool,
    // kind와 같이 칸이 없으면 그대로, null이면 떠 있는 곳을 지웁니다.
    #[serde(default, deserialize_with = "present")]
    deployed: Option<Option<String>>,
    // 칸이 없으면 그대로, null이면 기준 가지를 지웁니다. (적은 가지는 받아 둔 것이어야 합니다)
    #[serde(default, deserialize_with = "present")]
    base: Option<Option<String>>,
}

async fn edit_project(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Result<Json<EditProjectBody>, JsonRejection>,
) -> Result<Json<ProjectSaved>, ApiError> {
    let body = parse(body)?;
    let edited = with_config_lock(&state, move |state| {
        let cfg = load_config(state)?;
        let roots = scrub_set(state, &cfg, &[body.path.as_deref().unwrap_or_default()]);
        let req = EditProject {
            name: body.name,
            scope: body.scope,
            path: body.path,
            kind: body.kind,
            reread: body.reread,
            deployed: body.deployed,
            base: body.base,
            auto_fix: None,
            handoff: None,
            key: None,
        };
        manage::edit_project(
            &state.config_path,
            &state.data_dir,
            &state.home,
            &state.home,
            &name,
            req,
        )
        .map_err(|e| refusal(state, e, &roots))
    })
    .await?;
    let lines = manage::saved_lines(&edited);
    Ok(Json(ProjectSaved {
        project: ProjectView::new(&edited.project, None),
        cleared_line: (!lines.is_empty()).then(|| lines.join("\n")),
    }))
}

async fn delete_project(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    with_config_lock(&state, move |state| {
        let cfg = load_config(state)?;
        let roots = scrub_set(state, &cfg, &[]);
        // 답이 204라 복사본의 줄은 화면에 보이지 않습니다(결정 7).
        manage::remove_project(&state.config_path, &state.data_dir, &name)
            .map(drop)
            .map_err(|e| refusal(state, e, &roots))
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- 추천 ----

async fn get_suggestions(
    State(state): State<AppState>,
) -> Result<Json<SuggestionsResponse>, ApiError> {
    let cfg = load_config(&state)?;
    // 폴더를 훑는 일은 멈춰 기다리는 코드라 별도 스레드에서 합니다. 설정을 고치지 않으므로 자물쇠는 필요 없습니다.
    let home = state.home.clone();
    let found = tokio::task::spawn_blocking(move || {
        suggest(
            &cfg.suggest.roots,
            &cfg.suggest.hidden,
            &cfg.projects,
            &tool_folders(&cfg),
            &cfg.identity,
            &home,
        )
    })
    .await
    .map_err(|_| ApiError::internal("내부 오류"))?;
    Ok(Json(SuggestionsResponse {
        candidates: found
            .candidates
            .into_iter()
            .map(CandidateView::new)
            .collect(),
        missing_roots: found.missing_roots,
    }))
}

// 훑을 폴더·숨긴 후보를 더하는 본문입니다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PathBody {
    pub(super) path: String,
}

// 훑을 폴더·숨긴 후보를 빼는 요청의 쿼리입니다. (?path=…, 퍼센트 부호화된 글을 axum이 풀어 줍니다)
#[derive(Deserialize)]
pub(super) struct PathQuery {
    path: Option<String>,
}

pub(super) fn query_path(
    query: Result<Query<PathQuery>, QueryRejection>,
) -> Result<String, ApiError> {
    match query {
        Ok(Query(PathQuery { path: Some(path) })) => Ok(path),
        _ => Err(ApiError::bad_request("path가 필요합니다")),
    }
}

// 설정을 읽고 경로를 가릴 폴더를 정한 뒤, 경로 하나를 받는 manage 함수를 자물쇠 안에서 돌립니다.
pub(super) async fn change_path(
    state: &AppState,
    path: String,
    work: fn(&FsPath, &FsPath, &FsPath, &str) -> anyhow::Result<()>,
) -> Result<StatusCode, ApiError> {
    with_config_lock(state, move |state| {
        let cfg = load_config(state)?;
        let roots = scrub_set(state, &cfg, &[&path]);
        work(&state.config_path, &state.home, &state.home, &path)
            .map_err(|e| refusal(state, e, &roots))
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn add_root(
    State(state): State<AppState>,
    body: Result<Json<PathBody>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    change_path(&state, parse(body)?.path, manage::add_root).await
}

async fn remove_root(
    State(state): State<AppState>,
    query: Result<Query<PathQuery>, QueryRejection>,
) -> Result<StatusCode, ApiError> {
    change_path(&state, query_path(query)?, manage::remove_root).await
}

async fn hide(
    State(state): State<AppState>,
    body: Result<Json<PathBody>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    change_path(&state, parse(body)?.path, manage::hide).await
}

async fn unhide(
    State(state): State<AppState>,
    query: Result<Query<PathQuery>, QueryRejection>,
) -> Result<StatusCode, ApiError> {
    change_path(&state, query_path(query)?, manage::unhide).await
}

// ---- 개인 계정 ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginBody {
    login: String,
}

async fn add_login(
    State(state): State<AppState>,
    body: Result<Json<LoginBody>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let body = parse(body)?;
    with_config_lock(&state, move |state| {
        let cfg = load_config(state)?;
        let roots = scrub_set(state, &cfg, &[]);
        manage::add_login(&state.config_path, &body.login).map_err(|e| refusal(state, e, &roots))
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_login(
    State(state): State<AppState>,
    Path(login): Path<String>,
) -> Result<StatusCode, ApiError> {
    with_config_lock(&state, move |state| {
        let cfg = load_config(state)?;
        let roots = scrub_set(state, &cfg, &[]);
        manage::remove_login(&state.config_path, &login).map_err(|e| refusal(state, e, &roots))
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode};
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::super::{AppState, router};
    use crate::config::{Config, HandoffConfig, IdentityConfig, ProjectConfig};
    use crate::model::Scope;

    const TOKEN: &str = "test-token-0123";
    const PORT: u16 = 4321;

    // 임시 설정·데이터·홈 폴더로 만든 시험 환경입니다. 홈 아래에 code/demo 폴더가 있습니다.
    struct Env {
        _dir: tempfile::TempDir,
        cfg_path: std::path::PathBuf,
        state: AppState,
    }

    fn env_with(cfg: Config) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join("code/demo")).unwrap();
        let data = dir.path().join("data");
        let cfg_path = dir.path().join("config/config.toml");
        cfg.save(&cfg_path).unwrap();
        let mut state = AppState::new(cfg_path.clone(), data, home).unwrap();
        state.token = TOKEN.to_string();
        state.port = PORT;
        state.device = false; // 개발자 장비를 읽지 않습니다.
        Env {
            _dir: dir,
            cfg_path,
            state,
        }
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

    fn config_text(env: &Env) -> String {
        std::fs::read_to_string(&env.cfg_path).unwrap_or_default()
    }

    // 이 파일의 저장하는 길 모두다. 점검 잠금을 쥐지 않는 길과 쥐는 길(프로젝트 고치기, 지우기) 모두 설정 저장의 잠금을
    // 쥐지 못하면 409와 그 글이고 아무것도 바뀌지 않는다. 요청은 저장 함수까지 닿아야 한다(처리기가 먼저 거절하는
    // 본문이나 쿼리가 아니다).
    #[tokio::test]
    async fn a_save_that_cannot_take_the_save_lock_is_409_with_the_save_text() {
        let env = env_with(Config {
            projects: vec![ProjectConfig {
                name: "demo".to_string(),
                scope: Scope::Company,
                remote: None,
                subdir: None,
                base: None,
                path: Some("~/code/demo".to_string()),
                kind: None,
                deployed: None,
                auto_fix: None,
                handoff: None,
                key: None,
            }],
            ..Config::default()
        });
        let before = config_text(&env);
        let _held = crate::save_lock::testing::hold(&env.cfg_path);
        crate::save_lock::testing::set_wait(&env.cfg_path, std::time::Duration::from_millis(30));
        let busy = json!({ "error": "저장하지 않았습니다. 다른 명령이나 화면 서버가 설정을 저장하고 있습니다. 잠시 뒤에 다시 하세요" });
        let requests = [
            (
                Method::POST,
                "/api/projects",
                Some(r#"{"scope":"company","name":"demo-two"}"#),
            ),
            (
                Method::PUT,
                "/api/projects/demo",
                Some(r#"{"scope":"personal"}"#),
            ),
            (Method::DELETE, "/api/projects/demo", None),
            (
                Method::POST,
                "/api/suggest/roots",
                Some(r#"{"path":"~/code"}"#),
            ),
            (Method::DELETE, "/api/suggest/roots?path=~/code", None),
            (
                Method::POST,
                "/api/suggest/hidden",
                Some(r#"{"path":"~/code/demo"}"#),
            ),
            (Method::DELETE, "/api/suggest/hidden?path=~/code/demo", None),
            (
                Method::POST,
                "/api/identity/logins",
                Some(r#"{"login":"demo-login"}"#),
            ),
            (Method::DELETE, "/api/identity/logins/demo-login", None),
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

    // 홈의 ~/code/demo 폴더를 쓰는 프로젝트입니다(env_with가 그 폴더를 만든다). 원격은 없다.
    fn keyed(
        name: &str,
        scope: Scope,
        auto_fix: Option<&str>,
        handoff: Option<&str>,
    ) -> ProjectConfig {
        ProjectConfig {
            name: name.into(),
            scope,
            remote: None,
            subdir: None,
            base: None,
            path: Some("~/code/demo".into()),
            kind: None,
            deployed: None,
            auto_fix: auto_fix.map(Into::into),
            handoff: handoff.map(Into::into),
            key: None,
        }
    }

    fn with_handoff(projects: Vec<ProjectConfig>) -> Config {
        Config {
            projects,
            handoffs: vec![HandoffConfig {
                name: "demo-service".into(),
            }],
            ..Config::default()
        }
    }

    const LINE_AUTO_FIX: &str = "구분을 바꿔 지운 칸: auto_fix";

    #[tokio::test]
    async fn a_screen_save_keeps_auto_fix_and_handoff() {
        // 회사 프로젝트는 폴더가 겹치지 않게 원격만 둔다.
        let api = ProjectConfig {
            path: None,
            remote: Some("https://example.com/demo-corp/demo-api.git".into()),
            ..keyed("demo-api", Scope::Company, None, Some("demo-service"))
        };
        let env = env_with(with_handoff(vec![
            keyed("demo-blog", Scope::Personal, Some("pr"), None),
            api,
        ]));
        let (status, _) = call(
            &env,
            Method::PUT,
            "/api/projects/demo-blog",
            Some(r#"{"name":"demo-site","kind":"service","deployed":"container"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            call(
                &env,
                Method::PUT,
                "/api/projects/demo-api",
                Some(r#"{"kind":"internal"}"#)
            )
            .await
            .0,
            StatusCode::OK
        );
        let saved = Config::load(&env.cfg_path).unwrap();
        assert_eq!(
            (
                saved.projects[0].name.as_str(),
                saved.projects[0].auto_fix.as_deref()
            ),
            ("demo-site", Some("pr"))
        );
        assert_eq!(saved.projects[1].handoff.as_deref(), Some("demo-service"));
    }

    #[tokio::test]
    async fn a_screen_scope_change_clears_the_key_and_answers_the_line() {
        let env = env_with(with_handoff(vec![keyed(
            "demo-blog",
            Scope::Personal,
            Some("pr"),
            None,
        )]));
        let (status, answer) = call(
            &env,
            Method::PUT,
            "/api/projects/demo-blog",
            Some(r#"{"scope":"company"}"#),
        )
        .await;
        assert_eq!(
            (
                status,
                answer["clearedLine"].as_str(),
                answer["scope"].as_str()
            ),
            (StatusCode::OK, Some(LINE_AUTO_FIX), Some("company"))
        );
        assert!(
            !config_text(&env).contains("auto_fix"),
            "{}",
            config_text(&env)
        );
        // 반대 방향
        let env = env_with(with_handoff(vec![keyed(
            "demo-api",
            Scope::Company,
            None,
            Some("demo-service"),
        )]));
        let (status, answer) = call(
            &env,
            Method::PUT,
            "/api/projects/demo-api",
            Some(r#"{"scope":"personal"}"#),
        )
        .await;
        assert_eq!(
            (status, answer["clearedLine"].as_str()),
            (StatusCode::OK, Some("구분을 바꿔 지운 칸: handoff"))
        );
        assert!(
            !config_text(&env).contains("handoff = "),
            "{}",
            config_text(&env)
        );
    }

    #[tokio::test]
    async fn a_save_that_clears_nothing_has_no_cleared_line_key() {
        let env = env_with(with_handoff(vec![keyed(
            "demo-blog",
            Scope::Personal,
            Some("pr"),
            None,
        )]));
        let (status, answer) = call(
            &env,
            Method::PUT,
            "/api/projects/demo-blog",
            Some(r#"{"kind":"service"}"#),
        )
        .await;
        assert_eq!(
            (status, answer),
            (
                StatusCode::OK,
                json!({ "name": "demo-blog", "scope": "personal", "path": "~/code/demo", "kind": "service", "noRemote": true })
            )
        );
    }

    #[tokio::test]
    async fn the_project_bodies_refuse_auto_fix_and_handoff_keys() {
        let env = env_with(with_handoff(vec![keyed(
            "demo-blog",
            Scope::Personal,
            None,
            None,
        )]));
        let before = config_text(&env);
        let refused = json!({ "error": "요청 형식이 맞지 않습니다" });
        for key in ["autoFix", "auto_fix", "handoff"] {
            let post = format!(
                r#"{{"scope":"company","name":"demo-two","path":"~/code/demo","{key}":"pr"}}"#
            );
            assert_eq!(
                call(&env, Method::POST, "/api/projects", Some(&post)).await,
                (StatusCode::BAD_REQUEST, refused.clone()),
                "POST {key}"
            );
            let put = format!(r#"{{"{key}":"pr"}}"#);
            assert_eq!(
                call(&env, Method::PUT, "/api/projects/demo-blog", Some(&put)).await,
                (StatusCode::BAD_REQUEST, refused.clone()),
                "PUT {key}"
            );
        }
        assert_eq!(config_text(&env), before);
    }

    #[tokio::test]
    async fn the_config_answer_has_no_auto_fix_or_handoff() {
        let api = ProjectConfig {
            path: None,
            remote: Some("https://example.com/demo-corp/demo-api.git".into()),
            ..keyed("demo-api", Scope::Company, None, Some("demo-service"))
        };
        let env = env_with(with_handoff(vec![
            keyed("demo-blog", Scope::Personal, Some("pr"), None),
            api,
        ]));
        let (status, body) = call(&env, Method::GET, "/api/config", None).await;
        assert_eq!(
            (status, body["projects"].as_array().unwrap().len()),
            (StatusCode::OK, 2)
        );
        for project in body["projects"].as_array().unwrap() {
            for key in ["autoFix", "auto_fix", "handoff"] {
                assert!(project.get(key).is_none(), "{key}: {project}");
            }
        }
    }

    // 폴더 없이 ssh 주소로 등록하고 auto_fix와 열쇠를 적은 개인 프로젝트 demo-blog와, 그 주인 demo를 든 개인 계정 목록입니다.
    fn with_key() -> Config {
        let blog = ProjectConfig {
            path: None,
            remote: Some("git@example.com:demo/demo-blog.git".into()),
            key: Some("~/.ssh/demo-blog-read".into()),
            ..keyed("demo-blog", Scope::Personal, Some("pr"), None)
        };
        Config {
            projects: vec![blog],
            identity: IdentityConfig {
                personal_github_logins: vec!["demo".into()],
            },
            ..Config::default()
        }
    }

    #[tokio::test]
    async fn a_screen_save_keeps_the_key() {
        let env = env_with(with_key());
        let (status, answer) = call(
            &env,
            Method::PUT,
            "/api/projects/demo-blog",
            Some(r#"{"name":"demo-site","kind":"service"}"#),
        )
        .await;
        assert_eq!(
            (status, answer.get("key"), answer.get("clearedLine")),
            (StatusCode::OK, None, None)
        );
        let saved = Config::load(&env.cfg_path).unwrap();
        assert_eq!(
            (
                saved.projects[0].name.as_str(),
                saved.projects[0].key.as_deref()
            ),
            ("demo-site", Some("~/.ssh/demo-blog-read"))
        );
        let (_, body) = call(&env, Method::GET, "/api/config", None).await;
        assert!(body["projects"][0].get("key").is_none(), "{body}"); // 화면은 key를 보이지 않는다
    }

    #[tokio::test]
    async fn a_screen_folder_or_scope_save_clears_the_key_and_answers_the_line() {
        let env = env_with(with_key());
        let (status, answer) = call(
            &env,
            Method::PUT,
            "/api/projects/demo-blog",
            Some(r#"{"path":"~/code/demo"}"#),
        )
        .await;
        assert_eq!(
            (status, answer["clearedLine"].as_str()),
            (StatusCode::OK, Some("폴더를 적어 지운 칸: key"))
        );
        assert!(
            !config_text(&env).contains("key ="),
            "{}",
            config_text(&env)
        );
        let env = env_with(with_key());
        let (status, answer) = call(
            &env,
            Method::PUT,
            "/api/projects/demo-blog",
            Some(r#"{"scope":"company"}"#),
        )
        .await;
        assert_eq!(
            (status, answer["clearedLine"].as_str()),
            (StatusCode::OK, Some("구분을 바꿔 지운 칸: auto_fix, key"))
        );
        assert!(
            !config_text(&env).contains("key ="),
            "{}",
            config_text(&env)
        );
        let env = env_with(with_key());
        let before = config_text(&env); // 본문에 key를 넣으면 거절한다
        let refused = (
            StatusCode::BAD_REQUEST,
            json!({ "error": "요청 형식이 맞지 않습니다" }),
        );
        let post = r#"{"scope":"personal","name":"demo-two","remote":"git@example.com:demo/demo-two.git","key":"~/.ssh/demo-two-read"}"#;
        assert_eq!(
            call(&env, Method::POST, "/api/projects", Some(post)).await,
            refused.clone()
        );
        assert_eq!(
            call(
                &env,
                Method::PUT,
                "/api/projects/demo-blog",
                Some(r#"{"key":null}"#)
            )
            .await,
            refused
        );
        assert_eq!(config_text(&env), before);
    }

    #[tokio::test]
    async fn the_screen_save_answers_the_copy_line_and_the_delete_answers_nothing() {
        use crate::copy::sync::tests::put_copy;
        let env = env_with(with_key());
        let copy = put_copy(&env.state.data_dir, &env.cfg_path, "demo-blog");
        let (status, answer) = call(
            &env,
            Method::PUT,
            "/api/projects/demo-blog",
            Some(r#"{"name":"demo-site"}"#),
        )
        .await;
        assert_eq!(
            (status, answer["clearedLine"].as_str()),
            (
                StatusCode::OK,
                Some("복사본을 지웠습니다. system-ops project sync demo-site 으로 다시 받습니다")
            )
        );
        assert!(!copy.exists());
        let copy = put_copy(&env.state.data_dir, &env.cfg_path, "demo-site");
        let (status, answer) = call(
            &env,
            Method::PUT,
            "/api/projects/demo-site",
            Some(r#"{"scope":"company"}"#),
        )
        .await;
        assert_eq!(
            (status, answer["clearedLine"].as_str()),
            (
                StatusCode::OK,
                Some("복사본을 지웠습니다\n구분을 바꿔 지운 칸: auto_fix, key")
            )
        ); // 복사본의 줄이 맨 앞
        assert!(!copy.exists());
        let env = env_with(with_key());
        let copy = put_copy(&env.state.data_dir, &env.cfg_path, "demo-blog");
        assert_eq!(
            call(&env, Method::DELETE, "/api/projects/demo-blog", None).await,
            (StatusCode::NO_CONTENT, Value::Null)
        ); // 지우기의 답에는 줄이 없다
        assert!(!copy.exists());
    }

    // 복사본을 지우지 못해 거절한 저장의 답에는 그 자리의 실제 경로가 아니라 데이터 폴더의 이름표가 실립니다.
    #[tokio::test]
    async fn a_save_refused_by_the_copy_place_hides_the_real_path() {
        use crate::copy::sync::tests::put_copy;
        let env = env_with(with_key());
        let copy = put_copy(&env.state.data_dir, &env.cfg_path, "demo-blog");
        std::fs::write(env.state.data_dir.join("copies-trash"), "x").unwrap(); // 옮겨 둘 자리가 폴더가 아니다
        let before = config_text(&env);
        let (status, answer) = call(
            &env,
            Method::PUT,
            "/api/projects/demo-blog",
            Some(r#"{"name":"demo-site"}"#),
        )
        .await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (
                StatusCode::BAD_REQUEST,
                Some("지울 것을 옮겨 둘 자리가 폴더가 아닙니다: <데이터 폴더>/copies-trash")
            )
        );
        assert_eq!(config_text(&env), before);
        assert!(copy.join("marker").exists());
    }
}
