// 설정·데이터 폴더 위치와 `~` 풀기를 담당합니다.
// 폴더는 환경변수 SYSTEM_OPS_CONFIG_DIR, SYSTEM_OPS_DATA_DIR로 바꿀 수 있습니다.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

// 맨 앞의 `~` 또는 `~/`만 주어진 홈 폴더로 바꿉니다.
pub fn expand_tilde_with(raw: &str, home: &Path) -> PathBuf {
    if raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(raw)
    }
}

// 홈 폴더 아래의 절대 경로를 `~/…` 모양으로 줄입니다. 그 밖의 값은 그대로 돌려줍니다.
// 설정 파일에 사용자 홈 경로가 그대로 남지 않게 하려는 것입니다.
pub fn collapse_home_with(raw: &str, home: &Path) -> String {
    // strip_prefix: 경로가 home으로 시작하면 나머지 부분을 Ok로 돌려줍니다(폴더 단위로 비교).
    let Ok(rest) = Path::new(raw).strip_prefix(home) else {
        return raw.to_string();
    };
    match rest.to_str() {
        Some("") => "~".to_string(),
        Some(rest) => format!("~/{rest}"),
        None => raw.to_string(),
    }
}

// `/`, `~`, `~/`로 시작하는 경로인지 봅니다.
// 그 밖의 값은 실행한 폴더에 따라 가리키는 곳이 바뀌는 상대 경로입니다.
pub fn is_absolute_or_home(raw: &str) -> bool {
    raw.starts_with('/') || raw == "~" || raw.starts_with("~/")
}

// 상대 경로를 cwd 기준의 절대 경로 문자열로 만듭니다. 심볼릭 링크는 풀지 않습니다.
// components()로 나눴다가 collect()로 다시 모으면 `./`와 겹친 `/`가 빠집니다(`.`은 cwd 자체가 됩니다).
pub fn absolute_from(cwd: &Path, rel: &str) -> String {
    let joined: PathBuf = cwd.join(rel).components().collect();
    // to_string_lossy: UTF-8이 아닌 글자는 �로 바뀝니다. 그런 폴더는 없으므로 이어지는 폴더 확인에서 걸러집니다.
    joined.to_string_lossy().into_owned()
}

// 경로를 글자만으로 다듬습니다. `.`을 빼고, `..`은 바로 앞 조각과 함께 지우고, 겹친 `/`와 끝의 `/`를 뗍니다.
// 파일 시스템은 보지 않습니다. 링크를 풀지 않으므로 링크를 지나는 경로는 적힌 그대로 남습니다. 뿌리 위의 `..`은 버립니다.
pub fn clean_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

// 적힌 폴더가 가리키는 절대 경로입니다. `~`와 `~/…`는 home 아래, 상대 경로는 cwd 아래로 풀고 clean_path로 다듬습니다.
// 파일 시스템은 보지 않습니다. (`~//a`도 home 아래의 a입니다)
pub fn folder_path(raw: &str, home: &Path, cwd: &Path) -> PathBuf {
    let joined = if raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest.trim_start_matches('/'))
    } else {
        // join은 절대 경로를 받으면 그 경로가 됩니다.
        cwd.join(raw)
    };
    clean_path(&joined)
}

// 설정에 적어 둔 폴더(프로젝트와 도구의 path)를 점검이 열 때 쓰는 경로입니다.
// 절대 경로나 `~`로 시작하는 값은 등록이 폴더를 견줄 때(FolderKey::stored)처럼 folder_path로 읽습니다.
// (`~//a`는 home 아래의 a이고, `.`과 `..`은 글자로 접고, 링크는 풀지 않습니다)
// 그 밖의 값(상대 경로)은 적힌 그대로입니다. 설정 검사가 거절하는 값이라 다듬지 않습니다.
pub fn stored_folder_path(raw: &str, home: &Path) -> PathBuf {
    if is_absolute_or_home(raw) {
        folder_path(raw, home, home)
    } else {
        PathBuf::from(raw)
    }
}

// 같은 폴더인지 견줄 때 쓰는 꼴입니다. 다듬은 경로(clean_path)와, 그 폴더가 있으면 링크를 푼 실제 경로를 들고 있습니다.
#[derive(Debug, Clone)]
pub struct FolderKey {
    clean: PathBuf,
    real: Option<PathBuf>,
}

impl FolderKey {
    // 절대 경로를 받습니다. 상대 경로는 실행한 폴더에 따라 달라지므로 실제 경로를 찾지 않습니다.
    pub fn new(path: &Path) -> FolderKey {
        let clean = clean_path(path);
        let real = if clean.is_absolute() {
            std::fs::canonicalize(&clean).ok()
        } else {
            None
        };
        FolderKey { clean, real }
    }

    // 설정에 적힌 폴더(`~/…`나 절대 경로)의 꼴입니다. 상대 경로로 적힌 것은 어느 폴더와도 견주지 않으므로 None입니다.
    pub fn stored(raw: &str, home: &Path) -> Option<FolderKey> {
        let raw = raw.trim();
        is_absolute_or_home(raw).then(|| FolderKey::new(&folder_path(raw, home, home)))
    }

    // 같은 폴더인지입니다. 둘 다 있는 폴더면 실제 경로로, 아니면 다듬은 경로로 견줍니다.
    pub fn same(&self, other: &FolderKey) -> bool {
        match (&self.real, &other.real) {
            (Some(a), Some(b)) => a == b,
            _ => self.clean == other.clean,
        }
    }
}

// 경로를 이루는 글자인지 봅니다. 경로 경계를 가릴 때 씁니다.
fn is_path_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '/' | '_' | '-' | '.' | '~')
}

// 글 안에서 경로 `path`를 `replacement`로 바꿉니다. 경로 경계에 맞을 때만 바꿉니다.
// - 앞: 글의 처음이거나 경로 글자가 아니어야 합니다. (`/data/h/demo`는 `/h/demo`로 보지 않습니다)
// - 뒤: 글의 끝이거나 `/`이거나 경로 글자가 아니어야 합니다. (`/h/demo2`는 바꾸지 않고, `/h/demo:`는 바꿉니다)
//   문장 끝의 마침표(`/h/demo.`)는 경로의 일부로 보지 않습니다.
pub fn replace_path(text: &str, path: &str, replacement: &str) -> String {
    // 끝의 `/`는 떼어 냅니다. 비었거나 `/`뿐이면 모든 경로가 바뀌어 버리므로 그대로 둡니다.
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        return text.to_string();
    }
    let mut out = String::new();
    let mut last = 0;
    // match_indices: 찾는 글이 나오는 모든 위치를 앞에서부터 줍니다.
    for (pos, _) in text.match_indices(path) {
        if pos < last {
            continue;
        }
        let before_ok = text[..pos]
            .chars()
            .next_back()
            .is_none_or(|c| !is_path_char(c));
        let mut after = text[pos + path.len()..].chars();
        let after_ok = match after.next() {
            None | Some('/') => true,
            Some('.') => after.next().is_none_or(|c| !is_path_char(c)),
            Some(c) => !is_path_char(c),
        };
        if before_ok && after_ok {
            out.push_str(&text[last..pos]);
            out.push_str(replacement);
            last = pos + path.len();
        }
    }
    out.push_str(&text[last..]);
    out
}

// 글 안에 있는 홈 폴더 경로를 `~`로 바꿉니다. 화면에 보이는 글에 사용자 홈 경로가 남지 않게 하려는 것입니다.
pub fn hide_home(text: &str, home: &Path) -> String {
    replace_path(text, &home.to_string_lossy(), "~")
}

// HOME 값을 검사합니다. 없거나 비어 있으면 None입니다.
fn home_from(env: Option<OsString>) -> Option<PathBuf> {
    env.filter(|value| !value.is_empty()).map(PathBuf::from)
}

// HOME이 없으면 현재 폴더에 설정을 쓰는 사고가 나므로, 계속하지 않고 멈춥니다.
// expect: 값이 None이면 주어진 메시지와 함께 프로그램을 멈춥니다(panic).
pub fn home_dir() -> PathBuf {
    home_from(std::env::var_os("HOME")).expect("HOME 환경변수가 없어 설정 위치를 정할 수 없습니다")
}

// Option<OsString>: 환경변수 값이 있으면 Some, 없으면 None입니다.
// 값이 비어 있으면 없는 것으로 봅니다.
fn dir_from(env: Option<OsString>, default: PathBuf) -> PathBuf {
    match env {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => default,
    }
}

pub fn config_dir_from(env: Option<OsString>, home: &Path) -> PathBuf {
    dir_from(env, home.join(".config/system-ops"))
}

pub fn data_dir_from(env: Option<OsString>, home: &Path) -> PathBuf {
    dir_from(env, home.join(".local/share/system-ops"))
}

pub fn config_dir() -> PathBuf {
    config_dir_from(std::env::var_os("SYSTEM_OPS_CONFIG_DIR"), &home_dir())
}

pub fn data_dir() -> PathBuf {
    data_dir_from(std::env::var_os("SYSTEM_OPS_DATA_DIR"), &home_dir())
}

pub fn config_file() -> PathBuf {
    config_dir().join("config.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_tilde_uses_given_home() {
        let home = Path::new("/h");
        assert_eq!(expand_tilde_with("~/a/b", home), PathBuf::from("/h/a/b"));
        assert_eq!(expand_tilde_with("~", home), PathBuf::from("/h"));
        assert_eq!(expand_tilde_with("/abs/x", home), PathBuf::from("/abs/x"));
    }

    #[test]
    fn collapse_home_only_touches_paths_under_home() {
        let home = Path::new("/h");
        assert_eq!(collapse_home_with("/h/code/demo", home), "~/code/demo");
        assert_eq!(collapse_home_with("/h", home), "~");
        // 이름만 비슷한 폴더, 홈 밖의 경로, 이미 `~`인 값은 그대로입니다.
        assert_eq!(collapse_home_with("/hx/code", home), "/hx/code");
        assert_eq!(collapse_home_with("/other/x", home), "/other/x");
        assert_eq!(collapse_home_with("~/code", home), "~/code");
        assert_eq!(collapse_home_with("rel/x", home), "rel/x");
    }

    #[test]
    fn hide_home_respects_boundaries() {
        let home = Path::new("/h/demo");
        assert_eq!(
            hide_home("경고: /h/demo/code/x: 오류", home),
            "경고: ~/code/x: 오류"
        );
        assert_eq!(hide_home("/h/demo 와 /h/demo/a", home), "~ 와 ~/a");
        assert_eq!(
            hide_home("읽기 실패 /h/demo: 권한", home),
            "읽기 실패 ~: 권한"
        );
        assert_eq!(hide_home("(/h/demo)", home), "(~)");
        assert_eq!(hide_home("끝 /h/demo", home), "끝 ~");
        assert_eq!(hide_home("끝 /h/demo.", home), "끝 ~.");
        // 이름만 비슷한 경로, 홈 밖의 경로, 다른 경로 안에 들어 있는 같은 글은 그대로입니다.
        assert_eq!(
            hide_home("/h/demo2/x /other/x", home),
            "/h/demo2/x /other/x"
        );
        assert_eq!(hide_home("/h/demo.bak/x", home), "/h/demo.bak/x");
        assert_eq!(hide_home("/data/h/demo/x", home), "/data/h/demo/x");
        assert_eq!(hide_home("그냥 글", home), "그냥 글");
        // 홈이 `/`이거나 비면 아무것도 바꾸지 않습니다. 끝의 `/`는 무시합니다.
        assert_eq!(hide_home("/a/b", Path::new("/")), "/a/b");
        assert_eq!(hide_home("/a/b", Path::new("")), "/a/b");
        assert_eq!(hide_home("/h/demo/x", Path::new("/h/demo/")), "~/x");
    }

    #[test]
    fn relative_path_is_joined_to_cwd() {
        let cwd = Path::new("/w/demo");
        assert_eq!(absolute_from(cwd, "."), "/w/demo");
        assert_eq!(absolute_from(cwd, "projects"), "/w/demo/projects");
        assert_eq!(absolute_from(cwd, "./a//b/"), "/w/demo/a/b");
        for raw in ["/abs/x", "~", "~/code"] {
            assert!(is_absolute_or_home(raw), "{raw}");
        }
        // `~x`는 `~` 풀기 대상이 아니므로 상대 경로입니다.
        for raw in [".", "projects", "./a", "~x", ""] {
            assert!(!is_absolute_or_home(raw), "{raw}");
        }
    }

    #[test]
    fn folders_are_cleaned_by_their_text_only() {
        let (home, cwd) = (Path::new("/h"), Path::new("/w/code"));
        let path = |raw: &str| folder_path(raw, home, cwd);
        assert_eq!(
            path("../tools/demo-kit"),
            PathBuf::from("/w/tools/demo-kit")
        );
        assert_eq!(
            path("~/tools//demo-kit/"),
            PathBuf::from("/h/tools/demo-kit")
        );
        assert_eq!(
            path("~/tools/./x/../demo-kit"),
            PathBuf::from("/h/tools/demo-kit")
        );
        assert_eq!(path("~//tools"), PathBuf::from("/h/tools"));
        assert_eq!(path("~"), PathBuf::from("/h"));
        assert_eq!(path("/a/b/../../.."), PathBuf::from("/"));
        assert_eq!(path("."), PathBuf::from("/w/code"));
        // `~x`는 `~` 풀기 대상이 아니므로 상대 경로입니다.
        assert_eq!(path("~x"), PathBuf::from("/w/code/~x"));
    }

    // 적어 둔 폴더를 여는 경로는 절대 경로나 `~`로 시작할 때 folder_path와 글자까지 같고, 그 밖의 값은 적힌 그대로입니다.
    #[test]
    fn a_stored_folder_is_opened_as_folder_path_reads_it() {
        let home = Path::new("/h");
        let opened = |raw: &str| stored_folder_path(raw, home).into_os_string();
        for (raw, want) in [
            ("~//tools/x", "/h/tools/x"),
            ("~/tools/a/../x", "/h/tools/x"),
            ("/abs//y/", "/abs/y"),
            ("~", "/h"),
        ] {
            assert_eq!(opened(raw), want, "{raw}");
            assert_eq!(
                opened(raw),
                folder_path(raw, home, home).into_os_string(),
                "{raw}"
            );
        }
        for raw in ["tools/x", "./a//b/..", "~x", ""] {
            assert_eq!(opened(raw), raw, "{raw:?}");
        }
    }

    #[test]
    fn folder_keys_compare_real_folders_by_their_real_path() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path();
        std::fs::create_dir_all(home.join("tools/demo-kit")).unwrap();
        std::os::unix::fs::symlink(home.join("tools"), home.join("tools-link")).unwrap();
        let key = |raw: &str| FolderKey::stored(raw, home).unwrap();
        let kit = key("~/tools/demo-kit");
        assert!(kit.same(&key("~/tools-link/demo-kit")));
        assert!(kit.same(&key("~/tools/nope/../demo-kit/")));
        assert!(kit.same(&key(home.join("tools/demo-kit").to_str().unwrap())));
        assert!(!kit.same(&key("~/tools")));
        // 없는 폴더는 다듬은 경로로 견줍니다.
        assert!(key("~/gone//x").same(&key("~/gone/./x/")));
        assert!(!key("~/gone/x").same(&key("~/tools-link/x")));
        // 상대 경로로 적힌 것은 견주지 않습니다.
        assert!(FolderKey::stored("tools/demo-kit", home).is_none());
    }

    #[test]
    fn missing_or_empty_home_is_rejected() {
        assert_eq!(home_from(None), None);
        assert_eq!(home_from(Some("".into())), None);
        assert_eq!(home_from(Some("/h".into())), Some(PathBuf::from("/h")));
    }

    #[test]
    fn env_override_wins_over_defaults() {
        let home = Path::new("/h");
        assert_eq!(
            config_dir_from(None, home),
            PathBuf::from("/h/.config/system-ops")
        );
        assert_eq!(
            data_dir_from(None, home),
            PathBuf::from("/h/.local/share/system-ops")
        );
        assert_eq!(
            config_dir_from(Some("/c".into()), home),
            PathBuf::from("/c")
        );
        assert_eq!(data_dir_from(Some("/d".into()), home), PathBuf::from("/d"));
    }
}
