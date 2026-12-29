// 프로그램 항목의 업데이트 방식(자동 업데이트, 안내만)과 런타임 꼴을 정하는 한 곳입니다.
// 항목과 코드에 박아 둔 것만 보고 정하고, 장비를 읽지 않습니다. 사용자가 치는 올리기는 이것을 보지 않습니다.

use crate::config::{ItemConfig, ItemKind, SourceSpec, parse_source};
use crate::rules::program::{ProgramSource, ProgramSources};

// 프로그램 항목의 업데이트 방식입니다. 장비 탓에 봇이 올리지 않는 것은 여기에 없습니다(mode_text가 먼저 봅니다).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    // 자동 업데이트
    Auto,
    // 자동 업데이트 (올려도 됨)
    AutoAllowed,
    // 안내만 (잠금)
    Locked,
    // 안내만 (런타임 기본)
    RuntimeDefault,
}

// 런타임으로 보는 이름입니다. 최신을 읽는 곳의 표(rules::program)와 따로 둡니다.
// rustup은 도구 자신의 버전이라 넣지 않습니다.
pub const RUNTIME_NAMES: [&str; 11] = [
    "node", "python", "python3", "php", "ruby", "go", "java", "rustc", "cargo", "deno", "bun",
];

// 런타임 꼴의 항목인가입니다. 프로그램이고, 이름이나 명령 낱말의 끝 이름이 목록에 있거나 최신을 읽는 곳이 endoflife일 때입니다.
pub fn is_runtime(item: &ItemConfig) -> bool {
    if item.kind != ItemKind::Program {
        return false;
    }
    let command = item.command_name();
    let word = command.rsplit_once('/').map_or(command, |(_, last)| last);
    RUNTIME_NAMES.contains(&item.name.as_str())
        || RUNTIME_NAMES.contains(&word)
        || reads_endoflife(item)
}

// 항목에 적은 곳이 읽히면 그것이고, 없거나 읽히지 않으면 코드가 아는 표에 항목의 이름으로만 묻습니다.
// (점검은 항목들과 설치 꼴까지 보고 고르지만, 여기는 이름으로만 표에 묻습니다)
fn reads_endoflife(item: &ItemConfig) -> bool {
    match item.source.as_deref().map(parse_source) {
        Some(Ok(spec)) => matches!(spec, SourceSpec::EndOfLife(_)),
        Some(Err(_)) | None => matches!(
            ProgramSources::default().pick(&item.name, None),
            ProgramSource::EndOfLife(_)
        ),
    }
}

// 항목에 적힌 값과 런타임 꼴로 정한 업데이트 방식입니다. 프로그램이 아니면 None입니다.
// 모르는 값은 설정 검사(validate_items)가 멈추고, 여기서는 적지 않은 것과 같습니다.
pub fn mode_of(item: &ItemConfig) -> Option<Mode> {
    if item.kind != ItemKind::Program {
        return None;
    }
    Some(match item.update.as_deref() {
        Some("never") => Mode::Locked,
        Some("allow") => Mode::AutoAllowed,
        Some("auto") => Mode::Auto,
        _ if is_runtime(item) => Mode::RuntimeDefault,
        _ => Mode::Auto,
    })
}

// `--update auto`가 항목에 적을 값입니다. 런타임 꼴이면 "auto"이고, 아니면 None(칸을 지움)입니다.
pub fn auto_value(item: &ItemConfig) -> Option<String> {
    is_runtime(item).then(|| "auto".to_string())
}

// 보이는 글입니다. 프로그램이 아니면 None입니다.
// 장비의 까닭이 먼저라, 그런 장비의 항목은 무엇을 적었든 안내만으로 보입니다.
pub fn mode_text(cfg: &crate::config::Config, item: &ItemConfig) -> Option<String> {
    let mode = mode_of(item)?;
    if let Some(why) = device_reason(cfg, item) {
        let allowed = if mode == Mode::AutoAllowed {
            ", 올려도 됨 켜짐"
        } else {
            ""
        };
        return Some(format!("안내만 ({why}{allowed})"));
    }
    let text = match mode {
        Mode::Locked => "안내만 (잠금)",
        Mode::RuntimeDefault => "안내만 (런타임 기본)",
        Mode::AutoAllowed => "자동 업데이트 (올려도 됨)",
        Mode::Auto => "자동 업데이트",
    };
    Some(text.to_string())
}

// 봇이 올리지 않는 장비의 까닭입니다. 올리는 장비면 None입니다. 장비의 거절은 올리는 명령과 같은 함수에 묻습니다.
fn device_reason(cfg: &crate::config::Config, item: &ItemConfig) -> Option<&'static str> {
    let Some(name) = cfg.item_device(item) else {
        return Some("장비가 정해지지 않음");
    };
    let Some(device) = cfg.devices.iter().find(|device| device.name == name) else {
        return Some("등록하지 않은 장비");
    };
    // 장비의 거절 셋에는 모두 글이 있습니다. 글이 없는 까닭이 늘어도 자동 업데이트로 보이지 않게 합니다.
    crate::update::target::refuse_device(cfg, device)
        .map(|skip| crate::update::line::device_skip_text(&skip).unwrap_or("올리지 않는 장비"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, DeviceEntry};
    use crate::model::{
        DeviceKind::{self, Pc, Server},
        Scope::{self, Company, Personal},
    };

    fn program(
        name: &str,
        command: Option<&str>,
        source: Option<&str>,
        update: Option<&str>,
    ) -> ItemConfig {
        ItemConfig {
            command: command.map(String::from),
            source: source.map(String::from),
            update: update.map(String::from),
            ..ItemConfig::new(ItemKind::Program, name)
        }
    }

    fn dev(name: &str, kind: DeviceKind, scope: Scope, ssh: Option<&str>) -> DeviceEntry {
        DeviceEntry {
            name: name.into(),
            kind,
            scope,
            ssh: ssh.map(String::from),
        }
    }

    // src/agent/hands.rs의 시험과 같은 여섯 장비입니다.
    fn conf() -> Config {
        Config {
            devices: vec![
                dev("demo-book", Pc, Company, None),
                dev("demo-mini", Pc, Personal, Some("demo-mini")),
                dev("demo-home", Server, Personal, Some("demo-home")),
                dev("demo-work", Server, Company, Some("demo-work-alias")),
                dev("demo-twin", Server, Personal, Some("demo-work-alias")),
                dev("demo-far", Pc, Personal, None),
            ],
            this_device: Some("demo-book".into()),
            ..Config::default()
        }
    }

    #[test]
    fn runtime_shapes_are_the_names_the_command_words_and_endoflife_sources() {
        assert_eq!(
            RUNTIME_NAMES,
            [
                "node", "python", "python3", "php", "ruby", "go", "java", "rustc", "cargo", "deno",
                "bun"
            ]
        );
        for name in RUNTIME_NAMES {
            assert!(is_runtime(&program(name, None, None, None)), "{name}");
            assert!(
                is_runtime(&program("demo-tool", Some(name), None, None)),
                "{name}"
            );
        }
        for (name, command, source, want) in [
            // 이름 목록의 것은 읽는 곳을 무엇으로 적었든 같다
            ("rustc", None, Some("github:demo/demo-lang"), true),
            ("node", Some("demo-node"), Some("npm:demo-tool"), true),
            // 명령 낱말이 경로면 끝 이름으로 본다
            ("demo-tool", Some("/opt/demo-home/bin/python3"), None, true),
            ("demo-tool", Some("~/bin/node"), None, true),
            (
                "demo-tool",
                Some("/opt/demo-home/node/bin/demo"),
                None,
                false,
            ),
            // 읽는 곳이 endoflife다: 적은 것, 적지 않았으면 표의 것, 읽히지 않는 글이면 표의 것
            ("demo-tool", None, Some("endoflife:demo-lang"), true),
            ("docker", None, None, true),
            ("docker", None, Some("not a source"), true),
            ("docker", None, Some("github:demo/docker"), false),
            // 표에는 이름으로만 묻는다
            ("demo-tool", Some("docker"), None, false),
            // 대소문자를 가리고, 앞부분만 같은 것은 아니다
            ("Node", None, None, false),
            ("node-demo", None, None, false),
            ("rustup", None, None, false),
            ("claude", None, None, false),
            ("gh", None, None, false),
        ] {
            assert_eq!(
                is_runtime(&program(name, command, source, None)),
                want,
                "{name} {command:?} {source:?}"
            );
        }
        // 프로그램이 아닌 종류는 이름이 같아도 아니다
        let tool = ItemConfig::new(ItemKind::Tool, "node");
        assert_eq!((is_runtime(&tool), mode_of(&tool)), (false, None));
    }

    #[test]
    fn the_mode_follows_the_written_value_then_the_runtime_shape() {
        for (update, plain, runtime) in [
            (None, Mode::Auto, Mode::RuntimeDefault),
            (Some("auto"), Mode::Auto, Mode::Auto),
            (Some("allow"), Mode::AutoAllowed, Mode::AutoAllowed),
            (Some("never"), Mode::Locked, Mode::Locked),
            // 설정 검사가 멈추는 값은 적지 않은 것과 같다(올리는 쪽으로 읽지 않는다)
            (Some("always"), Mode::Auto, Mode::RuntimeDefault),
        ] {
            assert_eq!(
                mode_of(&program("demo-tool", None, None, update)),
                Some(plain),
                "{update:?}"
            );
            assert_eq!(
                mode_of(&program("node", None, None, update)),
                Some(runtime),
                "{update:?}"
            );
        }
    }

    #[test]
    fn auto_is_a_value_only_for_runtimes() {
        assert_eq!(
            auto_value(&program("node", None, None, None)).as_deref(),
            Some("auto")
        );
        assert_eq!(
            auto_value(&program("node", None, None, Some("never"))).as_deref(),
            Some("auto")
        );
        assert_eq!(
            auto_value(&program("demo-tool", None, None, Some("allow"))),
            None
        );
    }

    #[test]
    fn the_text_says_the_device_first_then_the_lock_then_the_runtime() {
        let cfg = conf();
        let text = |device: Option<&str>, name: &str, update: Option<&str>| {
            let item = ItemConfig {
                device: device.map(String::from),
                ..program(name, None, None, update)
            };
            mode_text(&cfg, &item).unwrap()
        };
        // 봇이 까는 장비 셋(이 장비, 별칭이 있는 맥과 개인 서버)
        for device in ["demo-book", "demo-mini", "demo-home"] {
            for (name, update, want) in [
                ("demo-tool", None, "자동 업데이트"),
                ("demo-tool", Some("allow"), "자동 업데이트 (올려도 됨)"),
                ("demo-tool", Some("never"), "안내만 (잠금)"),
                ("node", None, "안내만 (런타임 기본)"),
                ("node", Some("auto"), "자동 업데이트"),
                ("node", Some("allow"), "자동 업데이트 (올려도 됨)"),
                ("node", Some("never"), "안내만 (잠금)"),
            ] {
                assert_eq!(
                    text(Some(device), name, update),
                    want,
                    "{device} {name} {update:?}"
                );
            }
        }
        for (device, why) in [
            (Some("demo-work"), "회사 서버"),
            (Some("demo-twin"), "회사 서버와 같은 ssh 별칭"),
            (Some("demo-far"), "ssh 별칭 없음"),
            (Some("demo-gone"), "등록하지 않은 장비"),
        ] {
            for (name, update) in [
                ("demo-tool", None),
                ("demo-tool", Some("never")),
                ("node", None),
                ("node", Some("auto")),
            ] {
                assert_eq!(
                    text(device, name, update),
                    format!("안내만 ({why})"),
                    "{device:?} {name} {update:?}"
                );
            }
            assert_eq!(
                text(device, "node", Some("allow")),
                format!("안내만 ({why}, 올려도 됨 켜짐)")
            );
        }
        // 장비가 정해지지 않은 항목(이 장비도 없음)
        let nowhere = Config {
            this_device: None,
            ..conf()
        };
        assert_eq!(
            mode_text(&nowhere, &program("demo-tool", None, None, None)).as_deref(),
            Some("안내만 (장비가 정해지지 않음)")
        );
        assert_eq!(
            mode_text(&nowhere, &program("demo-tool", None, None, Some("allow"))).as_deref(),
            Some("안내만 (장비가 정해지지 않음, 올려도 됨 켜짐)")
        );
        assert_eq!(
            mode_text(&cfg, &ItemConfig::new(ItemKind::Skill, "node")),
            None
        );
    }
}
