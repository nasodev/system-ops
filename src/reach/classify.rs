// 프로그램의 실제 경로로 설치 방법을 가릅니다. 파일 시스템을 보지 않고 글만 봅니다.

use crate::report::{Install, InstallKind};

// Homebrew의 뿌리입니다. 셋째(리눅스)는 금지 문자열 검사에 걸리지 않게 나눠 적습니다.
const BREW_ROOTS: [&str; 3] = [
    "/opt/homebrew",
    "/usr/local",
    concat!("/home", "/linuxbrew/.linuxbrew"),
];
// rustup이 ~/.cargo/bin에 두는 이름입니다. 하드 링크라 실제 경로로는 가를 수 없어 이름으로 봅니다.
const RUSTUP_NAMES: [&str; 14] = [
    "rustup",
    "rustc",
    "cargo",
    "rustdoc",
    "rustfmt",
    "cargo-fmt",
    "cargo-clippy",
    "clippy-driver",
    "rust-analyzer",
    "rust-gdb",
    "rust-gdbgui",
    "rust-lldb",
    "cargo-miri",
    "rls",
];
// macOS에 들어 있는 프로그램의 자리입니다.
const MAC_SYSTEM_ROOTS: [&str; 8] = [
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
    "/usr/libexec",
    "/System",
    "/Library/Developer/CommandLineTools",
    "/Library/Apple",
];
// 리눅스 패키지 관리자가 까는 자리입니다. /usr/local은 사용자가 둔 것이라 뺍니다.
const LINUX_PACKAGE_ROOTS: [&str; 4] = ["/usr", "/bin", "/sbin", "/lib"];

// 설치 방법을 가립니다. 실제 경로를 모르면 알 수 없음이고, 알면 갈래를 위부터 보아 처음 맞는 것입니다.
pub fn classify(
    os: &str,           // hello의 os(`uname -s`)입니다. "Darwin"과 "Linux"만 뜻이 있습니다
    home: &str,         // 다듬은 홈입니다. 비었거나 `/`면 `~`로 맞추지 않습니다
    real_home: &str,    // 다듬은 홈의 실제 경로입니다. home과 같은 규칙입니다
    file: &str,         // PATH에서 고른 파일입니다. ""는 모름입니다
    real: Option<&str>, // 그 파일의 실제 경로입니다. None은 모름입니다
) -> Install {
    let Some(real) = real else {
        return Install {
            kind: InstallKind::Unknown,
            detail: None,
        };
    };
    // 홈이 링크면 경로가 어느 쪽으로 적혔든 맞추도록 홈 둘을 함께 봅니다.
    let homes = [home, real_home];
    let tilde_real = tilde(real, homes);
    let (kind, detail) = classify_real(os, homes, file, real, &tilde_real);
    Install {
        kind,
        detail: detail.map(String::from),
    }
}

// 실제 경로를 알 때의 갈래를 위부터 봅니다. detail은 real이나 tilde_real(real을 `~` 꼴로 바꾼 글) 안의 글입니다.
// 차례가 뜻을 가집니다. 리눅스의 /usr/lib/node_modules 아래 npm 전역 패키지는 시스템 패키지가 아니라 npm 전역이고, /System/Applications의 앱은 macOS에 들어 있음이 아니라 앱입니다.
fn classify_real<'a>(
    os: &str,
    homes: [&str; 2],
    file: &str,
    real: &'a str,
    tilde_real: &'a str,
) -> (InstallKind, Option<&'a str>) {
    if let Some(formula) = brew_name(real, "Cellar") {
        return (InstallKind::BrewFormula, Some(formula));
    }
    if let Some(cask) = brew_name(real, "Caskroom") {
        return (InstallKind::BrewCask, Some(cask));
    }
    if tilde_real.starts_with("~/.claude/local/node_modules/") {
        return (InstallKind::ClaudeNpmLocal, None);
    }
    // 설치 프로그램은 버전 이름의 파일 자체를 실행 파일로 둡니다. 그래서 버전 뒤에 글이 더 있으면 이 갈래가 아닙니다.
    if let Some(version) = tilde_real
        .strip_prefix("~/.local/share/claude/versions/")
        .filter(|rest| is_segment(rest))
    {
        return (InstallKind::ClaudeNative, Some(version));
    }
    if let Some((version, _)) = tilde_real
        .strip_prefix("~/.codex/packages/standalone/releases/")
        .and_then(split_segment)
    {
        return (InstallKind::CodexStandalone, Some(version));
    }
    if let Some(package) = npm_package(real) {
        return (InstallKind::NpmGlobal, Some(package));
    }
    if let Some((version, _)) = tilde_real
        .strip_prefix("~/.nvm/versions/node/")
        .and_then(split_segment)
        .filter(|(_, rest)| rest.starts_with("bin/"))
    {
        return (InstallKind::Nvm, Some(version));
    }
    if let Some((version, _)) = tilde_real
        .strip_prefix("~/.pyenv/versions/")
        .and_then(split_segment)
    {
        return (InstallKind::Pyenv, Some(version));
    }
    // shims는 버전을 고르는 작은 스크립트라 어느 버전으로 갈지 글만으로는 모릅니다.
    if tilde_real.starts_with("~/.pyenv/shims/") {
        return (InstallKind::Pyenv, None);
    }
    if let Some(name) = tilde_real
        .strip_prefix("~/.cargo/bin/")
        .filter(|rest| is_segment(rest))
    {
        if RUSTUP_NAMES.contains(&name) {
            return (InstallKind::Rustup, None);
        }
        return (InstallKind::Cargo, None);
    }
    let app_roots = [
        ("/Applications", real),
        ("~/Applications", tilde_real),
        ("/System/Applications", real),
    ];
    if let Some(app) = app_roots
        .into_iter()
        .find_map(|(root, path)| app_name(below(path, root)?))
    {
        return (InstallKind::App, Some(app));
    }
    if under(real, "/snap") || (real == "/usr/bin/snap" && under(file, "/snap/bin")) {
        return (InstallKind::Snap, None);
    }
    if os == "Darwin" && MAC_SYSTEM_ROOTS.iter().any(|root| under(real, root)) {
        return (InstallKind::System, None);
    }
    if os == "Linux"
        && LINUX_PACKAGE_ROOTS.iter().any(|root| under(real, root))
        && !under(real, "/usr/local")
    {
        return (InstallKind::Package, None);
    }
    // 링크를 거친 파일은 무엇이 두었는지 모르니, 찾은 자리에 그대로 있는 파일만 직접 둔 파일로 봅니다.
    let plain_dirs = ["~/.local/bin", "~/bin", "/usr/local/bin"];
    if tilde(file, homes) == tilde_real
        && plain_dirs
            .iter()
            .any(|dir| below(tilde_real, dir).is_some_and(is_segment))
    {
        return (InstallKind::PlainFile, None);
    }
    (InstallKind::Unknown, None)
}

// 경로를 `~` 꼴로 바꿉니다. 홈을 차례로 보아 처음으로 그 아래인 홈을 `~`로 줄이고, 없으면 그대로 둡니다.
// 끝의 `/`를 뗀 홈이 빈 글(홈이 비었거나 `/`)이면 모든 경로가 그 아래가 되므로 보지 않습니다.
fn tilde(path: &str, homes: [&str; 2]) -> String {
    for home in homes {
        let home = home.trim_end_matches('/');
        if home.is_empty() {
            continue;
        }
        if let Some(rest) = below(path, home) {
            return format!("~/{rest}");
        }
    }
    path.to_string()
}

// `<brew>/<dir>/<이름>/…`의 이름입니다.
fn brew_name<'a>(real: &'a str, dir: &str) -> Option<&'a str> {
    BREW_ROOTS.iter().find_map(|root| {
        let rest = below(below(real, root)?, dir)?;
        split_segment(rest).map(|(name, _)| name)
    })
}

// npm 전역 패키지가 놓이는 마디입니다. 실제 경로에서 처음 나오는 이것 뒤가 패키지이고, 앞이 꾸러미 폴더입니다.
// 패키지 이름(npm_package)과 올리기의 꾸러미 폴더(update::choose::prefix_of)가 같은 첫 자리를 보려고 함께 씁니다.
pub(crate) const MODULES: &str = "/lib/node_modules/";

// 처음 나오는 `/lib/node_modules/` 바로 뒤의 패키지입니다. `@`로 시작하면 `@범위/이름`이어야 합니다.
// 전역으로 깐 패키지는 처음 것 바로 뒤에 있고 뒤의 것은 그 안에 든 패키지라, 처음 것이 이 꼴이 아니면 뒤를 찾지 않습니다.
fn npm_package(real: &str) -> Option<&str> {
    let rest = &real[real.find(MODULES)? + MODULES.len()..];
    let (first, after) = split_segment(rest)?;
    if !first.starts_with('@') {
        return Some(first);
    }
    if first == "@" {
        return None;
    }
    let (name, _) = split_segment(after)?;
    Some(&rest[..first.len() + 1 + name.len()])
}

// 뿌리 아래 글에서 처음으로 `.app`으로 끝나는 마디의 이름(`.app`을 뗀 것)입니다.
// 앱 안에 든 도우미 앱이 아니라 바깥 앱을 보려고 처음 것만 봅니다. 그 마디 뒤에 `/`가 없거나 이름이 비면 앱이 아닙니다.
fn app_name(mut rest: &str) -> Option<&str> {
    while let Some((segment, after)) = rest.split_once('/') {
        if let Some(name) = segment.strip_suffix(".app") {
            return (!name.is_empty()).then_some(name);
        }
        rest = after;
    }
    None
}

// path가 root 아래(`root/`로 시작)면 그 뒤의 글입니다.
fn below<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    path.strip_prefix(root)?.strip_prefix('/')
}

// path가 root 아래(`root/`로 시작)인지 봅니다.
fn under(path: &str, root: &str) -> bool {
    below(path, root).is_some()
}

// `<마디>/…`의 마디와 `/` 뒤의 글입니다.
fn split_segment(path: &str) -> Option<(&str, &str)> {
    path.split_once('/')
        .filter(|(segment, _)| !segment.is_empty())
}

// 한 마디(`/`가 없는 빈 아닌 글)인지 봅니다.
fn is_segment(text: &str) -> bool {
    !text.is_empty() && !text.contains('/')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::InstallKind::*;

    // 가짜 홈입니다. 계정 홈 꼴의 경로는 금지 문자열 검사에 걸려 /opt 아래에 둡니다.
    const HOME: &str = "/opt/demo-home";

    fn install(kind: InstallKind, detail: Option<&str>) -> Install {
        Install {
            kind,
            detail: detail.map(String::from),
        }
    }

    #[test]
    fn every_row_of_the_install_table() {
        let rows = [
            (
                "Darwin",
                "/opt/homebrew/bin/gh",
                "/opt/homebrew/Cellar/gh/2.85.0/bin/gh",
                BrewFormula,
                Some("gh"),
            ),
            (
                "Darwin",
                "/usr/local/bin/demo",
                "/usr/local/Cellar/demo/1.0.0/bin/demo",
                BrewFormula,
                Some("demo"),
            ),
            (
                "Linux",
                concat!("/home", "/linuxbrew/.linuxbrew/bin/gh"),
                concat!("/home", "/linuxbrew/.linuxbrew/Cellar/gh/2.85.0/bin/gh"),
                BrewFormula,
                Some("gh"),
            ),
            (
                "Darwin",
                "/opt/homebrew/bin/codex",
                "/opt/homebrew/Caskroom/codex/0.164.0/codex",
                BrewCask,
                Some("codex"),
            ),
            (
                "Darwin",
                "/opt/demo-home/.claude/local/claude",
                "/opt/demo-home/.claude/local/node_modules/demo-cli/cli.js",
                ClaudeNpmLocal,
                None,
            ),
            (
                "Darwin",
                "/opt/demo-home/.local/bin/claude",
                "/opt/demo-home/.local/share/claude/versions/2.1.3",
                ClaudeNative,
                Some("2.1.3"),
            ),
            (
                "Darwin",
                "/opt/demo-home/.local/bin/codex",
                "/opt/demo-home/.codex/packages/standalone/releases/0.164.0/codex",
                CodexStandalone,
                Some("0.164.0"),
            ),
            (
                "Darwin",
                "/opt/homebrew/bin/codex",
                "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js",
                NpmGlobal,
                Some("@openai/codex"),
            ),
            (
                "Darwin",
                "/opt/demo-home/.nvm/versions/node/v22.15.0/bin/node",
                "/opt/demo-home/.nvm/versions/node/v22.15.0/bin/node",
                Nvm,
                Some("v22.15.0"),
            ),
            (
                "Darwin",
                "/opt/demo-home/.pyenv/shims/python3",
                "/opt/demo-home/.pyenv/versions/3.13.3/bin/python3.13",
                Pyenv,
                Some("3.13.3"),
            ),
            (
                "Darwin",
                "/opt/demo-home/.pyenv/shims/python3",
                "/opt/demo-home/.pyenv/shims/python3",
                Pyenv,
                None,
            ),
            (
                "Darwin",
                "/opt/demo-home/.cargo/bin/rustup",
                "/opt/demo-home/.cargo/bin/rustup",
                Rustup,
                None,
            ),
            (
                "Darwin",
                "/opt/demo-home/.cargo/bin/rg",
                "/opt/demo-home/.cargo/bin/rg",
                Cargo,
                None,
            ),
            (
                "Darwin",
                "/opt/demo-home/.rd/bin/docker",
                "/Applications/Rancher Desktop.app/Contents/Resources/resources/darwin/bin/docker",
                App,
                Some("Rancher Desktop"),
            ),
            (
                "Linux",
                "/snap/bin/demo",
                "/snap/demo/12/bin/demo",
                Snap,
                None,
            ),
            ("Linux", "/snap/bin/demo", "/usr/bin/snap", Snap, None),
            ("Darwin", "/usr/bin/demo", "/usr/bin/demo", System, None),
            ("Linux", "/usr/bin/demo", "/usr/bin/demo", Package, None),
            (
                "Darwin",
                "/opt/demo-home/.local/bin/demo",
                "/opt/demo-home/.local/bin/demo",
                PlainFile,
                None,
            ),
            (
                "Darwin",
                "/opt/demo-home/bin/demo",
                "/opt/demo-home/bin/demo",
                PlainFile,
                None,
            ),
            (
                "Linux",
                "/usr/local/bin/demo",
                "/usr/local/bin/demo",
                PlainFile,
                None,
            ),
            (
                "Darwin",
                "/opt/demo/bin/demo",
                "/opt/demo/libexec/demo",
                Unknown,
                None,
            ),
        ];
        for (os, file, real, kind, detail) in rows {
            assert_eq!(
                classify(os, HOME, HOME, file, Some(real)),
                install(kind, detail),
                "{real}"
            );
        }
    }

    #[test]
    fn home_and_real_home_both_count_as_tilde() {
        // 홈이 링크면 home은 링크 쪽, real_home은 실제 쪽입니다.
        let link = "/opt/demo-link";
        let cases = [
            (
                link,
                HOME,
                "/opt/demo-link/.local/bin/claude",
                "/opt/demo-home/.local/share/claude/versions/2.1.3",
                install(ClaudeNative, Some("2.1.3")),
            ),
            (
                link,
                HOME,
                "/opt/demo-link/.cargo/bin/rg",
                "/opt/demo-link/.cargo/bin/rg",
                install(Cargo, None),
            ),
            (
                link,
                HOME,
                "/opt/demo-link/.local/bin/demo",
                "/opt/demo-home/.local/bin/demo",
                install(PlainFile, None),
            ),
            (
                "/opt/demo-link/",
                "/opt/demo-home/",
                "/opt/demo-link/.local/bin/demo",
                "/opt/demo-home/.local/bin/demo",
                install(PlainFile, None),
            ),
            // "아래"는 접두에 `/`를 붙여 봅니다.
            (
                "/opt/demo",
                "/opt/demo",
                "/opt/demo-home/.cargo/bin/rg",
                "/opt/demo-home/.cargo/bin/rg",
                install(Unknown, None),
            ),
        ];
        for (home, real_home, file, real, want) in cases {
            assert_eq!(
                classify("Darwin", home, real_home, file, Some(real)),
                want,
                "{home} {real_home} {real}"
            );
        }
    }

    #[test]
    fn an_empty_or_root_home_matches_no_tilde_row() {
        for (home, real_home) in [("", ""), ("/", "/"), ("//", "")] {
            for real in [
                "/.local/share/claude/versions/2.1.3",
                "/.cargo/bin/rg",
                "/.local/bin/demo",
            ] {
                assert_eq!(
                    classify("Darwin", home, real_home, real, Some(real)),
                    install(Unknown, None),
                    "{home:?} {real_home:?} {real}"
                );
            }
        }
        // 하나가 `/`여도 다른 하나로는 맞춥니다.
        let rg = "/opt/demo-home/.cargo/bin/rg";
        assert_eq!(
            classify("Darwin", "/", HOME, rg, Some(rg)),
            install(Cargo, None)
        );
    }

    #[test]
    fn rustup_names_are_matched_by_name() {
        let names = [
            "rustup",
            "rustc",
            "cargo",
            "rustdoc",
            "rustfmt",
            "cargo-fmt",
            "cargo-clippy",
            "clippy-driver",
            "rust-analyzer",
            "rust-gdb",
            "rust-gdbgui",
            "rust-lldb",
            "cargo-miri",
            "rls",
        ];
        for name in names {
            let path = format!("/opt/demo-home/.cargo/bin/{name}");
            assert_eq!(
                classify("Darwin", HOME, HOME, &path, Some(path.as_str())),
                install(Rustup, None),
                "{name}"
            );
        }
        // 이름은 실제 경로의 것을 봅니다.
        assert_eq!(
            classify(
                "Darwin",
                HOME,
                HOME,
                "/opt/demo-home/.cargo/bin/cargo",
                Some("/opt/demo-home/.cargo/bin/rustup")
            ),
            install(Rustup, None)
        );
        for name in ["cargo-nextest", "rustc-demo", "rg"] {
            let path = format!("/opt/demo-home/.cargo/bin/{name}");
            assert_eq!(
                classify("Darwin", HOME, HOME, &path, Some(path.as_str())),
                install(Cargo, None),
                "{name}"
            );
        }
        assert_eq!(
            classify(
                "Darwin",
                HOME,
                HOME,
                "/opt/demo/bin/cargo",
                Some("/opt/demo-home/.rustup/toolchains/stable/bin/cargo")
            ),
            install(Unknown, None)
        );
    }

    #[test]
    fn the_first_app_under_a_root_names_the_app() {
        let cases = [
            (
                "/Applications/Demo.app/Contents/Helpers/Demo Helper.app/Contents/MacOS/demo",
                install(App, Some("Demo")),
            ),
            (
                "/Applications/Utilities/Demo Tool.app/Contents/MacOS/demo",
                install(App, Some("Demo Tool")),
            ),
            (
                "/System/Applications/Utilities/Demo.app/Contents/MacOS/demo",
                install(App, Some("Demo")),
            ),
            (
                "/opt/demo-home/Applications/Demo.app/Contents/MacOS/demo",
                install(App, Some("Demo")),
            ),
            ("/Applications/Demo.app", install(Unknown, None)),
            ("/opt/Demo.app/Contents/MacOS/demo", install(Unknown, None)),
        ];
        for (real, want) in cases {
            assert_eq!(
                classify("Darwin", HOME, HOME, "/opt/demo/bin/demo", Some(real)),
                want,
                "{real}"
            );
        }
    }

    #[test]
    fn npm_takes_the_first_node_modules_and_scoped_names() {
        let cases = [
            (
                "Linux",
                "/usr/lib/node_modules/npm/bin/npm-cli.js",
                install(NpmGlobal, Some("npm")),
            ),
            (
                "Darwin",
                "/opt/demo/lib/node_modules/@demo/cli/bin/cli.js",
                install(NpmGlobal, Some("@demo/cli")),
            ),
            (
                "Darwin",
                "/opt/demo/lib/node_modules/demo-a/lib/node_modules/demo-b/bin/x.js",
                install(NpmGlobal, Some("demo-a")),
            ),
            (
                "Darwin",
                "/opt/demo-home/.nvm/versions/node/v22.15.0/lib/node_modules/npm/bin/npm-cli.js",
                install(NpmGlobal, Some("npm")),
            ),
            (
                "Darwin",
                "/opt/demo/lib/node_modules/demo-a",
                install(Unknown, None),
            ),
            (
                "Darwin",
                "/opt/demo/lib/node_modules/@demo/x",
                install(Unknown, None),
            ),
        ];
        for (os, real, want) in cases {
            assert_eq!(
                classify(os, HOME, HOME, "/opt/demo/bin/x", Some(real)),
                want,
                "{real}"
            );
        }
    }

    #[test]
    fn system_and_package_follow_the_os() {
        let cases = [
            ("Darwin", "/usr/bin/demo", System),
            ("Linux", "/usr/bin/demo", Package),
            ("", "/usr/bin/demo", Unknown),
            (
                "Darwin",
                "/Library/Developer/CommandLineTools/usr/bin/demo",
                System,
            ),
            (
                "Linux",
                "/Library/Developer/CommandLineTools/usr/bin/demo",
                Unknown,
            ),
            ("Darwin", "/Library/Apple/usr/bin/demo", System),
            ("Darwin", "/usr/libexec/demo", System),
            ("Darwin", "/System/Library/demo/demo", System),
            ("Darwin", "/usr/binx/demo", Unknown),
            ("Linux", "/lib/demo/demo", Package),
            ("Linux", "/sbin/demo", Package),
            ("Linux", "/usr/local/lib/demo", Unknown),
            ("Darwin", "/usr/local/lib/demo", Unknown),
        ];
        for (os, real, kind) in cases {
            assert_eq!(
                classify(os, HOME, HOME, real, Some(real)),
                install(kind, None),
                "{os} {real}"
            );
        }
    }

    #[test]
    fn an_unknown_real_path_is_unknown() {
        for file in [
            "/opt/demo-home/.local/bin/demo",
            "/usr/bin/demo",
            "/opt/homebrew/Cellar/gh/2.85.0/bin/gh",
        ] {
            assert_eq!(
                classify("Darwin", HOME, HOME, file, None),
                install(Unknown, None),
                "{file}"
            );
        }
        let cases = [
            ("/opt/homebrew/bin/demo", "/opt/homebrew/bin/demo"),
            (
                "/opt/demo-home/bin/demo",
                "/opt/demo-home/tools/demo-1.0/demo",
            ),
            ("/opt/homebrew/bin/gh", "/opt/homebrew/Cellar/gh"),
            (
                "/opt/demo-home/.local/bin/claude",
                "/opt/demo-home/.local/share/claude/versions/2.1.3/claude",
            ),
        ];
        for (file, real) in cases {
            assert_eq!(
                classify("Darwin", HOME, HOME, file, Some(real)),
                install(Unknown, None),
                "{real}"
            );
        }
    }
}
