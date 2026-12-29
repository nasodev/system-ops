// 에이전트 명령이 데이터 폴더에 남기는 기록입니다. 한 줄은 `<때> <글>`이고 파일은 600입니다.
// 점검의 경고, 설정의 안내, 긴 오류 글처럼 터미널과 에이전트에게 보내지 않는 글은 여기에만 남깁니다.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use chrono::{DateTime, SecondsFormat, Utc};

use crate::net::cache::write_private;

// agent wake의 기록 파일 이름입니다.
pub const WAKE_LOG: &str = "agent-wake.log";

// 기록 파일에 남기는 줄 수의 윗값입니다. agent wake와 check --unattended가 끝낼 때 자기 기록을 이만큼으로 줄입니다.
pub const MAX_LINES: usize = 500;

// 조회 봇의 실행 전 검사의 기록(agent-guard.log)에 남기는 줄 수의 윗값입니다. 도구를 부를 때마다 한 줄이 붙고,
// 봇이 밖으로 보낸 것을 볼 수 있는 유일한 곳이라 더 길게 남깁니다.
pub const GUARD_LINES: usize = 5_000;

// 한 줄에 남기는 글의 길이(글자 수)입니다.
const MAX_CHARS: usize = 2_000;

// 그 기록 파일에 한 줄을 덧붙입니다(없으면 600으로 만듭니다). 글의 제어 글자는 빈칸으로 바꾸고 2,000자에서 자릅니다.
// 쓰지 못하면 넘어갑니다.
pub fn append(data_dir: &Path, file: &str, now: DateTime<Utc>, text: &str) {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_CHARS)
        .collect();
    let line = format!(
        "{} {text}\n",
        now.to_rfc3339_opts(SecondsFormat::Secs, true)
    );
    let Ok(mut out) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(data_dir.join(file))
    else {
        return;
    };
    let _ = out.write_all(line.as_bytes());
}

// 그 기록 파일의 줄이 max를 넘으면 끝 max줄만 600으로 바꿔 넣습니다. 넘지 않으면 건드리지 않습니다.
// 통째로 읽어 바꿔 넣으므로 그 사이에 덧붙은 줄은 잃을 수 있습니다. 읽기와 쓰기의 실패는 넘어갑니다.
pub fn trim(data_dir: &Path, file: &str, max: usize) {
    let path = data_dir.join(file);
    // UTF-8이 아닌 바이트가 든 줄이 있어도 줄일 수 있도록 바이트로 읽어 풉니다.
    let Ok(bytes) = std::fs::read(&path) else {
        return;
    };
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max {
        return;
    }
    let mut kept = lines[lines.len() - max..].join("\n");
    kept.push('\n');
    let _ = write_private(&path, &kept, "기록 파일");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_writes_one_private_line() {
        let dir = tempfile::tempdir().unwrap();
        let now: DateTime<Utc> = "2026-12-21T07:00:00Z".parse().unwrap();
        append(dir.path(), "demo.log", now, "a\u{7}b\nc\r");
        append(dir.path(), "demo.log", now, &"x".repeat(3000));
        let text = std::fs::read_to_string(dir.path().join("demo.log")).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "2026-12-21T07:00:00Z a b c ");
        assert_eq!(
            lines[1],
            format!("2026-12-21T07:00:00Z {}", "x".repeat(2000))
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(dir.path().join("demo.log"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn trim_keeps_the_last_500_lines() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let lines = |n: usize| (0..n).map(|i| format!("line {i}\n")).collect::<String>();
        std::fs::write(dir.path().join("a.log"), lines(501)).unwrap();
        trim(dir.path(), "a.log", MAX_LINES);
        let text = std::fs::read_to_string(dir.path().join("a.log")).unwrap();
        assert_eq!(
            (text.lines().count(), text.lines().next()),
            (500, Some("line 1"))
        );
        std::fs::write(dir.path().join("b.log"), lines(500)).unwrap();
        let inode = std::fs::metadata(dir.path().join("b.log")).unwrap().ino();
        trim(dir.path(), "b.log", MAX_LINES);
        assert_eq!(
            std::fs::metadata(dir.path().join("b.log")).unwrap().ino(),
            inode
        );
    }

    #[test]
    fn trim_cuts_a_log_that_holds_bytes_that_are_not_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let mut bytes = Vec::new();
        for i in 0..501 {
            bytes.extend_from_slice(format!("line {i}").as_bytes());
            if i == 250 {
                bytes.push(0xff);
            }
            bytes.push(b'\n');
        }
        std::fs::write(dir.path().join("c.log"), &bytes).unwrap();
        trim(dir.path(), "c.log", MAX_LINES);
        let kept = std::fs::read(dir.path().join("c.log")).unwrap();
        let text = String::from_utf8_lossy(&kept);
        assert_eq!(
            (text.lines().count(), text.lines().next()),
            (500, Some("line 1"))
        );
    }
}
