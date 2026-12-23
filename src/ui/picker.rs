// 화면의 "폴더 고르기" 단추가 부르는 API입니다. (POST /api/pick-folder)
// 화면 서버가 도는 맥에서 macOS의 폴더 고르는 창을 열고, 고른 폴더를 화면 칸에 넣을 꼴(`~/…`)로 돌려줍니다.
// 설정은 읽지도 고치지도 않습니다. 고른 폴더를 등록하는 일은 화면이 등록 API로 따로 합니다.
// 창을 여는 스크립트는 고정된 글입니다. 화면이 보낸 글은 처음 보일 폴더를 정하는 데만 쓰고, 스크립트의 인자로만 넘깁니다.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::AppState;
use super::api::{ApiError, parse};
use crate::exec::{self, ExecError};
use crate::paths;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/pick-folder", post(pick_folder))
}

// 창을 여는 AppleScript입니다. 한 줄이 osascript의 `-e` 하나입니다. 화면이 보낸 글은 이 안에 들어가지 않습니다.
// - 처음 보일 폴더는 인자(argv)의 첫 값으로 받습니다.
// - activate: osascript 자신을 앞으로 가져옵니다. 다른 앱에 시키는 일이 아니라서 macOS가 "자동화" 허락을 묻지 않습니다.
//   따로 try로 싸서, 앞으로 가져오지 못해도 창은 엽니다.
// - 창에서 취소하면(오류 -128) 오류가 아니라 빈 줄로 답합니다. 그 밖의 오류는 그대로 실패(종료 코드 1)입니다.
// - with timeout: 창을 닫는 시간은 PICK_TIMEOUT 하나로만 정해지게, AppleScript 쪽 시한을 넉넉히 둡니다.
const PICK_SCRIPT: [&str; 13] = [
    "on run argv",
    "try",
    "activate",
    "end try",
    "try",
    "with timeout of 3600 seconds",
    "set picked to choose folder with prompt \"system-ops 화면의 폴더 칸에 넣을 폴더를 고르세요\" default location ((POSIX file (item 1 of argv)) as alias)",
    "end timeout",
    "return POSIX path of picked",
    "on error number -128",
    "return \"\"",
    "end try",
    "end run",
];

// 창을 열어 두는 최대 시간입니다. 지나면 창을 닫고 알립니다.
// (창이 다른 창 뒤에 있거나, 화면을 다른 장비에서 보고 있어 창을 아무도 못 보는 때에 기다림을 끝냅니다)
const PICK_TIMEOUT: Duration = Duration::from_secs(180);

// 운영체제가 받는 길이를 넘는 경로는 있는 폴더일 수 없습니다. 그만큼은 파일 시스템에 묻지 않고 올라갑니다.
const LONGEST_PATH: usize = 4096;

const NO_PICKER: &str = "이 장비에서는 폴더 고르는 창을 열 수 없습니다. 폴더를 직접 적으세요";
const ALREADY_OPEN: &str = "폴더 고르는 창이 이미 열려 있습니다. 그 창을 닫은 뒤 다시 누르세요";

// 창을 열었지만 폴더를 얻지 못한 까닭입니다. 화면에는 고정 문구만 보냅니다.
// (osascript의 오류 글에는 폴더 경로가 들어갈 수 있고 언어도 장비마다 달라서 쓰지 않습니다)
#[derive(Debug, PartialEq)]
enum PickError {
    // 창을 열지 못했거나 창이 오류로 끝났습니다.
    Failed,
    // PICK_TIMEOUT 동안 고르지도 취소하지도 않았습니다.
    TimedOut,
    // 창이 답한 글이 폴더가 아닙니다.
    Unreadable,
}

impl PickError {
    fn message(&self) -> &'static str {
        match self {
            PickError::Failed => "폴더 고르는 창을 열지 못했습니다. 폴더를 직접 적으세요",
            PickError::TimedOut => {
                "폴더 고르는 창이 3분 동안 닫히지 않아 닫았습니다. 다시 누르거나 폴더를 직접 적으세요"
            }
            PickError::Unreadable => "고른 폴더를 읽지 못했습니다. 폴더를 직접 적으세요",
        }
    }
}

// 요청 본문입니다. start는 폴더 칸에 지금 적힌 글이고, 생략할 수 있습니다. (`{}`) 모르는 칸이 있으면 400입니다.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct PickBody {
    start: String,
}

// path는 고른 폴더입니다. 홈 아래면 `~/…` 꼴이고, 홈 밖이면 절대 경로입니다. 창에서 취소했으면 null입니다.
#[derive(Serialize, TS)]
#[ts(export)]
struct PickFolderResponse {
    path: Option<String>,
}

async fn pick_folder(
    State(state): State<AppState>,
    body: Result<Json<PickBody>, JsonRejection>,
) -> Result<Json<PickFolderResponse>, ApiError> {
    let body = parse(body)?;
    let Some(program) = state.picker.clone() else {
        return Err(ApiError::new(StatusCode::NOT_IMPLEMENTED, NO_PICKER));
    };
    // 창은 한 번에 하나만 엽니다. 이미 열려 있으면 기다리지 않고 409입니다. (점검의 try_lock_owned와 같은 꼴)
    let guard = Arc::clone(&state.picking)
        .try_lock_owned()
        .map_err(|_| ApiError::new(StatusCode::CONFLICT, ALREADY_OPEN))?;
    let home = state.home.clone();
    // 창이 닫힐 때까지 멈춰 기다리는 일이라 별도 스레드에서 합니다. guard도 그 스레드로 옮겨,
    // 브라우저가 연결을 끊어도 창이 닫힐 때까지 "열려 있음"으로 남게 합니다.
    let picked = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        pick(&program, &home, &body.start, PICK_TIMEOUT)
    })
    .await
    .map_err(|_| ApiError::internal("내부 오류"))?;
    match picked {
        Ok(path) => Ok(Json(PickFolderResponse { path })),
        Err(e) => Err(ApiError::internal(e.message())),
    }
}

// 창을 열고 답을 읽습니다. Ok(None)은 취소입니다.
fn pick(
    program: &Path,
    home: &Path,
    start: &str,
    timeout: Duration,
) -> Result<Option<String>, PickError> {
    let start = start_folder(start, home);
    // 실행 파일과 처음 보일 폴더는 글자로 넘깁니다. 글자로 바꿀 수 없으면(UTF-8이 아님) 창을 열지 않습니다.
    let (Some(program), Some(start)) = (program.to_str(), start.to_str()) else {
        return Err(PickError::Failed);
    };
    let mut args: Vec<&str> = Vec::with_capacity(PICK_SCRIPT.len() * 2 + 1);
    for line in PICK_SCRIPT {
        args.push("-e");
        args.push(line);
    }
    args.push(start);
    match exec::run_with_timeout(program, &args, None, timeout) {
        Ok(out) if out.ok => read_answer(&out.stdout, home),
        Ok(_) | Err(ExecError::NotFound(_) | ExecError::Io(_)) => Err(PickError::Failed),
        Err(ExecError::Timeout(_)) => Err(PickError::TimedOut),
    }
}

// 창이 처음 보일 폴더입니다. 칸에 적힌 글이 가리키는 폴더이고, 그 폴더가 없으면 있는 폴더가 나올 때까지 위로 올라갑니다.
// 칸이 비었으면 홈입니다. 상대 경로는 등록할 때처럼 홈 아래로 읽습니다.
// 돌려주는 값은 항상 `/`로 시작합니다. (`-`로 시작하는 인자는 osascript가 옵션으로 읽습니다)
fn start_folder(text: &str, home: &Path) -> PathBuf {
    let text = text.trim();
    let mut dir = if text.is_empty() {
        home.to_path_buf()
    } else {
        paths::folder_path(text, home, home)
    };
    while dir.as_os_str().len() > LONGEST_PATH {
        if !dir.pop() {
            break;
        }
    }
    while !dir.is_dir() {
        if !dir.pop() {
            break;
        }
    }
    if dir.is_absolute() && dir.is_dir() {
        dir
    } else {
        PathBuf::from("/")
    }
}

// 창이 답한 글을 읽습니다. 빈 줄이면 취소(None)이고, 아니면 고른 폴더의 절대 경로에 `/`가 붙은 한 줄입니다.
fn read_answer(stdout: &str, home: &Path) -> Result<Option<String>, PickError> {
    let line = stdout.strip_suffix('\n').unwrap_or(stdout);
    if line.is_empty() {
        return Ok(None);
    }
    // clean_path: 끝의 `/`를 뗍니다.
    let picked = paths::clean_path(Path::new(line));
    if !picked.is_absolute() || !picked.is_dir() {
        return Err(PickError::Unreadable);
    }
    Ok(Some(home_form(&picked, home)))
}

// 고른 폴더를 화면 칸에 넣을 꼴로 바꿉니다. 홈 아래면 `~/…`이고, 아니면 절대 경로 그대로입니다.
// 창은 링크를 푼 실제 경로를 답하므로, 홈이 링크를 지나는 경로일 때는 실제 홈과도 견줍니다.
fn home_form(picked: &Path, home: &Path) -> String {
    let text = picked.to_string_lossy().into_owned();
    let real_home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    for base in [home, real_home.as_path()] {
        if picked.starts_with(base) {
            return paths::collapse_home_with(&text, base);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::Instant;

    use axum::body::Body;
    use axum::http::{Method, Request};
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::super::router;
    use super::*;

    const TOKEN: &str = "test-token-0123";
    const PORT: u16 = 4321;

    // 임시 홈과, 창 대신 도는 가짜 실행 파일을 둔 시험 환경입니다. 진짜 창은 한 번도 열지 않습니다.
    struct Env {
        _dir: tempfile::TempDir,
        // 임시 폴더의 실제 경로입니다. (macOS의 임시 폴더는 링크 /var를 지납니다)
        root: PathBuf,
        home: PathBuf,
        state: AppState,
    }

    // 가짜 실행 파일은 받은 인자를 `picker.args`에 한 줄에 하나씩 적고, script가 시키는 대로 답합니다.
    // (src/ui/items.rs의 가짜 프로그램과 같은 꼴: `#!/bin/sh` 파일을 만들고 실행 권한을 줍니다)
    fn env(script: &str) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(home.join("code/한글 폴더")).unwrap();
        let program = root.join("picker");
        let text = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\n{script}\n");
        std::fs::write(&program, text).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut state = AppState::new(
            root.join("config/config.toml"),
            root.join("data"),
            home.clone(),
        )
        .unwrap();
        state.token = TOKEN.to_string();
        state.port = PORT;
        state.device = false;
        // 시험에서는 picker가 항상 None으로 만들어집니다. 가짜 실행 파일로 덮어씁니다.
        assert_eq!(state.picker, None);
        state.picker = Some(program);
        Env {
            _dir: dir,
            root,
            home,
            state,
        }
    }

    // 가짜 실행 파일이 받은 인자입니다. 한 번도 돌지 않았으면 None입니다.
    fn args(env: &Env) -> Option<Vec<String>> {
        let text = std::fs::read_to_string(env.root.join("picker.args")).ok()?;
        Some(text.lines().map(str::to_string).collect())
    }

    // 창이 답할 글을 `picker.answer`에 적어 두면 그대로 내보내는 가짜 실행 파일의 환경입니다. (따옴표 걱정 없이 아무 경로나 답하게)
    fn answering(answer: &str) -> Env {
        let env = env("cat \"$0.answer\"");
        set_answer(&env, answer);
        env
    }

    fn set_answer(env: &Env, answer: &str) {
        std::fs::write(env.root.join("picker.answer"), answer).unwrap();
    }

    async fn post(env: &Env, body: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/pick-folder")
            .header("host", format!("127.0.0.1:{PORT}"))
            .header("x-system-ops-token", TOKEN)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = router(env.state.clone()).oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn picked_folder_under_home_comes_back_in_home_form() {
        let env = answering("");
        // 창은 고른 폴더의 절대 경로에 `/`를 붙여 한 줄로 답합니다.
        set_answer(&env, &format!("{}/code/한글 폴더/\n", env.home.display()));

        let (status, body) = post(&env, "{}").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, json!({ "path": "~/code/한글 폴더" }));

        // 스크립트는 고정된 줄 그대로이고, 그 뒤의 인자는 처음 보일 폴더 하나뿐입니다. (칸이 비었으니 홈)
        let args = args(&env).unwrap();
        let mut expected: Vec<String> = Vec::new();
        for line in PICK_SCRIPT {
            expected.push("-e".to_string());
            expected.push(line.to_string());
        }
        expected.push(env.home.display().to_string());
        assert_eq!(args, expected);
        // 창 맨 위의 글은 정해진 글 그대로이고, 그 글이 든 줄은 하나뿐입니다.
        let prompt =
            "choose folder with prompt \"system-ops 화면의 폴더 칸에 넣을 폴더를 고르세요\"";
        assert_eq!(args.iter().filter(|line| line.contains(prompt)).count(), 1);
    }

    #[tokio::test]
    async fn home_behind_a_link_still_gives_home_form() {
        // 홈이 링크를 지나는 경로입니다. 창은 링크를 푼 실제 경로를 답합니다.
        let mut env = answering("");
        let link = env.root.join("link-home");
        symlink(&env.home, &link).unwrap();
        set_answer(&env, &format!("{}/code/\n", env.home.display()));
        env.state.home = link.clone();

        let (status, body) = post(&env, r#"{"start":"~/code"}"#).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, json!({ "path": "~/code" }));
        // 처음 보일 폴더는 적힌 대로(링크를 지나는 홈 아래) 넘깁니다.
        assert_eq!(
            args(&env).unwrap().last().unwrap(),
            &link.join("code").display().to_string()
        );
    }

    #[tokio::test]
    async fn folder_outside_home_comes_back_absolute_and_home_itself_is_a_tilde() {
        let env = answering("");
        let outside = env.root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        set_answer(&env, &format!("{}/\n", outside.display()));
        let (status, body) = post(&env, "{}").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, json!({ "path": outside.display().to_string() }));

        set_answer(&env, &format!("{}/\n", env.home.display()));
        let (_, body) = post(&env, "{}").await;
        assert_eq!(body, json!({ "path": "~" }));
    }

    #[tokio::test]
    async fn cancel_is_a_quiet_null() {
        // 취소하면 스크립트가 빈 글을 돌려주고, osascript는 빈 줄 하나를 씁니다.
        let env = answering("\n");
        let (status, body) = post(&env, "{}").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, json!({ "path": null }));
    }

    #[tokio::test]
    async fn failure_gives_a_fixed_text_and_never_the_programs_words() {
        // osascript의 오류 글에는 폴더 경로가 들어갑니다. (없는 폴더: -1700) 그 글은 화면으로 보내지 않습니다.
        let env = env(
            "echo 'execution error: Can not make file \"Macintosh HD:Users:demo:secret:\" into type alias. (-1700)' >&2\nexit 1",
        );
        let (status, body) = post(&env, "{}").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            body,
            json!({ "error": "폴더 고르는 창을 열지 못했습니다. 폴더를 직접 적으세요" })
        );

        // 실행 파일이 없어도 같은 글입니다.
        let mut env = env;
        env.state.picker = Some(env.home.join("no-such-program"));
        let (status, body) = post(&env, "{}").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            body,
            json!({ "error": "폴더 고르는 창을 열지 못했습니다. 폴더를 직접 적으세요" })
        );
    }

    #[tokio::test]
    async fn answer_that_is_not_a_folder_is_refused() {
        let env = answering("");
        std::fs::write(env.home.join("file.txt"), "x").unwrap();
        assert!(
            Path::new("src").is_dir(),
            "이 시험은 저장소 뿌리에서 돌아야 합니다"
        );
        for answer in [
            "garbage\n".to_string(),
            "code/\n".to_string(),
            // 있는 폴더라도 상대 경로면 받지 않습니다. (시험은 저장소 뿌리에서 돌고, 거기에 src 폴더가 있습니다)
            "src/\n".to_string(),
            format!("{}/file.txt\n", env.home.display()),
            format!("{}/gone/\n", env.home.display()),
            "Macintosh HD:Users:demo:code:\n".to_string(),
        ] {
            set_answer(&env, &answer);
            let (status, body) = post(&env, "{}").await;
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
            assert_eq!(
                body,
                json!({ "error": "고른 폴더를 읽지 못했습니다. 폴더를 직접 적으세요" }),
                "{answer}"
            );
        }
    }

    #[tokio::test]
    async fn the_dialog_starts_at_the_nearest_existing_folder_of_the_box_text() {
        let env = answering("\n");
        let home = env.home.display().to_string();
        std::fs::write(env.home.join("code/notes.txt"), "x").unwrap();
        let cases = [
            ("", home.clone()),
            ("   ", home.clone()),
            ("~", home.clone()),
            ("~/code", format!("{home}/code")),
            (" ~/code/ \n", format!("{home}/code")),
            ("~/code/한글 폴더", format!("{home}/code/한글 폴더")),
            // 없는 폴더는 있는 폴더가 나올 때까지 위로 올라갑니다.
            ("~/code/none/deeper", format!("{home}/code")),
            // 상대 경로는 등록할 때처럼 홈 아래입니다.
            ("code", format!("{home}/code")),
            // 파일을 가리키는 글이면 그 파일이 든 폴더입니다.
            ("~/code/notes.txt", format!("{home}/code")),
            // `-`로 시작하는 글도 옵션이 아니라 홈 아래의 (없는) 폴더라서 홈이 됩니다.
            ("-e", home.clone()),
            // 스크립트처럼 생긴 글도 폴더 이름일 뿐입니다.
            ("\"; do shell script \"touch x", home.clone()),
            ("/system-ops-no-such-folder/a/b", "/".to_string()),
        ];
        for (text, start) in cases {
            let body = json!({ "start": text }).to_string();
            let (status, answer) = post(&env, &body).await;
            assert_eq!(status, StatusCode::OK, "{text}");
            assert_eq!(answer, json!({ "path": null }), "{text}");
            let args = args(&env).unwrap();
            // 칸의 글이 무엇이든 스크립트는 고정된 줄 그대로이고, 그 뒤의 인자는 처음 보일 폴더 하나뿐입니다.
            let mut expected: Vec<String> = Vec::new();
            for line in PICK_SCRIPT {
                expected.push("-e".to_string());
                expected.push(line.to_string());
            }
            expected.push(start);
            assert_eq!(args, expected, "{text}");
        }
    }

    #[test]
    fn a_text_longer_than_any_path_is_cut_without_asking_the_file_system() {
        // 요청 하나가 실을 수 있는 가장 긴 글에 가까운 2 MB입니다. 길이를 보지 않으면 아주 오래 걸립니다.
        let text = format!("/system-ops-no-such-folder/{}", "a/".repeat(1_000_000));
        let began = Instant::now();
        assert_eq!(start_folder(&text, Path::new("/")), PathBuf::from("/"));
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "{:?}",
            began.elapsed()
        );
    }

    #[test]
    fn a_home_that_is_not_absolute_never_gives_a_relative_start() {
        // 시험은 저장소 뿌리에서 돌고, 거기에 src 폴더가 있습니다.
        assert!(Path::new("src").is_dir());
        for (text, home) in [
            ("", "src"),
            ("ui", "src"),
            ("~", "src"),
            ("", "."),
            ("", ""),
        ] {
            assert_eq!(
                start_folder(text, Path::new(home)),
                PathBuf::from("/"),
                "{text:?} {home:?}"
            );
        }
    }

    #[tokio::test]
    async fn second_pick_while_one_is_open_is_409() {
        let env = answering("\n");
        // 창이 열려 있는 것처럼 자물쇠를 먼저 잡습니다.
        let guard = env.state.picking.try_lock().unwrap();
        let (status, body) = post(&env, "{}").await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            body,
            json!({ "error": "폴더 고르는 창이 이미 열려 있습니다. 그 창을 닫은 뒤 다시 누르세요" })
        );
        // 창을 또 열지 않았습니다.
        assert_eq!(args(&env), None);
        drop(guard);
        // 닫힌 뒤에는 다시 열 수 있습니다.
        assert_eq!(post(&env, "{}").await.0, StatusCode::OK);
        assert_eq!(post(&env, "{}").await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn device_without_a_picker_is_501_and_config_tells_the_screen() {
        let mut env = answering("\n");
        crate::config::Config::default()
            .save(&env.state.config_path)
            .unwrap();
        let config = |state: AppState| async move {
            let request = Request::builder()
                .uri("/api/config")
                .header("host", format!("127.0.0.1:{PORT}"))
                .header("x-system-ops-token", TOKEN)
                .body(Body::empty())
                .unwrap();
            let response = router(state).oneshot(request).await.unwrap();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };
        assert_eq!(config(env.state.clone()).await["folderPicker"], json!(true));

        env.state.picker = None;
        assert_eq!(
            config(env.state.clone()).await["folderPicker"],
            json!(false)
        );
        let (status, body) = post(&env, "{}").await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(
            body,
            json!({ "error": "이 장비에서는 폴더 고르는 창을 열 수 없습니다. 폴더를 직접 적으세요" })
        );
        assert_eq!(args(&env), None);
    }

    #[tokio::test]
    async fn unreadable_body_is_400_and_opens_nothing() {
        let env = answering("\n");
        for body in ["", "not json", r#"{"start":1}"#, r#"{"path":"~/code"}"#] {
            let (status, answer) = post(&env, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(
                answer,
                json!({ "error": "요청 형식이 맞지 않습니다" }),
                "{body}"
            );
        }
        assert_eq!(args(&env), None);
    }

    // 창이 열린 동안 브라우저가 요청을 끊어도(새로 고침, 탭 닫기) 창이 닫힐 때까지는 열려 있는 것으로 칩니다.
    #[tokio::test]
    async fn a_dropped_request_keeps_the_dialog_open_until_it_closes() {
        // 가짜 창은 시험이 `picker.close` 파일을 만들 때까지 열려 있습니다. (시험이 중간에 실패해도 0.05초씩 400번 쉰 뒤에는 닫힙니다. 쉬는 시간만 20초라 그보다 조금 더 걸립니다)
        let env = env(
            "i=0\nwhile [ ! -e \"$0.close\" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i+1)); done\necho",
        );
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/pick-folder")
            .header("host", format!("127.0.0.1:{PORT}"))
            .header("x-system-ops-token", TOKEN)
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let first = tokio::spawn(router(env.state.clone()).oneshot(request));
        let started = Instant::now();
        while args(&env).is_none() {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "창이 열리지 않았습니다"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // 브라우저가 연결을 끊습니다. 창은 아직 열려 있습니다.
        first.abort();
        let _ = first.await;
        let (status, body) = post(&env, "{}").await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");

        // 창을 닫습니다. 닫히면 다시 열 수 있습니다.
        std::fs::write(env.root.join("picker.close"), "").unwrap();
        let started = Instant::now();
        while env.state.picking.try_lock().is_err() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "창이 닫히지 않았습니다"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(post(&env, "{}").await.0, StatusCode::OK);
    }

    // 창을 그대로 두면 시한에 닫고 알립니다. (처리기를 거치지 않고 pick을 짧은 시한으로 바로 부릅니다)
    #[test]
    fn a_dialog_left_open_is_closed_at_the_time_limit() {
        // exec: sh가 sleep으로 바뀌어, 시한에 끝내는 프로세스가 곧 sleep입니다.
        let env = env("exec sleep 5");
        let program = env.state.picker.clone().unwrap();
        let started = Instant::now();
        let result = pick(&program, &env.home, "", Duration::from_millis(300));
        assert_eq!(result, Err(PickError::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(
            PickError::TimedOut.message(),
            "폴더 고르는 창이 3분 동안 닫히지 않아 닫았습니다. 다시 누르거나 폴더를 직접 적으세요"
        );
        // 문구의 "3분"이 실제 시한과 같은지 봅니다.
        assert_eq!(PICK_TIMEOUT, Duration::from_secs(3 * 60));
    }
}
