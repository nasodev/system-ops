//! 프로그램이 찍은 글을 터미널에 붙이기 전에 다듬는다(설계 5절 규칙 4). 장비나 프로그램이 찍은 글은 믿지 않는다.

use crate::reach::unsafe_to_show;

const MAX_CHARS: usize = 200;

/// 출력의 마지막 줄 하나를 다듬어 돌려준다. 남은 것이 빈 글이면 `None`.
/// 차례: ① 바이트를 글로 ② 비지 않은 마지막 줄 ③ 보이면 안 되는 글자를 지움 ④ 가림 ⑤ 홈을 `~`로 ⑥ 앞뒤 공백을 뗌 ⑦ 200자에서 자름.
pub fn last_line(output: &[u8], homes: [&str; 2]) -> Option<String> {
    let text = String::from_utf8_lossy(output);
    let picked = text.split(['\n', '\r']).rfind(|line| {
        line.chars()
            .any(|c| !c.is_whitespace() && !unsafe_to_show(c))
    })?;
    let cleaned: String = picked.chars().filter(|&c| !unsafe_to_show(c)).collect();
    let masked = mask_tokens(&mask_credentials(&cleaned));
    let homed = replace_homes(&masked, homes);
    let cut: String = homed.trim().chars().take(MAX_CHARS).collect();
    if cut.trim().is_empty() {
        None
    } else {
        Some(cut)
    }
}

/// `://`와 그 뒤 첫 `/`·공백 앞의 `@` 사이를 `***`로 바꾼다.
fn mask_credentials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let after = at + 3;
        out.push_str(&rest[..after]);
        rest = &rest[after..];
        let end = rest
            .find(|c: char| c == '/' || c.is_whitespace())
            .unwrap_or(rest.len());
        if let Some(pos) = rest[..end].rfind('@') {
            out.push_str("***");
            rest = &rest[pos..];
        }
    }
    out.push_str(rest);
    out
}

/// `token=`, `_authToken=` 바로 뒤의 낱말(다음 공백까지)을 대소문자를 가리지 않고 `***`로 바꾼다.
/// `Bearer`는 뒤에 이어진 공백(없거나 여럿)을 그대로 두고 그다음 낱말을 바꾼다. 공백이 둘이거나, 탭이 ③에서 지워져
/// 낱말이 `Bearer`에 붙은 글도 가려진다.
fn mask_tokens(text: &str) -> String {
    // (찾는 글, 뒤의 공백을 건너뛰는가)
    const NEEDLES: [(&str, bool); 3] =
        [("token=", false), ("_authtoken=", false), ("bearer", true)];
    let mut current = text.to_string();
    for (needle, skip_spaces) in NEEDLES {
        let mut out = String::with_capacity(current.len());
        let mut rest = current.as_str();
        loop {
            let lower = rest.to_ascii_lowercase();
            let Some(at) = lower.find(needle) else {
                break;
            };
            let mut after = at + needle.len();
            if skip_spaces {
                after += rest[after..]
                    .find(|c: char| !c.is_whitespace())
                    .unwrap_or(rest.len() - after);
            }
            out.push_str(&rest[..after]);
            rest = &rest[after..];
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            if end > 0 {
                out.push_str("***");
                rest = &rest[end..];
            }
        }
        out.push_str(rest);
        current = out;
    }
    current
}

/// 홈 둘을 `~`로 바꾼다(긴 것 먼저). 빈 글이나 `/`인 홈은 바꾸지 않고, 홈 뒤가 줄의 끝이거나 이름을 잇는 글자
/// (ASCII 영문자·숫자·`-`·`_`)가 아닐 때만 바꾼다. 홈이 `/opt/demo-home`이면 그 뒤의 `:`·`)`·`.`에서는 바꾸고
/// `/opt/demo-home2`는 그대로 둔다.
fn replace_homes(text: &str, homes: [&str; 2]) -> String {
    let mut list: Vec<&str> = homes
        .into_iter()
        .filter(|h| !h.is_empty() && *h != "/")
        .collect();
    list.sort_by_key(|h| std::cmp::Reverse(h.len()));
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'scan: while i < text.len() {
        for home in &list {
            if text[i..].starts_with(home) {
                let next = text[i + home.len()..].chars().next();
                if !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                    out.push('~');
                    i += home.len();
                    continue 'scan;
                }
            }
        }
        let c = text[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOMES: [&str; 2] = ["/opt/demo-home", "/data/opt/demo-home"];

    fn t(text: &str) -> Option<String> {
        last_line(text.as_bytes(), HOMES)
    }

    #[test]
    fn the_line_is_picked_before_anything_else() {
        assert_eq!(
            (
                last_line(b"first token=abc\nlast\n\n", HOMES),
                t("10%\r50%\r100%\n")
            ),
            (Some("last".into()), Some("100%".into()))
        );
        for empty in ["", " \n\t\n", "\u{1b}\n"] {
            assert_eq!(t(empty), None, "{empty:?}");
        }
    }

    #[test]
    fn control_and_format_characters_are_removed() {
        assert_eq!(t("\u{1b}[31merr\u{1b}[0m"), Some("[31merr[0m".into()));
        assert_eq!(
            (t("de\u{200b}mo"), t("demo\u{202e}txt")),
            (Some("demo".into()), Some("demotxt".into()))
        );
        // 지움이 가림과 홈 바꾸기보다 먼저다: 숨은 글자로 낱말이나 홈을 가른 글도 가려지고 바뀐다.
        assert_eq!(t("to\u{200b}ken=abc"), Some("token=***".into()));
        assert_eq!(
            t(&format!(
                "at {}/x",
                HOMES[0].replacen("de", "de\u{200b}", 1)
            )),
            Some("at ~/x".into())
        );
    }

    #[test]
    fn credentials_in_addresses_and_token_words_are_masked() {
        assert_eq!(
            t("fetch https://demo-user:demo-pass@example.com/x failed"),
            Some("fetch https://***@example.com/x failed".into())
        );
        assert_eq!(
            (t("_authToken=abc123 x"), t("token=abc")),
            (Some("_authToken=*** x".into()), Some("token=***".into()))
        );
        assert_eq!(
            (t("Authorization: bearer abc.def"), t("TOKEN=abc")),
            (
                Some("Authorization: bearer ***".into()),
                Some("TOKEN=***".into())
            )
        );
    }

    #[test]
    fn the_word_after_bearer_is_masked_whatever_space_comes_between() {
        assert_eq!(
            (
                t("Authorization: Bearer  abc.def"),
                t("Authorization: Bearer\tabc.def")
            ),
            (
                Some("Authorization: Bearer  ***".into()),
                Some("Authorization: Bearer***".into())
            )
        );
        assert_eq!(
            (t("Bearer abc"), t("Authorization: Bearer")),
            (
                Some("Bearer ***".into()),
                Some("Authorization: Bearer".into())
            )
        );
    }

    #[test]
    fn both_homes_become_a_tilde() {
        assert_eq!(
            t("at /data/opt/demo-home/.npm/x and /opt/demo-home/.npm"),
            Some("at ~/.npm/x and ~/.npm".into())
        );
        assert_eq!(
            t("at /opt/demo-home2/x"),
            Some("at /opt/demo-home2/x".into())
        );
        for homes in [["", ""], ["/", "/"]] {
            assert_eq!(
                last_line(b"at /opt/demo-home/x", homes),
                Some("at /opt/demo-home/x".into())
            );
        }
    }

    #[test]
    fn a_home_followed_by_a_mark_that_is_not_part_of_a_name_becomes_a_tilde() {
        assert_eq!(
            (
                t("PATH=/opt/demo-home:/usr/bin"),
                t("(/opt/demo-home)"),
                t("in /opt/demo-home.")
            ),
            (
                Some("PATH=~:/usr/bin".into()),
                Some("(~)".into()),
                Some("in ~.".into())
            )
        );
        for kept in [
            "/opt/demo-home2/x",
            "/opt/demo-home-old/x",
            "/opt/demo-home_x",
        ] {
            assert_eq!(t(kept), Some(kept.into()), "{kept}");
        }
    }

    #[test]
    fn the_line_ends_at_200_characters() {
        assert_eq!(t(&"가".repeat(300)).unwrap().chars().count(), 200);
        // ⑤ 홈 바꾸기 뒤에 ⑦ 자르기
        assert_eq!(
            t(&format!("{}/{}", HOMES[0], "가".repeat(300)))
                .unwrap()
                .chars()
                .count(),
            200
        );
    }

    #[test]
    fn bytes_that_are_not_text_do_not_stop_it() {
        assert!(last_line(b"\xff\xfeerr", HOMES).unwrap().ends_with("err"));
    }

    #[test]
    fn masking_sees_only_the_picked_line() {
        let got = t(
            "https://demo-user:demo-pass@example.com\n/opt/demo-home/x token=abc\ndone at /opt/demo-home/y",
        )
        .unwrap();
        assert_eq!(got, "done at ~/y");
    }
}
