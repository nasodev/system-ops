// 등록한 장비(이 장비와 ssh로 읽은 다른 장비)에 깔린 프로그램의 최신 버전을 채우고, 뒤처짐·지원 종료·버전을 읽지 못함을 안내하고 깔린 버전의 알려진 취약점을 알리는 규칙입니다.
// 안내만 하고 실행은 하지 않습니다. 결과는 그 장비의 구분(company/personal)을 따릅니다.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, NaiveDate, Utc};
use sha2::{Digest, Sha256};

use crate::collect::device::{AheadOf, ProgramEnded, ProgramStatus, ProgramVersion, Updatable};
use crate::collect::lockfile::{Ecosystem, PackageKey, matches_private_pattern};
use crate::config::{Config, DeviceEntry, ItemKind, SourceSpec, parse_source};
use crate::guide::update_command;
use crate::lookup::endoflife::{
    Cycle, EolDate, fetch_cycles, fetch_written_cycles, find_cycle, is_ended,
};
use crate::lookup::osv::{VulnAnswer, VulnGroup, VulnSeverity};
use crate::lookup::registry::{
    Refetch, github_latest_release, github_latest_release_refetch, npm_latest, npm_latest_refetch,
};
use crate::lookup::{GITHUB, NPM};
use crate::model::{Category, Finding, Menu, ProgramVuln, Scope, Severity};
use crate::net::Net;
use crate::report::{
    BotMark, BotRecord, Install, InstallKind, ProgramProblem, UPDATE_FAILED, UpdateKind, UpdateLog,
    UpdateLogState, UpdateRecord, UpdateResult, reached, read_version,
};
use crate::rules::vuln::{grade, highest_fixed, vuln_lines};
use crate::update::line::shown_name;
use crate::update::version::Exact3;
use crate::versions::{Lag, compare_versions, lag, version_parts};

// 프로그램이 깔린 장비입니다. finding의 id(`program.outdated:{장비}/{이름}`)·범위·제목이 장비마다 다릅니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgramHost {
    // 등록한 장비입니다(이 장비든 ssh로 읽은 다른 장비든). 결과 이름과 제목은 등록한 이름, 범위는 등록한 구분을 따릅니다.
    // (장비 정보는 그 구분의 보고서에만 들어갑니다)
    This { name: String, scope: Scope },
}

impl ProgramHost {
    // 등록한 장비 항목으로 만듭니다.
    pub fn of(device: &DeviceEntry) -> ProgramHost {
        ProgramHost::This {
            name: device.name.clone(),
            scope: device.scope,
        }
    }

    // 결과의 범위입니다. 그 장비의 구분입니다.
    pub fn scope(&self) -> Scope {
        match self {
            ProgramHost::This { scope, .. } => *scope,
        }
    }

    // finding id와 host 칸에 쓰는 이름입니다.
    fn name(&self) -> &str {
        match self {
            ProgramHost::This { name, .. } => name,
        }
    }

    // 제목에 쓰는 이름입니다.
    fn label(&self) -> &str {
        match self {
            ProgramHost::This { name, .. } => name,
        }
    }
}

// 프로그램의 최신 버전을 어디서 알아내는지 나타냅니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgramSource {
    // npm 패키지 이름
    Npm(String),
    // endoflife.date 제품 이름
    EndOfLife(String),
    // GitHub 저장소 (owner/name)
    GithubRelease(String),
    Unknown,
}

// 코드가 아는 표의 한 줄입니다. 읽는 곳은 항목의 칸에 적는 꼴(`npm:<패키지>`, `github:<주인>/<저장소>`,
// `endoflife:<제품>`)로 둡니다.
struct KnownRow {
    // 프로그램 이름입니다.
    name: &'static str,
    // 이름으로 정해지는 곳입니다.
    source: &'static str,
    // 이름과 설치 방법으로 정해지는 곳입니다. 줄의 설치 방법이 여기에 있으면 source보다 먼저이고, 갈래가 없으면 빈 목록입니다.
    by_install: &'static [(InstallKind, &'static str)],
    // 데몬을 지닌 프로그램의 줄이면 참입니다. (올리는 명령이 건너뜁니다)
    daemon: bool,
}

// 코드가 아는 프로그램의 읽는 곳입니다. (항목에 적은 곳이 없을 때 씁니다)
const KNOWN_SOURCES: &[KnownRow] = &[
    KnownRow {
        name: "claude",
        source: "npm:@anthropic-ai/claude-code",
        by_install: &[(InstallKind::ClaudeNative, "github:anthropics/claude-code")],
        daemon: false,
    },
    KnownRow {
        name: "codex",
        source: "npm:@openai/codex",
        by_install: &[],
        daemon: false,
    },
    KnownRow {
        name: "pm2",
        source: "npm:pm2",
        by_install: &[],
        daemon: true,
    },
    KnownRow {
        name: "node",
        source: "endoflife:nodejs",
        by_install: &[],
        daemon: false,
    },
    KnownRow {
        name: "python3",
        source: "endoflife:python",
        by_install: &[],
        daemon: false,
    },
    KnownRow {
        name: "docker",
        source: "endoflife:docker-engine",
        by_install: &[],
        daemon: false,
    },
    KnownRow {
        name: "gh",
        source: "github:cli/cli",
        by_install: &[],
        daemon: false,
    },
    KnownRow {
        name: "rustc",
        source: "github:rust-lang/rust",
        by_install: &[],
        daemon: false,
    },
];

// 올리는 명령 줄의 세 방법입니다. 실제로 도는 줄은 src/reach/update.sh에 고정 글 셋으로 적혀 있고, 정적 시험
// command_lines_equal_the_install_table(reach::update)이 그 셋을 이 표의 줄(script_line)과 글자 그대로 견줍니다.
// NpmException은 설치 방법 표가 내지 않습니다. 3일 대기의 보안 예외로 고른 npm 전역 버전에만 쓰는 줄이고,
// NpmGlobal의 줄에 그 꾸러미를 나이 검사에서 빼는 낱말 하나가 더 붙습니다. 그 뒤의 `{pieces}` 자리에는 장비가 다시 본
// 조각마다 같은 꼴의 낱말이 하나씩 더 붙습니다. 조각이 없으면 그 자리는 낱말이 되지 않아 전과 같은 줄입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    ClaudeNative,
    NpmGlobal,
    NpmException,
}

impl Method {
    // 장비의 글에서 방법을 가리키는 번호입니다.
    pub fn number(self) -> u8 {
        match self {
            Method::ClaudeNative => 1,
            Method::NpmGlobal => 2,
            Method::NpmException => 3,
        }
    }

    #[cfg(test)]
    pub fn from_number(n: u8) -> Option<Method> {
        match n {
            1 => Some(Method::ClaudeNative),
            2 => Some(Method::NpmGlobal),
            3 => Some(Method::NpmException),
            _ => None,
        }
    }

    // 명령 줄의 낱말입니다. `{...}`는 값이 들어갈 자리 이름입니다.
    // `{pieces}`만은 낱말 하나의 자리가 아닙니다. 조각마다 `--min-release-age-exclude=<조각>` 낱말 하나가 들어가고, 조각이 없으면 아무것도 들어가지 않습니다.
    #[cfg(test)]
    pub fn words(self) -> &'static [&'static str] {
        match self {
            Method::ClaudeNative => &["{real}", "install", "{version}"],
            Method::NpmGlobal => &[
                "{npm}",
                "install",
                "-g",
                "--prefix",
                "{prefix}",
                "--before={before}",
                "--replace-registry-host=never",
                "--",
                "{package}@{version}",
            ],
            Method::NpmException => &[
                "{npm}",
                "install",
                "-g",
                "--prefix",
                "{prefix}",
                "--before={before}",
                "--min-release-age-exclude={package}",
                "{pieces}",
                "--replace-registry-host=never",
                "--",
                "{package}@{version}",
            ],
        }
    }

    // 장비의 글에 들어갈 한 줄입니다. 자리 이름을 글의 변수로 바꾸고 변수가 든 낱말만 큰따옴표로 쌉니다.
    // 조각의 자리는 글에서 `"$@"`입니다. 그 줄에 닿을 때 남아 있는 낱말은 장비가 다시 본 조각마다의 인자뿐입니다.
    #[cfg(test)]
    pub fn script_line(self) -> String {
        const VARS: [(&str, &str); 7] = [
            ("{real}", "$fqu_r"),
            ("{version}", "$fqu_vn"),
            ("{npm}", "$fqu_npm"),
            ("{prefix}", "$fqu_p"),
            ("{before}", "$fqu_t"),
            ("{package}", "$fqu_pkg"),
            ("{pieces}", "$@"),
        ];
        let words: Vec<String> = self
            .words()
            .iter()
            .map(|word| {
                let mut out = word.to_string();
                for (place, var) in VARS {
                    out = out.replace(place, var);
                }
                if out.contains('$') {
                    format!("\"{out}\"")
                } else {
                    out
                }
            })
            .collect();
        format!("{}) set -- {} ;;", self.number(), words.join(" "))
    }
}

// 설치 방법마다 올리는 방식입니다. (올림 / 안내만 / 알리기만)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upgrade {
    Run(Method),
    Guide,
    Notify,
}

pub struct InstallRow {
    pub kind: InstallKind,
    pub name: &'static str,
    pub upgrade: Upgrade,
}

// 설치 방법 표입니다. `InstallKind`의 차례 그대로 열여섯 줄입니다.
pub const INSTALL_TABLE: [InstallRow; 16] = [
    InstallRow {
        kind: InstallKind::BrewFormula,
        name: "Homebrew 포뮬러",
        upgrade: Upgrade::Guide,
    },
    InstallRow {
        kind: InstallKind::BrewCask,
        name: "Homebrew cask",
        upgrade: Upgrade::Notify,
    },
    InstallRow {
        kind: InstallKind::ClaudeNpmLocal,
        name: "Claude 예전 설치",
        upgrade: Upgrade::Notify,
    },
    InstallRow {
        kind: InstallKind::ClaudeNative,
        name: "Claude 설치 프로그램",
        upgrade: Upgrade::Run(Method::ClaudeNative),
    },
    InstallRow {
        kind: InstallKind::CodexStandalone,
        name: "Codex 설치 프로그램",
        upgrade: Upgrade::Notify,
    },
    InstallRow {
        kind: InstallKind::NpmGlobal,
        name: "npm 전역",
        upgrade: Upgrade::Run(Method::NpmGlobal),
    },
    InstallRow {
        kind: InstallKind::Nvm,
        name: "nvm",
        upgrade: Upgrade::Notify,
    },
    InstallRow {
        kind: InstallKind::Pyenv,
        name: "pyenv",
        upgrade: Upgrade::Notify,
    },
    InstallRow {
        kind: InstallKind::Rustup,
        name: "rustup",
        upgrade: Upgrade::Guide,
    },
    InstallRow {
        kind: InstallKind::Cargo,
        name: "cargo install",
        upgrade: Upgrade::Notify,
    },
    InstallRow {
        kind: InstallKind::App,
        name: "앱",
        upgrade: Upgrade::Notify,
    },
    InstallRow {
        kind: InstallKind::Snap,
        name: "snap",
        upgrade: Upgrade::Notify,
    },
    InstallRow {
        kind: InstallKind::System,
        name: "macOS에 들어 있음",
        upgrade: Upgrade::Notify,
    },
    InstallRow {
        kind: InstallKind::Package,
        name: "시스템 패키지",
        upgrade: Upgrade::Notify,
    },
    InstallRow {
        kind: InstallKind::PlainFile,
        name: "직접 둔 파일",
        upgrade: Upgrade::Notify,
    },
    InstallRow {
        kind: InstallKind::Unknown,
        name: "알 수 없음",
        upgrade: Upgrade::Notify,
    },
];

pub fn install_row(kind: InstallKind) -> &'static InstallRow {
    INSTALL_TABLE
        .iter()
        .find(|row| row.kind == kind)
        .expect("the install table has a row for every install kind")
}

// Claude 설치 프로그램이 나온 날을 읽는 GitHub 저장소입니다.
pub const CLAUDE_REPO: &str = "anthropics/claude-code";
// 같은 프로그램의 npm 꾸러미 이름입니다. 위의 읽는 곳 표(KNOWN_SOURCES)에 적힌 이름과 같습니다.
pub const CLAUDE_PACKAGE: &str = "@anthropic-ai/claude-code";

// 데몬을 지닌 프로그램인지입니다. 이름이 그 줄의 이름이거나 고른 읽는 곳이 그 줄의 읽는 곳이면 참입니다.
pub fn is_daemon(name: &str, picked: &ProgramSource) -> bool {
    KNOWN_SOURCES
        .iter()
        .filter(|row| row.daemon)
        .any(|row| row.name == name || source_of(row.source) == *picked)
}

fn source_of(text: &str) -> ProgramSource {
    match parse_source(text) {
        Ok(SourceSpec::Npm(package)) => ProgramSource::Npm(package),
        Ok(SourceSpec::Github(repo)) => ProgramSource::GithubRelease(repo),
        Ok(SourceSpec::EndOfLife(product)) => ProgramSource::EndOfLife(product),
        Err(_) => ProgramSource::Unknown,
    }
}

// 코드가 아는 표의 한 줄을 밖에 내주는 모양입니다. 읽는 곳은 항목의 칸에 적는 꼴 그대로입니다.
pub struct KnownSource {
    // 프로그램 이름입니다.
    pub name: &'static str,
    // 이름으로 정해지는 곳입니다.
    pub source: String,
    // 설치 방법과 그 설치 방법일 때 읽는 곳입니다. 표에 적힌 차례 그대로이고, 갈래가 없으면 빈 목록입니다.
    pub by_install: Vec<(InstallKind, String)>,
}

// 코드가 아는 표를 표의 차례 그대로 내줍니다. 화면 서버가 설정 응답에 실어 화면에 내려 줍니다.
// 이름과 읽는 곳을 따로 적지 않고 pick이 찾는 표(KNOWN_SOURCES)에서 만들어, 화면에 내려 주는 글이 점검이 읽는 곳과 어긋나지 않습니다.
pub fn known_sources() -> Vec<KnownSource> {
    KNOWN_SOURCES
        .iter()
        .map(|row| KnownSource {
            name: row.name,
            source: row.source.to_string(),
            by_install: row
                .by_install
                .iter()
                .map(|(kind, text)| (*kind, text.to_string()))
                .collect(),
        })
        .collect()
}

// 한 장비의 표입니다. 그 장비의 프로그램 줄마다 최신을 읽는 곳을 답합니다(pick). 차례는 그 장비의 그 항목에 적은 곳,
// 이름과 설치 방법으로 정해지는 곳, 이름으로 정해지는 곳이고 위에서 처음 맞는 것입니다. 뒤의 둘은 코드가 아는
// 표(KNOWN_SOURCES)에서 찾습니다. 같은 이름의 프로그램을 장비마다 다른 곳에서 읽을 수 있어 표를 장비마다 따로 만듭니다.
#[derive(Clone, Debug, Default)]
pub struct ProgramSources {
    listed: HashMap<String, ProgramSource>,
}

impl ProgramSources {
    // 한 장비의 표를 만듭니다. 그 장비(Config::item_device가 device)의 프로그램 항목 가운데 읽는 곳(source)이 읽히는
    // 것만 담고, 다른 장비의 항목은 이름이 같아도 담지 않습니다. 읽히지 않는 글은 표로 물러납니다.
    // npm 패키지 이름이 비공개 이름 패턴(private_patterns)으로 시작하면 묻지 않습니다.
    // 표로 물러나지도 않고 Unknown으로 담아, 최신은 "확인 안 함"이 됩니다.
    // (패키지 조회와 같은 앞글자 규칙이고, 대소문자는 가리지 않습니다)
    pub fn from_items(cfg: &Config, device: &str, private_patterns: &[String]) -> ProgramSources {
        let listed = cfg
            .items
            .iter()
            .filter(|item| item.kind == ItemKind::Program && cfg.item_device(item) == Some(device))
            .filter_map(|item| {
                let spec = parse_source(item.source.as_deref()?).ok()?;
                let source = match spec {
                    SourceSpec::Npm(package)
                        if matches_private_pattern(&package, private_patterns) =>
                    {
                        ProgramSource::Unknown
                    }
                    SourceSpec::Npm(package) => ProgramSource::Npm(package),
                    SourceSpec::Github(repo) => ProgramSource::GithubRelease(repo),
                    SourceSpec::EndOfLife(product) => ProgramSource::EndOfLife(product),
                };
                Some((item.name.clone(), source))
            })
            .collect();
        ProgramSources { listed }
    }

    // 줄 하나의 최신을 읽는 곳을 고릅니다. 읽는 곳을 고르는 곳은 모두 이 함수를 부릅니다. 위에서 처음 맞는 것입니다.
    // 1) 그 장비의 그 항목에 적은 곳입니다. 비공개 이름이라 묻지 않는 줄(Unknown)도 여기서 끝나고 아래로 내려가지 않습니다.
    // 2) 이름과 설치 방법(install)으로 정해지는 곳입니다. 표의 그 이름 줄에 그 설치 방법이 적혀 있을 때입니다.
    // 3) 이름으로 정해지는 곳입니다. 설치 방법이 없는 줄(항목 추천)과 2)에 없는 설치 방법의 줄이 여기로 옵니다.
    // 4) 표에 없는 이름은 Unknown입니다.
    pub fn pick(&self, name: &str, install: Option<InstallKind>) -> ProgramSource {
        if let Some(written) = self.listed.get(name) {
            return written.clone();
        }
        let Some(row) = KNOWN_SOURCES.iter().find(|row| row.name == name) else {
            return ProgramSource::Unknown;
        };
        let text = row
            .by_install
            .iter()
            .find(|(kind, _)| Some(*kind) == install)
            .map_or(row.source, |(_, text)| *text);
        // 표의 글도 항목의 칸과 같은 규칙으로 읽습니다. 읽히지 않는 글이면 모르는 곳입니다.
        source_of(text)
    }

    // 그 이름의 읽는 곳을 항목에 적었는지입니다. (코드가 아는 표에서 온 것이면 false)
    fn is_written(&self, name: &str) -> bool {
        self.listed.contains_key(name)
    }
}

// 이번에 버전을 읽은 프로그램마다 latest를 채웁니다. 없음·읽지 못함 줄은 지난 버전이 남아 있어도 다시 묻지 않고, 버전이 없는 줄도 건너뜁니다.
// 읽는 곳은 줄의 이름과 설치 방법으로 고릅니다. (ProgramSources::pick)
// endoflife 제품은 cycles 맵에 없을 때만 가져와 맵에 넣습니다. (맵이 캐시 역할을 합니다)
// 항목에 적은 endoflife 제품을 그 서비스가 모르면(404) 그 프로그램의 최신만 모르고 조회 실패로 남기지 않습니다.
// 코드가 아는 제품은 지금처럼 404도 실패입니다.
pub fn fill_program_latest(
    net: &mut Net,
    programs: &mut [ProgramVersion],
    cycles: &mut HashMap<String, Vec<Cycle>>,
    sources: &ProgramSources,
) {
    // iter_mut: 항목을 고칠 수 있는 참조로 하나씩 꺼냅니다.
    for program in programs.iter_mut() {
        if matches!(
            program.status,
            ProgramStatus::Absent | ProgramStatus::Unread
        ) {
            continue;
        }
        let Some(current) = program.version.clone() else {
            continue;
        };
        program.latest = match sources.pick(&program.name, program.install_kind()) {
            ProgramSource::Npm(package) => npm_latest(net, &package),
            ProgramSource::GithubRelease(repo) => github_latest_release(net, &repo),
            ProgramSource::EndOfLife(product) => {
                if !cycles.contains_key(&product) {
                    let fetched = if sources.is_written(&program.name) {
                        fetch_written_cycles(net, &product)
                    } else {
                        fetch_cycles(net, &product)
                    };
                    // 가져오기가 성공했을 때만 맵에 넣습니다.
                    if let Some(list) = fetched {
                        cycles.insert(product.clone(), list);
                    }
                }
                cycles
                    .get(&product)
                    .and_then(|list| find_cycle(list, &current))
                    .and_then(|cycle| cycle.latest.clone())
            }
            ProgramSource::Unknown => None,
        };
    }
}

// 설치 버전이 읽어 둔 최신보다 높은 줄이 있는 곳을 한 번씩 다시 묻습니다. 읽어 둔 값이 낡았는지 확인하는 일입니다.
// 읽은 모든 장비의 줄에 최신을 채운 뒤(fill_program_latest), 프로그램의 취약점을 묻기 앞에 한 번 부릅니다.
// devices는 장비마다 (그 장비의 줄, 그 장비의 표)입니다. 곳은 npm 패키지 하나나 GitHub 저장소 하나이고,
// 지원 기간 정보(endoflife)에서 읽는 줄은 다시 묻지 않습니다. (refetch_place)
//  1) 모든 장비의 줄에서 설치가 더 높은 줄(is_ahead)의 곳을 모읍니다. 같은 곳은 한 번만 들어가고, 다시 묻는 차례는
//     장비와 항목의 차례가 아니라 (출처 이름, 패키지나 저장소) 짝의 차례입니다.
//  2) 그 차례대로 다시 묻습니다. 버전을 읽으면 모든 장비에서 그 곳을 읽는 줄의 latest를 그 버전으로 바꿉니다.
//     다른 장비의 줄도, 설치가 더 높지 않던 줄도 바꾸고, 읽은 버전이 읽어 둔 것보다 높지 않아도 바꿉니다.
//     버전을 읽지 못하면 줄을 그대로 두고 그 출처의 남은 곳은 건너뜁니다. 묻지 않은 곳도 그대로 둡니다.
//     GitHub 토큰을 실은 물음이 거절되고(401, 한도 표시 없는 403) 토큰 없이 다시 묻지도 못한 때(로그인 없는 쪽의 한도, 시한)도 읽지 못한 것으로 칩니다.
//     한도 표시 없는 403 한 번 뒤에는 토큰이 아직 살아 있지만, 이 점검에서는 그 출처의 남은 곳을 토큰으로도 다시 묻지 않습니다.
//     (묻지 않는 때: 오프라인, 이번 점검이 그곳에 이미 요청을 보냄, 그 출처가 한도가 아닌 까닭으로 이미 실패했거나
//      연결 오류로 막힘, 시한이 지남, 이 물음의 한도 열쇠가 요청 한도로 막힘(이번 점검에서 걸렸거나 적어 둔 다시 찰 때가
//      아직 지나지 않음). Net::get_quiet_with)
pub fn refetch_ahead(net: &mut Net, devices: &mut [(&mut [ProgramVersion], &ProgramSources)]) {
    // BTreeSet: 겹치지 않게, 정렬된 채로 모읍니다.
    let mut places = BTreeSet::new();
    for (programs, sources) in devices.iter() {
        for program in programs.iter().filter(|program| is_ahead(program)) {
            if let Some(place) = refetch_place(program, sources) {
                places.insert(place);
            }
        }
    }
    // 이번에 다시 물어 버전을 읽지 못한 출처입니다.
    let mut failed = BTreeSet::new();
    for place in places {
        let (source, name) = &place;
        if failed.contains(source) {
            continue;
        }
        // 곳의 출처는 npm이 아니면 github입니다. (refetch_place)
        let answer = if *source == NPM {
            npm_latest_refetch(net, name)
        } else {
            github_latest_release_refetch(net, name)
        };
        match answer {
            Refetch::Read(version) => {
                for (programs, sources) in devices.iter_mut() {
                    for program in programs.iter_mut() {
                        if refetch_place(program, sources).as_ref() == Some(&place) {
                            program.latest = Some(version.clone());
                        }
                    }
                }
            }
            Refetch::Failed => {
                failed.insert(*source);
            }
            Refetch::NotAsked => {}
        }
    }
}

// 줄의 최신을 다시 물을 수 있는 곳을 (출처 이름, 패키지나 저장소)의 짝으로 답합니다.
// fill_program_latest가 최신을 묻는 줄(없음·읽지 못함이 아니고 버전이 있는 줄)만 보고, 그 줄의 읽는 곳(ProgramSources::pick)이
// npm 패키지나 GitHub 저장소일 때만 답합니다. 지원 기간 정보에서 읽는 줄과 읽는 곳을 모르는 줄은 None입니다.
fn refetch_place(
    program: &ProgramVersion,
    sources: &ProgramSources,
) -> Option<(&'static str, String)> {
    if matches!(
        program.status,
        ProgramStatus::Absent | ProgramStatus::Unread
    ) || program.version.is_none()
    {
        return None;
    }
    match sources.pick(&program.name, program.install_kind()) {
        ProgramSource::Npm(package) => Some((NPM, package)),
        ProgramSource::GithubRelease(repo) => Some((GITHUB, repo)),
        ProgramSource::EndOfLife(_) | ProgramSource::Unknown => None,
    }
}

// 줄 하나의 깔린 버전을 취약점 조회(OSV)에 물을 때의 열쇠(생태계, 이름, 버전)입니다. 묻지 않는 줄은 None입니다.
// 취약점을 물을 때는 이 함수(와 뒤쪽 절반인 vuln_key_of)의 답만 이 장비 밖으로 나갈 수 있습니다. 조회, 출처 기록, 결과(program_vuln_findings), 표시(fill_vuln_missed)가
// 모두 이 함수를 불러 같은 줄을 봅니다. 여기서 걸린 줄은 묻지 못한 것이 아니라 묻지 않는 것이라 표시(vuln_missed)도 붙지 않습니다.
//  1) 이번에 버전을 읽은 줄만 봅니다. (fill_program_latest와 같은 거르개)
//  2) 읽는 곳(ProgramSources::pick)이 npm 꾸러미이거나 Claude의 GitHub 저장소일 때만 이름이 있습니다.
//  3) 깔린 꾸러미의 이름을 아는 줄(npm 전역, Claude 설치 프로그램)은 2)의 이름과 글자까지 같아야 합니다.
//     깔린 꾸러미의 이름을 읽지 못한 npm 전역 줄은 묻지 않습니다. 그 밖의 줄은 깔린 이름을 몰라 2)의 이름으로 묻습니다.
//  4) 버전이 `숫자.숫자.숫자`여야 합니다.
//     줄의 버전은 프로그램의 답에서 parse_version이 잘라 낸 수라, 꼬리가 붙은 답(2.0.0-rc.1)은 여기에 꼬리 없는 수로 와서
//     그 수로 묻습니다. 그래도 숫자 셋이 아닌 줄의 버전은 묻지 않습니다.
//  5) 맨 끝에 비공개 이름인지를 한 번 더 봅니다. 코드의 표에서 온 이름은 읽는 곳 표를 만들 때의 확인을 거치지 않기 때문입니다.
pub fn vuln_key(
    program: &ProgramVersion,
    sources: &ProgramSources,
    private_patterns: &[String],
) -> Option<PackageKey> {
    if matches!(
        program.status,
        ProgramStatus::Absent | ProgramStatus::Unread
    ) {
        return None;
    }
    let version = program.version.as_deref()?;
    vuln_key_of(
        &program.name,
        program.install.as_ref(),
        version,
        sources,
        private_patterns,
    )
}

// vuln_key의 뒤쪽 절반(위의 2~5)입니다. 줄 대신 이름, 설치, 버전을 받아, 깔리지 않은 버전으로도 같은 규칙으로 묻는 열쇠를 짓습니다.
// 상태와 버전 칸(위의 1)은 보지 않으므로 줄을 거르는 일은 부르는 쪽의 몫입니다.
pub fn vuln_key_of(
    name: &str,
    install: Option<&Install>,
    version: &str,
    sources: &ProgramSources,
    private_patterns: &[String],
) -> Option<PackageKey> {
    let name = match sources.pick(name, install.map(|install| install.kind)) {
        ProgramSource::Npm(package) => package,
        ProgramSource::GithubRelease(repo) if repo == CLAUDE_REPO => CLAUDE_PACKAGE.to_string(),
        ProgramSource::GithubRelease(_) | ProgramSource::EndOfLife(_) | ProgramSource::Unknown => {
            return None;
        }
    };
    // 깔린 꾸러미의 이름입니다. None이면 모르는 줄입니다. (설치 방법이 늘면 여기서 컴파일이 멈춥니다)
    let known = match install {
        None => None,
        Some(install) => match install.kind {
            InstallKind::NpmGlobal => {
                Some(install.detail.as_deref().filter(|name| !name.is_empty())?)
            }
            // detail은 버전이라 읽지 않습니다.
            InstallKind::ClaudeNative => Some(CLAUDE_PACKAGE),
            InstallKind::BrewFormula
            | InstallKind::BrewCask
            | InstallKind::ClaudeNpmLocal
            | InstallKind::CodexStandalone
            | InstallKind::Nvm
            | InstallKind::Pyenv
            | InstallKind::Rustup
            | InstallKind::Cargo
            | InstallKind::App
            | InstallKind::Snap
            | InstallKind::System
            | InstallKind::Package
            | InstallKind::PlainFile
            | InstallKind::Unknown => None,
        },
    };
    if known.is_some_and(|known| known != name) {
        return None;
    }
    Exact3::parse(version)?;
    if matches_private_pattern(&name, private_patterns) {
        return None;
    }
    Some(PackageKey {
        ecosystem: Ecosystem::Npm,
        name,
        version: version.to_string(),
    })
}

impl ProgramProblem {
    // 이름 아래에 쓰는 까닭의 글입니다. program.unread의 증거가 씁니다.
    pub fn text(self) -> &'static str {
        match self {
            ProgramProblem::BadCommand => {
                "항목의 명령을 쓸 수 없습니다. 프로그램 이름이나 경로 하나만 적으세요"
            }
            ProgramProblem::NoPath => "PATH를 읽지 못해 찾지 않았습니다",
            ProgramProblem::NoAccess => "적어 둔 경로를 볼 권한이 없습니다",
            ProgramProblem::NotExecutable => "파일은 있지만 실행할 수 없습니다",
            ProgramProblem::Timeout => "버전을 묻는 명령이 10초 안에 끝나지 않아 멈췄습니다",
            ProgramProblem::NotStarted => "프로그램을 시작하지 못했습니다",
            ProgramProblem::Failed => "버전을 묻는 명령이 실패했습니다",
            ProgramProblem::NoVersion => "답에서 버전을 찾지 못했습니다",
            ProgramProblem::Cut => "장비의 답이 중간에 끊겼습니다",
        }
    }
}

// 지원이 끝났거나 최신보다 뒤처진 프로그램마다 finding 하나를 만듭니다.
// 지원이 끝난 프로그램은 eol만 내고 outdated는 내지 않습니다. host는 프로그램이 깔린 장비입니다.
// 없음·읽지 못함 줄은 지난 버전이 남아 있어도 eol·outdated로 다시 매기지 않습니다. 그 가운데 등록한 장비의 읽지 못함 줄은
// 까닭이 있고 no-path·cut이 아니면 program.unread(낮음) 하나를 냅니다. (no-path·cut은 장비의 경고가 말합니다)
// failed인 줄의 증거에는 exit_codes에 있는 그 이름의 종료 코드를 붙입니다.
// 명령은 올릴 수 있는 줄이면 `system-ops update`(update_command), 아니면 설치 방법으로 정합니다(install_suggestion).
// 등급 내림차순, 같은 등급은 id 순으로 돌려줍니다.
pub fn program_findings(
    programs: &[ProgramVersion],
    cycles: &HashMap<String, Vec<Cycle>>,
    today: NaiveDate,
    now: DateTime<Utc>,
    host: &ProgramHost,
    sources: &ProgramSources,
    // 이름 → 종료 코드 표입니다. failed인 줄의 증거에 씁니다. 표에 없는 이름은 코드 없이 적습니다.
    exit_codes: &BTreeMap<String, i32>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for program in programs {
        if matches!(
            program.status,
            ProgramStatus::Absent | ProgramStatus::Unread
        ) {
            // 까닭이 있는 등록한 장비의 줄만 결과를 냅니다. (없음 줄은 까닭이 없습니다)
            let problem = match (host, program.problem) {
                (ProgramHost::This { .. }, Some(p))
                    if !matches!(p, ProgramProblem::NoPath | ProgramProblem::Cut) =>
                {
                    p
                }
                _ => continue,
            };
            let code = match (problem, exit_codes.get(&program.name)) {
                (ProgramProblem::Failed, Some(code)) => format!(" (종료 코드 {code})"),
                _ => String::new(),
            };
            let id = format!("program.unread:{}/{}", host.name(), program.name);
            let title = format!("{} 프로그램 버전을 읽지 못함 (안내)", host.label());
            let evidence = format!("{}: {}{code}", program.name, problem.text());
            findings.push(
                base_finding(host, id, Severity::Low, Category::Version, &title, now)
                    .with_evidence(vec![evidence]),
            );
            continue;
        }
        let Some(current) = program.version.as_deref() else {
            continue;
        };
        let own_cycle = installed_cycle(program, cycles, sources).map(|(_, cycle)| cycle);
        let ended = own_cycle.filter(|c| is_ended(c, today));
        let suggestion = match program.updatable {
            Some(Updatable { ok: true, .. }) => update_command(&program.name, host.name()),
            _ => program
                .install
                .as_ref()
                .and_then(|install| install_suggestion(install, ended.is_some())),
        };

        if let Some(cycle) = ended {
            let ended_on = match cycle.eol {
                EolDate::On(date) => date.to_string(),
                _ => "날짜 없음".to_string(),
            };
            let finding = base_finding(
                host,
                format!("program.eol:{}/{}", host.name(), program.name),
                Severity::Medium,
                Category::Version,
                &format!("{} 프로그램 지원이 끝남 (안내)", host.label()),
                now,
            )
            .with_evidence(vec![format!(
                "{} {current} 지원 종료 {ended_on}",
                program.name
            )]);
            findings.push(with_suggestion(finding, suggestion));
            continue;
        }

        let Some(latest) = program.latest.as_deref() else {
            continue;
        };
        let severity = match lag(current, latest) {
            Some(Lag::Major) => Severity::Medium,
            Some(Lag::Minor | Lag::Patch) => Severity::Low,
            _ => continue,
        };
        let finding = base_finding(
            host,
            format!("program.outdated:{}/{}", host.name(), program.name),
            severity,
            Category::Version,
            &format!("{} 프로그램이 뒤처짐 (안내)", host.label()),
            now,
        )
        .with_evidence(vec![format!("{} {current} → {latest}", program.name)]);
        findings.push(with_suggestion(finding, suggestion));
    }
    findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
    findings
}

// 프로그램의 취약점 조회가 얻은 것입니다. 프로그램 결과(program_vuln_findings)와 줄의 표시(fill_vuln_missed)가 함께 봅니다.
#[derive(Default)]
pub struct ProgramVulns {
    // 물은 열쇠(vuln_key)마다의 답입니다.
    pub answers: HashMap<PackageKey, VulnAnswer>,
    // KEV에 있는 CVE입니다.
    pub kev: HashSet<String>,
    // CVE의 EPSS 점수입니다.
    pub epss: HashMap<String, f64>,
}

// 알려진 취약점이 있는 프로그램마다 결과(program.vuln, 분류는 보안) 하나를 만듭니다. host는 프로그램이 깔린 장비입니다.
// 묻지 않는 줄(vuln_key가 None), 답이 없는 줄, 아는 취약점이 없는 줄은 결과가 없습니다. 묻지 못한 것은 줄의 표시(fill_vuln_missed)가 말합니다.
// 등급과 근거의 줄은 프로젝트의 취약점 결과와 같은 함수로 짓습니다(rules/vuln.rs). 근거에 npm 꾸러미 이름은 넣지 않습니다.
// 안내 글은 악성일 때만 있습니다. 올리는 안내는 뒤처짐과 지원 종료 결과가 이미 합니다.
// 이름과 고칠 버전은 바꿔 적은 글(shown_name)입니다. id에는 줄의 이름을 그대로 넣습니다.
// 등급 내림차순, 같은 등급은 id 순으로 돌려줍니다.
pub fn program_vuln_findings(
    programs: &[ProgramVersion],
    host: &ProgramHost,
    sources: &ProgramSources,
    private_patterns: &[String],
    vulns: &ProgramVulns,
    now: DateTime<Utc>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for program in programs {
        let Some(key) = vuln_key(program, sources, private_patterns) else {
            continue;
        };
        let Some(answer) = vulns.answers.get(&key) else {
            continue;
        };
        let groups = answer.groups();
        // 빈 묶음의 등급은 보통으로 나오므로 셈하기 전에 거릅니다.
        if groups.is_empty() {
            continue;
        }
        let grade = grade(groups, &vulns.kev, &vulns.epss);
        let malicious = grade.is_malicious();
        let installed = format!("{} {}", shown_name(&program.name), key.version);
        let fixed = highest_fixed(groups).map(shown_name);
        let count = groups.len();
        let unfixed = groups.iter().filter(|g| g.fixed.is_none()).count();
        let (topic, object) = particles(&key.version);
        let title = match &fixed {
            _ if malicious => {
                format!("{installed}{topic} 악성으로 알려진 버전입니다 (알려진 취약점 {count}개)")
            }
            Some(fixed) if unfixed == 0 => {
                format!("{installed}에 알려진 취약점 {count}개 (고친 버전 {fixed})")
            }
            Some(fixed) => format!(
                "{installed}에 알려진 취약점 {count}개 (고친 버전 {fixed}, 고친 버전이 없는 것 {unfixed}개)"
            ),
            None => {
                format!("{installed}에 알려진 취약점 {count}개 (고친 버전이 없는 것 {unfixed}개)")
            }
        };
        let suggestion = malicious
            .then(|| format!("{installed}{object} 지우고, 그 장비에서 쓰던 비밀값을 바꾸세요"));
        let mut evidence = vec![installed];
        evidence.extend(vuln_lines(groups, &grade));
        // 악성 기록에는 본래 심각도가 없어 세지 않습니다.
        let unread = groups
            .iter()
            .filter(|g| g.severity == VulnSeverity::Unknown && g.malicious.is_empty())
            .count();
        if unread > 0 {
            evidence.push(format!("심각도를 읽지 못한 것: {unread}개"));
        }
        let mut finding = base_finding(
            host,
            format!("program.vuln:{}/{}", host.name(), program.name),
            grade.severity,
            Category::Security,
            &title,
            now,
        )
        .with_evidence(evidence);
        finding.program_vuln = Some(ProgramVuln {
            count: u32::try_from(count).unwrap_or(u32::MAX),
            unfixed: u32::try_from(unfixed).unwrap_or(u32::MAX),
            fixed,
            mark: groups_mark(groups),
            malicious,
        });
        findings.push(with_suggestion(finding, suggestion));
    }
    findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
    findings
}

// 버전의 끝 글자에 맞는 토씨 둘(은·는, 을·를)입니다.
fn particles(version: &str) -> (&'static str, &'static str) {
    match version.chars().last() {
        Some('2' | '4' | '5' | '9') => ("는", "를"),
        _ => ("은", "을"),
    }
}

// 취약점 묶음들의 표시입니다. 대표 번호(display_id)를 정렬하고 겹침을 없앤 뒤 줄바꿈으로 이은 글의 SHA-256 앞 8자(소문자 16진)입니다.
// 묶음의 차례가 바뀌어도 같고, 다른 취약점이 생기면 달라집니다.
fn groups_mark(groups: &[VulnGroup]) -> String {
    let ids: BTreeSet<&str> = groups.iter().map(|g| g.display_id.as_str()).collect();
    let text = ids.into_iter().collect::<Vec<_>>().join("\n");
    Sha256::digest(text.as_bytes())
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// 그 항목을 마지막으로 올려 본 것입니다. 장비의 기록이거나 봇이 자기 명령으로 한 일입니다.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Try<'a> {
    Log(&'a UpdateRecord),
    Bot(&'a BotRecord),
}

// 이름(줄의 이름 그대로)이 같은 기록과 봇이 한 일 가운데 늦은 것입니다. 때가 같으면 봇의 것입니다. 두 목록은 새 것부터라 저마다 처음
// 맞는 것을 봅니다. 봇이 깔지 않기로 한 것과 모르는 낱말의 표시는 올려 본 것이 아니라 뺍니다. 기록 칸을 이번에 읽었는지는 보지 않습니다.
// now보다 뒤로 적힌 것(장비의 시계가 앞선 경우)은 세지 않습니다. 목록의 last(items::last_of)와 같은 규칙입니다.
pub fn latest_try<'a>(
    name: &str,
    log: Option<&'a UpdateLog>,
    bot: &'a [BotRecord],
    now: DateTime<Utc>,
) -> Option<Try<'a>> {
    let shown = shown_name(name);
    let record = log.and_then(|log| {
        log.records
            .iter()
            .find(|r| r.kind == UpdateKind::Program && r.name == shown && r.at <= now)
    });
    let bot = bot.iter().find(|b| {
        b.name == shown && b.at <= now && !matches!(b.mark, BotMark::Skipped | BotMark::Unknown)
    });
    match (record, bot) {
        (Some(record), Some(bot)) if record.at > bot.at => Some(Try::Log(record)),
        (_, Some(bot)) => Some(Try::Bot(bot)),
        (record, None) => record.map(Try::Log),
    }
}

// 실패한 올리기마다 결과(program.update-failed, 높음) 하나를 만듭니다. 줄마다 마지막으로 올려 본 것(latest_try) 하나로 정합니다.
// 장비의 기록은 기록 칸을 이번에 읽었을 때(state가 read)만 봅니다. 읽지 못했으면 봇이 한 일로만 냅니다.
// 봇이 한 일이면 표시가 어긋남이나 실패이고, 이번에 읽은 버전이 봇이 정한 버전보다 낮을 때 냅니다. 표시는 이미 견준 것이지만, 봇의 기록 파일을
// 읽지 못한 점검은 지난 표시를 그대로 넘기므로 이번 버전으로 한 번 더 봅니다. 버전을 읽지 못했으면 아직 모르는 것이라 내지 않습니다.
// 장비의 기록이면 그 결과가 실패나 끝을 모름이고
// 깔린 버전이 찍은 버전보다 낮거나 견줄 수 없으면(버전이 없거나 세 칸이 아님) 냅니다. 도는 중, 모르는 낱말이면 내지 않습니다.
// 올림이면 이번에 읽은 버전이 찍은 버전보다 낮을 때만 냅니다(done_but_lower. 아래의 지난 버전은 보지 않습니다).
// 깔린 버전은 줄의 버전입니다. 다만 이번에 버전을 읽지 못한 줄(Unread)은 합친 보고서가 보일 버전, 곧 last(그 장비의 지난
// 보고서 구역의 줄)에서 이름이 같은 줄의 버전으로 견줍니다. 그런 줄이 없거나 그 버전이 없으면 견줄 수 없는 것으로 봅니다.
// 기록의 이름은 바꿔 적은 글이라 줄의 이름도 바꿔 적어(shown_name) 견줍니다. 바꿔 적은 글이 같은 두 등록 이름은 가르지 못합니다.
// 근거는 `<이름> <앞> → <찍은>`(봇이 앞의 버전을 적지 않았으면 `<이름> → <찍은>`)과 까닭(failure_cause, bot_cause, 올림이면 log_failure의 고정된 글)입니다.
// 이름은 줄의 이름을 바꿔 적은 글이고, 기록이 적은 그 밖의 글은 싣지 않습니다.
// 차례는 줄의 차례입니다. 상태(program_status)를 채운 뒤에 부르므로 이 결과가 줄의 상태를 바꾸지 않습니다.
pub fn update_failed_findings(
    programs: &[ProgramVersion],
    last: &[ProgramVersion],
    log: Option<&UpdateLog>,
    bot: &[BotRecord],
    host: &ProgramHost,
    now: DateTime<Utc>,
) -> Vec<Finding> {
    let log = log.filter(|log| log.state == UpdateLogState::Read);
    let mut findings = Vec::new();
    for row in programs {
        let evidence = match latest_try(&row.name, log, bot, now) {
            Some(Try::Log(record)) => log_failure(row, last, record),
            Some(Try::Bot(record)) => bot_failure(row, record),
            None => None,
        };
        let Some(evidence) = evidence else {
            continue;
        };
        let finding = base_finding(
            host,
            format!("{UPDATE_FAILED}{}/{}", host.name(), row.name),
            Severity::High,
            Category::Version,
            &format!("{} 프로그램 올리기가 실패함", host.label()),
            now,
        )
        .with_evidence(evidence)
        .with_suggestion(&format!(
            "{}의 터미널에서 직접 올려 보고 오류를 확인하세요",
            host.name()
        ));
        findings.push(finding);
    }
    findings
}

// 장비의 기록이 실패이고 깔린 버전이 찍은 버전에 닿지 않았거나, 올림인데 읽은 버전이 낮을 때(done_but_lower)의 근거입니다. 아니면 None입니다.
fn log_failure(
    row: &ProgramVersion,
    last: &[ProgramVersion],
    record: &UpdateRecord,
) -> Option<Vec<String>> {
    let change = || format!("{} {} → {}", shown_name(&row.name), record.from, record.to);
    if let Some(installed) = done_but_lower(row, record) {
        let cause = format!("올렸다고 기록됐지만 읽은 버전은 {installed}입니다");
        return Some(vec![change(), cause]);
    }
    if !matches!(record.result, UpdateResult::Failed | UpdateResult::Lost) {
        return None;
    }
    let version = if row.status == ProgramStatus::Unread {
        last.iter()
            .find(|old| old.name == row.name)
            .and_then(|old| old.version.as_deref())
    } else {
        row.version.as_deref()
    };
    let installed = version.and_then(Exact3::parse);
    let reached = match (installed, Exact3::parse(&record.to)) {
        (Some(installed), Some(to)) => installed >= to,
        _ => false,
    };
    (!reached).then(|| vec![change(), failure_cause(record)])
}

// 장비의 기록은 올림인데 이번에 읽은 버전이 그 버전보다 낮으면 읽은 버전입니다. 버전을 이번에 읽지 못했으면 None입니다.
// 견줄 수 없으면 봇의 것과 달리 낮은 것으로 보지 않습니다: 올림은 그 장비에서 올린 뒤 버전을 읽어 확인한 것이고, 봇의 ok는 확인되지 않은 말입니다.
pub fn done_but_lower<'a>(row: &'a ProgramVersion, record: &UpdateRecord) -> Option<&'a str> {
    if record.result != UpdateResult::Done {
        return None;
    }
    read_version(row)
        .filter(|version| compare_versions(version, &record.to) == Some(Ordering::Less))
}

// 봇이 한 일이 깔리지 않았을 때의 근거입니다. 아니거나 이번에 버전을 읽지 못했으면 None입니다.
fn bot_failure(row: &ProgramVersion, record: &BotRecord) -> Option<Vec<String>> {
    let installed = read_version(row).filter(|version| !reached(version, &record.to))?;
    let cause = bot_cause(record.mark, installed)?;
    let shown = shown_name(&row.name);
    let change = match &record.from {
        Some(from) => format!("{shown} {from} → {}", record.to),
        None => format!("{shown} → {}", record.to),
    };
    Some(vec![change, cause])
}

// 봇이 한 일이 실패인 까닭의 글입니다. 실패가 아닌 표시면 None입니다.
fn bot_cause(mark: BotMark, installed: &str) -> Option<String> {
    match mark {
        BotMark::Mismatch => Some(format!(
            "봇은 깔았다고 적었지만 읽은 버전은 {installed}입니다"
        )),
        BotMark::Failed => Some("봇이 깔지 못했다고 적었습니다".to_string()),
        BotMark::Confirmed | BotMark::Pending | BotMark::Skipped | BotMark::Unknown => None,
    }
}

// 실패한 올리기의 까닭 글입니다. 위에서부터 처음 맞는 것입니다: 시간 초과, 끝을 모름, 0이 아닌 종료 코드,
// 올린 뒤 버전(버전 풀이가 뽑은 것), 그 밖은 올린 뒤 버전을 읽지 못함입니다. 화면의 updateFailureText와 같은 차례입니다.
pub fn failure_cause(record: &UpdateRecord) -> String {
    if record.timed_out {
        return "시간 초과".to_string();
    }
    if record.result == UpdateResult::Lost {
        return "끝난 기록이 없습니다".to_string();
    }
    if let Some(code) = record.code.filter(|code| *code != 0) {
        return format!("종료 코드 {code}");
    }
    match &record.after {
        Some(after) => format!("올린 뒤 버전이 {after}입니다"),
        None => "올린 뒤 버전을 읽지 못했습니다".to_string(),
    }
}

// 프로그램 하나의 상태를 정합니다. 없음(Absent)·읽지 못함(Unread) 줄은 결과가 있어도 그대로 돌려줍니다.
// findings는 이번 점검의 프로젝트 없는 결과(program_findings 포함)이고,
// host는 그 프로그램이 깔린 장비입니다. (다른 장비의 같은 이름 finding은 보지 않습니다)
// 규칙: 지원 종료 finding → Eol, 뒤처짐 finding → 낮음이면 Behind·그 밖은 Major.
// finding이 없으면 버전을 직접 비교합니다.
//  - 설치 버전이 없으면 Unread, 최신을 모르거나 어느 쪽이든 읽지 못하면 Unknown
//  - 설치 버전이 최신 이상이면 Latest
//  - 최신보다 낮은데 finding이 없으면(규칙에서 걸러진 경우) 처음 다른 자리로 Major/Behind를 정합니다.
pub fn program_status(
    program: &ProgramVersion,
    findings: &[Finding],
    host: &ProgramHost,
) -> ProgramStatus {
    if matches!(
        program.status,
        ProgramStatus::Absent | ProgramStatus::Unread
    ) {
        return program.status;
    }
    let finding_of = |rule: &str| {
        let id = format!("program.{rule}:{}/{}", host.name(), program.name);
        findings.iter().find(|f| f.id == id)
    };
    if finding_of("eol").is_some() {
        return ProgramStatus::Eol;
    }
    if let Some(outdated) = finding_of("outdated") {
        return if outdated.severity == Severity::Low {
            ProgramStatus::Behind
        } else {
            ProgramStatus::Major
        };
    }
    let Some(current) = program.version.as_deref() else {
        return ProgramStatus::Unread;
    };
    let Some(latest) = program.latest.as_deref() else {
        return ProgramStatus::Unknown;
    };
    match compare_versions(current, latest) {
        None => ProgramStatus::Unknown,
        Some(Ordering::Less) => match lag(current, latest) {
            Some(Lag::Major) => ProgramStatus::Major,
            _ => ProgramStatus::Behind,
        },
        Some(_) => ProgramStatus::Latest,
    }
}

// 프로그램마다 상태(status)를 채웁니다. program_findings를 만든 뒤에 부릅니다.
pub fn fill_program_status(
    programs: &mut [ProgramVersion],
    findings: &[Finding],
    host: &ProgramHost,
) {
    for program in programs.iter_mut() {
        program.status = program_status(program, findings, host);
    }
}

// 줄마다 세 칸(ended, ahead_of, latest_missed)을 채웁니다. 상태를 채운 바로 뒤(fill_program_status 다음)에 부릅니다.
//  - 상태가 Eol인 줄: 깔린 버전이 든 계열을 지원 종료 결과와 같은 함수(installed_cycle, is_ended)로 다시 찾아 그 계열의 이름,
//    끝난 날(날짜 없이 끝난 계열이면 None), 지원 중인 가장 새 버전(newest_supported)을 ended에 적습니다.
//    계열을 다시 찾지 못하면 ended는 None이고 그대로 갑니다.
//  - 상태가 Latest이고 설치 버전이 최신보다 높은 줄(is_ahead): 그 최신을 읽은 곳을 ahead_of에 적습니다. 읽는 곳을 항목에 적은
//    줄은 무엇을 적었든 Item이고, 그 밖의 줄은 그 줄의 읽는 곳(ProgramSources::pick)에 따라 Npm·Github·Endoflife입니다.
//  - 상태가 Unknown이고 최신이 비었는데 그 줄의 읽는 곳(ProgramSources::pick)이 정해져 있는 줄: latest_missed가 참입니다.
//  - 그 밖의 줄은 세 칸 모두 비어 있습니다(None, 거짓).
pub fn fill_ended_and_ahead(
    programs: &mut [ProgramVersion],
    cycles: &HashMap<String, Vec<Cycle>>,
    today: NaiveDate,
    sources: &ProgramSources,
) {
    for program in programs.iter_mut() {
        program.ended = None;
        program.ahead_of = None;
        program.latest_missed = program.status == ProgramStatus::Unknown
            && program.latest.is_none()
            && sources.pick(&program.name, program.install_kind()) != ProgramSource::Unknown;
        match program.status {
            ProgramStatus::Eol => {
                let Some((list, cycle)) = installed_cycle(program, cycles, sources) else {
                    continue;
                };
                if !is_ended(cycle, today) {
                    continue;
                }
                program.ended = Some(ProgramEnded {
                    cycle: cycle.cycle.clone(),
                    on: match cycle.eol {
                        EolDate::On(date) => Some(date.to_string()),
                        _ => None,
                    },
                    newest: newest_supported(list, today),
                });
            }
            ProgramStatus::Latest if is_ahead(program) => {
                program.ahead_of = if sources.is_written(&program.name) {
                    Some(AheadOf::Item)
                } else {
                    match sources.pick(&program.name, program.install_kind()) {
                        ProgramSource::Npm(_) => Some(AheadOf::Npm),
                        ProgramSource::GithubRelease(_) => Some(AheadOf::Github),
                        ProgramSource::EndOfLife(_) => Some(AheadOf::Endoflife),
                        ProgramSource::Unknown => None,
                    }
                };
            }
            _ => {}
        }
    }
}

// 줄마다 취약점을 다 확인하지 못했다는 표시(vuln_missed)를 새로 정합니다. 앞의 값은 보지 않고, 다른 칸은 건드리지 않습니다.
// 묻는 줄(vuln_key)인데 답이 묻지 못함이나 일부만 읽음이면 참입니다. 열쇠가 답의 표에 없는 줄도 "없음"이 아니라 묻지 못한 것으로 봅니다.
// 묻지 않는 줄은 거짓입니다.
pub fn fill_vuln_missed(
    programs: &mut [ProgramVersion],
    sources: &ProgramSources,
    private_patterns: &[String],
    vulns: &ProgramVulns,
) {
    for program in programs.iter_mut() {
        program.vuln_missed = vuln_key(program, sources, private_patterns)
            .is_some_and(|key| vulns.answers.get(&key).is_none_or(VulnAnswer::missed));
    }
}

// 줄의 깔린 버전이 든 계열을 찾습니다. 그 줄의 읽는 곳(ProgramSources::pick)이 지원 기간 정보(endoflife)일 때만 찾고,
// 그 제품의 계열 목록과 그 가운데 깔린 버전이 든 계열을 함께 돌려줍니다. 읽는 곳이 다른 곳이거나, 줄에 버전이 없거나,
// cycles에 그 제품이 없거나, 버전에 맞는 계열이 없으면 None입니다.
// 지원 종료 결과(program_findings)와 줄의 ended 칸(fill_ended_and_ahead)이 함께 써서, 둘이 같은 계열을 봅니다.
fn installed_cycle<'a>(
    program: &ProgramVersion,
    cycles: &'a HashMap<String, Vec<Cycle>>,
    sources: &ProgramSources,
) -> Option<(&'a [Cycle], &'a Cycle)> {
    let current = program.version.as_deref()?;
    let ProgramSource::EndOfLife(product) = sources.pick(&program.name, program.install_kind())
    else {
        return None;
    };
    let list = cycles.get(&product)?;
    Some((list.as_slice(), find_cycle(list, current)?))
}

// 그 제품에서 지원 중인 가장 새 버전입니다. 지원이 끝나지 않은 계열(지원 종료 결과와 같은 is_ended, 같은 오늘) 가운데
// 최신(latest)이 있고 버전으로 읽히는 것만 보고, 그 최신을 버전으로 견줘 가장 높은 것을 답합니다. 남는 것이 없으면 None입니다.
// 글자 그대로의 값입니다. LTS인지는 보지 않고, 깔린 버전보다 낮아도 그대로 답합니다.
fn newest_supported(cycles: &[Cycle], today: NaiveDate) -> Option<String> {
    cycles
        .iter()
        .filter(|cycle| !is_ended(cycle, today))
        .filter_map(|cycle| cycle.latest.as_deref())
        .filter(|latest| version_parts(latest).is_some())
        // 버전으로 읽히는 것만 남겼으므로 견주지 못하는 짝은 없습니다.
        .max_by(|a, b| compare_versions(a, b).unwrap_or(Ordering::Equal))
        .map(str::to_string)
}

// 설치 버전이 읽어 온 최신보다 높은 줄인지입니다. 설치 버전(version)과 최신(latest)이 모두 있고, 버전으로 견줘 설치가 더 높을 때만
// true입니다. 같거나 낮은 줄, 어느 쪽이든 버전으로 읽히지 않는 줄은 false입니다.
fn is_ahead(program: &ProgramVersion) -> bool {
    let (Some(version), Some(latest)) = (program.version.as_deref(), program.latest.as_deref())
    else {
        return false;
    };
    compare_versions(version, latest) == Some(Ordering::Greater)
}

// 공통 값: 장비의 범위(그 장비의 구분), 프로그램 메뉴, host는 장비 이름입니다. 분류(category)는 부르는 쪽이 넘깁니다.
fn base_finding(
    host: &ProgramHost,
    id: String,
    severity: Severity,
    category: Category,
    title: &str,
    now: DateTime<Utc>,
) -> Finding {
    let mut finding = Finding::new(
        &id,
        host.scope(),
        Menu::Program,
        severity,
        category,
        title,
        now,
    );
    finding.host = Some(host.name().to_string());
    finding
}

fn with_suggestion(finding: Finding, suggestion: Option<String>) -> Finding {
    match suggestion {
        Some(text) => finding.with_suggestion(&text),
        None => finding,
    }
}

// 등록한 장비의 업데이트 명령입니다. 설치 방법만 보고 프로그램 이름은 보지 않습니다. 안내만 하고 실행은 하지 않습니다.
// brew 포뮬러는 장비의 실제 경로에서 읽은 이름이라, 영문·숫자와 @ . _ + - 로만 된 이름일 때만 명령에 넣습니다.
// `-`로 시작하는 이름은 붙여 넣으면 옵션으로 읽히므로 넣지 않습니다.
// 다른 설치 방법은 설치 도구마다 올리는 법이 달라 명령을 정하지 않습니다.
fn install_suggestion(install: &Install, ended: bool) -> Option<String> {
    if install_row(install.kind).upgrade != Upgrade::Guide {
        return None;
    }
    match install.kind {
        InstallKind::BrewFormula => {
            let formula = install.detail.as_deref()?;
            let fits = !formula.is_empty()
                && !formula.starts_with('-')
                && formula
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "@._+-".contains(c));
            // 지원이 끝난 판의 포뮬러(python@3.8 등)는 올려도 같은 판이라 명령을 붙이지 않습니다.
            if !fits || (ended && formula.contains('@')) {
                return None;
            }
            Some(format!("brew upgrade {formula}"))
        }
        InstallKind::Rustup => Some("rustup update".to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, ItemConfig, Sources};
    use crate::guide::UPDATE_HEAD;
    use crate::lookup::endoflife::parse_cycles;
    use crate::model::DeviceKind;
    use crate::net::cache::Cache;
    use crate::net::http::Http;
    use crate::report::{BotResult, NoUpdateReason, UpdateKind, UpdateRoute};
    use chrono::TimeZone;

    const NODE: &str = r#"[{"cycle":"24","eol":"2028-04-30","latest":"24.11.0","lts":"2025-10-28"},
 {"cycle":"22","eol":"2027-04-30","latest":"22.21.1","lts":"2024-10-29"},
 {"cycle":"20","eol":"2026-04-30","latest":"20.19.5","lts":"2023-10-24"},
 {"cycle":"25","eol":"2026-06-01","latest":"25.1.0","lts":false}]"#;
    const PYTHON: &str = r#"[{"cycle":"3.13","eol":"2029-10-31","latest":"3.13.9","lts":false},
 {"cycle":"3.8","eol":"2024-10-07","latest":"3.8.20","lts":false}]"#;
    const DOCKER: &str = r#"[{"cycle":"29","eol":false,"latest":"29.10.1"},
 {"cycle":"28","eol":"2026-12-31","latest":"28.5.2"},
 {"cycle":"27","eol":"2025-05-03","latest":"27.5.1"},
 {"cycle":"26","eol":true,"latest":"26.1.5"}]"#;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 3).unwrap()
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    fn mac() -> ProgramHost {
        ProgramHost::This {
            name: "demo-mac".into(),
            scope: Scope::Company,
        }
    }

    fn program(name: &str, version: Option<&str>, latest: Option<&str>) -> ProgramVersion {
        ProgramVersion {
            version: version.map(String::from),
            latest: latest.map(String::from),
            ..ProgramVersion::new(name, ProgramStatus::Unknown)
        }
    }

    fn cycle_map(items: &[(&str, &str)]) -> HashMap<String, Vec<Cycle>> {
        items
            .iter()
            .map(|(product, json)| (product.to_string(), parse_cycles(json).unwrap()))
            .collect()
    }

    fn npm(text: &str) -> ProgramSource {
        ProgramSource::Npm(text.to_string())
    }

    fn eol(text: &str) -> ProgramSource {
        ProgramSource::EndOfLife(text.to_string())
    }

    fn github(text: &str) -> ProgramSource {
        ProgramSource::GithubRelease(text.to_string())
    }

    fn program_item(name: &str, source: Option<&str>) -> ItemConfig {
        let mut item = ItemConfig::new(ItemKind::Program, name);
        item.source = source.map(String::from);
        item
    }

    // 읽지 못한 줄입니다. 버전은 없습니다.
    fn unread(name: &str, problem: ProgramProblem) -> ProgramVersion {
        ProgramVersion {
            problem: Some(problem),
            ..ProgramVersion::new(name, ProgramStatus::Unread)
        }
    }

    // 줄에 설치 방법을 붙입니다.
    fn installed(row: ProgramVersion, kind: InstallKind, detail: Option<&str>) -> ProgramVersion {
        ProgramVersion {
            install: Some(Install {
                kind,
                detail: detail.map(String::from),
            }),
            ..row
        }
    }

    // 결과 → 상태 → 세 칸(ended, aheadOf, latestMissed)의 차례로 채운 줄들입니다. (점검의 규칙 단계와 같은 차례)
    fn marked(
        mut rows: Vec<ProgramVersion>,
        cycles: &HashMap<String, Vec<Cycle>>,
        sources: &ProgramSources,
    ) -> Vec<ProgramVersion> {
        let findings = program_findings(
            &rows,
            cycles,
            today(),
            now(),
            &mac(),
            sources,
            &BTreeMap::new(),
        );
        fill_program_status(&mut rows, &findings, &mac());
        fill_ended_and_ahead(&mut rows, cycles, today(), sources);
        rows
    }

    // 줄의 ended 칸에 올 값입니다.
    fn ended_of(cycle: &str, on: Option<&str>, newest: Option<&str>) -> Option<ProgramEnded> {
        Some(ProgramEnded {
            cycle: cycle.into(),
            on: on.map(String::from),
            newest: newest.map(String::from),
        })
    }

    // 그 id인 결과의 명령입니다. 결과가 없으면 시험을 멈춥니다(명령이 없는 것과 가리려는 것입니다).
    fn command_of<'a>(findings: &'a [Finding], id: &str) -> Option<&'a str> {
        findings
            .iter()
            .find(|f| f.id == id)
            .unwrap_or_else(|| panic!("{id} 결과가 없습니다: {findings:#?}"))
            .suggestion
            .as_deref()
    }

    // 이 장비 demo-mac과 다른 장비 demo-mini를 등록한 설정입니다. 항목은 받은 그대로이고 장비를 채우지 않습니다.
    fn mac_and_mini(items: Vec<ItemConfig>) -> Config {
        Config {
            devices: vec![
                DeviceEntry {
                    name: "demo-mac".to_string(),
                    kind: DeviceKind::Pc,
                    scope: Scope::Personal,
                    ssh: None,
                },
                DeviceEntry {
                    name: "demo-mini".to_string(),
                    kind: DeviceKind::Pc,
                    scope: Scope::Company,
                    ssh: None,
                },
            ],
            this_device: Some("demo-mac".to_string()),
            items,
            ..Config::default()
        }
    }

    // 이 장비(demo-mac)의 읽는 곳 표입니다. 장비를 적지 않은 항목은 이 장비의 것입니다.
    fn sources_of(items: &[ItemConfig], private_patterns: &[String]) -> ProgramSources {
        ProgramSources::from_items(&mac_and_mini(items.to_vec()), "demo-mac", private_patterns)
    }

    // mockito 서버를 npm·GitHub·endoflife의 주소로 쓰고, 읽어 둔 값(cached: 열쇠와 본문)을 미리 넣은 Net으로 f를 돌립니다.
    fn with_net<T>(
        server: &mockito::Server,
        cached: &[(&str, &str)],
        f: impl FnOnce(&mut Net) -> T,
    ) -> T {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        for (key, body) in cached {
            cache.put(key, body).unwrap();
        }
        let http = Http::new().unwrap();
        let urls = Sources {
            npm: server.url(),
            github_api: server.url(),
            endoflife: server.url(),
            ..Sources::default()
        };
        let mut net = Net::new(&http, &cache, &urls, false, now());
        f(&mut net)
    }

    // GET path에 body로 답하는 mock입니다. 요청 수가 times와 다르면 assert()가 떨어집니다.
    fn answers(
        server: &mut mockito::Server,
        path: &str,
        body: &str,
        times: usize,
    ) -> mockito::Mock {
        server
            .mock("GET", path)
            .with_body(body)
            .expect(times)
            .create()
    }

    #[test]
    fn maps_program_names_to_sources() {
        let table = ProgramSources::default();
        assert_eq!(table.pick("claude", None), npm("@anthropic-ai/claude-code"));
        assert_eq!(table.pick("codex", None), npm("@openai/codex"));
        assert_eq!(table.pick("pm2", None), npm("pm2"));
        assert_eq!(table.pick("node", None), eol("nodejs"));
        assert_eq!(table.pick("python3", None), eol("python"));
        assert_eq!(table.pick("docker", None), eol("docker-engine"));
        assert_eq!(table.pick("gh", None), github("cli/cli"));
        assert_eq!(table.pick("rustc", None), github("rust-lang/rust"));
        assert_eq!(table.pick("git", None), ProgramSource::Unknown);
        assert_eq!(table.pick("anything", None), ProgramSource::Unknown);
    }

    #[test]
    fn explicit_source_wins_over_the_table() {
        let items = [
            program_item("node", Some("github:demo/node-fork")),
            program_item("demo-cli", Some("npm:@demo/cli")),
            program_item("gh", None),
            // 모양이 틀린 읽는 곳은 담지 않아 표로 물러납니다.
            program_item("pm2", Some("pypi:pm2")),
            // 종류가 프로그램이 아니면 담지 않습니다.
            {
                let mut tool = ItemConfig::new(ItemKind::Tool, "docker");
                tool.source = Some("npm:demo-docker".to_string());
                tool
            },
            ItemConfig::new(ItemKind::Tool, "x"),
        ];
        let sources = sources_of(&items, &[]);
        assert_eq!(sources.pick("node", None), github("demo/node-fork"));
        assert_eq!(sources.pick("demo-cli", None), npm("@demo/cli"));
        assert_eq!(sources.pick("gh", None), github("cli/cli"));
        assert_eq!(sources.pick("pm2", None), npm("pm2"));
        assert_eq!(sources.pick("docker", None), eol("docker-engine"));
        assert_eq!(sources.pick("nope", None), ProgramSource::Unknown);
        let end = sources_of(&[program_item("demo-cli", Some("endoflife:demo-cli"))], &[]);
        assert_eq!(end.pick("demo-cli", None), eol("demo-cli"));
        // 읽는 곳을 적은 항목이 없으면 지금의 표 그대로입니다.
        assert_eq!(ProgramSources::default().pick("node", None), eol("nodejs"));
        assert_eq!(ProgramSources::default().pick("pm2", None), npm("pm2"));
        assert_eq!(sources_of(&[], &[]).pick("node", None), eol("nodejs"));
    }

    // 읽는 곳 표는 한 장비의 것입니다. 장비를 적지 않은 항목은 이 장비(demo-mac)의 것이고, 다른 장비의 항목은
    // 그 장비의 표에만 들어갑니다. 항목이 없는 장비의 표는 코드가 아는 표뿐입니다.
    #[test]
    fn sources_are_listed_for_one_device() {
        let on = |device: &str, item: ItemConfig| ItemConfig {
            device: Some(device.to_string()),
            ..item
        };
        let cfg = mac_and_mini(vec![
            program_item("node", Some("github:demo/node-fork")),
            on("demo-mac", program_item("pm2", Some("endoflife:demo-pm2"))),
            on("demo-mini", program_item("demo-cli", Some("npm:@demo/cli"))),
        ]);
        let from = |device: &str| ProgramSources::from_items(&cfg, device, &[]);
        let mac = from("demo-mac");
        assert_eq!(mac.pick("node", None), github("demo/node-fork"));
        assert_eq!(mac.pick("pm2", None), eol("demo-pm2"));
        assert_eq!(mac.pick("demo-cli", None), ProgramSource::Unknown);
        assert!(!mac.is_written("demo-cli"));
        let mini = from("demo-mini");
        assert_eq!(mini.pick("demo-cli", None), npm("@demo/cli"));
        assert_eq!(mini.pick("node", None), eol("nodejs"));
        assert_eq!(mini.pick("pm2", None), npm("pm2"));
        assert!(!mini.is_written("node"));
        let server = from("demo-server");
        assert_eq!(server.pick("node", None), eol("nodejs"));
        assert!(!server.is_written("demo-cli"));
    }

    // 같은 이름의 프로그램을 두 장비에 두면 읽는 곳도 장비마다 따로입니다. 뒤에 적은 장비의 곳이 앞의 것을 덮지 않습니다.
    #[test]
    fn the_same_name_on_two_devices_keeps_two_sources() {
        let cfg = mac_and_mini(vec![
            program_item("node", Some("github:demo/node-fork")),
            ItemConfig {
                device: Some("demo-mini".to_string()),
                ..program_item("node", Some("endoflife:demo-node"))
            },
        ]);
        let from = |device: &str| ProgramSources::from_items(&cfg, device, &[]);
        assert_eq!(
            from("demo-mac").pick("node", None),
            github("demo/node-fork")
        );
        assert_eq!(from("demo-mini").pick("node", None), eol("demo-node"));
    }

    #[test]
    fn claude_installed_by_its_installer_reads_github_releases() {
        let table = ProgramSources::default();
        let native = Some(InstallKind::ClaudeNative);
        assert_eq!(
            table.pick("claude", native),
            github("anthropics/claude-code")
        );
        for other in [
            InstallKind::NpmGlobal,
            InstallKind::ClaudeNpmLocal,
            InstallKind::PlainFile,
            InstallKind::Unknown,
        ] {
            assert_eq!(
                table.pick("claude", Some(other)),
                npm("@anthropic-ai/claude-code")
            );
        }
        assert_eq!(table.pick("claude", None), npm("@anthropic-ai/claude-code"));
        // 이름이 다른 프로그램은 설치 방법이 claude-native여도 이름의 표를 따릅니다.
        assert_eq!(table.pick("codex", native), npm("@openai/codex"));
        assert_eq!(table.pick("node", native), eol("nodejs"));
        assert_eq!(table.pick("demo-cli", native), ProgramSource::Unknown);
    }

    #[test]
    fn a_written_source_comes_before_the_install_kind() {
        let native = Some(InstallKind::ClaudeNative);
        let written = sources_of(&[program_item("claude", Some("npm:@demo/claude"))], &[]);
        assert_eq!(written.pick("claude", native), npm("@demo/claude"));
        // 비공개 이름을 적은 줄은 claude-native여도 어디에도 묻지 않습니다.
        let private = sources_of(
            &[program_item("claude", Some("npm:@demo/claude"))],
            &["@demo/".to_string()],
        );
        assert_eq!(private.pick("claude", native), ProgramSource::Unknown);
        // 읽히지 않는 글은 지금처럼 표로 물러나고, 표는 설치 방법을 봅니다.
        let unreadable = sources_of(&[program_item("claude", Some("demo"))], &[]);
        assert_eq!(
            unreadable.pick("claude", native),
            github("anthropics/claude-code")
        );
    }

    // 화면에 내려 주는 글을 설정의 읽는 곳 규칙으로 되읽으면 점검이 쓰는 표와 같습니다.
    #[test]
    fn known_sources_read_back_as_the_table() {
        let table = ProgramSources::default();
        // 표에 없는 이름의 항목에 그 글을 적어 되읽습니다. 읽히지 않는 글이면 두 쪽이 모두 Unknown이라 견주기만으로는 통과하므로, Unknown이 아닌지를 따로 봅니다.
        let back = |text: &str| {
            sources_of(&[program_item("demo-cli", Some(text))], &[]).pick("demo-cli", None)
        };
        let rows = known_sources();
        assert_eq!(
            rows.iter().map(|row| row.name).collect::<Vec<_>>(),
            [
                "claude", "codex", "pm2", "node", "python3", "docker", "gh", "rustc"
            ]
        );
        for row in &rows {
            assert_ne!(
                table.pick(row.name, None),
                ProgramSource::Unknown,
                "{}",
                row.name
            );
            assert_eq!(
                back(&row.source),
                table.pick(row.name, None),
                "{}",
                row.name
            );
            for (kind, source) in &row.by_install {
                assert_ne!(
                    table.pick(row.name, Some(*kind)),
                    ProgramSource::Unknown,
                    "{}",
                    row.name
                );
                assert_eq!(
                    back(source),
                    table.pick(row.name, Some(*kind)),
                    "{}",
                    row.name
                );
            }
        }
        let claude = &rows[0];
        assert_eq!(claude.by_install.len(), 1);
        assert_eq!(claude.by_install[0].0, InstallKind::ClaudeNative);
        assert!(rows[1..].iter().all(|row| row.by_install.is_empty()));
    }

    // README의 "장비 항목" 표가 코드의 표와 같습니다. (이름과, 칸에 적는 꼴의 글들)
    #[test]
    fn the_readme_table_matches_the_code() {
        let readme = include_str!("../../README.md");
        let rows: Vec<Vec<&str>> = readme
            .lines()
            .map(str::trim)
            .skip_while(|line| *line != "| 이름 | 비우면 읽는 곳 |")
            .skip(2) // 머리 줄과 구분 줄
            .take_while(|line| line.starts_with('|'))
            // 줄에서 백틱으로 싼 글만 차례로 모읍니다: 이름, 읽는 곳, (있으면) 설치 방법 이름, 설치 방법별 읽는 곳
            .map(|line| line.split('`').skip(1).step_by(2).collect())
            .collect();
        let spec = |text: &&str| {
            ["npm:", "github:", "endoflife:"]
                .iter()
                .any(|p| text.starts_with(p))
        };
        let got: Vec<(&str, Vec<&str>)> = rows
            .iter()
            .map(|cells| (cells[0], cells[1..].iter().copied().filter(spec).collect()))
            .collect();
        let want: Vec<(&str, Vec<String>)> = known_sources()
            .into_iter()
            .map(|row| {
                let mut texts = vec![row.source];
                texts.extend(row.by_install.into_iter().map(|(_, source)| source));
                (row.name, texts)
            })
            .collect();
        assert_eq!(got.len(), want.len(), "{got:?}");
        for ((name, texts), (want_name, want_texts)) in got.iter().zip(&want) {
            assert_eq!(name, want_name);
            assert_eq!(texts, want_texts, "{name}");
        }
    }

    // fill_program_latest가 줄의 설치 방법으로 묻는 곳을 고릅니다.
    #[test]
    fn a_claude_native_row_asks_github_and_the_others_ask_npm() {
        let mut server = mockito::Server::new();
        let release = answers(
            &mut server,
            "/repos/anthropics/claude-code/releases/latest",
            r#"{"tag_name":"v2.1.341"}"#,
            1,
        );
        let registry = answers(
            &mut server,
            "/@anthropic-ai%2Fclaude-code/latest",
            r#"{"version":"2.1.337"}"#,
            1,
        );
        let private_one = answers(
            &mut server,
            "/@demo%2Fclaude/latest",
            r#"{"version":"9.9.9"}"#,
            0,
        );
        let table = ProgramSources::default();
        // 비공개 이름을 적은 표입니다.
        let private = sources_of(
            &[program_item("claude", Some("npm:@demo/claude"))],
            &["@demo/".to_string()],
        );
        let latest = with_net(&server, &[], |net| {
            let mut cycles = HashMap::new();
            // 줄 하나의 최신을 채워 돌려줍니다.
            let mut ask = |row: ProgramVersion, sources: &ProgramSources| {
                let mut rows = vec![row];
                fill_program_latest(net, &mut rows, &mut cycles, sources);
                rows.remove(0).latest
            };
            let claude = |version: &str| program("claude", Some(version), None);
            [
                ask(
                    installed(
                        claude("2.1.341"),
                        InstallKind::ClaudeNative,
                        Some("2.1.341"),
                    ),
                    &table,
                ),
                ask(
                    installed(claude("2.1.337"), InstallKind::NpmGlobal, None),
                    &table,
                ),
                ask(claude("2.1.337"), &table), // 설치 방법이 없는 줄
                // 비공개 이름을 적은 줄은 claude-native여도 어디에도 묻지 않습니다.
                ask(
                    installed(claude("2.1.341"), InstallKind::ClaudeNative, None),
                    &private,
                ),
            ]
        });
        let latest: Vec<Option<&str>> = latest.iter().map(|v| v.as_deref()).collect();
        assert_eq!(
            latest,
            [Some("2.1.341"), Some("2.1.337"), Some("2.1.337"), None]
        );
        release.assert(); // GitHub는 한 번
        registry.assert(); // npm도 한 번(둘째 줄은 읽어 둔 값으로 답합니다)
        private_one.assert(); // 적어 둔 비공개 이름은 묻지 않습니다
    }

    #[test]
    fn an_item_source_changes_which_cycle_and_latest_are_used() {
        // node를 다른 곳에서 읽게 적으면 nodejs의 지원 종료 정보는 쓰지 않습니다.
        let cycles = cycle_map(&[("nodejs", NODE)]);
        let programs = [program("node", Some("20.19.0"), Some("20.19.5"))];
        let sources = sources_of(&[program_item("node", Some("github:demo/node-fork"))], &[]);
        let f = program_findings(
            &programs,
            &cycles,
            today(),
            now(),
            &mac(),
            &sources,
            &BTreeMap::new(),
        );
        let ids: Vec<&str> = f.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, vec!["program.outdated:demo-mac/node"]);

        // 직접 적은 곳에서 최신을 읽습니다.
        let mut server = mockito::Server::new();
        let fork = server
            .mock("GET", "/repos/demo/node-fork/releases/latest")
            .with_body(r#"{"tag_name":"v21.0.0"}"#)
            .expect(1)
            .create();
        let cli = server
            .mock("GET", "/@demo%2Fcli/latest")
            .with_body(r#"{"version":"1.5.0"}"#)
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = Http::new().unwrap();
        let urls = Sources {
            npm: server.url(),
            github_api: server.url(),
            endoflife: server.url(),
            ..Sources::default()
        };
        let mut net = Net::new(&http, &cache, &urls, false, now());
        let sources = sources_of(
            &[
                program_item("node", Some("github:demo/node-fork")),
                program_item("demo-cli", Some("npm:@demo/cli")),
            ],
            &[],
        );
        let mut programs = vec![
            program("node", Some("20.19.0"), None),
            program("demo-cli", Some("1.0.0"), None),
        ];
        let mut cycles = HashMap::new();
        fill_program_latest(&mut net, &mut programs, &mut cycles, &sources);
        let latest: Vec<Option<&str>> = programs.iter().map(|p| p.latest.as_deref()).collect();
        assert_eq!(latest, vec![Some("21.0.0"), Some("1.5.0")]);
        assert!(cycles.is_empty());
        fork.assert();
        cli.assert();
    }

    // 읽는 곳이 비공개 이름 패턴으로 시작하는 npm 패키지면 묻지 않습니다. 표로 물러나지도 않아 최신을 모릅니다.
    // 패턴이 없으면 지금처럼 묻습니다.
    #[test]
    fn a_private_npm_source_is_not_looked_up() {
        let items = [
            program_item("demo-cli", Some("npm:@demo/cli")),
            // 표에 있는 이름이어도 표의 곳(@anthropic-ai/claude-code)으로 물러나지 않습니다.
            program_item("claude", Some("npm:@demo/claude")),
        ];
        let latest_of = |patterns: &[String], expected: usize| {
            let mut server = mockito::Server::new();
            let cli = server
                .mock("GET", "/@demo%2Fcli/latest")
                .with_body(r#"{"version":"1.5.0"}"#)
                .expect(expected)
                .create();
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), now());
            let http = Http::new().unwrap();
            let urls = Sources {
                npm: server.url(),
                ..Sources::default()
            };
            let mut net = Net::new(&http, &cache, &urls, false, now());
            let sources = sources_of(&items[..1], patterns);
            let mut programs = vec![program("demo-cli", Some("1.0.0"), None)];
            fill_program_latest(&mut net, &mut programs, &mut HashMap::new(), &sources);
            fill_program_status(&mut programs, &[], &mac());
            cli.assert();
            programs.remove(0)
        };

        let private = vec!["@demo/".to_string()];
        let sources = sources_of(&items, &private);
        assert_eq!(sources.pick("demo-cli", None), ProgramSource::Unknown);
        assert_eq!(sources.pick("claude", None), ProgramSource::Unknown);
        // 요청이 없고(expect 0) 최신은 없고 상태는 "최신 확인 안 함"(Unknown)입니다.
        let row = latest_of(&private, 0);
        assert_eq!(row.latest, None);
        assert_eq!(row.status, ProgramStatus::Unknown);
        // 대소문자는 가리지 않습니다. 패턴이나 읽는 곳의 이름을 다른 대소문자로 적어도 묻지 않습니다.
        let other_case = vec!["@DEMO/".to_string()];
        assert_eq!(
            sources_of(&items, &other_case).pick("demo-cli", None),
            ProgramSource::Unknown
        );
        let row = latest_of(&other_case, 0);
        assert_eq!(row.latest, None);
        let capital = [program_item("demo-cli", Some("npm:@Demo/cli"))];
        assert_eq!(
            sources_of(&capital, &private).pick("demo-cli", None),
            ProgramSource::Unknown
        );

        // 패턴이 없으면 요청 한 번으로 최신을 읽습니다.
        let row = latest_of(&[], 1);
        assert_eq!(row.latest.as_deref(), Some("1.5.0"));
        let sources = sources_of(&items, &[]);
        assert_eq!(sources.pick("demo-cli", None), npm("@demo/cli"));
        assert_eq!(sources.pick("claude", None), npm("@demo/claude"));
    }

    // 항목에 적은 endoflife 제품이 그 서비스에 없으면(404) 그 프로그램의 최신만 모르고, endoflife 조회는 실패가 아닙니다.
    // 코드가 아는 제품(node → nodejs)이 404면 지금처럼 조회 실패입니다. (주소가 바뀌었을 수 있습니다)
    #[test]
    fn an_endoflife_product_written_on_an_item_that_is_not_there_is_no_failure() {
        let run = |path: &str, sources: &ProgramSources, name: &str| {
            let mut server = mockito::Server::new();
            let missing = server.mock("GET", path).with_status(404).expect(1).create();
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), now());
            let http = Http::new().unwrap();
            let urls = Sources {
                endoflife: server.url(),
                ..Sources::default()
            };
            let mut net = Net::new(&http, &cache, &urls, false, now());
            let mut programs = vec![program(name, Some("20.1.0"), None)];
            let mut cycles = HashMap::new();
            fill_program_latest(&mut net, &mut programs, &mut cycles, sources);
            missing.assert();
            assert_eq!(programs[0].latest, None);
            assert!(cycles.is_empty());
            net.statuses
        };

        let written = sources_of(&[program_item("demo-cli", Some("endoflife:nope"))], &[]);
        let statuses = run("/api/nope.json", &written, "demo-cli");
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].source, "endoflife");
        assert!(statuses[0].ok, "{statuses:?}");

        let statuses = run("/api/nodejs.json", &ProgramSources::default(), "node");
        assert_eq!(statuses.len(), 1);
        assert!(!statuses[0].ok);
        assert_eq!(statuses[0].error.as_deref(), Some("찾을 수 없습니다 (404)"));
    }

    #[test]
    fn program_major_minor_and_eol() {
        let programs = [
            // 첫 자리가 0으로 같고 둘째 자리가 다르므로 Minor입니다.
            program("codex", Some("0.164.0"), Some("0.170.0")),
            program("claude", Some("2.1.312"), Some("3.0.0")),
            // cycle 20은 종료됐으므로 최신(20.19.5)이 더 높아도 outdated는 내지 않습니다.
            program("node", Some("20.19.0"), Some("20.19.5")),
        ];
        let cycles = cycle_map(&[("nodejs", NODE)]);
        let f = program_findings(
            &programs,
            &cycles,
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        let brief: Vec<(&str, Severity)> = f.iter().map(|f| (f.id.as_str(), f.severity)).collect();
        assert_eq!(
            brief,
            vec![
                ("program.eol:demo-mac/node", Severity::Medium),
                ("program.outdated:demo-mac/claude", Severity::Medium),
                ("program.outdated:demo-mac/codex", Severity::Low),
            ]
        );
        assert_eq!(f[0].title, "demo-mac 프로그램 지원이 끝남 (안내)");
        assert_eq!(f[0].evidence, vec!["node 20.19.0 지원 종료 2026-04-30"]);
        assert_eq!(f[1].title, "demo-mac 프로그램이 뒤처짐 (안내)");
        assert_eq!(f[1].evidence, vec!["claude 2.1.312 → 3.0.0"]);
        assert_eq!(f[2].evidence, vec!["codex 0.164.0 → 0.170.0"]);
        // 등록한 장비는 설치 방법을 모르면 명령을 붙이지 않습니다.
        let commands: Vec<Option<&str>> = f.iter().map(|f| f.suggestion.as_deref()).collect();
        assert_eq!(commands, vec![None, None, None]);
    }

    #[test]
    fn program_findings_are_company_scope_on_a_company_device() {
        let programs = [program("gh", Some("2.80.0"), Some("2.90.0"))];
        let f = program_findings(
            &programs,
            &HashMap::new(),
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].scope, Scope::Company);
        assert_eq!(f[0].menu, Menu::Program);
        assert_eq!(f[0].category, Category::Version);
        assert_eq!(f[0].host.as_deref(), Some("demo-mac"));
        assert_eq!(f[0].project, None);
        assert_eq!(f[0].first_seen, now());
        // 설치 방법을 모르는 gh에는 brew 명령을 붙이지 않습니다.
        assert_eq!(f[0].suggestion, None);
    }

    #[test]
    fn nothing_is_reported_for_current_unknown_or_missing_versions() {
        let programs = [
            program("rustc", Some("1.91.0"), Some("1.91.0")),
            program("gh", Some("2.90.0"), Some("2.80.0")),
            program("docker", None, Some("29.0.0")),
            program("claude", Some("2.1.0"), None),
            program("node", Some("22.1.0"), None),
        ];
        let cycles = cycle_map(&[("nodejs", NODE)]);
        assert!(
            program_findings(
                &programs,
                &cycles,
                today(),
                now(),
                &mac(),
                &ProgramSources::default(),
                &BTreeMap::new()
            )
            .is_empty()
        );
    }

    #[test]
    fn ended_python_gets_eol_with_its_cycle() {
        let cycles = cycle_map(&[("python", PYTHON)]);
        let programs = [program("python3", Some("3.8.10"), Some("3.8.20"))];
        let f = program_findings(
            &programs,
            &cycles,
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, "program.eol:demo-mac/python3");
        assert_eq!(f[0].evidence, vec!["python3 3.8.10 지원 종료 2024-10-07"]);
        assert_eq!(f[0].suggestion, None);
    }

    #[test]
    fn findings_carry_the_registered_name_and_scope() {
        let host = ProgramHost::This {
            name: "demo home".into(),
            scope: Scope::Personal,
        };
        let programs = [program("docker", Some("27.0.0"), Some("28.0.0"))];
        let f = program_findings(
            &programs,
            &HashMap::new(),
            today(),
            now(),
            &host,
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        assert_eq!(f[0].id, "program.outdated:demo home/docker");
        assert_eq!(f[0].scope, Scope::Personal);
        assert_eq!(f[0].host.as_deref(), Some("demo home"));
        assert_eq!(f[0].title, "demo home 프로그램이 뒤처짐 (안내)");
        assert_eq!(f[0].suggestion, None);
        assert_eq!(
            program_status(&programs[0], &f, &host),
            ProgramStatus::Major
        );
        // 같은 프로그램이라도 장비가 다르면 결과 이름이 다릅니다.
        let other = program_findings(
            &programs,
            &HashMap::new(),
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        assert_eq!(other[0].id, "program.outdated:demo-mac/docker");
        assert_eq!(other[0].suggestion, None);
    }

    #[test]
    fn an_unread_program_gets_a_low_finding_with_its_reason() {
        let mut programs = vec![
            unread("demo-bad", ProgramProblem::BadCommand),
            unread("demo-access", ProgramProblem::NoAccess),
            unread("demo-exec", ProgramProblem::NotExecutable),
            unread("demo-slow", ProgramProblem::Timeout),
            unread("demo-start", ProgramProblem::NotStarted),
            unread("demo-fail", ProgramProblem::Failed),
            unread("demo-quiet", ProgramProblem::NoVersion),
        ];
        // 지난 결과가 남은 읽지 못함 줄입니다. 지원이 끝난 cycle 20이어도 eol을 다시 내지 않습니다.
        programs.push(ProgramVersion {
            version: Some("20.19.0".to_string()),
            latest: Some("20.19.5".to_string()),
            ..unread("node", ProgramProblem::Timeout)
        });
        let f = program_findings(
            &programs,
            &cycle_map(&[("nodejs", NODE)]),
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        let ids: Vec<&str> = f.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "program.unread:demo-mac/demo-access",
                "program.unread:demo-mac/demo-bad",
                "program.unread:demo-mac/demo-exec",
                "program.unread:demo-mac/demo-fail",
                "program.unread:demo-mac/demo-quiet",
                "program.unread:demo-mac/demo-slow",
                "program.unread:demo-mac/demo-start",
                "program.unread:demo-mac/node",
            ]
        );
        let reasons = [
            (
                "demo-bad",
                "demo-bad: 항목의 명령을 쓸 수 없습니다. 프로그램 이름이나 경로 하나만 적으세요",
            ),
            (
                "demo-access",
                "demo-access: 적어 둔 경로를 볼 권한이 없습니다",
            ),
            ("demo-exec", "demo-exec: 파일은 있지만 실행할 수 없습니다"),
            (
                "demo-slow",
                "demo-slow: 버전을 묻는 명령이 10초 안에 끝나지 않아 멈췄습니다",
            ),
            ("demo-start", "demo-start: 프로그램을 시작하지 못했습니다"),
            ("demo-fail", "demo-fail: 버전을 묻는 명령이 실패했습니다"),
            ("demo-quiet", "demo-quiet: 답에서 버전을 찾지 못했습니다"),
        ];
        for (name, evidence) in reasons {
            let id = format!("program.unread:demo-mac/{name}");
            let found = f.iter().find(|f| f.id == id).unwrap();
            assert_eq!(found.severity, Severity::Low, "{name}");
            assert_eq!(
                found.title, "demo-mac 프로그램 버전을 읽지 못함 (안내)",
                "{name}"
            );
            assert_eq!(found.evidence, vec![evidence], "{name}");
            assert_eq!(found.suggestion, None, "{name}");
            assert_eq!(found.scope, Scope::Company, "{name}");
            assert_eq!(found.menu, Menu::Program, "{name}");
            assert_eq!(found.host.as_deref(), Some("demo-mac"), "{name}");
        }
        assert_eq!(
            f[7].evidence,
            vec!["node: 버전을 묻는 명령이 10초 안에 끝나지 않아 멈췄습니다"]
        );
    }

    #[test]
    fn a_failed_program_names_its_exit_code() {
        let programs = [
            unread("demo-fail", ProgramProblem::Failed),
            unread("demo-quiet", ProgramProblem::NoVersion),
            unread("demo-lost", ProgramProblem::Failed),
        ];
        let f = program_findings(
            &programs,
            &HashMap::new(),
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::from([("demo-fail".to_string(), 3), ("demo-quiet".to_string(), 7)]),
        );
        let evidence: Vec<&str> = f
            .iter()
            .flat_map(|f| f.evidence.iter().map(String::as_str))
            .collect();
        assert_eq!(
            evidence,
            vec![
                "demo-fail: 버전을 묻는 명령이 실패했습니다 (종료 코드 3)",
                "demo-lost: 버전을 묻는 명령이 실패했습니다",
                "demo-quiet: 답에서 버전을 찾지 못했습니다",
            ]
        );
    }

    #[test]
    fn no_finding_for_absent_no_path_or_cut_rows() {
        let programs = [
            ProgramVersion::new("demo-gone", ProgramStatus::Absent),
            unread("demo-path", ProgramProblem::NoPath),
            unread("demo-cut", ProgramProblem::Cut),
            ProgramVersion::new("demo-plain", ProgramStatus::Unread),
        ];
        let f = program_findings(
            &programs,
            &HashMap::new(),
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::from([("demo-cut".to_string(), 1)]),
        );
        assert_eq!(f, Vec::<Finding>::new());
        // 결과를 내지 않는 두 까닭에도 이름 아래의 글이 있습니다.
        assert_eq!(
            ProgramProblem::NoPath.text(),
            "PATH를 읽지 못해 찾지 않았습니다"
        );
        assert_eq!(ProgramProblem::Cut.text(), "장비의 답이 중간에 끊겼습니다");
    }

    #[test]
    fn a_brew_formula_gets_brew_upgrade_with_the_formula() {
        let brew = |name: &str, version: &str, latest: &str, formula: Option<&str>| {
            installed(
                program(name, Some(version), Some(latest)),
                InstallKind::BrewFormula,
                formula,
            )
        };
        let programs = [
            brew("gh", "2.80.0", "2.90.0", Some("gh")),
            brew("python3", "3.13.3", "3.13.9", Some("python@3.13")),
            brew("demo-mark", "1.0.0", "1.1.0", Some("demo.kit_cli+x-1@2")),
            brew("demo-space", "1.0.0", "1.1.0", Some("demo kit")),
            brew("demo-hangul", "1.0.0", "1.1.0", Some("데모")),
            brew("demo-empty", "1.0.0", "1.1.0", Some("")),
            brew("demo-none", "1.0.0", "1.1.0", None),
        ];
        let f = program_findings(
            &programs,
            &cycle_map(&[("python", PYTHON)]),
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        let commands = [
            ("gh", Some("brew upgrade gh")),
            ("python3", Some("brew upgrade python@3.13")),
            ("demo-mark", Some("brew upgrade demo.kit_cli+x-1@2")),
            ("demo-space", None),
            ("demo-hangul", None),
            ("demo-empty", None),
            ("demo-none", None),
        ];
        for (name, command) in commands {
            assert_eq!(
                command_of(&f, &format!("program.outdated:demo-mac/{name}")),
                command,
                "{name}"
            );
        }
    }

    // 붙여 넣으면 brew가 옵션으로 읽으므로 `-`로 시작하는 포뮬러에는 명령을 내지 않는다. (설계 6.12의 3)
    #[test]
    fn a_formula_starting_with_a_dash_gets_no_command() {
        let brew = |name: &str, formula: &str| {
            installed(
                program(name, Some("1.0.0"), Some("1.1.0")),
                InstallKind::BrewFormula,
                Some(formula),
            )
        };
        let programs = [
            brew("demo-dash", "-demo"),
            brew("demo-flag", "--demo-flag"),
            brew("demo-cli", "demo-cli"),
        ];
        let f = program_findings(
            &programs,
            &cycle_map(&[("python", PYTHON)]),
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        for (name, command) in [
            ("demo-dash", None),
            ("demo-flag", None),
            ("demo-cli", Some("brew upgrade demo-cli")),
        ] {
            assert_eq!(
                command_of(&f, &format!("program.outdated:demo-mac/{name}")),
                command,
                "{name}"
            );
        }
    }

    // python@3.8은 올려도 3.8입니다.
    #[test]
    fn an_ended_formula_with_an_at_sign_gets_no_command() {
        let programs = [
            installed(
                program("python3", Some("3.8.10"), Some("3.8.20")),
                InstallKind::BrewFormula,
                Some("python@3.8"),
            ),
            installed(
                program("node", Some("20.19.0"), Some("20.19.5")),
                InstallKind::BrewFormula,
                Some("node"),
            ),
        ];
        let f = program_findings(
            &programs,
            &cycle_map(&[("nodejs", NODE), ("python", PYTHON)]),
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        assert_eq!(command_of(&f, "program.eol:demo-mac/python3"), None);
        assert_eq!(
            command_of(&f, "program.eol:demo-mac/node"),
            Some("brew upgrade node")
        );
    }

    #[test]
    fn rustup_gets_rustup_update() {
        let programs = [
            installed(
                program("cargo", Some("1.90.0"), Some("1.91.0")),
                InstallKind::Rustup,
                None,
            ),
            installed(
                program("demo-tool", Some("1.0.0"), Some("1.1.0")),
                InstallKind::Cargo,
                None,
            ),
        ];
        let f = program_findings(
            &programs,
            &HashMap::new(),
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        assert_eq!(
            command_of(&f, "program.outdated:demo-mac/cargo"),
            Some("rustup update")
        );
        assert_eq!(command_of(&f, "program.outdated:demo-mac/demo-tool"), None);
    }

    #[test]
    fn a_registered_device_gets_no_command_by_program_name() {
        let programs = [
            program("claude", Some("2.1.0"), Some("2.2.0")),
            program("codex", Some("0.164.0"), Some("0.170.0")),
            program("pm2", Some("5.4.0"), Some("6.0.1")),
            program("node", Some("22.1.0"), Some("22.21.1")),
            program("python3", Some("3.13.3"), Some("3.13.9")),
            program("docker", Some("28.0.0"), Some("29.1.2")),
            program("gh", Some("2.80.0"), Some("2.90.0")),
            program("rustc", Some("1.90.0"), Some("1.91.0")),
        ];
        let f = program_findings(
            &programs,
            &HashMap::new(),
            today(),
            now(),
            &ProgramHost::This {
                name: "demo-mini".into(),
                scope: Scope::Personal,
            },
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        assert_eq!(f.len(), 8);
        let commands: Vec<(&str, &str)> = f
            .iter()
            .filter_map(|f| Some((f.id.as_str(), f.suggestion.as_deref()?)))
            .collect();
        assert_eq!(commands, Vec::<(&str, &str)>::new());
        // 직접 둔 파일인 gh에도 명령을 붙이지 않습니다.
        let programs = [installed(
            program("gh", Some("2.80.0"), Some("2.90.0")),
            InstallKind::PlainFile,
            None,
        )];
        let f = program_findings(
            &programs,
            &HashMap::new(),
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        assert_eq!(command_of(&f, "program.outdated:demo-mac/gh"), None);
    }

    #[test]
    fn fill_program_latest_uses_registries_and_endoflife_cycles() {
        let mut server = mockito::Server::new();
        server
            .mock("GET", "/@anthropic-ai%2Fclaude-code/latest")
            .with_body(r#"{"version":"3.0.0"}"#)
            .expect(1)
            .create();
        server
            .mock("GET", "/repos/rust-lang/rust/releases/latest")
            .with_body(r#"{"tag_name":"1.92.0"}"#)
            .expect(1)
            .create();
        // 버전이 없는 gh는 조회하지 않습니다.
        let gh = server
            .mock("GET", "/repos/cli/cli/releases/latest")
            .with_body(r#"{"tag_name":"v2.90.0"}"#)
            .expect(0)
            .create();
        // 지난 버전이 남은 읽지 못함 줄(pm2)도 묻지 않습니다.
        let pm2 = server
            .mock("GET", "/pm2/latest")
            .with_body(r#"{"version":"6.0.1"}"#)
            .expect(0)
            .create();
        let node = server
            .mock("GET", "/api/nodejs.json")
            .with_body(NODE)
            .expect(1)
            .create();
        // python은 맵에 이미 있으므로 가져오지 않습니다.
        let python = server
            .mock("GET", "/api/python.json")
            .with_body(PYTHON)
            .expect(0)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), now());
        let http = Http::new().unwrap();
        let sources = Sources {
            npm: server.url(),
            github_api: server.url(),
            endoflife: server.url(),
            ..Sources::default()
        };
        let mut net = Net::new(&http, &cache, &sources, false, now());
        let mut programs = vec![
            program("claude", Some("2.1.312"), None),
            program("node", Some("20.19.0"), None),
            program("python3", Some("3.13.3"), None),
            program("rustc", Some("1.91.0"), None),
            program("git", Some("2.50.1"), None),
            program("gh", None, None),
            ProgramVersion {
                status: ProgramStatus::Unread,
                ..program("pm2", Some("5.4.0"), None)
            },
        ];
        let mut cycles = cycle_map(&[("python", PYTHON)]);

        fill_program_latest(
            &mut net,
            &mut programs,
            &mut cycles,
            &ProgramSources::default(),
        );

        let latest: Vec<Option<&str>> = programs.iter().map(|p| p.latest.as_deref()).collect();
        assert_eq!(
            latest,
            vec![
                Some("3.0.0"),
                Some("20.19.5"),
                Some("3.13.9"),
                Some("1.92.0"),
                None,
                None,
                None
            ]
        );
        // 가져온 nodejs cycle이 맵에 들어갑니다.
        assert!(cycles.contains_key("nodejs"));
        gh.assert();
        node.assert();
        python.assert();
        pm2.assert();
    }

    #[test]
    fn program_status_lets_a_finding_win_then_compares_versions() {
        let eol = |name: &str| {
            base_finding(
                &mac(),
                format!("program.eol:demo-mac/{name}"),
                Severity::Medium,
                Category::Version,
                "t",
                now(),
            )
        };
        let outdated = |name: &str, severity| {
            base_finding(
                &mac(),
                format!("program.outdated:demo-mac/{name}"),
                severity,
                Category::Version,
                "t",
                now(),
            )
        };
        let findings = vec![
            eol("node"),
            outdated("claude", Severity::Medium),
            outdated("codex", Severity::Low),
        ];
        let status = |p: ProgramVersion| program_status(&p, &findings, &mac());
        // finding이 버전 비교보다 먼저입니다. (node는 최신보다 높아도 지원 종료)
        assert_eq!(
            status(program("node", Some("99.0.0"), Some("1.0.0"))),
            ProgramStatus::Eol
        );
        assert_eq!(
            status(program("claude", Some("1.0.0"), Some("2.0.0"))),
            ProgramStatus::Major
        );
        assert_eq!(
            status(program("codex", Some("1.0.0"), Some("1.1.0"))),
            ProgramStatus::Behind
        );
        // finding이 없으면 버전을 비교합니다.
        assert_eq!(
            status(program("gh", Some("2.0.0"), Some("2.0.0"))),
            ProgramStatus::Latest
        );
        assert_eq!(
            status(program("gh", Some("v2.1.0"), Some("2.0.9"))),
            ProgramStatus::Latest
        );
        assert_eq!(
            status(program("gh", Some("2.0"), Some("2.0.0"))),
            ProgramStatus::Latest
        );
        assert_eq!(
            status(program("gh", Some("1.9.0"), Some("2.0.0"))),
            ProgramStatus::Major
        );
        assert_eq!(
            status(program("gh", Some("2.0.0"), Some("2.0.1"))),
            ProgramStatus::Behind
        );
        assert_eq!(
            status(program("gh", Some("nightly"), Some("2.0.0"))),
            ProgramStatus::Unknown
        );
        assert_eq!(
            status(program("gh", Some("2.0.0"), Some("unknown"))),
            ProgramStatus::Unknown
        );
        // 최신을 모르면 Unknown, 설치 버전이 없으면 Unread입니다.
        assert_eq!(
            status(program("rustc", Some("1.80.0"), None)),
            ProgramStatus::Unknown
        );
        assert_eq!(
            status(program("git", None, Some("2.0.0"))),
            ProgramStatus::Unread
        );
        // 다른 장비(host)의 같은 이름 finding은 보지 않습니다.
        let other = vec![Finding {
            id: "program.eol:demo-mini/gh".to_string(),
            ..eol("gh")
        }];
        assert_eq!(
            program_status(&program("gh", Some("2.0.0"), Some("2.0.0")), &other, &mac()),
            ProgramStatus::Latest
        );
    }

    // 없음·읽지 못함 줄은 같은 이름의 결과가 있어도(지난 버전이 남아 있어도) 상태가 그대로입니다.
    #[test]
    fn program_status_leaves_absent_and_unread_rows_alone() {
        let findings = vec![
            base_finding(
                &mac(),
                "program.eol:demo-mac/demo-a".to_string(),
                Severity::Medium,
                Category::Version,
                "t",
                now(),
            ),
            base_finding(
                &mac(),
                "program.outdated:demo-mac/demo-b".to_string(),
                Severity::Medium,
                Category::Version,
                "t",
                now(),
            ),
        ];
        let status = |p: ProgramVersion| program_status(&p, &findings, &mac());
        assert_eq!(
            status(ProgramVersion::new("demo-a", ProgramStatus::Absent)),
            ProgramStatus::Absent
        );
        assert_eq!(
            status(ProgramVersion {
                version: Some("1.0.0".to_string()),
                latest: Some("2.0.0".to_string()),
                ..unread("demo-b", ProgramProblem::Timeout)
            }),
            ProgramStatus::Unread
        );
        assert_eq!(
            status(program("demo-c", None, Some("2.0.0"))),
            ProgramStatus::Unread
        );
    }

    #[test]
    fn fill_program_status_uses_the_rule_findings() {
        let mut programs = vec![
            program("node", Some("20.19.0"), Some("20.19.5")),
            program("codex", Some("0.164.0"), Some("0.170.0")),
            program("gh", None, None),
        ];
        let cycles = cycle_map(&[("nodejs", NODE)]);
        let findings = program_findings(
            &programs,
            &cycles,
            today(),
            now(),
            &mac(),
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        fill_program_status(&mut programs, &findings, &mac());
        let statuses: Vec<ProgramStatus> = programs.iter().map(|p| p.status).collect();
        assert_eq!(
            statuses,
            vec![
                ProgramStatus::Eol,
                ProgramStatus::Behind,
                ProgramStatus::Unread
            ]
        );
    }

    // 상태를 채울 때도 없음·읽지 못함 줄은 건너뛰고 까닭을 그대로 둡니다.
    #[test]
    fn fill_program_status_skips_absent_and_unread_rows() {
        let mut programs = vec![
            program("demo-a", Some("1.0.0"), Some("2.0.0")),
            ProgramVersion::new("demo-b", ProgramStatus::Absent),
            unread("demo-c", ProgramProblem::Failed),
        ];
        fill_program_status(&mut programs, &[], &mac());
        let statuses: Vec<ProgramStatus> = programs.iter().map(|p| p.status).collect();
        assert_eq!(
            statuses,
            vec![
                ProgramStatus::Major,
                ProgramStatus::Absent,
                ProgramStatus::Unread
            ]
        );
        assert_eq!(programs[2].problem, Some(ProgramProblem::Failed));
    }

    // 개인 PC demo-mini입니다.
    fn mini() -> ProgramHost {
        ProgramHost::This {
            name: "demo-mini".into(),
            scope: Scope::Personal,
        }
    }

    // 기록 하나(때는 now()에서 ago초 전, 길 Direct, 종류 Program). after·code는 None, timed_out은 false이고 시험이 ..rec(…)로 채운다.
    fn rec(name: &str, from: &str, to: &str, ago: i64, result: UpdateResult) -> UpdateRecord {
        UpdateRecord {
            at: now() - chrono::Duration::seconds(ago),
            route: UpdateRoute::Direct,
            kind: UpdateKind::Program,
            name: name.to_string(),
            from: from.to_string(),
            to: to.to_string(),
            after: None,
            code: None,
            timed_out: false,
            result,
        }
    }

    // state가 Read이고 records를 그대로 담은 칸(read_at은 Some(now())).
    fn read_log(records: Vec<UpdateRecord>) -> UpdateLog {
        UpdateLog {
            state: UpdateLogState::Read,
            tried_at: now(),
            read_at: Some(now()),
            dropped: 0,
            records,
        }
    }

    #[test]
    fn a_failed_newest_record_below_the_target_makes_one_high_finding() {
        let failed = UpdateRecord {
            code: Some(7),
            ..rec("claude", "2.1.97", "2.1.98", 60, UpdateResult::Failed)
        };
        let rows = [program("claude", Some("2.1.97"), Some("2.1.98"))];
        let log = read_log(vec![failed]);
        let f = update_failed_findings(&rows, &[], Some(&log), &[], &mini(), now());
        assert_eq!(f.len(), 1, "{f:#?}");
        let f = &f[0];
        assert_eq!(f.id, "program.update-failed:demo-mini/claude");
        assert_eq!(f.id, format!("{UPDATE_FAILED}demo-mini/claude"));
        assert_eq!(
            (f.severity, f.menu, f.category, f.scope),
            (
                Severity::High,
                Menu::Program,
                Category::Version,
                Scope::Personal
            )
        );
        assert_eq!(f.host.as_deref(), Some("demo-mini"));
        assert_eq!(f.title, "demo-mini 프로그램 올리기가 실패함");
        assert_eq!(f.evidence, ["claude 2.1.97 → 2.1.98", "종료 코드 7"]);
        assert_eq!(
            f.suggestion.as_deref(),
            Some("demo-mini의 터미널에서 직접 올려 보고 오류를 확인하세요")
        );
    }

    #[test]
    fn each_failure_has_its_cause_text() {
        let base = rec("claude", "2.1.97", "2.1.98", 60, UpdateResult::Failed);
        let cases = [
            (
                UpdateRecord {
                    timed_out: true,
                    ..base.clone()
                },
                "시간 초과",
            ),
            (
                UpdateRecord {
                    code: Some(7),
                    ..base.clone()
                },
                "종료 코드 7",
            ),
            (
                UpdateRecord {
                    code: Some(0),
                    after: Some("2.1.97".into()),
                    ..base.clone()
                },
                "올린 뒤 버전이 2.1.97입니다",
            ),
            (
                UpdateRecord {
                    code: Some(0),
                    ..base.clone()
                },
                "올린 뒤 버전을 읽지 못했습니다",
            ),
            (
                UpdateRecord {
                    result: UpdateResult::Lost,
                    ..base.clone()
                },
                "끝난 기록이 없습니다",
            ),
        ];
        for (record, want) in cases {
            assert_eq!(failure_cause(&record), want, "{record:?}");
            let rows = [program("claude", Some("2.1.97"), None)];
            let log = read_log(vec![record]);
            let f = update_failed_findings(&rows, &[], Some(&log), &[], &mini(), now());
            // 근거는 버전 줄과 까닭 줄 둘뿐이다(고정된 낱말과 버전).
            assert_eq!(
                f[0].evidence,
                ["claude 2.1.97 → 2.1.98".to_string(), want.to_string()]
            );
        }
    }

    // 줄 claude 2.1.97에 대어 본 결과 이름들입니다.
    fn failed_ids(rows: &[ProgramVersion], records: Vec<UpdateRecord>) -> Vec<String> {
        update_failed_findings(rows, &[], Some(&read_log(records)), &[], &mini(), now())
            .into_iter()
            .map(|f| f.id)
            .collect()
    }

    // 목록은 새 것부터입니다. 이름마다 가장 새 기록 하나만 봅니다.
    #[test]
    fn only_the_newest_record_of_a_name_counts() {
        let rows = [program("claude", Some("2.1.97"), None)];
        let done = |ago| rec("claude", "2.1.96", "2.1.97", ago, UpdateResult::Done);
        let failed = |ago| rec("claude", "2.1.97", "2.1.98", ago, UpdateResult::Failed);
        assert!(failed_ids(&rows, vec![done(60), failed(3600)]).is_empty());
        assert_eq!(
            failed_ids(&rows, vec![failed(60), done(3600)]),
            ["program.update-failed:demo-mini/claude"]
        );
    }

    // 깔린 버전이 찍은 버전에 닿으면 실패 기록이 남아 있어도 결과가 저절로 사라집니다.
    #[test]
    fn an_installed_version_at_or_above_the_target_makes_nothing() {
        let failed = || vec![rec("claude", "2.1.97", "2.1.98", 60, UpdateResult::Failed)];
        for version in ["2.1.98", "2.1.100"] {
            let rows = [program("claude", Some(version), None)];
            assert!(failed_ids(&rows, failed()).is_empty(), "{version}");
        }
    }

    // 깔린 버전이 없거나 세 칸이 아니어서 견줄 수 없으면 결과를 냅니다.
    #[test]
    fn a_version_that_cannot_be_compared_still_makes_the_finding() {
        let failed = || vec![rec("claude", "2.1.97", "2.1.98", 60, UpdateResult::Failed)];
        for version in [None, Some("2.1")] {
            let rows = [program("claude", version, None)];
            assert_eq!(
                failed_ids(&rows, failed()),
                ["program.update-failed:demo-mini/claude"],
                "{version:?}"
            );
        }
    }

    // 이번에 버전을 읽지 못한 줄은 합친 보고서가 보일 버전(지난 보고서의 같은 이름 줄의 버전)으로 견줍니다.
    // 읽지 못한 줄만 지난 줄을 봅니다. 지난 줄이 없거나 그 버전이 없거나 세 칸이 아니면 결과를 냅니다.
    #[test]
    fn an_unread_row_is_judged_by_its_last_known_version() {
        let failed = || vec![rec("claude", "2.1.97", "2.1.98", 60, UpdateResult::Failed)];
        let unread = ProgramVersion::new("claude", ProgramStatus::Unread);
        let absent = ProgramVersion::new("claude", ProgramStatus::Absent);
        let ids = |row: &ProgramVersion, last: &[ProgramVersion]| -> Vec<String> {
            update_failed_findings(
                std::slice::from_ref(row),
                last,
                Some(&read_log(failed())),
                &[],
                &mini(),
                now(),
            )
            .into_iter()
            .map(|f| f.id)
            .collect()
        };
        let want = ["program.update-failed:demo-mini/claude"];
        // (a), (b) 지난 버전이 찍은 버전 이상이면 내지 않습니다.
        for version in ["2.1.98", "2.2.0"] {
            let last = [program("claude", Some(version), None)];
            assert!(ids(&unread, &last).is_empty(), "{version}");
        }
        // (c) 지난 버전이 찍은 버전보다 낮으면 냅니다.
        let last = [program("claude", Some("2.1.97"), None)];
        assert_eq!(ids(&unread, &last), want);
        // (d) 지난 줄이 없으면 냅니다.
        assert_eq!(ids(&unread, &[]), want);
        // (e) 지난 줄에 버전이 없으면 냅니다.
        let last = [program("claude", None, None)];
        assert_eq!(ids(&unread, &last), want);
        // (f) 지난 버전이 세 칸이 아니면 냅니다.
        let last = [program("claude", Some("2.1"), None)];
        assert_eq!(ids(&unread, &last), want);
        // (g) 읽지 못함이 아닌 줄(없음)은 지난 줄을 보지 않습니다.
        let last = [program("claude", Some("2.1.98"), None)];
        assert_eq!(ids(&absent, &last), want);
    }

    // 종류가 프로그램인 기록만 봅니다. 모르는 종류의 실패 기록은 건너뛰고 그다음 프로그램 기록을 봅니다.
    #[test]
    fn a_record_of_an_unknown_kind_is_skipped() {
        let rows = [program("claude", Some("2.1.97"), None)];
        let unknown = UpdateRecord {
            kind: UpdateKind::Unknown,
            ..rec("claude", "2.1.97", "2.1.98", 60, UpdateResult::Failed)
        };
        let done = rec("claude", "2.1.96", "2.1.97", 3600, UpdateResult::Done);
        assert!(failed_ids(&rows, vec![unknown.clone(), done]).is_empty());
        assert!(failed_ids(&rows, vec![unknown]).is_empty());
    }

    // 화면(web/src/lib/programs.ts의 updateFailureText)도 failure_cause의 다섯 까닭 글을 같은 글자로 적습니다.
    #[test]
    fn the_screen_spells_the_failure_causes_like_the_finding() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web/src/lib/programs.ts");
        let screen = std::fs::read_to_string(&path).unwrap();
        let base = rec("claude", "2.1.97", "2.1.98", 60, UpdateResult::Failed);
        let timed_out = failure_cause(&UpdateRecord {
            timed_out: true,
            ..base.clone()
        });
        let lost = failure_cause(&UpdateRecord {
            result: UpdateResult::Lost,
            ..base.clone()
        });
        let code = failure_cause(&UpdateRecord {
            code: Some(7),
            ..base.clone()
        });
        let after = failure_cause(&UpdateRecord {
            code: Some(0),
            after: Some("2.1.97".into()),
            ..base.clone()
        });
        let unread = failure_cause(&UpdateRecord {
            code: Some(0),
            ..base.clone()
        });
        // 수와 버전을 떼어 낸 고정된 글입니다.
        let code_head = code.strip_suffix('7').unwrap().to_string();
        let (after_head, after_tail) = after.split_once("2.1.97").unwrap();
        let fixed = [timed_out, lost, code_head, unread];
        for text in &fixed {
            assert!(screen.contains(text.as_str()), "{text:?}");
        }
        // 버전 앞의 글과 뒤의 글은 한 줄에서 봅니다. 앞의 글 다음에 끼우는 자리(`${…}`)가 오고 바로 뒤의 글이 이어져야 합니다.
        // 뒤의 글만 찾으면 화면의 다른 줄에도 맞습니다.
        assert!(
            screen.lines().any(|line| {
                line.split_once(after_head)
                    .and_then(|(_, rest)| rest.split_once('}'))
                    .is_some_and(|(_, tail)| tail.starts_with(after_tail))
            }),
            "{after_head:?} … {after_tail:?}"
        );
    }

    #[test]
    fn a_running_record_makes_nothing() {
        let rows = [program("claude", Some("2.1.97"), None)];
        let running = rec("claude", "2.1.97", "2.1.98", 60, UpdateResult::Running);
        assert!(failed_ids(&rows, vec![running]).is_empty());
    }

    #[test]
    fn a_lost_record_counts_as_a_failure() {
        let rows = [program("claude", Some("2.1.97"), None)];
        let lost = rec("claude", "2.1.97", "2.1.98", 3600, UpdateResult::Lost);
        let log = read_log(vec![lost]);
        let f = update_failed_findings(&rows, &[], Some(&log), &[], &mini(), now());
        assert_eq!(f.len(), 1, "{f:#?}");
        assert_eq!(f[0].id, "program.update-failed:demo-mini/claude");
        assert_eq!(
            f[0].evidence,
            ["claude 2.1.97 → 2.1.98", "끝난 기록이 없습니다"]
        );
    }

    // 모르는 낱말은 실패로도 올림으로도 세지 않습니다. 깔린 버전이 낮아 실패와 올림이면 저마다 결과가 나는 자리에서 봅니다.
    #[test]
    fn an_unknown_result_word_makes_no_finding() {
        let rows = [program("claude", Some("2.1.97"), None)];
        let of = |result| failed_ids(&rows, vec![rec("claude", "2.1.97", "2.1.98", 60, result)]);
        assert!(of(UpdateResult::Unknown).is_empty());
        for result in [UpdateResult::Failed, UpdateResult::Done] {
            assert_eq!(of(result).len(), 1, "{result:?}");
        }
    }

    // 올림이라고 적힌 claude 2.1.97 → 2.1.98입니다. 실제 기록처럼 올린 뒤에 읽은 버전이 있습니다.
    fn done_record(ago: i64) -> UpdateRecord {
        UpdateRecord {
            after: Some("2.1.98".into()),
            ..rec("claude", "2.1.97", "2.1.98", ago, UpdateResult::Done)
        }
    }

    // 장비의 기록은 올림인데 이번에 읽은 버전이 그보다 낮으면 실패한 올리기와 같은 결과를 냅니다. 까닭의 글만 다릅니다.
    #[test]
    fn a_done_record_read_lower_makes_the_failed_finding() {
        let row = || program("claude", Some("2.1.97"), None);
        let log = read_log(vec![done_record(60)]);
        let done = update_failed_findings(&[row()], &[], Some(&log), &[], &mini(), now());
        assert_eq!(done.len(), 1, "{done:#?}");
        assert_eq!(done[0].evidence, DONE_LOWER);
        let failed = read_log(vec![rec(
            "claude",
            "2.1.97",
            "2.1.98",
            60,
            UpdateResult::Failed,
        )]);
        let failed = update_failed_findings(&[row()], &[], Some(&failed), &[], &mini(), now());
        assert_eq!(
            Finding {
                evidence: failed[0].evidence.clone(),
                ..done[0].clone()
            },
            failed[0]
        );
        // 가장 새 시도일 때만입니다. 봇의 더 늦은 기록이 있으면 그것으로 정합니다
        assert!(evidence(row(), Some(&log), &[by_bot(10, BotMark::Pending)]).is_empty());
        assert_eq!(
            evidence(row(), Some(&log), &[by_bot(3600, BotMark::Failed)]),
            [DONE_LOWER]
        );
        // 이번에 읽은 기록이 아니면 내지 않습니다
        let unread = UpdateLog {
            state: UpdateLogState::Unread,
            ..log
        };
        assert!(evidence(row(), Some(&unread), &[]).is_empty());
    }

    // 읽은 버전이 올림의 버전과 같거나 높으면 없습니다. 견줄 수 없는 버전도 내지 않습니다(봇의 것과 다름).
    #[test]
    fn a_done_record_reached_or_not_comparable_makes_nothing() {
        for version in ["2.1.98", "2.1.100", "demo"] {
            let rows = [program("claude", Some(version), None)];
            assert!(
                failed_ids(&rows, vec![done_record(60)]).is_empty(),
                "{version}"
            );
        }
    }

    // 이번에 버전을 읽지 못했으면 없습니다. 지난 보고서의 버전이나 줄에 남은 버전이 낮아도 보지 않습니다.
    #[test]
    fn a_done_record_makes_nothing_when_the_version_was_not_read() {
        let log = read_log(vec![done_record(60)]);
        let last = [program("claude", Some("2.1.97"), None)];
        for status in [ProgramStatus::Unread, ProgramStatus::Absent] {
            for version in [None, Some("2.1.97".to_string())] {
                let row = ProgramVersion {
                    version,
                    ..ProgramVersion::new("claude", status)
                };
                let found = update_failed_findings(&[row], &last, Some(&log), &[], &mini(), now());
                assert!(found.is_empty(), "{status:?}: {found:#?}");
            }
        }
        assert!(failed_ids(&[program("claude", None, None)], vec![done_record(60)]).is_empty());
    }

    // 칸이 없거나 이번에 읽은 것(Read)이 아니면 실패 기록이 들어 있어도 내지 않습니다.
    #[test]
    fn a_log_that_was_not_read_this_time_makes_nothing() {
        let rows = [program("claude", Some("2.1.97"), None)];
        let failed = rec("claude", "2.1.97", "2.1.98", 60, UpdateResult::Failed);
        assert!(update_failed_findings(&rows, &[], None, &[], &mini(), now()).is_empty());
        for state in [
            UpdateLogState::Absent,
            UpdateLogState::Unread,
            UpdateLogState::Unknown,
        ] {
            let log = UpdateLog {
                state,
                ..read_log(vec![failed.clone()])
            };
            assert!(
                update_failed_findings(&rows, &[], Some(&log), &[], &mini(), now()).is_empty(),
                "{state:?}"
            );
        }
    }

    // 등록하지 않은 이름의 기록에는 결과를 내지 않습니다.
    #[test]
    fn records_of_names_that_are_not_registered_make_nothing() {
        let rows = [program("claude", Some("2.1.97"), None)];
        let other = rec("demo-other", "2.1.97", "2.1.98", 60, UpdateResult::Failed);
        assert!(failed_ids(&rows, vec![other]).is_empty());
    }

    // 기록의 이름은 바꿔 적은 글이라 줄의 이름도 바꿔 적어 견줍니다.
    #[test]
    fn a_record_name_matches_its_rewritten_program_name() {
        let failed = |name: &str| vec![rec(name, "2.1.97", "2.1.98", 60, UpdateResult::Failed)];
        let rewritten = shown_name("de\u{1b}mo");
        let rows = [program("de\u{1b}mo", Some("2.1.97"), None)];
        assert_eq!(
            failed_ids(&rows, failed(&rewritten)),
            ["program.update-failed:demo-mini/de\u{1b}mo"]
        );
        // 글자가 다른 이름의 기록에는 맞지 않습니다.
        for name in ["Claude", "claude "] {
            let rows = [program(name, Some("2.1.97"), None)];
            assert!(failed_ids(&rows, failed("claude")).is_empty(), "{name:?}");
        }
        // 한계: 바꿔 적은 글을 글자 그대로 이름으로 가진 줄도 같은 기록에 맞습니다(shown_name은 역슬래시를 바꿔 적지 않습니다. 결정 13).
        let rows = [program(&rewritten, Some("2.1.97"), None)];
        assert_eq!(
            update_failed_findings(
                &rows,
                &[],
                Some(&read_log(failed(&rewritten))),
                &[],
                &mini(),
                now()
            )
            .len(),
            1
        );
    }

    // 실패 결과가 있어도 줄의 상태는 버전으로 정해진 그대로입니다.
    #[test]
    fn the_row_status_is_unchanged_by_a_failure() {
        let row = program("claude", Some("2.1.97"), Some("2.1.98"));
        let failed = rec("claude", "2.1.97", "2.1.98", 60, UpdateResult::Failed);
        let mut findings = Vec::new();
        let before = program_status(&row, &findings, &mini());
        assert_eq!(before, ProgramStatus::Behind);
        findings.extend(update_failed_findings(
            std::slice::from_ref(&row),
            &[],
            Some(&read_log(vec![failed])),
            &[],
            &mini(),
            now(),
        ));
        assert_eq!(findings.len(), 1, "{findings:#?}");
        assert_eq!(program_status(&row, &findings, &mini()), before);
    }

    // 봇이 한 일 하나(때는 now()에서 ago초 전, claude 2.1.97 → 2.1.98). 봇의 말은 표시에서 되짚은 것입니다.
    fn by_bot(ago: i64, mark: BotMark) -> BotRecord {
        BotRecord {
            at: now() - chrono::Duration::seconds(ago),
            name: "claude".into(),
            from: Some("2.1.97".into()),
            to: "2.1.98".into(),
            result: match mark {
                BotMark::Failed => BotResult::Failed,
                BotMark::Skipped => BotResult::Skipped,
                BotMark::Unknown => BotResult::Unknown,
                BotMark::Confirmed | BotMark::Mismatch | BotMark::Pending => BotResult::Ok,
            },
            mark,
        }
    }

    // 줄 claude를 기록 칸과 봇이 한 일에 대어 본 결과의 근거들입니다.
    fn evidence(
        row: ProgramVersion,
        log: Option<&UpdateLog>,
        bot: &[BotRecord],
    ) -> Vec<Vec<String>> {
        update_failed_findings(&[row], &[], log, bot, &mini(), now())
            .into_iter()
            .map(|f| f.evidence)
            .collect()
    }

    const FROM_LOG: [&str; 2] = ["claude 2.1.97 → 2.1.98", "종료 코드 7"];
    const DONE_LOWER: [&str; 2] = [
        "claude 2.1.97 → 2.1.98",
        "올렸다고 기록됐지만 읽은 버전은 2.1.97입니다",
    ];
    const BOT_FAILED: [&str; 2] = ["claude 2.1.97 → 2.1.98", "봇이 깔지 못했다고 적었습니다"];
    const BOT_MISMATCH: [&str; 2] = [
        "claude 2.1.97 → 2.1.98",
        "봇은 깔았다고 적었지만 읽은 버전은 2.1.97입니다",
    ];

    // 기록과 봇이 한 일 가운데 늦은 것 하나로 정합니다. 때가 같으면 봇의 것입니다.
    #[test]
    fn a_bot_record_newer_than_the_log_decides_the_finding() {
        let failed = |ago| {
            read_log(vec![UpdateRecord {
                code: Some(7),
                ..rec("claude", "2.1.97", "2.1.98", ago, UpdateResult::Failed)
            }])
        };
        let done = |ago| {
            read_log(vec![rec(
                "claude",
                "2.1.96",
                "2.1.97",
                ago,
                UpdateResult::Done,
            )])
        };
        let row = || program("claude", Some("2.1.97"), None);
        let of = |log: &UpdateLog, bot: BotRecord| evidence(row(), Some(log), &[bot]);
        // 봇의 것이 늦거나 같은 때
        for ago in [60, 3600] {
            assert_eq!(
                of(&failed(3600), by_bot(ago, BotMark::Mismatch)),
                [BOT_MISMATCH]
            );
            assert_eq!(
                of(&failed(3600), by_bot(ago, BotMark::Failed)),
                [BOT_FAILED]
            );
            assert_eq!(of(&done(3600), by_bot(ago, BotMark::Failed)), [BOT_FAILED]);
        }
        // 기록이 늦음: 지금의 규칙 그대로
        assert_eq!(of(&failed(60), by_bot(61, BotMark::Mismatch)), [FROM_LOG]);
        assert_eq!(of(&failed(60), by_bot(61, BotMark::Confirmed)), [FROM_LOG]);
        assert!(of(&done(60), by_bot(61, BotMark::Failed)).is_empty());
        // 봇의 것끼리는 새 것부터라 처음 맞는 것
        let bots = [by_bot(60, BotMark::Failed), by_bot(120, BotMark::Mismatch)];
        assert_eq!(evidence(row(), None, &bots), [BOT_FAILED]);

        // 결과의 이름, 등급, 제목, 안내는 기록의 것과 같다
        let from_bot =
            update_failed_findings(&[row()], &[], None, &bots[..1], &mini(), now()).remove(0);
        let from_log =
            update_failed_findings(&[row()], &[], Some(&failed(60)), &[], &mini(), now()).remove(0);
        assert_eq!(from_bot.severity, Severity::High);
        assert_eq!(
            Finding {
                evidence: from_log.evidence.clone(),
                ..from_bot
            },
            from_log
        );
        // 전 버전을 모르면 빼고 적는다. 등록한 이름이 아니면 내지 않는다
        let bare = BotRecord {
            from: None,
            ..by_bot(60, BotMark::Failed)
        };
        assert_eq!(
            evidence(row(), None, std::slice::from_ref(&bare)),
            [["claude → 2.1.98", "봇이 깔지 못했다고 적었습니다"]]
        );
        let other = program("demo-other", Some("2.1.97"), None);
        assert!(evidence(other, None, &[bare]).is_empty());
    }

    // 기록 칸을 이번에 읽지 못했으면 기록으로는 새로 내지 않고, 봇이 한 일로는 낸다.
    #[test]
    fn a_bot_record_makes_the_finding_when_the_log_was_not_read() {
        let row = || program("claude", Some("2.1.97"), None);
        for state in [
            UpdateLogState::Absent,
            UpdateLogState::Unread,
            UpdateLogState::Unknown,
        ] {
            // 읽지 못한 칸에 더 늦은 기록이 남아 있어도 보지 않는다
            let log = UpdateLog {
                state,
                ..read_log(vec![rec(
                    "claude",
                    "2.1.97",
                    "2.1.98",
                    60,
                    UpdateResult::Failed,
                )])
            };
            assert_eq!(
                evidence(row(), Some(&log), &[by_bot(3600, BotMark::Mismatch)]),
                [BOT_MISMATCH],
                "{state:?}"
            );
            assert!(evidence(row(), Some(&log), &[]).is_empty(), "{state:?}");
        }
    }

    // 더 늦은 봇의 기록이 확인됐거나, 버전이 정한 버전 이상이 되면 사라진다. 버전을 읽지 못했으면 아직 모르는 것이다.
    #[test]
    fn a_confirmed_bot_record_clears_the_failed_finding() {
        let failed = read_log(vec![rec(
            "claude",
            "2.1.97",
            "2.1.99",
            3600,
            UpdateResult::Failed,
        )]);
        let at = |version| program("claude", Some(version), None);
        assert_eq!(evidence(at("2.1.98"), Some(&failed), &[]).len(), 1);
        for mark in [BotMark::Confirmed, BotMark::Pending] {
            let bot = [by_bot(60, mark)];
            assert!(evidence(at("2.1.98"), Some(&failed), &bot).is_empty());
        }
        // 봇의 기록 파일을 읽지 못해 지난 표시가 넘어와도 이번 버전으로 다시 본다
        for mark in [BotMark::Mismatch, BotMark::Failed] {
            let bot = [by_bot(60, mark)];
            assert_eq!(evidence(at("2.1.97"), None, &bot).len(), 1, "{mark:?}");
            for version in ["2.1.98", "2.1.100"] {
                assert!(evidence(at(version), None, &bot).is_empty(), "{version}");
            }
            for status in [ProgramStatus::Unread, ProgramStatus::Absent] {
                let row = ProgramVersion::new("claude", status);
                assert!(evidence(row, None, &bot).is_empty(), "{status:?}");
            }
        }
    }

    // 깔지 않기로 한 것과 모르는 낱말은 올려 본 것이 아니라, 그 앞의 것이 마지막이다.
    #[test]
    fn a_skipped_record_makes_no_finding() {
        let row = || program("claude", Some("2.1.97"), None);
        for mark in [BotMark::Skipped, BotMark::Unknown] {
            let newest = by_bot(10, mark);
            assert!(evidence(row(), None, std::slice::from_ref(&newest)).is_empty());
            let bots = [newest.clone(), by_bot(60, BotMark::Failed)];
            assert_eq!(evidence(row(), None, &bots), [BOT_FAILED], "{mark:?}");
            assert_eq!(
                latest_try("claude", None, &bots, now()),
                Some(Try::Bot(&bots[1])),
                "{mark:?}"
            );
            let log = read_log(vec![UpdateRecord {
                code: Some(7),
                ..rec("claude", "2.1.97", "2.1.98", 60, UpdateResult::Failed)
            }]);
            assert_eq!(evidence(row(), Some(&log), &[newest]), [FROM_LOG]);
        }
        assert_eq!(latest_try("claude", None, &[], now()), None);
    }

    // 장비의 시계가 앞서 지금보다 뒤로 적힌 기록은 세지 않는다(목록의 last와 같은 규칙). 지금과 같은 때는 센다.
    #[test]
    fn a_record_later_than_now_is_not_the_latest_try() {
        let row = || program("claude", Some("2.1.97"), None);
        let failed = |ago| UpdateRecord {
            code: Some(7),
            ..rec("claude", "2.1.97", "2.1.98", ago, UpdateResult::Failed)
        };
        let done = rec("claude", "2.1.96", "2.1.97", 3600, UpdateResult::Done);
        // 뒤로 적힌 실패는 건너뛰고 그 앞의 올림이 마지막이다
        let ahead = read_log(vec![failed(-60), done.clone()]);
        assert_eq!(
            latest_try("claude", Some(&ahead), &[], now()),
            Some(Try::Log(&done))
        );
        assert!(evidence(row(), Some(&ahead), &[]).is_empty());
        // 봇의 것이 있으면 뒤로 적힌 기록이 그것을 가리지 않는다
        let bots = [by_bot(3600, BotMark::Mismatch)];
        let ahead = read_log(vec![failed(-60)]);
        assert_eq!(evidence(row(), Some(&ahead), &bots), [BOT_MISMATCH]);
        assert_eq!(latest_try("claude", Some(&ahead), &[], now()), None);
        // 봇의 것도 같은 규칙이다
        let ahead = [by_bot(-60, BotMark::Failed)];
        assert_eq!(latest_try("claude", None, &ahead, now()), None);
        let same = read_log(vec![failed(0)]);
        assert_eq!(evidence(row(), Some(&same), &[]), [FROM_LOG]);
    }

    // 줄에 올릴 수 있는 줄의 칸을 붙인다.
    fn able(row: ProgramVersion, ok: bool, why: Option<NoUpdateReason>) -> ProgramVersion {
        ProgramVersion {
            updatable: Some(Updatable { ok, why }),
            ..row
        }
    }

    // mini()에서 program_findings를 부른 결과(지원 종료 표는 PYTHON만, 읽는 곳 표는 기본, 종료 코드 표는 빔).
    fn on_mini(rows: &[ProgramVersion]) -> Vec<Finding> {
        program_findings(
            rows,
            &cycle_map(&[("python", PYTHON)]),
            today(),
            now(),
            &mini(),
            &ProgramSources::default(),
            &BTreeMap::new(),
        )
    }

    #[test]
    fn an_updatable_outdated_row_guides_the_update_command() {
        let claude = able(
            installed(
                program("claude", Some("2.1.97"), Some("2.1.98")),
                InstallKind::ClaudeNative,
                None,
            ),
            true,
            None,
        );
        let f = on_mini(&[claude]);
        assert_eq!(
            command_of(&f, "program.outdated:demo-mini/claude"),
            Some("system-ops update program 'claude' --device 'demo-mini'")
        );
    }

    #[test]
    fn a_brew_or_rustup_row_keeps_its_guide() {
        let gh = able(
            installed(
                program("gh", Some("2.80.0"), Some("2.90.0")),
                InstallKind::BrewFormula,
                Some("gh"),
            ),
            false,
            Some(NoUpdateReason::Method),
        );
        let cargo = able(
            installed(
                program("cargo", Some("1.80.0"), Some("1.90.0")),
                InstallKind::Rustup,
                None,
            ),
            false,
            Some(NoUpdateReason::Method),
        );
        let f = on_mini(&[gh, cargo]);
        assert_eq!(
            command_of(&f, "program.outdated:demo-mini/gh"),
            Some("brew upgrade gh")
        );
        assert_eq!(
            command_of(&f, "program.outdated:demo-mini/cargo"),
            Some("rustup update")
        );
    }

    // 회사 서버의 Claude 설치 프로그램 줄은 올리지 못하고(회사 서버) 설치 방법의 안내도 없어, 결과는 있지만 명령이 없다.
    #[test]
    fn a_row_that_cannot_be_updated_and_has_no_install_guide_has_none() {
        let work = ProgramHost::This {
            name: "demo-work".into(),
            scope: Scope::Company,
        };
        let claude = able(
            installed(
                program("claude", Some("2.1.97"), Some("2.1.98")),
                InstallKind::ClaudeNative,
                None,
            ),
            false,
            Some(NoUpdateReason::CompanyServer),
        );
        let f = program_findings(
            &[claude],
            &cycle_map(&[("python", PYTHON)]),
            today(),
            now(),
            &work,
            &ProgramSources::default(),
            &BTreeMap::new(),
        );
        assert_eq!(f.len(), 1, "{f:#?}");
        assert_eq!(command_of(&f, "program.outdated:demo-work/claude"), None);
    }

    // 칸이 없는 줄(옛 보고서나 칸을 채우지 않은 줄)은 지금처럼 설치 방법으로 안내한다.
    #[test]
    fn a_row_without_the_field_guides_as_before() {
        let gh = installed(
            program("gh", Some("2.80.0"), Some("2.90.0")),
            InstallKind::BrewFormula,
            Some("gh"),
        );
        let claude = installed(
            program("claude", Some("2.1.97"), Some("2.1.98")),
            InstallKind::ClaudeNative,
            None,
        );
        let f = on_mini(&[gh, claude]);
        assert_eq!(
            command_of(&f, "program.outdated:demo-mini/gh"),
            Some("brew upgrade gh")
        );
        assert_eq!(command_of(&f, "program.outdated:demo-mini/claude"), None);
    }

    // 감쌀 수 없는 이름이면 명령을 내지 않고 설치 방법의 안내로 돌아가지도 않는다. 지원 종료 결과도 같은 길로 안내한다.
    #[test]
    fn a_name_that_cannot_be_quoted_has_no_guide() {
        let odd = able(
            installed(
                program("-demo", Some("1.0.0"), Some("2.0.0")),
                InstallKind::BrewFormula,
                Some("demo"),
            ),
            true,
            None,
        );
        let f = on_mini(&[odd]);
        assert_eq!(command_of(&f, "program.outdated:demo-mini/-demo"), None);
        // PYTHON 표에서 지원이 끝난 계열은 3.8이라 그 계열의 버전을 둔다(3.9는 표에 없어 지원 종료 결과가 나지 않는다).
        let python = able(
            program("python3", Some("3.8.10"), Some("3.8.20")),
            true,
            None,
        );
        let f = on_mini(&[python]);
        assert_eq!(
            command_of(&f, "program.eol:demo-mini/python3"),
            Some("system-ops update program 'python3' --device 'demo-mini'")
        );
    }

    // 설치 방법마다 칸 없음·올릴 수 있음·올리지 못함(방법)의 뒤처진 줄을 넣어, 안내가 세 머리 가운데 하나로만 시작하고
    // system-ops의 명령은 올릴 수 있는 줄에만 붙는지 본다.
    #[test]
    fn every_guide_starts_with_one_of_three_heads() {
        let mut rows = Vec::new();
        for (number, row) in INSTALL_TABLE.iter().enumerate() {
            let detail = matches!(row.kind, InstallKind::BrewFormula | InstallKind::BrewCask)
                .then_some("demo");
            let line = |cell: &str| {
                installed(
                    program(
                        &format!("demo-{number}-{cell}"),
                        Some("1.0.0"),
                        Some("2.0.0"),
                    ),
                    row.kind,
                    detail,
                )
            };
            rows.push(line("none"));
            rows.push(able(line("ok"), true, None));
            rows.push(able(line("no"), false, Some(NoUpdateReason::Method)));
        }
        let f = on_mini(&rows);
        assert_eq!(f.len(), rows.len(), "{f:#?}");
        let heads = [UPDATE_HEAD, "brew upgrade ", "rustup update"];
        let mut seen = [false; 3];
        for finding in &f {
            let Some(guide) = finding.suggestion.as_deref() else {
                continue;
            };
            let head = heads.iter().position(|head| guide.starts_with(head));
            assert!(head.is_some(), "{}: {guide}", finding.id);
            seen[head.unwrap()] = true;
            if guide.starts_with(UPDATE_HEAD) {
                let name = finding.id.rsplit_once('/').unwrap().1;
                let row = rows.iter().find(|row| row.name == name).unwrap();
                assert_eq!(
                    row.updatable.as_ref().map(|u| u.ok),
                    Some(true),
                    "{}: {guide}",
                    finding.id
                );
            }
        }
        assert_eq!(seen, [true; 3]);
    }

    #[test]
    fn newest_supported_is_the_highest_latest_among_cycles_still_supported() {
        let list = |json: &str| parse_cycles(json).unwrap();
        // 끝난 계열의 최신이 가장 높아도 보지 않습니다. (30은 2026-01-01에 끝남)
        let ended_highest = r#"[{"cycle":"30","eol":"2026-01-01","latest":"30.0.9"},
 {"cycle":"29","eol":"2027-01-01","latest":"29.10.1"},{"cycle":"28","eol":false,"latest":"28.5.2"}]"#;
        assert_eq!(
            newest_supported(&list(ended_highest), today()).as_deref(),
            Some("29.10.1")
        );
        // 목록에서 먼저 나오는 지원 중인 계열이 가장 높지 않아도, 차례를 뒤섞어도 같습니다.
        let later_higher = r#"[{"cycle":"28","eol":false,"latest":"28.5.2"},{"cycle":"29","eol":false,"latest":"29.10.1"}]"#;
        let mut cycles = list(later_higher);
        assert_eq!(
            newest_supported(&cycles, today()).as_deref(),
            Some("29.10.1")
        );
        cycles.reverse();
        assert_eq!(
            newest_supported(&cycles, today()).as_deref(),
            Some("29.10.1")
        );
        // 최신이 없거나 버전으로 읽히지 않는 지원 중인 계열은 건너뜁니다. 목록의 차례를 뒤집어도 같습니다.
        let holes = r#"[{"cycle":"31","eol":false},{"cycle":"30","eol":false,"latest":"demo"},{"cycle":"29","eol":false,"latest":"29.10.1"}]"#;
        assert_eq!(
            newest_supported(&list(holes), today()).as_deref(),
            Some("29.10.1")
        );
        let mut reversed = list(holes);
        reversed.reverse();
        assert_eq!(
            newest_supported(&reversed, today()).as_deref(),
            Some("29.10.1")
        );
        // 지원 중인 계열이 하나도 없으면 모릅니다.
        let none = r#"[{"cycle":"27","eol":"2025-05-03","latest":"27.5.1"},{"cycle":"26","eol":true,"latest":"26.1.5"}]"#;
        assert_eq!(newest_supported(&list(none), today()), None);
    }

    #[test]
    fn an_ended_row_says_its_cycle_the_day_and_the_newest_supported_version() {
        let cycles = cycle_map(&[("docker-engine", DOCKER), ("demo-runtime", DOCKER)]);
        let table = ProgramSources::default();
        // 줄 하나를 채워 돌려줍니다. (같은 이름의 줄을 한 번에 넘기지 않습니다)
        let one =
            |row: ProgramVersion,
             cycles: &HashMap<String, Vec<Cycle>>,
             sources: &ProgramSources| { marked(vec![row], cycles, sources).remove(0) };
        let ended = one(
            program("docker", Some("27.5.1"), Some("27.5.1")),
            &cycles,
            &table,
        );
        assert_eq!(ended.status, ProgramStatus::Eol);
        assert_eq!(ended.latest.as_deref(), Some("27.5.1")); // 최신 칸은 그대로입니다.
        assert_eq!(
            ended.ended,
            ended_of("27", Some("2025-05-03"), Some("29.10.1"))
        );
        assert_eq!(ended.ahead_of, None);
        // 끝난 날은 그 줄의 지원 종료 결과의 증거에 든 날과 같습니다.
        let findings = program_findings(
            std::slice::from_ref(&ended),
            &cycles,
            today(),
            now(),
            &mac(),
            &table,
            &BTreeMap::new(),
        );
        assert!(
            findings[0].evidence[0].ends_with("지원 종료 2025-05-03"),
            "{:?}",
            findings[0].evidence
        );
        // 날짜 없이 끝난 계열입니다.
        let undated = one(
            program("docker", Some("26.0.0"), Some("26.1.5")),
            &cycles,
            &table,
        );
        assert_eq!(
            (undated.status, undated.ended.clone()),
            (ProgramStatus::Eol, ended_of("26", None, Some("29.10.1")))
        );
        // 지원 중인 계열의 줄에는 없습니다.
        let supported = one(
            program("docker", Some("28.0.0"), Some("28.5.2")),
            &cycles,
            &table,
        );
        assert_eq!(
            (
                supported.status,
                supported.ended.clone(),
                supported.ahead_of
            ),
            (ProgramStatus::Behind, None, None)
        );
        // 읽는 곳을 항목에 endoflife:로 적은 줄도 같습니다.
        let written = sources_of(
            &[program_item("demo-cli", Some("endoflife:demo-runtime"))],
            &[],
        );
        let row = one(
            program("demo-cli", Some("27.5.1"), Some("27.5.1")),
            &cycles,
            &written,
        );
        assert_eq!(
            row.ended,
            ended_of("27", Some("2025-05-03"), Some("29.10.1"))
        );
        // 설치가 더 높아도 상태가 eol인 줄에는 aheadOf가 없습니다.
        let row = one(
            program("docker", Some("27.9.9"), Some("27.5.1")),
            &cycles,
            &table,
        );
        assert_eq!(
            (row.status, row.ended.is_some(), row.ahead_of),
            (ProgramStatus::Eol, true, None)
        );
        // 지원 중인 가장 새 버전이 설치 버전보다 낮아도 그대로 적습니다.
        let low = cycle_map(&[(
            "docker-engine",
            r#"[{"cycle":"27","eol":"2025-05-03","latest":"27.5.1"},{"cycle":"20","eol":false,"latest":"20.10.9"}]"#,
        )]);
        let row = one(
            program("docker", Some("27.5.1"), Some("27.5.1")),
            &low,
            &table,
        );
        assert_eq!(
            row.ended,
            ended_of("27", Some("2025-05-03"), Some("20.10.9"))
        );
    }

    #[test]
    fn a_latest_row_ahead_of_what_was_read_says_where_that_was_read() {
        let cycles = cycle_map(&[("nodejs", NODE)]);
        let table = ProgramSources::default();
        // 줄 하나를 채워 그 낱말을 돌려줍니다. 상태는 최신이고 ended는 없어야 합니다.
        let word = |row: ProgramVersion, sources: &ProgramSources| {
            let row = marked(vec![row], &cycles, sources).remove(0);
            assert_eq!(
                (row.status, row.ended.clone()),
                (ProgramStatus::Latest, None),
                "{row:?}"
            );
            row.ahead_of
        };
        let claude = || program("claude", Some("2.1.342"), Some("2.1.341"));
        assert_eq!(
            word(installed(claude(), InstallKind::ClaudeNative, None), &table),
            Some(AheadOf::Github)
        );
        assert_eq!(
            word(installed(claude(), InstallKind::NpmGlobal, None), &table),
            Some(AheadOf::Npm)
        );
        assert_eq!(word(claude(), &table), Some(AheadOf::Npm)); // 설치 방법이 없는 줄
        assert_eq!(
            word(program("gh", Some("2.90.0"), Some("2.89.0")), &table),
            Some(AheadOf::Github)
        );
        // 지원 중인 계열에서 설치가 그 계열의 마지막 버전보다 높은 줄입니다.
        assert_eq!(
            word(program("node", Some("24.99.0"), Some("24.11.0")), &table),
            Some(AheadOf::Endoflife)
        );
        // 항목에 읽는 곳을 적은 줄은 무엇을 적었든 item입니다. (표와 같은 곳을 적어도)
        for text in [
            "npm:demo-cli",
            "github:demo/cli",
            "npm:@anthropic-ai/claude-code",
        ] {
            let written = sources_of(&[program_item("claude", Some(text))], &[]);
            let row = installed(claude(), InstallKind::ClaudeNative, None);
            assert_eq!(word(row, &written), Some(AheadOf::Item), "{text}");
        }
    }

    #[test]
    fn rows_that_are_not_ahead_carry_no_word() {
        let cycles = HashMap::new();
        let table = ProgramSources::default();
        // 이름을 모두 다르게 둡니다. 상태는 결과를 장비와 이름으로 찾아 정하므로, 이름이 같으면 한 줄의 결과가 다른 줄에 번집니다.
        let rows = marked(
            vec![
                program("gh", Some("2.89.0"), Some("2.89.0")), // 같음
                program("rustc", Some("1.90.0"), Some("v1.90.0")), // 글자만 다른 같은 버전
                program("pm2", Some("6.1"), Some("6.1.0")),    // 자릿수만 다른 같은 버전
                program("codex", Some("1.0.0"), Some("1.0.1")), // 낮음
                program("claude", Some("2.1.341"), None),      // 최신을 모름
                program("demo-cli", Some("2.90.0"), Some("demo")), // 최신이 버전으로 읽히지 않음
                ProgramVersion::new("demo-gone", ProgramStatus::Absent),
                unread("demo-tool", ProgramProblem::Failed),
            ],
            &cycles,
            &table,
        );
        // 같은 버전인 앞의 세 줄은 상태가 최신인 채로 낱말이 없습니다. (상태 때문에 빠진 것이 아닙니다)
        let statuses: Vec<ProgramStatus> = rows.iter().map(|row| row.status).collect();
        assert_eq!(
            statuses,
            [
                ProgramStatus::Latest,
                ProgramStatus::Latest,
                ProgramStatus::Latest,
                ProgramStatus::Behind,
                ProgramStatus::Unknown,
                ProgramStatus::Unknown,
                ProgramStatus::Absent,
                ProgramStatus::Unread,
            ]
        );
        assert!(
            rows.iter()
                .all(|row| row.ahead_of.is_none() && row.ended.is_none()),
            "{rows:#?}"
        );
    }

    #[test]
    fn rows_ahead_of_a_cached_latest_ask_again_once_and_every_reader_follows() {
        // 두 장비가 같은 곳(npm의 pm2)을 읽습니다. mac의 줄은 이름이 pm2(이름의 표), mini의 줄은 항목 demo-pm에 npm:pm2를 적은 것입니다.
        let mac_sources = ProgramSources::default();
        let mini_sources = sources_of(&[program_item("demo-pm", Some("npm:pm2"))], &[]);
        // 장비의 차례를 바꿔도 같습니다.
        for mac_first in [true, false] {
            let mut server = mockito::Server::new();
            let again = answers(&mut server, "/pm2/latest", r#"{"version":"5.0.2"}"#, 1);
            let (mac, mini) = with_net(&server, &[("npm/pm2", r#"{"version":"5.0.0"}"#)], |net| {
                // mac의 설치(5.0.1)만 읽어 둔 최신(5.0.0)보다 높습니다.
                let mut mac = vec![program("pm2", Some("5.0.1"), None)];
                let mut mini = vec![program("demo-pm", Some("5.0.0"), None)];
                let mut cycles = HashMap::new();
                fill_program_latest(net, &mut mac, &mut cycles, &mac_sources);
                fill_program_latest(net, &mut mini, &mut cycles, &mini_sources);
                if mac_first {
                    refetch_ahead(
                        net,
                        &mut [(&mut mac[..], &mac_sources), (&mut mini[..], &mini_sources)],
                    );
                } else {
                    refetch_ahead(
                        net,
                        &mut [(&mut mini[..], &mini_sources), (&mut mac[..], &mac_sources)],
                    );
                }
                (mac, mini)
            });
            again.assert();
            assert_eq!(mac[0].latest.as_deref(), Some("5.0.2"), "{mac_first}");
            // 설치가 더 높지 않던 줄도 바뀝니다.
            assert_eq!(mini[0].latest.as_deref(), Some("5.0.2"), "{mac_first}");
        }
    }

    #[test]
    fn rows_of_one_name_reading_different_places_do_not_touch_each_other() {
        // 두 장비의 claude입니다(한 장비에 같은 이름의 줄은 하나뿐입니다). mac의 줄은 npm으로 깐 것, mini의 줄은 Claude의 설치 프로그램으로
        // 깐 것이고, 두 장비의 표는 모두 ProgramSources::default()입니다. 읽어 둔 최신은 npm 2.1.337, GitHub 2.1.341입니다.
        let table = ProgramSources::default();
        let cached = [
            ("npm/@anthropic-ai/claude-code", r#"{"version":"2.1.337"}"#),
            (
                "github/anthropics/claude-code",
                r#"{"tag_name":"v2.1.341"}"#,
            ),
        ];
        // (mac의 설치, mini의 설치, npm의 새 답과 요청 수, GitHub의 새 답과 요청 수, 바라는 두 최신)
        let cases = [
            // npm 쪽만 설치가 더 높습니다.
            (
                "2.1.340",
                "2.1.341",
                ("2.1.340", 1),
                ("2.1.999", 0),
                ("2.1.340", "2.1.341"),
            ),
            // GitHub 쪽만 설치가 더 높습니다. 다시 묻는 곳도 GitHub입니다.
            (
                "2.1.337",
                "2.1.342",
                ("2.1.999", 0),
                ("2.1.342", 1),
                ("2.1.337", "2.1.342"),
            ),
        ];
        for (mac_version, mini_version, npm_answer, github_answer, want) in cases {
            let mut server = mockito::Server::new();
            let npm_again = answers(
                &mut server,
                "/@anthropic-ai%2Fclaude-code/latest",
                &format!(r#"{{"version":"{}"}}"#, npm_answer.0),
                npm_answer.1,
            );
            let github_again = answers(
                &mut server,
                "/repos/anthropics/claude-code/releases/latest",
                &format!(r#"{{"tag_name":"v{}"}}"#, github_answer.0),
                github_answer.1,
            );
            let (mac, mini) = with_net(&server, &cached, |net| {
                let claude = |version: &str, kind| {
                    installed(program("claude", Some(version), None), kind, None)
                };
                let mut mac = vec![claude(mac_version, InstallKind::NpmGlobal)];
                let mut mini = vec![claude(mini_version, InstallKind::ClaudeNative)];
                let mut cycles = HashMap::new();
                fill_program_latest(net, &mut mac, &mut cycles, &table);
                fill_program_latest(net, &mut mini, &mut cycles, &table);
                refetch_ahead(net, &mut [(&mut mac[..], &table), (&mut mini[..], &table)]);
                (mac, mini)
            });
            npm_again.assert();
            github_again.assert();
            assert_eq!(
                (mac[0].latest.as_deref(), mini[0].latest.as_deref()),
                (Some(want.0), Some(want.1))
            );
        }
    }

    #[test]
    fn two_rows_of_one_device_reading_one_package_are_asked_for_once() {
        let sources = sources_of(
            &[
                program_item("demo-a", Some("npm:demo-cli")),
                program_item("demo-b", Some("npm:demo-cli")),
            ],
            &[],
        );
        let mut server = mockito::Server::new();
        let again = answers(&mut server, "/demo-cli/latest", r#"{"version":"1.0.2"}"#, 1);
        let rows = with_net(
            &server,
            &[("npm/demo-cli", r#"{"version":"1.0.0"}"#)],
            |net| {
                // demo-a의 설치만 읽어 둔 최신(1.0.0)보다 높습니다.
                let mut rows = vec![
                    program("demo-a", Some("1.0.1"), None),
                    program("demo-b", Some("1.0.0"), None),
                ];
                fill_program_latest(net, &mut rows, &mut HashMap::new(), &sources);
                refetch_ahead(net, &mut [(&mut rows[..], &sources)]);
                rows
            },
        );
        again.assert();
        let latest: Vec<Option<&str>> = rows.iter().map(|row| row.latest.as_deref()).collect();
        assert_eq!(latest, [Some("1.0.2"), Some("1.0.2")]);
    }

    #[test]
    fn an_answer_that_is_not_higher_still_replaces_what_was_read() {
        let sources = sources_of(&[program_item("demo-cli", Some("npm:demo-cli"))], &[]);
        // (읽어 둔 최신, 다시 물은 답)입니다. 설치는 1.0.5입니다: 더 높지만 설치보다 낮은 답, 같은 답, 더 낮은 답
        for (cached, answer) in [("1.0.0", "1.0.3"), ("1.0.3", "1.0.3"), ("1.0.3", "1.0.2")] {
            let mut server = mockito::Server::new();
            let again = answers(
                &mut server,
                "/demo-cli/latest",
                &format!(r#"{{"version":"{answer}"}}"#),
                1,
            );
            let body = format!(r#"{{"version":"{cached}"}}"#);
            let (rows, read_back) = with_net(&server, &[("npm/demo-cli", body.as_str())], |net| {
                let mut rows = vec![program("demo-cli", Some("1.0.5"), None)];
                fill_program_latest(net, &mut rows, &mut HashMap::new(), &sources);
                refetch_ahead(net, &mut [(&mut rows[..], &sources)]);
                // 읽어 둔 값도 그 답으로 바뀌었는지 보려고 한 번 더 읽습니다(요청 없음).
                (rows, npm_latest(net, "demo-cli"))
            });
            again.assert(); // 요청은 한 번입니다.
            assert_eq!(
                rows[0].latest.as_deref(),
                Some(answer),
                "{cached} → {answer}"
            );
            assert_eq!(read_back.as_deref(), Some(answer), "{cached} → {answer}");
            // 줄은 여전히 설치가 더 높아, 상태와 두 칸을 채우면 aheadOf가 붙습니다.
            let rows = marked(rows, &HashMap::new(), &sources);
            assert_eq!(
                (rows[0].status, rows[0].ahead_of),
                (ProgramStatus::Latest, Some(AheadOf::Item)),
                "{cached} → {answer}"
            );
        }
    }

    #[test]
    fn nothing_is_asked_again_for_endoflife_rows_equal_versions_or_a_key_already_requested() {
        let table = ProgramSources::default();
        // 어느 주소로든 요청이 나가면 떨어집니다.
        let mut server = mockito::Server::new();
        let any = server.mock("GET", mockito::Matcher::Any).expect(0).create();
        let cached = [
            ("github/cli/cli", r#"{"tag_name":"v2.89.0"}"#),
            ("github/rust-lang/rust", r#"{"tag_name":"1.90.0"}"#),
        ];
        let rows = with_net(&server, &cached, |net| {
            let mut cycles = cycle_map(&[("nodejs", NODE)]);
            let mut rows = vec![
                // 지원 기간 정보에서 읽는 줄은 설치가 더 높아도 묻지 않습니다.
                program("node", Some("24.99.0"), None),
                // 글자만 다른 같은 버전, 자릿수만 다른 같은 버전
                program("gh", Some("v2.89.0"), None),
                program("rustc", Some("1.90"), None),
                // 읽는 곳을 모르는 줄, 없음 줄, 읽지 못한 줄
                program("demo-cli", Some("9.9.9"), None),
                ProgramVersion::new("codex", ProgramStatus::Absent),
                unread("pm2", ProgramProblem::Failed),
            ];
            fill_program_latest(net, &mut rows, &mut cycles, &table);
            refetch_ahead(net, &mut [(&mut rows[..], &table)]);
            rows
        });
        any.assert();
        let latest: Vec<Option<&str>> = rows.iter().map(|row| row.latest.as_deref()).collect();
        assert_eq!(
            latest,
            [
                Some("24.11.0"),
                Some("2.89.0"),
                Some("1.90.0"),
                None,
                None,
                None
            ]
        );

        // 읽어 둔 값 없이 fill_program_latest가 방금 물은 곳은, 설치가 더 높아도 다시 묻지 않습니다.
        let mut server = mockito::Server::new();
        let once = answers(&mut server, "/pm2/latest", r#"{"version":"5.0.0"}"#, 1);
        let rows = with_net(&server, &[], |net| {
            let mut rows = vec![program("pm2", Some("5.0.1"), None)];
            fill_program_latest(net, &mut rows, &mut HashMap::new(), &table);
            refetch_ahead(net, &mut [(&mut rows[..], &table)]);
            rows
        });
        once.assert();
        assert_eq!(rows[0].latest.as_deref(), Some("5.0.0"));
    }

    // 다시 물어 읽은 값은 최신을 묻는 줄에만 들어갑니다. 같은 곳을 읽는 없음 줄, 읽지 못한 줄, 버전이 없는 줄은 그대로입니다.
    #[test]
    fn rows_that_are_not_asked_keep_their_latest() {
        let table = ProgramSources::default();
        let mut server = mockito::Server::new();
        let again = answers(&mut server, "/pm2/latest", r#"{"version":"5.0.2"}"#, 1);
        let (mac, others) = with_net(&server, &[("npm/pm2", r#"{"version":"5.0.0"}"#)], |net| {
            let mut mac = vec![program("pm2", Some("5.0.1"), None)];
            // 같은 곳을 읽는 다른 장비의 없음 줄, 지난 버전이 남은 읽지 못한 줄, 버전이 없는 줄입니다.
            let mut absent = vec![ProgramVersion::new("pm2", ProgramStatus::Absent)];
            let mut unread_row = vec![ProgramVersion {
                version: Some("4.0.0".to_string()),
                ..unread("pm2", ProgramProblem::Failed)
            }];
            let mut no_version = vec![program("pm2", None, None)];
            let mut cycles = HashMap::new();
            fill_program_latest(net, &mut mac, &mut cycles, &table);
            fill_program_latest(net, &mut absent, &mut cycles, &table);
            fill_program_latest(net, &mut unread_row, &mut cycles, &table);
            fill_program_latest(net, &mut no_version, &mut cycles, &table);
            refetch_ahead(
                net,
                &mut [
                    (&mut mac[..], &table),
                    (&mut absent[..], &table),
                    (&mut unread_row[..], &table),
                    (&mut no_version[..], &table),
                ],
            );
            (mac, [absent, unread_row, no_version])
        });
        again.assert();
        assert_eq!(mac[0].latest.as_deref(), Some("5.0.2"));
        let latest: Vec<Option<&str>> = others
            .iter()
            .map(|rows| rows[0].latest.as_deref())
            .collect();
        assert_eq!(latest, [None, None, None]);
    }

    #[test]
    fn a_failed_refetch_leaves_the_rows_and_skips_the_rest_of_that_source() {
        let sources = sources_of(
            &[
                program_item("demo-a", Some("npm:demo-a")),
                program_item("demo-b", Some("npm:demo-b")),
                program_item("demo-tool", Some("github:demo/tool")),
            ],
            &[],
        );
        let mut server = mockito::Server::new();
        // 다시 묻는 차례는 곳의 차례입니다: ("github", "demo/tool") → ("npm", "demo-a") → ("npm", "demo-b")
        let failing = server
            .mock("GET", "/demo-a/latest")
            .with_status(500)
            .expect(1)
            .create();
        let skipped = answers(&mut server, "/demo-b/latest", r#"{"version":"9.0.0"}"#, 0);
        let tool = answers(
            &mut server,
            "/repos/demo/tool/releases/latest",
            r#"{"tag_name":"v9.0.0"}"#,
            1,
        );
        let cached = [
            ("npm/demo-a", r#"{"version":"1.0.0"}"#),
            ("npm/demo-b", r#"{"version":"1.0.0"}"#),
            ("github/demo/tool", r#"{"tag_name":"v1.0.0"}"#),
        ];
        let (rows, statuses, warnings) = with_net(&server, &cached, |net| {
            // 세 줄 모두 설치(1.0.1)가 읽어 둔 최신(1.0.0)보다 높습니다.
            let mut rows = vec![
                program("demo-a", Some("1.0.1"), None),
                program("demo-b", Some("1.0.1"), None),
                program("demo-tool", Some("1.0.1"), None),
            ];
            fill_program_latest(net, &mut rows, &mut HashMap::new(), &sources);
            refetch_ahead(net, &mut [(&mut rows[..], &sources)]);
            (rows, net.statuses.clone(), net.warnings.clone())
        });
        failing.assert();
        skipped.assert(); // 같은 출처의 남은 다시 묻기는 건너뜁니다.
        tool.assert(); // 다른 출처는 그대로 묻습니다.
        let latest: Vec<Option<&str>> = rows.iter().map(|row| row.latest.as_deref()).collect();
        assert_eq!(latest, [Some("1.0.0"), Some("1.0.0"), Some("9.0.0")]);
        // 실패한 출처의 기록은 읽어 둔 값으로 답한 그대로이고, 버전을 읽은 출처만 네트워크 성공이 됩니다.
        let status = |source: &str| statuses.iter().find(|s| s.source == source).unwrap();
        assert!(status("npm").ok && status("npm").cached, "{statuses:?}");
        assert!(
            status("github").ok && !status("github").cached,
            "{statuses:?}"
        );
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    // 다시 묻는 차례는 줄의 차례가 아니라 곳의 차례이고, 한 출처가 실패해도 다른 출처의 곳은 그대로 묻습니다.
    #[test]
    fn a_failed_source_skips_only_its_own_places_whatever_the_order_of_the_rows() {
        let sources = sources_of(
            &[
                program_item("demo-b", Some("npm:demo-b")),
                program_item("demo-t2", Some("github:demo/tool-b")),
                program_item("demo-t1", Some("github:demo/tool-a")),
            ],
            &[],
        );
        let mut server = mockito::Server::new();
        // 곳의 차례는 ("github", "demo/tool-a") → ("github", "demo/tool-b") → ("npm", "demo-b")입니다.
        let failing = server
            .mock("GET", "/repos/demo/tool-a/releases/latest")
            .with_status(403)
            .expect(1)
            .create();
        let skipped = answers(
            &mut server,
            "/repos/demo/tool-b/releases/latest",
            r#"{"tag_name":"v9.0.0"}"#,
            0,
        );
        let other = answers(&mut server, "/demo-b/latest", r#"{"version":"9.0.0"}"#, 1);
        let cached = [
            ("github/demo/tool-a", r#"{"tag_name":"v1.0.0"}"#),
            ("github/demo/tool-b", r#"{"tag_name":"v1.0.0"}"#),
            ("npm/demo-b", r#"{"version":"1.0.0"}"#),
        ];
        let rows = with_net(&server, &cached, |net| {
            // 줄의 차례는 곳의 차례와 거꾸로입니다.
            let mut rows = vec![
                program("demo-b", Some("1.0.1"), None),
                program("demo-t2", Some("1.0.1"), None),
                program("demo-t1", Some("1.0.1"), None),
            ];
            fill_program_latest(net, &mut rows, &mut HashMap::new(), &sources);
            refetch_ahead(net, &mut [(&mut rows[..], &sources)]);
            rows
        });
        failing.assert();
        skipped.assert(); // 같은 출처의 남은 곳은 건너뜁니다.
        other.assert(); // 실패한 뒤에도 다른 출처의 곳은 묻습니다.
        let latest: Vec<Option<&str>> = rows.iter().map(|row| row.latest.as_deref()).collect();
        assert_eq!(latest, [Some("9.0.0"), Some("1.0.0"), Some("1.0.0")]);
    }

    #[test]
    fn only_rows_that_have_a_place_to_read_but_no_latest_are_marked_latest_missed() {
        let cycles = HashMap::new();
        let table = ProgramSources::default();
        let rows = marked(
            vec![
                program("gh", Some("2.89.0"), None), // GitHub 릴리스에서 읽는데 최신이 빔
                program("node", Some("99.1.0"), None), // endoflife인데 맞는 계열이 없음
                program("demo-cli", Some("1.0.0"), None), // 표에 없는 이름
                program("rustc", Some("1.90.0"), Some("demo")), // 최신은 있는데 견주지 못함
                program("codex", Some("1.0.0"), Some("1.0.1")), // 뒤처짐
                ProgramVersion::new("gh", ProgramStatus::Absent), // 읽는 곳이 있는 이름인데 없음
                unread("node", ProgramProblem::Failed), // 읽는 곳이 있는 이름인데 읽지 못함
            ],
            &cycles,
            &table,
        );
        let got: Vec<(ProgramStatus, bool)> =
            rows.iter().map(|r| (r.status, r.latest_missed)).collect();
        assert_eq!(
            got,
            [
                (ProgramStatus::Unknown, true),
                (ProgramStatus::Unknown, true),
                (ProgramStatus::Unknown, false),
                (ProgramStatus::Unknown, false),
                (ProgramStatus::Behind, false),
                (ProgramStatus::Absent, false),
                (ProgramStatus::Unread, false),
            ]
        );
        // 비공개 이름이라 묻지 않는 줄에는 붙지 않고, 같은 항목이 비공개가 아니면 붙습니다.
        let item = [program_item("demo-cli", Some("npm:@demo/cli"))];
        let row = || vec![program("demo-cli", Some("1.0.0"), None)];
        let private = sources_of(&item, &["@demo/".to_string()]);
        assert!(!marked(row(), &cycles, &private)[0].latest_missed);
        assert!(marked(row(), &cycles, &sources_of(&item, &[]))[0].latest_missed);
        // 다음 점검에서 최신을 얻으면 칸이 비워집니다.
        let mut again = rows[0].clone();
        again.latest = Some("2.89.0".into());
        assert!(!marked(vec![again], &cycles, &table)[0].latest_missed);
    }

    use crate::report::InstallKind as K;

    // 설치 방법마다 표의 자리를 주는 와일드카드 없는 match와, 같은 갈래들의 목록(ARMS)을 한 글에서 짓습니다.
    // 방법이 늘면 match가 컴파일되지 않고, 갈래를 더하면 그 수가 표의 줄 수와 같아야 시험이 지나갑니다.
    macro_rules! places {
        ($($kind:ident => $place:expr),* $(,)?) => {
            fn place(kind: K) -> usize {
                match kind {
                    $(K::$kind => $place,)*
                }
            }
            const ARMS: &[(K, usize)] = &[$((K::$kind, $place)),*];
        };
    }

    places! {
        BrewFormula => 0,
        BrewCask => 1,
        ClaudeNpmLocal => 2,
        ClaudeNative => 3,
        CodexStandalone => 4,
        NpmGlobal => 5,
        Nvm => 6,
        Pyenv => 7,
        Rustup => 8,
        Cargo => 9,
        App => 10,
        Snap => 11,
        System => 12,
        Package => 13,
        PlainFile => 14,
        Unknown => 15,
    }

    // 모든 설치 방법을 표의 차례로 냅니다.
    fn kinds() -> Vec<K> {
        ARMS.iter().map(|&(kind, _)| kind).collect()
    }

    #[test]
    fn every_install_kind_has_its_place_in_the_table() {
        assert_eq!(ARMS.len(), INSTALL_TABLE.len());
        for &(kind, at) in ARMS {
            assert_eq!(place(kind), at, "{kind:?}");
            assert_eq!(INSTALL_TABLE[at].kind, kind, "{kind:?}");
        }
    }

    #[test]
    fn the_table_has_one_row_for_every_install_kind_in_order() {
        assert_eq!(INSTALL_TABLE.map(|row| row.kind).to_vec(), kinds());
        assert_eq!(
            INSTALL_TABLE.map(|row| row.name),
            [
                "Homebrew 포뮬러",
                "Homebrew cask",
                "Claude 예전 설치",
                "Claude 설치 프로그램",
                "Codex 설치 프로그램",
                "npm 전역",
                "nvm",
                "pyenv",
                "rustup",
                "cargo install",
                "앱",
                "snap",
                "macOS에 들어 있음",
                "시스템 패키지",
                "직접 둔 파일",
                "알 수 없음"
            ]
        );
        for kind in kinds() {
            assert_eq!(install_row(kind).kind, kind);
        }
    }

    #[test]
    fn only_two_rows_upgrade_and_two_rows_guide() {
        let of = |upgrade: Upgrade| {
            INSTALL_TABLE
                .iter()
                .filter(|row| row.upgrade == upgrade)
                .map(|row| row.kind)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            (
                of(Upgrade::Run(Method::ClaudeNative)),
                of(Upgrade::Run(Method::NpmGlobal))
            ),
            (vec![K::ClaudeNative], vec![K::NpmGlobal])
        );
        assert_eq!(
            (of(Upgrade::Guide), of(Upgrade::Notify).len()),
            (vec![K::BrewFormula, K::Rustup], 12)
        );
        assert_eq!(
            (
                Method::ClaudeNative.number(),
                Method::NpmGlobal.number(),
                Method::NpmException.number()
            ),
            (1, 2, 3)
        );
        assert_eq!(
            [0, 1, 2, 3, 4].map(Method::from_number),
            [
                None,
                Some(Method::ClaudeNative),
                Some(Method::NpmGlobal),
                Some(Method::NpmException),
                None
            ]
        );
    }

    #[test]
    fn the_command_words_are_the_designs_to_the_letter() {
        assert_eq!(
            Method::ClaudeNative.words().join(" "),
            "{real} install {version}"
        );
        assert_eq!(
            Method::NpmGlobal.words().join(" "),
            "{npm} install -g --prefix {prefix} --before={before} --replace-registry-host=never -- {package}@{version}"
        );
        assert_eq!(
            Method::ClaudeNative.script_line(),
            r#"1) set -- "$fqu_r" install "$fqu_vn" ;;"#
        );
        assert_eq!(
            Method::NpmGlobal.script_line(),
            r#"2) set -- "$fqu_npm" install -g --prefix "$fqu_p" "--before=$fqu_t" --replace-registry-host=never -- "$fqu_pkg@$fqu_vn" ;;"#
        );
        // 예외의 줄은 방법 2에서 `--before` 바로 뒤에 꾸러미를 빼는 낱말 하나와 조각의 자리가 늘 뿐이다.
        // 조각의 자리는 장비의 글에서 `"$@"`이고, 조각이 없으면 낱말이 하나도 되지 않는다.
        assert_eq!(
            Method::NpmException.words().join(" "),
            "{npm} install -g --prefix {prefix} --before={before} --min-release-age-exclude={package} {pieces} --replace-registry-host=never -- {package}@{version}"
        );
        assert_eq!(
            Method::NpmException.script_line(),
            r#"3) set -- "$fqu_npm" install -g --prefix "$fqu_p" "--before=$fqu_t" "--min-release-age-exclude=$fqu_pkg" "$@" --replace-registry-host=never -- "$fqu_pkg@$fqu_vn" ;;"#
        );
        for method in [
            Method::ClaudeNative,
            Method::NpmGlobal,
            Method::NpmException,
        ] {
            assert!(
                !method
                    .words()
                    .iter()
                    .any(|w| *w == "--ignore-scripts" || w.starts_with("--registry"))
            );
            assert!(
                !method.script_line().contains("--ignore-scripts")
                    && !method.script_line().contains(" --registry")
            );
        }
    }

    #[test]
    fn guidance_comes_only_from_guide_rows() {
        let guide = |kind: K, detail: Option<&str>| {
            install_suggestion(
                &Install {
                    kind,
                    detail: detail.map(str::to_string),
                },
                false,
            )
        };
        for kind in kinds() {
            assert_eq!(
                guide(kind, Some("demo-tool")).is_some(),
                install_row(kind).upgrade == Upgrade::Guide,
                "{kind:?}"
            );
        }
        assert_eq!(
            guide(K::BrewFormula, Some("demo-tool")).as_deref(),
            Some("brew upgrade demo-tool")
        );
        assert_eq!(
            (
                guide(K::Rustup, None).as_deref(),
                guide(K::BrewFormula, Some("-x"))
            ),
            (Some("rustup update"), None)
        );
    }

    #[test]
    fn pm2_is_a_daemon_by_name_or_by_source() {
        assert!(
            is_daemon("pm2", &ProgramSource::Unknown)
                && is_daemon("demo-pm", &ProgramSource::Npm("pm2".into()))
        );
        assert!(!is_daemon("claude", &ProgramSource::Npm("demo".into())));
        assert_eq!(
            KNOWN_SOURCES
                .iter()
                .filter(|row| row.daemon)
                .map(|row| row.name)
                .collect::<Vec<_>>(),
            ["pm2"]
        );
    }

    // 줄의 이름으로 항목 하나를 적은 표(source가 None이면 항목 없음)로 묻는 열쇠를 구합니다.
    fn key_of(row: &ProgramVersion, source: Option<&str>, patterns: &[&str]) -> Option<PackageKey> {
        let items: Vec<ItemConfig> = source
            .map(|text| program_item(&row.name, Some(text)))
            .into_iter()
            .collect();
        let patterns: Vec<String> = patterns.iter().map(|p| p.to_string()).collect();
        vuln_key(row, &sources_of(&items, &patterns), &patterns)
    }
    fn key(name: &str, version: &str) -> PackageKey {
        PackageKey {
            ecosystem: Ecosystem::Npm,
            name: name.into(),
            version: version.into(),
        }
    }

    #[test]
    fn vuln_key_of_builds_the_key_from_the_parts() {
        let install = |kind: K, detail: Option<&str>| Install {
            kind,
            detail: detail.map(str::to_string),
        };
        let listed = |name: &str, text: &str| sources_of(&[program_item(name, Some(text))], &[]);
        // npm 전역: 깔린 꾸러미 이름으로 묻는다
        let tool = install(K::NpmGlobal, Some("demo-tool"));
        let src = listed("demo-tool", "npm:demo-tool");
        assert_eq!(
            vuln_key_of("demo-tool", Some(&tool), "3.1.0", &src, &[]),
            Some(key("demo-tool", "3.1.0"))
        );
        // 같은 줄을 버전만 바꿔 다시 묻는다(고르기가 평소 버전과 후보를 물을 때의 꼴)
        assert_eq!(
            vuln_key_of("demo-tool", Some(&tool), "3.2.2", &src, &[]),
            Some(key("demo-tool", "3.2.2"))
        );
        // Claude 설치 프로그램: 표의 꾸러미 이름
        let claude = install(K::ClaudeNative, None);
        assert_eq!(
            vuln_key_of(
                "claude",
                Some(&claude),
                "2.1.97",
                &ProgramSources::default(),
                &[]
            ),
            Some(key(CLAUDE_PACKAGE, "2.1.97"))
        );
        // 설치 방법을 모르는 줄은 지금처럼 읽는 곳의 이름으로 묻는다(the_asked_name_follows_what_is_installed의 끝 줄과 같은 규칙)
        assert_eq!(
            vuln_key_of("demo-tool", None, "3.1.0", &src, &[]),
            Some(key("demo-tool", "3.1.0"))
        );
        // 닫히는 쪽: 세 자리 숫자가 아닌 버전, 읽는 곳이 깔린 것과 다름, 깔린 꾸러미 이름이 빔, 읽는 곳을 모름
        assert_eq!(
            vuln_key_of("demo-tool", Some(&tool), "3.1.0-rc.1", &src, &[]),
            None
        );
        assert_eq!(
            vuln_key_of("demo-tool", Some(&tool), "3.1", &src, &[]),
            None
        );
        assert_eq!(
            vuln_key_of(
                "demo-tool",
                Some(&tool),
                "3.1.0",
                &listed("demo-tool", "npm:demo-other"),
                &[]
            ),
            None
        );
        assert_eq!(
            vuln_key_of(
                "demo-tool",
                Some(&install(K::NpmGlobal, Some(""))),
                "3.1.0",
                &src,
                &[]
            ),
            None
        );
        assert_eq!(
            vuln_key_of(
                "demo-tool",
                Some(&tool),
                "3.1.0",
                &ProgramSources::default(),
                &[]
            ),
            None
        );
        // 비공개 이름이면 묻지 않는다
        let scoped = install(K::NpmGlobal, Some("@demo/cli"));
        let src = listed("demo-cli", "npm:@demo/cli");
        assert_eq!(
            vuln_key_of(
                "demo-cli",
                Some(&scoped),
                "1.2.3",
                &src,
                &["@demo/".to_string()]
            ),
            None
        );
        assert_eq!(
            vuln_key_of(
                "demo-cli",
                Some(&scoped),
                "1.2.3",
                &src,
                &["@demo-corp/".to_string()]
            ),
            Some(key("@demo/cli", "1.2.3"))
        );
    }

    #[test]
    fn the_claude_package_is_the_one_in_the_table() {
        let table = ProgramSources::default();
        assert_eq!(table.pick("claude", None), npm(CLAUDE_PACKAGE));
        assert_eq!(
            table.pick("claude", Some(K::ClaudeNative)),
            github(CLAUDE_REPO)
        );
    }

    // 설계 5.1절의 표 세 줄입니다. 열은 읽는 곳 일곱입니다.
    #[test]
    fn the_asked_name_follows_what_is_installed() {
        const CLAUDE: Option<&str> = Some("@anthropic-ai/claude-code");
        let places = [
            Some("npm:@demo/cli"),
            Some("npm:demo-other"),
            Some("npm:@anthropic-ai/claude-code"),
            Some("github:anthropics/claude-code"),
            Some("github:demo/cli"),
            Some("endoflife:demo-cli"),
            None, // demo-cli는 코드의 표에 없어 읽는 곳을 모름
        ];
        let asked = |kind: Option<K>, detail: Option<&str>| {
            let row = program("demo-cli", Some("1.2.3"), None);
            let row = match kind {
                Some(kind) => installed(row, kind, detail),
                None => row,
            };
            places.map(|source| key_of(&row, source, &[]).map(|key| key.name))
        };
        let names = |list: [Option<&str>; 7]| list.map(|name| name.map(String::from));
        // npm 전역: 깔린 꾸러미 이름과 같을 때만. Claude의 두 배포처는 서로 바꿔 적혀 있어도 묻는다.
        let same = names([Some("@demo/cli"), None, None, None, None, None, None]);
        assert_eq!(asked(Some(K::NpmGlobal), Some("@demo/cli")), same);
        let claude = names([None, None, CLAUDE, CLAUDE, None, None, None]);
        assert_eq!(asked(Some(K::NpmGlobal), CLAUDE), claude);
        // 깔린 꾸러미 이름이 없거나 비면 묻지 않는다.
        assert_eq!(asked(Some(K::NpmGlobal), None), names([None; 7]));
        assert_eq!(asked(Some(K::NpmGlobal), Some("")), names([None; 7]));
        // Claude 설치 프로그램: detail은 버전이라 보지 않는다.
        assert_eq!(asked(Some(K::ClaudeNative), Some("1.2.3")), claude);
        // 그 밖의 열넷과 설치 방법을 모르는 줄: detail이 무엇이든 읽는 곳의 이름이다.
        let rest = names([
            Some("@demo/cli"),
            Some("demo-other"),
            CLAUDE,
            CLAUDE,
            None,
            None,
            None,
        ]);
        let others: Vec<K> = kinds()
            .into_iter()
            .filter(|k| !matches!(k, K::NpmGlobal | K::ClaudeNative))
            .collect();
        assert_eq!(others.len(), 14);
        for kind in others {
            assert_eq!(asked(Some(kind), Some("demo-detail")), rest, "{kind:?}");
        }
        assert_eq!(asked(None, None), rest);
    }

    #[test]
    fn rows_that_must_not_leave_this_machine_have_no_key() {
        let row = |name: &str, version: &str| program(name, Some(version), None);
        let with =
            |name: &str, kind: K, detail: &str| installed(row(name, "1.2.3"), kind, Some(detail));
        let at = |status: ProgramStatus| ProgramVersion {
            status,
            ..row("codex", "1.2.3")
        };
        let written = Some("npm:@demo/cli");
        let claude_repo = Some("github:anthropics/claude-code");
        // (줄, 항목에 적은 읽는 곳, 비공개 이름 패턴)
        let refused: &[(ProgramVersion, Option<&str>, &[&str])] = &[
            // 비공개 이름 1: 항목에 적은 읽는 곳 (대소문자는 가리지 않음)
            (row("demo-cli", "1.2.3"), written, &["@demo/"]),
            (row("demo-cli", "1.2.3"), written, &["@DEMO/"]),
            (
                with("demo-cli", K::NpmGlobal, "@demo/cli"),
                written,
                &["@demo/"],
            ),
            // 비공개 이름 2: 코드의 표에서 온 이름
            (row("codex", "1.2.3"), None, &["@openai/"]),
            (row("pm2", "1.2.3"), None, &["pm2"]),
            (row("claude", "1.2.3"), None, &["@Anthropic-AI/"]),
            // 비공개 이름 3: 깔린 꾸러미 이름 (읽는 곳은 GitHub라 앞의 두 길에 걸리지 않음)
            (
                with("claude", K::ClaudeNative, "1.2.3"),
                None,
                &["@anthropic-ai/"],
            ),
            (
                with("claude", K::NpmGlobal, CLAUDE_PACKAGE),
                claude_repo,
                &["@anthropic-ai/"],
            ),
            // 세 자리가 아닌 버전
            (row("codex", "1.2"), None, &[]),
            (row("codex", "1.2.3.4"), None, &[]),
            (row("codex", "1.2.3-rc.1"), None, &[]),
            (row("codex", "v1.2.3"), None, &[]),
            (row("codex", "01.2.3"), None, &[]),
            (row("codex", ""), None, &[]),
            // 지원 기간 정보, 다른 GitHub 저장소, 읽는 곳을 모름
            (row("node", "24.1.0"), None, &[]),
            (row("codex", "1.2.3"), Some("endoflife:demo-cli"), &[]),
            (row("gh", "2.89.0"), None, &[]),
            (row("rustc", "1.90.0"), None, &[]),
            (row("git", "2.43.0"), None, &[]),
            // 대소문자만 다른 Claude의 저장소 (저장소 이름은 글자 그대로 견줌)
            (
                with("claude", K::ClaudeNative, "1.2.3"),
                Some("github:Anthropics/Claude-Code"),
                &[],
            ),
            // 읽는 곳과 깔린 것이 어긋남
            (with("codex", K::NpmGlobal, "demo-other"), None, &[]),
            (
                with("codex", K::NpmGlobal, "@openai/codex"),
                claude_repo,
                &[],
            ),
            (
                with("claude", K::ClaudeNative, "1.2.3"),
                Some("npm:demo-other"),
                &[],
            ),
            (
                with("claude", K::NpmGlobal, CLAUDE_PACKAGE),
                Some("npm:demo-other"),
                &[],
            ),
            // 이번에 읽지 못한 줄 (지난 버전이 남아 있어도)
            (at(ProgramStatus::Absent), None, &[]),
            (at(ProgramStatus::Unread), None, &[]),
            (program("codex", None, None), None, &[]),
        ];
        for (row, source, patterns) in refused {
            assert_eq!(
                key_of(row, *source, patterns),
                None,
                "{row:?} {source:?} {patterns:?}"
            );
        }
        // 읽는 곳 표가 비공개 이름을 거르지 못했어도 나가기 직전에 다시 걸린다.
        let leaky = sources_of(&[program_item("demo-cli", written)], &[]);
        assert_eq!(
            vuln_key(&row("demo-cli", "1.2.3"), &leaky, &["@demo/".to_string()]),
            None
        );
        // 거울: 위의 줄에서 한 가지만 바꾸면 묻는다.
        let other = &["@demo-corp/"];
        assert_eq!(
            key_of(&row("demo-cli", "1.2.3"), written, other),
            Some(key("@demo/cli", "1.2.3"))
        );
        assert_eq!(
            key_of(&row("pm2", "1.2.3"), None, other),
            Some(key("pm2", "1.2.3"))
        );
        assert_eq!(
            key_of(&with("codex", K::NpmGlobal, "@openai/codex"), None, other),
            Some(key("@openai/codex", "1.2.3"))
        );
        for (kind, detail) in [(K::ClaudeNative, "1.2.3"), (K::NpmGlobal, CLAUDE_PACKAGE)] {
            assert_eq!(
                key_of(&with("claude", kind, detail), claude_repo, other),
                Some(key(CLAUDE_PACKAGE, "1.2.3"))
            );
        }
        // 프로그램이 꼬리를 붙여 답해도 줄의 버전은 꼬리를 뗀 수라 그 수로 묻는다.
        let tailed = crate::collect::device::parse_version("codex 2.0.0-rc.1");
        assert_eq!(
            key_of(&program("codex", tailed.as_deref(), None), None, &[]),
            Some(key("@openai/codex", "2.0.0"))
        );
        // 상태를 채운 뒤에 불러도 같은 답이다(조회 때와 규칙 때의 열쇠가 같아야 한다).
        use ProgramStatus::{Behind, Eol, Latest, Major};
        for status in [Latest, Behind, Major, Eol, ProgramStatus::Unknown] {
            assert_eq!(
                key_of(&at(status), None, &[]),
                Some(key("@openai/codex", "1.2.3"))
            );
        }
    }

    // 번호 하나짜리 묶음입니다. CVE-로 시작하면 cves에, MAL-로 시작하면 malicious에도 넣습니다.
    fn group(id: &str, severity: VulnSeverity, fixed: Option<&str>) -> VulnGroup {
        let only = |head: &str| {
            id.starts_with(head)
                .then(|| id.to_string())
                .into_iter()
                .collect::<Vec<_>>()
        };
        VulnGroup {
            display_id: id.into(),
            ids: vec![id.into()],
            cves: only("CVE-"),
            malicious: only("MAL-"),
            severity,
            fixed: fixed.map(String::from),
        }
    }
    fn vulns_of(answers: Vec<(PackageKey, VulnAnswer)>) -> ProgramVulns {
        ProgramVulns {
            answers: answers.into_iter().collect(),
            ..ProgramVulns::default()
        }
    }
    fn codex_vulns(version: &str, groups: Vec<VulnGroup>) -> ProgramVulns {
        vulns_of(vec![(
            key("@openai/codex", version),
            VulnAnswer::Found(groups),
        )])
    }

    // mini()에 깔린 codex 한 줄의 결과입니다. 꼭 하나여야 합니다.
    fn codex_finding(version: &str, vulns: &ProgramVulns) -> Finding {
        let (rows, table) = (
            [program("codex", Some(version), None)],
            ProgramSources::default(),
        );
        let mut found = program_vuln_findings(&rows, &mini(), &table, &[], vulns, now());
        assert_eq!(found.len(), 1, "{found:#?}");
        found.remove(0)
    }

    #[test]
    fn a_vulnerable_program_makes_one_security_finding() {
        let groups = vec![
            group("CVE-2099-0001", VulnSeverity::High, Some("0.180.0")),
            group("GHSA-demo-0001", VulnSeverity::Moderate, Some("0.180.1")),
        ];
        let title = "codex 0.179.0에 알려진 취약점 2개 (고친 버전 0.180.1)";
        let expected = Finding {
            host: Some("demo-mini".into()),
            // 근거에 npm 꾸러미 이름이 없다. 안내 글도 fix 칸도 없다.
            evidence: vec![
                "codex 0.179.0".into(),
                "취약점 2건: CVE-2099-0001, GHSA-demo-0001".into(),
                "고칠 버전: 0.180.1".into(),
            ],
            program_vuln: Some(ProgramVuln {
                count: 2,
                unfixed: 0,
                fixed: Some("0.180.1".into()),
                mark: "f48df505".into(),
                malicious: false,
            }),
            ..Finding::new(
                "program.vuln:demo-mini/codex",
                Scope::Personal,
                Menu::Program,
                Severity::High,
                Category::Security,
                title,
                now(),
            )
        };
        assert_eq!(
            codex_finding("0.179.0", &codex_vulns("0.179.0", groups)),
            expected
        );
    }

    #[test]
    fn a_malicious_version_says_remove_it_and_change_the_secrets() {
        // 버전의 끝 글자 0~9에 붙는 토씨
        let topics = ["은", "은", "는", "은", "는", "는", "은", "은", "은", "는"];
        for (end, topic) in topics.into_iter().enumerate() {
            let version = format!("0.179.{end}");
            let object = if topic == "는" { "를" } else { "을" };
            let bad = group("MAL-2099-0001", VulnSeverity::Unknown, None);
            let f = codex_finding(&version, &codex_vulns(&version, vec![bad]));
            assert_eq!(
                f.title,
                format!("codex {version}{topic} 악성으로 알려진 버전입니다 (알려진 취약점 1개)")
            );
            assert_eq!(
                f.suggestion,
                Some(format!(
                    "codex {version}{object} 지우고, 그 장비에서 쓰던 비밀값을 바꾸세요"
                ))
            );
            assert_eq!(f.severity, Severity::Urgent);
            assert!(f.program_vuln.unwrap().malicious);
            // 악성 기록은 심각도를 읽지 못한 것에 세지 않는다.
            assert_eq!(
                f.evidence,
                [
                    format!("codex {version}"),
                    "취약점 1건: MAL-2099-0001".into(),
                    "악성 패키지로 알려짐: MAL-2099-0001".into(),
                    "고칠 버전: 아직 없음".into()
                ]
            );
        }
    }

    #[test]
    fn the_title_has_four_shapes() {
        let first = group("CVE-2099-0001", VulnSeverity::High, Some("0.180.0"));
        let second = group("GHSA-demo-0001", VulnSeverity::High, Some("0.180.1"));
        let unfixed = group("GHSA-demo-0002", VulnSeverity::High, None);
        let bad = group("MAL-2099-0001", VulnSeverity::Unknown, None);
        let fixed = group("CVE-2099-0001", VulnSeverity::High, Some("0.180.1"));
        for (groups, title, (count, none, version)) in [
            (
                vec![first.clone(), second.clone()],
                "codex 0.179.0에 알려진 취약점 2개 (고친 버전 0.180.1)",
                (2, 0, Some("0.180.1")),
            ),
            (
                vec![first, second, unfixed.clone()],
                "codex 0.179.0에 알려진 취약점 3개 (고친 버전 0.180.1, 고친 버전이 없는 것 1개)",
                (3, 1, Some("0.180.1")),
            ),
            (
                vec![unfixed],
                "codex 0.179.0에 알려진 취약점 1개 (고친 버전이 없는 것 1개)",
                (1, 1, None),
            ),
            (
                vec![bad, fixed],
                "codex 0.179.0은 악성으로 알려진 버전입니다 (알려진 취약점 2개)",
                (2, 1, Some("0.180.1")),
            ),
        ] {
            let malicious = title.contains("악성");
            let f = codex_finding("0.179.0", &codex_vulns("0.179.0", groups));
            assert_eq!(f.title, title);
            assert_eq!(f.suggestion.is_some(), malicious, "{title}");
            let vuln = f.program_vuln.unwrap();
            assert_eq!(
                (vuln.count, vuln.unfixed, vuln.fixed.as_deref()),
                (count, none, version),
                "{title}"
            );
            assert_eq!(vuln.malicious, malicious, "{title}");
        }
    }

    #[test]
    fn the_grade_is_the_same_as_for_projects() {
        use VulnSeverity as V;
        const CVE: &str = "CVE-2099-0001";
        let of = |severities: &[V], kev: bool, epss: Option<f64>| {
            let groups = severities.iter().map(|s| group(CVE, *s, None)).collect();
            let vulns = ProgramVulns {
                kev: kev.then(|| CVE.to_string()).into_iter().collect(),
                epss: epss
                    .map(|score| (CVE.to_string(), score))
                    .into_iter()
                    .collect(),
                ..codex_vulns("0.179.0", groups)
            };
            codex_finding("0.179.0", &vulns)
        };
        for (severity, expected) in [
            (V::Critical, Severity::High),
            (V::High, Severity::High),
            (V::Moderate, Severity::Medium),
            (V::Unknown, Severity::Medium),
            (V::Low, Severity::Low),
        ] {
            assert_eq!(
                of(&[severity], false, None).severity,
                expected,
                "{severity:?}"
            );
        }
        let has = |f: &Finding, line: &str| f.evidence.iter().any(|l| l == line);
        let kev = of(&[V::Low], true, None);
        assert_eq!(kev.severity, Severity::Urgent);
        assert!(has(&kev, "실제 악용 확인(KEV): CVE-2099-0001"), "{kev:#?}");
        let epss = of(&[V::Low], false, Some(0.5));
        assert_eq!(epss.severity, Severity::Urgent);
        assert!(
            has(&epss, "악용 가능성 높음(EPSS): CVE-2099-0001 0.50"),
            "{epss:#?}"
        );
        assert_eq!(of(&[V::Low], false, Some(0.49)).severity, Severity::Low);
        assert_eq!(
            of(&[V::Unknown, V::Low], false, None).severity,
            Severity::Medium
        );
    }

    #[test]
    fn severities_that_could_not_be_read_are_counted_last() {
        let high = || group("CVE-2099-0001", VulnSeverity::High, None);
        let groups = vec![
            group("GHSA-demo-0001", VulnSeverity::Unknown, None),
            high(),
            group("MAL-2099-0001", VulnSeverity::Unknown, None),
            group("GHSA-demo-0002", VulnSeverity::Unknown, None),
        ];
        let f = codex_finding("0.179.0", &codex_vulns("0.179.0", groups));
        assert_eq!(f.evidence.last().unwrap(), "심각도를 읽지 못한 것: 2개");
        let f = codex_finding("0.179.0", &codex_vulns("0.179.0", vec![high()]));
        assert!(
            !f.evidence
                .iter()
                .any(|line| line.starts_with("심각도를 읽지 못한 것")),
            "{f:#?}"
        );
    }

    #[test]
    fn the_sixth_number_is_only_counted() {
        let groups = (1..=6)
            .map(|n| {
                group(
                    &format!("CVE-2099-000{n}"),
                    VulnSeverity::High,
                    Some("0.180.1"),
                )
            })
            .collect();
        let f = codex_finding("0.179.0", &codex_vulns("0.179.0", groups));
        assert_eq!(
            f.evidence[1],
            "취약점 6건: CVE-2099-0001, CVE-2099-0002, CVE-2099-0003, CVE-2099-0004, CVE-2099-0005 … 외 1건"
        );
        assert_eq!(f.program_vuln.unwrap().count, 6);
    }

    #[test]
    fn control_characters_never_reach_the_title() {
        // 고친 버전은 OSV가 준 글이다.
        let odd = group(
            "CVE-2099-0001",
            VulnSeverity::High,
            Some("0.180.1\u{1b}[31m"),
        );
        let f = codex_finding("0.179.0", &codex_vulns("0.179.0", vec![odd]));
        assert_eq!(
            f.title,
            r"codex 0.179.0에 알려진 취약점 1개 (고친 버전 0.180.1\u{1b}[31m)"
        );
        assert!(!f.title.contains(char::is_control));
        assert_eq!(
            f.program_vuln.unwrap().fixed.as_deref(),
            Some(r"0.180.1\u{1b}[31m")
        );
        // 이름은 설정에 적은 글이다.
        let name = "de\u{1b}mo";
        let table = sources_of(&[program_item(name, Some("npm:demo-cli"))], &[]);
        let bad = group("MAL-2099-0001", VulnSeverity::Unknown, None);
        let vulns = vulns_of(vec![(
            key("demo-cli", "0.179.0"),
            VulnAnswer::Found(vec![bad]),
        )]);
        let rows = [program(name, Some("0.179.0"), None)];
        let found = program_vuln_findings(&rows, &mini(), &table, &[], &vulns, now());
        assert_eq!(found.len(), 1, "{found:#?}");
        // id는 바꿔 적지 않은 줄의 이름 그대로다. 봇의 목록이 등록된 이름으로 이 id를 찾는다.
        assert_eq!(found[0].id, format!("program.vuln:demo-mini/{name}"));
        let head = r"de\u{1b}mo 0.179.0";
        assert!(found[0].title.starts_with(head), "{found:#?}");
        assert!(!found[0].title.contains(char::is_control));
        assert!(
            found[0].suggestion.as_deref().unwrap().starts_with(head),
            "{found:#?}"
        );
    }

    #[test]
    fn the_mark_ignores_order_and_repeats() {
        let mark = |ids: &[&str]| {
            let groups = ids
                .iter()
                .map(|id| group(id, VulnSeverity::High, None))
                .collect();
            codex_finding("0.179.0", &codex_vulns("0.179.0", groups))
                .program_vuln
                .unwrap()
                .mark
        };
        let (a, b) = ("CVE-2099-0001", "GHSA-demo-0001");
        for ids in [&[a, b][..], &[b, a], &[a, b, a]] {
            assert_eq!(mark(ids), "f48df505", "{ids:?}");
        }
        assert_eq!(mark(&[a]), "ab07e685");
    }

    #[test]
    fn findings_are_sorted_by_grade_then_id() {
        let rows = ["codex", "pm2", "claude"].map(|name| program(name, Some("0.179.0"), None));
        let answer = |package: &str, severity: VulnSeverity| {
            let groups = vec![group("CVE-2099-0001", severity, None)];
            (key(package, "0.179.0"), VulnAnswer::Found(groups))
        };
        let vulns = vulns_of(vec![
            answer("@openai/codex", VulnSeverity::Low),
            answer("pm2", VulnSeverity::High),
            answer(CLAUDE_PACKAGE, VulnSeverity::High),
        ]);
        let table = ProgramSources::default();
        let found = program_vuln_findings(&rows, &mini(), &table, &[], &vulns, now());
        assert_eq!(
            found.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
            [
                "program.vuln:demo-mini/claude",
                "program.vuln:demo-mini/pm2",
                "program.vuln:demo-mini/codex"
            ]
        );
    }

    #[test]
    fn a_vuln_finding_leaves_the_row_status_alone() {
        let groups = vec![group("CVE-2099-0001", VulnSeverity::High, Some("0.180.1"))];
        let f = codex_finding("0.179.0", &codex_vulns("0.179.0", groups));
        let mut rows = [program("codex", Some("0.179.0"), Some("0.179.0"))];
        fill_program_status(&mut rows, &[f], &mini());
        assert_eq!(rows[0].status, ProgramStatus::Latest);
    }

    #[test]
    fn the_four_answers_decide_the_finding_and_the_mark() {
        let some = || vec![group("CVE-2099-0001", VulnSeverity::High, Some("0.180.1"))];
        let row = |vuln_missed| ProgramVersion {
            vuln_missed,
            ..program("codex", Some("0.179.0"), None)
        };
        let table = ProgramSources::default();
        let (none, private): (&[String], &[String]) = (&[], &["@openai/".to_string()]);
        // (답, 결과가 생기는가, 표시가 붙는가). None은 답의 표에 열쇠가 없는 것이다.
        for (answer, made, missed) in [
            (Some(VulnAnswer::Found(some())), true, false),
            (Some(VulnAnswer::Clean), false, false),
            (Some(VulnAnswer::NotAsked(some())), true, true),
            (Some(VulnAnswer::NotAsked(vec![])), false, true),
            (Some(VulnAnswer::Partial(some())), true, true),
            (Some(VulnAnswer::Partial(vec![])), false, true),
            (None, false, true),
        ] {
            let label = format!("{answer:?}");
            let vulns = vulns_of(
                answer
                    .map(|a| (key("@openai/codex", "0.179.0"), a))
                    .into_iter()
                    .collect(),
            );
            // 묻지 않는 줄(둘째)은 답이 표에 있어도 결과도 표시도 없다.
            for (patterns, made, missed) in [(none, made, missed), (private, false, false)] {
                let found =
                    program_vuln_findings(&[row(false)], &mini(), &table, patterns, &vulns, now());
                assert_eq!(found.len(), usize::from(made), "{label}");
                // 앞 점검의 표시가 어떻든 새로 정하고, 다른 칸은 그대로 둔다.
                for before in [false, true] {
                    let mut rows = vec![row(before)];
                    fill_vuln_missed(&mut rows, &table, patterns, &vulns);
                    assert_eq!(rows, [row(missed)], "{label}");
                }
            }
        }
        // 세 자리가 아닌 버전, endoflife, 다른 GitHub 저장소, 읽지 못한 줄에도 붙지 않는다.
        let unread = ProgramVersion {
            status: ProgramStatus::Unread,
            ..row(true)
        };
        let old = |name, version| ProgramVersion {
            vuln_missed: true,
            ..program(name, Some(version), None)
        };
        let mut rows = vec![
            old("pm2", "6.0"),
            old("node", "24.1.0"),
            old("gh", "2.89.0"),
            unread,
        ];
        fill_vuln_missed(&mut rows, &table, none, &ProgramVulns::default());
        assert!(rows.iter().all(|row| !row.vuln_missed), "{rows:#?}");
        // 악성 번호의 상세를 받지 못한 줄: 번호만으로 악성으로 알리고, 표시도 함께 붙는다.
        let bad = vec![group("MAL-2099-0001", VulnSeverity::Unknown, None)];
        let vulns = vulns_of(vec![(
            key("@openai/codex", "0.179.0"),
            VulnAnswer::Partial(bad),
        )]);
        let f = codex_finding("0.179.0", &vulns);
        assert_eq!(
            f.title,
            "codex 0.179.0은 악성으로 알려진 버전입니다 (알려진 취약점 1개)"
        );
        assert_eq!(f.severity, Severity::Urgent);
        let mut rows = vec![row(false)];
        fill_vuln_missed(&mut rows, &table, none, &vulns);
        assert_eq!(rows, [row(true)]);
    }
}
