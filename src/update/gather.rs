//! 등록한 프로그램마다 판단에 쓸 사실(나온 때, 악성 여부, 악용 여부)을 모읍니다(봇 판단 설계 4.1절의 "모으는 길과 드는 것").
//! 묻기만 합니다. 조회 셋은 부르는 쪽이 넘기고, 시간이 지나면 남은 물음을 하지 않습니다.
//! 묻지 못했거나 읽지 못한 것은 `None`과 `Unread`로 남습니다. "없음"이나 "깨끗함"이 되지 않습니다.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};

use crate::collect::lockfile::PackageKey;
use crate::rules::program::ProgramSource;
use crate::update::choose::FactsAsk;
use crate::update::dates::DatesProblem;
use crate::update::exception::Fact;
use crate::update::version::{Candidate, Exact3};
use crate::versions::compare_versions;

/// 항목 하나에 대해 물을 것.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub source: ProgramSource,
    /// 깔린 버전(보고서의 글).
    pub installed: String,
    /// 보고서의 최신(하루까지 묵은 값일 수 있다). 새로 읽은 판 목록의 가장 높은 것과 견줘 높은 쪽을 쓴다.
    pub latest: Option<String>,
    /// 깔린 버전의 취약점을 고친 버전.
    pub fix: Option<String>,
    /// 버전 칸만 바꿔 쓰는 물음의 본. None이면 물을 곳이 없다.
    pub key: Option<PackageKey>,
    /// 보고서에 이 항목의 취약점 결과가 있다.
    pub flagged: bool,
    /// `settled`가 되기까지 나온 때에서 지나야 하는 시간. 0이면 나온 것 모두다.
    pub wait: chrono::Duration,
}

/// 버전 하나의 악성 여부: 악성 기록이 없음, 악성으로 알려짐, 읽지 못함(묻지 못한 것도), 물을 길이 없음.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Malice {
    Clean,
    Malicious,
    Unread,
    Unasked,
}

/// 항목 하나의 답. 기본값은 아무것도 읽지 못한 것이다.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// 읽은 판 목록. 읽지 못했거나 물을 길이 없으면 None.
    pub dates: Option<Vec<Candidate>>,
    /// 깔린 것보다 높은 가장 새 버전. 보고서의 것과 판 목록의 것 가운데 높은 쪽이다.
    pub latest: Option<String>,
    /// 나온 지 물음의 기다림(`Ask::wait`)이 지났고 깔린 것보다 높은 가장 높은 버전.
    pub settled: Option<String>,
    /// 버전 칸 셋(`latest`, `settled`, `fix`) 가운데 깔린 것보다 높은 것마다의 악성 여부.
    pub malice: BTreeMap<String, Malice>,
    /// 깔린 버전의 취약점이 악용되고 있는가. None은 모름이다.
    pub exploited: Option<bool>,
}

impl Answer {
    /// 그 버전이 나온 때. 목록을 읽지 못했거나 없으면 None. 같은 버전이 여러 번 실렸으면 가장 늦은 때다.
    pub fn at(&self, version: &str) -> Option<DateTime<Utc>> {
        released(self.dates.as_deref()?, Exact3::parse(version)?)
    }

    /// 그 버전의 악성 여부. 물은 기록이 없으면 Unread다(Clean으로 답하지 않는다).
    pub fn malice_of(&self, version: &str) -> Malice {
        self.malice.get(version).copied().unwrap_or(Malice::Unread)
    }
}

/// 조회 셋. 넘겨받은 것만 부른다.
pub struct Wells<'a> {
    pub dates: &'a mut dyn FnMut(&ProgramSource) -> Result<Vec<Candidate>, DatesProblem>,
    /// 열쇠마다의 사실(같은 길이, 같은 차례).
    pub facts: &'a mut FactsAsk<'a>,
    /// 깔린 버전의 열쇠로 묻는 악용 여부.
    pub exploited: &'a mut dyn FnMut(&PackageKey) -> Option<bool>,
}

/// 판 목록(버전마다의 나온 때)을 새로 읽을 수 있는 곳인가.
pub fn has_dates(source: &ProgramSource) -> bool {
    match source {
        ProgramSource::Npm(_) | ProgramSource::GithubRelease(_) => true,
        ProgramSource::EndOfLife(_) | ProgramSource::Unknown => false,
    }
}

// 묻는 차례. 0: 취약점이 있음, 1: 보고서에 더 새 버전이나 고친 버전이 있거나 최신을 모름, 2: 보고서로는 최신으로 보임.
fn rank(ask: &Ask) -> u8 {
    let higher = |version: &String| is_higher(version, &ask.installed);
    if ask.flagged {
        0
    } else if ask.latest.as_ref().is_none_or(higher) || ask.fix.as_ref().is_some_and(higher) {
        1
    } else {
        2
    }
}

/// `asks`와 같은 길이, 같은 차례로 답한다. 먼저 취약점이 있는 항목의 깔린 버전과 악용 여부를 묻는다. 다음은 취약점이 있거나
/// 새 버전을 아는 항목의 나온 날과 버전 칸 셋의 악성 여부, 맨 뒤가 최신으로 보이는 항목의 그 둘이다.
/// 물음마다 바로 앞에서 `late`를 보고, 한 번 참이면 그 물음부터 끝까지 하지 않는다.
pub fn gather(
    asks: &[Ask],
    wells: &mut Wells<'_>,
    late: &dyn Fn() -> bool,
    now: DateTime<Utc>,
) -> Vec<Answer> {
    let mut stopped = false;
    let mut in_time = || {
        stopped = stopped || late();
        !stopped
    };
    let mut answers = vec![Answer::default(); asks.len()];

    // 1. 취약점이 있는 항목의 깔린 버전. 답은 조회가 기억하고, 바로 뒤의 악용 여부가 그것을 쓴다.
    let installed: Vec<Option<PackageKey>> = asks
        .iter()
        .map(|ask| ask.flagged.then(|| key_at(ask, &ask.installed)).flatten())
        .collect();
    let first = distinct(installed.iter().flatten());
    if !first.is_empty() && in_time() {
        (wells.facts)(&first, false);
    }
    for (key, answer) in installed.iter().zip(&mut answers) {
        if let Some(key) = key
            && in_time()
        {
            answer.exploited = (wells.exploited)(key);
        }
    }

    // 2와 3을 두 번 돈다: 급하거나 새 버전을 아는 것을 악성 여부까지 끝낸 뒤에 최신으로 보이는 것을 묻는다.
    let mut order: Vec<usize> = (0..asks.len()).collect();
    order.sort_by_key(|&at| rank(&asks[at]));
    let (known, same): (Vec<usize>, Vec<usize>) =
        order.into_iter().partition(|&at| rank(&asks[at]) < 2);
    let mut read: HashMap<PackageKey, Malice> = HashMap::new();
    for group in [known, same] {
        // 2. 나온 날과 버전 칸. 나온 날을 얻을 길이 없는 곳은 묻지 않는다.
        for &at in &group {
            let (ask, answer) = (&asks[at], &mut answers[at]);
            if has_dates(&ask.source) && in_time() {
                answer.dates = (wells.dates)(&ask.source).ok();
            }
            let listed = answer.dates.as_deref().unwrap_or_default();
            // 보고서의 값은 하루 묵었을 수 있어 새로 읽은 목록과 견준다. 같으면 보고서의 글이다.
            answer.latest = [ask.latest.clone(), highest(listed, |at| at <= now)]
                .into_iter()
                .flatten()
                .filter(|version| is_higher(version, &ask.installed))
                .reduce(|best, next| if is_higher(&next, &best) { next } else { best });
            answer.settled = highest(listed, |at| at + ask.wait <= now)
                .filter(|version| is_higher(version, &ask.installed));
        }

        // 3. 버전 칸 셋의 악성 여부를 한 번에. 앞에서 물은 열쇠는 다시 묻지 않는다.
        let cells: Vec<(usize, String)> = group
            .iter()
            .flat_map(|&at| {
                let versions = cells_of(&asks[at], &answers[at]);
                versions.into_iter().map(move |version| (at, version))
            })
            .collect();
        let wanted: Vec<PackageKey> = cells
            .iter()
            .filter_map(|(at, version)| key_at(&asks[*at], version))
            .filter(|key| !read.contains_key(key))
            .collect();
        let wanted = distinct(wanted.iter());
        if !wanted.is_empty() && in_time() {
            let facts = (wells.facts)(&wanted, false);
            read.extend(wanted.into_iter().zip(facts.iter().map(malice_from)));
        }
        for (at, version) in cells {
            let malice = match key_at(&asks[at], &version) {
                None => Malice::Unasked,
                // 묻지 못한 열쇠는 표에 없다
                Some(key) => read.get(&key).copied().unwrap_or(Malice::Unread),
            };
            answers[at].malice.insert(version, malice);
        }
    }
    answers
}

// 버전 칸 셋(latest, settled, fix) 가운데 깔린 것보다 높은 것.
fn cells_of(ask: &Ask, answer: &Answer) -> Vec<String> {
    let fix = ask.fix.as_ref();
    [
        answer.latest.as_ref(),
        answer.settled.as_ref(),
        fix.filter(|version| is_higher(version, &ask.installed)),
    ]
    .into_iter()
    .flatten()
    .cloned()
    .collect()
}

// 그 항목의 그 버전을 묻는 열쇠. 물을 곳이 없거나 버전이 `숫자.숫자.숫자`가 아니면 None이다.
fn key_at(ask: &Ask, version: &str) -> Option<PackageKey> {
    let key = ask.key.as_ref()?;
    Exact3::parse(version)?;
    Some(PackageKey {
        version: version.to_string(),
        ..key.clone()
    })
}

// 겹치는 열쇠를 뺀 목록. 처음 나온 차례 그대로다.
fn distinct<'k>(keys: impl Iterator<Item = &'k PackageKey>) -> Vec<PackageKey> {
    let mut out: Vec<PackageKey> = Vec::new();
    for key in keys {
        if !out.contains(key) {
            out.push(key.clone());
        }
    }
    out
}

fn malice_from(fact: &Fact<Exact3>) -> Malice {
    match fact {
        Fact::Unread => Malice::Unread,
        Fact::Ungraded { malicious: true }
        | Fact::Graded {
            malicious: true, ..
        } => Malice::Malicious,
        Fact::Ungraded { malicious: false }
        | Fact::Graded {
            malicious: false, ..
        } => Malice::Clean,
    }
}

// 그 버전이 나온 때. 여러 번 실렸으면 가장 늦은 때다(버전을 적어 올리는 길과 같은 규칙).
fn released(listed: &[Candidate], version: Exact3) -> Option<DateTime<Utc>> {
    listed
        .iter()
        .filter(|candidate| candidate.version == version)
        .map(|candidate| candidate.at)
        .max()
}

// 나온 때가 old_enough인 것 가운데 가장 높은 버전.
fn highest(listed: &[Candidate], old_enough: impl Fn(DateTime<Utc>) -> bool) -> Option<String> {
    listed
        .iter()
        .map(|candidate| candidate.version)
        .filter(|version| released(listed, *version).is_some_and(&old_enough))
        .max()
        .map(|version| version.to_string())
}

// 견줄 수 없으면 높지 않은 것이다.
fn is_higher(version: &str, installed: &str) -> bool {
    compare_versions(version, installed) == Some(Ordering::Greater)
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use chrono::Duration as D;

    use super::*;
    use crate::collect::lockfile::Ecosystem;
    use crate::update::pick::WAIT;

    fn now() -> DateTime<Utc> {
        "2026-12-18T03:04:05Z".parse().unwrap()
    }

    fn c(version: &str, ago: D) -> Candidate {
        Candidate {
            version: Exact3::parse(version).unwrap(),
            at: now() - ago,
        }
    }

    fn key(name: &str, version: &str) -> PackageKey {
        PackageKey {
            ecosystem: Ecosystem::Npm,
            name: name.into(),
            version: version.into(),
        }
    }

    // demo-tool의 물음. 열쇠가 있고 취약점 결과는 없다.
    fn ask(installed: &str, latest: Option<&str>, fix: Option<&str>) -> Ask {
        ask_for("demo-tool", installed, latest, fix)
    }

    fn ask_for(name: &str, installed: &str, latest: Option<&str>, fix: Option<&str>) -> Ask {
        Ask {
            source: ProgramSource::Npm(name.into()),
            installed: installed.into(),
            latest: latest.map(str::to_string),
            fix: fix.map(str::to_string),
            key: Some(key(name, installed)),
            flagged: false,
            wait: WAIT,
        }
    }

    fn flagged(ask: Ask) -> Ask {
        Ask {
            flagged: true,
            ..ask
        }
    }

    // 판: 1.2.9(열흘 전), 1.3.0(꼭 72시간), 1.3.1(72시간에서 1초 모자람), 1.4.0(5시간), 1.5.0(앞날)
    fn listed() -> Vec<Candidate> {
        vec![
            c("1.4.0", D::hours(5)),
            c("1.2.9", D::days(10)),
            c("1.5.0", -D::days(1)),
            c("1.3.0", D::hours(72)),
            c("1.3.1", D::hours(72) - D::seconds(1)),
        ]
    }

    // 조회 셋의 답과 부른 차례. 1.4.0은 악성이고 9.9.9는 읽지 못한다. 나머지는 깨끗하다.
    struct Book {
        dates: Result<Vec<Candidate>, DatesProblem>,
        exploited: Option<bool>,
        calls: RefCell<Vec<String>>,
    }

    impl Book {
        fn new() -> Book {
            Book {
                dates: Ok(listed()),
                exploited: Some(false),
                calls: RefCell::new(Vec::new()),
            }
        }

        fn gather(&self, asks: &[Ask], late: &dyn Fn() -> bool) -> Vec<Answer> {
            let say = |text: String| self.calls.borrow_mut().push(text);
            gather(
                asks,
                &mut Wells {
                    dates: &mut |source| {
                        say(format!("dates {source:?}"));
                        self.dates.clone()
                    },
                    facts: &mut |keys, grade| {
                        let asked: Vec<String> = keys
                            .iter()
                            .map(|key| format!("{}@{}", key.name, key.version))
                            .collect();
                        say(format!("facts {grade} {}", asked.join(" ")));
                        keys.iter()
                            .map(|key| match key.version.as_str() {
                                "9.9.9" => Fact::Unread,
                                version => Fact::Ungraded {
                                    malicious: version == "1.4.0",
                                },
                            })
                            .collect()
                    },
                    exploited: &mut |key| {
                        say(format!("exploited {}@{}", key.name, key.version));
                        self.exploited
                    },
                },
                late,
                now(),
            )
        }

        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    fn one(ask: Ask) -> Answer {
        let mut answers = Book::new().gather(&[ask], &|| false);
        assert_eq!(answers.len(), 1);
        answers.remove(0)
    }

    fn malice(pairs: &[(&str, Malice)]) -> BTreeMap<String, Malice> {
        pairs
            .iter()
            .map(|(version, malice)| (version.to_string(), *malice))
            .collect()
    }

    #[test]
    fn settled_is_the_highest_version_past_72_hours() {
        let got = one(ask("1.2.3", Some("1.4.0"), None));
        assert_eq!(
            (got.latest.as_deref(), got.settled.as_deref()),
            (Some("1.4.0"), Some("1.3.0"))
        );
        assert_eq!(got.at("1.4.0"), Some(now() - D::hours(5)));
        // 목록에 없는 버전과 세 마디가 아닌 글은 나온 때를 모른다
        assert_eq!((got.at("1.4.1"), got.at("1.4")), (None, None));
        // 깔린 것보다 높은 것 가운데 72시간이 지난 것이 없다
        assert_eq!(one(ask("1.3.0", Some("1.4.0"), None)).settled, None);
    }

    #[test]
    fn a_no_wait_ask_settles_on_the_highest_released_version() {
        let book = Book::new();
        let waiting = ask("1.2.3", Some("1.4.0"), None);
        let at_once = Ask {
            wait: D::zero(),
            ..waiting.clone()
        };
        let got = book.gather(&[at_once, waiting], &|| false);
        // 5시간 된 1.4.0이다. 앞날로 적힌 1.5.0은 아니다. 악성이라는 답은 그대로 실린다
        assert_eq!(got[0].settled.as_deref(), Some("1.4.0"));
        assert_eq!(got[0].malice_of("1.4.0"), Malice::Malicious);
        // 같은 묶음의 기다리는 항목은 그대로다
        assert_eq!(got[1].settled.as_deref(), Some("1.3.0"));
    }

    // 같은 버전이 두 번 실렸으면 가장 늦은 때로 본다: 나온 때와 settled가 서로 어긋나지 않는다.
    #[test]
    fn a_version_listed_twice_counts_from_the_later_time() {
        let mut book = Book::new();
        book.dates = Ok(vec![c("1.3.0", D::days(9)), c("1.3.0", D::hours(1))]);
        let got = book.gather(&[ask("1.2.3", None, None)], &|| false);
        assert_eq!(got[0].at("1.3.0"), Some(now() - D::hours(1)));
        assert_eq!(got[0].settled, None);
    }

    #[test]
    fn a_missing_latest_takes_the_highest_listed_version() {
        // 앞날로 적힌 1.5.0은 쓰지 않는다
        let got = one(ask("1.2.3", None, None));
        assert_eq!(got.latest.as_deref(), Some("1.4.0"));
        // 목록의 것도 깔린 것보다 높아야 한다
        assert_eq!(one(ask("1.4.0", None, None)).latest, None);
    }

    // 보고서의 최신은 하루 묵은 값일 수 있다: 새로 읽은 목록의 더 높은 버전이 가려지지 않는다.
    #[test]
    fn a_newer_listed_version_wins_over_a_stale_report() {
        // 깔린 것과 같은 값, 그 사이의 값, 견줄 수 없는 글. 악성 여부도 그 버전으로 묻는다
        for stale in ["1.2.3", "1.3.1", "demo"] {
            let got = one(ask("1.2.3", Some(stale), None));
            assert_eq!(got.latest.as_deref(), Some("1.4.0"), "{stale}");
            assert_eq!(got.malice_of("1.4.0"), Malice::Malicious, "{stale}");
            assert_eq!(got.settled.as_deref(), Some("1.3.0"), "{stale}");
        }
    }

    // 목록보다 높은 보고서의 값은 그대로다. 목록에 없으므로 나온 때도 악성 여부도 모르는 채다.
    #[test]
    fn a_report_above_the_list_stays() {
        let got = one(ask("1.2.3", Some("9.9.9"), None));
        assert_eq!(got.latest.as_deref(), Some("9.9.9"));
        assert_eq!(got.at("9.9.9"), None);
        assert_eq!(got.malice_of("9.9.9"), Malice::Unread);
        assert_eq!(got.settled.as_deref(), Some("1.3.0"));
    }

    #[test]
    fn cells_without_a_key_or_three_parts_are_unasked() {
        let book = Book::new();
        let bare = Ask {
            key: None,
            ..ask("1.2.3", Some("1.4.0"), Some("1.2.4"))
        };
        let runtime = Ask {
            source: ProgramSource::EndOfLife("demo-tool".into()),
            ..ask("3.11", Some("3.12"), None)
        };
        let got = book.gather(&[bare, runtime], &|| false);
        assert_eq!(
            got[0].malice,
            malice(&[
                ("1.2.4", Malice::Unasked),
                ("1.3.0", Malice::Unasked),
                ("1.4.0", Malice::Unasked)
            ])
        );
        assert_eq!(got[1].latest.as_deref(), Some("3.12"));
        assert_eq!(got[1].malice, malice(&[("3.12", Malice::Unasked)]));
        assert!(!book.calls().iter().any(|call| call.starts_with("facts")));
        // 물은 기록이 없는 버전은 깨끗함이 아니라 읽지 못함이다
        assert_eq!(got[0].malice_of("1.4.0"), Malice::Unasked);
        assert_eq!(got[0].malice_of("7.7.7"), Malice::Unread);
        assert_eq!(Answer::default().malice_of("1.4.0"), Malice::Unread);
    }

    #[test]
    fn flagged_items_are_asked_first_and_all_malice_in_one_batch() {
        let mut book = Book::new();
        book.exploited = Some(true);
        let plain = ask_for("demo-a", "1.2.3", Some("9.9.9"), None);
        let urgent = flagged(ask_for("demo-b", "1.2.3", Some("1.4.0"), Some("1.2.4")));
        // 같은 열쇠를 묻는 항목(다른 장비의 같은 프로그램)
        let twin = urgent.clone();
        let got = book.gather(&[plain, urgent, twin], &|| false);
        let dates = |name: &str| format!("dates Npm({name:?})");
        assert_eq!(
            book.calls(),
            [
                "facts false demo-b@1.2.3".to_string(),
                "exploited demo-b@1.2.3".to_string(),
                "exploited demo-b@1.2.3".to_string(),
                dates("demo-b"),
                dates("demo-b"),
                dates("demo-a"),
                "facts false demo-b@1.4.0 demo-b@1.3.0 demo-b@1.2.4 demo-a@9.9.9 demo-a@1.3.0"
                    .to_string(),
            ]
        );
        assert_eq!(
            got[0].malice,
            malice(&[("1.3.0", Malice::Clean), ("9.9.9", Malice::Unread)])
        );
        assert_eq!(
            got[1].malice,
            malice(&[
                ("1.2.4", Malice::Clean),
                ("1.3.0", Malice::Clean),
                ("1.4.0", Malice::Malicious)
            ])
        );
        assert_eq!(got[1], got[2]);
        // 취약점 결과가 없는 항목은 악용 여부를 묻지 않는다
        assert_eq!((got[0].exploited, got[1].exploited), (None, Some(true)));
    }

    // 취약점이 있는 것, 보고서에 더 새 버전이 있거나 최신을 모르는 것, 최신으로 보이는 것의 차례로 묻는다. 답은 물은 자리 그대로다.
    // 도중에 늦으면 최신으로 보이는 것부터 빠지고, 급한 것과 이미 새 버전을 아는 것은 나온 때를 얻는다.
    #[test]
    fn up_to_date_items_are_asked_last() {
        let asks = [
            ask_for("demo-same", "1.2.3", Some("1.2.3"), None),
            ask_for("demo-newer", "1.2.3", Some("1.3.1"), None),
            ask_for("demo-unknown", "1.2.3", None, None),
            flagged(ask_for("demo-vuln", "1.2.3", Some("1.2.3"), None)),
            ask_for("demo-fixed", "1.2.3", Some("1.2.3"), Some("1.2.4")),
        ];
        let order = [
            "demo-vuln",
            "demo-newer",
            "demo-unknown",
            "demo-fixed",
            "demo-same",
        ];
        let dates: Vec<String> = order.map(|name| format!("dates Npm({name:?})")).to_vec();
        let asked = |book: &Book| -> Vec<String> {
            let mut calls = book.calls();
            calls.retain(|call| call.starts_with("dates"));
            calls
        };
        let book = Book::new();
        let got = book.gather(&asks, &|| false);
        assert_eq!(asked(&book), dates);
        // 악성 묶음은 둘이다. 앞의 것은 최신으로 보이는 것의 나온 날보다 먼저 나간다
        let calls = book.calls();
        let names = |call: &String| -> Vec<String> {
            let keys = call.split_whitespace().skip(2);
            let mut names: Vec<String> = keys
                .map(|key| key.split('@').next().unwrap().to_string())
                .collect();
            names.dedup();
            names
        };
        assert_eq!(names(&calls[6]), order[..4]);
        assert_eq!(calls[7], dates[4]);
        assert_eq!(names(&calls[8]), order[4..]);
        assert_eq!(calls.len(), 9);
        assert!(got.iter().all(|a| a.latest.as_deref() == Some("1.4.0")));

        // 깔린 버전, 악용 여부, 나온 날 넷을 물은 뒤에 늦는다
        let book = Book::new();
        let got = book.gather(&asks, &|| book.calls().len() == 6);
        assert_eq!(asked(&book), dates[..4]);
        let read: Vec<bool> = got.iter().map(|answer| answer.dates.is_some()).collect();
        assert_eq!(read, [false, true, true, true, true]);
        assert_eq!(got[0].latest, None);
    }

    // 최신으로 보이는 것들의 나온 날을 묻는 도중에 시간이 다 돼도, 급한 줄과 새 버전을 아는 줄은 나이와 악성 여부를 이미 얻었다.
    #[test]
    fn time_running_out_on_up_to_date_items_leaves_the_others_filled() {
        let asks = [
            ask_for("demo-same", "1.2.3", Some("1.2.3"), None),
            ask_for("demo-newer", "1.2.3", Some("1.3.1"), None),
            flagged(ask_for("demo-vuln", "1.2.3", Some("1.4.0"), None)),
            ask_for("demo-other", "1.2.3", Some("1.2.3"), None),
        ];
        let book = Book::new();
        // demo-same의 나온 날까지 묻고 늦는다
        let late = || {
            book.calls()
                .iter()
                .any(|call| call == "dates Npm(\"demo-same\")")
        };
        let got = book.gather(&asks, &late);
        for answer in [&got[1], &got[2]] {
            assert_eq!(answer.at("1.4.0"), Some(now() - D::hours(5)));
            assert_eq!(
                answer.malice,
                malice(&[("1.3.0", Malice::Clean), ("1.4.0", Malice::Malicious)])
            );
        }
        assert_eq!(got[2].exploited, Some(false));
        // 늦은 것은 읽지 못함이고 깨끗함이 아니다
        assert_eq!(got[0].malice_of("1.4.0"), Malice::Unread);
        assert_eq!((&got[3].dates, &got[3].latest), (&None, &None));
    }

    // 앞 무리에서 물은 열쇠는 뒤 무리에서 다시 묻지 않고 그 답을 쓴다(다른 장비의 같은 프로그램).
    #[test]
    fn a_key_read_for_an_earlier_group_is_not_asked_again() {
        let book = Book::new();
        let newer = ask("1.2.3", Some("1.4.0"), None);
        let same = ask("1.3.0", Some("1.3.0"), None);
        let got = book.gather(&[same, newer], &|| false);
        let calls = book.calls();
        let facts: Vec<&String> = calls.iter().filter(|c| c.starts_with("facts")).collect();
        assert_eq!(facts, ["facts false demo-tool@1.4.0 demo-tool@1.3.0"]);
        assert_eq!(got[0].malice, malice(&[("1.4.0", Malice::Malicious)]));
    }

    // 취약점 결과가 있어도 열쇠가 없으면 깔린 버전을 묻지 않고, 악용 여부는 모름이다.
    #[test]
    fn a_flagged_item_without_a_key_is_not_asked() {
        let book = Book::new();
        let bare = Ask {
            key: None,
            ..flagged(ask("1.2.3", Some("1.4.0"), None))
        };
        assert_eq!(book.gather(&[bare], &|| false)[0].exploited, None);
        assert_eq!(book.calls(), ["dates Npm(\"demo-tool\")"]);
    }

    #[test]
    fn an_endoflife_source_asks_no_dates() {
        let book = Book::new();
        for source in [
            ProgramSource::EndOfLife("demo-tool".into()),
            ProgramSource::Unknown,
        ] {
            let quiet = Ask {
                source,
                key: None,
                ..ask("1.2.3", Some("1.4.0"), None)
            };
            let got = book.gather(&[quiet], &|| false);
            assert_eq!((&got[0].dates, &got[0].settled), (&None, &None));
            assert_eq!(got[0].latest.as_deref(), Some("1.4.0"));
        }
        assert!(book.calls().is_empty());
    }

    #[test]
    fn an_unread_date_list_leaves_dates_none_and_still_asks_malice() {
        for problem in [DatesProblem::Limited, DatesProblem::Failed] {
            let mut book = Book::new();
            book.dates = Err(problem);
            let got = book.gather(&[ask("1.2.3", Some("1.4.0"), None)], &|| false);
            assert_eq!((&got[0].dates, &got[0].settled), (&None, &None));
            assert_eq!(got[0].at("1.4.0"), None);
            assert_eq!(got[0].malice, malice(&[("1.4.0", Malice::Malicious)]));
        }
    }

    #[test]
    fn versions_at_or_below_the_installed_one_are_not_asked() {
        let book = Book::new();
        // 최신은 깔린 것과 같고, 고친 버전은 더 낮고, 판 목록은 모두 더 낮다. 견줄 수 없는 글도 높지 않은 것이다.
        let same = ask("2.0.0", Some("2.0.0"), Some("1.9.9"));
        let odd = ask("2.0.0", Some("demo"), None);
        let got = book.gather(&[same, odd], &|| false);
        for answer in &got {
            assert_eq!((&answer.latest, &answer.settled), (&None, &None));
            assert!(answer.malice.is_empty());
        }
        assert!(!book.calls().iter().any(|call| call.starts_with("facts")));
    }

    #[test]
    fn late_leaves_unread_and_never_clean() {
        let book = Book::new();
        let urgent = flagged(ask("1.2.3", Some("1.4.0"), Some("1.2.4")));
        let bare = Ask {
            key: None,
            ..ask("1.2.3", Some("1.4.0"), None)
        };
        let got = book.gather(&[urgent, bare], &|| true);
        assert!(book.calls().is_empty());
        assert_eq!(
            got[0],
            Answer {
                dates: None,
                latest: Some("1.4.0".into()),
                settled: None,
                malice: malice(&[("1.2.4", Malice::Unread), ("1.4.0", Malice::Unread)]),
                exploited: None,
            }
        );
        assert_eq!(got[1].malice, malice(&[("1.4.0", Malice::Unasked)]));
    }

    // 도중에 늦으면 그 물음부터 끝까지 하지 않는다. 한 번 늦었으면 시계가 돌아가도 다시 묻지 않는다.
    #[test]
    fn once_late_nothing_more_is_asked() {
        let urgent = flagged(ask("1.2.3", Some("1.4.0"), None));
        let expected = [
            "facts false demo-tool@1.2.3",
            "exploited demo-tool@1.2.3",
            "dates Npm(\"demo-tool\")",
            "facts false demo-tool@1.4.0 demo-tool@1.3.0",
        ];
        for turn in 0..=expected.len() {
            let book = Book::new();
            let looks = Cell::new(0);
            // turn번째(0부터) 봄에서만 늦었다고 답한다
            let late = || looks.replace(looks.get() + 1) == turn;
            let got = book.gather(std::slice::from_ref(&urgent), &late);
            assert_eq!(book.calls(), expected[..turn]);
            assert_eq!(got[0].exploited, (turn > 1).then_some(false), "{turn}");
            assert_eq!(got[0].dates.is_some(), turn > 2, "{turn}");
            let last = if turn > 3 {
                Malice::Malicious
            } else {
                Malice::Unread
            };
            assert_eq!(got[0].malice_of("1.4.0"), last, "{turn}");
        }
    }

    #[test]
    fn nothing_to_ask_gives_nothing() {
        let book = Book::new();
        assert_eq!(book.gather(&[], &|| false), []);
        assert!(book.calls().is_empty());
    }
}
