// 서버에 떠 있는 것(컨테이너와 compose 폴더의 저장소)을 읽은 답입니다. 판정은 이 타입을 옮겨 담지 않고 그대로 받습니다.
// 읽은 답의 타입(DeployRead, ContainerRead, RepoRead)에는 서버가 답한 글 가운데 허용 글자를 지난 것만 담깁니다.
// 답의 줄을 푼 타입(CtrLine, RepoLine, Field)은 푼 바이트를 그대로 듭니다.

use super::answer::{Fields, number, unhex};
use super::interpret::clean_path;
use crate::repo_key::{commit_like, image_byte, parse_key};
use crate::report::{ContainerHealth, ContainerStatus, DeployState};
use std::collections::BTreeSet;

// 서버 하나에 떠 있는 것을 읽은 답입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeployRead {
    // 끝의 판정입니다.
    pub state: DeployState,
    // state가 read일 때만 채웁니다.
    pub containers: Vec<ContainerRead>,
    // state가 read일 때만 채웁니다.
    pub repos: Vec<RepoRead>,
}

// 컨테이너 하나입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerRead {
    // 맨 앞의 "/"를 뗀 이름입니다.
    pub name: String,
    pub image: Option<String>,
    pub status: ContainerStatus,
    pub health: ContainerHealth,
    pub restarts: u32,
    pub exit_code: i64,
    // 묶음(compose) 이름입니다.
    pub compose_project: Option<String>,
    pub compose_service: Option<String>,
    // 그 서버의 절대 경로입니다. 홈을 ~로 줄이는 것은 보고서에 옮길 때 합니다.
    pub working_dir: Option<String>,
    // 커밋 라벨입니다. 소문자 16진입니다.
    pub revision: Option<String>,
    // 소스 라벨입니다.
    pub source: SeenRemote,
    pub partial: bool,
}

// compose 폴더 하나의 저장소입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoRead {
    // ContainerRead.working_dir와 글자까지 같습니다.
    pub working_dir: String,
    pub state: RepoState,
    // 그 폴더가 저장소의 아래 폴더인가입니다.
    pub sub: bool,
    // 소문자 16진 40자나 64자입니다.
    pub head: Option<String>,
    pub branch: Option<String>,
    pub remote: SeenRemote,
    pub had_credentials: bool,
}

// 폴더의 원격과 소스 라벨이 함께 쓰는 세 값입니다. 없음과 줄이지 못함을 한 값으로 넘기지 않습니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SeenRemote {
    // 없습니다.
    None,
    // 있으나 읽지 못했습니다.
    Unreadable,
    // 서버가 줄인 "호스트 경로" 열쇠입니다.
    Key(String),
}

// 폴더 기록의 끝입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoState {
    Read,
    NotRepo,
    NoDir,
    NoGit,
    Unsafe,
    Failed,
    Timeout,
    Skipped,
}

impl RepoState {
    // 뚜렷한 끝(읽었음, 저장소가 아님, 폴더가 없음)인가입니다. 나머지는 이번에 읽지 못한 것입니다.
    pub fn definite(self) -> bool {
        matches!(self, Self::Read | Self::NotRepo | Self::NoDir)
    }
}

// 개수의 윗값입니다. 풀이는 여기까지만 쌓고 받은 수는 끝까지 셉니다. 끝의 판정이 받은 수를 이 값과 견줍니다.
pub const MAX_CONTAINERS: usize = 200;
pub const MAX_FOLDERS: usize = 64;

// 답의 <H>와 <K> 자리의 값 하나입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    // 빈 값입니다.
    Absent,
    // "-"입니다. 서버에서 윗값을 넘었습니다.
    Over,
    // "?"입니다. 주소가 있으나 열쇠로 줄이지 못했습니다(<K> 자리에서만 받습니다).
    Unreduced,
    // 16진을 푼 바이트입니다(한 바이트 이상).
    Bytes(Vec<u8>),
}

// ctr 한 줄입니다. 값은 푼 바이트 그대로이고 뜻은 읽은 답으로 옮길 때 매깁니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CtrLine {
    // 16진 64자입니다. 겹친 줄을 알아보는 데만 씁니다.
    pub id: String,
    // nm을 푼 바이트입니다(맨 앞 "/" 포함). 빈 값과 "-"인 줄은 버려 여기 오지 않습니다.
    pub name: Vec<u8>,
    pub image: Field,
    pub status: Field,
    pub health: Field,
    pub restarts: u32,
    pub exit_code: i64,
    pub project: Field,
    pub service: Field,
    pub folder: Field,
    pub revision: Field,
    // 소스 라벨을 서버가 줄인 열쇠입니다(<K>).
    pub source: Field,
}

// repo 한 줄입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoLine {
    // wd를 푼 바이트입니다. 빈 값과 "-"인 줄은 버립니다.
    pub folder: Vec<u8>,
    pub state: RepoState,
    pub sub: bool,
    // 소문자 16진 40자나 64자입니다. 빈 값이면 None입니다.
    pub head: Option<String>,
    pub branch: Field,
    // 원격의 열쇠입니다(<K>). "-"인 줄은 버려 Over가 오지 않습니다.
    pub remote: Field,
    pub had_credentials: bool,
}

// dend의 st입니다. 모르는 낱말은 줄을 버리지 않고 Unknown으로 둡니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DendWord {
    Ok,
    NoPath,
    NoDocker,
    NoPerm,
    NoDaemon,
    Fail,
    Timeout,
    TooMany,
    Unknown,
}

// 처음 받은 바른 끝 기록입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DendLine {
    pub word: DendWord,
    // c입니다. 서버가 낸 ctr 기록의 수입니다.
    pub ctrs: usize,
    // r입니다. 서버가 낸 repo 기록의 수입니다.
    pub repos: usize,
}

// 답에서 풀어 낸 떠 있는 것의 줄입니다. 묻지 않은 장비의 답에서는 비어 있습니다.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeployLines {
    // 받은 차례입니다. MAX_CONTAINERS개까지만 쌓습니다.
    pub ctrs: Vec<CtrLine>,
    // 받은 차례입니다. MAX_FOLDERS개까지만 쌓습니다.
    pub repos: Vec<RepoLine>,
    // 받은(버리지 않은) ctr 줄의 수입니다. 쌓지 않은 줄도 셉니다.
    pub ctr_count: usize,
    // 받은 repo 줄의 수입니다. 쌓지 않은 줄도 셉니다.
    pub repo_count: usize,
    pub end: Option<DendLine>,
    // 종류가 ctr·repo·dend인데 버린 줄의 수입니다.
    pub dropped: usize,
}

impl DeployLines {
    // parse_answer가 종류가 ctr·repo·dend인 줄마다 부릅니다. fields가 None이면 토막이 어긋난 줄입니다.
    pub(super) fn take(&mut self, kind: &str, fields: Option<&Fields<'_>>) {
        let kept = match (kind, fields) {
            ("ctr", Some(fields)) => read_ctr(fields).is_some_and(|line| self.keep_ctr(line)),
            ("repo", Some(fields)) => read_repo(fields).is_some_and(|line| self.keep_repo(line)),
            // 처음 받은 바른 끝 기록만 둡니다. 깨진 끝 기록 뒤의 바른 것은 받습니다.
            ("dend", Some(fields)) if self.end.is_none() => {
                self.end = read_dend(fields);
                self.end.is_some()
            }
            _ => false,
        };
        if !kept {
            self.dropped += 1;
        }
    }

    // 쌓인 줄에 같은 id가 없으면 받은 수를 올리고, 윗값까지만 쌓습니다.
    fn keep_ctr(&mut self, line: CtrLine) -> bool {
        if self.ctrs.iter().any(|kept| kept.id == line.id) {
            return false;
        }
        self.ctr_count += 1;
        if self.ctrs.len() < MAX_CONTAINERS {
            self.ctrs.push(line);
        }
        true
    }

    // 쌓인 줄에 같은 폴더가 없으면 받은 수를 올리고, 윗값까지만 쌓습니다.
    fn keep_repo(&mut self, line: RepoLine) -> bool {
        if self.repos.iter().any(|kept| kept.folder == line.folder) {
            return false;
        }
        self.repo_count += 1;
        if self.repos.len() < MAX_FOLDERS {
            self.repos.push(line);
        }
        true
    }
}

// <H> 자리의 값을 읽습니다. 빈 값, "-", 16진 가운데 하나가 아니면 None입니다.
fn hex_field(text: &str) -> Option<Field> {
    match text {
        "" => Some(Field::Absent),
        "-" => Some(Field::Over),
        _ => unhex(text).map(Field::Bytes),
    }
}

// <K> 자리의 값을 읽습니다. <H>에 "?"를 더한 것입니다.
fn key_field(text: &str) -> Option<Field> {
    match text {
        "?" => Some(Field::Unreduced),
        _ => hex_field(text),
    }
}

// 모든 바이트가 소문자 16진 글자인가입니다. 서버의 글은 소문자만 냅니다.
fn is_lower_hex(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

// 정수를 읽습니다. 맨 앞의 "-" 하나 말고는 아스키 숫자만 받아, parse가 받는 "+"를 거릅니다.
fn signed(text: &str) -> Option<i64> {
    number(text.strip_prefix('-').unwrap_or(text))?;
    text.parse::<i64>().ok()
}

// 0과 1만 받는 표시입니다.
fn flag(text: &str) -> Option<bool> {
    match text {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

// ctr 줄을 읽습니다. 키 열둘이 모두 있고 값마다 제 꼴이어야 합니다.
fn read_ctr(fields: &Fields<'_>) -> Option<CtrLine> {
    let id = *fields.get("id")?;
    if id.len() != 64 || !is_lower_hex(id) {
        return None;
    }
    let Field::Bytes(name) = hex_field(fields.get("nm")?)? else {
        return None;
    };
    Some(CtrLine {
        id: id.to_string(),
        name,
        image: hex_field(fields.get("im")?)?,
        status: hex_field(fields.get("st")?)?,
        health: hex_field(fields.get("hl")?)?,
        restarts: u32::try_from(number(fields.get("rc")?)?).ok()?,
        exit_code: signed(fields.get("ec")?)?,
        project: hex_field(fields.get("pj")?)?,
        service: hex_field(fields.get("sv")?)?,
        folder: hex_field(fields.get("wd")?)?,
        revision: hex_field(fields.get("rv")?)?,
        source: key_field(fields.get("so")?)?,
    })
}

// repo 줄을 읽습니다. 키 일곱이 모두 있고 값마다 제 꼴이어야 합니다.
fn read_repo(fields: &Fields<'_>) -> Option<RepoLine> {
    let Field::Bytes(folder) = hex_field(fields.get("wd")?)? else {
        return None;
    };
    let state = match *fields.get("st")? {
        "ok" => RepoState::Read,
        "norepo" => RepoState::NotRepo,
        "nodir" => RepoState::NoDir,
        "nogit" => RepoState::NoGit,
        "unsafe" => RepoState::Unsafe,
        "fail" => RepoState::Failed,
        "timeout" => RepoState::Timeout,
        "skip" => RepoState::Skipped,
        _ => return None,
    };
    let head = match *fields.get("hd")? {
        "" => None,
        hd if matches!(hd.len(), 40 | 64) && is_lower_hex(hd) => Some(hd.to_string()),
        _ => return None,
    };
    let remote = key_field(fields.get("rk")?)?;
    if remote == Field::Over {
        return None;
    }
    Some(RepoLine {
        folder,
        state,
        sub: flag(fields.get("sub")?)?,
        head,
        branch: hex_field(fields.get("br")?)?,
        remote,
        had_credentials: flag(fields.get("cr")?)?,
    })
}

// dend 줄을 읽습니다. 모르는 낱말은 Unknown이고, 수가 아닌 c나 r은 줄을 버립니다.
fn read_dend(fields: &Fields<'_>) -> Option<DendLine> {
    let word = match *fields.get("st")? {
        "ok" => DendWord::Ok,
        "nopath" => DendWord::NoPath,
        "nodocker" => DendWord::NoDocker,
        "noperm" => DendWord::NoPerm,
        "nodaemon" => DendWord::NoDaemon,
        "fail" => DendWord::Fail,
        "timeout" => DendWord::Timeout,
        "toomany" => DendWord::TooMany,
        _ => DendWord::Unknown,
    };
    Some(DendLine {
        word,
        ctrs: number(fields.get("c")?)?,
        repos: number(fields.get("r")?)?,
    })
}

// 이름 규칙(맨 앞 "/" 하나를 뗀 뒤 영문·숫자로 시작하고, 영문·숫자와 _ . -만이고, 1~128자)에 맞으면 "/"를 뗀 이름입니다.
fn container_name(raw: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(raw).ok()?;
    let name = text.strip_prefix('/').unwrap_or(text);
    let first = name.chars().next()?;
    let fits = first.is_ascii_alphanumeric()
        && name.len() <= 128
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
    fits.then(|| name.to_string())
}

// 받은 기록으로 걸음의 끝을 정합니다. 위에서부터 처음 맞는 줄입니다.
fn end_state(lines: &DeployLines) -> DeployState {
    // 끝 기록이 무엇이든 받은 수가 윗값을 넘으면 too-many입니다.
    if lines.ctr_count > MAX_CONTAINERS || lines.repo_count > MAX_FOLDERS {
        return DeployState::TooMany;
    }
    let Some(end) = &lines.end else {
        return DeployState::Cut;
    };
    match end.word {
        DendWord::NoPath => DeployState::NoPath,
        DendWord::NoDocker => DeployState::NoDocker,
        DendWord::NoPerm => DeployState::NoPermission,
        DendWord::NoDaemon => DeployState::NoDaemon,
        DendWord::Fail => DeployState::Failed,
        DendWord::Timeout => DeployState::Timeout,
        DendWord::TooMany => DeployState::TooMany,
        DendWord::Unknown => DeployState::Cut,
        DendWord::Ok => {
            // 윗값을 넘지 않았으므로 받은 ctr 줄은 모두 쌓여 있습니다.
            let names: Option<Vec<String>> = lines
                .ctrs
                .iter()
                .map(|line| container_name(&line.name))
                .collect();
            let unique = names
                .is_some_and(|names| names.iter().collect::<BTreeSet<_>>().len() == names.len());
            let whole = lines.dropped == 0
                && end.ctrs == lines.ctr_count
                && end.repos == lines.repo_count
                && unique;
            if whole {
                DeployState::Read
            } else {
                DeployState::Cut
            }
        }
    }
}

// 폴더와 가지가 받는 글자([A-Za-z0-9._/-])입니다.
fn path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-')
}

// 폴더 값이 clean_path를 지나고 모든 글자가 받는 글자일 때만 그 글입니다.
// 아니면 그 폴더의 기록을 목록에 넣지 않습니다(컨테이너의 폴더에도 같은 함수를 댑니다).
fn folder_text(raw: &[u8]) -> Option<String> {
    let text = clean_path(raw);
    (!text.is_empty() && text.bytes().all(path_byte)).then_some(text)
}

// 원격의 열쇠를 세 값으로 읽습니다. 지나간 글은 대소문자까지 받은 그대로 둡니다.
fn seen_remote(field: &Field) -> SeenRemote {
    match field {
        Field::Absent => SeenRemote::None,
        Field::Bytes(raw) => match std::str::from_utf8(raw) {
            Ok(text) if parse_key(text).is_some() => SeenRemote::Key(text.to_string()),
            _ => SeenRemote::Unreadable,
        },
        Field::Over | Field::Unreduced => SeenRemote::Unreadable,
    }
}

// 쌓인 repo 줄을 받은 차례로 읽은 답의 폴더로 옮깁니다.
// 끝이 Read가 아닌 폴더는 커밋과 가지가 없고 sub와 인증 정보 표시는 거짓입니다.
fn repos_of(lines: &DeployLines) -> Vec<RepoRead> {
    lines
        .repos
        .iter()
        .filter_map(|line| {
            let working_dir = folder_text(&line.folder)?;
            let read = line.state == RepoState::Read;
            // Bytes는 한 바이트 이상이므로 1~255바이트는 윗값만 봅니다.
            let branch = match &line.branch {
                Field::Bytes(raw)
                    if read && raw.len() <= 255 && raw.iter().copied().all(path_byte) =>
                {
                    String::from_utf8(raw.clone()).ok()
                }
                _ => None,
            };
            let remote = if read {
                seen_remote(&line.remote)
            } else if line.state.definite() {
                SeenRemote::None
            } else {
                SeenRemote::Unreadable
            };
            Some(RepoRead {
                working_dir,
                state: line.state,
                sub: read && line.sub,
                head: if read { line.head.clone() } else { None },
                branch,
                remote,
                had_credentials: read && line.had_credentials,
            })
        })
        .collect()
}

// 이미지의 윗값입니다(바이트).
const MAX_IMAGE_BYTES: usize = 512;
// 묶음 이름과 서비스 이름의 윗값입니다(바이트).
const MAX_NAME_BYTES: usize = 128;

// 묶음 이름과 서비스 이름이 받는 바이트입니다(영문·숫자와 . _ -).
fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
}

// 값 하나를 받는 글자와 길이로 거릅니다. 둘째 값은 걸렸는지(서버가 "-"로 보냈거나 글자나 길이가 어긋남)입니다.
// 빈 값은 라벨이 없는 것이라 걸린 것이 아닙니다.
fn kept_text(field: &Field, max: usize, allowed: fn(u8) -> bool) -> (Option<String>, bool) {
    match field {
        Field::Absent => (None, false),
        Field::Over | Field::Unreduced => (None, true),
        Field::Bytes(raw) => {
            let fits = raw.len() <= max && raw.iter().copied().all(allowed);
            match std::str::from_utf8(raw) {
                Ok(text) if fits => (Some(text.to_string()), false),
                _ => (None, true),
            }
        }
    }
}

// 상태 낱말은 created running paused restarting removing exited dead만 제 변형이고 그 밖(빈 값, "-", 대소문자가 다른 낱말)은 other입니다.
fn status_of(field: &Field) -> ContainerStatus {
    match field {
        Field::Bytes(raw) => match raw.as_slice() {
            b"created" => ContainerStatus::Created,
            b"running" => ContainerStatus::Running,
            b"paused" => ContainerStatus::Paused,
            b"restarting" => ContainerStatus::Restarting,
            b"removing" => ContainerStatus::Removing,
            b"exited" => ContainerStatus::Exited,
            b"dead" => ContainerStatus::Dead,
            _ => ContainerStatus::Other,
        },
        _ => ContainerStatus::Other,
    }
}

// health는 빈 값과 none이 none이고 starting healthy unhealthy가 제 변형이며 그 밖(다른 낱말, "-")은 other입니다.
fn health_of(field: &Field) -> ContainerHealth {
    match field {
        Field::Absent => ContainerHealth::None,
        Field::Bytes(raw) => match raw.as_slice() {
            b"none" => ContainerHealth::None,
            b"starting" => ContainerHealth::Starting,
            b"healthy" => ContainerHealth::Healthy,
            b"unhealthy" => ContainerHealth::Unhealthy,
            _ => ContainerHealth::Other,
        },
        Field::Over | Field::Unreduced => ContainerHealth::Other,
    }
}

// 쌓인 ctr 줄을 받은 차례로 읽은 답의 컨테이너로 옮깁니다. 끝이 read인 답에서만 부르므로 이름은 모두 규칙을 지났습니다.
// 잇기에 쓰는 값(이미지, 묶음 이름, 폴더, "-"인 소스 라벨)이 걸렸거나 폴더의 기록이 목록에 없으면 partial입니다.
fn containers_of(lines: &DeployLines, repos: &[RepoRead]) -> Vec<ContainerRead> {
    lines
        .ctrs
        .iter()
        .filter_map(|line| {
            let name = container_name(&line.name)?;
            let (image, image_cut) = kept_text(&line.image, MAX_IMAGE_BYTES, image_byte);
            let (compose_project, project_cut) =
                kept_text(&line.project, MAX_NAME_BYTES, name_byte);
            // 서비스는 잇기에 쓰지 않아 걸려도 partial이 아닙니다.
            let (compose_service, _) = kept_text(&line.service, MAX_NAME_BYTES, name_byte);
            let (working_dir, folder_cut) = match &line.folder {
                Field::Absent => (None, false),
                Field::Over | Field::Unreduced => (None, true),
                Field::Bytes(raw) => match folder_text(raw) {
                    // 폴더는 그 기록이 목록에 있어야 저장소에 이을 수 있습니다.
                    Some(text) => {
                        let recorded = repos.iter().any(|repo| repo.working_dir == text);
                        (Some(text), !recorded)
                    }
                    None => (None, true),
                },
            };
            // 커밋 꼴이 아닌 커밋 라벨은 뚜렷한 답이라 partial이 아닙니다.
            let revision = match &line.revision {
                Field::Bytes(raw) => std::str::from_utf8(raw).ok().and_then(commit_like),
                _ => None,
            };
            Some(ContainerRead {
                name,
                image,
                status: status_of(&line.status),
                health: health_of(&line.health),
                restarts: line.restarts,
                exit_code: line.exit_code,
                compose_project,
                compose_service,
                working_dir,
                revision,
                source: seen_remote(&line.source),
                partial: image_cut
                    || project_cut
                    || folder_cut
                    || matches!(line.source, Field::Over),
            })
        })
        .collect()
}

// 떠 있는 것을 읽은 답입니다. 묻지 않았으면 None, 물었으면 반드시 Some입니다. 기록이 하나도 없어도 Some(cut)입니다.
// 끝이 read가 아니면 받은 줄이 있어도 목록을 비워 넘깁니다. 일부만 받은 목록이 "더 적게 떠 있음"으로 읽히지 않게 합니다.
pub fn interpret_deploy(asked: bool, lines: &DeployLines) -> Option<DeployRead> {
    if !asked {
        return None;
    }
    let state = end_state(lines);
    if state != DeployState::Read {
        return Some(DeployRead {
            state,
            containers: Vec::new(),
            repos: Vec::new(),
        });
    }
    let repos = repos_of(lines);
    let containers = containers_of(lines, &repos);
    Some(DeployRead {
        state,
        containers,
        repos,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::reach::answer::parse_answer;

    pub(crate) const NONCE: &str = "0123456789abcdef0123456789abcdef";

    // 지어낸 글을 답의 16진(소문자)으로 쌉니다.
    pub(crate) fn hex(text: &str) -> String {
        text.bytes().map(|b| format!("{b:02x}")).collect()
    }

    // 이번 nonce가 붙은 기록 한 줄입니다.
    pub(crate) fn line(body: &str) -> String {
        format!("FQ1 {NONCE} {body}\n")
    }

    // ctr 줄의 값입니다. 칸은 선 위의 글 그대로입니다.
    pub(crate) struct Ctr {
        pub(crate) id: String,
        pub(crate) nm: String,
        pub(crate) im: String,
        pub(crate) st: String,
        pub(crate) hl: String,
        pub(crate) rc: String,
        pub(crate) ec: String,
        pub(crate) pj: String,
        pub(crate) sv: String,
        pub(crate) wd: String,
        pub(crate) rv: String,
        pub(crate) so: String,
    }

    // 바른 ctr 줄입니다. id는 n을 16진 64자로 적은 것이고, name은 맨 앞 "/"까지 든 이름입니다.
    pub(crate) fn ctr(n: usize, name: &str) -> Ctr {
        Ctr {
            id: format!("{n:064x}"),
            nm: hex(name),
            im: hex("ghcr.io/demo/demo-blog:latest"),
            st: hex("running"),
            hl: hex("healthy"),
            rc: "0".to_string(),
            ec: "0".to_string(),
            pj: hex("demo-blog"),
            sv: hex("web"),
            wd: hex("/srv/demo/demo-blog"),
            rv: hex(&"a".repeat(40)),
            so: hex("example.com demo/demo-blog"),
        }
    }

    impl Ctr {
        pub(crate) fn body(&self) -> String {
            let Ctr {
                id,
                nm,
                im,
                st,
                hl,
                rc,
                ec,
                pj,
                sv,
                wd,
                rv,
                so,
            } = self;
            format!(
                "ctr id={id} nm={nm} im={im} st={st} hl={hl} rc={rc} ec={ec} pj={pj} sv={sv} wd={wd} rv={rv} so={so}"
            )
        }
    }

    // repo 줄의 값입니다. 칸은 선 위의 글 그대로입니다.
    pub(crate) struct Repo {
        pub(crate) wd: String,
        pub(crate) st: String,
        pub(crate) sub: String,
        pub(crate) hd: String,
        pub(crate) br: String,
        pub(crate) rk: String,
        pub(crate) cr: String,
    }

    // 끝이 ok인 바른 repo 줄입니다.
    pub(crate) fn repo(folder: &str) -> Repo {
        Repo {
            wd: hex(folder),
            st: "ok".to_string(),
            sub: "0".to_string(),
            hd: "a".repeat(40),
            br: hex("main"),
            rk: hex("example.com demo/demo-blog"),
            cr: "0".to_string(),
        }
    }

    impl Repo {
        pub(crate) fn body(&self) -> String {
            let Repo {
                wd,
                st,
                sub,
                hd,
                br,
                rk,
                cr,
            } = self;
            format!("repo wd={wd} st={st} sub={sub} hd={hd} br={br} rk={rk} cr={cr}")
        }
    }

    // 끝 기록입니다.
    pub(crate) fn dend(word: &str, c: usize, r: usize) -> String {
        format!("dend st={word} c={c} r={r}")
    }

    // 기록 줄들을 답으로 이어 parse_answer에 넣고 Answer.deploy를 꺼냅니다.
    fn lines_of(bodies: &[String]) -> DeployLines {
        let text: String = bodies.iter().map(|body| line(body)).collect();
        parse_answer(text.as_bytes(), NONCE).deploy
    }

    fn bytes(text: &str) -> Field {
        Field::Bytes(text.as_bytes().to_vec())
    }

    // 줄에서 키 하나의 토막을 뺍니다.
    fn without(body: &str, key: &str) -> String {
        let head = format!("{key}=");
        let kept: Vec<&str> = body
            .split(' ')
            .filter(|token| !token.starts_with(&head))
            .collect();
        kept.join(" ")
    }

    // 줄 하나가 버린 줄로 세어지고 아무것도 쌓이지 않는지 봅니다.
    fn assert_dropped(body: &str) {
        let want = DeployLines {
            dropped: 1,
            ..DeployLines::default()
        };
        assert_eq!(lines_of(&[body.to_string()]), want, "{body}");
    }

    // 줄 하나가 받아지는지 봅니다. 버리는 경우의 짝으로, 바꾸지 않은 줄이 받아진다는 것을 함께 봅니다.
    fn assert_kept(body: &str) {
        let got = lines_of(&[body.to_string()]);
        assert_eq!(got.dropped, 0, "{body}");
        let kept = got.ctrs.len() + got.repos.len() + usize::from(got.end.is_some());
        assert_eq!(kept, 1, "{body}");
    }

    // 기록 셋이 칸마다 제 값으로 풀립니다. repo의 폴더는 ctr의 폴더와 같은 바이트입니다.
    #[test]
    fn a_full_answer_gives_its_three_kinds_of_lines() {
        let mut bare = ctr(2, "/demo-blog-db-1");
        bare.im = String::new();
        bare.hl = "-".to_string();
        bare.so = "?".to_string();
        let got = lines_of(&[
            ctr(1, "/demo-blog-web-1").body(),
            bare.body(),
            repo("/srv/demo/demo-blog").body(),
            dend("ok", 2, 1),
        ]);
        let first = CtrLine {
            id: format!("{:064x}", 1),
            name: b"/demo-blog-web-1".to_vec(),
            image: bytes("ghcr.io/demo/demo-blog:latest"),
            status: bytes("running"),
            health: bytes("healthy"),
            restarts: 0,
            exit_code: 0,
            project: bytes("demo-blog"),
            service: bytes("web"),
            folder: bytes("/srv/demo/demo-blog"),
            revision: bytes(&"a".repeat(40)),
            source: bytes("example.com demo/demo-blog"),
        };
        let folder = RepoLine {
            folder: b"/srv/demo/demo-blog".to_vec(),
            state: RepoState::Read,
            sub: false,
            head: Some("a".repeat(40)),
            branch: bytes("main"),
            remote: bytes("example.com demo/demo-blog"),
            had_credentials: false,
        };
        assert_eq!(got.ctrs.len(), 2);
        assert_eq!(got.ctrs[0], first);
        let second = &got.ctrs[1];
        assert_eq!(
            (&second.image, &second.health, &second.source),
            (&Field::Absent, &Field::Over, &Field::Unreduced)
        );
        assert_eq!(got.repos, vec![folder]);
        assert_eq!(
            Field::Bytes(got.repos[0].folder.clone()),
            got.ctrs[0].folder
        );
        assert_eq!((got.ctr_count, got.repo_count, got.dropped), (2, 1, 0));
        assert_eq!(
            got.end,
            Some(DendLine {
                word: DendWord::Ok,
                ctrs: 2,
                repos: 1
            })
        );
    }

    // 있어야 할 키가 하나라도 빠진 줄은 종류마다 버리고 셉니다.
    #[test]
    fn a_line_missing_a_key_is_dropped() {
        let c = ctr(1, "/demo-a").body();
        let r = repo("/srv/demo/demo-blog").body();
        let d = dend("ok", 0, 0);
        for key in [
            "id", "nm", "im", "st", "hl", "rc", "ec", "pj", "sv", "wd", "rv", "so",
        ] {
            assert_dropped(&without(&c, key));
        }
        for key in ["wd", "st", "sub", "hd", "br", "rk", "cr"] {
            assert_dropped(&without(&r, key));
        }
        for key in ["st", "c", "r"] {
            assert_dropped(&without(&d, key));
        }
        assert_kept(&c);
        assert_kept(&r);
        assert_kept(&d);
    }

    // "="가 없는 토막, 끝 빈칸, 빈칸 둘, 겹친 키가 든 떠 있는 것의 줄은 버리고 셉니다. 6단계 종류의 어긋난 줄은 세지 않습니다.
    #[test]
    fn a_bad_token_or_a_repeated_key_is_dropped_and_counted() {
        let c = ctr(1, "/demo-a").body();
        let r = repo("/srv/demo/demo-blog").body();
        let d = dend("ok", 0, 0);
        for whole in [&c, &r, &d] {
            assert_dropped(&format!("{whole} x"));
            assert_dropped(&format!("{whole} "));
            assert_dropped(&whole.replacen(' ', "  ", 1));
        }
        assert_dropped(&format!("{c} so="));
        assert_dropped(&format!("{r} cr=0"));
        assert_dropped(&format!("{d} r=0"));
        assert_eq!(
            lines_of(&["item i=0 st=absent x".to_string()]),
            DeployLines::default()
        );
        assert_kept(&c);
        assert_kept(&r);
        assert_kept(&d);
    }

    // 16진 자리의 홀수 길이, 대문자, 다른 글자, <H> 자리의 "?"는 줄을 버립니다.
    #[test]
    fn bad_hex_is_dropped() {
        let mut c = ctr(1, "/demo-a");
        c.im = "616".to_string();
        assert_dropped(&c.body());
        let mut c = ctr(1, "/demo-a");
        c.pj = hex("demo").to_uppercase();
        assert_dropped(&c.body());
        let mut c = ctr(1, "/demo-a");
        c.sv = "6g".to_string();
        assert_dropped(&c.body());
        let mut c = ctr(1, "/demo-a");
        c.im = "?".to_string();
        assert_dropped(&c.body());
        let mut c = ctr(1, "/demo-a");
        c.so = hex("example.com demo/demo-blog").to_uppercase();
        assert_dropped(&c.body());
        let mut r = repo("/srv/demo/demo-blog");
        r.br = "6".to_string();
        assert_dropped(&r.body());
        let mut r = repo("/srv/demo/demo-blog");
        r.br = "?".to_string();
        assert_dropped(&r.body());
        let mut r = repo("/srv/demo/demo-blog");
        r.rk = "6g".to_string();
        assert_dropped(&r.body());
        assert_kept(&ctr(1, "/demo-a").body());
        assert_kept(&repo("/srv/demo/demo-blog").body());
    }

    // id는 소문자 16진 64자여야 하고, 쌓인 줄과 같은 id의 줄은 버립니다.
    #[test]
    fn an_id_must_be_64_hex_and_new() {
        for id in [
            "a".repeat(63),
            "a".repeat(65),
            "A".repeat(64),
            "g".repeat(64),
        ] {
            let mut c = ctr(1, "/demo-a");
            c.id = id;
            assert_dropped(&c.body());
        }
        let got = lines_of(&[ctr(1, "/demo-a").body(), ctr(1, "/demo-b").body()]);
        assert_eq!(got.ctrs.len(), 1);
        assert_eq!(got.ctrs[0].name, b"/demo-a");
        assert_eq!((got.ctr_count, got.dropped), (1, 1));
    }

    // 쌓인 repo 줄과 같은 폴더의 줄은 끝이 달라도 버리고, 처음 것을 둡니다.
    #[test]
    fn a_repeated_folder_is_dropped() {
        let r = repo("/srv/demo/demo-blog");
        let mut again = repo("/srv/demo/demo-blog");
        again.st = "norepo".to_string();
        let got = lines_of(&[r.body(), again.body(), repo("/srv/demo/demo-shop").body()]);
        assert_eq!(got.repos.len(), 2);
        assert_eq!(got.repos[0].state, RepoState::Read);
        assert_eq!(got.repos[1].folder, b"/srv/demo/demo-shop");
        assert_eq!((got.repo_count, got.dropped), (2, 1));
    }

    // 이름과 repo의 폴더가 빈 값이나 "-"면 줄을 버립니다. ctr의 폴더는 빈 값과 "-"를 받습니다.
    #[test]
    fn an_empty_or_over_limit_name_or_folder_is_dropped() {
        for nm in ["", "-"] {
            let mut c = ctr(1, "/demo-a");
            c.nm = nm.to_string();
            assert_dropped(&c.body());
        }
        for wd in ["", "-"] {
            let mut r = repo("/srv/demo/demo-blog");
            r.wd = wd.to_string();
            assert_dropped(&r.body());
        }
        for (wd, want) in [("", Field::Absent), ("-", Field::Over)] {
            let mut c = ctr(1, "/demo-a");
            c.wd = wd.to_string();
            let got = lines_of(&[c.body()]);
            assert_eq!(got.ctrs[0].folder, want, "{wd:?}");
            assert_eq!(got.dropped, 0, "{wd:?}");
        }
    }

    // 수는 아스키 숫자만이고 그 타입에 들어야 합니다. 종료 코드만 맨 앞의 "-" 하나를 더 받습니다.
    #[test]
    fn counts_must_be_plain_numbers() {
        for rc in ["-1", "+1", "4294967296", "1e+06", ""] {
            let mut c = ctr(1, "/demo-a");
            c.rc = rc.to_string();
            assert_dropped(&c.body());
        }
        for ec in ["+1", "1.0", "9223372036854775808", "-", "--1", ""] {
            let mut c = ctr(1, "/demo-a");
            c.ec = ec.to_string();
            assert_dropped(&c.body());
        }
        for body in [
            "dend st=ok c=x r=0",
            "dend st=ok c=+1 r=0",
            "dend st=ok c=0 r=-1",
        ] {
            assert_dropped(body);
        }
        for (rc, want) in [("4294967295", 4294967295), ("0005", 5)] {
            let mut c = ctr(1, "/demo-a");
            c.rc = rc.to_string();
            assert_eq!(lines_of(&[c.body()]).ctrs[0].restarts, want, "{rc}");
        }
        for (ec, want) in [("-1", -1), ("-9223372036854775808", i64::MIN), ("137", 137)] {
            let mut c = ctr(1, "/demo-a");
            c.ec = ec.to_string();
            assert_eq!(lines_of(&[c.body()]).ctrs[0].exit_code, want, "{ec}");
        }
    }

    // repo의 끝은 여덟 낱말 가운데 하나여야 하고, 그 밖의 낱말은 줄을 버립니다.
    #[test]
    fn a_repo_state_is_one_of_eight_words() {
        for (st, want) in [
            ("ok", RepoState::Read),
            ("norepo", RepoState::NotRepo),
            ("nodir", RepoState::NoDir),
            ("nogit", RepoState::NoGit),
            ("unsafe", RepoState::Unsafe),
            ("fail", RepoState::Failed),
            ("timeout", RepoState::Timeout),
            ("skip", RepoState::Skipped),
        ] {
            let mut r = repo("/srv/demo/demo-blog");
            r.st = st.to_string();
            assert_eq!(lines_of(&[r.body()]).repos[0].state, want, "{st}");
        }
        for st in ["", "OK", "skipped", "later"] {
            let mut r = repo("/srv/demo/demo-blog");
            r.st = st.to_string();
            assert_dropped(&r.body());
        }
    }

    // 끝 커밋은 빈 값이거나 소문자 16진 40자나 64자여야 합니다.
    #[test]
    fn a_head_is_empty_or_40_or_64_hex() {
        for (hd, want) in [
            (String::new(), None),
            ("a".repeat(40), Some("a".repeat(40))),
            ("b".repeat(64), Some("b".repeat(64))),
        ] {
            let mut r = repo("/srv/demo/demo-blog");
            r.hd = hd.clone();
            assert_eq!(lines_of(&[r.body()]).repos[0].head, want, "{hd}");
        }
        for hd in [
            "a".repeat(39),
            "a".repeat(41),
            "a".repeat(63),
            "a".repeat(65),
            "A".repeat(40),
            "g".repeat(40),
        ] {
            let mut r = repo("/srv/demo/demo-blog");
            r.hd = hd;
            assert_dropped(&r.body());
        }
    }

    // sub와 cr은 0이나 1뿐이고, 원격의 열쇠에는 "-"가 오지 않습니다.
    #[test]
    fn flags_are_0_or_1_and_a_dash_key_is_dropped() {
        for sub in ["2", ""] {
            let mut r = repo("/srv/demo/demo-blog");
            r.sub = sub.to_string();
            assert_dropped(&r.body());
        }
        for cr in ["", "01"] {
            let mut r = repo("/srv/demo/demo-blog");
            r.cr = cr.to_string();
            assert_dropped(&r.body());
        }
        let mut r = repo("/srv/demo/demo-blog");
        r.rk = "-".to_string();
        assert_dropped(&r.body());

        let mut r = repo("/srv/demo/demo-blog");
        r.sub = "1".to_string();
        assert!(lines_of(&[r.body()]).repos[0].sub);
        let mut r = repo("/srv/demo/demo-blog");
        r.cr = "1".to_string();
        assert!(lines_of(&[r.body()]).repos[0].had_credentials);
        let mut r = repo("/srv/demo/demo-blog");
        r.rk = String::new();
        assert_eq!(lines_of(&[r.body()]).repos[0].remote, Field::Absent);
        let mut r = repo("/srv/demo/demo-blog");
        r.rk = "?".to_string();
        assert_eq!(lines_of(&[r.body()]).repos[0].remote, Field::Unreduced);
    }

    // 끝 기록은 처음 받은 바른 것 하나이고 둘째는 버립니다. 깨진 끝 기록은 자리를 차지하지 않습니다.
    #[test]
    fn a_second_end_record_is_dropped() {
        let got = lines_of(&[dend("ok", 0, 0), dend("fail", 0, 0)]);
        assert_eq!(
            got.end,
            Some(DendLine {
                word: DendWord::Ok,
                ctrs: 0,
                repos: 0
            })
        );
        assert_eq!(got.dropped, 1);
        let got = lines_of(&["dend st=ok c=x r=0".to_string(), dend("fail", 0, 0)]);
        assert_eq!(
            got.end,
            Some(DendLine {
                word: DendWord::Fail,
                ctrs: 0,
                repos: 0
            })
        );
        assert_eq!(got.dropped, 1);
    }

    // 모르는 키는 지나쳐, 덧붙인 줄도 본디 줄과 같게 받습니다.
    #[test]
    fn an_unknown_key_is_passed_over() {
        let c = ctr(1, "/demo-a").body();
        let r = repo("/srv/demo/demo-blog").body();
        let d = dend("ok", 0, 0);
        for (plain, more) in [
            (&c, format!("{c} zz=1")),
            (&r, format!("{r} later=")),
            (&d, format!("{d} x=y")),
        ] {
            let got = lines_of(std::slice::from_ref(&more));
            assert_eq!(got, lines_of(std::slice::from_ref(plain)), "{more}");
            assert_eq!(got.dropped, 0, "{more}");
        }
    }

    // 끝 기록의 모르는 낱말은 줄을 버리지 않고 Unknown으로 둡니다.
    #[test]
    fn an_unknown_end_word_is_kept_as_unknown() {
        for (word, want) in [
            ("ok", DendWord::Ok),
            ("nopath", DendWord::NoPath),
            ("nodocker", DendWord::NoDocker),
            ("noperm", DendWord::NoPerm),
            ("nodaemon", DendWord::NoDaemon),
            ("fail", DendWord::Fail),
            ("timeout", DendWord::Timeout),
            ("toomany", DendWord::TooMany),
            ("later", DendWord::Unknown),
            ("OK", DendWord::Unknown),
            ("", DendWord::Unknown),
        ] {
            let got = lines_of(&[dend(word, 0, 0)]);
            assert_eq!(
                got.end,
                Some(DendLine {
                    word: want,
                    ctrs: 0,
                    repos: 0
                }),
                "{word:?}"
            );
            assert_eq!(got.dropped, 0, "{word:?}");
        }
    }

    // 윗값을 넘은 줄은 쌓지 않고 받은 수에만 셉니다. 쌓인 줄과 같은 id는 버린 줄입니다.
    #[test]
    fn lines_over_the_limit_are_counted_but_not_kept() {
        let mut bodies: Vec<String> = (0..=200)
            .map(|n| ctr(n, &format!("/demo-web-{n}")).body())
            .collect();
        bodies.push(ctr(0, "/demo-web-again").body());
        bodies.extend((0..=64).map(|n| repo(&format!("/srv/demo/demo-{n}")).body()));
        let got = lines_of(&bodies);
        assert_eq!(got.ctrs.len(), 200);
        assert_eq!(got.ctrs[199].id, format!("{:064x}", 199));
        assert_eq!(got.ctr_count, 201);
        assert_eq!(got.repos.len(), 64);
        assert_eq!(got.repo_count, 65);
        assert_eq!(got.dropped, 1);
    }

    // 폴더 기록의 끝 가운데 뚜렷한 것은 셋(ok, norepo, nodir)뿐입니다. 나머지 다섯은 이번에 읽지 못한 것입니다.
    #[test]
    fn only_three_folder_ends_are_definite() {
        let table = [
            (RepoState::Read, true),
            (RepoState::NotRepo, true),
            (RepoState::NoDir, true),
            (RepoState::NoGit, false),
            (RepoState::Unsafe, false),
            (RepoState::Failed, false),
            (RepoState::Timeout, false),
            (RepoState::Skipped, false),
        ];
        for (state, want) in table {
            assert_eq!(state.definite(), want, "{state:?}");
        }
    }

    // 받은 줄로 걸음의 끝만 정합니다.
    fn state_of(bodies: &[String]) -> DeployState {
        end_state(&lines_of(bodies))
    }

    // 끝 기록의 c와 r이 받은 줄의 수와 맞아야 read입니다. 도중에 끊겨 줄이 빠진 답은 더 적은 목록이 아니라 cut입니다.
    #[test]
    fn counts_must_match_the_end_record() {
        let web = ctr(1, "/demo-blog-web-1").body();
        let db = ctr(2, "/demo-blog-db-1").body();
        let blog = repo("/srv/demo/demo-blog").body();
        let shop = repo("/srv/demo/demo-shop").body();
        let whole = [
            web.clone(),
            db.clone(),
            blog.clone(),
            shop.clone(),
            dend("ok", 2, 2),
        ];
        assert_eq!(state_of(&whole), DeployState::Read);
        let cases = [
            // ctr 한 줄이 빠졌습니다.
            vec![web.clone(), blog.clone(), shop.clone(), dend("ok", 2, 2)],
            // repo 한 줄이 빠졌습니다.
            vec![web.clone(), db.clone(), blog.clone(), dend("ok", 2, 2)],
            // c가 하나 많습니다.
            vec![
                web.clone(),
                db.clone(),
                blog.clone(),
                shop.clone(),
                dend("ok", 3, 2),
            ],
            // r이 하나 적습니다.
            vec![
                web.clone(),
                db.clone(),
                blog.clone(),
                shop.clone(),
                dend("ok", 2, 1),
            ],
            // 끝 기록 앞에서 끊겼습니다.
            vec![web, db, blog, shop],
        ];
        for bodies in cases {
            assert_eq!(state_of(&bodies), DeployState::Cut, "{bodies:?}");
        }
    }

    // 끝 기록의 낱말마다 제 끝이 되고, 모르는 낱말과 끝 기록이 없는 답은 cut입니다.
    #[test]
    fn each_end_word_maps_to_its_state() {
        for (word, want) in [
            ("nopath", DeployState::NoPath),
            ("nodocker", DeployState::NoDocker),
            ("noperm", DeployState::NoPermission),
            ("nodaemon", DeployState::NoDaemon),
            ("fail", DeployState::Failed),
            ("timeout", DeployState::Timeout),
            ("toomany", DeployState::TooMany),
            ("later", DeployState::Cut),
        ] {
            assert_eq!(state_of(&[dend(word, 0, 0)]), want, "{word}");
        }
        let c1 = ctr(1, "/demo-blog-web-1").body();
        assert_eq!(state_of(&[]), DeployState::Cut);
        assert_eq!(state_of(&[dend("ok", 0, 0)]), DeployState::Read);
        assert_eq!(
            state_of(&[c1.clone(), dend("fail", 0, 0)]),
            DeployState::Failed
        );
        assert_eq!(
            state_of(&[c1.clone(), dend("toomany", 0, 0)]),
            DeployState::TooMany
        );
        assert_eq!(state_of(&[c1]), DeployState::Cut);
    }

    // 같은 id, 같은 폴더, 맨 앞 "/"를 뗀 같은 이름이 둘이면 cut이고, 대소문자만 다른 이름은 다른 이름입니다.
    #[test]
    fn a_repeated_id_folder_or_name_is_cut() {
        let blog = repo("/srv/demo/demo-blog").body();
        let cases = [
            (
                vec![
                    ctr(1, "/demo-a").body(),
                    ctr(1, "/demo-b").body(),
                    dend("ok", 1, 0),
                ],
                DeployState::Cut,
            ),
            (vec![blog.clone(), blog, dend("ok", 0, 1)], DeployState::Cut),
            (
                vec![
                    ctr(1, "/demo-web").body(),
                    ctr(2, "/demo-web").body(),
                    dend("ok", 2, 0),
                ],
                DeployState::Cut,
            ),
            (
                vec![
                    ctr(1, "/demo").body(),
                    ctr(2, "demo").body(),
                    dend("ok", 2, 0),
                ],
                DeployState::Cut,
            ),
            (
                vec![
                    ctr(1, "/demo-web").body(),
                    ctr(2, "/demo-Web").body(),
                    dend("ok", 2, 0),
                ],
                DeployState::Read,
            ),
            (
                vec![
                    ctr(1, "/demo-web").body(),
                    ctr(2, "/demo-db").body(),
                    dend("ok", 2, 0),
                ],
                DeployState::Read,
            ),
        ];
        for (bodies, want) in cases {
            assert_eq!(state_of(&bodies), want, "{bodies:?}");
        }
    }

    // 이름 규칙에 어긋난 ctr이 하나라도 있으면 cut이고, 규칙에 맞는 이름은 맨 앞 "/"를 떼고 받습니다.
    #[test]
    fn a_name_outside_the_rule_is_cut() {
        let with_nm = |nm: String| {
            let mut c = ctr(1, "/demo-a");
            c.nm = nm;
            state_of(&[c.body(), dend("ok", 1, 0)])
        };
        for nm in ["", "-"] {
            assert_eq!(with_nm(nm.to_string()), DeployState::Cut, "{nm:?}");
        }
        for name in [
            "/demo/a".to_string(),
            "//demo".to_string(),
            format!("/{}", "a".repeat(129)),
            "/demo\tweb".to_string(),
            "/.demo".to_string(),
            "/-demo".to_string(),
            "/데모".to_string(),
        ] {
            assert_eq!(with_nm(hex(&name)), DeployState::Cut, "{name:?}");
        }
        for name in [
            "/demo-blog-web-1".to_string(),
            "demo-web".to_string(),
            format!("/{}", "a".repeat(128)),
        ] {
            assert_eq!(with_nm(hex(&name)), DeployState::Read, "{name:?}");
        }
        assert_eq!(
            container_name(b"/demo-blog-web-1"),
            Some("demo-blog-web-1".to_string())
        );
        assert_eq!(container_name(b"demo-web"), Some("demo-web".to_string()));
        assert_eq!(
            container_name(format!("/{}", "a".repeat(128)).as_bytes()),
            Some("a".repeat(128))
        );
        assert_eq!(container_name(b"//demo"), None);
        assert_eq!(container_name(b"/"), None);
        assert_eq!(container_name(&[0xff]), None);
    }

    // 받은 ctr이 200개를 넘거나 repo가 64개를 넘으면 끝 기록이 무엇이든 too-many이고, 꼭 윗값까지는 read입니다.
    #[test]
    fn more_than_200_containers_or_64_folders_is_too_many() {
        let ctrs = |count: usize| -> Vec<String> {
            (0..count)
                .map(|n| ctr(n, &format!("/demo-web-{n}")).body())
                .collect()
        };
        let repos = |count: usize| -> Vec<String> {
            (0..count)
                .map(|n| repo(&format!("/srv/demo/demo-{n}")).body())
                .collect()
        };
        let with_end = |mut bodies: Vec<String>, end: String| {
            bodies.push(end);
            bodies
        };
        assert_eq!(
            state_of(&with_end(ctrs(201), dend("ok", 201, 0))),
            DeployState::TooMany
        );
        assert_eq!(
            state_of(&with_end(repos(65), dend("ok", 0, 65))),
            DeployState::TooMany
        );
        assert_eq!(state_of(&ctrs(201)), DeployState::TooMany);
        assert_eq!(
            state_of(&with_end(ctrs(201), dend("fail", 0, 0))),
            DeployState::TooMany
        );
        assert_eq!(
            state_of(&with_end(ctrs(200), dend("ok", 200, 0))),
            DeployState::Read
        );
        assert_eq!(
            state_of(&with_end(repos(64), dend("ok", 0, 64))),
            DeployState::Read
        );
        let mut broken: Vec<String> = (0..201)
            .map(|n| {
                let mut c = ctr(n, &format!("/demo-web-{n}"));
                if n == 7 {
                    c.id = "a".repeat(63);
                }
                c.body()
            })
            .collect();
        broken.push(dend("ok", 201, 0));
        assert_eq!(state_of(&broken), DeployState::Cut);
    }

    // 버린 줄이 하나라도 있으면 끝 기록의 수가 받은 수와 맞아도 cut입니다.
    #[test]
    fn a_dropped_line_is_cut_even_when_the_counts_match() {
        let c1 = ctr(1, "/demo-blog-web-1").body();
        let blog = repo("/srv/demo/demo-blog").body();
        let mut c = ctr(2, "/demo-b");
        c.rc = "x".to_string();
        let mut r = repo("/srv/demo/demo-shop");
        r.st = "later".to_string();
        assert_eq!(
            state_of(&[c1.clone(), c.body(), dend("ok", 1, 0)]),
            DeployState::Cut
        );
        assert_eq!(
            state_of(&[c1.clone(), blog, r.body(), dend("ok", 1, 1)]),
            DeployState::Cut
        );
        assert_eq!(
            state_of(&[c1.clone(), dend("ok", 1, 0), dend("fail", 0, 0)]),
            DeployState::Cut
        );
        assert_eq!(state_of(&[c1, dend("ok", 1, 0)]), DeployState::Read);
    }

    // UTF-8이 아닌 ctr 줄은 종류를 보기 전에 버려져 버린 줄로 세어지지 않지만, 받은 수가 끝 기록과 어긋나 cut이고 목록은 빕니다.
    #[test]
    fn a_line_that_is_not_utf8_leaves_the_counts_short_and_cuts() {
        let first = line(&ctr(1, "/demo-blog-web-1").body()).into_bytes();
        let second = line(&ctr(2, "/demo-blog-db-1").body()).into_bytes();
        let end = line(&dend("ok", 2, 0)).into_bytes();
        let mut broken = second.clone();
        broken.insert(second.len() / 2, 0xff);
        let read_with = |middle: &[u8]| {
            let answer = [first.as_slice(), middle, end.as_slice()].concat();
            interpret_deploy(true, &parse_answer(&answer, NONCE).deploy)
                .expect("물었으면 늘 Some입니다")
        };
        assert_eq!(
            read_with(&broken),
            DeployRead {
                state: DeployState::Cut,
                containers: vec![],
                repos: vec![],
            }
        );
        let whole = read_with(&second);
        assert_eq!(
            (whole.state, whole.containers.len()),
            (DeployState::Read, 2)
        );
    }

    // 줄을 풀어 폴더 기록만 읽은 답으로 옮깁니다.
    fn repos_from(bodies: &[String]) -> Vec<RepoRead> {
        repos_of(&lines_of(bodies))
    }

    // 폴더를 읽는 중에 걸음의 시간이 다 되면 남은 폴더는 skip이고 걸음의 끝은 read입니다. 그 폴더는 뚜렷하지 않습니다.
    // 어느 컨테이너의 폴더도 아닌 기록도 목록에 남고, 목록은 받은 차례입니다.
    #[test]
    fn a_skipped_folder_is_read_but_indefinite() {
        let mut shop_web = ctr(2, "/demo-shop-web-1");
        shop_web.wd = hex("/srv/demo/demo-shop");
        let mut skipped = repo("/srv/demo/demo-shop");
        skipped.st = "skip".to_string();
        skipped.hd = String::new();
        skipped.br = String::new();
        skipped.rk = String::new();
        let lines = lines_of(&[
            ctr(1, "/demo-blog-web-1").body(),
            shop_web.body(),
            repo("/srv/demo/demo-blog").body(),
            skipped.body(),
            repo("/srv/demo/demo-alone").body(),
            dend("ok", 2, 3),
        ]);
        assert_eq!(end_state(&lines), DeployState::Read);
        let repos = repos_of(&lines);
        let dirs: Vec<&str> = repos.iter().map(|read| read.working_dir.as_str()).collect();
        assert_eq!(
            dirs,
            [
                "/srv/demo/demo-blog",
                "/srv/demo/demo-shop",
                "/srv/demo/demo-alone"
            ]
        );
        assert_eq!(repos[0].state, RepoState::Read);
        let skip = &repos[1];
        assert_eq!(skip.state, RepoState::Skipped);
        assert!(!skip.state.definite());
        assert_eq!(skip.remote, SeenRemote::Unreadable);
        assert_eq!((&skip.head, &skip.branch), (&None, &None));
        assert_eq!(
            repos[2].remote,
            SeenRemote::Key("example.com demo/demo-blog".to_string())
        );
    }

    // 원격은 끝이 ok일 때만 받은 열쇠이고, 뚜렷한 다른 끝은 없음, 뚜렷하지 않은 끝은 읽지 못함입니다.
    #[test]
    fn an_indefinite_folder_has_an_unreadable_remote() {
        for (st, want) in [
            (
                "ok",
                SeenRemote::Key("example.com demo/demo-blog".to_string()),
            ),
            ("norepo", SeenRemote::None),
            ("nodir", SeenRemote::None),
            ("nogit", SeenRemote::Unreadable),
            ("unsafe", SeenRemote::Unreadable),
            ("fail", SeenRemote::Unreadable),
            ("timeout", SeenRemote::Unreadable),
            ("skip", SeenRemote::Unreadable),
        ] {
            let mut r = repo("/srv/demo/demo-blog");
            r.st = st.to_string();
            let repos = repos_from(&[r.body()]);
            assert_eq!(repos.len(), 1, "{st}");
            assert_eq!(repos[0].remote, want, "{st}");
        }
    }

    // 끝이 ok가 아닌 폴더는 cr=1과 sub=1이 와도 거짓이고 커밋과 가지가 없습니다.
    #[test]
    fn credentials_flag_is_read_only_when_the_folder_was_read() {
        let mut r = repo("/srv/demo/demo-blog");
        r.st = "fail".to_string();
        r.cr = "1".to_string();
        r.sub = "1".to_string();
        let repos = repos_from(&[r.body()]);
        assert_eq!(repos.len(), 1);
        let read = &repos[0];
        assert_eq!(read.state, RepoState::Failed);
        assert!(!read.had_credentials);
        assert!(!read.sub);
        assert_eq!(read.head, None);
        assert_eq!(read.branch, None);
        assert_eq!(read.working_dir, "/srv/demo/demo-blog");

        r.st = "ok".to_string();
        let repos = repos_from(&[r.body()]);
        assert_eq!(repos.len(), 1);
        let read = &repos[0];
        assert!(read.had_credentials);
        assert!(read.sub);
        assert_eq!(read.head, Some("a".repeat(40)));
        assert_eq!(read.branch, Some("main".to_string()));
    }

    // 받는 글자 밖이거나 255바이트를 넘거나 "-"로 온 가지는 값만 없고 끝, 커밋, 원격은 그대로입니다.
    #[test]
    fn a_branch_outside_the_allowed_characters_is_none() {
        let mut refused: Vec<String> = ["<b>", "$(id)", "demo\u{202e}main", "a@b", "가지"]
            .iter()
            .map(|branch| hex(branch))
            .collect();
        refused.push(hex(&"a".repeat(256)));
        refused.push("-".to_string());
        for br in refused {
            let mut r = repo("/srv/demo/demo-blog");
            r.br = br.clone();
            let repos = repos_from(&[r.body()]);
            assert_eq!(repos.len(), 1, "{br}");
            let read = &repos[0];
            assert_eq!(read.branch, None, "{br}");
            assert_eq!(read.state, RepoState::Read, "{br}");
            assert_eq!(read.head, Some("a".repeat(40)), "{br}");
            assert_eq!(
                read.remote,
                SeenRemote::Key("example.com demo/demo-blog".to_string()),
                "{br}"
            );
        }
        for branch in [
            "main".to_string(),
            "heads/main".to_string(),
            "origin/main".to_string(),
            "release/1.2_x-y".to_string(),
            "a".repeat(255),
        ] {
            let mut r = repo("/srv/demo/demo-blog");
            r.br = hex(&branch);
            let repos = repos_from(&[r.body()]);
            assert_eq!(repos.len(), 1, "{branch}");
            assert_eq!(repos[0].branch, Some(branch.to_string()), "{branch}");
        }
    }

    // 빈 값으로 온 커밋, 가지, 원격은 없는 값이고 끝은 그대로 Read입니다.
    #[test]
    fn an_empty_head_branch_or_remote_is_none() {
        let mut r = repo("/srv/demo/demo-blog");
        r.hd = String::new();
        r.br = String::new();
        r.rk = String::new();
        let repos = repos_from(&[r.body()]);
        assert_eq!(repos.len(), 1);
        let read = &repos[0];
        assert_eq!(read.state, RepoState::Read);
        assert_eq!(read.head, None);
        assert_eq!(read.branch, None);
        assert_eq!(read.remote, SeenRemote::None);

        let repos = repos_from(&[repo("/srv/demo/demo-blog").body()]);
        assert_eq!(repos.len(), 1);
        let read = &repos[0];
        assert_eq!(read.head, Some("a".repeat(40)));
        assert_eq!(read.branch, Some("main".to_string()));
        assert_eq!(
            read.remote,
            SeenRemote::Key("example.com demo/demo-blog".to_string())
        );
    }

    // 줄이지 못한 주소와 parse_key를 지나지 못한 열쇠는 읽지 못한 원격이고, 지난 열쇠는 받은 글 그대로입니다.
    #[test]
    fn an_unreduced_remote_is_unreadable() {
        for rk in [
            "?".to_string(),
            hex("example.com demo"),
            hex("https://example.com/demo/demo-blog"),
            hex("example.com demo/../x"),
        ] {
            let mut r = repo("/srv/demo/demo-blog");
            r.rk = rk.clone();
            let repos = repos_from(&[r.body()]);
            assert_eq!(repos.len(), 1, "{rk}");
            assert_eq!(repos[0].remote, SeenRemote::Unreadable, "{rk}");
        }
        let mut r = repo("/srv/demo/demo-blog");
        r.rk = hex("Example.COM Demo/Demo-Blog");
        let repos = repos_from(&[r.body()]);
        assert_eq!(repos.len(), 1);
        assert_eq!(
            repos[0].remote,
            SeenRemote::Key("Example.COM Demo/Demo-Blog".to_string())
        );
    }

    // UTF-8이 아닌 바이트가 든 원격의 열쇠와 소스 라벨은 읽지 못한 값입니다. 소스 라벨은 partial이 아닙니다.
    #[test]
    fn a_key_that_is_not_utf8_is_unreadable() {
        let not_utf8 = format!("{}ff", hex("example.com demo/demo-blog"));
        let mut r = repo("/srv/demo/demo-blog");
        r.rk = not_utf8.clone();
        let repos = repos_from(&[r.body()]);
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].remote, SeenRemote::Unreadable);
        let base = one_container(&ctr(1, "/demo-blog-web-1"));
        let mut c = ctr(1, "/demo-blog-web-1");
        c.so = not_utf8;
        assert_eq!(
            one_container(&c),
            ContainerRead {
                source: SeenRemote::Unreadable,
                ..base
            }
        );
    }

    // 아래 폴더의 표시와 64자 커밋(sha256 저장소)은 받은 그대로 읽습니다.
    #[test]
    fn a_sub_folder_and_a_sha256_head_are_read_as_sent() {
        let mut r = repo("/srv/demo/demo-blog");
        r.sub = "1".to_string();
        r.hd = "b".repeat(64);
        let repos = repos_from(&[r.body()]);
        assert_eq!(repos.len(), 1);
        let read = &repos[0];
        assert!(read.sub);
        assert_eq!(read.head, Some("b".repeat(64)));
        assert_eq!(read.state, RepoState::Read);
    }

    // 받는 글자 밖이거나 clean_path에 걸리거나 절대 경로가 아닌 폴더의 기록은 목록에 넣지 않습니다.
    #[test]
    fn a_folder_outside_the_allowed_characters_is_left_out() {
        for folder in [
            "/srv/demo/demo\u{ad}blog",
            "/srv/demo/demo\u{e0020}blog",
            "/srv/demo/demo blog",
            "/srv/demo/x://y",
            "/srv/demo/demo@blog",
            "/srv/demo/데모",
            "/srv/demo/demo\nblog",
            "srv/demo/demo-blog",
            "demo-blog",
        ] {
            let repos = repos_from(&[repo("/srv/demo/demo-blog").body(), repo(folder).body()]);
            assert_eq!(repos.len(), 1, "{folder:?}");
            assert_eq!(repos[0].working_dir, "/srv/demo/demo-blog", "{folder:?}");
        }
    }

    // 물은 장비의 답으로 읽습니다. 물었으면 늘 Some입니다.
    fn read_of(bodies: &[String]) -> DeployRead {
        interpret_deploy(true, &lines_of(bodies)).expect("물었으면 늘 Some입니다")
    }

    // 컨테이너 하나와 기본 폴더(/srv/demo/demo-blog)의 기록 하나로 된 답을 읽어 그 컨테이너를 꺼냅니다.
    fn one_container(c: &Ctr) -> ContainerRead {
        let read = read_of(&[
            c.body(),
            repo("/srv/demo/demo-blog").body(),
            dend("ok", 1, 1),
        ]);
        assert_eq!(read.state, DeployState::Read, "{}", c.body());
        assert_eq!(read.containers.len(), 1, "{}", c.body());
        read.containers[0].clone()
    }

    // 읽은 답 안의 모든 글입니다.
    fn texts_of(read: &DeployRead) -> Vec<String> {
        let mut texts = Vec::new();
        for c in &read.containers {
            texts.push(c.name.clone());
            let values = [
                &c.image,
                &c.compose_project,
                &c.compose_service,
                &c.working_dir,
                &c.revision,
            ];
            texts.extend(values.into_iter().flatten().cloned());
            if let SeenRemote::Key(key) = &c.source {
                texts.push(key.clone());
            }
        }
        for r in &read.repos {
            texts.push(r.working_dir.clone());
            texts.extend([&r.head, &r.branch].into_iter().flatten().cloned());
            if let SeenRemote::Key(key) = &r.remote {
                texts.push(key.clone());
            }
        }
        texts
    }

    // 답을 어느 바이트에서 잘라도 더 짧은 read가 되지 않습니다. dend 줄이 줄바꿈까지 온 뒤에만 read이고 그때는 셋과 둘이 모두 있습니다.
    #[test]
    fn an_answer_cut_at_any_byte_is_never_a_shorter_read() {
        let mut shop = ctr(3, "/demo-shop-web-1");
        shop.wd = hex("/srv/demo/demo-shop");
        let hello = format!(
            "hello v=1 ok=1 lim=perl os={} home={} realhome={} shell={}",
            hex("Linux"),
            hex("/opt/demo-home"),
            hex("/opt/demo-home"),
            hex("/bin/sh"),
        );
        let bodies = [
            hello,
            "path src=interactive i=ok".to_string(),
            ctr(1, "/demo-blog-web-1").body(),
            ctr(2, "/demo-blog-db-1").body(),
            shop.body(),
            repo("/srv/demo/demo-blog").body(),
            repo("/srv/demo/demo-shop").body(),
            dend("ok", 3, 2),
        ];
        let head: String = bodies.iter().map(|body| line(body.as_str())).collect();
        let full = head.clone() + &line("end n=0");
        for cut in 0..=full.len() {
            let lines = parse_answer(&full.as_bytes()[..cut], NONCE).deploy;
            let got = interpret_deploy(true, &lines).expect("물었으면 늘 Some입니다");
            let want = if cut >= head.len() {
                (DeployState::Read, 3, 2)
            } else {
                (DeployState::Cut, 0, 0)
            };
            assert_eq!(
                (got.state, got.containers.len(), got.repos.len()),
                want,
                "{cut}바이트에서 끊음"
            );
        }
    }

    // 끝 기록만 온 답은 목록 둘이 빈 read(뚜렷한 0개)이고, 기록이 하나도 없거나 프로그램 쪽 줄만 온 답은 cut입니다.
    #[test]
    fn zero_containers_is_read_only_with_the_end_record() {
        let cases = [
            (vec![dend("ok", 0, 0)], DeployState::Read),
            (vec![], DeployState::Cut),
            (
                vec!["path src=interactive i=ok".to_string()],
                DeployState::Cut,
            ),
        ];
        for (n, (bodies, state)) in cases.into_iter().enumerate() {
            let want = DeployRead {
                state,
                containers: vec![],
                repos: vec![],
            };
            assert_eq!(read_of(&bodies), want, "{n}번째 답");
        }
    }

    // 묻지 않았으면 줄이 와 있어도 보지 않고 None이며, 물었으면 기록이 하나도 없어도 Some(cut)입니다.
    #[test]
    fn not_asked_is_none_and_asked_is_always_some() {
        let c = ctr(1, "/demo-blog-web-1").body();
        let r = repo("/srv/demo/demo-blog").body();
        let full = lines_of(&[c, r, dend("ok", 1, 1)]);
        assert_eq!(interpret_deploy(false, &full), None);
        assert_eq!(interpret_deploy(false, &DeployLines::default()), None);
        assert_eq!(
            interpret_deploy(true, &full).map(|read| (
                read.state,
                read.containers.len(),
                read.repos.len()
            )),
            Some((DeployState::Read, 1, 1))
        );
        assert_eq!(
            interpret_deploy(true, &DeployLines::default()),
            Some(DeployRead {
                state: DeployState::Cut,
                containers: vec![],
                repos: vec![],
            })
        );
    }

    // 끝이 read가 아니면 받은 줄이 있어도 컨테이너와 폴더의 목록을 비워 넘깁니다.
    #[test]
    fn anything_but_read_hands_over_empty_lists() {
        let c = ctr(1, "/demo-blog-web-1").body();
        let r = repo("/srv/demo/demo-blog").body();
        let mut ctrs: Vec<String> = (0..201)
            .map(|n| ctr(n, &format!("/demo-web-{n}")).body())
            .collect();
        ctrs.push(r.clone());
        ctrs.push(dend("ok", 201, 1));
        let cases = [
            (
                vec![c.clone(), r.clone(), dend("fail", 0, 0)],
                DeployState::Failed,
            ),
            (
                vec![c.clone(), r.clone(), dend("toomany", 0, 0)],
                DeployState::TooMany,
            ),
            (vec![c.clone(), r.clone()], DeployState::Cut),
            (
                vec![c.clone(), r.clone(), dend("ok", 2, 1)],
                DeployState::Cut,
            ),
            (ctrs, DeployState::TooMany),
        ];
        for (n, (bodies, state)) in cases.into_iter().enumerate() {
            let want = DeployRead {
                state,
                containers: vec![],
                repos: vec![],
            };
            assert_eq!(read_of(&bodies), want, "{n}번째 답");
        }
        let read = read_of(&[c, r, dend("ok", 1, 1)]);
        assert_eq!(read.state, DeployState::Read);
        assert_eq!((read.containers.len(), read.repos.len()), (1, 1));
    }

    // 잇기에 쓰는 값(이미지, 묶음 이름, 폴더)이 받는 글자나 길이에 걸리거나 "-"로 오면 없는 값이고 partial입니다. 서비스는 없는 값이되 partial이 아닙니다.
    #[test]
    fn filtered_values_are_none_and_mark_partial() {
        let base = one_container(&ctr(1, "/demo-blog-web-1"));
        assert_eq!(
            base,
            ContainerRead {
                name: "demo-blog-web-1".to_string(),
                image: Some("ghcr.io/demo/demo-blog:latest".to_string()),
                status: ContainerStatus::Running,
                health: ContainerHealth::Healthy,
                restarts: 0,
                exit_code: 0,
                compose_project: Some("demo-blog".to_string()),
                compose_service: Some("web".to_string()),
                working_dir: Some("/srv/demo/demo-blog".to_string()),
                revision: Some("a".repeat(40)),
                source: SeenRemote::Key("example.com demo/demo-blog".to_string()),
                partial: false,
            }
        );
        let long_image = format!("ghcr.io/demo/{}", "a".repeat(500));
        let fit_image = format!("ghcr.io/demo/{}", "a".repeat(499));
        let digest = format!("ghcr.io/demo/demo-blog@sha256:{}", "a".repeat(64));
        let name_128 = "a".repeat(128);
        // (칸, 선 위의 값, 기대하는 값, partial)
        let cases = [
            ("im", hex("ghcr.io/demo/demo blog:1"), None, true),
            ("im", hex(&long_image), None, true),
            ("im", "-".to_string(), None, true),
            ("im", hex(&fit_image), Some(fit_image.as_str()), false),
            ("im", hex(&digest), Some(digest.as_str()), false),
            ("pj", hex("demo blog"), None, true),
            ("pj", hex("demo/blog"), None, true),
            ("pj", hex(&"a".repeat(129)), None, true),
            ("pj", "-".to_string(), None, true),
            ("pj", hex(&name_128), Some(name_128.as_str()), false),
            ("sv", hex("web 1"), None, false),
            ("sv", hex(&"a".repeat(129)), None, false),
            ("sv", "-".to_string(), None, false),
            ("wd", "-".to_string(), None, true),
        ];
        for (key, value, want, partial) in cases {
            let mut c = ctr(1, "/demo-blog-web-1");
            match key {
                "im" => c.im = value.clone(),
                "pj" => c.pj = value.clone(),
                "sv" => c.sv = value.clone(),
                _ => c.wd = value.clone(),
            }
            let got = one_container(&c);
            let want = want.map(str::to_string);
            let expected = match key {
                "im" => ContainerRead {
                    image: want,
                    partial,
                    ..base.clone()
                },
                "pj" => ContainerRead {
                    compose_project: want,
                    partial,
                    ..base.clone()
                },
                "sv" => ContainerRead {
                    compose_service: want,
                    partial,
                    ..base.clone()
                },
                _ => ContainerRead {
                    working_dir: want,
                    partial,
                    ..base.clone()
                },
            };
            assert_eq!(got, expected, "{key}={value}");
        }
    }

    // 라벨이 처음부터 없는(빈 값인) 컨테이너는 값이 모두 없고 health는 none이며 partial이 아닙니다.
    #[test]
    fn a_container_without_labels_is_not_partial() {
        let mut c = ctr(1, "/demo-blog-web-1");
        c.im = String::new();
        c.hl = String::new();
        c.pj = String::new();
        c.sv = String::new();
        c.wd = String::new();
        c.rv = String::new();
        c.so = String::new();
        let read = read_of(&[c.body(), dend("ok", 1, 0)]);
        assert_eq!(read.state, DeployState::Read);
        assert!(read.repos.is_empty());
        assert_eq!(
            read.containers,
            vec![ContainerRead {
                name: "demo-blog-web-1".to_string(),
                image: None,
                status: ContainerStatus::Running,
                health: ContainerHealth::None,
                restarts: 0,
                exit_code: 0,
                compose_project: None,
                compose_service: None,
                working_dir: None,
                revision: None,
                source: SeenRemote::None,
                partial: false,
            }]
        );
    }

    // 소스 라벨은 "-"(윗값을 넘음)일 때만 partial이고, "?"와 parse_key를 지나지 못한 글은 읽지 못한 값일 뿐입니다.
    #[test]
    fn a_source_label_is_partial_only_when_over_the_limit() {
        let base = one_container(&ctr(1, "/demo-blog-web-1"));
        let cases = [
            ("-".to_string(), SeenRemote::Unreadable, true),
            ("?".to_string(), SeenRemote::Unreadable, false),
            (hex("example.com demo"), SeenRemote::Unreadable, false),
            (
                hex("Example.COM Demo/Demo-Blog"),
                SeenRemote::Key("Example.COM Demo/Demo-Blog".to_string()),
                false,
            ),
            (String::new(), SeenRemote::None, false),
        ];
        for (so, source, partial) in cases {
            let mut c = ctr(1, "/demo-blog-web-1");
            c.so = so.clone();
            let expected = ContainerRead {
                source,
                partial,
                ..base.clone()
            };
            assert_eq!(one_container(&c), expected, "so={so}");
        }
    }

    // 커밋 꼴이 아닌 커밋 라벨은 없는 값이되 partial이 아니고, 커밋 꼴인 라벨은 소문자로 받습니다.
    #[test]
    fn a_commit_label_that_is_not_commit_like_is_none() {
        let base = one_container(&ctr(1, "/demo-blog-web-1"));
        let cases = [
            (hex("1234567"), None),
            (hex("main"), None),
            (hex("v1.2.3"), None),
            (hex(&"g".repeat(40)), None),
            ("-".to_string(), None),
            (hex(&"A".repeat(40)), Some("a".repeat(40))),
            (hex("ABCDEF1"), Some("abcdef1".to_string())),
            (hex(&"b".repeat(64)), Some("b".repeat(64))),
        ];
        for (rv, revision) in cases {
            let mut c = ctr(1, "/demo-blog-web-1");
            c.rv = rv.clone();
            let expected = ContainerRead {
                revision,
                ..base.clone()
            };
            assert_eq!(one_container(&c), expected, "rv={rv}");
        }
    }

    // 상태와 health는 아는 낱말만 제 변형이고 대소문자가 다르거나 모르는 낱말, "-"는 other입니다. 빈 health는 none입니다.
    #[test]
    fn status_and_health_outside_the_known_words_are_other() {
        let base = one_container(&ctr(1, "/demo-blog-web-1"));
        let mut statuses: Vec<(String, ContainerStatus)> = [
            ("created", ContainerStatus::Created),
            ("running", ContainerStatus::Running),
            ("paused", ContainerStatus::Paused),
            ("restarting", ContainerStatus::Restarting),
            ("removing", ContainerStatus::Removing),
            ("exited", ContainerStatus::Exited),
            ("dead", ContainerStatus::Dead),
            ("Running", ContainerStatus::Other),
            ("up", ContainerStatus::Other),
        ]
        .into_iter()
        .map(|(word, status)| (hex(word), status))
        .collect();
        statuses.push((String::new(), ContainerStatus::Other));
        statuses.push(("-".to_string(), ContainerStatus::Other));
        for (st, status) in statuses {
            let mut c = ctr(1, "/demo-blog-web-1");
            c.st = st.clone();
            let expected = ContainerRead {
                status,
                ..base.clone()
            };
            assert_eq!(one_container(&c), expected, "st={st}");
        }
        let mut healths: Vec<(String, ContainerHealth)> = [
            ("none", ContainerHealth::None),
            ("starting", ContainerHealth::Starting),
            ("healthy", ContainerHealth::Healthy),
            ("unhealthy", ContainerHealth::Unhealthy),
            ("Healthy", ContainerHealth::Other),
            ("sick", ContainerHealth::Other),
        ]
        .into_iter()
        .map(|(word, health)| (hex(word), health))
        .collect();
        healths.push((String::new(), ContainerHealth::None));
        healths.push(("-".to_string(), ContainerHealth::Other));
        for (hl, health) in healths {
            let mut c = ctr(1, "/demo-blog-web-1");
            c.hl = hl.clone();
            let expected = ContainerRead {
                health,
                ..base.clone()
            };
            assert_eq!(one_container(&c), expected, "hl={hl}");
        }
    }

    // 다시 시작한 수는 u32, 종료 코드는 i64로 끝 값까지 그대로 읽습니다.
    #[test]
    fn restarts_and_exit_code_keep_their_numbers() {
        let base = one_container(&ctr(1, "/demo-blog-web-1"));
        let cases = [
            ("4294967295", "-1", 4294967295, -1),
            ("3", "137", 3, 137),
            ("0", "-9223372036854775808", 0, i64::MIN),
        ];
        for (rc, ec, restarts, exit_code) in cases {
            let mut c = ctr(1, "/demo-blog-web-1");
            c.rc = rc.to_string();
            c.ec = ec.to_string();
            let expected = ContainerRead {
                restarts,
                exit_code,
                ..base.clone()
            };
            assert_eq!(one_container(&c), expected, "rc={rc} ec={ec}");
        }
    }

    // 폴더 값은 바른데 그 폴더의 기록이 목록에 없으면 폴더는 그대로 두고 partial입니다.
    #[test]
    fn a_folder_without_its_record_is_partial() {
        let read = read_of(&[ctr(1, "/demo-blog-web-1").body(), dend("ok", 1, 0)]);
        assert_eq!(read.state, DeployState::Read);
        assert!(read.repos.is_empty());
        assert_eq!(read.containers.len(), 1);
        assert_eq!(
            read.containers[0].working_dir,
            Some("/srv/demo/demo-blog".to_string())
        );
        assert!(read.containers[0].partial);
        assert!(!one_container(&ctr(1, "/demo-blog-web-1")).partial);
    }

    // 한 폴더를 쓰는 컨테이너 둘은 폴더 기록 하나를 함께 가리키고 둘 다 partial이 아닙니다.
    #[test]
    fn containers_sharing_a_folder_share_one_record() {
        let read = read_of(&[
            ctr(1, "/demo-blog-web-1").body(),
            ctr(2, "/demo-blog-db-1").body(),
            repo("/srv/demo/demo-blog").body(),
            dend("ok", 2, 1),
        ]);
        assert_eq!(read.repos.len(), 1);
        assert_eq!(read.containers.len(), 2);
        for c in &read.containers {
            assert_eq!(
                c.working_dir,
                Some(read.repos[0].working_dir.clone()),
                "{}",
                c.name
            );
            assert!(!c.partial, "{}", c.name);
        }
    }

    // 받는 글자 밖이거나 절대 경로가 아닌 폴더는 컨테이너에서도 없는 값이고 partial이며, 그 글은 읽은 답 어디에도 남지 않습니다.
    #[test]
    fn a_container_of_a_left_out_folder_has_no_folder_and_is_partial() {
        let cases = [
            ("/srv/demo/demo\u{ad}blog", "ok", "\u{ad}"),
            ("/srv/demo/demo\u{e0020}blog", "ok", "\u{e0020}"),
            ("/srv/demo/demo blog", "ok", "/srv/demo/demo blog"),
            ("/srv/demo/x://y", "ok", "://"),
            ("/srv/demo/demo@blog", "ok", "@"),
            ("/srv/demo/데모", "ok", "데모"),
            ("/srv/demo/demo\nblog", "ok", "\n"),
            ("srv/demo/demo-shop", "fail", "srv/demo/demo-shop"),
            ("demo-shop", "fail", "demo-shop"),
        ];
        for (folder, end, needle) in cases {
            let mut c = ctr(1, "/demo-blog-web-1");
            c.wd = hex(folder);
            let mut r = repo(folder);
            if end == "fail" {
                r.st = "fail".to_string();
                r.hd = String::new();
                r.br = String::new();
                r.rk = String::new();
            }
            let read = read_of(&[c.body(), r.body(), dend("ok", 1, 1)]);
            assert_eq!(read.state, DeployState::Read, "{folder:?}");
            assert!(read.repos.is_empty(), "{folder:?}");
            assert_eq!(read.containers.len(), 1, "{folder:?}");
            assert_eq!(read.containers[0].working_dir, None, "{folder:?}");
            assert!(read.containers[0].partial, "{folder:?}");
            let texts = texts_of(&read);
            assert!(texts.iter().all(|t| !t.contains(needle)), "{folder:?}");
            assert!(texts.iter().any(|t| t == "demo-blog-web-1"), "{folder:?}");
        }
    }
}
