//! 엄격한 조회(`lookup`)의 답을 순수한 고르기(`exception`)가 쓰는 사실로 바꿉니다(설계 4.2절과 4.3절).
//! 실행 하나에서 같은 열쇠와 KEV는 한 번만 묻고, 보안 조회 전체가 쓰는 시간에 위를 둡니다.
//! 묻지 못했거나 읽지 못한 것은 `Unread`나 `Ungraded`로 답해 예외가 닫히는 쪽으로 갑니다.
//! 조각의 문서도 같은 시간 안에서 받습니다.
//! 조회 주소가 기본값인지는 모릅니다. 그 판단은 부르는 쪽이 합니다.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use crate::collect::lockfile::PackageKey;
use crate::lookup::NPM;
use crate::lookup::osv::{Strict, VulnSeverity, ask_strict};
use crate::lookup::priority::kev_strict;
use crate::net::Net;
use crate::net::http::Login;
use crate::rules::vuln::opens;
use crate::update::dates::{NPM_CAP, npm_url};
use crate::update::exception::Fact;
use crate::update::version::{Exact3, npm_ready_at};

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
    /// 이 실행에서 물은 조각의 버전이 올라온 때. `None`은 물었지만 읽지 못함.
    pieces: BTreeMap<(String, Exact3), Option<DateTime<Utc>>>,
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
            pieces: BTreeMap::new(),
        }
    }

    /// `keys`와 같은 길이, 같은 차례로 답한다. `grade`가 참이면 등급까지 센다(KEV를 묻는다).
    pub fn facts(&mut self, keys: &[PackageKey], grade: bool) -> Vec<Fact<Exact3>> {
        self.ask(keys);
        let any_read = keys
            .iter()
            .any(|key| matches!(self.answers.get(key), Some(Strict::Read(_))));
        if grade && any_read {
            self.ask_kev();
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

    /// 깔린 버전의 취약점 가운데 KEV(악용이 확인된 목록)에 오른 것이 있는가. 그 버전의 권고와 KEV를 둘 다 읽었을 때만 `Some`이다.
    /// 읽힌 권고가 하나도 없으면 KEV를 묻지 않고 `None`이다: 점검은 취약점이 있다고 했는데 이 조회에는 없으므로 "아님"이라고 말할 수 없다.
    pub fn exploited(&mut self, installed: &PackageKey) -> Option<bool> {
        self.ask(std::slice::from_ref(installed));
        let known = matches!(
            self.answers.get(installed),
            Some(Strict::Read(groups)) if !groups.is_empty()
        );
        if !known {
            return None;
        }
        self.ask_kev();
        let Some(Strict::Read(groups)) = self.answers.get(installed) else {
            return None;
        };
        let kev = self.kev.as_ref()?.as_ref()?;
        let mut cves = groups.iter().flat_map(|group| &group.cves);
        Some(cves.any(|cve| kev.contains(cve)))
    }

    /// 읽지 못한 답만 잊는다. 다음에 그 열쇠를 물으면 다시 묻는다(남은 시간은 그대로다). 읽은 답은 남는다.
    /// 여러 항목을 한 묶음으로 물은 뒤에 부른다: 한 항목의 답이 잘리면 묶음 전체가 읽지 못함이 되기 때문이다.
    pub fn forget_unread(&mut self) {
        self.answers
            .retain(|_, answer| matches!(answer, Strict::Read(_)));
    }

    /// 조각 하나의 문서를 이번 실행에서 받아 그 버전이 올라온 때를 답한다. 읽지 못했거나 시간이 없으면 None이다.
    /// 그때가 앞날인지는 보지 않는다. 비공개 이름과 레지스트리 주소는 부르는 쪽이 먼저 본다.
    pub fn piece_ready_at(&mut self, name: &str, version: Exact3) -> Option<DateTime<Utc>> {
        let asked = (name.to_string(), version);
        if let Some(answer) = self.pieces.get(&asked) {
            return *answer;
        }
        // 시간이 없어 묻지 못한 것은 여기서 끝나 기억에 남지 않는다.
        let answer = self.timed(|net| {
            let url = npm_url(&net.sources.npm, name);
            let body = net.get_result_capped_with(Login::Never, NPM, &url, NPM_CAP);
            body.ok().and_then(|body| npm_ready_at(&body, version))
        })?;
        self.pieces.insert(asked, answer);
        answer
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

    /// KEV를 이 실행에서 아직 묻지 않았으면 묻고 답을 기억한다. 시간이 없어 묻지 못한 것은 기억하지 않는다.
    fn ask_kev(&mut self) {
        if self.kev.is_none() {
            self.kev = self.timed(kev_strict);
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
    use std::path::Path;

    use chrono::{DateTime, TimeZone, Utc};
    use mockito::{Matcher, Mock, ServerGuard};
    use serde_json::json;

    use super::*;
    use crate::collect::lockfile::Ecosystem;
    use crate::config::Sources;
    use crate::lookup::osv::VulnGroup;
    use crate::net::cache::Cache;
    use crate::net::http::Http;
    use crate::net::token::demo_token;
    use crate::rules::program::ProgramSource;
    use crate::update::dates::{Dates, DatesProblem};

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

    // OSV와 KEV와 EPSS와 npm이 모두 모의 서버 하나를 가리키는 Net의 재료
    struct Rig {
        dir: tempfile::TempDir,
        cache: Cache,
        http: Http,
        sources: Sources,
    }

    impl Rig {
        fn new(server: &ServerGuard) -> Rig {
            let dir = tempfile::tempdir().unwrap();
            Rig {
                cache: Cache::new(dir.path().into(), t0()),
                dir,
                http: Http::new().unwrap(),
                sources: Sources {
                    npm: server.url(),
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

    fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    // 그 아래 보통 파일의 수
    fn files_under(dir: &Path) -> usize {
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                count += files_under(&entry.path());
            } else if kind.is_file() {
                count += 1;
            }
        }
        count
    }

    const PIECE: &str = "@demo/tool-plat";
    const PIECE_PATH: &str = "/@demo%2Ftool-plat";
    const PIECE_AT: &str = "2026-11-02T23:00:00Z";

    // 3.1.1이 그때 올라온 조각의 문서
    fn piece_doc(at: &str) -> String {
        json!({"versions": {"3.1.1": {}}, "time": {"3.1.1": at}}).to_string()
    }

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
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

    // 악용 여부는 깔린 버전의 권고와 KEV를 둘 다 읽었을 때만 답한다. 읽지 못한 것은 어떤 때도 "아님"이 되지 않는다.
    #[test]
    fn exploited_is_false_only_when_both_were_read() {
        let listed = || json!({"aliases": ["CVE-2099-0001"]});
        let other = || json!({"aliases": ["CVE-2099-0002"]});
        // (이름, 깔린 버전에 닿는 권고와 그 상세(None이면 500), KEV를 읽음, 쓸 시간, KEV를 묻는 횟수, 답)
        type Advisories = Vec<(&'static str, Option<serde_json::Value>)>;
        type Case = (
            &'static str,
            Advisories,
            bool,
            Duration,
            usize,
            Option<bool>,
        );
        let cases: Vec<Case> = vec![
            (
                "목록에 있음",
                vec![
                    ("GHSA-demo-0001", Some(other())),
                    ("GHSA-demo-0002", Some(listed())),
                ],
                true,
                CAP,
                1,
                Some(true),
            ),
            (
                "목록에 없음",
                vec![("GHSA-demo-0001", Some(other()))],
                true,
                CAP,
                1,
                Some(false),
            ),
            (
                "KEV를 받지 못함",
                vec![("GHSA-demo-0001", Some(other()))],
                false,
                CAP,
                1,
                None,
            ),
            (
                "권고 하나를 읽지 못함",
                vec![("GHSA-demo-0001", Some(listed())), ("GHSA-demo-0002", None)],
                true,
                CAP,
                0,
                None,
            ),
            ("묶음이 빔", vec![], true, CAP, 0, None),
            (
                "남은 시간이 없음",
                vec![("GHSA-demo-0001", Some(listed()))],
                true,
                Duration::ZERO,
                0,
                None,
            ),
        ];
        for (name, advisories, kev_read, cap, kev_times, expected) in cases {
            let mut server = mockito::Server::new();
            let ids: Vec<&str> = advisories.iter().map(|(id, _)| *id).collect();
            let batch = mock_batch(&mut server, asks_exactly(&["3.1.0"]), &[&ids])
                .expect(usize::from(!cap.is_zero()))
                .create();
            let mut details = Vec::new();
            for (id, more) in advisories {
                let mock = mock_detail(&mut server, id, more.clone().unwrap_or(json!({})));
                let status = if more.is_some() { 200 } else { 500 };
                details.push(mock.with_status(status).create());
            }
            let kev = mock_kev(&mut server)
                .with_status(if kev_read { 200 } else { 500 })
                .expect(kev_times)
                .create();
            let epss = mock_no_epss(&mut server);
            let rig = Rig::new(&server);
            let mut net = rig.net();
            let mut lookups = Lookups::new(&mut net, cap, Instant::now);
            assert_eq!(lookups.exploited(&key("3.1.0")), expected, "{name}");
            for mock in [batch, kev, epss] {
                assert!(mock.matched(), "{name}");
            }
        }
    }

    // 악용 여부는 악성 여부를 물을 때의 답과 KEV를 함께 쓴다. 같은 열쇠와 KEV를 다시 묻지 않는다.
    #[test]
    fn exploited_shares_the_answers_and_the_kev_with_the_facts() {
        let mut server = mockito::Server::new();
        let batch = mock_batch(
            &mut server,
            asks_exactly(&["3.1.0"]),
            &[&["GHSA-demo-0001"]],
        )
        .expect(1)
        .create();
        let detail = mock_detail(
            &mut server,
            "GHSA-demo-0001",
            json!({"aliases": ["CVE-2099-0001"]}),
        )
        .expect(1)
        .create();
        let kev = mock_kev(&mut server).expect(1).create();
        let rig = Rig::new(&server);
        let mut net = rig.net();
        let mut lookups = Lookups::new(&mut net, CAP, Instant::now);
        assert_eq!(
            lookups.facts(&[key("3.1.0")], false),
            [Fact::Ungraded { malicious: false }]
        );
        assert!(!kev.matched());
        for _ in 0..2 {
            assert_eq!(lookups.exploited(&key("3.1.0")), Some(true));
        }
        assert!(matches!(
            lookups.facts(&[key("3.1.0")], true)[..],
            [Fact::Graded { .. }]
        ));
        for mock in [batch, detail, kev] {
            mock.assert();
        }
    }

    // 권고를 읽느라 시간을 다 쓰면 KEV는 나가지 않고, 읽은 권고가 있어도 악용 여부는 모름이다(걸음이 한 시간인 까닭은 아래의 시험과 같다).
    #[test]
    fn exploited_is_unknown_when_the_advisories_used_up_the_time() {
        let mut server = mockito::Server::new();
        let batch = mock_batch(
            &mut server,
            asks_exactly(&["3.1.0"]),
            &[&["GHSA-demo-0001"]],
        )
        .expect(1)
        .create();
        let detail = mock_detail(
            &mut server,
            "GHSA-demo-0001",
            json!({"aliases": ["CVE-2099-0001"]}),
        )
        .expect(1)
        .create();
        let kev = mock_kev(&mut server).expect(0).create();
        let rig = Rig::new(&server);
        let mut net = rig.net();
        let hour = Duration::from_secs(3600);
        restart(hour);
        let mut lookups = Lookups::new(&mut net, hour, ticking);
        assert_eq!(lookups.exploited(&key("3.1.0")), None);
        for mock in [batch, detail, kev] {
            mock.assert();
        }
    }

    // 다른 열쇠의 답이 잘려 묶음 전체를 읽지 못한 뒤에도, 잊고 나면 자기 열쇠만 묻는 물음은 처음 묻는 것과 같은 등급의 답을 받는다.
    #[test]
    fn a_forgotten_unread_is_asked_again_and_a_read_answer_is_not() {
        let mut server = mockito::Server::new();
        let read = mock_batch(&mut server, asks_exactly(&["3.2.2"]), &[&[]])
            .expect(1)
            .create();
        let cut = server
            .mock("POST", "/v1/querybatch")
            .match_body(asks_exactly(&["3.1.0", "9.9.9"]))
            .with_body(r#"{"results":[{},{"next_page_token":"demo-next"}]}"#)
            .expect(1)
            .create();
        let alone = mock_batch(
            &mut server,
            asks_exactly(&["3.1.0"]),
            &[&["GHSA-demo-0001"]],
        )
        .expect(1)
        .create();
        let detail = mock_detail(
            &mut server,
            "GHSA-demo-0001",
            json!({"database_specific": {"severity": "HIGH"}}),
        )
        .expect(1)
        .create();
        let kev = mock_kev(&mut server).expect(1).create();
        let rig = Rig::new(&server);
        let mut net = rig.net();
        let mut lookups = Lookups::new(&mut net, CAP, Instant::now);
        lookups.facts(&[key("3.2.2")], false);
        let together = [key("3.1.0"), key("9.9.9")];
        for _ in 0..2 {
            assert_eq!(
                lookups.facts(&together, false),
                [Fact::Unread, Fact::Unread]
            );
        }
        lookups.forget_unread();
        let open = Fact::Graded {
            malicious: false,
            fixes: vec![Some(v("3.2.2"))],
            unknown: false,
        };
        assert_eq!(
            lookups.facts(&[key("3.2.2"), key("3.1.0")], true),
            [CLEAN, open]
        );
        for mock in [read, cut, alone, detail, kev] {
            mock.assert();
        }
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

    // 토큰을 쥔 클라이언트로도 인증 없이 한 번만 묻고, 캐시 폴더에는 아무것도 남기지 않는다.
    #[test]
    fn a_piece_is_asked_once_without_a_login_or_a_cache() {
        let mut server = mockito::Server::new();
        let piece = server
            .mock("GET", PIECE_PATH)
            .match_header("authorization", Matcher::Missing)
            .with_body(piece_doc(PIECE_AT))
            .expect(1)
            .create();
        let rig = Rig {
            http: Http::with_token_at(demo_token("demo-token-1"), &server.url()).unwrap(),
            ..Rig::new(&server)
        };
        let mut net = rig.net();
        let mut lookups = Lookups::new(&mut net, CAP, Instant::now);
        for _ in 0..2 {
            assert_eq!(
                lookups.piece_ready_at(PIECE, v("3.1.1")),
                Some(at(PIECE_AT))
            );
        }
        piece.assert();
        assert_eq!(files_under(rig.dir.path()), 0);
    }

    // 버전의 자리와 나온 때가 모두 있고 자기가 기대는 꾸러미가 없어야 한다. 읽지 못한 답도 기억한다.
    #[test]
    fn a_piece_is_ready_only_with_its_place_and_time() {
        let with = |meta: serde_json::Value| {
            json!({"versions": {"3.1.1": meta}, "time": {"3.1.1": PIECE_AT}}).to_string()
        };
        let future = "2099-01-01T00:00:00Z";
        let cases = [
            ("404", 404, piece_doc(PIECE_AT), None),
            ("500", 500, piece_doc(PIECE_AT), None),
            ("풀리지 않는 몸", 200, "{".to_string(), None),
            (
                "버전 없음",
                200,
                json!({"versions": {"3.1.0": {}}, "time": {"3.1.0": PIECE_AT}}).to_string(),
                None,
            ),
            (
                "versions에만 있음",
                200,
                json!({"versions": {"3.1.1": {}}, "time": {}}).to_string(),
                None,
            ),
            (
                "time에만 있음",
                200,
                json!({"versions": {}, "time": {"3.1.1": PIECE_AT}}).to_string(),
                None,
            ),
            (
                "자기 선택 꾸러미",
                200,
                with(json!({"optionalDependencies": {"demo-dep": "1"}})),
                None,
            ),
            (
                "자기 dependencies",
                200,
                with(json!({"dependencies": {"demo-dep": "1"}})),
                None,
            ),
            (
                "자기 peerDependencies",
                200,
                with(json!({"peerDependencies": {"demo-dep": "1"}})),
                None,
            ),
            // 지금과 견주는 것은 부르는 쪽이다.
            ("앞날의 때", 200, piece_doc(future), Some(at(future))),
        ];
        for (name, status, body, expected) in cases {
            let mut server = mockito::Server::new();
            let piece = server
                .mock("GET", PIECE_PATH)
                .with_status(status)
                .with_body(body)
                .expect(1)
                .create();
            let rig = Rig::new(&server);
            let mut net = rig.net();
            let mut lookups = Lookups::new(&mut net, CAP, Instant::now);
            for _ in 0..2 {
                assert_eq!(
                    lookups.piece_ready_at(PIECE, v("3.1.1")),
                    expected,
                    "{name}"
                );
            }
            assert!(piece.matched(), "요청이 한 번이 아님: {name}");
        }
    }

    // 조각도 같은 시간을 쓴다. 시간이 없으면 묻지 않고, 묻지 못한 것은 기억하지 않는다.
    #[test]
    fn no_piece_is_asked_when_the_time_is_gone() {
        let mut server = mockito::Server::new();
        let quiet = server.mock("GET", PIECE_PATH).expect(0).create();
        let rig = Rig::new(&server);
        let mut net = rig.net();
        let mut lookups = Lookups::new(&mut net, Duration::ZERO, Instant::now);
        assert_eq!(lookups.piece_ready_at(PIECE, v("3.1.1")), None);
        assert!(lookups.pieces.is_empty());
        quiet.assert();

        // 첫 조각이 위를 다 쓴다(걸음이 한 시간인 까닭은 위의 시험과 같다).
        let mut server = mockito::Server::new();
        let first = server
            .mock("GET", PIECE_PATH)
            .with_body(piece_doc(PIECE_AT))
            .expect(1)
            .create();
        let second = server.mock("GET", "/@demo%2Ftool-other").expect(0).create();
        let batch = mock_batch(&mut server, Matcher::Any, &[&[]])
            .expect(0)
            .create();
        let rig = Rig::new(&server);
        let mut net = rig.net();
        let hour = Duration::from_secs(3600);
        restart(hour);
        let mut lookups = Lookups::new(&mut net, hour, ticking);
        assert_eq!(
            lookups.piece_ready_at(PIECE, v("3.1.1")),
            Some(at(PIECE_AT))
        );
        assert_eq!(lookups.piece_ready_at("@demo/tool-other", v("3.1.1")), None);
        assert_eq!(lookups.facts(&[key("3.1.1")], false), [Fact::Unread]);
        // 이미 읽어 둔 답은 시간이 없어도 그대로다.
        assert_eq!(
            lookups.piece_ready_at(PIECE, v("3.1.1")),
            Some(at(PIECE_AT))
        );
        for mock in [first, second, batch] {
            mock.assert();
        }
    }

    // 보안 쪽의 연결이 실패해 그 Net에서 npm이 막혀도, 나온 날 쪽의 Net은 그대로 읽는다.
    // 연결 실패의 경우다. 요청 한도의 경우는 바로 아래 시험이 본다.
    #[test]
    fn a_failed_piece_does_not_stop_the_dates() {
        let mut server = mockito::Server::new();
        let doc = json!({
            "dist-tags": {"latest": "3.1.1"},
            "versions": {"3.1.1": {}},
            "time": {"3.1.1": PIECE_AT},
        });
        let read = server
            .mock("GET", "/demo-tool")
            .with_body(doc.to_string())
            .expect(1)
            .create();
        let rig = Rig::new(&server);
        let closed = Sources {
            npm: "http://127.0.0.1:9".into(),
            ..rig.sources.clone()
        };
        let mut vuln_net = Net::new(&rig.http, &rig.cache, &closed, false, t0());
        let mut lookups = Lookups::new(&mut vuln_net, CAP, Instant::now);
        assert_eq!(lookups.piece_ready_at(PIECE, v("3.1.1")), None);

        let mut dates_net = rig.net();
        let candidates = Dates::new(&mut dates_net)
            .of(&ProgramSource::Npm("demo-tool".into()))
            .unwrap();
        assert_eq!(
            candidates
                .iter()
                .map(|c| (c.version, c.at))
                .collect::<Vec<_>>(),
            [(v("3.1.1"), at(PIECE_AT))]
        );
        read.assert();
    }

    // 알려진 한계: 조각의 문서가 요청 한도로 답하며 다시 찰 때를 알려 주면, 같은 캐시 폴더를 쓰는 나온 날 쪽도 그때까지 묻지 않는다.
    // 같은 레지스트리의 진짜 한도라 고치지 않는 동작이다.
    #[test]
    fn a_limited_piece_also_limits_the_dates() {
        let mut server = mockito::Server::new();
        let piece = server
            .mock("GET", PIECE_PATH)
            .with_status(429)
            .with_header("retry-after", "1800")
            .expect(1)
            .create();
        let quiet = server.mock("GET", "/demo-tool").expect(0).create();
        let rig = Rig::new(&server);
        let mut vuln_net = rig.net();
        let mut lookups = Lookups::new(&mut vuln_net, CAP, Instant::now);
        assert_eq!(lookups.piece_ready_at(PIECE, v("3.1.1")), None);

        let mut dates_net = rig.net();
        assert_eq!(
            Dates::new(&mut dates_net).of(&ProgramSource::Npm("demo-tool".into())),
            Err(DatesProblem::Limited)
        );
        for mock in [piece, quiet] {
            mock.assert();
        }
    }

    // 별칭은 (P, V-<꼬리>), 조각은 (이름, V)로 묻고, 급한 취약점은 답에 실리지 않는다.
    #[test]
    fn own_packages_are_asked_verbatim_and_only_for_malice() {
        let mut server = mockito::Server::new();
        let own = |name: &str, version: &str| PackageKey {
            name: name.into(),
            version: version.into(),
            ..key("3.1.1")
        };
        let keys = [
            own("@demo/tool", "3.1.1-plat"),
            own("@demo/tool-plat", "3.1.1"),
        ];
        let asked = Matcher::Json(json!({"queries": [
            {"package": {"ecosystem": "npm", "name": "@demo/tool"}, "version": "3.1.1-plat"},
            {"package": {"ecosystem": "npm", "name": "@demo/tool-plat"}, "version": "3.1.1"},
        ]}));
        let batch = mock_batch(
            &mut server,
            asked,
            &[&["GHSA-demo-0001"], &["MAL-2099-0001"]],
        )
        .expect(1)
        .create();
        let affects = |name: &str| {
            json!([{
                "package": {"ecosystem": "npm", "name": name},
                "ranges": [{"type": "SEMVER", "events": [{"introduced": "0"}, {"fixed": "3.1.1"}]}]}])
        };
        let severe = mock_detail(
            &mut server,
            "GHSA-demo-0001",
            json!({"affected": affects("@demo/tool"), "database_specific": {"severity": "HIGH"}}),
        )
        .expect(1)
        .create();
        let bad = mock_detail(
            &mut server,
            "MAL-2099-0001",
            json!({"affected": affects("@demo/tool-plat")}),
        )
        .expect(1)
        .create();
        let kev = mock_kev(&mut server).expect(0).create();
        let rig = Rig::new(&server);
        let mut net = rig.net();
        let mut lookups = Lookups::new(&mut net, CAP, Instant::now);
        assert_eq!(
            lookups.facts(&keys, false),
            [
                Fact::Ungraded { malicious: false },
                Fact::Ungraded { malicious: true }
            ]
        );
        for mock in [batch, severe, bad, kev] {
            mock.assert();
        }
    }
}
