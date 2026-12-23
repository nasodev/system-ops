// 받기 전의 손질(8.3의 2~7번)입니다. 복사본 폴더에 있는 것을 믿지 않습니다.
// 폴더를 지우는 일은 place::remove에 맡기고, 이 파일이 지우는 것은 .git 아래의 보통 파일(잠금과 임시 파일)뿐입니다.
// 있음과 꼴은 모두 심볼릭 링크를 따라가지 않고 보고, 항목을 열어 보지 않습니다(FIFO를 열면 멈춥니다).

use std::fs::FileType;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use super::address::Address;
use super::env::{Call, Key, Site};
use super::once::{self, Job, Tools};
use super::place::{self, Place, Removed};
use super::reason::Reason;
use super::status::Line;

// 손질의 끝입니다. Go면 받아 오고, Stop이면 그 까닭으로 끝냅니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ready {
    Go,
    Stop(Reason),
}

// 손질 한 바퀴가 멈춘 까닭입니다. Anew는 복사본을 지우고 새로 만들어야 한다는 뜻입니다.
enum Halt {
    Anew,
    Stop(Reason),
}

// 5번이 쓰는 .git/config의 내용 전부입니다.
pub fn copy_config(url: &str) -> String {
    format!(
        "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n\tlogallrefupdates = true\n[remote \"origin\"]\n\turl = {url}\n"
    )
}

// 손질 2~7번입니다. "새로"는 한 번만 하고, 다시 한 바퀴에서 또 걸리면 git입니다.
// 된 때를 비운 줄을 지우기보다 먼저 쓰게 합니다(주소도 비우되, 설정의 주소와 다른 주소는 복사본이 지워질 때까지 남깁니다):
// 지우는 사이나 다시 받는 사이에 끊겨도 agent wake가 처음부터 받지 않습니다(결정 35의 ③).
pub fn prepare(
    job: &Job,
    address: &Address,
    key: Option<&Key>,
    line: &mut Line,
    tools: &Tools,
) -> Ready {
    match round(job, address, key, line, tools) {
        Ok(()) => return Ready::Go,
        Err(Halt::Stop(reason)) => return Ready::Stop(reason),
        Err(Halt::Anew) => {}
    }
    // 줄에 적힌 주소가 설정의 주소와 다르면 그 주소는 복사본이 없어질 때까지 줄에 둡니다. 지우기가 떨어지거나 끊기면 옛 복사본이
    // 남는데, 다음 맞추기가 주소가 바뀐 것을 다시 알아보고 지워야 새 주소를 옛 복사본에 받지 않습니다.
    if line.url.as_deref().is_some_and(|url| url != job.url) {
        line.ok_at = None;
    } else {
        line.clear_fetch();
    }
    if (tools.save)(line).is_err() {
        return Ready::Stop(Reason::Git);
    }
    match place::remove(job.data_dir, &place::folder_name(job.name)) {
        Ok(Removed::Gone) => line.url = None,
        Ok(Removed::Odd) => return Ready::Stop(Reason::OddCopy),
        // copies-trash의 자리가 폴더가 아닌 오류도 여기입니다: 이 프로젝트만 끝내고 실행은 잇습니다(결정 15).
        Ok(Removed::Missing) | Err(_) => return Ready::Stop(Reason::Git),
    }
    // 사람 없는 실행은 손질이 지운 복사본을 그 실행에서 다시 받지 않습니다(8.3).
    if !tools.first_sync {
        return Ready::Stop(Reason::FirstSync);
    }
    match round(job, address, key, line, tools) {
        Ok(()) => Ready::Go,
        Err(Halt::Stop(reason)) => Ready::Stop(reason),
        Err(Halt::Anew) => Ready::Stop(Reason::Git),
    }
}

fn round(
    job: &Job,
    address: &Address,
    key: Option<&Key>,
    line: &mut Line,
    tools: &Tools,
) -> Result<(), Halt> {
    let git_error = || Halt::Stop(Reason::Git);
    // 2번: copies와 그 아래 폴더가 진짜 폴더인가. 없으면 만들고, 알 수 없는 꼴이면 만지지 않습니다.
    let folder = place::folder_name(job.name);
    match place::make(job.data_dir, &folder) {
        Ok(Place::Dir) => {}
        Ok(Place::Odd) => return Err(Halt::Stop(Reason::OddCopy)),
        Ok(Place::Missing) | Err(_) => return Err(git_error()),
    }
    let dir = place::copy_dir(job.data_dir, &folder);
    let git = dir.join(".git");
    // 3번: git을 하나도 띄우기 전에 복사본의 꼴을 봅니다(결정 35의 ①).
    if odd_shape(&dir, &git) {
        return Err(Halt::Anew);
    }
    // .git이 바깥을 가리키는 링크나 gitfile이면 init이 그 너머를 고칩니다. HEAD가 없는 .git 폴더에서 init을 돌리면
    // 그 안에 남은 config와 훅이 읽히고, config가 바깥의 설정 파일을 가리키는 링크이면 init이 링크 너머를 고쳐 씁니다.
    // 그래서 .git이 아예 없을 때만 init을 돌리고 나머지 꼴은 먼저 지웁니다.
    if look(&git) == Look::Missing {
        // 줄에 마지막으로 된 때가 남아 있어도 복사본이 없으면 처음부터 받는 일입니다. 사람 없는 실행은 하지 않습니다(결정 35의 ④).
        if !tools.first_sync {
            line.clear_fetch();
            return Err(Halt::Stop(Reason::FirstSync));
        }
        // 받아 온 줄인데 복사본이 없으면 여기서부터는 처음부터 받는 일이라, 지울 때처럼 비운 줄을 먼저 쓰게 합니다.
        if line.url.is_some() || line.ok_at.is_some() {
            line.clear_fetch();
            (tools.save)(line).map_err(|_| git_error())?;
        }
        let copies = place::copies_dir(job.data_dir);
        let site = Site {
            outer: tools.outer,
            temp_home: tools.temp_home,
            copies: &copies,
            address,
            key,
        };
        once::launch(&Call::Init, once::LOCAL, &dir, &site, tools).map_err(Halt::Stop)?;
    }
    // 4번: 다른 저장소의 객체를 끌어오는 파일이 있거나, 받아 온 주소가 설정의 주소와 다르면 새로 만듭니다.
    // 주소가 적히지 않은 줄(받다가 끊긴 꼴)의 복사본은 지우지 않습니다.
    if look(&git.join("objects/info/alternates")) != Look::Missing
        || line.url.as_deref().is_some_and(|url| url != job.url)
    {
        return Err(Halt::Anew);
    }
    // 5번: 설정을 통째로 다시 씁니다.
    match look(&git.join("config")) {
        Look::Missing | Look::File => {}
        Look::Dir | Look::Other => return Err(Halt::Anew),
    }
    rewrite_config(&git, &copy_config(address.as_str())).map_err(|_| git_error())?;
    // 6번과 7번: 남은 잠금과 임시 파일을 치웁니다. 지우지 못한 것은 넘어갑니다(받아 오기가 떨어지면 그 까닭이 됩니다).
    clear_locks(&git);
    clear_temp_files(&git.join("objects"));
    Ok(())
}

// 자리 하나의 꼴입니다. Missing은 없다고 확인된 것뿐이고, 볼 수 없는 자리는 Other입니다.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Missing,
    Dir,
    File,
    Other,
}

fn look(path: &Path) -> Look {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Look::Missing,
        Ok(meta) if meta.file_type().is_dir() => Look::Dir,
        Ok(meta) if meta.file_type().is_file() => Look::File,
        _ => Look::Other,
    }
}

// 믿고 쓸 수 없는 꼴의 복사본인가입니다. .git이 아예 없는 것은 걸리지 않습니다(init이 만듭니다).
fn odd_shape(dir: &Path, git: &Path) -> bool {
    // 복사본 폴더 자체가 맨몸 저장소로 읽히는 꼴입니다.
    if look(&dir.join("HEAD")) != Look::Missing {
        return true;
    }
    match look(git) {
        Look::Missing => return false,
        Look::Dir => {}
        Look::File | Look::Other => return true,
    }
    // HEAD가 보통 파일이 아니거나 objects나 refs가 진짜 폴더가 아닌 .git은 끊긴 init이 남겼거나 심긴 것이고, 그 안에서는 init을
    // 다시 돌리지 않습니다. HEAD의 내용은 읽지 않습니다. commondir은 다른 저장소의 설정과 훅을 끌어옵니다.
    look(&git.join("HEAD")) != Look::File
        || look(&git.join("objects")) != Look::Dir
        || look(&git.join("refs")) != Look::Dir
        || look(&git.join("commondir")) != Look::Missing
        || !walk(git, &mut |_, kind| kind.is_dir() || kind.is_file())
}

// top 아래의 모든 항목을 each에 넘깁니다. 심볼릭 링크를 따라가지 않고 진짜 폴더로만 내려갑니다.
// 모두 읽었고 each가 모두 참이면 참입니다. 읽지 못한 폴더는 넘어가고 거짓이 됩니다.
fn walk(top: &Path, each: &mut dyn FnMut(&Path, FileType) -> bool) -> bool {
    let mut whole = true;
    let mut left = vec![top.to_path_buf()];
    while let Some(dir) = left.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            whole = false;
            continue;
        };
        for entry in entries {
            // DirEntry::file_type은 심볼릭 링크를 따라가지 않습니다.
            let Ok((path, kind)) = entry.and_then(|e| Ok((e.path(), e.file_type()?))) else {
                whole = false;
                continue;
            };
            whole &= each(&path, kind);
            if kind.is_dir() {
                left.push(path);
            }
        }
    }
    whole
}

// .git/config.new에 쓰고 이름을 바꿔 얹습니다. 새로 만드는 파일로만 열어, 그 이름에 심긴 링크 너머에 쓰지 않습니다.
// 그 이름이 이미 있으면 한 번만 지우고 다시 엽니다(링크면 링크만 지워집니다).
fn rewrite_config(git: &Path, text: &str) -> std::io::Result<()> {
    let new = git.join("config.new");
    let open = || {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new)
    };
    let mut file = match open() {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            // 지우지 못했으면(진짜 폴더) 다시 여는 것이 떨어집니다.
            let _ = std::fs::remove_file(&new);
            open()?
        }
        other => other?,
    };
    file.write_all(text.as_bytes())?;
    drop(file);
    std::fs::rename(&new, git.join("config"))
}

// 6번: .git 아래의 이름이 .lock으로 끝나는 보통 파일을 지웁니다. 훑는 동안에는 지우지 않고 모아 두었다가 지웁니다.
fn clear_locks(git: &Path) {
    let mut locks: Vec<PathBuf> = Vec::new();
    walk(git, &mut |path, kind| {
        if kind.is_file() && name_of(path).ends_with(b".lock") {
            locks.push(path.to_path_buf());
        }
        true
    });
    for lock in locks {
        let _ = std::fs::remove_file(lock);
    }
}

// 7번: 끊긴 받아 오기가 남긴 임시 파일을 지웁니다(결정 19). 들여다보는 폴더는 모두 진짜 폴더일 때만 엽니다.
fn clear_temp_files(objects: &Path) {
    // objects가 링크면 그 아래의 경로는 모두 링크 너머입니다.
    if look(objects) != Look::Dir {
        return;
    }
    clear_starting(&objects.join("pack"), b"tmp_");
    clear_starting(objects, b"tmp_obj_");
    for (path, kind) in entries_of(objects) {
        let name = name_of(&path);
        if kind.is_dir() && name.len() == 2 && name.iter().all(u8::is_ascii_hexdigit) {
            clear_starting(&path, b"tmp_obj_");
        }
    }
}

// dir이 진짜 폴더일 때만, 그 바로 아래의 이름이 prefix로 시작하는 보통 파일을 지웁니다.
fn clear_starting(dir: &Path, prefix: &[u8]) {
    if look(dir) != Look::Dir {
        return;
    }
    for (path, kind) in entries_of(dir) {
        if kind.is_file() && name_of(&path).starts_with(prefix) {
            let _ = std::fs::remove_file(path);
        }
    }
}

// 폴더 바로 아래의 항목들입니다. 읽지 못한 것은 뺍니다.
fn entries_of(dir: &Path) -> Vec<(PathBuf, FileType)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.path(), entry.file_type().ok()?)))
        .collect()
}

fn name_of(path: &Path) -> &[u8] {
    path.file_name().unwrap_or_default().as_encoded_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy::once::Outcome;
    use crate::copy::once::tests::{BLOG, NOW, at, fresh, names, refs, rig};
    use crate::testutil::{commit_file, git_cmd, git_out, snapshot};
    use std::os::unix::fs::symlink;

    #[test]
    fn a_folder_without_git_does_not_change_the_outer_repository() {
        let r = rig(); // 데이터 폴더는 r.root 아래다: r.root를 같은 원격을 origin으로 가진 바깥 저장소로 만든다
        git_cmd(&r.root, &["init", "-q"]);
        git_cmd(
            &r.root,
            &["remote", "add", "origin", r.remote.to_str().unwrap()],
        );
        commit_file(&r.root, "outer.txt", "outer");
        let outer = || {
            (
                std::fs::read_to_string(r.root.join(".git/config")).unwrap(),
                git_out(&r.root, &["for-each-ref"]),
                std::fs::read_to_string(r.root.join(".git/HEAD")).unwrap(),
                r.root.join(".git/FETCH_HEAD").exists(),
            )
        };
        let (before, mut line, copy) = (outer(), fresh("demo-blog"), r.copy("demo-blog"));
        assert_eq!(
            place::make(&r.data, &place::folder_name("demo-blog")).unwrap(),
            place::Place::Dir
        ); // .git이 없는 복사본 폴더
        assert!(matches!(
            r.sync("demo-blog", None, &mut line),
            Outcome::Fetched { .. }
        ));
        assert_eq!(
            refs(&copy),
            ["refs/remotes/origin/HEAD", "refs/remotes/origin/main"]
        ); // 제 .git에 받았다
        assert_eq!(outer(), before);
        std::fs::write(copy.join(".git/HEAD"), "broken\n").unwrap(); // 저장소가 아니게 된 복사본: 바깥 저장소로 올라가 받지 않는다
        assert_eq!(
            r.sync("demo-blog", Some("main"), &mut line),
            Outcome::Failed(Reason::Git)
        );
        assert_eq!(outer(), before);
    }

    #[test]
    fn planted_config_is_gone_after_the_rewrite() {
        let r = rig();
        let (mut line, copy) = (fresh("demo-blog"), r.copy("demo-blog"));
        r.sync("demo-blog", None, &mut line);
        let (config, remote, extra) = (
            copy.join(".git/config"),
            r.remote.to_str().unwrap(),
            r.root.join("planted.config"),
        );
        std::fs::write(
            &extra,
            format!(
                "[url \"{}/none-b.git\"]\n\tinsteadOf = {remote}\n",
                r.root.display()
            ),
        )
        .unwrap();
        let planted = format!(
            "{}[url \"{}/none-a.git\"]\n\tinsteadOf = {remote}\n[include]\n\tpath = {}\n[core]\n\talternateRefsCommand = demo-command\n",
            std::fs::read_to_string(&config).unwrap(),
            r.root.display(),
            extra.display()
        );
        std::fs::write(&config, planted).unwrap();
        assert!(matches!(
            r.sync("demo-blog", None, &mut line),
            Outcome::Unchanged { .. }
        )); // 심은 것이 들었다면 없는 저장소에서 받으려다 떨어진다
        let text = std::fs::read_to_string(&config).unwrap();
        assert_eq!(text, copy_config(remote));
        for word in ["insteadOf", "include", "alternateRefsCommand"] {
            assert!(!text.contains(word), "{word}");
        }
        assert_eq!(
            names(&copy.join(".git"))
                .iter()
                .filter(|name| name.contains("config"))
                .count(),
            1
        ); // 쓰던 임시 파일이 남지 않았다
        assert_eq!(
            copy_config("https://example.com/demo/demo-site.git"),
            "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n\tlogallrefupdates = true\n[remote \"origin\"]\n\turl = https://example.com/demo/demo-site.git\n"
        );
    }

    #[test]
    fn alternates_make_the_copy_anew() {
        let r = rig();
        let (mut line, copy) = (fresh("demo-blog"), r.copy("demo-blog"));
        r.sync("demo-blog", None, &mut line);
        std::fs::create_dir_all(copy.join(".git/objects/info")).unwrap();
        std::fs::write(
            copy.join(".git/objects/info/alternates"),
            format!("{}\n", r.seed.join(".git/objects").display()),
        )
        .unwrap();
        std::fs::write(copy.join(".git/marker"), "old").unwrap();
        assert_eq!(
            (line.url.as_deref(), line.ok_at),
            (Some(BLOG), Some(at(NOW)))
        );
        let (job, address) = (r.job("demo-blog", None), Address::local(&r.remote));
        assert_eq!(
            r.with_tools(&|_| None, |tools| prepare(
                &job, &address, None, &mut line, tools
            )),
            Ready::Go
        );
        assert_eq!((line.url.clone(), line.ok_at), (None, None)); // 지운 사이에 비었다
        assert_eq!(r.saved.take(), [(line.clone(), true)]); // 비운 줄을 먼저 쓰게 했고, 그때 옛 복사본은 아직 있었다(쓰기가 지우기보다 앞이다)
        assert!(
            !copy.join(".git/marker").exists()
                && !copy.join(".git/objects/info/alternates").exists()
                && copy.join(".git/HEAD").exists()
        ); // 새로 만든 저장소다
        assert!(matches!(
            r.sync("demo-blog", None, &mut line),
            Outcome::Fetched { .. }
        )); // 처음부터 다시 받았다
        assert_eq!(
            (line.url.as_deref(), line.ok_at),
            (Some(BLOG), Some(at(NOW)))
        );
        assert!(names(&r.data.join(place::TRASH)).is_empty()); // 옮겨 둔 옛 폴더가 남지 않았다
        std::fs::remove_dir_all(&copy).unwrap(); // 받아 온 줄(주소와 된 때가 있다)인데 복사본 폴더가 없는 때: 처음부터 받는 일이라 init 앞에 줄을 비워 쓰게 한다
        let at_save = std::cell::RefCell::new(Vec::new()); // 쓰게 한 줄과, 그때 복사본에 .git이 있었는지
        let save = |line: &Line| -> anyhow::Result<()> {
            at_save
                .borrow_mut()
                .push((line.clone(), copy.join(".git").exists()));
            Ok(())
        };
        assert_eq!(
            r.with_tools(&|_| None, |tools| prepare(
                &job,
                &address,
                None,
                &mut line,
                &Tools {
                    save: &save,
                    ..*tools
                }
            )),
            Ready::Go
        );
        assert_eq!(
            (line.url.clone(), line.ok_at, at_save.take()),
            (None, None, vec![(line.clone(), false)])
        ); // 비운 줄을 쓰게 한 때에 .git은 아직 없었다: 쓰기가 init보다 앞이다
        assert!(copy.join(".git/HEAD").exists()); // init은 그 뒤에 돌아 저장소를 만들었다
    } // 다시 받다가 끊겨도 agent wake가 처음부터 받지 않는다

    #[test]
    fn left_locks_and_temp_packs_are_cleared_and_the_fetch_works() {
        let r = rig();
        let (mut line, git) = (fresh("demo-blog"), r.copy("demo-blog").join(".git"));
        r.sync("demo-blog", None, &mut line);
        for dir in [
            "objects/pack",
            "objects/ab",
            "objects/info",
            "refs/remotes/origin",
            "keep.lock",
        ] {
            std::fs::create_dir_all(git.join(dir)).unwrap();
        }
        let left = [
            "config.lock",
            "HEAD.lock",
            "packed-refs.lock",
            "refs/remotes/origin/main.lock",
            "objects/pack/tmp_pack_demo",
            "objects/pack/tmp_idx_demo",
            "objects/tmp_obj_demo",
            "objects/ab/tmp_obj_demo",
        ];
        let kept = [
            "objects/pack/demo_tmp_pack",
            "objects/ab/demo_tmp_obj",
            "objects/info/tmp_obj_demo",
            "keep.lock/inner.txt",
            "locked",
        ];
        for file in left.iter().chain(&kept) {
            std::fs::write(git.join(file), "x").unwrap();
        }
        r.push_to("main", "b.txt", "two");
        assert!(matches!(
            r.sync("demo-blog", None, &mut line),
            Outcome::Fetched { .. }
        )); // 가지의 잠금이 남았으면 받지 못한다
        for file in left {
            assert!(!git.join(file).exists(), "{file}");
        }
        for file in kept {
            assert!(git.join(file).exists(), "{file}");
        }
        assert!(git.join("keep.lock").is_dir());
    } // 이름이 .lock으로 끝나도 폴더는 지우지 않는다(링크가 든 복사본은 3번의 꼴 검사가 통째로 새로 만든다: 아래 시험)

    #[test]
    fn a_planted_shape_makes_the_copy_anew() {
        for kind in [
            "commondir",
            "bare",
            "no-head",
            "no-objects",
            "no-refs",
            "head-folder",
            "fetch-head",
            "refs",
            "pack",
            "fifo",
        ] {
            let r = rig();
            let (mut line, copy, far) =
                (fresh("demo-blog"), r.copy("demo-blog"), r.root.join("far"));
            r.sync("demo-blog", None, &mut line);
            let git = copy.join(".git");
            std::fs::create_dir(&far).unwrap();
            std::fs::write(far.join("keep"), "x").unwrap();
            std::fs::write(git.join("marker"), "old").unwrap();
            match kind {
                "commondir" => std::fs::write(
                    git.join("commondir"),
                    format!("{}\n", r.seed.join(".git").display()),
                )
                .unwrap(), // 다른 저장소의 설정과 훅을 끌어오는 파일
                "bare" => std::fs::write(copy.join("HEAD"), "ref: refs/heads/main\n").unwrap(), // 복사본 폴더 자체가 맨몸 저장소로 읽히는 꼴
                "no-head" => std::fs::remove_file(git.join("HEAD")).unwrap(), // 끊긴 init이 남긴 꼴: 그 안에서 init을 돌리지 않는다
                "no-objects" => std::fs::remove_dir_all(git.join("objects")).unwrap(), // HEAD까지 쓰고 끊긴 init이 남긴 꼴: git이 저장소로 읽지 않는다
                "no-refs" => std::fs::remove_dir_all(git.join("refs")).unwrap(),
                "head-folder" => {
                    std::fs::remove_file(git.join("HEAD")).unwrap();
                    std::fs::create_dir(git.join("HEAD")).unwrap();
                } // HEAD의 자리에 폴더가 있는 꼴
                "fetch-head" => {
                    let _ = std::fs::remove_file(git.join("FETCH_HEAD"));
                    symlink(far.join("keep"), git.join("FETCH_HEAD")).unwrap();
                } // 받아 오기가 링크 너머에 쓰게 하는 꼴
                "refs" => {
                    std::fs::rename(git.join("refs/remotes"), far.join("remotes")).unwrap();
                    symlink(far.join("remotes"), git.join("refs/remotes")).unwrap();
                } // refs는 진짜 폴더로 두고 그 아래에 링크를 둔다: 받아 둔 가지를 링크 너머에 쓰게 하는 꼴
                "pack" => {
                    std::fs::rename(git.join("objects/pack"), far.join("pack")).unwrap();
                    symlink(far.join("pack"), git.join("objects/pack")).unwrap();
                    std::fs::write(far.join("pack/tmp_pack_demo"), "x").unwrap();
                } // 7번이 링크 너머의 임시 파일을 지우게 하는 꼴
                _ => assert!(
                    std::process::Command::new("mkfifo")
                        .arg(git.join("demo-fifo"))
                        .status()
                        .unwrap()
                        .success()
                ), // 열면 멈추는 파일(FIFO). HEAD는 보통 파일 그대로 둔다
            }
            assert!(
                matches!(
                    r.sync("demo-blog", None, &mut line),
                    Outcome::Fetched { .. }
                ),
                "{kind}"
            ); // 지우고 새로 만들어 처음부터 받았다
            assert!(
                !git.join("marker").exists()
                    && names(&copy) == [".git"]
                    && std::fs::symlink_metadata(git.join("HEAD"))
                        .unwrap()
                        .is_file(),
                "{kind}"
            );
            assert_eq!(
                std::fs::read_to_string(far.join("keep")).unwrap(),
                "x",
                "{kind}"
            ); // 링크 너머의 파일은 그대로다
            assert!(
                kind != "refs" || far.join("remotes/origin").is_dir(),
                "{kind}"
            );
            assert!(
                kind != "pack" || far.join("pack/tmp_pack_demo").exists(),
                "{kind}"
            );
        }
    }

    #[test]
    fn a_changed_address_makes_the_copy_anew_and_an_absent_one_does_not() {
        let r = rig();
        let (mut line, marker) = (fresh("demo-blog"), r.copy("demo-blog").join(".git/marker"));
        r.sync("demo-blog", None, &mut line);
        std::fs::write(&marker, "old").unwrap();
        assert!(
            matches!(
                r.sync("demo-blog", None, &mut line),
                Outcome::Unchanged { .. }
            ) && marker.exists()
        ); // 같은 주소: 그대로 쓴다
        line.url = None; // 주소가 적히지 않은 줄(받다가 끊긴 꼴): 지우지 않는다
        assert!(
            matches!(
                r.sync("demo-blog", None, &mut line),
                Outcome::Unchanged { .. }
            ) && marker.exists()
        );
        line.url = Some("git@example.com:demo/demo-old.git".into()); // 설정의 주소와 다르다: 지우고 처음부터
        assert!(
            matches!(
                r.sync("demo-blog", None, &mut line),
                Outcome::Fetched { .. }
            ) && !marker.exists()
        );
        assert_eq!(line.url.as_deref(), Some(BLOG));
    }

    #[test]
    fn a_changed_address_stays_in_the_line_until_the_copy_is_gone() {
        const OLD: &str = "git@example.com:demo/demo-old.git";
        let r = rig();
        let (mut line, copy, trash) = (
            fresh("demo-blog"),
            r.copy("demo-blog"),
            r.data.join(place::TRASH),
        );
        r.sync("demo-blog", None, &mut line);
        std::fs::write(copy.join(".git/marker"), "old").unwrap();
        line.url = Some(OLD.into()); // 줄에 적힌 주소가 설정의 주소와 다르다: 손질이 복사본을 지우려 한다
        std::fs::write(&trash, "x").unwrap(); // 지울 것을 옮겨 둘 자리가 폴더가 아니라 파일이다: 지우기가 오류로 돌아온다
        let (job, address, before) = (
            r.job("demo-blog", None),
            Address::local(&r.remote),
            snapshot(&r.data),
        );
        // 사람 없는 실행에서만 닿는 길이다(사용자가 돌린 project sync는 시작의 남은 것 치우기에서 먼저 멈춘다).
        assert_eq!(
            r.with_tools(&|_| None, |tools| prepare(
                &job,
                &address,
                None,
                &mut line,
                &Tools {
                    first_sync: false,
                    ..*tools
                }
            )),
            Ready::Stop(Reason::Git)
        );
        assert_eq!(snapshot(&r.data), before); // 복사본과 그 표시 파일, 옮겨 둘 자리의 파일이 모두 그대로다
        let kept = Line {
            url: Some(OLD.into()),
            ..fresh("demo-blog")
        };
        // 쓰게 한 줄에도 손에 든 줄에도 옛 주소가 남았고 된 때만 비었다(쓰게 한 때에 옛 복사본은 있었다)
        assert_eq!(
            (r.saved.take(), line.clone()),
            (vec![(kept.clone(), true)], kept.clone())
        );
        // 옮겨 둘 자리가 다시 폴더가 된 뒤, 사용자가 돌린 project sync의 규칙으로: 주소가 바뀐 것을 다시 알아보고 옛 복사본을 지운다
        std::fs::remove_file(&trash).unwrap();
        std::fs::create_dir(&trash).unwrap();
        assert_eq!(
            r.with_tools(&|_| None, |tools| prepare(
                &job, &address, None, &mut line, tools
            )),
            Ready::Go
        );
        assert_eq!(
            (r.saved.take(), line.clone()),
            (vec![(kept, true)], fresh("demo-blog"))
        ); // 지운 뒤의 줄에는 주소도 된 때도 없다
        assert!(
            !copy.join(".git/marker").exists()
                && copy.join(".git/HEAD").exists()
                && names(&trash).is_empty()
        ); // 옛 복사본은 지워졌고 새로 만든 저장소다
    }

    #[test]
    fn a_failed_save_stops_before_the_copy_is_removed() {
        let r = rig();
        let (mut line, copy) = (fresh("demo-blog"), r.copy("demo-blog"));
        r.sync("demo-blog", None, &mut line);
        std::fs::create_dir_all(copy.join(".git/objects/info")).unwrap();
        std::fs::write(
            copy.join(".git/objects/info/alternates"),
            format!("{}\n", r.seed.join(".git/objects").display()),
        )
        .unwrap(); // 손질이 복사본을 지우고 새로 만들려 하는 꼴
        std::fs::write(copy.join(".git/marker"), "old").unwrap();
        let (job, address, before) = (
            r.job("demo-blog", None),
            Address::local(&r.remote),
            snapshot(&r.data),
        );
        let save = |_: &Line| -> anyhow::Result<()> { Err(anyhow::anyhow!("demo")) }; // 비운 줄을 쓰지 못한 때
        assert_eq!(
            r.with_tools(&|_| None, |tools| prepare(
                &job,
                &address,
                None,
                &mut line,
                &Tools {
                    save: &save,
                    ..*tools
                }
            )),
            Ready::Stop(Reason::Git)
        );
        assert_eq!(snapshot(&r.data), before); // 지운 것도 옮긴 것도 없다: 복사본과 그 표시 파일이 그대로이고 옮겨 둘 자리도 생기지 않았다
    }

    #[test]
    fn a_failed_save_stops_before_init() {
        let r = rig();
        let (mut line, copy) = (fresh("demo-blog"), r.copy("demo-blog"));
        r.sync("demo-blog", None, &mut line);
        assert_eq!(
            (line.url.as_deref(), line.ok_at),
            (Some(BLOG), Some(at(NOW)))
        );
        std::fs::remove_dir_all(copy.join(".git")).unwrap(); // 받아 온 줄인데 복사본에 .git이 없는 꼴
        r.seen.take();
        let (job, address, before) = (
            r.job("demo-blog", None),
            Address::local(&r.remote),
            snapshot(&r.data),
        );
        let save = |_: &Line| -> anyhow::Result<()> { Err(anyhow::anyhow!("demo")) }; // 비운 줄을 쓰지 못한 때
        assert_eq!(
            r.with_tools(&|_| None, |tools| prepare(
                &job,
                &address,
                None,
                &mut line,
                &Tools {
                    save: &save,
                    ..*tools
                }
            )),
            Ready::Stop(Reason::Git)
        );
        assert_eq!(snapshot(&r.data), before); // .git이 생기지 않았다
        assert!(r.seen.borrow().is_empty()); // init을 띄우지 않았다
    }

    #[test]
    fn a_config_that_is_not_a_plain_file_makes_the_copy_anew() {
        for kind in ["dir", "link", "git-link"] {
            let r = rig();
            let (mut line, copy, outside) = (
                fresh("demo-blog"),
                r.copy("demo-blog"),
                r.root.join("outside"),
            );
            r.sync("demo-blog", None, &mut line);
            let config = copy.join(".git/config");
            std::fs::create_dir(&outside).unwrap();
            std::fs::write(outside.join("config"), "planted").unwrap();
            if kind == "git-link" {
                // .git 자체가 바깥 폴더의 링크
                std::fs::remove_dir_all(copy.join(".git")).unwrap();
                symlink(&outside, copy.join(".git")).unwrap();
            } else {
                std::fs::remove_file(&config).unwrap();
                if kind == "dir" {
                    std::fs::create_dir(&config).unwrap();
                } else {
                    symlink(outside.join("config"), &config).unwrap();
                }
            }
            assert!(
                matches!(
                    r.sync("demo-blog", None, &mut line),
                    Outcome::Fetched { .. }
                ),
                "{kind}"
            ); // 새로 만들어 처음부터 받았다
            assert!(
                std::fs::symlink_metadata(copy.join(".git"))
                    .unwrap()
                    .is_dir()
                    && std::fs::symlink_metadata(&config).unwrap().is_file(),
                "{kind}"
            );
            assert_eq!(
                std::fs::read_to_string(&config).unwrap(),
                copy_config(r.remote.to_str().unwrap()),
                "{kind}"
            );
            assert_eq!(
                (
                    std::fs::read_to_string(outside.join("config"))
                        .unwrap()
                        .as_str(),
                    names(&outside)
                ),
                ("planted", vec!["config".to_string()]),
                "{kind}"
            );
        } // 링크 너머는 그대로다
        let r = rig();
        let (mut line, copy, far) = (
            fresh("demo-blog"),
            r.copy("demo-blog"),
            r.root.join("far.config"),
        );
        r.sync("demo-blog", None, &mut line); // HEAD가 없는 .git에 바깥의 진짜 설정 파일을 가리키는 config 링크: 그 안에서 init을 돌리지 않는다
        let text = "[user]\n\tname = demo\n";
        std::fs::write(&far, text).unwrap();
        for name in ["HEAD", "config"] {
            std::fs::remove_file(copy.join(".git").join(name)).unwrap();
        }
        symlink(&far, copy.join(".git/config")).unwrap();
        assert!(matches!(
            r.sync("demo-blog", None, &mut line),
            Outcome::Fetched { .. }
        )); // 지우고 새로 만들어 처음부터 받았다
        assert_eq!(std::fs::read_to_string(&far).unwrap(), text); // init이 링크 너머의 설정을 고쳐 쓰지 않았다
        assert!(
            std::fs::symlink_metadata(copy.join(".git/config"))
                .unwrap()
                .is_file()
        );
    }

    #[test]
    fn a_left_config_new_is_replaced_as_a_file_and_is_git_as_a_folder() {
        let r = rig();
        let (mut line, git) = (fresh("demo-blog"), r.copy("demo-blog").join(".git"));
        r.sync("demo-blog", None, &mut line);
        let (config, new) = (git.join("config"), git.join("config.new"));
        let want = copy_config(r.remote.to_str().unwrap());
        let planted = format!("{want}[user]\n\tname = demo\n");
        // 보통 파일인 config.new(설정을 쓰다가 끊긴 손질이 남긴 꼴): 지우고 새로 써서 얹고, 손질과 받아 오기를 잇는다
        std::fs::write(&config, &planted).unwrap();
        std::fs::write(&new, "left\n").unwrap();
        assert!(matches!(
            r.sync("demo-blog", None, &mut line),
            Outcome::Unchanged { .. }
        ));
        assert_eq!(std::fs::read_to_string(&config).unwrap(), want); // 설정은 5번의 줄 그대로다
        assert!(!new.exists()); // 그 이름에는 아무것도 남지 않았다(새로 쓴 것은 이름을 바꿔 config가 됐다)
        // 폴더인 config.new: 지워지지 않아 다시 여는 것이 떨어진다. git으로 끝나고 설정은 건드리지 않는다
        std::fs::write(&config, &planted).unwrap();
        std::fs::create_dir(&new).unwrap();
        assert_eq!(
            r.sync("demo-blog", None, &mut line),
            Outcome::Failed(Reason::Git)
        );
        assert_eq!(std::fs::read_to_string(&config).unwrap(), planted);
    }

    #[test]
    fn a_symlinked_copy_is_left_alone_as_odd_copy() {
        for whole in [false, true] {
            let r = rig();
            let (outside, copies) = (r.root.join("outside"), place::copies_dir(&r.data));
            std::fs::create_dir(&outside).unwrap();
            std::fs::write(outside.join("keep"), "x").unwrap();
            if whole {
                symlink(&outside, &copies).unwrap();
            } else {
                std::fs::create_dir(&copies).unwrap();
                symlink(&outside, r.copy("demo-blog")).unwrap();
            } // copies가 링크 / 폴더가 링크
            let (mut line, before) = (fresh("demo-blog"), (snapshot(&outside), snapshot(&r.data)));
            assert_eq!(
                r.sync("demo-blog", None, &mut line),
                Outcome::Failed(Reason::OddCopy),
                "{whole}"
            );
            assert_eq!((snapshot(&outside), snapshot(&r.data)), before, "{whole}"); // 링크 너머도 데이터 폴더도 그대로다
            assert!(r.seen.borrow().is_empty(), "{whole}"); // git을 띄우지 않았다
            assert_eq!(
                line,
                Line {
                    reason: Some(Reason::OddCopy),
                    ..fresh("demo-blog")
                }
            );
        }
    }
}
