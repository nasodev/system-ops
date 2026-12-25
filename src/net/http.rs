// 공개 정보 조회용 HTTP 클라이언트입니다. 쿠키는 붙이지 않습니다. 이 코드가 붙이는 인증 머리는 하나뿐입니다: 토큰으로 지은 클라이언트가 붙여도 되는 물음(Login::Allowed)을 허용 주소 한 곳(product_origin)으로 보낼 때의 토큰 머리입니다.

use std::io::Read;
use std::time::Duration;

use anyhow::Context;
use reqwest::Url;
use reqwest::blocking::{Client, Response};

use super::token::Token;

// thiserror: #[error("...")] 문구로 Display를 자동으로 만들어 줍니다.
#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("찾을 수 없습니다 (404)")]
    NotFound,
    #[error("응답 오류 ({0})")]
    Status(u16),
    // 연결·전송 오류입니다. 요청 주소가 섞일 수 있는 영어 원문 대신 정해진 한국어 문구만 담습니다.
    #[error("{0}")]
    Transport(&'static str),
    // 차단기가 열렸거나, 그 출처가 요청 한도로 막혔거나, 실행 시한이 지나 요청을 보내지 않았습니다. (Net이 정합니다)
    #[error("요청 생략")]
    Skipped,
    // 429, 또는 한도를 알리는 머리가 달린 403입니다. 다시 찰 때를 알 수 있으면 머리에서 읽어 담습니다.
    #[error("요청 한도가 참")]
    RateLimited(RateLimit),
    // 몸이 부르는 쪽이 정한 윗값을 넘었습니다(get_text_capped). 연결 오류가 아니라 그 출처를 차단하지 않습니다.
    #[error("응답이 너무 큼")]
    TooLarge,
}

// 응답 머리에서 읽은 다시 찰 때입니다. 읽지 못한 머리는 None입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RateLimit {
    // retry-after를 정수 초로 읽은 값입니다. (HTTP 날짜 꼴은 모름으로 봅니다)
    pub retry_after: Option<u64>,
    // x-ratelimit-reset(UTC epoch 초)입니다.
    pub reset_at: Option<i64>,
}

const USER_AGENT: &str = concat!("system-ops/", env!("CARGO_PKG_VERSION"));

// 연결부터 본문을 다 읽을 때까지의 전체 제한 시간입니다. 두 클라이언트가 함께 씁니다.
const TIMEOUT: Duration = Duration::from_secs(20);

// 클라이언트를 짓지 못했을 때의 글입니다. 두 클라이언트가 같은 글을 씁니다.
const BUILD_FAILED: &str = "HTTP 클라이언트를 만들 수 없습니다";

// 토큰을 붙여도 되는 물음인가입니다. 부르는 쪽이 물음마다 고정 값으로 말합니다(첫째 겹).
// Allowed여도 실제로 붙는 것은 토큰으로 지은 클라이언트가 허용 주소로 보낼 때뿐입니다(둘째 겹, carries).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Login {
    Never,
    Allowed,
}

// 토큰을 받는 곳 하나입니다. 풀어 낸 주소의 스킴, 호스트, 포트와 글자 그대로 견줍니다.
#[derive(Clone)]
struct Origin {
    scheme: String,
    host: String,
    port: u16,
}

// 제품의 허용 주소입니다. 세 값은 여기에만 적습니다. 바꾸는 옵션, 환경 변수, 설정 키는 없습니다.
fn product_origin() -> Origin {
    Origin {
        scheme: "https".to_string(),
        host: "api.github.com".to_string(),
        port: 443,
    }
}

// 주소가 허용 주소로 가는가입니다. 넷을 모두 봅니다: 스킴, 호스트, 포트가 같고 사용자 정보가 없습니다.
// 호스트는 풀어 낸 값을 그대로 견줍니다. 글자를 고쳐서 견주거나 일부만 견주지 않습니다.
fn allowed(url: &Url, origin: &Origin) -> bool {
    url.scheme() == origin.scheme
        && url.host_str() == Some(origin.host.as_str())
        && url.port_or_known_default() == Some(origin.port)
        && url.username().is_empty()
        && url.password().is_none()
}

// 글을 주소로 풀어, 허용 주소로 가는 것일 때만 그 값을 돌려줍니다.
// 토큰을 실을 때는 이 값을 그대로 보냅니다. 글자열로 되돌려 다시 풀지 않습니다.
fn judged(url: &str, origin: &Origin) -> Option<Url> {
    let url = Url::parse(url).ok()?;
    allowed(&url, origin).then_some(url)
}

// 토큰을 실은 요청이 따라가는 넘겨 보내기의 윗값입니다. 열 번 따라가고, 그다음 3xx 응답은 그대로 돌려줍니다.
const REDIRECT_CAP: usize = 10;

// 토큰을 실은 요청의 넘겨 보내기 정책입니다. 다음 주소가 허용 주소일 때만 따라갑니다.
// 아니거나 윗값을 넘으면 오류가 아니라 멈춤입니다. 멈추면 그 3xx 응답이 돌아와 Status로 풀립니다.
// 오류로 끝내면 연결 오류(Transport)로 읽혀 그 출처가 실행 끝까지 막힙니다.
// previous에는 처음 주소도 들어 있어, 첫 넘겨 보내기에서 길이가 1입니다.
fn login_policy(origin: Origin) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() > REDIRECT_CAP || !allowed(attempt.url(), &origin) {
            attempt.stop()
        } else {
            attempt.follow()
        }
    })
}

// 토큰을 싣는 쪽입니다. client는 토큰을 실은 요청만 보내는 둘째 클라이언트이고,
// origin은 이 클라이언트를 지을 때 정한 허용 주소입니다.
struct LoginSide {
    token: Token,
    client: Client,
    origin: Origin,
}

pub struct Http {
    client: Client,
    // 토큰으로 지었을 때만 있습니다.
    login: Option<LoginSide>,
}

impl Http {
    pub fn new() -> anyhow::Result<Http> {
        Http::build(TIMEOUT)
    }

    // 토큰을 실을 수 있는 클라이언트입니다. 싣는 곳은 허용 주소 하나뿐이고, 붙여도 되는 물음일 때뿐입니다.
    pub fn with_token(token: Token) -> anyhow::Result<Http> {
        Http::with_login(token, token_origin())
    }

    // 허용 주소를 origin(시험의 모의 서버)으로 둔 클라이언트입니다. 시험 빌드에만 있습니다.
    #[cfg(test)]
    pub(crate) fn with_token_at(token: Token, origin: &str) -> anyhow::Result<Http> {
        Http::with_login(token, origin_of(origin)?)
    }

    // 둘째 클라이언트도 같은 설정(시간 제한, User-Agent, 프록시 처리)으로 짓고, 넘겨 보내기 정책만 따로 둡니다.
    // 정책은 클라이언트마다 하나라서 토큰을 싣지 않는 첫째 클라이언트의 넘겨 보내기는 그대로입니다.
    fn with_login(token: Token, origin: Origin) -> anyhow::Result<Http> {
        let client = Http::builder(TIMEOUT)
            .redirect(login_policy(origin.clone()))
            .build()
            .context(BUILD_FAILED)?;
        let mut http = Http::build(TIMEOUT)?;
        http.login = Some(LoginSide {
            token,
            client,
            origin,
        });
        Ok(http)
    }

    // 테스트에서 시간 초과를 빨리 보려고, 전체 제한 시간을 짧게 준 클라이언트를 만듭니다.
    // #[cfg(test)]: 테스트로 빌드할 때만 들어가는 함수입니다.
    #[cfg(test)]
    pub fn with_timeout(timeout: Duration) -> anyhow::Result<Http> {
        Http::build(timeout)
    }

    // 클라이언트를 만드는 설정입니다.
    // 시험으로 빌드할 때는 프록시 환경변수를 무시합니다. 개발자의 프록시가 있으면 로컬 모의 서버로 갈 요청이
    // 프록시로 가 버리고, "요청이 가지 않았다"는 검사도 요청을 보지 못하기 때문입니다. (src/ui/mod.rs의 real_env와 같은 방식)
    // 시험이 아닐 때의 동작은 그대로입니다.
    fn builder(timeout: Duration) -> reqwest::blocking::ClientBuilder {
        let builder = Client::builder()
            .timeout(timeout)
            .connect_timeout(Duration::from_secs(10))
            .user_agent(USER_AGENT);
        if cfg!(test) {
            builder.no_proxy()
        } else {
            builder
        }
    }

    // timeout은 연결부터 본문을 다 읽을 때까지의 전체 제한 시간입니다. 토큰을 싣는 쪽은 두지 않습니다.
    fn build(timeout: Duration) -> anyhow::Result<Http> {
        let client = Http::builder(timeout).build().context(BUILD_FAILED)?;
        Ok(Http {
            client,
            login: None,
        })
    }

    // 이 주소로 토큰을 실어 보낼 수 있으면 싣는 쪽과 판정한 주소를 돌려줍니다.
    fn login_side(&self, url: &str) -> Option<(&LoginSide, Url)> {
        let side = self.login.as_ref()?;
        let url = judged(url, &side.origin)?;
        Some((side, url))
    }

    // 이 물음을 이 주소로 보내면 토큰이 실리는가입니다(둘째 겹).
    // 붙여도 되는 물음이고, 토큰으로 지은 클라이언트이고, 주소가 허용 주소일 때만 참입니다.
    pub fn carries(&self, url: &str, login: Login) -> bool {
        login == Login::Allowed && self.login_side(url).is_some()
    }

    pub fn get_text(&self, url: &str) -> Result<String, NetError> {
        read_body(self.client.get(url).send())
    }

    // get_text와 같지만 몸을 cap바이트까지만 받습니다. 상태 풀이는 get_text와 같습니다.
    // content-length가 cap을 넘으면 몸을 읽지 않고 TooLarge입니다. 길이를 알리지 않은 몸은 cap + 1바이트까지만
    // 읽어 cap을 넘으면 TooLarge입니다. 글은 UTF-8로 읽고 읽지 못하는 바이트는 바꿔 적습니다.
    pub fn get_text_capped(&self, url: &str, cap: usize) -> Result<String, NetError> {
        capped(checked(self.client.get(url).send())?, cap)
    }

    // 붙여도 되는 물음의 GET입니다. 토큰으로 지은 클라이언트이고 주소가 허용 주소일 때만 토큰을 싣고,
    // 아니면 get_text와 똑같이 보냅니다. 상태 풀이는 get_text와 같습니다.
    pub(super) fn get_text_login(&self, url: &str) -> Result<LoginBody, NetError> {
        let Some((side, url)) = self.login_side(url) else {
            return self.get_text(url).map(bare);
        };
        let response = checked(login_request(side, url).send())?;
        let scoped = has_scopes(response.headers());
        let body = response.text().map_err(transport)?;
        Ok(LoginBody { body, scoped })
    }

    // get_text_login과 같지만 몸을 cap바이트까지만 받습니다. 몸의 규칙은 get_text_capped와 같습니다.
    pub(super) fn get_text_capped_login(
        &self,
        url: &str,
        cap: usize,
    ) -> Result<LoginBody, NetError> {
        let Some((side, url)) = self.login_side(url) else {
            return self.get_text_capped(url, cap).map(bare);
        };
        let response = checked(login_request(side, url).send())?;
        let scoped = has_scopes(response.headers());
        let body = capped(response, cap)?;
        Ok(LoginBody { body, scoped })
    }

    pub fn post_json(&self, url: &str, body: &serde_json::Value) -> Result<String, NetError> {
        read_body(self.client.post(url).json(body).send())
    }
}

// 붙여도 되는 물음의 답입니다. scoped는 토큰을 실은 요청의 성공한 응답에 권한 머리(x-oauth-scopes)의 값이
// 있었는가입니다. 토큰을 싣지 않고 보낸 요청에서는 늘 false입니다. 실패로 풀린 응답의 머리는 보지 않습니다.
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(super) struct LoginBody {
    pub(super) body: String,
    pub(super) scoped: bool,
}

// 토큰을 싣지 않고 받은 본문입니다.
fn bare(body: String) -> LoginBody {
    LoginBody {
        body,
        scoped: false,
    }
}

// 토큰을 실은 GET을 짓습니다. 토큰의 글을 꺼내는 곳과 인증 머리를 붙이는 곳은 시험 밖에서 여기 하나뿐입니다.
// url은 judged가 돌려준 값이어야 합니다. 머리는 요청마다 붙이고, 붙이는 함수가 그 값에 민감 표시를 합니다.
// Token을 그대로 넘기면 머리의 값이 ***가 되므로 글을 꺼내 넘깁니다.
fn login_request(side: &LoginSide, url: Url) -> reqwest::blocking::RequestBuilder {
    side.client.get(url).bearer_auth(side.token.expose())
}

// 응답에 권한 머리(x-oauth-scopes)가 있고, ASCII 빈칸을 뗀 값이 비지 않았는가입니다.
// 글로 읽히지 않는 값도 있는 것으로 봅니다. 같은 머리가 거듭 오면 하나라도 값이 있을 때 참입니다.
fn has_scopes(headers: &reqwest::header::HeaderMap) -> bool {
    headers
        .get_all("x-oauth-scopes")
        .iter()
        .any(|value| !value.as_bytes().trim_ascii().is_empty())
}

// 상태를 푼 응답의 몸을 cap바이트까지만 읽습니다. 규칙은 get_text_capped의 주석에 있습니다.
fn capped(response: Response, cap: usize) -> Result<String, NetError> {
    let limit = u64::try_from(cap).unwrap_or(u64::MAX);
    if response
        .content_length()
        .is_some_and(|length| length > limit)
    {
        return Err(NetError::TooLarge);
    }
    let mut body = Vec::new();
    response
        .take(limit.saturating_add(1))
        .read_to_end(&mut body)
        .map_err(|_| NetError::Transport("요청 실패"))?;
    if body.len() > cap {
        return Err(NetError::TooLarge);
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

// Http::with_token이 지을 클라이언트의 허용 주소입니다. 제품 빌드에서는 늘 product_origin입니다.
#[cfg(not(test))]
fn token_origin() -> Origin {
    product_origin()
}

// 시험 빌드에서는 이 스레드의 test_origin이 살아 있는 동안 그 값이고, 아니면 product_origin입니다.
#[cfg(test)]
fn token_origin() -> Origin {
    TEST_ORIGIN
        .with_borrow(|origin| origin.clone())
        .unwrap_or_else(product_origin)
}

#[cfg(test)]
thread_local! {
    static TEST_ORIGIN: std::cell::RefCell<Option<Origin>> = const { std::cell::RefCell::new(None) };
}

// test_origin이 돌려주는 값입니다. 떨어질 때 허용 주소를 앞의 것으로 되돌립니다.
#[cfg(test)]
#[must_use]
pub(crate) struct TestOrigin {
    previous: Option<Origin>,
}

#[cfg(test)]
impl Drop for TestOrigin {
    fn drop(&mut self) {
        TEST_ORIGIN.set(self.previous.take());
    }
}

// 돌려준 값이 살아 있는 동안, 이 스레드에서 Http::with_token이 지을 클라이언트의 허용 주소를 origin으로 바꿉니다.
// 클라이언트는 지을 때의 값을 가집니다. 다른 스레드에는 닿지 않습니다. origin이 주소로 풀리지 않으면 패닉입니다.
#[cfg(test)]
pub(crate) fn test_origin(origin: &str) -> TestOrigin {
    let origin = origin_of(origin).expect("허용 주소로 삼을 글이 주소로 풀려야 합니다");
    TestOrigin {
        previous: TEST_ORIGIN.replace(Some(origin)),
    }
}

// 글을 주소로 풀어 스킴, 호스트, 포트를 꺼냅니다. 풀리지 않거나 하나라도 없으면 오류입니다.
#[cfg(test)]
fn origin_of(text: &str) -> anyhow::Result<Origin> {
    let url = Url::parse(text).context("주소로 풀리지 않습니다")?;
    let host = url.host_str().context("주소에 호스트가 없습니다")?;
    let port = url
        .port_or_known_default()
        .context("주소에 포트가 없습니다")?;
    Ok(Origin {
        scheme: url.scheme().to_string(),
        host: host.to_string(),
        port,
    })
}

// reqwest 오류를 한국어 문구로 바꿉니다. 요청 주소는 먼저 떼어 내고, 영어 원문은 붙이지 않습니다.
// (연결 시간 초과는 연결 실패이기도 해서, 시간 초과를 먼저 봅니다)
fn transport(e: reqwest::Error) -> NetError {
    let e = e.without_url();
    if e.is_timeout() {
        NetError::Transport("시간 초과")
    } else if e.is_connect() {
        NetError::Transport("연결 실패")
    } else {
        NetError::Transport("요청 실패")
    }
}

// 응답 상태를 보고 본문을 읽습니다. 상태 풀이는 checked입니다.
fn read_body(sent: Result<Response, reqwest::Error>) -> Result<String, NetError> {
    checked(sent)?.text().map_err(transport)
}

// 응답 상태를 풉니다. 404는 NotFound, 429와 한도를 알리는 머리가 달린 403은 RateLimited,
// 그 밖의 2xx 아닌 상태는 Status입니다. 2xx면 몸을 읽지 않은 응답을 돌려줍니다.
fn checked(sent: Result<Response, reqwest::Error>) -> Result<Response, NetError> {
    let response = sent.map_err(transport)?;
    let status = response.status();
    if status.as_u16() == 404 {
        return Err(NetError::NotFound);
    }
    if let Some(limit) = rate_limit(status, response.headers()) {
        return Err(NetError::RateLimited(limit));
    }
    if !status.is_success() {
        return Err(NetError::Status(status.as_u16()));
    }
    Ok(response)
}

// 429는 늘 한도입니다. 403은 retry-after 머리가 있거나 x-ratelimit-remaining이 0일 때만 한도입니다.
fn rate_limit(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
) -> Option<RateLimit> {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let limited = match status.as_u16() {
        429 => true,
        403 => headers.contains_key("retry-after") || text("x-ratelimit-remaining") == Some("0"),
        _ => false,
    };
    if !limited {
        return None;
    }
    Some(RateLimit {
        retry_after: text("retry-after").and_then(|v| v.trim().parse::<u64>().ok()),
        reset_at: text("x-ratelimit-reset").and_then(|v| v.trim().parse::<i64>().ok()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::token::demo_token;
    use mockito::Matcher;
    use serde_json::json;

    // 시험의 토큰은 demo-token-1 하나입니다.
    const BEARER: &str = "Bearer demo-token-1";

    // 허용 주소가 origin(모의 서버)인 토큰 클라이언트입니다.
    fn login_http(origin: &str) -> Http {
        Http::with_token_at(demo_token("demo-token-1"), origin).unwrap()
    }

    // 보통 GET 둘과 POST 하나에 인증 머리와 쿠키 머리가 없습니다.
    // 첫 응답이 쿠키를 주어도 뒤 요청에 실리지 않습니다.
    fn assert_plain_requests_are_bare(http: &Http, server: &mut mockito::ServerGuard) {
        let get = server
            .mock("GET", "/plain")
            .match_header("authorization", Matcher::Missing)
            .match_header("cookie", Matcher::Missing)
            .with_header("set-cookie", "demo-cookie=1")
            .with_body("ok")
            .expect(2)
            .create();
        let post = server
            .mock("POST", "/plain")
            .match_header("authorization", Matcher::Missing)
            .match_header("cookie", Matcher::Missing)
            .with_body("ok")
            .expect(1)
            .create();
        let url = format!("{}/plain", server.url());
        http.get_text(&url).unwrap();
        http.get_text_capped(&url, 10).unwrap();
        http.post_json(&url, &json!({})).unwrap();
        get.assert();
        post.assert();
    }

    #[test]
    fn without_a_token_get_and_post_send_no_authorization_and_no_cookie() {
        let mut server = mockito::Server::new();
        assert_plain_requests_are_bare(&Http::new().unwrap(), &mut server);
    }

    #[test]
    fn with_a_token_plain_get_and_post_still_send_no_authorization_and_no_cookie() {
        let mut server = mockito::Server::new();
        let http = login_http(&server.url()); // 허용 주소가 바로 이 서버여도 보통 요청에는 붙지 않습니다
        assert_plain_requests_are_bare(&http, &mut server);
    }

    // 어느 주소가 토큰을 받는지를 글로만 봅니다. 아무것도 보내지 않습니다.
    #[test]
    fn the_token_goes_only_to_the_product_origin() {
        let cases = [
            ("https://api.github.com", true),
            // 풀면 작은 글자가 됩니다.
            ("https://API.GITHUB.COM", true),
            // 기본 포트를 글자로 적은 주소입니다. 풀면 포트가 사라집니다.
            ("https://api.github.com:443", true),
            // 스킴이 다릅니다. 둘째 줄은 포트까지 맞춰 적어 스킴만 다른 주소입니다.
            ("http://api.github.com", false),
            ("http://api.github.com:443", false),
            // 포트가 다릅니다.
            ("https://api.github.com:8443", false),
            // 사용자 정보가 있습니다: 이름, 이름과 암호, 암호만.
            ("https://demo-user@api.github.com", false),
            ("https://demo-user:demo-pass@api.github.com", false),
            ("https://:demo-pass@api.github.com", false),
            // 다른 호스트, 뒤에 붙인 이름, 앞에 붙인 이름, 끝의 점입니다.
            ("https://demo.example", false),
            ("https://api.github.com.example", false),
            ("https://demo.api.github.com", false),
            ("https://api.github.com.", false),
            // 호스트처럼 보이는 사용자 정보입니다.
            ("https://api.github.com@demo.example", false),
            // 풀리지 않는 글입니다.
            ("api.github.com", false),
        ];
        for (front, want) in cases {
            let url = format!("{front}/repos/demo/demo-tool/releases/latest");
            assert_eq!(judged(&url, &product_origin()).is_some(), want, "{url}");
        }
        assert!(judged("", &product_origin()).is_none());
        // 보내는 값은 판정한 그 값입니다. 큰 글자로 적은 호스트는 작은 글자로 나갑니다.
        let sent = judged(
            "https://API.GITHUB.COM/repos/demo/demo-tool",
            &product_origin(),
        )
        .unwrap();
        assert_eq!(sent.as_str(), "https://api.github.com/repos/demo/demo-tool");
    }

    #[test]
    fn carries_needs_a_token_an_allowed_question_and_the_allowed_origin() {
        let url = "https://api.github.com/repos/demo/demo-tool/releases/latest";
        let http = Http::with_token(demo_token("demo-token-1")).unwrap();
        assert!(http.carries(url, Login::Allowed));
        assert!(!http.carries(url, Login::Never));
        assert!(!http.carries("https://demo.example/x", Login::Allowed));
        assert!(!http.carries("demo", Login::Allowed));
        let plain = Http::new().unwrap(); // 토큰이 없으면 둘째 클라이언트를 짓지 않습니다(결정 9)
        assert!(plain.login.is_none() && !plain.carries(url, Login::Allowed));
    }

    // 모의 서버는 주소 글자만 빌려 씁니다. 아무것도 보내지 않습니다.
    #[test]
    fn test_origin_swaps_the_allowed_origin_on_this_thread_until_dropped() {
        let server = mockito::Server::new();
        let (here, product) = (format!("{}/x", server.url()), "https://api.github.com/x");
        let token = || demo_token("demo-token-1");
        let fixed = Http::with_token_at(token(), &server.url()).unwrap();
        assert!(fixed.carries(&here, Login::Allowed) && !fixed.carries(product, Login::Allowed));
        assert!(Http::with_token_at(token(), "demo").is_err());
        assert!(
            !Http::with_token(token())
                .unwrap()
                .carries(&here, Login::Allowed)
        );
        let kept = {
            let _origin = test_origin(&server.url());
            let http = Http::with_token(token()).unwrap();
            assert!(http.carries(&here, Login::Allowed) && !http.carries(product, Login::Allowed));
            // 다른 스레드에서 지은 클라이언트는 제품의 허용 주소 그대로입니다.
            let elsewhere = std::thread::spawn(move || {
                let http = Http::with_token(demo_token("demo-token-1")).unwrap();
                http.carries(product, Login::Allowed)
            });
            assert!(elsewhere.join().unwrap());
            http
        };
        // 값이 떨어진 뒤 새로 지은 것은 제품의 허용 주소로 돌아오고, 그 동안 지은 것은 지을 때의 값을 가집니다.
        let after = Http::with_token(token()).unwrap();
        assert!(after.carries(product, Login::Allowed) && !after.carries(&here, Login::Allowed));
        assert!(kept.carries(&here, Login::Allowed));
    }

    #[test]
    fn a_login_get_to_the_allowed_origin_carries_the_bearer_header() {
        let mut server = mockito::Server::new();
        // 둘째 클라이언트도 같은 설정으로 지었는지 User-Agent로 봅니다. 응답이 준 쿠키는 뒤 요청에 실리지 않습니다.
        let latest = server
            .mock("GET", "/repos/demo/demo-tool/releases/latest")
            .match_header("authorization", BEARER)
            .match_header("user-agent", USER_AGENT)
            .match_header("cookie", Matcher::Missing)
            .with_header("set-cookie", "demo-cookie=1")
            .with_body("ok")
            .expect(2)
            .create();
        let http = login_http(&server.url());
        let url = format!("{}/repos/demo/demo-tool/releases/latest", server.url());
        assert!(http.carries(&url, Login::Allowed));
        assert!(!http.carries(&url, Login::Never));
        let want = LoginBody {
            body: "ok".into(),
            scoped: false,
        };
        assert_eq!(http.get_text_login(&url).unwrap(), want);
        assert_eq!(http.get_text_capped_login(&url, 10).unwrap(), want);
        latest.assert();
    }

    #[test]
    fn a_login_get_outside_the_allowed_origin_goes_bare() {
        let (mut here, mut other) = (mockito::Server::new(), mockito::Server::new());
        let elsewhere = other
            .mock("GET", "/x")
            .match_header("authorization", Matcher::Missing)
            .with_header("x-oauth-scopes", "repo")
            .with_body("bare")
            .expect(4)
            .create();
        // 사용자 정보가 든 주소에는 reqwest가 Basic 머리를 스스로 붙입니다. 그래서 토큰 머리가 없음만 봅니다.
        let with_user = here
            .mock("GET", "/x")
            .match_request(|r| {
                !r.header("authorization")
                    .iter()
                    .any(|v| v.as_bytes().starts_with(b"Bearer"))
            })
            .with_header("x-oauth-scopes", "repo")
            .with_body("bare")
            .expect(1)
            .create();
        let (login, plain) = (login_http(&here.url()), Http::new().unwrap());
        let away = format!("{}/x", other.url());
        let user = format!("http://demo-user@{}/x", here.host_with_port());
        assert!(!login.carries(&away, Login::Allowed) && !login.carries(&user, Login::Allowed));
        let got = [
            login.get_text_login(&away),
            login.get_text_capped_login(&away, 10),
            plain.get_text_login(&away),
            plain.get_text_capped_login(&away, 10),
            login.get_text_login(&user),
        ];
        // 토큰을 싣지 않은 요청의 응답에서는 권한 머리를 읽지 않습니다.
        for r in got {
            let want = LoginBody {
                body: "bare".into(),
                scoped: false,
            };
            assert_eq!(r.unwrap(), want);
        }
        // 토큰을 싣지 않고 보낼 때도 윗값은 get_text_capped의 것 그대로입니다.
        let big = other
            .mock("GET", "/big")
            .match_header("authorization", Matcher::Missing)
            .with_body("x".repeat(11))
            .expect(2)
            .create();
        let too_big = format!("{}/big", other.url());
        for http in [&login, &plain] {
            let r = http.get_text_capped_login(&too_big, 10);
            assert!(matches!(r, Err(NetError::TooLarge)), "{r:?}");
        }
        elsewhere.assert();
        with_user.assert();
        big.assert();
    }

    #[test]
    fn a_login_get_reports_whether_the_token_has_scopes() {
        let mut server = mockito::Server::new();
        let http = login_http(&server.url());
        // (경로, 응답의 x-oauth-scopes, 바라는 scoped)
        let cases: [(&str, Option<&str>, bool); 3] = [
            ("/none", None, false),
            ("/empty", Some(""), false),
            ("/some", Some("repo, read:org"), true),
        ];
        for (path, scopes, scoped) in cases {
            let mut mock = server
                .mock("GET", path)
                .match_header("authorization", BEARER)
                .with_body("ok")
                .expect(2);
            if let Some(scopes) = scopes {
                mock = mock.with_header("x-oauth-scopes", scopes);
            }
            let mock = mock.create();
            let url = format!("{}{path}", server.url());
            let want = LoginBody {
                body: "ok".into(),
                scoped,
            };
            assert_eq!(http.get_text_login(&url).unwrap(), want, "{path}");
            assert_eq!(
                http.get_text_capped_login(&url, 10).unwrap(),
                want,
                "{path}"
            );
            mock.assert();
        }
        // 모의 서버로 짓지 못하는 꼴은 머리 묶음으로 바로 봅니다. 빈칸뿐인 값은 빈 것이고, 글로 읽히지 않는 값은 있는 것이며,
        // 같은 머리가 거듭 오면 하나라도 값이 있을 때 있는 것입니다.
        let headers = |values: &[&[u8]]| {
            let mut map = reqwest::header::HeaderMap::new();
            for value in values {
                let value = reqwest::header::HeaderValue::from_bytes(value).unwrap();
                map.append("x-oauth-scopes", value);
            }
            map
        };
        assert!(!has_scopes(&headers(&[])));
        assert!(!has_scopes(&headers(&[b" \t "])));
        assert!(has_scopes(&headers(&[b"\xff"])));
        assert!(has_scopes(&headers(&[b"", b"repo"])));
        assert!(!has_scopes(&headers(&[b"", b" "])));
    }

    #[test]
    fn a_login_get_reads_statuses_like_a_plain_get() {
        type Got = Result<LoginBody, NetError>;
        // (경로, 상태, 응답의 머리, 두 함수의 결과가 맞아야 할 갈래)
        type Row = (
            &'static str,
            usize,
            Option<(&'static str, &'static str)>,
            fn(&Got) -> bool,
        );
        let cases: [Row; 5] = [
            ("/401", 401, None, |r| {
                matches!(r, Err(NetError::Status(401)))
            }),
            ("/403", 403, None, |r| {
                matches!(r, Err(NetError::Status(403)))
            }),
            ("/limited", 403, Some(("x-ratelimit-remaining", "0")), |r| {
                matches!(r, Err(NetError::RateLimited(_)))
            }),
            ("/429", 429, None, |r| {
                matches!(r, Err(NetError::RateLimited(_)))
            }),
            ("/404", 404, None, |r| matches!(r, Err(NetError::NotFound))),
        ];
        let mut server = mockito::Server::new();
        let http = login_http(&server.url());
        for (path, status, header, fits) in cases {
            let mut mock = server
                .mock("GET", path)
                .match_header("authorization", BEARER)
                .with_status(status)
                .expect(2);
            if let Some((name, value)) = header {
                mock = mock.with_header(name, value);
            }
            let mock = mock.create();
            let url = format!("{}{path}", server.url());
            for r in [
                http.get_text_login(&url),
                http.get_text_capped_login(&url, 10),
            ] {
                assert!(fits(&r), "{path}: {r:?}");
            }
            mock.assert();
        }
        // 윗값을 넘는 몸은 윗값이 있는 쪽에서만 거절합니다.
        let big = server
            .mock("GET", "/big")
            .match_header("authorization", BEARER)
            .with_body("x".repeat(11))
            .expect(2)
            .create();
        let url = format!("{}/big", server.url());
        assert_eq!(http.get_text_login(&url).unwrap().body.len(), 11);
        let r = http.get_text_capped_login(&url, 10);
        assert!(matches!(r, Err(NetError::TooLarge)), "{r:?}");
        big.assert();
    }

    #[test]
    fn the_login_request_marks_the_header_sensitive_and_keeps_the_token_out_of_the_url() {
        let http = Http::with_token(demo_token("demo-token-1")).unwrap();
        let side = http.login.as_ref().unwrap();
        let text = "https://api.github.com/repos/demo/demo-tool/releases/latest";
        // build()까지만 합니다. 보내지 않습니다.
        let request = login_request(side, judged(text, &side.origin).unwrap())
            .build()
            .unwrap();
        let value = request.headers().get("authorization").unwrap();
        assert_eq!(value.to_str().unwrap(), BEARER);
        assert!(value.is_sensitive());
        assert!(!format!("{value:?}").contains("demo-token-1"));
        assert_eq!(request.url().as_str(), text);
    }

    // 아래 일곱은 넘겨 보내기입니다(결정 9). 모의 서버 둘은 포트가 달라 서로 다른 곳입니다.
    #[test]
    fn a_login_get_redirected_to_another_port_stops_and_the_other_server_gets_nothing() {
        let (mut here, mut other) = (mockito::Server::new(), mockito::Server::new());
        assert_ne!(here.socket_address().port(), other.socket_address().port());
        // 다른 포트의 서버는 어떤 GET도 받지 않아야 합니다.
        let nothing = other.mock("GET", Matcher::Any).expect(0).create();
        let away = here
            .mock("GET", "/away")
            .match_header("authorization", BEARER)
            .with_status(302)
            .with_header("location", &format!("{}/b", other.url()))
            .expect(3)
            .create();
        // 같은 곳 안에서 한 번 따라간 뒤, 둘째 걸음에서 다른 포트로 넘깁니다.
        let hop = here
            .mock("GET", "/hop")
            .match_header("authorization", BEARER)
            .with_status(302)
            .with_header("location", &format!("{}/away", here.url()))
            .expect(1)
            .create();
        let http = login_http(&here.url());
        let url = format!("{}/away", here.url());
        for r in [
            http.get_text_login(&url),
            http.get_text_capped_login(&url, 10),
            http.get_text_login(&format!("{}/hop", here.url())),
        ] {
            assert!(matches!(r, Err(NetError::Status(302))), "{r:?}");
        }
        assert_eq!(NetError::Status(302).to_string(), "응답 오류 (302)");
        away.assert();
        hop.assert();
        nothing.assert();
    }

    #[test]
    fn a_login_get_follows_a_redirect_inside_the_allowed_origin_with_the_header() {
        let mut here = mockito::Server::new();
        let first = here
            .mock("GET", "/a")
            .match_header("authorization", BEARER)
            .with_status(302)
            .with_header("location", &format!("{}/b", here.url()))
            .expect(1)
            .create();
        // 둘째 요청에도 머리가 있습니다.
        let second = here
            .mock("GET", "/b")
            .match_header("authorization", BEARER)
            .with_body("ok")
            .expect(1)
            .create();
        let http = login_http(&here.url());
        let got = http.get_text_login(&format!("{}/a", here.url())).unwrap();
        assert_eq!(got.body, "ok");
        first.assert();
        second.assert();
    }

    #[test]
    fn a_redirect_to_the_allowed_origin_with_user_info_is_not_followed() {
        let mut here = mockito::Server::new();
        let first = here
            .mock("GET", "/a")
            .match_header("authorization", BEARER)
            .with_status(302)
            .with_header(
                "location",
                &format!("http://demo-user@{}/b", here.host_with_port()),
            )
            .expect(1)
            .create();
        let second = here.mock("GET", "/b").expect(0).create();
        let http = login_http(&here.url());
        let r = http.get_text_login(&format!("{}/a", here.url()));
        assert!(matches!(r, Err(NetError::Status(302))), "{r:?}");
        first.assert();
        second.assert();
    }

    #[test]
    fn an_endless_redirect_stops_after_ten_hops() {
        let mut here = mockito::Server::new();
        // 처음 1번과 따라간 10번입니다.
        let looping = here
            .mock("GET", "/loop")
            .match_header("authorization", BEARER)
            .with_status(302)
            .with_header("location", &format!("{}/loop", here.url()))
            .expect(11)
            .create();
        let http = login_http(&here.url());
        let r = http.get_text_login(&format!("{}/loop", here.url()));
        // 연결 오류가 아니라 마지막 3xx 응답입니다.
        assert!(matches!(r, Err(NetError::Status(302))), "{r:?}");
        looping.assert();
    }

    #[test]
    fn a_plain_get_still_follows_a_redirect_to_another_port() {
        let (mut here, mut other) = (mockito::Server::new(), mockito::Server::new());
        let first = here
            .mock("GET", "/a")
            .with_status(302)
            .with_header("location", &format!("{}/b", other.url()))
            .expect(2)
            .create();
        let second = other
            .mock("GET", "/b")
            .match_header("authorization", Matcher::Missing)
            .with_body("moved")
            .expect(2)
            .create();
        let url = format!("{}/a", here.url());
        for http in [Http::new().unwrap(), login_http(&here.url())] {
            assert_eq!(http.get_text(&url).unwrap(), "moved");
        }
        first.assert();
        second.assert();
    }

    // reqwest는 호스트와 포트가 같으면 스킴이 달라도 머리를 떼지 않으므로, 이 꼴은 정책만이 막습니다.
    #[test]
    fn a_redirect_that_changes_only_the_scheme_is_not_followed() {
        let mut here = mockito::Server::new();
        let first = here
            .mock("GET", "/a")
            .match_header("authorization", BEARER)
            .with_status(302)
            .with_header("location", &format!("https://{}/b", here.host_with_port()))
            .expect(1)
            .create();
        let http = login_http(&here.url());
        let r = http.get_text_login(&format!("{}/a", here.url()));
        // 연결 오류가 아닙니다. 따라갔다면 평문 포트에 TLS를 걸다 연결 오류가 됩니다.
        assert!(matches!(r, Err(NetError::Status(302))), "{r:?}");
        first.assert();
    }

    // 주소를 푸는 두 방법(Url과 http::Uri)이 이 글을 다르게 읽더라도 다른 서버로 요청이 나가지 않습니다.
    #[test]
    fn a_redirect_whose_location_reads_two_ways_reaches_no_other_server() {
        let (mut here, mut other) = (mockito::Server::new(), mockito::Server::new());
        assert_ne!(here.socket_address().port(), other.socket_address().port());
        let nothing = other.mock("GET", Matcher::Any).expect(0).create();
        // 역슬래시 하나가 든 글입니다.
        let location = format!(
            "http://{}\\@{}/b",
            here.host_with_port(),
            other.host_with_port()
        );
        let first = here
            .mock("GET", "/a")
            .match_header("authorization", BEARER)
            .with_status(302)
            .with_header("location", &location)
            .expect(1)
            .create();
        let http = login_http(&here.url());
        let r = http.get_text_login(&format!("{}/a", here.url()));
        assert!(r.is_err(), "{r:?}");
        first.assert();
        nothing.assert();
    }

    // 토큰을 꺼내는 곳과 머리를 붙이는 곳이 시험 밖에서 한 곳(login_request)뿐임을 글자로 붙잡습니다.
    // token.rs의 두 수(derive와 self.0)는 Token에 derive가 붙거나 토큰의 글을 읽는 곳이 하나 더 생기는 것을 붙잡습니다.
    // src 아래 모든 .rs의 `mod tests {` 앞에서 주석이 아닌 줄을 보고, 바늘이 든 줄마다 (src에서 본 길, 바늘)을 모읍니다.
    // 이 파일의 시험 밖 글에는 주석에도 아래 낱말들을 적지 않습니다.
    #[test]
    fn the_token_is_taken_out_and_attached_in_one_place() {
        let needles = [".bearer_auth(", "expose", "default_headers"];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut found, mut folders) = (Vec::new(), vec![src.clone()]);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") {
                    continue;
                }
                let shown = path
                    .strip_prefix(&src)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let text = std::fs::read_to_string(&path).unwrap();
                for line in text
                    .lines()
                    .take_while(|line| !line.contains("mod tests {"))
                    .filter(|line| !line.trim_start().starts_with("//"))
                {
                    for needle in needles {
                        if line.contains(needle) {
                            found.push((shown.clone(), needle));
                        }
                    }
                }
            }
        }
        found.sort();
        // 이 파일의 `mod tests {` 앞의 글입니다. 주석도 들어 있습니다.
        let text = std::fs::read_to_string(src.join("net/http.rs")).unwrap();
        let own = text.split("mod tests {").next().unwrap();
        assert_eq!(
            found,
            [
                ("net/http.rs".to_string(), ".bearer_auth("),
                ("net/http.rs".to_string(), "expose"),
                ("net/token.rs".to_string(), "expose"),
            ]
        );
        let token = std::fs::read_to_string(src.join("net/token.rs")).unwrap();
        let token = token.split("mod tests {").next().unwrap();
        assert_eq!(token.matches("derive(").count(), 1); // Unusable의 것
        assert_eq!(token.matches("self.0").count(), 1); // expose의 몸
        assert_eq!(own.matches("api.github.com").count(), 1);
        assert_eq!(own.matches("cfg!(test)").count(), 1); // 프록시를 끄는 한 곳뿐
        for word in [
            ":?}",
            "#?}",
            "dbg!(",
            "println!",
            "eprintln!",
            "env::var",
            "query",
        ] {
            assert!(!own.contains(word), "{word}");
        }
    }

    // (경로, 상태, 머리들, 기대하는 RateLimit)
    type Case = (
        &'static str,
        usize,
        &'static [(&'static str, &'static str)],
        Option<RateLimit>,
    );

    #[test]
    fn rate_limits_are_read_from_429_and_from_403_with_their_headers() {
        // 경로마다 (상태, 머리들) → 기대하는 RateLimit (None이면 Status(그 상태))
        let cases: [Case; 8] = [
            (
                "/a",
                403,
                &[
                    ("x-ratelimit-remaining", "0"),
                    ("x-ratelimit-reset", "1793664000"),
                ],
                Some(RateLimit {
                    retry_after: None,
                    reset_at: Some(1793664000),
                }),
            ),
            (
                "/b",
                429,
                &[("retry-after", "120")],
                Some(RateLimit {
                    retry_after: Some(120),
                    reset_at: None,
                }),
            ),
            (
                "/c",
                429,
                &[],
                Some(RateLimit {
                    retry_after: None,
                    reset_at: None,
                }),
            ),
            (
                "/d",
                403,
                &[("retry-after", "Wed, 21 Oct 2026 07:28:00 GMT")],
                Some(RateLimit {
                    retry_after: None,
                    reset_at: None,
                }),
            ),
            ("/e", 403, &[], None),
            ("/f", 403, &[("x-ratelimit-remaining", "5")], None),
            // 초로 된 retry-after와 x-ratelimit-reset이 함께 오면 둘 다 읽습니다. (어느 쪽을 쓸지는 Net이 정합니다)
            (
                "/g",
                403,
                &[("retry-after", "600"), ("x-ratelimit-reset", "1793664000")],
                Some(RateLimit {
                    retry_after: Some(600),
                    reset_at: Some(1793664000),
                }),
            ),
            (
                "/h",
                429,
                &[("x-ratelimit-reset", "1793664000")],
                Some(RateLimit {
                    retry_after: None,
                    reset_at: Some(1793664000),
                }),
            ),
        ];
        let mut server = mockito::Server::new();
        let http = Http::new().unwrap();
        for (path, status, headers, expected) in cases {
            let mut mock = server.mock("GET", path).with_status(status);
            for (name, value) in headers {
                mock = mock.with_header(*name, value);
            }
            mock.create();
            let r = http.get_text(&format!("{}{}", server.url(), path));
            match expected {
                Some(limit) => assert!(
                    matches!(&r, Err(NetError::RateLimited(l)) if *l == limit),
                    "{path}: {r:?}"
                ),
                None => assert!(matches!(r, Err(NetError::Status(403))), "{path}: {r:?}"),
            }
        }
        // post_json도 같은 규칙: 429 -> RateLimited
        server.mock("POST", "/p").with_status(429).create();
        let r = http.post_json(&format!("{}/p", server.url()), &json!({}));
        assert!(matches!(r, Err(NetError::RateLimited(_))), "{r:?}");
        assert_eq!(
            NetError::RateLimited(RateLimit {
                retry_after: None,
                reset_at: None
            })
            .to_string(),
            "요청 한도가 참"
        );
    }

    #[test]
    fn a_content_length_over_the_cap_is_refused() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/big")
            .with_body("x".repeat(11))
            .create();
        server.mock("GET", "/gone").with_status(404).create();
        let http = Http::new().unwrap();
        assert!(matches!(
            http.get_text_capped(&format!("{}/big", server.url()), 10),
            Err(NetError::TooLarge)
        ));
        assert!(matches!(
            http.get_text_capped(&format!("{}/gone", server.url()), 10),
            Err(NetError::NotFound)
        )); // 상태 풀이는 get_text와 같다
        assert_eq!(NetError::TooLarge.to_string(), "응답이 너무 큼");
    }

    // 아래 시험이 같은 시험 프로그램을 다시 실행해 이 시험만 돌립니다. 환경 변수가 없으면 아무것도 하지 않습니다.
    const CHILD: &str = "SYSTEM_OPS_TEST_PROXY_CHILD";

    #[test]
    fn child_of_proxy_test_reads_a_mock_server() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let mut server = mockito::Server::new();
        server.mock("GET", "/x").with_body("ok").create();
        let http = Http::new().unwrap();
        let url = format!("{}/x", server.url());
        assert_eq!(http.get_text(&url).unwrap(), "ok");
    }

    // 개발자 장비에 프록시 환경변수가 있어도 시험은 프록시로 요청을 보내지 않습니다.
    // 이 프로세스의 환경은 바꾸지 않고, 자식 프로세스에만 프록시 환경변수를 줍니다.
    #[test]
    fn tests_ignore_proxy_environment_variables() {
        let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", proxy.local_addr().unwrap());
        proxy.set_nonblocking(true).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "net::http::tests::child_of_proxy_test_reads_a_mock_server",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .env("HTTP_PROXY", &addr)
            .env("http_proxy", &addr)
            .env("ALL_PROXY", &addr)
            .env("all_proxy", &addr)
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "프록시 변수가 있을 때 모의 서버를 읽지 못했습니다: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        // 자식이 그 시험 하나를 정말 돌렸는지도 봅니다. 시험 프로그램은 이름에 맞는 시험이 없어도 성공으로 끝나므로,
        // 자식 시험의 이름이나 자리가 바뀌면 요청을 하나도 보내지 않고 위와 아래의 검사를 통과합니다.
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("test result: ok. 1 passed;"),
            "자식 프로세스가 시험을 하나 돌리지 않았습니다: {stdout}"
        );
        assert!(proxy.accept().is_err(), "요청이 프록시로 갔습니다");
    }
}
