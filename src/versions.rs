// 버전 문자열을 읽고 비교하는 도구입니다. 정규식 없이 글자를 직접 훑습니다. (인터넷 접속 없음)

use std::cmp::Ordering;

// 뒤처진 정도입니다. Same은 뒤처지지 않았다는 뜻입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lag {
    Same,
    Patch,
    Minor,
    Major,
}

// 버전을 숫자 목록으로 읽습니다. 예: "6000.0.32f1" → [6000, 0, 32]
pub fn version_parts(raw: &str) -> Option<Vec<u64>> {
    let s = strip_v(raw);
    let end = numeric_end(s.as_bytes());
    if end == 0 {
        return None;
    }
    // collect는 하나라도 실패(None)하면 전체를 None으로 바꿉니다. 큰 숫자 overflow도 여기서 None이 됩니다.
    s[..end].split('.').map(|p| p.parse::<u64>().ok()).collect()
}

// 두 버전을 비교합니다. 빠진 자리는 0으로 봅니다.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let a = version_parts(a)?;
    let b = version_parts(b)?;
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if x != y {
            return Some(x.cmp(&y));
        }
    }
    Some(Ordering::Equal)
}

// 현재 버전이 최신 버전보다 얼마나 뒤처졌는지 봅니다. 읽을 수 없으면 None입니다.
pub fn lag(current: &str, latest: &str) -> Option<Lag> {
    let cur = version_parts(current)?;
    let lat = version_parts(latest)?;
    for i in 0..cur.len().max(lat.len()) {
        let x = cur.get(i).copied().unwrap_or(0);
        let y = lat.get(i).copied().unwrap_or(0);
        if x < y {
            // 처음 다른 자리가 뒤처짐을 정합니다. 0번째는 메이저, 1번째는 마이너, 그 밖은 패치입니다.
            return Some(match i {
                0 => Lag::Major,
                1 => Lag::Minor,
                _ => Lag::Patch,
            });
        }
        if x > y {
            // 현재가 앞서 있으니 뒤처지지 않았습니다.
            break;
        }
    }
    Some(Lag::Same)
}

// `1.2.3-beta.1`, `16.0.0-canary.3`처럼 숫자 뒤에 `-글자`가 붙은 사전 출시 버전인지 봅니다.
pub fn is_prerelease(raw: &str) -> bool {
    let s = strip_v(raw);
    let bytes = s.as_bytes();
    let end = numeric_end(bytes);
    // `Option<&u8>`끼리 비교하려고 `Some(&b'-')`처럼 씁니다.
    end > 0
        && bytes.get(end) == Some(&b'-')
        && bytes.get(end + 1).is_some_and(|b| b.is_ascii_alphabetic())
}

// 앞의 공백과 `v`/`V` 한 글자를 뗍니다.
fn strip_v(raw: &str) -> &str {
    let s = raw.trim();
    s.strip_prefix(['v', 'V']).unwrap_or(s)
}

// 맨 앞의 `숫자(.숫자)*`가 끝나는 위치(바이트)를 돌려줍니다. 0이면 숫자가 없습니다.
// `.` 뒤에 숫자가 없으면 그 `.`은 포함하지 않습니다.
fn numeric_end(bytes: &[u8]) -> usize {
    let mut end = 0;
    loop {
        // take_while은 조건이 참인 동안만 세는 반복자 도구입니다.
        let digits = bytes[end..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits == 0 {
            return end;
        }
        end += digits;
        let dot_then_digit =
            bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(|b| b.is_ascii_digit());
        if !dot_then_digit {
            return end;
        }
        end += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_compares_real_world_versions() {
        assert_eq!(version_parts("v22.15.0"), Some(vec![22, 15, 0]));
        assert_eq!(version_parts("6000.0.32f1"), Some(vec![6000, 0, 32]));
        assert_eq!(version_parts("20"), Some(vec![20]));
        for bad in ["", "latest", "url", "other", "*"] {
            assert_eq!(version_parts(bad), None, "{bad}");
        }
        assert_eq!(compare_versions("20", "20.0.0"), Some(Ordering::Equal));
        assert_eq!(compare_versions("1.10.0", "1.9.9"), Some(Ordering::Greater));
        assert_eq!(lag("15.5.4", "16.1.0"), Some(Lag::Major));
        assert_eq!(lag("16.0.1", "16.1.0"), Some(Lag::Minor));
        assert_eq!(lag("22.15.0", "22.21.1"), Some(Lag::Minor));
        assert_eq!(lag("3.13.3", "3.13.9"), Some(Lag::Patch));
        assert_eq!(lag("2.0.0", "1.9.0"), Some(Lag::Same));
        assert_eq!(lag("latest", "1.0.0"), None);
        assert!(
            is_prerelease("16.0.0-canary.3")
                && !is_prerelease("1.2.3")
                && !is_prerelease("6000.0.32f1")
        );
    }

    #[test]
    fn edge_cases_do_not_panic_or_guess() {
        // 뒤에 점만 남은 경우는 점을 무시합니다.
        assert_eq!(version_parts("1.2."), Some(vec![1, 2]));
        // u64를 넘는 숫자는 None입니다.
        assert_eq!(version_parts("99999999999999999999999"), None);
        // `-` 뒤가 글자가 아니면 사전 출시가 아닙니다.
        assert!(!is_prerelease("1.2.3-1"));
        assert!(is_prerelease("v1.0.0-rc"));
    }
}
