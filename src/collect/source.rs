// 프로젝트의 파일을 찾고 읽는 층입니다. 이 장비의 폴더 그대로이거나, 저장소의 한 커밋입니다. (읽기 전용)
// 어느 쪽이든 같은 규칙으로 찾습니다. 두 단계 깊이까지, 건너뛰는 폴더를 빼고, 폴더 훑기 순서로.
// 커밋은 `git ls-tree`와 `git cat-file`로만 읽습니다. 가지를 바꾸거나, 받아 오거나, 파일을 풀어 두지 않습니다.

use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, bail};

use crate::exec::{self, ExecError, RawOutput};

// 저장소의 한 커밋에서 읽을 자리입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeSource {
    // git 명령을 돌릴 폴더입니다. (저장소 안 어느 폴더든 됩니다)
    pub repo: PathBuf,
    // 읽을 커밋의 전체 해시입니다.
    pub commit: String,
    // 저장소 뿌리에서 프로젝트 폴더까지입니다. 뿌리면 "", 아니면 "apps/web"처럼 끝에 `/` 없이 씁니다.
    pub prefix: String,
}

// 프로젝트의 파일을 읽는 곳입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    // 이 장비의 프로젝트 폴더 그대로입니다.
    Folder(PathBuf),
    // 저장소의 한 커밋입니다.
    Tree(TreeSource),
}

// 찾은 파일 하나입니다. rel은 프로젝트 기준 상대 경로(`/` 구분), name은 마지막 조각입니다.
pub struct FoundFile {
    pub rel: String,
    pub name: String,
}

// 탐색에서 건너뛰는 폴더 이름입니다.
const SKIP_DIRS: [&str; 12] = [
    "node_modules",
    ".git",
    "vendor",
    "Library",
    "Temp",
    "dist",
    "build",
    ".next",
    ".venv",
    "venv",
    "target",
    "__pycache__",
];

// 들어가는 폴더의 깊이입니다. 뿌리가 0이고, 깊이 2의 폴더 안으로는 들어가지 않습니다. (`a/b/x`까지 읽습니다)
const MAX_DEPTH: usize = 2;

// depth 깊이에 있는 폴더 name 안으로 들어가는지입니다. 폴더 훑기와 커밋 목록이 함께 씁니다.
fn enters_dir(name: &str, depth: usize) -> bool {
    depth < MAX_DEPTH && !SKIP_DIRS.contains(&name)
}

// 커밋에서 앞부분만 읽을 때(read_head)도 이보다 큰 파일은 읽지 않습니다(20 MiB, lock 파일 크기 제한과 같습니다).
// git cat-file은 앞부분만 꺼낼 수 없어 내용을 다 읽은 뒤 자르므로, 쓰는 메모리를 이만큼으로 묶어 둡니다.
const MAX_TREE_HEAD_BYTES: u64 = 20 * 1024 * 1024;

// 한 폴더 안에서 이름을 정렬하는 열쇠입니다(바이트 순). 폴더 훑기와 커밋 목록이 함께 씁니다.
fn name_key(name: &str) -> &[u8] {
    name.as_bytes()
}

impl Source {
    // 프로젝트 기준 두 단계 깊이까지의 일반 파일을 폴더 훑기 순서로 돌려줍니다.
    // 한 폴더 안에서 이름의 바이트 순이고, 하위 폴더는 그 이름의 자리에서 끝까지 들어간 뒤 다음으로 갑니다.
    // 오류는 폴더면 뿌리 폴더를 읽을 수 없을 때, 커밋이면 git으로 그 커밋을 읽지 못했을 때만 냅니다.
    pub fn files(&self) -> anyhow::Result<Vec<FoundFile>> {
        match self {
            Source::Folder(root) => folder_files(root),
            Source::Tree(tree) => tree.files(),
        }
    }

    // 일반 파일이고 max_bytes 이하이고 UTF-8이면 내용을 돌려줍니다. 아니면(없거나 읽을 수 없어도) None입니다.
    pub fn read(&self, rel: &str, max_bytes: u64) -> Option<String> {
        match self {
            Source::Folder(root) => read_file(&root.join(rel), max_bytes),
            Source::Tree(tree) => String::from_utf8(tree.blob(rel, max_bytes)?).ok(),
        }
    }

    // 일반 파일의 앞 max_bytes까지만 읽습니다. UTF-8이 아닌 바이트는 �로 바꿔 읽습니다.
    // 커밋에서는 MAX_TREE_HEAD_BYTES보다 큰 파일은 읽지 않습니다(None).
    pub fn read_head(&self, rel: &str, max_bytes: u64) -> Option<String> {
        let bytes = match self {
            Source::Folder(root) => read_file_head(&root.join(rel), max_bytes)?,
            // 커밋의 내용은 앞부분만 꺼낼 수 없어서, 다 읽은 뒤 잘라 냅니다.
            Source::Tree(tree) => {
                let mut bytes = tree.blob(rel, MAX_TREE_HEAD_BYTES)?;
                bytes.truncate(usize::try_from(max_bytes).unwrap_or(usize::MAX));
                bytes
            }
        };
        // from_utf8_lossy: UTF-8이 아닌 바이트는 �로 바꿔 읽습니다.
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

// 폴더를 훑어 파일을 모읍니다. 뿌리 폴더를 읽을 수 없으면 오류입니다.
fn folder_files(root: &Path) -> anyhow::Result<Vec<FoundFile>> {
    // 뿌리는 반드시 읽을 수 있어야 하므로 여기서 먼저 확인합니다.
    std::fs::read_dir(root)
        .with_context(|| format!("폴더를 읽을 수 없습니다: {}", root.display()))?;
    let mut files = Vec::new();
    collect_files(root, "", 0, &mut files);
    Ok(files)
}

// dir 안의 파일을 모읍니다. depth는 뿌리가 0입니다. 링크는 따라가지 않습니다.
fn collect_files(dir: &Path, rel_prefix: &str, depth: usize, out: &mut Vec<FoundFile>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    // (이름, 종류)를 모아 이름의 바이트 순서로 정렬해 결과가 항상 같게 합니다.
    let mut items: Vec<(String, std::fs::FileType)> = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        // DirEntry::file_type은 심볼릭 링크를 따라가지 않습니다. 링크는 파일도 폴더도 아닙니다.
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        items.push((name, file_type));
    }
    items.sort_by(|a, b| name_key(&a.0).cmp(name_key(&b.0)));

    for (name, file_type) in items {
        let rel = format!("{rel_prefix}{name}");
        if file_type.is_file() {
            out.push(FoundFile { rel, name });
        } else if file_type.is_dir()
            && enters_dir(&name, depth)
            && !is_nested_repo(&dir.join(&name))
        {
            collect_files(&dir.join(&name), &format!("{rel}/"), depth + 1, out);
        }
    }
}

// 폴더 안에 `.git`이 있으면 따로 관리되는 저장소입니다. (파일이면 worktree, 폴더면 따로 clone한 저장소)
// 그 안의 다른 브랜치·복사본 내용이 이 프로젝트의 결과에 섞이지 않게 들어가지 않습니다.
fn is_nested_repo(dir: &Path) -> bool {
    // symlink_metadata: `.git`이 링크여도 따라가지 않고 있는지만 봅니다.
    std::fs::symlink_metadata(dir.join(".git")).is_ok()
}

// 폴더의 일반 파일을 읽습니다. max_bytes보다 크거나, UTF-8이 아니거나, 읽을 수 없으면 None입니다.
fn read_file(path: &Path, max_bytes: u64) -> Option<String> {
    // ok()?: Result를 Option으로 바꾸고, 실패하면 그 자리에서 None을 돌려줍니다.
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max_bytes {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

// 폴더의 일반 파일을 앞의 max_bytes까지만 바이트로 읽습니다. 없거나 일반 파일이 아니면 None입니다.
fn read_file_head(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    // Read 트레이트를 가져와야 take·read_to_end를 쓸 수 있습니다.
    use std::io::Read;
    // 일반 파일만 읽습니다. (폴더나 FIFO를 열다가 멈추지 않게 합니다)
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    // take: 최대 그 바이트 수까지만 읽는 읽기 도구로 감쌉니다.
    file.take(max_bytes).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

// `git ls-tree -l -z` 출력의 항목 하나입니다. size는 파일만 있습니다(폴더·하위 모듈은 None).
struct TreeEntry {
    mode: String,
    size: Option<u64>,
    path: String,
}

// 일반 파일의 모드인지입니다. 심볼릭 링크(120000)와 하위 모듈(160000)은 아닙니다.
fn is_regular_file_mode(mode: &str) -> bool {
    mode == "100644" || mode == "100755"
}

// 커밋의 전체 해시(SHA-1 40자, SHA-256 64자)인지입니다. git에 옵션으로 읽힐 값이 넘어가지 않게 합니다.
pub(crate) fn is_full_hash(commit: &str) -> bool {
    (commit.len() == 40 || commit.len() == 64) && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

impl TreeSource {
    // 커밋의 prefix 아래 파일 목록입니다. prefix가 그 커밋에 없으면 빈 목록입니다.
    fn files(&self) -> anyhow::Result<Vec<FoundFile>> {
        // prefix가 있으면 그 폴더 아래만 묻습니다. 그런 폴더가 없으면 git은 빈 목록을 줍니다.
        let under = (!self.prefix.is_empty()).then(|| format!("{}/", self.prefix));
        let mut files = Vec::new();
        for entry in self.ls_tree(true, under.as_deref())? {
            if !is_regular_file_mode(&entry.mode) {
                continue;
            }
            let rel = match &under {
                Some(under) => match entry.path.strip_prefix(under.as_str()) {
                    Some(rel) => rel,
                    None => continue,
                },
                None => entry.path.as_str(),
            };
            // 폴더 훑기와 같은 규칙입니다. 지나는 폴더마다 들어가는 폴더여야 합니다.
            let parts: Vec<&str> = rel.split('/').collect();
            let Some((name, dirs)) = parts.split_last() else {
                continue;
            };
            if !dirs
                .iter()
                .enumerate()
                .all(|(depth, dir)| enters_dir(dir, depth))
            {
                continue;
            }
            // 커밋에 적힌 파일인데 내용이 이 저장소에 없으면 git은 크기 대신 `BAD`를 줍니다(받아 오지 않으므로).
            // 그대로 두면 읽을 때 "없는 파일"과 같아져 패키지가 조용히 비므로, 목록에서 오류로 알립니다.
            if entry.size.is_none() {
                bail!(
                    "커밋의 파일 내용이 이 저장소에 없습니다 (부분 복제일 수 있습니다): {}",
                    entry.path
                );
            }
            files.push(FoundFile {
                rel: rel.to_string(),
                name: name.to_string(),
            });
        }
        // git은 폴더 이름 뒤에 `/`를 붙인 것처럼 정렬합니다("a.txt" < "a/x"). 폴더 훑기 순서로 다시 둡니다.
        // 경로를 조각별로 앞에서부터 비교하면 폴더 훑기 순서와 같습니다.
        files.sort_by(|a, b| {
            a.rel
                .split('/')
                .map(name_key)
                .cmp(b.rel.split('/').map(name_key))
        });
        Ok(files)
    }

    // 일반 파일 rel의 내용을 바이트로 읽습니다. max_bytes보다 큰 파일은 읽지 않습니다.
    // 없거나, 일반 파일이 아니거나(링크·하위 모듈·폴더), 읽지 못하면 None입니다.
    fn blob(&self, rel: &str, max_bytes: u64) -> Option<Vec<u8>> {
        let path = if self.prefix.is_empty() {
            rel.to_string()
        } else {
            format!("{}/{rel}", self.prefix)
        };
        // 먼저 그 경로의 모드와 크기를 봅니다. 경로가 정확히 같은 항목만 씁니다.
        let entry = self
            .ls_tree(false, Some(&path))
            .ok()?
            .into_iter()
            .find(|entry| entry.path == path)?;
        if !is_regular_file_mode(&entry.mode) || entry.size? > max_bytes {
            return None;
        }
        // 경로는 `<커밋>:` 뒤에 붙여 넘깁니다. (옵션으로 읽히지 않고, 저장소 뿌리 기준입니다)
        let object = format!("{}:{path}", self.commit);
        let out = git(&self.repo, &["cat-file", "blob", &object]).ok()?;
        out.ok.then_some(out.stdout)
    }

    // `git ls-tree -l -z`로 커밋의 항목을 읽습니다. recursive면 하위 폴더 안까지 읽습니다.
    // --literal-pathspecs: 경로를 `:(…)`·`*` 같은 표시 없이 글자 그대로 봅니다.
    // --full-tree: 저장소 안 어느 폴더에서 돌려도 경로를 저장소 뿌리 기준으로 보고 돌려줍니다.
    fn ls_tree(&self, recursive: bool, path: Option<&str>) -> anyhow::Result<Vec<TreeEntry>> {
        if !is_full_hash(&self.commit) {
            bail!("커밋은 전체 해시여야 합니다: {}", self.commit);
        }
        let mut args = vec!["--literal-pathspecs", "ls-tree", "-l", "-z", "--full-tree"];
        if recursive {
            args.push("-r");
        }
        args.push(&self.commit);
        if let Some(path) = path {
            args.extend(["--", path]);
        }
        let out = git(&self.repo, &args)?;
        if !out.ok {
            bail!(
                "커밋 {}의 파일 목록을 읽지 못했습니다: {}",
                self.commit,
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(parse_ls_tree(&out.stdout))
    }
}

// `git ls-tree -l -z` 출력을 항목으로 나눕니다. 항목은 `<모드> <종류> <해시> <크기>\t<경로>\0`입니다.
// 경로가 UTF-8이 아닌 항목은 뺍니다. (폴더 훑기도 그런 이름은 건너뜁니다)
fn parse_ls_tree(out: &[u8]) -> Vec<TreeEntry> {
    out.split(|&b| b == 0)
        .filter_map(|record| {
            let tab = record.iter().position(|&b| b == b'\t')?;
            let meta = std::str::from_utf8(&record[..tab]).ok()?;
            let path = std::str::from_utf8(&record[tab + 1..]).ok()?;
            let mut words = meta.split_whitespace();
            let mode = words.next()?.to_string();
            // 종류와 해시는 쓰지 않습니다. 크기는 폴더·하위 모듈이면 "-", 내용이 저장소에 없으면 "BAD"라 None이 됩니다.
            let size = words.nth(2)?.parse().ok();
            Some(TreeEntry {
                mode,
                size,
                path: path.to_string(),
            })
        })
        .collect()
}

// git을 돌립니다. 환경과 시간 제한은 exec::git과 같습니다. git이 없거나 돌리지 못하면 오류입니다.
fn git(dir: &Path, args: &[&str]) -> anyhow::Result<RawOutput> {
    exec::git_raw(dir, args).map_err(|e| match e {
        ExecError::NotFound(_) => anyhow!("git을 찾을 수 없습니다. git을 설치해 주세요."),
        e => anyhow!("git을 실행하지 못했습니다: {e}"),
    })
}

// (테스트) 폴더와 저장소의 한 커밋에서 같은 규칙으로 파일을 찾고 읽는지, 커밋을 읽어도 저장소가 그대로인지 봅니다.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{commit_all, git_cmd, git_out};

    const MAX: u64 = 1 << 20;

    // 새 저장소를 만들고 파일들을 커밋합니다. (임시 폴더, 커밋의 전체 해시)
    fn repo_with(files: &[(&str, &str)]) -> (tempfile::TempDir, String) {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        let commit = commit_all(t.path(), files);
        (t, commit)
    }

    fn tree(repo: &Path, commit: &str, prefix: &str) -> Source {
        Source::Tree(TreeSource {
            repo: repo.to_path_buf(),
            commit: commit.to_string(),
            prefix: prefix.to_string(),
        })
    }

    fn folder(dir: &Path) -> Source {
        Source::Folder(dir.to_path_buf())
    }

    fn rels(source: &Source) -> Vec<String> {
        source.files().unwrap().into_iter().map(|f| f.rel).collect()
    }

    #[test]
    fn a_commit_lists_the_same_files_in_the_same_order_as_its_folder() {
        let (t, commit) = repo_with(&[
            ("b.txt", "b"),
            ("a/x.txt", "x"),
            ("a/b/y.txt", "y"),
            ("a/b/c/too-deep.txt", "deep"),
            ("node_modules/m/package.json", "{}"),
            ("Zed.txt", "z"),
            ("a.txt", "a"),
        ]);
        // 한 폴더 안에서 이름의 바이트 순입니다. ("Zed.txt" < "a"(폴더) < "a.txt" < "b.txt")
        // 폴더 "a"는 그 자리에서 끝까지 들어가고, 깊이 3의 파일과 node_modules 아래는 없습니다.
        let expected = ["Zed.txt", "a/b/y.txt", "a/x.txt", "a.txt", "b.txt"];
        assert_eq!(rels(&folder(t.path())), expected);
        assert_eq!(rels(&tree(t.path(), &commit, "")), expected);
        // name은 rel의 마지막 조각입니다.
        for source in [folder(t.path()), tree(t.path(), &commit, "")] {
            for file in source.files().unwrap() {
                assert_eq!(Some(file.name.as_str()), file.rel.rsplit('/').next());
            }
        }
    }

    #[test]
    fn a_commit_skips_links_and_submodules() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        std::os::unix::fs::symlink("package.json", t.path().join("link.json")).unwrap();
        let first = commit_all(t.path(), &[("package.json", "{}")]);
        // 하위 모듈은 다른 커밋을 가리키는 항목(모드 160000)입니다. 아무 커밋 해시로 넣습니다.
        git_cmd(
            t.path(),
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{first},vendor-mod"),
            ],
        );
        git_cmd(t.path(), &["commit", "-q", "-m", "add submodule"]);
        let commit = git_out(t.path(), &["rev-parse", "HEAD"]).trim().to_string();
        // 커밋에 정말 링크와 하위 모듈이 들어 있는지 먼저 봅니다.
        let listing = git_out(t.path(), &["ls-tree", &commit]);
        assert!(listing.contains("120000 blob"), "{listing}");
        assert!(listing.contains("160000 commit"), "{listing}");

        let source = tree(t.path(), &commit, "");
        assert_eq!(rels(&source), ["package.json"]);
        assert_eq!(source.read("link.json", MAX), None);
        assert_eq!(source.read_head("link.json", MAX), None);
        assert_eq!(source.read("vendor-mod", MAX), None);
        assert_eq!(source.read("package.json", MAX).as_deref(), Some("{}"));
        // 폴더에서도 링크는 목록에 없습니다.
        assert_eq!(rels(&folder(t.path())), ["package.json"]);
    }

    #[test]
    fn a_commit_does_not_see_uncommitted_or_untracked_files() {
        let (t, commit) = repo_with(&[("requirements.txt", "flask==3.0.0\n")]);
        // 커밋 뒤에 작업 폴더에서 고치고(색인에도 올립니다), 추적하지 않는 파일을 만듭니다.
        std::fs::write(t.path().join("requirements.txt"), "django==5.0\n").unwrap();
        git_cmd(t.path(), &["add", "requirements.txt"]);
        std::fs::write(t.path().join("package.json"), "{}").unwrap();

        let source = tree(t.path(), &commit, "");
        assert_eq!(
            source.read("requirements.txt", MAX).as_deref(),
            Some("flask==3.0.0\n")
        );
        assert_eq!(rels(&source), ["requirements.txt"]);
        assert_eq!(source.read("package.json", MAX), None);
        assert_eq!(
            folder(t.path()).read("requirements.txt", MAX).as_deref(),
            Some("django==5.0\n")
        );
    }

    #[test]
    fn a_prefix_reads_only_that_sub_folder() {
        let (t, commit) = repo_with(&[
            ("apps/web/package.json", r#"{"name":"web"}"#),
            ("apps/api/requirements.txt", "fastapi\n"),
            ("package.json", r#"{"name":"root"}"#),
        ]);
        let web = tree(t.path(), &commit, "apps/web");
        assert_eq!(rels(&web), ["package.json"]);
        assert_eq!(
            web.read("package.json", MAX).as_deref(),
            Some(r#"{"name":"web"}"#)
        );
        // git을 저장소 안 다른 폴더에서 돌려도 prefix와 경로는 저장소 뿌리 기준입니다.
        let from_sub = tree(&t.path().join("apps/api"), &commit, "apps/web");
        assert_eq!(rels(&from_sub), ["package.json"]);
        assert_eq!(
            from_sub.read("package.json", MAX).as_deref(),
            Some(r#"{"name":"web"}"#)
        );
        // 그 커밋에 없는 prefix는 빈 목록입니다.
        assert_eq!(
            rels(&tree(t.path(), &commit, "apps/none")),
            Vec::<String>::new()
        );
    }

    #[test]
    fn depth_and_skipped_folders_count_from_the_prefix() {
        let (t, commit) = repo_with(&[
            ("apps/web/src/lib/util.js", "x"),
            ("apps/web/src/lib/deep/too-deep.js", "x"),
            ("apps/web/dist/package.json", "{}"),
            ("apps/web/package.json", "{}"),
        ]);
        let expected = ["package.json", "src/lib/util.js"];
        assert_eq!(rels(&tree(t.path(), &commit, "apps/web")), expected);
        assert_eq!(rels(&folder(&t.path().join("apps/web"))), expected);
    }

    #[test]
    fn names_with_spaces_and_odd_characters_are_read() {
        let (t, commit) = repo_with(&[
            ("my app/package.json", r#"{"name":"spaced"}"#),
            (":odd/-x/requirements.txt", "flask\n"),
        ]);
        let expected = [":odd/-x/requirements.txt", "my app/package.json"];
        let source = tree(t.path(), &commit, "");
        assert_eq!(rels(&source), expected);
        assert_eq!(rels(&folder(t.path())), expected);
        assert_eq!(
            source.read("my app/package.json", MAX).as_deref(),
            Some(r#"{"name":"spaced"}"#)
        );
        assert_eq!(
            source.read(":odd/-x/requirements.txt", MAX).as_deref(),
            Some("flask\n")
        );
        // 이름이 `:`로 시작하는 prefix도 그 폴더 그대로 읽습니다. (pathspec 표시로 읽히지 않습니다)
        assert_eq!(
            rels(&tree(t.path(), &commit, ":odd")),
            ["-x/requirements.txt"]
        );
    }

    #[test]
    fn read_respects_the_size_limit_and_read_head_cuts() {
        let big = "x".repeat(2000);
        let (t, commit) = repo_with(&[("big.txt", &big)]);
        for source in [tree(t.path(), &commit, ""), folder(t.path())] {
            assert_eq!(source.read("big.txt", 1000), None, "{source:?}");
            assert_eq!(source.read("big.txt", 2000).as_deref(), Some(big.as_str()));
            assert_eq!(source.read_head("big.txt", 1000).unwrap().len(), 1000);
            assert_eq!(
                source.read_head("big.txt", MAX).as_deref(),
                Some(big.as_str())
            );
            assert_eq!(source.read("missing.txt", MAX), None);
            assert_eq!(source.read_head("missing.txt", MAX), None);
        }
    }

    #[test]
    fn read_head_on_a_commit_skips_files_over_20_mib() {
        let limit = 20 * 1024 * 1024;
        let at_limit = "x".repeat(limit);
        let over_limit = "x".repeat(limit + 1);
        let (t, commit) =
            repo_with(&[("at-limit.txt", &at_limit), ("over-limit.txt", &over_limit)]);
        let source = tree(t.path(), &commit, "");
        // 20 MiB까지는 전처럼 앞부분을 읽고, 그보다 크면 내용을 꺼내지 않습니다.
        assert_eq!(
            source.read_head("at-limit.txt", 1000).as_deref(),
            Some(&at_limit[..1000])
        );
        assert_eq!(source.read_head("over-limit.txt", 1000), None);
    }

    #[test]
    fn read_needs_utf8_but_read_head_replaces_bad_bytes() {
        let t = tempfile::tempdir().unwrap();
        git_cmd(t.path(), &["init", "-q"]);
        std::fs::write(t.path().join(".npmrc"), b"a=\xff\n").unwrap();
        let commit = commit_all(t.path(), &[]);
        for source in [tree(t.path(), &commit, ""), folder(t.path())] {
            assert_eq!(source.read(".npmrc", MAX), None, "{source:?}");
            assert_eq!(
                source.read_head(".npmrc", MAX).as_deref(),
                Some("a=\u{fffd}\n")
            );
        }
    }

    #[test]
    fn a_missing_commit_or_folder_is_an_error() {
        let (t, _) = repo_with(&[("package.json", "{}")]);
        let missing = "0123456789abcdef0123456789abcdef01234567";
        assert!(tree(t.path(), missing, "").files().is_err());
        assert!(folder(&t.path().join("nope")).files().is_err());
        // git 저장소가 아닌 곳에서 커밋을 읽어도 오류입니다.
        let plain = tempfile::tempdir().unwrap();
        assert!(tree(plain.path(), missing, "").files().is_err());
        // 전체 해시가 아닌 값(가지 이름, 옵션처럼 보이는 값)은 git에 넘기지 않고 거절합니다.
        for not_a_hash in ["HEAD", "main", "-r", "--output=x"] {
            let source = tree(t.path(), not_a_hash, "");
            assert!(source.files().is_err(), "{not_a_hash}");
            assert_eq!(source.read("package.json", MAX), None, "{not_a_hash}");
        }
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
        status: String,
        head: String,
        branches: String,
    }

    // `.git` 아래 파일을 먼저 보고, 그다음 상태·HEAD·가지 목록을 봅니다.
    fn repo_state(dir: &Path) -> RepoState {
        let mut git_dir = Vec::new();
        git_dir_files(&dir.join(".git"), "", &mut git_dir);
        RepoState {
            git_dir,
            status: git_out(dir, &["status", "--porcelain"]),
            head: git_out(dir, &["rev-parse", "HEAD"]),
            branches: git_out(dir, &["branch", "-a"]),
        }
    }

    #[test]
    fn a_commit_whose_file_contents_are_not_in_the_repository_is_an_error() {
        // 내용(blob) 없이 커밋과 폴더 목록만 받아 온 부분 복제입니다.
        let (origin, _) = repo_with(&[("package.json", "{}"), ("web/package-lock.json", "{}")]);
        git_cmd(origin.path(), &["config", "uploadpack.allowFilter", "true"]);
        let parent = tempfile::tempdir().unwrap();
        // file:// 주소여야 git이 로컬 복사 대신 필터를 지키며 받아 옵니다.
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
        let clone = parent.path().join("clone");
        let commit = git_out(&clone, &["rev-parse", "HEAD"]).trim().to_string();
        let objects_before = git_out(&clone, &["count-objects", "-v"]);

        let source = tree(&clone, &commit, "");
        let Err(err) = source.files() else {
            panic!("내용이 빠진 커밋의 목록은 오류여야 합니다");
        };
        assert_eq!(source.read("package.json", MAX), None);
        // 목록을 읽고 읽기를 해 봐도 빠진 내용을 받아 오지 않았습니다.
        assert_eq!(git_out(&clone, &["count-objects", "-v"]), objects_before);
        let err = err.to_string();
        assert!(
            err.contains("커밋의 파일 내용이 이 저장소에 없습니다 (부분 복제일 수 있습니다): "),
            "{err}"
        );
        assert!(err.contains("package.json"), "{err}");
    }

    #[test]
    fn listing_and_reading_a_commit_change_nothing_in_the_repository() {
        let (t, commit) = repo_with(&[("package.json", "{}"), ("web/package-lock.json", "{}")]);
        // 작업 폴더에 고친 파일과 추적하지 않는 파일도 둡니다.
        std::fs::write(t.path().join("package.json"), r#"{"changed":true}"#).unwrap();
        std::fs::write(t.path().join("new.txt"), "new").unwrap();
        let before = repo_state(t.path());

        let source = tree(t.path(), &commit, "");
        assert_eq!(rels(&source), ["package.json", "web/package-lock.json"]);
        assert_eq!(source.read("package.json", MAX).as_deref(), Some("{}"));
        assert_eq!(
            source.read_head("web/package-lock.json", MAX).as_deref(),
            Some("{}")
        );
        assert_eq!(source.read("missing.txt", MAX), None);
        assert_eq!(rels(&tree(t.path(), &commit, "web")), ["package-lock.json"]);

        assert_eq!(repo_state(t.path()), before);
        assert!(
            before.status.contains(" M package.json"),
            "{}",
            before.status
        );
        assert!(before.status.contains("?? new.txt"), "{}", before.status);
        assert_eq!(before.head.trim(), commit);
    }
}
