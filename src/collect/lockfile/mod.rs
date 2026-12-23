// lock 파일에서 설치된 패키지 목록을 읽습니다. (읽기 전용)
// 파일 이름으로 파서를 고르고, 비공개 패키지 표시와 중복 제거까지 여기서 합니다.

mod js;
mod other;
pub(crate) use other::is_usable_version;

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::Path;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::collect::source::Source;

// 패키지가 속한 생태계입니다. JSON 이름은 OSV가 쓰는 이름 그대로입니다.
// Copy: 작은 enum이라 값을 복사해서 넘깁니다. Hash: HashSet·HashMap의 키로 쓸 수 있게 합니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum Ecosystem {
    // #[serde(rename = "...")]: JSON에서 쓸 이름을 직접 정합니다.
    #[serde(rename = "npm")]
    Npm,
    #[serde(rename = "PyPI")]
    PyPI,
    #[serde(rename = "Packagist")]
    Packagist,
    #[serde(rename = "Go")]
    Go,
    #[serde(rename = "crates.io")]
    CratesIo,
}

impl Ecosystem {
    // OSV 조회에 보내는 생태계 이름입니다.
    pub fn osv_name(self) -> &'static str {
        match self {
            Ecosystem::Npm => "npm",
            Ecosystem::PyPI => "PyPI",
            Ecosystem::Packagist => "Packagist",
            Ecosystem::Go => "Go",
            Ecosystem::CratesIo => "crates.io",
        }
    }
}

// lock 파일에 적힌 패키지 하나입니다.
// source는 읽은 lock 파일의 프로젝트 기준 상대 경로입니다. (받아온 주소는 토큰이 있을 수 있어 담지 않습니다)
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    pub ecosystem: Ecosystem,
    pub name: String,
    pub version: String,
    pub source: String,
    pub private: bool,
}

// 같은 패키지인지 가르는 열쇠입니다. (생태계, 이름, 버전)
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PackageKey {
    pub ecosystem: Ecosystem,
    pub name: String,
    pub version: String,
}

impl Package {
    pub fn key(&self) -> PackageKey {
        PackageKey {
            ecosystem: self.ecosystem,
            name: self.name.clone(),
            version: self.version.clone(),
        }
    }
}

// 이보다 큰 lock 파일은 읽지 않습니다(20 MiB).
const MAX_LOCKFILE_BYTES: u64 = 20 * 1024 * 1024;
// 레지스트리 설정 파일(.npmrc·.yarnrc.yml)은 앞의 이만큼만 읽습니다(64 KiB).
const MAX_CONFIG_BYTES: u64 = 64 * 1024;

// lockfiles(프로젝트 기준 상대 경로)를 source에서 읽어 패키지 목록을 돌려줍니다.
// 읽을 수 없거나 너무 큰 파일, 아직 모르는 형식은 조용히 건너뜁니다.
// work_dir은 이 장비의 프로젝트 폴더입니다. source가 커밋이면 레지스트리 설정을 그 폴더에서도 읽습니다.
// home은 사용자 홈 폴더입니다. 그 아래 `.npmrc`도 비공개 scope를 정할 수 있어서 함께 읽습니다.
// (인자로 받으므로 테스트에서 진짜 홈 폴더를 읽지 않습니다)
pub fn parse_lockfiles(
    source: &Source,
    work_dir: &Path,
    lockfiles: &[String],
    private_patterns: &[String],
    home: &Path,
) -> Vec<Package> {
    // 설정한 패턴에 더해, 레지스트리 설정 파일이 따로 정한 npm scope도 비공개 패턴으로 씁니다.
    let mut patterns: Vec<String> = private_patterns.to_vec();
    patterns.extend(registry_scope_patterns(source, work_dir, lockfiles, home));
    let mut all: Vec<Package> = Vec::new();
    // 이미 담은 패키지의 열쇠와 `all` 안의 위치입니다.
    // 같은 (생태계, 이름, 버전)은 처음 것만 남기되, 하나라도 비공개면 비공개로 둡니다.
    let mut index: HashMap<PackageKey, usize> = HashMap::new();
    for rel in lockfiles {
        // 파일 이름(마지막 구성 요소)으로 파서를 고릅니다. 아직 모르는 형식은 건너뜁니다.
        let file_name = rel.rsplit('/').next().unwrap_or(rel);
        // go.sum에는 버전 목록이 없어서 같은 폴더의 go.mod를 대신 읽습니다.
        // 그래서 실제로 읽는 파일(read_rel)을 따로 두고, source에도 그 경로를 씁니다.
        let mut read_rel = rel.clone();
        let parser: fn(&str, &str) -> Vec<Package> = match file_name {
            "package-lock.json" => js::parse_package_lock,
            "pnpm-lock.yaml" => js::parse_pnpm_lock,
            "yarn.lock" => js::parse_yarn_lock,
            "poetry.lock" => other::parse_poetry_lock,
            "uv.lock" => other::parse_uv_lock,
            "Pipfile.lock" => other::parse_pipfile_lock,
            "requirements.txt" => other::parse_requirements,
            "composer.lock" => other::parse_composer_lock,
            "Cargo.lock" => other::parse_cargo_lock,
            "go.sum" => {
                read_rel = sibling_go_mod(rel);
                other::parse_go_mod
            }
            _ => continue,
        };
        let Some(text) = source.read(&read_rel, MAX_LOCKFILE_BYTES) else {
            continue;
        };
        for mut package in parser(&text, &read_rel) {
            // 파서가 비공개로 본 것에 더해, 이름이 설정한 패턴으로 시작해도 비공개입니다.
            if matches_private_pattern(&package.name, &patterns) {
                package.private = true;
            }
            // entry: 열쇠가 이미 있으면 그 위치를, 없으면 새로 담을 위치를 알려 줍니다.
            match index.entry(package.key()) {
                Entry::Occupied(found) => {
                    all[*found.get()].private |= package.private;
                }
                Entry::Vacant(slot) => {
                    slot.insert(all.len());
                    all.push(package);
                }
            }
        }
    }
    all
}

// 사용자 홈의 `~/.npmrc`에서 레지스트리를 따로 정한 npm scope를 `@scope/` 패턴으로 모읍니다. 읽지 못하면 빈 목록입니다.
// lock 파일의 패키지(registry_scope_patterns)와 프로그램의 npm 읽는 곳(점검)이 같은 기준으로 비공개를 정하려고 함께 씁니다.
// 앞의 64 KiB까지만 읽고, 열쇠(scope 이름)만 꺼냅니다.
pub fn home_registry_scopes(home: &Path) -> Vec<String> {
    Source::Folder(home.to_path_buf())
        .read_head(".npmrc", MAX_CONFIG_BYTES)
        .map(|text| js::npmrc_scopes(&text))
        .unwrap_or_default()
}

// lock 파일과 같은 폴더의 `.npmrc`·`.yarnrc.yml`과 사용자 홈의 `~/.npmrc`에서
// 레지스트리를 따로 정한 npm scope를 `@scope/` 패턴으로 모읍니다.
// source가 커밋이면 같은 자리의 work_dir 아래 파일도 읽어 합칩니다. 이 설정 파일들은 보통 커밋하지 않아서,
// 커밋만 읽으면 비공개 scope를 놓치고 그 이름이 공개 조회로 나갑니다. 폴더면 source 한 곳만 읽습니다.
// source가 커밋이면 lock 파일 옆만이 아니라, 커밋과 work_dir의 두 단계 안에 있는 설정 파일도 모두 읽어 합칩니다.
// 작업 가지가 폴더를 옮겨 기준 가지와 배치가 달라도 작업 폴더의 설정이 비공개 scope를 정하게 합니다. (더 많이 가릴 뿐입니다)
// work_dir을 훑지 못하면(없거나 읽을 수 없으면) 그 목록만 건너뜁니다. 읽기를 실패로 만들지 않습니다.
// 레지스트리 설정 파일은 앞의 64 KiB까지만 읽습니다.
// 이 파일들에는 토큰이 있을 수 있어서, 열쇠(scope 이름)만 꺼내고 값은 남기지 않습니다.
fn registry_scope_patterns(
    source: &Source,
    work_dir: &Path,
    lockfiles: &[String],
    home: &Path,
) -> Vec<String> {
    let mut found: Vec<String> = home_registry_scopes(home);
    let work = Source::Folder(work_dir.to_path_buf());
    let places: Vec<&Source> = match source {
        Source::Folder(_) => vec![source],
        Source::Tree(_) => vec![source, &work],
    };
    // 같은 폴더를 두 번 읽지 않도록 lock 파일이 있는 폴더를 먼저 모읍니다. ("" = 프로젝트 폴더)
    let mut dirs: Vec<&str> = Vec::new();
    for rel in lockfiles {
        let dir = rel.rsplit_once('/').map_or("", |(dir, _)| dir);
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    for dir in dirs {
        // 그 폴더 안의 설정 파일 경로입니다. (프로젝트 기준)
        let config = |name: &str| {
            if dir.is_empty() {
                name.to_string()
            } else {
                format!("{dir}/{name}")
            }
        };
        for place in &places {
            if let Some(text) = place.read_head(&config(".npmrc"), MAX_CONFIG_BYTES) {
                found.extend(js::npmrc_scopes(&text));
            }
            if let Some(text) = place.read_head(&config(".yarnrc.yml"), MAX_CONFIG_BYTES) {
                found.extend(js::yarnrc_scopes(&text));
            }
        }
    }
    // 커밋을 읽을 때만, 두 곳의 목록에 있는 설정 파일을 모두 읽습니다. 목록을 읽지 못한 곳은 건너뜁니다.
    if let Source::Tree(_) = source {
        for place in &places {
            let Ok(files) = place.files() else {
                continue;
            };
            for file in files {
                let parse: fn(&str) -> Vec<String> = match file.name.as_str() {
                    ".npmrc" => js::npmrc_scopes,
                    ".yarnrc.yml" => js::yarnrc_scopes,
                    _ => continue,
                };
                if let Some(text) = place.read_head(&file.rel, MAX_CONFIG_BYTES) {
                    found.extend(parse(&text));
                }
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

// 받아온 주소가 공개 호스트(public_hosts)가 아니면 true입니다.
// http·https 주소만 공개일 수 있습니다. (스킴은 대소문자 무시)
// 호스트는 `://` 뒤부터 첫 `/`·`\`·`?`·`#` 앞까지에서 `user:pass@`와 `:port`를 떼어 대소문자 없이 비교합니다.
fn is_private_url(url: &str, public_hosts: &[&str]) -> bool {
    // `://`가 없으면(예: github:user/repo) 레지스트리 주소가 아니므로 비공개로 봅니다.
    let Some((scheme, after)) = url.split_once("://") else {
        return true;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return true;
    }
    // find에 글자 배열을 주면 그중 하나라도 처음 나오는 위치를 찾습니다.
    // `\`도 끊는 글자입니다. 브라우저식 주소 해석은 `\`를 `/`처럼 보기 때문입니다.
    let end = after.find(['/', '\\', '?', '#']).unwrap_or(after.len());
    let authority = &after[..end];
    // 사용자 정보는 마지막 `@` 앞까지입니다. (`registry.npmjs.org@evil.example`에 속지 않게 마지막 것을 씁니다)
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = host_port.split(':').next().unwrap_or("").to_lowercase();
    !public_hosts.contains(&host.as_str())
}

// "svc/go.sum" -> "svc/go.mod". 폴더가 없으면 "go.mod"입니다.
fn sibling_go_mod(go_sum: &str) -> String {
    match go_sum.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/go.mod"),
        None => "go.mod".to_string(),
    }
}

// 이름이 패턴 중 하나로 시작하면 true입니다. 대소문자는 가리지 않고(이름과 패턴을 모두 소문자로 바꿔 견줍니다),
// 빈 패턴은 무시합니다. 설정의 패턴이나 `.npmrc`의 범위, 읽는 곳의 이름을 다른 대소문자로 적어도 같은 이름으로 봅니다.
// lock 파일의 패키지와 프로그램의 npm 읽는 곳(rules::program)이 같은 규칙으로 봅니다.
pub(crate) fn matches_private_pattern(name: &str, patterns: &[String]) -> bool {
    let name = name.to_lowercase();
    patterns
        .iter()
        .any(|pattern| !pattern.is_empty() && name.starts_with(&pattern.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::source::TreeSource;

    // 부모 폴더를 만들고 파일을 씁니다.
    fn write(dir: &Path, rel: &str, body: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    fn pattern(p: &str) -> Vec<String> {
        vec![p.to_string()]
    }

    // 진짜 홈 폴더의 ~/.npmrc를 읽지 않도록, 없는 폴더를 홈으로 줍니다.
    fn no_home() -> &'static Path {
        Path::new("/nonexistent/fake-home")
    }

    fn folder(dir: &Path) -> Source {
        Source::Folder(dir.to_path_buf())
    }

    // 새 저장소를 만들고 파일들을 커밋한 뒤, 그 커밋을 저장소 뿌리에서 읽는 Source를 돌려줍니다.
    fn committed(dir: &Path, files: &[(&str, &str)]) -> Source {
        crate::testutil::git_cmd(dir, &["init", "-q"]);
        let commit = crate::testutil::commit_all(dir, files);
        Source::Tree(TreeSource {
            repo: dir.to_path_buf(),
            commit,
            prefix: String::new(),
        })
    }

    const LOCK_WITH_CORP: &str = r#"{
        "lockfileVersion": 3,
        "packages": {
            "": {"name": "demo"},
            "node_modules/react": {"version": "19.2.3", "resolved": "https://registry.npmjs.org/react/-/react-19.2.3.tgz"},
            "node_modules/@corp/ui": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/@corp/ui/-/ui-1.0.0.tgz"}
        }
    }"#;

    #[test]
    fn ecosystem_serializes_to_osv_names() {
        let all = [
            (Ecosystem::Npm, "npm"),
            (Ecosystem::PyPI, "PyPI"),
            (Ecosystem::Packagist, "Packagist"),
            (Ecosystem::Go, "Go"),
            (Ecosystem::CratesIo, "crates.io"),
        ];
        for (eco, name) in all {
            assert_eq!(eco.osv_name(), name);
            assert_eq!(serde_json::to_string(&eco).unwrap(), format!("\"{name}\""));
            let back: Ecosystem = serde_json::from_str(&format!("\"{name}\"")).unwrap();
            assert_eq!(back, eco);
        }
    }

    #[test]
    fn private_name_patterns_apply_after_parsing() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "package-lock.json", LOCK_WITH_CORP);
        let lockfiles = vec!["package-lock.json".to_string()];
        let pkgs = parse_lockfiles(
            &folder(dir.path()),
            dir.path(),
            &lockfiles,
            &pattern("@corp/"),
            no_home(),
        );
        let ui = pkgs.iter().find(|p| p.name == "@corp/ui").unwrap();
        let react = pkgs.iter().find(|p| p.name == "react").unwrap();
        assert!(ui.private);
        assert!(!react.private);
        // 패턴이 없으면 둘 다 공개입니다. (받아온 주소가 공개 레지스트리이므로)
        let pkgs = parse_lockfiles(&folder(dir.path()), dir.path(), &lockfiles, &[], no_home());
        assert!(pkgs.iter().all(|p| !p.private));
        // 빈 패턴은 모든 이름에 맞으므로 무시합니다.
        let pkgs = parse_lockfiles(
            &folder(dir.path()),
            dir.path(),
            &lockfiles,
            &["".to_string()],
            no_home(),
        );
        assert!(pkgs.iter().all(|p| !p.private));
        // 패턴은 이름 앞부분 일치이고 대소문자를 가리지 않습니다. 설정에 다른 대소문자로 적어도 같은 이름을 가립니다.
        let pkgs = parse_lockfiles(
            &folder(dir.path()),
            dir.path(),
            &lockfiles,
            &["".to_string(), "@CORP/".to_string()],
            no_home(),
        );
        let ui = pkgs.iter().find(|p| p.name == "@corp/ui").unwrap();
        let react = pkgs.iter().find(|p| p.name == "react").unwrap();
        assert!(ui.private);
        assert!(!react.private);
    }

    // 비공개 이름 패턴은 대소문자를 가리지 않고 이름의 앞부분과 견줍니다.
    // (lock 파일의 패키지와 프로그램의 npm 읽는 곳이 함께 쓰는 규칙입니다)
    #[test]
    fn private_patterns_ignore_letter_case() {
        assert!(matches_private_pattern("@Demo/cli", &pattern("@demo/")));
        assert!(matches_private_pattern("@demo/cli", &pattern("@Demo/")));
        assert!(matches_private_pattern("@DEMO/Cli", &pattern("@dEmO/c")));
        assert!(matches_private_pattern("@demo/cli", &pattern("@demo/")));
        assert!(matches_private_pattern(
            "@demo/cli",
            &["@other/".to_string(), "@DEMO/".to_string()]
        ));
        // 맞지 않는 이름은 대소문자를 맞춰도 맞지 않습니다. 빈 패턴은 무시합니다.
        assert!(!matches_private_pattern("@demos/cli", &pattern("@Demo/")));
        assert!(!matches_private_pattern("demo/cli", &pattern("@demo/")));
        assert!(!matches_private_pattern("x@Demo/cli", &pattern("@demo/")));
        assert!(!matches_private_pattern("@Demo/cli", &pattern("")));
        assert!(!matches_private_pattern("@Demo/cli", &[]));
    }

    #[test]
    fn huge_lockfile_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        // 21 MiB짜리 희소 파일입니다. (유효한 JSON이어도 크기 때문에 읽지 않아야 합니다)
        let path = dir.path().join("package-lock.json");
        std::fs::write(&path, LOCK_WITH_CORP).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(21 * 1024 * 1024).unwrap();
        let pkgs = parse_lockfiles(
            &folder(dir.path()),
            dir.path(),
            &["package-lock.json".to_string()],
            &[],
            no_home(),
        );
        assert!(pkgs.is_empty());
    }

    #[test]
    fn duplicate_packages_are_kept_once() {
        let dir = tempfile::tempdir().unwrap();
        let nested = r#"{
            "lockfileVersion": 3,
            "packages": {
                "node_modules/ms": {"version": "2.1.3", "resolved": "https://registry.npmjs.org/ms/-/ms-2.1.3.tgz"},
                "node_modules/a/node_modules/ms": {"version": "2.1.3", "resolved": "https://registry.npmjs.org/ms/-/ms-2.1.3.tgz"},
                "node_modules/b/node_modules/ms": {"version": "2.0.0", "resolved": "https://registry.npmjs.org/ms/-/ms-2.0.0.tgz"}
            }
        }"#;
        write(dir.path(), "package-lock.json", nested);
        write(dir.path(), "web/package-lock.json", nested);
        let lockfiles = vec![
            "package-lock.json".to_string(),
            "web/package-lock.json".to_string(),
        ];
        let pkgs = parse_lockfiles(&folder(dir.path()), dir.path(), &lockfiles, &[], no_home());
        let found: Vec<(&str, &str, &str)> = pkgs
            .iter()
            .map(|p| (p.name.as_str(), p.version.as_str(), p.source.as_str()))
            .collect();
        // 처음 것만 남으므로 source는 첫 lock 파일입니다.
        assert_eq!(
            found,
            vec![
                ("ms", "2.1.3", "package-lock.json"),
                ("ms", "2.0.0", "package-lock.json"),
            ]
        );
    }

    #[test]
    fn private_flag_survives_dedup() {
        let dir = tempfile::tempdir().unwrap();
        let public_copy = r#"{"lockfileVersion": 3, "packages": {
            "node_modules/lib": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/lib/-/lib-1.0.0.tgz"}}}"#;
        let private_copy = r#"{"lockfileVersion": 3, "packages": {
            "node_modules/lib": {"version": "1.0.0", "resolved": "https://npm.corp.example/lib/-/lib-1.0.0.tgz"}}}"#;
        write(dir.path(), "a/package-lock.json", public_copy);
        write(dir.path(), "b/package-lock.json", private_copy);
        let lockfiles = vec![
            "a/package-lock.json".to_string(),
            "b/package-lock.json".to_string(),
        ];
        let pkgs = parse_lockfiles(&folder(dir.path()), dir.path(), &lockfiles, &[], no_home());
        // 첫 항목과 그 source를 남기고 private만 합칩니다.
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].source, "a/package-lock.json");
        assert!(pkgs[0].private);
        // 순서를 바꿔도 같습니다.
        let reversed = vec![lockfiles[1].clone(), lockfiles[0].clone()];
        let pkgs = parse_lockfiles(&folder(dir.path()), dir.path(), &reversed, &[], no_home());
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].source, "b/package-lock.json");
        assert!(pkgs[0].private);
    }

    #[test]
    fn unreadable_or_unknown_lockfiles_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "package-lock.json", LOCK_WITH_CORP);
        let lockfiles = vec![
            "missing/package-lock.json".to_string(),
            "composer.lock".to_string(),
            "package-lock.json".to_string(),
        ];
        let pkgs = parse_lockfiles(&folder(dir.path()), dir.path(), &lockfiles, &[], no_home());
        assert_eq!(pkgs.len(), 2);
    }

    #[test]
    fn go_sum_reads_sibling_go_mod() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "svc/go.mod",
            "module example.com/svc\n\nrequire golang.org/x/net v0.30.0\n",
        );
        write(
            dir.path(),
            "svc/go.sum",
            "golang.org/x/net v0.30.0 h1:abc=\n",
        );
        // go.mod가 없는 go.sum은 건너뜁니다.
        write(dir.path(), "other/go.sum", "example.com/x v1.0.0 h1:abc=\n");
        write(
            dir.path(),
            "root/go.mod",
            "module example.com/root\nrequire example.com/r v1.1.0\n",
        );
        write(
            dir.path(),
            "go.mod",
            "module example.com/top\nrequire example.com/t v1.2.0\n",
        );
        let lockfiles = vec![
            "svc/go.sum".to_string(),
            "other/go.sum".to_string(),
            "go.sum".to_string(),
        ];
        let pkgs = parse_lockfiles(&folder(dir.path()), dir.path(), &lockfiles, &[], no_home());
        let found: Vec<(&str, &str, &str)> = pkgs
            .iter()
            .map(|p| (p.name.as_str(), p.version.as_str(), p.source.as_str()))
            .collect();
        assert_eq!(
            found,
            vec![
                ("golang.org/x/net", "0.30.0", "svc/go.mod"),
                ("example.com/t", "1.2.0", "go.mod"),
            ]
        );
        assert!(pkgs.iter().all(|p| p.ecosystem == Ecosystem::Go));
    }

    #[test]
    fn dispatches_python_php_rust_files_by_name() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "requirements.txt", "fastapi==0.115.6\n");
        write(
            dir.path(),
            "api/poetry.lock",
            "[[package]]\nname = \"httpx\"\nversion = \"0.28.1\"\n",
        );
        write(
            dir.path(),
            "web/composer.lock",
            r#"{"packages":[{"name":"a/b","version":"v1.0.0","notification-url":"https://packagist.org/downloads/"}]}"#,
        );
        write(
            dir.path(),
            "Cargo.lock",
            "[[package]]\nname = \"serde\"\nversion = \"1.0.217\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n",
        );
        let lockfiles = vec![
            "Cargo.lock".to_string(),
            "api/poetry.lock".to_string(),
            "requirements.txt".to_string(),
            "web/composer.lock".to_string(),
        ];
        let pkgs = parse_lockfiles(
            &folder(dir.path()),
            dir.path(),
            &lockfiles,
            &pattern("a/"),
            no_home(),
        );
        let found: Vec<(&str, &str, bool)> = pkgs
            .iter()
            .map(|p| (p.name.as_str(), p.version.as_str(), p.private))
            .collect();
        // 이름 패턴은 다른 생태계 패키지에도 똑같이 적용됩니다.
        assert_eq!(
            found,
            vec![
                ("serde", "1.0.217", false),
                ("httpx", "0.28.1", false),
                ("fastapi", "0.115.6", false),
                ("a/b", "1.0.0", true),
            ]
        );
    }

    // 공개 레지스트리 주소로 받은 @corp/ui·@inhouse/lib·react가 든 lock 파일입니다.
    // (사내 레지스트리가 공개 레지스트리를 거쳐 주소만으로는 비공개인지 알 수 없는 경우)
    const LOCK_WITH_SCOPES: &str = r#"{
        "lockfileVersion": 3,
        "packages": {
            "node_modules/@corp/ui": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/@corp/ui/-/ui-1.0.0.tgz"},
            "node_modules/@inhouse/lib": {"version": "2.0.0", "resolved": "https://registry.npmjs.org/@inhouse/lib/-/lib-2.0.0.tgz"},
            "node_modules/react": {"version": "19.2.3", "resolved": "https://registry.npmjs.org/react/-/react-19.2.3.tgz"}
        }
    }"#;

    // 이름별 비공개 여부입니다.
    fn private_by_name(pkgs: &[Package]) -> Vec<(&str, bool)> {
        pkgs.iter().map(|p| (p.name.as_str(), p.private)).collect()
    }

    #[test]
    fn npmrc_scoped_registry_marks_scope_private() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let home = dir.path().join("home");
        write(&project, "web/package-lock.json", LOCK_WITH_SCOPES);
        // lock 파일과 같은 폴더의 .npmrc입니다. 공백과 주석 줄도 섞었습니다.
        write(
            &project,
            "web/.npmrc",
            "; 사내 레지스트리\n@corp:registry=https://npm.corp.example/\nsave-exact=true\n",
        );
        let lockfiles = vec!["web/package-lock.json".to_string()];
        let pkgs = parse_lockfiles(&folder(&project), &project, &lockfiles, &[], &home);
        assert_eq!(
            private_by_name(&pkgs),
            vec![
                ("@corp/ui", true),
                ("@inhouse/lib", false),
                ("react", false)
            ]
        );
        // 사용자 홈의 ~/.npmrc도 읽습니다. `=` 앞뒤 공백이 있어도 됩니다.
        write(
            &home,
            ".npmrc",
            "@inhouse:registry = https://npm.corp.example/\n",
        );
        let pkgs = parse_lockfiles(&folder(&project), &project, &lockfiles, &[], &home);
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", true), ("@inhouse/lib", true), ("react", false)]
        );
        // 다른 폴더의 .npmrc는 읽지 않습니다.
        let other = dir.path().join("other");
        write(&other, "package-lock.json", LOCK_WITH_SCOPES);
        write(
            &other,
            "nested/.npmrc",
            "@corp:registry=https://npm.corp.example/\n",
        );
        let pkgs = parse_lockfiles(
            &folder(&other),
            &other,
            &["package-lock.json".to_string()],
            &[],
            no_home(),
        );
        assert!(pkgs.iter().all(|p| !p.private), "{pkgs:?}");
        // 64 KiB 뒤에 적힌 줄은 읽지 않습니다.
        let padded = format!(
            "{}\n@corp:registry=https://npm.corp.example/\n",
            "#".repeat(64 * 1024)
        );
        write(&other, ".npmrc", &padded);
        let pkgs = parse_lockfiles(
            &folder(&other),
            &other,
            &["package-lock.json".to_string()],
            &[],
            no_home(),
        );
        assert!(pkgs.iter().all(|p| !p.private), "{pkgs:?}");
    }

    #[test]
    fn yarnrc_npm_scopes_mark_scope_private() {
        let dir = tempfile::tempdir().unwrap();
        // yarn berry는 resolution에 `@npm:`이 있으면 공개로 읽힙니다. scope 설정이 이를 비공개로 바꿉니다.
        let yarn_lock = r#"__metadata:
  version: 8

"@corp/ui@npm:^1.0.0":
  version: 1.0.0
  resolution: "@corp/ui@npm:1.0.0"

"@inhouse/lib@npm:^2.0.0":
  version: 2.0.0
  resolution: "@inhouse/lib@npm:2.0.0"

"react@npm:^19.2.3":
  version: 19.2.3
  resolution: "react@npm:19.2.3"
"#;
        write(dir.path(), "yarn.lock", yarn_lock);
        // npmScopes 바로 아래(들여쓰기 2칸) 열쇠만 scope입니다. 더 깊은 열쇠나 다른 블록의 열쇠는 아닙니다.
        write(
            dir.path(),
            ".yarnrc.yml",
            "nodeLinker: node-modules\n\
             npmScopes:\n  corp:\n    npmRegistryServer: \"https://npm.corp.example\"\n\
             \x20 \"inhouse\":\n    npmAlwaysAuth: true\n\
             packageExtensions:\n  react:\n    dependencies: {}\n",
        );
        let pkgs = parse_lockfiles(
            &folder(dir.path()),
            dir.path(),
            &["yarn.lock".to_string()],
            &[],
            no_home(),
        );
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", true), ("@inhouse/lib", true), ("react", false)]
        );
    }

    #[test]
    fn auth_token_values_are_never_kept() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        write(dir.path(), "package-lock.json", LOCK_WITH_SCOPES);
        write(
            dir.path(),
            ".npmrc",
            "@corp:registry=https://npm.corp.example/\n\
             //npm.corp.example/:_authToken=tok3n-npmrc-secret\n\
             @corp:_authToken=tok3n-scoped-secret\n\
             _authToken=tok3n-bare-secret\n",
        );
        write(
            dir.path(),
            ".yarnrc.yml",
            "npmScopes:\n  corp:\n    npmAuthToken: \"tok3n-yarn-secret\"\n",
        );
        write(
            &home,
            ".npmrc",
            "//npm.corp.example/:_authToken=tok3n-home-secret\n",
        );
        let lockfiles = vec!["package-lock.json".to_string()];
        // 값은 버리고 scope 열쇠만 남습니다.
        let patterns = registry_scope_patterns(&folder(dir.path()), dir.path(), &lockfiles, &home);
        assert_eq!(patterns, vec!["@corp/".to_string()]);
        let dump = format!("{patterns:?}");
        assert!(!dump.contains("tok3n"), "{dump}");
        assert!(!dump.contains("npm.corp.example"), "{dump}");
        // 패키지 목록에도 남지 않습니다.
        let pkgs = parse_lockfiles(&folder(dir.path()), dir.path(), &lockfiles, &[], &home);
        let dump = format!("{pkgs:?}");
        assert!(!dump.contains("tok3n"), "{dump}");
        assert!(!dump.contains("npm.corp.example"), "{dump}");
    }

    #[test]
    fn packages_are_the_same_from_a_folder_and_from_its_commit() {
        let dir = tempfile::tempdir().unwrap();
        let tree = committed(
            dir.path(),
            &[
                ("package-lock.json", LOCK_WITH_CORP),
                ("requirements.txt", "fastapi==0.115.6\n"),
            ],
        );
        let lockfiles = vec![
            "package-lock.json".to_string(),
            "requirements.txt".to_string(),
        ];
        let from_folder = parse_lockfiles(
            &folder(dir.path()),
            dir.path(),
            &lockfiles,
            &pattern("@corp/"),
            no_home(),
        );
        let from_commit =
            parse_lockfiles(&tree, dir.path(), &lockfiles, &pattern("@corp/"), no_home());
        assert_eq!(from_folder, from_commit);
        // 둘 다 비어서 같은 것이 아닙니다.
        assert_eq!(
            private_by_name(&from_commit),
            vec![("@corp/ui", true), ("react", false), ("fastapi", false)]
        );
    }

    // 공개 레지스트리 주소로 받은 @corp/ui와 left-pad가 든 lock 파일입니다.
    const LOCK_CORP_AND_LEFT_PAD: &str = r#"{
        "lockfileVersion": 3,
        "packages": {
            "node_modules/@corp/ui": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/@corp/ui/-/ui-1.0.0.tgz"},
            "node_modules/left-pad": {"version": "1.3.0", "resolved": "https://registry.npmjs.org/left-pad/-/left-pad-1.3.0.tgz"}
        }
    }"#;

    #[test]
    fn registry_settings_in_the_working_folder_hide_private_scopes_when_reading_a_commit() {
        let dir = tempfile::tempdir().unwrap();
        let tree = committed(dir.path(), &[("package-lock.json", LOCK_CORP_AND_LEFT_PAD)]);
        // 커밋 뒤에 작업 폴더에만 둔 설정입니다. (추적하지 않음)
        write(
            dir.path(),
            ".npmrc",
            "@corp:registry=https://npm.corp.example/\n",
        );
        let lockfiles = vec!["package-lock.json".to_string()];
        let pkgs = parse_lockfiles(&tree, dir.path(), &lockfiles, &[], no_home());
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", true), ("left-pad", false)]
        );
        // 작업 폴더에 그 설정이 없으면 비공개로 볼 근거가 없습니다. (위 결과가 작업 폴더의 .npmrc 덕분입니다)
        let elsewhere = tempfile::tempdir().unwrap();
        let pkgs = parse_lockfiles(&tree, elsewhere.path(), &lockfiles, &[], no_home());
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", false), ("left-pad", false)]
        );
    }

    #[test]
    fn registry_settings_committed_on_the_base_count_too() {
        let dir = tempfile::tempdir().unwrap();
        let tree = committed(
            dir.path(),
            &[
                ("package-lock.json", LOCK_CORP_AND_LEFT_PAD),
                (".npmrc", "@corp:registry=https://npm.corp.example/\n"),
            ],
        );
        // 작업 폴더에서는 그 설정 파일을 지웠습니다.
        std::fs::remove_file(dir.path().join(".npmrc")).unwrap();
        let lockfiles = vec!["package-lock.json".to_string()];
        let pkgs = parse_lockfiles(&tree, dir.path(), &lockfiles, &[], no_home());
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", true), ("left-pad", false)]
        );
    }

    #[test]
    fn registry_settings_next_to_a_nested_lockfile_are_read_from_both_places() {
        let dir = tempfile::tempdir().unwrap();
        // 커밋의 web/.npmrc는 @inhouse를 정합니다.
        let tree = committed(
            dir.path(),
            &[
                ("web/package-lock.json", LOCK_WITH_SCOPES),
                (
                    "web/.npmrc",
                    "@inhouse:registry=https://npm.corp.example/\n",
                ),
            ],
        );
        // 작업 폴더에만 둔 web/.yarnrc.yml은 corp를 정합니다. (추적하지 않음)
        write(
            dir.path(),
            "web/.yarnrc.yml",
            "npmScopes:\n  corp:\n    npmRegistryServer: \"https://npm.corp.example\"\n",
        );
        let lockfiles = vec!["web/package-lock.json".to_string()];
        let pkgs = parse_lockfiles(&tree, dir.path(), &lockfiles, &[], no_home());
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", true), ("@inhouse/lib", true), ("react", false)]
        );
    }

    // 공개 레지스트리에서 받은 @corp/ui와 left-pad가 든 pnpm-lock.yaml입니다. (tarball 주소가 없으면 공개로 읽힙니다)
    const PNPM_CORP_AND_LEFT_PAD: &str = "\
lockfileVersion: '9.0'

packages:

  '@corp/ui@1.0.0':
    resolution: {integrity: sha512-demo}

  left-pad@1.3.0:
    resolution: {integrity: sha512-demo}
";

    // 같은 커밋을 저장소의 하위 폴더 prefix에서 읽는 Source입니다.
    fn at_prefix(source: Source, prefix: &str) -> Source {
        let Source::Tree(tree) = source else {
            panic!("커밋이 아닙니다: {source:?}");
        };
        Source::Tree(TreeSource {
            prefix: prefix.to_string(),
            ..tree
        })
    }

    #[test]
    fn working_folder_settings_count_where_the_base_has_no_lockfile() {
        let dir = tempfile::tempdir().unwrap();
        let tree = committed(
            dir.path(),
            &[("web/pnpm-lock.yaml", PNPM_CORP_AND_LEFT_PAD)],
        );
        // 작업 가지에서 web을 frontend로 옮겼습니다. 작업 폴더에는 web이 없고, 추적하지 않는 frontend/.npmrc만 있습니다.
        std::fs::remove_dir_all(dir.path().join("web")).unwrap();
        write(
            dir.path(),
            "frontend/.npmrc",
            "@corp:registry=https://npm.corp.example/\n",
        );
        let lockfiles = vec!["web/pnpm-lock.yaml".to_string()];
        let pkgs = parse_lockfiles(&tree, dir.path(), &lockfiles, &[], no_home());
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", true), ("left-pad", false)]
        );
    }

    #[test]
    fn committed_settings_count_in_a_folder_without_a_lockfile() {
        let dir = tempfile::tempdir().unwrap();
        // 설정은 커밋의 뿌리에, lock 파일은 web/에 있습니다.
        let tree = committed(
            dir.path(),
            &[
                ("web/pnpm-lock.yaml", PNPM_CORP_AND_LEFT_PAD),
                (
                    ".yarnrc.yml",
                    "npmScopes:\n  corp:\n    npmRegistryServer: \"https://npm.corp.example\"\n",
                ),
            ],
        );
        // 작업 폴더에서는 그 설정을 지웠습니다. 커밋에만 있습니다.
        std::fs::remove_file(dir.path().join(".yarnrc.yml")).unwrap();
        let lockfiles = vec!["web/pnpm-lock.yaml".to_string()];
        let pkgs = parse_lockfiles(&tree, dir.path(), &lockfiles, &[], no_home());
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", true), ("left-pad", false)]
        );
        // 작업 폴더가 없어도(훑을 수 없어도) 읽기는 그대로 되고, 커밋의 설정은 씁니다.
        let missing = dir.path().join("no-such-folder");
        let pkgs = parse_lockfiles(&tree, &missing, &lockfiles, &[], no_home());
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", true), ("left-pad", false)]
        );
    }

    #[test]
    fn a_sub_folder_project_reads_settings_from_its_working_sub_folder() {
        let dir = tempfile::tempdir().unwrap();
        let tree = at_prefix(
            committed(
                dir.path(),
                &[("apps/web/pnpm-lock.yaml", PNPM_CORP_AND_LEFT_PAD)],
            ),
            "apps/web",
        );
        let web = dir.path().join("apps/web");
        let lockfiles = vec!["pnpm-lock.yaml".to_string()];
        // 설정이 어디에도 없으면 공개입니다.
        let pkgs = parse_lockfiles(&tree, &web, &lockfiles, &[], no_home());
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", false), ("left-pad", false)]
        );
        // 작업 폴더의 하위 폴더에만 둔 설정입니다. (추적하지 않음)
        write(&web, ".npmrc", "@corp:registry=https://npm.corp.example/\n");
        let pkgs = parse_lockfiles(&tree, &web, &lockfiles, &[], no_home());
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", true), ("left-pad", false)]
        );
    }

    #[test]
    fn a_sub_folder_project_reads_settings_committed_under_its_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let tree = at_prefix(
            committed(
                dir.path(),
                &[
                    ("apps/web/pnpm-lock.yaml", PNPM_CORP_AND_LEFT_PAD),
                    (
                        "apps/web/.npmrc",
                        "@corp:registry=https://npm.corp.example/\n",
                    ),
                ],
            ),
            "apps/web",
        );
        let web = dir.path().join("apps/web");
        // 작업 폴더에서는 그 설정을 지웠습니다. 커밋의 하위 폴더에만 있습니다.
        std::fs::remove_file(web.join(".npmrc")).unwrap();
        let lockfiles = vec!["pnpm-lock.yaml".to_string()];
        let pkgs = parse_lockfiles(&tree, &web, &lockfiles, &[], no_home());
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", true), ("left-pad", false)]
        );
    }

    #[test]
    fn a_home_npmrc_hides_private_scopes_when_reading_a_commit() {
        let dir = tempfile::tempdir().unwrap();
        let tree = at_prefix(
            committed(
                dir.path(),
                &[("apps/web/pnpm-lock.yaml", PNPM_CORP_AND_LEFT_PAD)],
            ),
            "apps/web",
        );
        let web = dir.path().join("apps/web");
        // 홈은 작업 폴더 밖에 둡니다. (안에 두면 작업 폴더를 훑을 때 읽혀 홈 덕분인지 알 수 없습니다)
        let home = tempfile::tempdir().unwrap();
        write(
            home.path(),
            ".npmrc",
            "@corp:registry=https://npm.corp.example/\n",
        );
        let lockfiles = vec!["pnpm-lock.yaml".to_string()];
        let pkgs = parse_lockfiles(&tree, &web, &lockfiles, &[], home.path());
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", true), ("left-pad", false)]
        );
        // 홈의 설정이 없으면 공개입니다. (위 결과가 홈의 .npmrc 덕분입니다)
        let pkgs = parse_lockfiles(&tree, &web, &lockfiles, &[], no_home());
        assert_eq!(
            private_by_name(&pkgs),
            vec![("@corp/ui", false), ("left-pad", false)]
        );
    }

    #[test]
    fn package_key_ignores_source_and_private() {
        let a = Package {
            ecosystem: Ecosystem::Npm,
            name: "react".into(),
            version: "19.2.3".into(),
            source: "a/package-lock.json".into(),
            private: false,
        };
        let b = Package {
            source: "b/package-lock.json".into(),
            private: true,
            ..a.clone()
        };
        assert_eq!(a.key(), b.key());
    }
}
