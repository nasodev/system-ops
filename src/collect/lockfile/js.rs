// npm·pnpm·yarn lock 파일을 읽습니다.
// 받아온 주소(resolved·tarball)는 토큰이 들어 있을 수 있어서, 공개 레지스트리인지 판단만 하고 버립니다.

use serde_json::Value;

use super::{Ecosystem, Package, is_private_url};

// 공개 npm 레지스트리 호스트입니다.
const PUBLIC_REGISTRY_HOSTS: [&str; 2] = ["registry.npmjs.org", "registry.yarnpkg.com"];

// resolved가 없으면 비공개로 봅니다.
// 사내 레지스트리는 `omit-lockfile-registry-resolved` 설정으로 주소를 빼고 쓰는 일이 있어서,
// 주소가 없으면 어디서 받았는지 알 수 없기 때문입니다.
fn is_private_resolved(resolved: Option<&str>) -> bool {
    match resolved {
        Some(url) => is_private_url(url, &PUBLIC_REGISTRY_HOSTS),
        None => true,
    }
}

fn npm_package(name: &str, version: &str, source: &str, private: bool) -> Package {
    Package {
        ecosystem: Ecosystem::Npm,
        name: name.to_string(),
        version: version.to_string(),
        source: source.to_string(),
        private,
    }
}

// package-lock.json을 읽습니다. v2·v3는 `packages`, v1은 `dependencies`를 봅니다.
// 형식이 깨졌으면 빈 목록입니다.
pub fn parse_package_lock(text: &str, source: &str) -> Vec<Package> {
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(packages) = root.get("packages").and_then(Value::as_object) {
        for (key, entry) in packages {
            // 루트("")와 작업 공간 폴더(packages/web)처럼 node_modules가 없는 키는 건너뜁니다.
            let Some(pos) = key.rfind("node_modules/") else {
                continue;
            };
            let name = &key[pos + "node_modules/".len()..];
            push_npm_entry(name, entry, source, &mut out);
        }
    } else if let Some(deps) = root.get("dependencies").and_then(Value::as_object) {
        collect_v1_dependencies(deps, source, &mut out);
    }
    out
}

// v1의 `dependencies`는 안쪽에 또 `dependencies`가 있어서 재귀로 읽습니다.
fn collect_v1_dependencies(
    deps: &serde_json::Map<String, Value>,
    source: &str,
    out: &mut Vec<Package>,
) {
    for (name, entry) in deps {
        push_npm_entry(name, entry, source, out);
        if let Some(inner) = entry.get("dependencies").and_then(Value::as_object) {
            collect_v1_dependencies(inner, source, out);
        }
    }
}

// 항목 하나를 목록에 더합니다. 링크·file: 항목, 묶여 온 항목, 버전 없는 항목은 건너뜁니다.
fn push_npm_entry(name: &str, entry: &Value, source: &str, out: &mut Vec<Package>) {
    // 다른 패키지 안에 묶여 온(bundled) 항목은 따로 받은 것이 아니라 resolved가 없습니다. 아예 담지 않습니다.
    // (v2·v3은 `inBundle`, v1은 `bundled`로 표시합니다)
    let is_bundled = entry.get("inBundle").and_then(Value::as_bool) == Some(true)
        || entry.get("bundled").and_then(Value::as_bool) == Some(true);
    if is_bundled {
        return;
    }
    let Some(version) = entry.get("version").and_then(Value::as_str) else {
        return;
    };
    let resolved = entry.get("resolved").and_then(Value::as_str);
    let is_link = entry.get("link").and_then(Value::as_bool) == Some(true);
    let is_file = resolved.is_some_and(|r| r.starts_with("file:")) || version.starts_with("file:");
    if is_link || is_file {
        return;
    }
    // v1은 git·tarball 의존성의 version에 주소를 적습니다. 숫자로 시작하지 않거나 `:`·`/`가 있으면
    // 레지스트리 버전이 아니므로 비공개로 보고, 주소(토큰이 있을 수 있음)는 버리고 "url"만 남깁니다.
    let not_a_version = !version.starts_with(|c: char| c.is_ascii_digit())
        || version.contains(':')
        || version.contains('/');
    if not_a_version {
        out.push(npm_package(name, "url", source, true));
        return;
    }
    out.push(npm_package(
        name,
        version,
        source,
        is_private_resolved(resolved),
    ));
}

// pnpm-lock.yaml을 줄 단위로 읽습니다. (YAML 크레이트 없이)
// 최상위 `packages:` 아래 들여쓰기 2칸 키가 패키지이고, 그 안의 `tarball:` 주소로 비공개를 판단합니다.
pub fn parse_pnpm_lock(text: &str, source: &str) -> Vec<Package> {
    let mut out: Vec<Package> = Vec::new();
    let mut in_packages = false;
    // 현재 항목이 올바른 패키지일 때만 true입니다. (tarball 줄을 어느 패키지에 붙일지 정합니다)
    let mut in_entry = false;
    for line in text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent == 0 {
            in_packages = line.trim_end() == "packages:";
            in_entry = false;
            continue;
        }
        if !in_packages {
            continue;
        }
        if indent == 2 {
            in_entry = false;
            if let Some((name, version)) = line.trim().strip_suffix(':').and_then(split_pnpm_key) {
                out.push(npm_package(&name, &version, source, false));
                in_entry = true;
            }
        } else if in_entry {
            // 이 항목 안에 비공개 주소의 tarball이 있으면 방금 더한 패키지를 비공개로 바꿉니다.
            let private_tarball =
                tarball_url(line).is_some_and(|url| is_private_url(url, &PUBLIC_REGISTRY_HOSTS));
            if let (true, Some(last)) = (private_tarball, out.last_mut()) {
                last.private = true;
            }
        }
    }
    out
}

// pnpm 키(`/name@1.2.3`, `'@scope/name@1.2.3'`, `name@1.2.3(peer@1)`)를 (이름, 버전)으로 나눕니다.
fn split_pnpm_key(key: &str) -> Option<(String, String)> {
    let key = key.trim_matches(['\'', '"']);
    let key = key.strip_prefix('/').unwrap_or(key);
    // `(peer…)` 접미사는 버리고, 마지막 `@`로 이름과 버전을 가릅니다.
    let key = key.split('(').next().unwrap_or("");
    let at = key.rfind('@')?;
    // @가 맨 앞이면 `@scope/name`만 있고 버전이 없는 키입니다.
    if at == 0 {
        return None;
    }
    let (name, version) = (&key[..at], &key[at + 1..]);
    // 버전은 숫자로 시작해야 합니다. (`foo@file:../x` 같은 로컬 항목을 거릅니다)
    if !version.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    Some((name.to_string(), version.to_string()))
}

// `resolution: {integrity: ..., tarball: https://...}` 같은 줄에서 tarball 주소를 꺼냅니다.
fn tarball_url(line: &str) -> Option<&str> {
    let (_, rest) = line.split_once("tarball:")?;
    let rest = rest.trim_start();
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    Some(rest[..end].trim().trim_matches(['\'', '"']))
}

// yarn 항목 하나를 모으는 중간 상태입니다.
#[derive(Default)]
struct YarnEntry {
    name: String,
    skip: bool,
    version: Option<String>,
    // v1의 `resolved "url"`
    resolved: Option<String>,
    // berry의 `resolution: "name@npm:1.2.3"`
    resolution: Option<String>,
}

// 이 접두사로 시작하는 범위(descriptor)는 레지스트리 패키지가 아니라서 건너뜁니다.
// patch:는 npm 항목에 덧씌운 것이라 같은 패키지가 이미 따로 있습니다.
const YARN_SKIPPED: [&str; 5] = ["workspace:", "link:", "portal:", "file:", "patch:"];

// yarn.lock(v1과 berry)을 줄 단위로 읽습니다.
pub fn parse_yarn_lock(text: &str, source: &str) -> Vec<Package> {
    let mut out = Vec::new();
    let mut current: Option<YarnEntry> = None;
    for line in text.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        if !line.starts_with(' ') {
            // 들여쓰기 없는 줄은 새 항목의 머리줄입니다. 이전 항목을 마무리합니다.
            finish_yarn_entry(current.take(), source, &mut out);
            current = parse_yarn_header(line);
            continue;
        }
        let Some(entry) = current.as_mut() else {
            continue;
        };
        // 항목의 직접 속성(들여쓰기 2칸)만 봅니다. 의존성 목록 안의 줄은 무시합니다.
        let Some(prop) = line.strip_prefix("  ").filter(|p| !p.starts_with(' ')) else {
            continue;
        };
        if let Some(v) = prop.strip_prefix("version ") {
            entry.version = Some(unquote(v));
        } else if let Some(v) = prop.strip_prefix("version:") {
            entry.version = Some(unquote(v));
        } else if let Some(v) = prop.strip_prefix("resolved ") {
            entry.resolved = Some(unquote(v));
        } else if let Some(v) = prop.strip_prefix("resolution:") {
            let resolution = unquote(v);
            if has_skipped_descriptor(&resolution) {
                entry.skip = true;
            }
            entry.resolution = Some(resolution);
        }
    }
    finish_yarn_entry(current.take(), source, &mut out);
    out
}

fn unquote(value: &str) -> String {
    value.trim().trim_matches('"').to_string()
}

// 머리줄(`"a@^1", a@^1.0.1:`)에서 이름을 꺼냅니다. 머리줄이 아니면 None입니다.
fn parse_yarn_header(line: &str) -> Option<YarnEntry> {
    let head = line.trim_end().strip_suffix(':')?;
    // berry의 메타 정보 블록은 패키지가 아닙니다.
    if head.trim_matches('"') == "__metadata" {
        return None;
    }
    let first = head.split(',').next()?.trim().trim_matches('"');
    // 이름은 첫 항목에서 이름과 범위를 가르는 `@` 앞입니다. 맨 앞 `@`는 `@scope/name`의 것이라 건너뜁니다.
    // (범위 안에 `@`가 또 있어도(`git@host`) 처음 것에서 자르면 이름이 정확합니다)
    let at = first.get(1..)?.find('@')? + 1;
    Some(YarnEntry {
        name: first[..at].to_string(),
        skip: has_skipped_descriptor(first),
        ..YarnEntry::default()
    })
}

// `name@workspace:.`처럼 건너뛸 종류의 범위가 들어 있는지 봅니다.
fn has_skipped_descriptor(text: &str) -> bool {
    YARN_SKIPPED
        .iter()
        .any(|prefix| text.contains(&format!("@{prefix}")))
}

fn finish_yarn_entry(entry: Option<YarnEntry>, source: &str, out: &mut Vec<Package>) {
    let Some(entry) = entry else { return };
    let Some(version) = entry.version else { return };
    if entry.skip {
        return;
    }
    let private = match (&entry.resolution, &entry.resolved) {
        // berry: resolution에 `@npm:`이 있으면 npm 레지스트리 패키지입니다.
        (Some(resolution), _) => !resolution.contains("@npm:"),
        // v1: 받아온 주소로 판단합니다.
        (None, Some(url)) => is_private_url(url, &PUBLIC_REGISTRY_HOSTS),
        // resolved 줄이 없으면 어디서 받았는지 알 수 없으므로 비공개입니다.
        (None, None) => true,
    };
    out.push(npm_package(&entry.name, &version, source, private));
}

// npm scope 이름으로 쓸 수 있는 글자(영문·숫자·`-`·`_`·`.`)인지 봅니다. `.`으로 시작할 수 없습니다.
fn is_scope_name(scope: &str) -> bool {
    !scope.is_empty()
        && scope.len() <= 214
        && !scope.starts_with('.')
        && scope
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

// scope 이름을 `@scope/` 패턴으로 만듭니다. scope가 붙은 npm 이름은 소문자뿐이라 소문자로 맞춥니다.
fn scope_pattern(scope: &str) -> Option<String> {
    is_scope_name(scope).then(|| format!("@{}/", scope.to_ascii_lowercase()))
}

// `.npmrc`에서 `@{scope}:registry=…` 줄을 찾아 `@{scope}/` 패턴 목록을 돌려줍니다.
// `=` 앞의 열쇠만 보고, 값(주소·토큰)은 읽지도 남기지도 않습니다.
pub fn npmrc_scopes(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        // split_once: 처음 나오는 `=`에서 둘로 나눕니다. 뒤쪽(값)은 `_`로 받아 바로 버립니다.
        // (`;`·`#` 주석 줄은 열쇠가 `@`로 시작하지 않아 저절로 걸러집니다)
        let Some((key, _)) = line.split_once('=') else {
            continue;
        };
        let scope = key
            .trim()
            .strip_prefix('@')
            .and_then(|rest| rest.strip_suffix(":registry"));
        if let Some(pattern) = scope.and_then(scope_pattern) {
            out.push(pattern);
        }
    }
    out
}

// `.yarnrc.yml`의 최상위 `npmScopes:` 아래, 들여쓰기 2칸 열쇠(`corp:`)를 `@corp/` 패턴으로 돌려줍니다.
// 열쇠만 보고, 그 아래 값(npmRegistryServer·npmAuthToken 등)은 읽지 않습니다. (YAML 크레이트 없이 줄 단위)
pub fn yarnrc_scopes(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_scopes = false;
    for line in text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent == 0 {
            in_scopes = line.trim_end() == "npmScopes:";
            continue;
        }
        if !in_scopes || indent != 2 {
            continue;
        }
        // 열쇠는 첫 `:` 앞입니다. 따옴표와 앞의 `@`는 떼어 냅니다.
        let Some((key, _)) = line.trim().split_once(':') else {
            continue;
        };
        let scope = key.trim().trim_matches(['"', '\'']);
        let scope = scope.strip_prefix('@').unwrap_or(scope);
        if let Some(pattern) = scope_pattern(scope) {
            out.push(pattern);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // (이름, 버전, 비공개 여부)만 뽑아 비교하기 쉽게 만듭니다.
    fn brief(pkgs: &[Package]) -> Vec<(&str, &str, bool)> {
        pkgs.iter()
            .map(|p| (p.name.as_str(), p.version.as_str(), p.private))
            .collect()
    }

    // serde_json은 키를 이름순으로 돌려주므로 결과도 이름순입니다. (npm이 쓰는 순서와 같습니다)
    #[test]
    fn reads_package_lock_v3_with_scoped_and_nested_names() {
        let text = r#"{
            "name": "demo", "lockfileVersion": 3,
            "packages": {
                "": {"name": "demo", "version": "1.0.0"},
                "node_modules/@types/node": {"version": "22.10.2", "resolved": "https://registry.npmjs.org/@types/node/-/node-22.10.2.tgz"},
                "node_modules/a": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/a/-/a-1.0.0.tgz"},
                "node_modules/a/node_modules/b": {"version": "2.0.0", "resolved": "https://registry.npmjs.org/b/-/b-2.0.0.tgz"},
                "node_modules/a/node_modules/@types/c": {"version": "3.0.0", "resolved": "https://registry.npmjs.org/@types/c/-/c-3.0.0.tgz"},
                "packages/web": {"version": "0.0.1"}
            }
        }"#;
        let pkgs = parse_package_lock(text, "package-lock.json");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("@types/node", "22.10.2", false),
                ("a", "1.0.0", false),
                ("@types/c", "3.0.0", false),
                ("b", "2.0.0", false),
            ]
        );
        assert!(pkgs.iter().all(|p| p.source == "package-lock.json"));
        assert!(
            pkgs.iter()
                .all(|p| p.ecosystem == super::super::Ecosystem::Npm)
        );
    }

    #[test]
    fn reads_package_lock_v1_dependencies() {
        let text = r#"{
            "lockfileVersion": 1,
            "dependencies": {
                "left-pad": {"version": "1.3.0", "resolved": "https://registry.npmjs.org/left-pad/-/left-pad-1.3.0.tgz",
                    "dependencies": {
                        "inner": {"version": "0.1.0", "resolved": "https://registry.npmjs.org/inner/-/inner-0.1.0.tgz",
                            "dependencies": {"deep": {"version": "0.0.1", "resolved": "https://registry.npmjs.org/deep/-/deep-0.0.1.tgz"}}}
                    }},
                "@scope/pkg": {"version": "2.0.0", "resolved": "https://registry.npmjs.org/@scope/pkg/-/pkg-2.0.0.tgz"},
                "local": {"version": "file:../local"}
            }
        }"#;
        let pkgs = parse_package_lock(text, "package-lock.json");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("@scope/pkg", "2.0.0", false),
                ("left-pad", "1.3.0", false),
                ("inner", "0.1.0", false),
                ("deep", "0.0.1", false),
            ]
        );
    }

    #[test]
    fn private_resolved_hosts_are_marked() {
        let text = r#"{
            "lockfileVersion": 3,
            "packages": {
                "node_modules/@corp/ui": {"version": "1.0.0", "resolved": "https://npm.corp.example/@corp/ui/-/ui-1.0.0.tgz"},
                "node_modules/react": {"version": "19.2.3", "resolved": "https://registry.npmjs.org/react/-/react-19.2.3.tgz"},
                "node_modules/old": {"version": "1.0.0", "resolved": "https://registry.yarnpkg.com/old/-/old-1.0.0.tgz"},
                "node_modules/shared": {"version": "1.0.0"},
                "node_modules/linked": {"version": "1.0.0", "resolved": "../linked", "link": true},
                "node_modules/local": {"version": "1.0.0", "resolved": "file:../local"},
                "node_modules/tok": {"version": "1.0.0", "resolved": "https://user:secret@registry.npmjs.org:443/tok/-/tok-1.0.0.tgz"},
                "node_modules/sneaky": {"version": "1.0.0", "resolved": "https://registry.npmjs.org@evil.example/sneaky.tgz"},
                "node_modules/upper": {"version": "1.0.0", "resolved": "HTTPS://Registry.NPMJS.org/upper.tgz?x=1"},
                "node_modules/path": {"version": "1.0.0", "resolved": "https://mirror.example/registry.npmjs.org/path.tgz"},
                "node_modules/slash": {"version": "1.0.0", "resolved": "https://evil.example\\@registry.npmjs.org/x"},
                "node_modules/ftp": {"version": "1.0.0", "resolved": "ftp://registry.npmjs.org/x"}
            }
        }"#;
        let pkgs = parse_package_lock(text, "package-lock.json");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("@corp/ui", "1.0.0", true),
                ("ftp", "1.0.0", true),
                ("old", "1.0.0", false),
                ("path", "1.0.0", true),
                ("react", "19.2.3", false),
                // resolved가 없으면 비공개입니다.
                ("shared", "1.0.0", true),
                ("slash", "1.0.0", true),
                ("sneaky", "1.0.0", true),
                ("tok", "1.0.0", false),
                ("upper", "1.0.0", false),
            ]
        );
    }

    #[test]
    fn npm_v1_git_dependency_is_private() {
        let text = r#"{
            "lockfileVersion": 1,
            "dependencies": {
                "git-lib": {"version": "git+ssh://git@github.com/corp/lib.git#abc123"},
                "tar-lib": {"version": "https://user:tok3n@files.corp.example/lib-1.0.0.tgz"},
                "gh-lib": {"version": "github:corp/lib#abc"},
                "plain": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/plain/-/plain-1.0.0.tgz"}
            }
        }"#;
        let pkgs = parse_package_lock(text, "package-lock.json");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("gh-lib", "url", true),
                ("git-lib", "url", true),
                ("plain", "1.0.0", false),
                ("tar-lib", "url", true),
            ]
        );
        let dump = format!("{pkgs:?}");
        assert!(
            !dump.contains("tok3n") && !dump.contains("github.com"),
            "{dump}"
        );
        // v2·v3의 packages 항목도 같게 다룹니다.
        let v3 = r#"{"lockfileVersion": 3, "packages": {
            "node_modules/git-lib": {"version": "git+ssh://git@github.com/corp/lib.git#abc"}}}"#;
        assert_eq!(
            brief(&parse_package_lock(v3, "package-lock.json")),
            vec![("git-lib", "url", true)]
        );
    }

    #[test]
    fn private_package_never_carries_resolved_url() {
        let text = r#"{"lockfileVersion": 3, "packages": {
            "node_modules/@corp/ui": {"version": "1.0.0", "resolved": "https://user:tok3n@npm.corp.example/ui.tgz"}}}"#;
        let pkgs = parse_package_lock(text, "package-lock.json");
        let dump = format!("{pkgs:?}");
        assert!(!dump.contains("tok3n"), "{dump}");
        assert!(!dump.contains("npm.corp.example"), "{dump}");
    }

    #[test]
    fn missing_resolved_is_private() {
        // npm v3: resolved가 없으면 어디서 받았는지 알 수 없으므로 비공개입니다.
        // 묶여 온(inBundle) 항목은 따로 받은 것이 아니라서 아예 건너뜁니다.
        let v3 = r#"{"lockfileVersion": 3, "packages": {
            "node_modules/demo-private-sdk": {"version": "2.1.0"},
            "node_modules/react": {"version": "19.2.3", "resolved": "https://registry.npmjs.org/react/-/react-19.2.3.tgz"},
            "node_modules/react/node_modules/packed": {"version": "1.0.0", "inBundle": true}
        }}"#;
        assert_eq!(
            brief(&parse_package_lock(v3, "package-lock.json")),
            vec![
                ("demo-private-sdk", "2.1.0", true),
                ("react", "19.2.3", false),
            ]
        );
        // npm v1: 같은 규칙이고, 묶여 온 항목은 bundled로 표시됩니다.
        let v1 = r#"{"lockfileVersion": 1, "dependencies": {
            "demo-private-sdk": {"version": "2.1.0"},
            "left-pad": {"version": "1.3.0", "resolved": "https://registry.npmjs.org/left-pad/-/left-pad-1.3.0.tgz",
                "dependencies": {"packed": {"version": "1.0.0", "bundled": true}}}
        }}"#;
        assert_eq!(
            brief(&parse_package_lock(v1, "package-lock.json")),
            vec![
                ("demo-private-sdk", "2.1.0", true),
                ("left-pad", "1.3.0", false),
            ]
        );
        // yarn v1: resolved 줄이 없으면 비공개입니다.
        let yarn = r#"# yarn lockfile v1

demo-private-sdk@^2.0.0:
  version "2.1.0"

lodash@^4.17.0:
  version "4.17.21"
  resolved "https://registry.yarnpkg.com/lodash/-/lodash-4.17.21.tgz#def"
"#;
        assert_eq!(
            brief(&parse_yarn_lock(yarn, "yarn.lock")),
            vec![
                ("demo-private-sdk", "2.1.0", true),
                ("lodash", "4.17.21", false),
            ]
        );
    }

    #[test]
    fn broken_package_lock_gives_empty_list() {
        assert!(parse_package_lock("{ not json", "package-lock.json").is_empty());
        assert!(parse_package_lock("[]", "package-lock.json").is_empty());
    }

    #[test]
    fn reads_pnpm_lock_v6_and_v9_keys() {
        let text = "\
lockfileVersion: '9.0'

importers:
  .:
    dependencies:
      next:
        specifier: ^16.1.6
        version: 16.1.6(react@19.2.3)

packages:

  '@types/node@22.10.2':
    resolution: {integrity: sha512-aaa}

  /react@19.2.3:
    resolution: {integrity: sha512-bbb}
    engines: {node: '>=0.10.0'}

  next@16.1.6(react@19.2.3):
    resolution: {integrity: sha512-ccc}

  '@corp/ui@1.0.0':
    resolution: {integrity: sha512-ddd, tarball: https://npm.corp.example/@corp/ui/-/ui-1.0.0.tgz}

  pub@2.0.0:
    resolution: {integrity: sha512-eee, tarball: https://registry.npmjs.org/pub/-/pub-2.0.0.tgz}

snapshots:

  next@16.1.6(react@19.2.3):
    dependencies:
      react: 19.2.3

  ignored@9.9.9:
    optional: true
";
        let pkgs = parse_pnpm_lock(text, "pnpm-lock.yaml");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("@types/node", "22.10.2", false),
                ("react", "19.2.3", false),
                ("next", "16.1.6", false),
                ("@corp/ui", "1.0.0", true),
                ("pub", "2.0.0", false),
            ]
        );
        assert!(pkgs.iter().all(|p| p.source == "pnpm-lock.yaml"));
    }

    #[test]
    fn pnpm_tarball_marks_only_its_own_entry() {
        let text = "\
packages:
  /a@1.0.0:
    resolution: {tarball: https://npm.corp.example/a.tgz}
  /b@1.0.0:
    resolution: {integrity: sha512-x}
";
        let pkgs = parse_pnpm_lock(text, "pnpm-lock.yaml");
        assert_eq!(
            brief(&pkgs),
            vec![("a", "1.0.0", true), ("b", "1.0.0", false)]
        );
    }

    #[test]
    fn reads_yarn_v1_and_berry() {
        let v1 = r#"# yarn lockfile v1


"@babel/core@^7.0.0", "@babel/core@^7.1.0":
  version "7.1.0"
  resolved "https://registry.yarnpkg.com/@babel/core/-/core-7.1.0.tgz#abc"
  dependencies:
    lodash "^4.0.0"

lodash@^4.0.0, lodash@^4.17.0:
  version "4.17.21"
  resolved "https://registry.yarnpkg.com/lodash/-/lodash-4.17.21.tgz#def"

"@corp/ui@^1.0.0":
  version "1.2.3"
  resolved "https://npm.corp.example/@corp/ui/-/ui-1.2.3.tgz#ghi"

local@file:../local:
  version "0.0.0"
"#;
        let pkgs = parse_yarn_lock(v1, "yarn.lock");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("@babel/core", "7.1.0", false),
                ("lodash", "4.17.21", false),
                ("@corp/ui", "1.2.3", true),
            ]
        );

        let berry = r#"# This file is generated by running "yarn install"

__metadata:
  version: 8
  cacheKey: 10c0

"@types/node@npm:^22.0.0":
  version: 22.10.2
  resolution: "@types/node@npm:22.10.2"
  checksum: abc

"next@npm:^16.1.6":
  version: 16.1.6
  resolution: "next@npm:16.1.6"

"@corp/ui@git+ssh://git@git.corp.example/ui.git#commit=abc":
  version: 1.0.0
  resolution: "@corp/ui@git+ssh://git@git.corp.example/ui.git#commit=abc"

"demo@workspace:.":
  version: 0.0.0-use.local
  resolution: "demo@workspace:."

"tool@link:../tool::locator=demo%40workspace%3A.":
  version: 0.0.0-use.local
  resolution: "tool@link:../tool::locator=demo%40workspace%3A."

"resolve@patch:resolve@npm%3A^1.1.7#optional!builtin<compat/resolve>":
  version: 1.22.0
  resolution: "resolve@patch:resolve@npm%3A1.22.0#optional!builtin<compat/resolve>::version=1.22.0&hash=c3c19d"
"#;
        let pkgs = parse_yarn_lock(berry, "yarn.lock");
        assert_eq!(
            brief(&pkgs),
            vec![
                ("@types/node", "22.10.2", false),
                ("next", "16.1.6", false),
                ("@corp/ui", "1.0.0", true),
            ]
        );
    }

    #[test]
    fn yarn_skips_portal_and_file_entries() {
        let text = r#"
"a@portal:../a":
  version: 0.0.0-use.local
  resolution: "a@portal:../a::locator=demo%40workspace%3A."

"b@file:../b":
  version: 0.0.0-use.local
  resolution: "b@file:../b#../b::hash=1&locator=demo%40workspace%3A."

"c@npm:^1.0.0":
  version: 1.0.0
  resolution: "c@npm:1.0.0"
"#;
        let pkgs = parse_yarn_lock(text, "yarn.lock");
        assert_eq!(brief(&pkgs), vec![("c", "1.0.0", false)]);
    }
}
