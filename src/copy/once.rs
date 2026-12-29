// 프로젝트 하나를 한 번 받아 옵니다. git이 찍은 글은 default_branch와 classify에만 넘기고 결과·오류·줄에 싣지 않습니다.
// 부르는 쪽이 점검 잠금을 쥡니다.

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};

use super::address::Address;
use super::env::{self, Call, Outer, Site};
use super::prepare::{self, Ready};
use super::reason::{self, Reason};
use super::run::{self, Budget, Ran};
use super::{place, status::Line};
use crate::collect::base::base_problem;

// 호출마다의 한도입니다(8.4). LOCAL은 네트워크로 가지 않는 init과 symbolic-ref의 것입니다(결정 12).
pub const LS_REMOTE: Duration = Duration::from_secs(30);
pub const FETCH: Duration = Duration::from_secs(300);
pub const LOCAL: Duration = Duration::from_secs(30);

// 받아 올 프로젝트 하나입니다. url은 설정에 적힌 주소 그대로이고, home은 열쇠의 `~/`를 푸는 홈입니다.
pub struct Job<'a> {
    // 절대 경로여야 하고, 부르는 쪽이 그렇게 만들어 넘깁니다(상대 경로면 git을 띄우는 폴더를 기준으로 읽힙니다).
    pub data_dir: &'a Path,
    pub home: &'a Path,
    pub name: &'a str,
    pub url: &'a str,
    pub key: Option<&'a str>,
    pub base: Option<&'a str>,
}

// 받아 오는 실행이 넘기는 부품입니다.
pub struct Tools<'a> {
    pub outer: &'a Outer,
    pub temp_home: &'a Path,
    pub budget: &'a Budget<'a>,
    pub grace: Duration,
    pub now: DateTime<Utc>,
    // 주소의 글을 주소로 바꿉니다. 제품은 address::parse입니다.
    pub resolve: &'a dyn Fn(&str) -> Option<Address>,
    // 띄우는 git의 인자를 봅니다. 제품은 아무것도 하지 않습니다.
    pub seen: &'a dyn Fn(&[OsString]),
    // 된 때를 비운 줄을 상태 파일에 쓰게 합니다. 주소도 비우되, 손질이 복사본을 지우는 때에 설정의 주소와 다른 주소는 복사본이
    // 지워질 때까지 줄에 남깁니다. 손질이 복사본을 지우기 바로 앞과, 받아 온 줄인데 .git이 없어 init을 하기 앞에 부릅니다(결정 35의 ③).
    pub save: &'a dyn Fn(&Line) -> anyhow::Result<()>,
    // 거짓이면 처음 받기를 하지 않습니다(agent wake, check --unattended). 한 번도 받아 온 적 없는 줄, 손질이 복사본을 지운 때,
    // 복사본에 .git이 없는 때에 first-sync로 멈춥니다.
    pub first_sync: bool,
}

// 한 번 받아 온 끝입니다. short는 받아 둔 가지의 끝 커밋의 앞 7자입니다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Fetched { branch: String, short: String },
    Unchanged { branch: String, short: String },
    Failed(Reason),
}

// 한 번 받아 오고 줄을 결정 20대로 고칩니다. 파일에 쓰는 것은 부르는 쪽이 합니다.
// 해 본 때(tried_at)는 건드리지 않습니다. 부르는 쪽이 Status::start로 적습니다.
pub fn sync_one(job: &Job, line: &mut Line, tools: &Tools) -> Outcome {
    match fetch_once(job, line, tools) {
        Ok(outcome) => {
            line.url = Some(job.url.to_string());
            line.ok_at = Some(tools.now);
            line.reason = None;
            line.git_failures = 0;
            outcome
        }
        Err(reason) => {
            line.reason = Some(reason);
            line.git_failures = match reason {
                Reason::Git => line.git_failures.saturating_add(1),
                _ => 0,
            };
            Outcome::Failed(reason)
        }
    }
}

// 맨 앞은 first-sync입니다: 사람 없는 실행에서 마지막으로 된 때가 없는 줄은 주소를 보기도 전에 그 낱말로 끝납니다.
// 그 뒤로 주소 → 열쇠 → 가지 이름의 검사 → 손질 → (ls-remote) → fetch → (symbolic-ref) → 끝 커밋입니다.
// 손질 앞의 넷은 git도 폴더도 만지지 않습니다.
fn fetch_once(job: &Job, line: &mut Line, tools: &Tools) -> Result<Outcome, Reason> {
    if !tools.first_sync && line.ok_at.is_none() {
        return Err(Reason::FirstSync);
    }
    let address = (tools.resolve)(job.url).ok_or(Reason::Address)?;
    let key = env::key_for(&address, job.key, job.home)?;
    if job.base.is_some_and(|base| base_problem(base).is_some()) {
        return Err(Reason::NoBranch);
    }
    if let Ready::Stop(reason) = prepare::prepare(job, &address, key.as_ref(), line, tools) {
        return Err(reason);
    }
    let copies = place::copies_dir(job.data_dir);
    let dir = place::copy_dir(job.data_dir, &place::folder_name(job.name));
    let site = Site {
        outer: tools.outer,
        temp_home: tools.temp_home,
        copies: &copies,
        address: &address,
        key: key.as_ref(),
    };
    let branch = match job.base {
        Some(base) => base.trim().to_string(),
        None => default_branch(&launch(&Call::LsRemote, LS_REMOTE, &dir, &site, tools)?.stdout)?,
    };
    let before = tip(&dir, &branch);
    launch(&Call::Fetch { branch: &branch }, FETCH, &dir, &site, tools)?;
    if job.base.is_none() {
        let head = Call::SymbolicRef { branch: &branch };
        launch(&head, LOCAL, &dir, &site, tools)?;
    }
    let after = tip(&dir, &branch).ok_or(Reason::Git)?;
    let short = after[..7].to_string();
    Ok(if before.as_ref() == Some(&after) {
        Outcome::Unchanged { branch, short }
    } else {
        Outcome::Fetched { branch, short }
    })
}

// git 한 번입니다. 이 파일과 prepare.rs가 8.3의 명령 넷을 띄우는 길은 이 함수뿐입니다. tip은 읽기만 하는 git을 따로 띄웁니다:
// 이 크레이트의 읽는 git 도우미를 거치고, 그 도우미의 한도(60초)를 따르며 몫에는 들지 않습니다.
// 남은 몫이 없으면 띄우지 않습니다. 시간을 넘긴 호출은 코드도 글도 보지 않습니다.
pub(super) fn launch(
    call: &Call,
    limit: Duration,
    dir: &Path,
    site: &Site,
    tools: &Tools,
) -> Result<Ran, Reason> {
    let allowed = tools.budget.allowed(limit).ok_or(Reason::Timeout)?;
    (tools.seen)(&env::args(call, dir));
    let ran = run::run(
        env::command(call, dir, site),
        allowed,
        tools.grace,
        tools.budget.clock,
    )
    .map_err(|_| Reason::Git)?;
    if ran.timed_out {
        return Err(Reason::Timeout);
    }
    if ran.code != Some(0) {
        return Err(reason::classify(&ran.stderr));
    }
    Ok(ran)
}

// 받아 둔 가지의 끝 커밋의 전체 해시입니다. 전송을 모두 막은 로컬 git으로 읽습니다.
fn tip(dir: &Path, branch: &str) -> Option<String> {
    let name = format!("refs/remotes/origin/{branch}^{{commit}}");
    let out = crate::exec::git(dir, &["rev-parse", "--verify", "--quiet", &name]).ok()?;
    let hash = out.stdout.trim();
    (out.ok && hash.len() >= 7 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hash.to_string())
}

// 명령 2의 답에서 `ref: refs/heads/<가지>\tHEAD` 줄의 가지입니다. 원격이 고른 글이라 줄을 다듬지 않고 읽고,
// 가지 이름 검사를 지나야 씁니다. 줄이 없거나 검사에 걸리면 NoBranch입니다.
pub fn default_branch(ls_remote_stdout: &str) -> Result<String, Reason> {
    ls_remote_stdout
        .split('\n')
        .find_map(|line| {
            line.strip_prefix("ref: refs/heads/")?
                .strip_suffix("\tHEAD")
        })
        .filter(|branch| branch.trim() == *branch && base_problem(branch).is_none())
        .map(String::from)
        .ok_or(Reason::NoBranch)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::copy::address;
    use crate::testutil::{commit_all, git_cmd, git_out};
    use std::os::unix::fs::PermissionsExt;
    use std::{cell::RefCell, path::PathBuf};
    pub(crate) const BLOG: &str = "git@example.com:demo/demo-blog.git";
    pub(crate) const NOW: &str = "2026-12-21T03:00:00Z";
    pub(crate) fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }
    // 아무것도 적히지 않은 줄입니다(해 본 때만 NOW).
    pub(crate) fn fresh(name: &str) -> Line {
        Line {
            name: name.into(),
            folder: place::folder_name(name),
            url: None,
            tried_at: at(NOW),
            ok_at: None,
            reason: None,
            git_failures: 0,
        }
    }
    pub(crate) fn names(dir: &Path) -> Vec<String> {
        let mut all: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        all.sort();
        all
    }
    // 저장소의 모든 ref의 이름입니다.
    pub(crate) fn refs(repo: &Path) -> Vec<String> {
        git_out(repo, &["for-each-ref", "--format=%(refname)"])
            .lines()
            .map(String::from)
            .collect()
    }
    // 임시 폴더(진짜 경로로 푼 것) 안의 맨몸 원격(가지 main에 커밋 하나), 커밋을 짓는 씨앗 저장소, 데이터 폴더, 홈, 임시 HOME입니다.
    pub(crate) struct Rig {
        _t: tempfile::TempDir,
        pub root: PathBuf,
        pub remote: PathBuf,
        pub seed: PathBuf,
        pub data: PathBuf,
        pub home: PathBuf,
        pub temp_home: PathBuf,
        pub outer: Outer,
        pub seen: RefCell<Vec<Vec<OsString>>>,
        pub saved: RefCell<Vec<(Line, bool)>>,
    } // saved: 손질이 지우기 앞에 쓰게 한 줄과, 그때 옛 복사본의 표시 파일(.git/marker)이 아직 있었는지
    pub(crate) fn rig() -> Rig {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        for dir in ["seed", "data", "home", "temp-home"] {
            std::fs::create_dir(root.join(dir)).unwrap();
        }
        git_cmd(&root, &["init", "-q", "--bare", "remote.git"]);
        git_cmd(&root.join("seed"), &["init", "-q"]);
        let r = Rig {
            remote: root.join("remote.git"),
            seed: root.join("seed"),
            data: root.join("data"),
            home: root.join("home"),
            temp_home: root.join("temp-home"),
            root,
            _t: t,
            outer: Outer {
                path: std::env::var_os("PATH"),
                proxies: Vec::new(),
            },
            seen: RefCell::new(Vec::new()),
            saved: RefCell::new(Vec::new()),
        };
        r.push_to("main", "a.txt", "one");
        r
    }
    impl Rig {
        // 씨앗에 커밋을 더해 원격의 그 가지로 밀고, 그 커밋의 앞 7자를 줍니다.
        pub(crate) fn push_to(&self, branch: &str, name: &str, body: &str) -> String {
            let full = commit_all(&self.seed, &[(name, body)]);
            git_cmd(
                &self.seed,
                &[
                    "push",
                    "-q",
                    self.remote.to_str().unwrap(),
                    &format!("HEAD:refs/heads/{branch}"),
                ],
            );
            full[..7].to_string()
        }
        pub(crate) fn remote_short(&self, branch: &str) -> String {
            git_out(
                &self.remote,
                &["rev-parse", &format!("refs/heads/{branch}")],
            )[..7]
                .to_string()
        }
        pub(crate) fn copy(&self, name: &str) -> PathBuf {
            place::copy_dir(&self.data, &place::folder_name(name))
        }
        pub(crate) fn job<'a>(&'a self, name: &'a str, base: Option<&'a str>) -> Job<'a> {
            Job {
                data_dir: &self.data,
                home: &self.home,
                name,
                url: BLOG,
                key: None,
                base,
            }
        }
        // 부품을 지어 넘깁니다. 띄운 git의 인자는 seen에 모입니다.
        pub(crate) fn with_tools<T>(
            &self,
            resolve: &dyn Fn(&str) -> Option<Address>,
            work: impl FnOnce(&Tools) -> T,
        ) -> T {
            let origin = std::time::Instant::now();
            let clock = move || origin.elapsed();
            let budget = Budget {
                clock: &clock,
                project_end: None,
                total_end: Duration::from_secs(900),
            };
            let seen = |args: &[OsString]| self.seen.borrow_mut().push(args.to_vec());
            let save = |line: &Line| -> anyhow::Result<()> {
                self.saved.borrow_mut().push((
                    line.clone(),
                    self.copy(&line.name).join(".git/marker").exists(),
                ));
                Ok(())
            };
            work(&Tools {
                outer: &self.outer,
                temp_home: &self.temp_home,
                budget: &budget,
                grace: Duration::from_secs(1),
                now: at(NOW),
                resolve,
                seen: &seen,
                save: &save,
                first_sync: true,
            })
        }
        pub(crate) fn sync_with(
            &self,
            job: &Job,
            line: &mut Line,
            resolve: &dyn Fn(&str) -> Option<Address>,
        ) -> Outcome {
            self.with_tools(resolve, |tools| sync_one(job, line, tools))
        }
        // 설정에 적힌 주소(BLOG)를 임시 원격의 로컬 주소로 풀어 한 번 받습니다.
        pub(crate) fn sync(&self, name: &str, base: Option<&str>, line: &mut Line) -> Outcome {
            self.sync_with(&self.job(name, base), line, &|_| {
                Some(Address::local(&self.remote))
            })
        }
        // 모인 인자를 비우고 하위 명령의 낱말만 줍니다(init은 맨 앞, 나머지는 -c 아홉 쌍과 -C <폴더>의 뒤).
        pub(crate) fn subcommands(&self) -> Vec<String> {
            self.seen
                .take()
                .iter()
                .map(|a| {
                    a[if a[0] == "init" { 0 } else { 20 }]
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        }
    }

    #[test]
    fn a_first_sync_makes_the_copy_and_fetches_the_branch() {
        let r = rig();
        let first = r.remote_short("main");
        r.push_to("release", "b.txt", "two"); // 원격에 가지가 둘이다
        let (mut line, copy) = (fresh("demo-blog"), r.copy("demo-blog"));
        assert_eq!(
            r.sync("demo-blog", Some("main"), &mut line),
            Outcome::Fetched {
                branch: "main".into(),
                short: first.clone()
            }
        );
        assert_eq!(
            (names(&copy), refs(&copy)),
            (
                vec![".git".to_string()],
                vec!["refs/remotes/origin/main".to_string()]
            )
        ); // .git 밖에 풀어 둔 파일이 없고 가지는 하나뿐이다
        assert!(git_out(&copy, &["rev-parse", "refs/remotes/origin/main"]).starts_with(&first));
        assert_eq!(
            std::fs::read_to_string(copy.join(".git/config")).unwrap(),
            prepare::copy_config(r.remote.to_str().unwrap())
        );
    }

    #[test]
    fn a_second_sync_without_new_commits_is_unchanged() {
        let r = rig();
        let (mut line, short) = (fresh("demo-blog"), r.remote_short("main"));
        assert_eq!(
            r.sync("demo-blog", None, &mut line),
            Outcome::Fetched {
                branch: "main".into(),
                short: short.clone()
            }
        );
        assert_eq!(short.len(), 7);
        for _ in 0..2 {
            assert_eq!(
                r.sync("demo-blog", None, &mut line),
                Outcome::Unchanged {
                    branch: "main".into(),
                    short: short.clone()
                }
            );
        }
    }

    #[test]
    fn a_new_remote_commit_is_fetched() {
        let r = rig();
        let mut line = fresh("demo-blog");
        r.sync("demo-blog", None, &mut line);
        let (old, new) = (r.remote_short("main"), r.push_to("main", "b.txt", "two"));
        assert_ne!(old, new);
        assert_eq!(
            r.sync("demo-blog", None, &mut line),
            Outcome::Fetched {
                branch: "main".into(),
                short: new.clone()
            }
        );
        assert_eq!(
            r.sync("demo-blog", None, &mut line),
            Outcome::Unchanged {
                branch: "main".into(),
                short: new
            }
        );
    }

    #[test]
    fn the_default_branch_comes_from_the_remote_and_origin_head_is_set() {
        let r = rig();
        let short = r.push_to("trunk", "b.txt", "two");
        git_cmd(&r.remote, &["symbolic-ref", "HEAD", "refs/heads/trunk"]); // 원격의 기본 가지는 trunk다
        let mut line = fresh("demo-blog");
        assert_eq!(
            r.sync("demo-blog", None, &mut line),
            Outcome::Fetched {
                branch: "trunk".into(),
                short
            }
        );
        assert_eq!(
            r.subcommands(),
            ["init", "ls-remote", "fetch", "symbolic-ref"]
        );
        assert_eq!(
            git_out(
                &r.copy("demo-blog"),
                &["symbolic-ref", "refs/remotes/origin/HEAD"]
            )
            .trim(),
            "refs/remotes/origin/trunk"
        );
        assert_eq!(
            refs(&r.copy("demo-blog")),
            ["refs/remotes/origin/HEAD", "refs/remotes/origin/trunk"]
        );
        // 원격의 기본 가지가 바뀌면(trunk → main) 다음 받기가 origin/HEAD를 새 가지로 옮긴다. 점검은 origin/HEAD가 가리키는 가지를 읽는다(8.5)
        git_cmd(&r.remote, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        assert_eq!(
            r.sync("demo-blog", None, &mut line),
            Outcome::Fetched {
                branch: "main".into(),
                short: r.remote_short("main")
            }
        );
        assert_eq!(r.subcommands(), ["ls-remote", "fetch", "symbolic-ref"]);
        assert_eq!(
            git_out(
                &r.copy("demo-blog"),
                &["symbolic-ref", "refs/remotes/origin/HEAD"]
            )
            .trim(),
            "refs/remotes/origin/main"
        );
        let mut line = fresh("demo-site"); // base가 있으면 명령 2와 4가 돌지 않는다
        assert!(matches!(
            r.sync("demo-site", Some("main"), &mut line),
            Outcome::Fetched { .. }
        ));
        assert_eq!(r.subcommands(), ["init", "fetch"]);
        assert_eq!(refs(&r.copy("demo-site")), ["refs/remotes/origin/main"]);
    }

    #[test]
    fn a_remote_branch_name_that_fails_the_check_is_no_branch() {
        assert_eq!(
            default_branch("ref: refs/heads/main\tHEAD\n0123abc\tHEAD\n"),
            Ok("main".to_string())
        );
        assert_eq!(
            default_branch("0123abc\tHEAD\nref: refs/heads/release/1.x\tHEAD\n"),
            Ok("release/1.x".to_string())
        );
        for bad in [
            "ref: refs/heads/-x\tHEAD\n",
            "ref: refs/heads/HEAD\tHEAD\n",
            "0123abc\tHEAD\n",
            "",
            "ref: refs/remotes/origin/main\tHEAD\n",
            "ref: refs/tags/demo\tHEAD\n",
            "ref: main\tHEAD\n",
            "ref: refs/heads/ main\tHEAD\n",
            "ref: refs/heads/a..b\tHEAD\n",
            "ref: refs/heads/\tHEAD\n",
            "ref: refs/heads/main HEAD\n",
            "ref: refs/heads/main\tHEAD2\n",
            " ref: refs/heads/main\tHEAD\n",
        ] {
            assert_eq!(default_branch(bad), Err(Reason::NoBranch), "{bad:?}");
        }
    }

    #[test]
    fn a_missing_base_branch_is_no_branch_and_the_fetched_branch_stays() {
        let r = rig();
        let (mut line, copy) = (fresh("demo-blog"), r.copy("demo-blog"));
        r.sync("demo-blog", Some("main"), &mut line);
        let tip = git_out(&copy, &["rev-parse", "refs/remotes/origin/main"]);
        assert_eq!(
            r.sync("demo-blog", Some("demo-none"), &mut line),
            Outcome::Failed(Reason::NoBranch)
        );
        assert_eq!(
            (
                git_out(&copy, &["rev-parse", "refs/remotes/origin/main"]),
                refs(&copy)
            ),
            (tip, vec!["refs/remotes/origin/main".to_string()])
        ); // 앞서 받아 둔 가지가 그대로 풀린다
        r.seen.borrow_mut().clear();
        for bad in ["-x", "HEAD", "a..b", ""] {
            assert_eq!(
                r.sync("demo-blog", Some(bad), &mut line),
                Outcome::Failed(Reason::NoBranch),
                "{bad:?}"
            );
        }
        assert!(r.seen.borrow().is_empty());
    } // 검사에 걸린 base로는 git을 띄우지 않는다

    #[test]
    fn only_the_four_commands_are_run() {
        let r = rig();
        let (mut line, copy) = (fresh("demo-blog"), r.copy("demo-blog"));
        let (main, head) = (
            Call::Fetch { branch: "main" },
            Call::SymbolicRef { branch: "main" },
        );
        r.sync("demo-blog", None, &mut line); // base 없이 처음: 넷 모두
        assert_eq!(
            r.seen.take(),
            [Call::Init, Call::LsRemote, main, head].map(|call| env::args(&call, &copy))
        );
        r.sync("demo-blog", None, &mut line); // 다시: init이 없다
        assert_eq!(
            r.seen.take(),
            [Call::LsRemote, main, head].map(|call| env::args(&call, &copy))
        );
        let (mut line, copy) = (fresh("demo-site"), r.copy("demo-site"));
        for want in [vec![Call::Init, main], vec![main]] {
            // base가 있으면 init(처음만)과 fetch뿐이다
            r.sync("demo-site", Some("main"), &mut line);
            assert_eq!(
                r.seen.take(),
                want.iter()
                    .map(|call| env::args(call, &copy))
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn the_line_is_updated_by_the_outcome() {
        let r = rig();
        let early = at("2026-12-21T02:59:00Z");
        let mut line = Line {
            tried_at: early,
            reason: Some(Reason::Timeout),
            git_failures: 1,
            ..fresh("demo-blog")
        };
        assert!(matches!(
            r.sync("demo-blog", Some("main"), &mut line),
            Outcome::Fetched { .. }
        ));
        let done = Line {
            tried_at: early,
            url: Some(BLOG.into()),
            ok_at: Some(at(NOW)),
            ..fresh("demo-blog")
        };
        assert_eq!(line, done); // 되면: url은 설정에 적힌 주소, ok_at은 받은 때, 까닭 없음, 횟수 0. tried_at은 건드리지 않는다
        std::fs::write(r.copy("demo-blog").join(".git/HEAD"), "broken\n").unwrap(); // 저장소가 아니게 깨뜨린다
        for count in 1..=2 {
            assert_eq!(
                r.sync("demo-blog", Some("main"), &mut line),
                Outcome::Failed(Reason::Git)
            );
            assert_eq!(
                line,
                Line {
                    reason: Some(Reason::Git),
                    git_failures: count,
                    ..done.clone()
                }
            );
        } // git이면 +1, url과 ok_at은 그대로
        assert_eq!(
            r.sync_with(&r.job("demo-blog", Some("main")), &mut line, &|_| None),
            Outcome::Failed(Reason::Address)
        );
        assert_eq!(
            line,
            Line {
                reason: Some(Reason::Address),
                ..done.clone()
            }
        );
    } // 다른 낱말이면 0

    #[test]
    fn a_bad_address_or_a_missing_key_runs_no_git() {
        let r = rig();
        let odd_home = r.root.join("demo home");
        let key = Some("~/.ssh/demo-blog-read"); // 그 열쇠 파일은 없다
        for (parsed, key, home, want) in [
            (false, None, r.home.as_path(), Reason::Address),
            (true, None, r.home.as_path(), Reason::NoKey),
            (true, key, r.home.as_path(), Reason::NoKey),
            (true, key, odd_home.as_path(), Reason::OddPath),
        ] {
            let (mut line, job) = (
                fresh("demo-blog"),
                Job {
                    key,
                    home,
                    ..r.job("demo-blog", None)
                },
            );
            let resolve = |text: &str| if parsed { address::parse(text) } else { None }; // 제품의 풀이(ssh 주소)이거나, 받지 않는 주소
            assert_eq!(
                r.sync_with(&job, &mut line, &resolve),
                Outcome::Failed(want)
            );
            assert_eq!(
                line,
                Line {
                    reason: Some(want),
                    ..fresh("demo-blog")
                }
            );
        }
        assert!(r.seen.borrow().is_empty() && !place::copies_dir(&r.data).exists());
    } // git을 하나도 띄우지 않았고 복사본 폴더도 생기지 않았다

    #[test]
    fn a_git_cut_at_the_end_of_the_budget_is_timeout_whatever_it_wrote() {
        let mut r = rig();
        let bin = r.root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let (fake, started) = (bin.join("git"), bin.join("git.started"));
        // PATH의 맨 앞에 놓는 가짜 git이다: 열쇠가 거절된 때의 글을 찍고, 찍었다는 표시를 남긴 뒤 3초쯤 자고 0으로 끝난다
        std::fs::write(
            &fake,
            "#!/bin/sh\necho 'Permission denied' >&2\n: > \"$0.started\"\nsleep 3\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut path = bin.into_os_string();
        if let Some(rest) = &r.outer.path {
            path.push(":");
            path.push(rest);
        }
        r.outer.path = Some(path);
        let (dir, copies, address) = (
            r.copy("demo-blog"),
            place::copies_dir(&r.data),
            Address::local(&r.remote),
        );
        std::fs::create_dir_all(&dir).unwrap();
        let site = Site {
            outer: &r.outer,
            temp_home: &r.temp_home,
            copies: &copies,
            address: &address,
            key: None,
        };
        // 시계는 값이다. 처음 두 번(몫에서 한도를 셈할 때와 띄운 바로 뒤의 시작 값)은 0초이고, 그 뒤로는 가짜 git이 글을 찍고 나면 25초다
        let asked = std::cell::Cell::new(0u32);
        let clock = || {
            asked.set(asked.get() + 1);
            if asked.get() > 2 && started.exists() {
                Duration::from_secs(25)
            } else {
                Duration::ZERO
            }
        };
        let budget = Budget {
            clock: &clock,
            project_end: Some(Duration::from_secs(20)),
            total_end: Duration::from_secs(120),
        };
        // 호출의 한도는 30초인데 프로젝트의 몫은 20초에 끝난다: 돌고 있는 git을 몫의 끝에 끊고, 끊긴 호출은 찍힌 글(denied로 읽힐 글)을 보지 않고 timeout이다
        assert_eq!(
            r.with_tools(&|_| None, |tools| {
                launch(
                    &Call::LsRemote,
                    LS_REMOTE,
                    &dir,
                    &site,
                    &Tools {
                        budget: &budget,
                        ..*tools
                    },
                )
                .map(|_| ())
            }),
            Err(Reason::Timeout)
        );
        assert!(started.exists()); // 띄우지 않고 낸 timeout이 아니다: 가짜 git이 돌아 글을 찍은 뒤에 끊겼다
    }
}
