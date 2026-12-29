// 사용자가 터미널에 붙여 넣을 안내 명령의 글을 짓는 곳입니다. (설계 6.10, 6.2)
// 이름과 장비 이름은 `quoted`를 거쳐 낱말 하나로 감쌉니다. 감쌀 수 없는 글이면 명령을 내지 않습니다.
// 올리는 명령(update_command)도 같은 길로 짓습니다.

use crate::config::Opinion;
use crate::reach::unsafe_to_show;

// 쉘의 낱말 하나로 감쌉니다. `-`로 시작하거나 바꿔 적어야 하는 글자가 든 글은 감싸지 않습니다.
pub fn quoted(word: &str) -> Option<String> {
    if word.starts_with('-') || word.chars().any(unsafe_to_show) {
        return None;
    }
    Some(format!("'{}'", word.replace('\'', r"'\''")))
}

// 프로그램 항목의 업데이트 방식을 바꾸는 명령입니다. `--yes`는 넣지 않습니다.
pub fn opinion_command(name: &str, device: &str, to: Opinion) -> Option<String> {
    let word = match to {
        Opinion::Allow => "allow",
        Opinion::Notify => "auto",
        Opinion::Never => "never",
    };
    Some(format!(
        "system-ops item edit program {} --device {} --update {}",
        quoted(name)?,
        quoted(device)?,
        word
    ))
}

// 올리는 명령의 머리입니다. 화면은 안내 명령이 `system-ops `로 시작하는지로 앞 글을 고릅니다.
pub const UPDATE_HEAD: &str = "system-ops update program ";

// 등록한 장비의 프로그램 하나를 올리는 명령입니다. `--device`는 늘 붙입니다.
pub fn update_command(name: &str, device: &str) -> Option<String> {
    Some(format!(
        "{UPDATE_HEAD}{} --device {}",
        quoted(name)?,
        quoted(device)?
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Opinion;

    #[test]
    fn quoted_makes_one_shell_word_or_nothing() {
        assert_eq!(quoted("a'b").as_deref(), Some(r"'a'\''b'"));
        assert_eq!(quoted("$(x)").as_deref(), Some("'$(x)'"));
        assert_eq!(quoted("demo cli").as_deref(), Some("'demo cli'"));
        for bad in ["-x", "--demo", "de\u{7}mo", "demo\n", "de\u{202e}mo"] {
            assert_eq!(quoted(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_opinion_command_names_the_item_and_the_device_and_never_says_yes() {
        let allow = opinion_command("demo-cli", "demo-mini", Opinion::Allow).unwrap();
        let notify = opinion_command("demo-cli", "demo-mini", Opinion::Notify).unwrap();
        assert_eq!(
            allow,
            "system-ops item edit program 'demo-cli' --device 'demo-mini' --update allow"
        );
        assert_eq!(
            notify,
            "system-ops item edit program 'demo-cli' --device 'demo-mini' --update auto"
        );
        assert_eq!(
            opinion_command("demo-cli", "demo-mini", Opinion::Never).as_deref(),
            Some("system-ops item edit program 'demo-cli' --device 'demo-mini' --update never")
        );
        assert!(!allow.contains("--yes") && !notify.contains("--yes"));
        let odd = opinion_command("a'b", "demo-mini", Opinion::Allow).unwrap();
        assert_eq!(
            odd,
            r"system-ops item edit program 'a'\''b' --device 'demo-mini' --update allow"
        );
        assert_eq!(opinion_command("demo-cli", "-x", Opinion::Allow), None);
    }

    #[test]
    fn the_update_command_quotes_both_names_and_always_names_the_device() {
        assert_eq!(
            update_command("claude", "demo-mini").as_deref(),
            Some("system-ops update program 'claude' --device 'demo-mini'")
        );
        assert_eq!(
            update_command("a'b", "demo-mini").as_deref(),
            Some(r"system-ops update program 'a'\''b' --device 'demo-mini'")
        );
        assert_eq!(
            update_command("$(x)", "demo-mini").as_deref(),
            Some("system-ops update program '$(x)' --device 'demo-mini'")
        );
        assert_eq!(
            update_command("my tool", "demo-mini").as_deref(),
            Some("system-ops update program 'my tool' --device 'demo-mini'")
        );
        for bad in ["-x", "de\u{1b}mo", "de\u{202e}mo"] {
            assert_eq!(update_command(bad, "demo-mini"), None, "{bad:?}");
            assert_eq!(update_command("claude", bad), None, "{bad:?}");
        }
        assert!(
            update_command("claude", "demo-mini")
                .unwrap()
                .starts_with(UPDATE_HEAD)
        );
    }

    // 명령 자체는 돌리지 않는다. 셸이 그 글을 낱말 몇 개로 가르는지만 본다.
    #[test]
    fn the_update_command_is_six_shell_words_on_both_shells() {
        for shell in ["/bin/sh", "/bin/dash"]
            .into_iter()
            .filter(|shell| std::path::Path::new(shell).exists())
        {
            for (name, device) in [
                ("claude", "demo-mini"),
                ("a'b", "demo-mini"),
                ("$(x)", "demo mini"),
                ("my tool", "demo-mini"),
            ] {
                let command = update_command(name, device).unwrap();
                let out = std::process::Command::new(shell)
                    .args([
                        "-c",
                        &format!("set -- {command}; printf '%s\\n' \"$#\" \"$4\" \"$6\""),
                    ])
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{shell}: {command}");
                assert_eq!(
                    String::from_utf8(out.stdout).unwrap(),
                    format!("6\n{name}\n{device}\n"),
                    "{shell}: {command}"
                );
            }
        }
    }
}
