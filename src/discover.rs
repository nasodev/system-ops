// 폴더(root) 바로 아래에서 프로젝트 폴더를 찾습니다. (추천이 씁니다)
// 심볼릭 링크, 숨김(`.`), 밑줄(`_`) 이름은 뺍니다. 사용자가 숨긴 후보는 추천 쪽이 표시합니다.

use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow};

// 찾은 프로젝트 폴더 하나입니다.
// derive: Debug(출력), Clone(복사), PartialEq(== 비교)를 자동으로 만들어 줍니다.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectDir {
    pub name: String,
    pub abs_path: PathBuf,
}

// root 바로 아래의 프로젝트 폴더를 이름의 바이트 순서로 돌려줍니다.
// `?`: 오류가 나면 그 자리에서 함수를 빠져나가 오류를 돌려줍니다.
pub fn discover_projects(root: &Path) -> anyhow::Result<Vec<ProjectDir>> {
    if !root.is_dir() {
        return Err(anyhow!("폴더를 찾을 수 없습니다: {}", root.display()));
    }
    let entries = std::fs::read_dir(root)
        .with_context(|| format!("폴더를 읽을 수 없습니다: {}", root.display()))?;

    let mut projects = Vec::new();
    for entry in entries {
        // let-else: 조건이 맞지 않으면 else 쪽에서 끝냅니다. continue는 다음 항목으로 넘어갑니다.
        let Ok(entry) = entry else { continue };
        // to_str()은 UTF-8 이름일 때만 Some을 줍니다. 아니면 이 항목은 건너뜁니다.
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name.starts_with('.') || name.starts_with('_') {
            continue;
        }
        // symlink_metadata는 링크 자체의 정보를 봅니다. 링크는 디렉터리로 치지 않습니다.
        let Ok(meta) = entry.path().symlink_metadata() else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        projects.push(ProjectDir {
            abs_path: entry.path(),
            name,
        });
    }

    // sort_by: 두 값을 비교하는 함수를 넘겨 정렬합니다. as_bytes()로 바이트 순서를 씁니다.
    projects.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
    Ok(projects)
}

// (테스트) 숨김·밑줄·제외·심볼릭 링크를 걸러 내고 이름 순서로 정렬하는지 봅니다.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_visible_directories_sorted() {
        let t = tempfile::tempdir().unwrap();
        for d in ["b", "a", ".hidden", "_backup", "무제 폴더", "with space"] {
            std::fs::create_dir(t.path().join(d)).unwrap();
        }
        std::fs::write(t.path().join("notes.zip"), b"x").unwrap();
        let got = discover_projects(t.path()).unwrap();
        let names: Vec<&str> = got.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "with space", "무제 폴더"]);
        assert_eq!(got[0].abs_path, t.path().join("a"));
    }

    #[test]
    fn skips_symlinks() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("real")).unwrap();
        std::os::unix::fs::symlink(t.path().join("real"), t.path().join("link")).unwrap();
        let names: Vec<String> = discover_projects(t.path())
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["real"]);
    }

    #[test]
    fn missing_root_is_an_error_with_korean_message() {
        let err = discover_projects(Path::new("/nonexistent-system-ops-root")).unwrap_err();
        assert!(err.to_string().contains("폴더를 찾을 수 없습니다"));
    }
}
