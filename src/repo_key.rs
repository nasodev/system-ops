// 서버가 답한 글(저장소 열쇠, 이미지 글, 커밋 꼴)을 읽는 글자 규칙입니다. 프로세스도 파일도 쓰지 않습니다.
// 읽는 쪽이 먼저 걸렀더라도 받는 글자를 여기서 스스로 다시 봅니다.

use crate::repo_ref::RepoRef;

// 서버가 줄여 보낸 열쇠 `호스트 주인/이름`을 읽은 것입니다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoKey {
    // 받은 글 그대로입니다(대소문자 그대로). 저장소를 견주는 데는 쓰지 않습니다.
    pub host: String,
    pub repo: RepoRef,
}

// 이미지 글을 호스트, 경로의 조각, 꼬리표로 나눈 것입니다. 글자는 받은 그대로입니다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageParts<'a> {
    pub host: Option<&'a str>,
    // 호스트, 다이제스트, 꼬리표를 뗀 조각들입니다. `.`과 `..` 조각도 그대로 듭니다.
    pub path: Vec<&'a str>,
    pub tag: Option<&'a str>,
}

// 1~300바이트이고 빈칸 하나로 호스트와 경로가 나뉘어야 받습니다. 호스트는 `[A-Za-z0-9._-]` 1~253자이고
// 경로는 path_repo의 규칙으로 읽습니다. 호스트는 받은 그대로 돌려줍니다.
pub fn parse_key(text: &str) -> Option<RepoKey> {
    if !(1..=300).contains(&text.len()) {
        return None;
    }
    let (host, path) = text.split_once(' ')?;
    if !(1..=253).contains(&host.len())
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    // 둘째 빈칸, 탭, 줄 끝 글자는 경로가 받는 글자가 아니라 여기서 걸립니다.
    let repo = path_repo(path)?;
    Some(RepoKey {
        host: host.to_string(),
        repo,
    })
}

// `주인/이름`만 든 글을 열쇠의 경로와 같은 규칙으로 읽습니다. `[A-Za-z0-9._/-]`만 받고, 양쪽 `/`, 끝의 `.git`,
// 다시 끝의 `/`를 뗀 뒤 조각이 둘 이상이며 빈 조각, `.`, `..`이 없어야 합니다. 주인과 이름은 소문자입니다.
pub fn path_repo(path: &str) -> Option<RepoRef> {
    if !path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
    {
        return None;
    }
    // parse_remote가 떼는 차례와 같습니다.
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let path = path.trim_end_matches('/');
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() < 2
        || segments
            .iter()
            .any(|s| s.is_empty() || *s == "." || *s == "..")
    {
        return None;
    }
    Some(RepoRef {
        owner: segments[0].to_lowercase(),
        name: segments[1..].join("/").to_lowercase(),
    })
}

// 이미지 글이 받는 바이트입니다(영문·숫자와 . _ / : @ -). 서버의 답을 읽는 쪽도 이 규칙으로 거릅니다.
pub(crate) fn image_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b':' | b'@' | b'-')
}

// 이미지 ID(`sha256:`으로 시작하거나 `/`·`:`·`@` 없이 16진 12자 이상)와 받는 글자 밖의 글은 읽지 않습니다.
// 다이제스트를 버리고, 마지막 조각의 첫 `:` 뒤를 꼬리표로 읽습니다(레지스트리의 포트와 헷갈리지 않게).
pub fn image_parts(image: &str) -> Option<ImageParts<'_>> {
    if image.is_empty() || !image.bytes().all(image_byte) {
        return None;
    }
    if image.starts_with("sha256:") {
        return None;
    }
    if !image.contains(['/', ':', '@'])
        && image.len() >= 12
        && image.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    // 첫 `@`부터 끝까지는 다이제스트라 버립니다.
    let named = image.split_once('@').map_or(image, |(name, _)| name);
    let mut segments: Vec<&str> = named.split('/').collect();
    if segments.iter().any(|s| s.is_empty()) {
        return None;
    }
    let last = segments.pop()?;
    let (name, tag) = match last.split_once(':') {
        Some((name, tag)) => (name, Some(tag)),
        None => (last, None),
    };
    if name.is_empty() || tag.is_some_and(str::is_empty) {
        return None;
    }
    segments.push(name);
    let first = segments[0];
    let host = if segments.len() >= 2 && (first.contains(['.', ':']) || first == "localhost") {
        Some(segments.remove(0))
    } else {
        None
    };
    Some(ImageParts {
        host,
        path: segments,
        tag,
    })
}

// 호스트가 `ghcr.io`이고 경로가 두 조각 이상일 때만 앞 두 조각을 주인과 이름으로 읽습니다.
// 경로에 `.`이나 `..` 조각이 있으면 어느 자리에 있든 저장소로 읽지 않습니다.
pub fn image_repo(image: &str) -> Option<RepoRef> {
    let parts = image_parts(image)?;
    if !parts
        .host
        .is_some_and(|h| h.eq_ignore_ascii_case("ghcr.io"))
    {
        return None;
    }
    if parts.path.len() < 2 || parts.path.iter().any(|s| *s == "." || *s == "..") {
        return None;
    }
    Some(RepoRef {
        owner: parts.path[0].to_lowercase(),
        name: parts.path[1].to_lowercase(),
    })
}

// 16진이고 길이가 40이나 64면 받고, 7~39자면 a~f가 하나라도 있을 때만 받습니다(숫자뿐인 것은 날짜나 빌드 번호입니다).
pub fn commit_like(text: &str) -> Option<String> {
    if !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = text.len();
    let has_letter = text.bytes().any(|b| b.is_ascii_alphabetic());
    if matches!(n, 40 | 64) || ((7..=39).contains(&n) && has_letter) {
        Some(text.to_ascii_lowercase())
    } else {
        None
    }
}

// 소문자 `sha-` 뒤가 16진 7~40자나 64자면 숫자뿐이어도 받고, 앞붙이가 없으면 commit_like로 읽습니다.
// 여기서 낸 값이 commit_like를 다시 지나지 못할 수 있습니다(`sha-1234567`의 `1234567`은 숫자뿐입니다).
pub fn tag_commit(tag: &str) -> Option<String> {
    match tag.strip_prefix("sha-") {
        Some(hex)
            if matches!(hex.len(), 7..=40 | 64) && hex.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            Some(hex.to_ascii_lowercase())
        }
        Some(_) => None,
        None => commit_like(tag),
    }
}

// 두 값이 위 두 함수가 낸 소문자라고 보고, 짧은 쪽이 긴 쪽의 앞부분인지 글자 그대로 봅니다.
pub fn commit_matches(a: &str, b: &str) -> bool {
    if a.len() <= b.len() {
        b.starts_with(a)
    } else {
        a.starts_with(b)
    }
}

// ASCII 글자의 대소문자만 가리지 않습니다. 앞뒤 공백을 떼지 않고 `-`와 `_`를 같게 보지 않으며 유니코드 대소문자를 접지 않습니다.
pub fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo_ref::parse_remote;

    fn r(owner: &str, name: &str) -> Option<RepoRef> {
        Some(RepoRef {
            owner: owner.into(),
            name: name.into(),
        })
    }

    fn parts<'a>(
        host: Option<&'a str>,
        path: &[&'a str],
        tag: Option<&'a str>,
    ) -> Option<ImageParts<'a>> {
        Some(ImageParts {
            host,
            path: path.to_vec(),
            tag,
        })
    }

    #[test]
    fn key_needs_two_clean_segments() {
        // 양쪽의 `/`, 끝의 `.git`, 다시 끝의 `/`를 뗀 뒤 조각이 둘 이상이면 받습니다.
        for (key, repo) in [
            ("github.com demo/demo-blog/", r("demo", "demo-blog")),
            ("github.com /demo/demo-blog.git/", r("demo", "demo-blog")),
            ("github.com demo/demo-blog/.git", r("demo", "demo-blog")),
        ] {
            assert_eq!(parse_key(key).map(|k| k.repo), repo, "{key}");
        }
        // 조각이 하나이거나 빈 조각, `.`, `..`이 있으면 없는 값입니다.
        for key in [
            "github.com demo",
            "github.com demo//demo-blog",
            "github.com demo/../demo-x",
            "github.com demo/./demo-x",
            "github.com demo/..",
            "github.com ./demo-blog",
            "github.com demo/",
            "github.com demo/.git",
            "github.com /",
            "github.com ",
        ] {
            assert_eq!(parse_key(key), None, "{key:?}");
        }
    }

    #[test]
    fn key_reads_the_same_repository_as_parse_remote() {
        for (key, repo) in [
            ("github.com demo/demo-blog", r("demo", "demo-blog")),
            ("GitHub.com Demo/Demo-Blog.git", r("demo", "demo-blog")),
            ("demo-alias demo/demo-blog", r("demo", "demo-blog")),
            (
                "git.example.com demo-team/demo-sub/demo-repo",
                r("demo-team", "demo-sub/demo-repo"),
            ),
        ] {
            assert_eq!(parse_key(key).map(|k| k.repo), repo, "{key}");
        }
        // 주소와 그 주소를 줄인 열쇠가 저마다 같은 기대와 맞는지 봅니다.
        for (url, key, repo) in [
            (
                "git@example.com:Demo/Demo-Blog.git",
                "example.com Demo/Demo-Blog",
                r("demo", "demo-blog"),
            ),
            (
                "https://example.com/demo/demo-blog",
                "example.com demo/demo-blog",
                r("demo", "demo-blog"),
            ),
            (
                "https://example.com/demo/demo-blog.git/",
                "example.com demo/demo-blog",
                r("demo", "demo-blog"),
            ),
            (
                "ssh://git@example.com:2222/demo/demo-blog.git",
                "example.com demo/demo-blog",
                r("demo", "demo-blog"),
            ),
            (
                "https://demo-user:demo-secret@example.com/demo/demo-blog.git",
                "example.com demo/demo-blog",
                r("demo", "demo-blog"),
            ),
            (
                "demo-alias:demo/demo-blog.git",
                "demo-alias demo/demo-blog",
                r("demo", "demo-blog"),
            ),
            (
                "https://example.com/demo-team/demo-sub/demo-blog.git",
                "example.com demo-team/demo-sub/demo-blog",
                r("demo-team", "demo-sub/demo-blog"),
            ),
        ] {
            assert_eq!(parse_remote(url), repo, "{url}");
            assert_eq!(parse_key(key).map(|k| k.repo), repo, "{key}");
        }
    }

    #[test]
    fn key_keeps_the_host_as_written() {
        for (key, host) in [
            ("GitHub.com Demo/Demo-Blog.git", "GitHub.com"),
            ("Git.Example.com demo/demo-blog", "Git.Example.com"),
            ("demo-alias demo/demo-blog", "demo-alias"),
            ("a demo/demo-blog", "a"),
        ] {
            assert_eq!(
                parse_key(key).map(|k| k.host).as_deref(),
                Some(host),
                "{key}"
            );
        }
        let host = "a".repeat(253);
        let key = format!("{host} demo/{}", "b".repeat(41));
        assert_eq!(key.len(), 300);
        assert_eq!(parse_key(&key).map(|k| k.host), Some(host));
    }

    #[test]
    fn key_drops_anything_that_looks_like_an_address() {
        assert!(parse_key("github.com demo/demo-blog").is_some());
        for text in [
            "https://github.com/demo/demo-blog",
            "git@github.com:demo/demo-blog.git",
            "github.com demo/demo-blog?token=demo-secret",
            "demo-user@github.com demo/demo-blog",
            "github.com:22 demo/demo-blog",
            "github.com demo/demo-blog#main",
            "github.com demo/demo%2Fblog",
            "github.com demo/데모",
            "깃.example.com demo/demo-blog",
            "",
            "github.com/demo/demo-blog",
            "github.com  demo/demo-blog",
            "github.com demo/demo-blog extra",
            " github.com demo/demo-blog",
            " demo/demo-blog",
            "github.com demo/demo-blog ",
            "github.com demo/demo-blog\n",
            "github.com\tdemo/demo-blog",
        ] {
            assert_eq!(parse_key(text), None, "{text:?}");
        }
        let fits = format!("github.com demo/{}", "b".repeat(284));
        assert_eq!(fits.len(), 300);
        assert!(parse_key(&fits).is_some());
        let long = format!("github.com demo/{}", "b".repeat(285));
        assert_eq!(long.len(), 301);
        assert_eq!(parse_key(&long), None);
        // 269바이트라 길이로는 걸리지 않고 호스트 254자로 걸립니다.
        let wide = format!("{} demo/demo-blog", "a".repeat(254));
        assert_eq!(parse_key(&wide), None);
    }

    // [Q1] 보고서에 저장된 repo(주인/이름)를 열쇠의 경로와 같은 규칙으로 읽습니다.
    #[test]
    fn path_repo_reads_owner_and_name_by_the_key_path_rule() {
        for (path, repo) in [
            ("demo/demo-blog", r("demo", "demo-blog")),
            ("Demo/Demo-Blog.git", r("demo", "demo-blog")),
            ("/demo/demo-blog/", r("demo", "demo-blog")),
            (
                "demo-team/demo-sub/demo-repo",
                r("demo-team", "demo-sub/demo-repo"),
            ),
            ("demo/..", None),
            ("demo/./demo-x", None),
            ("demo/../demo-x", None),
            ("demo//demo-blog", None),
            ("demo", None),
            ("", None),
            ("github.com demo/demo-blog", None),
            ("demo/demo blog", None),
            ("demo/demo-blog?token=demo-secret", None),
            ("demo@example/demo-blog", None),
            ("demo:demo/demo-blog", None),
            ("demo/데모", None),
        ] {
            assert_eq!(path_repo(path), repo, "{path:?}");
            assert_eq!(
                parse_key(&format!("demo-alias {path}")).map(|k| k.repo),
                repo,
                "{path:?}"
            );
        }
    }

    #[test]
    fn image_tag_is_read_after_the_last_slash() {
        let digest = format!("sha256:{}", "a".repeat(64));
        let upper = format!("GHCR.IO/Demo/Demo-Blog@{digest}");
        let tagged = format!("ghcr.io/demo/demo-blog:1.2@{digest}");
        for (image, expected) in [
            (
                "registry.example.com:5000/demo/demo-blog:1.2",
                parts(
                    Some("registry.example.com:5000"),
                    &["demo", "demo-blog"],
                    Some("1.2"),
                ),
            ),
            (
                "registry.example.com:5000/demo/demo-blog",
                parts(
                    Some("registry.example.com:5000"),
                    &["demo", "demo-blog"],
                    None,
                ),
            ),
            (
                "ghcr.io/demo/demo-blog/web:sha-4f2a9c1",
                parts(
                    Some("ghcr.io"),
                    &["demo", "demo-blog", "web"],
                    Some("sha-4f2a9c1"),
                ),
            ),
            (
                "demo/demo-blog:81c07de",
                parts(None, &["demo", "demo-blog"], Some("81c07de")),
            ),
            ("demo-proxy:2", parts(None, &["demo-proxy"], Some("2"))),
            ("demo-proxy", parts(None, &["demo-proxy"], None)),
            ("demo.proxy:2", parts(None, &["demo.proxy"], Some("2"))),
            (
                "localhost/demo-blog:1",
                parts(Some("localhost"), &["demo-blog"], Some("1")),
            ),
            (
                "localhost:5000/demo-blog",
                parts(Some("localhost:5000"), &["demo-blog"], None),
            ),
            (
                "demo.example/demo-blog",
                parts(Some("demo.example"), &["demo-blog"], None),
            ),
            (&upper, parts(Some("GHCR.IO"), &["Demo", "Demo-Blog"], None)),
            (
                &tagged,
                parts(Some("ghcr.io"), &["demo", "demo-blog"], Some("1.2")),
            ),
        ] {
            assert_eq!(image_parts(image), expected, "{image}");
        }
        for image in [
            "ghcr.io/demo/demo-blog:",
            "ghcr.io/demo//demo-blog:1",
            "/demo/demo-blog:1",
            "ghcr.io/demo/demo-blog/",
            "ghcr.io/demo/:1",
        ] {
            assert_eq!(image_parts(image), None, "{image}");
        }
    }

    #[test]
    fn image_ids_have_no_name_or_tag() {
        assert!(image_parts("demo-proxy:2").is_some());
        // 16진 11자는 이름입니다.
        assert!(image_parts(&"a".repeat(11)).is_some());
        // `:`가 있으면 이름과 꼬리표입니다.
        assert!(image_parts(&format!("{}:1", "a".repeat(12))).is_some());
        let id = format!("sha256:{}", "a".repeat(64));
        let short_lower = "a".repeat(12);
        let short_upper = "A".repeat(12);
        let short_digits = "1".repeat(12);
        let long = "a".repeat(64);
        for image in [
            id.as_str(),
            "sha256:demo",
            &short_lower,
            &short_upper,
            &short_digits,
            &long,
            "",
            "demo blog:1",
            "ghcr.io/demo/demo-blog:1 ",
            "ghcr.io/demo/demo-blog:1\n",
            "ghcr.io/demo/데모:1",
            "ghcr.io/demo/demo-blog:1+demo",
            "ghcr.io/demo/demo-blog?tag=1",
            "$(id)",
        ] {
            assert_eq!(image_parts(image), None, "{image:?}");
            assert_eq!(image_repo(image), None, "{image:?}");
        }
    }

    #[test]
    fn image_repo_is_read_from_ghcr_only() {
        let upper = format!("GHCR.IO/Demo/Demo-Blog@sha256:{}", "a".repeat(64));
        for (image, repo) in [
            ("ghcr.io/demo/demo-blog:latest", r("demo", "demo-blog")),
            ("ghcr.io/demo/demo-blog", r("demo", "demo-blog")),
            // 호스트는 대소문자를 가리지 않고, 주인과 이름은 소문자로 읽습니다.
            (&upper, r("demo", "demo-blog")),
            // 앞 두 조각만 저장소입니다.
            (
                "ghcr.io/demo/demo-blog/web:sha-4f2a9c1",
                r("demo", "demo-blog"),
            ),
            ("ghcr.io/demo-blog:1.2", None),
            ("demo/demo-blog:81c07de", None),
            ("demo-proxy:2", None),
            ("registry.example.com:5000/demo/demo-blog:1.2", None),
            ("registry.example.com/demo/demo-blog:1.2", None),
            ("ghcr.io.example.com/demo/demo-blog:1.2", None),
        ] {
            assert_eq!(image_repo(image), repo, "{image}");
        }
    }

    #[test]
    fn image_paths_with_dot_segments_are_not_repositories() {
        assert_eq!(image_repo("ghcr.io/demo/demo-x:1"), r("demo", "demo-x"));
        for image in [
            "ghcr.io/demo/..:1",
            "ghcr.io/demo/./demo-x:1",
            "ghcr.io/../demo-x:1",
            "ghcr.io/./demo/demo-x:1",
            "ghcr.io/demo/demo-x/..:1",
            "ghcr.io/demo//demo-x:1",
        ] {
            assert_eq!(image_repo(image), None, "{image}");
        }
        // `.`과 `..` 조각을 막는 것은 image_repo이고 이미지 글 나누기는 막지 않습니다.
        assert_eq!(
            image_parts("ghcr.io/demo/..:1"),
            parts(Some("ghcr.io"), &["demo", ".."], Some("1"))
        );
    }

    #[test]
    fn commit_like_rejects_digits_only_and_short() {
        let a40 = "a".repeat(40);
        let d40 = "1".repeat(40);
        let a64 = "a".repeat(64);
        let d64 = "1".repeat(64);
        let upper40 = "A".repeat(40);
        let mixed39 = format!("{}a", "1".repeat(38));
        let d39 = "1".repeat(39);
        let a41 = "a".repeat(41);
        let a63 = "a".repeat(63);
        let a65 = "a".repeat(65);
        for (text, expected) in [
            ("4f2a9c1", Some("4f2a9c1")),
            ("81c07de", Some("81c07de")),
            ("defaced", Some("defaced")),
            ("4F2A9C1", Some("4f2a9c1")),
            ("111111F", Some("111111f")),
            (&a40, Some(a40.as_str())),
            (&d40, Some(d40.as_str())),
            (&a64, Some(a64.as_str())),
            (&d64, Some(d64.as_str())),
            (&upper40, Some(a40.as_str())),
            (&mixed39, Some(mixed39.as_str())),
            ("20261211", None),
            ("1234567", None),
            (&d39, None),
            ("4f2a9c", None),
            (&a41, None),
            (&a63, None),
            (&a65, None),
            ("v1.2.3", None),
            ("main-4f2a9c1", None),
            ("4f2a9c1-amd64", None),
            ("4f2a9cg", None),
            ("4f2a9c1 ", None),
            (" 4f2a9c1", None),
            ("", None),
        ] {
            assert_eq!(commit_like(text).as_deref(), expected, "{text:?}");
        }
    }

    #[test]
    fn tag_commit_accepts_bare_hex_and_sha_prefix_only() {
        let sha_d40 = format!("sha-{}", "1".repeat(40));
        let sha_a64 = format!("sha-{}", "a".repeat(64));
        let a40 = "a".repeat(40);
        let sha_a41 = format!("sha-{}", "a".repeat(41));
        let sha_a63 = format!("sha-{}", "a".repeat(63));
        let sha_a65 = format!("sha-{}", "a".repeat(65));
        for (tag, expected) in [
            ("sha-1234567", Some("1234567")),
            ("sha-4f2a9c1", Some("4f2a9c1")),
            ("sha-4F2A9C1", Some("4f2a9c1")),
            (&sha_d40, Some(&sha_d40["sha-".len()..])),
            (&sha_a64, Some(&sha_a64["sha-".len()..])),
            ("4F2A9C1", Some("4f2a9c1")),
            ("defaced", Some("defaced")),
            ("81c07de", Some("81c07de")),
            (&a40, Some(a40.as_str())),
            ("20261211", None),
            ("1234567", None),
            ("4f2a9c", None),
            ("v1.2.3", None),
            ("main-4f2a9c1", None),
            ("4f2a9c1-amd64", None),
            ("SHA-1234567", None),
            ("sha-123456", None),
            ("sha-", None),
            (&sha_a41, None),
            (&sha_a63, None),
            (&sha_a65, None),
            ("sha-4f2a9cg", None),
            ("sha-sha-4f2a9c1", None),
            ("latest", None),
            ("1.2", None),
            ("", None),
        ] {
            assert_eq!(tag_commit(tag).as_deref(), expected, "{tag:?}");
        }
        // tag_commit이 낸 값이 commit_like를 다시 지나지 못할 수 있습니다(숫자뿐인 일곱 자).
        assert_eq!(tag_commit("sha-1234567").as_deref(), Some("1234567"));
        assert_eq!(commit_like("1234567"), None);
        for (image, expected) in [
            ("ghcr.io/demo/demo-blog/web:sha-4f2a9c1", Some("4f2a9c1")),
            ("demo/demo-blog:81c07de", Some("81c07de")),
            ("ghcr.io/demo/demo-blog:latest", None),
            ("registry.example.com:5000/demo/demo-blog", None),
        ] {
            assert_eq!(
                image_parts(image)
                    .and_then(|p| p.tag)
                    .and_then(tag_commit)
                    .as_deref(),
                expected,
                "{image}"
            );
        }
    }

    #[test]
    fn commit_matches_compares_the_shorter_as_a_prefix() {
        let full = format!("4f2a9c1{}", "0".repeat(33));
        assert_eq!(full.len(), 40);
        assert!(commit_matches("4f2a9c1", &full));
        assert!(commit_matches(&full, "4f2a9c1"));
        assert!(commit_matches(&full, &full));
        assert!(!commit_matches("81c07de", &full));
        assert!(!commit_matches(&full, "81c07de"));
        assert!(!commit_matches("4f2a9c1", "81c07de"));
        // 앞부분이 아니라 끝에 든 것은 같은 커밋이 아닙니다.
        let tail = format!("{}4f2a9c1", "0".repeat(33));
        assert!(!commit_matches("4f2a9c1", &tail));
        assert!(!commit_matches(&tail, "4f2a9c1"));
    }

    #[test]
    fn names_match_by_ascii_case_only() {
        for (a, b, expected) in [
            ("Demo-Blog", "demo-blog", true),
            // ASCII 글자만 접습니다.
            ("DEMO-é", "demo-é", true),
            // 앞뒤 공백을 떼지 않습니다.
            (" demo-blog", "demo-blog", false),
            ("demo-blog ", "demo-blog", false),
            // `-`와 `_`는 다른 글자입니다.
            ("demo-blog", "demo_blog", false),
            // 유니코드 대소문자를 접지 않습니다.
            ("demo-é", "demo-É", false),
            ("demo-blog", "demo-blo", false),
        ] {
            assert_eq!(same_name(a, b), expected, "{a:?} {b:?}");
        }
    }
}
