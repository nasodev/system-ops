// Python·PHP·Go·Rust lock 파일을 읽습니다.
// 받아온 주소(registry·git·notification-url)는 토큰이 들어 있을 수 있어서, 공개인지 판단만 하고 버립니다.
// 비공개 패키지의 버전은 lock 파일에 적힌 실제 버전을 쓰고, 버전이 없거나 주소처럼 보이면 "url"로 둡니다.

use std::collections::HashSet;

use serde_json::Value;

use super::{Ecosystem, Package, is_private_url};

// 공개 PyPI 호스트입니다.
const PYPI_HOSTS: [&str; 2] = ["pypi.org", "files.pythonhosted.org"];
// uv.lock의 공개 registry 주소입니다. (끝의 `/`는 있어도 없어도 됩니다)
const UV_PUBLIC_REGISTRY: &str = "https://pypi.org/simple";
// composer.lock의 공개 notification-url입니다. 글자 그대로 같아야 공개입니다.
const PACKAGIST_NOTIFICATION_URL: &str = "https://packagist.org/downloads/";
// Cargo.lock의 공개 source 두 가지입니다. 글자 그대로 같아야 공개입니다.
const CRATES_IO_SOURCES: [&str; 2] = [
    "registry+https://github.com/rust-lang/crates.io-index",
    "sparse+https://index.crates.io/",
];

fn package(
    ecosystem: Ecosystem,
    name: &str,
    version: &str,
    source: &str,
    private: bool,
) -> Package {
    Package {
        ecosystem,
        name: name.to_string(),
        version: version.to_string(),
        source: source.to_string(),
        private,
    }
}

// 버전처럼 생긴 글자만 통과시킵니다. 주소(`://`)나 경로, 공백이 섞인 값은 버전이 아닙니다.
pub(crate) fn is_usable_version(version: &str) -> bool {
    !version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_+!".contains(c))
}

// 담을 버전을 정합니다. 쓸 수 있는 버전이면 그대로, 아니면 비공개일 때만 "url"을 씁니다.
// 공개인데 버전이 없으면 None이라서 그 패키지는 건너뜁니다.
fn resolve_version(version: Option<&str>, private: bool) -> Option<String> {
    match version {
        Some(v) if is_usable_version(v) => Some(v.to_string()),
        _ if private => Some("url".to_string()),
        _ => None,
    }
}

// TOML lock 파일의 `[[package]]` 항목들을 돌려줍니다. 형식이 깨졌으면 빈 목록입니다.
fn toml_packages(text: &str) -> Vec<toml::Table> {
    // 쓰는 쪽에서 `?` 대신 let-else로 실패를 빈 목록으로 바꿉니다.
    let Ok(root) = toml::from_str::<toml::Table>(text) else {
        return Vec::new();
    };
    let Some(items) = root.get("package").and_then(toml::Value::as_array) else {
        return Vec::new();
    };
    // filter_map: 표(table)인 항목만 골라 복사합니다.
    items
        .iter()
        .filter_map(|item| item.as_table().cloned())
        .collect()
}

fn toml_str<'a>(table: &'a toml::Table, key: &str) -> Option<&'a str> {
    table.get(key).and_then(toml::Value::as_str)
}

// poetry.lock을 읽습니다. `[package.source]`의 url이 pypi.org가 아니면 비공개입니다.
pub fn parse_poetry_lock(text: &str, source: &str) -> Vec<Package> {
    let mut out = Vec::new();
    for entry in toml_packages(text) {
        let Some(name) = toml_str(&entry, "name") else {
            continue;
        };
        let origin = entry.get("source").and_then(toml::Value::as_table);
        let kind = origin.and_then(|o| toml_str(o, "type"));
        // 로컬 폴더·파일 의존성은 건너뜁니다.
        if matches!(kind, Some("directory" | "file")) {
            continue;
        }
        let url = origin.and_then(|o| toml_str(o, "url"));
        let private = match (kind, url) {
            // git·url 종류는 공개 레지스트리가 아닙니다.
            (Some("git" | "url"), _) => true,
            (_, Some(url)) => is_private_url(url, &PYPI_HOSTS),
            // source 표가 아예 없으면 기본 PyPI입니다.
            // 표는 있는데 url이 없으면(알 수 없는 종류) 어디서 받았는지 모르므로 비공개입니다.
            (_, None) => origin.is_some(),
        };
        if let Some(version) = resolve_version(toml_str(&entry, "version"), private) {
            out.push(package(Ecosystem::PyPI, name, &version, source, private));
        }
    }
    out
}

// uv.lock을 읽습니다. `source = { registry = "https://pypi.org/simple" }`만 공개입니다.
pub fn parse_uv_lock(text: &str, source: &str) -> Vec<Package> {
    let mut out = Vec::new();
    for entry in toml_packages(text) {
        let Some(name) = toml_str(&entry, "name") else {
            continue;
        };
        let origin = entry.get("source").and_then(toml::Value::as_table);
        // 작업 공간·로컬 경로 패키지는 건너뜁니다.
        let is_local = origin.is_some_and(|o| {
            ["path", "editable", "virtual", "directory"]
                .iter()
                .any(|key| o.contains_key(*key))
        });
        if is_local {
            continue;
        }
        // registry가 공개 주소와 같을 때만 공개입니다. source가 없거나 git·url 등이면 비공개로 봅니다.
        let public = origin
            .and_then(|o| toml_str(o, "registry"))
            .is_some_and(|registry| {
                registry.strip_suffix('/').unwrap_or(registry) == UV_PUBLIC_REGISTRY
            });
        let private = !public;
        if let Some(version) = resolve_version(toml_str(&entry, "version"), private) {
            out.push(package(Ecosystem::PyPI, name, &version, source, private));
        }
    }
    out
}

// Pipfile.lock을 읽습니다. `default`와 `develop`의 패키지를 모읍니다.
pub fn parse_pipfile_lock(text: &str, source: &str) -> Vec<Package> {
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let sources: Vec<&Value> = root["_meta"]["sources"]
        .as_array()
        .map(|list| list.iter().collect())
        .unwrap_or_default();
    // 주소가 없거나 pypi.org가 아닌 source가 하나라도 있는지 봅니다.
    let is_private_source = |s: &&Value| {
        s["url"]
            .as_str()
            .is_none_or(|u| is_private_url(u, &PYPI_HOSTS))
    };
    let has_private_source = sources.iter().any(is_private_source);
    // 비공개 source의 이름 목록입니다.
    let private_names: HashSet<&str> = sources
        .iter()
        .filter(|s| is_private_source(s))
        .filter_map(|s| s["name"].as_str())
        .collect();
    // 공개 PyPI 주소를 가진 source의 이름 목록입니다.
    // 같은 이름의 비공개 source가 하나라도 있으면 그 이름은 공개로 보지 않습니다.
    let public_sources: HashSet<&str> = sources
        .iter()
        .filter(|s| !is_private_source(s))
        .filter_map(|s| s["name"].as_str())
        .filter(|name| !private_names.contains(name))
        .collect();
    let mut out = Vec::new();
    for section in ["default", "develop"] {
        let Some(entries) = root.get(section).and_then(Value::as_object) else {
            continue;
        };
        for (name, entry) in entries {
            // 로컬 경로 항목은 건너뜁니다.
            if entry.get("path").is_some() {
                continue;
            }
            // git·파일 주소로 받은 항목입니다. 주소는 버리고 비공개로만 표시합니다.
            let from_url = entry.get("git").is_some() || entry.get("file").is_some();
            // index가 있으면 그 source가 공개 PyPI일 때만 공개입니다. (모르는 이름이면 비공개)
            // index가 없으면 pipenv가 어느 source에서든 받을 수 있으므로, 비공개 source가 있으면 비공개로 봅니다.
            let from_private_index = match entry["index"].as_str() {
                Some(index) => !public_sources.contains(index),
                None => has_private_source,
            };
            let private = from_url || from_private_index;
            // "==1.2.3"에서 `==`(또는 `===`)를 뗍니다. 그 밖의 표기는 버전으로 보지 않습니다.
            let version = entry["version"]
                .as_str()
                .and_then(|v| v.strip_prefix("===").or_else(|| v.strip_prefix("==")))
                .map(str::trim);
            if let Some(version) = resolve_version(version, private) {
                out.push(package(Ecosystem::PyPI, name, &version, source, private));
            }
        }
    }
    out
}

// requirements.txt에서 `name==version` 줄만 읽습니다. (`===`도 정확한 버전입니다)
pub fn parse_requirements(text: &str, source: &str) -> Vec<Package> {
    let mut out = Vec::new();
    // 비공개 index를 가리키는 옵션이 하나라도 있으면 이 파일의 모든 pin이 비공개입니다.
    let mut private_index = false;
    for line in text.lines() {
        // `#` 뒤는 주석이고, 줄 끝의 `\`는 줄 잇기 표시입니다.
        let line = line.split('#').next().unwrap_or("").trim();
        let line = line.trim_end_matches('\\').trim();
        if line.starts_with('-') {
            private_index |= names_private_index(line);
            continue;
        }
        // 주소·git 줄은 건너뜁니다. ` @ `는 PEP 508 주소 표기입니다.
        if line.is_empty() || line.contains("://") || line.contains("git+") || line.contains(" @ ")
        {
            continue;
        }
        if let Some((name, version)) = parse_pin(line) {
            out.push(package(Ecosystem::PyPI, name, version, source, false));
        }
    }
    if private_index {
        for pkg in &mut out {
            pkg.private = true;
        }
    }
    out
}

// `--index-url`·`-i`·`--extra-index-url`·`--find-links`·`-f` 옵션이 공개 PyPI가 아닌 곳을 가리키면 true입니다.
// `--opt=value`와 `--opt value`(짧은 옵션은 `-ivalue`도) 형태를 읽습니다. 값이 주소가 아니어도 비공개로 봅니다.
fn names_private_index(line: &str) -> bool {
    let (option, value) = if line.starts_with("--") {
        let end = line.find(|c: char| c == '=' || c.is_whitespace());
        match end {
            Some(i) => (&line[..i], &line[i..]),
            None => (line, ""),
        }
    } else {
        // 짧은 옵션은 `-i` 두 글자입니다. get은 글자 경계가 아니면 패닉하지 않고 None을 돌려줍니다.
        // (`-é`처럼 둘째 글자가 여러 바이트면 None이라 인덱스 옵션이 아닙니다)
        match line.get(..2) {
            Some(option) => (option, &line[2..]),
            None => return false,
        }
    };
    if ![
        "--index-url",
        "--extra-index-url",
        "--find-links",
        "-i",
        "-f",
    ]
    .contains(&option)
    {
        return false;
    }
    let value = value.trim_start_matches(|c: char| c == '=' || c.is_whitespace());
    let value = value.split_whitespace().next().unwrap_or("");
    is_private_url(value, &PYPI_HOSTS)
}

// "fastapi[all]==0.115.6 ; python_version>'3.8'"에서 (이름, 버전)을 뽑습니다. 고정(pin)이 아니면 None입니다.
fn parse_pin(line: &str) -> Option<(&str, &str)> {
    // `;` 뒤의 환경 조건은 버립니다.
    let line = line.split(';').next().unwrap_or("").trim();
    // 이름은 글자·숫자·`-_.`로 이루어집니다.
    let name_end = line
        .find(|c: char| !(c.is_ascii_alphanumeric() || "-_.".contains(c)))
        .unwrap_or(line.len());
    let name = &line[..name_end];
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    let mut rest = line[name_end..].trim_start();
    // 이름 뒤의 [extras]는 건너뜁니다.
    if rest.starts_with('[') {
        rest = rest.split_once(']')?.1.trim_start();
    }
    let spec = rest
        .strip_prefix("===")
        .or_else(|| rest.strip_prefix("=="))?;
    // 버전은 공백이나 `,` 앞까지입니다. (`==1.*` 같은 와일드카드는 버전이 아니라서 걸러집니다)
    let version = spec.trim_start().split([',', ' ', '\t']).next()?;
    is_usable_version(version).then_some((name, version))
}

// composer.lock을 읽습니다. `packages`와 `packages-dev`의 항목을 모읍니다.
pub fn parse_composer_lock(text: &str, source: &str) -> Vec<Package> {
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for section in ["packages", "packages-dev"] {
        let Some(entries) = root.get(section).and_then(Value::as_array) else {
            continue;
        };
        for entry in entries {
            let Some(name) = entry["name"].as_str() else {
                continue;
            };
            // 로컬 경로(path 저장소) 패키지는 건너뜁니다.
            if entry["dist"]["type"].as_str() == Some("path") {
                continue;
            }
            // notification-url이 공개 Packagist 주소와 같지 않으면(없는 경우 포함) 비공개입니다.
            let private = entry["notification-url"].as_str() != Some(PACKAGIST_NOTIFICATION_URL);
            // "v10.48.2"의 앞 `v`는 뗍니다. (뒤가 숫자일 때만 버전 접두사로 봅니다)
            let version = entry["version"]
                .as_str()
                .map(|v| match v.strip_prefix('v') {
                    Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit()) => rest,
                    _ => v,
                });
            if let Some(version) = resolve_version(version, private) {
                out.push(package(
                    Ecosystem::Packagist,
                    name,
                    &version,
                    source,
                    private,
                ));
            }
        }
    }
    out
}

// go.mod의 블록 종류입니다. `require (` / `replace (` 안인지, 그 밖의 블록(exclude 등)인지 가립니다.
#[derive(Clone, Copy, PartialEq)]
enum GoBlock {
    None,
    Require,
    Replace,
    Other,
}

// go.mod의 require를 읽습니다. (go.sum은 같은 폴더의 go.mod를 대신 읽습니다)
// 로컬 경로로 바꿔치기(replace … => ./path)한 모듈은 건너뜁니다.
pub fn parse_go_mod(text: &str, source: &str) -> Vec<Package> {
    let mut requires: Vec<(String, String)> = Vec::new();
    let mut local_replaced: HashSet<String> = HashSet::new();
    let mut block = GoBlock::None;
    for line in text.lines() {
        // `//` 뒤는 주석입니다. (`// indirect` 포함)
        let line = line.split("//").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line == ")" {
            block = GoBlock::None;
            continue;
        }
        match block {
            GoBlock::Require => go_require(line, &mut requires),
            GoBlock::Replace => go_replace(line, &mut local_replaced),
            GoBlock::Other => {}
            GoBlock::None => {
                let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
                let rest = rest.trim();
                if rest == "(" {
                    block = match word {
                        "require" => GoBlock::Require,
                        "replace" => GoBlock::Replace,
                        _ => GoBlock::Other,
                    };
                } else if word == "require" {
                    go_require(rest, &mut requires);
                } else if word == "replace" {
                    go_replace(rest, &mut local_replaced);
                }
            }
        }
    }
    requires
        .into_iter()
        .filter(|(name, _)| !local_replaced.contains(name))
        .map(|(name, version)| package(Ecosystem::Go, &name, &version, source, false))
        .collect()
}

// "golang.org/x/net v0.30.0"에서 모듈 이름과 버전을 꺼내 목록에 더합니다.
fn go_require(line: &str, out: &mut Vec<(String, String)>) {
    let mut parts = line.split_whitespace();
    let (Some(name), Some(version)) = (parts.next(), parts.next()) else {
        return;
    };
    // 앞의 `v`와 뒤의 `+incompatible`을 뗍니다. 의사 버전(v0.0.0-2024…-abc)은 그대로 둡니다.
    let version = version.strip_prefix('v').unwrap_or(version);
    let version = version.strip_suffix("+incompatible").unwrap_or(version);
    if is_usable_version(version) {
        out.push((unquote_go(name).to_string(), version.to_string()));
    }
}

// "old [v1] => ./local"에서 바꿔치기 대상이 로컬 경로이면 old 모듈 이름을 담습니다.
fn go_replace(line: &str, local_replaced: &mut HashSet<String>) {
    let Some((old, new)) = line.split_once("=>") else {
        return;
    };
    let target = new.split_whitespace().next().unwrap_or("");
    let is_local = target == "."
        || target == ".."
        || target.starts_with("./")
        || target.starts_with("../")
        || target.starts_with('/');
    if let (true, Some(name)) = (is_local, old.split_whitespace().next()) {
        local_replaced.insert(unquote_go(name).to_string());
    }
}

// 모듈 경로는 따옴표나 백틱으로 감쌀 수 있습니다.
fn unquote_go(name: &str) -> &str {
    name.trim_matches(['"', '`'])
}

// Cargo.lock을 읽습니다. source가 없는 항목(작업 공간 크레이트)은 건너뜁니다.
pub fn parse_cargo_lock(text: &str, source: &str) -> Vec<Package> {
    let mut out = Vec::new();
    for entry in toml_packages(text) {
        let (Some(name), Some(origin)) = (toml_str(&entry, "name"), toml_str(&entry, "source"))
        else {
            continue;
        };
        let private = !CRATES_IO_SOURCES.contains(&origin);
        if let Some(version) = resolve_version(toml_str(&entry, "version"), private) {
            out.push(package(
                Ecosystem::CratesIo,
                name,
                &version,
                source,
                private,
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::Ecosystem;
    use super::*;

    // (이름, 버전, 비공개 여부)만 뽑아 비교하기 쉽게 만듭니다.
    fn brief(pkgs: &[Package]) -> Vec<(&str, &str, bool)> {
        pkgs.iter()
            .map(|p| (p.name.as_str(), p.version.as_str(), p.private))
            .collect()
    }

    #[test]
    fn reads_poetry_and_uv_locks() {
        let poetry = r#"
[[package]]
name = "fastapi"
version = "0.115.6"
description = "demo"

[[package]]
name = "Django"
version = "5.1.4"

[package.source]
type = "legacy"
url = "https://pypi.org/simple"
reference = "pypi"

[[package]]
name = "local-lib"
version = "0.1.0"

[package.source]
type = "directory"
url = "../local-lib"

[[package]]
name = "file-lib"
version = "0.2.0"

[package.source]
type = "file"
url = "dist/file_lib-0.2.0.tar.gz"

[metadata]
lock-version = "2.0"
"#;
        let pkgs = parse_poetry_lock(poetry, "poetry.lock");
        assert_eq!(
            brief(&pkgs),
            vec![("fastapi", "0.115.6", false), ("Django", "5.1.4", false)]
        );
        assert!(pkgs.iter().all(|p| p.ecosystem == Ecosystem::PyPI));
        assert!(pkgs.iter().all(|p| p.source == "poetry.lock"));

        let uv = r#"
version = 1
requires-python = ">=3.12"

[[package]]
name = "demo-app"
version = "0.1.0"
source = { virtual = "." }

[[package]]
name = "httpx"
version = "0.28.1"
source = { registry = "https://pypi.org/simple" }

[[package]]
name = "requests"
version = "2.32.3"
source = { registry = "https://pypi.org/simple/" }

[[package]]
name = "dev-tool"
version = "1.0.0"
source = { editable = "../dev-tool" }

[[package]]
name = "sub"
version = "1.0.0"
source = { path = "../sub" }

[[package]]
name = "dir"
version = "1.0.0"
source = { directory = "../dir" }
"#;
        let pkgs = parse_uv_lock(uv, "uv.lock");
        assert_eq!(
            brief(&pkgs),
            vec![("httpx", "0.28.1", false), ("requests", "2.32.3", false)]
        );
        assert!(pkgs.iter().all(|p| p.ecosystem == Ecosystem::PyPI));
        assert!(pkgs.iter().all(|p| p.source == "uv.lock"));
    }

    #[test]
    fn reads_pipfile_lock_and_requirements_pins() {
        let pipfile = r#"{
            "_meta": {"sources": [{"name": "pypi", "url": "https://pypi.org/simple", "verify_ssl": true}]},
            "default": {
                "requests": {"hashes": ["sha256:aa"], "index": "pypi", "version": "==2.32.3"},
                "Flask": {"version": "==3.1.0"}
            },
            "develop": {
                "pytest": {"version": "==8.3.4"},
                "local": {"path": ".", "editable": true}
            }
        }"#;
        let pkgs = parse_pipfile_lock(pipfile, "Pipfile.lock");
        // serde_json은 키를 이름순으로 돌려주므로 default 안에서는 Flask가 먼저입니다.
        assert_eq!(
            brief(&pkgs),
            vec![
                ("Flask", "3.1.0", false),
                ("requests", "2.32.3", false),
                ("pytest", "8.3.4", false),
            ]
        );
        assert!(pkgs.iter().all(|p| p.ecosystem == Ecosystem::PyPI));

        let reqs = "\
# 주석 줄
fastapi[all]==0.115.6 ; python_version>'3.8'
uvicorn>=0.30
Django == 5.1.4  # 뒤 주석
numpy===2.1.0
pandas==2.*
-r other.txt
-e ./local
git+https://git.corp.example/lib.git#egg=lib
lib @ https://files.corp.example/lib-1.0.tar.gz
pinned==1.0 \\
    --hash=sha256:abc
./local_pkg
";
        let pkgs = parse_requirements(reqs, "requirements.txt");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("fastapi", "0.115.6", false),
                ("Django", "5.1.4", false),
                ("numpy", "2.1.0", false),
                ("pinned", "1.0", false),
            ]
        );
        assert!(pkgs.iter().all(|p| p.ecosystem == Ecosystem::PyPI));
        assert!(pkgs.iter().all(|p| p.source == "requirements.txt"));
    }

    #[test]
    fn reads_composer_lock() {
        let text = r#"{
            "packages": [
                {"name": "laravel/framework", "version": "v10.48.2",
                 "notification-url": "https://packagist.org/downloads/", "dist": {"type": "zip", "url": "https://api.github.com/x"}},
                {"name": "monolog/monolog", "version": "3.8.1",
                 "notification-url": "https://packagist.org/downloads/"},
                {"name": "demo/local", "version": "dev-main",
                 "dist": {"type": "path", "url": "../local"}}
            ],
            "packages-dev": [
                {"name": "phpunit/phpunit", "version": "11.5.0",
                 "notification-url": "https://packagist.org/downloads/"}
            ]
        }"#;
        let pkgs = parse_composer_lock(text, "composer.lock");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("laravel/framework", "10.48.2", false),
                ("monolog/monolog", "3.8.1", false),
                ("phpunit/phpunit", "11.5.0", false),
            ]
        );
        assert!(pkgs.iter().all(|p| p.ecosystem == Ecosystem::Packagist));
        assert!(pkgs.iter().all(|p| p.source == "composer.lock"));
    }

    #[test]
    fn reads_go_mod_require_blocks() {
        let text = "\
module example.com/svc

go 1.24.3

require github.com/gin-gonic/gin v1.10.0

require (
\tgolang.org/x/net v0.30.0 // indirect
\tgithub.com/old/lib v2.0.0+incompatible
\texample.com/pseudo v0.0.0-20240101000000-abcdef123456
\texample.com/local v0.0.0
)

replace example.com/local => ./local

exclude example.com/bad v1.0.0
";
        let pkgs = parse_go_mod(text, "go.mod");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("github.com/gin-gonic/gin", "1.10.0", false),
                ("golang.org/x/net", "0.30.0", false),
                ("github.com/old/lib", "2.0.0", false),
                (
                    "example.com/pseudo",
                    "0.0.0-20240101000000-abcdef123456",
                    false
                ),
            ]
        );
        assert!(pkgs.iter().all(|p| p.ecosystem == Ecosystem::Go));
        assert!(pkgs.iter().all(|p| p.source == "go.mod"));
    }

    #[test]
    fn go_mod_replace_blocks_skip_local_targets_only() {
        let text = "\
module example.com/svc

require (
\texample.com/a v1.0.0
\texample.com/b v1.0.0
\texample.com/c v1.0.0
\texample.com/d v1.0.0
)

replace (
\texample.com/a v1.0.0 => ../a
\texample.com/b => example.com/fork v1.0.1
\texample.com/c => /abs/c
)
";
        let pkgs = parse_go_mod(text, "go.mod");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("example.com/b", "1.0.0", false),
                ("example.com/d", "1.0.0", false)
            ]
        );
    }

    #[test]
    fn reads_cargo_lock_and_skips_workspace_crates() {
        let text = r#"
version = 4

[[package]]
name = "demo-app"
version = "0.1.0"
dependencies = ["serde"]

[[package]]
name = "serde"
version = "1.0.217"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "abc"

[[package]]
name = "tokio"
version = "1.42.0"
source = "sparse+https://index.crates.io/"
"#;
        let pkgs = parse_cargo_lock(text, "Cargo.lock");
        assert_eq!(
            brief(&pkgs),
            vec![("serde", "1.0.217", false), ("tokio", "1.42.0", false)]
        );
        assert!(pkgs.iter().all(|p| p.ecosystem == Ecosystem::CratesIo));
        assert!(pkgs.iter().all(|p| p.source == "Cargo.lock"));
    }

    #[test]
    fn private_sources_are_marked() {
        // poetry: 사내 주소의 레지스트리와 git
        let poetry = r#"
[[package]]
name = "corp-lib"
version = "1.2.0"

[package.source]
type = "legacy"
url = "https://user:tok3n@pypi.corp.example/simple"
reference = "corp"

[[package]]
name = "git-lib"
version = "0.3.0"

[package.source]
type = "git"
url = "https://git.corp.example/o/git-lib.git"
reference = "main"
resolved_reference = "abc123"

[[package]]
name = "sneaky"
version = "1.0.0"

[package.source]
type = "legacy"
url = "https://pypi.org@evil.example/simple"

[[package]]
name = "plain"
version = "2.0.0"
"#;
        let pkgs = parse_poetry_lock(poetry, "poetry.lock");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("corp-lib", "1.2.0", true),
                ("git-lib", "0.3.0", true),
                ("sneaky", "1.0.0", true),
                ("plain", "2.0.0", false),
            ]
        );

        // uv: git, 다른 registry, 버전 없는 git
        let uv = r#"
[[package]]
name = "git-lib"
version = "0.3.0"
source = { git = "https://user:tok3n@git.corp.example/o/git-lib.git?rev=abc#abc" }

[[package]]
name = "corp-lib"
version = "1.2.0"
source = { registry = "https://pypi.corp.example/simple" }

[[package]]
name = "dyn-lib"
source = { git = "https://git.corp.example/o/dyn-lib.git#abc" }

[[package]]
name = "pub-lib"
version = "1.0.0"
source = { registry = "https://pypi.org/simple" }
"#;
        let pkgs = parse_uv_lock(uv, "uv.lock");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("git-lib", "0.3.0", true),
                ("corp-lib", "1.2.0", true),
                ("dyn-lib", "url", true),
                ("pub-lib", "1.0.0", false),
            ]
        );

        // Pipfile.lock: 사내 source의 index를 가진 패키지, git 항목
        let pipfile = r#"{
            "_meta": {"sources": [
                {"name": "pypi", "url": "https://pypi.org/simple", "verify_ssl": true},
                {"name": "corp", "url": "https://user:tok3n@pypi.corp.example/simple", "verify_ssl": true}
            ]},
            "default": {
                "corp-lib": {"index": "corp", "version": "==1.2.0"},
                "pub-lib": {"index": "pypi", "version": "==2.0.0"},
                "git-lib": {"git": "https://git.corp.example/o/git-lib.git", "ref": "abc"},
                "no-index": {"version": "==3.0.0"}
            }
        }"#;
        let pkgs = parse_pipfile_lock(pipfile, "Pipfile.lock");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("corp-lib", "1.2.0", true),
                ("git-lib", "url", true),
                ("no-index", "3.0.0", true),
                ("pub-lib", "2.0.0", false),
            ]
        );

        // composer: notification-url이 다르거나 없는 패키지
        let composer = r#"{"packages": [
            {"name": "corp/lib", "version": "1.0.0", "notification-url": "https://packages.corp.example/downloads/"},
            {"name": "vcs/lib", "version": "dev-main"},
            {"name": "evil/lib", "version": "1.0.0", "notification-url": "https://packagist.org/downloads/../x"},
            {"name": "pub/lib", "version": "1.0.0", "notification-url": "https://packagist.org/downloads/"}
        ]}"#;
        let pkgs = parse_composer_lock(composer, "composer.lock");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("corp/lib", "1.0.0", true),
                ("vcs/lib", "dev-main", true),
                ("evil/lib", "1.0.0", true),
                ("pub/lib", "1.0.0", false),
            ]
        );

        // cargo: git과 다른 레지스트리
        let cargo = r#"
[[package]]
name = "git-crate"
version = "0.1.0"
source = "git+https://user:tok3n@git.corp.example/o/git-crate?branch=main#abc"

[[package]]
name = "corp-crate"
version = "0.2.0"
source = "registry+https://crates.corp.example/index"

[[package]]
name = "pub-crate"
version = "0.3.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#;
        let pkgs = parse_cargo_lock(cargo, "Cargo.lock");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("git-crate", "0.1.0", true),
                ("corp-crate", "0.2.0", true),
                ("pub-crate", "0.3.0", false),
            ]
        );
    }

    #[test]
    fn private_packages_never_carry_urls() {
        let uv = r#"
[[package]]
name = "git-lib"
version = "https://user:tok3n@git.corp.example/x"
source = { git = "https://user:tok3n@git.corp.example/o/git-lib.git#abc" }
"#;
        let pkgs = parse_uv_lock(uv, "uv.lock");
        assert_eq!(brief(&pkgs), vec![("git-lib", "url", true)]);
        let dump = format!("{pkgs:?}");
        assert!(
            !dump.contains("tok3n") && !dump.contains("corp.example"),
            "{dump}"
        );
    }

    #[test]
    fn broken_input_gives_empty_list() {
        assert!(parse_poetry_lock("[[package", "poetry.lock").is_empty());
        assert!(parse_uv_lock("not = toml = at all", "uv.lock").is_empty());
        assert!(parse_cargo_lock("", "Cargo.lock").is_empty());
        assert!(parse_pipfile_lock("{ nope", "Pipfile.lock").is_empty());
        assert!(parse_pipfile_lock("[]", "Pipfile.lock").is_empty());
        assert!(parse_composer_lock("{ nope", "composer.lock").is_empty());
        assert!(parse_go_mod("", "go.mod").is_empty());
        assert!(parse_requirements("", "requirements.txt").is_empty());
    }

    #[test]
    fn requirements_with_private_index_marks_pins_private() {
        let forms = [
            "--index-url https://pypi.corp.example/simple",
            "--index-url=https://user:tok3n@pypi.corp.example/simple",
            "--extra-index-url https://pypi.corp.example/simple",
            "--extra-index-url=https://pypi.corp.example/simple",
            "-i https://pypi.corp.example/simple",
            "-ihttps://pypi.corp.example/simple",
            "--find-links https://files.corp.example/wheels",
            "-f https://files.corp.example/wheels",
            "-f ./wheels",
            "--index-url ../local-index",
            "--index-url",
        ];
        for option in forms {
            let text = format!("{option}\nrequests==2.32.3\nflask==3.1.0\n");
            let pkgs = parse_requirements(&text, "requirements.txt");
            assert_eq!(
                brief(&pkgs),
                vec![("requests", "2.32.3", true), ("flask", "3.1.0", true)],
                "{option}"
            );
            // 옵션이 핀 뒤에 있어도 같습니다.
            let text = format!("requests==2.32.3\n{option}\n");
            assert_eq!(
                brief(&parse_requirements(&text, "requirements.txt")),
                vec![("requests", "2.32.3", true)],
                "{option}"
            );
        }
        let dump = format!(
            "{:?}",
            parse_requirements(
                "--index-url=https://user:tok3n@pypi.corp.example/simple\nrequests==2.32.3\n",
                "requirements.txt"
            )
        );
        assert!(
            !dump.contains("tok3n") && !dump.contains("corp.example"),
            "{dump}"
        );
    }

    #[test]
    fn requirements_with_public_or_unrelated_options_stay_public() {
        let text = "\
--index-url https://pypi.org/simple
--extra-index-url=https://pypi.org/simple/
-r other.txt
-e ./local
-c constraints.txt
--hash=sha256:abc
--no-binary :all:
requests==2.32.3
";
        assert_eq!(
            brief(&parse_requirements(text, "requirements.txt")),
            vec![("requests", "2.32.3", false)]
        );
    }

    #[test]
    fn pipfile_entries_without_index_are_private_when_a_private_source_exists() {
        let pipfile = r#"{
            "_meta": {"sources": [
                {"name": "pypi", "url": "https://pypi.org/simple", "verify_ssl": true},
                {"name": "corp", "url": "https://pypi.corp.example/simple", "verify_ssl": true}
            ]},
            "default": {
                "no-index": {"version": "==1.0.0"},
                "pub-lib": {"index": "pypi", "version": "==2.0.0"},
                "unknown-index": {"index": "gone", "version": "==3.0.0"}
            }
        }"#;
        assert_eq!(
            brief(&parse_pipfile_lock(pipfile, "Pipfile.lock")),
            vec![
                ("no-index", "1.0.0", true),
                ("pub-lib", "2.0.0", false),
                ("unknown-index", "3.0.0", true),
            ]
        );
        // 비공개 source가 이름 없이 적혀 있어도 index 없는 항목은 비공개입니다.
        let nameless = r#"{
            "_meta": {"sources": [{"url": "https://pypi.corp.example/simple"}]},
            "default": {"a": {"version": "==1.0.0"}}
        }"#;
        assert_eq!(
            brief(&parse_pipfile_lock(nameless, "Pipfile.lock")),
            vec![("a", "1.0.0", true)]
        );
        // PyPI source만 있으면 index가 없어도 공개입니다.
        let only_pypi = r#"{
            "_meta": {"sources": [{"name": "pypi", "url": "https://pypi.org/simple"}]},
            "default": {"a": {"version": "==1.0.0"}}
        }"#;
        assert_eq!(
            brief(&parse_pipfile_lock(only_pypi, "Pipfile.lock")),
            vec![("a", "1.0.0", false)]
        );
    }

    #[test]
    fn pipfile_source_name_shared_with_a_private_source_is_private() {
        // 같은 이름의 source가 둘이고 하나가 사내 주소면, 그 이름을 쓰는 항목은 공개로 보지 않습니다.
        let pipfile = r#"{
            "_meta": {"sources": [
                {"name": "pypi", "url": "https://pypi.org/simple"},
                {"name": "pypi", "url": "https://pypi.corp.example/simple"},
                {"name": "real-pypi", "url": "https://pypi.org/simple"}
            ]},
            "default": {
                "a": {"index": "pypi", "version": "==1.0.0"},
                "b": {"index": "real-pypi", "version": "==2.0.0"}
            }
        }"#;
        assert_eq!(
            brief(&parse_pipfile_lock(pipfile, "Pipfile.lock")),
            vec![("a", "1.0.0", true), ("b", "2.0.0", false)]
        );
        // 순서가 바뀌어도 같습니다.
        let reversed = r#"{
            "_meta": {"sources": [
                {"name": "pypi", "url": "https://pypi.corp.example/simple"},
                {"name": "pypi", "url": "https://pypi.org/simple"}
            ]},
            "default": {"a": {"index": "pypi", "version": "==1.0.0"}}
        }"#;
        assert_eq!(
            brief(&parse_pipfile_lock(reversed, "Pipfile.lock")),
            vec![("a", "1.0.0", true)]
        );
    }

    #[test]
    fn poetry_source_without_url_or_known_type_is_private() {
        let poetry = r#"
[[package]]
name = "mystery"
version = "1.0.0"

[package.source]
type = "legacy"

[[package]]
name = "typeless"
version = "2.0.0"

[package.source]
reference = "corp"

[[package]]
name = "plain"
version = "3.0.0"
"#;
        assert_eq!(
            brief(&parse_poetry_lock(poetry, "poetry.lock")),
            vec![
                ("mystery", "1.0.0", true),
                ("typeless", "2.0.0", true),
                ("plain", "3.0.0", false),
            ]
        );
    }

    #[test]
    fn requirements_option_lines_with_non_ascii_do_not_panic() {
        // 두 번째 글자가 여러 바이트인 옵션 줄도 패닉 없이 지나가야 합니다.
        // 인덱스 옵션이 아닌 줄(`-é`, `-가`, `--가=x`)은 핀의 공개 여부에 영향이 없습니다.
        for option in ["-é", "-가", "--가=x", "--가 값", "-"] {
            let text = format!("{option}\nrequests==2.32.3\n");
            assert_eq!(
                brief(&parse_requirements(&text, "requirements.txt")),
                vec![("requests", "2.32.3", false)],
                "{option}"
            );
        }
        // `-i가`는 -i 옵션의 값이 주소가 아니므로 비공개입니다.
        let text = "-i가\nrequests==2.32.3\n";
        assert_eq!(
            brief(&parse_requirements(text, "requirements.txt")),
            vec![("requests", "2.32.3", true)]
        );
        // 값 없는 인덱스 옵션도 비공개입니다.
        let text = "--index-url=\n-i\nrequests==2.32.3\n";
        assert_eq!(
            brief(&parse_requirements(text, "requirements.txt")),
            vec![("requests", "2.32.3", true)]
        );
        // 이름·extras 줄에 한글이 있어도 패닉하지 않습니다.
        let _ = parse_requirements("가나[다]==1.0\n패키지==2.0\n", "requirements.txt");
    }
}
