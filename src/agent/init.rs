// system-ops agent init <봇 폴더>: 봇 폴더에 Claude Code의 훅 설정(설계 6.11)을 쓰고, 데이터 폴더에 봇 폴더를 적어 둡니다.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::agent::allow::{exe_ok, guard_command};
use crate::net::cache::write_private;

// 데이터 폴더에 봇 폴더를 적어 두는 파일입니다. agent list가 읽습니다.
pub const BOT_FILE: &str = "agent-bot.json";
// 표준 출력의 둘째 줄입니다. 오르카의 명령 글자는 찍지 않고 README로 보냅니다.
pub const NEXT_LINE: &str =
    "다음 걸음은 README의 \"늘 켜 둔 맥에 설치하고 오르카에 연결하기\"입니다";

// init이 견주고 쓰는 자리입니다. exe는 돌고 있는 실행 파일의 풀어 쓴 경로이고, 읽지 못했으면 None입니다.
pub struct Places<'a> {
    pub home: &'a Path,
    pub config_dir: &'a Path,
    pub data_dir: &'a Path,
    pub exe: Option<&'a str>,
}

// 잘 끝난 꼴입니다. 경로는 훅 설정 파일의 것입니다.
#[derive(Debug, PartialEq, Eq)]
pub enum Done {
    Written(PathBuf),
    Same(PathBuf),
}

// 거절의 꼴입니다. 글은 표준 오류의 `오류: ` 뒤에 찍힙니다.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("봇 폴더가 없습니다: {}", .0.display())]
    NoFolder(PathBuf),
    #[error("홈 폴더는 봇 폴더로 쓸 수 없습니다")]
    Home,
    #[error("이 폴더는 봇 폴더로 쓸 수 없습니다: {0}를 품고 있습니다")]
    Holds(&'static str),
    #[error("실행 파일의 경로에 쓸 수 없는 글자가 있습니다(영문, 숫자, ., _, -, / 만 됩니다)")]
    BadExe,
    #[error("이미 다른 설정이 있습니다: {}. 지우거나 손으로 합친 뒤 다시 하세요", .0.display())]
    Different(PathBuf),
    #[error("{0:#}")]
    Io(anyhow::Error),
}

// 데이터 폴더에 적어 둔 봇 폴더를 읽은 꼴입니다.
#[derive(Debug, PartialEq, Eq)]
pub enum BotRead {
    Missing,
    Broken,
    Dir(PathBuf),
}

// 봇 폴더의 .claude/settings.json에 쓰는 값입니다(설계 6.11). <exe>만 채우고 permissions.deny는 두지 않습니다.
pub fn settings_value(exe: &str) -> Value {
    json!({
        "hooks": {
            "PreToolUse": [{
                "matcher": "*",
                "hooks": [{
                    "type": "command",
                    "command": guard_command(exe),
                    "timeout": 10,
                    "onFailure": "block"
                }]
            }]
        },
        "permissions": { "disableBypassPermissionsMode": "disable" },
        "disableAutoMode": "disable",
        "env": { "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS": "1" }
    })
}

// 새로 쓸 때의 글입니다: 들여 쓴 JSON에 줄바꿈 하나.
pub fn settings_text(exe: &str) -> String {
    let text =
        serde_json::to_string_pretty(&settings_value(exe)).expect("JSON 값은 언제나 글로 바뀝니다");
    format!("{text}\n")
}

// 봇 폴더에 훅 설정을 씁니다. 차례: 실행 파일의 경로 → 봇 폴더가 있는가 → 홈이나 지킬 폴더를 품는가 →
// .claude가 링크인가 → 있는 설정과 견주기 → 쓰기 → 데이터 폴더에 봇 폴더를 적기.
// 다른 설정이 있으면 아무것도 쓰지 않습니다. 봇 폴더는 만들지 않습니다(봇은 오르카가 만듭니다).
pub fn init(bot: &Path, places: &Places) -> Result<Done, Refused> {
    let exe = match places.exe {
        Some(exe) if exe_ok(exe) => exe,
        _ => return Err(Refused::BadExe),
    };
    if !bot.is_dir() {
        return Err(Refused::NoFolder(bot.to_path_buf()));
    }
    // 견주는 것은 모두 링크를 푼 경로입니다. 링크로 준 봇 폴더가 홈을 가리켜도 홈으로 봅니다.
    let bot = std::fs::canonicalize(bot).map_err(|e| {
        io(
            e,
            format!("봇 폴더의 경로를 풀 수 없습니다: {}", bot.display()),
        )
    })?;
    // 글자로 견주고, 링크가 아닌 다른 이름(macOS의 /System/Volumes/Data 아래)도 잡도록 같은 폴더인지도 봅니다.
    if resolved(places.home) == bot || same_dir(places.home, &bot) {
        return Err(Refused::Home);
    }
    let held = [
        ("설정 폴더", Some(places.config_dir.to_path_buf())),
        ("데이터 폴더", Some(places.data_dir.to_path_buf())),
        (".ssh", Some(places.home.join(".ssh"))),
        (
            "실행 파일의 폴더",
            Path::new(exe).parent().map(Path::to_path_buf),
        ),
    ];
    for (word, place) in held {
        if place.is_some_and(|place| {
            let place = resolved(&place);
            place.starts_with(&bot) || place.ancestors().any(|at| same_dir(at, &bot))
        }) {
            return Err(Refused::Holds(word));
        }
    }
    let dot = bot.join(".claude");
    let settings = dot.join("settings.json");
    // .claude가 링크이면 읽지도 쓰지도 않습니다. 그 링크가 봇 폴더 밖(홈의 .claude 같은 곳)을 가리키면
    // 모든 도구를 막는 훅이 거기에 쓰이기 때문입니다. 거절의 글에는 링크 자신의 경로를 보입니다.
    if std::fs::symlink_metadata(&dot).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(Refused::Different(dot));
    }
    let done = match std::fs::read_to_string(&settings) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(value) if value == settings_value(exe) => Done::Same(settings),
            _ => return Err(Refused::Different(settings)),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if !dot.exists() {
                std::fs::create_dir(&dot)
                    .map_err(|e| io(e, format!("폴더를 만들 수 없습니다: {}", dot.display())))?;
            }
            write_private(&settings, &settings_text(exe), "훅 설정").map_err(Refused::Io)?;
            Done::Written(settings)
        }
        Err(_) => return Err(Refused::Different(settings)),
    };
    let (data_dir, bot_file) = (places.data_dir, places.data_dir.join(BOT_FILE));
    crate::net::cache::create_private_dir(data_dir).map_err(|e| {
        io(
            e,
            format!("폴더를 만들 수 없습니다: {}", data_dir.display()),
        )
    })?;
    // 경로가 UTF-8이 아니어서 JSON의 글로 바꾸지 못하면 쓰지 못한 것으로 봅니다.
    let body = serde_json::to_value(&bot)
        .map(|dir| json!({ "dir": dir }).to_string())
        .map_err(|e| {
            io(
                e,
                format!("봇 폴더 기록을 쓸 수 없습니다: {}", bot_file.display()),
            )
        })?;
    write_private(&bot_file, &body, "봇 폴더 기록").map_err(Refused::Io)?;
    Ok(done)
}

// 읽기·쓰기의 실패에 무엇을 하던 중이었는지를 붙인 Io입니다.
fn io(e: impl std::error::Error + Send + Sync + 'static, doing: String) -> Refused {
    Refused::Io(anyhow::Error::from(e).context(doing))
}

// 견줄 자리의 링크를 푼 경로입니다. 아직 없는 자리(.ssh, 데이터 폴더)는 있는 데까지의 윗 폴더를 풀고 남은 이름을 붙입니다.
fn resolved(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    let mut rest = Vec::new();
    let mut at = path;
    while let (Some(parent), Some(name)) = (at.parent(), at.file_name()) {
        rest.push(name);
        if let Ok(mut real) = std::fs::canonicalize(parent) {
            real.extend(rest.iter().rev());
            return real;
        }
        at = parent;
    }
    path.to_path_buf()
}

// 두 경로가 같은 폴더(같은 장치의 같은 inode)인가입니다. 링크는 따라갑니다. 어느 쪽이든 읽지 못하면 아닙니다.
// macOS의 /System/Volumes/Data 아래 이름처럼 링크가 아니어서 canonicalize가 풀지 않는 다른 이름을 잡습니다.
pub fn same_dir(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

// 표준 출력의 두 줄입니다: 무엇을 했는지와 다음 걸음.
pub fn done_lines(done: &Done) -> [String; 2] {
    let first = match done {
        Done::Written(path) => format!("훅 설정을 썼습니다: {}", path.display()),
        Done::Same(path) => format!("이미 같은 설정이 있습니다: {}", path.display()),
    };
    [first, NEXT_LINE.to_string()]
}

// 데이터 폴더에 적어 둔 봇 폴더를 읽습니다. 파일이 없으면 Missing, 읽지 못하거나 풀리지 않거나
// dir이 절대 경로의 글이 아니면 Broken입니다.
pub fn read_bot(data_dir: &Path) -> BotRead {
    let text = match std::fs::read_to_string(data_dir.join(BOT_FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return BotRead::Missing,
        Err(_) => return BotRead::Broken,
    };
    let value: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => return BotRead::Broken,
    };
    match value.get("dir").and_then(Value::as_str).map(Path::new) {
        Some(dir) if dir.is_absolute() => BotRead::Dir(dir.to_path_buf()),
        _ => BotRead::Broken,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::allow::{allowed, exe_ok, guard_command};
    use crate::agent::prompt;
    use serde_json::json;
    use std::path::{Path, PathBuf};

    const EXE: &str = "/opt/demo-home/.local/bin/system-ops";

    #[test]
    fn the_settings_have_each_key_of_the_design() {
        let want = json!({ "hooks": { "PreToolUse": [{ "matcher": "*", "hooks": [{ "type": "command", "command": "/opt/demo-home/.local/bin/system-ops agent guard", "timeout": 10, "onFailure": "block" }] }] },
            "permissions": { "disableBypassPermissionsMode": "disable" }, "disableAutoMode": "disable", "env": { "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS": "1" } });
        // 칸 하나하나가 설계의 값이다
        assert_eq!(
            (settings_value(EXE), settings_text(EXE)),
            (
                want.clone(),
                format!("{}\n", serde_json::to_string_pretty(&want).unwrap())
            )
        );
        // 맨 위는 네 칸이고 permissions에는 그 한 칸뿐이다(deny가 없다)
        assert!(
            want["permissions"].get("deny").is_none()
                && want["permissions"].as_object().unwrap().len() == 1
                && want.as_object().unwrap().len() == 4
        );
    }

    #[test]
    fn the_hook_command_and_the_allowed_strings_share_the_exe() {
        let other = "/opt/demo-home/other/bin/system-ops";
        let command = settings_value(other)["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .to_string();
        let (exe, a) = (
            command.strip_suffix(" agent guard").unwrap(),
            allowed(other),
        );
        assert_eq!(
            (
                command.as_str(),
                exe,
                a.list.split(' ').next(),
                a.update.split(' ').next(),
                a.told.split(' ').next()
            ),
            (
                guard_command(other).as_str(),
                other,
                Some(other),
                Some(other),
                Some(other)
            )
        );
    }

    // 임시 폴더 안의 홈(home), 설정 폴더(config), 데이터 폴더(data), 봇 폴더(bot)입니다. 뿌리는 링크를 푼 경로입니다(macOS의 임시 폴더는 링크 아래에 있다).
    struct Rig {
        _tmp: tempfile::TempDir,
        root: PathBuf,
    }

    impl Rig {
        fn new() -> Rig {
            let tmp = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(tmp.path()).unwrap();
            ["home", "config", "data", "bot"]
                .iter()
                .for_each(|dir| std::fs::create_dir(root.join(dir)).unwrap());
            Rig { _tmp: tmp, root }
        }

        fn at(&self, name: &str) -> PathBuf {
            self.root.join(name)
        }

        fn run_as(&self, bot: &str, exe: Option<&str>) -> Result<Done, Refused> {
            init(
                &self.at(bot),
                &Places {
                    home: &self.at("home"),
                    config_dir: &self.at("config"),
                    data_dir: &self.at("data"),
                    exe,
                },
            )
        }

        fn run(&self, bot: &str) -> Result<Done, Refused> {
            self.run_as(bot, Some(EXE))
        }

        fn settings(&self) -> PathBuf {
            self.at("bot/.claude/settings.json")
        }

        fn bot_file(&self) -> PathBuf {
            self.at("data/agent-bot.json")
        }
    }

    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    // 거절의 글
    fn refused(got: Result<Done, Refused>) -> String {
        got.unwrap_err().to_string()
    }

    #[test]
    fn init_writes_the_settings_and_the_bot_file() {
        let r = Rig::new();
        std::os::unix::fs::symlink(r.at("bot"), r.at("link")).unwrap();
        // 데이터 폴더가 아직 없으면 만든다
        std::fs::remove_dir(r.at("data")).unwrap();
        // 링크로 줘도 풀어 쓴 경로다. .claude를 만들고 쓴다
        assert_eq!(r.run("link").unwrap(), Done::Written(r.settings()));
        assert_eq!(
            (
                std::fs::read_to_string(r.settings()).unwrap(),
                std::fs::read_to_string(r.bot_file()).unwrap()
            ),
            (
                settings_text(EXE),
                json!({ "dir": r.at("bot") }).to_string()
            )
        );
        assert_eq!(
            (
                mode(&r.settings()),
                mode(&r.bot_file()),
                read_bot(&r.at("data"))
            ),
            (0o600, 0o600, BotRead::Dir(r.at("bot")))
        );
        assert_eq!(
            done_lines(&Done::Written(r.settings())),
            [
                format!("훅 설정을 썼습니다: {}", r.settings().display()),
                "다음 걸음은 README의 \"늘 켜 둔 맥에 설치하고 오르카에 연결하기\"입니다"
                    .to_string()
            ]
        );
    }

    #[test]
    fn init_on_the_same_settings_says_so_and_rewrites_the_bot_file() {
        let r = Rig::new();
        std::fs::create_dir(r.at("bot/.claude")).unwrap();
        // 칸의 차례와 공백이 달라도 값이 같으면 같은 설정이다
        let same = r#"{"env":{"CLAUDE_CODE_DISABLE_BACKGROUND_TASKS":"1"},  "disableAutoMode":"disable", "permissions":{"disableBypassPermissionsMode":"disable"}, "hooks":{"PreToolUse":[{"hooks":[{"onFailure":"block","timeout":10,"command":"EXE agent guard","type":"command"}],"matcher":"*"}]}}"#.replace("EXE", EXE);
        std::fs::write(r.settings(), &same).unwrap();
        std::fs::write(r.bot_file(), r#"{"dir":"/opt/demo-home/old-bot"}"#).unwrap();
        // 설정 파일은 건드리지 않는다
        assert_eq!(
            (
                r.run("bot").unwrap(),
                std::fs::read_to_string(r.settings()).unwrap()
            ),
            (Done::Same(r.settings()), same)
        );
        // 다른 폴더가 적혀 있던 agent-bot.json이 바뀐다
        assert_eq!(
            (
                read_bot(&r.at("data")),
                done_lines(&Done::Same(r.settings()))[0].clone()
            ),
            (
                BotRead::Dir(r.at("bot")),
                format!("이미 같은 설정이 있습니다: {}", r.settings().display())
            )
        );
    }

    #[test]
    fn init_refuses_different_settings_and_leaves_both_files() {
        let r = Rig::new();
        std::fs::create_dir(r.at("bot/.claude")).unwrap();
        let want = format!(
            "이미 다른 설정이 있습니다: {}. 지우거나 손으로 합친 뒤 다시 하세요",
            r.settings().display()
        );
        // 훅의 경로가 다른 것, 칸이 하나 더 있는 것, 빈 객체. 없던 agent-bot.json은 없는 채다
        for other in [
            settings_text("/opt/demo-home/other/system-ops"),
            settings_text(EXE).replacen('{', "{\"model\":\"demo\",", 1),
            "{}".to_string(),
        ] {
            std::fs::write(r.settings(), &other).unwrap();
            assert_eq!(
                (
                    refused(r.run("bot")),
                    std::fs::read_to_string(r.settings()).unwrap(),
                    r.bot_file().exists()
                ),
                (want.clone(), other, false)
            );
        }
        // 있던 것은 그대로다
        std::fs::write(r.bot_file(), "demo").unwrap();
        assert_eq!(
            (
                refused(r.run("bot")),
                std::fs::read_to_string(r.bot_file()).unwrap()
            ),
            (want, "demo".to_string())
        );
    }

    #[test]
    fn a_settings_file_that_does_not_parse_counts_as_different() {
        let r = Rig::new();
        std::fs::create_dir(r.at("bot/.claude")).unwrap();
        for broken in ["", "{\"hooks\":", "demo"] {
            std::fs::write(r.settings(), broken).unwrap();
            assert!(
                matches!(r.run("bot"), Err(Refused::Different(path)) if path == r.settings()),
                "{broken:?}"
            );
            // 덮어쓰지 않는다
            assert_eq!(std::fs::read_to_string(r.settings()).unwrap(), broken);
        }
        // 읽지 못하는 것(그 자리의 폴더)도 다른 설정이다
        std::fs::remove_file(r.settings()).unwrap();
        std::fs::create_dir(r.settings()).unwrap();
        assert!(
            matches!(r.run("bot"), Err(Refused::Different(_)))
                && r.settings().is_dir()
                && !r.bot_file().exists()
        );
    }

    #[test]
    fn init_refuses_a_missing_bot_folder_and_does_not_make_it() {
        let r = Rig::new();
        std::fs::write(r.at("file"), "demo").unwrap();
        for name in ["none", "none/deeper", "file"] {
            assert_eq!(
                refused(r.run(name)),
                format!("봇 폴더가 없습니다: {}", r.at(name).display()),
                "{name}"
            );
        }
        assert!(
            !r.at("none").exists()
                && std::fs::read_to_string(r.at("file")).unwrap() == "demo"
                && !r.bot_file().exists()
        );
    }

    #[test]
    fn init_refuses_the_home_folder() {
        let r = Rig::new();
        assert_eq!(
            (
                refused(r.run("home")),
                r.at("home/.claude").exists(),
                r.bot_file().exists()
            ),
            (
                "홈 폴더는 봇 폴더로 쓸 수 없습니다".to_string(),
                false,
                false
            )
        );
    }

    #[test]
    fn init_refuses_a_folder_holding_config_data_ssh_or_the_exe() {
        let r = Rig::new();
        for dir in ["a/config", "b/data", "c/demo-home/.ssh", "d/bin"] {
            std::fs::create_dir_all(r.at(dir)).unwrap();
        }
        let exe = format!("{}/d/bin/system-ops", r.root.display());
        assert!(
            exe_ok(&exe),
            "임시 폴더의 경로에 허용 글에 쓸 수 없는 글자가 있습니다: {exe}"
        );
        let (home, config, data) = (r.at("c/demo-home"), r.at("a/config"), r.at("b/data"));
        let places = Places {
            home: &home,
            config_dir: &config,
            data_dir: &data,
            exe: Some(&exe),
        };
        // 네 가지마다 그 폴더 자신일 때와 그 위의 폴더일 때
        for (bot, word) in [
            ("a/config", "설정 폴더"),
            ("a", "설정 폴더"),
            ("b/data", "데이터 폴더"),
            ("b", "데이터 폴더"),
            ("c/demo-home/.ssh", ".ssh"),
            ("c", ".ssh"),
            ("d/bin", "실행 파일의 폴더"),
            ("d", "실행 파일의 폴더"),
        ] {
            assert_eq!(
                refused(init(&r.at(bot), &places)),
                format!("이 폴더는 봇 폴더로 쓸 수 없습니다: {word}를 품고 있습니다"),
                "{bot}"
            );
            assert!(!r.at(bot).join(".claude").exists() && !data.join(BOT_FILE).exists());
        }
        // .ssh가 아직 없고 홈을 링크로 줘도 홈 위의 폴더는 거절이다
        std::fs::remove_dir(r.at("c/demo-home/.ssh")).unwrap();
        std::os::unix::fs::symlink(&home, r.at("h")).unwrap();
        assert_eq!(
            refused(init(
                &r.at("c"),
                &Places {
                    home: &r.at("h"),
                    ..places
                }
            )),
            "이 폴더는 봇 폴더로 쓸 수 없습니다: .ssh를 품고 있습니다"
        );
    }

    #[test]
    fn a_bot_folder_that_links_to_the_home_is_refused() {
        let r = Rig::new();
        std::os::unix::fs::symlink(r.at("home"), r.at("to-home")).unwrap();
        // 설정 폴더를 품은 폴더(뿌리)를 가리키는 링크
        std::os::unix::fs::symlink(&r.root, r.at("bot/up")).unwrap();
        assert_eq!(
            (refused(r.run("to-home")), refused(r.run("bot/up"))),
            (
                "홈 폴더는 봇 폴더로 쓸 수 없습니다".to_string(),
                "이 폴더는 봇 폴더로 쓸 수 없습니다: 설정 폴더를 품고 있습니다".to_string()
            )
        );
        assert!(
            !r.at("home/.claude").exists() && !r.at(".claude").exists() && !r.bot_file().exists()
        );
        // 봇 폴더 안의 .claude가 홈의 .claude로 가는 링크여도 거절하고 그 안에 쓰지 않는다
        std::fs::create_dir(r.at("home/.claude")).unwrap();
        std::os::unix::fs::symlink(r.at("home/.claude"), r.at("bot/.claude")).unwrap();
        // 거절의 글은 링크 자신을 보입니다(링크가 가리키는 곳의 settings.json이 아닙니다)
        assert!(
            matches!(r.run("bot"), Err(Refused::Different(path)) if path == r.at("bot/.claude"))
        );
        assert!(!r.at("home/.claude/settings.json").exists() && !r.bot_file().exists());
    }

    #[test]
    fn same_dir_follows_links_and_is_false_for_a_missing_path() {
        let r = Rig::new();
        std::os::unix::fs::symlink(r.at("bot"), r.at("link")).unwrap();
        assert_eq!(
            [
                same_dir(&r.at("link"), &r.at("bot")),
                same_dir(&r.at("bot"), &r.at("bot")),
                same_dir(&r.at("home"), &r.at("bot")),
                same_dir(&r.at("none"), &r.at("bot")),
                same_dir(&r.at("bot"), &r.at("none")),
                same_dir(&r.at("none"), &r.at("none"))
            ],
            [true, true, false, false, false, false]
        );
    }

    // macOS에서 링크가 아니면서 같은 폴더를 가리키는 다른 이름(/System/Volumes/Data 아래)입니다. 없는 기계면 None입니다.
    #[cfg(target_os = "macos")]
    fn data_alias(path: &Path) -> Option<PathBuf> {
        let alias = Path::new("/System/Volumes/Data").join(path.strip_prefix("/").ok()?);
        alias.is_dir().then_some(alias)
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_bot_folder_given_by_its_data_alias_is_refused_for_the_home() {
        // 설정·데이터 폴더는 다른 임시 폴더에 두어, 뿌리가 품는 것은 홈(.ssh)뿐이다
        let (r, apart) = (Rig::new(), Rig::new());
        let (Some(home), Some(root)) = (data_alias(&r.at("home")), data_alias(&r.root)) else {
            return;
        };
        let (real_home, config, data) = (r.at("home"), apart.at("config"), apart.at("data"));
        let places = Places {
            home: &real_home,
            config_dir: &config,
            data_dir: &data,
            exe: Some(EXE),
        };
        // 홈 자신과 홈을 품은 폴더를 다른 이름으로 줘도 거절이다
        assert_eq!(
            (refused(init(&home, &places)), refused(init(&root, &places))),
            (
                "홈 폴더는 봇 폴더로 쓸 수 없습니다".to_string(),
                "이 폴더는 봇 폴더로 쓸 수 없습니다: .ssh를 품고 있습니다".to_string()
            )
        );
        assert!(
            !r.at("home/.claude").exists()
                && !r.at(".claude").exists()
                && !data.join(BOT_FILE).exists()
        );
    }

    #[test]
    fn an_exe_outside_the_rule_refuses_init_and_prompt() {
        let (r, text) = (
            Rig::new(),
            "실행 파일의 경로에 쓸 수 없는 글자가 있습니다(영문, 숫자, ., _, -, / 만 됩니다)",
        );
        for exe in [None, Some("/opt/demo home/system-ops"), Some("system-ops")] {
            // 없는 폴더보다 먼저다
            assert_eq!(
                (
                    refused(r.run_as("bot", exe)),
                    refused(r.run_as("none", exe))
                ),
                (text.to_string(), text.to_string()),
                "{exe:?}"
            );
            let (mut out, mut err) = (Vec::<u8>::new(), Vec::<u8>::new());
            assert_eq!(
                (
                    prompt::run(exe, &mut out, &mut err),
                    out,
                    String::from_utf8(err).unwrap()
                ),
                (1, Vec::new(), format!("오류: {text}\n"))
            );
        }
        // 아무것도 쓰지 않는다
        assert!(!r.at("bot/.claude").exists() && !r.bot_file().exists());
        // 견줌: 규칙 안의 경로면 지침 글을 찍고 0이다
        let (mut out, mut err) = (Vec::<u8>::new(), Vec::<u8>::new());
        assert_eq!(
            (prompt::run(Some(EXE), &mut out, &mut err), out, err),
            (0, prompt::prompt_text(EXE).into_bytes(), Vec::new())
        );
    }

    #[test]
    fn a_failed_bot_file_write_is_an_error() {
        let r = Rig::new();
        std::fs::remove_dir(r.at("data")).unwrap();
        // 데이터 폴더의 자리에 파일
        std::fs::write(r.at("data"), "demo").unwrap();
        let got = r.run("bot");
        assert!(matches!(got, Err(Refused::Io(_))), "{got:?}");
        assert!(
            refused(got).contains(&r.at("data").display().to_string())
                && std::fs::read_to_string(r.at("data")).unwrap() == "demo"
        );
    }

    #[test]
    fn the_bot_file_is_apart_from_the_state_file() {
        let r = Rig::new();
        std::fs::write(r.at("data/agent.json"), "{}").unwrap();
        r.run("bot").unwrap();
        let mut names: Vec<String> = std::fs::read_dir(r.at("data"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        // init이 데이터 폴더에 쓴 것은 agent-bot.json 하나이고 상태 파일은 그대로다
        names.sort();
        assert_eq!(
            (
                names,
                std::fs::read_to_string(r.at("data/agent.json"))
                    .unwrap()
                    .as_str(),
                BOT_FILE
            ),
            (
                vec!["agent-bot.json".to_string(), "agent.json".to_string()],
                "{}",
                "agent-bot.json"
            )
        );
        std::fs::remove_file(r.at("data/agent.json")).unwrap();
        assert_eq!(read_bot(&r.at("data")), BotRead::Dir(r.at("bot")));
    }

    #[test]
    fn read_bot_tells_missing_broken_and_a_folder() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            (read_bot(d.path()), read_bot(&d.path().join("none"))),
            (BotRead::Missing, BotRead::Missing)
        );
        for broken in [
            "",
            "{",
            "[]",
            r#"{"dir":7}"#,
            r#"{"dir":"bot"}"#,
            r#"{"dir":"./bot"}"#,
            r#"{"dir":""}"#,
            r#"{"folder":"/opt/demo-home/bot"}"#,
        ] {
            std::fs::write(d.path().join(BOT_FILE), broken).unwrap();
            assert_eq!(read_bot(d.path()), BotRead::Broken, "{broken:?}");
        }
        std::fs::write(d.path().join(BOT_FILE), r#"{"dir":"/opt/demo-home/bot"}"#).unwrap();
        assert_eq!(
            read_bot(d.path()),
            BotRead::Dir(PathBuf::from("/opt/demo-home/bot"))
        );
        // 읽지 못하는 것(그 자리의 폴더)은 깨진 것이다
        std::fs::remove_file(d.path().join(BOT_FILE)).unwrap();
        std::fs::create_dir(d.path().join(BOT_FILE)).unwrap();
        assert_eq!(read_bot(d.path()), BotRead::Broken);
    }

    #[test]
    fn init_makes_a_missing_data_folder_private() {
        use std::os::unix::fs::PermissionsExt;
        let r = Rig::new();
        std::fs::remove_dir(r.at("data")).unwrap();
        assert!(r.run("bot").is_ok());
        assert_eq!(
            (
                r.bot_file().is_file(),
                std::fs::metadata(r.at("data"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777
            ),
            (true, 0o700)
        );
    }
}
