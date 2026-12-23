// 저장소 폴더의 git 정보를 읽기 전용으로 모읍니다. (fetch 없음, 잠금 파일 쓰기 없음)

use std::path::Path;

use anyhow::bail;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::exec::{self, ExecError};
use crate::redact::{redact_url, url_has_credentials};

// 원격 주소의 접속 방식입니다. (JSON에서는 "ssh", "https", "local")
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Transport {
    Ssh,
    Https,
    Local,
    // 알 수 없는 네트워크 방식 (git://, ftp:// 등)
    Other,
}

// 원격 하나의 정보입니다. url은 사용자 정보를 가린 값(로컬 원격은 "local")이고, 원래 주소는 담지 않습니다.
// rename_all = "camelCase": JSON 필드 이름을 hasCredentials처럼 씁니다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RemoteInfo {
    pub name: String,
    pub url: String,
    pub has_credentials: bool,
    // 제품 코드도 화면도 읽지 않는 칸이지만 남겨 둡니다. 기본값 없이 꼭 있어야 읽히는 칸이라, 빼면 앞선 실행 파일이 원격이 적힌 새 보고서를 읽지 못합니다.
    pub transport: Transport,
    pub host: Option<String>,
}

// 무엇을 읽었는지입니다. JSON에서는 "remoteBase", "localBase", "folder".
// Default: 칸이 없는 글(지난 보고서)은 폴더 그대로 읽은 것으로 봅니다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ReadFrom {
    // 원격 저장소에서 받아 둔 기준 가지(`<원격>/<가지>`)입니다.
    RemoteBase,
    // 원격이 없는 저장소의 가지입니다.
    LocalBase,
    // 폴더 그대로입니다.
    #[default]
    Folder,
}

// 저장소 한 곳의 git 정보입니다. (원격 목록, 가지, 끝 커밋, 마지막 커밋 시각)
// 가지·끝 커밋·마지막 커밋 시각은 "읽은 것"의 값입니다. 폴더 그대로면 꺼내져 있는 것, 기준 가지면 그 가지의 것입니다.
#[derive(Debug, Clone)]
pub struct GitInfo {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub remotes: Vec<RemoteInfo>,
    pub last_commit_at: Option<DateTime<Utc>>,
    // 무엇을 읽었는지입니다.
    pub from: ReadFrom,
    // 받아 둔 원격 가지를 읽었을 때, 그 가지를 받아 온 때입니다. 모르거나 원격 가지가 아니면 None입니다.
    pub fetched_at: Option<DateTime<Utc>>,
}

// 원격 주소를 분류합니다. 원래 주소는 저장하지 않고, 가린 주소와 토큰 여부만 담습니다.
// 로컬 원격(경로, file://)은 절대 경로가 보고서로 새지 않도록 주소 대신 "local"만 적습니다.
pub fn classify_remote(name: &str, raw_url: &str) -> RemoteInfo {
    let (transport, host) = transport_and_host(raw_url);
    let url = if transport == Transport::Local {
        "local".to_string()
    } else {
        redact_url(raw_url)
    };
    RemoteInfo {
        name: name.to_string(),
        url,
        has_credentials: url_has_credentials(raw_url),
        transport,
        host,
    }
}

// 주소 모양으로 전송 방식과 호스트를 알아냅니다.
fn transport_and_host(raw_url: &str) -> (Transport, Option<String>) {
    // 1) scheme://[사용자정보@]호스트[:포트]/경로
    if let Some((scheme, rest)) = raw_url.split_once("://") {
        let transport = match scheme.to_ascii_lowercase().as_str() {
            "http" | "https" => Transport::Https,
            "ssh" | "git+ssh" => Transport::Ssh,
            "file" => return (Transport::Local, None),
            _ => Transport::Other, // git://, ftp://, rsync:// 등
        };
        // 호스트 부분은 첫 `/` 앞까지입니다. 사용자 정보는 마지막 `@` 앞부분입니다.
        let authority = rest.split('/').next().unwrap_or("");
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        return (transport, non_empty(strip_port(host_port)));
    }
    // 2) scp 형태: [사용자@]호스트:경로 (첫 `/`보다 앞에 `:`가 있을 때)
    // `&&`로 이어 쓴 if let: 앞 조건이 맞을 때만 다음 조건을 확인합니다.
    if let Some(colon) = raw_url.find(':')
        && raw_url.find('/').is_none_or(|slash| colon < slash)
    {
        let before = &raw_url[..colon];
        let host = before.rsplit_once('@').map_or(before, |(_, h)| h);
        return (Transport::Ssh, non_empty(host));
    }
    // 3) 그 밖에는 로컬 경로입니다.
    (Transport::Local, None)
}

// `호스트:포트`에서 포트를 뗍니다. IPv6(`[::1]:22`)는 대괄호 안을 호스트로 봅니다.
fn strip_port(host_port: &str) -> &str {
    if let Some(inner) = host_port.strip_prefix('[') {
        return inner.split(']').next().unwrap_or(inner);
    }
    host_port.split(':').next().unwrap_or(host_port)
}

fn non_empty(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

// git을 실행해 성공한 출력을 돌려줍니다. 실패(종료 코드 != 0)는 None입니다.
// git 실행 파일이 없는 경우처럼 계속할 수 없는 문제만 오류로 올립니다.
pub(crate) fn run_git(dir: &Path, args: &[&str]) -> anyhow::Result<Option<String>> {
    match exec::git(dir, args) {
        Ok(out) if out.ok => Ok(Some(out.stdout)),
        Ok(_) => Ok(None),
        Err(ExecError::NotFound(_)) => bail!("git을 찾을 수 없습니다. git을 설치해 주세요."),
        Err(e) => bail!("git을 실행하지 못했습니다: {e}"),
    }
}

// 출력을 다듬어서, 비어 있으면 None으로 만듭니다.
fn trimmed(out: Option<String>) -> Option<String> {
    out.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

// `config --get-regexp` 출력("remote.<이름>.url <주소>")에서 원격 목록을 만듭니다.
pub(crate) fn parse_remotes(output: &str) -> Vec<RemoteInfo> {
    output
        .lines()
        .filter_map(|line| {
            let (key, url) = line.split_once(' ')?;
            let name = key.strip_prefix("remote.")?.strip_suffix(".url")?;
            Some(classify_remote(name, url.trim()))
        })
        .collect()
}

// 폴더가 git 저장소에서 차지하는 자리입니다. (git_place)
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GitPlace {
    // 저장소가 아닙니다. 위쪽 폴더가 저장소여도 그 저장소가 이 폴더 아래의 파일을 하나도 추적하지 않으면 여기입니다.
    NotGit,
    // 저장소의 뿌리입니다. (폴더에 자기 `.git`이 있음)
    Root,
    // 저장소가 파일을 추적하는 하위 폴더입니다. 값은 뿌리에서 이 폴더까지의 경로(끝의 `/` 없음)입니다.
    Sub(String),
}

// 폴더가 git 저장소인지, 저장소 안이면 어디인지 봅니다. 폴더 살피기(inspect_folder)와 점검(collect_git)이 함께 씁니다.
// 위쪽 폴더가 저장소여도(홈 폴더를 저장소로 쓰는 dotfiles 등) 그 저장소가 이 폴더 아래의 파일을 하나도 추적하지 않으면
// (무시했거나 그냥 추적하지 않는 폴더) 저장소가 아닙니다. 그 저장소의 원격을 이 폴더의 것으로 읽지 않기 위해서입니다.
// 로컬에서 읽기만 합니다. (rev-parse, ls-files)
pub(crate) fn git_place(dir: &Path) -> anyhow::Result<GitPlace> {
    // 작업 폴더 안이면 "true\n<뿌리에서의 경로>/\n"을 돌려줍니다. 뿌리에서는 둘째 줄이 비어 있습니다.
    let Some(out) = run_git(
        dir,
        &["rev-parse", "--is-inside-work-tree", "--show-prefix"],
    )?
    else {
        return Ok(GitPlace::NotGit);
    };
    let mut lines = out.lines();
    if lines.next().map(str::trim) != Some("true") {
        return Ok(GitPlace::NotGit);
    }
    let prefix = lines.next().unwrap_or("").trim().trim_end_matches('/');
    if prefix.is_empty() {
        return Ok(GitPlace::Root);
    }
    // 저장소가 이 폴더 아래에서 추적하는 파일이 하나라도 있어야 저장소 안의 폴더입니다.
    let tracked =
        run_git(dir, &["ls-files", "--", "."])?.is_some_and(|files| !files.trim().is_empty());
    Ok(if tracked {
        GitPlace::Sub(prefix.to_string())
    } else {
        GitPlace::NotGit
    })
}

// 폴더의 git 정보를 모읍니다. 저장소가 아니면(git_place가 NotGit) Ok(None)입니다.
// 저장소가 파일을 추적하는 하위 폴더면 가지·끝 커밋·원격·마지막 커밋 시각은 그 저장소의 것입니다.
// 항목 하나가 실패해도 멈추지 않고 None/0/빈 값으로 둡니다.
// 폴더 그대로 읽은 것(from: Folder)으로 적고, 받아 온 때(fetched_at)는 보지 않습니다.
pub fn collect_git(dir: &Path) -> anyhow::Result<Option<GitInfo>> {
    if git_place(dir)? == GitPlace::NotGit {
        return Ok(None);
    }

    let branch = trimmed(run_git(dir, &["symbolic-ref", "--short", "-q", "HEAD"])?);
    let head = trimmed(run_git(dir, &["rev-parse", "--short", "HEAD"])?);

    // 원래 저장된 주소를 읽습니다(insteadOf가 적용되기 전 값). 저장소 자신의 설정 파일만 읽습니다(`--local`, 끌어온 파일(include)은
    // 따라가지 않음). 전역·시스템 설정이나 끌어온 파일에만 있는 원격은 이 저장소의 원격이 아닙니다. (등록할 때 읽는 것과 같습니다)
    let remotes = run_git(
        dir,
        &["config", "--local", "--get-regexp", r"^remote\..*\.url$"],
    )?
    .map(|out| parse_remotes(&out))
    .unwrap_or_default();

    let last_commit_at = trimmed(run_git(dir, &["log", "-1", "--format=%cI"])?)
        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|t| t.with_timezone(&Utc));

    Ok(Some(GitInfo {
        branch,
        head,
        remotes,
        last_commit_at,
        from: ReadFrom::Folder,
        fetched_at: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{commit_file, git_cmd, include_remote};

    #[test]
    fn classifies_remote_transports() {
        let r = classify_remote("origin", "git@github-alias:o/r.git");
        assert_eq!(
            (r.transport, r.host.as_deref()),
            (Transport::Ssh, Some("github-alias"))
        );
        let r = classify_remote("hub", "host-alias:repos/r.git");
        assert_eq!(
            (r.transport, r.host.as_deref()),
            (Transport::Ssh, Some("host-alias"))
        );
        let r = classify_remote("origin", "https://github.com/o/r.git");
        assert_eq!(
            (r.transport, r.host.as_deref()),
            (Transport::Https, Some("github.com"))
        );
        let r = classify_remote("local", "/srv/git/r.git");
        assert_eq!((r.transport, r.host), (Transport::Local, None));
        // 로컬 경로는 보고서에 남지 않도록 "local"로만 적습니다.
        assert_eq!(r.url, "local");
        // 로컬이 아닌 원격의 주소는 그대로입니다.
        let r = classify_remote("origin", "git@github-alias:o/r.git");
        assert_eq!(r.url, "git@github-alias:o/r.git");
    }

    #[test]
    fn classifies_other_and_file_schemes() {
        let r = classify_remote("a", "git://example.com/o/r.git");
        assert_eq!(
            (r.transport, r.host.as_deref()),
            (Transport::Other, Some("example.com"))
        );
        let r = classify_remote("b", "file:///srv/git/r.git");
        assert_eq!((r.transport, r.host), (Transport::Local, None));
        assert_eq!((r.url.as_str(), r.has_credentials), ("local", false));
        let r = classify_remote("c", "ssh://git@host.example:2222/o/r.git");
        assert_eq!(
            (r.transport, r.host.as_deref()),
            (Transport::Ssh, Some("host.example"))
        );
    }

    #[test]
    fn non_git_folder_returns_none() {
        let t = tempfile::tempdir().unwrap();
        assert!(collect_git(t.path()).unwrap().is_none());
    }

    // 저장소가 파일을 추적하는 하위 폴더는 그 저장소의 가지·끝 커밋·원격을 받습니다.
    // 위쪽 저장소가 추적하지 않는 폴더는 저장소 안에 있어도 git 정보가 없습니다.
    #[test]
    fn a_tracked_sub_folder_reads_the_repository_and_an_untracked_one_does_not() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        git_cmd(
            t.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://example.com/demo/mono.git",
            ],
        );
        std::fs::create_dir_all(t.path().join("blog")).unwrap();
        commit_file(t.path(), "blog/a.txt", "1");
        let info = collect_git(&t.path().join("blog")).unwrap().unwrap();
        assert_eq!(info.branch.as_deref(), Some("main"));
        assert!(info.head.is_some());
        assert_eq!(info.remotes.len(), 1);
        assert_eq!(info.remotes[0].url, "https://example.com/demo/mono.git");

        let untracked = t.path().join("scratch");
        std::fs::create_dir_all(&untracked).unwrap();
        std::fs::write(untracked.join("b.txt"), "2").unwrap();
        assert!(collect_git(&untracked).unwrap().is_none());
    }

    #[test]
    fn repo_without_commits_has_branch_but_no_head() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        let info = collect_git(t.path()).unwrap().unwrap();
        assert_eq!(info.branch.as_deref(), Some("main"));
        assert!(info.head.is_none() && info.last_commit_at.is_none());
    }

    #[test]
    fn detached_head_has_no_branch() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        commit_file(t.path(), "a.txt", "1");
        git_cmd(t.path(), &["checkout", "-q", "--detach"]);
        let info = collect_git(t.path()).unwrap().unwrap();
        assert!(info.branch.is_none() && info.head.is_some());
    }

    #[test]
    fn remote_with_token_is_redacted_and_flagged() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        git_cmd(
            t.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://ghp_secret123@github.com/o/r.git",
            ],
        );
        let info = collect_git(t.path()).unwrap().unwrap();
        assert_eq!(info.remotes[0].url, "https://***@github.com/o/r.git");
        assert!(info.remotes[0].has_credentials);
        assert!(!format!("{info:?}").contains("ghp_secret123"));
    }

    #[test]
    fn raw_remote_url_ignores_insteadof() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        git_cmd(
            t.path(),
            &[
                "config",
                "url.https://rewritten.example/.insteadOf",
                "https://github.com/",
            ],
        );
        git_cmd(
            t.path(),
            &["remote", "add", "origin", "https://github.com/o/r.git"],
        );
        let info = collect_git(t.path()).unwrap().unwrap();
        assert_eq!(info.remotes[0].host.as_deref(), Some("github.com"));
    }

    // 원격은 저장소 자신의 설정 파일(.git/config)에 주소가 적힌 것만입니다.
    // 끌어온 파일(include)이나 전역 설정처럼 저장소 밖의 설정에만 있는 원격은 없는 것으로 봅니다.
    #[test]
    fn remotes_are_those_of_the_repository_config_only() {
        let names = |info: &GitInfo| -> Vec<String> {
            info.remotes.iter().map(|r| r.name.clone()).collect()
        };
        // origin은 .git/config에, inc는 끌어온 파일에만 있습니다.
        let both = tempfile::tempdir().unwrap();
        git_cmd(both.path(), &["init", "-q"]);
        git_cmd(
            both.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://example.com/demo/app.git",
            ],
        );
        include_remote(both.path(), "inc", "https://example.com/demo/inc.git");
        let info = collect_git(both.path()).unwrap().unwrap();
        assert_eq!(names(&info), ["origin"]);

        // 끌어온 파일에만 원격이 있는 저장소는 원격이 없는 저장소입니다.
        let outside_only = tempfile::tempdir().unwrap();
        git_cmd(outside_only.path(), &["init", "-q"]);
        include_remote(
            outside_only.path(),
            "inc",
            "https://example.com/demo/inc.git",
        );
        let info = collect_git(outside_only.path()).unwrap().unwrap();
        assert!(info.remotes.is_empty(), "{:?}", info.remotes);
    }

    #[test]
    fn fsmonitor_config_does_not_write_daemon_files() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        commit_file(t.path(), "a.txt", "1");
        std::fs::write(t.path().join("a.txt"), "2").unwrap();
        // 커밋을 마친 뒤에 켭니다. (git config 명령은 fsmonitor를 띄우지 않습니다)
        git_cmd(t.path(), &["config", "core.fsmonitor", "true"]);
        collect_git(t.path()).unwrap().unwrap();
        // fsmonitor 데몬이 떴다면 .git 안에 fsmonitor--daemon.ipc 같은 파일이 생깁니다.
        let daemon_files: Vec<String> = std::fs::read_dir(t.path().join(".git"))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("fsmonitor--daemon"))
            .collect();
        assert!(daemon_files.is_empty(), "{daemon_files:?}");
    }

    #[test]
    fn reads_branch_head_remote_and_last_commit_time() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        git_cmd(
            t.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://example.com/demo/app.git",
            ],
        );
        commit_file(t.path(), "a.txt", "1");
        let info = collect_git(t.path()).unwrap().unwrap();
        assert_eq!(info.branch.as_deref(), Some("main"));
        assert!(info.head.is_some() && info.last_commit_at.is_some());
        assert_eq!(info.remotes.len(), 1);
        assert_eq!(info.remotes[0].host.as_deref(), Some("example.com"));
        // 폴더 그대로 읽은 것이고, 받아 온 때는 보지 않습니다.
        assert_eq!((info.from, info.fetched_at), (ReadFrom::Folder, None));
    }
}
