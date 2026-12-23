// 다른 장비를 ssh로 읽는 점검을 실제 실행 파일로 돌려 봅니다. 진짜 ssh 대신 PATH 맨 앞의 가짜 ssh가 받은 인자와 표준 입력을 적고,
// 받은 스크립트를 다른 임시 홈의 /bin/sh -s로 돌리거나 실패 글을 찍고 255로 끝납니다.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use assert_cmd::cargo::cargo_bin;
use common::TestEnv;
use serde_json::{Value, json};

// 조회 주소를 모두 닫힌 포트로 돌린 설정 앞부분입니다. 점검이 조회를 시도해도 밖으로 나가지 않습니다.
const CLOSED_SOURCES: &str = "[sources]\nosv = \"http://127.0.0.1:9\"\n\
     endoflife = \"http://127.0.0.1:9\"\nkev = \"http://127.0.0.1:9/kev.json\"\n\
     epss = \"http://127.0.0.1:9/epss\"\nnpm = \"http://127.0.0.1:9\"\n\
     pypi = \"http://127.0.0.1:9\"\npackagist = \"http://127.0.0.1:9\"\n\
     github_api = \"http://127.0.0.1:9\"\n";

// 이 장비(회사 PC)입니다. 프로그램을 등록하지 않아 점검은 구역만 적고 이 장비에서는 셸을 띄우지 않습니다.
const THIS_MAC: &str = "[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n";

// demo-mini의 프로그램 셋입니다. 다른 장비의 홈(other_home)에서 버전을 찍는 것, 없는 것, 실패하는 것이 됩니다.
const MINI_PROGRAMS: &str = "[[items]]\ndevice = \"demo-mini\"\nkind = \"program\"\nname = \"demo-ver\"\n\n\
     [[items]]\ndevice = \"demo-mini\"\nkind = \"program\"\nname = \"demo-gone\"\n\n\
     [[items]]\ndevice = \"demo-mini\"\nkind = \"program\"\nname = \"demo-fail\"\n";

// 인증에 실패한 ssh처럼 stderr에 실패 글을 찍고 255로 끝나는 가짜 ssh의 몸입니다.
const REFUSED: &str = "printf '%s\\n' 'Permission denied (publickey,password).' >&2\nexit 255";

// 별칭이 있는 개인 서버 demo-server입니다. 프로그램 항목은 시험마다 따로 줍니다.
const PERSONAL_SERVER: &str = "[[devices]]\nname = \"demo-server\"\nkind = \"server\"\nscope = \"personal\"\nssh = \"demo-server\"\n";

// 사용자 정보에 인증 정보를 넣은 지어낸 원격 주소입니다. 걸음은 원격을 설정 파일에서만 읽으므로 이 주소로 나가는 연결은 없습니다.
const CREDENTIALED_REMOTE: &str =
    "https://demo-cred:demo-secret-token@example.com/demo/demo-blog.git";

// 다른 장비 demo-mini(회사 PC)입니다. 보고서에 별칭이 없는지 보는 시험은 장비 이름과 다른 별칭을 줍니다.
fn mini(alias: &str) -> String {
    format!(
        "[[devices]]\nname = \"demo-mini\"\nkind = \"pc\"\nscope = \"company\"\nssh = \"{alias}\"\n"
    )
}

// 설정과 이 기계에 묶은 이 장비 표시(demo-mac)를 씁니다. Claude 플러그인 점검은 이 시험들이 보는 것이 아니라 끕니다.
// config_version = 1은 옛 설정을 옮기는 일이 끼지 않게 하려는 것이고, rest는 [[devices]] 모두, [[items]], [[projects]]의 차례로 줍니다. [identity]를 줄 때는 맨 앞에 둡니다.
fn write_config(e: &TestEnv, rest: &str) {
    let text =
        format!("config_version = 1\n\n[claude]\nenabled = false\n\n{CLOSED_SOURCES}\n{rest}");
    std::fs::write(e.path("config/config.toml"), text).unwrap();
    e.bind_this_device("demo-mac");
}

// system-ops 실행 명령입니다. system-ops는 ssh를 프로세스의 PATH에서 찾으므로 PATH 맨 앞 임시 bin의 가짜 ssh가 먼저 잡힙니다.
// PATH의 나머지는 진짜 ssh를 막는 폴더와 git이 있는 진짜 폴더뿐입니다(child_path).
// 오프라인이면 다른 장비를 읽지 않으므로 hermetic_env가 준 오프라인 변수를 지웁니다.
fn sysops(e: &TestEnv) -> assert_cmd::Command {
    let mut cmd = Command::new(cargo_bin("system-ops"));
    e.hermetic_env(&mut cmd);
    cmd.env("CODEX_HOME", e.path("home/.codex"))
        .env("PATH", e.child_path(&[e.make_dir("bin")]))
        .env_remove("SYSTEM_OPS_OFFLINE");
    assert_cmd::Command::from_std(cmd)
}

// 다른 장비의 홈을 만들어 돌려줍니다. bin에 버전을 찍는 프로그램과 실패하는 프로그램을 두고, .profile이 PATH를 그 폴더 하나로 정합니다.
// 앞에 붙이기만 하면 시험을 돌리는 장비의 폴더들이 PATH에 남아 그 장비에 깔린 진짜 프로그램(docker 같은 것)이 잡힙니다.
// 그 장비에 어떤 프로그램이 없는 꼴은 이 bin에 그 프로그램을 두지 않는 것으로 만듭니다.
// 실제 경로로 쓰는 것은 임시 폴더가 링크를 거쳐도(macOS의 /var) 읽은 파일과 실제 파일이 같은 글이 되게 하려는 것입니다.
fn other_home(e: &TestEnv) -> PathBuf {
    let home = std::fs::canonicalize(e.make_dir("mini-home")).unwrap();
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (name, text) in [
        ("demo-ver", "#!/bin/sh\necho 'demo-ver 1.2.3'\n"),
        (
            "demo-fail",
            "#!/bin/sh\necho 'demo-fail-output' >&2\nexit 3\n",
        ),
    ] {
        let path = bin.join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let profile = format!("PATH='{}'; export PATH\n", bin.display());
    std::fs::write(home.join(".profile"), profile).unwrap();
    home
}

// 발 걸림 폴더를 만들어 돌려줍니다. 가짜 ssh가 띄우는 셸의 바탕 PATH 맨 앞에 두는 폴더입니다(read_for_real).
// 안의 docker, git, demo-trip은 불리면 제 이름 한 줄을 trip-calls에 덧붙이고 64로 끝납니다. 셸 내장 명령만 써서 어떤 PATH로 불려도 적습니다.
// 다른 장비의 홈이 PATH를 새로 정하므로 여기 든 것은 잡히지 않아야 합니다. 스크립트가 물려받은 PATH에서 프로그램을 찾거나
// .profile이 다시 PATH 앞에 붙이기만 하면 trip-calls가 생깁니다. 여러 번 불러도 같은 글을 씁니다.
fn trip_dir(e: &TestEnv) -> PathBuf {
    let dir = e.make_dir("trip");
    for name in ["docker", "git", "demo-trip"] {
        let path = dir.join(name);
        let text = format!(
            "#!/bin/sh\nprintf '%s\\n' '{name}' >> '{}'\nexit 64\n",
            e.path("trip-calls").display()
        );
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

// PATH 맨 앞 임시 bin에 가짜 ssh를 둡니다. 받은 인자마다 [인자]를 이은 한 줄을 ssh-calls에 덧붙이고, 받은 표준 입력을 통째로
// ssh-stdin-<별칭>에 적은 뒤 그 파일을 표준 입력으로 주며 body를 돌립니다. 별칭은 인자 가운데 -- 바로 다음 것입니다.
// 나란히 읽는 두 장비의 글이 섞이지 않게 파일을 별칭마다 따로 두고, 같은 별칭으로 다시 불리면 마지막 글이 남습니다.
// 셸 내장 명령과 절대 경로만 쓰고, 한 줄을 printf 한 번으로 덧붙여 나란히 읽는 두 장비의 줄이 섞이지 않게 합니다.
fn fake_ssh(e: &TestEnv, body: &str) {
    let path = e.make_dir("bin").join("ssh");
    let script = format!(
        "#!/bin/sh\n\
         line=$(printf '[%s]' \"$@\")\n\
         printf '%s\\n' \"$line\" >> '{calls}'\n\
         host=\n\
         prev=\n\
         for arg in \"$@\"; do\n\
         case $prev in --) host=$arg ;; esac\n\
         prev=$arg\n\
         done\n\
         /bin/cat > '{sent}'\"$host\"\n\
         exec < '{sent}'\"$host\"\n\
         {body}\n",
        calls = e.path("ssh-calls").display(),
        sent = e.path("ssh-stdin-").display()
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

// 받은 스크립트를 다른 장비의 홈에서 /bin/sh -s로 돌리는 가짜 ssh의 몸입니다. sshd처럼 그 홈에서 몇 가지 환경만 줍니다.
// SHELL=/bin/sh라 스크립트의 /bin/sh -lic가 그 홈의 .profile을 읽고, 시험을 돌리는 계정의 셸 시작 파일은 돌지 않습니다.
// 바탕 PATH의 맨 앞에는 발 걸림 폴더(trip_dir)를 둡니다.
fn read_for_real(e: &TestEnv) -> String {
    let home = other_home(e);
    format!(
        "cd '{0}' && exec /usr/bin/env -i HOME='{0}' USER=demo-user LOGNAME=demo-user \
         SHELL=/bin/sh PATH='{1}':/usr/bin:/bin /bin/sh -s",
        home.display(),
        trip_dir(e).display()
    )
}

// 가짜 ssh가 적은 줄입니다. ssh가 한 번도 불리지 않아 파일이 없으면 빈 목록입니다.
fn ssh_calls(e: &TestEnv) -> Vec<String> {
    match std::fs::read_to_string(e.path("ssh-calls")) {
        Ok(text) => text.lines().map(str::to_string).collect(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => panic!("ssh-calls를 읽지 못했습니다: {err}"),
    }
}

// 가짜 ssh가 그 별칭으로 받은 표준 입력, 곧 점검이 그 장비로 보낸 스크립트의 글입니다.
// 그 별칭으로 ssh가 불린 적이 없어 파일이 없으면 멈춥니다.
fn ssh_stdin(e: &TestEnv, alias: &str) -> String {
    std::fs::read_to_string(e.path(&format!("ssh-stdin-{alias}")))
        .unwrap_or_else(|err| panic!("{alias}로 간 글을 읽지 못했습니다: {err}"))
}

// 글을 소문자 16진수로 싼 것입니다. 점검은 프로그램 명령을 이 꼴로 싸서 보내므로, 보낸 글에서 어떤 글을 찾을 때 이 꼴로도 찾습니다.
fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

// 발 걸림에서 불린 이름들입니다. 한 번도 불리지 않아 파일이 없으면 빈 목록입니다.
fn tripped(e: &TestEnv) -> Vec<String> {
    match std::fs::read_to_string(e.path("trip-calls")) {
        Ok(text) => text.lines().map(str::to_string).collect(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => panic!("trip-calls를 읽지 못했습니다: {err}"),
    }
}

// 통합 시험 쪽 가짜 docker가 답하는 컨테이너 하나입니다. src/reach/script.rs의 시험 모듈에 있는 FakeContainer·docker_with와
// 짝이고, 통합 시험은 그 모듈을 가져다 쓸 수 없어 작은 판을 따로 둡니다. source가 빈 글이면 소스 라벨이 없습니다.
struct FakeContainer {
    name: &'static str,
    service: &'static str,
    image: String,
    source: &'static str,
}

// 다른 장비의 홈 bin에 가짜 docker를 둡니다. 걸음이 부르는 두 꼴(ps -aq --no-trunc, inspect --type container --format <틀> <ID…>)만
// 받고 그 밖에는 64로 끝납니다. 답은 지어낸 글을 그 자리에서 16진으로 싸서 만들고, 컨테이너는 모두 도는 중이며 health 확인과
// 커밋 라벨이 없고 같은 compose 묶음(project)과 폴더(folder)에 듭니다. 걸음은 찾은 프로그램을 그 bin 하나의 PATH로 띄우므로
// 첫 줄에서 제 PATH를 정합니다.
fn fake_docker(e: &TestEnv, project: &str, folder: &Path, containers: &[FakeContainer]) {
    let mut ids = String::new();
    let mut cases = String::new();
    for (n, c) in containers.iter().enumerate() {
        // ID는 지어낸 32자를 16진으로 싼 64자입니다.
        let id = hex(&format!("demo-id-{n:024}"));
        let line = format!(
            "FQC {id} nm={} im={} st={} hl= rc=0 ec=0 pj={} sv={} wd={} rv= so={}",
            hex(&format!("/{}", c.name)),
            hex(&c.image),
            hex("running"),
            hex(project),
            hex(c.service),
            hex(&folder.display().to_string()),
            hex(c.source)
        );
        ids.push_str(&format!(" '{id}'"));
        cases.push_str(&format!("'{id}') printf '%s\\n' '{line}' ;;\n"));
    }
    let script = format!(
        "#!/bin/sh\n\
         PATH=/usr/bin:/bin; export PATH\n\
         if [ \"$#\" -eq 3 ] && [ \"$1 $2 $3\" = 'ps -aq --no-trunc' ]; then\n\
         printf '%s\\n'{ids}\n\
         elif [ \"$#\" -ge 6 ] && [ \"$1 $2 $3 $4\" = 'inspect --type container --format' ]; then\n\
         shift 5\n\
         for id in \"$@\"; do\n\
         case $id in\n\
         {cases}\
         *) exit 65 ;;\n\
         esac\n\
         done\n\
         else\n\
         exit 64\n\
         fi\n"
    );
    let path = other_home(e).join("bin").join("docker");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

// folder에 저장소를 만들고 원격 origin을 적은 뒤 끝 커밋을 돌려줍니다. 첫 커밋을 이름·메일·때 여섯 변수를 정해 다시 만들므로
// 끝 커밋은 돌릴 때마다 같은 값입니다. 원격에는 닿지 않습니다.
fn server_repo(e: &TestEnv, folder: &Path, remote: &str) -> String {
    e.init_repo_with_commit(folder);
    let fixed = [
        ("GIT_AUTHOR_NAME", "demo"),
        ("GIT_AUTHOR_EMAIL", "demo@example.com"),
        ("GIT_AUTHOR_DATE", "1765411200 +0000"),
        ("GIT_COMMITTER_NAME", "demo"),
        ("GIT_COMMITTER_EMAIL", "demo@example.com"),
        ("GIT_COMMITTER_DATE", "1765411200 +0000"),
    ];
    let out = e
        .fixture_git_command(folder)
        .envs(fixed)
        .args([
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--amend",
            "--reset-author",
            "-q",
            "-m",
            "init",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    e.git(folder, &["remote", "add", "origin", remote]);
    e.git_out(folder, &["rev-parse", "HEAD"]).trim().to_string()
}

// 이 장비(회사 PC), 개인 서버 demo-server, 그 서버에 떠 있다고 적은 개인 프로젝트 demo-blog의 설정을 씁니다. 서버에는 프로그램
// 항목이 없습니다. 프로젝트는 이 장비의 폴더 없이 원격만 적어 이 장비의 git과 원격에 닿지 않고, [identity]가 그 주인을 개인 계정으로 적습니다.
fn write_blog_config(e: &TestEnv) {
    let blog = "[[projects]]\nname = \"demo-blog\"\nscope = \"personal\"\n\
                remote = \"https://example.com/demo/demo-blog.git\"\ndeployed = \"demo-server\"\n";
    write_config(
        e,
        &format!(
            "[identity]\npersonal_github_logins = [\"demo\"]\n\n{THIS_MAC}\n{PERSONAL_SERVER}\n{blog}"
        ),
    );
}

// 걸음이 그 bin 하나뿐인 PATH에서 git을 찾게 하는 껍데기입니다. 시험을 돌리는 프로세스의 PATH에서 찾은 진짜 git을 두 줄 스크립트로
// 부릅니다. 진짜 git이 든 폴더를 PATH에 넣으면 그 폴더의 진짜 docker가 함께 보이므로 폴더째 넣지 않습니다.
fn git_bridge(e: &TestEnv) {
    let path = std::env::var_os("PATH").expect("PATH가 없습니다");
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|candidate| candidate.is_file())
        .expect("PATH에 git이 없습니다");
    let bridge = other_home(e).join("bin").join("git");
    std::fs::write(
        &bridge,
        format!("#!/bin/sh\nexec '{}' \"$@\"\n", real.display()),
    )
    .unwrap();
    std::fs::set_permissions(&bridge, std::fs::Permissions::from_mode(0o755)).unwrap();
}

// 다른 장비의 홈 ~/dev/demo-blog에 인증 정보가 든 원격을 적은 저장소를 두고, 그 폴더의 compose 묶음에 컨테이너 하나를 띄운 서버를 만듭니다.
fn credentialed_server(e: &TestEnv) {
    write_blog_config(e);
    let repo = other_home(e).join("dev").join("demo-blog");
    server_repo(e, &repo, CREDENTIALED_REMOTE);
    let web = FakeContainer {
        name: "demo-blog-web-1",
        service: "web",
        image: "demo-blog-web:latest".to_string(),
        source: "",
    };
    fake_docker(e, "demo-blog", &repo, &[web]);
    git_bridge(e);
    fake_ssh(e, &read_for_real(e));
}

// 보고서의 결과 가운데 그 id의 것입니다. 없으면 보고서를 보이며 멈춥니다.
fn finding<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["findings"]
        .as_array()
        .and_then(|findings| findings.iter().find(|finding| finding["id"] == id))
        .unwrap_or_else(|| panic!("결과 {id}가 없습니다: {report}"))
}

// 보고서의 결과 가운데 id가 deploy.로 시작하는 것의 id입니다(보고서의 차례).
fn deploy_ids(report: &Value) -> Vec<String> {
    report["findings"]
        .as_array()
        .unwrap_or_else(|| panic!("findings가 없습니다: {report}"))
        .iter()
        .filter_map(|finding| finding["id"].as_str())
        .filter(|id| id.starts_with("deploy."))
        .map(str::to_string)
        .collect()
}

// 데이터 폴더의 reports/<file>.json 글입니다.
fn report_text(e: &TestEnv, file: &str) -> String {
    let path = e.data().join(format!("reports/{file}.json"));
    std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("{file}.json을 읽지 못했습니다: {err}"))
}

// 같은 파일의 JSON입니다.
fn report(e: &TestEnv, file: &str) -> Value {
    serde_json::from_str(&report_text(e, file)).unwrap()
}

// 보고서에 든 장비 구역의 이름입니다(보고서의 차례).
fn device_names(report: &Value) -> Vec<String> {
    report["devices"]
        .as_array()
        .unwrap_or_else(|| panic!("devices가 없습니다: {report}"))
        .iter()
        .map(|section| {
            section["name"]
                .as_str()
                .unwrap_or_else(|| panic!("이름이 없는 구역입니다: {section}"))
                .to_string()
        })
        .collect()
}

// 그 이름의 장비 구역입니다. 없으면 보고서를 보이며 멈춥니다.
fn section<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["devices"]
        .as_array()
        .and_then(|devices| devices.iter().find(|device| device["name"] == name))
        .unwrap_or_else(|| panic!("구역 {name}이 없습니다: {report}"))
}

// 구역의 그 이름 프로그램 줄입니다. 없으면 구역을 보이며 멈춥니다.
fn row<'a>(section: &'a Value, name: &str) -> &'a Value {
    section["programs"]
        .as_array()
        .and_then(|programs| programs.iter().find(|program| program["name"] == name))
        .unwrap_or_else(|| panic!("줄 {name}이 없습니다: {section}"))
}

// 명령이 표준 출력에 찍은 글입니다.
fn stdout(out: &assert_cmd::assert::Assert) -> String {
    String::from_utf8_lossy(&out.get_output().stdout).into_owned()
}

// 명령이 표준 오류에 찍은 글입니다.
fn stderr(out: &assert_cmd::assert::Assert) -> String {
    String::from_utf8_lossy(&out.get_output().stderr).into_owned()
}

// 다른 장비를 ssh로 읽어 그 장비의 구분인 보고서에 구역과 줄을 쓰고, 글 출력에 장비마다 한 줄과 읽지 못한 프로그램의 결과를 찍습니다.
#[test]
fn another_device_is_read_and_its_rows_are_written() {
    let e = TestEnv::new();
    write_config(
        &e,
        &format!("{THIS_MAC}\n{}\n{MINI_PROGRAMS}", mini("demo-mini")),
    );
    fake_ssh(&e, &read_for_real(&e));
    let out = sysops(&e).arg("check").assert().success();

    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(
        calls[0].ends_with("[--][demo-mini][/bin/sh][-s]"),
        "{calls:?}"
    );
    let local = report(&e, "local");
    assert_eq!(device_names(&local), ["demo-mac", "demo-mini"], "{local}");
    assert_eq!(
        section(&local, "demo-mac")["programs"],
        json!([]),
        "{local}"
    );
    let mini = section(&local, "demo-mini");
    assert_eq!(mini["state"], "read", "{mini}");
    assert!(mini["reason"].is_null(), "{mini}");
    assert_eq!(mini["shellPath"], "ok", "{mini}");
    assert_eq!(mini["checkedAt"], mini["triedAt"], "{mini}");
    let ver = row(mini, "demo-ver");
    assert_eq!(ver["status"], "unknown", "{ver}");
    assert_eq!(ver["version"], "1.2.3", "{ver}");
    assert_eq!(ver["file"], "~/bin/demo-ver", "{ver}");
    assert!(ver["real"].is_null(), "{ver}");
    assert_eq!(
        ver["install"],
        json!({"kind": "plain-file", "detail": null}),
        "{ver}"
    );
    assert_eq!(ver["others"], json!([]), "{ver}");
    assert_eq!(row(mini, "demo-gone")["status"], "absent", "{mini}");
    let fail = row(mini, "demo-fail");
    assert_eq!(fail["status"], "unread", "{fail}");
    assert_eq!(fail["problem"], "failed", "{fail}");
    let personal = report(&e, "personal");
    assert_eq!(device_names(&personal), Vec::<String>::new(), "{personal}");
    // 이번 점검의 때는 방금입니다. check는 점검과 출력에 같은 때를 씁니다.
    let text = stdout(&out);
    assert!(text.contains("\n장비 demo-mac: 프로그램 0개 읽음 (방금)\n장비 demo-mini: 프로그램 1개 읽음 · 없음 1 · 읽지 못함 1 (방금)\n"), "{text}");
    assert!(
        text.contains("\n[low] demo-mini/demo-fail  demo-mini 프로그램 버전을 읽지 못함 (안내)\n"),
        "{text}"
    );
    // 어느 보고서에도 임시 폴더의 경로(실제 경로로 적은 것도)와 프로그램이 찍은 글이 없습니다.
    let root = e.dir.path().display().to_string();
    let real_root = std::fs::canonicalize(e.dir.path())
        .unwrap()
        .display()
        .to_string();
    for file in ["local", "personal"] {
        let saved = report_text(&e, file);
        for needle in [root.as_str(), real_root.as_str(), "demo-fail-output"] {
            assert!(!saved.contains(needle), "{file}.json에 {needle}: {saved}");
        }
    }
    // report의 때는 점검 뒤에 1분이 지나도 흔들리지 않게 때 앞까지만 봅니다.
    let again = stdout(&sysops(&e).arg("report").assert().success());
    assert!(
        again.contains("\n장비 demo-mini: 프로그램 1개 읽음 · 없음 1 · 읽지 못함 1 ("),
        "{again}"
    );
}

// 다른 장비의 기록 파일을 점검이 읽어 보고서에 싣는다. 점검은 그 파일과 폴더를 바꾸지 않는다.
#[test]
fn check_reads_the_update_log_of_another_device() {
    let e = TestEnv::new();
    write_config(
        &e,
        &format!("{THIS_MAC}\n{}\n{MINI_PROGRAMS}", mini("demo-mini")),
    );
    fake_ssh(&e, &read_for_real(&e));
    let state = std::fs::canonicalize(e.path("mini-home"))
        .unwrap()
        .join(".local/state/system-ops");
    std::fs::create_dir_all(&state).unwrap();
    let at = chrono::Utc::now().timestamp() - 600;
    let pair = "5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e-0";
    let log = format!(
        "u1 s {pair} {at} a p {} {} {}\nu1 e {pair} {} 0 {}\n",
        hex("claude"),
        hex("2.1.97"),
        hex("2.1.98"),
        at + 10,
        hex("2.1.98 (Claude Code)")
    );
    std::fs::write(state.join("updates.log"), &log).unwrap();
    let listing = || {
        let mut names: Vec<_> = std::fs::read_dir(&state)
            .unwrap()
            .map(|d| d.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let before = listing();
    sysops(&e).arg("check").assert().success();
    let local = report(&e, "local");
    let got = &section(&local, "demo-mini")["updateLog"];
    assert_eq!(got["state"], "read", "{local}");
    let mut record = got["records"][0].clone();
    assert!(record["at"].is_string(), "{got}");
    record.as_object_mut().unwrap().remove("at");
    assert_eq!(
        record,
        json!({"route": "allowed", "kind": "program", "name": "claude", "from": "2.1.97", "to": "2.1.98",
               "after": "2.1.98", "result": "done"}),
        "{got}"
    );
    assert_eq!(got["records"].as_array().unwrap().len(), 1, "{got}");
    assert_eq!(
        std::fs::read_to_string(state.join("updates.log")).unwrap(),
        log
    );
    assert_eq!(listing(), before);
}

// 닿지 못한 장비는 종료 코드 0과 경고 한 줄로 알리고, 그 장비의 지난 줄과 지난 결과를 표시와 함께 둡니다.
#[test]
fn an_unreachable_device_exits_zero_and_keeps_the_old_results() {
    let e = TestEnv::new();
    write_config(
        &e,
        &format!("{THIS_MAC}\n{}\n{MINI_PROGRAMS}", mini("demo-mini")),
    );
    fake_ssh(&e, &read_for_real(&e));
    sysops(&e).arg("check").assert().success();
    let before = section(&report(&e, "local"), "demo-mini").clone();
    fake_ssh(&e, REFUSED);
    // 꺼진 장비는 점검의 실패가 아니라서 종료 코드가 0입니다.
    let out = sysops(&e).arg("check").assert().success();

    // 닫힌 조회 주소의 경고는 세지 않고 장비 경고만 셉니다.
    let err = stderr(&out);
    let warnings: Vec<&str> = err
        .lines()
        .filter(|l| l.starts_with("경고: demo-mini 장비"))
        .collect();
    assert_eq!(
        warnings,
        [
            "경고: demo-mini 장비에 닿지 못했습니다. ssh 인증에 실패했습니다. (Permission denied (publickey,password).) 지난 결과를 그대로 둡니다"
        ],
        "{err}"
    );
    let local = report(&e, "local");
    let mini = section(&local, "demo-mini");
    assert_eq!(mini["state"], "unreachable", "{mini}");
    assert_eq!(mini["reason"], "auth", "{mini}");
    for key in ["checkedAt", "shellPath", "programs"] {
        assert_eq!(mini[key], before[key], "{key}: {mini}");
    }
    // 지난 결과의 때는 두 점검 사이에 1분이 지나도 흔들리지 않게 그 앞까지만 봅니다.
    let text = stdout(&out);
    assert!(
        text.contains("\n장비 demo-mini: 닿지 못함 (방금, ssh 인증에 실패했습니다) · 지난 결과는 "),
        "{text}"
    );
    assert!(
        text.contains(
            "\n[low] demo-mini/demo-fail  demo-mini 프로그램 버전을 읽지 못함 (안내) (지난 결과)\n"
        ),
        "{text}"
    );
    for file in ["local", "personal"] {
        let saved = report_text(&e, file);
        assert!(!saved.contains("Permission denied"), "{file}.json: {saved}");
    }
    let again = stdout(&sysops(&e).arg("report").assert().success());
    assert!(again.contains("\n장비 demo-mini: 닿지 못함 ("), "{again}");
}

// --offline의 점검은 읽어 둔 것이 없을 때도 있을 때도, SYSTEM_OPS_OFFLINE=1의 점검은 읽어 둔 것이 있을 때 ssh를 띄우지 않고 다른 장비의 구역을 그대로 둡니다.
#[test]
fn offline_never_starts_ssh() {
    let e = TestEnv::new();
    write_config(
        &e,
        &format!("{THIS_MAC}\n{}\n{MINI_PROGRAMS}", mini("demo-mini")),
    );
    fake_ssh(&e, &read_for_real(&e));

    sysops(&e).args(["check", "--offline"]).assert().success();
    assert_eq!(ssh_calls(&e), Vec::<String>::new());
    let local = report(&e, "local");
    assert_eq!(device_names(&local), ["demo-mac"], "{local}");
    sysops(&e).arg("check").assert().success();
    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 1, "{calls:?}");
    let read = section(&report(&e, "local"), "demo-mini").clone();
    sysops(&e).args(["check", "--offline"]).assert().success();
    sysops(&e)
        .arg("check")
        .env("SYSTEM_OPS_OFFLINE", "1")
        .assert()
        .success();
    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 1, "{calls:?}");
    let local = report(&e, "local");
    assert_eq!(device_names(&local), ["demo-mac", "demo-mini"], "{local}");
    assert_eq!(section(&local, "demo-mini"), &read, "{local}");
}

// 프로젝트를 고른 점검은 읽어 둔 것이 없을 때도 있을 때도 ssh를 띄우지 않고 다른 장비의 구역을 그대로 둡니다.
#[test]
fn a_selected_project_never_starts_ssh() {
    let e = TestEnv::new();
    e.init_repo_with_commit(&e.path("home").join("code/demo-app"));
    let project =
        "[[projects]]\nname = \"demo-app\"\nscope = \"company\"\npath = \"~/code/demo-app\"\n";
    write_config(
        &e,
        &format!(
            "{THIS_MAC}\n{}\n{MINI_PROGRAMS}\n{project}",
            mini("demo-mini")
        ),
    );
    fake_ssh(&e, &read_for_real(&e));

    sysops(&e)
        .args(["check", "--project", "demo-app"])
        .assert()
        .success();
    assert_eq!(ssh_calls(&e), Vec::<String>::new());
    let local = report(&e, "local");
    assert_eq!(device_names(&local), ["demo-mac"], "{local}");
    sysops(&e).arg("check").assert().success();
    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 1, "{calls:?}");
    let read = section(&report(&e, "local"), "demo-mini").clone();
    sysops(&e)
        .args(["check", "--project", "demo-app"])
        .assert()
        .success();
    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 1, "{calls:?}");
    let local = report(&e, "local");
    assert_eq!(device_names(&local), ["demo-mac", "demo-mini"], "{local}");
    assert_eq!(section(&local, "demo-mini"), &read, "{local}");
}

// 장비 이름과 다른 ssh 별칭은 ssh에만 가고 어느 보고서에도 글 출력에도 없습니다.
#[test]
fn no_report_holds_the_ssh_alias() {
    let e = TestEnv::new();
    write_config(
        &e,
        &format!("{THIS_MAC}\n{}\n{MINI_PROGRAMS}", mini("demo-alias")),
    );
    fake_ssh(&e, &read_for_real(&e));
    let out = sysops(&e).arg("check").assert().success();

    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(
        calls[0].ends_with("[--][demo-alias][/bin/sh][-s]"),
        "{calls:?}"
    );
    let local = report(&e, "local");
    assert_eq!(device_names(&local), ["demo-mac", "demo-mini"], "{local}");
    for file in ["local", "personal"] {
        let saved = report_text(&e, file);
        assert!(!saved.contains("demo-alias"), "{file}.json: {saved}");
    }
    let text = stdout(&out);
    assert!(!text.contains("demo-alias"), "{text}");
    let again = stdout(&sysops(&e).arg("report").assert().success());
    assert!(!again.contains("demo-alias"), "{again}");
}

// 회사 장비의 구역과 줄은 local.json에만, 개인 장비의 것은 personal.json에만 들어갑니다.
#[test]
fn a_company_devices_rows_stay_out_of_personal_json() {
    let e = TestEnv::new();
    let server = "[[devices]]\nname = \"demo-server\"\nkind = \"server\"\nscope = \"personal\"\nssh = \"demo-server\"\n";
    let server_program =
        "[[items]]\ndevice = \"demo-server\"\nkind = \"program\"\nname = \"demo-ver\"\n";
    write_config(
        &e,
        &format!(
            "{THIS_MAC}\n{}\n{server}\n{MINI_PROGRAMS}\n{server_program}",
            mini("demo-mini")
        ),
    );
    fake_ssh(&e, &read_for_real(&e));
    sysops(&e).arg("check").assert().success();

    // 두 장비를 나란히 읽어 줄의 차례가 정해져 있지 않으므로 정렬해서 봅니다.
    let mut calls = ssh_calls(&e);
    calls.sort();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(
        calls[0].ends_with("[--][demo-mini][/bin/sh][-s]"),
        "{calls:?}"
    );
    assert!(
        calls[1].ends_with("[--][demo-server][/bin/sh][-s]"),
        "{calls:?}"
    );
    let local = report(&e, "local");
    let personal = report(&e, "personal");
    assert_eq!(device_names(&local), ["demo-mac", "demo-mini"], "{local}");
    assert_eq!(device_names(&personal), ["demo-server"], "{personal}");
    assert_eq!(
        row(section(&personal, "demo-server"), "demo-ver")["version"],
        "1.2.3",
        "{personal}"
    );
    let personal_text = report_text(&e, "personal");
    assert!(!personal_text.contains("demo-mini"), "{personal_text}");
    let local_text = report_text(&e, "local");
    assert!(!local_text.contains("demo-server"), "{local_text}");
    // 떠 있는 것은 개인 서버의 구역에만 있습니다. 그 홈의 bin에는 docker가 없어 no-docker이고, 발 걸림은 불리지 않습니다.
    assert_eq!(tripped(&e), Vec::<String>::new());
    let home_server = section(&personal, "demo-server");
    assert_eq!(home_server["deploy"]["state"], "no-docker", "{home_server}");
    // 회사 PC의 구역과 회사 보고서에는 deploy라는 키가 없습니다(설계 3189).
    for name in ["demo-mac", "demo-mini"] {
        let pc = section(&local, name);
        assert!(pc.get("deploy").is_none(), "{pc}");
    }
    assert!(!local_text.contains("\"deploy\""), "{local_text}");
}

// docker가 없는 홈의 개인 서버는 떠 있는 것을 no-docker로 적고("떠 있는 것 없음"이 아님) 프로그램 줄은 그대로 읽습니다(설계 3145의 ④, 3162).
// 이을 프로젝트가 없고 읽어 둔 적도 없어 떠 있는 것의 경고는 없습니다.
#[test]
fn a_personal_server_without_docker_says_no_docker() {
    let e = TestEnv::new();
    let server_program =
        "[[items]]\ndevice = \"demo-server\"\nkind = \"program\"\nname = \"demo-ver\"\n";
    write_config(
        &e,
        &format!("{THIS_MAC}\n{PERSONAL_SERVER}\n{server_program}"),
    );
    fake_ssh(&e, &read_for_real(&e));
    let out = sysops(&e).arg("check").assert().success();

    assert_eq!(tripped(&e), Vec::<String>::new());
    let personal = report(&e, "personal");
    let server = section(&personal, "demo-server");
    assert_eq!(server["state"], "read", "{server}");
    assert_eq!(row(server, "demo-ver")["version"], "1.2.3", "{server}");
    let deploy = &server["deploy"];
    assert_eq!(deploy["state"], "no-docker", "{server}");
    assert_eq!(deploy["triedAt"], server["triedAt"], "{server}");
    assert!(deploy["readAt"].is_null(), "{server}");
    assert_eq!(deploy["projects"], json!([]), "{server}");
    // 있어야 하는 것: 장비 줄 바로 아래에 읽지 못함의 줄이 있습니다.
    let text = stdout(&out);
    assert!(text.contains("\n장비 demo-server: 프로그램 1개 읽음 (방금)\n  떠 있는 것: 읽지 못함 (방금, 그 서버에서 docker 명령을 찾지 못했습니다) · 읽어 둔 결과 없음\n"), "{text}");
    // 없어야 하는 것: 그 서버의 경고가 하나도 없습니다(장비 경고도 떠 있는 것의 경고도).
    let err = stderr(&out);
    assert!(
        !err.lines().any(|l| l.starts_with("경고: demo-server")),
        "{err}"
    );
}

// 개인 서버의 compose 폴더 저장소의 원격 주소에 인증 정보가 들어 있으면 deploy.repo-token이 그 폴더 줄과 함께 나오고, 주소의 글은
// 두 보고서, 표준 출력, 표준 오류, ssh 인자, 서버로 간 글 어디에도 없습니다(설계 3145의 ③, 3165, 1906, 1925).
#[test]
fn a_credentialed_remote_stays_on_the_server() {
    let e = TestEnv::new();
    credentialed_server(&e);
    let out = sysops(&e).arg("check").assert().success();

    assert_eq!(tripped(&e), Vec::<String>::new());
    let personal = report(&e, "personal");
    // 있어야 하는 것: 그 프로젝트가 폴더의 원격으로 이어지고, 인증 정보의 결과가 폴더 줄과 함께 있습니다.
    let deploy = &section(&personal, "demo-server")["deploy"];
    assert_eq!(deploy["state"], "read", "{deploy}");
    let blog = &deploy["projects"][0];
    assert_eq!(blog["name"], "demo-blog", "{deploy}");
    assert_eq!(blog["linkedBy"], "folder-remote", "{blog}");
    assert_eq!(
        blog["folders"],
        json!([{"path": "~/dev/demo-blog", "branch": "main"}]),
        "{blog}"
    );
    let token = finding(&personal, "deploy.repo-token:demo-server/demo-blog");
    assert_eq!(token["severity"], "urgent", "{token}");
    assert_eq!(token["category"], "secrets", "{token}");
    assert_eq!(
        token["evidence"],
        json!(["폴더: ~/dev/demo-blog"]),
        "{token}"
    );
    // 없어야 하는 것: 주소의 사용자 정보가 어디에도 없습니다.
    let places = [
        ("personal.json", report_text(&e, "personal")),
        ("local.json", report_text(&e, "local")),
        ("표준 출력", stdout(&out)),
        ("표준 오류", stderr(&out)),
        ("ssh 인자", ssh_calls(&e).join("\n")),
        ("서버로 간 글", ssh_stdin(&e, "demo-server")),
    ];
    for (place, text) in &places {
        for marker in ["demo-secret-token", "demo-cred"] {
            assert!(!text.contains(marker), "{place}에 {marker}: {text}");
        }
    }
}

// 한 번 읽은 개인 서버에서 ssh가 글 한 줄과 끝 값 1만 답하면, 그 장비는 닿았지만 읽지 못한 것(no-answer)으로 적히고 deploy는 앞
// 점검의 값 그대로, 앞의 deploy.* 결과는 표시와 함께 남습니다. 경고는 장비 경고 한 줄뿐이고 0으로 끝납니다(설계 3145의 ⑤).
// 서버에 프로그램 항목이 없어도 그렇습니다.
#[test]
fn an_answer_of_one_line_keeps_the_last_deploy() {
    let e = TestEnv::new();
    let token_id = "deploy.repo-token:demo-server/demo-blog";
    credentialed_server(&e);
    sysops(&e).arg("check").assert().success();
    let before = report(&e, "personal");
    let before_server = section(&before, "demo-server").clone();
    let before_token = finding(&before, token_id).clone();
    assert_eq!(before_server["deploy"]["state"], "read", "{before_server}");
    assert_eq!(deploy_ids(&before), [token_id], "{before}");
    fake_ssh(&e, "printf '%s\\n' 'demo-one-line'\nexit 1");
    let out = sysops(&e).arg("check").assert().success();

    let after = report(&e, "personal");
    let server = section(&after, "demo-server");
    assert_eq!(server["state"], "unread", "{server}");
    assert_eq!(server["reason"], "no-answer", "{server}");
    for key in ["checkedAt", "programs", "deploy"] {
        assert_eq!(server[key], before_server[key], "{key}: {server}");
    }
    // 지난 결과는 이름과 마지막으로 본 때가 그대로이고 증거 끝에 표시가 한 번 붙습니다.
    assert_eq!(deploy_ids(&after), [token_id], "{after}");
    let token = finding(&after, token_id);
    let mut evidence = before_token["evidence"].as_array().unwrap().clone();
    evidence.push(json!(
        "이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다"
    ));
    assert_eq!(token["evidence"], json!(evidence), "{token}");
    assert_eq!(token["lastSeen"], before_token["lastSeen"], "{token}");
    // 닫힌 조회 주소의 경고는 세지 않고 그 서버의 경고만 셉니다. 떠 있는 것의 경고(경고: demo-server 서버에 …)는 없습니다.
    let err = stderr(&out);
    let warnings: Vec<&str> = err
        .lines()
        .filter(|l| l.starts_with("경고: demo-server"))
        .collect();
    assert_eq!(
        warnings,
        [
            "경고: demo-server 장비에 닿았지만 읽지 못했습니다. 장비에 닿았지만 점검 답을 끝까지 받지 못했습니다. 지난 결과를 그대로 둡니다"
        ],
        "{err}"
    );
    let text = stdout(&out);
    let line = text
        .lines()
        .find(|l| l.contains("서버 폴더의 원격 주소에 인증 정보가 들어 있음"));
    let line = line.unwrap_or_else(|| panic!("{text}"));
    assert!(line.ends_with(" (지난 결과)"), "{text}");
}

// 배포의 두 꼴을 지어낸 값으로 봅니다. 저장소의 아래 폴더에 compose 파일을 둔 여섯짜리
// 묶음에서 이미지 다섯이 끝 커밋 앞 12자를 꼬리표로 달고, 그 가운데 하나는 남의 저장소의 소스 라벨을, 하나는 버전 꼬리표를 지녔습니다.
// 여섯 모두 폴더의 원격으로 이어지고 넷이 같은 커밋을 말하며, 말 없는 둘을 세지 않습니다. 서버에는 프로그램 항목이 없습니다.
#[test]
fn the_two_deploy_shapes_link_by_the_folder_remote() {
    let e = TestEnv::new();
    write_blog_config(&e);
    let repo = other_home(&e).join("dev").join("demo-blog");
    let head = server_repo(&e, &repo, "https://example.com/demo/demo-blog.git");
    let compose = repo.join("deploy");
    std::fs::create_dir_all(&compose).unwrap();
    let tag = &head[..12];
    let built = |name: &'static str, service: &'static str| FakeContainer {
        name,
        service,
        image: format!("demo-stack-{service}:{tag}"),
        source: "",
    };
    let mut proxy = built("demo-stack-proxy-1", "proxy");
    proxy.source = "https://example.com/demo-base/demo-proxy";
    let db = FakeContainer {
        name: "demo-stack-db-1",
        service: "db",
        image: "demo-db:16.4".to_string(),
        source: "",
    };
    let containers = [
        built("demo-stack-web-1", "web"),
        built("demo-stack-api-1", "api"),
        built("demo-stack-worker-1", "worker"),
        built("demo-stack-cron-1", "cron"),
        proxy,
        db,
    ];
    fake_docker(&e, "demo-stack", &compose, &containers);
    git_bridge(&e);
    fake_ssh(&e, &read_for_real(&e));
    let out = sysops(&e).arg("check").assert().success();

    assert_eq!(tripped(&e), Vec::<String>::new());
    let personal = report(&e, "personal");
    let server = section(&personal, "demo-server");
    assert_eq!(server["programs"], json!([]), "{server}");
    let deploy = &server["deploy"];
    assert_eq!(deploy["state"], "read", "{deploy}");
    assert_eq!(deploy["readAt"], deploy["triedAt"], "{deploy}");
    assert_eq!(deploy["unsorted"], 0, "{deploy}");
    assert_eq!(deploy["withheld"], 0, "{deploy}");
    assert_eq!(deploy["unregistered"], json!([]), "{deploy}");
    let projects = deploy["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 1, "{deploy}");
    let blog = &projects[0];
    assert_eq!(blog["name"], "demo-blog", "{blog}");
    assert_eq!(blog["linkedBy"], "folder-remote", "{blog}");
    assert_eq!(blog["lastSeenAt"], deploy["readAt"], "{blog}");
    assert_eq!(
        blog["commit"],
        json!({"value": tag, "source": "image-tag", "partial": false}),
        "{blog}"
    );
    assert_eq!(blog["compare"]["result"], "not-comparable", "{blog}");
    assert_eq!(blog["compare"]["reason"], "no-folder", "{blog}");
    assert_eq!(
        blog["folders"],
        json!([{"path": "~/dev/demo-blog/deploy", "branch": "main"}]),
        "{blog}"
    );
    // 컨테이너는 이름 순이고, 꼬리표로 말한 넷만 커밋을 지닙니다.
    let rows = blog["containers"].as_array().unwrap();
    let commits: Vec<Value> = rows
        .iter()
        .map(|c| json!([c["name"], c["commit"]]))
        .collect();
    assert_eq!(
        commits,
        [
            json!(["demo-stack-api-1", tag]),
            json!(["demo-stack-cron-1", tag]),
            json!(["demo-stack-db-1", null]),
            json!(["demo-stack-proxy-1", null]),
            json!(["demo-stack-web-1", tag]),
            json!(["demo-stack-worker-1", tag]),
        ],
        "{blog}"
    );
    // 있어야 하는 것: 장비 줄 아래에 떠 있는 것의 줄 둘이 있습니다.
    let text = stdout(&out);
    let short = &head[..7];
    assert!(
        text.contains(&format!(
            "\n장비 demo-server: 프로그램 0개 읽음 (방금)\n  떠 있는 프로젝트 1개 (방금)\n  demo-blog: 견줄 수 없음 (system-ops를 켠 장비에 폴더 없음) · 반영 {short} (이미지 꼬리표) · 컨테이너 6개\n"
        )),
        "{text}"
    );
    // 없어야 하는 것: 떠 있는 것의 결과도 그 서버의 경고도 없습니다(모두 도는 중이고, 견주지 못한 것은 어긋남이 아닙니다).
    assert_eq!(deploy_ids(&personal), Vec::<String>::new(), "{personal}");
    let err = stderr(&out);
    assert!(
        !err.lines().any(|l| l.starts_with("경고: demo-server")),
        "{err}"
    );
}

// SYSTEM_OPS_SSH_CONFIG가 있으면 점검은 그 파일을 ssh 인자의 맨 앞 -F로 줍니다.
#[test]
fn check_hands_the_ssh_config_file_to_ssh() {
    let e = TestEnv::new();
    write_config(
        &e,
        &format!("{THIS_MAC}\n{}\n{MINI_PROGRAMS}", mini("demo-mini")),
    );
    fake_ssh(&e, &read_for_real(&e));
    let file = e.path("ssh-config");
    std::fs::write(&file, "Host demo-mini\n").unwrap();
    sysops(&e)
        .arg("check")
        .env("SYSTEM_OPS_SSH_CONFIG", &file)
        .assert()
        .success();

    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(
        calls[0].starts_with(&format!("[-F][{}][-T]", file.display())),
        "{calls:?}"
    );
    assert!(
        calls[0].ends_with("[--][demo-mini][/bin/sh][-s]"),
        "{calls:?}"
    );
}

// SYSTEM_OPS_SSH_CONFIG가 없거나 빈 값이면 점검은 ssh에 -F를 주지 않습니다.
#[test]
fn check_without_the_variable_gives_ssh_no_config_file() {
    let e = TestEnv::new();
    write_config(
        &e,
        &format!("{THIS_MAC}\n{}\n{MINI_PROGRAMS}", mini("demo-mini")),
    );
    fake_ssh(&e, &read_for_real(&e));
    sysops(&e).arg("check").assert().success();
    sysops(&e)
        .arg("check")
        .env("SYSTEM_OPS_SSH_CONFIG", "")
        .assert()
        .success();

    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 2, "{calls:?}");
    for call in &calls {
        assert!(call.starts_with("[-T]"), "{calls:?}");
        assert!(!call.contains("[-F]"), "{calls:?}");
    }
}

// 설정 파일의 ssh 별칭이 규칙에 어긋나면 점검은 설정을 읽을 때 멈추고, ssh를 띄우지 않고 보고서 폴더도 만들지 않습니다.
#[test]
fn a_bad_alias_in_the_file_never_starts_ssh() {
    // ssh를 띄우기 바로 앞에서 별칭을 다시 보는 길은 설정을 읽을 때 먼저 멈추므로 명령으로 닿지 않아 src/reach의 단위 시험이 봅니다.
    for alias in ["-oProxyCommand=demo", "demo mini"] {
        let e = TestEnv::new();
        write_config(&e, &format!("{THIS_MAC}\n{}\n{MINI_PROGRAMS}", mini(alias)));
        // 불리지 않아야 하는 ssh도 가짜를 두어, 잘못 불려도 진짜 ssh는 뜨지 않게 합니다.
        fake_ssh(&e, REFUSED);
        let out = sysops(&e).arg("check").assert().failure().code(1);

        let err = stderr(&out);
        assert!(
            err.lines().any(|l| l.starts_with("오류: ")
                && l.contains("장비 demo-mini의 ssh 별칭이 올바르지 않습니다: 영문·숫자와 . _ @ - 만 쓸 수 있고 - 로 시작할 수 없습니다.")),
            "{alias}: {err}"
        );
        assert_eq!(ssh_calls(&e), Vec::<String>::new(), "{alias}");
        assert!(!e.data().join("reports").exists(), "{alias}");
    }
}

// 장비와 프로그램을 등록하고 고치는 명령은 다른 장비에 접속하지 않습니다. ssh 별칭의 오타는 다음 점검에서 닿지 못함으로 드러납니다.
#[test]
fn registering_a_device_or_a_program_starts_no_ssh() {
    let e = TestEnv::new();
    write_config(&e, THIS_MAC);
    // 불리지 않아야 하는 ssh도 가짜를 두어, 잘못 불려도 진짜 ssh는 뜨지 않게 합니다.
    fake_ssh(&e, REFUSED);
    for line in [
        "device add demo-mini --kind pc --scope company --ssh demo-mini",
        "item add program demo-ver --device demo-mini",
        "device edit demo-mini --ssh demo-alias",
    ] {
        sysops(&e).args(line.split(' ')).assert().success();
        assert_eq!(ssh_calls(&e), Vec::<String>::new(), "{line}");
    }
}

// 이 장비의 이름을 바꾸거나 이 장비 표시를 옮긴 바로 뒤의 점검은 옛 이름이나 읽지 않게 된 장비의 구역을 남기지 않습니다.
#[test]
fn a_check_right_after_renaming_or_moving_this_device_leaves_no_old_section() {
    let e = TestEnv::new();
    write_config(
        &e,
        &format!("{THIS_MAC}\n{}\n{MINI_PROGRAMS}", mini("demo-mini")),
    );
    fake_ssh(&e, &read_for_real(&e));
    sysops(&e).arg("check").assert().success();
    let local = report(&e, "local");
    assert_eq!(device_names(&local), ["demo-mac", "demo-mini"], "{local}");

    // 명령이 곧바로 지우는 것은 보지 않고 그 뒤 점검의 결과만 봅니다.
    // 이름을 바꾸면 표시도 새 이름을 따라갑니다.
    sysops(&e)
        .args(["device", "edit", "demo-mac", "--name", "demo-server"])
        .assert()
        .success();
    sysops(&e).arg("check").assert().success();
    let local = report(&e, "local");
    assert_eq!(
        device_names(&local),
        ["demo-server", "demo-mini"],
        "{local}"
    );
    let saved = report_text(&e, "local");
    assert!(!saved.contains("demo-mac"), "{saved}");
    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 2, "{calls:?}");
    // demo-mini는 이 장비로 ssh 없이 읽히고, 별칭도 프로그램도 없는 demo-server는 구역이 남지 않습니다.
    // 이 장비가 된 demo-mini는 hermetic_env가 준 /bin/sh와 임시 홈으로 읽히므로(시험을 돌리는 계정의 셸 시작 파일은 돌지 않습니다) 이 걸음은 줄의 상태를 보지 않습니다.
    sysops(&e)
        .args(["device", "this", "demo-mini"])
        .assert()
        .success();
    sysops(&e).arg("check").assert().success();
    let local = report(&e, "local");
    assert_eq!(device_names(&local), ["demo-mini"], "{local}");
    let saved = report_text(&e, "local");
    assert!(!saved.contains("demo-server"), "{saved}");
    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 2, "{calls:?}");
    // 표시가 떠난 demo-mini는 ssh 별칭과 프로그램이 있어 다시 ssh로 읽힙니다.
    sysops(&e)
        .args(["device", "this", "demo-server"])
        .assert()
        .success();
    sysops(&e).arg("check").assert().success();
    let local = report(&e, "local");
    assert_eq!(
        device_names(&local),
        ["demo-server", "demo-mini"],
        "{local}"
    );
    assert_eq!(
        row(section(&local, "demo-mini"), "demo-ver")["version"],
        "1.2.3",
        "{local}"
    );
    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert!(
        calls[2].ends_with("[--][demo-mini][/bin/sh][-s]"),
        "{calls:?}"
    );
}

// 표시 글을 넣은 개인·회사 프로젝트를 등록하고 점검해도, 개인 서버로 가는 글과 ssh 인자에는 프로젝트의 이름, 폴더, 원격, 기준 가지가
// 그대로도 16진수로 싼 꼴로도 없습니다. 그 글에는 그 서버에 등록한 프로그램의 명령이 16진수로 들어 있습니다.
#[test]
fn nothing_about_a_project_is_sent_to_the_server() {
    let e = TestEnv::new();
    // 개인 프로젝트의 것은 모두 demo-blog-로, 회사 프로젝트의 것은 모두 demo-shop-으로 시작합니다. 원격은 호스트, 주인, 저장소가 다 그렇습니다.
    let blog_remote = "git@demo-blog-host.example.com:demo-blog-owner/demo-blog-remote.git";
    let shop_remote = "git@demo-shop-host.example.com:demo-shop-owner/demo-shop-remote.git";
    for (folder, remote, base) in [
        ("demo-blog-folder", blog_remote, "demo-blog-base"),
        ("demo-shop-folder", shop_remote, "demo-shop-base"),
    ] {
        // 폴더의 저장소에 등록한 것과 같은 원격을 적고 기준 가지를 받아 둔 꼴로 만들어, 프로젝트가 끝까지 읽히게 합니다. 원격에는 닿지 않습니다.
        let dir = e.path("home").join("code").join(folder);
        e.init_repo_with_commit(&dir);
        e.git(&dir, &["remote", "add", "origin", remote]);
        let base_ref = format!("refs/remotes/origin/{base}");
        e.git(&dir, &["update-ref", &base_ref, "HEAD"]);
    }
    let identity = "[identity]\npersonal_github_logins = [\"demo-blog-owner\"]\n";
    let server = "[[devices]]\nname = \"demo-server\"\nkind = \"server\"\nscope = \"personal\"\nssh = \"demo-server\"\n";
    let server_program =
        "[[items]]\ndevice = \"demo-server\"\nkind = \"program\"\nname = \"demo-ver\"\n";
    let projects = format!(
        "[[projects]]\nname = \"demo-blog-name\"\nscope = \"personal\"\n\
         remote = \"{blog_remote}\"\nbase = \"demo-blog-base\"\n\
         path = \"~/code/demo-blog-folder\"\ndeployed = \"demo-server\"\n\n\
         [[projects]]\nname = \"demo-shop-name\"\nscope = \"company\"\n\
         remote = \"{shop_remote}\"\nbase = \"demo-shop-base\"\n\
         path = \"~/code/demo-shop-folder\"\n"
    );
    write_config(
        &e,
        &format!("{identity}\n{THIS_MAC}\n{server}\n{server_program}\n{projects}"),
    );
    fake_ssh(&e, &read_for_real(&e));
    sysops(&e).arg("check").assert().success();

    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(
        calls[0].ends_with("[--][demo-server][/bin/sh][-s]"),
        "{calls:?}"
    );
    // 있어야 하는 것: 점검은 두 프로젝트를 건너뛰지 않고 적어 둔 기준 가지로 읽어 저마다의 보고서에 적었습니다.
    let personal = report(&e, "personal");
    let blog = &personal["projects"][0];
    assert_eq!(blog["name"], "demo-blog-name", "{personal}");
    assert_eq!(blog["git"]["branch"], "demo-blog-base", "{personal}");
    let local = report(&e, "local");
    let shop = &local["projects"][0];
    assert_eq!(shop["name"], "demo-shop-name", "{local}");
    assert_eq!(shop["git"]["branch"], "demo-shop-base", "{local}");
    // 있어야 하는 것: 서버로 간 글에는 그 서버의 프로그램 명령이 16진수로 들어 있습니다.
    let sent = ssh_stdin(&e, "demo-server");
    let asked = format!("fq_item 0 {}\n", hex("demo-ver"));
    assert!(sent.contains(&asked), "{sent}");
    for mark in ["demo-blog-", "demo-shop-"] {
        for needle in [mark.to_string(), hex(mark)] {
            assert!(!sent.contains(&needle), "서버로 간 글에 {mark}: {sent}");
            assert!(!calls[0].contains(&needle), "ssh 인자에 {mark}: {calls:?}");
        }
    }
}

// 회사 서버로 가는 글은 등록한 프로그램만 묻는 스크립트입니다. docker, git, fqd_라는 글이 없습니다.
#[test]
fn a_company_server_gets_the_stage_six_script() {
    let e = TestEnv::new();
    let work = "[[devices]]\nname = \"demo-work\"\nkind = \"server\"\nscope = \"company\"\nssh = \"demo-work\"\n";
    let server = "[[devices]]\nname = \"demo-server\"\nkind = \"server\"\nscope = \"personal\"\nssh = \"demo-server\"\n";
    let work_program =
        "[[items]]\ndevice = \"demo-work\"\nkind = \"program\"\nname = \"demo-ver\"\n";
    let server_program =
        "[[items]]\ndevice = \"demo-server\"\nkind = \"program\"\nname = \"demo-ver\"\n";
    write_config(
        &e,
        &format!("{THIS_MAC}\n{work}\n{server}\n{work_program}\n{server_program}"),
    );
    fake_ssh(&e, &read_for_real(&e));
    sysops(&e).arg("check").assert().success();

    // 두 장비를 나란히 읽어 줄의 차례가 정해져 있지 않으므로 정렬해서 봅니다.
    let mut calls = ssh_calls(&e);
    calls.sort();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(
        calls[0].ends_with("[--][demo-server][/bin/sh][-s]"),
        "{calls:?}"
    );
    assert!(
        calls[1].ends_with("[--][demo-work][/bin/sh][-s]"),
        "{calls:?}"
    );
    // 있어야 하는 것: 두 서버가 저마다 제 프로그램을 묻는 스크립트를 끝까지 받았습니다.
    let asked = format!("fq_item 0 {}\n", hex("demo-ver"));
    for alias in ["demo-work", "demo-server"] {
        let sent = ssh_stdin(&e, alias);
        assert!(sent.contains(&asked), "{alias}: {sent}");
        assert!(
            sent.ends_with("\n</dev/null fq_main\nexit 0\n}\n"),
            "{alias}: {sent}"
        );
    }
    let sent = ssh_stdin(&e, "demo-work");
    for word in ["docker", "git", "fqd_"] {
        assert!(!sent.contains(word), "회사 서버로 간 글에 {word}: {sent}");
    }
    // 회사 서버로 간 글에는 기록을 읽는 걸음의 몸과 기록 파일의 경로가 없고, 묻지 않을 때의 빈 몸만 있습니다(결정 25).
    assert!(!sent.contains("\nfq_uplog() {\n"), "{sent}");
    assert!(!sent.contains("updates.log"), "{sent}");
    assert!(sent.contains("\nfq_uplog() { :; }\n"), "{sent}");
    // 묻기를 켠 뒤: 회사 서버로 간 글의 걸음은 아무것도 하지 않는 한 줄이고, 개인 서버로 간 글에는 걸음의 몸이 있습니다.
    assert!(sent.contains("\nfq_deploy() { :; }\n"), "{sent}");
    let personal = ssh_stdin(&e, "demo-server");
    for part in [
        "\n# system-ops deploy v1. ",
        "\nfq_deploy() {\n",
        "docker",
        "git",
        "fqd_",
        "\n# system-ops uplog v1. ",
        "\nfq_uplog() {\n",
    ] {
        assert!(
            personal.contains(part),
            "개인 서버로 간 글에 {part:?}가 없습니다: {personal}"
        );
    }
    assert!(!personal.contains("fq_deploy() { :; }"), "{personal}");
    // 임시 홈의 PATH에는 docker가 없어 걸음이 docker도 git도 부르지 않습니다. 발 걸림 폴더의 것도 불리지 않습니다.
    assert_eq!(tripped(&e), Vec::<String>::new());
    // 두 장비가 함께 쓰는 다른 홈에는 상태 폴더가 없습니다. 물은 개인 서버의 구역에는 칸(없음)이 있고, 회사 서버의 구역에는 칸이 없습니다.
    assert_eq!(
        section(&report(&e, "personal"), "demo-server")["updateLog"]["state"],
        "absent"
    );
    assert_eq!(
        section(&report(&e, "local"), "demo-work").get("updateLog"),
        None
    );
}

// 개인 서버에 적힌 ssh 별칭이 회사 서버에 적힌 것과 글자 그대로 같으면, 그 별칭으로 가는 글은 그 서버의 프로그램만 묻고
// 떠 있는 것과 기록의 걸음은 빈 몸입니다(그 별칭으로 가는 접속은 회사 서버에 닿습니다). 제 별칭의 개인 서버로 가는 글에는 걸음의 몸이 있습니다.
// 프로그램 항목이 없으면 그 서버에는 잇지 않습니다.
#[test]
fn a_personal_server_on_a_company_servers_alias_gets_no_deploy_step() {
    let work = "[[devices]]\nname = \"demo-work\"\nkind = \"server\"\nscope = \"company\"\nssh = \"demo-work\"\n";
    let twin = "[[devices]]\nname = \"demo-twin\"\nkind = \"server\"\nscope = \"personal\"\nssh = \"demo-work\"\n";
    let twin_program =
        "[[items]]\ndevice = \"demo-twin\"\nkind = \"program\"\nname = \"demo-ver\"\n";

    // 회사 서버 demo-work는 프로그램 항목이 없어 읽지 않고, demo-twin과 demo-server를 읽습니다.
    let e = TestEnv::new();
    write_config(
        &e,
        &format!("{THIS_MAC}\n{work}\n{twin}\n{PERSONAL_SERVER}\n{twin_program}"),
    );
    fake_ssh(&e, &read_for_real(&e));
    sysops(&e).arg("check").assert().success();
    // 두 장비를 나란히 읽어 줄의 차례가 정해져 있지 않으므로 정렬해서 봅니다.
    let mut calls = ssh_calls(&e);
    calls.sort();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(
        calls[0].ends_with("[--][demo-server][/bin/sh][-s]"),
        "{calls:?}"
    );
    assert!(
        calls[1].ends_with("[--][demo-work][/bin/sh][-s]"),
        "{calls:?}"
    );
    let sent = ssh_stdin(&e, "demo-work");
    assert!(
        sent.contains(&format!("fq_item 0 {}\n", hex("demo-ver"))),
        "{sent}"
    );
    assert!(
        sent.ends_with("\n</dev/null fq_main\nexit 0\n}\n"),
        "{sent}"
    );
    assert!(sent.contains("\nfq_deploy() { :; }\n"), "{sent}");
    assert!(sent.contains("\nfq_uplog() { :; }\n"), "{sent}");
    for word in ["docker", "git", "fqd_", "updates.log"] {
        assert!(!sent.contains(word), "demo-work로 간 글에 {word}: {sent}");
    }
    let personal = ssh_stdin(&e, "demo-server");
    for part in [
        "\n# system-ops deploy v1. ",
        "\nfq_deploy() {\n",
        "docker",
        "fqd_",
    ] {
        assert!(
            personal.contains(part),
            "개인 서버로 간 글에 {part:?}가 없습니다: {personal}"
        );
    }
    assert!(!personal.contains("fq_deploy() { :; }"), "{personal}");

    // 프로그램 항목이 없으면 demo-twin에는 잇지 않고 demo-server에만 잇습니다.
    let e = TestEnv::new();
    write_config(
        &e,
        &format!("{THIS_MAC}\n{work}\n{twin}\n{PERSONAL_SERVER}"),
    );
    fake_ssh(&e, &read_for_real(&e));
    sysops(&e).arg("check").assert().success();
    let calls = ssh_calls(&e);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(
        calls[0].ends_with("[--][demo-server][/bin/sh][-s]"),
        "{calls:?}"
    );
}

// 다른 장비의 홈이 정한 PATH는 그 홈의 bin 하나뿐입니다. 가짜 ssh가 준 바탕 PATH의 맨 앞 폴더(발 걸림)에만 있는 프로그램은
// 없는 것으로 적히고 불리지 않습니다.
#[test]
fn the_other_home_gives_a_path_of_one_folder() {
    let e = TestEnv::new();
    let trip_program =
        "[[items]]\ndevice = \"demo-mini\"\nkind = \"program\"\nname = \"demo-trip\"\n";
    write_config(
        &e,
        &format!(
            "{THIS_MAC}\n{}\n{MINI_PROGRAMS}\n{trip_program}",
            mini("demo-mini")
        ),
    );
    let trip = trip_dir(&e);
    let body = read_for_real(&e);
    // 있어야 하는 것: 발 걸림 폴더가 가짜 ssh가 띄우는 셸의 바탕 PATH 맨 앞에 있습니다.
    assert!(
        body.contains(&format!(" PATH='{}':/usr/bin:/bin ", trip.display())),
        "{body}"
    );
    fake_ssh(&e, &body);
    sysops(&e).arg("check").assert().success();

    assert_eq!(tripped(&e), Vec::<String>::new());
    let local = report(&e, "local");
    let mini = section(&local, "demo-mini");
    assert_eq!(row(mini, "demo-trip")["status"], "absent", "{mini}");
    // 있어야 하는 것: 그 홈의 bin은 PATH에 있어 거기 둔 프로그램은 읽힙니다.
    assert_eq!(mini["shellPath"], "ok", "{mini}");
    assert_eq!(row(mini, "demo-ver")["version"], "1.2.3", "{mini}");
    // 있어야 하는 것: 발 걸림은 불리면 제 이름을 적습니다.
    let status = Command::new(trip.join("demo-trip")).status().unwrap();
    assert_eq!(status.code(), Some(64));
    assert_eq!(tripped(&e), ["demo-trip"]);
}
