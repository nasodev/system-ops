// `system-ops ui`: 이 맥에서만 열리는 화면 서버입니다. (axum 웹 서버 + 바이너리에 담긴 React 화면)
// 보안 규칙: 127.0.0.1에만 묶고, Host·Origin·토큰을 검사합니다. 토큰은 처음 여는 주소 한 번 말고는 어디에도 쓰지 않습니다.

mod api;
mod assets;
mod devices;
mod items;
mod picker;
mod registration;
mod security;
#[cfg(test)]
mod testing;
mod update;

use std::ffi::OsString;
use std::future::Future;
use std::io::Write;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::{from_fn, from_fn_with_state};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use tokio::net::TcpListener;

use crate::exec;
use crate::paths;
use crate::reach::Edge;

// 올리기가 장비에 닿을 때 쓰는 Edge를 요청마다 얻는 법입니다. 이 값이 있으면 화면 서버의 올리기가 켜진 것입니다.
pub type EdgeSource = Arc<dyn Fn() -> Edge + Send + Sync>;

// 올리기의 답을 기다리는 동안 공백 한 글자를 흘리는 간격입니다. 요청·설정·환경 변수로 바꾸지 못합니다.
pub const UPDATE_GAP: Duration = Duration::from_secs(10);

// 요청 처리기들이 함께 쓰는 값입니다. (Clone: 요청마다 복사본이 만들어지며, 무거운 값은 Arc로 나눠 씁니다)
#[derive(Clone)]
pub struct AppState {
    pub token: String,
    pub port: u16,
    pub config_path: PathBuf,
    pub data_dir: PathBuf,
    pub home: PathBuf,
    // 점검은 한 번에 하나만 돌도록 하는 자물쇠입니다. (Arc: 여러 곳이 같은 값을 가리킴, Mutex: 한 번에 한 곳만 잡음)
    pub checking: Arc<tokio::sync::Mutex<()>>,
    // 설정 파일을 읽고-고치고-저장하는 동안 잡는 자물쇠입니다. 요청 두 개가 동시에 고쳐도 한쪽이 다른 쪽을 덮어쓰지 않게 합니다.
    // (std의 Mutex: 기다리는 동안 스레드가 멈추는 보통 자물쇠라서, spawn_blocking 안에서만 씁니다)
    pub config_lock: Arc<std::sync::Mutex<()>>,
    // false면 점검이 장비(프로그램 버전, git·gh 설정)를 읽지 않습니다. 시험이 개발자 장비를 읽지 않게 할 때만 끕니다.
    #[doc(hidden)]
    pub device: bool,
    // 장비 항목 조사가 읽는 환경 변수 CODEX_HOME과 PATH의 값입니다. 서버를 열 때 한 번 읽어 둡니다.
    // 시험이 개발자의 Codex 폴더와 PATH를 읽지 않게, 시험은 만든 직후 이 값을 덮어씁니다.
    // (CLAUDE_CONFIG_DIR은 설정의 `[claude] config_dir`이 이기므로 처리기가 그때그때 읽습니다)
    #[doc(hidden)]
    pub codex_home: Option<OsString>,
    #[doc(hidden)]
    pub path_env: Option<OsString>,
    // 폴더 고르는 창은 한 번에 하나만 엽니다. 열려 있는 동안 잡는 자물쇠입니다. (checking과 같은 꼴)
    pub picking: Arc<tokio::sync::Mutex<()>>,
    // 폴더 고르는 창을 여는 실행 파일입니다. None이면 이 장비에서는 창을 열 수 없고, 화면도 "폴더 고르기" 단추를 보이지 않습니다.
    // 시험이 진짜 창을 열지 않게, 시험에서는 항상 None으로 만들어집니다. 창을 다루는 시험은 가짜 실행 파일로 덮어씁니다.
    #[doc(hidden)]
    pub picker: Option<PathBuf>,
    // 올리기는 한 번에 하나만 돌도록 하는 자물쇠입니다. (checking, picking과 같은 꼴)
    // 올리기는 config_lock, 점검 잠금, 설정 저장의 잠금을 쥐지 않습니다. 점검 잠금은 쥐어져 있는지만 봅니다.
    pub updating: Arc<tokio::sync::Mutex<()>>,
    // 올리기가 장비에 닿을 때 쓰는 Edge를 얻는 법입니다. None이면 이 화면 서버의 올리기는 꺼져 있습니다(501).
    // 단위 시험에서는 처음부터 None이고, 켜는 것은 시험 도우미 하나(testing::armed)뿐입니다.
    #[doc(hidden)]
    pub update_edge: Option<EdgeSource>,
    // 올리기의 답을 기다리는 동안 공백을 흘리는 간격입니다. 보통은 UPDATE_GAP이고 시험만 짧게 줍니다.
    #[doc(hidden)]
    pub update_gap: Duration,
    // 화면 서버를 켤 때 한 번 읽은 "오프라인인가"입니다. 참이면 올리기를 409로 거절합니다.
    #[doc(hidden)]
    pub offline: bool,
}

impl AppState {
    // 새 토큰을 만들어 상태를 만듭니다. 포트는 실제로 묶은 뒤에 serve가 채웁니다.
    pub fn new(config_path: PathBuf, data_dir: PathBuf, home: PathBuf) -> anyhow::Result<Self> {
        let update_edge = real_update_edge(&home);
        Ok(AppState {
            token: new_token()?,
            port: 0,
            config_path,
            data_dir,
            home,
            checking: Arc::new(tokio::sync::Mutex::new(())),
            config_lock: Arc::new(std::sync::Mutex::new(())),
            device: true,
            codex_home: real_env("CODEX_HOME"),
            path_env: real_env("PATH"),
            picking: Arc::new(tokio::sync::Mutex::new(())),
            picker: real_picker(),
            updating: Arc::new(tokio::sync::Mutex::new(())),
            update_edge,
            update_gap: UPDATE_GAP,
            offline: !cfg!(test)
                && crate::update::offline_from(false, |name| std::env::var_os(name)),
        })
    }
}

// 화면 서버의 올리기가 장비에 닿을 때 쓰는 Edge를 얻는 법입니다. 요청마다 환경 변수를 읽어 점검의 길과 같은 곳에서 짓습니다.
// 단위 시험에서는 화면 서버의 올리기가 꺼진 채로 시작합니다. 켜는 것은 testing::armed 하나입니다.
fn real_update_edge(home: &Path) -> Option<EdgeSource> {
    if cfg!(test) {
        return None;
    }
    let home = home.to_path_buf();
    Some(Arc::new(move || {
        crate::check::edge_from_env(&home, std::env::var_os)
    }))
}

// 폴더 고르는 창을 여는 실행 파일입니다. macOS에만 있습니다. (PATH에서 찾지 않고 시스템의 것을 절대 경로로 씁니다)
// 이 크레이트의 시험에서는 항상 없는 것으로 둡니다. 시험이 개발자 화면에 창을 띄우지 않게 하려는 것입니다.
fn real_picker() -> Option<PathBuf> {
    if cfg!(test) || !cfg!(target_os = "macos") {
        None
    } else {
        Some(PathBuf::from("/usr/bin/osascript"))
    }
}

// 환경 변수 값입니다. 이 크레이트의 시험에서는 개발자의 값을 읽지 않도록 항상 없는 것으로 둡니다.
// (시험이 홈 폴더 밖의 Codex 폴더나 PATH를 읽지 않게 하려는 것입니다. 값이 필요한 시험은 만든 뒤에 직접 채웁니다)
fn real_env(name: &str) -> Option<OsString> {
    if cfg!(test) {
        None
    } else {
        std::env::var_os(name)
    }
}

// 운영체제의 난수로 32바이트를 얻어 16진수 64글자로 바꿉니다.
fn new_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("난수를 얻지 못했습니다: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

// 라우터를 만듭니다. layer는 나중에 붙인 것이 바깥쪽이라, 요청은 아래 순서로 거칩니다.
// 공통 머리글 → Host → Origin → 토큰 → 처리기
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .merge(api::routes())
        .fallback(fallback)
        // 처리기가 State(AppState)를 꺼내 쓸 수 있도록 상태를 붙입니다.
        .with_state(state.clone())
        .layer(from_fn_with_state(state.clone(), security::token_guard))
        .layer(from_fn_with_state(state.clone(), security::origin_guard))
        .layer(from_fn_with_state(state, security::host_guard))
        .layer(from_fn(security::response_headers))
}

// 토큰이 맞는지 화면이 확인하는 용도입니다.
async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "ok": true }))
}

// 어느 경로에도 안 맞는 요청: /api 아래는 404 JSON, 나머지는 화면 파일(또는 index.html)입니다.
async fn fallback(req: Request) -> Response {
    if assets::is_api_path(req.uri().path()) {
        return security::json_error(StatusCode::NOT_FOUND, "없는 API입니다");
    }
    assets::serve_static(req.method(), req.uri())
}

// 127.0.0.1에만 묶습니다. port 0이면 빈 포트를 운영체제가 골라 줍니다.
pub async fn bind(port: u16) -> anyhow::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .with_context(|| format!("127.0.0.1:{port}에 서버를 열 수 없습니다"))
}

// 서버를 열고 Ctrl-C로 끝날 때까지 돕니다.
// Ctrl-C 한 번: 하던 일(진행 중인 점검, 도는 올리기, 열려 있는 폴더 고르는 창)이 끝나면 닫습니다. 두 번: 바로 끝냅니다. (shutdown_signal)
pub async fn serve(mut state: AppState, port: u16, open_browser: bool) -> anyhow::Result<()> {
    let listener = bind(port).await?;
    // 포트 0을 골랐을 수 있으니 실제 포트를 상태에 넣습니다. Host·Origin 검사가 이 값을 씁니다.
    state.port = listener.local_addr()?.port();

    // 처음 여는 주소는 stdout에 딱 한 번만 씁니다. 해시(#)는 서버로 전송되지 않습니다.
    let url = format!("http://127.0.0.1:{}/#token={}", state.port, state.token);
    println!("화면 주소: {url}");
    std::io::stdout()
        .flush()
        .context("출력을 비울 수 없습니다")?;

    if open_browser {
        // 실패해도 서버는 계속 돕니다. 경고에는 토큰(주소)을 넣지 않습니다.
        let opened = exec::run("open", &[&url], None).is_ok_and(|out| out.ok);
        if !opened {
            eprintln!("경고: 브라우저를 열지 못했습니다. 위 주소를 직접 여세요");
        }
    }

    // 첫 Ctrl-C 때 올리기가 돌고 있는지 보려고, 상태를 라우터에 넘기기 전에 올리기 자물쇠를 가리켜 둡니다.
    let updating = Arc::clone(&state.updating);
    serve_with_listener(listener, state, shutdown_signal(updating)).await
}

// 이미 묶은 listener로 서버를 돌립니다. shutdown이 끝나면 진행 중인 요청을 마치고 멈춥니다.
// 그 뒤에도 요청보다 오래 남은 일(점검, 올리기, 폴더 고르는 창)이 있으면 끝날 때까지 기다렸다가 돌아옵니다.
// (impl Future: "기다릴 수 있는 것"이면 무엇이든 받는다는 뜻입니다)
pub async fn serve_with_listener(
    listener: TcpListener,
    state: AppState,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> anyhow::Result<()> {
    // 아래에서 점검이 끝나기를 기다리려고 자물쇠를 하나 더 가리켜 둡니다. (Arc::clone: 같은 자물쇠를 함께 가리킴)
    // state는 바로 아래에서 라우터 안으로 옮겨 가므로, 그 전에 가리켜 둡니다.
    let checking = Arc::clone(&state.checking);
    // 폴더 고르는 창을 기다리는 스레드도 브라우저가 연결을 끊은 뒤까지 남을 수 있어, 그 자물쇠도 가리켜 둡니다.
    let picking = Arc::clone(&state.picking);
    // 올리는 스레드도 브라우저가 연결을 끊은 뒤까지 남으므로(탭을 닫아도 올리기는 끝까지 돕니다), 그 자물쇠도 가리켜 둡니다.
    let updating = Arc::clone(&state.updating);
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await
        .context("서버가 멈췄습니다")?;
    // 브라우저가 연결을 끊었으면 요청은 끝났어도 점검 스레드는 아직 돌 수 있습니다. 그 점검이 끝날 때까지 기다립니다.
    // 끝났는지만 보면 되므로 자물쇠는 잡자마자 놓습니다. (drop)
    // 여기서 기다리지 않으면 run이 런타임을 닫으면서 기다리는데, 그때는 두 번째 Ctrl-C를 듣는 작업이 이미 없습니다.
    // 여기서는 그 작업(shutdown_signal이 띄운 것)이 살아 있어, 기다리는 동안에도 Ctrl-C를 한 번 더 누르면 바로 끝납니다.
    drop(checking.lock().await);
    // 폴더 고르는 창이 아직 열려 있으면 닫힐 때까지(길어야 3분) 같은 까닭으로 여기서 기다립니다.
    drop(picking.lock().await);
    // 요청이 끊겨도 도는 올리기가 끝난 뒤에 닫습니다. 기다림에 제한 시간은 없고(올리기의 제한이 끝을 정합니다),
    // 두 번째 Ctrl-C가 끝냅니다.
    drop(updating.lock().await);
    Ok(())
}

// 첫 Ctrl-C에 stderr로 쓰는 안내입니다.
const FIRST_INTERRUPT_NOTE: &str =
    "하던 일(점검, 올리기, 폴더 고르는 창)이 끝나면 닫습니다. 바로 끝내려면 한 번 더 누르세요";

// 첫 Ctrl-C 때 올리기가 돌고 있으면 한 줄 더 씁니다. 한 번 더 누를지 정하기 전에 보이게 합니다.
const UPDATING_INTERRUPT_NOTE: &str = "올리기가 돌고 있습니다. 몇 분 걸릴 수 있습니다. 한 번 더 눌러 끝내도 장비에서는 올리기가 계속 돌 수 있고, 끝은 그 장비의 기록에 남습니다";

// 첫 Ctrl-C에 찍을 줄입니다. 올리기가 돌고 있으면 한 줄이 더 붙습니다.
pub(crate) fn interrupt_notes(updating: bool) -> Vec<&'static str> {
    if updating {
        vec![FIRST_INTERRUPT_NOTE, UPDATING_INTERRUPT_NOTE]
    } else {
        vec![FIRST_INTERRUPT_NOTE]
    }
}

// 이 화면 서버가 올리는 중인가입니다. 올리기 자물쇠가 쥐어져 있으면 참입니다.
// 잡히면 손잡이는 이 함수 안에서 바로 버려져(`.is_err()`는 값을 쓰지 않음) 올리기를 막지 않습니다.
pub(super) fn update_in_progress(lock: &tokio::sync::Mutex<()>) -> bool {
    lock.try_lock().is_err()
}

// 첫 Ctrl-C에 찍을 줄을 올리기 자물쇠를 보고 고릅니다.
fn first_interrupt_lines(updating: &tokio::sync::Mutex<()>) -> Vec<&'static str> {
    interrupt_notes(update_in_progress(updating))
}

// Ctrl-C(SIGINT)를 기다립니다. updating은 올리기 자물쇠이고, 쥐어져 있는지만 봅니다.
// - 첫 번째: 안내를 쓰고 돌아옵니다. 그러면 서버가 새 연결을 받지 않고, 진행 중인 요청(점검, 올리기, 폴더 고르는 창)을 마친 뒤 닫힙니다.
// - 두 번째: 기다리지 않고 바로 끝냅니다. 종료 코드 130은 "SIGINT로 끝남"(128 + 신호 번호 2)의 관례입니다.
//   점검은 보고서·캐시를 모두 임시 파일에 쓴 뒤 이름을 바꾸므로, 중간에 끝내도 반쯤 쓴 파일이 남지 않습니다.
//   올리기는 장비에서 제 제한까지 계속 돌 수 있고, 끝은 그 장비의 기록에 남습니다.
async fn shutdown_signal(updating: Arc<tokio::sync::Mutex<()>>) {
    use tokio::signal::unix::{SignalKind, signal};
    // 신호를 등록하지 못하면 바로 끝내지 않고 영원히 기다려, 서버가 뜻하지 않게 꺼지지 않게 합니다.
    let mut interrupts = match signal(SignalKind::interrupt()) {
        Ok(stream) => stream,
        Err(_) => return std::future::pending().await,
    };
    // 같은 interrupts를 두 번 기다립니다. 등록한 뒤에 온 신호는 기다리기 전에 왔어도 놓치지 않습니다.
    interrupts.recv().await;
    for line in first_interrupt_lines(&updating) {
        eprintln!("{line}");
    }
    // tokio::spawn: 이 함수가 돌아간 뒤에도(서버가 닫히는 동안) 두 번째 Ctrl-C를 뒤에서 기다립니다.
    // (async move: interrupts를 이 작업 안으로 옮깁니다)
    tokio::spawn(async move {
        if interrupts.recv().await.is_some() {
            std::process::exit(130);
        }
    });
}

// `system-ops ui`의 진입점입니다. main은 동기 함수로 두고, 여기서만 tokio 런타임을 만들어 async를 돌립니다.
pub fn run(port: u16, no_open: bool) -> anyhow::Result<()> {
    let state = AppState::new(paths::config_file(), paths::data_dir(), paths::home_dir())?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("비동기 실행 환경을 만들 수 없습니다")?;
    // block_on: async 함수가 끝날 때까지 이 스레드에서 기다립니다.
    runtime.block_on(serve(state, port, !no_open))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Method, Request, Response};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    const TOKEN: &str = "test-token-0123";
    const PORT: u16 = 4321;

    fn test_state() -> AppState {
        AppState {
            token: TOKEN.to_string(),
            port: PORT,
            config_path: PathBuf::from("/nonexistent/config.toml"),
            data_dir: PathBuf::from("/nonexistent/data"),
            home: PathBuf::from("/nonexistent/home"),
            checking: Arc::new(tokio::sync::Mutex::new(())),
            config_lock: Arc::new(std::sync::Mutex::new(())),
            device: false,
            codex_home: None,
            path_env: None,
            picking: Arc::new(tokio::sync::Mutex::new(())),
            picker: None,
            updating: Arc::new(tokio::sync::Mutex::new(())),
            update_edge: None,
            update_gap: UPDATE_GAP,
            offline: false,
        }
    }

    // 요청 하나를 라우터에 바로 넣어 응답을 받습니다. (서버를 열지 않는 시험)
    async fn send(method: Method, path: &str, headers: &[(&str, &str)]) -> Response<Body> {
        let mut builder = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        router(test_state())
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn body_text(response: Response<Body>) -> String {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    // 맞는 Host 머리글 한 쌍입니다.
    fn host() -> (&'static str, String) {
        ("host", format!("127.0.0.1:{PORT}"))
    }

    #[tokio::test]
    async fn serves_index_without_token() {
        let host = host();
        let response = send(Method::GET, "/", &[(host.0, &host.1)]).await;
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert!(
            headers["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        // 다른 사이트가 이 화면을 iframe에 넣지 못하게 합니다. (클릭재킹 방지)
        assert_eq!(headers["x-frame-options"], "DENY");
        assert_eq!(headers["content-security-policy"], CSP);
        let body = body_text(response).await.to_lowercase();
        assert!(body.contains("<!doctype html"));
    }

    // 화면이 이 서버(/api, /assets) 말고는 아무 데도 닿지 못하게 하는 규칙입니다. 글자 하나까지 고정합니다.
    // style-src에도 'unsafe-inline'이 없습니다. HTML 안의 style 속성·<style>도 막습니다.
    const CSP: &str = "default-src 'self'; img-src 'self' data:; style-src 'self'; \
        script-src 'self'; connect-src 'self'; font-src 'self'; frame-ancestors 'none'; \
        base-uri 'none'; form-action 'none'; object-src 'none'";

    #[tokio::test]
    async fn csp_allows_only_own_resources_on_every_response() {
        let host = host();
        // 화면 파일, 토큰이 틀린 API, 막힌 Host 모두 같은 CSP와 iframe 금지 머리글이 붙습니다.
        let responses = [
            send(Method::GET, "/", &[(host.0, &host.1)]).await,
            send(Method::GET, "/api/health", &[(host.0, &host.1)]).await,
            send(
                Method::GET,
                "/api/health",
                &[(host.0, &host.1), ("x-system-ops-token", TOKEN)],
            )
            .await,
            send(Method::GET, "/", &[("host", "evil.example")]).await,
        ];
        for response in responses {
            let headers = response.headers();
            assert_eq!(headers["content-security-policy"], CSP);
            assert_eq!(headers["x-frame-options"], "DENY");
        }
    }

    // 위 CSP(script-src 'self')는 HTML 안에 직접 쓴 <script>를 막습니다.
    // 바이너리에 담긴 index.html(빌드한 화면이든 안내 문구든)의 모든 <script>가 파일(src=)을 가리키는지 봅니다.
    #[tokio::test]
    async fn index_html_has_no_inline_script() {
        let host = host();
        let html = body_text(send(Method::GET, "/", &[(host.0, &host.1)]).await)
            .await
            .to_lowercase();
        for (start, _) in html.match_indices("<script") {
            // 여는 태그의 끝(>)까지만 봅니다.
            let tag_end = html[start..].find('>').map_or(html.len(), |i| start + i);
            let tag = &html[start..tag_end];
            assert!(tag.contains(" src="), "인라인 script가 있습니다: {tag}");
            // 태그 바로 뒤가 </script>여야 안에 적은 코드가 없습니다.
            assert!(
                html[tag_end..].starts_with("></script>"),
                "script 안에 코드가 있습니다: {tag}"
            );
        }
    }

    // 위 CSP(style-src 'self')는 HTML 안의 <style>과 style 속성도 막습니다. 담긴 index.html에 둘 다 없는지 봅니다.
    #[tokio::test]
    async fn index_html_has_no_inline_style() {
        let host = host();
        let html = body_text(send(Method::GET, "/", &[(host.0, &host.1)]).await)
            .await
            .to_lowercase();
        assert!(!html.contains("<style"), "<style>이 있습니다");
        assert!(!html.contains(" style="), "style 속성이 있습니다");
    }

    #[tokio::test]
    async fn rejects_foreign_host() {
        let response = send(Method::GET, "/", &[("host", "evil.example")]).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        assert_eq!(
            body_text(response).await,
            r#"{"error":"허용되지 않은 주소입니다"}"#
        );

        // 포트가 다른 것도, Host가 없는 것도 막습니다.
        let response = send(Method::GET, "/", &[("host", "127.0.0.1:9999")]).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let response = send(Method::GET, "/", &[]).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        // 맞는 Host는 통과합니다. localhost와 대소문자 차이도 됩니다.
        let ok = format!("127.0.0.1:{PORT}");
        assert_eq!(
            send(Method::GET, "/", &[("host", &ok)]).await.status(),
            StatusCode::OK
        );
        let local = format!("LocalHost:{PORT}");
        assert_eq!(
            send(Method::GET, "/", &[("host", &local)]).await.status(),
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn rejects_missing_or_wrong_token() {
        let host = host();
        let response = send(Method::GET, "/api/health", &[(host.0, &host.1)]).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(
            body_text(response).await,
            r#"{"error":"토큰이 맞지 않습니다"}"#
        );

        let response = send(
            Method::GET,
            "/api/health",
            &[(host.0, &host.1), ("x-system-ops-token", "wrong")],
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let response = send(
            Method::GET,
            "/api/health",
            &[(host.0, &host.1), ("x-system-ops-token", TOKEN)],
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(body_text(response).await, r#"{"ok":true}"#);
    }

    #[tokio::test]
    async fn rejects_cross_origin_mutation() {
        let host = host();
        // 토큰이 맞아도 다른 사이트의 Origin이면 막습니다.
        for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
            let response = send(
                method,
                "/api/health",
                &[
                    (host.0, &host.1),
                    ("x-system-ops-token", TOKEN),
                    ("origin", "https://evil.example"),
                ],
            )
            .await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert_eq!(
                body_text(response).await,
                r#"{"error":"허용되지 않은 출처입니다"}"#
            );
        }

        // 읽기 요청은 Origin을 보지 않습니다.
        let response = send(
            Method::GET,
            "/api/health",
            &[
                (host.0, &host.1),
                ("x-system-ops-token", TOKEN),
                ("origin", "https://evil.example"),
            ],
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);

        // 우리 Origin이나 Origin 없음은 Origin 검사를 통과해 라우터까지 갑니다. (health는 GET만 받아 405)
        let own = format!("http://localhost:{PORT}");
        for origin in [Some(own.as_str()), None] {
            let mut headers = vec![(host.0, host.1.as_str()), ("x-system-ops-token", TOKEN)];
            if let Some(origin) = origin {
                headers.push(("origin", origin));
            }
            let response = send(Method::POST, "/api/health", &headers).await;
            assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        }
    }

    #[tokio::test]
    async fn unknown_path_falls_back_to_index() {
        let host = host();
        let index = body_text(send(Method::GET, "/", &[(host.0, &host.1)]).await).await;
        let response = send(Method::GET, "/some/screen", &[(host.0, &host.1)]).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_text(response).await, index);

        // 없는 해시 파일은 index.html이 아니라 404입니다.
        let response = send(
            Method::GET,
            "/assets/missing-abc123.js",
            &[(host.0, &host.1)],
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        // /api 아래의 없는 경로는 404 JSON입니다. (토큰은 먼저 봅니다)
        let response = send(Method::GET, "/api/nothing", &[(host.0, &host.1)]).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = send(
            Method::GET,
            "/api/nothing",
            &[(host.0, &host.1), ("x-system-ops-token", TOKEN)],
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(body_text(response).await, r#"{"error":"없는 API입니다"}"#);
    }

    #[tokio::test]
    async fn blocks_path_traversal() {
        let host = host();
        let response = send(
            Method::GET,
            "/assets/../../Cargo.toml",
            &[(host.0, &host.1)],
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn constant_time_eq_compares_length_and_bytes() {
        assert!(security::constant_time_eq(b"abc", b"abc"));
        assert!(!security::constant_time_eq(b"abc", b"abd"));
        assert!(!security::constant_time_eq(b"abc", b"ab"));
        assert!(security::constant_time_eq(b"", b""));
    }

    #[test]
    fn token_is_64_hex_chars_and_unique() {
        let a = new_token().unwrap();
        let b = new_token().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn updating_starts_off_in_unit_tests() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(
            dir.path().join("config.toml"),
            dir.path().join("data"),
            dir.path().join("home"),
        )
        .unwrap();
        assert!(state.update_edge.is_none());
        assert!(!state.offline);
        assert_eq!(state.update_gap, UPDATE_GAP);
        assert!(UPDATE_GAP < Duration::from_secs(20));
        assert!(state.updating.try_lock().is_ok());
    }

    // 켜는 칸에 값을 넣는 글은 도우미의 파일에만 있다. 바늘은 이 시험의 줄이 걸리지 않게 잘라 적는다.
    #[test]
    fn updating_is_switched_on_only_by_the_helper() {
        let needles = [
            concat!("update_edge", " = Some"),
            concat!("update_edge", ": Some"),
        ];
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        for top in ["src", "tests"] {
            let mut folders = vec![root.join(top)];
            while let Some(folder) = folders.pop() {
                for entry in std::fs::read_dir(&folder).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        folders.push(path);
                    } else if path.extension().is_some_and(|ext| ext == "rs") {
                        let text = std::fs::read_to_string(&path).unwrap();
                        if needles.iter().any(|needle| text.contains(needle)) {
                            let shown = path.strip_prefix(root).unwrap().to_string_lossy();
                            files.push(shown.replace('\\', "/"));
                        }
                    }
                }
            }
        }
        assert_eq!(files, ["src/ui/testing.rs"]);
    }

    #[tokio::test]
    async fn binds_loopback_only() {
        let listener = bind(0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert_eq!(addr.ip(), Ipv4Addr::LOCALHOST);
        assert_ne!(addr.port(), 0);

        let mut state = test_state();
        state.port = addr.port();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve_with_listener(listener, state, async {
            let _ = stopped.await;
        }));

        // 실제 연결로도 확인합니다. (표준 라이브러리의 동기 소켓을 별도 스레드에서 씁니다)
        let port = addr.port();
        let reply = tokio::task::spawn_blocking(move || {
            use std::io::Read;
            let mut stream = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            let request = format!(
                "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-System-Ops-Token: {TOKEN}\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(request.as_bytes()).unwrap();
            let mut text = String::new();
            stream.read_to_string(&mut text).unwrap();
            text
        })
        .await
        .unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
        assert!(reply.ends_with(r#"{"ok":true}"#), "{reply}");

        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[test]
    fn the_first_interrupt_names_the_update_and_adds_a_line_while_one_runs() {
        assert_eq!(
            FIRST_INTERRUPT_NOTE,
            "하던 일(점검, 올리기, 폴더 고르는 창)이 끝나면 닫습니다. 바로 끝내려면 한 번 더 누르세요"
        );
        assert_eq!(
            UPDATING_INTERRUPT_NOTE,
            "올리기가 돌고 있습니다. 몇 분 걸릴 수 있습니다. 한 번 더 눌러 끝내도 장비에서는 올리기가 계속 돌 수 있고, 끝은 그 장비의 기록에 남습니다"
        );
        assert_eq!(interrupt_notes(false), [FIRST_INTERRUPT_NOTE]);
        assert_eq!(
            interrupt_notes(true),
            [FIRST_INTERRUPT_NOTE, UPDATING_INTERRUPT_NOTE]
        );
    }

    // 첫 Ctrl-C의 줄은 올리기 자물쇠가 쥐어져 있는 동안에만 둘이고, 묻고 나면 자물쇠가 비어 있다.
    #[test]
    fn the_first_interrupt_lines_follow_the_update_lock() {
        let lock = tokio::sync::Mutex::new(());
        assert_eq!(first_interrupt_lines(&lock), [FIRST_INTERRUPT_NOTE]);
        assert!(lock.try_lock().is_ok());
        let guard = lock.try_lock().unwrap();
        assert_eq!(
            first_interrupt_lines(&lock),
            [FIRST_INTERRUPT_NOTE, UPDATING_INTERRUPT_NOTE]
        );
        drop(guard);
        assert_eq!(first_interrupt_lines(&lock), [FIRST_INTERRUPT_NOTE]);
    }

    // 요청이 끊긴 뒤에도 남은 스레드(점검, 올리기, 폴더 고르는 창)는 자물쇠를 잡고 있습니다. 시험이 그 자물쇠를 대신 잡아 봅니다.
    #[tokio::test]
    async fn shutdown_waits_for_work_that_outlived_its_request() {
        for lock in ["checking", "picking", "updating"] {
            let listener = bind(0).await.unwrap();
            let mut state = test_state();
            state.port = listener.local_addr().unwrap().port();
            let held = match lock {
                "checking" => Arc::clone(&state.checking),
                "picking" => Arc::clone(&state.picking),
                _ => Arc::clone(&state.updating),
            }
            .lock_owned()
            .await;
            let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
            let server = tokio::spawn(serve_with_listener(listener, state, async {
                let _ = stopped.await;
            }));
            stop.send(()).unwrap();
            // 닫으라는 신호를 받았어도 자물쇠가 풀리기 전에는 끝나지 않습니다.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            assert!(
                !server.is_finished(),
                "{lock}: 자물쇠가 잡혀 있는데 끝났습니다"
            );
            drop(held);
            tokio::time::timeout(std::time::Duration::from_secs(5), server)
                .await
                .unwrap_or_else(|_| panic!("{lock}: 자물쇠가 풀렸는데 끝나지 않았습니다"))
                .unwrap()
                .unwrap();
        }
    }
}
