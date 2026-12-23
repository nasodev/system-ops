// 복사본의 자리와 지우는 길입니다. 폴더를 지우는 코드는 이 파일에만 있고, 지우는 함수는 모두 데이터 폴더를 받아
// 그 아래의 `copies`, `copies-trash`, `copy-home` 밖은 만지지 않습니다. 부르는 쪽이 점검 잠금을 쥡니다.

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use sha2::{Digest, Sha256};

use crate::net::cache::create_private_dir;

// 데이터 폴더 아래의 복사본 폴더, 지울 것을 옮겨 두는 폴더, 임시 HOME을 두는 폴더의 이름입니다.
pub const COPIES: &str = "copies";
pub const TRASH: &str = "copies-trash";
pub const HOMES: &str = "copy-home";

// 프로젝트 이름의 SHA-256을 소문자 16진으로 적은 글의 앞 32자입니다(8.1).
pub fn folder_name(project: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(project.as_bytes());
    let full: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    full[..32].to_string()
}

// 꼭 32자이고 0-9a-f(소문자)뿐인 이름인가.
pub fn is_folder_name(name: &str) -> bool {
    name.len() == 32
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn copies_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(COPIES)
}

pub fn copy_dir(data_dir: &Path, folder: &str) -> PathBuf {
    copies_dir(data_dir).join(folder)
}

// 복사본의 자리가 어떤 꼴인가입니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Missing,
    Dir,
    Odd,
}

// 자리가 없으면 None, 심볼릭 링크가 아닌 진짜 폴더면 Some(true), 그 밖(링크, 파일, 읽지 못함)은 Some(false)입니다.
fn real_dir(path: &Path) -> Option<bool> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(false),
        Ok(meta) => Some(meta.file_type().is_dir()),
    }
}

// 손질 2번: copies와 copies/<폴더>가 심볼릭 링크가 아닌 진짜 폴더인가(symlink_metadata). 이름이 32자 16진이 아니면 Odd입니다.
pub fn look(data_dir: &Path, folder: &str) -> Place {
    if !is_folder_name(folder) {
        return Place::Odd;
    }
    for path in [copies_dir(data_dir), copy_dir(data_dir, folder)] {
        match real_dir(&path) {
            None => return Place::Missing,
            Some(false) => return Place::Odd,
            Some(true) => {}
        }
    }
    Place::Dir
}

// copies와 그 아래 폴더를 700으로 만듭니다. Odd면 만지지 않습니다.
pub fn make(data_dir: &Path, folder: &str) -> anyhow::Result<Place> {
    match look(data_dir, folder) {
        Place::Missing => {}
        other => return Ok(other),
    }
    let copies = copies_dir(data_dir);
    // 없는 데이터 폴더까지 700으로 만듭니다. copies가 이미 진짜 폴더면 그대로 둡니다.
    create_private_dir(&copies).with_context(|| copies.display().to_string())?;
    // 윗폴더는 만들지 않습니다(copies가 그 사이에 바뀌었으면 여기서 멈춥니다).
    let dir = copy_dir(data_dir, folder);
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            return Err(e).with_context(|| dir.display().to_string());
        }
        _ => {}
    }
    Ok(look(data_dir, folder))
}

// 읽는 쪽(점검): 그 프로젝트의 자리가 Dir이면 그 경로입니다.
pub fn readable(data_dir: &Path, project: &str) -> Option<PathBuf> {
    let folder = folder_name(project);
    (look(data_dir, &folder) == Place::Dir).then(|| copy_dir(data_dir, &folder))
}

// 지우기의 끝입니다. Gone은 지웠음, Missing은 없었음, Odd는 자리가 알 수 없는 꼴이라 만지지 않았음입니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removed {
    Gone,
    Missing,
    Odd,
}

// 16바이트를 받아 소문자 16진 32자로 적습니다(reach::script::new_nonce와 같은 셈).
fn random_name() -> anyhow::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("난수를 얻지 못했습니다: {e}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

// 지울 것을 옮겨 둘 자리가 진짜 폴더가 아닐 때의 오류입니다(결정 15).
fn odd_trash(trash: &Path) -> anyhow::Error {
    anyhow::anyhow!(
        "지울 것을 옮겨 둘 자리가 폴더가 아닙니다: {}",
        trash.display()
    )
}

// 지우는 길의 첫 걸음: 복사본 폴더를 copies-trash/<32자 16진>으로 옮기고 새 경로를 돌려줍니다.
// 자리가 Dir이 아니면 옮기지 않고 그 끝(Missing, Odd)을 돌려줍니다. copies-trash의 자리가 진짜 폴더가 아니면 오류입니다.
fn into_trash(data_dir: &Path, folder: &str) -> anyhow::Result<Result<PathBuf, Removed>> {
    match look(data_dir, folder) {
        Place::Missing => return Ok(Err(Removed::Missing)),
        Place::Odd => return Ok(Err(Removed::Odd)),
        Place::Dir => {}
    }
    let trash = data_dir.join(TRASH);
    match real_dir(&trash) {
        None => std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&trash)
            .with_context(|| trash.display().to_string())?,
        Some(false) => return Err(odd_trash(&trash)),
        Some(true) => {}
    }
    let moved = trash.join(random_name()?);
    let dir = copy_dir(data_dir, folder);
    std::fs::rename(&dir, &moved).with_context(|| dir.display().to_string())?;
    Ok(Ok(moved))
}

// 지우는 길의 둘째 걸음입니다. remove_dir_all은 심볼릭 링크는 따라가지 않고 링크 자체를 지웁니다.
fn wipe(path: &Path) -> std::io::Result<()> {
    std::fs::remove_dir_all(path)
}

// look이 Dir일 때만: copies-trash/<32자 16진>으로 이름을 바꾸고 그다음 지웁니다.
// copies-trash의 자리가 있는데 진짜 폴더가 아니면 만지지 않고 오류입니다(결정 15).
pub fn remove(data_dir: &Path, folder: &str) -> anyhow::Result<Removed> {
    match into_trash(data_dir, folder)? {
        Ok(path) => {
            wipe(&path).with_context(|| path.display().to_string())?;
            Ok(Removed::Gone)
        }
        Err(end) => Ok(end),
    }
}

// dir이 진짜 폴더일 때만, 그 바로 아래의 이름이 32자 16진인 진짜 폴더를 지웁니다. 그 밖의 항목은 남깁니다.
// 지우지 못한 항목은 넘어갑니다: 남은 것을 치우는 일은 되는 만큼만 하고, 다음 실행이 다시 해 봅니다(결정 33의 ⑪).
fn clear_hex_dirs(dir: &Path) -> anyhow::Result<()> {
    if real_dir(dir) != Some(true) {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir).with_context(|| dir.display().to_string())? {
        let entry = entry.with_context(|| dir.display().to_string())?;
        // DirEntry::file_type은 심볼릭 링크를 따라가지 않습니다.
        let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        let named = entry.file_name().to_str().is_some_and(is_folder_name);
        if is_dir && named {
            let _ = wipe(&entry.path());
        }
    }
    Ok(())
}

// copies-trash에 남은 것을 치웁니다(결정 15). 그 자리가 있는데 진짜 폴더가 아니면 만지지 않고 오류입니다.
pub fn empty_trash(data_dir: &Path) -> anyhow::Result<()> {
    let trash = data_dir.join(TRASH);
    if real_dir(&trash) == Some(false) {
        return Err(odd_trash(&trash));
    }
    clear_hex_dirs(&trash)
}

// dir이 …/copies/<32자 16진> 꼴이면 그 윗폴더(rooted를 거친 것)입니다. 읽는 git의 GIT_CEILING_DIRECTORIES입니다(결정 16).
pub fn ceiling_for(dir: &Path) -> Option<PathBuf> {
    let named = dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_folder_name);
    let parent = dir.parent()?;
    (named && parent.file_name() == Some(std::ffi::OsStr::new(COPIES))).then(|| rooted(parent))
}

// 상대 경로면 지금 폴더를 앞에 붙인 경로, 절대 경로면 글자 그대로입니다(결정 36). 지금 폴더를 읽지 못하면 받은 그대로입니다.
pub fn rooted(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    match std::env::current_dir() {
        Ok(here) => here.join(path),
        Err(_) => path.to_path_buf(),
    }
}

// 받아 오는 실행 한 번의 임시 HOME입니다: <데이터 폴더>/copy-home/<32자 16진>/(700). 결정 14.
pub struct TempHome {
    path: PathBuf,
}

impl TempHome {
    pub fn create(data_dir: &Path) -> anyhow::Result<TempHome> {
        let homes = data_dir.join(HOMES);
        match real_dir(&homes) {
            None => create_private_dir(&homes).with_context(|| homes.display().to_string())?,
            Some(false) => bail!("임시 HOME을 둘 자리가 폴더가 아닙니다: {}", homes.display()),
            Some(true) => {}
        }
        let path = homes.join(random_name()?);
        // 윗폴더는 만들지 않습니다.
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .with_context(|| path.display().to_string())?;
        Ok(TempHome { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        // 빈 폴더일 때만 지워집니다. git이나 ssh가 무엇을 남겼으면 사용자가 돌린 다음 `project sync`가 지웁니다.
        let _ = std::fs::remove_dir(&self.path);
    }
}

// copy-home에 남은 임시 HOME을 치웁니다(결정 14). 그 자리가 폴더가 아닌 때의 오류는 TempHome::create가 냅니다.
// 이름의 꼴이 맞는 폴더를 모두 지우므로 지금 도는 맞추기의 임시 HOME도 지워집니다. 그래서 TempHome::create 앞에 부릅니다.
pub fn clear_stale_homes(data_dir: &Path) -> anyhow::Result<()> {
    clear_hex_dirs(&data_dir.join(HOMES))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    const HEX: &str = "0123456789abcdef0123456789abcdef";
    // 임시 폴더(진짜 경로로 푼 것) 안의 데이터 폴더와, 그 옆의 바깥 폴더(파일 keep 하나)입니다.
    fn data() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        let (d, outside) = (root.join("data"), root.join("outside"));
        for dir in [&d, &outside] {
            std::fs::create_dir(dir).unwrap();
        }
        std::fs::write(outside.join("keep"), "x").unwrap();
        (t, d, outside)
    }
    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    }
    fn names(dir: &Path) -> Vec<String> {
        let mut all: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        all.sort();
        all
    }

    #[test]
    fn the_folder_is_the_first_32_hex_of_the_name_hash() {
        assert_eq!(folder_name("abc"), "ba7816bf8f01cfea414140de5dae2223"); // SHA-256("abc")의 앞 32자(FIPS 180의 본보기 값)
        for name in ["demo-blog", "데모 블로그", "demo blog 2", ""] {
            let mut hasher = Sha256::new();
            hasher.update(name.as_bytes());
            let full: String = hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            assert_eq!(folder_name(name), full[..32], "{name}");
            assert!(is_folder_name(&folder_name(name)), "{name}");
        }
        for bad in [
            &HEX[..31],
            "0123456789ABCDEF0123456789abcdef",
            "0123456789abcdef0123456789abcdeg",
            "0123456789abcdef0123456789abcdef0",
            "",
            "../0123456789abcdef0123456789abc",
        ] {
            assert!(!is_folder_name(bad), "{bad}");
        }
    }

    #[test]
    fn blog_and_upper_case_blog_get_different_folders() {
        assert_ne!(folder_name("Blog"), folder_name("blog")); // 둘 다 소문자 16진이라 대소문자를 가리지 않는 파일 시스템에서도 다른 폴더다
        let d = Path::new("/opt/demo-home/data");
        assert_eq!(
            (copies_dir(d), copy_dir(d, HEX)),
            (d.join("copies"), d.join("copies").join(HEX))
        );
        assert_eq!(
            (COPIES, TRASH, HOMES),
            ("copies", "copies-trash", "copy-home")
        );
    }

    #[test]
    fn a_symlinked_copies_or_folder_is_odd() {
        let (_t, d, outside) = data();
        let f = folder_name("demo-blog");
        let (copies, dir) = (copies_dir(&d), copy_dir(&d, &f));
        assert_eq!(
            (look(&d, &f), readable(&d, "demo-blog")),
            (Place::Missing, None)
        ); // copies가 없다
        symlink(&outside, &copies).unwrap(); // ① copies가 링크
        assert_eq!(
            (
                look(&d, &f),
                make(&d, &f).unwrap(),
                readable(&d, "demo-blog")
            ),
            (Place::Odd, Place::Odd, None)
        );
        std::fs::remove_file(&copies).unwrap();
        std::fs::create_dir(&copies).unwrap();
        assert_eq!(look(&d, &f), Place::Missing); // 폴더가 없다
        symlink(&outside, &dir).unwrap(); // ② 폴더가 링크
        assert_eq!(
            (
                look(&d, &f),
                make(&d, &f).unwrap(),
                readable(&d, "demo-blog")
            ),
            (Place::Odd, Place::Odd, None)
        );
        std::fs::remove_file(&dir).unwrap();
        std::fs::write(&dir, "x").unwrap(); // ③ 폴더 자리가 파일
        assert_eq!(
            (look(&d, &f), make(&d, &f).unwrap()),
            (Place::Odd, Place::Odd)
        );
        assert_eq!(
            (
                std::fs::read_to_string(&dir).unwrap().as_str(),
                names(&outside)
            ),
            ("x", vec!["keep".to_string()])
        ); // 만지지 않았다
        std::fs::remove_file(&dir).unwrap();
        assert_eq!(
            (look(&d, "not-hex"), make(&d, "../outside").unwrap()),
            (Place::Odd, Place::Odd)
        ); // 이름이 32자 16진이 아니다
        assert_eq!(
            (
                make(&d, &f).unwrap(),
                look(&d, &f),
                readable(&d, "demo-blog")
            ),
            (Place::Dir, Place::Dir, Some(dir))
        );
    }

    #[test]
    fn removing_renames_into_the_trash_first() {
        let (_t, d, _) = data();
        make(&d, HEX).unwrap();
        std::fs::write(copy_dir(&d, HEX).join("f"), "x").unwrap();
        let moved = into_trash(&d, HEX).unwrap().unwrap(); // 이름만 바뀐 채 끊긴 꼴
        let left = names(&d.join(TRASH));
        assert_eq!(
            (look(&d, HEX), left.len(), is_folder_name(&left[0])),
            (Place::Missing, 1, true),
            "{left:?}"
        );
        assert_eq!(moved, d.join(TRASH).join(&left[0]));
        assert_eq!(std::fs::read_to_string(moved.join("f")).unwrap(), "x");
        empty_trash(&d).unwrap();
        assert!(names(&d.join(TRASH)).is_empty());
        make(&d, HEX).unwrap();
        std::fs::write(copy_dir(&d, HEX).join("f"), "x").unwrap(); // 끊기지 않으면 한 번에 사라진다
        assert_eq!(
            (
                remove(&d, HEX).unwrap(),
                look(&d, HEX),
                names(&d.join(TRASH)).len()
            ),
            (Removed::Gone, Place::Missing, 0)
        );
        assert_eq!(remove(&d, HEX).unwrap(), Removed::Missing);
    }

    #[test]
    fn a_failed_wipe_leaves_the_copy_in_the_trash() {
        let (_t, d, _) = data();
        make(&d, HEX).unwrap();
        let stuck = copy_dir(&d, HEX).join("stuck"); // 읽지 못하게 한 폴더라 안의 파일을 지울 수 없다
        std::fs::create_dir(&stuck).unwrap();
        std::fs::write(stuck.join("f"), "x").unwrap();
        std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o000)).unwrap();
        let reachable = std::fs::read_dir(&stuck).is_ok(); // root는 권한과 상관없이 읽고 지웁니다
        let end = remove(&d, HEX);
        let trash = d.join(TRASH);
        let left = if trash.exists() {
            names(&trash)
        } else {
            Vec::new()
        };
        for dir in left
            .iter()
            .map(|name| trash.join(name).join("stuck"))
            .chain([stuck])
        {
            if dir.exists() {
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        } // 단언하기 전에 되돌린다(떨어져도 임시 폴더가 지워진다)
        assert_eq!(look(&d, HEX), Place::Missing); // 지우기 전에 이름부터 바꿨다: 지우다 멈춰도 복사본의 자리는 비었다
        if reachable {
            assert!(
                matches!(end, Ok(Removed::Gone)) && left.is_empty(),
                "{end:?} {left:?}"
            );
            return;
        }
        assert!(left.len() == 1 && is_folder_name(&left[0]), "{left:?}");
        let moved = trash.join(&left[0]);
        assert_eq!(std::fs::read_to_string(moved.join("stuck/f")).unwrap(), "x");
        let text = format!("{:#}", end.unwrap_err());
        assert!(
            text.starts_with(&format!("{}: ", moved.display())),
            "{text}"
        );
    }

    #[test]
    fn a_file_system_error_names_its_path() {
        let (_t, d, _) = data();
        let gone = d.join("gone"); // 데이터 폴더의 자리가 끊어진 링크면 그 아래는 없는 것으로 보이고 만들 수도 없다(root도 같다)
        symlink(d.join("nowhere"), &gone).unwrap();
        for (err, path) in [
            (make(&gone, HEX).err().unwrap(), copies_dir(&gone)),
            (TempHome::create(&gone).err().unwrap(), gone.join(HOMES)),
        ] {
            let text = format!("{err:#}");
            assert!(text.starts_with(&format!("{}: ", path.display())), "{text}");
        }
    }

    #[test]
    fn only_a_real_32_hex_folder_right_under_copies_is_removed() {
        let (_t, d, outside) = data();
        let copies = copies_dir(&d);
        std::fs::create_dir(&copies).unwrap();
        let (short, upper, file, link) = (
            &HEX[..31],
            HEX.to_uppercase(),
            folder_name("a-file"),
            folder_name("a-link"),
        );
        for name in [short, upper.as_str()] {
            std::fs::create_dir(copies.join(name)).unwrap();
        }
        std::fs::write(copies.join(&file), "x").unwrap();
        symlink(&outside, copies.join(&link)).unwrap();
        let before = names(&copies);
        for name in [
            short,
            upper.as_str(),
            "../outside",
            "..",
            "",
            file.as_str(),
            link.as_str(),
        ] {
            assert_eq!(remove(&d, name).unwrap(), Removed::Odd, "{name:?}");
        }
        assert_eq!(
            (names(&copies), names(&outside), d.join(TRASH).exists()),
            (before, vec!["keep".to_string()], false)
        );
    }

    #[test]
    fn removal_never_follows_a_symlink_inside_the_copy() {
        let (_t, d, outside) = data();
        make(&d, HEX).unwrap();
        let copy = copy_dir(&d, HEX);
        std::fs::create_dir_all(copy.join(".git/objects")).unwrap();
        symlink(&outside, copy.join(".git/objects/out")).unwrap();
        symlink(outside.join("keep"), copy.join("file-link")).unwrap();
        assert_eq!(
            (remove(&d, HEX).unwrap(), look(&d, HEX)),
            (Removed::Gone, Place::Missing)
        );
        assert_eq!(
            (
                std::fs::read_to_string(outside.join("keep"))
                    .unwrap()
                    .as_str(),
                names(&outside)
            ),
            ("x", vec!["keep".to_string()])
        );
    }

    #[test]
    fn the_trash_is_emptied_of_real_32_hex_folders_only() {
        let (_t, d, outside) = data();
        let trash = d.join(TRASH);
        let (file, link) = (folder_name("a-file"), folder_name("a-link"));
        std::fs::create_dir_all(trash.join(HEX).join("sub")).unwrap();
        std::fs::create_dir(trash.join("other")).unwrap();
        std::fs::write(trash.join(&file), "x").unwrap();
        symlink(&outside, trash.join(&link)).unwrap();
        empty_trash(&d).unwrap();
        let mut want = vec!["other".to_string(), file, link];
        want.sort();
        assert_eq!(
            (names(&trash), names(&outside)),
            (want, vec!["keep".to_string()])
        );
        std::fs::remove_dir_all(&trash).unwrap();
        empty_trash(&d).unwrap();
        assert!(!trash.exists());
    } // 없으면 만들지도 않는다

    #[test]
    fn a_symlinked_trash_is_not_touched() {
        let (_t, d, outside) = data();
        std::fs::create_dir(outside.join(HEX)).unwrap();
        make(&d, HEX).unwrap();
        symlink(&outside, d.join(TRASH)).unwrap();
        let text = format!(
            "지울 것을 옮겨 둘 자리가 폴더가 아닙니다: {}",
            d.join(TRASH).display()
        );
        assert_eq!(
            (remove(&d, HEX).unwrap_err().to_string(), look(&d, HEX)),
            (text.clone(), Place::Dir)
        ); // 옮겨 둘 자리가 폴더가 아니면 오류로 멈추고 복사본은 제자리에 남는다
        assert_eq!(empty_trash(&d).unwrap_err().to_string(), text);
        assert_eq!(names(&outside), [HEX, "keep"]); // 치우기도 같은 오류이고 링크 너머의 32자 16진 폴더도 그대로다
        std::fs::remove_file(d.join(TRASH)).unwrap();
        std::fs::write(d.join(TRASH), "x").unwrap(); // 파일일 때도
        assert_eq!(remove(&d, HEX).unwrap_err().to_string(), text);
        assert_eq!(empty_trash(&d).unwrap_err().to_string(), text);
        assert_eq!(
            (
                std::fs::read_to_string(d.join(TRASH)).unwrap().as_str(),
                look(&d, HEX)
            ),
            ("x", Place::Dir)
        );
    }

    #[test]
    fn the_ceiling_is_given_only_under_a_copies_folder() {
        let base = Path::new("/opt/demo-home/data");
        assert_eq!(
            ceiling_for(&base.join("copies").join(HEX)),
            Some(base.join("copies"))
        );
        for dir in [
            base.join("copies").join(&HEX[..31]),
            base.join("copies").join(HEX.to_uppercase()),
            base.join("copy").join(HEX),
            base.join(TRASH).join(HEX),
            base.join("copies").join(HEX).join("sub"),
            base.join("copies"),
            PathBuf::from("/"),
            PathBuf::from(HEX),
        ] {
            assert_eq!(ceiling_for(&dir), None, "{}", dir.display());
        }
        let here = std::env::current_dir().unwrap(); // 상대 경로의 데이터 폴더: 천장은 지금 폴더를 앞에 붙인 절대 경로다(git은 상대 경로의 천장을 듣지 않는다)
        assert_eq!(
            (
                ceiling_for(&Path::new("data/copies").join(HEX)),
                rooted(Path::new("data")),
                rooted(base)
            ),
            (
                Some(here.join("data/copies")),
                here.join("data"),
                base.to_path_buf()
            )
        );
    }

    #[test]
    fn the_temp_home_is_made_private_and_removed_when_empty() {
        let (_t, d, _) = data();
        let home = TempHome::create(&d).unwrap();
        let path = home.path().to_path_buf();
        assert_eq!(path.parent(), Some(d.join(HOMES).as_path()));
        assert!(
            is_folder_name(path.file_name().unwrap().to_str().unwrap()),
            "{}",
            path.display()
        );
        assert_eq!(
            (mode(&path), mode(&d.join(HOMES)), names(&path).len()),
            (0o700, 0o700, 0)
        );
        let other = TempHome::create(&d).unwrap();
        assert_ne!(other.path(), path.as_path()); // 부를 때마다 새 이름
        drop(home);
        assert!(!path.exists());
        drop(other);
        assert!(names(&d.join(HOMES)).is_empty());
    }

    #[test]
    fn a_left_temp_home_is_cleared_and_other_entries_are_left() {
        let (_t, d, outside) = data();
        let homes = d.join(HOMES);
        let home = TempHome::create(&d).unwrap();
        let path = home.path().to_path_buf();
        std::fs::create_dir(path.join(".ssh")).unwrap();
        std::fs::write(path.join(".ssh/known_hosts"), "x").unwrap();
        drop(home);
        assert!(path.exists()); // 비어 있지 않아 남았다
        let (file, link) = (folder_name("a-file"), folder_name("a-link"));
        std::fs::create_dir(homes.join("other")).unwrap();
        std::fs::write(homes.join(&file), "x").unwrap();
        symlink(&outside, homes.join(&link)).unwrap();
        clear_stale_homes(&d).unwrap();
        let mut want = vec!["other".to_string(), file, link];
        want.sort();
        assert_eq!(
            (names(&homes), names(&outside)),
            (want, vec!["keep".to_string()])
        );
        // 지우지 못하는 것은 넘어가고 나머지를 지운다(결정 33의 ⑪): 읽지 못하게 한 폴더 하나와 지울 수 있는 것 하나
        let (stuck, fine) = (
            homes.join(folder_name("stuck")),
            homes.join(folder_name("fine")),
        );
        for dir in [&stuck, &fine] {
            std::fs::create_dir(dir).unwrap();
            std::fs::write(dir.join("f"), "x").unwrap();
        }
        std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o000)).unwrap();
        let reachable = std::fs::read_dir(&stuck).is_ok(); // root는 권한과 상관없이 읽고 지웁니다
        let cleared = clear_stale_homes(&d);
        let left = (stuck.exists(), fine.exists());
        if left.0 {
            std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o700)).unwrap();
        } // 단언하기 전에 되돌린다(떨어져도 임시 폴더가 지워진다)
        assert!(
            cleared.is_ok() && left == (!reachable, false),
            "{cleared:?} {left:?}"
        ); // 오류로 멈추지 않았고, 지울 수 있는 것은 지웠다(root에서는 둘 다 지워진다)
        std::fs::remove_dir_all(&homes).unwrap();
        symlink(&outside, &homes).unwrap();
        std::fs::create_dir(outside.join(HEX)).unwrap(); // copy-home이 링크이면
        clear_stale_homes(&d).unwrap();
        assert_eq!(
            TempHome::create(&d).err().unwrap().to_string(),
            format!("임시 HOME을 둘 자리가 폴더가 아닙니다: {}", homes.display())
        );
        assert_eq!(names(&outside), [HEX, "keep"]);
    } // 링크 너머를 지우지도, 그 안에 만들지도 않는다

    #[test]
    fn folders_are_made_700() {
        let (_t, d, _) = data();
        let d = d.join("deep/data"); // 데이터 폴더도 아직 없다
        assert_eq!(make(&d, HEX).unwrap(), Place::Dir);
        for dir in [d.clone(), copies_dir(&d), copy_dir(&d, HEX)] {
            assert_eq!(mode(&dir), 0o700, "{}", dir.display());
        }
        into_trash(&d, HEX).unwrap().unwrap();
        assert_eq!(mode(&d.join(TRASH)), 0o700);
    }
}
