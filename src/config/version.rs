// 설정 파일의 모양 번호(config_version)를 보는 문을 맡습니다. 설정 글을 Config로 바꾸기 전에 지납니다.
// 예전 실행 파일이나 더 새로운 실행 파일이 저장한 설정이면 고치거나 짐작하지 않고 읽기를 멈춥니다. (ConfigStop)
// 설정 파일을 저장할 때 남기는 사본 둘(넘어오기 전, 마지막 저장)의 이름과 넘어오기 전 사본도 이 파일이 맡습니다.
// 읽을 때 장비를 적지 않은 항목을 이 장비의 것으로 정하는 일, 장비 없이 적은 수용 목록의 플러그인 결과 이름에 이 장비 이름을
// 넣는 일과 그 안내도 맡습니다.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};

use super::{CONFIG_VERSION, Config, ItemKind};
use crate::net::cache::write_private;
use crate::paths;

// 새 판이 설정을 저장할 때마다 설정 파일 옆에 남기는 사본의 자리입니다.
pub fn last_saved_path(cfg_path: &Path) -> PathBuf {
    cfg_path.with_file_name("config.toml.last-saved")
}

// 번호 줄이 없는 설정 파일 위에 처음 저장할 때, 그 전의 글을 설정 파일 옆에 남기는 사본의 자리입니다.
pub(super) fn before_version_path(cfg_path: &Path) -> PathBuf {
    cfg_path.with_file_name("config.toml.before-version-1")
}

// 설정 파일을 읽지 않고 멈추는 까닭입니다. 형식 오류가 아니라, 사용자가 고를 일이 있는 경우입니다.
// 오류의 글(Display)은 경로를 실제 그대로 적고, 사용자에게 보일 글은 message가 홈을 `~`로 줄여 만듭니다.
#[derive(Debug, thiserror::Error)]
pub enum ConfigStop {
    // 번호 줄이 없는데 새 판이 남긴 사본이 있습니다. 예전 실행 파일이 새 판의 설정을 읽고 저장한 것입니다.
    #[error("{}", older_text(.config, None))]
    SavedByOlder { config: PathBuf },
    // 이 판이 아는 것보다 큰 번호입니다. 더 새로운 실행 파일이 저장한 것입니다.
    #[error(
        "설정 파일을 더 새로운 system-ops가 저장했습니다 (config_version {version}). 이 system-ops는 이 파일을 읽지 않습니다. system-ops를 새로 설치하세요"
    )]
    SavedByNewer { version: i64 },
}

impl ConfigStop {
    // 사용자에게 보일 글입니다. 붙여 넣을 명령의 경로를 홈 아래면 `~/…` 꼴로 줄입니다.
    pub fn message(&self, home: &Path) -> String {
        match self {
            ConfigStop::SavedByOlder { config } => older_text(config, Some(home)),
            ConfigStop::SavedByNewer { .. } => self.to_string(),
        }
    }
}

// 예전 실행 파일이 저장한 설정에서 멈출 때의 글입니다. 빠져나갈 길 둘을 붙여 넣을 명령(cp, rm)과 함께 적습니다.
// home이 있으면 경로를 `~/…` 꼴로 줄입니다. 명령은 경로를 따옴표로 싸지 않고 적습니다.
fn older_text(config: &Path, home: Option<&Path>) -> String {
    let shown = |path: &Path| {
        let raw = path.display().to_string();
        match home {
            Some(home) => paths::collapse_home_with(&raw, home),
            None => raw,
        }
    };
    let saved = shown(&last_saved_path(config));
    let config = shown(config);
    [
        "설정 파일을 예전 system-ops가 저장했습니다 (config_version 줄이 없습니다). 새 판이 적어 둔 ssh 별칭과 항목의 장비 이름이 지워졌을 수 있어 이 파일을 읽지 않습니다.".to_string(),
        "켜 둔 예전 system-ops(화면 포함)를 먼저 끄고, 둘 가운데 하나를 하세요.".to_string(),
        "1) 새 판이 마지막으로 저장한 설정으로 되돌립니다. 예전 system-ops가 그 뒤에 바꾼 것은 사라집니다.".to_string(),
        format!("   cp {saved} {config}"),
        "2) 지금 파일 그대로 다시 시작합니다. 모든 항목이 이 장비의 것이 되고 ssh 별칭은 없어집니다.".to_string(),
        format!("   rm {saved}"),
    ]
    .join("\n")
}

// 설정 글에 적힌 모양 번호입니다. 번호 줄이 없으면 None입니다.
// 정수 그대로(i64) 돌려줍니다. u32를 넘는 큰 수도 형식 오류가 아니라 더 새로운 판의 번호로 보아야 하기 때문입니다.
pub(super) fn written_version(table: &toml::Table) -> anyhow::Result<Option<i64>> {
    match table.get("config_version") {
        None => Ok(None),
        Some(toml::Value::Integer(n)) if *n >= 1 => Ok(Some(*n)),
        Some(_) => bail!("config_version 은 1 이상의 정수여야 합니다"),
    }
}

// 읽으면 안 되는 설정이면 멈춥니다.
// - 이 판이 아는 것보다 큰 번호: 더 새로운 실행 파일이 저장했습니다. 모르는 칸이 있을 수 있습니다.
// - 번호 줄이 없는데 사본(config.toml.last-saved)이 있음: 새 판이 저장한 뒤 예전 실행 파일이 다시 저장해,
//   새 판이 적어 둔 칸(ssh 별칭, 항목의 장비)이 말없이 지워졌을 수 있습니다. 사본이 없으면 새 판이 저장한 적이 없는
//   지난 설정이라 그대로 읽습니다.
// 사본 자리를 보지 못하면 있는지 모르는 채 읽지 않고 읽기 오류로 끝냅니다.
pub(super) fn refuse_stopped(cfg_path: &Path, written: Option<i64>) -> anyhow::Result<()> {
    match written {
        Some(version) if version > i64::from(CONFIG_VERSION) => {
            Err(ConfigStop::SavedByNewer { version }.into())
        }
        Some(_) => Ok(()),
        None => {
            let saved = last_saved_path(cfg_path);
            let exists = saved
                .try_exists()
                .with_context(|| format!("설정 파일을 읽을 수 없습니다: {}", saved.display()))?;
            if exists {
                Err(ConfigStop::SavedByOlder {
                    config: cfg_path.to_path_buf(),
                }
                .into())
            } else {
                Ok(())
            }
        }
    }
}

// 지금 파일에 번호 줄이 없고 사본이 아직 없으면, 지금 글을 그대로 사본(600)으로 남깁니다.
// 사본이 이미 있으면 그대로 둡니다. 처음 넘어오기 전의 글을 지키려는 것입니다. 넘어온 뒤에 번호 줄이 다시 없어진 파일
// (예전 실행 파일이 다시 저장한 것)의 글로 덮으면 처음 글을 잃습니다.
// TOML로 읽지 못하는 글(깨진 파일)도 번호 줄이 없는 것으로 보고 남깁니다. 글로 읽지 못하는 파일(UTF-8이 아님)은 남길 수
// 없어 읽기 오류로 끝내고, 저장은 그 파일을 덮어쓰지 않고 멈춥니다. 파일이 없으면 남길 것이 없습니다.
// 사본 자리를 보지 못하면 사본이 있는지 모르므로, 사본을 쓰지 못한 것과 같은 오류로 끝냅니다.
pub(super) fn keep_before_version_1(cfg_path: &Path) -> anyhow::Result<()> {
    let text = match std::fs::read_to_string(cfg_path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            return Err(e)
                .with_context(|| format!("설정 파일을 읽을 수 없습니다: {}", cfg_path.display()));
        }
    };
    let versioned = toml::from_str::<toml::Table>(&text)
        .is_ok_and(|table| table.contains_key("config_version"));
    if versioned {
        return Ok(());
    }
    let copy = before_version_path(cfg_path);
    let exists = copy
        .try_exists()
        .with_context(|| format!("설정 파일 사본을 쓸 수 없습니다: {}", copy.display()))?;
    if exists {
        return Ok(());
    }
    write_private(&copy, &text, "설정 파일 사본")
}

// 장비를 적지 않은 항목을 이 장비의 것으로 정하고, 정한 것이 있으면 알릴 글(긴 안내 또는 짧은 안내)을 돌려줍니다.
// 이 장비가 없거나(표시 없음, 등록하지 않은 장비) 정한 항목이 없으면 None입니다.
// copy_on_next_save는 다음 저장이 넘어오기 전 사본을 남기는지입니다. 남길 때만 그 사본을 말하는 긴 안내를 냅니다.
// 메모리의 설정만 고치고 파일은 쓰지 않습니다. 장비 이름은 명령이나 화면이 다음에 저장할 때 파일에 적힙니다.
pub(super) fn fill_this_device(cfg: &mut Config, copy_on_next_save: bool) -> Option<String> {
    let name = cfg.this_device.clone()?;
    let mut filled = 0;
    for item in &mut cfg.items {
        if item.device.is_none() {
            item.device = Some(name.clone());
            filled += 1;
        }
    }
    if filled == 0 {
        return None;
    }
    Some(if copy_on_next_save {
        format!(
            "항목 {filled}개를 이 장비({name})의 것으로 정했습니다. 다음에 저장할 때 설정 파일에 장비 이름이 적히고, 그 전의 설정 파일은 config.toml.before-version-1 로 남습니다"
        )
    } else {
        format!(
            "항목 {filled}개를 이 장비({name})의 것으로 정했습니다. 다음에 저장할 때 설정 파일에 장비 이름이 적힙니다"
        )
    })
}

// 장비 없이 적은 플러그인 결과 이름(`plugin.<규칙>:<종류>/<이름>`)의 수용 항목에 이 장비 이름을 넣고, 넣은 것이 있으면 알릴
// 글을 돌려줍니다. 이 장비가 없거나(표시 없음, 등록하지 않은 장비) 넣은 것이 없으면 None입니다.
// 플러그인 결과 이름에는 장비가 들어 있어(`plugin.<규칙>:<장비>/<종류>/<이름>`), 장비 없이 적은 id에는 맞는 결과가 없습니다.
// 그래서 읽을 때 메모리에서 넣고, 파일에는 명령이나 화면이 다음에 저장할 때 적힙니다.
// `:` 뒤 첫 조각이 종류 낱말(프로그램을 뺀 넷)일 때만 넣습니다. 그 조각이 등록한 장비의 이름이면 이미 장비가 든 id라 그대로 둡니다.
// 프로그램 id와 더 옛 모양의 id(`:` 뒤에 `/`가 없음)는 그대로이고, 이유(reason)와 기한(until)도 그대로입니다.
// 넣은 id가 이미 수용 목록에 있으면 그 항목은 넣지도 세지도 않습니다. id가 겹치면 설정 검사(DuplicateAcceptedId)에 걸려,
// 검사를 거치는 명령(점검, 등록·수정 같은 것)이 멈추기 때문입니다.
pub(super) fn put_this_device_in_accepted_ids(cfg: &mut Config) -> Option<String> {
    let this = cfg.this_device()?.name.clone();
    let is_kind_word = |word: &str| {
        ItemKind::ALL
            .iter()
            .any(|kind| *kind != ItemKind::Program && kind.as_str() == word)
    };
    // 같은 목록을 읽으면서 바꾸지 않도록 (자리, 새 id)를 설정 순서로 먼저 모으고 그다음 바꿉니다.
    let mut fixes: Vec<(usize, String)> = Vec::new();
    for (at, item) in cfg.accepted.iter().enumerate() {
        if !item.id.starts_with("plugin.") {
            continue;
        }
        let Some((prefix, rest)) = item.id.split_once(':') else {
            continue;
        };
        let Some((first, _)) = rest.split_once('/') else {
            continue;
        };
        if !is_kind_word(first) || cfg.devices.iter().any(|device| device.name == first) {
            continue;
        }
        let fixed = format!("{prefix}:{this}/{rest}");
        if cfg.accepted.iter().any(|other| other.id == fixed) {
            continue;
        }
        fixes.push((at, fixed));
    }
    // 안내의 예는 설정 순서로 첫 번째 고친 것입니다.
    let (first_at, new) = fixes.first()?;
    let (count, old) = (fixes.len(), &cfg.accepted[*first_at].id);
    let notice = format!(
        "수용 항목 {count}개의 결과 이름에 이 장비 이름을 넣었습니다 (예: {old} → {new}). 다음에 저장할 때 설정 파일에 적힙니다"
    );
    for (at, fixed) in fixes {
        cfg.accepted[at].id = fixed;
    }
    Some(notice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    // 가짜 홈 아래에 설정 파일을 써 멈춤 글의 경로가 `~/…` 꼴이 되게 합니다. (임시 폴더, 홈, 설정 파일)을 돌려줍니다.
    fn config_in_home(text: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let path = home.join(".config/system-ops").join("config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        (dir, home, path)
    }

    // 모양 번호 줄이 없는 설정 글입니다.
    const PLAIN: &str = "[identity]\npersonal_github_logins = [\"demo\"]\n";
    // 설정 폴더가 홈 아래일 때, 예전 실행 파일이 저장한 설정에서 멈추며 사용자에게 보이는 글입니다.
    const OLDER_STOP: &str = concat!(
        "설정 파일을 예전 system-ops가 저장했습니다 (config_version 줄이 없습니다). 새 판이 적어 둔 ssh 별칭과 항목의 장비 이름이 지워졌을 수 있어 이 파일을 읽지 않습니다.\n",
        "켜 둔 예전 system-ops(화면 포함)를 먼저 끄고, 둘 가운데 하나를 하세요.\n",
        "1) 새 판이 마지막으로 저장한 설정으로 되돌립니다. 예전 system-ops가 그 뒤에 바꾼 것은 사라집니다.\n",
        "   cp ~/.config/system-ops/config.toml.last-saved ~/.config/system-ops/config.toml\n",
        "2) 지금 파일 그대로 다시 시작합니다. 모든 항목이 이 장비의 것이 되고 ssh 별칭은 없어집니다.\n",
        "   rm ~/.config/system-ops/config.toml.last-saved",
    );

    // 번호 줄이 없는데 새 판이 남긴 사본이 옆에 있으면, 예전 실행 파일이 저장한 것이라 읽지 않고 멈춥니다.
    // 오류의 글(Display)은 실제 경로이고 형식 오류 글이 붙지 않습니다. 사용자에게 보이는 글(message)은 홈을 `~`로 줄입니다.
    // 번호 줄을 적거나 사본을 지우면 다시 읽힙니다.
    #[test]
    fn a_config_without_version_and_with_last_saved_stops_with_the_older_text() {
        let (_dir, home, path) = config_in_home(PLAIN);
        let last = path.with_file_name("config.toml.last-saved");
        std::fs::write(&last, "config_version = 1\n").unwrap();
        let err = Config::load(&path).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            OLDER_STOP.replace("~/", &format!("{}/", home.display()))
        );
        let stop = err.downcast_ref::<ConfigStop>().expect("멈춤이 아닙니다");
        let ConfigStop::SavedByOlder { config } = stop else {
            panic!("예전 실행 파일의 멈춤이 아닙니다: {stop:?}");
        };
        assert_eq!(config, &path);
        assert_eq!(stop.message(&home), OLDER_STOP);

        std::fs::write(&path, format!("config_version = 1\n{PLAIN}")).unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.identity.personal_github_logins, ["demo"]);
        std::fs::remove_file(&last).unwrap();
        std::fs::write(&path, PLAIN).unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.identity.personal_github_logins, ["demo"]);
    }

    // 이 판이 아는 것보다 큰 번호면 Config로 바꾸기 전에 멈춥니다. 사본이 있어도 같습니다.
    // (items가 글이라, Config로 바꾸려 했다면 형식 오류가 났을 것입니다)
    #[test]
    fn a_newer_config_version_is_not_read() {
        let (_dir, _home, path) = config_in_home("config_version = 2\nitems = \"newer\"\n");
        for with_last_saved in [false, true] {
            if with_last_saved {
                let last = path.with_file_name("config.toml.last-saved");
                std::fs::write(last, "config_version = 1\n").unwrap();
            }
            let err = Config::load(&path).unwrap_err();
            assert_eq!(
                format!("{err:#}"),
                "설정 파일을 더 새로운 system-ops가 저장했습니다 (config_version 2). 이 system-ops는 이 파일을 읽지 않습니다. system-ops를 새로 설치하세요",
                "사본 있음: {with_last_saved}"
            );
            assert!(
                matches!(
                    err.downcast_ref(),
                    Some(ConfigStop::SavedByNewer { version: 2 })
                ),
                "사본 있음: {with_last_saved}: {err:?}"
            );
        }
    }

    // 번호가 1 이상의 정수가 아니면(0, 음수, 소수, 글, 표) 멈춤이 아니라 형식 오류입니다. 사본이 있어도 같습니다.
    #[test]
    fn config_version_zero_or_text_is_a_format_error() {
        let (_dir, _home, path) = config_in_home(PLAIN);
        std::fs::write(
            path.with_file_name("config.toml.last-saved"),
            "config_version = 1\n",
        )
        .unwrap();
        for value in ["0", "-1", "1.0", "\"1\"", "{ a = 1 }"] {
            std::fs::write(&path, format!("config_version = {value}\n{PLAIN}")).unwrap();
            let err = Config::load(&path).unwrap_err();
            assert_eq!(
                format!("{err:#}"),
                format!(
                    "설정 파일 형식이 올바르지 않습니다: {}: config_version 은 1 이상의 정수여야 합니다",
                    path.display()
                ),
                "config_version = {value}"
            );
            assert!(
                err.downcast_ref::<ConfigStop>().is_none(),
                "config_version = {value}"
            );
        }
    }

    // u32를 넘는 번호도 형식 오류가 아니라 더 새로운 판의 번호입니다.
    #[test]
    fn a_version_above_u32_counts_as_newer() {
        let (_dir, _home, path) = config_in_home("config_version = 4294967296\n");
        let err = Config::load(&path).unwrap_err();
        assert!(
            matches!(
                err.downcast_ref(),
                Some(ConfigStop::SavedByNewer {
                    version: 4294967296
                })
            ),
            "{err:?}"
        );
        let text = format!("{err:#}");
        assert!(text.contains("(config_version 4294967296)"), "{text}");
    }

    // 설정 파일이 없으면 옆의 사본은 보지 않고 지금처럼 빈 설정입니다.
    #[test]
    fn a_missing_config_file_reads_as_before() {
        let (_dir, _home, path) = config_in_home(PLAIN);
        std::fs::remove_file(&path).unwrap();
        let last = path.with_file_name("config.toml.last-saved");
        std::fs::write(last, "config_version = 1\n").unwrap();
        let before = path.with_file_name("config.toml.before-version-1");
        std::fs::write(before, PLAIN).unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg, Config::default());
        assert!(cfg.notices.is_empty(), "{:?}", cfg.notices);
    }

    // 사본 자리를 보지 못하면(제 자신을 가리키는 링크) 멈춤도 형식 오류도 아니고 읽기 오류입니다.
    #[test]
    fn a_last_saved_that_cannot_be_looked_at_is_a_read_error() {
        let (_dir, _home, path) = config_in_home(PLAIN);
        let last = path.with_file_name("config.toml.last-saved");
        std::os::unix::fs::symlink("config.toml.last-saved", &last).unwrap();
        let err = Config::load(&path).unwrap_err();
        let text = format!("{err:#}");
        assert!(
            text.starts_with(&format!("설정 파일을 읽을 수 없습니다: {}", last.display())),
            "{text}"
        );
        assert!(err.downcast_ref::<ConfigStop>().is_none(), "{text}");
    }

    // 폴더 안의 이름입니다(이름 차례). 임시 파일이 남지 않았는지도 이것으로 봅니다.
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    // 파일 권한의 아래 아홉 비트입니다(std::os::unix::fs::PermissionsExt).
    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    // 번호 줄이 없는 파일 위에 처음 저장하면 그때의 글을 그대로 넘어오기 전 사본(600)으로 남기고, 설정 파일은 번호 줄로
    // 시작합니다. 다시 저장해도 사본은 처음 글 그대로입니다. TOML로 읽지 못하는 글(깨진 파일)도 번호 줄이 없는 것으로 보고 남깁니다.
    #[test]
    fn the_first_save_over_an_unversioned_file_keeps_it_as_before_version_1() {
        let (_dir, _home, path) = config_in_home(PLAIN);
        let before = path.with_file_name("config.toml.before-version-1");
        Config::load(&path).unwrap().save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&before).unwrap(), PLAIN);
        assert_eq!(mode_of(&before), 0o600);
        let saved = std::fs::read_to_string(&path).unwrap();
        assert_eq!(saved.lines().next(), Some("config_version = 1"), "{saved}");

        Config::load(&path).unwrap().save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&before).unwrap(), PLAIN);
        assert_eq!(
            names_in(path.parent().unwrap()),
            [
                "config.toml",
                "config.toml.before-version-1",
                "config.toml.last-saved"
            ]
        );

        let (_broken_dir, _broken_home, broken) = config_in_home("[[projects]\n");
        Config::default().save(&broken).unwrap();
        assert_eq!(
            std::fs::read_to_string(broken.with_file_name("config.toml.before-version-1")).unwrap(),
            "[[projects]\n"
        );
    }

    // 번호 줄이 없는 설정에 더 쓰지 않는 [server]와 [github]가 있으면, 처음 저장할 때 남기는 넘어오기 전 사본에
    // 두 표가 글자 그대로 들어 있습니다. 사본은 읽은 값이 아니라 파일의 글을 그대로 옮긴 것입니다.
    #[test]
    fn the_before_version_1_copy_keeps_the_old_server_and_github_tables() {
        let text = "[identity]\npersonal_github_logins = [\"demo\"]\n\n[server]\nscan_dirs = [\"~/demo-apps\"]\n\n[[server.projects]]\nname = \"demo-blog\"\ncontainers = [\"demo-blog\"]\n\n[github]\ntoken_file = \"~/demo-token\"\n";
        let (_dir, _home, path) = config_in_home(text);
        let before = path.with_file_name("config.toml.before-version-1");
        Config::load(&path).unwrap().save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&before).unwrap(), text);
        assert_eq!(mode_of(&before), 0o600);
    }

    // 넘어오기 전 사본이 이미 있으면 그대로 둡니다. 처음 넘어오기 전의 글을 지키기 위해서입니다.
    #[test]
    fn an_existing_before_version_1_is_left_as_it_is() {
        let (_dir, _home, path) = config_in_home(PLAIN);
        let before = path.with_file_name("config.toml.before-version-1");
        std::fs::write(&before, "demo-older-copy\n").unwrap();
        Config::load(&path).unwrap().save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&before).unwrap(),
            "demo-older-copy\n"
        );
    }

    // 저장할 때마다 설정 파일과 같은 글을 마지막 저장 사본(600)으로 씁니다. 번호 줄이 있는 파일 위의 저장은 넘어오기 전
    // 사본을 만들지 않습니다. 사본은 설정 파일 다음에 써서, 사본을 쓰지 못해 오류로 끝나도 설정 파일은 쓴 대로 남습니다.
    #[test]
    fn every_save_writes_last_saved_with_the_same_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let last = path.with_file_name("config.toml.last-saved");
        let mut cfg = Config::default();
        cfg.save(&path).unwrap();
        assert_eq!(
            names_in(dir.path()),
            ["config.toml", "config.toml.last-saved"]
        );
        assert_eq!(
            std::fs::read_to_string(&last).unwrap(),
            std::fs::read_to_string(&path).unwrap()
        );
        assert_eq!(mode_of(&last), 0o600);

        cfg.identity.personal_github_logins.push("demo".into());
        cfg.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("\"demo\""), "{saved}");
        assert_eq!(std::fs::read_to_string(&last).unwrap(), saved);
        assert_eq!(
            names_in(dir.path()),
            ["config.toml", "config.toml.last-saved"]
        );

        std::fs::remove_file(&last).unwrap();
        std::fs::create_dir(&last).unwrap();
        cfg.identity.personal_github_logins.push("demo-2".into());
        let err = cfg.save(&path).unwrap_err();
        let text = format!("{err:#}");
        assert!(
            text.starts_with(&format!(
                "설정 파일 사본을 쓸 수 없습니다: {}",
                last.display()
            )),
            "{text}"
        );
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("\"demo-2\""), "{saved}");
    }

    // 넘어오기 전 사본을 쓰지 못하면(설정 폴더에 쓸 수 없음) 설정 파일을 쓰지 않고 그 오류로 끝납니다.
    // 번호 줄이 없던 글이 사본으로 남지 못한 채 덮이지 않게 하려는 것입니다.
    #[test]
    fn a_copy_that_cannot_be_written_stops_the_save() {
        let (_dir, _home, path) = config_in_home(PLAIN);
        let folder = path.parent().unwrap();
        // root는 폴더 권한과 상관없이 쓰므로 이 시험이 볼 것이 없습니다.
        if std::fs::metadata(folder).unwrap().uid() == 0 {
            return;
        }
        let cfg = Config::load(&path).unwrap();
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        let saved = cfg.save(&path);
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        let err = saved.unwrap_err();
        let text = format!("{err:#}");
        assert!(
            text.starts_with(&format!(
                "설정 파일 사본을 쓸 수 없습니다: {}",
                folder.join("config.toml.before-version-1").display()
            )),
            "{text}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), PLAIN);
        assert_eq!(names_in(folder), ["config.toml"]);
    }

    // UTF-8이 아닌 설정 파일은 저장이 덮어쓰지 않습니다. 넘어오기 전 사본으로 남길 글을 읽지 못하기 때문입니다.
    // 파일은 한 바이트도 바뀌지 않고 사본도 생기지 않습니다.
    #[test]
    fn a_config_that_cannot_be_read_as_text_stops_the_save() {
        let (_dir, _home, path) = config_in_home("");
        std::fs::write(&path, b"\xff\xfe").unwrap();
        let err = Config::default().save(&path).unwrap_err();
        let text = format!("{err:#}");
        assert!(
            text.starts_with(&format!("설정 파일을 읽을 수 없습니다: {}", path.display())),
            "{text}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"\xff\xfe");
        assert_eq!(names_in(path.parent().unwrap()), ["config.toml"]);
    }

    // 장비 둘(demo-mac 회사 PC, demo-server 개인 서버)과, demo-server를 적은 프로그램 node, 장비를 적지 않은 스킬과 도구입니다.
    const PARTLY_DECIDED: &str = "[[devices]]\nname = \"demo-mac\"\nkind = \"pc\"\nscope = \"company\"\n\n\
        [[devices]]\nname = \"demo-server\"\nkind = \"server\"\nscope = \"personal\"\n\n\
        [[items]]\ndevice = \"demo-server\"\nkind = \"program\"\nname = \"node\"\n\n\
        [[items]]\nkind = \"skill\"\nname = \"demo-skill\"\n\n\
        [[items]]\nkind = \"tool\"\nname = \"demo-tools\"\npath = \"~/tools/demo-tools\"\n";

    // 이 장비가 있으면 읽을 때 장비를 적지 않은 항목을 이 장비의 것으로 정하고 알립니다. 장비를 적은 항목은 그대로입니다.
    // 번호 줄도 넘어오기 전 사본도 없는 파일이라, 다음 저장이 그 사본을 남긴다고까지 알립니다(긴 안내).
    // 읽기만 해서는 파일을 바꾸지 않고, 저장하면 장비 이름이 적혀 다시 읽을 때는 알릴 것이 없습니다.
    #[test]
    fn items_without_device_become_this_devices_with_a_notice() {
        let (_dir, _home, path) = config_in_home(PARTLY_DECIDED);
        crate::devices::write_marker(&path, "demo-mac").unwrap();
        let cfg = Config::load(&path).unwrap();
        let devices: Vec<Option<&str>> = cfg.items.iter().map(|i| i.device.as_deref()).collect();
        assert_eq!(
            devices,
            [Some("demo-server"), Some("demo-mac"), Some("demo-mac")]
        );
        let notice = "항목 2개를 이 장비(demo-mac)의 것으로 정했습니다. 다음에 저장할 때 설정 파일에 장비 이름이 적히고, 그 전의 설정 파일은 config.toml.before-version-1 로 남습니다";
        assert_eq!(cfg.notices, [notice]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), PARTLY_DECIDED);
        assert_eq!(
            names_in(path.parent().unwrap()),
            ["config.toml", "this-device", "this-device.bound"]
        );

        cfg.save(&path).unwrap();
        let again = Config::load(&path).unwrap();
        assert!(again.notices.is_empty(), "{:?}", again.notices);
        assert_eq!(again.items, cfg.items);
    }

    // 넘어오기 전 사본이 이미 있거나 파일에 번호 줄이 있으면 다음 저장이 그 사본을 만들지 않으므로, 사본을 말하지 않는
    // 짧은 안내입니다.
    #[test]
    fn the_notice_is_short_when_before_version_1_exists() {
        let (_dir, _home, path) = config_in_home(PARTLY_DECIDED);
        crate::devices::write_marker(&path, "demo-mac").unwrap();
        let before = path.with_file_name("config.toml.before-version-1");
        std::fs::write(&before, "demo-older-copy\n").unwrap();
        let short = "항목 2개를 이 장비(demo-mac)의 것으로 정했습니다. 다음에 저장할 때 설정 파일에 장비 이름이 적힙니다";
        assert_eq!(Config::load(&path).unwrap().notices, [short]);

        std::fs::remove_file(&before).unwrap();
        std::fs::write(&path, format!("config_version = 1\n{PARTLY_DECIDED}")).unwrap();
        assert_eq!(Config::load(&path).unwrap().notices, [short]);
    }

    // 이 장비가 없으면(표시 없음, 등록하지 않은 장비를 가리키는 표시) 장비를 적지 않은 항목은 장비가 정해지지 않은 채
    // 남고, 이 장비의 것으로 정했다는 안내도 없습니다.
    #[test]
    fn without_this_device_items_stay_undecided_without_a_notice() {
        let (_dir, _home, path) = config_in_home(PARTLY_DECIDED);
        let undecided = [Some("demo-server"), None, None];
        let cfg = Config::load(&path).unwrap();
        let devices: Vec<Option<&str>> = cfg.items.iter().map(|i| i.device.as_deref()).collect();
        assert_eq!(devices, undecided);
        assert!(cfg.notices.is_empty(), "{:?}", cfg.notices);

        crate::devices::write_marker(&path, "demo-gone").unwrap();
        let cfg = Config::load(&path).unwrap();
        let devices: Vec<Option<&str>> = cfg.items.iter().map(|i| i.device.as_deref()).collect();
        assert_eq!(devices, undecided);
        assert_eq!(
            cfg.notices,
            [
                "이 장비 표시가 등록하지 않은 장비를 가리킵니다: demo-gone. `system-ops device this <이름>`으로 다시 정하세요"
            ]
        );
    }
}
