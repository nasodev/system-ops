// 이 기계의 고유 값과, "이 장비" 표시를 이 기계에 묶는 값입니다. (설계 6.8)
// 고유 값은 어디에도 적지 않고 찍지 않습니다. 묶음 파일에는 그 값으로 셈한 해시(bound_value)만 들어갑니다.

use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

// macOS에서 고유 값(IOPlatformUUID)을 찍는 프로그램과 그 인자입니다. PATH에서 찾지 않도록 절대 경로로 부릅니다. (가54)
const IOREG: &str = "/usr/sbin/ioreg";
const IOREG_ARGS: [&str; 3] = ["-rd1", "-c", "IOPlatformExpertDevice"];
// Linux에서 고유 값을 읽는 파일입니다.
const MACHINE_ID: &str = "/etc/machine-id";

// 고유 값을 찍는 프로그램을 기다리는 윗값입니다.
const READ_TIMEOUT: Duration = Duration::from_secs(5);

// 묶음의 값을 셈할 때 맨 앞에 넣는 고정된 꼬리표입니다.
const BOUND_TAG: &str = "system-ops this-device v1";

// 읽은 글을 고유 값의 꼴로 다듬습니다. 앞뒤 공백을 떼고 `-`를 빼고 소문자로 바꾼 글이 16진 32자이고 모두 0이 아니면
// 그 글이고, 아니면 읽지 못한 것(None)입니다. 그래서 UUID와 machine-id가 같은 꼴이 됩니다.
pub fn clean(raw: &str) -> Option<String> {
    let text: String = raw
        .trim()
        .chars()
        .filter(|&c| c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let shaped = text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit());
    (shaped && text.bytes().any(|b| b != b'0')).then_some(text)
}

// ioreg의 출력에서 `"IOPlatformUUID" = "…"`가 든 첫 줄의 따옴표 안을 다듬은 값입니다. 그 줄이 없거나 꼴이 아니면 None입니다.
pub fn parse_ioreg(output: &str) -> Option<String> {
    let line = output
        .lines()
        .find(|line| line.contains("\"IOPlatformUUID\""))?;
    let (_, value) = line.split_once('=')?;
    let inner = value.trim().strip_prefix('"')?.strip_suffix('"')?;
    clean(inner)
}

// 그 프로그램을 그 인자로 5초 안에 돌려, 잘 끝났을 때만 출력에서 고유 값을 읽습니다.
pub(crate) fn read_with(program: &str, args: &[&str]) -> Option<String> {
    let out = crate::exec::run_with_timeout(program, args, None, READ_TIMEOUT).ok()?;
    if !out.ok {
        return None;
    }
    parse_ioreg(&out.stdout)
}

// 그 파일의 글을 다듬은 고유 값입니다. 읽지 못하면 None입니다.
pub(crate) fn read_file(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .as_deref()
        .and_then(clean)
}

// 이 기계의 고유 값입니다. 읽지 못하면 None입니다.
// 시험 빌드는 진짜 기계를 읽지 않고 testing의 표(설정 경로가 열쇠)를 봅니다.
#[cfg(test)]
pub fn of(cfg_path: &Path) -> Option<String> {
    testing::get(cfg_path)
}

// 그 밖의 빌드는 한 프로세스에서 한 번만 읽어 두고 그 값을 씁니다. 설정 경로는 보지 않습니다.
#[cfg(not(test))]
pub fn of(_cfg_path: &Path) -> Option<String> {
    static READ: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    READ.get_or_init(real).clone()
}

// 이 기계에서 고유 값을 읽습니다. macOS는 ioreg를, 그 밖은 machine-id 파일을 읽습니다.
// 디버그 빌드에서만은 시험이 띄운 실행 파일이 환경 변수로 값을 넘길 수 있습니다(빈 값과 꼴이 아닌 값은 읽지 못함).
// 릴리스 빌드에는 그 길이 없습니다.
#[cfg(not(test))]
fn real() -> Option<String> {
    #[cfg(debug_assertions)]
    if let Some(given) = std::env::var_os("SYSTEM_OPS_TEST_MACHINE") {
        return given.to_str().and_then(clean);
    }
    if cfg!(target_os = "macos") {
        read_with(IOREG, &IOREG_ARGS)
    } else {
        read_file(Path::new(MACHINE_ID))
    }
}

// 묶음의 값입니다. 꼬리표, 고유 값, 표시의 이름을 줄바꿈으로 이어 SHA-256 한 것의 소문자 16진 64자입니다. (결정 4)
pub fn bound_value(machine: &str, name: &str) -> String {
    let mut hasher = Sha256::new();
    for part in [BOUND_TAG, "\n", machine, "\n", name] {
        hasher.update(part.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// 시험이 설정 경로마다 고유 값을 정하는 표입니다. 적지 않은 경로는 VALUE입니다. (save_lock::testing과 같은 꼴)
#[cfg(test)]
pub mod testing {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

    pub const VALUE: &str = "0123456789abcdef0123456789abcdef";
    pub const OTHER: &str = "fedcba9876543210fedcba9876543210";

    // 설정 파일 경로 → 그 경로에서 of가 돌려줄 값(None은 읽지 못함)
    type Table = HashMap<PathBuf, Option<String>>;

    static TABLE: LazyLock<Mutex<Table>> = LazyLock::new(Default::default);

    // 다른 시험이 panic해 독이 든 자물쇠여도 안의 값을 꺼내 씁니다.
    fn table() -> MutexGuard<'static, Table> {
        TABLE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // 그 설정 경로에서 of가 돌려줄 값을 정합니다. None은 읽지 못함입니다.
    pub fn set(cfg_path: &Path, value: Option<&str>) {
        table().insert(cfg_path.to_path_buf(), value.map(str::to_string));
    }

    pub(super) fn get(cfg_path: &Path) -> Option<String> {
        table()
            .get(cfg_path)
            .cloned()
            .unwrap_or_else(|| Some(VALUE.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "01234567-89AB-CDEF-0123-456789ABCDEF";
    const EXAMPLE: &str = "81f77fa93c0b58f6d0e21c455284edc965ab620714a18d9f56e60e9f35f03db7";

    #[test]
    fn clean_gives_a_uuid_and_a_32_hex_id_the_same_shape() {
        for raw in [
            UUID,
            " 01234567-89ab-cdef-0123-456789abcdef\n",
            "0123456789abcdef0123456789abcdef\n",
            "0123456789ABCDEF0123456789ABCDEF",
        ] {
            assert_eq!(clean(raw).as_deref(), Some(testing::VALUE), "{raw:?}");
        }
    }

    #[test]
    fn clean_refuses_empty_all_zero_and_odd_values() {
        // 빈 글, 모두 0, 31자와 33자, 16진이 아닌 글자, 가운데의 공백
        for raw in [
            "",
            " \n",
            "00000000-0000-0000-0000-000000000000",
            "00000000000000000000000000000000",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789abcdef0123456789abcdeg",
            "0123456789abcdef 0123456789abcdef",
        ] {
            assert_eq!(clean(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn parse_ioreg_reads_the_platform_uuid_line() {
        let out = format!(
            "+-o demo  <class IOPlatformExpertDevice>\n    {{\n      \"IOPlatformSerialNumber\" = \"DEMO0000\"\n      \"IOPlatformUUID\" = \"{UUID}\"\n    }}\n"
        );
        assert_eq!(
            (
                parse_ioreg(&out).as_deref(),
                parse_ioreg(&out.replace("IOPlatformUUID", "IOPlatformOther")),
                parse_ioreg("      \"IOPlatformUUID\" = \"demo\"\n"),
                parse_ioreg("")
            ),
            (Some(testing::VALUE), None, None, None)
        );
    }

    #[test]
    fn read_with_runs_only_the_given_program() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = |name: &str, body: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path.to_str().unwrap().to_string()
        };
        let line = format!("echo '\"IOPlatformUUID\" = \"{UUID}\"'");
        // 넘긴 인자가 그대로 간다: 인자가 다르면 그 줄을 찍지 않고 0으로 끝난다. 뒤의 둘은 값을 찍고도 0이 아닌 코드로 끝난 것과 없는 파일이다.
        let reader = fake(
            "demo-reader",
            &format!("if [ \"$1\" = -demo ]; then {line}; fi"),
        );
        assert_eq!(
            (
                read_with(&reader, &["-demo"]).as_deref(),
                read_with(&reader, &["-other"]),
                read_with(&fake("demo-fails", &format!("{line}; exit 3")), &[]),
                read_with(dir.path().join("demo-none").to_str().unwrap(), &[])
            ),
            (Some(testing::VALUE), None, None, None)
        );
    }

    #[test]
    fn read_file_reads_a_machine_id_file() {
        let dir = tempfile::tempdir().unwrap();
        let (good, blank) = (dir.path().join("machine-id"), dir.path().join("blank"));
        std::fs::write(&good, "0123456789abcdef0123456789abcdef\n").unwrap();
        std::fs::write(&blank, "\n").unwrap();
        assert_eq!(
            (
                read_file(&good).as_deref(),
                read_file(&blank),
                read_file(&dir.path().join("none")),
                read_file(dir.path())
            ),
            (Some(testing::VALUE), None, None, None)
        );
    }

    #[test]
    fn the_reader_program_and_file_are_absolute_paths() {
        assert_eq!(
            (IOREG, IOREG_ARGS, MACHINE_ID),
            (
                "/usr/sbin/ioreg",
                ["-rd1", "-c", "IOPlatformExpertDevice"],
                "/etc/machine-id"
            )
        );
    }

    #[test]
    fn test_builds_never_run_the_real_reader() {
        let text = include_str!("machine.rs");
        let name = ["SYSTEM_OPS", "TEST", "MACHINE"].join("_");
        let own: Vec<&'static str> = text
            .lines()
            .take_while(|line| !line.contains("mod tests {"))
            .collect();
        let above = |needle: &str| -> Vec<&'static str> {
            (1..own.len())
                .filter(|&at| own[at].contains(needle))
                .map(|at| own[at - 1].trim())
                .collect()
        };
        // 시험 빌드의 of는 표를 본다. 진짜 읽기(real)는 시험 밖에서만 지어지고, 그 이름은 정의와 그것을 부르는 한 줄에만 있다.
        assert_eq!(
            (
                above("pub fn of("),
                above("fn real("),
                own.iter().filter(|line| line.contains("real")).count()
            ),
            (
                vec!["#[cfg(test)]", "#[cfg(not(test))]"],
                vec!["#[cfg(not(test))]"],
                2
            )
        );
        // 진짜 읽기의 프로그램과 파일의 이름은 const 줄 밖에서 꼭 두 줄에만 쓰이고, 두 줄 모두 real의 몸 안(정의 줄 뒤,
        // 그다음 맨 앞의 닫는 괄호 앞)에 있다. 두 읽기 함수도 시험 밖에서는 바로 그 두 줄에서만 불린다. 그래서 시험
        // 빌드의 of나 이 파일의 다른 도우미가 상수로도, 경로를 적어서도 진짜 읽기를 시작하지 않는다.
        let real_at = own
            .iter()
            .position(|line| line.contains("fn real("))
            .unwrap();
        let real_end = real_at + own[real_at..].iter().position(|line| *line == "}").unwrap();
        let comment = |at: usize| own[at].trim_start().starts_with("//");
        let uses: Vec<usize> = (0..own.len())
            .filter(|&at| {
                (own[at].contains("IOREG") || own[at].contains("MACHINE_ID"))
                    && !own[at].starts_with("const ")
                    && !comment(at)
            })
            .collect();
        assert!(
            uses.len() == 2 && uses.iter().all(|&at| real_at < at && at < real_end),
            "{uses:?} {real_at} {real_end}"
        );
        let calls: Vec<usize> = (0..own.len())
            .filter(|&at| {
                (own[at].contains("read_with(") || own[at].contains("read_file("))
                    && !own[at].contains("fn read_with(")
                    && !own[at].contains("fn read_file(")
                    && !comment(at)
            })
            .collect();
        assert_eq!(calls, uses);
        // 환경 변수의 이름은 디버그 빌드에만 있는 한 줄에 있고(이 시험은 이름을 이어 붙여 짓는다) src의 다른 파일에는 없다.
        assert_eq!(
            (above(&name), text.matches(&name).count()),
            (vec!["#[cfg(debug_assertions)]"], 1)
        );
        let (mut folders, mut holders) = (
            vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")],
            Vec::new(),
        );
        while let Some(folder) = folders.pop() {
            for path in std::fs::read_dir(&folder)
                .unwrap()
                .map(|entry| entry.unwrap().path())
            {
                if path.is_dir() {
                    folders.push(path);
                } else if std::fs::read_to_string(&path).is_ok_and(|body| body.contains(&name)) {
                    holders.push(path.file_name().unwrap().to_string_lossy().into_owned());
                }
            }
        }
        assert_eq!(holders, ["machine.rs"]);
    }

    #[test]
    fn bound_value_is_64_hex_and_follows_the_machine_and_the_name() {
        let value = bound_value(testing::VALUE, "demo-book");
        assert_eq!(value, EXAMPLE);
        assert!(
            value.len() == 64
                && value
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "{value}"
        );
        // 값과 이름을 따라가고, 둘의 경계가 섞이지 않는다.
        assert!(
            value != bound_value(testing::OTHER, "demo-book")
                && value != bound_value(testing::VALUE, "demo-mini")
                && bound_value("ab", "c") != bound_value("a", "bc")
        );
    }
}
