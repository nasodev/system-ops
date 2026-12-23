// 원격 주소의 사용자 정보(토큰, 아이디·비밀번호)를 `***`로 가립니다.
// http(s) 주소만 대상입니다. ssh, scp 형식, 로컬 경로는 그대로 둡니다.

// "://" 뒤의 부분을 돌려줍니다. http(s)가 아니면 None입니다.
// split_once: 첫 "://"를 기준으로 둘로 나눕니다(Option을 돌려줍니다).
fn after_http_scheme(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        Some(rest)
    } else {
        None
    }
}

// 사용자 정보가 끝나는 `@`의 위치를 찾습니다. 없으면 None입니다.
// 호스트 앞부분(`/`, `?`, `#` 전)에서 마지막 `@`를 찾아, 비밀번호 안의 `@`도 가려지게 합니다.
// rfind: 문자열 뒤에서부터 찾는 함수입니다.
fn userinfo_end(rest: &str) -> Option<usize> {
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    rest[..authority_end].rfind('@')
}

// 주소에 사용자 정보가 있으면 true입니다.
// 서버에서 도는 걸음의 `fqd_cred`(`src/reach/deploy.sh`)가 같은 규칙을 셸로 적은 짝입니다. 한쪽을 고치면 다른 쪽도 고칩니다.
pub fn url_has_credentials(url: &str) -> bool {
    // 사용자 정보가 빈 문자열(`https://@host`)이면 가릴 것이 없습니다.
    matches!(after_http_scheme(url).and_then(userinfo_end), Some(at) if at > 0)
}

// 사용자 정보를 `***`로 바꾼 주소를 돌려줍니다. 나머지는 그대로입니다.
pub fn redact_url(url: &str) -> String {
    let Some(rest) = after_http_scheme(url) else {
        return url.to_string();
    };
    match userinfo_end(rest) {
        Some(at) if at > 0 => {
            // rest는 url 끝부분이므로, 길이 차이로 "://"까지의 길이를 구합니다.
            let scheme_len = url.len() - rest.len();
            // rest[at..]은 `@`부터 시작합니다(`@`는 그대로 둡니다).
            format!("{}***{}", &url[..scheme_len], &rest[at..])
        }
        _ => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_token_only_userinfo() {
        let u = "https://ghp_abc123@github.com/o/r.git";
        assert!(url_has_credentials(u));
        assert_eq!(redact_url(u), "https://***@github.com/o/r.git");
    }

    #[test]
    fn redacts_user_and_password() {
        assert_eq!(
            redact_url("https://user:github_pat_X1@github.com/o/r.git"),
            "https://***@github.com/o/r.git"
        );
    }

    #[test]
    fn leaves_ssh_local_and_plain_https_untouched() {
        for u in [
            "git@github.com:o/r.git",
            "git@github-alias:o/r.git",
            "ssh://git@host:2222/o/r.git",
            "https://github.com/o/r.git",
            "host-alias:repos/r.git",
            "/srv/git/r.git",
        ] {
            assert_eq!(redact_url(u), u);
            assert!(!url_has_credentials(u), "{u}");
        }
    }

    #[test]
    fn redacts_every_part_before_the_host_when_password_has_at_sign() {
        let u = "https://user:p@ss@github.com/o/r.git";
        assert_eq!(redact_url(u), "https://***@github.com/o/r.git");
    }
}
