// 프로젝트마다 무엇을 읽을지 정합니다. 받아 둔 원격의 기준 가지, 이 저장소의 가지, 폴더 그대로, 또는 "읽을 수 없음"입니다.
// 이 장비의 저장소를 읽기만 합니다. 받아 오지(fetch) 않고, 가지를 바꾸지 않고, 아무것도 쓰지 않습니다.
// git은 읽는 로컬 명령(rev-parse, symbolic-ref, config, ls-files, ls-tree, log)만 run_git으로 부릅니다.
// 가지 이름은 base_problem으로 거른 뒤 `refs/remotes/…`나 `refs/heads/…`를 앞에 붙인 꼴로만 git에 넘깁니다.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::bail;
use chrono::{DateTime, TimeZone, Utc};

use crate::collect::git::{
    GitInfo, GitPlace, ReadFrom, RemoteInfo, classify_remote, git_place, parse_remotes, run_git,
};
use crate::collect::source::{TreeSource, is_full_hash};
use crate::config::ProjectConfig;
use crate::repo_ref::same_repository;

// 기준 가지 이름을 쓸 수 없는 까닭입니다. 쓸 수 있으면 None입니다. 앞뒤 공백은 떼고 봅니다.
// git이 옵션(`-…`)이나 다른 뜻(`a..b`, `a@{1}`, `a^`, `a:b` …)으로 읽을 글자, 가지 이름에 못 쓰는 글자를 막습니다.
// `HEAD`와 `@`도 git이 가지 이름으로 받지 않는 이름이라 막습니다.
pub fn base_problem(name: &str) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Some("기준 가지 이름을 입력하세요");
    }
    let bad = name == "HEAD"
        || name == "@"
        || name.starts_with(['-', '/'])
        || name.ends_with('/')
        || name.ends_with(".lock")
        || name.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
        })
        || name.contains("..")
        || name.contains("@{");
    bad.then_some("가지 이름으로 쓸 수 없는 글자가 있습니다")
}

// 기준 가지를 읽을 수 없는 까닭입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BaseUnreadable {
    // 등록한 저장소의 원격에서 그 가지를 받아 둔 적이 없습니다.
    NotFetched,
    // 원격이 없는 저장소에 그 이름의 가지가 없습니다.
    NoLocalBranch,
    // 폴더가 git 저장소(이 프로젝트의 저장소) 안이 아닙니다.
    NotGit,
    // 읽을 커밋에 등록한 하위 폴더가 없습니다.
    SubdirMissing,
}

// 프로젝트 하나를 무엇으로 읽을지입니다.
#[derive(Debug)]
pub enum BaseRead {
    // 기준 가지를 읽는다. git은 "읽은 것"을 말한다(가지 이름, 짧은 커밋, 커밋 시각, 원격들, from, fetched_at).
    Tree {
        source: TreeSource,
        git: GitInfo,
    },
    // 폴더 그대로 읽는다. (기준 가지를 적지 않았고, 원격의 기본 가지를 모르거나 git 저장소가 아니다)
    Folder,
    // 읽을 수 없다. branch는 찾으려던 가지 이름이다.
    Unreadable {
        reason: BaseUnreadable,
        branch: String,
    },
}

// 이 프로젝트의 저장소에 있는 원격들입니다. (원격이 바뀌었는지 볼 때와 기준 가지를 찾을 때 함께 씁니다)
// 원격으로 등록한 프로젝트는 폴더가 git 작업 폴더 안이면 그 저장소의 원격입니다. (꺼내져 있는 가지가 그 폴더를 추적하지 않아도)
// 원격 없이 등록한 프로젝트는 지금 규칙입니다. git_place가 NotGit이면 빈 목록입니다.
// 폴더의 파일 내용은 읽지 않습니다. 원격은 설정에 적힌 순서이고, 한 원격에 주소가 여럿이면 모두 담습니다.
pub fn project_remotes(folder: &Path, project: &ProjectConfig) -> anyhow::Result<Vec<RemoteInfo>> {
    if !in_project_repo(folder, project)? {
        return Ok(Vec::new());
    }
    repo_remotes(folder)
}

// 프로젝트 하나를 무엇으로 읽을지 정합니다. 규칙은 이렇습니다.
// 1. 폴더가 이 프로젝트의 저장소 안이 아니면, 기준 가지를 적었으면 Unreadable(NotGit), 아니면 Folder입니다.
// 2. 쓸 원격의 후보는 저장소의 원격 가운데 등록한 저장소와 같은 것입니다. origin이 먼저, 나머지는 이름 순입니다.
// 3. 기준 가지를 적었고 4번이 아니면, 후보 가운데 `refs/remotes/<원격>/<가지>`가 커밋으로 풀리는 첫 원격의 것입니다.
//    없으면(등록한 저장소와 같은 원격이 없을 때도) Unreadable(NotFetched)입니다.
// 4. 기준 가지를 적었고 저장소에 원격이 없고 원격 없이 등록한 프로젝트면 `refs/heads/<가지>`이고, 없으면 Unreadable(NoLocalBranch)입니다.
//    원격으로 등록한 프로젝트는 이 장비의 가지로 읽지 않습니다. (감싼 저장소가 원격 없는 다른 저장소일 수 있어서입니다) 3번으로 갑니다.
// 5. 기준 가지를 적지 않았으면, 후보 가운데 `refs/remotes/<원격>/HEAD`가 그 원격의 가지를 가리키고 그 가지가 커밋으로 풀리는
//    첫 원격의 그 가지입니다. 없으면 Folder입니다.
// 6. 등록한 하위 폴더가 그 커밋에 없으면 Unreadable(SubdirMissing)입니다.
// 적어 둔 기준 가지를 읽을 수 없을 때 폴더로 물러나지 않습니다.
// 기준 가지 이름이 base_problem에 걸리면 git에 넘기지 않고 오류입니다. (설정 검사가 먼저 거릅니다)
pub fn resolve_base(folder: &Path, project: &ProjectConfig) -> anyhow::Result<BaseRead> {
    let written = match project.base.as_deref() {
        Some(base) => match base_problem(base) {
            Some(problem) => bail!("기준 가지 이름을 쓸 수 없습니다: {problem}"),
            None => Some(base.trim()),
        },
        None => None,
    };
    // 1. 이 프로젝트의 저장소 안인지
    if !in_project_repo(folder, project)? {
        return Ok(match written {
            Some(branch) => unreadable(BaseUnreadable::NotGit, branch),
            None => BaseRead::Folder,
        });
    }
    let remotes = repo_remotes(folder)?;
    // 2. 등록한 저장소와 같은 원격
    let candidates = candidates(&remotes, project.remote.as_deref());

    let picked = match written {
        // 4. 원격이 없는 저장소에 원격 없이 등록한 프로젝트는 이 저장소의 가지를 읽습니다.
        Some(branch) if remotes.is_empty() && project.remote.is_none() => {
            match commit_of(folder, &format!("refs/heads/{branch}"))? {
                Some(commit) => Picked {
                    from: ReadFrom::LocalBase,
                    remote: None,
                    branch: branch.to_string(),
                    commit,
                },
                None => return Ok(unreadable(BaseUnreadable::NoLocalBranch, branch)),
            }
        }
        // 3. 받아 둔 원격 가지를 읽습니다.
        Some(branch) => match remote_branch(folder, &candidates, branch)? {
            Some(picked) => picked,
            None => return Ok(unreadable(BaseUnreadable::NotFetched, branch)),
        },
        // 5. 원격의 기본 가지를 읽습니다.
        None => match default_branch(folder, &candidates)? {
            Some(picked) => picked,
            None => return Ok(BaseRead::Folder),
        },
    };

    // 6. 등록한 하위 폴더가 그 커밋에 있어야 합니다.
    let prefix = project
        .subdir
        .as_deref()
        .unwrap_or("")
        .trim_matches('/')
        .to_string();
    if !prefix.is_empty() && !has_folder(folder, &picked.commit, &prefix)? {
        return Ok(unreadable(BaseUnreadable::SubdirMissing, &picked.branch));
    }

    // 7. 읽은 것의 git 요약입니다. 받아 온 때는 받아 둔 원격 가지를 읽을 때만 봅니다.
    let fetched_at = match &picked.remote {
        Some(remote) => fetch_time(folder, remote, &picked.branch, project.remote.as_deref())?,
        None => None,
    };
    let git = GitInfo {
        branch: Some(picked.branch),
        head: trimmed(run_git(folder, &["rev-parse", "--short", &picked.commit])?),
        remotes,
        last_commit_at: commit_time(folder, &picked.commit)?,
        from: picked.from,
        fetched_at,
    };
    Ok(BaseRead::Tree {
        source: TreeSource {
            repo: folder.to_path_buf(),
            commit: picked.commit,
            prefix,
        },
        git,
    })
}

// 읽기로 정한 커밋입니다. remote는 받아 둔 원격 가지를 읽을 때 그 원격의 이름입니다.
struct Picked {
    from: ReadFrom,
    remote: Option<String>,
    branch: String,
    commit: String,
}

fn unreadable(reason: BaseUnreadable, branch: &str) -> BaseRead {
    BaseRead::Unreadable {
        reason,
        branch: branch.to_string(),
    }
}

// 폴더를 감싼 저장소를 이 프로젝트의 저장소로 보는지입니다.
// 원격으로 등록한 프로젝트는 git 작업 폴더 안이면 됩니다. 원격 없이 등록한 프로젝트는 지금 규칙(git_place)입니다.
fn in_project_repo(folder: &Path, project: &ProjectConfig) -> anyhow::Result<bool> {
    if project.remote.is_some() {
        Ok(run_git(folder, &["rev-parse", "--is-inside-work-tree"])?
            .is_some_and(|out| out.trim() == "true"))
    } else {
        Ok(git_place(folder)? != GitPlace::NotGit)
    }
}

// 저장소의 원격입니다. 원래 저장된 주소를 읽습니다(insteadOf가 적용되기 전 값). collect_git이 읽는 것과 같습니다.
// 저장소 자신의 설정 파일만 읽습니다(`--local`). 전역·시스템 설정이나 끌어온 파일(include)에만 있는 원격은 세지 않습니다.
fn repo_remotes(folder: &Path) -> anyhow::Result<Vec<RemoteInfo>> {
    Ok(run_git(
        folder,
        &["config", "--local", "--get-regexp", r"^remote\..*\.url$"],
    )?
    .map(|out| parse_remotes(&out))
    .unwrap_or_default())
}

// 등록한 저장소와 같은 원격의 이름입니다. origin이 먼저, 나머지는 이름 순이고, 이름마다 한 번입니다.
// 원격 이름도 ref 이름에 넣어 git에 넘기므로, 가지 이름에 못 쓰는 글자가 있는 원격은 뺍니다.
// 한계: 로컬 경로 원격은 등록할 때 모두 "local"로 적혀 글자로 견주므로, 서로 다른 로컬 저장소의 원격도 같은 저장소로 봅니다.
fn candidates(remotes: &[RemoteInfo], registered: Option<&str>) -> Vec<String> {
    let mut names: Vec<String> = remotes
        .iter()
        .filter(|r| r.name.trim() == r.name && base_problem(&r.name).is_none())
        .filter(|r| same_repository(registered, Some(&r.url)))
        .map(|r| r.name.clone())
        .collect();
    // (origin이 아님, 이름) 순: false가 true보다 앞이라 origin이 먼저 옵니다.
    names.sort_by(|a, b| (a != "origin", a).cmp(&(b != "origin", b)));
    names.dedup();
    names
}

// 후보를 차례로 보아 `refs/remotes/<원격>/<가지>`가 커밋으로 풀리는 첫 원격의 것입니다.
fn remote_branch(
    folder: &Path,
    candidates: &[String],
    branch: &str,
) -> anyhow::Result<Option<Picked>> {
    for remote in candidates {
        if let Some(commit) = commit_of(folder, &format!("refs/remotes/{remote}/{branch}"))? {
            return Ok(Some(Picked {
                from: ReadFrom::RemoteBase,
                remote: Some(remote.clone()),
                branch: branch.to_string(),
                commit,
            }));
        }
    }
    Ok(None)
}

// 후보를 차례로 보아 `refs/remotes/<원격>/HEAD`가 그 원격의 가지를 가리키고, 그 가지가 커밋으로 풀리는 첫 원격의 것입니다.
fn default_branch(folder: &Path, candidates: &[String]) -> anyhow::Result<Option<Picked>> {
    for remote in candidates {
        let Some(target) = trimmed(run_git(
            folder,
            &["symbolic-ref", "-q", &format!("refs/remotes/{remote}/HEAD")],
        )?) else {
            continue;
        };
        let Some(branch) = target.strip_prefix(&format!("refs/remotes/{remote}/")) else {
            continue;
        };
        if base_problem(branch).is_some() {
            continue;
        }
        if let Some(picked) = remote_branch(folder, std::slice::from_ref(remote), branch)? {
            return Ok(Some(picked));
        }
    }
    Ok(None)
}

// 깨끗한 복사본에서 읽은 가지와 그 커밋입니다. last_commit_at은 그 커밋의 시각이고, fetched_at은 그 가지를 받아 온 때입니다(모르면 None).
#[derive(Debug)]
pub struct CopyRead {
    pub branch: String,
    pub commit: String,
    pub fetched_at: Option<DateTime<Utc>>,
    pub last_commit_at: Option<DateTime<Utc>>,
}

// 깨끗한 복사본에서 읽을 가지와 그 커밋입니다(받아 둔 가지만 읽습니다). 읽기만 하고, 풀리지 않으면 None입니다.
// copy는 복사본의 폴더 그대로입니다(git이 그 윗폴더를 넘어 저장소를 찾지 않습니다). url은 받아 온 때를 볼 때 견줄 등록한 주소입니다.
// 가지는 기준 가지를 적었으면 그것, 아니면 `refs/remotes/origin/HEAD`가 가리키는 것이고, 이름 검사(base_problem)를 지나야 합니다.
pub fn read_copy(copy: &Path, base: Option<&str>, url: &str) -> Option<CopyRead> {
    let branch = match base {
        Some(base) => base.trim().to_string(),
        None => {
            let head = run_git(copy, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]);
            trimmed(head.ok().flatten())?
                .strip_prefix("refs/remotes/origin/")?
                .to_string()
        }
    };
    if base_problem(&branch).is_some() {
        return None;
    }
    let commit = commit_of(copy, &format!("refs/remotes/origin/{branch}"))
        .ok()
        .flatten()
        .filter(|commit| is_full_hash(commit))?;
    Some(CopyRead {
        fetched_at: fetch_time(copy, "origin", &branch, Some(url))
            .ok()
            .flatten(),
        last_commit_at: commit_time(copy, &commit).ok().flatten(),
        branch,
        commit,
    })
}

// 전체 ref 이름이 가리키는 커밋의 전체 해시입니다. 없거나 커밋이 아니면 None입니다.
fn commit_of(folder: &Path, full_ref: &str) -> anyhow::Result<Option<String>> {
    Ok(trimmed(run_git(
        folder,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{full_ref}^{{commit}}"),
        ],
    )?))
}

// 커밋에 저장소 뿌리 기준 폴더 prefix가 있는지 봅니다. 경로는 글자 그대로 봅니다(`--literal-pathspecs`).
pub(crate) fn has_folder(folder: &Path, commit: &str, prefix: &str) -> anyhow::Result<bool> {
    let Some(out) = run_git(
        folder,
        &[
            "--literal-pathspecs",
            "ls-tree",
            "-z",
            "--full-tree",
            commit,
            "--",
            prefix,
        ],
    )?
    else {
        return Ok(false);
    };
    // 항목은 `<모드> <종류> <해시>\t<경로>\0`입니다. 경로가 꼭 같은 폴더(tree)여야 합니다.
    Ok(out.split('\0').any(|record| {
        record.split_once('\t').is_some_and(|(meta, path)| {
            path == prefix && meta.split_whitespace().nth(1) == Some("tree")
        })
    }))
}

// 커밋의 시각입니다. 읽지 못하면 None입니다.
fn commit_time(folder: &Path, commit: &str) -> anyhow::Result<Option<DateTime<Utc>>> {
    Ok(trimmed(run_git(
        folder,
        &["log", "-1", "--format=%cI", commit, "--"],
    )?)
    .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
    .map(|t| t.with_timezone(&Utc)))
}

// 받아 둔 원격 가지 `<remote>/<branch>`를 받아 온 때입니다. 아래 (a)·(b) 가운데 가장 나중 때입니다.
// (a) 저장소의 FETCH_HEAD들 가운데 등록한 저장소에서 그 가지를 받아 온 줄이 있는 것이 바뀐 때. (새 커밋이 없던 받아 오기도 셉니다)
//     원격 가지는 저장소의 모든 작업 폴더가 함께 쓰므로, 본 작업 폴더와 연결된 작업 폴더(worktree)의 FETCH_HEAD를 모두 봅니다.
// (b) 그 원격 가지의 기록(reflog)의 마지막 때. (push로 원격 가지가 바뀐 것도 여기 남습니다)
// (c) 둘 다 없으면 `refs/remotes/<remote>/HEAD`의 기록의 마지막 때입니다. 복제(clone)는 FETCH_HEAD도 원격 가지의 기록도 남기지 않고
//     여기에만 "clone: from …"을 남깁니다. 그때 원격의 가지들을 받아 왔으니, 기준 가지를 받아 온 때는 적어도 그때입니다.
//     다른 가지만 받아 온 것이 기준 가지를 새로 받아 온 것처럼 보이지 않게, (a)·(b)가 있으면 쓰지 않습니다.
// 셋 다 없으면 모릅니다(None).
fn fetch_time(
    folder: &Path,
    remote: &str,
    branch: &str,
    registered: Option<&str>,
) -> anyhow::Result<Option<DateTime<Utc>>> {
    let fetched = fetch_head_time(folder, branch, registered)?;
    let logged = reflog_time(folder, &format!("refs/remotes/{remote}/{branch}"))?;
    match fetched.into_iter().chain(logged).max() {
        Some(at) => Ok(Some(at)),
        None => reflog_time(folder, &format!("refs/remotes/{remote}/HEAD")),
    }
}

// 저장소의 FETCH_HEAD들 가운데, 이 가지를 등록한 저장소에서 받아 온 줄을 담은 것이 바뀐 가장 나중 때입니다.
fn fetch_head_time(
    folder: &Path,
    branch: &str,
    registered: Option<&str>,
) -> anyhow::Result<Option<DateTime<Utc>>> {
    Ok(fetch_head_files(folder)?
        .iter()
        .filter_map(|path| {
            let (modified, text) = read_with_time(path)?;
            fetch_head_names(&text, branch, registered).then_some(modified)
        })
        .max())
}

// 저장소의 FETCH_HEAD 자리들입니다. 공통 git 폴더(본 작업 폴더의 것)와 `worktrees/*/`(연결된 작업 폴더마다)의 것입니다.
// 공통 git 폴더의 자리는 git에게 묻습니다. 프로젝트 폴더가 연결된 작업 폴더여도 같은 곳이 나옵니다. 목록만 읽습니다.
fn fetch_head_files(folder: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let Some(common) = run_git(folder, &["rev-parse", "--git-common-dir"])? else {
        return Ok(Vec::new());
    };
    // 상대 경로면 git을 돌린 폴더 기준입니다. (절대 경로면 join이 그 경로를 그대로 씁니다)
    let common = folder.join(common.trim_end_matches(['\n', '\r']));
    let mut files = vec![common.join("FETCH_HEAD")];
    if let Ok(entries) = std::fs::read_dir(common.join("worktrees")) {
        files.extend(
            entries
                .flatten()
                .map(|entry| entry.path().join("FETCH_HEAD")),
        );
    }
    Ok(files)
}

// 파일의 수정 시각과 내용을 같은 파일에서 함께 읽습니다. 없거나 읽지 못하면 None입니다. (읽기만 합니다)
fn read_with_time(path: &Path) -> Option<(DateTime<Utc>, String)> {
    let mut file = std::fs::File::open(path).ok()?;
    let modified = file.metadata().and_then(|m| m.modified()).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some((
        DateTime::<Utc>::from(modified),
        String::from_utf8_lossy(&bytes).into_owned(),
    ))
}

// FETCH_HEAD의 글에 가지 branch를 등록한 저장소에서 받아 온 줄이 있는지 봅니다.
// 줄은 `<해시>\t[not-for-merge]\tbranch '<가지>' of <주소>`입니다. 태그나 주소만 있는 줄은 가지가 아닙니다.
// 주소는 등록할 때처럼 가려(classify_remote) same_repository로 견줍니다. 등록한 주소가 없으면 견줄 수 없어 세지 않습니다.
fn fetch_head_names(text: &str, branch: &str, registered: Option<&str>) -> bool {
    let Some(registered) = registered else {
        return false;
    };
    text.lines().any(|line| {
        let Some(note) = line.splitn(3, '\t').nth(2) else {
            return false;
        };
        // 가지 이름에는 공백이 없어서, 처음 나오는 "' of "가 이름의 끝입니다.
        let Some((name, url)) = note
            .strip_prefix("branch '")
            .and_then(|rest| rest.split_once("' of "))
        else {
            return false;
        };
        let url = url.trim();
        name == branch
            && !url.is_empty()
            && same_repository(Some(registered), Some(&classify_remote("", url).url))
    })
}

// 원격 가지 기록(reflog)의 마지막 때입니다. 기록이 없으면 None입니다.
// `--date=unix`이면 기록의 이름이 `<ref>@{<초>}`로 나옵니다. (커밋의 시각이 아니라 기록한 때입니다)
fn reflog_time(folder: &Path, full_ref: &str) -> anyhow::Result<Option<DateTime<Utc>>> {
    let out = run_git(
        folder,
        &[
            "log",
            "-g",
            "-n",
            "1",
            "--date=unix",
            "--format=%gD",
            full_ref,
            "--",
        ],
    )?;
    Ok(out.and_then(|out| {
        let seconds = out
            .trim()
            .rsplit_once("@{")?
            .1
            .strip_suffix('}')?
            .parse::<i64>()
            .ok()?;
        Utc.timestamp_opt(seconds, 0).single()
    }))
}

// 출력을 다듬어서, 비어 있으면 None으로 만듭니다.
fn trimmed(out: Option<String>) -> Option<String> {
    out.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

// (테스트) 임시 폴더에 원격(bare 저장소)과 복제한 작업 폴더를 만들어, 규칙대로 기준 가지를 고르는지 봅니다.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::git::{GitPlace, classify_remote, git_place, run_git};
    use crate::collect::source::Source;
    use crate::model::Scope;
    use crate::testutil::{commit_all, git_cmd, git_command, git_out, include_remote};
    use chrono::{Duration, TimeZone};
    use std::path::{Path, PathBuf};

    // 원격(bare 저장소)의 경로입니다.
    fn remote_path(t: &Path) -> String {
        t.join("remote.git").to_str().unwrap().to_string()
    }

    // 등록할 때처럼 가린 원격 주소입니다. (로컬 원격은 "local")
    fn registered(raw: &str) -> String {
        classify_remote("origin", raw).url
    }

    // 임시 폴더에 "원격"(bare 저장소)과 씨앗 저장소(seed)를 만듭니다. 원격의 main에는 files가 있습니다.
    fn remote_with(files: &[(&str, &str)]) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        git_cmd(
            t.path(),
            &["init", "-q", "--bare", "-b", "main", "remote.git"],
        );
        let seed = t.path().join("seed");
        std::fs::create_dir(&seed).unwrap();
        git_cmd(&seed, &["init", "-q"]);
        commit_all(&seed, files);
        git_cmd(&seed, &["push", "-q", "../remote.git", "main"]);
        t
    }

    fn remote_only() -> tempfile::TempDir {
        remote_with(&[("requirements.txt", "flask==3.0.0\n")])
    }

    // 원격을 name 폴더로 복제합니다. 돌려주는 것: (작업 폴더 경로, 원격 주소 글)
    fn clone_remote(t: &Path, name: &str) -> (PathBuf, String) {
        git_cmd(t, &["clone", "-q", "remote.git", name]);
        (t.join(name), registered(&remote_path(t)))
    }

    // 임시 폴더에 "원격"(bare 저장소)과 그것을 복제한 작업 폴더를 만듭니다. 원격의 main에는 requirements.txt가 있습니다.
    // 돌려주는 것: (임시 폴더, 작업 폴더 경로, 원격 주소 글)
    fn cloned() -> (tempfile::TempDir, PathBuf, String) {
        let t = remote_only();
        let (work, url) = clone_remote(t.path(), "work");
        (t, work, url)
    }

    // 씨앗 저장소에서 가지 branch에 파일 하나를 더 커밋해 원격으로 보냅니다. 가지가 없으면 main에서 만듭니다.
    fn push_commit(t: &Path, branch: &str, file: &str) {
        let seed = t.join("seed");
        if git_out(&seed, &["branch", "--list", branch])
            .trim()
            .is_empty()
        {
            git_cmd(&seed, &["checkout", "-q", "-b", branch, "main"]);
        } else {
            git_cmd(&seed, &["checkout", "-q", branch]);
        }
        commit_all(&seed, &[(file, branch)]);
        git_cmd(&seed, &["push", "-q", "../remote.git", branch]);
        git_cmd(&seed, &["checkout", "-q", "main"]);
    }

    // 커밋 시각을 2020-01-01로 둔 커밋을 씨앗 저장소의 main에 더해 원격으로 보냅니다.
    fn push_old_commit(t: &Path) {
        let seed = t.join("seed");
        std::fs::write(seed.join("old.txt"), "old").unwrap();
        git_cmd(&seed, &["add", "old.txt"]);
        // 기본 도우미 명령에 커밋 시각만 더합니다. (git 변수 정리와 설정은 도우미가 합니다)
        let status = git_command(&seed)
            .args(["commit", "-q", "-m", "old"])
            .env("GIT_AUTHOR_DATE", "2020-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
            .status()
            .unwrap();
        assert!(status.success());
        git_cmd(&seed, &["push", "-q", "../remote.git", "main"]);
    }

    fn project(remote: Option<&str>, subdir: Option<&str>, base: Option<&str>) -> ProjectConfig {
        ProjectConfig {
            name: "demo".to_string(),
            scope: Scope::Company,
            remote: remote.map(str::to_string),
            subdir: subdir.map(str::to_string),
            base: base.map(str::to_string),
            path: None,
            kind: None,
            deployed: None,
            auto_fix: None,
            handoff: None,
            key: None,
        }
    }

    fn rev(dir: &Path, name: &str) -> String {
        git_out(dir, &["rev-parse", name]).trim().to_string()
    }

    // Tree이면 (읽을 곳, git 요약)을 꺼냅니다. 아니면 panic합니다.
    fn tree(read: BaseRead) -> (TreeSource, GitInfo) {
        match read {
            BaseRead::Tree { source, git } => (source, git),
            other => panic!("Tree가 아닙니다: {other:?}"),
        }
    }

    // Unreadable이면 (까닭, 찾으려던 가지)를 꺼냅니다. 아니면 panic합니다.
    fn unreadable(read: BaseRead) -> (BaseUnreadable, String) {
        match read {
            BaseRead::Unreadable { reason, branch } => (reason, branch),
            other => panic!("Unreadable이 아닙니다: {other:?}"),
        }
    }

    fn is_folder(read: &BaseRead) -> bool {
        matches!(read, BaseRead::Folder)
    }

    // 파일의 수정 시각을 days일 전으로 돌립니다.
    fn age_file(path: &Path, days: u64) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(
                std::time::SystemTime::now() - std::time::Duration::from_secs(days * 24 * 60 * 60),
            )
            .unwrap();
    }

    // 지금에서 1분 안인지입니다.
    fn just_now(at: DateTime<Utc>) -> bool {
        (Utc::now() - at).abs() < Duration::minutes(1)
    }

    // 복제할 때 원격 HEAD의 기록(reflog)에 남은 "clone: from …"의 자리입니다.
    fn clone_log(work: &Path) -> PathBuf {
        work.join(".git/logs/refs/remotes/origin/HEAD")
    }

    // 기록(reflog) 파일의 줄마다 적힌 때를 days일 전으로 돌립니다.
    // 줄은 `<옛 해시> <새 해시> <이름> <메일> <초> <시간대>\t<글>`입니다.
    fn age_reflog(path: &Path, days: i64) {
        let at = (Utc::now() - Duration::days(days)).timestamp().to_string();
        let text = std::fs::read_to_string(path).unwrap();
        let aged: Vec<String> = text
            .lines()
            .map(|line| {
                let (who, note) = line.split_once('\t').unwrap();
                let mut words: Vec<&str> = who.split(' ').collect();
                let seconds = words.len() - 2;
                words[seconds] = &at;
                format!("{}\t{note}\n", words.join(" "))
            })
            .collect();
        std::fs::write(path, aged.concat()).unwrap();
    }

    #[test]
    fn names_git_would_misread_are_refused() {
        for ok in ["main", "release/2026", "demo-branch", "v1.2"] {
            assert_eq!(base_problem(ok), None, "{ok}");
        }
        assert_eq!(base_problem("  "), Some("기준 가지 이름을 입력하세요"));
        for bad in [
            "-x",
            "--upload-pack=x",
            "a b",
            "a..b",
            "a:b",
            "a~1",
            "a^",
            "a?",
            "a*",
            "a[",
            "a\\b",
            "/a",
            "a/",
            "a.lock",
            "a@{1}",
            "HEAD",
            "@",
        ] {
            assert_eq!(
                base_problem(bad),
                Some("가지 이름으로 쓸 수 없는 글자가 있습니다"),
                "{bad}"
            );
        }
        // 제어 글자도 쓸 수 없습니다. 앞뒤 공백은 떼고 봅니다.
        assert_eq!(
            base_problem("a\tb"),
            Some("가지 이름으로 쓸 수 없는 글자가 있습니다")
        );
        assert_eq!(base_problem(" main "), None);
    }

    #[test]
    fn without_a_written_base_the_remote_default_branch_is_read() {
        let (_t, work, url) = cloned();
        git_cmd(&work, &["checkout", "-q", "-b", "work"]);
        commit_all(&work, &[("requirements.txt", "django==5.0\n")]);
        let main = rev(&work, "origin/main");
        assert_ne!(rev(&work, "HEAD"), main);

        let (source, git) = tree(resolve_base(&work, &project(Some(&url), None, None)).unwrap());
        assert_eq!(git.from, ReadFrom::RemoteBase);
        assert_eq!(git.branch.as_deref(), Some("main"));
        assert_eq!(source.commit, main);
        assert_eq!(source.prefix, "");
        assert_eq!(source.repo, work);
        let short = git_out(&work, &["rev-parse", "--short", &main]);
        assert_eq!(git.head.as_deref(), Some(short.trim()));
        let committed = git_out(&work, &["log", "-1", "--format=%cI", &main]);
        assert_eq!(
            git.last_commit_at,
            Some(
                DateTime::parse_from_rfc3339(committed.trim())
                    .unwrap()
                    .with_timezone(&Utc)
            )
        );
        // 원격은 저장소의 원격 전체입니다.
        let names: Vec<&str> = git.remotes.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["origin"]);
        // 읽는 것은 작업 폴더가 아니라 원격의 main입니다.
        assert_eq!(
            Source::Tree(source)
                .read("requirements.txt", 1 << 20)
                .as_deref(),
            Some("flask==3.0.0\n")
        );
    }

    #[test]
    fn a_written_base_reads_that_remote_branch() {
        let t = remote_only();
        push_commit(t.path(), "release", "release.txt");
        let (work, url) = clone_remote(t.path(), "work");

        let (source, git) =
            tree(resolve_base(&work, &project(Some(&url), None, Some("release"))).unwrap());
        assert_eq!(git.branch.as_deref(), Some("release"));
        assert_eq!(git.from, ReadFrom::RemoteBase);
        assert_eq!(source.commit, rev(&work, "origin/release"));
        assert_ne!(source.commit, rev(&work, "origin/main"));

        // 받아 둔 적 없는 가지(오타)는 읽을 수 없습니다. 폴더로 물러나지 않습니다.
        assert_eq!(
            unreadable(resolve_base(&work, &project(Some(&url), None, Some("relase"))).unwrap()),
            (BaseUnreadable::NotFetched, "relase".to_string())
        );
        // 이 장비에만 있는 가지도 받아 둔 원격 가지가 아니라서 읽지 않습니다.
        git_cmd(&work, &["checkout", "-q", "-b", "feature"]);
        assert_eq!(
            unreadable(resolve_base(&work, &project(Some(&url), None, Some("feature"))).unwrap()),
            (BaseUnreadable::NotFetched, "feature".to_string())
        );
    }

    #[test]
    fn an_unknown_default_branch_falls_back_to_the_folder_only_when_no_base_is_written() {
        let t = remote_only();
        let work = t.path().join("work");
        std::fs::create_dir(&work).unwrap();
        git_cmd(&work, &["init", "-q"]);
        git_cmd(&work, &["remote", "add", "origin", &remote_path(t.path())]);
        // 새 git은 받아 올 때 origin/HEAD를 만들기도 해서, 만들지 않게 하고 받아 옵니다.
        git_cmd(
            &work,
            &[
                "-c",
                "remote.origin.followRemoteHEAD=never",
                "fetch",
                "-q",
                "origin",
            ],
        );
        assert!(
            run_git(&work, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"])
                .unwrap()
                .is_none()
        );
        let url = registered(&remote_path(t.path()));

        assert!(is_folder(
            &resolve_base(&work, &project(Some(&url), None, None)).unwrap()
        ));
        let (source, git) =
            tree(resolve_base(&work, &project(Some(&url), None, Some("main"))).unwrap());
        assert_eq!(git.from, ReadFrom::RemoteBase);
        assert_eq!(source.commit, rev(&work, "origin/main"));
    }

    #[test]
    fn a_repository_without_remotes_reads_the_local_branch_by_name() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        let main = commit_all(t.path(), &[("requirements.txt", "flask==3.0.0\n")]);
        git_cmd(t.path(), &["checkout", "-q", "-b", "work"]);
        commit_all(t.path(), &[("requirements.txt", "django==5.0\n")]);

        let (source, git) =
            tree(resolve_base(t.path(), &project(None, None, Some("main"))).unwrap());
        assert_eq!(git.from, ReadFrom::LocalBase);
        assert_eq!(git.fetched_at, None);
        assert_eq!(git.branch.as_deref(), Some("main"));
        assert!(git.remotes.is_empty());
        assert_eq!(source.commit, main);

        assert_eq!(
            unreadable(resolve_base(t.path(), &project(None, None, Some("nope"))).unwrap()),
            (BaseUnreadable::NoLocalBranch, "nope".to_string())
        );
        assert!(is_folder(
            &resolve_base(t.path(), &project(None, None, None)).unwrap()
        ));
    }

    // 끌어온 파일(include)에만 원격이 있는 저장소는 원격이 없는 저장소입니다. 원격 없이 등록한 프로젝트의 기준 가지는
    // 이 저장소의 가지에서 읽습니다. (그 원격을 저장소의 원격으로 셌다면 받아 둔 원격 가지를 찾다가 NotFetched였습니다)
    #[test]
    fn a_remote_outside_the_repository_config_does_not_stop_the_local_branch() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        let main = commit_all(t.path(), &[("requirements.txt", "flask==3.0.0\n")]);
        include_remote(t.path(), "inc", "https://example.com/demo/inc.git");

        let (source, git) =
            tree(resolve_base(t.path(), &project(None, None, Some("main"))).unwrap());
        assert_eq!(git.from, ReadFrom::LocalBase);
        assert!(git.remotes.is_empty(), "{:?}", git.remotes);
        assert_eq!(source.commit, main);
    }

    #[test]
    fn a_plain_folder_reads_as_folder_or_refuses_a_written_base() {
        let plain = tempfile::tempdir().unwrap();
        std::fs::write(plain.path().join("package.json"), "{}").unwrap();
        for remote in [None, Some("https://example.com/demo/app.git")] {
            assert!(is_folder(
                &resolve_base(plain.path(), &project(remote, None, None)).unwrap()
            ));
            assert_eq!(
                unreadable(
                    resolve_base(plain.path(), &project(remote, None, Some("main"))).unwrap()
                ),
                (BaseUnreadable::NotGit, "main".to_string())
            );
        }
    }

    #[test]
    fn a_registered_sub_folder_is_looked_up_on_the_base() {
        let t = remote_with(&[
            ("requirements.txt", "flask==3.0.0\n"),
            ("apps/web/package.json", r#"{"name":"web"}"#),
        ]);
        let (work, url) = clone_remote(t.path(), "work");
        let web = work.join("apps/web");
        let registered_web = project(Some(&url), Some("apps/web"), None);

        let (source, git) = tree(resolve_base(&web, &registered_web).unwrap());
        assert_eq!(source.prefix, "apps/web");
        assert_eq!(git.branch.as_deref(), Some("main"));
        assert_eq!(
            Source::Tree(source.clone())
                .files()
                .unwrap()
                .into_iter()
                .map(|f| f.rel)
                .collect::<Vec<_>>(),
            ["package.json"]
        );

        // 작업 가지에서 apps/web을 추적에서 빼도(폴더는 남김) 기준 가지에서 찾습니다.
        git_cmd(&work, &["checkout", "-q", "-b", "work"]);
        git_cmd(&work, &["rm", "-r", "-q", "--cached", "apps/web"]);
        git_cmd(&work, &["commit", "-q", "-m", "untrack web"]);
        assert!(web.join("package.json").exists());
        assert_eq!(git_place(&web).unwrap(), GitPlace::NotGit);
        let (again, _) = tree(resolve_base(&web, &registered_web).unwrap());
        assert_eq!(again, source);

        // 기준 가지에 없는 하위 폴더는 읽을 수 없습니다.
        let none = work.join("apps/none");
        std::fs::create_dir_all(&none).unwrap();
        std::fs::write(none.join("package.json"), "{}").unwrap();
        assert_eq!(
            unreadable(resolve_base(&none, &project(Some(&url), Some("apps/none"), None)).unwrap()),
            (BaseUnreadable::SubdirMissing, "main".to_string())
        );
    }

    #[test]
    fn among_several_matching_remotes_origin_wins_then_the_first_by_name_that_has_the_branch() {
        let t = remote_only();
        push_commit(t.path(), "release", "one.txt");
        let raw = remote_path(t.path());
        let url = registered(&raw);
        let dir = t.path().join("multi");
        std::fs::create_dir(&dir).unwrap();
        git_cmd(&dir, &["init", "-q"]);
        // origin 없이 "b"와 "a"가 같은 저장소를 가리킵니다. "b"를 먼저 답니다.
        git_cmd(&dir, &["remote", "add", "b", &raw]);
        git_cmd(&dir, &["remote", "add", "a", &raw]);
        let release = project(Some(&url), None, Some("release"));
        let read = || tree(resolve_base(&dir, &release).unwrap()).0.commit;

        // "b"만 release를 받아 두었습니다.
        git_cmd(&dir, &["fetch", "-q", "b"]);
        assert_eq!(read(), rev(&dir, "refs/remotes/b/release"));

        // 원격의 release가 앞으로 간 뒤 "a"도 받아 두면 이름 순으로 "a"의 것입니다.
        push_commit(t.path(), "release", "two.txt");
        git_cmd(&dir, &["fetch", "-q", "a"]);
        let a = rev(&dir, "refs/remotes/a/release");
        assert_ne!(a, rev(&dir, "refs/remotes/b/release"));
        assert_eq!(read(), a);

        // origin이 있으면 origin의 것입니다.
        push_commit(t.path(), "release", "three.txt");
        git_cmd(&dir, &["remote", "add", "origin", &raw]);
        git_cmd(&dir, &["fetch", "-q", "origin"]);
        let origin = rev(&dir, "refs/remotes/origin/release");
        assert_ne!(origin, a);
        assert_eq!(read(), origin);
    }

    #[test]
    fn remotes_of_another_repository_are_not_candidates() {
        let t = remote_only();
        let (work, _) = clone_remote(t.path(), "work");
        // 원격 주소가 등록한 저장소와 다르면 그 원격의 가지는 읽지 않습니다.
        let other = project(
            Some("https://example.com/demo/other.git"),
            None,
            Some("main"),
        );
        assert_eq!(
            unreadable(resolve_base(&work, &other).unwrap()),
            (BaseUnreadable::NotFetched, "main".to_string())
        );
        let other_default = project(Some("https://example.com/demo/other.git"), None, None);
        assert!(is_folder(&resolve_base(&work, &other_default).unwrap()));
    }

    #[test]
    fn a_base_name_git_would_misread_never_reaches_git() {
        let (_t, work, url) = cloned();
        for bad in ["--upload-pack=x", "main..HEAD", "main@{1}", ""] {
            assert!(
                resolve_base(&work, &project(Some(&url), None, Some(bad))).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_fetch_time_is_about_the_base_branch() {
        let (_t, work, url) = cloned();
        // 원격에 work 가지를 만들어 둡니다. (나중에 그 가지만 받아 옵니다)
        git_cmd(&work, &["push", "-q", "origin", "main:work"]);
        let main = project(Some(&url), None, Some("main"));
        let fetched_at = || tree(resolve_base(&work, &main).unwrap()).1.fetched_at;

        // 새 커밋이 없어도 받아 왔으면 방금입니다.
        git_cmd(&work, &["fetch", "-q", "origin"]);
        let at = fetched_at().expect("받아 온 시각");
        assert!(just_now(at), "{at}");

        // FETCH_HEAD의 수정 시각을 10일 전으로 돌립니다. (새 커밋이 없어 원격 가지의 기록은 없습니다)
        // 복제한 때(방금)는 다른 둘이 없을 때만 쓰므로, FETCH_HEAD의 때가 그대로 나옵니다.
        age_file(&work.join(".git/FETCH_HEAD"), 10);
        let at = fetched_at().expect("받아 온 시각");
        assert!(
            (Utc::now() - Duration::days(10) - at).abs() < Duration::minutes(1),
            "{at}"
        );

        // 다른 가지만 받아 온 것은 main을 받아 온 것으로 세지 않습니다.
        // 그러면 main은 복제할 때 받아 온 것이라, 복제한 때를 20일 전으로 돌려 둡니다.
        age_reflog(&clone_log(&work), 20);
        git_cmd(&work, &["fetch", "-q", "origin", "work"]);
        assert!(
            fetched_at().is_none_or(|at| !just_now(at)),
            "{:?}",
            fetched_at()
        );
        let at = fetched_at().expect("복제한 때");
        assert!(
            (Utc::now() - Duration::days(20) - at).abs() < Duration::minutes(1),
            "{at}"
        );
    }

    // 복제는 FETCH_HEAD도, 원격 가지의 기록도 남기지 않습니다. 원격 HEAD의 기록에 남은 복제한 때를 받아 온 때로 씁니다.
    #[test]
    fn a_fresh_clone_was_fetched_when_it_was_cloned() {
        let (_t, work, url) = cloned();
        assert!(!work.join(".git/FETCH_HEAD").exists());
        assert!(!work.join(".git/logs/refs/remotes/origin/main").exists());
        let fetched_at = |base: Option<&str>| {
            tree(resolve_base(&work, &project(Some(&url), None, base)).unwrap())
                .1
                .fetched_at
        };
        for base in [None, Some("main")] {
            let at = fetched_at(base).expect("받아 온 시각");
            assert!(just_now(at), "{base:?}: {at}");
        }

        // 셋 다 없으면 모릅니다.
        std::fs::remove_file(clone_log(&work)).unwrap();
        for base in [None, Some("main")] {
            assert_eq!(fetched_at(base), None, "{base:?}");
        }
    }

    #[test]
    fn without_a_matching_fetch_head_line_the_remote_branch_log_tells_the_time() {
        let (t, work, url) = cloned();
        let main = project(Some(&url), None, Some("main"));
        // 복제할 때 남은 원격 HEAD의 기록을 지우면, 받아 온 적이 없어 알 수 없습니다.
        std::fs::remove_file(clone_log(&work)).unwrap();
        assert_eq!(tree(resolve_base(&work, &main).unwrap()).1.fetched_at, None);

        // 원격 main에 오래된 시각의 커밋이 생기고, 받아 오면 원격 가지의 기록에 받아 온 때가 남습니다.
        push_old_commit(t.path());
        git_cmd(&work, &["fetch", "-q", "origin"]);
        std::fs::remove_file(work.join(".git/FETCH_HEAD")).unwrap();
        let (_, git) = tree(resolve_base(&work, &main).unwrap());
        assert_eq!(
            git.last_commit_at,
            Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap())
        );
        let at = git.fetched_at.expect("받아 온 시각");
        assert!(just_now(at), "{at}");
    }

    // 원격 가지는 저장소의 모든 작업 폴더가 함께 씁니다. 연결된 작업 폴더에서 받아 온 것도 본 작업 폴더의 받아 온 때입니다.
    #[test]
    fn a_fetch_in_a_linked_worktree_counts_for_the_main_worktree() {
        let (t, work, url) = cloned();
        let main = project(Some(&url), None, Some("main"));
        let fetched_at = |dir: &Path| tree(resolve_base(dir, &main).unwrap()).1.fetched_at;
        // 본 작업 폴더의 FETCH_HEAD는 main을 적고 있지만 10일 전 것입니다.
        git_cmd(&work, &["fetch", "-q", "origin"]);
        age_file(&work.join(".git/FETCH_HEAD"), 10);
        git_cmd(
            &work,
            &["worktree", "add", "-q", "../linked", "-b", "linked"],
        );
        let linked = t.path().join("linked");
        let at = fetched_at(&work).expect("받아 온 시각");
        assert!(!just_now(at), "{at}");

        // 연결된 작업 폴더에서 받아 옵니다. (새 커밋이 없어 원격 가지의 기록은 그대로입니다)
        git_cmd(&linked, &["fetch", "-q", "origin"]);
        for dir in [&work, &linked] {
            let at = fetched_at(dir).expect("받아 온 시각");
            assert!(just_now(at), "{}: {at}", dir.display());
        }
    }

    // 프로젝트 폴더가 연결된 작업 폴더(의 하위 폴더)여도 본 작업 폴더에서 받아 온 것을 셉니다.
    #[test]
    fn a_project_in_a_linked_worktree_sees_a_fetch_in_the_main_worktree() {
        let t = remote_with(&[
            ("requirements.txt", "flask==3.0.0\n"),
            ("apps/web/package.json", "{}"),
        ]);
        let (work, url) = clone_remote(t.path(), "work");
        git_cmd(
            &work,
            &["worktree", "add", "-q", "../linked", "-b", "linked"],
        );
        let web = t.path().join("linked/apps/web");
        let main = project(Some(&url), Some("apps/web"), Some("main"));
        // 복제할 때 남은 원격 HEAD의 기록을 지워, 받아 온 때를 모르는 데서 시작합니다.
        std::fs::remove_file(clone_log(&work)).unwrap();
        assert_eq!(tree(resolve_base(&web, &main).unwrap()).1.fetched_at, None);

        git_cmd(&work, &["fetch", "-q", "origin"]);
        let at = tree(resolve_base(&web, &main).unwrap())
            .1
            .fetched_at
            .expect("받아 온 시각");
        assert!(just_now(at), "{at}");
    }

    // FETCH_HEAD가 그 가지를 적고 있어도, 원격 가지가 그 뒤에 바뀌었으면(예: push) 더 나중 때입니다.
    #[test]
    fn a_newer_remote_branch_log_beats_an_old_fetch_head() {
        let (_t, work, url) = cloned();
        let main = project(Some(&url), None, Some("main"));
        git_cmd(&work, &["fetch", "-q", "origin"]);
        age_file(&work.join(".git/FETCH_HEAD"), 10);
        // push는 FETCH_HEAD를 건드리지 않고 원격 가지(refs/remotes/origin/main)와 그 기록만 바꿉니다.
        commit_all(&work, &[("pushed.txt", "pushed")]);
        git_cmd(&work, &["push", "-q", "origin", "main"]);
        let at = tree(resolve_base(&work, &main).unwrap())
            .1
            .fetched_at
            .expect("받아 온 시각");
        assert!(just_now(at), "{at}");
    }

    // 등록 정보에 원격이 있는 프로젝트는 이 장비의 가지로 읽지 않습니다. (감싼 저장소가 원격 없는 다른 저장소여도)
    #[test]
    fn a_project_registered_with_a_remote_never_reads_a_local_branch() {
        let home = tempfile::tempdir().unwrap();
        git_cmd(home.path(), &["init", "-q"]);
        commit_all(home.path(), &[("notes.txt", "1")]);
        let app = home.path().join("work/demo-app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("package.json"), "{}").unwrap();
        let registered = Some("https://example.com/demo/app.git");
        for dir in [app.as_path(), home.path()] {
            assert_eq!(
                unreadable(resolve_base(dir, &project(registered, None, Some("main"))).unwrap()),
                (BaseUnreadable::NotFetched, "main".to_string()),
                "{}",
                dir.display()
            );
            assert!(is_folder(
                &resolve_base(dir, &project(registered, None, None)).unwrap()
            ));
        }
    }

    #[test]
    fn only_a_fetch_head_line_for_the_base_from_the_registered_repository_counts() {
        let text = "1111111111111111111111111111111111111111\t\tbranch 'main' of https://example.com/demo/app\n\
                    2222222222222222222222222222222222222222\tnot-for-merge\tbranch 'release/2026' of https://example.com/demo/app\n";
        let registered = Some("git@example.com:demo/app.git");
        assert!(fetch_head_names(text, "main", registered));
        assert!(fetch_head_names(text, "release/2026", registered));
        assert!(!fetch_head_names(text, "release", registered));
        assert!(!fetch_head_names(text, "work", registered));
        // 다른 저장소에서 받아 온 같은 이름의 가지는 세지 않습니다.
        let other = "1111111111111111111111111111111111111111\t\tbranch 'main' of https://example.com/demo/other\n";
        assert!(!fetch_head_names(other, "main", registered));
        // 등록한 주소가 없으면 견줄 수 없어 세지 않습니다.
        assert!(!fetch_head_names(text, "main", None));
        // 태그나 주소만 있는 줄은 가지를 받아 온 줄이 아닙니다.
        let tag = "1111111111111111111111111111111111111111\t\ttag 'main' of https://example.com/demo/app\n";
        assert!(!fetch_head_names(tag, "main", registered));
        let bare = "1111111111111111111111111111111111111111\t\thttps://example.com/demo/app\n";
        assert!(!fetch_head_names(bare, "main", registered));
        // 로컬 원격은 등록한 주소("local")와 글자로 견줍니다.
        let local = "1111111111111111111111111111111111111111\t\tbranch 'main' of /srv/git/demo\n";
        assert!(fetch_head_names(local, "main", Some("local")));
    }

    // `.git` 아래 파일 하나의 경로와 내용입니다.
    type GitDirFile = (String, Option<Vec<u8>>);

    // `.git` 아래 파일들(경로 순)과 그 내용입니다. 색인(index)은 아래 `git status`가 고쳐 쓸 수 있어서 경로만 봅니다.
    fn git_dir_files(dir: &Path, rel: &str, out: &mut Vec<GitDirFile>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap())
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = format!("{rel}{name}");
            if entry.file_type().unwrap().is_dir() {
                git_dir_files(&entry.path(), &format!("{rel}/"), out);
            } else {
                let body = (rel != "index").then(|| std::fs::read(entry.path()).unwrap());
                out.push((rel, body));
            }
        }
    }

    // 저장소의 모습입니다.
    #[derive(Debug, PartialEq)]
    struct RepoState {
        git_dir: Vec<GitDirFile>,
        fetch_heads_modified: Vec<(String, std::time::SystemTime)>,
        status: String,
        head: String,
        branches: String,
    }

    // `.git` 아래 파일과 모든 FETCH_HEAD(연결된 작업 폴더의 것 포함)의 수정 시각을 먼저 보고, 그다음 상태·HEAD·가지 목록을 봅니다.
    fn repo_state(dir: &Path) -> RepoState {
        let mut git_dir = Vec::new();
        git_dir_files(&dir.join(".git"), "", &mut git_dir);
        let fetch_heads_modified = git_dir
            .iter()
            .filter(|(rel, _)| rel.ends_with("FETCH_HEAD"))
            .map(|(rel, _)| {
                let modified = std::fs::metadata(dir.join(".git").join(rel))
                    .unwrap()
                    .modified()
                    .unwrap();
                (rel.clone(), modified)
            })
            .collect();
        RepoState {
            git_dir,
            fetch_heads_modified,
            status: git_out(dir, &["status", "--porcelain"]),
            head: git_out(dir, &["rev-parse", "HEAD"]),
            branches: git_out(dir, &["branch", "-a"]),
        }
    }

    #[test]
    fn resolving_changes_nothing_in_the_repository() {
        let t = remote_with(&[
            ("requirements.txt", "flask==3.0.0\n"),
            ("apps/web/package.json", "{}"),
        ]);
        push_commit(t.path(), "release", "release.txt");
        let (work, url) = clone_remote(t.path(), "work");
        git_cmd(&work, &["fetch", "-q", "origin"]);
        // 연결된 작업 폴더도 하나 두고 거기서도 받아 옵니다. (그 FETCH_HEAD도 읽습니다)
        git_cmd(
            &work,
            &["worktree", "add", "-q", "../linked", "-b", "linked"],
        );
        let linked = t.path().join("linked");
        git_cmd(&linked, &["fetch", "-q", "origin", "release"]);
        // 작업 폴더에 고친 파일과 추적하지 않는 파일도 둡니다.
        std::fs::write(work.join("requirements.txt"), "django==5.0\n").unwrap();
        std::fs::write(work.join("new.txt"), "new").unwrap();
        let before = repo_state(&work);
        assert_eq!(before.fetch_heads_modified.len(), 2, "{before:?}");

        for dir in [&work, &linked] {
            for base in [None, Some("main"), Some("release"), Some("nope")] {
                for subdir in [None, Some("apps/web"), Some("apps/none")] {
                    let p = project(Some(&url), subdir, base);
                    resolve_base(dir, &p).unwrap();
                    project_remotes(dir, &p).unwrap();
                }
            }
        }
        let web = project(Some(&url), Some("apps/web"), Some("main"));
        tree(resolve_base(&work.join("apps/web"), &web).unwrap());
        tree(resolve_base(&linked.join("apps/web"), &web).unwrap());

        assert_eq!(repo_state(&work), before);
        assert!(
            before.status.contains(" M requirements.txt"),
            "{}",
            before.status
        );
        assert!(before.status.contains("?? new.txt"), "{}", before.status);
    }

    #[test]
    fn remotes_of_a_registered_repository_do_not_depend_on_tracking() {
        let (_t, work, url) = cloned();
        // 원격으로 등록한 프로젝트는 저장소가 추적하지 않는 하위 폴더에서도 저장소의 원격을 받습니다.
        let scratch = work.join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        std::fs::write(scratch.join("package.json"), "{}").unwrap();
        assert_eq!(git_place(&scratch).unwrap(), GitPlace::NotGit);
        let remotes =
            project_remotes(&scratch, &project(Some(&url), Some("scratch"), None)).unwrap();
        let names: Vec<&str> = remotes.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["origin"]);
        assert_eq!(remotes[0].url, url);

        // 원격 없이 등록한 프로젝트는 지금 규칙입니다. 위쪽 저장소가 추적하지 않는 폴더면 빈 목록입니다.
        let home = tempfile::tempdir().unwrap();
        git_cmd(home.path(), &["init", "-q"]);
        git_cmd(
            home.path(),
            &[
                "remote",
                "add",
                "origin",
                "git@example.com:demo/dotfiles.git",
            ],
        );
        commit_all(home.path(), &[("tracked/a.txt", "1")]);
        let tool = home.path().join("work/demo-tool");
        std::fs::create_dir_all(&tool).unwrap();
        std::fs::write(tool.join("package.json"), "{}").unwrap();
        assert!(
            project_remotes(&tool, &project(None, None, None))
                .unwrap()
                .is_empty()
        );
        // 추적하는 폴더면 원격 없이 등록했어도 저장소의 원격을 받습니다.
        let tracked =
            project_remotes(&home.path().join("tracked"), &project(None, None, None)).unwrap();
        assert_eq!(tracked.len(), 1);
        assert_eq!(tracked[0].url, "git@example.com:demo/dotfiles.git");

        // git이 아닌 폴더는 어느 쪽이든 빈 목록입니다.
        let plain = tempfile::tempdir().unwrap();
        for remote in [None, Some(url.as_str())] {
            assert!(
                project_remotes(plain.path(), &project(remote, None, None))
                    .unwrap()
                    .is_empty()
            );
        }
    }

    // 저장소의 원격은 저장소 자신의 설정 파일(.git/config)에 주소가 적힌 것만입니다. (등록할 때 읽는 것과 같습니다)
    // 끌어온 파일(include)이나 전역 설정처럼 저장소 밖의 설정에만 있는 원격은 없는 것으로 봅니다.
    #[test]
    fn remotes_outside_the_repository_config_do_not_exist() {
        // origin은 .git/config에, inc는 끌어온 파일에만 있습니다.
        let (t, work, url) = cloned();
        include_remote(&work, "inc", "https://example.com/demo/inc.git");
        let remotes = project_remotes(&work, &project(Some(&url), None, None)).unwrap();
        let names: Vec<&str> = remotes.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["origin"]);

        // 끌어온 파일에만 원격이 있는 저장소는 원격이 없는 저장소입니다.
        let alone = t.path().join("alone");
        std::fs::create_dir(&alone).unwrap();
        git_cmd(&alone, &["init", "-q"]);
        commit_all(&alone, &[("requirements.txt", "flask==3.0.0\n")]);
        include_remote(&alone, "inc", "https://example.com/demo/inc.git");
        for remote in [None, Some("https://example.com/demo/inc.git")] {
            let remotes = project_remotes(&alone, &project(remote, None, None)).unwrap();
            assert!(remotes.is_empty(), "{remote:?}: {remotes:?}");
        }
    }

    // ref 파일 둘은 손으로 쓴다(git의 이름 검사에 기대지 않는다)
    #[test]
    fn the_origin_head_of_a_copy_must_point_under_origin_and_pass_the_name_check() {
        let t = remote_only();
        let copy = t.path().join("copy");
        std::fs::create_dir(&copy).unwrap(); // 복사본의 꼴: 풀어 둔 것 없이 origin/main만 받아 둔 저장소
        git_cmd(&copy, &["init", "-q"]);
        git_cmd(&copy, &["config", "core.logAllRefUpdates", "true"]);
        git_cmd(
            &copy,
            &[
                "fetch",
                "-q",
                "../remote.git",
                "+refs/heads/main:refs/remotes/origin/main",
            ],
        );
        let (url, full) = (
            "git@example.com:demo/demo-copy.git",
            rev(&copy, "refs/remotes/origin/main"),
        );
        let branch =
            |base: Option<&str>| read_copy(&copy, base, url).map(|read| (read.branch, read.commit));
        let main = Some(("main".to_string(), full.clone()));
        assert_eq!((branch(Some("main")), branch(None)), (main.clone(), None)); // origin/HEAD가 없으면 base를 적은 때만 풀린다
        git_cmd(
            &copy,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        let read = read_copy(&copy, None, url).unwrap();
        assert!(
            (read.branch.as_str(), &read.commit) == ("main", &full)
                && read.fetched_at.is_some()
                && read.last_commit_at.is_some()
        );
        // origin/HEAD가 origin 밖(이 저장소의 가지)이나 이름 검사에 걸리는 이름을 가리키면, 그 이름이 커밋으로 풀려도 쓰지 않는다
        git_cmd(&copy, &["update-ref", "refs/heads/x", &full]);
        std::fs::write(
            copy.join(".git/refs/remotes/origin/-x"),
            format!("{full}\n"),
        )
        .unwrap();
        // 앞을 떼지 않은 이름(refs/heads/x)을 origin 아래에서 찾았다면 풀렸을 ref도 둔다
        let nested = copy.join(".git/refs/remotes/origin/refs/heads");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("x"), format!("{full}\n")).unwrap();
        for target in ["refs/heads/x", "refs/remotes/origin/-x"] {
            std::fs::write(
                copy.join(".git/refs/remotes/origin/HEAD"),
                format!("ref: {target}\n"),
            )
            .unwrap();
            assert_eq!(
                (branch(None), branch(Some("main"))),
                (None, main.clone()),
                "{target}"
            );
        } // base를 적었으면 origin/HEAD를 보지 않는다
        for base in ["-x", "x", "demo-none", "main..x", ""] {
            assert_eq!(branch(Some(base)), None, "{base:?}");
        } // base도 같은 검사를 지나야 하고(git에 넘기지 않는다), 받아 두지 않은 가지는 풀리지 않는다
        let bare = t.path().join("folder-only");
        std::fs::create_dir(&bare).unwrap();
        assert!(read_copy(&bare, Some("main"), url).is_none()); // .git이 없는 폴더: 오류가 아니라 None
    }

    // 새 커밋이 없던 받아 오기는 가지의 기록에 남지 않고 FETCH_HEAD에만 남는다
    #[test]
    fn a_fetch_head_line_of_the_registered_address_dates_the_copy() {
        let t = remote_only();
        let copy = t.path().join("copy");
        std::fs::create_dir(&copy).unwrap();
        git_cmd(&copy, &["init", "-q"]);
        git_cmd(&copy, &["config", "core.logAllRefUpdates", "true"]);
        git_cmd(
            &copy,
            &[
                "fetch",
                "-q",
                "../remote.git",
                "+refs/heads/main:refs/remotes/origin/main",
            ],
        );
        let full = rev(&copy, "refs/remotes/origin/main");
        let fetched_at = || {
            read_copy(&copy, Some("main"), "git@example.com:demo/demo-copy.git")
                .unwrap()
                .fetched_at
        };
        let t0 = fetched_at().expect("가지의 기록에서 읽은 때");
        let later = t0 + chrono::Duration::days(1);
        // git이 적는 꼴의 줄을 손으로 쓰고, 파일이 바뀐 때를 하루 뒤로 둔다(시계를 읽지 않는다)
        let write_line = |repository: &str| {
            let path = copy.join(".git/FETCH_HEAD");
            std::fs::write(
                &path,
                format!("{full}\t\tbranch 'main' of example.com:demo/{repository}\n"),
            )
            .unwrap();
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(later.into())
                .unwrap();
        };
        write_line("demo-copy");
        assert_eq!(fetched_at(), Some(later));
        write_line("demo-other"); // 다른 저장소의 줄은 세지 않는다
        assert_eq!(fetched_at(), Some(t0));
    }
}
