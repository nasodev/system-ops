// 공개 정보 조회용 HTTP 클라이언트입니다. 인증 헤더·쿠키는 붙이지 않습니다.

use std::io::Read;
use std::time::Duration;

use anyhow::Context;
use reqwest::blocking::{Client, Response};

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

pub struct Http {
    client: Client,
}

impl Http {
    pub fn new() -> anyhow::Result<Http> {
        Http::build(Duration::from_secs(20))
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

    // timeout은 연결부터 본문을 다 읽을 때까지의 전체 제한 시간입니다.
    fn build(timeout: Duration) -> anyhow::Result<Http> {
        let client = Http::builder(timeout)
            .build()
            .context("HTTP 클라이언트를 만들 수 없습니다")?;
        Ok(Http { client })
    }

    pub fn get_text(&self, url: &str) -> Result<String, NetError> {
        read_body(self.client.get(url).send())
    }

    // get_text와 같지만 몸을 cap바이트까지만 받습니다. 상태 풀이는 get_text와 같습니다.
    // content-length가 cap을 넘으면 몸을 읽지 않고 TooLarge입니다. 길이를 알리지 않은 몸은 cap + 1바이트까지만
    // 읽어 cap을 넘으면 TooLarge입니다. 글은 UTF-8로 읽고 읽지 못하는 바이트는 바꿔 적습니다.
    pub fn get_text_capped(&self, url: &str, cap: usize) -> Result<String, NetError> {
        let response = checked(self.client.get(url).send())?;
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

    pub fn post_json(&self, url: &str, body: &serde_json::Value) -> Result<String, NetError> {
        read_body(self.client.post(url).json(body).send())
    }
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
    use mockito::Matcher;
    use serde_json::json;

    #[test]
    fn get_and_post_never_send_authorization() {
        let mut server = mockito::Server::new();
        let get = server
            .mock("GET", "/plain")
            .match_header("authorization", Matcher::Missing)
            .with_body("ok")
            .expect(1)
            .create();
        let post = server
            .mock("POST", "/plain")
            .match_header("authorization", Matcher::Missing)
            .with_body("ok")
            .expect(1)
            .create();
        let http = Http::new().unwrap();
        http.get_text(&format!("{}/plain", server.url())).unwrap();
        http.post_json(&format!("{}/plain", server.url()), &json!({}))
            .unwrap();
        get.assert();
        post.assert();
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
