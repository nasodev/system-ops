// 알림의 종류와 낱말을 사람이 읽는 고정된 글로 풉니다. 같은 낱말도 종류가 다르면 뜻이 달라 둘의 짝으로 고릅니다.
// 새 버전(newer)과 올리지 못함(unfit)은 누가 까는지(hands, why)에 따라서도 글이 다릅니다.
// 글은 모두 여기 박힌 것이고, 장비나 조회에서 온 글은 들지 않습니다.

use crate::agent::model::Kind;

// 누가 까는지에 따라 달라지는 글입니다(봇 판단 설계 4.5절의 표). 여기에 없는 짝과 hands가 빈 옛 줄은 아래의 글입니다.
// newer의 major는 앞머리만 다릅니다.
fn by_hands(kind: Kind, word: &str, hands: &str, why: &str) -> Option<&'static str> {
    Some(match (kind, word, hands, why) {
        // 기다리지 않는 프로그램입니다. 아래의 "3일이 지난 버전"이 맞지 않아 먼저 봅니다.
        (Kind::Newer, "behind", "install", "no-wait") => {
            "깔린 버전이 뒤처졌고, 기다리지 않는 프로그램이라 새 버전이 나오면 봇이 바로 올립니다"
        }
        (Kind::Newer, "major", "install", "no-wait") => {
            "깔린 버전이 메이저 버전까지 뒤처졌고, 기다리지 않는 프로그램이라 새 버전이 나오면 봇이 바로 올립니다"
        }
        (Kind::Newer, "behind", "install", _) => {
            "깔린 버전이 뒤처졌고, 봇이 급하다고 보면 바로, 아니면 나온 지 3일이 지난 버전을 올립니다"
        }
        (Kind::Newer, "major", "install", _) => {
            "깔린 버전이 메이저 버전까지 뒤처졌고, 봇이 급하다고 보면 바로, 아니면 나온 지 3일이 지난 버전을 올립니다"
        }
        (Kind::Newer, "behind", "notify", "held") => {
            "깔린 버전이 뒤처졌고, 안내만으로 잠가 두어 봇이 올리지 않습니다"
        }
        (Kind::Newer, "major", "notify", "held") => {
            "깔린 버전이 메이저 버전까지 뒤처졌고, 안내만으로 잠가 두어 봇이 올리지 않습니다"
        }
        (Kind::Newer, "behind", "notify", "runtime") => {
            "깔린 버전이 뒤처졌고, 런타임은 기본이 안내만이라 봇이 올리지 않습니다"
        }
        (Kind::Newer, "major", "notify", "runtime") => {
            "깔린 버전이 메이저 버전까지 뒤처졌고, 런타임은 기본이 안내만이라 봇이 올리지 않습니다"
        }
        (Kind::Newer, "behind", "notify", "company-server") => {
            "깔린 버전이 뒤처졌고, 회사 서버의 프로그램이라 봇이 올리지 않습니다"
        }
        (Kind::Newer, "major", "notify", "company-server") => {
            "깔린 버전이 메이저 버전까지 뒤처졌고, 회사 서버의 프로그램이라 봇이 올리지 않습니다"
        }
        (Kind::Newer, "behind", "notify", "no-alias") => {
            "깔린 버전이 뒤처졌고, 장비에 SSH 별칭이 없어 봇이 올리지 못합니다"
        }
        (Kind::Newer, "major", "notify", "no-alias") => {
            "깔린 버전이 메이저 버전까지 뒤처졌고, 장비에 SSH 별칭이 없어 봇이 올리지 못합니다"
        }
        (Kind::Unfit, "daemon", "install", _) => {
            "데몬을 지닌 프로그램이라 봇이 올리기만 하고 다시 켜지 않으며, 사용자가 치는 system-ops update로는 올리지 못합니다"
        }
        (
            Kind::Unfit,
            "method" | "other-source" | "outside-home" | "unknown" | "other",
            "install",
            _,
        ) => "사용자가 치는 system-ops update로는 올리지 못하는 프로그램이고, 봇이 올립니다",
        _ => return None,
    })
}

// 코드가 만들지 않는 짝에는 글이 없습니다.
pub fn meaning(kind: Kind, word: &str, hands: &str, why: &str) -> Option<&'static str> {
    if let Some(text) = by_hands(kind, word, hands, why) {
        return Some(text);
    }
    let text = match kind {
        Kind::Newer => match word {
            "behind" => "깔린 버전이 뒤처졌고, 안내만이라 올리지 않습니다",
            "major" => "깔린 버전이 메이저 버전까지 뒤처졌고, 안내만이라 올리지 않습니다",
            _ => return None,
        },
        Kind::Ended => match word {
            "" => "깔린 버전은 지원이 끝나 새 버전으로 바꿔야 합니다",
            _ => return None,
        },
        Kind::Unfit => match word {
            "method" => "올려도 됨이지만, 이 설치 방법으로 깐 것은 올리지 못합니다",
            "daemon" => "올려도 됨이지만, 데몬을 지닌 프로그램이라 올리지 않습니다",
            "other-source" => "올려도 됨이지만, 읽는 곳이 깔린 것과 달라 올리지 않습니다",
            "outside-home" => "올려도 됨이지만, 꾸러미 폴더가 홈 밖이라 올리지 않습니다",
            "company-server" => "올려도 됨이지만, 회사 서버의 프로그램이라 올리지 않습니다",
            "company-alias" => {
                "올려도 됨이지만, 회사 서버와 SSH 별칭이 같은 장비라 올리지 않습니다"
            }
            "no-alias" => "올려도 됨이지만, 장비에 SSH 별칭이 없어 올리지 못합니다",
            "unknown" => "올려도 됨이지만 올리지 못하고, 적힌 까닭을 알아보지 못했습니다",
            "other" => "올려도 됨이지만 올리지 못하고, 까닭이 적혀 있지 않습니다",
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
            // 봇의 기록에도, system-ops의 올리기 기록에도 붙는 낱말이라 누가 적었는지는 말하지 않습니다.
            "not-installed" => "깔았다고 적혀 있지만, 점검이 읽은 버전은 그보다 낮습니다",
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
            "late" => {
                "시간이 모자라 올릴 것을 고르지 못했거나 일부 항목의 사실을 읽지 못했을 수 있습니다"
            }
            "plan-error" => "올릴 것을 고르다가 오류로 끝났습니다",
            "wake-cut" => "지난 실행이 끝나지 못해 이번에는 지난 보고서로 목록을 만들었습니다",
            "no-list" => "저장된 목록이 없습니다",
            "state" => "상태 파일을 읽지 못했거나 쓰지 못했습니다",
            "stale" => "목록이 오래됐거나 목록의 때가 앞날이라 올릴 것과 알림을 비웠습니다",
            "orders-waiting" => {
                "처리 봇에게 넘긴 지 하루가 지나도록 처리되지 않았거나 올리기가 도중에 끊겨 끝을 알 수 없는 것이 있어, 처리 봇이 도는지와 장비에 닿는지, 그 장비의 버전을 봐야 합니다"
            }
            "orders-dropped" => {
                "처리 봇에게 넘긴 지 7일이 지나도록 처리되지 않아 버린 것이 있습니다"
            }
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
            &[
                "",
                "failed",
                "unknown",
                "blocked",
                "device",
                "cut",
                "not-installed",
            ],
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
                "no-list",
                "state",
                "stale",
                "orders-waiting",
                "orders-dropped",
            ],
        ),
        (Kind::Vuln, &["malicious", "fix", "no-fix", ""]),
    ];

    // 알림의 (hands, why)가 가질 수 있는 갈래 모두입니다. 맨 앞은 두 칸이 없는 옛 줄입니다.
    const WHO: [(&str, &str); 7] = [
        ("", ""),
        ("install", ""),
        ("install", "no-wait"),
        ("notify", "held"),
        ("notify", "runtime"),
        ("notify", "company-server"),
        ("notify", "no-alias"),
    ];

    // 설계 4.5절의 표에서 온 글입니다(newer의 major는 앞머리만 다름). 긴 글과 명령 이름이 든 글이 있어 규칙을 따로 봅니다.
    // 맨 끝의 orders-waiting은 누가 까는지와 상관없지만, 봐야 할 것 둘(처리 봇, 장비)을 다 적어 61자라 여기에 둡니다.
    const BY_HANDS: [&str; 16] = [
        "깔린 버전이 뒤처졌고, 봇이 급하다고 보면 바로, 아니면 나온 지 3일이 지난 버전을 올립니다",
        "깔린 버전이 메이저 버전까지 뒤처졌고, 봇이 급하다고 보면 바로, 아니면 나온 지 3일이 지난 버전을 올립니다",
        "깔린 버전이 뒤처졌고, 기다리지 않는 프로그램이라 새 버전이 나오면 봇이 바로 올립니다",
        "깔린 버전이 메이저 버전까지 뒤처졌고, 기다리지 않는 프로그램이라 새 버전이 나오면 봇이 바로 올립니다",
        "깔린 버전이 뒤처졌고, 안내만으로 잠가 두어 봇이 올리지 않습니다",
        "깔린 버전이 메이저 버전까지 뒤처졌고, 안내만으로 잠가 두어 봇이 올리지 않습니다",
        "깔린 버전이 뒤처졌고, 런타임은 기본이 안내만이라 봇이 올리지 않습니다",
        "깔린 버전이 메이저 버전까지 뒤처졌고, 런타임은 기본이 안내만이라 봇이 올리지 않습니다",
        "깔린 버전이 뒤처졌고, 회사 서버의 프로그램이라 봇이 올리지 않습니다",
        "깔린 버전이 메이저 버전까지 뒤처졌고, 회사 서버의 프로그램이라 봇이 올리지 않습니다",
        "깔린 버전이 뒤처졌고, 장비에 SSH 별칭이 없어 봇이 올리지 못합니다",
        "깔린 버전이 메이저 버전까지 뒤처졌고, 장비에 SSH 별칭이 없어 봇이 올리지 못합니다",
        "데몬을 지닌 프로그램이라 봇이 올리기만 하고 다시 켜지 않으며, 사용자가 치는 system-ops update로는 올리지 못합니다",
        "사용자가 치는 system-ops update로는 올리지 못하는 프로그램이고, 봇이 올립니다",
        "깔았다고 적혀 있지만, 점검이 읽은 버전은 그보다 낮습니다",
        "처리 봇에게 넘긴 지 하루가 지나도록 처리되지 않았거나 올리기가 도중에 끊겨 끝을 알 수 없는 것이 있어, 처리 봇이 도는지와 장비에 닿는지, 그 장비의 버전을 봐야 합니다",
    ];

    // 두 칸이 없는 줄의 글입니다.
    fn plain(kind: Kind, word: &str) -> Option<&'static str> {
        meaning(kind, word, "", "")
    }

    #[test]
    fn the_texts_follow_who_installs() {
        for (kind, word, hands, why, text) in [
            (
                Kind::Newer,
                "behind",
                "install",
                "",
                "깔린 버전이 뒤처졌고, 봇이 급하다고 보면 바로, 아니면 나온 지 3일이 지난 버전을 올립니다",
            ),
            (
                Kind::Newer,
                "behind",
                "install",
                "no-wait",
                "깔린 버전이 뒤처졌고, 기다리지 않는 프로그램이라 새 버전이 나오면 봇이 바로 올립니다",
            ),
            (
                Kind::Newer,
                "behind",
                "notify",
                "held",
                "깔린 버전이 뒤처졌고, 안내만으로 잠가 두어 봇이 올리지 않습니다",
            ),
            (
                Kind::Newer,
                "behind",
                "notify",
                "runtime",
                "깔린 버전이 뒤처졌고, 런타임은 기본이 안내만이라 봇이 올리지 않습니다",
            ),
            (
                Kind::Newer,
                "behind",
                "notify",
                "company-server",
                "깔린 버전이 뒤처졌고, 회사 서버의 프로그램이라 봇이 올리지 않습니다",
            ),
            (
                Kind::Newer,
                "behind",
                "notify",
                "no-alias",
                "깔린 버전이 뒤처졌고, 장비에 SSH 별칭이 없어 봇이 올리지 못합니다",
            ),
            (
                Kind::Unfit,
                "daemon",
                "install",
                "",
                "데몬을 지닌 프로그램이라 봇이 올리기만 하고 다시 켜지 않으며, 사용자가 치는 system-ops update로는 올리지 못합니다",
            ),
            (
                Kind::Unfit,
                "method",
                "install",
                "",
                "사용자가 치는 system-ops update로는 올리지 못하는 프로그램이고, 봇이 올립니다",
            ),
            (
                Kind::Failed,
                "not-installed",
                "install",
                "",
                "깔았다고 적혀 있지만, 점검이 읽은 버전은 그보다 낮습니다",
            ),
        ] {
            assert_eq!(meaning(kind, word, hands, why), Some(text));
        }
        // major는 앞머리만 다르다
        for (hands, why) in &WHO[1..] {
            let behind = meaning(Kind::Newer, "behind", hands, why).unwrap();
            assert_eq!(
                meaning(Kind::Newer, "major", hands, why).unwrap(),
                behind.replacen(
                    "깔린 버전이 뒤처졌고",
                    "깔린 버전이 메이저 버전까지 뒤처졌고",
                    1
                )
            );
        }
        // system-ops의 명령이 올리지 못하는 다섯 낱말은 같은 글이다
        for word in ["method", "other-source", "outside-home", "unknown", "other"] {
            assert_eq!(
                meaning(Kind::Unfit, word, "install", ""),
                meaning(Kind::Unfit, "method", "install", ""),
                "{word}"
            );
        }
        // 장비 때문인 셋과 나머지 종류는 hands를 보지 않는다
        for (kind, words) in PAIRS {
            for word in words {
                let looks = match kind {
                    Kind::Newer => true,
                    Kind::Unfit => !["company-server", "company-alias", "no-alias"].contains(word),
                    _ => false,
                };
                if !looks {
                    for (hands, why) in WHO {
                        assert_eq!(
                            meaning(kind, word, hands, why),
                            plain(kind, word),
                            "{kind:?} {word:?} {hands} {why}"
                        );
                    }
                }
            }
        }
        // hands가 비었거나 표에 없는 짝이면 지금의 글이다
        for (kind, word, hands, why) in [
            (Kind::Newer, "behind", "", "held"),
            (Kind::Newer, "behind", "notify", ""),
            (Kind::Newer, "major", "notify", "demo-why"),
            (Kind::Newer, "behind", "demo-hands", ""),
            (Kind::Unfit, "daemon", "notify", "held"),
            (Kind::Unfit, "method", "notify", "no-alias"),
        ] {
            assert_eq!(
                meaning(kind, word, hands, why),
                plain(kind, word),
                "{kind:?} {word:?} {hands} {why}"
            );
        }
        assert_eq!(
            plain(Kind::Newer, "behind"),
            Some("깔린 버전이 뒤처졌고, 안내만이라 올리지 않습니다")
        );
        assert_eq!(
            plain(Kind::Unfit, "daemon"),
            Some("올려도 됨이지만, 데몬을 지닌 프로그램이라 올리지 않습니다")
        );
        // hands가 있어도 코드가 만들지 않는 낱말에는 글이 없다
        assert_eq!(meaning(Kind::Newer, "", "install", ""), None);
        assert_eq!(meaning(Kind::Unfit, "unread", "install", ""), None);
        // 고르지 못한 때와 일부 사실을 읽지 못한 때에 모두 맞는 글이다
        assert_eq!(
            plain(Kind::Note, "late"),
            Some(
                "시간이 모자라 올릴 것을 고르지 못했거나 일부 항목의 사실을 읽지 못했을 수 있습니다"
            )
        );
    }

    // 봇은 늘 자기 명령으로 깐다. system-ops update로 못 올리는 것이 봇이 까는 까닭인 것처럼 말하지 않는다.
    #[test]
    fn the_unfit_texts_do_not_say_there_are_two_ways() {
        for word in [
            "daemon",
            "method",
            "other-source",
            "outside-home",
            "unknown",
            "other",
        ] {
            let text = meaning(Kind::Unfit, word, "install", "").unwrap();
            assert!(!text.contains("자기 명령"), "{text}");
            assert!(
                text.contains("사용자가 치는 system-ops update로는 올리지 못"),
                "{text}"
            );
            assert_eq!(
                text.contains("다시 켜지 않으며"),
                word == "daemon",
                "{text}"
            );
        }
    }

    #[test]
    fn every_pair_the_code_makes_has_a_text() {
        let mut count = 0;
        for (kind, words) in PAIRS {
            for word in words {
                for (hands, why) in WHO {
                    assert!(
                        meaning(kind, word, hands, why).is_some(),
                        "{kind:?} {word:?} {hands} {why}"
                    );
                }
                count += 1;
            }
        }
        assert_eq!(count, 62);
        for (_, word, _) in LOOKUPS {
            assert!(plain(Kind::Lookup, word).is_some(), "{word}");
        }
        for word in [
            N::Config,
            N::Marker,
            N::Check,
            N::Busy,
            N::Late,
            N::PlanError,
            N::WakeCut,
            N::NoList,
            N::State,
            N::Stale,
            N::OrdersWaiting,
            N::OrdersDropped,
        ] {
            assert!(plain(Kind::Note, word.as_str()).is_some(), "{word:?}");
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
            assert_eq!(plain(kind, word), None, "{kind:?} {word:?}");
        }
    }

    #[test]
    fn every_text_keeps_the_rules() {
        // 목록에 글을 더해 규칙을 비켜 가지 않게 길이를 견줍니다.
        assert_eq!(BY_HANDS.len(), 16);
        for text in BY_HANDS {
            assert!(!text.contains(['.', '`']), "{text}");
        }
        for (kind, words) in PAIRS {
            for word in words {
                for (hands, why) in WHO {
                    let text = meaning(kind, word, hands, why).unwrap();
                    if BY_HANDS.contains(&text) {
                        continue;
                    }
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
    }

    // 두 봇 설계 덧글 5절의 글 그대로입니다.
    #[test]
    fn the_order_notes_have_the_design_texts() {
        assert_eq!(
            ["orders-waiting", "orders-dropped"].map(|word| plain(Kind::Note, word).unwrap()),
            [
                "처리 봇에게 넘긴 지 하루가 지나도록 처리되지 않았거나 올리기가 도중에 끊겨 끝을 알 수 없는 것이 있어, 처리 봇이 도는지와 장비에 닿는지, 그 장비의 버전을 봐야 합니다",
                "처리 봇에게 넘긴 지 7일이 지나도록 처리되지 않아 버린 것이 있습니다",
            ]
        );
    }

    #[test]
    fn the_vuln_texts_tell_removal_from_a_fix() {
        assert_eq!(
            ["malicious", "fix", "no-fix", ""].map(|word| plain(Kind::Vuln, word).unwrap()),
            [
                "깔린 버전이 악성으로 알려져, 지우고 그 장비에서 쓰던 비밀값을 바꿔야 합니다",
                "깔린 버전에 알려진 취약점이 있고, 고친 버전이 나온 것이 있습니다",
                "깔린 버전에 알려진 취약점이 있고, 고친 버전은 아직 없습니다",
                "깔린 버전에 알려진 취약점이 있습니다",
            ]
        );
    }
}
