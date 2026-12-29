// 화면의 `올리기` 단추가 부르는 길입니다. (POST /api/update)
// 고르기·거절·3일·다시 읽기·장비 잠금·기록은 update::start와 Started::finish가 하고, 여기서는 몸을 읽고
// 켜졌는지·오프라인인지·겹치는지를 본 뒤 줄 하나를 답으로 바꿉니다.
// 화면으로 가는 글은 src/update/line.rs가 지은 줄의 글뿐입니다. 프로그램이 찍은 글과 장비가 답한 날것은 싣지 않습니다.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedMutexGuard, oneshot};
use ts_rs::TS;

use super::api::{ApiError, check_in_progress, config_error_text, parse, scrub};
use super::{AppState, EdgeSource};
use crate::config::{Config, ConfigError, ItemKind};
use crate::manage::ManageError;
use crate::net::token;
use crate::update::line::Branch;
use crate::update::{self, Finished, StartError};

pub(super) const NOT_ENABLED: &str = "이 화면 서버에서는 올리기를 쓸 수 없습니다";
pub(super) const OFFLINE: &str = "오프라인으로 켠 화면 서버에서는 올리지 않습니다";
pub(super) const ALREADY_UPDATING: &str = "올리기가 이미 돌고 있습니다. 끝난 뒤에 다시 누르세요";
const NEED_BOTH: &str = "장비와 이름이 필요합니다";
const MARKER: &str = "올리지 못했습니다: 이 장비 표시 파일을 읽지 못했습니다";
pub(super) const INNER: &str = "올리지 못했습니다: 내부 오류";

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/update", post(update))
}

// 요청 본문입니다. 장비·종류·이름뿐이고, 모르는 칸이 있으면 400입니다. (버전·명령·미리 보기 같은 칸은 받지 않습니다)
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateBody {
    device: String,
    kind: ItemKind,
    name: String,
}

// 줄의 갈래입니다. 올림 / 올리지 않음 / 하지 못함 / 실패 / 결과를 모름. 그 밖의 낱말은 없습니다.
#[derive(Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum UpdateBranch {
    Done,
    Skipped,
    Blocked,
    Failed,
    Unknown,
}

// 200의 몸입니다. text는 줄의 `<장비> <이름>: ` 뒤의 글(Line::text)입니다.
#[derive(Serialize, TS)]
#[ts(export)]
pub struct UpdateResponse {
    pub branch: UpdateBranch,
    pub text: String,
}

// 일의 끝입니다. Ok(None)은 줄로 답하지 못한 안쪽 오류입니다.
type Verdict = Result<Option<UpdateResponse>, ApiError>;

// 받아들인 요청 하나입니다. 일하는 스레드로 옮겨 갑니다.
struct Job {
    state: AppState,
    edge: EdgeSource,
    body: UpdateBody,
}

async fn update(
    State(state): State<AppState>,
    body: Result<Json<UpdateBody>, JsonRejection>,
) -> Response {
    let (guard, job) = match accept(&state, body) {
        Ok(accepted) => accepted,
        Err(refused) => return refused.into_response(),
    };
    // 장비에 닿아 몇 분 걸릴 수 있는 일이라 별도 스레드에서 합니다(answer). 손잡이도 그 스레드로 옮겨,
    // 브라우저가 연결을 끊어도 일이 끝날 때까지 "올리는 중"으로 남게 합니다. (picker.rs와 같은 꼴)
    // 대상을 찾으면 200을 먼저 보내고 끝날 때까지 공백을 흘려, 브라우저가 몇 분짜리 요청을 끊지 않게 합니다(설계 7.5).
    answer(guard, state.update_gap, move |opened| {
        run(job, move || opened.tell())
    })
    .await
}

// 설계 7.3의 2~4번입니다. 이 차례가 답의 차례입니다. 통과하면 자물쇠의 손잡이와 일을 돌려줍니다.
fn accept(
    state: &AppState,
    body: Result<Json<UpdateBody>, JsonRejection>,
) -> Result<(OwnedMutexGuard<()>, Job), ApiError> {
    let body = parse(body)?;
    if body.device.trim().is_empty() || body.name.trim().is_empty() {
        return Err(ApiError::bad_request(NEED_BOTH));
    }
    let Some(edge) = state.update_edge.clone() else {
        return Err(ApiError::new(StatusCode::NOT_IMPLEMENTED, NOT_ENABLED));
    };
    if state.offline {
        return Err(ApiError::new(StatusCode::CONFLICT, OFFLINE));
    }
    let guard = Arc::clone(&state.updating)
        .try_lock_owned()
        .map_err(|_| ApiError::new(StatusCode::CONFLICT, ALREADY_UPDATING))?;
    // 점검 잠금은 쥐지 않고 보기만 합니다. 쥐어져 있으면 손잡이를 버리고 거절합니다.
    if check_in_progress(state) {
        return Err(ApiError::busy());
    }
    Ok((
        guard,
        Job {
            state: state.clone(),
            edge,
            body,
        },
    ))
}

// 설계 7.3의 5번부터입니다. 명령과 같은 함수를 부릅니다. 6번(대상 찾기)을 지나면 opened를 한 번 부릅니다.
// 읽는 법은 부를 때마다 설정 파일을 읽습니다(보내기 직전의 다시 읽기가 바뀐 설정을 봅니다).
fn run(job: Job, opened: impl FnOnce()) -> Verdict {
    let Job { state, edge, body } = job;
    let edge = edge();
    let token_file = token::beside(&state.config_path);
    let load = || Config::load_telling(&state.config_path);
    let env = update::Env {
        load: &load,
        edge: &edge,
        data_dir: &state.data_dir,
        token_file: &token_file,
        now: Utc::now(),
    };
    // 명령은 장비 이름의 앞뒤 공백을 떼고 찾지만, 이 길은 글자 그대로 견줍니다(확인 창의 장비 = 올라가는 장비).
    // 설정의 500이 404보다 먼저이도록 start 뒤에 보고, 다르면 등록하지 않은 장비의 404로 끝냅니다(started는 버립니다).
    let padded = (body.device != body.device.trim()).then(|| body.device.clone());
    let request = update::Request::screen(body.device, body.kind, body.name);
    let started = update::start(request, env).map_err(|error| refusal(&state, error))?;
    if let Some(device) = padded {
        let missing = StartError::NotFound(ManageError::DeviceNotFound(device).into());
        return Err(refusal(&state, missing));
    }
    opened();
    Ok(answer_of(started.finish()))
}

// 대상을 찾기 전에 멈춘 까닭을 답으로 바꿉니다. 경로는 가리고, 설정을 읽지 못한 글은 load_config의 것 그대로입니다.
fn refusal(state: &AppState, error: StartError) -> ApiError {
    match error {
        StartError::NotFound(e) => {
            ApiError::new(StatusCode::NOT_FOUND, scrub(state, &format!("{e:#}"), &[]))
        }
        StartError::Marker => ApiError::internal(MARKER),
        StartError::Config(e) => match e.downcast_ref::<ConfigError>() {
            Some(check) => ApiError::internal(format!("올리지 못했습니다: {check}")),
            None => ApiError::internal(config_error_text(&state.home, &e)),
        },
        StartError::NoThisDevice => ApiError::internal(INNER),
        StartError::Mark(text) => ApiError::internal(format!("올리지 못했습니다: {text}")),
    }
}

// 줄 하나를 답으로 바꿉니다. 안쪽 오류, 줄이 하나가 아닌 것, 미리 보기의 줄은 답이 아닙니다(None = 안쪽 오류).
fn answer_of(finished: Finished) -> Option<UpdateResponse> {
    if finished.error.is_some() {
        return None;
    }
    let [line] = finished.lines.as_slice() else {
        return None;
    };
    let branch = match line.branch() {
        Branch::Done => UpdateBranch::Done,
        Branch::Skipped => UpdateBranch::Skipped,
        Branch::Blocked => UpdateBranch::Blocked,
        Branch::Failed => UpdateBranch::Failed,
        Branch::Unknown => UpdateBranch::Unknown,
        Branch::Planned => return None,
    };
    Some(UpdateResponse {
        branch,
        text: line.text(),
    })
}

/// 6번(대상 찾기)을 지났다고 처리기에 알리는 손잡이입니다.
struct Opened(oneshot::Sender<()>);

impl Opened {
    // 처리기가 이미 사라졌어도(끊긴 요청) 오류가 아닙니다. 일은 끝까지 갑니다.
    fn tell(self) {
        let _ = self.0.send(());
    }
}

// 일을 띄우고, 6번을 지났다는 알림이 오면 200의 머리글과 흘리는 몸으로 답합니다.
// 알림 없이 끝나면(6번 전의 거절) 공백 없는 그 오류의 응답입니다.
// 손잡이는 일 안에서 쥡니다. 요청이 끊겨도 일이 끝나야 풀리고, 결과가 보이기 전에 풀립니다. panic해도 풀립니다.
async fn answer<W>(guard: OwnedMutexGuard<()>, gap: Duration, work: W) -> Response
where
    W: FnOnce(Opened) -> Verdict + Send + 'static,
{
    let (opened_tx, opened_rx) = oneshot::channel::<()>();
    let (done_tx, done_rx) = oneshot::channel::<Verdict>();
    tokio::task::spawn_blocking(move || {
        // 손잡이는 이 블록과 함께 버려집니다. 결과는 그 뒤에만 보낼 수 있습니다(panic해도 손잡이가 먼저 풀립니다).
        let verdict = {
            let _guard = guard;
            work(Opened(opened_tx))
        };
        let _ = done_tx.send(verdict);
    });
    match opened_rx.await {
        Ok(()) => (
            [(header::CONTENT_TYPE, "application/json")],
            flowing(gap, done_rx),
        )
            .into_response(),
        Err(_) => match done_rx.await {
            Ok(Err(refused)) => refused.into_response(),
            _ => ApiError::internal(INNER).into_response(),
        },
    }
}

// 끝날 때까지 간격마다 공백 한 글자를 흘리고, 끝나면 조각 하나로 맺습니다. 첫 간격은 몸이 처음 읽힐 때부터 잽니다.
fn flowing(gap: Duration, done: oneshot::Receiver<Verdict>) -> Body {
    Body::from_stream(futures_util::stream::unfold(
        Some(done),
        move |state| async move {
            let mut done = state?;
            tokio::select! {
                biased;
                verdict = &mut done => Some((Ok::<Bytes, Infallible>(last_words(verdict)), None)),
                () = tokio::time::sleep(gap) => Some((Ok(Bytes::from_static(b" ")), Some(done))),
            }
        },
    ))
}

// 흘리는 몸의 끝 조각입니다. 답이 있으면 그 JSON이고, 그 밖(줄로 답하지 못함, 머리글 뒤의 오류,
// 일이 결과 없이 사라짐)은 오류의 꼴(json_error와 같은 몸)입니다. 안쪽 오류의 글은 싣지 않습니다.
fn last_words(verdict: Result<Verdict, oneshot::error::RecvError>) -> Bytes {
    let inner = || Bytes::from(serde_json::json!({ "error": INNER }).to_string());
    // to_vec의 오류는 들여다보지 않고 안쪽 오류의 몸으로 바꿉니다. UpdateResponse는 열거형 하나와 String 하나라 실패할 수 없습니다.
    match verdict {
        Ok(Ok(Some(answer))) => serde_json::to_vec(&answer).map_or_else(|_| inner(), Bytes::from),
        _ => inner(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::sync::mpsc;
    use std::time::Duration;

    use anyhow::anyhow;
    use axum::body::{Body, HttpBody};
    use axum::http::{Method, Request};
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::super::testing::{PORT, TOKEN, armed};
    use super::super::{UPDATE_GAP, router};
    use super::*;
    use crate::check::check_running;
    use crate::devices::MarkState;
    use crate::report::DeviceReason;
    use crate::update::line::{Blocked, Failure, Line, Note, Skip, What};
    use crate::update::testing::{Rig, item_at};

    const RELEASES: &str = r#"[{"tag_name":"v2.1.98","published_at":"2026-12-13T00:00:00Z","prerelease":false,"draft":false}]"#;
    const LONG: Duration = Duration::from_secs(30);

    // 나온 날 목록을 답하는 가짜 조회입니다. 127.0.0.1의 빈 포트에서 듣고 어떤 길이든 같은 JSON을 답합니다.
    // held()로 지으면 첫 요청을 받았다고 알린 뒤 open()까지 답을 미룹니다(고르기와 다시 읽기 사이에 시험이 끼어드는 자리).
    struct Dates {
        url: String,
        asked: mpsc::Receiver<()>,
        gate: Option<mpsc::Sender<()>>,
    }

    impl Dates {
        fn start(held: bool) -> Dates {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let (asked_tx, asked) = mpsc::channel();
            let (gate, gate_rx) = mpsc::channel::<()>();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let (mut seen, mut byte) = (Vec::new(), [0u8; 1]);
                    while !seen.ends_with(b"\r\n\r\n")
                        && stream.read(&mut byte).is_ok_and(|n| n == 1)
                    {
                        seen.push(byte[0]);
                    }
                    let _ = asked_tx.send(());
                    // 손잡이가 살아 있는 동안에는 여기서 멈춘다. 버려지면 곧바로 지나간다.
                    let _ = gate_rx.recv();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{RELEASES}",
                        RELEASES.len()
                    );
                }
            });
            Dates {
                url,
                asked,
                gate: held.then_some(gate),
            }
        }

        fn serve() -> Dates {
            Dates::start(false)
        }

        fn held() -> Dates {
            Dates::start(true)
        }

        fn wait_asked(&self) {
            self.asked
                .recv_timeout(LONG)
                .expect("조회가 오지 않았습니다");
        }

        fn open(&mut self) {
            self.gate = None;
        }
    }

    // 끝없이 기다리는 대신 떨어지게 하는 윗값입니다(기다리는 시간이 아니다).
    async fn soon<T>(what: impl Future<Output = T>) -> T {
        tokio::time::timeout(LONG, what)
            .await
            .expect("기다려도 끝나지 않았습니다")
    }

    fn request_of(path: &str, body: &str) -> Request<Body> {
        Request::builder()
            .method(Method::POST)
            .uri(path)
            .header("host", format!("127.0.0.1:{PORT}"))
            .header("x-system-ops-token", TOKEN)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    // request_of와 같은 머리글의 GET 요청이다(몸 없음).
    fn get_of(path: &str) -> Request<Body> {
        Request::builder()
            .method(Method::GET)
            .uri(path)
            .header("host", format!("127.0.0.1:{PORT}"))
            .header("x-system-ops-token", TOKEN)
            .header("content-type", "application/json")
            .body(Body::empty())
            .unwrap()
    }

    async fn post(state: &AppState, body: &str) -> (StatusCode, Vec<u8>) {
        post_at(state, "/api/update", body).await
    }

    // post와 같되 길을 받는다(주소 뒤의 물음을 붙여 보낼 때).
    async fn post_at(state: &AppState, path: &str, body: &str) -> (StatusCode, Vec<u8>) {
        let response = soon(router(state.clone()).oneshot(request_of(path, body)))
            .await
            .unwrap();
        let status = response.status();
        let bytes = soon(response.into_body().collect())
            .await
            .unwrap()
            .to_bytes();
        (status, bytes.to_vec())
    }

    // 같은 라우터로 다른 길을 부른다(장비 고치기, 상태). 몸이 없으면 빈 몸이다.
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
        let response = soon(router(state.clone()).oneshot(builder.body(body).unwrap()))
            .await
            .unwrap();
        let status = response.status();
        let bytes = soon(response.into_body().collect())
            .await
            .unwrap()
            .to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    fn json_of(bytes: &[u8]) -> Value {
        serde_json::from_slice(bytes).unwrap()
    }

    fn body_for(device: &str, kind: &str, name: &str) -> String {
        json!({ "device": device, "kind": kind, "name": name }).to_string()
    }

    // demo 설정과 이 장비(demo-book)의 가짜 Claude 2.1.97. 조회는 닫힌 포트다.
    fn book() -> Rig {
        let rig = Rig::new();
        rig.demo();
        rig.claude("2.1.97");
        rig
    }

    // 조회가 답하는 demo 설정. 2.1.98이 올릴 버전이다.
    fn book_with(dates: &Dates) -> Rig {
        let rig = Rig::new();
        rig.demo_at(&dates.url);
        rig.claude("2.1.97");
        rig
    }

    // 가짜 프로그램도 가짜 ssh도 한 번도 불리지 않았다.
    fn untouched(rig: &Rig) -> bool {
        rig.args().is_empty() && rig.ssh_calls().is_empty()
    }

    fn installs(rig: &Rig) -> usize {
        rig.args()
            .iter()
            .filter(|line| line.starts_with("install"))
            .count()
    }

    #[tokio::test]
    async fn a_body_that_cannot_be_read_is_400_and_nothing_runs() {
        let rig = book();
        let state = armed(&rig);
        for body in [
            "not json",
            r#"{"kind":"program","name":"claude"}"#,
            r#"{"device":"demo-book","name":"claude"}"#,
            r#"{"device":"demo-book","kind":"program"}"#,
            r#"{"device":"demo-book","kind":"program","name":"claude","version":"2.1.98"}"#,
            r#"{"device":"demo-book","kind":"program","name":"claude","command":"demo"}"#,
            r#"{"device":"demo-book","kind":"program","name":"claude","dryRun":true}"#,
            r#"{"device":"demo-book","kind":"program","name":"claude","offline":true}"#,
            r#"{"device":"demo-book","kind":"daemon","name":"claude"}"#,
        ] {
            let (status, bytes) = post(&state, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(
                json_of(&bytes),
                json!({ "error": "요청 형식이 맞지 않습니다" }),
                "{body}"
            );
        }
        assert!(untouched(&rig));
    }

    #[tokio::test]
    async fn an_empty_device_or_name_is_400_and_never_means_this_device() {
        let rig = book();
        let state = armed(&rig);
        for body in [
            body_for("", "program", "claude"),
            body_for("  ", "program", "claude"),
            body_for("demo-book", "program", ""),
            body_for("demo-book", "program", "  "),
        ] {
            let (status, bytes) = post(&state, &body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(
                json_of(&bytes),
                json!({ "error": "장비와 이름이 필요합니다" }),
                "{body}"
            );
        }
        assert!(untouched(&rig));
    }

    #[tokio::test]
    async fn the_query_is_not_read() {
        let rig = book();
        let state = armed(&rig);
        // 물음은 이 장비의 올려도 됨인 claude를 가리키지만, 몸은 demo-mini의 올려도 됨이 아닌 gh를 가리킨다.
        let (status, bytes) = post_at(
            &state,
            "/api/update?device=demo-book&name=claude&dryRun=true",
            &body_for("demo-mini", "program", "gh"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json_of(&bytes),
            json!({ "branch": "skipped", "text": "올리지 않음 (올려도 됨이 아님)" })
        );
        assert!(untouched(&rig));
    }

    #[tokio::test]
    async fn a_server_without_updating_is_501() {
        let rig = book();
        let mut state = armed(&rig);
        state.update_edge = None;
        let (status, bytes) = post(&state, &body_for("demo-book", "program", "claude")).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(
            json_of(&bytes),
            json!({ "error": "이 화면 서버에서는 올리기를 쓸 수 없습니다" })
        );
        assert!(untouched(&rig));
    }

    #[tokio::test]
    async fn an_offline_server_is_409() {
        let rig = book();
        let mut state = armed(&rig);
        state.offline = true;
        let (status, bytes) = post(&state, &body_for("demo-book", "program", "claude")).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json_of(&bytes),
            json!({ "error": "오프라인으로 켠 화면 서버에서는 올리지 않습니다" })
        );
        assert!(untouched(&rig));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_second_press_while_one_runs_is_409() {
        let dates = Dates::serve();
        let rig = book_with(&dates);
        rig.knob("fq-hold");
        let state = armed(&rig);
        let body = body_for("demo-book", "program", "claude");
        let first = tokio::spawn({
            let (state, body) = (state.clone(), body.clone());
            async move { post(&state, &body).await }
        });
        rig.wait_for("fq-started");
        let (status, bytes) = post(&state, &body).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json_of(&bytes),
            json!({ "error": "올리기가 이미 돌고 있습니다. 끝난 뒤에 다시 누르세요" })
        );
        rig.release("fq-hold");
        let (status, bytes) = first.await.unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json_of(&bytes),
            json!({ "branch": "done", "text": "2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)" })
        );
        assert_eq!(installs(&rig), 1);
    }

    #[tokio::test]
    async fn a_running_check_is_409_with_the_check_text() {
        let rig = book();
        let state = armed(&rig);
        let body = body_for("demo-book", "program", "claude");
        // 이 서버의 점검이 도는 동안입니다.
        let checking = Arc::clone(&state.checking).lock_owned().await;
        let (status, bytes) = post(&state, &body).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json_of(&bytes), json!({ "error": "이미 점검 중입니다" }));
        drop(checking);
        // 다른 프로세스의 점검(과 항목·장비를 고치는 길)이 점검 잠금 파일을 쥔 동안입니다.
        // 같은 프로세스여도 따로 연 파일의 잠금은 서로 막습니다.
        std::fs::create_dir_all(rig.data_dir()).unwrap();
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(rig.data_dir().join("check.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let (status, bytes) = post(&state, &body).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json_of(&bytes), json!({ "error": "이미 점검 중입니다" }));
        drop(lock);
        // 거절한 뒤에는 올리기 자물쇠가 비어 있습니다.
        assert!(state.updating.try_lock().is_ok());
        assert!(untouched(&rig));
    }

    // 올리기가 켜진 서버에서도 점검은 올리는 길에 닿지 않는다: 프로그램도 ssh도 불리지 않고 기록도 없다.
    #[tokio::test]
    async fn a_check_on_an_armed_server_runs_nothing_of_the_update() {
        let rig = book();
        let state = armed(&rig);
        let (status, _) = call(
            &state,
            Method::POST,
            "/api/check",
            Some(r#"{"offline":true}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(untouched(&rig));
        assert!(rig.log().is_empty());
    }

    #[tokio::test]
    async fn the_refusals_come_in_the_order_of_the_design() {
        let rig = book();
        let good = body_for("demo-book", "program", "claude");
        // 400이 501보다, 501이 오프라인의 409보다 먼저다.
        let mut state = armed(&rig);
        state.update_edge = None;
        state.offline = true;
        assert_eq!(post(&state, "not json").await.0, StatusCode::BAD_REQUEST);
        assert_eq!(
            post(&state, &body_for("", "program", "claude")).await.0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(post(&state, &good).await.0, StatusCode::NOT_IMPLEMENTED);
        // 오프라인의 409가 올리기의 409보다 먼저다.
        let mut state = armed(&rig);
        state.offline = true;
        let updating = Arc::clone(&state.updating).lock_owned().await;
        let (status, bytes) = post(&state, &good).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json_of(&bytes)["error"],
            "오프라인으로 켠 화면 서버에서는 올리지 않습니다"
        );
        // 올리기의 409가 점검의 409보다 먼저다.
        state.offline = false;
        let checking = Arc::clone(&state.checking).lock_owned().await;
        let (_, bytes) = post(&state, &good).await;
        assert_eq!(
            json_of(&bytes)["error"],
            "올리기가 이미 돌고 있습니다. 끝난 뒤에 다시 누르세요"
        );
        // 점검의 409가 설정의 500보다 먼저다.
        drop(updating);
        std::fs::write(rig.cfg_path(), "demo = [").unwrap();
        let (status, bytes) = post(&state, &good).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json_of(&bytes)["error"], "이미 점검 중입니다");
        // 설정의 500이 없는 장비의 404보다 먼저다.
        drop(checking);
        let (status, _) = post(&state, &body_for("demo-none", "program", "claude")).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(untouched(&rig));
    }

    #[tokio::test]
    async fn an_unknown_device_or_item_is_404() {
        let rig = book();
        let state = armed(&rig);
        let (status, bytes) = post(&state, &body_for("demo-none", "program", "claude")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(
            json_of(&bytes),
            json!({ "error": "장비를 찾을 수 없습니다: demo-none" })
        );
        let (status, bytes) = post(&state, &body_for("demo-mini", "program", "demo-none")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let error = json_of(&bytes)["error"].as_str().unwrap().to_string();
        assert!(
            error.starts_with("장비 항목을 찾을 수 없습니다: "),
            "{error}"
        );
        assert!(untouched(&rig));
    }

    // 장비 이름은 글자 그대로 견줍니다. 앞뒤 공백이나 대소문자가 다르면 등록한 장비라도 404이고 글은 보낸 값 그대로입니다.
    #[tokio::test]
    async fn a_device_name_is_compared_to_the_letter() {
        let rig = book();
        let state = armed(&rig);
        for (device, text) in [
            (" demo-book", "장비를 찾을 수 없습니다:  demo-book"),
            ("demo-book ", "장비를 찾을 수 없습니다: demo-book "),
        ] {
            let (status, bytes) = post(&state, &body_for(device, "program", "claude")).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{device:?}");
            assert_eq!(json_of(&bytes), json!({ "error": text }), "{device:?}");
        }
        let (status, _) = post(&state, &body_for("Demo-Book", "program", "claude")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(untouched(&rig));
        assert!(state.updating.try_lock().is_ok());
    }

    // 설정의 500이 공백이 붙은 장비 이름의 404보다 먼저다.
    #[tokio::test]
    async fn a_padded_device_name_with_a_config_that_cannot_be_read_is_500() {
        let rig = book();
        let state = armed(&rig);
        std::fs::write(rig.cfg_path(), "demo = [").unwrap();
        let (status, bytes) = post(&state, &body_for(" demo-book ", "program", "claude")).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            json_of(&bytes),
            json!({ "error": "설정 파일을 읽지 못했습니다" })
        );
        assert!(untouched(&rig));
    }

    #[tokio::test]
    async fn a_config_that_cannot_be_read_is_500_with_the_load_text() {
        let rig = book();
        let state = armed(&rig);
        std::fs::write(rig.cfg_path(), "demo = [").unwrap();
        let (status, bytes) = post(&state, &body_for("demo-book", "program", "claude")).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        // 앞 글 없이 load_config의 글 그대로다.
        assert_eq!(
            json_of(&bytes),
            json!({ "error": "설정 파일을 읽지 못했습니다" })
        );
        assert!(untouched(&rig));
    }

    #[tokio::test]
    async fn a_config_that_fails_the_check_is_500_with_the_check_text() {
        let rig = book();
        let state = armed(&rig);
        let mut text = std::fs::read_to_string(rig.cfg_path()).unwrap();
        text.push_str("\n[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"personal\"\n");
        std::fs::write(rig.cfg_path(), text).unwrap();
        let (status, bytes) = post(&state, &body_for("demo-book", "program", "claude")).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            json_of(&bytes),
            json!({ "error": "올리지 못했습니다: 장비 이름이 중복됩니다: demo-mini" })
        );
        assert!(untouched(&rig));
    }

    #[tokio::test]
    async fn an_unreadable_marker_is_500_without_a_path_and_nothing_runs() {
        let rig = book();
        let state = armed(&rig);
        rig.marker_dir();
        let (status, bytes) = post(&state, &body_for("demo-book", "program", "claude")).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            json_of(&bytes),
            json!({ "error": "올리지 못했습니다: 이 장비 표시 파일을 읽지 못했습니다" })
        );
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains(rig.root.to_str().unwrap()), "{text}");
        assert!(untouched(&rig));
    }

    #[tokio::test]
    async fn a_missing_marker_is_not_that_500() {
        let rig = book();
        let state = armed(&rig);
        rig.mark(None);
        rig.remote("demo-mini-alias").claude("2.1.97");
        let (status, bytes) = post(&state, &body_for("demo-mini", "program", "claude")).await;
        // 다른 장비의 항목은 그대로 간다. 조회가 닫혀 있어 나온 날을 읽지 못한다.
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json_of(&bytes),
            json!({ "branch": "blocked", "text": "하지 못함 (나온 날을 읽지 못함)" })
        );
    }

    const NOT_BOUND: [MarkState; 3] = [
        MarkState::Unbound,
        MarkState::Mismatch,
        MarkState::Unverified,
    ];

    // 묶인 표시를 그 상태로 바꾼다: 묶음 파일을 지운다, 기계의 값이 다르다, 기계의 값을 읽지 못한다
    fn spoil(rig: &Rig, state: MarkState) {
        match state {
            MarkState::Unbound => {
                std::fs::remove_file(crate::devices::bound_path(&rig.cfg_path())).unwrap()
            }
            MarkState::Mismatch => {
                crate::machine::testing::set(&rig.cfg_path(), Some(crate::machine::testing::OTHER))
            }
            MarkState::Unverified => crate::machine::testing::set(&rig.cfg_path(), None),
            MarkState::Absent | MarkState::Bound => {
                unreachable!("묶임이 아닌 세 상태만 받습니다")
            }
        }
    }

    #[tokio::test]
    async fn the_screen_update_answers_500_with_the_fixed_text() {
        for state in NOT_BOUND {
            for device in ["demo-book", "demo-mini"] {
                let rig = book();
                let state_of_app = armed(&rig);
                rig.remote("demo-mini-alias").claude("2.1.97");
                spoil(&rig, state);
                let (status, bytes) =
                    post(&state_of_app, &body_for(device, "program", "claude")).await;
                assert_eq!(
                    (status, json_of(&bytes)),
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({ "error": format!("올리지 못했습니다: {}", state.text().unwrap()) })
                    ),
                    "{state:?} {device}"
                );
                assert!(untouched(&rig), "{state:?} {device}");
            }
        }
    }

    #[tokio::test]
    async fn the_screen_update_works_when_bound_and_without_a_marker() {
        // 묶임: 지금처럼 올린다.
        let dates = Dates::serve();
        let rig = book_with(&dates);
        let state = armed(&rig);
        let (status, bytes) = post(&state, &body_for("demo-book", "program", "claude")).await;
        assert_eq!(
            (status, json_of(&bytes), installs(&rig)),
            (
                StatusCode::OK,
                json!({ "branch": "done", "text": "2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)" }),
                1
            )
        );
        // 없음: 지금처럼 다른 장비의 항목은 간다(조회가 닫혀 있어 나온 날을 읽지 못한다).
        let rig = book();
        let state = armed(&rig);
        rig.mark(None);
        rig.remote("demo-mini-alias").claude("2.1.97");
        let (status, bytes) = post(&state, &body_for("demo-mini", "program", "claude")).await;
        assert_eq!(
            (status, json_of(&bytes)),
            (
                StatusCode::OK,
                json!({ "branch": "blocked", "text": "하지 못함 (나온 날을 읽지 못함)" })
            )
        );
    }

    #[tokio::test]
    async fn the_screen_route_ignores_the_record() {
        use crate::update::attempts::{self, Attempt, End};
        let dates = Dates::serve();
        let rig = book_with(&dates);
        let state = armed(&rig);
        // --allowed라면 쉴 기록
        let resting = Attempt {
            device: "demo-book".into(),
            name: "claude".into(),
            to: "2.1.98".into(),
            started: chrono::Utc::now(),
            end: Some(End::Failed),
            exception: false,
        };
        attempts::change(&rig.data_dir(), std::time::Duration::ZERO, |all| {
            all.push(resting)
        })
        .unwrap();
        let before = std::fs::read(rig.data_dir().join(attempts::FILE)).unwrap();
        let (status, bytes) = post(&state, &body_for("demo-book", "program", "claude")).await;
        assert_eq!(
            (status, json_of(&bytes), installs(&rig)),
            (
                StatusCode::OK,
                json!({ "branch": "done", "text": "2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)" }),
                1
            )
        );
        // 화면의 올리기는 기록을 읽지도 쓰지도 않는다.
        assert_eq!(
            std::fs::read(rig.data_dir().join(attempts::FILE)).unwrap(),
            before
        );
    }

    #[tokio::test]
    async fn refusals_before_connecting_are_200_and_call_nothing() {
        let rig = book();
        let state = armed(&rig);
        for (device, kind, name, text) in [
            (
                "demo-mini",
                "tool",
                "demo-tool",
                "올리지 않음 (아직 올리지 못하는 종류)",
            ),
            (
                "demo-mini",
                "program",
                "gh",
                "올리지 않음 (올려도 됨이 아님)",
            ),
            ("demo-legacy", "program", "node", "올리지 않음 (회사 서버)"),
            (
                "demo-old",
                "program",
                "claude",
                "올리지 않음 (회사 서버와 같은 ssh 별칭)",
            ),
            (
                "demo-bare",
                "program",
                "claude",
                "올리지 않음 (ssh 별칭 없음)",
            ),
        ] {
            let (status, bytes) = post(&state, &body_for(device, kind, name)).await;
            assert_eq!(status, StatusCode::OK, "{device} {name}");
            assert_eq!(bytes.first(), Some(&b'{'), "{device} {name}");
            assert_eq!(
                json_of(&bytes),
                json!({ "branch": "skipped", "text": text }),
                "{device} {name}"
            );
        }
        assert!(untouched(&rig));
        assert!(state.updating.try_lock().is_ok());
    }

    #[tokio::test]
    async fn an_item_edited_through_the_api_goes_back_to_notify_and_is_not_updated() {
        let rig = book();
        rig.remote("demo-mini-alias").claude("2.1.97");
        let state = armed(&rig);
        let body = body_for("demo-mini", "program", "claude");
        let notify = json!({ "branch": "skipped", "text": "올리지 않음 (올려도 됨이 아님)" });
        // ssh 별칭을 고치면 그 장비의 올려도 됨이 꺼진다.
        let (status, saved) = call(
            &state,
            Method::PUT,
            "/api/devices/demo-mini",
            Some(r#"{"ssh":"demo-mini-new"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        let (status, bytes) = post(&state, &body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json_of(&bytes), notify);
        // 올려도 됨을 다시 켜고 구분을 고쳐도 같다.
        rig.edit(|c| {
            let at = item_at(c, "demo-mini", "claude");
            c.items[at].update = Some("allow".to_string());
        });
        let (status, saved) = call(
            &state,
            Method::PUT,
            "/api/devices/demo-mini",
            Some(r#"{"scope":"company"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        let (status, bytes) = post(&state, &body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json_of(&bytes), notify);
        assert!(rig.ssh_calls().is_empty());
    }

    #[tokio::test]
    async fn an_allowed_program_on_this_device_is_updated_and_logged_as_the_screen() {
        let dates = Dates::serve();
        let rig = book_with(&dates);
        let state = armed(&rig);
        let (status, bytes) = post(&state, &body_for("demo-book", "program", "claude")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json_of(&bytes),
            json!({ "branch": "done", "text": "2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)" })
        );
        assert_eq!(installs(&rig), 1);
        assert!(rig.ssh_calls().is_empty());
        // 기록의 시작 줄의 길 칸이 화면의 길(s)이다.
        let log = rig.log();
        assert_eq!(log[0].split(' ').nth(4), Some("s"), "{log:?}");
    }

    #[tokio::test]
    async fn a_failed_upgrade_never_carries_what_the_program_said() {
        let dates = Dates::serve();
        let rig = book_with(&dates);
        rig.knob("fq-fail");
        let state = armed(&rig);
        let (status, bytes) = post(&state, &body_for("demo-book", "program", "claude")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json_of(&bytes),
            json!({ "branch": "failed", "text": "실패 (종료 코드 7)" })
        );
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("demo error line"), "{text}");
        assert!(!text.contains("demo failure text"), "{text}");
    }

    #[tokio::test]
    async fn an_unreachable_device_is_a_blocked_line() {
        let rig = book();
        rig.remote("demo-mini-alias").knob("fq-ssh-down");
        let state = armed(&rig);
        let (status, bytes) = post(&state, &body_for("demo-mini", "program", "claude")).await;
        assert_eq!(status, StatusCode::OK);
        let answer = json_of(&bytes);
        assert_eq!(answer["branch"], "blocked", "{answer}");
        assert!(
            answer["text"]
                .as_str()
                .unwrap()
                .starts_with("닿지 못했습니다 ("),
            "{answer}"
        );
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("Connection refused"), "{text}");
    }

    // 프로그램이 찍은 글과 가짜 ssh가 찍은 글은 어떤 답에도 실리지 않는다(설계 7.9. 화면의 길은 터미널이 아니다).
    #[tokio::test]
    async fn no_answer_carries_what_the_program_or_ssh_said() {
        const SAID: [&str; 4] = [
            "demo chatter",
            "demo failure text",
            "demo error line",
            "Connection refused",
        ];
        let dates = Dates::serve();
        // (준비, 장비, 기대하는 갈래). 이 장비는 /bin/sh -s로, demo-mini는 가짜 ssh로 간다.
        type Prepare = fn(&Rig);
        let cases: [(Prepare, &str, &str); 4] = [
            (|rig| rig.knob("fq-chatty"), "demo-book", "done"),
            (|rig| rig.knob("fq-fail"), "demo-book", "failed"),
            (
                |rig| {
                    let remote = rig.remote("demo-mini-alias");
                    remote.claude("2.1.97");
                    remote.knob("fq-fail");
                },
                "demo-mini",
                "failed",
            ),
            (
                |rig| rig.remote("demo-mini-alias").knob("fq-ssh-down"),
                "demo-mini",
                "blocked",
            ),
        ];
        for (prepare, device, branch) in cases {
            let rig = book_with(&dates);
            prepare(&rig);
            let (status, bytes) = post(&armed(&rig), &body_for(device, "program", "claude")).await;
            assert_eq!(status, StatusCode::OK, "{device} {branch}");
            assert_eq!(json_of(&bytes)["branch"], branch, "{device}");
            let text = String::from_utf8_lossy(&bytes);
            for said in SAID {
                assert!(!text.contains(said), "{said}: {text}");
            }
        }
    }

    // 설계 7.3의 1~6번 거절(400, 401, 403, 404, 409, 500, 501)은 머리글을 먼저 보내지 않는 보통 응답이다:
    // content-length가 있고 몸이 `{`로 시작하며 칸이 error 하나뿐이다.
    #[tokio::test]
    async fn every_refusal_before_the_headers_has_no_space_and_a_length() {
        async fn plain(state: &AppState, request: Request<Body>) -> StatusCode {
            let response = soon(router(state.clone()).oneshot(request)).await.unwrap();
            assert!(
                response.headers().get("content-length").is_some(),
                "{}",
                response.status()
            );
            let status = response.status();
            let bytes = soon(response.into_body().collect())
                .await
                .unwrap()
                .to_bytes();
            assert_eq!(bytes.first(), Some(&b'{'), "{status}");
            let value = json_of(&bytes);
            assert!(
                value.as_object().is_some_and(|o| o.len() == 1) && value["error"].is_string(),
                "{value}"
            );
            status
        }
        let rig = book();
        let good = body_for("demo-book", "program", "claude");
        let state = armed(&rig);
        let to = |body: &str| request_of("/api/update", body);
        assert_eq!(plain(&state, to("not json")).await, StatusCode::BAD_REQUEST);
        assert_eq!(
            plain(&state, to(&body_for(" ", "program", "claude"))).await,
            StatusCode::BAD_REQUEST
        );
        let mut no_token = to(&good);
        no_token.headers_mut().remove("x-system-ops-token");
        assert_eq!(plain(&state, no_token).await, StatusCode::UNAUTHORIZED);
        let mut other_host = to(&good);
        other_host
            .headers_mut()
            .insert("host", "evil.example".parse().unwrap());
        assert_eq!(plain(&state, other_host).await, StatusCode::FORBIDDEN);
        assert_eq!(
            plain(&state, to(&body_for("demo-none", "program", "claude"))).await,
            StatusCode::NOT_FOUND
        );
        let mut off = armed(&rig);
        off.update_edge = None;
        assert_eq!(plain(&off, to(&good)).await, StatusCode::NOT_IMPLEMENTED);
        let mut offline = armed(&rig);
        offline.offline = true;
        assert_eq!(plain(&offline, to(&good)).await, StatusCode::CONFLICT);
        let updating = Arc::clone(&state.updating).lock_owned().await;
        assert_eq!(plain(&state, to(&good)).await, StatusCode::CONFLICT);
        drop(updating);
        let checking = Arc::clone(&state.checking).lock_owned().await;
        assert_eq!(plain(&state, to(&good)).await, StatusCode::CONFLICT);
        drop(checking);
        // 표시 파일의 500(일하는 스레드 안의 거절)과 설정의 500.
        let marked = book();
        marked.marker_dir();
        assert_eq!(
            plain(&armed(&marked), to(&good)).await,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        std::fs::write(rig.cfg_path(), "demo = [").unwrap();
        assert_eq!(
            plain(&state, to(&good)).await,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert!(untouched(&rig) && untouched(&marked));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_config_changed_after_the_read_is_skipped_or_blocked() {
        fn notify(rig: &Rig) {
            rig.edit(|c| {
                let at = item_at(c, "demo-book", "claude");
                c.items[at].update = None;
            });
        }
        fn broken(rig: &Rig) {
            std::fs::write(rig.cfg_path(), "demo = [").unwrap()
        }
        fn missing(rig: &Rig) {
            std::fs::remove_file(rig.cfg_path()).unwrap()
        }
        // 바꿈 하나와 그 뒤의 줄의 갈래와 글입니다.
        type Change = fn(&Rig);
        let changes: [(Change, &str, &str); 4] = [
            (notify, "skipped", "올리지 않음 (설정이 바뀜)"),
            (broken, "blocked", "하지 못함 (설정을 다시 읽지 못함)"),
            (missing, "blocked", "하지 못함 (설정을 다시 읽지 못함)"),
            (
                Rig::marker_dir,
                "blocked",
                "하지 못함 (설정을 다시 읽지 못함)",
            ),
        ];
        for (change, branch, text) in changes {
            let mut dates = Dates::held();
            let rig = book_with(&dates);
            let state = armed(&rig);
            let pending = tokio::spawn({
                let state = state.clone();
                async move { post(&state, &body_for("demo-book", "program", "claude")).await }
            });
            // 고르기의 조회가 멈춰 있는 동안 바꾼다. 다시 읽기는 그 뒤, 보내기 직전이다.
            dates.wait_asked();
            change(&rig);
            dates.open();
            let (status, bytes) = pending.await.unwrap();
            assert_eq!(status, StatusCode::OK, "{text}");
            assert_eq!(
                json_of(&bytes),
                json!({ "branch": branch, "text": text }),
                "{text}"
            );
            assert_eq!(installs(&rig), 0, "{text}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_update_holds_none_of_the_other_locks() {
        let dates = Dates::serve();
        let rig = book_with(&dates);
        rig.knob("fq-hold");
        let state = armed(&rig);
        let pending = tokio::spawn({
            let state = state.clone();
            async move { post(&state, &body_for("demo-book", "program", "claude")).await }
        });
        rig.wait_for("fq-started");
        // 올리기가 멈춰 있는 동안 점검 자물쇠, 설정의 뮤텍스, 점검 잠금 파일이 모두 비어 있다.
        assert!(state.checking.try_lock().is_ok());
        assert!(state.config_lock.try_lock().is_ok());
        assert!(!check_running(&state.data_dir));
        let (status, body) = call(&state, Method::GET, "/api/status", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            (&body["checking"], &body["updating"]),
            (&json!(false), &json!(true)),
            "{body}"
        );
        // 올리기가 멈춰 있는 동안에도 설정 저장은 막히지 않는다(설계 7.4). 장비가 이미 가진 값을 그대로 저장한다.
        let (status, saved) = call(
            &state,
            Method::PUT,
            "/api/devices/demo-mini",
            Some(r#"{"kind":"pc","scope":"personal","ssh":"demo-mini-alias"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved["opinionsReverted"], json!(0), "{saved}");
        rig.release("fq-hold");
        let (status, bytes) = pending.await.unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json_of(&bytes),
            json!({ "branch": "done", "text": "2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)" })
        );
    }

    // 손으로 지은 끝. 줄과 안쪽 오류만 다르다.
    fn finished(lines: Vec<Line>, error: Option<anyhow::Error>) -> Finished {
        Finished {
            lines,
            notify_only: 0,
            none_allowed: false,
            sent: true,
            error,
        }
    }

    fn item_line(what: What) -> Line {
        Line {
            device: "demo-book".into(),
            name: Some("claude".into()),
            what,
            note: Note::default(),
        }
    }

    fn device_line(what: What) -> Line {
        Line {
            device: "demo-mini".into(),
            name: None,
            what,
            note: Note::default(),
        }
    }

    // answer_of의 값을 JSON으로 본다(None은 null).
    fn answered(finished: Finished) -> Value {
        serde_json::to_value(answer_of(finished)).unwrap()
    }

    #[test]
    fn a_line_becomes_its_branch_and_text() {
        let done = || What::Done {
            from: "2.1.97".into(),
            to: "2.1.98".into(),
        };
        for (line, branch, text) in [
            (item_line(done()), "done", "2.1.97 → 2.1.98 올림"),
            (
                item_line(What::Skip(Skip::Changed)),
                "skipped",
                "올리지 않음 (설정이 바뀜)",
            ),
            (
                item_line(What::Blocked(Blocked::Reread)),
                "blocked",
                "하지 못함 (설정을 다시 읽지 못함)",
            ),
            (
                item_line(What::Failed {
                    why: Failure::Code(7),
                    said: None,
                }),
                "failed",
                "실패 (종료 코드 7)",
            ),
            (
                item_line(What::Unknown),
                "unknown",
                "결과를 모름 (끊김. 장비에서 계속 돌 수 있음)",
            ),
            // 장비 줄 셋도 하지 못함이다.
            (
                device_line(What::Unreachable(DeviceReason::Refused)),
                "blocked",
                "닿지 못했습니다 (연결을 받지 않음)",
            ),
            (
                device_line(What::Unread(DeviceReason::Timeout)),
                "blocked",
                "읽지 못했습니다 (시간 안에 답이 없음)",
            ),
            (
                device_line(What::Busy),
                "blocked",
                "다른 올리기가 돌고 있습니다",
            ),
        ] {
            assert_eq!(
                answered(finished(vec![line], None)),
                json!({ "branch": branch, "text": text }),
                "{text}"
            );
        }
        // 안쪽 오류가 있는 것, 줄 둘, 줄 없음, 올릴 것(미리 보기)은 답이 아니다.
        assert_eq!(
            answered(finished(
                vec![item_line(done())],
                Some(anyhow!("demo inner error"))
            )),
            Value::Null
        );
        assert_eq!(
            answered(finished(
                vec![item_line(done()), item_line(What::Unknown)],
                None
            )),
            Value::Null
        );
        assert_eq!(answered(finished(Vec::new(), None)), Value::Null);
        assert_eq!(
            answered(finished(
                vec![item_line(What::Planned {
                    from: "2.1.97".into(),
                    to: "2.1.98".into(),
                })],
                None
            )),
            Value::Null
        );
    }

    fn done() -> UpdateResponse {
        UpdateResponse {
            branch: UpdateBranch::Done,
            text: "2.1.97 → 2.1.98 올림".into(),
        }
    }

    // 쥔 자물쇠와 그 손잡이. 시험이 자물쇠가 풀렸는지를 본다.
    async fn held() -> (Arc<tokio::sync::Mutex<()>>, OwnedMutexGuard<()>) {
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let guard = Arc::clone(&lock).lock_owned().await;
        (lock, guard)
    }

    async fn text_of(response: Response) -> String {
        let bytes = soon(response.into_body().collect())
            .await
            .unwrap()
            .to_bytes();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    // 첫 \r\n\r\n 뒤(머리글 뒤의 몸)를 돌려준다.
    fn after_head(raw: &[u8]) -> &[u8] {
        let at = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("머리글의 끝이 없습니다");
        &raw[at + 4..]
    }

    // <16진 길이>\r\n<바이트>\r\n을 길이 0의 조각까지 이어 붙인다.
    fn dechunk(raw: &[u8]) -> Vec<u8> {
        let (mut out, mut rest) = (Vec::new(), raw);
        loop {
            let end = rest
                .windows(2)
                .position(|w| w == b"\r\n")
                .expect("조각의 길이 줄이 끝나지 않았습니다");
            let size = std::str::from_utf8(&rest[..end]).unwrap();
            let size = usize::from_str_radix(size.trim(), 16).unwrap();
            rest = &rest[end + 2..];
            if size == 0 {
                return out;
            }
            out.extend_from_slice(&rest[..size]);
            assert_eq!(&rest[size..size + 2], b"\r\n", "조각의 끝이 맞지 않습니다");
            rest = &rest[size + 2..];
        }
    }

    #[tokio::test]
    async fn spaces_flow_until_the_work_ends_and_then_one_json_value() {
        let (_lock, guard) = held().await;
        let (go, wait) = mpsc::channel::<()>();
        let response = soon(answer(guard, Duration::from_millis(10), move |opened| {
            opened.tell();
            let _ = wait.recv();
            Ok(Some(done()))
        }))
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "application/json");
        assert!(response.headers().get("content-length").is_none());
        // 일이 멈춰 있는 동안에는 공백 한 글자짜리 조각만 온다.
        let mut body = response.into_body();
        for _ in 0..3 {
            let frame = soon(body.frame()).await.unwrap().unwrap();
            assert_eq!(frame.into_data().unwrap().as_ref(), b" ");
        }
        go.send(()).unwrap();
        let rest = soon(body.collect()).await.unwrap().to_bytes();
        let text = String::from_utf8(rest.to_vec()).unwrap();
        assert_eq!(
            text.trim_start_matches(' '),
            r#"{"branch":"done","text":"2.1.97 → 2.1.98 올림"}"#
        );
    }

    #[tokio::test]
    async fn an_inner_error_after_the_headers_ends_the_body_with_the_error_shape() {
        let (lock, guard) = held().await;
        let response = soon(answer(guard, UPDATE_GAP, |opened| {
            opened.tell();
            Ok(answer_of(Finished {
                lines: Vec::new(),
                notify_only: 0,
                none_allowed: false,
                sent: true,
                error: Some(anyhow::anyhow!("demo inner error")),
            }))
        }))
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let text = text_of(response).await;
        assert_eq!(text, r#"{"error":"올리지 못했습니다: 내부 오류"}"#);
        assert!(!text.contains("demo inner error") && !text.contains("branch"));
        assert!(lock.try_lock().is_ok());
    }

    #[tokio::test]
    async fn a_panic_after_the_headers_ends_the_body_with_the_error_shape_and_frees_the_lock() {
        let (lock, guard) = held().await;
        let response = soon(answer(guard, UPDATE_GAP, |opened| {
            opened.tell();
            panic!("demo panic")
        }))
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let text = text_of(response).await;
        assert_eq!(text, r#"{"error":"올리지 못했습니다: 내부 오류"}"#);
        assert!(!text.contains("demo panic"), "{text}");
        drop(soon(lock.lock()).await);
    }

    #[tokio::test]
    async fn a_refusal_before_the_headers_is_a_plain_error_without_spaces() {
        let (lock, guard) = held().await;
        let response = soon(answer(guard, UPDATE_GAP, |_opened| {
            Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "장비를 찾을 수 없습니다: demo-none",
            ))
        }))
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        // 크기가 정해진 몸이다(흘리는 몸이 아니다).
        assert!(response.body().size_hint().exact().is_some());
        let text = text_of(response).await;
        assert!(text.starts_with('{'), "{text}");
        assert_eq!(text, r#"{"error":"장비를 찾을 수 없습니다: demo-none"}"#);
        assert!(lock.try_lock().is_ok());
    }

    #[tokio::test]
    async fn a_panic_before_the_headers_is_500() {
        let (lock, guard) = held().await;
        let response = soon(answer(guard, UPDATE_GAP, |_opened| -> Verdict {
            panic!("demo panic")
        }))
        .await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let text = text_of(response).await;
        assert_eq!(text, r#"{"error":"올리지 못했습니다: 내부 오류"}"#);
        drop(soon(lock.lock()).await);
    }

    #[tokio::test]
    async fn the_lock_is_free_by_the_time_the_last_chunk_arrives() {
        let (lock, guard) = held().await;
        let response = soon(answer(guard, UPDATE_GAP, |opened| {
            opened.tell();
            Ok(Some(done()))
        }))
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let text = text_of(response).await;
        assert!(
            lock.try_lock().is_ok(),
            "끝 조각이 자물쇠보다 먼저 왔습니다"
        );
        assert_eq!(text, r#"{"branch":"done","text":"2.1.97 → 2.1.98 올림"}"#);
    }

    #[tokio::test]
    async fn a_result_before_the_first_gap_has_no_spaces() {
        let (_lock, guard) = held().await;
        let response = soon(answer(guard, UPDATE_GAP, |opened| {
            opened.tell();
            Ok(Some(done()))
        }))
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let text = text_of(response).await;
        assert!(text.starts_with('{'), "{text}");
        assert_eq!(text, r#"{"branch":"done","text":"2.1.97 → 2.1.98 올림"}"#);
    }

    // 탭을 닫은 것: 머리글과 첫 공백까지 받은 뒤 응답을 버린다. 올리기는 끝까지 돌고 자물쇠는 그 뒤에 풀린다.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_request_dropped_while_the_spaces_flow_leaves_the_update_running() {
        let dates = Dates::serve();
        let rig = book_with(&dates);
        rig.knob("fq-hold");
        let mut state = armed(&rig);
        state.update_gap = Duration::from_millis(20);
        let body = body_for("demo-book", "program", "claude");
        let response = soon(router(state.clone()).oneshot(request_of("/api/update", &body)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        // 공백이 흐르기 시작한 뒤에 끊는다: 첫 조각이 공백 한 글자다.
        let mut rest = response.into_body();
        let frame = soon(rest.frame()).await.unwrap().unwrap();
        assert_eq!(frame.into_data().unwrap().as_ref(), b" ");
        rig.wait_for("fq-started");
        drop(rest);
        // 올리기는 그대로 돈다: 둘째 요청은 409이고 상태는 updating이다.
        let (status, bytes) = post(&state, &body).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json_of(&bytes)["error"],
            "올리기가 이미 돌고 있습니다. 끝난 뒤에 다시 누르세요"
        );
        let status = soon(router(state.clone()).oneshot(get_of("/api/status")))
            .await
            .unwrap();
        assert_eq!(json_of(text_of(status).await.as_bytes())["updating"], true);
        rig.release("fq-hold");
        rig.wait_until(|| state.updating.try_lock().is_ok());
        // 끝까지 돌았다: 한 번 올렸고 기록에 시작 줄과 끝 줄이 있다.
        assert_eq!(installs(&rig), 1);
        assert_eq!(rig.log().len(), 2);
    }

    // 머리글이 나가기 전에 처리기가 버려진다. 알림은 실패하지만 일은 끝까지 가고 자물쇠가 풀린다.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_request_dropped_before_the_headers_still_releases_the_lock() {
        let (lock, guard) = held().await;
        let (began_tx, began) = mpsc::channel::<()>();
        let (go, wait) = mpsc::channel::<()>();
        let (ended_tx, ended) = mpsc::channel::<()>();
        let request = tokio::spawn(answer(guard, UPDATE_GAP, move |opened| {
            let _ = began_tx.send(());
            let _ = wait.recv();
            opened.tell();
            let _ = ended_tx.send(());
            Ok(Some(done()))
        }));
        began.recv_timeout(LONG).unwrap();
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        assert!(
            lock.try_lock().is_err(),
            "일이 끝나기 전에 자물쇠가 풀렸습니다"
        );
        go.send(()).unwrap();
        ended
            .recv_timeout(LONG)
            .expect("알림이 실패한 뒤에 일이 멈췄습니다");
        drop(soon(lock.lock()).await);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn headers_and_spaces_reach_the_socket_before_the_program_ends() {
        let dates = Dates::serve();
        let rig = book_with(&dates);
        rig.knob("fq-hold");
        let mut state = armed(&rig);
        state.update_gap = Duration::from_millis(20);
        let listener = crate::ui::bind(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        state.port = port;
        let (stop, stopped) = oneshot::channel::<()>();
        let server = tokio::spawn(crate::ui::serve_with_listener(listener, state, async {
            let _ = stopped.await;
        }));
        let body = body_for("demo-book", "program", "claude");
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(LONG)).unwrap();
        write!(
            stream,
            "POST /api/update HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-System-Ops-Token: {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        // 가짜 Claude가 멈춰 있는 동안: 머리글이 먼저 오고, 몸의 첫 조각이 공백 한 글자다.
        let (mut seen, mut byte) = (Vec::new(), [0u8; 1]);
        while !seen.ends_with(b"\r\n\r\n1\r\n \r\n") {
            assert_eq!(
                stream.read(&mut byte).unwrap(),
                1,
                "공백 조각이 오기 전에 끊겼습니다"
            );
            seen.push(byte[0]);
        }
        assert!(rig.home.join("fq-hold").exists());
        let head = String::from_utf8_lossy(&seen).to_ascii_lowercase();
        assert!(head.starts_with("http/1.1 200"), "{head}");
        assert!(head.contains("transfer-encoding: chunked"), "{head}");
        assert!(head.contains("content-type: application/json"), "{head}");
        assert!(!head.contains("content-length"), "{head}");
        // 끄라는 신호가 온 뒤에도 열린 요청은 몸의 끝(JSON)까지 답을 받는다(설계 7.5). 새 접속이 거절되면 서버가 신호를 받아 듣는 소켓을 닫은 것이다.
        let _ = stop.send(());
        rig.wait_until(|| std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
        assert!(rig.home.join("fq-hold").exists());
        rig.release("fq-hold");
        stream.read_to_end(&mut seen).unwrap();
        let text = String::from_utf8(dechunk(after_head(&seen))).unwrap();
        assert!(text.starts_with(' '));
        assert_eq!(
            text.trim_start_matches(' '),
            r#"{"branch":"done","text":"2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)"}"#
        );
        soon(server).await.unwrap().unwrap();
    }

    // 화면의 올리기도 설정 파일 옆의 토큰을 쓴다.
    // 시험의 허용 주소는 스레드마다 따로인 값이라, 라우터를 거치지 않고 run을 이 스레드에서 바로 부른다.
    #[test]
    fn token_beside_the_config_file_goes_with_the_screen_update() {
        let mut server = mockito::Server::new();
        let signed = server
            .mock("GET", "/repos/anthropics/claude-code/releases?per_page=30")
            .match_header("authorization", "Bearer demo-token-1")
            .with_body(RELEASES)
            .expect(1)
            .create();
        let rig = Rig::new();
        rig.demo_at(&server.url());
        rig.claude("2.1.97");
        rig.put_token("demo-token-1\n", 0o600);
        let state = armed(&rig);
        let job = Job {
            edge: state.update_edge.clone().unwrap(),
            state,
            body: UpdateBody {
                device: "demo-book".into(),
                kind: ItemKind::Program,
                name: "claude".into(),
            },
        };
        let _origin = crate::net::http::test_origin(&server.url());
        let Ok(Some(answer)) = run(job, || ()) else {
            panic!("줄 하나로 답하지 않았습니다");
        };
        assert_eq!(
            answer.text,
            "2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)"
        );
        signed.assert();
    }
}
