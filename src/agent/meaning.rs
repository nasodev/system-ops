// 알림의 종류와 낱말을 사람이 읽는 고정된 글로 풉니다. 같은 낱말도 종류가 다르면 뜻이 달라 둘의 짝으로 고릅니다.
// 글은 모두 여기 박힌 것이고, 장비나 조회에서 온 글은 들지 않습니다.

use crate::agent::model::Kind;

// 코드가 만들지 않는 짝에는 글이 없습니다.
pub fn meaning(kind: Kind, word: &str) -> Option<&'static str> {
    let text = match kind {
        Kind::Newer => match word {
            "behind" => "깔린 버전이 뒤처졌고, 의견이 알리기만이라 올리지 않습니다",
            "major" => "깔린 버전이 메이저 버전까지 뒤처졌고, 의견이 알리기만이라 올리지 않습니다",
            _ => return None,
        },
        Kind::Ended => match word {
            "" => "깔린 버전은 지원이 끝나 새 버전으로 바꿔야 합니다",
            _ => return None,
        },
        Kind::Unfit => match word {
            "method" => "의견은 올려도 됨이지만, 이 설치 방법으로 깐 것은 올리지 못합니다",
            "daemon" => "의견은 올려도 됨이지만, 데몬을 지닌 프로그램이라 올리지 않습니다",
            "other-source" => "의견은 올려도 됨이지만, 읽는 곳이 깔린 것과 달라 올리지 않습니다",
            "outside-home" => "의견은 올려도 됨이지만, 꾸러미 폴더가 홈 밖이라 올리지 않습니다",
            "company-server" => "의견은 올려도 됨이지만, 회사 서버의 프로그램이라 올리지 않습니다",
            "company-alias" => {
                "의견은 올려도 됨이지만, 회사 서버와 SSH 별칭이 같은 장비라 올리지 않습니다"
            }
            "no-alias" => "의견은 올려도 됨이지만, 장비에 SSH 별칭이 없어 올리지 못합니다",
            "unknown" => "의견은 올려도 됨이지만 올리지 못하고, 적힌 까닭을 알아보지 못했습니다",
            "other" => "의견은 올려도 됨이지만 올리지 못하고, 까닭이 적혀 있지 않습니다",
            _ => return None,
        },
        Kind::Unread => match word {
            "absent" => "등록한 프로그램을 그 장비에서 찾지 못했습니다",
            "unread" => "등록한 프로그램의 버전을 읽지 못했습니다",
            "no-row" => "장비는 읽었지만 점검 결과에 이 프로그램의 줄이 없습니다",
            _ => return None,
        },
        Kind::Failed => match word {
            "" => "지난 올리기가 실패했거나 끝난 기록이 없습니다",
            "failed" => "지난 올리기가 실패했습니다",
            "unknown" => "지난 올리기의 결과를 알지 못합니다",
            "blocked" => "지난번에 올리려 했으나 하지 못했습니다",
            "device" => {
                "지난번에 장비에 닿지 못했거나 읽지 못했거나 다른 올리기가 돌고 있어 올리지 못했습니다"
            }
            "cut" => "지난 올리기가 도중에 끊겨 결과를 받지 못했습니다",
            _ => return None,
        },
        Kind::Plan => match word {
            "dates" => "새 버전이 나온 날을 읽지 못해 올릴 버전을 고르지 못했습니다",
            "not-found" => "올리려던 프로그램을 장비에서 찾지 못했습니다",
            "no-version" => "깔린 버전을 읽지 못해 올릴 버전을 고르지 못했습니다",
            "incomparable" => "깔린 버전을 새 버전과 견줄 수 없어 올릴 버전을 고르지 못했습니다",
            "bad-value" => "올리는 데 쓸 값이 어긋나 올릴 버전을 고르지 못했습니다",
            "no-record" => "지난 올리기의 기록을 읽지 못해 올릴 버전을 고르지 않았습니다",
            "unreachable" => "올릴 것을 고를 때 장비에 닿지 못했습니다",
            "unread" => "올릴 것을 고를 때 장비를 읽지 못했습니다",
            _ => return None,
        },
        Kind::Device => match word {
            "unreachable" => "장비에 닿지 못해 지난 결과를 그대로 둡니다",
            "unread" => "장비에 들어갔지만 읽지 못해 지난 결과를 그대로 둡니다",
            "no-alias" => "등록한 항목이 있지만 SSH 별칭이 없어 읽지 않는 장비입니다",
            "items-unchecked" => "다른 장비에 등록해 점검하지 않는 도구나 플러그인이 있습니다",
            _ => return None,
        },
        Kind::Item => match word {
            "missing" => "등록한 항목을 이 장비에서 찾지 못했습니다",
            "behind" => "원본에 새 버전이 있습니다",
            "unpushed" => "원격에 올리지 않은 커밋이 있습니다",
            "dirty" => "커밋하지 않은 변경이 있습니다",
            "unknown" => "이 항목에 이름을 알아보지 못한 결과가 있어 화면에서 봐야 합니다",
            _ => return None,
        },
        Kind::Lookup => match word {
            "npm" => "NPM 조회가 실패해 새 버전이나 나온 날을 모를 수 있습니다",
            "github" => "GitHub 조회가 실패해 새 버전이나 나온 날을 모를 수 있습니다",
            "github-token" => "GitHub 토큰을 쓰지 못해 토큰의 기한과 파일을 확인해야 합니다",
            "endoflife" => {
                "지원 기간 정보 조회가 실패해 지원이 끝났는지와 새 버전을 모를 수 있습니다"
            }
            "osv" => "취약점 조회가 실패해 놓친 취약점이 있을 수 있습니다",
            "kev" => "실제로 악용된 취약점 목록을 읽지 못해 등급이 낮게 보일 수 있습니다",
            "epss" => "취약점의 악용 가능성 점수를 읽지 못해 등급이 낮게 보일 수 있습니다",
            _ => return None,
        },
        Kind::Note => match word {
            "config" => "설정을 읽지 못했거나 설정 검사에 걸려 점검하지 않았습니다",
            "marker" => "이 장비 표시가 없거나 맞지 않거나 읽히지 않아 점검하지 않았습니다",
            "check" => "점검이 실패해 지난 보고서로 목록을 만들었습니다",
            "busy" => "다른 점검이 돌고 있어 지난 보고서로 목록을 만들었습니다",
            "late" => "점검이 오래 걸려 이번에는 올릴 것을 고르지 않았습니다",
            "plan-error" => "올릴 것을 고르다가 오류로 끝났습니다",
            "wake-cut" => "지난 실행이 끝나지 못해 이번에는 지난 보고서로 목록을 만들었습니다",
            "guard" => "봇의 실행 전 검사가 도는 것을 확인하지 못해 올릴 것을 싣지 않았습니다",
            "no-list" => "저장된 목록이 없습니다",
            "state" => "상태 파일을 읽지 못했거나 쓰지 못했습니다",
            "stale" => "목록이 오래됐거나 목록의 때가 앞날이라 올릴 것과 알림을 비웠습니다",
            _ => return None,
        },
        Kind::Vuln => match word {
            "malicious" => {
                "깔린 버전이 악성으로 알려져, 지우고 그 장비에서 쓰던 비밀값을 바꿔야 합니다"
            }
            "fix" => "깔린 버전에 알려진 취약점이 있고, 고친 버전이 나온 것이 있습니다",
            "no-fix" => "깔린 버전에 알려진 취약점이 있고, 고친 버전은 아직 없습니다",
            "" => "깔린 버전에 알려진 취약점이 있습니다",
            _ => return None,
        },
    };
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::model::{Kind, NoteWord as N};
    use crate::agent::notice::LOOKUPS;
    // 지금 코드가 만들 수 있는 (종류, 낱말) 모두입니다. 낱말을 더하는 사람은 여기에도 더합니다.
    const PAIRS: [(Kind, &[&str]); 11] = [
        (Kind::Newer, &["behind", "major"]),
        (Kind::Ended, &[""]),
        (
            Kind::Unfit,
            &[
                "method",
                "daemon",
                "other-source",
                "outside-home",
                "company-server",
                "company-alias",
                "no-alias",
                "unknown",
                "other",
            ],
        ),
        (Kind::Unread, &["absent", "unread", "no-row"]),
        (
            Kind::Failed,
            &["", "failed", "unknown", "blocked", "device", "cut"],
        ),
        (
            Kind::Plan,
            &[
                "dates",
                "not-found",
                "no-version",
                "incomparable",
                "bad-value",
                "no-record",
                "unreachable",
                "unread",
            ],
        ),
        (
            Kind::Device,
            &["unreachable", "unread", "no-alias", "items-unchecked"],
        ),
        (
            Kind::Item,
            &["missing", "behind", "unpushed", "dirty", "unknown"],
        ),
        (
            Kind::Lookup,
            &[
                "npm",
                "github",
                "github-token",
                "endoflife",
                "osv",
                "kev",
                "epss",
            ],
        ),
        (
            Kind::Note,
            &[
                "config",
                "marker",
                "check",
                "busy",
                "late",
                "plan-error",
                "wake-cut",
                "guard",
                "no-list",
                "state",
                "stale",
            ],
        ),
        (Kind::Vuln, &["malicious", "fix", "no-fix", ""]),
    ];

    #[test]
    fn every_pair_the_code_makes_has_a_text() {
        let mut count = 0;
        for (kind, words) in PAIRS {
            for word in words {
                assert!(meaning(kind, word).is_some(), "{kind:?} {word:?}");
                count += 1;
            }
        }
        assert_eq!(count, 60);
        for (_, word, _) in LOOKUPS {
            assert!(meaning(Kind::Lookup, word).is_some(), "{word}");
        }
        for word in [
            N::Config,
            N::Marker,
            N::Check,
            N::Busy,
            N::Late,
            N::PlanError,
            N::WakeCut,
            N::Guard,
            N::NoList,
            N::State,
            N::Stale,
        ] {
            assert!(meaning(Kind::Note, word.as_str()).is_some(), "{word:?}");
        }
    }

    #[test]
    fn a_pair_the_code_does_not_make_has_no_text() {
        for (kind, word) in [
            (Kind::Newer, ""),
            (Kind::Ended, "behind"),
            (Kind::Unfit, "unread"),
            (Kind::Device, "behind"),
            (Kind::Lookup, "pypi"),
            (Kind::Note, ""),
            (Kind::Vuln, "high"),
        ] {
            assert_eq!(meaning(kind, word), None, "{kind:?} {word:?}");
        }
    }

    #[test]
    fn every_text_keeps_the_rules() {
        for (kind, words) in PAIRS {
            for word in words {
                let text = meaning(kind, word).unwrap();
                assert!(text.chars().count() <= 60, "{text}");
                // 한 줄, 한 문장이고 "-ㅂ니다"로 끝난다
                assert!(
                    text.ends_with("니다") && !text.contains(['\n', '\r', '.', '`']),
                    "{text}"
                );
                // 소문자로 시작하는 영문 낱말이 없다(GitHub, NPM, SSH는 된다)
                assert!(
                    text.split(|c: char| !c.is_ascii_alphabetic())
                        .all(|part| !part.starts_with(|c: char| c.is_ascii_lowercase())),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn the_vuln_texts_tell_removal_from_a_fix() {
        assert_eq!(
            ["malicious", "fix", "no-fix", ""].map(|word| meaning(Kind::Vuln, word).unwrap()),
            [
                "깔린 버전이 악성으로 알려져, 지우고 그 장비에서 쓰던 비밀값을 바꿔야 합니다",
                "깔린 버전에 알려진 취약점이 있고, 고친 버전이 나온 것이 있습니다",
                "깔린 버전에 알려진 취약점이 있고, 고친 버전은 아직 없습니다",
                "깔린 버전에 알려진 취약점이 있습니다",
            ]
        );
    }
}
