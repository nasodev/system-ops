// agent 명령의 뜻밖의 끝입니다. 패닉의 글에는 경로와 다루던 값이 들 수 있어 찍지 않고,
// 표준 오류에 고정된 한 줄만 쓴 뒤 글은 프로세스 안에 담아 둡니다.

use std::io::Write;
use std::sync::OnceLock;

pub const UNEXPECTED: &str = "system-ops가 뜻밖에 끝났습니다";

// 이 프로세스의 첫 패닉의 글을 담습니다. 그 뒤의 패닉은 아무것도 찍지 않습니다.
struct Quiet {
    first: OnceLock<String>,
}

impl Quiet {
    const fn new() -> Quiet {
        Quiet {
            first: OnceLock::new(),
        }
    }

    // 첫 부름에만 한 줄을 씁니다. 쓰지 못해도 넘어갑니다(글은 담습니다).
    fn on_panic(&self, text: &str, err: &mut dyn Write) {
        if self.first.set(text.to_string()).is_ok() {
            let _ = writeln!(err, "{UNEXPECTED}");
        }
    }

    fn text(&self) -> Option<String> {
        self.first.get().cloned()
    }
}

static QUIET: Quiet = Quiet::new();

// 패닉 훅을 바꿉니다. 어느 스레드의 패닉이든 한 줄입니다.
// 단위 시험의 프로세스에서는 바꾸지 않습니다(다른 시험이 떨어질 때의 글이 사라지고, 그 패닉이 먼저 담기기 때문입니다).
pub fn install() {
    if cfg!(not(test)) {
        std::panic::set_hook(Box::new(|info| {
            QUIET.on_panic(&info.to_string(), &mut std::io::stderr())
        }));
    }
}

// 시험이 실행 파일 안에서 패닉을 내는 길입니다. 디버그 빌드에만 있고 릴리스에서는 빈 함수입니다.
#[cfg(debug_assertions)]
pub fn trip() {
    if std::env::var_os("SYSTEM_OPS_TEST_PANIC").is_some_and(|v| v == "1") {
        panic!("시험이 낸 패닉입니다: /opt/demo-home/system-ops-demo-panic");
    }
}

#[cfg(not(debug_assertions))]
pub fn trip() {}

// 일을 돌리고 패닉을 받아 냅니다. Err는 담아 둔 패닉의 글(훅이 담았으면 그것, 아니면 패닉의 값)입니다.
pub fn caught<T>(work: impl FnOnce() -> T + std::panic::UnwindSafe) -> Result<T, String> {
    std::panic::catch_unwind(move || {
        trip();
        work()
    })
    .map_err(|payload| {
        QUIET.text().unwrap_or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|text| text.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "패닉".to_string())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn the_hook_prints_the_one_line_once_and_keeps_the_panic_text() {
        let (quiet, mut err) = (Quiet::new(), Vec::<u8>::new());
        quiet.on_panic("first /opt/demo-home/secret", &mut err);
        quiet.on_panic("second", &mut err);
        assert_eq!(
            (
                String::from_utf8(err).unwrap().as_str(),
                quiet.text().as_deref()
            ),
            (
                "system-ops가 뜻밖에 끝났습니다\n",
                Some("first /opt/demo-home/secret")
            )
        );
        let (deaf, mut full): (_, &mut [u8]) = (Quiet::new(), &mut []); // 한 바이트도 받지 못하는 출력: 쓰지 못해도 글은 담고 다시 패닉하지 않는다
        deaf.on_panic("demo", &mut full);
        assert_eq!(
            (deaf.text().as_deref(), caught(|| 7), UNEXPECTED),
            (Some("demo"), Ok(7), "system-ops가 뜻밖에 끝났습니다")
        );
        let text = caught(|| -> i32 { panic!("demo /opt/demo-home/x {}", 1) }).unwrap_err(); // 패닉이면 그 글이다. 단위 시험의 프로세스에서는 훅을 바꾸지 않으므로(install이 쉰다) 글은 패닉의 값에서 온다
        assert!(text.contains("demo /opt/demo-home/x 1"), "{text}");
    }

    fn own_code(dir: &Path, found: &mut Vec<(PathBuf, String)>) {
        // src 아래 모든 .rs의 (길, 시험 모듈 앞의 글)
        for path in std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
        {
            if path.is_dir() {
                own_code(&path, found);
                continue;
            }
            let text = if path.extension().is_some_and(|ext| ext == "rs") {
                std::fs::read_to_string(&path).unwrap()
            } else {
                continue;
            };
            found.push((path, text.split("mod tests {").next().unwrap().to_string()));
        }
    }

    #[test]
    fn the_panic_switch_is_debug_only() {
        let (name, mut code) = ("SYSTEM_OPS_TEST_PANIC", Vec::new());
        own_code(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut code,
        );
        let hits: Vec<&(PathBuf, String)> = code
            .iter()
            .filter(|(_, text)| text.contains(name))
            .collect();
        assert!(
            hits.len() == 1
                && hits[0].0.ends_with("agent/quiet.rs")
                && hits[0].1.matches(name).count() == 1,
            "{:?}",
            hits.iter().map(|hit| &hit.0).collect::<Vec<_>>()
        );
        let flat = hits[0].1.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains(&format!(
                "#[cfg(debug_assertions)] pub fn trip() {{ if std::env::var_os(\"{name}\")"
            )),
            "{flat}"
        );
    }

    // TOML 글의 주석 밖 어느 자리에든 panic 뒤에 =가 오는 줄이 있는가입니다. panic과 = 사이에는 빈칸과 따옴표
    // (" 또는 ') 하나까지만 둡니다. 그래서 한 줄에 적은 표와 rustflags의 두 꼴(-C panic=…, -Cpanic=…)도 봅니다.
    // 줄은 첫 # 에서 끊으므로 문자열 안의 #도 줄을 끝냅니다. [lints.clippy] 아래의 panic = "deny" 같은 줄도 참으로
    // 답하는데, 이는 안전한 쪽으로 틀리는 것입니다(시험이 떨어지고 사용자가 들여다봅니다).
    fn sets_panic(text: &str) -> bool {
        text.lines().any(|line| {
            let line = line.split('#').next().unwrap_or_default();
            line.match_indices("panic").any(|(at, word)| {
                let rest = line[at + word.len()..].trim_start();
                let rest = rest.strip_prefix(['"', '\'']).unwrap_or(rest).trim_start();
                rest.starts_with('=')
            })
        })
    }

    #[test]
    fn no_build_setting_turns_a_panic_into_an_abort() {
        // 조회 봇의 훅(agent guard)의 종료 코드 2와 agent wake의 패닉 기록은 catch_unwind에 기대므로, 패닉을 abort로 바꾸는 설정이 없어야 한다
        assert_eq!(
            [
                sets_panic("[profile.release]\nopt-level = 3\npanic = \"abort\"\n"),
                sets_panic("[profile]\nrelease.panic = \"abort\"\n"),
                sets_panic("[profile.release]\n# panic = \"abort\"\nopt-level = 3\n"),
                sets_panic("[package]\nname = \"demo-panic\"\n"),
                sets_panic("[profile]\nrelease = { opt-level = 3, panic = \"abort\" }\n"),
                sets_panic("[build]\nrustflags = [\"-C\", \"panic=abort\"]\n"),
                sets_panic("[build]\nrustflags = [\"-Cpanic=abort\"]\n"),
                sets_panic("[profile.release]\n\"panic\" = \"abort\"\n"),
                sets_panic("[profile.release]\n'panic' = \"abort\"\n")
            ],
            [true, true, false, false, true, true, true, true, true]
        );
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        let config = std::fs::read_to_string(root.join(".cargo/config.toml")).unwrap_or_default();
        assert_eq!((sets_panic(&manifest), sets_panic(&config)), (false, false));
    }

    #[test]
    fn update_installs_the_quiet_hook_only_off_a_terminal() {
        let main =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs"))
                .unwrap();
        let body = main
            .split("\nfn cmd_update(")
            .nth(1)
            .unwrap()
            .split("\nfn ")
            .next()
            .unwrap();
        let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
        let (tty, quiet) = (
            flat.find("let tty = std::io::stdout().is_terminal();"),
            flat.find("if !tty { agent::quiet::install(); agent::quiet::trip(); }"),
        );
        // tty를 정한 뒤에, !tty 아래에서 훅을 건다
        assert!(
            tty.zip(quiet).is_some_and(|(tty, quiet)| tty < quiet),
            "{flat}"
        );
        // 거는 곳은 하나이고 터미널인지를 보는 곳은 늘지 않았다(cmd_update에 하나, main.rs에 셋)
        assert_eq!(
            (
                main.matches("quiet::install(").count(),
                main.matches("quiet::trip(").count(),
                body.matches("is_terminal").count(),
                main.matches("is_terminal").count()
            ),
            (1, 1, 1, 3)
        );
    }
}
