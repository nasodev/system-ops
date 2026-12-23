// 받아 올 주소의 꼴입니다. 꼴 셋만 받고 글자까지 정합니다. 파일도 네트워크도 건드리지 않습니다.

// 주소 전체의 글자 수 한도입니다(8.4의 "모두 300자까지").
const MAX_LEN: usize = 300;

// 주소의 갈래입니다. `Ssh`는 scp 꼴과 `ssh://` 꼴을 함께 뜻합니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Https,
    Ssh,
    // 시험 빌드에서만: 임시 폴더의 맨몸 저장소입니다.
    #[cfg(test)]
    Local,
}

// 받은 주소입니다. `text`는 받은 글 그대로이고 `parse`와 시험 빌드의 `local`만 짓습니다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    kind: Kind,
    text: String,
}

// 8.4의 꼴 셋 가운데 하나이면 Some입니다. 받은 글을 다듬지도 소문자로 바꾸지도 않습니다.
pub fn parse(text: &str) -> Option<Address> {
    // 받는 글은 ASCII뿐이라 바이트 수가 글자 수입니다. ASCII가 아닌 글은 글자 규칙에도 걸립니다.
    if text.len() > MAX_LEN {
        return None;
    }
    let kind = if let Some(rest) = text.strip_prefix("https://") {
        url_shape(rest, false).then_some(Kind::Https)?
    } else if let Some(rest) = text.strip_prefix("ssh://") {
        url_shape(rest, true).then_some(Kind::Ssh)?
    } else if text.contains("://") {
        return None;
    } else {
        scp_shape(text).then_some(Kind::Ssh)?
    };
    Some(Address {
        kind,
        text: text.to_string(),
    })
}

impl Address {
    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn is_ssh(&self) -> bool {
        self.kind == Kind::Ssh
    }

    // git에 주는 글입니다(.git/config의 url).
    pub fn as_str(&self) -> &str {
        &self.text
    }

    // 시험 빌드에서만: 임시 폴더의 맨몸 저장소를 가리키는 주소입니다. 제품은 `parse`로만 짓습니다.
    #[cfg(test)]
    pub fn local(path: &std::path::Path) -> Address {
        Address {
            kind: Kind::Local,
            text: path.to_string_lossy().into_owned(),
        }
    }
}

// URL 꼴(스킴 뒤의 글): `[사용자@]호스트[:포트]/<마디>(/<마디>)*`입니다. 사용자는 `ssh://`에서만 받습니다.
fn url_shape(rest: &str, takes_user: bool) -> bool {
    let Some((authority, path)) = rest.split_once('/') else {
        return false;
    };
    let (front, port) = match authority.split_once(':') {
        Some((front, port)) => (front, Some(port)),
        None => (authority, None),
    };
    let host = match front.split_once('@') {
        Some((user, host)) => {
            if !takes_user || !user_ok(user) {
                return false;
            }
            host
        }
        None => front,
    };
    host_ok(host) && port.is_none_or(port_ok) && path_ok(path)
}

// scp 꼴: `[사용자@]호스트:[/]<마디>(/<마디>)*`입니다. 포트는 없습니다.
fn scp_shape(text: &str) -> bool {
    let Some((front, rest)) = text.split_once(':') else {
        return false;
    };
    let host = match front.split_once('@') {
        Some((user, host)) => {
            if !user_ok(user) {
                return false;
            }
            host
        }
        None => front,
    };
    let path = rest.strip_prefix('/').unwrap_or(rest);
    host_ok(host) && path_ok(path)
}

// 호스트와 사용자에 쓰는 글자입니다: `[A-Za-z0-9._-]`.
fn name_letter(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
}

// 호스트: 비지 않고, 글자 규칙을 지키고, `-`나 `.`로 시작하지 않습니다.
fn host_ok(host: &str) -> bool {
    !host.is_empty()
        && host.chars().all(name_letter)
        && !host.starts_with('-')
        && !host.starts_with('.')
}

// 사용자: 비지 않고, 글자 규칙을 지키고, `-`로 시작하지 않습니다.
fn user_ok(user: &str) -> bool {
    !user.is_empty() && user.chars().all(name_letter) && !user.starts_with('-')
}

// 포트: 숫자 1~5자입니다. 수로 바꿔 읽지 않습니다(`+22`가 읽히므로).
fn port_ok(port: &str) -> bool {
    (1..=5).contains(&port.len()) && port.chars().all(|c| c.is_ascii_digit())
}

// 경로: `/`로 가른 마디마다 비지 않고 `.`도 `..`도 아니며 `[A-Za-z0-9._~+-]`만 씁니다.
fn path_ok(path: &str) -> bool {
    path.split('/').all(|segment| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '+' | '-'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const SITE: &str = "https://example.com/demo/demo-site.git"; // 9.2의 본보기 둘
    const BLOG: &str = "git@example.com:demo/demo-blog.git";
    fn kind_of(text: &str) -> Option<Kind> {
        parse(text).map(|address| address.kind())
    }
    fn refused(texts: &[&str]) {
        for text in texts {
            assert_eq!(parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn the_three_shapes_are_taken() {
        for text in [
            SITE,
            "https://example.com:8443/demo/demo-site.git",
            "https://example.com/demo-site",
            "https://demo-1.example.com/~demo/demo+site_2.git",
        ] {
            assert_eq!(kind_of(text), Some(Kind::Https), "{text}");
        }
        for text in [
            BLOG,
            "example.com:demo/demo-blog.git",
            "git@example.com:/demo/demo-blog.git",
            "example.com:/demo/demo-blog.git",
            "example.com:demo-blog.git",
            ".demo_user@example.com:demo/demo-blog.git", // 사용자는 `-`로만 시작하지 못한다
            "ssh://git@example.com:2222/demo/demo-blog.git",
            "ssh://example.com/demo/demo-blog.git",
            "ssh://git@example.com/demo/demo-blog.git",
            "ssh://example.com:22/demo/demo-blog.git",
        ] {
            assert_eq!(kind_of(text), Some(Kind::Ssh), "{text}");
        }
        // 대문자가 든 경로와 `_`가 든 호스트도 받고, 글자의 크기를 바꾸지 않는다.
        let mixed = "https://demo_1.example.com/Demo/Demo-Site.git";
        assert_eq!(
            parse(mixed).map(|address| (address.kind(), address.as_str().to_string())),
            Some((Kind::Https, mixed.to_string()))
        );
    }

    #[test]
    fn every_refused_shape_is_none() {
        let with_user = "https://demo:example-token@example.com/demo/demo-site.git";
        let stored = crate::redact::redact_url(with_user);
        let local =
            crate::collect::git::classify_remote("origin", "/opt/demo-home/code/demo-site").url;
        assert_eq!(
            (stored.as_str(), local.as_str()),
            ("https://***@example.com/demo/demo-site.git", "local")
        ); // 등록이 저장하는 꼴 그대로
        refused(&[
            with_user,
            stored.as_str(),
            local.as_str(),
            "https://demo@example.com/demo/demo-site.git",
            "https://example.com/demo/demo%2Fsite.git",
            "git@example.com:demo/demo%20blog.git",
            "https://example.com/demo/demo-site.git?ref=main",
            "https://example.com/demo/demo-site.git#main",
            "https://example.com/demo\\demo-site.git",
            "https://example.com/demo/demo site.git",
            "git@example.com:demo/demo blog.git",
            " https://example.com/demo/demo-site.git",
            "https://example.com/demo/demo-site.git ",
            "https://example.com/demo/\"demo-site\".git",
            "git@example.com:demo/'demo-blog'.git",
            "git@example.com:demo/`demo`.git",
            "git@example.com:demo/$demo.git",
            "git@example.com:demo/demo;blog.git",
            "http://example.com/demo/demo-site.git",
            "git://example.com/demo/demo-site.git",
            "file:///opt/demo-home/code/demo-site",
            "ssh+git://example.com/demo/demo-site.git",
            "/opt/demo-home/code/demo-site",
            "./demo-site",
            "../demo-site",
            "~/code/demo-site",
            "demo-site",
            "ext::sh -c demo",
            "ext::demo",
            "https://example.com/demo/../other/repo",
            "git@example.com:demo/../other/repo",
            "ssh://git@example.com/../demo/repo",
            "git@example.com:../repo",
            "https://example.com/demo/./repo",
            "git@example.com:./repo",
            "https://example.com/demo//repo",
            "git@example.com:demo//repo",
            "ssh://git@example.com//demo/repo",
            "https://example.com/demo/demo-site.git/",
            "git@example.com:demo/demo-blog.git/",
            "ssh://git@example.com/demo/demo-blog.git/",
        ]);
    }

    #[test]
    fn a_host_or_user_starting_with_a_dash_or_dot_is_refused() {
        refused(&[
            "-oProxyCommand=demo:demo/repo.git",
            "-oProxyCommand=demo@example.com:demo/repo.git",
            "ssh://-oProxyCommand=demo/demo/repo.git",
            "ssh://-oProxyCommand=demo@example.com/demo/repo.git",
            // 글자는 모두 받는 것이고 시작만 걸리는 것들
            "-demo.example.com:demo/repo.git",
            "git@-demo.example.com:demo/repo.git",
            "-demo@example.com:demo/repo.git",
            "ssh://-demo.example.com/demo/repo.git",
            "ssh://git@-demo.example.com/demo/repo.git",
            "ssh://-demo@example.com/demo/repo.git",
            "https://-demo.example.com/demo/repo.git",
            ".example.com:demo/repo.git",
            "git@.example.com:demo/repo.git",
            "ssh://.example.com/demo/repo.git",
            "https://.example.com/demo/repo.git",
        ]);
        for text in [
            "demo-user@demo-1.example.com:demo/repo.git",
            "ssh://demo.user@demo-1.example.com/demo/repo.git",
        ] {
            assert!(parse(text).is_some(), "{text}");
        }
    } // 가운데의 `-`와 `.`은 받는다

    #[test]
    fn the_port_is_one_to_five_digits() {
        for port in ["1", "22", "8443", "65535", "99999", "00000"] {
            for text in [
                format!("https://example.com:{port}/demo/demo-site.git"),
                format!("ssh://git@example.com:{port}/demo/demo-blog.git"),
            ] {
                assert!(parse(&text).is_some(), "{text}");
            }
        }
        for port in [
            "", "123456", "22a", "a22", "2 2", "-1", "+22", "２２", "22:22",
        ] {
            for text in [
                format!("https://example.com:{port}/demo/demo-site.git"),
                format!("ssh://git@example.com:{port}/demo/demo-blog.git"),
            ] {
                assert_eq!(parse(&text), None, "{text:?}");
            }
        }
    }

    #[test]
    fn the_length_limit_is_300() {
        for base in [
            "https://example.com/",
            "git@example.com:",
            "ssh://git@example.com/",
        ] {
            let fit = format!("{base}{}", "a".repeat(300 - base.len()));
            assert_eq!(fit.chars().count(), 300);
            assert!(parse(&fit).is_some(), "{base}");
            assert_eq!(parse(&format!("{fit}a")), None, "{base}");
        }
    }

    #[test]
    fn the_address_text_is_kept_as_given() {
        for text in [
            SITE,
            BLOG,
            "git@example.com:/demo/demo-blog.git",
            "ssh://git@example.com:2222/demo/demo-blog.git",
            "git@demo_1.example.com:Demo/Demo-Blog.git", // 대문자도 그대로 둔다(경로의 크기를 가리는 호스트가 있다)
        ] {
            let address = parse(text).unwrap();
            assert_eq!(
                (address.as_str(), address.is_ssh()),
                (text, !text.starts_with("https://")),
                "{text}"
            );
        }
        // 시험 빌드의 로컬 주소: 글은 경로 그대로이고 ssh가 아니다. parse는 그 글을 받지 않는다(제품은 parse로만 짓는다).
        let local = Address::local(Path::new("/opt/demo-home/remotes/demo-site.git"));
        assert_eq!(
            (local.kind(), local.is_ssh(), local.as_str()),
            (Kind::Local, false, "/opt/demo-home/remotes/demo-site.git")
        );
        assert_eq!(parse(local.as_str()), None);
    }

    #[test]
    fn control_and_non_ascii_letters_are_refused() {
        refused(&[
            "https://example.com/demo/demo-site.git\n",
            "\nhttps://example.com/demo/demo-site.git",
            "https://example.com/demo/\ndemo-site.git",
            "git@example.com:demo/demo-blog.git\n",
            "https://example.com/demo/demo\tsite.git",
            "git@example.com:demo/demo-blog.git\t",
            "https://example.com/demo/demo-site.git\0",
            "git@exam\0ple.com:demo/demo-blog.git",
            "https://example.com/demo/demo-site.git\r",
            "https://example.com/demo/demo\u{7f}site.git",
            "https://예시.example/demo/demo-site.git",
            "https://example.com/demo/저장소.git",
            "git@예시.example:demo/demo-blog.git",
            "깃@example.com:demo/demo-blog.git",
            "git@example.com:demo/저장소.git",
            "https://example.com/demo/d\u{117}mo.git",
        ]);
    }

    #[test]
    fn an_upper_case_scheme_and_an_ipv6_host_are_refused() {
        refused(&[
            "HTTPS://example.com/demo/demo-site.git",
            "Https://example.com/demo/demo-site.git",
            "SSH://git@example.com/demo/demo-blog.git",
            "Ssh://git@example.com/demo/demo-blog.git",
            "https://[::1]/demo/demo-site.git",
            "ssh://[::1]/demo/demo-blog.git",
            "ssh://git@[::1]:22/demo/demo-blog.git",
            "[::1]:demo/demo-blog.git",
            "git@[::1]:demo/demo-blog.git",
            "example.com:",
            "git@example.com:",
            "example.com:/",
            "https://example.com",
            "https://example.com/",
            "ssh://git@example.com",
            "ssh://git@example.com:22",
            // 빈 호스트와 빈 사용자, `@`가 둘
            ":demo/demo-blog.git",
            "@example.com:demo/demo-blog.git",
            "git@:demo/demo-blog.git",
            "https:///demo/demo-site.git",
            "ssh://@example.com/demo/demo-blog.git",
            "ssh://git@/demo/demo-blog.git",
            "a@b@example.com:demo/demo-blog.git",
            "",
            "https://",
            "ssh://",
        ]);
    }
}
