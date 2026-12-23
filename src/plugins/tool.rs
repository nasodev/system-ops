// 도구(git으로 받은 저장소 폴더)를 점검합니다. 점검하는 저장소에는 아무것도 쓰지 않습니다. (fetch 없음)
// 로컬 명령은 exec::git, 원본을 보는 ls-remote만 exec::git_remote로 실행합니다.
// 명령이 실패하면 멈추지 않고 None/Unknown으로 둡니다.

use std::path::Path;
use std::time::Instant;

use crate::config::{ItemConfig, ItemKind};
use crate::exec;
use crate::model::Scope;
use crate::plugins::{PluginStatus, UpstreamState};

// 매니페스트는 1 MiB까지만 읽습니다.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

// 버전을 찾을 파일을 보는 순서입니다.
const MANIFESTS: [&str; 5] = [
    "package.json",
    ".claude-plugin/plugin.json",
    "plugin.json",
    "Cargo.toml",
    "pyproject.toml",
];

// 시간 제한 때문에 원격 비교를 하나라도 건너뛰었을 때 점검마다 한 번 남기는 경고입니다.
pub const REMOTE_DEADLINE_SKIPPED: &str =
    "경고: 시간 제한으로 남은 도구·마켓플레이스의 원격 확인을 건너뜁니다";

// 원격과 견주는 일(ls-remote)을 지금 해도 되는지 정합니다. 점검 한 번 동안 도구와 마켓플레이스가 함께 씁니다.
// 오프라인이면 견주지 않습니다. 점검의 시한(조회가 쓰는 것과 같은 것)이 지났으면 접속하지 않고, 건너뛴 것을 적어 둡니다.
pub struct RemoteGate {
    network: bool,
    deadline: Option<Instant>,
    skipped: bool,
}

impl RemoteGate {
    // network는 원격과 견줄지(오프라인이 아닌지), deadline은 점검의 시한입니다. (None이면 시한이 없습니다)
    pub fn new(network: bool, deadline: Option<Instant>) -> RemoteGate {
        RemoteGate {
            network,
            deadline,
            skipped: false,
        }
    }

    // 원격 비교 하나를 하기 바로 전에 부릅니다. 오프라인이면 false, 시한이 지났으면 건너뛴 것을 적고 false입니다.
    pub fn may_compare(&mut self) -> bool {
        if !self.network {
            return false;
        }
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.skipped = true;
            return false;
        }
        true
    }

    // 시한 때문에 건너뛴 비교가 있었는지입니다. (있으면 부르는 쪽이 REMOTE_DEADLINE_SKIPPED를 한 번 남깁니다)
    pub fn skipped(&self) -> bool {
        self.skipped
    }
}

// 등록한 도구 하나를 점검합니다. scope는 그 줄의 구분이고, home은 항목 폴더의 `~`를 풀 홈 폴더입니다.
// 폴더를 적지 않았거나, 폴더나 `.git`이 없다는 것을 확인했으면 찾을 수 없음(found=false)입니다.
// 권한이 없어 닿지 못하는 것처럼 있는지 알 수 없으면 알 수 없음(found=true, upstream=Unknown)이고, 그렇다는 경고를 남깁니다.
// `.git`은 있는데 git이 이 폴더를 뿌리로 하는 저장소로 읽지 못해도 알 수 없음이고, 경고를 남기고 git 명령을 더 부르지 않습니다.
// 원격과는 gate가 허락할 때만 견줍니다(오프라인이거나 시한이 지났으면 NotChecked).
// 경고는 warnings에 모읍니다. (종류와 이름만 넣고 경로는 넣지 않습니다)
pub fn check_tool(
    item: &ItemConfig,
    scope: Scope,
    home: &Path,
    gate: &mut RemoteGate,
    warnings: &mut Vec<String>,
) -> PluginStatus {
    let mut status = PluginStatus::empty(&item.name, ItemKind::Tool, scope);
    let Some(dir) = item.root_with(home) else {
        return status;
    };
    match git_entry(&dir) {
        GitEntry::Present => {}
        GitEntry::Absent => return status,
        GitEntry::Unknown => {
            warnings.push(unreachable_warning(TOOL_LABEL, &item.name));
            return PluginStatus::unknown(&item.name, ItemKind::Tool, scope);
        }
    }
    // `.git`이 있어도 git이 이 폴더를 뿌리로 읽지 못하면, 둘러싼 저장소를 이 도구로 보지 않도록 더 묻지 않습니다.
    if !is_own_repository(&dir) {
        warnings.push(git_unreadable_warning(TOOL_LABEL, &item.name));
        return PluginStatus::unknown(&item.name, ItemKind::Tool, scope);
    }
    status.found = true;
    status.version = read_version(&dir);
    status.head = git_text(&dir, &["rev-parse", "--short", "HEAD"]);
    // status --porcelain은 바뀐 파일마다 한 줄입니다. 추적하지 않는 파일(??)도 한 줄로 셉니다.
    status.dirty = git_lines(&dir, &["status", "--porcelain"]).unwrap_or(0);

    // 원본 확인은 네트워크를 씁니다. 오프라인이거나 점검의 시한이 지났으면 NotChecked로 둡니다.
    // 접속하는 곳은 항목에 적어 둔 원격(없으면 origin) 하나뿐입니다.
    if gate.may_compare() {
        status.upstream = check_named_remote(&dir, item.remote_name());
    }
    status
}

// git 명령을 실행해 앞뒤 공백을 뗀 출력을 돌려줍니다. 실패하거나 출력이 비면 None입니다.
pub(super) fn git_text(dir: &Path, args: &[&str]) -> Option<String> {
    let out = exec::git(dir, args).ok().filter(|out| out.ok)?;
    let text = out.stdout.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

// git 명령 출력의 줄 수입니다. 실패하면 None입니다.
fn git_lines(dir: &Path, args: &[&str]) -> Option<u32> {
    let out = exec::git(dir, args).ok().filter(|out| out.ok)?;
    let lines = out.stdout.lines().filter(|l| !l.is_empty()).count();
    // try_from: 너무 커서 u32에 안 들어가면 Err가 되어 최댓값으로 둡니다.
    Some(u32::try_from(lines).unwrap_or(u32::MAX))
}

// 매니페스트를 순서대로 보고, 처음 찾은 version 값을 돌려줍니다.
fn read_version(dir: &Path) -> Option<String> {
    MANIFESTS
        .iter()
        .find_map(|name| manifest_version(dir, name))
}

fn manifest_version(dir: &Path, name: &str) -> Option<String> {
    let text = read_capped(&dir.join(name))?;
    let version = if name.ends_with(".json") {
        let value: serde_json::Value = serde_json::from_str(&text).ok()?;
        value.get("version")?.as_str()?.to_string()
    } else {
        // toml::Table: TOML 문서 전체를 키-값 표로 읽습니다.
        let table: toml::Table = text.parse().ok()?;
        let section = if name == "Cargo.toml" {
            "package"
        } else {
            "project"
        };
        table.get(section)?.get("version")?.as_str()?.to_string()
    };
    usable_version(version)
}

// 보고서에 들어가는 값이라, 비었거나 너무 길거나 제어 문자가 있으면 버전으로 보지 않습니다.
pub(super) fn usable_version(version: String) -> Option<String> {
    let usable =
        !version.is_empty() && version.len() <= 64 && !version.chars().any(char::is_control);
    usable.then_some(version)
}

// 그 자리에 아무것도 없다는 것을 확인했을 때만 true입니다. (링크는 따라가지 않고 링크 자체를 봅니다)
// 권한이 없어 닿지 못하거나 끊어진 링크처럼 있는지 알 수 없거나 있는 경우는 false입니다.
pub(super) fn is_absent(path: &Path) -> bool {
    matches!(
        std::fs::symlink_metadata(path),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound
    )
}

// 폴더의 `.git` 자리가 어떤지입니다. (.git은 폴더일 수도, 파일(worktree)일 수도 있습니다)
pub(super) enum GitEntry {
    // .git이 있습니다.
    Present,
    // 폴더나 그 .git이 없다는 것을 확인했습니다. 적힌 자리가 폴더가 아니라 파일이어도 없는 것입니다.
    Absent,
    // 권한이 없어 닿지 못하거나 끊어진 링크처럼 있는지 알 수 없습니다.
    Unknown,
}

// 폴더의 `.git`을 봅니다. 없다는 것은 `is_absent`처럼 링크를 따라가지 않고 그 자리를 봐서 확인합니다.
pub(super) fn git_entry(dir: &Path) -> GitEntry {
    let git = dir.join(".git");
    if std::fs::metadata(&git).is_ok() {
        return GitEntry::Present;
    }
    match std::fs::symlink_metadata(&git) {
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            GitEntry::Absent
        }
        _ => GitEntry::Unknown,
    }
}

// 경고 글에 쓰는 종류 이름입니다.
pub(super) const TOOL_LABEL: &str = "도구";
pub(super) const MARKETPLACE_LABEL: &str = "마켓플레이스";

// 폴더가 그 자신을 뿌리로 하는 git 저장소인지 봅니다. 조사와 등록이 쓰는 folder::inspect_git과 같은 기준입니다.
// `.git`을 git이 쓰지 못하면(비었거나 읽을 수 없음) git은 위 폴더의 저장소를 보므로 false입니다. 읽다가 실패해도 false입니다.
pub(super) fn is_own_repository(dir: &Path) -> bool {
    crate::folder::inspect_git(dir).is_ok_and(|git| git.is_git && git.subdir.is_none())
}

// 폴더에 닿지 못해(권한 등) 있는지조차 확인하지 못했을 때 남기는 경고입니다. 종류 이름과 항목 이름만 넣고 경로는 넣지 않습니다.
pub(super) fn unreachable_warning(label: &str, name: &str) -> String {
    format!("경고: {label} {name}의 폴더에 닿지 못해 확인하지 못했습니다")
}

// 폴더에 `.git`은 있는데 그 폴더의 저장소를 읽지 못했을 때 남기는 경고입니다. 종류 이름과 항목 이름만 넣고 경로는 넣지 않습니다.
pub(super) fn git_unreadable_warning(label: &str, name: &str) -> String {
    format!("경고: {label} {name}의 폴더에서 git 저장소를 읽지 못해 확인하지 못했습니다")
}

// 일반 파일만, 1 MiB 이하일 때만 읽습니다. (FIFO 같은 특수 파일은 읽다가 멈출 수 있어서 건너뜁니다)
pub(super) fn read_capped(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

// 적어 둔 원격 하나와만 견줍니다. 다른 원격에는 접속하지 않습니다.
// - 꺼내져 있는 가지가 없으면 Unknown
// - 그 이름의 원격이 저장소에 없으면(저장소 설정에 그 원격의 주소가 없음) 접속하지 않고 NotChecked
// - 가지의 upstream이 그 원격의 가지면 그 가지와, 아니면 그 원격의 같은 이름 가지와 견준다
// 원격 이름 대신 주소나 옵션 같은 글을 적어도 저장소 설정에 그 이름의 주소가 없으므로 접속하지 않습니다.
pub(crate) fn check_named_remote(dir: &Path, remote: &str) -> UpstreamState {
    // 브랜치가 없으면(detached HEAD) 견줄 대상이 없습니다.
    let Some(branch) = current_branch(dir) else {
        return UpstreamState::Unknown;
    };
    // 원격 주소는 로컬 명령으로 읽습니다. 읽지 못하면 접속하지 않고 Unknown입니다.
    match is_configured_remote(dir, remote) {
        Some(true) => {}
        Some(false) => return UpstreamState::NotChecked,
        None => return UpstreamState::Unknown,
    }
    let remote_branch = upstream_branch_on(dir, &branch, remote).unwrap_or(branch);
    compare_with_remote(dir, remote, &remote_branch)
}

// 꺼내져 있는 가지의 이름입니다. HEAD가 가리키는 전체 이름(refs/heads/<가지>)에서 앞을 뗍니다.
// (`--short`는 같은 이름의 태그가 있으면 `heads/<가지>`를 내서 쓰지 않습니다)
// HEAD가 refs/heads/ 아래가 아니거나 가지가 없으면(detached HEAD) None입니다.
fn current_branch(dir: &Path) -> Option<String> {
    let full = git_text(dir, &["symbolic-ref", "-q", "HEAD"])?;
    full.strip_prefix("refs/heads/")
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

// 저장소 자신의 설정(.git/config)에 그 이름의 원격 주소(remote.<이름>.url)가 빈 값이 아니게 적혀 있으면 Some(true)입니다.
// `git remote`는 전역·시스템 설정에만 있는 이름과 주소 없이 다른 칸만 있는 이름도 내고, 그런 이름을 ls-remote에 주면
// 이름을 주소로 읽어 버리므로 쓰지 않습니다. 명령을 실행하지 못하면 None입니다. (값이 없으면 git은 오류 없이 1로 끝납니다)
fn is_configured_remote(dir: &Path, remote: &str) -> Option<bool> {
    if remote.is_empty() {
        return Some(false);
    }
    let key = format!("remote.{remote}.url");
    let out = exec::git(dir, &["config", "--local", "--get", &key]).ok()?;
    Some(out.ok && !out.stdout.trim().is_empty())
}

// 가지의 upstream이 그 원격의 가지면 그 가지 이름입니다. 아니면(upstream이 없거나 다른 원격이면) None입니다.
// branch.<가지>.remote와 branch.<가지>.merge(`refs/heads/<가지>`)를 읽습니다. `--local` 없이 읽으므로 저장소 자신의
// 설정만이 아니라 git이 읽는 모든 설정(전역·시스템, 끌어온 파일까지)에서 찾습니다.
fn upstream_branch_on(dir: &Path, branch: &str, remote: &str) -> Option<String> {
    let upstream_remote = git_text(
        dir,
        &["config", "--get", &format!("branch.{branch}.remote")],
    )?;
    if upstream_remote != remote {
        return None;
    }
    let merge = git_text(dir, &["config", "--get", &format!("branch.{branch}.merge")])?;
    merge
        .strip_prefix("refs/heads/")
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

// 원격의 브랜치 끝 커밋을 ls-remote로 알아내고 HEAD와 견줍니다.
// remote는 저장소에 있는 원격의 이름이어야 합니다. (check_named_remote가 확인한 뒤에만 부릅니다)
fn compare_with_remote(dir: &Path, remote: &str, branch: &str) -> UpstreamState {
    let Some(head) = git_text(dir, &["rev-parse", "HEAD"]) else {
        return UpstreamState::Unknown;
    };
    let ref_name = format!("refs/heads/{branch}");
    // `--`: 이름이 `-`로 시작해도 옵션이 아니라 원격 이름으로 읽게 합니다.
    let Ok(out) = exec::git_remote(dir, &["ls-remote", "--", remote, &ref_name]) else {
        return UpstreamState::Unknown;
    };
    if !out.ok {
        return UpstreamState::Unknown;
    }
    let Some(sha) = remote_sha(&out.stdout, &ref_name) else {
        return UpstreamState::Unknown;
    };
    if sha == head {
        return UpstreamState::UpToDate;
    }
    // 원격 커밋이 우리 저장소에 없으면(명령이 실패하면), 원본에 우리가 모르는 커밋이 있다는 뜻입니다.
    // 없는 객체는 stderr에 메시지가 남으므로 git_succeeds가 아니라 종료 코드만 봅니다.
    match exec::git(dir, &["cat-file", "-e", &format!("{sha}^{{commit}}")]) {
        Ok(out) if out.ok => {}
        Ok(_) => return UpstreamState::Behind,
        Err(_) => return UpstreamState::Unknown,
    }
    // 원격이 우리 조상이면 우리가 앞섰고, 우리가 원격의 조상이면 뒤처졌습니다.
    match git_succeeds(dir, &["merge-base", "--is-ancestor", &sha, "HEAD"]) {
        Some(true) => return UpstreamState::Ahead,
        Some(false) => {}
        None => return UpstreamState::Unknown,
    }
    match git_succeeds(dir, &["merge-base", "--is-ancestor", "HEAD", &sha]) {
        Some(true) => UpstreamState::Behind,
        Some(false) => UpstreamState::Diverged,
        None => UpstreamState::Unknown,
    }
}

// ls-remote 출력(`<sha>\t<ref>` 한 줄씩)에서 ref가 정확히 같은 줄의 sha를 찾습니다.
// sha는 git 명령 인자로 다시 쓰이므로 16진수 40자(또는 SHA-256의 64자)가 아니면 버립니다.
fn remote_sha(output: &str, ref_name: &str) -> Option<String> {
    let sha = output.lines().find_map(|line| {
        let (sha, name) = line.split_once('\t')?;
        (name.trim() == ref_name).then_some(sha)
    })?;
    let valid = (sha.len() == 40 || sha.len() == 64) && sha.chars().all(|c| c.is_ascii_hexdigit());
    valid.then(|| sha.to_string())
}

// 명령이 성공하면 Some(true), 조건이 거짓이라 종료 코드만 실패면 Some(false),
// 실행 오류나 git 오류 메시지(stderr)가 있으면 None(알 수 없음)입니다.
// `merge-base --is-ancestor`는 조상이 아니면 오류 메시지 없이 실패합니다.
fn git_succeeds(dir: &Path, args: &[&str]) -> Option<bool> {
    let out = exec::git(dir, args).ok()?;
    if out.ok {
        Some(true)
    } else if out.stderr.trim().is_empty() {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::UpstreamState;
    use crate::testutil::{commit_file, git_cmd, include_remote};
    use std::path::PathBuf;

    // 시험의 도구 폴더는 모두 절대 경로라서 홈 폴더는 쓰이지 않습니다. 구분은 개인으로 둡니다.
    // 위의 `use super::*`로 들어온 같은 이름의 함수보다 이 함수가 먼저 쓰입니다.
    fn check_tool(item: &ItemConfig, network: bool) -> PluginStatus {
        check_tool_warned(item, network).0
    }

    // check_tool과 같고, 모인 경고도 돌려줍니다.
    fn check_tool_warned(item: &ItemConfig, network: bool) -> (PluginStatus, Vec<String>) {
        let mut warnings = Vec::new();
        let status = super::check_tool(
            item,
            Scope::Personal,
            Path::new("/nonexistent-home"),
            &mut RemoteGate::new(network, None),
            &mut warnings,
        );
        (status, warnings)
    }

    // 원본(bare)과 작업 저장소 둘(a, b)입니다. a는 push -u 까지 끝난 상태입니다.
    struct Fixture {
        dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Fixture {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            std::fs::create_dir(root.join("origin.git")).unwrap();
            git_cmd(&root.join("origin.git"), &["init", "-q", "--bare"]);
            std::fs::create_dir(root.join("a")).unwrap();
            git_cmd(&root.join("a"), &["init", "-q"]);
            commit_file(&root.join("a"), "one.txt", "1");
            git_cmd(
                &root.join("a"),
                &[
                    "remote",
                    "add",
                    "origin",
                    root.join("origin.git").to_str().unwrap(),
                ],
            );
            git_cmd(&root.join("a"), &["push", "-q", "-u", "origin", "main"]);
            // b는 원본을 복제한 두 번째 작업 저장소입니다.
            git_cmd(
                root,
                &[
                    "clone",
                    "-q",
                    root.join("origin.git").to_str().unwrap(),
                    "b",
                ],
            );
            Fixture { dir }
        }

        fn a(&self) -> PathBuf {
            self.dir.path().join("a")
        }

        fn b(&self) -> PathBuf {
            self.dir.path().join("b")
        }

        // b에서 커밋하고 원본에 올립니다. a는 아직 받지 않습니다.
        fn push_from_b(&self, name: &str) {
            commit_file(&self.b(), name, "x");
            git_cmd(&self.b(), &["push", "-q", "origin", "main"]);
        }

        // 빈 bare 저장소를 하나 더 만들고 그 경로를 돌려줍니다.
        fn bare(&self, name: &str) -> PathBuf {
            let path = self.dir.path().join(name);
            std::fs::create_dir(&path).unwrap();
            git_cmd(&path, &["init", "-q", "--bare"]);
            path
        }
    }

    // 그 폴더를 가리키는 도구 항목 demo입니다. 원격 이름을 적지 않아 origin과 견줍니다.
    fn tool(path: &Path) -> ItemConfig {
        let mut item = ItemConfig::new(ItemKind::Tool, "demo");
        item.path = Some(path.to_str().unwrap().to_string());
        item
    }

    #[test]
    fn up_to_date_ahead_behind_and_diverged() {
        let f = Fixture::new();
        let item = tool(&f.a());
        let st = check_tool(&item, true);
        assert!(st.found);
        assert_eq!(st.upstream, UpstreamState::UpToDate);

        // 원본에 우리가 모르는 커밋이 생겼습니다(a는 fetch 하지 않음).
        f.push_from_b("two.txt");
        assert_eq!(check_tool(&item, true).upstream, UpstreamState::Behind);

        // 이미 fetch 했다면 조상 관계로 Behind를 알아냅니다. (fetch는 테스트 준비일 뿐입니다)
        git_cmd(&f.a(), &["fetch", "-q", "origin"]);
        assert_eq!(check_tool(&item, true).upstream, UpstreamState::Behind);

        // a에도 커밋이 생기면 갈라졌습니다.
        commit_file(&f.a(), "three.txt", "3");
        assert_eq!(check_tool(&item, true).upstream, UpstreamState::Diverged);
    }

    #[test]
    fn local_only_commit_is_ahead() {
        let f = Fixture::new();
        commit_file(&f.a(), "local.txt", "x");
        let st = check_tool(&tool(&f.a()), true);
        assert_eq!(st.upstream, UpstreamState::Ahead);
    }

    #[test]
    fn without_upstream_uses_configured_remote_and_current_branch() {
        let f = Fixture::new();
        // b를 복제한 직후라 upstream이 있습니다. 설정을 지워 upstream이 없는 상태로 만듭니다.
        git_cmd(&f.a(), &["branch", "--unset-upstream"]);
        let mut item = tool(&f.a());
        assert_eq!(check_tool(&item, true).upstream, UpstreamState::UpToDate);
        // 항목에 적은 원격 이름이 저장소에 없으면 접속하지 않고 "확인 안 함"입니다.
        item.remote = Some("missing".to_string());
        assert_eq!(check_tool(&item, true).upstream, UpstreamState::NotChecked);
    }

    #[test]
    fn compares_with_the_named_remote_even_when_upstream_is_elsewhere() {
        let f = Fixture::new();
        // other에도 같은 커밋을 올리고, 다른 작업 저장소(c)에서 other에만 커밋을 하나 더 올립니다.
        let other = f.bare("other.git");
        git_cmd(&f.a(), &["remote", "add", "other", other.to_str().unwrap()]);
        git_cmd(&f.a(), &["push", "-q", "other", "main"]);
        git_cmd(f.dir.path(), &["clone", "-q", other.to_str().unwrap(), "c"]);
        let c = f.dir.path().join("c");
        commit_file(&c, "two.txt", "2");
        git_cmd(&c, &["push", "-q", "origin", "main"]);
        // 가지의 upstream은 other/main입니다.
        git_cmd(&f.a(), &["branch", "-q", "-u", "other/main"]);

        // origin은 우리와 끝 커밋이 같고, other에는 우리가 모르는 커밋이 있습니다.
        assert_eq!(
            check_named_remote(&f.a(), "origin"),
            UpstreamState::UpToDate
        );
        assert_eq!(check_named_remote(&f.a(), "other"), UpstreamState::Behind);
    }

    #[test]
    fn uses_the_upstream_branch_name_on_the_named_remote() {
        let f = Fixture::new();
        // 로컬 가지 work의 upstream은 origin/main이고, origin에는 work 가지가 없습니다.
        git_cmd(&f.a(), &["checkout", "-q", "-b", "work"]);
        git_cmd(&f.a(), &["branch", "-q", "-u", "origin/main"]);
        assert_eq!(
            check_named_remote(&f.a(), "origin"),
            UpstreamState::UpToDate
        );
        // work에 커밋을 하면 main보다 앞섭니다. (main과 견준 값입니다)
        commit_file(&f.a(), "work.txt", "w");
        assert_eq!(check_named_remote(&f.a(), "origin"), UpstreamState::Ahead);
    }

    #[test]
    fn never_contacts_a_remote_that_is_not_configured() {
        let f = Fixture::new();
        // 원격 목록에 없는 이름입니다.
        assert_eq!(
            check_named_remote(&f.a(), "backup"),
            UpstreamState::NotChecked
        );
        // 다른 bare 저장소에 같은 커밋을 올려 둡니다. 원격으로 더하지는 않습니다.
        // 그 경로로 접속했다면 UpToDate가 나왔을 것입니다.
        let elsewhere = f.bare("elsewhere.git");
        git_cmd(&f.a(), &["push", "-q", elsewhere.to_str().unwrap(), "main"]);
        assert_eq!(
            check_named_remote(&f.a(), elsewhere.to_str().unwrap()),
            UpstreamState::NotChecked
        );
        // 옵션처럼 보이는 글도 원격 이름이 아니라 접속하지 않습니다.
        assert_eq!(
            check_named_remote(&f.a(), "--upload-pack=x"),
            UpstreamState::NotChecked
        );
    }

    // 저장소 설정에 주소(url)가 없는 원격은 저장소에 있는 원격이 아닙니다. 접속하지 않고 "확인 안 함"입니다.
    // (`git remote`는 이런 이름도 내고, `ls-remote -- <이름>`은 그 이름을 주소로 읽습니다)
    #[test]
    fn a_remote_without_an_address_in_the_repository_config_is_not_checked() {
        let f = Fixture::new();
        git_cmd(
            &f.a(),
            &[
                "config",
                "remote.ghost.fetch",
                "+refs/heads/*:refs/remotes/ghost/*",
            ],
        );
        git_cmd(&f.a(), &["config", "remote.blank.url", ""]);
        assert_eq!(
            check_named_remote(&f.a(), "ghost"),
            UpstreamState::NotChecked
        );
        assert_eq!(
            check_named_remote(&f.a(), "blank"),
            UpstreamState::NotChecked
        );
        // 주소가 있는 origin은 그대로 견줍니다.
        assert_eq!(
            check_named_remote(&f.a(), "origin"),
            UpstreamState::UpToDate
        );
    }

    // 저장소 자신의 설정 파일 밖(끌어온 파일, 전역 설정)에만 주소가 적힌 원격은 저장소에 있는 원격이 아닙니다.
    // 항목에 그 이름을 적어도 접속하지 않고 "확인 안 함"입니다. (접속했다면 원본에 새 커밋이 있어 뒤처짐이었습니다)
    #[test]
    fn a_remote_named_only_outside_the_repository_config_is_not_checked() {
        let f = Fixture::new();
        let origin = f.dir.path().join("origin.git");
        // a의 원격은 끌어온 파일의 inc 하나뿐이고, 그 주소(원본)에는 a가 모르는 커밋이 하나 더 있습니다.
        git_cmd(&f.a(), &["remote", "remove", "origin"]);
        include_remote(&f.a(), "inc", origin.to_str().unwrap());
        f.push_from_b("two.txt");
        let mut item = tool(&f.a());
        item.remote = Some("inc".to_string());
        let st = check_tool(&item, true);
        assert!(st.found);
        assert_eq!(st.upstream, UpstreamState::NotChecked);

        // 같은 이름과 주소를 저장소 자신의 설정에 적으면 견줍니다.
        git_cmd(
            &f.a(),
            &["config", "remote.inc.url", origin.to_str().unwrap()],
        );
        assert_eq!(check_tool(&item, true).upstream, UpstreamState::Behind);
    }

    // 가지와 이름이 같은 태그가 있어도 그 가지(refs/heads/main)와 견줍니다.
    #[test]
    fn a_branch_named_like_a_tag_is_still_compared() {
        let f = Fixture::new();
        git_cmd(&f.a(), &["tag", "main"]);
        assert_eq!(
            check_named_remote(&f.a(), "origin"),
            UpstreamState::UpToDate
        );
        // 원본에 새 커밋이 생기면 뒤처졌다고 압니다.
        f.push_from_b("two.txt");
        assert_eq!(check_named_remote(&f.a(), "origin"), UpstreamState::Behind);
    }

    #[test]
    fn repository_without_remotes_is_not_checked() {
        let dir = tempfile::tempdir().unwrap();
        git_cmd(dir.path(), &["init", "-q"]);
        commit_file(dir.path(), "one.txt", "1");
        assert_eq!(
            check_named_remote(dir.path(), "origin"),
            UpstreamState::NotChecked
        );
        // 꺼내져 있는 가지가 없으면(detached HEAD) 견줄 대상이 없습니다.
        git_cmd(dir.path(), &["checkout", "-q", "--detach"]);
        assert_eq!(
            check_named_remote(dir.path(), "origin"),
            UpstreamState::Unknown
        );
    }

    #[test]
    fn detached_head_and_unpushed_branch_and_unreachable_remote_are_unknown() {
        let f = Fixture::new();
        let item = tool(&f.a());
        // 새 브랜치는 원본에 없어서 ls-remote 출력이 비어 있습니다.
        git_cmd(&f.a(), &["checkout", "-q", "-b", "feature/x"]);
        assert_eq!(check_tool(&item, true).upstream, UpstreamState::Unknown);
        // 브랜치가 없는(detached) 상태
        git_cmd(&f.a(), &["checkout", "-q", "--detach"]);
        assert_eq!(check_tool(&item, true).upstream, UpstreamState::Unknown);
        // 닿을 수 없는 원격
        git_cmd(&f.a(), &["checkout", "-q", "main"]);
        git_cmd(
            &f.a(),
            &[
                "remote",
                "set-url",
                "origin",
                "/nonexistent-system-ops-remote",
            ],
        );
        assert_eq!(check_tool(&item, true).upstream, UpstreamState::Unknown);
    }

    // 폴더가 없거나 git 저장소가 아닐 때만 "찾을 수 없음"입니다.
    #[test]
    fn tool_missing_only_when_the_folder_or_git_is_absent() {
        let mut item = tool(Path::new("/nonexistent-system-ops-tool"));
        let st = check_tool(&item, true);
        assert!(!st.found);
        assert_eq!(
            st,
            PluginStatus::empty("demo", ItemKind::Tool, Scope::Personal)
        );
        // 폴더를 적지 않았어도 같습니다.
        item.path = None;
        assert!(!check_tool(&item, true).found);
        // git 저장소가 아닌 폴더도 found=false입니다.
        let plain = tempfile::tempdir().unwrap();
        let st = check_tool(&tool(plain.path()), true);
        assert!(!st.found);
        assert_eq!(st.kind, ItemKind::Tool);
        // 폴더 자리에 파일이 있어도 폴더가 없는 것이라 found=false입니다.
        let file = plain.path().join("demo.txt");
        std::fs::write(&file, "demo").unwrap();
        assert!(!check_tool(&tool(&file), true).found);
        // git 저장소면 찾았고, 종류는 도구이고, 끝 커밋을 읽습니다.
        let f = Fixture::new();
        let st = check_tool(&tool(&f.a()), true);
        assert!(st.found);
        assert_eq!(st.kind, ItemKind::Tool);
        assert_eq!(st.name, "demo");
        assert!(st.head.is_some());
    }

    // 닿을 수 없는 도구 폴더(위 폴더의 권한이 000)는 없다는 것을 확인하지 못했으니 "알 수 없음"입니다.
    // 찾을 수 없음 결과(plugin.missing)가 생기지 않고, 확인하지 못했다는 경고(경로 없음)를 하나 남깁니다.
    #[cfg(unix)]
    #[test]
    fn unreachable_tool_folder_is_unknown_not_missing() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        let folder = locked.join("demo-tools");
        std::fs::create_dir_all(&folder).unwrap();
        git_cmd(&folder, &["init", "-q"]);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // root는 권한과 상관없이 읽으므로 이 경우는 건너뜁니다.
        let reachable = std::fs::read_dir(&locked).is_ok();
        let (st, warnings) = check_tool_warned(&tool(&folder), true);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !reachable {
            assert_eq!(
                warnings,
                ["경고: 도구 demo의 폴더에 닿지 못해 확인하지 못했습니다"]
            );
            assert_eq!(
                st,
                PluginStatus::unknown("demo", ItemKind::Tool, Scope::Personal)
            );
            let findings = crate::rules::plugin::plugin_findings(&[st], chrono::Utc::now());
            assert!(
                findings.iter().all(|f| !f.id.starts_with("plugin.missing")),
                "{findings:?}"
            );
        }
    }

    // 오프라인이면 원격과 견주는 칸만 "확인 안 함"이고, 끝 커밋과 손댄 파일 수는 읽습니다.
    #[test]
    fn tool_offline_is_not_checked() {
        let f = Fixture::new();
        // 원본에 새 커밋이 있어도 오프라인이면 접속하지 않습니다.
        f.push_from_b("two.txt");
        std::fs::write(f.a().join("one.txt"), "changed").unwrap();
        let st = check_tool(&tool(&f.a()), false);
        assert!(st.found);
        assert_eq!(st.upstream, UpstreamState::NotChecked);
        assert!(st.head.is_some());
        assert_eq!(st.dirty, 1);
    }

    // 항목에 적은 원격 이름(remote)으로 견줍니다. origin이 없어도 그 이름이 저장소에 있으면 됩니다.
    #[test]
    fn the_remote_named_in_the_item_is_compared() {
        let f = Fixture::new();
        git_cmd(&f.a(), &["remote", "rename", "origin", "hub"]);
        let mut item = tool(&f.a());
        // 적지 않으면 origin인데, 저장소에 없으니 접속하지 않습니다.
        assert_eq!(check_tool(&item, true).upstream, UpstreamState::NotChecked);
        item.remote = Some("hub".to_string());
        assert_eq!(check_tool(&item, true).upstream, UpstreamState::UpToDate);
    }

    // 줄의 구분은 넘겨받은 값입니다.
    #[test]
    fn the_row_takes_the_scope_it_is_given() {
        let f = Fixture::new();
        for scope in [Scope::Personal, Scope::Company] {
            let st = super::check_tool(
                &tool(&f.a()),
                scope,
                Path::new("/nonexistent-home"),
                &mut RemoteGate::new(false, None),
                &mut Vec::new(),
            );
            assert_eq!(st.scope, scope);
        }
    }

    #[test]
    fn reports_head_and_dirty_count() {
        let f = Fixture::new();
        let st = check_tool(&tool(&f.a()), false);
        assert_eq!(st.head.as_deref().map(str::len), Some(7));
        assert_eq!(st.dirty, 0);
        std::fs::write(f.a().join("one.txt"), "changed").unwrap();
        std::fs::write(f.a().join("new.txt"), "new").unwrap();
        assert_eq!(check_tool(&tool(&f.a()), false).dirty, 2);
    }

    // 폴더를 `~/…`로 적으면 넘겨받은 홈 폴더 아래에서 찾습니다.
    #[test]
    fn a_home_relative_folder_is_found_under_the_given_home() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("tools/demo");
        std::fs::create_dir_all(&dir).unwrap();
        git_cmd(&dir, &["init", "-q"]);
        let mut item = ItemConfig::new(ItemKind::Tool, "demo");
        item.path = Some("~/tools/demo".to_string());
        let st = super::check_tool(
            &item,
            Scope::Company,
            home.path(),
            &mut RemoteGate::new(false, None),
            &mut Vec::new(),
        );
        assert!(st.found);
        assert_eq!(st.scope, Scope::Company);
    }

    // 손으로 적은 폴더도 등록이 폴더를 견줄 때와 같은 꼴로 엽니다. `~//…`는 홈 아래이고(`/…`가 아닙니다),
    // `..`은 글자로 접어서, 없는 폴더(skip)를 지나게 적어도 그 저장소를 찾습니다.
    #[test]
    fn a_hand_written_folder_is_opened_the_way_registration_compares_it() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("tools/demo-kit");
        std::fs::create_dir_all(&dir).unwrap();
        git_cmd(&dir, &["init", "-q"]);
        commit_file(&dir, "one.txt", "1");
        assert!(!home.path().join("tools/skip").exists());
        for path in ["~//tools/demo-kit", "~/tools/skip/../demo-kit"] {
            let mut item = ItemConfig::new(ItemKind::Tool, "demo-kit");
            item.path = Some(path.to_string());
            let mut warnings = Vec::new();
            let st = super::check_tool(
                &item,
                Scope::Company,
                home.path(),
                &mut RemoteGate::new(false, None),
                &mut warnings,
            );
            assert!(st.found, "{path}");
            assert_eq!(st.head.as_deref().map(str::len), Some(7), "{path}");
            assert!(warnings.is_empty(), "{path}: {warnings:?}");
        }
    }

    // `.git`은 있는데 git이 쓸 수 없는 폴더(빈 폴더 등)면 git은 위로 올라가 둘러싼 저장소를 봅니다.
    // 그 저장소의 커밋·변경·원격을 이 도구의 것으로 내지 않고, 더 묻지 않고 "알 수 없음"과 경고 하나를 냅니다.
    #[test]
    fn a_tool_whose_git_cannot_be_used_is_not_checked_as_the_enclosing_repository() {
        // a를 홈처럼 둘러싼 저장소로 씁니다. 원본(bare)에는 a가 모르는 커밋이 하나 더 있습니다.
        let f = Fixture::new();
        f.push_from_b("two.txt");
        let folder = f.a().join("tools/demo");
        std::fs::create_dir_all(folder.join(".git")).unwrap();
        std::fs::write(folder.join("note.txt"), "x").unwrap();
        // 둘러싼 저장소로 견줬다면 커밋·변경 수가 있고 원본보다 뒤처졌습니다.
        assert_eq!(check_named_remote(&f.a(), "origin"), UpstreamState::Behind);

        let (st, warnings) = check_tool_warned(&tool(&folder), true);
        assert_eq!(
            st,
            PluginStatus::unknown("demo", ItemKind::Tool, Scope::Personal)
        );
        assert!(st.found);
        assert_eq!((st.head.as_deref(), st.dirty), (None, 0));
        // 원격에 닿았다면 Behind였습니다.
        assert_eq!(st.upstream, UpstreamState::Unknown);
        assert_eq!(
            warnings,
            ["경고: 도구 demo의 폴더에서 git 저장소를 읽지 못해 확인하지 못했습니다"]
        );
        let findings = crate::rules::plugin::plugin_findings(&[st], chrono::Utc::now());
        assert!(findings.is_empty(), "{findings:?}");
    }

    // 위와 같은데, 둘러싼 저장소가 그 폴더의 파일을 추적합니다. 이때 git은 그 폴더를 둘러싼 저장소의 하위 폴더로
    // 읽으므로("저장소 안"이기는 합니다), "이 폴더가 뿌리인 저장소가 아니다"로만 걸러집니다.
    // 둘러싼 저장소의 커밋·변경·원격은 하나도 읽지 않습니다.
    #[test]
    fn a_tool_whose_git_cannot_be_used_and_whose_files_are_tracked_above_is_not_checked() {
        // a를 홈처럼 둘러싼 저장소로 씁니다. 원본(bare)에는 a가 모르는 커밋이 하나 더 있습니다.
        let f = Fixture::new();
        f.push_from_b("two.txt");
        // a가 tools/demo/note.txt를 커밋한 뒤에, 그 폴더의 .git을 빈 폴더로 둡니다.
        crate::testutil::commit_all(&f.a(), &[("tools/demo/note.txt", "x")]);
        let folder = f.a().join("tools/demo");
        std::fs::create_dir(folder.join(".git")).unwrap();
        // 전제: git은 이 폴더를 둘러싼 저장소가 추적하는 하위 폴더로 읽습니다. (저장소가 아니라고 읽는 위 시험과 다른 점)
        let seen = crate::folder::inspect_git(&folder).unwrap();
        assert!(seen.is_git);
        assert_eq!(seen.subdir.as_deref(), Some("tools/demo"));
        // 둘러싼 저장소로 견줬다면 커밋이 있고 원본보다 뒤처졌습니다.
        assert!(git_text(&f.a(), &["rev-parse", "--short", "HEAD"]).is_some());
        assert_eq!(check_named_remote(&f.a(), "origin"), UpstreamState::Behind);

        let (st, warnings) = check_tool_warned(&tool(&folder), true);
        assert_eq!(
            st,
            PluginStatus::unknown("demo", ItemKind::Tool, Scope::Personal)
        );
        assert!(st.found);
        assert_eq!((st.head.as_deref(), st.dirty), (None, 0));
        // 원격에 닿았다면 Behind였습니다.
        assert_eq!(st.upstream, UpstreamState::Unknown);
        assert_eq!(
            warnings,
            ["경고: 도구 demo의 폴더에서 git 저장소를 읽지 못해 확인하지 못했습니다"]
        );
        let findings = crate::rules::plugin::plugin_findings(&[st], chrono::Utc::now());
        assert!(findings.is_empty(), "{findings:?}");
    }

    // 보통 복제한 저장소와 연결된 작업 폴더(worktree)의 뿌리는 그대로 점검합니다.
    #[test]
    fn a_clone_and_a_linked_worktree_root_are_checked_normally() {
        let f = Fixture::new();
        let worktree = f.dir.path().join("wt");
        git_cmd(
            &f.a(),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "side",
                worktree.to_str().unwrap(),
                "origin/main",
            ],
        );
        for dir in [f.a(), worktree] {
            let (st, warnings) = check_tool_warned(&tool(&dir), true);
            assert!(st.found, "{}", dir.display());
            assert!(st.head.is_some(), "{}", dir.display());
            assert_eq!(st.upstream, UpstreamState::UpToDate, "{}", dir.display());
            assert!(warnings.is_empty(), "{warnings:?}");
        }
    }

    #[test]
    fn reads_version_from_plugin_manifests() {
        let dir = tempfile::tempdir().unwrap();
        git_cmd(dir.path(), &["init", "-q"]);
        let item = tool(dir.path());
        // 매니페스트가 없으면 None입니다.
        assert_eq!(check_tool(&item, false).version, None);

        // 순서의 뒤쪽부터 하나씩 만들면서, 앞쪽 파일이 이기는지 봅니다.
        std::fs::write(
            dir.path().join("pyproject.toml"),
            "[project]\nname = \"demo\"\nversion = \"5.0.0\"\n",
        )
        .unwrap();
        assert_eq!(check_tool(&item, false).version.as_deref(), Some("5.0.0"));
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"4.1.0\"\n",
        )
        .unwrap();
        assert_eq!(check_tool(&item, false).version.as_deref(), Some("4.1.0"));
        std::fs::write(dir.path().join("plugin.json"), r#"{"version":"3.5.0"}"#).unwrap();
        assert_eq!(check_tool(&item, false).version.as_deref(), Some("3.5.0"));
        std::fs::create_dir(dir.path().join(".claude-plugin")).unwrap();
        std::fs::write(
            dir.path().join(".claude-plugin/plugin.json"),
            r#"{"name":"demo","version":"3.28.1"}"#,
        )
        .unwrap();
        assert_eq!(check_tool(&item, false).version.as_deref(), Some("3.28.1"));
        std::fs::write(dir.path().join("package.json"), r#"{"version":"2.0.0"}"#).unwrap();
        assert_eq!(check_tool(&item, false).version.as_deref(), Some("2.0.0"));
    }

    #[test]
    fn unreadable_manifests_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        git_cmd(dir.path(), &["init", "-q"]);
        let item = tool(dir.path());
        // 깨진 JSON, version 없음, 1 MiB 초과 파일은 건너뛰고 다음 파일을 봅니다.
        std::fs::write(dir.path().join("package.json"), "{ not json").unwrap();
        std::fs::create_dir(dir.path().join(".claude-plugin")).unwrap();
        std::fs::write(
            dir.path().join(".claude-plugin/plugin.json"),
            r#"{"name":"x"}"#,
        )
        .unwrap();
        let big = format!(
            r#"{{"version":"9.9.9","pad":"{}"}}"#,
            "x".repeat(2 * 1024 * 1024)
        );
        std::fs::write(dir.path().join("plugin.json"), big).unwrap();
        // Cargo.toml의 version.workspace = true 는 문자열이 아니므로 건너뜁니다.
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion.workspace = true\n",
        )
        .unwrap();
        assert_eq!(check_tool(&item, false).version, None);
        std::fs::write(
            dir.path().join("pyproject.toml"),
            "[project]\nversion = \"1.2.3\"\n",
        )
        .unwrap();
        assert_eq!(check_tool(&item, false).version.as_deref(), Some("1.2.3"));
    }

    #[test]
    fn status_json_has_no_path() {
        let f = Fixture::new();
        let st = check_tool(&tool(&f.a()), true);
        let json = serde_json::to_string(&st).unwrap();
        let tmp_path_str = f.dir.path().to_str().unwrap();
        assert!(!json.contains(tmp_path_str), "{json}");
        assert!(!json.contains("path"), "{json}");
        // 칸 이름과 값의 모양. 종류는 항목의 종류 글이고, 다른 장비와 견준 칸(sync)은 없습니다.
        assert!(json.contains(r#""kind":"tool""#), "{json}");
        assert!(json.contains(r#""upstream":"up-to-date""#), "{json}");
        assert!(json.contains(r#""marketplace":null"#), "{json}");
        assert!(!json.contains("sync"), "{json}");
    }
}
