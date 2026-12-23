//! 나온 날 목록의 조회입니다(설계 6.4). 캐시를 읽지도 쓰지도 않고 늘 새로 묻고,
//! 응답 크기에 윗값을 둡니다. 같은 곳은 한 번만 묻고 처음의 답(실패도)을 기억합니다.

use crate::lookup::{GITHUB, NPM};
use crate::net::Net;
use crate::rules::program::ProgramSource;
use crate::update::version::{Candidate, Unparsed, github_candidates, npm_candidates};

/// GitHub 릴리스 목록 응답의 윗값(4 MiB).
pub const GITHUB_CAP: usize = 4 << 20;
/// npm 꾸러미 문서 응답의 윗값(32 MiB).
pub const NPM_CAP: usize = 32 << 20;

/// 나온 날 목록을 얻지 못한 까닭.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatesProblem {
    /// 그 출처가 요청 한도로 막혔다(이번에 받았거나 기억한 다시 찰 때가 아직).
    Limited,
    /// 그 밖의 모든 실패(오프라인, 연결 오류, 응답 오류, 404, 너무 큼, 풀지 못한 몸, 묻지 않는 출처).
    Failed,
}

type Answer = Result<Vec<Candidate>, DatesProblem>;

/// 한 부름 동안의 조회. 물어본 곳과 그 답을 기억한다.
pub struct Dates<'n, 'a> {
    net: &'n mut Net<'a>,
    // ProgramSource에 Hash가 없어 목록으로 둔다.
    asked: Vec<(ProgramSource, Answer)>,
}

impl<'n, 'a> Dates<'n, 'a> {
    pub fn new(net: &'n mut Net<'a>) -> Self {
        Dates {
            net,
            asked: Vec::new(),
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

    fn ask(&mut self, source: &ProgramSource) -> Answer {
        type Parse = fn(&str) -> Result<Vec<Candidate>, Unparsed>;
        let (name, url, cap, parse): (&str, String, usize, Parse) = match source {
            ProgramSource::GithubRelease(repo) => (
                GITHUB,
                format!(
                    "{}/repos/{repo}/releases?per_page=30",
                    self.net.sources.github_api
                ),
                GITHUB_CAP,
                github_candidates,
            ),
            ProgramSource::Npm(package) => (
                NPM,
                format!(
                    "{}/{}",
                    self.net.sources.npm,
                    package.replacen('/', "%2F", 1)
                ),
                NPM_CAP,
                npm_candidates,
            ),
            ProgramSource::EndOfLife(_) | ProgramSource::Unknown => {
                return Err(DatesProblem::Failed);
            }
        };
        match self.net.get_result_capped(name, &url, cap) {
            Ok(body) => parse(&body).map_err(|Unparsed| DatesProblem::Failed),
            Err(_) if self.net.is_limited(name) => Err(DatesProblem::Limited),
            Err(_) => Err(DatesProblem::Failed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Sources;
    use crate::net::cache::Cache;
    use crate::net::http::Http;
    use chrono::{DateTime, Utc};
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
}
