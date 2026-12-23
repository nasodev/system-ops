// 프로젝트의 매니페스트·Dockerfile·lock 파일에서 스택과 런타임 버전을 읽기 전용으로 찾습니다.
// 파일은 Source(폴더 또는 저장소의 한 커밋)로만 찾고 읽습니다. 어디까지 보는지는 source.rs가 정합니다.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::collect::source::Source;

// 런타임 종류입니다. (JSON에서는 "node", "python"처럼 소문자)
// Copy: 값을 복사해서 넘길 수 있게 합니다. (작은 enum이라 안전합니다)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Runtime {
    Node,
    Python,
    Php,
    Go,
    Java,
    Rust,
    Unity,
}

// 런타임 버전 하나와 그것을 찾은 파일(프로젝트 기준 상대 경로)입니다.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct RuntimeRef {
    pub runtime: Runtime,
    pub version: String,
    pub source: String,
}

// 프레임워크(의존성) 하나와 버전, 찾은 파일입니다.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct DepRef {
    pub name: String,
    pub version: String,
    pub source: String,
}

// 프로젝트 하나의 스택 정보입니다. Default: 빈 값(빈 목록들)으로 시작할 수 있게 합니다.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default, TS)]
#[ts(export)]
pub struct StackInfo {
    pub runtimes: Vec<RuntimeRef>,
    pub frameworks: Vec<DepRef>,
    pub lockfiles: Vec<String>,
}

const LOCKFILES: [&str; 10] = [
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "composer.lock",
    "poetry.lock",
    "uv.lock",
    "Pipfile.lock",
    "requirements.txt",
    "go.sum",
    "Cargo.lock",
];

// 기록할 package.json 프레임워크 이름입니다.
const NODE_FRAMEWORKS: [&str; 9] = [
    "next",
    "react",
    "vite",
    "@capacitor/core",
    "express",
    "hono",
    "vue",
    "nuxt",
    "svelte",
];

// 이보다 큰 매니페스트는 읽지 않습니다(1 MiB).
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

const PYTHON_FRAMEWORKS: [&str; 3] = ["fastapi", "django", "flask"];
const PHP_FRAMEWORKS: [&str; 2] = ["laravel/framework", "symfony/framework-bundle"];

// 프로젝트의 스택 정보를 모읍니다.
// 오류는 파일 목록을 읽을 수 없을 때만 냅니다(Source::files). 개별 파일의 오류는 조용히 건너뜁니다.
pub fn detect_stack(source: &Source) -> anyhow::Result<StackInfo> {
    let files = source.files()?;

    let mut info = StackInfo::default();
    for file in &files {
        if LOCKFILES.contains(&file.name.as_str()) {
            info.lockfiles.push(file.rel.clone());
            // requirements.txt는 프레임워크 감지에도 쓰이므로 아래에서 계속 읽습니다.
            if file.name != "requirements.txt" {
                continue;
            }
        }
        // 파일 이름으로 먼저 고르고, 아는 매니페스트만 엽니다. (.env, 키, 큰 파일은 열지 않습니다)
        // fn(...) 타입: 함수 자체를 값으로 담습니다. 고른 함수는 파일을 읽은 뒤에 부릅니다.
        let reader: fn(&str, &str, &mut StackInfo) = match file.name.as_str() {
            "package.json" => read_package_json,
            "requirements.txt" => read_requirements,
            "pyproject.toml" => read_pyproject,
            "go.mod" => read_go_mod,
            "composer.json" => read_composer,
            ".nvmrc" | ".node-version" => read_node_version_file,
            ".python-version" => read_python_version_file,
            "ProjectVersion.txt" if is_unity_version_file(&file.rel) => read_unity_version,
            name if is_dockerfile_name(name) => read_dockerfile,
            _ => continue,
        };
        let Some(text) = source.read(&file.rel, MAX_MANIFEST_BYTES) else {
            continue;
        };
        reader(&text, &file.rel, &mut info);
    }
    // 같은 폴더의 파일 순서와 상관없이 상대 경로 순으로 둡니다.
    info.lockfiles
        .sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    Ok(info)
}

fn is_dockerfile_name(name: &str) -> bool {
    name == "Dockerfile" || name.starts_with("Dockerfile.")
}

fn is_unity_version_file(rel: &str) -> bool {
    rel == "ProjectSettings/ProjectVersion.txt"
        || rel.ends_with("/ProjectSettings/ProjectVersion.txt")
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("").trim()
}

// 같은 (runtime, version, source)는 한 번만 둡니다.
fn add_runtime(info: &mut StackInfo, runtime: Runtime, version: String, source: &str) {
    let item = RuntimeRef {
        runtime,
        version,
        source: source.to_string(),
    };
    if !info.runtimes.contains(&item) {
        info.runtimes.push(item);
    }
}

// 버전 조건 문자열을 정리해서 런타임으로 기록합니다. 버전을 읽을 수 없으면 기록하지 않습니다.
fn add_runtime_from_spec(info: &mut StackInfo, runtime: Runtime, spec: &str, source: &str) {
    if let Some(version) = normalize_version_spec(spec) {
        add_runtime(info, runtime, version, source);
    }
}

// 같은 (name, version, source)는 한 번만 둡니다.
fn add_framework(info: &mut StackInfo, name: &str, version: String, source: &str) {
    let item = DepRef {
        name: name.to_string(),
        version,
        source: source.to_string(),
    };
    if !info.frameworks.contains(&item) {
        info.frameworks.push(item);
    }
}

// 프레임워크 버전은 정리한 값을 쓰고, 숫자가 아니면(latest 등) 원문을 그대로 씁니다.
// 원문에 버전 글자가 아닌 것(`/`, `:`, 공백 등)이 섞이면 로컬 경로일 수 있어 "other"로 바꿉니다.
// URL·VCS 주소는 접속 정보(토큰)가 들어 있을 수 있어 정리하기 전에 먼저 걸러 "url"만 남깁니다.
fn dep_version(spec: &str) -> String {
    let raw = spec.trim();
    let is_url = raw.contains("://")
        || raw.contains('@')
        || ["git+", "file:", "link:", "github:"]
            .iter()
            .any(|prefix| raw.starts_with(prefix));
    if is_url {
        return "url".to_string();
    }
    if let Some(version) = normalize_version_spec(raw) {
        return version;
    }
    // all: 모든 글자가 조건에 맞을 때만 true입니다.
    if raw.chars().all(is_version_char) {
        raw.to_string()
    } else {
        "other".to_string()
    }
}

fn read_package_json(text: &str, source: &str, info: &mut StackInfo) {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    if let Some(spec) = json["engines"]["node"].as_str() {
        add_runtime_from_spec(info, Runtime::Node, spec, source);
    }
    for section in ["dependencies", "devDependencies"] {
        for name in NODE_FRAMEWORKS {
            // json["a"]["b"]: 없는 키는 Null이 되어 as_str()이 None을 돌려줍니다.
            if let Some(spec) = json[section][name].as_str() {
                add_framework(info, name, dep_version(spec), source);
            }
        }
    }
}

fn read_requirements(text: &str, source: &str, info: &mut StackInfo) {
    for line in text.lines() {
        // `#` 뒤는 주석입니다. `-r other.txt` 같은 옵션 줄은 건너뜁니다.
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('-') {
            continue;
        }
        if let Some((name, version)) = parse_python_requirement(line) {
            add_framework(info, name, version, source);
        }
    }
}

// "FastAPI[all]>=0.1,<1; python_version>'3'" 같은 요구 사항에서 (이름, 버전)을 뽑습니다.
// 관심 있는 프레임워크가 아니면 None입니다. 버전이 없으면 빈 문자열입니다.
fn parse_python_requirement(req: &str) -> Option<(&'static str, String)> {
    let req = req.trim();
    // 이름은 `[ < > = ! ~ ;` 또는 공백 앞에서 끝납니다.
    let end = req
        .find(|c: char| c.is_whitespace() || "[<>=!~;".contains(c))
        .unwrap_or(req.len());
    let name = PYTHON_FRAMEWORKS
        .into_iter()
        .find(|n| n.eq_ignore_ascii_case(&req[..end]))?;
    let mut rest = req[end..].trim_start();
    // 이름 뒤의 [extras]는 건너뜁니다.
    if rest.starts_with('[') {
        rest = rest
            .split_once(']')
            .map_or("", |(_, after)| after)
            .trim_start();
    }
    // `;` 뒤의 환경 조건은 버립니다.
    let spec = rest.split(';').next().unwrap_or("").trim();
    let version = if spec.is_empty() {
        String::new()
    } else {
        dep_version(spec)
    };
    Some((name, version))
}

fn read_pyproject(text: &str, source: &str, info: &mut StackInfo) {
    let Ok(table) = toml::from_str::<toml::Table>(text) else {
        return;
    };
    let Some(project) = table.get("project").and_then(|v| v.as_table()) else {
        return;
    };
    if let Some(spec) = project.get("requires-python").and_then(|v| v.as_str()) {
        add_runtime_from_spec(info, Runtime::Python, spec, source);
    }
    if let Some(deps) = project.get("dependencies").and_then(|v| v.as_array()) {
        for dep in deps.iter().filter_map(|v| v.as_str()) {
            if let Some((name, version)) = parse_python_requirement(dep) {
                add_framework(info, name, version, source);
            }
        }
    }
}

fn read_go_mod(text: &str, source: &str, info: &mut StackInfo) {
    for line in text.lines() {
        let mut words = line.split_whitespace();
        // `go 1.24.3` 줄만 봅니다. (`toolchain go1.24.3`은 첫 단어가 달라 걸러집니다)
        if words.next() == Some("go") {
            if let Some(version) = words.next().and_then(normalize_version_spec) {
                add_runtime(info, Runtime::Go, version, source);
            }
            break;
        }
    }
}

fn read_composer(text: &str, source: &str, info: &mut StackInfo) {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    if let Some(spec) = json["require"]["php"].as_str() {
        add_runtime_from_spec(info, Runtime::Php, spec, source);
    }
    for name in PHP_FRAMEWORKS {
        if let Some(spec) = json["require"][name].as_str() {
            add_framework(info, name, dep_version(spec), source);
        }
    }
}

// .nvmrc / .node-version: 첫 줄의 맨 앞 `v` 하나는 뗍니다. (v20.11.0 -> 20.11.0)
fn read_node_version_file(text: &str, source: &str, info: &mut StackInfo) {
    let line = first_line(text);
    let spec = line.strip_prefix('v').unwrap_or(line);
    add_runtime_from_spec(info, Runtime::Node, spec, source);
}

fn read_python_version_file(text: &str, source: &str, info: &mut StackInfo) {
    add_runtime_from_spec(info, Runtime::Python, first_line(text), source);
}

fn read_unity_version(text: &str, source: &str, info: &mut StackInfo) {
    for line in text.lines() {
        // `m_EditorVersionWithRevision:` 줄과 헷갈리지 않도록 콜론까지 비교합니다.
        if let Some(value) = line.trim().strip_prefix("m_EditorVersion:") {
            // 버전에 쓸 수 있는 글자까지만 남깁니다.
            let value: String = value
                .trim()
                .chars()
                .take_while(|&c| is_version_char(c))
                .collect();
            if !value.is_empty() {
                add_runtime(info, Runtime::Unity, value, source);
            }
            return;
        }
    }
}

fn read_dockerfile(text: &str, source: &str, info: &mut StackInfo) {
    for line in text.lines() {
        if let Some((runtime, version)) = parse_dockerfile_from(line) {
            add_runtime(info, runtime, version, source);
        }
    }
}

// Dockerfile의 `FROM` 줄 하나에서 (런타임, 버전)을 뽑습니다.
// 대응하지 않는 이미지, 버전 숫자가 없는 태그, 변수($)가 든 이미지는 None입니다.
pub fn parse_dockerfile_from(line: &str) -> Option<(Runtime, String)> {
    let mut words = line.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("FROM") {
        return None;
    }
    // `--platform=...` 같은 옵션을 건너뛴 첫 단어가 이미지입니다. 그 뒤의 `AS 별칭`은 보지 않습니다.
    let image = words.find(|w| !w.starts_with("--"))?;
    if image.contains('$') {
        return None;
    }
    // `@sha256:...` 다이제스트를 떼고, 경로의 마지막 조각만 씁니다. (localhost:5000/node:20 -> node:20)
    let image = image.split('@').next()?;
    let last = image.rsplit('/').next()?;
    let (name, tag) = last.split_once(':')?;

    let runtime = match name.to_ascii_lowercase().as_str() {
        "node" => Runtime::Node,
        "python" => Runtime::Python,
        "php" => Runtime::Php,
        "golang" => Runtime::Go,
        "eclipse-temurin" | "openjdk" | "amazoncorretto" => Runtime::Java,
        "rust" => Runtime::Rust,
        _ => return None,
    };
    Some((runtime, leading_version(tag)?))
}

// 문자열 맨 앞의 `숫자(.숫자)*`를 돌려줍니다. 숫자로 시작하지 않으면 None입니다.
fn leading_version(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let digits_from = |mut i: usize| {
        while bytes.get(i).is_some_and(|b| b.is_ascii_digit()) {
            i += 1;
        }
        i
    };
    let mut end = digits_from(0);
    if end == 0 {
        return None;
    }
    // `.` 뒤에 숫자가 이어지는 동안 늘려 갑니다. (3.12-slim -> 3.12, 20. -> 20)
    while bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(|b| b.is_ascii_digit()) {
        end = digits_from(end + 1);
    }
    Some(s[..end].to_string())
}

// 버전에 쓸 수 있는 글자입니다. (영문·숫자와 . _ + * -)  `@`, `:`, `/` 같은 글자는 포함하지 않습니다.
fn is_version_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._+*-".contains(c)
}

// "^19.2.3", ">=20", "^8.1 || ^8.2" 같은 버전 조건에서 첫 버전만 뽑습니다.
// 앞의 공백·연산자를 떼고, 버전에 쓸 수 없는 글자(공백 , | @ 등)가 나오기 전까지만 쓰며,
// 숫자로 시작하지 않으면 None입니다.
pub fn normalize_version_spec(spec: &str) -> Option<String> {
    let trimmed = spec.trim_start_matches(|c: char| c.is_whitespace() || "^~<>=".contains(c));
    let version: String = trimmed
        .chars()
        .take_while(|&c| is_version_char(c))
        .collect();
    if version.starts_with(|c: char| c.is_ascii_digit()) {
        Some(version)
    } else {
        None
    }
}

// (테스트) Dockerfile·매니페스트·lock 파일에서 스택을 읽는지, 건너뛸 폴더와 링크를 지키는지 봅니다.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::source::TreeSource;
    use std::path::Path;

    // 부모 폴더를 만들고 파일을 씁니다.
    fn write(dir: &Path, rel: &str, body: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    #[test]
    fn parses_dockerfile_from_lines() {
        assert_eq!(
            parse_dockerfile_from("FROM node:20-alpine AS runner"),
            Some((Runtime::Node, "20".into()))
        );
        assert_eq!(
            parse_dockerfile_from("FROM python:3.12-slim"),
            Some((Runtime::Python, "3.12".into()))
        );
        assert_eq!(
            parse_dockerfile_from("FROM node:22-alpine@sha256:0a71"),
            Some((Runtime::Node, "22".into()))
        );
        assert_eq!(
            parse_dockerfile_from("FROM --platform=linux/amd64 golang:1.24 AS build"),
            Some((Runtime::Go, "1.24".into()))
        );
        assert_eq!(
            parse_dockerfile_from("FROM php:8.2-fpm"),
            Some((Runtime::Php, "8.2".into()))
        );
        assert_eq!(parse_dockerfile_from("FROM base AS build"), None);
        assert_eq!(parse_dockerfile_from("FROM nginx:alpine"), None);
        assert_eq!(parse_dockerfile_from("FROM node:latest"), None);
    }

    #[test]
    fn normalizes_version_specs() {
        assert_eq!(normalize_version_spec("^19.2.3").as_deref(), Some("19.2.3"));
        assert_eq!(normalize_version_spec(">=20").as_deref(), Some("20"));
        assert_eq!(
            normalize_version_spec("==0.115.6").as_deref(),
            Some("0.115.6")
        );
        assert_eq!(
            normalize_version_spec("^8.1 || ^8.2").as_deref(),
            Some("8.1")
        );
        assert_eq!(normalize_version_spec("latest"), None);
        assert_eq!(
            normalize_version_spec("20@https://user:tok@host").as_deref(),
            Some("20")
        );
    }

    #[test]
    fn detects_node_project_with_frameworks_and_dedups_dockerfile_stages() {
        let t = tempfile::tempdir().unwrap();
        write(
            t.path(),
            "Dockerfile",
            "FROM node:20-alpine AS deps\nFROM node:20-alpine AS runner\n",
        );
        write(
            t.path(),
            "package.json",
            r#"{"dependencies":{"next":"16.1.6","react":"^19.2.3","lodash":"4"},
            "devDependencies":{"vite":"~7.2.4"},"engines":{"node":">=20"}}"#,
        );
        write(t.path(), "package-lock.json", "{}");
        let s = detect_stack(&Source::Folder(t.path().into())).unwrap();
        assert_eq!(
            s.runtimes
                .iter()
                .filter(|r| r.source == "Dockerfile")
                .count(),
            1
        );
        assert!(s.runtimes.contains(&RuntimeRef {
            runtime: Runtime::Node,
            version: "20".into(),
            source: "package.json".into()
        }));
        let names: Vec<(&str, &str)> = s
            .frameworks
            .iter()
            .map(|d| (d.name.as_str(), d.version.as_str()))
            .collect();
        assert!(
            names.contains(&("next", "16.1.6"))
                && names.contains(&("react", "19.2.3"))
                && names.contains(&("vite", "7.2.4"))
        );
        assert!(!names.iter().any(|(n, _)| *n == "lodash"));
        assert_eq!(s.lockfiles, vec!["package-lock.json"]);
    }

    #[test]
    fn detects_python_go_php_and_unity_sources() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "requirements.txt", "fastapi==0.115.6\nuvicorn\n");
        write(t.path(), "go.mod", "module x\n\ngo 1.24.3\n");
        write(
            t.path(),
            "composer.json",
            r#"{"require":{"php":"^8.1","laravel/framework":"^10.0"}}"#,
        );
        write(
            t.path(),
            "ProjectSettings/ProjectVersion.txt",
            "m_EditorVersion: 6000.0.32f1\n",
        );
        let s = detect_stack(&Source::Folder(t.path().into())).unwrap();
        let rt: Vec<(Runtime, &str)> = s
            .runtimes
            .iter()
            .map(|r| (r.runtime, r.version.as_str()))
            .collect();
        assert!(rt.contains(&(Runtime::Go, "1.24.3")));
        assert!(rt.contains(&(Runtime::Php, "8.1")));
        assert!(rt.contains(&(Runtime::Unity, "6000.0.32f1")));
        let fw: Vec<&str> = s.frameworks.iter().map(|d| d.name.as_str()).collect();
        assert!(fw.contains(&"fastapi") && fw.contains(&"laravel/framework"));
    }

    #[test]
    fn finds_nested_manifests_and_skips_node_modules() {
        let t = tempfile::tempdir().unwrap();
        write(
            t.path(),
            "apps/web/package.json",
            r#"{"dependencies":{"react":"19.3.0"}}"#,
        );
        write(t.path(), "apps/web/pnpm-lock.yaml", "");
        write(
            t.path(),
            "node_modules/next/package.json",
            r#"{"dependencies":{"next":"1.0.0"}}"#,
        );
        let s = detect_stack(&Source::Folder(t.path().into())).unwrap();
        assert_eq!(
            s.frameworks,
            vec![DepRef {
                name: "react".into(),
                version: "19.3.0".into(),
                source: "apps/web/package.json".into()
            }]
        );
        assert_eq!(s.lockfiles, vec!["apps/web/pnpm-lock.yaml"]);
    }

    // 안쪽에 따로 꺼낸 저장소(worktree는 `.git` 파일, clone은 `.git` 폴더)는 읽지 않습니다.
    // 프로젝트 자신의 `.git`은 루트에 있으므로 루트의 파일은 그대로 읽습니다.
    #[test]
    fn skips_nested_repos_but_reads_project_root() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), ".git/HEAD", "ref: refs/heads/main\n");
        write(t.path(), "requirements.txt", "fastapi==0.115.6\n");
        write(
            t.path(),
            ".worktrees/feat/.git",
            "gitdir: /elsewhere/.git/worktrees/feat\n",
        );
        write(
            t.path(),
            ".worktrees/feat/requirements.txt",
            "fastapi==0.100.0\n",
        );
        write(t.path(), ".worktrees/feat/package-lock.json", "{}");
        write(t.path(), "demo-nested/.git/HEAD", "ref: refs/heads/main\n");
        write(
            t.path(),
            "demo-nested/requirements.txt",
            "fastapi==0.110.0\n",
        );
        let s = detect_stack(&Source::Folder(t.path().into())).unwrap();
        assert_eq!(
            s.frameworks,
            vec![DepRef {
                name: "fastapi".into(),
                version: "0.115.6".into(),
                source: "requirements.txt".into()
            }]
        );
        assert_eq!(s.lockfiles, vec!["requirements.txt"]);
    }

    #[test]
    fn reads_node_and_python_version_files() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), ".nvmrc", "v20.11.0\n");
        write(t.path(), "api/.python-version", "3.12.1\n");
        let s = detect_stack(&Source::Folder(t.path().into())).unwrap();
        let rt: Vec<(Runtime, &str, &str)> = s
            .runtimes
            .iter()
            .map(|r| (r.runtime, r.version.as_str(), r.source.as_str()))
            .collect();
        assert_eq!(
            rt,
            vec![
                (Runtime::Node, "20.11.0", ".nvmrc"),
                (Runtime::Python, "3.12.1", "api/.python-version")
            ]
        );
    }

    #[test]
    fn requirements_txt_is_both_lockfile_and_framework_source() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "api/requirements.txt", "fastapi==0.115.6\n");
        let s = detect_stack(&Source::Folder(t.path().into())).unwrap();
        assert_eq!(s.lockfiles, vec!["api/requirements.txt"]);
        let names: Vec<(&str, &str)> = s
            .frameworks
            .iter()
            .map(|d| (d.name.as_str(), d.version.as_str()))
            .collect();
        assert_eq!(names, vec![("fastapi", "0.115.6")]);
    }

    #[test]
    fn skips_manifest_larger_than_1_mib() {
        let t = tempfile::tempdir().unwrap();
        // 맨 앞에 fastapi가 있지만 전체가 2 MiB라서 읽지 않고 건너뜁니다.
        let body = format!("fastapi==1.0\n#{}\n", "x".repeat(2 * 1024 * 1024));
        write(t.path(), "requirements.txt", &body);
        let s = detect_stack(&Source::Folder(t.path().into())).unwrap();
        assert!(s.frameworks.is_empty(), "{:?}", s.frameworks);
    }

    #[test]
    fn symlink_loop_does_not_hang() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("loop")).unwrap();
        std::os::unix::fs::symlink(".", t.path().join("loop/self")).unwrap();
        assert!(detect_stack(&Source::Folder(t.path().into())).is_ok());
    }

    #[test]
    fn url_specs_never_leak_into_version() {
        let t = tempfile::tempdir().unwrap();
        write(
            t.path(),
            "requirements.txt",
            "fastapi @ https://user:tok@host/x.whl\n",
        );
        write(
            t.path(),
            "package.json",
            r#"{"dependencies":{"next":"git+https://user:tok@github.com/o/r.git","react":"latest",
            "vite":"16.1.6@https://user:tok@github.com/o/r.git"}}"#,
        );
        let s = detect_stack(&Source::Folder(t.path().into())).unwrap();
        let versions: Vec<(&str, &str)> = s
            .frameworks
            .iter()
            .map(|d| (d.name.as_str(), d.version.as_str()))
            .collect();
        assert!(versions.contains(&("fastapi", "url")));
        assert!(versions.contains(&("next", "url")));
        assert!(versions.contains(&("vite", "url")));
        // URL이 아닌 원문(latest)은 그대로 남습니다.
        assert!(versions.contains(&("react", "latest")));
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("tok") && !json.contains("user:"));
    }

    #[test]
    fn the_stack_is_the_same_from_a_folder_and_from_its_commit() {
        let t = tempfile::tempdir().unwrap();
        crate::testutil::git_cmd(t.path(), &["init", "-q"]);
        let commit = crate::testutil::commit_all(
            t.path(),
            &[
                (
                    "package.json",
                    r#"{"dependencies":{"next":"16.1.6","react":"^19.2.3"}}"#,
                ),
                ("requirements.txt", "fastapi==0.115.6\n"),
                (".nvmrc", "v20.11.0\n"),
                ("svc/go.mod", "module example.com/svc\n\ngo 1.24.3\n"),
                ("svc/go.sum", "golang.org/x/net v0.30.0 h1:abc=\n"),
                ("Dockerfile", "FROM node:20-alpine\n"),
            ],
        );
        let from_folder = detect_stack(&Source::Folder(t.path().into())).unwrap();
        let from_commit = detect_stack(&Source::Tree(TreeSource {
            repo: t.path().into(),
            commit,
            prefix: String::new(),
        }))
        .unwrap();
        // 런타임·프레임워크·lock 파일 모두 순서까지 같습니다.
        assert_eq!(from_folder, from_commit);
        // 둘 다 비어서 같은 것이 아닙니다.
        let rt: Vec<(Runtime, &str, &str)> = from_commit
            .runtimes
            .iter()
            .map(|r| (r.runtime, r.version.as_str(), r.source.as_str()))
            .collect();
        assert_eq!(
            rt,
            vec![
                (Runtime::Node, "20.11.0", ".nvmrc"),
                (Runtime::Node, "20", "Dockerfile"),
                (Runtime::Go, "1.24.3", "svc/go.mod"),
            ]
        );
        let fw: Vec<(&str, &str)> = from_commit
            .frameworks
            .iter()
            .map(|d| (d.name.as_str(), d.version.as_str()))
            .collect();
        assert_eq!(
            fw,
            vec![
                ("next", "16.1.6"),
                ("react", "19.2.3"),
                ("fastapi", "0.115.6")
            ]
        );
        assert_eq!(
            from_commit.lockfiles,
            vec!["requirements.txt", "svc/go.sum"]
        );
    }

    #[test]
    fn non_version_specs_become_other() {
        // 버전 글자로만 된 원문(latest, *)은 그대로, 그 밖의 글자가 섞이면 "other"입니다.
        assert_eq!(dep_version("latest"), "latest");
        assert_eq!(dep_version("*"), "*");
        assert_eq!(dep_version("workspace:*"), "other");
        assert_eq!(dep_version("/srv/demo/vendor/react"), "other");
        assert_eq!(dep_version("next || 15"), "other");
        // URL·VCS 주소는 전과 같이 "url"입니다.
        assert_eq!(dep_version("file:../vendor/react"), "url");
        assert_eq!(dep_version("^19.2.3"), "19.2.3");
    }
}
