// 반영된 커밋을 이 맥의 기준 가지와 견줍니다. 판정 가운데 git을 부르는 것은 여기뿐입니다.

use crate::collect::source::is_full_hash;
use crate::config::ProjectConfig;
use crate::deploy::commit::Commit;
use crate::exec::{self, CmdOutput, ExecError};
use crate::report::{
    CommitSource, CompareReason, CompareResult, DeployCompare, ProjectResult, SkipReason,
};
use std::path::Path;

// 견줄 프로젝트의 이 맥 쪽 모습입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalSide<'a> {
    // 폴더 없이 등록했고 이번 점검의 결과가 없는 프로젝트입니다.
    NoFolder,
    // 이번 점검이 그 프로젝트를 모으지 않았습니다.
    NotCollected,
    // 모았으나 점검하지 못했습니다.
    Skipped(SkipReason),
    // 폴더 그대로 읽었습니다. 기준 가지가 없습니다.
    FolderAsIs,
    // 기준 가지를 읽었습니다.
    Base(CompareBase<'a>),
}

// 이 맥이 읽은 기준 가지입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompareBase<'a> {
    // git -C 의 자리입니다.
    pub repo: &'a Path,
    // 기준 가지의 전체 커밋입니다.
    pub commit: &'a str,
    // 기준 가지 이름입니다. 없으면 빈 글입니다.
    pub branch: &'a str,
    // 그 짧은 커밋입니다. 없으면 빈 글입니다.
    pub short: &'a str,
}

impl<'a> LocalSide<'a> {
    // 등록 정보와 이번 점검의 결과(그 프로젝트를 모으지 않았으면 None)에서 이 맥 쪽 모습을 만듭니다.
    // 위에서부터 처음 맞는 것입니다: 결과 없음(폴더 없이 등록했으면 NoFolder, 아니면 NotCollected) → 점검하지 못함 → 기준 가지를 읽음 → 폴더 그대로.
    // 폴더 없이 등록한 프로젝트도 복사본으로 점검한 결과가 있으면 그 결과대로 읽습니다(복사본의 커밋과 견줍니다).
    // 기준 가지의 이름과 짧은 커밋은 결과의 git 요약에서 옮기고, 없으면 빈 글을 넘깁니다(견주기가 없는 값으로 적습니다).
    pub fn of(project: &ProjectConfig, result: Option<&'a ProjectResult>) -> LocalSide<'a> {
        let Some(result) = result else {
            return if project.path.is_none() {
                LocalSide::NoFolder
            } else {
                LocalSide::NotCollected
            };
        };
        if let Some(reason) = result.skipped {
            return LocalSide::Skipped(reason);
        }
        let Some(base) = &result.base else {
            return LocalSide::FolderAsIs;
        };
        let git = result.git.as_ref();
        LocalSide::Base(CompareBase {
            repo: &base.repo,
            commit: &base.commit,
            branch: git.and_then(|g| g.branch.as_deref()).unwrap_or(""),
            short: git.and_then(|g| g.head.as_deref()).unwrap_or(""),
        })
    }
}

// 견준 끝입니다. 보고서의 compare 칸에 그대로 들어갑니다.
pub type Compare = DeployCompare;

// 조립에 건네는 견주는 함수의 꼴입니다. 시험은 여기에 가짜를 끼웁니다.
pub type Comparer<'a> = dyn Fn(&LocalSide, &Commit) -> Compare + 'a;

// 반영된 커밋의 16진으로 시작하는 객체가 이 수를 넘으면 종류를 묻지 않습니다.
const MAX_CANDIDATES: usize = 8;

// 첫 여섯 갈래를 지난 끝입니다.
#[derive(Debug, PartialEq)]
enum Start<'a> {
    // git을 부르지 않고 정해진 끝입니다.
    Done(Compare),
    // git에 물을 기준 가지와 커밋 꼴을 지난 값입니다.
    AskGit(CompareBase<'a>, &'a str),
}

// 값을 푼 답을 읽은 끝입니다.
#[derive(Debug, PartialEq)]
enum Candidates<'a> {
    // 줄이 없습니다.
    Empty,
    // 줄이 윗값을 넘었습니다.
    TooMany,
    // 전체 값의 줄들입니다. 하나에서 윗값까지입니다.
    Lines(Vec<&'a str>),
    // 전체 값의 꼴이 아닌 줄이 있습니다.
    Bad,
}

// 종류를 물은 답을 읽은 끝입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    // 커밋입니다.
    Commit,
    // 다른 종류입니다(tree, blob, tag).
    Other,
    // 그 밖의 글입니다.
    Bad,
}

// 커밋인 후보를 고른 끝입니다.
#[derive(Debug, PartialEq)]
enum Picked<'a> {
    // 커밋인 후보가 없습니다.
    Nothing,
    // 하나입니다. 반영된 커밋의 전체 값입니다.
    One(&'a str),
    // 여럿입니다.
    Many,
}

// 첫 여섯 갈래를 위에서부터 봅니다. 처음 맞는 갈래가 끝입니다.
fn first_six<'a>(local: &LocalSide<'a>, commit: &'a Commit) -> Start<'a> {
    if commit.source == CommitSource::Mixed {
        return Start::Done(ended(
            CompareResult::Unknown,
            Some(CompareReason::MixedCommits),
        ));
    }
    let value = match commit.value.as_deref() {
        Some(value) if commit_shaped(value) => value,
        _ => {
            let reason = if commit.folder_unread {
                CompareReason::FolderUnread
            } else {
                CompareReason::NoCommit
            };
            return Start::Done(ended(CompareResult::Unknown, Some(reason)));
        }
    };
    match *local {
        LocalSide::NoFolder => Start::Done(ended(
            CompareResult::NotComparable,
            Some(CompareReason::NoFolder),
        )),
        LocalSide::NotCollected | LocalSide::Skipped(_) => Start::Done(ended(
            CompareResult::NotComparable,
            Some(CompareReason::NotRead),
        )),
        LocalSide::FolderAsIs => Start::Done(ended(
            CompareResult::NotComparable,
            Some(CompareReason::NoBase),
        )),
        LocalSide::Base(base) if value == base.commit => {
            Start::Done(with_base(&base, ended(CompareResult::Same, None)))
        }
        LocalSide::Base(base) => Start::AskGit(base, value),
    }
}

// 커밋 꼴은 소문자 16진 7~64자입니다.
fn commit_shaped(text: &str) -> bool {
    (7..=64).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

// 이유만 담은 끝입니다. 기준 가지와 두 수는 비어 있습니다.
fn ended(result: CompareResult, reason: Option<CompareReason>) -> Compare {
    DeployCompare {
        result,
        reason,
        base: None,
        base_commit: None,
        behind: None,
        ahead: None,
    }
}

// 끝에 기준 가지의 이름과 짧은 커밋을 적습니다. 빈 글은 없는 값으로 둡니다.
fn with_base(base: &CompareBase, end: Compare) -> Compare {
    DeployCompare {
        base: (!base.branch.is_empty()).then(|| base.branch.to_string()),
        base_commit: (!base.short.is_empty()).then(|| base.short.to_string()),
        ..end
    }
}

// 값을 푼 답을 읽습니다. 전체 값의 꼴이 아닌 줄이 하나라도 있으면 줄 수와 상관없이 실패입니다.
fn read_candidates(stdout: &str) -> Candidates<'_> {
    let lines: Vec<&str> = stdout.lines().collect();
    if lines.iter().any(|line| !is_full_hash(line)) {
        Candidates::Bad
    } else if lines.is_empty() {
        Candidates::Empty
    } else if lines.len() > MAX_CANDIDATES {
        Candidates::TooMany
    } else {
        Candidates::Lines(lines)
    }
}

// 종류를 물은 답을 읽습니다.
fn read_kind(stdout: &str) -> Kind {
    match stdout.trim() {
        "commit" => Kind::Commit,
        "tree" | "blob" | "tag" => Kind::Other,
        _ => Kind::Bad,
    }
}

// 커밋인 후보 가운데 하나를 고릅니다.
fn pick_candidate<'a>(commits: &[&'a str]) -> Picked<'a> {
    match commits {
        [] => Picked::Nothing,
        [one] => Picked::One(one),
        _ => Picked::Many,
    }
}

// 앞뒤를 센 답을 읽습니다. 차례는 (앞, 뒤)입니다.
fn read_counts(stdout: &str) -> Option<(u32, u32)> {
    let text = stdout.strip_suffix('\n').unwrap_or(stdout);
    let mut parts = text.split('\t');
    let (ahead, behind) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    // parse는 맨 앞의 + 를 받으므로 먼저 아스키 숫자뿐인지 봅니다.
    let number = |part: &str| {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        part.parse::<u32>().ok()
    };
    Some((number(ahead)?, number(behind)?))
}

// 앞뒤 수를 끝으로 바꿉니다. 둘 다 0인 답은 서로 다른 두 커밋에서 나올 수 없어 읽지 못한 것으로 봅니다.
fn counted(counts: (u32, u32)) -> Option<Compare> {
    let (ahead, behind) = counts;
    let result = match (ahead, behind) {
        (0, 0) => return None,
        (0, _) => CompareResult::Behind,
        (_, 0) => CompareResult::Ahead,
        _ => CompareResult::Diverged,
    };
    Some(DeployCompare {
        behind: Some(behind),
        ahead: Some(ahead),
        ..ended(result, None)
    })
}

// 얕은 복제인지 묻는 답을 읽습니다.
fn read_shallow(stdout: &str) -> Option<bool> {
    match stdout.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

// 반영된 커밋을 이 맥이 받아 둔 기준 가지와 견줍니다. 받아 오지 않고, 가지를 바꾸지 않고, 아무것도 쓰지 않습니다.
pub fn compare(local: &LocalSide, commit: &Commit) -> Compare {
    compare_with(local, commit, &exec::git)
}

// 견주기가 git을 부르는 꼴입니다. 시험은 여기에 정해 둔 답을 돌려주는 것을 끼웁니다.
type GitRun<'a> = dyn Fn(&Path, &[&str]) -> Result<CmdOutput, ExecError> + 'a;

// 갈래 1~6에서 끝나지 않은 줄을 git에 물어 견줍니다. git은 인자로 받습니다.
fn compare_with(local: &LocalSide, commit: &Commit, git: &GitRun<'_>) -> Compare {
    match first_six(local, commit) {
        Start::Done(end) => end,
        Start::AskGit(base, value) => {
            let end = ask_git(&base, value, git)
                .unwrap_or_else(|| ended(CompareResult::Unknown, Some(CompareReason::GitFailed)));
            with_base(&base, end)
        }
    }
}

// 값 풀기, 종류, 앞뒤 세기, 얕은 복제를 차례로 묻습니다. git이 실패했거나 답을 읽지 못하면 None입니다.
// 빈 경로를 -C 에 주면 git이 띄운 폴더에서 돌므로, 기준 커밋이 전체 꼴이 아닐 때와 같이 묻지 않습니다.
fn ask_git(base: &CompareBase, value: &str, git: &GitRun<'_>) -> Option<Compare> {
    if base.repo.as_os_str().is_empty() || !is_full_hash(base.commit) {
        return None;
    }
    // 종료 코드가 0이 아니면 표준 출력을 읽지 않습니다. 표준 오류는 어디서도 읽지 않습니다.
    let run = |args: &[&str]| match git(base.repo, args) {
        Ok(output) if output.ok => Some(output.stdout),
        _ => None,
    };
    // 서버의 값이 git에 닿는 곳은 이 인자 하나뿐입니다.
    let found = run(&["rev-parse", &format!("--disambiguate={value}")])?;
    let lines = match read_candidates(&found) {
        Candidates::Empty => return Some(ended(CompareResult::MissingCommit, None)),
        Candidates::TooMany => {
            return Some(ended(
                CompareResult::NotComparable,
                Some(CompareReason::Ambiguous),
            ));
        }
        Candidates::Bad => return None,
        Candidates::Lines(lines) => lines,
    };
    let mut commits = Vec::new();
    for line in lines {
        match read_kind(&run(&["cat-file", "-t", line])?) {
            Kind::Commit => commits.push(line),
            Kind::Other => {}
            Kind::Bad => return None,
        }
    }
    let full = match pick_candidate(&commits) {
        Picked::Nothing => return Some(ended(CompareResult::MissingCommit, None)),
        Picked::Many => {
            return Some(ended(
                CompareResult::NotComparable,
                Some(CompareReason::Ambiguous),
            ));
        }
        Picked::One(full) => full,
    };
    if full == base.commit {
        return Some(ended(CompareResult::Same, None));
    }
    let range = format!("{full}...{}", base.commit);
    let counts = read_counts(&run(&["rev-list", "--left-right", "--count", &range])?)?;
    let end = counted(counts)?;
    // 얕은 복제인지는 앞뒤를 센 뒤에만 묻습니다. 같음과 없는 커밋은 얕은 복제에서도 그대로입니다.
    if read_shallow(&run(&["rev-parse", "--is-shallow-repository"])?)? {
        Some(ended(
            CompareResult::NotComparable,
            Some(CompareReason::Shallow),
        ))
    } else {
        Some(end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{commit_all, git_cmd, git_out, snapshot};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::path::PathBuf;

    fn commit(value: Option<&str>, source: CommitSource) -> Commit {
        Commit {
            value: value.map(str::to_string),
            source,
            partial: false,
            folder_unread: false,
            said: Vec::new(),
        }
    }

    fn labeled(value: &str) -> Commit {
        commit(Some(value), CommitSource::ImageLabel)
    }

    fn base<'a>(repo: &'a Path, commit: &'a str) -> LocalSide<'a> {
        LocalSide::Base(CompareBase {
            repo,
            commit,
            branch: "main",
            short: commit.get(..7).unwrap_or(commit),
        })
    }

    fn plain(result: CompareResult, reason: Option<CompareReason>) -> Compare {
        DeployCompare {
            result,
            reason,
            base: None,
            base_commit: None,
            behind: None,
            ahead: None,
        }
    }

    // 정해 둔 답을 차례로 돌려주고 받은 부름을 적어 두는 가짜 git입니다.
    struct FakeGit {
        calls: RefCell<Vec<(PathBuf, Vec<String>)>>,
        answers: RefCell<VecDeque<Result<CmdOutput, ExecError>>>,
    }

    impl FakeGit {
        fn new(answers: Vec<Result<CmdOutput, ExecError>>) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                answers: RefCell::new(answers.into()),
            }
        }

        // 받은 폴더와 인자를 적고 다음 답을 꺼냅니다. 답이 떨어지면 시험이 멈춥니다.
        fn run(&self, dir: &Path, args: &[&str]) -> Result<CmdOutput, ExecError> {
            let args = args.iter().copied().map(String::from).collect();
            self.calls.borrow_mut().push((dir.to_path_buf(), args));
            let next = self.answers.borrow_mut().pop_front();
            next.expect("정해 둔 답보다 많이 불렀습니다")
        }

        // 받은 인자를 부른 차례로 돌려줍니다.
        fn asked(&self) -> Vec<Vec<String>> {
            let calls = self.calls.borrow();
            calls.iter().map(|(_, args)| args.clone()).collect()
        }
    }

    // 가짜 git을 끼워 견줍니다.
    fn ask(fake: &FakeGit, local: &LocalSide, commit: &Commit) -> Compare {
        compare_with(local, commit, &|dir: &Path, args: &[&str]| {
            fake.run(dir, args)
        })
    }

    // 종료 코드 0으로 끝난 git의 답입니다. 표준 오류는 비어 있습니다.
    fn out(stdout: &str) -> Result<CmdOutput, ExecError> {
        Ok(CmdOutput {
            ok: true,
            stdout: stdout.to_string(),
            stderr: String::new(),
        })
    }

    // 기준 가지 main과 그 짧은 커밋을 채운 끝입니다.
    fn filled(result: CompareResult, reason: Option<CompareReason>, base_commit: &str) -> Compare {
        DeployCompare {
            base: Some("main".to_string()),
            base_commit: Some(base_commit[..7].to_string()),
            ..plain(result, reason)
        }
    }

    // filled에 뒤처진 수와 앞선 수를 더한 끝입니다.
    fn numbered(result: CompareResult, behind: u32, ahead: u32, base_commit: &str) -> Compare {
        DeployCompare {
            behind: Some(behind),
            ahead: Some(ahead),
            ..filled(result, None, base_commit)
        }
    }

    // 서로 다른 전체 값의 줄 count개입니다. 줄마다 줄바꿈으로 끝나고 아홉까지만 씁니다.
    fn full_lines(count: u32) -> Vec<String> {
        (0..count)
            .map(|digit| format!("{}\n", digit.to_string().repeat(40)))
            .collect()
    }

    // 커밋을 count개 한 줄로 쌓은 임시 저장소와 그 전체 값들입니다. (오래된 것부터. 파일은 f0.txt, f1.txt, …)
    fn line_of(count: usize) -> (tempfile::TempDir, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        git_cmd(dir.path(), &["init", "-q"]);
        let commits = (0..count)
            .map(|n| commit_all(dir.path(), &[(format!("f{n}.txt").as_str(), "x\n")]))
            .collect();
        (dir, commits)
    }

    // 커밋 A-B-C(main)와 A에서 갈라진 X를 가진 임시 저장소입니다. (폴더, A, C, X의 전체 값)
    fn history() -> (tempfile::TempDir, String, String, String) {
        let (dir, line) = line_of(3);
        git_cmd(dir.path(), &["checkout", "-q", "-b", "x", &line[0]]);
        let x = commit_all(dir.path(), &[("x.txt", "x\n")]);
        git_cmd(dir.path(), &["checkout", "-q", "main"]);
        (dir, line[0].clone(), line[2].clone(), x)
    }

    #[test]
    fn the_first_five_branches_are_taken_in_order() {
        fn unknown(reason: CompareReason) -> Start<'static> {
            Start::Done(plain(CompareResult::Unknown, Some(reason)))
        }
        fn apart(reason: CompareReason) -> Start<'static> {
            Start::Done(plain(CompareResult::NotComparable, Some(reason)))
        }
        let hash = "a".repeat(40);
        let read = base(Path::new("demo-repo"), &hash);
        let skipped = [
            SkipReason::FolderMissing,
            SkipReason::RemoteChanged,
            SkipReason::Unreadable,
            SkipReason::BaseNotFetched,
            SkipReason::BaseBranchMissing,
            SkipReason::BaseNotGit,
            SkipReason::BaseSubdirMissing,
        ];
        let mut sides = skipped.map(LocalSide::Skipped).to_vec();
        sides.extend([
            LocalSide::NoFolder,
            LocalSide::NotCollected,
            LocalSide::FolderAsIs,
            read,
        ]);
        // 근원이 mixed인 둘(값이 있는 것과 없는 것), 값이 없는 것, 커밋 꼴이 아닌 것, 폴더를 읽지 못한 것입니다.
        let mixed = commit(Some(&hash), CommitSource::Mixed);
        let blank = commit(None, CommitSource::Mixed);
        let none = commit(None, CommitSource::Unknown);
        let six = labeled(&"a".repeat(6));
        let unread = Commit {
            folder_unread: true,
            ..commit(None, CommitSource::Unknown)
        };
        // 1·2번: 이 맥 쪽이 무엇이든 커밋 쪽에서 끝납니다. 1번이 2번보다 먼저입니다.
        for side in &sides {
            assert_eq!(
                first_six(side, &mixed),
                unknown(CompareReason::MixedCommits),
                "{side:?}"
            );
            assert_eq!(
                first_six(side, &blank),
                unknown(CompareReason::MixedCommits),
                "{side:?}"
            );
            assert_eq!(
                first_six(side, &none),
                unknown(CompareReason::NoCommit),
                "{side:?}"
            );
            assert_eq!(
                first_six(side, &six),
                unknown(CompareReason::NoCommit),
                "{side:?}"
            );
            assert_eq!(
                first_six(side, &unread),
                unknown(CompareReason::FolderUnread),
                "{side:?}"
            );
        }
        // 3~5번: 값이 있으면 이 맥 쪽이 가릅니다. 점검하지 못한 까닭은 무엇이든 not-read입니다.
        let said = labeled(&hash);
        assert_eq!(
            first_six(&LocalSide::NoFolder, &said),
            apart(CompareReason::NoFolder)
        );
        assert_eq!(
            first_six(&LocalSide::NotCollected, &said),
            apart(CompareReason::NotRead)
        );
        assert_eq!(
            first_six(&LocalSide::FolderAsIs, &said),
            apart(CompareReason::NoBase)
        );
        for reason in skipped {
            let side = LocalSide::Skipped(reason);
            assert_eq!(
                first_six(&side, &said),
                apart(CompareReason::NotRead),
                "{reason:?}"
            );
        }
        // 다섯에 걸리지 않는 것은 기준 가지를 읽은 줄뿐입니다. 글자까지 같으면 same이고 기준 가지를 채웁니다.
        let same = DeployCompare {
            base: Some("main".to_string()),
            base_commit: Some(hash[..7].to_string()),
            ..plain(CompareResult::Same, None)
        };
        assert_eq!(first_six(&read, &said), Start::Done(same));
        // 길이가 다르면 같은 커밋의 앞부분이어도 git에 묻습니다.
        let LocalSide::Base(read_base) = read else {
            panic!("기준 가지를 읽은 쪽이어야 합니다");
        };
        let prefix = labeled(&hash[..7]);
        assert_eq!(
            first_six(&read, &prefix),
            Start::AskGit(read_base, &hash[..7])
        );
        // 기준 가지의 이름과 짧은 커밋이 빈 글이면 없는 값으로 적습니다.
        let nameless = LocalSide::Base(CompareBase {
            branch: "",
            short: "",
            ..read_base
        });
        assert_eq!(
            first_six(&nameless, &said),
            Start::Done(plain(CompareResult::Same, None))
        );
        // 커밋 꼴은 소문자 16진 7~64자입니다. 숫자뿐이어도 받습니다.
        for shaped in ["a".repeat(7), "9".repeat(7), "f".repeat(40), "0".repeat(64)] {
            assert!(commit_shaped(&shaped), "{shaped}");
        }
        let dashed = format!("-{}", "a".repeat(7));
        let peeled = format!("{}^{{commit}}", "a".repeat(7));
        let spaced = format!("{} {}", "a".repeat(7), "a".repeat(7));
        let odd = [
            "a".repeat(6),
            "a".repeat(65),
            "A".repeat(40),
            "g".repeat(7),
            String::new(),
        ];
        for text in odd.into_iter().chain([dashed, peeled, spaced]) {
            assert!(!commit_shaped(&text), "{text:?}");
        }
    }

    #[test]
    fn candidates_are_none_one_many_or_too_many() {
        // 서로 다른 전체 값 아홉 줄입니다. 줄마다 줄바꿈으로 끝납니다.
        let lines: Vec<String> = (0..9)
            .map(|digit| format!("{}\n", digit.to_string().repeat(40)))
            .collect();
        let hashes: Vec<&str> = lines.iter().map(|line| line.trim_end()).collect();
        let long = "b".repeat(64);
        // 줄이 없음, 하나에서 여덟, 아홉부터는 윗값 넘음입니다. 40자와 64자 줄을 받습니다.
        assert_eq!(read_candidates(""), Candidates::Empty);
        assert_eq!(
            read_candidates(&lines[0]),
            Candidates::Lines(vec![hashes[0]])
        );
        assert_eq!(
            read_candidates(&format!("{}{long}\n", lines[0])),
            Candidates::Lines(vec![hashes[0], long.as_str()])
        );
        assert_eq!(
            read_candidates(&lines[..8].concat()),
            Candidates::Lines(hashes[..8].to_vec())
        );
        assert_eq!(read_candidates(&lines.concat()), Candidates::TooMany);
        // 전체 값의 꼴이 아닌 줄이 하나라도 있으면 줄 수와 상관없이 실패입니다.
        let with_g = format!("{}g", "a".repeat(39));
        let with_space = format!("{} {}", "a".repeat(20), "a".repeat(19));
        for bad in [
            "a".repeat(39),
            "a".repeat(41),
            with_g,
            with_space,
            String::new(),
        ] {
            for before in [0, 1, 9] {
                let text = format!("{}{bad}\n", lines[..before].concat());
                assert_eq!(read_candidates(&text), Candidates::Bad, "{before} {bad:?}");
            }
        }
        // 종류의 답은 commit만 커밋이고 tree·blob·tag는 다른 종류, 그 밖의 글은 실패입니다.
        assert_eq!(read_kind("commit\n"), Kind::Commit);
        for other in ["tree\n", "blob\n", "tag\n"] {
            assert_eq!(read_kind(other), Kind::Other, "{other:?}");
        }
        for bad in ["", "\n", "commits\n", "Commit\n", "commit blob\n"] {
            assert_eq!(read_kind(bad), Kind::Bad, "{bad:?}");
        }
        // 커밋인 후보가 없음, 하나, 여럿입니다.
        assert_eq!(pick_candidate(&[]), Picked::Nothing);
        assert_eq!(pick_candidate(&hashes[..1]), Picked::One(hashes[0]));
        assert_eq!(pick_candidate(&hashes[..2]), Picked::Many);
        assert_eq!(pick_candidate(&hashes), Picked::Many);
    }

    #[test]
    fn counts_are_two_numbers_split_by_one_tab() {
        assert_eq!(read_counts("0\t3\n"), Some((0, 3)));
        assert_eq!(read_counts("2\t0\n"), Some((2, 0)));
        assert_eq!(read_counts("1\t2\n"), Some((1, 2)));
        assert_eq!(read_counts("0\t0\n"), Some((0, 0)));
        assert_eq!(read_counts("12\t345"), Some((12, 345)));
        assert_eq!(read_counts("4294967295\t0\n"), Some((u32::MAX, 0)));
        // u32를 넘는 수, 빈칸으로 나뉜 답, 수가 하나나 셋인 답, 부호가 붙은 수, 빈 조각, 앞뒤의 빈칸, 겹친 줄바꿈은 읽지 않습니다.
        assert_eq!(read_counts("4294967296\t0\n"), None);
        let bad = [
            "", "\n", "0 3\n", "3\n", "1\t2\t3", "-1\t2\n", "+1\t0\n", "1\t+2\n", "\t3\n", "1\t\n",
            " 1\t2\n", "1\t2 \n", "1\t2\n\n", "a\tb\n",
        ];
        for text in bad {
            assert_eq!(read_counts(text), None, "{text:?}");
        }
    }

    #[test]
    fn counts_become_behind_ahead_or_diverged() {
        let end = |text: &str| read_counts(text).and_then(counted);
        let counted_as = |result: CompareResult, behind: u32, ahead: u32| {
            Some(DeployCompare {
                behind: Some(behind),
                ahead: Some(ahead),
                ..plain(result, None)
            })
        };
        // 답은 앞, 탭, 뒤입니다. 앞이 0이면 뒤처짐, 뒤가 0이면 앞섬, 둘 다 0이 아니면 갈라짐입니다.
        assert_eq!(end("0\t3\n"), counted_as(CompareResult::Behind, 3, 0));
        assert_eq!(end("2\t0\n"), counted_as(CompareResult::Ahead, 0, 2));
        assert_eq!(end("1\t2\n"), counted_as(CompareResult::Diverged, 2, 1));
        // 앞뒤가 모두 0인 답은 서로 다른 두 커밋에서 나올 수 없으므로 읽지 못한 것으로 봅니다.
        assert_eq!(end("0\t0\n"), None);
    }

    #[test]
    fn the_shallow_answer_is_only_true_or_false() {
        assert_eq!(read_shallow("true\n"), Some(true));
        assert_eq!(read_shallow("false\n"), Some(false));
        for bad in [
            "",
            "\n",
            "True\n",
            "1\n",
            "yes\n",
            "true false\n",
            "truefalse\n",
        ] {
            assert_eq!(read_shallow(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_same_full_commit_is_same_without_asking_git() {
        let hash = "a".repeat(40);
        let repo = Path::new("demo-repo");
        let side = base(repo, &hash);
        let fake = FakeGit::new(Vec::new());
        let end = ask(&fake, &side, &labeled(&hash));
        assert_eq!(end, filled(CompareResult::Same, None, &hash));
        assert_eq!(fake.asked().len(), 0);
    }

    #[test]
    fn a_value_that_is_not_commit_shaped_never_reaches_git() {
        let hash = "a".repeat(40);
        let repo = Path::new("demo-repo");
        let side = base(repo, &hash);
        let seven = "a".repeat(7);
        let odd = [
            "a".repeat(6),
            "a".repeat(65),
            "A".repeat(40),
            String::new(),
            format!("-{seven}"),
            format!("{seven}^{{commit}}"),
            format!("{seven}..{}", "b".repeat(7)),
            format!("{} {}", &seven[..3], &seven[3..]),
        ];
        // 답이 없는 가짜라 git에 닿으면 시험이 멈춥니다.
        for value in &odd {
            let fake = FakeGit::new(Vec::new());
            let end = ask(&fake, &side, &labeled(value));
            assert_eq!(
                end,
                plain(CompareResult::Unknown, Some(CompareReason::NoCommit)),
                "{value:?}"
            );
            assert_eq!(fake.asked().len(), 0, "{value:?}");
        }
        // 같은 이 맥 쪽에서 꼴이 맞는 값은 git을 한 번 부릅니다.
        let fake = FakeGit::new(vec![out("")]);
        let end = ask(&fake, &side, &labeled(&"b".repeat(7)));
        assert_eq!(end, filled(CompareResult::MissingCommit, None, &hash));
        assert_eq!(fake.asked().len(), 1);
    }

    #[test]
    fn server_text_reaches_git_only_after_disambiguate() {
        let hash = "a".repeat(40);
        let value = "b".repeat(7);
        let lines = full_lines(1);
        let full = lines[0].trim_end();
        let repo = Path::new("demo-repo");
        let fake = FakeGit::new(vec![
            out(&lines[0]),
            out("commit\n"),
            out("0\t3\n"),
            out("false\n"),
        ]);
        let end = ask(&fake, &base(repo, &hash), &labeled(&value));
        assert_eq!(end, numbered(CompareResult::Behind, 3, 0, &hash));
        // 서버가 준 글은 첫 부름의 --disambiguate= 뒤에만 있습니다. 나머지는 git이 답한 전체 값과 기준 커밋뿐입니다.
        let first = format!("--disambiguate={value}");
        let range = format!("{full}...{hash}");
        let wanted = vec![
            vec!["rev-parse", first.as_str()],
            vec!["cat-file", "-t", full],
            vec!["rev-list", "--left-right", "--count", range.as_str()],
            vec!["rev-parse", "--is-shallow-repository"],
        ];
        assert_eq!(fake.asked(), wanted);
        assert!(fake.calls.borrow().iter().all(|(dir, _)| dir == repo));
    }

    #[test]
    fn more_than_eight_candidates_is_ambiguous_without_asking_their_kinds() {
        let hash = "a".repeat(40);
        let repo = Path::new("demo-repo");
        let side = base(repo, &hash);
        let value = labeled(&"b".repeat(7));
        let lines = full_lines(9);
        // 아홉 줄이면 종류를 묻지 않습니다.
        let fake = FakeGit::new(vec![out(&lines.concat())]);
        let end = ask(&fake, &side, &value);
        assert_eq!(
            end,
            filled(
                CompareResult::NotComparable,
                Some(CompareReason::Ambiguous),
                &hash
            )
        );
        assert_eq!(fake.asked().len(), 1);
        // 여덟 줄이면 줄의 차례대로 종류를 묻습니다.
        let mut answers = vec![out(&lines[..8].concat())];
        answers.extend((0..8).map(|_| out("blob\n")));
        let fake = FakeGit::new(answers);
        let end = ask(&fake, &side, &value);
        assert_eq!(end, filled(CompareResult::MissingCommit, None, &hash));
        let asked = fake.asked();
        assert_eq!(asked.len(), 9);
        let kinds: Vec<Vec<String>> = lines[..8]
            .iter()
            .map(|line| {
                ["cat-file", "-t", line.trim_end()]
                    .map(String::from)
                    .to_vec()
            })
            .collect();
        assert_eq!(asked[1..], kinds[..]);
    }

    #[test]
    fn only_commits_stay_among_the_candidates() {
        let hash = "a".repeat(40);
        let repo = Path::new("demo-repo");
        let side = base(repo, &hash);
        let value = labeled(&"b".repeat(7));
        let lines = full_lines(9);
        let third = lines[3].trim_end();
        // tree, blob, tag를 버리고 남은 커밋 하나가 기준 커밋과 같습니다.
        let fake = FakeGit::new(vec![
            out(&lines[..4].concat()),
            out("tree\n"),
            out("blob\n"),
            out("tag\n"),
            out("commit\n"),
        ]);
        let end = ask(&fake, &base(repo, third), &value);
        assert_eq!(end, filled(CompareResult::Same, None, third));
        assert_eq!(fake.asked().len(), 5);
        // 커밋이 둘 남으면 고르지 못합니다.
        let fake = FakeGit::new(vec![
            out(&lines[..3].concat()),
            out("commit\n"),
            out("blob\n"),
            out("commit\n"),
        ]);
        let end = ask(&fake, &side, &value);
        assert_eq!(
            end,
            filled(
                CompareResult::NotComparable,
                Some(CompareReason::Ambiguous),
                &hash
            )
        );
        assert_eq!(fake.asked().len(), 4);
        // 종류의 답이 읽을 수 없는 글이면 그 자리에서 실패하고 둘째 줄은 묻지 않습니다.
        let fake = FakeGit::new(vec![out(&lines[..2].concat()), out("commits\n")]);
        let end = ask(&fake, &side, &value);
        assert_eq!(
            end,
            filled(
                CompareResult::Unknown,
                Some(CompareReason::GitFailed),
                &hash
            )
        );
        assert_eq!(fake.asked().len(), 2);
    }

    #[test]
    fn every_git_failure_is_unknown_git_failed() {
        let hash = "a".repeat(40);
        let repo = Path::new("demo-repo");
        let side = base(repo, &hash);
        let value = labeled(&"b".repeat(7));
        let lines = full_lines(1);
        let failed = filled(
            CompareResult::Unknown,
            Some(CompareReason::GitFailed),
            &hash,
        );
        // 걸음 넷(값 풀기, 종류, 앞뒤 세기, 얕은 복제)의 바른 답과 꼴이 어긋난 답입니다.
        let good = [lines[0].as_str(), "commit\n", "0\t3\n", "false\n"];
        let wrong = ["not-a-hash\n", "commits\n", "1 2\n", "maybe\n"];
        for (step, odd) in wrong.iter().enumerate() {
            let failures = [
                Err(ExecError::NotFound("git".to_string())),
                Err(ExecError::Timeout("git".to_string())),
                Ok(CmdOutput {
                    ok: false,
                    stdout: good[step].to_string(),
                    stderr: String::new(),
                }),
                out(odd),
            ];
            for (kind, failure) in failures.into_iter().enumerate() {
                let mut answers: Vec<_> = good[..step].iter().map(|text| out(text)).collect();
                answers.push(failure);
                let fake = FakeGit::new(answers);
                let end = ask(&fake, &side, &value);
                assert_eq!(end, failed, "{step} {kind}");
                assert_eq!(fake.asked().len(), step + 1, "{step} {kind}");
            }
        }
        // 앞뒤가 모두 0인 답도 실패이고 얕은 복제인지는 묻지 않습니다.
        let fake = FakeGit::new(vec![out(good[0]), out(good[1]), out("0\t0\n")]);
        let end = ask(&fake, &side, &value);
        assert_eq!(end, failed);
        assert_eq!(fake.asked().len(), 3);
    }

    #[test]
    fn base_and_base_commit_are_filled_from_the_sixth_branch_on() {
        let hash = "a".repeat(40);
        let repo = Path::new("demo-repo");
        let side = base(repo, &hash);
        let value = labeled(&"b".repeat(7));
        let lines = full_lines(9);
        let good = || {
            vec![
                out(&lines[0]),
                out("commit\n"),
                out("0\t3\n"),
                out("false\n"),
            ]
        };
        let mut shallow = good();
        shallow[3] = out("true\n");
        let cases = [
            (
                vec![out("")],
                filled(CompareResult::MissingCommit, None, &hash),
                1,
            ),
            (
                vec![out(&lines.concat())],
                filled(
                    CompareResult::NotComparable,
                    Some(CompareReason::Ambiguous),
                    &hash,
                ),
                1,
            ),
            (
                shallow,
                filled(
                    CompareResult::NotComparable,
                    Some(CompareReason::Shallow),
                    &hash,
                ),
                4,
            ),
            (
                vec![Err(ExecError::Timeout("git".to_string()))],
                filled(
                    CompareResult::Unknown,
                    Some(CompareReason::GitFailed),
                    &hash,
                ),
                1,
            ),
            (
                vec![out(&format!("{hash}\n")), out("commit\n")],
                filled(CompareResult::Same, None, &hash),
                2,
            ),
            (good(), numbered(CompareResult::Behind, 3, 0, &hash), 4),
        ];
        for (number, (answers, wanted, calls)) in cases.into_iter().enumerate() {
            let fake = FakeGit::new(answers);
            let end = ask(&fake, &side, &value);
            assert_eq!(end, wanted, "{number}");
            assert_eq!(fake.asked().len(), calls, "{number}");
        }
        // 기준 가지의 이름과 짧은 커밋이 빈 글이면 없는 값으로 둡니다.
        let nameless = LocalSide::Base(CompareBase {
            repo,
            commit: &hash,
            branch: "",
            short: "",
        });
        let fake = FakeGit::new(vec![out("")]);
        let end = ask(&fake, &nameless, &value);
        assert_eq!(end, plain(CompareResult::MissingCommit, None));
        assert_eq!(fake.asked().len(), 1);
        let shortless = LocalSide::Base(CompareBase {
            repo,
            commit: &hash,
            branch: "main",
            short: "",
        });
        let fake = FakeGit::new(vec![out("")]);
        let end = ask(&fake, &shortless, &value);
        let named = DeployCompare {
            base: Some("main".to_string()),
            ..plain(CompareResult::MissingCommit, None)
        };
        assert_eq!(end, named);
        assert_eq!(fake.asked().len(), 1);
    }

    #[test]
    fn at_most_eleven_git_calls() {
        let hash = "a".repeat(40);
        let repo = Path::new("demo-repo");
        let side = base(repo, &hash);
        let value = labeled(&"b".repeat(7));
        let lines = full_lines(9);
        // 여덟 줄 가운데 넷째만 커밋입니다. 값 풀기 하나, 종류 여덟, 앞뒤 세기 하나, 얕은 복제 하나입니다.
        let mut answers = vec![out(&lines[..8].concat())];
        answers.extend((0..3).map(|_| out("blob\n")));
        answers.push(out("commit\n"));
        answers.extend((0..4).map(|_| out("blob\n")));
        answers.push(out("0\t1\n"));
        answers.push(out("false\n"));
        let fake = FakeGit::new(answers);
        let end = ask(&fake, &side, &value);
        assert_eq!(end, numbered(CompareResult::Behind, 1, 0, &hash));
        let asked = fake.asked();
        assert_eq!(asked.len(), 11);
        assert_eq!(asked[9][3], format!("{}...{hash}", lines[3].trim_end()));
    }

    #[test]
    fn a_base_commit_that_is_not_a_full_hash_is_git_failed_without_asking_git() {
        let hash = "a".repeat(40);
        let repo = Path::new("demo-repo");
        let value = labeled(&"b".repeat(7));
        let dashed = format!("-{}", "a".repeat(39));
        let failed = |base_commit: &str| {
            filled(
                CompareResult::Unknown,
                Some(CompareReason::GitFailed),
                base_commit,
            )
        };
        // 답이 없는 가짜라 git에 닿으면 시험이 멈춥니다.
        let cases = [
            (base(repo, &hash[..7]), failed(&hash)),
            (base(repo, &dashed), failed(&dashed)),
            (base(Path::new(""), &hash), failed(&hash)),
        ];
        for (side, wanted) in cases {
            let fake = FakeGit::new(Vec::new());
            let end = ask(&fake, &side, &value);
            assert_eq!(end, wanted, "{side:?}");
            assert_eq!(fake.asked().len(), 0, "{side:?}");
        }
        // 같은 값으로 기준 커밋이 전체 꼴이면 git을 한 번 부릅니다.
        let fake = FakeGit::new(vec![out("")]);
        let end = ask(&fake, &base(repo, &hash), &value);
        assert_eq!(end, filled(CompareResult::MissingCommit, None, &hash));
        assert_eq!(fake.asked().len(), 1);
    }

    #[test]
    fn compare_tells_same_behind_ahead_and_diverged_with_counts() {
        let (dir, a, c, x) = history();
        let repo = dir.path();
        assert_eq!(
            compare(&base(repo, &c), &labeled(&a)),
            numbered(CompareResult::Behind, 2, 0, &c)
        );
        assert_eq!(
            compare(&base(repo, &a), &labeled(&c)),
            numbered(CompareResult::Ahead, 0, 2, &a)
        );
        assert_eq!(
            compare(&base(repo, &c), &labeled(&x)),
            numbered(CompareResult::Diverged, 2, 1, &c)
        );
        assert_eq!(
            compare(&base(repo, &c), &labeled(&c[..7])),
            filled(CompareResult::Same, None, &c)
        );
        assert_eq!(
            compare(&base(repo, &c), &labeled(&c)),
            filled(CompareResult::Same, None, &c)
        );
        // 조립에 건네는 꼴로 받아도 같은 끝입니다.
        let through: &Comparer<'_> = &compare;
        assert_eq!(
            through(&base(repo, &c), &labeled(&a)),
            numbered(CompareResult::Behind, 2, 0, &c)
        );
    }

    #[test]
    fn an_object_that_is_not_a_commit_is_missing_commit() {
        let (dir, _, c, _) = history();
        let repo = dir.path();
        let blob = git_out(repo, &["rev-parse", "HEAD:f2.txt"])
            .trim()
            .to_string();
        let tree = git_out(repo, &["rev-parse", "HEAD^{tree}"])
            .trim()
            .to_string();
        for value in [&blob[..7], blob.as_str(), &tree[..7]] {
            assert_eq!(
                compare(&base(repo, &c), &labeled(value)),
                filled(CompareResult::MissingCommit, None, &c),
                "{value}"
            );
        }
    }

    #[test]
    fn a_commit_this_repository_does_not_have_is_missing_commit() {
        let (dir, _, c, _) = history();
        let repo = dir.path();
        let other = tempfile::tempdir().unwrap();
        git_cmd(other.path(), &["init", "-q"]);
        let foreign = commit_all(other.path(), &[("other.txt", "other\n")]);
        for value in [foreign.as_str(), &foreign[..7]] {
            assert_eq!(
                compare(&base(repo, &c), &labeled(value)),
                filled(CompareResult::MissingCommit, None, &c),
                "{value}"
            );
        }
    }

    #[test]
    fn a_branch_or_tag_named_like_the_short_value_is_not_looked_at() {
        let (dir, a, c, _) = history();
        let repo = dir.path();
        git_cmd(repo, &["tag", &a[..7], &c]);
        git_cmd(repo, &["branch", &a[..7], &c]);
        // 이름으로 풀었다면 same입니다.
        assert_eq!(
            compare(&base(repo, &c), &labeled(&a[..7])),
            numbered(CompareResult::Behind, 2, 0, &c)
        );
    }

    #[test]
    fn a_vanished_repository_is_unknown_git_failed() {
        let (dir, a, c, _) = history();
        let repo = dir.path();
        assert_eq!(
            compare(&base(repo, &c), &labeled(&a)),
            numbered(CompareResult::Behind, 2, 0, &c)
        );
        std::fs::remove_dir_all(repo).unwrap();
        assert_eq!(
            compare(&base(repo, &c), &labeled(&a)),
            filled(CompareResult::Unknown, Some(CompareReason::GitFailed), &c)
        );
    }

    #[test]
    fn a_64_character_value_unknown_to_a_40_character_repository_is_missing_commit() {
        let (dir, _, c, _) = history();
        let repo = dir.path();
        let padded = format!("{c}{}", "f".repeat(24));
        for value in ["a".repeat(64), padded] {
            assert_eq!(
                compare(&base(repo, &c), &labeled(&value)),
                filled(CompareResult::MissingCommit, None, &c),
                "{value}"
            );
        }
    }

    #[test]
    fn a_shallow_clone_is_not_comparable_but_same_and_missing_stay() {
        let (origin, line) = line_of(4);
        let parent = tempfile::tempdir().unwrap();
        let url = format!("file://{}", origin.path().display());
        git_cmd(
            parent.path(),
            &["clone", "-q", "--depth", "2", &url, "clone"],
        );
        let repo = parent.path().join("clone");
        // 준비가 맞는지부터 봅니다. 폴더 경로로 복제하면 얕은 복제가 되지 않습니다.
        assert_eq!(
            git_out(&repo, &["rev-parse", "--is-shallow-repository"]).trim(),
            "true"
        );
        assert_eq!(
            compare(&base(&repo, &line[3]), &labeled(&line[2])),
            filled(
                CompareResult::NotComparable,
                Some(CompareReason::Shallow),
                &line[3]
            )
        );
        assert_eq!(
            compare(&base(&repo, &line[3]), &labeled(&line[3][..7])),
            filled(CompareResult::Same, None, &line[3])
        );
        assert_eq!(
            compare(&base(&repo, &line[3]), &labeled(&line[0])),
            filled(CompareResult::MissingCommit, None, &line[3])
        );
    }

    // [Q2] 견주기는 받아 오지 않고, 가지를 바꾸지 않고, 저장소에 아무것도 쓰지 않습니다.
    #[test]
    fn compare_leaves_the_repository_as_it_was() {
        fn state(repo: &Path) -> [String; 3] {
            [
                git_out(repo, &["status", "--porcelain"]),
                git_out(repo, &["rev-parse", "HEAD"]),
                git_out(repo, &["branch", "-a"]),
            ]
        }
        let (dir, a, c, x) = history();
        let repo = dir.path();
        // 작업 폴더에 고친 파일과 추적하지 않는 파일도 둡니다.
        std::fs::write(repo.join("f0.txt"), "changed\n").unwrap();
        std::fs::write(repo.join("new.txt"), "new\n").unwrap();
        // 상태를 먼저 읽습니다. 그래야 두 snapshot 사이에 도는 git이 견주기의 것뿐입니다.
        let state_before = state(repo);
        let before = snapshot(repo);

        // 끝 넷과 없는 커밋을 한 번씩 견줍니다. 첫 줄은 7자 값이라 git에 물어 same이 됩니다.
        let missing = "b".repeat(40);
        let ends = [
            compare(&base(repo, &c), &labeled(&c[..7])).result,
            compare(&base(repo, &c), &labeled(&a)).result,
            compare(&base(repo, &a), &labeled(&c)).result,
            compare(&base(repo, &c), &labeled(&x)).result,
            compare(&base(repo, &c), &labeled(&missing)).result,
        ];
        let wanted = [
            CompareResult::Same,
            CompareResult::Behind,
            CompareResult::Ahead,
            CompareResult::Diverged,
            CompareResult::MissingCommit,
        ];
        assert_eq!(ends, wanted);

        let after = snapshot(repo);
        assert!(
            before == after,
            "견주기 뒤에 저장소 폴더 아래가 달라졌습니다"
        );
        assert_eq!(state(repo), state_before);
        assert!(state_before[0].contains(" M f0.txt"), "{}", state_before[0]);
        assert!(
            state_before[0].contains("?? new.txt"),
            "{}",
            state_before[0]
        );
    }

    #[test]
    fn compare_in_a_partial_clone_fetches_nothing() {
        let (origin, line) = line_of(3);
        git_cmd(origin.path(), &["config", "uploadpack.allowFilter", "true"]);
        let parent = tempfile::tempdir().unwrap();
        let url = format!("file://{}", origin.path().display());
        git_cmd(
            parent.path(),
            &[
                "clone",
                "-q",
                "--filter=blob:none",
                "--no-checkout",
                &url,
                "clone",
            ],
        );
        let repo = parent.path().join("clone");
        // 복제한 뒤에 원본에만 커밋을 더합니다.
        let n = commit_all(origin.path(), &[("n.txt", "n\n")]);
        let before = snapshot(&repo);
        for value in [n.as_str(), &n[..7]] {
            assert_eq!(
                compare(&base(&repo, &line[2]), &labeled(value)),
                filled(CompareResult::MissingCommit, None, &line[2]),
                "{value}"
            );
        }
        assert_eq!(
            compare(&base(&repo, &line[2]), &labeled(&line[0][..7])),
            numbered(CompareResult::Behind, 2, 0, &line[2])
        );
        let after = snapshot(&repo);
        assert!(
            before == after,
            "견주기 뒤에 복제한 폴더 아래가 달라졌습니다"
        );
    }

    // 견줄 이 맥 쪽 입력은 등록 정보와 이번 점검의 결과에서 이 차례로 만듭니다:
    // 결과 없음(폴더 없이 등록했으면 NoFolder, 아니면 NotCollected) → 점검하지 못함 → 기준 가지를 읽음 → 폴더 그대로.
    // 기준 가지의 네 글은 결과의 base와 git에서 옮기고, git의 가지나 짧은 커밋이 없으면 빈 글입니다.
    #[test]
    fn local_side_is_made_from_the_project_and_its_result() {
        use crate::collect::git::{GitInfo, ReadFrom};
        use crate::collect::manifest::StackInfo;
        use crate::model::{ProjectKind, Scope};
        use crate::report::BaseCommit;

        let full = "a".repeat(40);
        let short = "a".repeat(7);
        let with_folder = ProjectConfig {
            name: "demo-app".to_string(),
            scope: Scope::Personal,
            remote: None,
            subdir: None,
            base: None,
            path: Some("~/example/demo-app".to_string()),
            kind: None,
            deployed: None,
            auto_fix: None,
            handoff: None,
            key: None,
        };
        let no_folder = ProjectConfig {
            path: None,
            ..with_folder.clone()
        };
        let git_of = |branch: Option<&str>, head: Option<&str>| GitInfo {
            branch: branch.map(str::to_string),
            head: head.map(str::to_string),
            remotes: Vec::new(),
            last_commit_at: None,
            from: ReadFrom::RemoteBase,
            fetched_at: None,
        };
        let kept = || BaseCommit {
            repo: Path::new("/opt/demo-app").to_path_buf(),
            commit: full.clone(),
        };
        let result_of =
            |skipped: Option<SkipReason>, read: Option<BaseCommit>, git: Option<GitInfo>| {
                ProjectResult {
                    project: with_folder.clone(),
                    kind: ProjectKind::Internal,
                    stack: StackInfo::default(),
                    git,
                    packages: Vec::new(),
                    findings: Vec::new(),
                    skipped,
                    base: read,
                }
            };
        let on_base = |branch: &'static str, short: &'static str| {
            LocalSide::Base(CompareBase {
                repo: Path::new("/opt/demo-app"),
                commit: &full,
                branch,
                short,
            })
        };

        let read = result_of(
            None,
            Some(kept()),
            Some(git_of(Some("main"), Some(short.as_str()))),
        );
        let unfetched = result_of(
            Some(SkipReason::BaseNotFetched),
            Some(kept()),
            Some(git_of(Some("main"), Some(short.as_str()))),
        );
        let headless = result_of(None, Some(kept()), Some(git_of(Some("main"), None)));
        let gitless = result_of(None, Some(kept()), None);
        let as_is = result_of(None, None, Some(git_of(Some("main"), Some(short.as_str()))));

        // 1. 폴더 없이 등록한 프로젝트는 결과가 없을 때만 NoFolder입니다. 결과가 있으면 폴더 있는 프로젝트와 같은 갈래입니다.
        assert_eq!(LocalSide::of(&no_folder, None), LocalSide::NoFolder);
        assert_eq!(
            LocalSide::of(&no_folder, Some(&read)),
            LocalSide::of(&with_folder, Some(&read))
        );
        // 2. 이번 점검이 모으지 않았습니다.
        assert_eq!(LocalSide::of(&with_folder, None), LocalSide::NotCollected);
        // 3. 점검하지 못한 결과는 base가 있어도 Skipped이고 까닭을 그대로 지닙니다.
        assert_eq!(
            LocalSide::of(&with_folder, Some(&unfetched)),
            LocalSide::Skipped(SkipReason::BaseNotFetched)
        );
        // 4. 기준 가지를 읽었습니다. 네 글은 BaseCommit.repo·.commit, git.branch·git.head와 같습니다.
        assert_eq!(
            LocalSide::of(&with_folder, Some(&read)),
            LocalSide::Base(CompareBase {
                repo: Path::new("/opt/demo-app"),
                commit: &full,
                branch: "main",
                short: &short,
            })
        );
        // 짧은 커밋이나 git 요약이 없으면 빈 글을 넘깁니다.
        assert_eq!(
            LocalSide::of(&with_folder, Some(&headless)),
            on_base("main", "")
        );
        assert_eq!(LocalSide::of(&with_folder, Some(&gitless)), on_base("", ""));
        // 5. 기준 가지를 읽지 않고 폴더 그대로 읽었습니다.
        assert_eq!(
            LocalSide::of(&with_folder, Some(&as_is)),
            LocalSide::FolderAsIs
        );
    }

    #[test]
    fn a_copy_checked_project_is_compared_through_its_copy() {
        use crate::{
            collect::git::{GitInfo, ReadFrom},
            report::BaseCommit,
        };
        let copy = crate::deploy::testkit::project(
            "demo-copy",
            Some("git@example.com:demo/demo-copy.git"),
        ); // 폴더 없이 원격으로 등록했다
        let (full, repo) = (
            "b".repeat(40),
            Path::new("/opt/demo-home/data/copies/0123456789abcdef0123456789abcdef"),
        );
        let result = |skipped: Option<SkipReason>| ProjectResult {
            project: copy.clone(),
            kind: Default::default(),
            stack: Default::default(),
            packages: Vec::new(),
            findings: Vec::new(),
            skipped,
            git: skipped.is_none().then(|| GitInfo {
                branch: Some("main".into()),
                head: Some(full[..7].to_string()),
                remotes: Vec::new(),
                last_commit_at: None,
                from: ReadFrom::RemoteBase,
                fetched_at: None,
            }),
            base: skipped.is_none().then(|| BaseCommit {
                repo: repo.to_path_buf(),
                commit: full.clone(),
            }),
        };
        let (read, missing) = (result(None), result(Some(SkipReason::BaseNotFetched)));
        assert_eq!(
            LocalSide::of(&copy, Some(&read)),
            LocalSide::Base(CompareBase {
                repo,
                commit: &full,
                branch: "main",
                short: &full[..7]
            })
        ); // 복사본의 커밋과 견준다
        assert_eq!(
            LocalSide::of(&copy, Some(&missing)),
            LocalSide::Skipped(SkipReason::BaseNotFetched)
        ); // copy-missing의 줄
        assert_eq!(LocalSide::of(&copy, None), LocalSide::NoFolder); // 결과가 없으면(상태 파일에 줄이 없는 프로젝트) 지금처럼
    }
}
