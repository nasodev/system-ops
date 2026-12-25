//! 엄격한 조회(`lookup`)의 답을 순수한 고르기(`exception`)가 쓰는 사실로 바꿉니다(설계 4.2절과 4.3절).
//! 실행 하나에서 같은 열쇠와 KEV는 한 번만 묻고, 보안 조회 전체가 쓰는 시간에 위를 둡니다.
//! 묻지 못했거나 읽지 못한 것은 `Unread`나 `Ungraded`로 답해 예외가 닫히는 쪽으로 갑니다.
//! 조회 주소가 기본값인지는 모릅니다. 그 판단은 부르는 쪽이 합니다.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::collect::lockfile::PackageKey;
use crate::lookup::osv::{Strict, VulnSeverity, ask_strict};
use crate::lookup::priority::kev_strict;
use crate::net::Net;
use crate::rules::vuln::opens;
use crate::update::exception::Fact;
use crate::update::version::Exact3;

/// 실행 하나의 보안 조회 전체가 쓸 수 있는 시간. 조회 안에서 쓴 시간의 합이고, 그 사이의 올리기에 든 시간은 세지 않는다.
pub const CAP: Duration = Duration::from_secs(60);

/// 실행 하나의 보안 조회. 물은 열쇠와 답, KEV, 남은 시간을 쥔다.
pub struct Lookups<'n, 'a> {
    net: &'n mut Net<'a>,
    left: Duration,
    clock: fn() -> Instant,
    /// 바깥의 `None`은 아직 묻지 않음, 안의 `None`은 물었지만 받지 못함.
    kev: Option<Option<HashSet<String>>>,
    /// 이 실행에서 물은 열쇠의 답. 읽지 못한 것도 있다.
    answers: HashMap<PackageKey, Strict>,
}

impl<'n, 'a> Lookups<'n, 'a> {
    /// `cap`은 쓸 수 있는 시간, `clock`은 지금을 읽는 함수다(제품은 `Instant::now`).
    pub fn new(net: &'n mut Net<'a>, cap: Duration, clock: fn() -> Instant) -> Self {
        Lookups {
            net,
            left: cap,
            clock,
            kev: None,
            answers: HashMap::new(),
        }
    }

    /// `keys`와 같은 길이, 같은 차례로 답한다. `grade`가 참이면 등급까지 센다(KEV를 묻는다).
    pub fn facts(&mut self, keys: &[PackageKey], grade: bool) -> Vec<Fact<Exact3>> {
        self.ask(keys);
        let any_read = keys
            .iter()
            .any(|key| matches!(self.answers.get(key), Some(Strict::Read(_))));
        if grade && any_read && self.kev.is_none() {
            self.kev = self.timed(kev_strict);
        }
        let kev = if grade {
            self.kev.as_ref().and_then(Option::as_ref)
        } else {
            None
        };
        keys.iter()
            .map(|key| match self.answers.get(key) {
                Some(answer) => fact_of(answer, kev),
                // 시간이 없어 묻지 못한 열쇠
                None => Fact::Unread,
            })
            .collect()
    }

    /// 이 실행에서 아직 묻지 않은 열쇠만 한 번에 묻고 답을 기억한다.
    fn ask(&mut self, keys: &[PackageKey]) {
        let mut new: Vec<PackageKey> = Vec::new();
        for key in keys {
            if !self.answers.contains_key(key) && !new.contains(key) {
                new.push(key.clone());
            }
        }
        if new.is_empty() {
            return;
        }
        if let Some(answers) = self.timed(|net| ask_strict(net, &new)) {
            self.answers.extend(new.into_iter().zip(answers));
        }
    }

    /// 망에 나가는 구간 하나를 남은 시간 안에서 돌리고, 쓴 만큼 남은 시간에서 뺀다.
    /// 남은 시간이 없으면 돌리지 않고 `None`이다. 시계는 구간의 앞과 뒤에서 한 번씩만 읽는다.
    fn timed<T>(&mut self, ask: impl FnOnce(&mut Net) -> T) -> Option<T> {
        if self.left.is_zero() {
            return None;
        }
        let start = (self.clock)();
        self.net.deadline = Some(start + self.left);
        let answer = ask(self.net);
        let used = (self.clock)().saturating_duration_since(start);
        self.left = self.left.saturating_sub(used);
        Some(answer)
    }
}

/// 버전 하나의 사실. `kev`가 `None`이면(받지 못했거나 묻지 않음) 등급을 세지 않고 악성 여부만 답한다.
fn fact_of(answer: &Strict, kev: Option<&HashSet<String>>) -> Fact<Exact3> {
    let Strict::Read(groups) = answer else {
        return Fact::Unread;
    };
    let malicious = groups.iter().any(|group| !group.malicious.is_empty());
    let Some(kev) = kev else {
        return Fact::Ungraded { malicious };
    };
    Fact::Graded {
        malicious,
        fixes: groups
            .iter()
            .filter(|group| opens(group, kev))
            .map(|group| group.fixed.as_deref().and_then(Exact3::parse))
            .collect(),
        unknown: groups
            .iter()
            .any(|group| group.severity == VulnSeverity::Unknown),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use chrono::{TimeZone, Utc};
    use mockito::{Matcher, Mock, ServerGuard};
    use serde_json::json;

    use super::*;
    use crate::collect::lockfile::Ecosystem;
    use crate::config::Sources;
    use crate::lookup::osv::VulnGroup;
    use crate::net::cache::Cache;
    use crate::net::http::Http;

    fn v(text: &str) -> Exact3 {
        Exact3::parse(text).unwrap()
    }

    fn key(version: &str) -> PackageKey {
        PackageKey {
            ecosystem: Ecosystem::Npm,
            name: "demo-tool".into(),
            version: version.into(),
        }
    }

    // 번호 하나로 된 묶음. 악성 이름은 없다.
    fn group(id: &str, cves: &[&str], severity: VulnSeverity, fixed: Option<&str>) -> VulnGroup {
        VulnGroup {
            display_id: id.into(),
            ids: vec![id.into()],
            cves: cves.iter().map(|c| c.to_string()).collect(),
            malicious: vec![],
            severity,
            fixed: fixed.map(str::to_string),
        }
    }

    fn kev_of(cves: &[&str]) -> HashSet<String> {
        cves.iter().map(|c| c.to_string()).collect()
    }

    // OSV와 KEV와 EPSS가 모두 모의 서버 하나를 가리키는 Net의 재료
    struct Rig {
        _dir: tempfile::TempDir,
        cache: Cache,
        http: Http,
        sources: Sources,
    }

    impl Rig {
        fn new(server: &ServerGuard) -> Rig {
            let dir = tempfile::tempdir().unwrap();
            Rig {
                cache: Cache::new(dir.path().into(), t0()),
                _dir: dir,
                http: Http::new().unwrap(),
                sources: Sources {
                    osv: server.url(),
                    kev: format!("{}/kev.json", server.url()),
                    epss: format!("{}/epss", server.url()),
                    ..Sources::default()
                },
            }
        }

        fn net(&self) -> Net<'_> {
            Net::new(&self.http, &self.cache, &self.sources, false, t0())
        }
    }

    fn t0() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    const MODIFIED: &str = "2026-11-01T00:00:00.000000Z";

    // 버전마다 닿는 번호를 적은 묶음 답
    fn batch_body(per_version: &[&[&str]]) -> String {
        let results: Vec<_> = per_version
            .iter()
            .map(|ids| {
                let vulns: Vec<_> = ids
                    .iter()
                    .map(|id| json!({"id": id, "modified": MODIFIED}))
                    .collect();
                json!({"vulns": vulns})
            })
            .collect();
        json!({"results": results}).to_string()
    }

    // 바로 그 버전들만 묻는 묶음 물음. 하나라도 더 묻거나 덜 물으면 맞지 않는다.
    fn asks_exactly(versions: &[&str]) -> Matcher {
        let queries: Vec<_> = versions
            .iter()
            .map(|version| {
                json!({"package": {"name": "demo-tool", "ecosystem": "npm"}, "version": version})
            })
            .collect();
        Matcher::Json(json!({"queries": queries}))
    }

    fn mock_batch(server: &mut ServerGuard, asked: Matcher, per_version: &[&[&str]]) -> Mock {
        server
            .mock("POST", "/v1/querybatch")
            .match_body(asked)
            .with_body(batch_body(per_version))
    }

    fn mock_detail(server: &mut ServerGuard, id: &str, more: serde_json::Value) -> Mock {
        let mut detail = json!({"id": id, "modified": MODIFIED, "affected": [{
            "package": {"ecosystem": "npm", "name": "demo-tool"},
            "ranges": [{"type": "SEMVER", "events": [{"introduced": "0"}, {"fixed": "3.2.2"}]}]}]});
        for (key, value) in more.as_object().unwrap() {
            detail[key] = value.clone();
        }
        server
            .mock("GET", format!("/v1/vulns/{id}").as_str())
            .with_body(detail.to_string())
    }

    fn mock_kev(server: &mut ServerGuard) -> Mock {
        server
            .mock("GET", "/kev.json")
            .with_body(json!({"vulnerabilities": [{"cveID": "CVE-2099-0001"}]}).to_string())
    }

    fn mock_no_epss(server: &mut ServerGuard) -> Mock {
        server
            .mock("GET", Matcher::Regex("^/epss".into()))
            .expect(0)
            .create()
    }

    const CLEAN: Fact<Exact3> = Fact::Graded {
        malicious: false,
        fixes: vec![],
        unknown: false,
    };

    // 설계 4.2절의 "버전 하나의 사실", 줄마다.
    #[test]
    fn fact_of_turns_the_groups_into_what_the_choice_needs() {
        let kev = kev_of(&["CVE-2099-0001"]);
        let read = |groups: Vec<VulnGroup>| fact_of(&Strict::Read(groups), Some(&kev));
        // 권고 없음 → 깨끗
        assert_eq!(
            read(vec![]),
            Fact::Graded {
                malicious: false,
                fixes: vec![],
                unknown: false
            }
        );
        // 높음 → 그 권고의 고친 버전
        assert_eq!(
            read(vec![group(
                "GHSA-demo-0001",
                &[],
                VulnSeverity::High,
                Some("3.1.1")
            )]),
            Fact::Graded {
                malicious: false,
                fixes: vec![Some(v("3.1.1"))],
                unknown: false
            }
        );
        // 보통이지만 KEV에 있음(설계 5절의 2번) → 여는 등급
        assert_eq!(
            read(vec![group(
                "GHSA-demo-0002",
                &["CVE-2099-0001"],
                VulnSeverity::Moderate,
                Some("3.2.2")
            )]),
            Fact::Graded {
                malicious: false,
                fixes: vec![Some(v("3.2.2"))],
                unknown: false
            }
        );
        // 보통이고 KEV에 없음(9번) → 여는 등급이 아니다
        assert_eq!(
            read(vec![group(
                "GHSA-demo-0003",
                &["CVE-2099-0002"],
                VulnSeverity::Moderate,
                Some("3.1.1")
            )]),
            Fact::Graded {
                malicious: false,
                fixes: vec![],
                unknown: false
            }
        );
        // 심각도 모름 → 여는 까닭은 아니지만 후보를 버리게 하는 표시
        assert_eq!(
            read(vec![group(
                "GHSA-demo-0004",
                &[],
                VulnSeverity::Unknown,
                Some("3.1.1")
            )]),
            Fact::Graded {
                malicious: false,
                fixes: vec![],
                unknown: true
            }
        );
        // 고친 버전이 없거나 세 자리 숫자가 아니면 None이다(권고의 수만큼 줄이 있다)
        assert_eq!(
            read(vec![
                group("GHSA-demo-0005", &[], VulnSeverity::Critical, None),
                group(
                    "GHSA-demo-0006",
                    &[],
                    VulnSeverity::High,
                    Some("3.2.0-rc.1")
                ),
            ]),
            Fact::Graded {
                malicious: false,
                fixes: vec![None, None],
                unknown: false
            }
        );
        // 악성 기록
        let bad = VulnGroup {
            malicious: vec!["MAL-2099-0001".into()],
            ..group("MAL-2099-0001", &[], VulnSeverity::Unknown, None)
        };
        assert_eq!(
            read(vec![bad.clone()]),
            Fact::Graded {
                malicious: true,
                fixes: vec![],
                unknown: true
            }
        );
        // KEV가 없으면(받지 못했거나 묻지 않음) 등급을 세지 않는다. 악성 여부는 그대로 읽힌다.
        assert_eq!(
            fact_of(&Strict::Read(vec![bad]), None),
            Fact::Ungraded { malicious: true }
        );
        assert_eq!(
            fact_of(&Strict::Read(vec![]), None),
            Fact::Ungraded { malicious: false }
        );
        // 읽지 못한 답은 KEV가 있든 없든 읽지 못함이다
        assert_eq!(fact_of(&Strict::Unread, Some(&kev)), Fact::Unread);
        assert_eq!(fact_of(&Strict::Unread, None), Fact::Unread);
    }

    // 등급을 세지 않을 때는 KEV를 묻지 않고, EPSS는 어느 때도 묻지 않는다.
    #[test]
    fn facts_ask_the_kev_only_when_grading_and_never_the_epss() {
        let mut server = mockito::Server::new();
        let batch = mock_batch(&mut server, Matcher::Any, &[&[]])
            .expect(3)
            .create();
        let kev = mock_kev(&mut server).expect(1).create();
        let epss = mock_no_epss(&mut server);
        let rig = Rig::new(&server);
        let mut net = rig.net();
        let mut lookups = Lookups::new(&mut net, CAP, Instant::now);
        assert_eq!(
            lookups.facts(&[key("3.1.0")], false),
            [Fact::Ungraded { malicious: false }]
        );
        assert!(!kev.matched(), "등급을 세지 않는데 KEV를 물음");
        assert_eq!(lookups.facts(&[key("3.2.0")], true), [CLEAN]);
        assert!(kev.matched());
        assert_eq!(lookups.facts(&[key("3.2.2")], true), [CLEAN]);
        // KEV를 받아 둔 뒤에도 등급을 세지 말라면 세지 않는다.
        assert_eq!(
            lookups.facts(&[key("3.2.2")], false),
            [Fact::Ungraded { malicious: false }]
        );
        batch.assert();
        kev.assert();
        epss.assert();
    }

    // 받은 KEV가 등급에 쓰이고, 답은 물은 차례 그대로다(같은 열쇠가 두 번이어도 한 번만 묻는다).
    #[test]
    fn facts_grade_with_the_fetched_kev_in_the_asked_order() {
        let mut server = mockito::Server::new();
        let batch = mock_batch(
            &mut server,
            asks_exactly(&["3.2.2", "3.1.0"]),
            &[&[], &["GHSA-demo-0001"]],
        )
        .expect(1)
        .create();
        let detail = mock_detail(
            &mut server,
            "GHSA-demo-0001",
            json!({"aliases": ["CVE-2099-0001"], "database_specific": {"severity": "MODERATE"}}),
        )
        .expect(1)
        .create();
        let kev = mock_kev(&mut server).expect(1).create();
        let epss = mock_no_epss(&mut server);
        let rig = Rig::new(&server);
        let mut net = rig.net();
        let mut lookups = Lookups::new(&mut net, CAP, Instant::now);
        let open = Fact::Graded {
            malicious: false,
            fixes: vec![Some(v("3.2.2"))],
            unknown: false,
        };
        assert_eq!(
            lookups.facts(&[key("3.2.2"), key("3.1.0"), key("3.2.2")], true),
            [CLEAN, open, CLEAN]
        );
        assert_eq!(lookups.facts(&[], true), []);
        batch.assert();
        detail.assert();
        kev.assert();
        epss.assert();
    }

    // Review Focus 1: KEV만 받지 못함 → 등급 없는 사실. 실행 하나에 한 번만 묻는다.
    #[test]
    fn a_missing_kev_gives_ungraded_facts_and_is_asked_once() {
        let mut server = mockito::Server::new();
        let first = mock_batch(
            &mut server,
            asks_exactly(&["3.1.0", "3.2.0"]),
            &[&["MAL-2099-0001"], &[]],
        )
        .expect(1)
        .create();
        let second = mock_batch(&mut server, asks_exactly(&["3.2.2"]), &[&[]])
            .expect(1)
            .create();
        let detail = mock_detail(&mut server, "MAL-2099-0001", json!({}))
            .expect(1)
            .create();
        let kev = server
            .mock("GET", "/kev.json")
            .with_status(500)
            .expect(1)
            .create();
        let rig = Rig::new(&server);
        let mut net = rig.net();
        let mut lookups = Lookups::new(&mut net, CAP, Instant::now);
        assert_eq!(
            lookups.facts(&[key("3.1.0"), key("3.2.0")], true),
            [
                Fact::Ungraded { malicious: true },
                Fact::Ungraded { malicious: false }
            ]
        );
        assert_eq!(
            lookups.facts(&[key("3.2.2")], true),
            [Fact::Ungraded { malicious: false }]
        );
        for mock in [first, second, detail, kev] {
            mock.assert();
        }
    }

    #[test]
    fn the_same_key_is_asked_once_in_a_run_and_unread_is_remembered_too() {
        // 읽은 답을 기억하고, 섞인 물음에서는 새 것만 나간다.
        let mut server = mockito::Server::new();
        let old = mock_batch(&mut server, asks_exactly(&["3.1.0"]), &[&["MAL-2099-0001"]])
            .expect(1)
            .create();
        let new = mock_batch(&mut server, asks_exactly(&["3.2.0"]), &[&[]])
            .expect(1)
            .create();
        let detail = mock_detail(&mut server, "MAL-2099-0001", json!({}))
            .expect(1)
            .create();
        let rig = Rig::new(&server);
        let mut net = rig.net();
        let mut lookups = Lookups::new(&mut net, CAP, Instant::now);
        let bad = [Fact::Ungraded { malicious: true }];
        assert_eq!(lookups.facts(&[key("3.1.0")], false), bad);
        assert_eq!(lookups.facts(&[key("3.1.0")], false), bad);
        assert_eq!(
            lookups.facts(&[key("3.2.0"), key("3.1.0")], false),
            [
                Fact::Ungraded { malicious: false },
                Fact::Ungraded { malicious: true }
            ]
        );
        for mock in [old, new, detail] {
            mock.assert();
        }

        // 읽지 못한 답도 기억한다. 읽힌 것이 하나도 없으면 KEV는 묻지 않는다.
        let mut server = mockito::Server::new();
        let batch = server
            .mock("POST", "/v1/querybatch")
            .with_status(500)
            .expect(1)
            .create();
        let kev = mock_kev(&mut server).expect(0).create();
        let rig = Rig::new(&server);
        let mut net = rig.net();
        let mut lookups = Lookups::new(&mut net, CAP, Instant::now);
        assert_eq!(lookups.facts(&[key("3.1.0")], true), [Fact::Unread]);
        assert_eq!(lookups.facts(&[key("3.1.0")], true), [Fact::Unread]);
        batch.assert();
        kev.assert();
    }

    // 60초의 위: 남은 시간이 없으면 망에 나가지 않는다.
    #[test]
    fn nothing_is_asked_when_no_time_is_left() {
        let mut server = mockito::Server::new();
        let batch = mock_batch(&mut server, Matcher::Any, &[&[]])
            .expect(0)
            .create();
        let kev = mock_kev(&mut server).expect(0).create();
        let rig = Rig::new(&server);
        let mut net = rig.net();
        assert_eq!(
            Lookups::new(&mut net, Duration::ZERO, Instant::now).facts(&[key("3.1.0")], true),
            [Fact::Unread]
        );
        batch.assert();
        kev.assert();
    }

    // Review Focus 2: 조회 밖에서 흐른 시간은 세지 않는다. 읽을 때마다 정한 걸음만큼 흐르는 가짜 시계로 본다.
    thread_local! {
        static BASE: Cell<Instant> = Cell::new(Instant::now());
        static AT: Cell<Duration> = const { Cell::new(Duration::ZERO) };
        static STEP: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    }

    // 가짜 시계를 처음으로 돌리고 그 처음을 돌려준다. step은 한 번 읽을 때마다 흐르는 시간이다.
    // 시험끼리 시계를 나누어 쓰지 않게 시험마다 먼저 부른다.
    fn restart(step: Duration) -> Instant {
        let base = Instant::now();
        BASE.set(base);
        AT.set(Duration::ZERO);
        STEP.set(step);
        base
    }

    fn ticking() -> Instant {
        let now = AT.get();
        AT.set(now + STEP.get());
        BASE.get() + now
    }

    #[test]
    fn only_time_spent_inside_the_lookups_is_counted() {
        assert_eq!(CAP, Duration::from_secs(60));
        let mut server = mockito::Server::new();
        let batch = mock_batch(&mut server, Matcher::Any, &[&[]])
            .expect(3)
            .create();
        let rig = Rig::new(&server);
        let mut net = rig.net();
        let base = restart(Duration::from_secs(25));
        let mut lookups = Lookups::new(&mut net, CAP, ticking);
        let read = [Fact::Ungraded { malicious: false }];
        // 구간에서 25초를 씀(남은 35초)
        assert_eq!(lookups.facts(&[key("3.1.0")], false), read);
        // 조회 밖에서 20분이 흐른다.
        AT.set(AT.get() + Duration::from_secs(1200));
        assert_eq!(lookups.facts(&[key("3.1.1")], false), read); // 남은 10초
        assert_eq!(lookups.facts(&[key("3.1.2")], false), read); // 남은 0초
        assert_eq!(lookups.facts(&[key("3.1.3")], false), [Fact::Unread]);
        // 이미 읽어 둔 답은 시간이 없어도 그대로다.
        assert_eq!(lookups.facts(&[key("3.1.0")], false), read);
        batch.assert();
        // 마지막으로 나간 구간의 시한은 그 구간의 시작(1300초)에 그때 남은 10초를 더한 때다.
        assert_eq!(net.deadline, Some(base + Duration::from_secs(1310)));
    }

    // 묶음 물음이 남은 시간을 다 쓰면 KEV는 나가지 않고 받지 못한 것이 된다(등급이 없어 예외는 닫힌다).
    #[test]
    fn the_kev_is_not_asked_when_the_first_part_used_up_the_time() {
        let mut server = mockito::Server::new();
        let batch = mock_batch(&mut server, Matcher::Any, &[&[]])
            .expect(1)
            .create();
        let kev = mock_kev(&mut server).expect(0).create();
        let rig = Rig::new(&server);
        let mut net = rig.net();
        // Net은 시한을 실제 시계와 견준다. 위와 걸음을 한 시간으로 두어 시험이 느리게 돌아도 묶음 물음이 건너뛰어지지 않게 한다.
        let hour = Duration::from_secs(3600);
        restart(hour);
        let mut lookups = Lookups::new(&mut net, hour, ticking);
        assert_eq!(
            lookups.facts(&[key("3.1.0")], true),
            [Fact::Ungraded { malicious: false }]
        );
        batch.assert();
        kev.assert();
    }
}
