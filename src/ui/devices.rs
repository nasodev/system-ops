// 장비 등록(추가·고침·삭제)을 다루는 JSON API입니다. (/api/devices 아래)
// 오류는 api.rs와 같이 {"error": "한국어 문구"}이고, 글에서는 실제 경로를 가립니다. (registration.rs의 refusal)
// 설정을 고치는 처리기는 모두 설정 자물쇠 안에서 합니다. 장비를 고치거나 지우거나 이 장비로 정하는 일은 manage가
// 점검 잠금을 직접 잡고, 점검이 돌고 있으면 CheckError::Busy로 끝나 409가 됩니다.
// 장비를 더하거나 고친 답(DeviceSaved)에는 그 저장이 알리기만으로 돌린 의견의 수(opinionsReverted)가 실립니다.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::AppState;
use super::api::{ApiError, load_config, parse, with_config_lock};
use super::registration::{present, refusal, scrub_set};
use crate::config::{Config, DeviceEntry};
use crate::devices::deployed_on;
use crate::manage::{self, AddDevice, EditDevice};
use crate::model::{DeviceKind, Scope};
use crate::opinion::company_servers_on_alias;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/devices", post(add_device)).route(
        "/api/devices/{name}",
        axum::routing::put(edit_device).merge(delete(delete_device)),
    )
}

// ---- 보이는 모양 ----

// 설정 화면에 보이는 등록한 장비입니다. projects는 그 장비에 떠 있다고 적은 프로젝트의 이름입니다.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DeviceView {
    pub name: String,
    pub kind: DeviceKind,
    pub scope: Scope,
    pub is_this: bool,
    pub projects: Vec<String>,
    // ssh 별칭입니다. 없어도 칸을 빼지 않고 null로 내보냅니다.
    pub ssh: Option<String>,
    // item_device가 그 장비인 항목 수입니다. 장비가 정해지지 않은 항목은 어느 장비에도 세지 않습니다.
    pub items: u32,
    // 이 장비에 적힌 ssh 별칭과 글자 그대로 같은 별칭이 적힌 회사 서버의 이름입니다(설정의 차례). 없으면 빈 목록입니다.
    // 비어 있지 않은 개인 서버에는 점검이 떠 있는 것을 묻지 않습니다.
    pub company_on_alias: Vec<String>,
}

impl DeviceView {
    fn new(cfg: &Config, device: &DeviceEntry) -> DeviceView {
        DeviceView {
            name: device.name.clone(),
            kind: device.kind,
            scope: device.scope,
            is_this: cfg.this_device.as_deref() == Some(device.name.as_str()),
            projects: deployed_on(&cfg.projects, &device.name)
                .into_iter()
                .map(str::to_string)
                .collect(),
            ssh: device.ssh.clone(),
            items: cfg
                .items
                .iter()
                .filter(|i| cfg.item_device(i) == Some(device.name.as_str()))
                .count() as u32,
            company_on_alias: company_servers_on_alias(cfg, device)
                .into_iter()
                .map(|d| d.name.clone())
                .collect(),
        }
    }
}

// 장비를 더하거나 고친 답입니다. 그 장비의 보이는 모양에 칸 하나를 더한 꼴입니다.
#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DeviceSaved {
    #[serde(flatten)]
    pub device: DeviceView,
    // 이 저장이 알리기만으로 돌린 의견의 수입니다.
    pub opinions_reverted: u32,
}

// 등록한 장비 전체를 설정 순서대로 보입니다.
pub(super) fn device_views(cfg: &Config) -> Vec<DeviceView> {
    cfg.devices
        .iter()
        .map(|d| DeviceView::new(cfg, d))
        .collect()
}

// 방금 저장한 설정에서 그 장비의 보이는 모양을 만듭니다. (표시와 떠 있는 프로젝트는 저장된 설정을 따릅니다)
fn view_of(state: &AppState, name: &str) -> Result<DeviceView, ApiError> {
    let cfg = load_config(state)?;
    device_views(&cfg)
        .into_iter()
        .find(|d| d.name == name)
        .ok_or_else(|| ApiError::internal("내부 오류"))
}

// ---- 장비 ----

// POST /api/devices 본문입니다. this가 true면 이 장비로 정합니다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AddDeviceBody {
    name: String,
    kind: DeviceKind,
    scope: Scope,
    #[serde(default)]
    this: bool,
    // ssh 별칭입니다. 빈 글은 적지 않은 것으로 봅니다.
    ssh: Option<String>,
}

async fn add_device(
    State(state): State<AppState>,
    body: Result<Json<AddDeviceBody>, JsonRejection>,
) -> Result<Json<DeviceSaved>, ApiError> {
    let body = parse(body)?;
    let view = with_config_lock(&state, move |state| {
        let cfg = load_config(state)?;
        let roots = scrub_set(state, &cfg, &[]);
        let req = AddDevice {
            name: body.name,
            kind: body.kind,
            scope: body.scope,
            this: body.this,
            ssh: body.ssh,
        };
        let (device, reverted) = manage::add_device(&state.config_path, &state.data_dir, req)
            .map_err(|e| refusal(state, e, &roots))?;
        Ok(DeviceSaved {
            device: view_of(state, &device.name)?,
            opinions_reverted: reverted as u32,
        })
    })
    .await?;
    Ok(Json(view))
}

// PUT /api/devices/{name} 본문입니다. 없는 칸은 그대로 두고, this가 true면 이 장비로 정합니다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct EditDeviceBody {
    name: Option<String>,
    kind: Option<DeviceKind>,
    scope: Option<Scope>,
    #[serde(default)]
    this: bool,
    // ssh 별칭입니다. 칸이 없으면 그대로 두고, null이면 지웁니다.
    #[serde(default, deserialize_with = "present")]
    ssh: Option<Option<String>>,
}

async fn edit_device(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Result<Json<EditDeviceBody>, JsonRejection>,
) -> Result<Json<DeviceSaved>, ApiError> {
    let body = parse(body)?;
    let view = with_config_lock(&state, move |state| {
        let cfg = load_config(state)?;
        let roots = scrub_set(state, &cfg, &[]);
        let req = EditDevice {
            name: body.name,
            kind: body.kind,
            scope: body.scope,
            this: body.this,
            ssh: body.ssh,
        };
        let (device, reverted) =
            manage::edit_device(&state.config_path, &state.data_dir, &name, req)
                .map_err(|e| refusal(state, e, &roots))?;
        Ok(DeviceSaved {
            device: view_of(state, &device.name)?,
            opinions_reverted: reverted as u32,
        })
    })
    .await?;
    Ok(Json(view))
}

async fn delete_device(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    with_config_lock(&state, move |state| {
        let cfg = load_config(state)?;
        let roots = scrub_set(state, &cfg, &[]);
        manage::remove_device(&state.config_path, &state.data_dir, &name)
            .map_err(|e| refusal(state, e, &roots))
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode};
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::super::{AppState, router};
    use crate::config::{Config, DeviceEntry, ItemConfig, ItemKind, ProjectConfig};
    use crate::devices::write_marker;
    use crate::model::{DeviceKind, Scope};

    const TOKEN: &str = "test-token-0123";
    const PORT: u16 = 4321;

    // 임시 설정·데이터·홈 폴더로 만든 시험 환경입니다.
    struct Env {
        _dir: tempfile::TempDir,
        home: std::path::PathBuf,
        data: std::path::PathBuf,
        cfg_path: std::path::PathBuf,
        state: AppState,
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
        Env {
            _dir: dir,
            home,
            data,
            cfg_path,
            state,
        }
    }

    fn device(name: &str, kind: DeviceKind, scope: Scope) -> DeviceEntry {
        DeviceEntry {
            name: name.to_string(),
            kind,
            scope,
            ssh: None,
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

    // 원격 없는 프로젝트(git 저장소 + 커밋) 하나를 만듭니다.
    fn make_project(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        crate::testutil::git_cmd(dir, &["init", "-q"]);
        crate::testutil::commit_file(dir, "README.md", "demo\n");
    }

    #[tokio::test]
    async fn config_lists_devices_with_the_mark_and_their_projects() {
        let cfg = Config {
            devices: vec![
                device("demo-mac", DeviceKind::Pc, Scope::Company),
                device("demo-home", DeviceKind::Server, Scope::Personal),
            ],
            projects: vec![ProjectConfig {
                name: "demo-blog".to_string(),
                scope: Scope::Personal,
                remote: None,
                subdir: None,
                base: None,
                path: Some("~/code/demo-blog".to_string()),
                kind: None,
                deployed: Some("demo-home".to_string()),
                auto_fix: None,
                handoff: None,
                key: None,
            }],
            ..Config::default()
        };
        let env = env_with(cfg);
        write_marker(&env.cfg_path, "demo-mac").unwrap();

        let (s, body) = get(&env, "/api/config").await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(
            body["devices"][0],
            json!({"name":"demo-mac","kind":"pc","scope":"company","isThis":true,"projects":[],"ssh":null,"items":0,"companyOnAlias":[]})
        );
        assert_eq!(body["devices"][1]["name"], "demo-home");
        assert_eq!(body["devices"][1]["kind"], "server");
        assert_eq!(body["devices"][1]["scope"], "personal");
        assert_eq!(body["devices"][1]["isThis"], false);
        assert_eq!(body["devices"][1]["projects"], json!(["demo-blog"]));
        assert_eq!(body["devices"].as_array().unwrap().len(), 2);
        assert_eq!(body["thisDevice"], "demo-mac");
        assert_eq!(body["projects"][0]["deployed"], "demo-home");

        // 장비가 없는 설정
        let env = env_with(Config::default());
        let (s, body) = get(&env, "/api/config").await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["devices"], json!([]));
        assert_eq!(body["thisDevice"], Value::Null);
    }

    #[tokio::test]
    async fn devices_are_added_edited_and_deleted() {
        let env = env_with(Config::default());

        let (s, body) = post(
            &env,
            "/api/devices",
            r#"{"name":"demo 맥","kind":"pc","scope":"company","this":true}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(
            body,
            json!({"name":"demo 맥","kind":"pc","scope":"company","isThis":true,"projects":[],"ssh":null,"items":0,"companyOnAlias":[],"opinionsReverted":0})
        );

        // 공백과 한글이 든 이름이 주소에 실립니다.
        let (s, body) = put(
            &env,
            "/api/devices/demo%20%EB%A7%A5",
            r#"{"name":"demo-mac"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["name"], "demo-mac");
        assert_eq!(body["isThis"], true);

        let (s, body) = post(
            &env,
            "/api/devices",
            r#"{"name":"demo-home","kind":"server","scope":"personal"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["isThis"], false);
        assert_eq!(body["kind"], "server");

        let (s, body) = put(&env, "/api/devices/demo-home", r#"{"this":true}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["isThis"], true);
        let (_, config) = get(&env, "/api/config").await;
        assert_eq!(config["thisDevice"], "demo-home");
        assert_eq!(config["devices"][0]["isThis"], false);

        let (s, body) = delete(&env, "/api/devices/demo-mac").await;
        assert_eq!((s, body), (StatusCode::NO_CONTENT, Value::Null));
        let (s, body) = delete(&env, "/api/devices/demo-mac").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(
            body,
            json!({ "error": "장비를 찾을 수 없습니다: demo-mac" })
        );
        let (_, config) = get(&env, "/api/config").await;
        assert_eq!(config["devices"].as_array().unwrap().len(), 1);

        // 없는 장비를 고치려 해도 404입니다.
        let (s, body) = put(&env, "/api/devices/demo-mac", r#"{"scope":"personal"}"#).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{body}");
    }

    #[tokio::test]
    async fn refusals_come_back_as_400_with_the_reason() {
        let cfg = Config {
            devices: vec![device("demo-mac", DeviceKind::Pc, Scope::Company)],
            ..Config::default()
        };
        let env = env_with(cfg);
        write_marker(&env.cfg_path, "demo-mac").unwrap();
        let before = config_text(&env);

        let (s, body) = post(
            &env,
            "/api/devices",
            r#"{"name":"demo-mac","kind":"pc","scope":"company"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(body, json!({ "error": "같은 이름의 장비가 이미 있습니다" }));

        let (s, body) = post(
            &env,
            "/api/devices",
            r#"{"name":"container","kind":"server","scope":"company"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"].as_str().unwrap().contains("container"),
            "{body}"
        );

        let (s, body) = delete(&env, "/api/devices/demo-mac").await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(
            body,
            json!({ "error": "이 장비로 정한 장비는 지울 수 없습니다" })
        );

        // 모르는 칸이 든 본문은 형식 오류입니다.
        for (method, path, text) in [
            (
                Method::POST,
                "/api/devices",
                r#"{"name":"demo-x","kind":"pc","scope":"company","group":"a"}"#,
            ),
            (Method::PUT, "/api/devices/demo-mac", r#"{"owner":"a"}"#),
        ] {
            let (s, body) = call(&env, method, path, Some(text)).await;
            assert_eq!(s, StatusCode::BAD_REQUEST, "{text}");
            assert_eq!(body, json!({ "error": "요청 형식이 맞지 않습니다" }));
        }
        assert_eq!(config_text(&env), before); // 아무것도 바뀌지 않았다
    }

    #[tokio::test]
    async fn editing_a_device_while_a_check_runs_is_409() {
        let cfg = Config {
            devices: vec![device("demo-mac", DeviceKind::Pc, Scope::Company)],
            ..Config::default()
        };
        let env = env_with(cfg);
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
            &env,
            Method::PUT,
            "/api/devices/demo-mac",
            Some(r#"{"scope":"personal"}"#),
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert_eq!(body, json!({ "error": "이미 점검 중입니다" }));
        assert_eq!(config_text(&env), before); // 아무것도 바뀌지 않았다
        drop(lock);
    }

    // 장비마다 ssh 별칭(없으면 칸을 빼지 않고 null)과 그 장비의 항목 수가 붙습니다.
    // 장비를 적지 않은 항목은 이 장비가 있으면 이 장비의 것으로 세고, 없으면 어느 장비에도 세지 않습니다.
    #[tokio::test]
    async fn device_views_carry_the_alias_as_null_and_the_item_count() {
        let program = |device: Option<&str>, name: &str| ItemConfig {
            device: device.map(str::to_string),
            ..ItemConfig::new(ItemKind::Program, name)
        };
        let cfg = Config {
            devices: vec![
                device("demo-mac", DeviceKind::Pc, Scope::Company),
                DeviceEntry {
                    ssh: Some("demo-mini".to_string()),
                    ..device("demo-mini", DeviceKind::Pc, Scope::Company)
                },
            ],
            items: vec![
                program(Some("demo-mac"), "node"),
                program(None, "git"),
                program(Some("demo-mini"), "node"),
            ],
            ..Config::default()
        };
        let env = env_with(cfg.clone());
        write_marker(&env.cfg_path, "demo-mac").unwrap();
        let (s, body) = get(&env, "/api/config").await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(
            body["devices"],
            json!([
                {"name":"demo-mac","kind":"pc","scope":"company","isThis":true,"projects":[],"ssh":null,"items":2,"companyOnAlias":[]},
                {"name":"demo-mini","kind":"pc","scope":"company","isThis":false,"projects":[],"ssh":"demo-mini","items":1,"companyOnAlias":[]}
            ])
        );

        let env = env_with(cfg);
        let (s, body) = get(&env, "/api/config").await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(
            (&body["devices"][0]["items"], &body["devices"][1]["items"]),
            (&json!(1), &json!(1))
        );
    }

    // 장비마다 적힌 ssh 별칭과 글자 그대로 같은 별칭이 적힌 회사 서버의 이름(설정의 차례)이 붙습니다. 없으면 빈 목록입니다.
    #[tokio::test]
    async fn device_views_name_the_company_servers_on_the_same_alias() {
        let on = |name: &str, kind: DeviceKind, scope: Scope, ssh: &str| DeviceEntry {
            ssh: Some(ssh.to_string()),
            ..device(name, kind, scope)
        };
        let mut cfg = Config {
            devices: vec![
                device("demo-mac", DeviceKind::Pc, Scope::Company),
                on(
                    "demo-home",
                    DeviceKind::Server,
                    Scope::Personal,
                    "demo-work",
                ),
                on("demo-mini", DeviceKind::Pc, Scope::Personal, "demo-mini"),
                on("demo-work", DeviceKind::Server, Scope::Company, "demo-work"),
                on(
                    "demo-upper",
                    DeviceKind::Server,
                    Scope::Personal,
                    "Demo-Work",
                ),
            ],
            ..Config::default()
        };
        let env = env_with(cfg.clone());
        write_marker(&env.cfg_path, "demo-mac").unwrap();
        let (s, body) = get(&env, "/api/config").await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let lists = |body: &Value| -> Vec<Value> {
            body["devices"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d["companyOnAlias"].clone())
                .collect()
        };
        assert_eq!(
            lists(&body),
            [
                json!([]),
                json!(["demo-work"]),
                json!([]),
                json!([]),
                json!([])
            ]
        );

        // 같은 별칭의 회사 서버가 둘이면 둘 다 설정의 차례로 붙습니다. 회사 서버에는 다른 회사 서버가 붙습니다.
        cfg.devices.insert(
            1,
            on(
                "demo-legacy",
                DeviceKind::Server,
                Scope::Company,
                "demo-work",
            ),
        );
        let env = env_with(cfg);
        write_marker(&env.cfg_path, "demo-mac").unwrap();
        let (s, body) = get(&env, "/api/config").await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(
            lists(&body),
            [
                json!([]),
                json!(["demo-work"]),
                json!(["demo-legacy", "demo-work"]),
                json!([]),
                json!(["demo-legacy"]),
                json!([])
            ]
        );
    }

    // 장비를 고친 답에도 그 칸이 실립니다. 개인 서버의 별칭을 회사 서버의 것으로 바꾸면 그 이름이, 되돌리면 빈 목록이 옵니다.
    // 같은 별칭의 개인 PC는 회사 서버가 아니라 붙지 않습니다.
    #[tokio::test]
    async fn a_saved_device_names_the_company_servers_on_its_new_alias() {
        let env = env_with(Config {
            devices: vec![
                device("demo-mac", DeviceKind::Pc, Scope::Company),
                DeviceEntry {
                    ssh: Some("demo-work".to_string()),
                    ..device("demo-work", DeviceKind::Server, Scope::Company)
                },
                DeviceEntry {
                    ssh: Some("demo-work".to_string()),
                    ..device("demo-mini", DeviceKind::Pc, Scope::Personal)
                },
                DeviceEntry {
                    ssh: Some("demo-home".to_string()),
                    ..device("demo-home", DeviceKind::Server, Scope::Personal)
                },
            ],
            ..Config::default()
        });
        write_marker(&env.cfg_path, "demo-mac").unwrap();

        let (s, body) = put(&env, "/api/devices/demo-home", r#"{"ssh":"demo-work"}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(
            (
                &body["ssh"],
                &body["companyOnAlias"],
                &body["opinionsReverted"]
            ),
            (&json!("demo-work"), &json!(["demo-work"]), &json!(0))
        );
        let (s, body) = put(&env, "/api/devices/demo-home", r#"{"ssh":"demo-home"}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(
            (&body["ssh"], &body["companyOnAlias"]),
            (&json!("demo-home"), &json!([]))
        );
    }

    // 고치는 본문에 ssh 칸이 없으면 별칭을 그대로 두고, null이면 지우고, 글이면 바꿉니다.
    // 이 장비에 적는 별칭과 규칙에 맞지 않는 별칭은 400으로 거절하고 설정을 그대로 둡니다.
    #[tokio::test]
    async fn a_null_ssh_clears_the_alias_and_a_missing_one_keeps_it() {
        let env = env_with(Config {
            devices: vec![device("demo-mac", DeviceKind::Pc, Scope::Company)],
            ..Config::default()
        });
        write_marker(&env.cfg_path, "demo-mac").unwrap();

        let (s, body) = post(
            &env,
            "/api/devices",
            r#"{"name":"demo-mini","kind":"pc","scope":"company","ssh":"demo-mini"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(
            (&body["ssh"], &body["items"]),
            (&json!("demo-mini"), &json!(0))
        );

        let (s, body) = put(&env, "/api/devices/demo-mini", r#"{"kind":"server"}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["ssh"], "demo-mini");
        let (s, body) = put(&env, "/api/devices/demo-mini", r#"{"ssh":null}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["ssh"], Value::Null);
        assert!(
            !config_text(&env).contains("ssh ="),
            "{}",
            config_text(&env)
        );
        let (s, body) = put(&env, "/api/devices/demo-mini", r#"{"ssh":"demo-alias"}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["ssh"], "demo-alias");

        let before = config_text(&env);
        assert_eq!(
            put(&env, "/api/devices/demo-mac", r#"{"ssh":"demo-mac"}"#).await,
            (
                StatusCode::BAD_REQUEST,
                json!({ "error": "이 장비에는 ssh 별칭을 적지 않습니다" })
            )
        );
        assert_eq!(
            post(
                &env,
                "/api/devices",
                r#"{"name":"demo-server","kind":"server","scope":"personal","ssh":"demo server"}"#,
            )
            .await,
            (
                StatusCode::BAD_REQUEST,
                json!({ "error": "장비 demo-server의 ssh 별칭이 올바르지 않습니다: 영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다." })
            )
        );
        assert_eq!(config_text(&env), before);
    }

    #[tokio::test]
    async fn a_projects_deployed_is_saved_cleared_with_null_and_refused_on_a_mismatch() {
        let cfg = Config {
            devices: vec![device("demo-home", DeviceKind::Server, Scope::Personal)],
            ..Config::default()
        };
        let env = env_with(cfg);
        make_project(&env.home.join("code/demo-api"));

        // 구분이 다른 서버는 거절합니다.
        let (s, body) = post(
            &env,
            "/api/projects",
            r#"{"path":"~/code/demo-api","scope":"company","deployed":"demo-home"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .contains("구분이 다른 서버입니다"),
            "{body}"
        );
        assert!(!config_text(&env).contains("demo-api"));

        let (s, body) = post(
            &env,
            "/api/projects",
            r#"{"path":"~/code/demo-api","scope":"company","deployed":"container"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["deployed"], "container");

        // deployed 칸이 없으면 그대로입니다.
        let (s, body) = put(&env, "/api/projects/demo-api", r#"{"kind":"service"}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["kind"], "service");
        assert_eq!(body["deployed"], "container");
        let (_, config) = get(&env, "/api/config").await;
        assert_eq!(config["projects"][0]["deployed"], "container");

        // null이면 지웁니다.
        let (s, body) = put(&env, "/api/projects/demo-api", r#"{"deployed":null}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert!(body.get("deployed").is_none(), "{body}");
        assert_eq!(body["kind"], "service");
        let (_, config) = get(&env, "/api/config").await;
        assert!(config["projects"][0].get("deployed").is_none());
    }

    // 원격(bare 저장소)에 main을 보내 두고, 그것을 dir로 복제합니다. (복제하면 원격 추적 가지 origin/main이 생깁니다)
    fn clone_with_remote_main(dir: &Path) {
        let remote = dir.parent().unwrap().join("demo-base-remote.git");
        let seed = dir.parent().unwrap().join("demo-base-seed");
        std::fs::create_dir_all(&seed).unwrap();
        crate::testutil::git_cmd(
            dir.parent().unwrap(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                remote.to_str().unwrap(),
            ],
        );
        crate::testutil::git_cmd(&seed, &["init", "-q", "-b", "main"]);
        crate::testutil::commit_file(&seed, "README.md", "demo\n");
        crate::testutil::git_cmd(&seed, &["push", "-q", remote.to_str().unwrap(), "main"]);
        crate::testutil::git_cmd(
            dir.parent().unwrap(),
            &[
                "clone",
                "-q",
                remote.to_str().unwrap(),
                dir.to_str().unwrap(),
            ],
        );
    }

    #[tokio::test]
    async fn a_projects_base_is_saved_cleared_with_null_and_refused_when_unreadable() {
        let env = env_with(Config::default());
        std::fs::create_dir_all(env.home.join("code")).unwrap();
        clone_with_remote_main(&env.home.join("code/demo-base"));

        // 받아 둔 가지를 적어 등록하면 저장하고 돌려줍니다.
        let (s, body) = post(
            &env,
            "/api/projects",
            r#"{"path":"~/code/demo-base","scope":"company","base":"main"}"#,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["base"], "main");
        let (_, config) = get(&env, "/api/config").await;
        assert_eq!(config["projects"][0]["base"], "main");
        assert!(config_text(&env).contains("base = \"main\""));

        // 받아 둔 적 없는 가지는 까닭을 달아 거절하고, 설정은 그대로입니다.
        let before = config_text(&env);
        let (s, body) = put(&env, "/api/projects/demo-base", r#"{"base":"nope"}"#).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .contains("받아 둔 가지가 없습니다: nope"),
            "{body}"
        );
        assert_eq!(config_text(&env), before);

        // base 칸이 없으면 그대로입니다.
        let (s, body) = put(&env, "/api/projects/demo-base", r#"{"kind":"service"}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["kind"], "service");
        assert_eq!(body["base"], "main");
        let (_, config) = get(&env, "/api/config").await;
        assert_eq!(config["projects"][0]["base"], "main");

        // null이면 지웁니다.
        let (s, body) = put(&env, "/api/projects/demo-base", r#"{"base":null}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert!(body.get("base").is_none(), "{body}");
        assert_eq!(body["kind"], "service");
        let (_, config) = get(&env, "/api/config").await;
        assert!(config["projects"][0].get("base").is_none());
        assert!(!config_text(&env).contains("base ="));

        // 값을 다시 적으면 저장합니다.
        let (s, body) = put(&env, "/api/projects/demo-base", r#"{"base":"main"}"#).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["base"], "main");
    }

    #[tokio::test]
    async fn the_screen_gets_the_total_reverted_when_it_sets_this_device() {
        let on = |name: &str| {
            let mut item = ItemConfig::new(ItemKind::Program, "demo-cli");
            (item.device, item.update) = (Some(name.into()), Some("allow".into()));
            item
        };
        let devices = vec![
            device("demo-mac", DeviceKind::Pc, Scope::Personal),
            device("demo-mini", DeviceKind::Pc, Scope::Personal),
        ];
        let env = env_with(Config {
            devices,
            items: vec![on("demo-mac"), on("demo-mini")],
            ..Config::default()
        });
        let (status, body) = put(&env, "/api/devices/demo-mac", r#"{"this":true}"#).await;
        assert_eq!(
            (status, &body["isThis"], &body["opinionsReverted"]),
            (StatusCode::OK, &json!(true), &json!(2)),
            "{body}"
        );
        assert!(
            !config_text(&env).contains("update")
                && crate::devices::mark_state(&env.cfg_path, Some("demo-mac"))
                    == crate::devices::MarkState::Bound
        );
        // 이미 묶인 같은 이름은 아무것도 되돌리지 않는다.
        let (_, body) = put(&env, "/api/devices/demo-mac", r#"{"this":true}"#).await;
        assert_eq!(body["opinionsReverted"], json!(0));
    }

    #[tokio::test]
    async fn a_device_edit_on_the_screen_api_answers_with_the_reverted_count() {
        let mut cli = ItemConfig::new(ItemKind::Program, "demo-cli");
        (cli.device, cli.update) = (Some("demo-mini".into()), Some("allow".into()));
        let devices = vec![
            device("demo-mac", DeviceKind::Pc, Scope::Company),
            device("demo-mini", DeviceKind::Pc, Scope::Personal),
        ];
        let env = env_with(Config {
            devices,
            items: vec![cli],
            ..Config::default()
        });
        let (status, body) = put(&env, "/api/devices/demo-mini", r#"{"scope":"company"}"#).await;
        assert_eq!(status, StatusCode::OK);
        let seen = (
            &body["name"],
            &body["kind"],
            &body["scope"],
            &body["opinionsReverted"],
        );
        assert_eq!(
            seen,
            (
                &json!("demo-mini"),
                &json!("pc"),
                &json!("company"),
                &json!(1)
            )
        );
        assert!(!config_text(&env).contains("update"));
        let (_, body) = put(&env, "/api/devices/demo-mini", "{}").await;
        assert_eq!(body["opinionsReverted"], json!(0));
        let (_, body) = post(
            &env,
            "/api/devices",
            r#"{"name":"demo-new","kind":"pc","scope":"personal"}"#,
        )
        .await;
        assert_eq!(
            (&body["name"], &body["opinionsReverted"]),
            (&json!("demo-new"), &json!(0))
        );
    }

    #[tokio::test]
    async fn adding_the_device_the_mark_points_to_answers_with_the_reverted_count() {
        let mut cli = ItemConfig::new(ItemKind::Program, "demo-cli");
        cli.update = Some("allow".into());
        let env = env_with(Config {
            items: vec![cli],
            ..Config::default()
        });
        crate::devices::write_marker(&env.cfg_path, "demo-new").unwrap();
        let (status, body) = post(
            &env,
            "/api/devices",
            r#"{"name":"demo-new","kind":"pc","scope":"personal"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let seen = (&body["name"], &body["isThis"], &body["opinionsReverted"]);
        assert_eq!(seen, (&json!("demo-new"), &json!(true), &json!(1)));
        assert!(!config_text(&env).contains("update"));
    }

    // 장비를 저장하는 길 셋 모두 설정 저장의 잠금을 쥐지 못하면 409와 그 글이고 아무것도 바뀌지 않는다.
    // 요청은 저장 함수까지 닿아야 한다(처리기가 먼저 거절하는 본문이 아니다).
    #[tokio::test]
    async fn a_save_that_cannot_take_the_save_lock_is_409_with_the_save_text() {
        let env = env_with(Config {
            devices: vec![device("demo-mac", DeviceKind::Pc, Scope::Company)],
            ..Config::default()
        });
        let before = config_text(&env);
        let _held = crate::save_lock::testing::hold(&env.cfg_path);
        crate::save_lock::testing::set_wait(&env.cfg_path, std::time::Duration::from_millis(30));
        let busy = json!({ "error": "저장하지 않았습니다. 다른 명령이나 화면 서버가 설정을 저장하고 있습니다. 잠시 뒤에 다시 하세요" });
        let requests = [
            (
                Method::POST,
                "/api/devices",
                Some(r#"{"name":"demo-mini","kind":"pc","scope":"personal"}"#),
            ),
            (
                Method::PUT,
                "/api/devices/demo-mac",
                Some(r#"{"scope":"personal"}"#),
            ),
            (Method::DELETE, "/api/devices/demo-mac", None),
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
}
