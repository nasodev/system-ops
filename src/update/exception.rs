//! 3일 대기의 보안 예외를 정하는 순수한 함수입니다(설계 4.2절): 다음에 물을 버전(`wanted`)과 고르기(`decide`).
//! 망, 파일, 시계, 설정을 모르고 받은 값만 봅니다. 평소 버전은 부르는 쪽이 골라 넘기고, 버전은 견줄 수만 있으면 됩니다.
//! 닫히는 쪽이 기본입니다: 필요한 사실이 없거나 읽지 못한 것이면 예외를 열지 않습니다. 닫힌 예외는 평소 쪽의 답을 바꾸지 않습니다.

use std::collections::BTreeSet;

use chrono::{DateTime, Duration, Utc};

/// 예외 버전의 최소 나이. 0시간이라 기다리지 않지만, 나온 때가 앞날로 적힌 버전은 걸린다.
pub const MIN_AGE: Duration = Duration::hours(0);

/// 버전 하나에 대해 조회가 알려 준 것.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fact<V> {
    /// 읽지 못함.
    Unread,
    /// OSV의 답은 읽었지만 등급을 세지 않았다(KEV를 받지 못했거나 묻지 않음). 악성 여부만 안다.
    Ungraded { malicious: bool },
    /// `fixes`: 여는 등급의 권고마다 그 권고의 고친 버전(없거나 버전으로 읽히지 않으면 `None`).
    /// `unknown`: 심각도를 읽지 못한 권고가 있다.
    Graded {
        malicious: bool,
        fixes: Vec<Option<V>>,
        unknown: bool,
    },
}

/// 무엇을 물어도 되는가: 묻지 않음, 평소 버전의 악성 여부만, 예외까지.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asking {
    Nothing,
    MaliciousOnly,
    Exception,
}

pub struct Input<'a, V> {
    pub installed: &'a V,
    /// 판 목록: 버전과 나온 때.
    pub list: &'a [(V, DateTime<Utc>)],
    /// 평소 버전: 나온 지 `wait`가 지난 것 가운데 고른 것. 없으면 평소대로 올릴 것이 없다.
    pub usual: Option<&'a V>,
    /// 지금까지 받은 사실.
    pub facts: &'a [(V, Fact<V>)],
    pub asking: Asking,
    pub now: DateTime<Utc>,
    /// 평소의 대기(72시간).
    pub wait: Duration,
    pub min_age: Duration,
}

/// 평소 쪽의 답과 예외 쪽의 답.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict<V> {
    pub usual: Usual,
    pub exception: Exception<V>,
}

/// 평소 버전을 올릴지. `unverified`는 악성 여부를 물었는데 읽지 못했다는 뜻이다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Usual {
    Go { unverified: bool },
    Malicious,
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exception<V> {
    Open(V),
    Closed(Why),
}

/// 예외가 닫힌 까닭: 따지지 않음, 여는 등급이 없음, 평소 버전으로 충분, 읽지 못함, 깔린 버전이 악성,
/// 고를 고친 버전이 없음, 고친 버전이 깨끗하지 않음.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    NotConsidered,
    NotNeeded,
    UsualIsEnough,
    Unread,
    InstalledMalicious,
    NoFix,
    FixNotClean,
}

/// 예외를 따질 자리인가: 예외까지 물어도 되고, 판 목록에 바탕보다 높은 버전이 있다.
pub fn considered<V: Ord + Clone>(input: &Input<V>) -> bool {
    input.asking == Asking::Exception && input.list.iter().any(|(version, _)| version > base(input))
}

/// 다음에 사실이 필요한 버전. 먼저 평소 버전과 깔린 버전, 그 둘을 받은 뒤에는 후보들이다. 이미 받은 것은 뺀다.
pub fn wanted<V: Ord + Clone>(input: &Input<V>) -> Vec<V> {
    if input.asking == Asking::Nothing {
        return vec![];
    }
    let missing = |version: &&V| fact(input, version).is_none();
    let installed = considered(input).then_some(input.installed);
    let first: Vec<V> = input
        .usual
        .into_iter()
        .chain(installed)
        .filter(missing)
        .cloned()
        .collect();
    if !first.is_empty() {
        return first;
    }
    candidates(input)
        .unwrap_or_default()
        .into_iter()
        .filter(|version| in_window(input, version))
        .filter(missing)
        .cloned()
        .collect()
}

/// 받은 사실로 평소 쪽과 예외 쪽을 함께 정한다.
pub fn decide<V: Ord + Clone>(input: &Input<V>) -> Verdict<V> {
    Verdict {
        usual: usual_side(input),
        exception: exception_side(input),
    }
}

/// 견주는 바탕: 평소 버전, 없으면 깔린 버전.
fn base<'a, V>(input: &Input<'a, V>) -> &'a V {
    input.usual.unwrap_or(input.installed)
}

fn fact<'a, V: Eq>(input: &Input<'a, V>, version: &V) -> Option<&'a Fact<V>> {
    input
        .facts
        .iter()
        .find(|(of, _)| of == version)
        .map(|(_, fact)| fact)
}

fn usual_side<V: Eq>(input: &Input<V>) -> Usual {
    let Some(usual) = input.usual else {
        return Usual::Nothing;
    };
    if input.asking == Asking::Nothing {
        return Usual::Go { unverified: false };
    }
    match fact(input, usual) {
        None | Some(Fact::Unread) => Usual::Go { unverified: true },
        Some(
            Fact::Ungraded { malicious: true }
            | Fact::Graded {
                malicious: true, ..
            },
        ) => Usual::Malicious,
        Some(Fact::Ungraded { .. } | Fact::Graded { .. }) => Usual::Go { unverified: false },
    }
}

fn exception_side<V: Ord + Clone>(input: &Input<V>) -> Exception<V> {
    let candidates = match candidates(input) {
        Ok(candidates) => candidates,
        Err(why) => return Exception::Closed(why),
    };
    let mut why = Why::NoFix;
    for version in candidates {
        if !in_window(input, version) {
            continue;
        }
        match fact(input, version) {
            // 읽지 못한 후보를 건너뛰어 다음 것을 열지 않는다
            None | Some(Fact::Unread | Fact::Ungraded { .. }) => {
                return Exception::Closed(Why::Unread);
            }
            Some(Fact::Graded {
                malicious: false,
                fixes,
                unknown: false,
            }) if fixes.is_empty() => {
                return Exception::Open(version.clone());
            }
            Some(Fact::Graded { .. }) => why = Why::FixNotClean,
        }
    }
    Exception::Closed(why)
}

/// 깔린 버전의 여는 등급 권고가 적은 고친 버전 가운데 바탕보다 높은 것. 낮은 것부터, 겹침 없이.
/// 후보를 볼 것도 없이 닫히면 그 까닭이다.
fn candidates<'a, V: Ord + Clone>(input: &Input<'a, V>) -> Result<BTreeSet<&'a V>, Why> {
    if usual_side(input) == Usual::Malicious || !considered(input) {
        return Err(Why::NotConsidered);
    }
    let fixes = match fact(input, input.installed) {
        Some(
            Fact::Ungraded { malicious: true }
            | Fact::Graded {
                malicious: true, ..
            },
        ) => {
            return Err(Why::InstalledMalicious);
        }
        None | Some(Fact::Unread | Fact::Ungraded { .. }) => return Err(Why::Unread),
        Some(Fact::Graded { fixes, .. }) => fixes,
    };
    if fixes.is_empty() {
        return Err(Why::NotNeeded);
    }
    if let Some(usual) = input.usual {
        match fact(input, usual) {
            None | Some(Fact::Unread | Fact::Ungraded { .. }) => return Err(Why::Unread),
            Some(Fact::Graded { fixes, .. }) if fixes.is_empty() => return Err(Why::UsualIsEnough),
            Some(Fact::Graded { .. }) => {}
        }
    }
    let higher: BTreeSet<&V> = fixes
        .iter()
        .flatten()
        .filter(|fix| *fix > base(input))
        .collect();
    if higher.is_empty() {
        Err(Why::NoFix)
    } else {
        Ok(higher)
    }
}

/// 판 목록에 있고, 최소 나이는 찼지만 평소의 대기는 아직 차지 않은 버전인가.
/// 같은 버전이 여러 번 실렸으면 나온 때가 모두 그래야 한다.
fn in_window<V: Eq>(input: &Input<V>, version: &V) -> bool {
    let mut times = input
        .list
        .iter()
        .filter(|(of, _)| of == version)
        .map(|(_, at)| *at)
        .peekable();
    times.peek().is_some()
        && times.all(|at| at + input.min_age <= input.now && at + input.wait > input.now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::pick::WAIT;
    use crate::update::version::Exact3;

    fn now() -> DateTime<Utc> {
        "2026-12-18T03:04:05Z".parse().unwrap()
    }

    fn v(text: &str) -> Exact3 {
        Exact3::parse(text).unwrap()
    }

    fn clean() -> Fact<Exact3> {
        Fact::Graded {
            malicious: false,
            fixes: vec![],
            unknown: false,
        }
    }

    fn open(fixes: &[Option<&str>]) -> Fact<Exact3> {
        Fact::Graded {
            malicious: false,
            fixes: fixes.iter().map(|f| f.map(v)).collect(),
            unknown: false,
        }
    }

    fn bad() -> Fact<Exact3> {
        Fact::Graded {
            malicious: true,
            fixes: vec![],
            unknown: true,
        }
    }

    /// 깔린 것은 늘 3.1.0. `list`는 (버전, 몇 시간 전에 나왔나).
    struct Case {
        list: &'static [(&'static str, i64)],
        usual: Option<&'static str>,
        facts: Vec<(&'static str, Fact<Exact3>)>,
        asking: Asking,
    }

    /// `Case`로 `Input`을 지어 `f`를 부른다.
    fn with<T>(case: &Case, f: impl Fn(&Input<Exact3>) -> T) -> T {
        let list: Vec<_> = case
            .list
            .iter()
            .map(|(text, ago)| (v(text), now() - Duration::hours(*ago)))
            .collect();
        let usual = case.usual.map(v);
        let facts: Vec<_> = case
            .facts
            .iter()
            .map(|(text, fact)| (v(text), fact.clone()))
            .collect();
        f(&Input {
            installed: &v("3.1.0"),
            list: &list,
            usual: usual.as_ref(),
            facts: &facts,
            asking: case.asking,
            now: now(),
            wait: WAIT,
            min_age: MIN_AGE,
        })
    }

    fn verdict(case: &Case) -> Verdict<Exact3> {
        with(case, decide)
    }

    fn closed(usual: Usual, why: Why) -> Verdict<Exact3> {
        Verdict {
            usual,
            exception: Exception::Closed(why),
        }
    }

    const GO: Usual = Usual::Go { unverified: false };

    // 설계 5절의 줄마다 하나(번호는 그 표의 번호).
    #[test]
    fn the_designs_examples() {
        use Asking::Exception as Ex;
        // 1: 평소 버전 없음, 높음 → 방금 나온 3.1.1
        let c = Case {
            list: &[("3.1.1", 0)],
            usual: None,
            asking: Ex,
            facts: vec![("3.1.0", open(&[Some("3.1.1")])), ("3.1.1", clean())],
        };
        assert_eq!(
            verdict(&c),
            Verdict {
                usual: Usual::Nothing,
                exception: Exception::Open(v("3.1.1"))
            }
        );
        // 2: 평소 3.2.0에도 남음 → 어제 나온 3.2.2 (3.2.0을 거치지 않는다)
        let c = Case {
            list: &[("3.2.0", 120), ("3.2.2", 24)],
            usual: Some("3.2.0"),
            asking: Ex,
            facts: vec![
                ("3.1.0", open(&[Some("3.2.2")])),
                ("3.2.0", open(&[Some("3.2.2")])),
                ("3.2.2", clean()),
            ],
        };
        assert_eq!(
            verdict(&c),
            Verdict {
                usual: GO,
                exception: Exception::Open(v("3.2.2"))
            }
        );
        // 3: 묶음 답이 잘림(Unread)이거나 KEV를 받지 못함(Ungraded)
        for fact in [Fact::Unread, Fact::Ungraded { malicious: false }] {
            let c = Case {
                list: &[("3.1.1", 0)],
                usual: None,
                asking: Ex,
                facts: vec![("3.1.0", fact)],
            };
            assert_eq!(verdict(&c), closed(Usual::Nothing, Why::Unread));
        }
        // 4: 고친 3.1.1 자신에 심각이 있음
        let c = Case {
            list: &[("3.1.1", 0)],
            usual: None,
            asking: Ex,
            facts: vec![("3.1.0", open(&[Some("3.1.1")])), ("3.1.1", open(&[None]))],
        };
        assert_eq!(verdict(&c), closed(Usual::Nothing, Why::FixNotClean));
        // 5: 평소 3.2.0으로 없어짐
        let c = Case {
            list: &[("3.2.0", 120), ("3.2.1", 24)],
            usual: Some("3.2.0"),
            asking: Ex,
            facts: vec![("3.1.0", open(&[Some("3.1.5")])), ("3.2.0", clean())],
        };
        assert_eq!(verdict(&c), closed(GO, Why::UsualIsEnough));
        // 6: 깔린 3.1.0이 악성 → 평소대로 3.2.0
        let c = Case {
            list: &[("3.2.0", 120), ("3.2.1", 24)],
            usual: Some("3.2.0"),
            asking: Ex,
            facts: vec![("3.1.0", bad()), ("3.2.0", clean())],
        };
        assert_eq!(verdict(&c), closed(GO, Why::InstalledMalicious));
        // 7: 평소 3.2.0이 악성
        let c = Case {
            list: &[("3.2.0", 120)],
            usual: Some("3.2.0"),
            asking: Ex,
            facts: vec![("3.2.0", bad())],
        };
        assert_eq!(verdict(&c), closed(Usual::Malicious, Why::NotConsidered));
        // 9: 보통, KEV 아님(여는 등급이 없음)
        let c = Case {
            list: &[("3.1.1", 0)],
            usual: None,
            asking: Ex,
            facts: vec![("3.1.0", clean())],
        };
        assert_eq!(verdict(&c), closed(Usual::Nothing, Why::NotNeeded));
        // 10: 3.1.1과 3.1.2 모두 72시간 안이고 깨끗 → 고친 3.1.1 (가장 새 3.1.2가 아니다)
        let c = Case {
            list: &[("3.1.1", 10), ("3.1.2", 5)],
            usual: None,
            asking: Ex,
            facts: vec![
                ("3.1.0", open(&[Some("3.1.1")])),
                ("3.1.1", clean()),
                ("3.1.2", clean()),
            ],
        };
        assert_eq!(verdict(&c).exception, Exception::Open(v("3.1.1")));
        // 11: 주소가 기본값이 아님 → 따지지 않고, 올릴 것이 없으니 묻지도 않는다
        let c = Case {
            list: &[("3.1.1", 0)],
            usual: None,
            asking: Asking::MaliciousOnly,
            facts: vec![],
        };
        assert_eq!(verdict(&c), closed(Usual::Nothing, Why::NotConsidered));
        assert!(with(&c, wanted).is_empty());
        // 13: 판 목록에 3.1.1이 없고 3.1.2만 있음
        let c = Case {
            list: &[("3.1.2", 0)],
            usual: None,
            asking: Ex,
            facts: vec![("3.1.0", open(&[Some("3.1.1")]))],
        };
        assert_eq!(verdict(&c), closed(Usual::Nothing, Why::NoFix));
        // 14: 평소 3.2.0이 악성이고 고친 3.1.1은 열흘 전 → 아래로 다시 고르지 않는다
        let c = Case {
            list: &[("3.1.1", 240), ("3.2.0", 120)],
            usual: Some("3.2.0"),
            asking: Ex,
            facts: vec![("3.1.0", open(&[Some("3.1.1")])), ("3.2.0", bad())],
        };
        assert_eq!(verdict(&c), closed(Usual::Malicious, Why::NotConsidered));
        // 16: 묶음 물음을 보내지 못함 → 평소대로 올리되 확인하지 못했다고 알린다
        let c = Case {
            list: &[("3.2.0", 120), ("3.2.1", 24)],
            usual: Some("3.2.0"),
            asking: Ex,
            facts: vec![("3.1.0", Fact::Unread), ("3.2.0", Fact::Unread)],
        };
        assert_eq!(
            verdict(&c),
            closed(Usual::Go { unverified: true }, Why::Unread)
        );
    }

    // 길어야 두 번 묻는다: 첫 번은 평소 버전과 깔린 버전, 둘째 번은 후보들.
    #[test]
    fn wanted_asks_the_usual_and_installed_first_and_then_the_candidates() {
        let asks = |list, usual, asking, facts| {
            with(
                &Case {
                    list,
                    usual,
                    facts,
                    asking,
                },
                wanted,
            )
        };
        let both: &'static [(&'static str, i64)] = &[("3.2.0", 120), ("3.2.2", 24)];
        let usual = Some("3.2.0");
        let fix = || open(&[Some("3.2.2")]);
        // 본보기 2의 목록: 첫 번, 둘째 번, 끝
        assert_eq!(
            asks(both, usual, Asking::Exception, vec![]),
            [v("3.2.0"), v("3.1.0")]
        );
        let first = vec![("3.1.0", fix()), ("3.2.0", fix())];
        assert_eq!(
            asks(both, usual, Asking::Exception, first.clone()),
            [v("3.2.2")]
        );
        let all = [first, vec![("3.2.2", clean())]].concat();
        assert_eq!(asks(both, usual, Asking::Exception, all), []);
        // 평소 버전이 악성이면 후보는 묻지 않는다
        assert_eq!(
            asks(
                both,
                usual,
                Asking::Exception,
                vec![("3.1.0", fix()), ("3.2.0", bad())]
            ),
            []
        );
        // 깔린 버전을 읽지 못했거나 깔린 버전이 악성이어도 후보는 묻지 않는다
        let malicious = Fact::Graded {
            malicious: true,
            fixes: vec![Some(v("3.2.2"))],
            unknown: false,
        };
        for installed in [Fact::Unread, malicious] {
            let facts = vec![("3.1.0", installed), ("3.2.0", fix())];
            assert_eq!(asks(both, usual, Asking::Exception, facts), []);
        }
        // 바탕보다 높은 버전이 없으면 깔린 버전은 묻지 않는다
        let alone = Case {
            list: &[("3.2.0", 120)],
            usual,
            facts: vec![],
            asking: Asking::Exception,
        };
        assert_eq!(with(&alone, wanted), [v("3.2.0")]);
        assert!(!with(&alone, considered));
        // 올릴 것도 더 높은 버전도 없음, 묻지 않는 항목, 악성 거름만
        assert_eq!(asks(&[("3.1.0", 120)], None, Asking::Exception, vec![]), []);
        assert_eq!(asks(both, usual, Asking::Nothing, vec![]), []);
        assert_eq!(
            asks(both, usual, Asking::MaliciousOnly, vec![]),
            [v("3.2.0")]
        );
        // 판 목록에 없는 후보(3.1.2), 앞날로 적힌 후보(3.1.3), 72시간을 채운 후보(3.1.4)는 묻지 않는다
        let facts = vec![(
            "3.1.0",
            open(&[Some("3.1.1"), Some("3.1.2"), Some("3.1.3"), Some("3.1.4")]),
        )];
        assert_eq!(
            asks(
                &[("3.1.1", 1), ("3.1.3", -1), ("3.1.4", 72)],
                None,
                Asking::Exception,
                facts
            ),
            [v("3.1.1")]
        );
    }

    // 평소 쪽의 세 갈래: 묻지 않음(꼬리 없음), 읽지 못함(알림), 악성(멈춤).
    #[test]
    fn the_usual_side_follows_what_was_asked_and_read() {
        let of = |asking, facts| {
            verdict(&Case {
                list: &[("3.2.0", 120), ("3.2.2", 24)],
                usual: Some("3.2.0"),
                facts,
                asking,
            })
        };
        let unverified = Usual::Go { unverified: true };
        assert_eq!(of(Asking::Nothing, vec![]), closed(GO, Why::NotConsidered));
        assert_eq!(
            of(Asking::MaliciousOnly, vec![("3.2.0", Fact::Unread)]),
            closed(unverified, Why::NotConsidered)
        );
        assert_eq!(
            of(
                Asking::MaliciousOnly,
                vec![("3.2.0", Fact::Ungraded { malicious: true })]
            )
            .usual,
            Usual::Malicious
        );
        assert_eq!(
            of(
                Asking::MaliciousOnly,
                vec![("3.2.0", Fact::Ungraded { malicious: false })]
            )
            .usual,
            GO
        );
        // 필요한데 없는 사실은 읽지 못한 것으로 친다
        assert_eq!(
            of(Asking::Exception, vec![]),
            closed(unverified, Why::Unread)
        );
        let fix = || open(&[Some("3.2.2")]);
        assert_eq!(
            of(Asking::Exception, vec![("3.1.0", fix()), ("3.2.0", fix())]),
            closed(GO, Why::Unread)
        );
        // 평소 버전만 읽지 못함: 후보가 깨끗해도 열지 않는다
        for (fact, usual) in [
            (Fact::Unread, unverified),
            (Fact::Ungraded { malicious: false }, GO),
        ] {
            assert_eq!(
                of(
                    Asking::Exception,
                    vec![("3.1.0", fix()), ("3.2.0", fact), ("3.2.2", clean())]
                ),
                closed(usual, Why::Unread)
            );
        }
    }

    // 깔린 버전이 악성이고 평소 버전은 읽지 못함 → 까닭은 깔린 쪽, 평소 쪽은 확인하지 못함.
    #[test]
    fn an_installed_malicious_version_with_an_unread_usual_one_gives_both() {
        let c = Case {
            list: &[("3.2.0", 120), ("3.2.1", 24)],
            usual: Some("3.2.0"),
            asking: Asking::Exception,
            facts: vec![("3.1.0", bad()), ("3.2.0", Fact::Unread)],
        };
        assert_eq!(
            verdict(&c),
            closed(Usual::Go { unverified: true }, Why::InstalledMalicious)
        );
        // KEV를 받지 못해 Ungraded여도 깔린 버전의 악성은 읽힌다
        let c = Case {
            facts: vec![
                ("3.1.0", Fact::Ungraded { malicious: true }),
                ("3.2.0", Fact::Ungraded { malicious: false }),
            ],
            ..c
        };
        assert_eq!(verdict(&c), closed(GO, Why::InstalledMalicious));
    }

    // 평소 버전이 악성이면, 그 버전에 급한 권고가 함께 있고 고친 버전이 깨끗해도 예외를 따지지 않는다.
    #[test]
    fn a_malicious_usual_version_never_opens_the_exception() {
        let usual = Fact::Graded {
            malicious: true,
            fixes: vec![Some(v("3.2.2"))],
            unknown: false,
        };
        let mut c = Case {
            list: &[("3.2.0", 120), ("3.2.2", 24)],
            usual: Some("3.2.0"),
            asking: Asking::Exception,
            facts: vec![("3.1.0", open(&[Some("3.2.2")])), ("3.2.0", usual)],
        };
        assert!(with(&c, wanted).is_empty());
        c.facts.push(("3.2.2", clean()));
        assert_eq!(verdict(&c), closed(Usual::Malicious, Why::NotConsidered));
    }

    // 후보의 차례: 낮은 것부터, 겹침 없이. 읽지 못한 후보에서 멈추고, 깨끗하지 않은 후보는 버리고 다음으로 간다.
    #[test]
    fn candidates_are_tried_from_the_lowest() {
        let fixes = || open(&[Some("3.1.3"), Some("3.1.1"), Some("3.1.1"), None]);
        let case = |facts| Case {
            list: &[("3.1.1", 0), ("3.1.3", 0)],
            usual: None,
            facts,
            asking: Asking::Exception,
        };
        assert_eq!(
            with(&case(vec![("3.1.0", fixes())]), wanted),
            [v("3.1.1"), v("3.1.3")]
        );
        let of = |low, high| {
            verdict(&case(vec![
                ("3.1.0", fixes()),
                ("3.1.1", low),
                ("3.1.3", high),
            ]))
            .exception
        };
        let unknown = || Fact::Graded {
            malicious: false,
            fixes: vec![],
            unknown: true,
        };
        let malicious = || Fact::Graded {
            malicious: true,
            fixes: vec![],
            unknown: false,
        };
        assert_eq!(of(clean(), clean()), Exception::Open(v("3.1.1")));
        assert_eq!(of(unknown(), clean()), Exception::Open(v("3.1.3")));
        assert_eq!(of(malicious(), clean()), Exception::Open(v("3.1.3")));
        assert_eq!(
            of(unknown(), malicious()),
            Exception::Closed(Why::FixNotClean)
        );
        assert_eq!(of(Fact::Unread, clean()), Exception::Closed(Why::Unread));
        assert_eq!(
            of(Fact::Ungraded { malicious: false }, clean()),
            Exception::Closed(Why::Unread)
        );
        assert_eq!(of(unknown(), Fact::Unread), Exception::Closed(Why::Unread));
        // 고친 버전이 적히지 않음
        let c = case(vec![("3.1.0", open(&[None]))]);
        assert_eq!(verdict(&c), closed(Usual::Nothing, Why::NoFix));
        // 고친 버전이 바탕과 같음
        let c = Case {
            list: &[("3.1.0", 1), ("3.1.1", 1)],
            ..case(vec![("3.1.0", open(&[Some("3.1.0")]))])
        };
        assert_eq!(verdict(&c), closed(Usual::Nothing, Why::NoFix));
        // 고친 버전이 모두 바탕 이하
        let c = Case {
            list: &[("3.2.0", 120), ("3.2.1", 24)],
            usual: Some("3.2.0"),
            asking: Asking::Exception,
            facts: vec![("3.1.0", open(&[Some("3.1.5")])), ("3.2.0", open(&[None]))],
        };
        assert_eq!(verdict(&c), closed(GO, Why::NoFix));
    }

    // 경계: 최소 나이와 72시간의 앞뒤, 앞날로 적힌 나온 때.
    #[test]
    fn the_age_bounds_are_exact() {
        let of = |times: &[DateTime<Utc>], min_age| {
            let list: Vec<_> = times.iter().map(|at| (v("3.1.1"), *at)).collect();
            decide(&Input {
                installed: &v("3.1.0"),
                list: &list,
                usual: None,
                facts: &[(v("3.1.0"), open(&[Some("3.1.1")])), (v("3.1.1"), clean())],
                asking: Asking::Exception,
                now: now(),
                wait: WAIT,
                min_age,
            })
            .exception
        };
        let opened = Exception::Open(v("3.1.1"));
        let no_fix = Exception::Closed(Why::NoFix);
        let (second, two) = (Duration::seconds(1), Duration::hours(2));
        assert_eq!(MIN_AGE, Duration::zero());
        assert_eq!(of(&[now()], MIN_AGE), opened);
        assert_eq!(of(&[now() + second], MIN_AGE), no_fix);
        assert_eq!(of(&[now() - two], two), opened);
        assert_eq!(of(&[now() - two + second], two), no_fix);
        assert_eq!(of(&[now() - WAIT], MIN_AGE), no_fix);
        assert_eq!(of(&[now() - WAIT + second], MIN_AGE), opened);
        // 같은 버전이 두 번 실렸으면 나온 때가 모두 맞아야 한다
        assert_eq!(of(&[now(), now() - second], MIN_AGE), opened);
        assert_eq!(of(&[now(), now() + second], MIN_AGE), no_fix);
        assert_eq!(of(&[now(), now() - WAIT], MIN_AGE), no_fix);
    }

    /// `items`를 늘어놓는 모든 차례.
    fn orders(items: &[i64]) -> Vec<Vec<i64>> {
        if items.is_empty() {
            return vec![vec![]];
        }
        let mut all = vec![];
        for i in 0..items.len() {
            let mut rest = items.to_vec();
            let head = rest.remove(i);
            all.extend(
                orders(&rest)
                    .into_iter()
                    .map(|tail| [vec![head], tail].concat()),
            );
        }
        all
    }

    // usual이 어긋나게 들어와도 예외 버전은 늘 72시간이 안 된 버전이고 바탕보다 높다.
    #[test]
    fn an_open_version_is_always_younger_than_the_wait() {
        let installed = v("3.1.0");
        let versions = ["3.1.1", "3.1.2", "3.1.3", "3.1.4", "3.1.5", "3.1.6"].map(v);
        // usual의 사실까지 깨끗하면 늘 UsualIsEnough로 닫혀 아래 단언이 빈 채로 지나간다
        let urgent = Fact::Graded {
            malicious: false,
            fixes: versions.iter().copied().map(Some).collect(),
            unknown: false,
        };
        let usuals: Vec<Option<Exact3>> = std::iter::once(None)
            .chain(versions.iter().copied().map(Some))
            .collect();
        let (mut without_usual, mut with_usual) = (0, 0);
        for ages in orders(&[0, 24, 71, 72, 73, 200]) {
            let list: Vec<_> = versions
                .iter()
                .zip(&ages)
                .map(|(x, ago)| (*x, now() - Duration::hours(*ago)))
                .collect();
            for usual in &usuals {
                let mut facts = vec![(installed, urgent.clone())];
                for x in versions {
                    facts.push((
                        x,
                        if Some(x) == *usual {
                            urgent.clone()
                        } else {
                            clean()
                        },
                    ));
                }
                let input = Input {
                    installed: &installed,
                    list: &list,
                    usual: usual.as_ref(),
                    facts: &facts,
                    asking: Asking::Exception,
                    now: now(),
                    wait: WAIT,
                    min_age: MIN_AGE,
                };
                let Exception::Open(x) = decide(&input).exception else {
                    continue;
                };
                let at = list.iter().find(|(version, _)| *version == x).unwrap().1;
                assert!(at + WAIT > now(), "{x} {ages:?} {usual:?}");
                assert!(at + MIN_AGE <= now(), "{x} {ages:?} {usual:?}");
                assert!(x > usual.unwrap_or(installed), "{x} {ages:?} {usual:?}");
                match usual {
                    None => without_usual += 1,
                    Some(_) => with_usual += 1,
                }
            }
        }
        assert!(without_usual > 0 && with_usual > 0);
    }

    // 세 자리 숫자가 아닌 버전 타입으로도 돈다(10단계가 가져다 쓸 조각).
    #[test]
    fn the_functions_do_not_know_the_version_type() {
        fn opens_the_fix<V: Ord + Clone + std::fmt::Debug>(installed: V, fix: V) {
            let urgent = Fact::Graded {
                malicious: false,
                fixes: vec![Some(fix.clone())],
                unknown: false,
            };
            let clean = Fact::Graded {
                malicious: false,
                fixes: vec![],
                unknown: false,
            };
            let verdict = decide(&Input {
                installed: &installed,
                list: &[(fix.clone(), now())],
                usual: None,
                facts: &[(installed.clone(), urgent), (fix.clone(), clean)],
                asking: Asking::Exception,
                now: now(),
                wait: WAIT,
                min_age: MIN_AGE,
            });
            assert_eq!(
                verdict,
                Verdict {
                    usual: Usual::Nothing,
                    exception: Exception::Open(fix)
                }
            );
        }
        opens_the_fix(10_u32, 11);
        opens_the_fix("3.1-demo".to_string(), "3.2-demo".to_string());
    }
}
