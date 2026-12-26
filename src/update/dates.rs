//! 나온 날 목록의 조회입니다(설계 6.4). 캐시를 읽지도 쓰지도 않고 늘 새로 묻고,
//! 응답 크기에 윗값을 둡니다. 같은 곳은 한 번만 묻고 처음의 답(실패도)을 기억합니다.

use crate::lookup::registry::release_login;
use crate::lookup::{GITHUB, NPM};
use crate::net::Net;
use crate::net::http::Login;
use crate::rules::program::ProgramSource;
use crate::update::version::{
    Candidate, Exact3, Optional, Unparsed, github_candidates, npm_candidates, npm_optional,
};

/// GitHub 릴리스 목록 응답의 윗값(4 MiB).
pub const GITHUB_CAP: usize = 4 << 20;
/// npm 꾸러미 문서 응답의 윗값(32 MiB).
pub const NPM_CAP: usize = 32 << 20;

/// 나온 날 목록을 얻지 못한 까닭.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatesProblem {
    /// 그 물음이 끝에 쓴 한도 열쇠가 막혔다(이번에 받았거나 기억한 다시 찰 때가 아직).
    Limited,
    /// 그 밖의 모든 실패(오프라인, 연결 오류, 응답 오류, 404, 너무 큼, 풀지 못한 몸, 묻지 않는 출처).
    Failed,
}

type Answer = Result<Vec<Candidate>, DatesProblem>;

/// npm 레지스트리에서 꾸러미 문서 하나의 주소. scope의 `/`는 `%2F`로 적는다.
pub fn npm_url(base: &str, package: &str) -> String {
    format!("{base}/{}", package.replacen('/', "%2F", 1))
}

/// 한 부름 동안의 조회. 물어본 곳과 그 답을 기억한다.
pub struct Dates<'n, 'a> {
    net: &'n mut Net<'a>,
    // ProgramSource에 Hash가 없어 목록으로 둔다.
    asked: Vec<(ProgramSource, Answer)>,
    // 후보를 푼 npm 문서에서 함께 읽은 버전마다의 선택 꾸러미.
    optional: Vec<(ProgramSource, Vec<(Exact3, Optional)>)>,
}

impl<'n, 'a> Dates<'n, 'a> {
    pub fn new(net: &'n mut Net<'a>) -> Self {
        Dates {
            net,
            asked: Vec::new(),
            optional: Vec::new(),
        }
    }

    /// 그 읽는 곳의 후보를 새로 읽는다. 같은 곳은 두 번째부터 묻지 않고 처음의 답을 돌려준다.
    pub fn of(&mut self, source: &ProgramSource) -> Answer {
        if let Some((_, answer)) = self.asked.iter().find(|(s, _)| s == source) {
            return answer.clone();
        }
        let answer = self.ask(source);
        self.asked.push((source.clone(), answer.clone()));
        answer
    }

    /// 이 부름에서 이미 읽은 그 곳의 문서로 답한다. 새로 묻지 않는다. 모르면 Optional::Unread.
    pub fn optional_of(&self, source: &ProgramSource, version: Exact3) -> Optional {
        self.optional
            .iter()
            .find(|(s, _)| s == source)
            .and_then(|(_, table)| table.iter().find(|(have, _)| *have == version))
            .map_or(Optional::Unread, |(_, optional)| optional.clone())
    }

    fn ask(&mut self, source: &ProgramSource) -> Answer {
        type Parse = fn(&str) -> Result<Vec<Candidate>, Unparsed>;
        let (login, name, url, cap, parse): (Login, &str, String, usize, Parse) = match source {
            ProgramSource::GithubRelease(repo) => (
                release_login(repo),
                GITHUB,
                format!(
                    "{}/repos/{repo}/releases?per_page=30",
                    self.net.sources.github_api
                ),
                GITHUB_CAP,
                github_candidates,
            ),
            ProgramSource::Npm(package) => (
                Login::Never,
                NPM,
                npm_url(&self.net.sources.npm, package),
                NPM_CAP,
                npm_candidates,
            ),
            ProgramSource::EndOfLife(_) | ProgramSource::Unknown => {
                return Err(DatesProblem::Failed);
            }
        };
        match self.net.get_result_capped_with(login, name, &url, cap) {
            Ok(body) => {
                let candidates = parse(&body).map_err(|Unparsed| DatesProblem::Failed)?;
                if let ProgramSource::Npm(package) = source {
                    self.optional
                        .push((source.clone(), npm_optional(&body, package)));
                }
                Ok(candidates)
            }
            Err(_) if self.net.last_limited() => Err(DatesProblem::Limited),
            Err(_) => Err(DatesProblem::Failed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Sources;
    use crate::lookup::GITHUB_TOKEN;
    use crate::net::LOGIN_LIMIT;
    use crate::net::cache::Cache;
    use crate::net::http::Http;
    use crate::net::token::demo_token;
    use crate::update::version::{Alias, Own};
    use chrono::{DateTime, Utc};
    use mockito::Matcher;
    use std::path::Path;

    // Spot은 임시 캐시 폴더와 Http, npm과 github_api를 url로 둔 Sources를 지닌다.
    struct Spot {
        dir: tempfile::TempDir,
        http: Http,
        cache: Cache,
        sources: Sources,
    }

    fn spot(url: &str) -> Spot {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf(), t0());
        let sources = Sources {
            npm: url.to_string(),
            github_api: url.to_string(),
            ..Sources::default()
        };
        Spot {
            dir,
            http: Http::new().unwrap(),
            cache,
            sources,
        }
    }

    fn t0() -> DateTime<Utc> {
        "2026-12-18T03:04:05Z".parse().unwrap()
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

    fn gh(repo: &str) -> ProgramSource {
        ProgramSource::GithubRelease(repo.into())
    }

    macro_rules! dates {
        ($s:expr, $net:ident, $d:ident) => {
            let mut $net = Net::new(&$s.http, &$s.cache, &$s.sources, false, t0());
            let mut $d = Dates::new(&mut $net);
        };
    }

    #[test]
    fn github_asks_one_page_of_thirty() {
        let mut server = mockito::Server::new();
        let m = server
            .mock("GET", "/repos/demo-org/demo-tool/releases?per_page=30")
            .with_body("[]")
            .expect(1)
            .create();
        let s = spot(&server.url());
        dates!(s, net, d);
        assert_eq!(d.of(&gh("demo-org/demo-tool")), Ok(vec![]));
        m.assert();
    }

    #[test]
    fn npm_asks_the_whole_document_with_the_slash_escaped() {
        let mut server = mockito::Server::new();
        let m = server
            .mock("GET", "/@demo%2Fpkg")
            .with_body(r#"{"dist-tags":{"latest":"1.0.0"},"versions":{},"time":{}}"#)
            .expect(1)
            .create();
        let s = spot(&server.url());
        dates!(s, net, d);
        assert_eq!(d.of(&ProgramSource::Npm("@demo/pkg".into())), Ok(vec![]));
        m.assert();
    }

    #[test]
    fn npm_url_escapes_the_slash_of_a_scope() {
        let base = "https://demo.invalid";
        assert_eq!(npm_url(base, "demo-tool"), "https://demo.invalid/demo-tool");
        assert_eq!(
            npm_url(base, "@demo/tool-plat"),
            "https://demo.invalid/@demo%2Ftool-plat"
        );
    }

    #[test]
    fn the_same_source_is_asked_once_even_when_it_failed() {
        let mut server = mockito::Server::new();
        let m = server
            .mock("GET", "/repos/demo-org/demo-tool/releases?per_page=30")
            .with_status(500)
            .expect(1)
            .create();
        let s = spot(&server.url());
        dates!(s, net, d);
        assert_eq!(
            (
                d.of(&gh("demo-org/demo-tool")),
                d.of(&gh("demo-org/demo-tool"))
            ),
            (Err(DatesProblem::Failed), Err(DatesProblem::Failed))
        );
        m.assert();
    }

    #[test]
    fn a_limit_answer_and_a_remembered_limit_are_limited() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/repos/demo-org/a/releases?per_page=30")
            .with_status(429)
            .create();
        let s = spot(&server.url());
        {
            dates!(s, net, d);
            assert_eq!(d.of(&gh("demo-org/a")), Err(DatesProblem::Limited));
        }
        let quiet = server
            .mock("GET", "/repos/demo-org/b/releases?per_page=30")
            .with_body("[]")
            .expect(0)
            .create();
        let s = spot(&server.url());
        s.cache
            .put_limit(GITHUB, t0() + chrono::Duration::minutes(30))
            .unwrap();
        dates!(s, net, d);
        assert_eq!(d.of(&gh("demo-org/b")), Err(DatesProblem::Limited));
        quiet.assert();
    }

    #[test]
    fn a_failed_read_is_not_replaced_by_the_cache() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/repos/demo-org/demo-tool/releases?per_page=30")
            .with_status(500)
            .create();
        let s = spot(&server.url());
        let old = r#"[{"tag_name":"v9.9.9","prerelease":false,"draft":false,"published_at":"2026-01-01T00:00:00Z"}]"#;
        s.cache
            .put("github/repos/demo-org/demo-tool/releases", old)
            .unwrap();
        dates!(s, net, d);
        assert_eq!(d.of(&gh("demo-org/demo-tool")), Err(DatesProblem::Failed));
    }

    #[test]
    fn nothing_is_written_to_the_cache() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/repos/demo-org/demo-tool/releases?per_page=30")
            .with_body("[]")
            .create();
        let s = spot(&server.url());
        {
            dates!(s, net, d);
            assert_eq!(d.of(&gh("demo-org/demo-tool")), Ok(vec![]));
        }
        assert_eq!(files_under(s.dir.path()), 0);
    }

    #[test]
    fn too_large_unparsed_and_404_are_failed() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/repos/demo-org/big/releases?per_page=30")
            .with_body(format!("[{}]", " ".repeat(GITHUB_CAP)))
            .create();
        server
            .mock("GET", "/repos/demo-org/odd/releases?per_page=30")
            .with_body("{}")
            .create();
        server
            .mock("GET", "/repos/demo-org/gone/releases?per_page=30")
            .with_status(404)
            .create();
        let s = spot(&server.url());
        dates!(s, net, d);
        for repo in ["demo-org/big", "demo-org/odd", "demo-org/gone"] {
            assert_eq!(d.of(&gh(repo)), Err(DatesProblem::Failed), "{repo}");
        }
    }

    #[test]
    fn optional_of_answers_from_the_document_already_read() {
        let v = |text: &str| Exact3::parse(text).unwrap();
        let mut server = mockito::Server::new();
        let doc = serde_json::json!({
            "dist-tags": {"latest": "3.1.1"},
            "versions": {
                "3.1.0": {},
                "3.1.1": {"optionalDependencies": {"demo-dep": "1"}},
            },
            "time": {
                "3.1.0": "2026-12-01T00:00:00Z",
                "3.1.1": "2026-12-02T00:00:00Z",
            },
        })
        .to_string();
        let read = server
            .mock("GET", "/demo-tool")
            .with_body(&doc)
            .expect(1)
            .create();
        // 3.1.0의 선택 꾸러미가 자기 이름의 별칭 하나뿐인 문서
        let own_doc = serde_json::json!({
            "dist-tags": {"latest": "3.1.0"},
            "versions": {
                "3.1.0": {"optionalDependencies": {"demo-tool-plat": "npm:demo-tool@3.1.0-plat"}},
                "3.1.0-plat": {},
            },
            "time": {
                "3.1.0": "2026-12-01T00:00:00Z",
                "3.1.0-plat": "2026-12-01T01:00:00Z",
            },
        })
        .to_string();
        let mut own_server = mockito::Server::new();
        let own_read = own_server
            .mock("GET", "/demo-tool")
            .with_body(&own_doc)
            .expect(1)
            .create();
        let broken = server
            .mock("GET", "/demo-gone")
            .with_status(500)
            .expect(1)
            .create();
        // 200이고 3.1.0의 자리도 있지만 나온 때의 칸(time)이 없어 후보를 풀지 못하는 문서
        let odd = server
            .mock("GET", "/demo-odd")
            .with_body(r#"{"dist-tags":{"latest":"3.1.0"},"versions":{"3.1.0":{}}}"#)
            .expect(1)
            .create();
        let other = server.mock("GET", "/demo-other").expect(0).create();
        let s = spot(&server.url());
        dates!(s, net, d);
        let src = ProgramSource::Npm("demo-tool".into());
        // 묻기 전에는 모른다.
        assert_eq!(d.optional_of(&src, v("3.1.1")), Optional::Unread);
        let expected = Ok(vec![
            Candidate {
                version: v("3.1.0"),
                at: "2026-12-01T00:00:00Z".parse().unwrap(),
            },
            Candidate {
                version: v("3.1.1"),
                at: "2026-12-02T00:00:00Z".parse().unwrap(),
            },
        ]);
        assert_eq!(d.of(&src), expected);
        assert_eq!(d.optional_of(&src, v("3.1.0")), Optional::Absent);
        assert_eq!(d.optional_of(&src, v("3.1.1")), Optional::Present);
        assert_eq!(d.optional_of(&src, v("3.9.9")), Optional::Unread);
        assert_eq!(d.of(&src), expected);
        for unasked in [
            ProgramSource::Npm("demo-other".into()),
            gh("demo-org/demo-tool"),
        ] {
            assert_eq!(d.optional_of(&unasked, v("3.1.0")), Optional::Unread);
        }
        let gone = ProgramSource::Npm("demo-gone".into());
        assert_eq!(d.of(&gone), Err(DatesProblem::Failed));
        assert_eq!(d.optional_of(&gone, v("3.1.0")), Optional::Unread);
        // 후보를 풀지 못한 문서로는 선택 꾸러미가 없다고 답하지 않는다.
        let unparsed = ProgramSource::Npm("demo-odd".into());
        assert_eq!(d.of(&unparsed), Err(DatesProblem::Failed));
        assert_eq!(d.optional_of(&unparsed, v("3.1.0")), Optional::Unread);
        // 자기 것뿐이면 그 버전과 나온 때까지, 후보를 읽은 요청 한 번으로 답한다.
        let own_spot = spot(&own_server.url());
        dates!(own_spot, own_net, own_dates);
        assert_eq!(own_dates.of(&src).map(|list| list.len()), Ok(1));
        assert_eq!(
            own_dates.optional_of(&src, v("3.1.0")),
            Optional::Own(Own {
                aliases: vec![Alias {
                    version: "3.1.0-plat".into(),
                    at: Some("2026-12-01T01:00:00Z".parse().unwrap()),
                }],
                pieces: vec![],
            })
        );
        own_read.assert();
        read.assert();
        broken.assert();
        odd.assert();
        other.assert();
    }

    #[test]
    fn other_sources_are_never_asked() {
        let mut server = mockito::Server::new();
        let any = server.mock("GET", mockito::Matcher::Any).expect(0).create();
        let s = spot(&server.url());
        dates!(s, net, d);
        for source in [
            ProgramSource::EndOfLife("nodejs".into()),
            ProgramSource::Unknown,
        ] {
            assert_eq!(d.of(&source), Err(DatesProblem::Failed));
        }
        any.assert();
    }

    // spot과 같고 클라이언트만 토큰을 싣는다. 허용 주소는 모의 서버다.
    fn spot_with_token(url: &str) -> Spot {
        let http = Http::with_token_at(demo_token("demo-token-1"), url).unwrap();
        Spot { http, ..spot(url) }
    }

    fn bearer() -> Matcher {
        Matcher::Exact("Bearer demo-token-1".into())
    }

    // Authorization 머리가 header에 맞는 요청에만 (상태, 몸)으로 답한다.
    fn answer(
        server: &mut mockito::ServerGuard,
        header: Matcher,
        path: &str,
        (status, body): (usize, &str),
        hits: usize,
    ) -> mockito::Mock {
        let mock = server
            .mock("GET", path)
            .match_header("authorization", header);
        mock.with_status(status)
            .with_body(body)
            .expect(hits)
            .create()
    }

    #[test]
    fn the_release_list_carries_the_token_and_npm_does_not() {
        let mut server = mockito::Server::new();
        let doc = r#"{"dist-tags":{"latest":"1.0.0"},"versions":{},"time":{}}"#;
        let npm = answer(&mut server, Matcher::Missing, "/demo-pkg", (200, doc), 1);
        let list = answer(
            &mut server,
            bearer(),
            "/repos/demo-org/demo-tool/releases?per_page=30",
            (200, "[]"),
            1,
        );
        let s = spot_with_token(&server.url());
        dates!(s, net, d);
        assert_eq!(d.of(&ProgramSource::Npm("demo-pkg".into())), Ok(vec![]));
        assert_eq!(d.of(&gh("demo-org/demo-tool")), Ok(vec![]));
        npm.assert();
        list.assert();
        assert!(
            net.statuses
                .iter()
                .any(|s| s.source == GITHUB_TOKEN && s.ok),
            "{:?}",
            net.statuses
        );
    }

    // 이 길에는 이름 검사가 없어 지금처럼 묻는다. 주소를 풀면 점 토막이 없어진 경로가 된다.
    #[test]
    fn a_dotted_repo_name_is_asked_without_the_token() {
        for (repo, path) in [
            ("demo/..", "/repos/releases?per_page=30"),
            ("demo/.", "/repos/demo/releases?per_page=30"),
        ] {
            let mut server = mockito::Server::new();
            let plain = answer(&mut server, Matcher::Missing, path, (200, "[]"), 1);
            let s = spot_with_token(&server.url());
            dates!(s, net, d);
            assert_eq!(d.of(&gh(repo)), Ok(vec![]), "{repo}");
            plain.assert();
            assert!(
                net.statuses.iter().all(|s| s.source != GITHUB_TOKEN),
                "{repo}"
            );
        }
    }

    // (이름, 토큰이 있는가, 미리 막아 둔 한도 열쇠, 토큰을 실은 요청의 답, 로그인 없는 요청의 답, 까닭)
    // 답이 None인 요청은 한 번도 오지 않아야 하고, Some이면 꼭 한 번 와야 한다.
    type Case = (
        &'static str,
        bool,
        &'static [&'static str],
        Option<usize>,
        Option<usize>,
        DatesProblem,
    );

    #[test]
    fn the_reason_follows_the_limit_key_the_question_ended_with() {
        use DatesProblem::{Failed, Limited};
        let cases: [Case; 12] = [
            ("토큰, 500", true, &[], Some(500), None, Failed),
            (
                "토큰, github가 막힘, 500",
                true,
                &[GITHUB],
                Some(500),
                None,
                Failed,
            ),
            (
                "토큰, github-login이 막힘",
                true,
                &[LOGIN_LIMIT],
                None,
                None,
                Limited,
            ),
            ("토큰, 429", true, &[], Some(429), None, Limited),
            ("401 뒤 429", true, &[], Some(401), Some(429), Limited),
            ("401 뒤 500", true, &[], Some(401), Some(500), Failed),
            (
                "401, github가 막힘",
                true,
                &[GITHUB],
                Some(401),
                None,
                Limited,
            ),
            ("첫 403 뒤 429", true, &[], Some(403), Some(429), Limited),
            ("첫 403 뒤 403", true, &[], Some(403), Some(403), Failed),
            (
                "첫 403, github가 막힘",
                true,
                &[GITHUB],
                Some(403),
                None,
                Limited,
            ),
            (
                "토큰 없음, github-login이 막힘, 500",
                false,
                &[LOGIN_LIMIT],
                None,
                Some(500),
                Failed,
            ),
            (
                "토큰 없음, github가 막힘",
                false,
                &[GITHUB],
                None,
                None,
                Limited,
            ),
        ];
        let path = "/repos/demo-org/demo-tool/releases?per_page=30";
        for (name, has_token, blocked, with_login, without, expected) in cases {
            let mut server = mockito::Server::new();
            let hits = |answer: Option<usize>| usize::from(answer.is_some());
            let carried = answer(
                &mut server,
                bearer(),
                path,
                (with_login.unwrap_or(500), ""),
                hits(with_login),
            );
            let plain = answer(
                &mut server,
                Matcher::Missing,
                path,
                (without.unwrap_or(500), ""),
                hits(without),
            );
            let url = server.url();
            let s = if has_token {
                spot_with_token(&url)
            } else {
                spot(&url)
            };
            for key in blocked {
                s.cache
                    .put_limit(key, t0() + chrono::Duration::minutes(30))
                    .unwrap();
            }
            dates!(s, net, d);
            assert_eq!(d.of(&gh("demo-org/demo-tool")), Err(expected), "{name}");
            assert!(carried.matched(), "토큰을 실은 요청의 수: {name}");
            assert!(plain.matched(), "로그인 없는 요청의 수: {name}");
        }
    }

    // 한 부름 안에서 까닭이 앞 물음의 것과 섞이지 않는다.
    #[test]
    fn each_question_answers_with_its_own_limit() {
        let mut server = mockito::Server::new();
        let mocks = [
            answer(
                &mut server,
                bearer(),
                "/repos/demo-org/demo-a/releases?per_page=30",
                (429, ""),
                1,
            ),
            answer(&mut server, Matcher::Missing, "/demo-pkg", (500, ""), 1),
            answer(
                &mut server,
                Matcher::Missing,
                "/repos/demo-org/releases?per_page=30",
                (500, ""),
                1,
            ),
            server
                .mock("GET", "/repos/demo-org/demo-b/releases?per_page=30")
                .with_status(200)
                .with_body("[]")
                .expect(0)
                .create(),
        ];
        let s = spot_with_token(&server.url());
        dates!(s, net, d);
        assert_eq!(d.of(&gh("demo-org/demo-a")), Err(DatesProblem::Limited));
        assert_eq!(
            d.of(&ProgramSource::Npm("demo-pkg".into())),
            Err(DatesProblem::Failed)
        );
        // 토큰을 붙이지 않는 이름이라 막히지 않은 로그인 없는 열쇠로 묻는다.
        assert_eq!(d.of(&gh("demo-org/.")), Err(DatesProblem::Failed));
        assert_eq!(d.of(&gh("demo-org/demo-b")), Err(DatesProblem::Limited));
        for mock in &mocks {
            mock.assert();
        }
    }

    // 앞 물음의 401로 토큰을 버렸으면, 다음 물음의 한도는 로그인 없는 쪽의 것이다.
    #[test]
    fn after_a_401_the_next_question_hits_the_plain_limit() {
        let mut server = mockito::Server::new();
        let first = "/repos/demo-org/demo-a/releases?per_page=30";
        let second = "/repos/demo-org/demo-b/releases?per_page=30";
        let mocks = [
            answer(&mut server, bearer(), first, (401, ""), 1),
            answer(&mut server, Matcher::Missing, first, (200, "[]"), 1),
            answer(&mut server, bearer(), second, (200, "[]"), 0),
            server
                .mock("GET", second)
                .match_header("authorization", Matcher::Missing)
                .with_status(429)
                .with_header("retry-after", "1800")
                .expect(1)
                .create(),
        ];
        let s = spot_with_token(&server.url());
        dates!(s, net, d);
        assert_eq!(d.of(&gh("demo-org/demo-a")), Ok(vec![]));
        assert_eq!(d.of(&gh("demo-org/demo-b")), Err(DatesProblem::Limited));
        let token = net.statuses.iter().find(|s| s.source == GITHUB_TOKEN);
        assert_eq!(
            token.map(|s| (s.ok, s.error.as_deref())),
            Some((false, Some("토큰이 거절됨")))
        );
        let until = t0() + chrono::Duration::minutes(30);
        assert_eq!(
            (
                s.cache.limit_until(GITHUB),
                s.cache.limit_until(LOGIN_LIMIT)
            ),
            (Some(until), None)
        );
        for mock in &mocks {
            mock.assert();
        }
    }

    // 클라이언트의 허용 주소는 제품의 것이고, 설정의 github_api는 모의 서버다. test_origin을 부르지 않는다.
    #[test]
    fn another_github_api_is_asked_without_the_token_and_limited_under_github() {
        let mut server = mockito::Server::new();
        let path = "/repos/demo-org/demo-tool/releases?per_page=30";
        let carried = answer(&mut server, bearer(), path, (200, "[]"), 0);
        let plain = server
            .mock("GET", path)
            .match_header("authorization", Matcher::Missing)
            .with_status(429)
            .with_header("retry-after", "1800")
            .expect(1)
            .create();
        let http = Http::with_token(demo_token("demo-token-1")).unwrap();
        // 토큰을 든 클라이언트임을 본다(주소만 판정하고 보내지 않는다).
        assert!(http.carries(
            "https://api.github.com/repos/demo-org/demo-tool",
            crate::net::http::Login::Allowed
        ));
        let s = Spot {
            http,
            ..spot(&server.url())
        };
        dates!(s, net, d);
        assert_eq!(d.of(&gh("demo-org/demo-tool")), Err(DatesProblem::Limited));
        assert!(
            net.statuses.iter().all(|s| s.source != GITHUB_TOKEN),
            "{:?}",
            net.statuses
        );
        let until = t0() + chrono::Duration::minutes(30);
        assert_eq!(
            (
                s.cache.limit_until(GITHUB),
                s.cache.limit_until(LOGIN_LIMIT)
            ),
            (Some(until), None)
        );
        carried.assert();
        plain.assert();
    }
}
