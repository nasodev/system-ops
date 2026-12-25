// 설정 폴더의 github-token을 읽기만 합니다. 만들거나 고치거나 지우지 않고 권한도 고치지 않습니다.
// 토큰의 값을 찍거나 오류에 담지 않습니다.
// 경로는 부르는 쪽이 줍니다. 여기서는 설정 폴더가 어디인지 스스로 알아내지 않습니다.

use std::fmt;
use std::fs::{File, Metadata};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "github-token";

// 파일에서 읽는 것의 끝과 토큰 글의 끝입니다.
const MAX_BYTES: u64 = 4096;
const MAX_CHARS: usize = 1024;

// 읽은 토큰입니다. 찍으면 ***만 나옵니다.
pub struct Token(String);

impl Token {
    // 머리 값을 지을 때만 부릅니다. 시험 밖에서 부르는 곳은 `src/net/http.rs` 하나입니다.
    pub(super) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

// 다른 모듈의 시험도 부릅니다. 꼴을 보지 않고 받은 글을 그대로 담습니다.
#[cfg(test)]
pub(crate) fn demo_token(text: &str) -> Token {
    Token(text.to_string())
}

// 토큰 파일이 있는데 쓰지 않는 까닭입니다. 값을 담지 않습니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unusable {
    Link,
    NotAFile,
    WideMode,
    TooLarge,
    OddText,
    Unreadable,
}

impl Unusable {
    pub fn failure(self) -> String {
        let why = match self {
            Unusable::Link => "링크임",
            Unusable::NotAFile => "보통 파일이 아님",
            Unusable::WideMode => "권한이 넓음",
            Unusable::TooLarge => "너무 큼",
            Unusable::OddText => "꼴이 다름",
            Unusable::Unreadable => "읽지 못함",
        };
        format!("토큰 파일을 쓰지 않음 ({why})")
    }
}

// 토큰 파일을 읽은 답입니다.
pub enum TokenFile {
    // 파일이 없습니다. 토큰을 두지 않은 설치입니다.
    Absent,
    Unusable(Unusable),
    Ready(Token),
}

// 링크 → 보통 파일 → 권한 → 크기 → 읽기 → 꼴의 차례로 보고, 처음 걸린 것이 까닭입니다.
// "없음"은 파일을 보는 일이 NotFound로 끝난 때뿐입니다.
pub fn read(path: &Path) -> TokenFile {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return TokenFile::Absent,
        Err(_) => return TokenFile::Unusable(Unusable::Unreadable),
    };
    if meta.is_symlink() {
        return TokenFile::Unusable(Unusable::Link);
    }
    // 여기서 걸리면 파일을 열지 않습니다.
    if let Some(why) = refused(&meta) {
        return TokenFile::Unusable(why);
    }
    match open_checked(path) {
        Ok(token) => TokenFile::Ready(token),
        Err(why) => TokenFile::Unusable(why),
    }
}

// 토큰 파일은 설정 파일 옆에 있습니다.
pub fn beside(config_file: &Path) -> PathBuf {
    config_file.with_file_name(FILE_NAME)
}

// 앞뒤의 ASCII 공백을 뗀 글이 머리 값으로 안전할 때만 토큰을 짓습니다.
// 빈칸을 뺀 보이는 ASCII만 받으므로 두 줄과 UTF-8이 아닌 글도 여기서 걸립니다.
fn token_of(bytes: &[u8]) -> Result<Token, Unusable> {
    let body = bytes.trim_ascii();
    if body.is_empty() || body.len() > MAX_CHARS || !body.iter().all(u8::is_ascii_graphic) {
        return Err(Unusable::OddText);
    }
    let text = body.iter().copied().map(char::from).collect();
    Ok(Token(text))
}

// 끝을 넘는지 알 수 있게 한 바이트를 더 읽고 거기서 멈춥니다.
fn read_capped(source: impl Read) -> Result<Token, Unusable> {
    let mut bytes = Vec::new();
    source
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Unusable::Unreadable)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Unusable::TooLarge);
    }
    token_of(&bytes)
}

// 메타데이터만 보고 거절하는 까닭입니다. 차례는 보통 파일인지, 권한, 크기입니다.
fn refused(meta: &Metadata) -> Option<Unusable> {
    if !meta.is_file() {
        Some(Unusable::NotAFile)
    } else if meta.permissions().mode() & 0o077 != 0 {
        Some(Unusable::WideMode)
    } else if meta.len() > MAX_BYTES {
        Some(Unusable::TooLarge)
    } else {
        None
    }
}

// 본 뒤에 파일이 바뀌었을 수 있으므로 연 파일의 메타데이터로 한 번 더 봅니다.
fn open_checked(path: &Path) -> Result<Token, Unusable> {
    let file = File::open(path).map_err(|_| Unusable::Unreadable)?;
    let meta = file.metadata().map_err(|_| Unusable::Unreadable)?;
    match refused(&meta) {
        Some(why) => Err(why),
        None => read_capped(file),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_token_never_prints_its_text() {
        let token = demo_token("demo-token-1");
        assert_eq!(token.expose(), "demo-token-1");
        assert_eq!(format!("{token} {token:?} {token:#?}"), "*** *** ***");
        assert_eq!(format!("{:?}", Some(&token)), "Some(***)");
    }

    #[test]
    fn each_reason_has_its_fixed_text() {
        // 글 전체를 견주므로 경로나 파일의 내용이 끼어들 자리가 없습니다.
        let texts = [
            (Unusable::Link, "토큰 파일을 쓰지 않음 (링크임)"),
            (
                Unusable::NotAFile,
                "토큰 파일을 쓰지 않음 (보통 파일이 아님)",
            ),
            (Unusable::WideMode, "토큰 파일을 쓰지 않음 (권한이 넓음)"),
            (Unusable::TooLarge, "토큰 파일을 쓰지 않음 (너무 큼)"),
            (Unusable::OddText, "토큰 파일을 쓰지 않음 (꼴이 다름)"),
            (Unusable::Unreadable, "토큰 파일을 쓰지 않음 (읽지 못함)"),
        ];
        for (why, text) in texts {
            assert_eq!(why.failure(), text);
        }
    }

    #[test]
    fn the_token_file_sits_beside_the_config_file() {
        assert_eq!(
            beside(Path::new("/opt/demo-home/.config/system-ops/config.toml")),
            Path::new("/opt/demo-home/.config/system-ops/github-token")
        );
    }

    fn text(got: Result<Token, Unusable>) -> Result<String, Unusable> {
        got.map(|token| token.expose().to_string())
    }

    // 읽으면 늘 오류를 내는 것입니다.
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::PermissionDenied.into())
        }
    }

    // 임시 폴더에 github-token을 두고 (폴더, 파일의 경로)를 줍니다. 폴더의 값을 쥐고 있는 동안만 파일이 있습니다.
    fn place(bytes: &[u8], mode: u32) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, bytes).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        (dir, path)
    }

    #[test]
    fn the_opened_file_is_checked_again() {
        let (_kept, good) = place(b"demo-token-1\n", 0o600);
        assert_eq!(text(open_checked(&good)), Ok("demo-token-1".to_string()));
        // 연 파일이 보통 파일이 아님
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(text(open_checked(folder.path())), Err(Unusable::NotAFile));
        // 연 파일의 권한이 넓음. 본 뒤에 넓은 파일을 가리키는 링크로 바뀐 때도 같습니다.
        let (dir, wide) = place(b"demo-token-1\n", 0o644);
        assert_eq!(text(open_checked(&wide)), Err(Unusable::WideMode));
        let link = dir.path().join("demo-link");
        symlink(&wide, &link).unwrap();
        assert_eq!(text(open_checked(&link)), Err(Unusable::WideMode));
        // 연 파일이 너무 큼
        let (_kept, big) = place(&[b'a'; 4_097], 0o600);
        assert_eq!(text(open_checked(&big)), Err(Unusable::TooLarge));
        // 본 뒤에 사라진 파일은 없음이 아니라 읽지 못함입니다.
        let gone = folder.path().join(FILE_NAME);
        assert_eq!(text(open_checked(&gone)), Err(Unusable::Unreadable));
    }

    // 없음은 None, 쓸 수 없음은 Some(Err(까닭)), 쓸 수 있음은 Some(Ok(글))입니다.
    fn seen(path: &Path) -> Option<Result<String, Unusable>> {
        match read(path) {
            TokenFile::Absent => None,
            TokenFile::Unusable(why) => Some(Err(why)),
            TokenFile::Ready(token) => Some(Ok(token.expose().to_string())),
        }
    }

    #[test]
    fn only_a_missing_file_is_absent() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(seen(&dir.path().join(FILE_NAME)), None);
        assert_eq!(seen(&dir.path().join("demo-gone").join(FILE_NAME)), None);
        // 윗자리가 폴더가 아니라 파일이면 NotFound가 아닌 오류입니다.
        let (_kept, file) = place(b"demo-token-1\n", 0o600);
        assert_eq!(seen(&file.join(FILE_NAME)), Some(Err(Unusable::Unreadable)));
    }

    #[test]
    fn a_link_is_refused_but_a_linked_folder_is_not() {
        let (dir, good) = place(b"demo-token-1\n", 0o600);
        let (link, broken) = (dir.path().join("demo-link"), dir.path().join("demo-broken"));
        symlink(good, &link).unwrap();
        symlink(dir.path().join("demo-gone"), &broken).unwrap();
        assert_eq!(seen(&link), Some(Err(Unusable::Link)));
        assert_eq!(seen(&broken), Some(Err(Unusable::Link)));
        // 링크인지는 파일만 봅니다. 설정 폴더가 링크여도 그 안의 보통 파일은 씁니다.
        let outer = tempfile::tempdir().unwrap();
        let folder = outer.path().join("demo-config");
        symlink(dir.path(), &folder).unwrap();
        assert_eq!(
            seen(&folder.join(FILE_NAME)),
            Some(Ok("demo-token-1".to_string()))
        );
    }

    #[test]
    fn the_mode_must_be_closed_to_others_and_is_never_changed() {
        for mode in [0o600, 0o400, 0o700] {
            let (_kept, path) = place(b"demo-token-1\n", mode);
            assert_eq!(
                seen(&path),
                Some(Ok("demo-token-1".to_string())),
                "{mode:o}"
            );
        }
        for mode in [0o644, 0o640, 0o604, 0o610, 0o601] {
            let (_kept, path) = place(b"demo-token-1\n", mode);
            assert_eq!(seen(&path), Some(Err(Unusable::WideMode)), "{mode:o}");
            let after = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(after, mode, "{mode:o}");
            assert_eq!(std::fs::read(&path).unwrap(), b"demo-token-1\n");
        }
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_unreadable() {
        let (_kept, path) = place(b"demo-token-1\n", 0o000);
        // root는 권한과 상관없이 읽으므로 이 시험이 볼 것이 없습니다.
        if std::fs::read(&path).is_ok() {
            return;
        }
        assert_eq!(seen(&path), Some(Err(Unusable::Unreadable)));
    }

    #[test]
    fn the_size_limit_is_4096_bytes() {
        let padded = |len: usize| {
            let mut bytes = b"demo-token-1".to_vec();
            bytes.resize(len, b' ');
            bytes
        };
        let cases = [
            (padded(4_096), Ok("demo-token-1".to_string())),
            (padded(4_097), Err(Unusable::TooLarge)),
            // 크기로는 거절하지 않고 꼴에서 걸립니다.
            (vec![b'a'; 4_096], Err(Unusable::OddText)),
        ];
        for (at, (bytes, want)) in cases.into_iter().enumerate() {
            let (_kept, path) = place(&bytes, 0o600);
            assert_eq!(seen(&path), Some(want), "{at}");
        }
    }

    #[test]
    fn the_first_reason_wins() {
        let big = [b' '; 4_097];
        let (dir, wide) = place(&big, 0o644);
        let link = dir.path().join("demo-link");
        symlink(&wide, &link).unwrap();
        assert_eq!(seen(&link), Some(Err(Unusable::Link)));

        let folder = dir.path().join("demo-folder");
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(seen(&folder), Some(Err(Unusable::NotAFile)));

        assert_eq!(seen(&wide), Some(Err(Unusable::WideMode)));

        let (_kept, closed) = place(&big, 0o000);
        assert_eq!(seen(&closed), Some(Err(Unusable::TooLarge)));

        let (_kept, empty) = place(b"\n", 0o600);
        assert_eq!(seen(&empty), Some(Err(Unusable::OddText)));
    }

    #[test]
    fn at_most_4097_bytes_are_read() {
        let long = vec![b'a'; 10_000];
        let mut rest: &[u8] = &long;
        assert_eq!(text(read_capped(&mut rest)), Err(Unusable::TooLarge));
        assert_eq!(rest.len(), 10_000 - 4_097);
        assert_eq!(text(read_capped(Broken)), Err(Unusable::Unreadable));
    }

    #[test]
    fn the_text_is_trimmed_and_taken_as_is() {
        let long = vec![b'a'; 1024];
        let long_crlf = [long.as_slice(), b"\r\n"].concat();
        let long_text = "a".repeat(1024);
        let cases: [(&[u8], &str); 9] = [
            (b"demo-token-1", "demo-token-1"),
            (b"demo-token-1\n", "demo-token-1"),
            (b"demo-token-1\r\n", "demo-token-1"),
            (b" \t\r\n demo-token-1 \n\n", "demo-token-1"),
            (b"x", "x"),
            (b"demo+token/1=", "demo+token/1="),
            (b"!demo~", "!demo~"),
            (&long, &long_text),
            (&long_crlf, &long_text),
        ];
        for (at, (input, want)) in cases.into_iter().enumerate() {
            assert_eq!(text(token_of(input)), Ok(want.to_string()), "{at}");
        }
    }

    #[test]
    fn any_other_text_is_odd() {
        let long = vec![b'a'; 1025];
        let cases: [&[u8]; 14] = [
            b"",
            b" \t\r\n ",
            b"demo-token-1\ndemo-token-2",
            b"demo-token-1\r\ndemo-token-2\r\n",
            b"demo token",
            b"demo\ttoken",
            b"demo\x00token",
            b"demo\x1btoken",
            b"demo\x7ftoken",
            "demo-토큰".as_bytes(),
            "demo-token-1\u{a0}".as_bytes(),
            "\u{feff}demo-token-1".as_bytes(),
            b"demo-\xff-token",
            &long,
        ];
        for (at, input) in cases.into_iter().enumerate() {
            assert_eq!(text(token_of(input)), Err(Unusable::OddText), "{at}");
        }
    }
}
