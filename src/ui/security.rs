// 화면 서버의 보안 검사입니다. 요청마다 Host → Origin → 토큰 순으로 봅니다.
// (미들웨어: 요청이 처리기에 닿기 전에 거치는 함수입니다. 통과시키려면 next.run(req)을 부릅니다)

use axum::Json;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::AppState;
use super::assets::is_api_path;

const TOKEN_HEADER: &str = "x-system-ops-token";

// 브라우저가 지키는 허용 목록(CSP)입니다. 화면은 이 서버(/api, /assets) 말고는 아무 데도 접속하지 못합니다.
// - script-src 'self': 이 서버의 파일만 실행합니다. HTML 안에 직접 쓴 <script>와 바깥 CDN은 막힙니다.
// - style-src 'self': 이 서버의 CSS 파일만 씁니다. HTML 안의 style 속성과 <style>도 막힙니다.
//   (화면은 style 속성을 쓰지 않습니다. React가 스크립트로 바꾸는 element.style은 이 규칙에 걸리지 않습니다)
// - img-src의 data:는 작은 그림을 주소 안에 담아 쓰는 경우를 위해 둡니다.
// - frame-ancestors 'none': 다른 사이트가 이 화면을 iframe에 넣지 못합니다. (X-Frame-Options의 표준판)
// (글 끝의 `\`는 줄바꿈과 다음 줄 앞의 공백을 지우고 이어 붙입니다. 실제 값은 한 줄입니다)
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; img-src 'self' data:; \
    style-src 'self'; script-src 'self'; connect-src 'self'; font-src 'self'; \
    frame-ancestors 'none'; base-uri 'none'; form-action 'none'; object-src 'none'";

// {"error": "…"} 모양의 오류 응답입니다.
pub fn json_error(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({ "error": message }))).into_response()
}

// 두 글이 같은지 봅니다. 다른 글자를 만나도 멈추지 않고 끝까지 봐서, 걸린 시간으로 토큰을 짐작할 수 없게 합니다.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y; // 같은 글자면 0, 다르면 0이 아닌 값이 쌓입니다.
    }
    diff == 0
}

// 1. Host 검사 (모든 경로): `127.0.0.1:{port}`와 `localhost:{port}`만 통과합니다.
// 다른 이름으로 이 서버에 닿게 만드는 DNS rebinding 공격을 막습니다.
pub async fn host_guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    // Host 머리글이 없으면 주소(authority)를 대신 봅니다. (HTTP/2)
    let host = match req.headers().get(header::HOST) {
        Some(value) => value.to_str().ok().map(str::to_string),
        None => req.uri().authority().map(|a| a.as_str().to_string()),
    };
    let allowed = [
        format!("127.0.0.1:{}", state.port),
        format!("localhost:{}", state.port),
    ];
    let ok = host
        .as_deref()
        .is_some_and(|h| allowed.iter().any(|a| a.eq_ignore_ascii_case(h)));
    if !ok {
        return json_error(StatusCode::FORBIDDEN, "허용되지 않은 주소입니다");
    }
    next.run(req).await
}

// 2. Origin 검사 (POST·PUT·PATCH·DELETE): Origin이 있으면 우리 화면 주소여야 합니다.
// 다른 사이트의 페이지가 브라우저를 시켜 보내는 요청(CSRF)을 막습니다. Origin이 없는 요청(curl 등)은 통과합니다.
pub async fn origin_guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let mutating = matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if mutating && let Some(origin) = req.headers().get(header::ORIGIN) {
        let allowed = [
            format!("http://127.0.0.1:{}", state.port),
            format!("http://localhost:{}", state.port),
        ];
        let ok = origin
            .to_str()
            .is_ok_and(|o| allowed.iter().any(|a| a.eq_ignore_ascii_case(o)));
        if !ok {
            return json_error(StatusCode::FORBIDDEN, "허용되지 않은 출처입니다");
        }
    }
    next.run(req).await
}

// 3. 토큰 검사 (/api/*): X-System-Ops-Token 머리글이 시작할 때 만든 토큰과 같아야 합니다.
pub async fn token_guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if is_api_path(req.uri().path()) {
        let given = req
            .headers()
            .get(TOKEN_HEADER)
            .map(HeaderValue::as_bytes)
            .unwrap_or_default();
        if !constant_time_eq(given, state.token.as_bytes()) {
            return json_error(StatusCode::UNAUTHORIZED, "토큰이 맞지 않습니다");
        }
    }
    next.run(req).await
}

// 모든 응답에 붙이는 머리글입니다. API 응답은 캐시하지 않습니다.
pub async fn response_headers(req: Request, next: Next) -> Response {
    let is_api = is_api_path(req.uri().path());
    let mut response = next.run(req).await;
    set_common_headers(response.headers_mut(), is_api);
    response
}

fn set_common_headers(headers: &mut HeaderMap, is_api: bool) {
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    // 다른 사이트가 이 화면을 iframe에 넣지 못하게 합니다. (클릭재킹 방지: 옛 브라우저용 머리글. CSP에도 같은 규칙이 있습니다)
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CONTENT_SECURITY_POLICY),
    );
    if is_api {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
}
