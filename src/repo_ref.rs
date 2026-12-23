// git 원격 주소를 "주인/이름"으로 읽습니다. 같은 저장소를 가리키는 주소끼리 비교하려는 것입니다.

// 주인과 이름은 둘 다 소문자입니다. 이름에는 `/`가 들어갈 수 있습니다(`team/sub/repo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRef {
    pub owner: String,
    pub name: String,
}

// 호스트, 프로토콜, 사용자 정보, 포트, 끝의 `.git`과 `/`는 버립니다.
// 경로의 첫 조각이 주인, 나머지가 이름입니다. 주인이나 이름을 못 찾으면 None입니다.
pub fn parse_remote(url: &str) -> Option<RepoRef> {
    let url = url.trim();
    let path = if let Some((scheme, rest)) = url.split_once("://") {
        // file:// 은 내 컴퓨터 안의 폴더라서 저장소 주소로 보지 않습니다.
        if scheme.eq_ignore_ascii_case("file") {
            return None;
        }
        // `호스트[:포트]/경로`에서 첫 `/` 뒤가 경로입니다.
        rest.split_once('/')?.1
    } else {
        // `호스트:경로` 꼴(scp 방식). 호스트가 비었거나 `/`가 끼면 경로로 봅니다.
        let (host, path) = url.split_once(':')?;
        if host.is_empty() || host.contains('/') {
            return None;
        }
        path
    };
    // 양쪽 `/`를 걷어내고 `.git`을 떼고, 떼고 난 끝의 `/`도 걷어냅니다.
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.trim_end_matches('/').split_once('/')?;
    let name = name.trim_start_matches('/');
    if owner.is_empty() || name.is_empty() {
        return None;
    }
    Some(RepoRef {
        owner: owner.to_lowercase(),
        name: name.to_lowercase(),
    })
}

// 두 원격 주소가 같은 저장소인지 봅니다. 주인과 이름이 같으면 같습니다. (호스트, 방식, `.git`, 대소문자는 보지 않습니다)
// 어느 한쪽에서 저장소를 읽을 수 없으면(예: 로컬 원격의 "local") 글자 그대로 견줍니다.
// 원격이 없는 것끼리는 같고, 한쪽만 없으면 다릅니다.
pub fn same_repository(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => match (parse_remote(a), parse_remote(b)) {
            (Some(x), Some(y)) => x == y,
            _ => a == b,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(owner: &str, name: &str) -> Option<RepoRef> {
        Some(RepoRef {
            owner: owner.into(),
            name: name.into(),
        })
    }

    #[test]
    fn every_spelling_of_one_repository_reads_the_same() {
        for url in [
            "git@example.com:Demo/Demo-Blog.git",
            "https://example.com/demo/demo-blog",
            "https://example.com/demo/demo-blog.git/",
            "ssh://git@example.com:2222/demo/demo-blog.git",
            "https://user:secret@example.com/demo/demo-blog.git",
            "demo-alias:demo/demo-blog.git",
        ] {
            assert_eq!(parse_remote(url), r("demo", "demo-blog"), "{url}");
        }
    }

    #[test]
    fn nested_paths_keep_the_first_segment_as_owner() {
        assert_eq!(
            parse_remote("https://git.example.com/team/sub/repo.git"),
            r("team", "sub/repo")
        );
    }

    #[test]
    fn same_repository_reads_both_addresses_and_falls_back_to_text() {
        let ssh = Some("git@example.com:demo/blog.git");
        assert!(same_repository(ssh, Some("https://example.com/Demo/blog")));
        assert!(!same_repository(ssh, Some("git@example.com:acme/blog.git")));
        // 원격이 생기거나 없어진 것은 다릅니다.
        assert!(!same_repository(None, ssh));
        assert!(!same_repository(ssh, None));
        assert!(same_repository(None, None));
        // 읽을 수 없는 주소는 글자 그대로 견줍니다.
        assert!(same_repository(Some("local"), Some("local")));
        assert!(!same_repository(Some("local"), ssh));
    }

    #[test]
    fn addresses_without_an_owner_are_not_repositories() {
        for url in [
            "",
            "   ",
            "/srv/git/demo.git",
            "file:///srv/git/demo.git",
            "https://example.com/",
            "https://example.com/onlyone",
            "demo-alias:onlyone",
        ] {
            assert_eq!(parse_remote(url), None, "{url}");
        }
    }
}
