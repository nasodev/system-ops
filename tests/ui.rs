// `system-ops ui`를 실제 실행 파일로 띄워서 HTTP로 확인하는 통합 테스트입니다.
// 임시 폴더만 쓰고 개발자의 설정·git 전역 설정·Claude 데이터·인터넷에는 닿지 않습니다.
// 진짜 실행 파일이라 macOS에서는 폴더 고르는 창을 엽니다. 어느 시험도 토큰을 붙여 POST /api/pick-folder를 부르지 않습니다.
// (개발자 화면에 창이 뜨고, 서버를 끝내도 창은 남습니다)

mod common;

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use assert_cmd::cargo::cargo_bin;
use common::TestEnv;
use reqwest::StatusCode;
use reqwest::blocking::Client;
use reqwest::header::HOST;

// 설정의 [sources]에 있는 조회 주소 이름 전부입니다. (src/config.rs의 Sources와 같아야 합니다)
const SOURCE_FIELDS: [&str; 8] = [
    "osv",
    "endoflife",
    "kev",
    "epss",
    "npm",
    "pypi",
    "packagist",
    "github_api",
];

// 아무도 듣지 않는 닫힌 포트입니다. 이 주소로 조회하면 바로 실패합니다.
const CLOSED_URL: &str = "http://127.0.0.1:9";

impl TestEnv {
    // 저장소 하나를 만들어 개인 프로젝트로 등록한 설정 파일을 씁니다.
    // 프로그램 항목은 두지 않고 Claude 점검은 꺼서, 진짜 `--version` 명령이나 Claude 데이터를 건드리지 않게 합니다.
    // 조회 주소는 모두 닫힌 포트를 가리켜, 나중에 누가 offline 없이 점검을 불러도 인터넷에 닿지 않습니다.
    fn write_config_with_one_repo(&self) {
        let text = self.config_with_one_repo();
        std::fs::write(self.path("config/config.toml"), text).unwrap();
    }

    // 위와 같은 설정에, seconds초 동안 잠자는 스크립트를 명령으로 적은 프로그램 항목을 더합니다.
    // 점검이 프로그램의 `--version`을 기다리므로 점검이 그만큼 오래 걸립니다. (Ctrl-C 시험에서 씁니다)
    // 프로그램은 이 장비를 등록해야 점검되므로, 개인 PC 하나를 등록하고 설정 옆에 이 기계에 묶은 표시(this-device)를 둡니다.
    fn write_config_with_slow_program(&self, seconds: u32) {
        use std::os::unix::fs::PermissionsExt;
        let script = self.path("slow-tool");
        std::fs::write(
            &script,
            format!("#!/bin/sh\nsleep {seconds}\necho \"slow-tool 1.0.0\"\n"),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let text = format!(
            "{}[[items]]\nkind = \"program\"\nname = \"slow\"\ncommand = \"{}\"\n\
             [[devices]]\nname = \"demo-pc\"\nkind = \"pc\"\nscope = \"personal\"\n",
            self.config_with_one_repo(),
            script.display()
        );
        std::fs::write(self.path("config/config.toml"), text).unwrap();
        self.bind_this_device("demo-pc");
    }

    // 개인 프로젝트 하나(저장소 하나)를 등록한 설정 글을 만듭니다. 저장소도 이때 만듭니다.
    fn config_with_one_repo(&self) -> String {
        let root = self.path("projects");
        self.init_repo_with_commit(&root.join("app"));
        // map + collect: 필드마다 `이름 = "주소"` 한 줄을 만들어 이어 붙입니다.
        let sources: String = SOURCE_FIELDS
            .iter()
            .map(|field| format!("{field} = \"{CLOSED_URL}\"\n"))
            .collect();
        format!(
            "[[projects]]\nname = \"app\"\nscope = \"personal\"\npath = \"{}\"\n\
             [claude]\nenabled = false\n\
             [sources]\n{sources}",
            root.join("app").display()
        )
    }
}

// 띄운 서버 프로세스입니다. 테스트가 panic해도 버려질 때 반드시 종료합니다. (Drop: 값이 사라질 때 자동으로 불리는 함수)
struct UiServer {
    child: Child,
    port: u16,
    token: String,
    stderr_path: PathBuf,
}

impl Drop for UiServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl UiServer {
    fn start(env: &TestEnv) -> UiServer {
        // stderr는 임시 파일로 받습니다. 서버가 일찍 끝났을 때 이유를 실패 메시지에 보여 주기 위해서입니다.
        let stderr_path = env.path("ui-stderr.txt");
        let stderr_file = std::fs::File::create(&stderr_path).unwrap();
        let mut command = Command::new(cargo_bin("system-ops"));
        command.args(["ui", "--no-open", "--port", "0"]);
        env.hermetic_env(&mut command);
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(stderr_file)
            .spawn()
            .expect("system-ops를 실행하지 못했습니다");

        // stdout은 별도 스레드가 읽습니다. 첫 줄만 채널로 넘기고, 이후에도 끝까지 읽어서 파이프가 막히지 않게 합니다.
        let stdout = child.stdout.take().unwrap();
        let (sender, receiver) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            for (index, line) in BufReader::new(stdout).lines().enumerate() {
                let Ok(line) = line else { break };
                if index == 0 {
                    let _ = sender.send(line);
                }
            }
        });

        // 이 시점부터 server가 Drop 대상이므로, 아래에서 panic해도 프로세스는 종료됩니다.
        let mut server = UiServer {
            child,
            port: 0,
            token: String::new(),
            stderr_path: stderr_path.clone(),
        };
        let line = match receiver.recv_timeout(Duration::from_secs(15)) {
            Ok(line) => line,
            // 시간 초과(Timeout)든 서버가 먼저 끝난 경우(Disconnected)든, 서버가 남긴 stderr 앞 20줄을 보여 줍니다.
            Err(error) => panic!(
                "화면 주소를 받지 못했습니다 ({error:?})\n서버 stderr:\n{}",
                first_lines(&stderr_path, 20)
            ),
        };
        let (port, token) = parse_address(&line);
        server.port = port;
        server.token = token;
        server
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    // 터미널에서 Ctrl-C를 누른 것처럼 서버에 SIGINT를 보냅니다.
    fn interrupt(&self) {
        let status = Command::new("kill")
            .args(["-INT", &self.child.id().to_string()])
            .status()
            .expect("kill을 실행하지 못했습니다");
        assert!(status.success(), "SIGINT를 보내지 못했습니다");
    }

    // 오프라인 점검을 다른 스레드에서 부릅니다. 끝나면 상태 코드를, 연결이 끊기면 오류 글을 돌려줍니다.
    // (thread::spawn + move: 주소와 토큰을 복사해 새 스레드로 옮깁니다. JoinHandle로 나중에 결과를 받습니다)
    fn start_check(&self) -> JoinHandle<Result<StatusCode, String>> {
        let (url, token) = (self.url("/api/check"), self.token.clone());
        std::thread::spawn(move || {
            client()
                .post(url)
                .header("X-System-Ops-Token", token)
                .json(&serde_json::json!({ "offline": true }))
                .send()
                .map(|response| response.status())
                .map_err(|error| error.to_string())
        })
    }

    // /api/status가 점검 중이라고 할 때까지 기다립니다.
    fn wait_until_checking(&self) {
        let client = client();
        wait_for(
            "점검이 시작되지 않았습니다",
            Duration::from_secs(15),
            || {
                let response = client
                    .get(self.url("/api/status"))
                    .header("X-System-Ops-Token", &self.token)
                    .send()
                    .ok()?;
                let body: serde_json::Value = response.json().ok()?;
                (body["checking"] == true).then_some(())
            },
        );
    }

    // 서버 stderr에 text가 나올 때까지 기다립니다.
    fn wait_for_stderr(&self, text: &str) {
        wait_for(
            &format!("stderr에 안내가 나오지 않았습니다: {text}"),
            Duration::from_secs(10),
            || {
                let stderr = std::fs::read_to_string(&self.stderr_path).unwrap_or_default();
                stderr.contains(text).then_some(())
            },
        );
    }

    // 서버가 끝날 때까지 기다려 종료 상태를 받습니다.
    fn wait_exit(&mut self, timeout: Duration) -> ExitStatus {
        let child = &mut self.child;
        wait_for("서버가 끝나지 않았습니다", timeout, || {
            child.try_wait().unwrap()
        })
    }
}

// check가 Some을 돌려줄 때까지 50ms마다 다시 봅니다. timeout이 지나면 message로 실패합니다.
// (impl FnMut: 부를 때마다 안의 값을 바꿔도 되는 클로저를 받습니다)
fn wait_for<T>(message: &str, timeout: Duration, mut check: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(started.elapsed() < timeout, "{message}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

// 파일의 앞 n줄을 읽습니다. (실패 메시지용)
fn first_lines(path: &std::path::Path, n: usize) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines().take(n).collect::<Vec<_>>().join("\n")
}

// "화면 주소: http://127.0.0.1:{port}/#token={token}" 한 줄에서 포트와 토큰을 꺼냅니다.
fn parse_address(line: &str) -> (u16, String) {
    let url = line
        .strip_prefix("화면 주소: ")
        .unwrap_or_else(|| panic!("예상하지 못한 첫 줄입니다: {line}"));
    let rest = url
        .strip_prefix("http://127.0.0.1:")
        .unwrap_or_else(|| panic!("주소 형식이 다릅니다: {url}"));
    let (port, token) = rest
        .split_once("/#token=")
        .unwrap_or_else(|| panic!("토큰이 없습니다: {url}"));
    (port.parse().unwrap(), token.to_string())
}

// 시스템 프록시를 쓰지 않는 클라이언트입니다. (127.0.0.1로 바로 연결)
fn client() -> Client {
    Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(60))
        .build()
        .unwrap()
}

#[test]
fn ui_binary_serves_api_with_security_checks() {
    let env = TestEnv::new();
    env.write_config_with_one_repo();
    let server = UiServer::start(&env);
    assert_eq!(server.token.len(), 64);
    let client = client();

    // 정적 화면은 토큰 없이도 열립니다.
    let page = client.get(server.url("/")).send().unwrap();
    assert_eq!(page.status(), StatusCode::OK);

    // 토큰이 맞으면 200
    let ok = client
        .get(server.url("/api/health"))
        .header("X-System-Ops-Token", &server.token)
        .send()
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);

    // 토큰이 없거나 틀리면 401
    let missing = client.get(server.url("/api/health")).send().unwrap();
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    let wrong = client
        .get(server.url("/api/health"))
        .header("X-System-Ops-Token", "wrong")
        .send()
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    // 다른 Host면 토큰이 맞아도 403
    let foreign_host = client
        .get(server.url("/api/health"))
        .header(HOST, "evil.example")
        .header("X-System-Ops-Token", &server.token)
        .send()
        .unwrap();
    assert_eq!(foreign_host.status(), StatusCode::FORBIDDEN);

    // 오프라인 점검은 200, 보고서가 데이터 폴더에 써집니다.
    let check = client
        .post(server.url("/api/check"))
        .header("X-System-Ops-Token", &server.token)
        .json(&serde_json::json!({ "offline": true }))
        .send()
        .unwrap();
    assert_eq!(check.status(), StatusCode::OK);
    let body: serde_json::Value = check.json().unwrap();
    assert_eq!(body["personal"]["projects"][0]["name"], "app");
    assert!(env.path("data/reports/personal.json").exists());
}

// hermetic_env가 주는 SYSTEM_OPS_OFFLINE=1로 켠 화면 서버는 올리는 길을 409로 거절합니다(설계 7.4, 7.9).
// 이 파일의 시험이 실행 파일로 올리는 길까지 가지 못하게 하는 막이 이 값임을 붙잡습니다.
// 설정에는 장비도 항목도 없어, 막이 빠져도 404로 끝나고 아무것도 돌지 않습니다.
#[test]
fn an_offline_ui_refuses_the_update_with_409() {
    let env = TestEnv::new();
    env.write_config_with_one_repo();
    let server = UiServer::start(&env);
    let response = client()
        .post(server.url("/api/update"))
        .header("X-System-Ops-Token", &server.token)
        .json(&serde_json::json!({ "device": "demo-pc", "kind": "program", "name": "claude" }))
        .send()
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body: serde_json::Value = response.json().unwrap();
    assert_eq!(
        body,
        serde_json::json!({ "error": "오프라인으로 켠 화면 서버에서는 올리지 않습니다" })
    );
}

// 첫 Ctrl-C에 서버가 stderr에 쓰는 안내입니다.
const FIRST_CTRL_C_NOTE: &str =
    "하던 일(점검, 올리기, 폴더 고르는 창)이 끝나면 닫습니다. 바로 끝내려면 한 번 더 누르세요";

// 점검 중에 Ctrl-C를 한 번 누르면, 안내를 쓰고 점검이 끝날 때까지 기다렸다가 정상으로 닫힙니다.
#[test]
fn first_ctrl_c_waits_for_the_running_check() {
    let env = TestEnv::new();
    env.write_config_with_slow_program(3);
    let mut server = UiServer::start(&env);

    let check = server.start_check();
    server.wait_until_checking();
    server.interrupt();
    server.wait_for_stderr(FIRST_CTRL_C_NOTE);
    // 점검이 아직 돌고 있으니 서버는 닫히지 않았습니다.
    assert!(server.child.try_wait().unwrap().is_none());

    // 점검은 끝까지 돌아 응답을 돌려주고, 그 뒤에 서버가 닫힙니다.
    let status = check.join().unwrap().expect("점검 응답을 받지 못했습니다");
    assert_eq!(status, StatusCode::OK);
    assert!(env.path("data/reports/personal.json").exists());
    let exit = server.wait_exit(Duration::from_secs(15));
    assert!(exit.success(), "{exit:?}");
    // 올리기가 돌지 않았으니 첫 Ctrl-C의 안내는 한 줄뿐입니다.
    let stderr = std::fs::read_to_string(&server.stderr_path).unwrap();
    assert!(!stderr.contains("올리기가 돌고 있습니다"), "{stderr}");
}

// 점검을 기다리는 동안 Ctrl-C를 한 번 더 누르면 바로 끝납니다. (종료 코드 130)
#[test]
fn second_ctrl_c_exits_at_once_with_130() {
    let env = TestEnv::new();
    env.write_config_with_slow_program(10);
    let mut server = UiServer::start(&env);

    let check = server.start_check();
    server.wait_until_checking();
    server.interrupt();
    server.wait_for_stderr(FIRST_CTRL_C_NOTE);
    server.interrupt();

    // 프로그램이 10초를 자는 동안 점검이 끝나기 전에 끝나야 합니다.
    let exit = server.wait_exit(Duration::from_secs(5));
    assert_eq!(exit.code(), Some(130), "{exit:?}");
    // 점검 요청은 응답 없이 연결이 끊깁니다.
    assert!(check.join().unwrap().is_err());
}

// 옛 설정(그룹)으로 화면을 열면 옛 모양을 옮긴 안내가 시작할 때 stderr에 한 번 나옵니다. 화면은 그대로 열립니다.
// 설정을 읽는 요청이 와도 다시 찍지 않습니다.
#[test]
fn ui_prints_the_old_config_notices_once_at_start() {
    let env = TestEnv::new();
    std::fs::write(
        env.path("config/config.toml"),
        "[[groups]]\nname = \"mine\"\npath = \"~/code\"\nscope = \"personal\"\n",
    )
    .unwrap();
    let server = UiServer::start(&env);
    server.wait_for_stderr("옛 그룹 1개의 폴더를 훑을 폴더로 옮겼습니다");
    let response = client()
        .get(server.url("/api/config"))
        .header("X-System-Ops-Token", &server.token)
        .send()
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // 폴더 고르는 창을 열 수 있는지는 설정 응답으로만 봅니다. (/api/pick-folder에는 요청하지 않습니다. 진짜 창이 열립니다)
    let config: serde_json::Value = response.json().unwrap();
    assert_eq!(
        config["folderPicker"],
        serde_json::json!(cfg!(target_os = "macos"))
    );
    let stderr = std::fs::read_to_string(&server.stderr_path).unwrap();
    assert_eq!(stderr.matches("옛 그룹").count(), 1, "{stderr}");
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

// 예전 실행 파일이 저장한 설정으로 켜도 화면은 열리고, 설정을 읽는 요청은 멈춤 글을 그대로 돌려줍니다.
// 이 시험의 설정 폴더는 홈 밖이라 글의 경로는 실제 경로입니다. 켤 때 stderr에는 아무것도 찍지 않습니다.
#[test]
fn ui_opens_and_shows_the_stop_text() {
    let env = TestEnv::new();
    std::fs::write(
        env.path("config/config.toml"),
        "[identity]\npersonal_github_logins = [\"demo\"]\n",
    )
    .unwrap();
    std::fs::write(
        env.path("config/config.toml.last-saved"),
        "config_version = 1\n",
    )
    .unwrap();
    let server = UiServer::start(&env);
    let response = client()
        .get(server.url("/api/config"))
        .header("X-System-Ops-Token", &server.token)
        .send()
        .unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body: serde_json::Value = response.json().unwrap();
    let config_dir = env.path("config").display().to_string();
    assert_eq!(
        body,
        serde_json::json!({ "error": OLDER_STOP.replace("~/.config/system-ops", &config_dir) })
    );
    assert_eq!(std::fs::read_to_string(&server.stderr_path).unwrap(), "");
}
