//! 올리기의 줄과 까닭의 글, 종료 코드입니다(설계 6.11). 아무것도 찍지 않고 값으로 돌려줍니다.

use std::fmt::Display;

use chrono::{DateTime, Local, TimeZone, Timelike, Utc};

use crate::opinion::odd_space;
use crate::reach::unsafe_to_show;
use crate::report::DeviceReason;

/// 줄의 갈래: 올림 / 올릴 것 / 올리지 않음 / 하지 못함 / 실패 / 결과를 모름.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Branch {
    Done,
    Planned,
    Skipped,
    Blocked,
    Failed,
    Unknown,
}

/// 올리지 않은 까닭.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    NoNewer {
        waiting: Option<(String, DateTime<Utc>)>,
    },
    Method(&'static str),
    Daemon,
    OtherSource,
    OutsideHome,
    CompanyServer,
    CompanyAlias,
    NoAlias,
    Kind,
    Changed,
    NotifyOnly,
    /// 의견이 손대지 않음이다. 직접 시킨 꼴도 화면의 단추도 거절한다.
    Never,
    /// 지난번에 사람 없이 올리지 못해 72시간 동안 쉰다. `hint`가 참이면(터미널) 지금 하려면 돌릴 명령을 붙인다.
    Resting {
        hint: bool,
    },
    /// 올릴 버전(평소 버전이나 적은 버전)이 악성으로 알려졌다. 그 실행에서는 그 항목에 아무것도 올리지 않는다.
    Malicious,
    // 아래 여섯은 버전을 적어 시킨 꼴(`--to`)에서만 나온다.
    /// 적은 버전이 판 목록에 없거나 `숫자.숫자.숫자` 꼴이 아니다.
    NotListed,
    /// 적은 버전의 나온 때가 앞날이다.
    NotYetOut,
    /// 적은 버전이 깔린 것보다 높지 않다.
    NotHigher,
    /// 적은 버전의 자기 선택 꾸러미(별칭, 조각)가 하나라도 악성으로 알려졌다.
    PieceMalicious,
    /// 적은 버전의 선택 꾸러미가 자기 것이 아니거나 확인할 수 없다.
    NotOwnPieces,
    /// 장비의 npm이 `choose::NPM_FLOOR`보다 낮거나 읽히지 않는다.
    OldNpm,
}

/// 하지 못한 까닭.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    Dates {
        limited: bool,
    },
    NotFound,
    NoVersion,
    Incomparable,
    NoPerl,
    NoPath,
    NoNpm,
    BadValue,
    ChangedAfterRead,
    NoLog,
    NoLock,
    Reread,
    Late,
    /// 이 설치의 시도 기록을 쓸 수 없다(보내지 않았다).
    AttemptsUnwritable,
    /// 이 설치의 시도 기록을 읽을 수 없다(고르지 않았다).
    AttemptsUnread,
    // 아래 둘은 버전을 적어 시킨 꼴(`--to`)에서만 나온다.
    /// 적은 버전이나 그 자기 선택 꾸러미의 악성 여부를 물었는데 읽지 못했다.
    Unverified,
    /// 적은 버전의 자기 선택 꾸러미가 아직 다 올라오지 않았거나 읽지 못했다.
    PiecesNotReady,
}

/// 실패의 까닭.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Code(u16),
    Timeout,
    After(String),
    NoAfter,
}

/// 줄 하나가 말하는 것.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    Done { from: String, to: String },
    Planned { from: String, to: String },
    Skip(Skip),
    Blocked(Blocked),
    Failed { why: Failure, said: Option<String> },
    Unknown,
    Unreachable(DeviceReason),
    Unread(DeviceReason),
    Busy,
}

/// 예외를 따졌는데 열지 않은 까닭. 글은 고정이다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    Unread,
    InstalledMalicious,
    NoFix,
    FixNotClean,
    /// 예외 버전의 선택 꾸러미 때문에 열지 않았다(npm 전역만): 남의 선택 꾸러미가 있거나 그 칸을 읽지 못했거나,
    /// 자기 별칭이나 조각이 아직 올라오지 않았거나(읽지 못한 것, 그 자신에 선택 꾸러미나 기대는 꾸러미가 딸린 것도 같다),
    /// 조각의 이름을 내보낼 수 없다(비공개 이름의 패턴에 걸림, npm 레지스트리의 주소가 기본값이 아님).
    Optional,
    /// 장비의 npm이 `choose::NPM_FLOOR`보다 낮거나 읽히지 않았다(npm 전역만).
    OldNpm,
    Resting,
}

/// 줄의 꼬리로 갈 것. 기본값은 꼬리 없음이다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Note {
    /// 예외로 올렸거나 올릴 것이다.
    pub exception: bool,
    /// 예외를 따졌는데 열지 않은 까닭.
    pub closed: Option<Closed>,
    /// 올릴 버전의 악성 여부를 물었는데 읽지 못했다.
    pub unverified: bool,
    /// 버전을 적어 시켜, 나온 지 72시간이 안 된 것을 올렸거나 올릴 것이다.
    pub named: bool,
}

/// 터미널의 한 줄. `name`이 `None`이면 장비 줄이다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub device: String,
    pub name: Option<String>,
    pub what: What,
    pub note: Note,
}

pub const NONE_ALLOWED: &str = "올려도 됨인 프로그램이 없습니다";

// 쉬는 항목의 괄호 안 글.
const REST_TEXT: &str = "지난번에 올리지 못해 72시간 동안 쉼";

/// 예외로 올린 줄과 올릴 줄의 꼬리.
pub const EXCEPTION_TAIL: &str = "보안 패치라 3일을 기다리지 않음";

/// 악성 여부를 확인하지 못한 채 올리는 줄의 꼬리.
pub const UNVERIFIED_TAIL: &str = "취약점 조회를 읽지 못해 악성 여부는 확인하지 못함";

/// 버전을 적어 시켜 72시간이 안 된 것을 올린 줄과 올릴 줄의 꼬리.
pub const NAMED_TAIL: &str = "버전을 적어 시켜 3일 대기를 적용하지 않음";

pub fn notify_count(n: usize) -> Option<String> {
    (n > 0).then(|| format!("의견이 알리기만인 프로그램 {n}개는 올리지 않았습니다"))
}

/// 설정의 이름을 찍을 때 보이면 안 되는 글자와 0x20이 아닌 공백 글자(U+00A0 등)를 바꿔 적고 200자에서 자른다.
pub fn shown_name(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if unsafe_to_show(c) || odd_space(c) {
            escaped.extend(c.escape_default());
        } else {
            escaped.push(c);
        }
    }
    escaped.chars().take(200).collect()
}

pub fn device_reason(reason: DeviceReason) -> &'static str {
    match reason {
        DeviceReason::Timeout => "시간 안에 답이 없음",
        DeviceReason::NoHost => "ssh 별칭으로 장비를 찾지 못함",
        DeviceReason::Refused => "연결을 받지 않음",
        DeviceReason::NoRoute => "장비까지 가는 길이 없음",
        DeviceReason::HostKey => "호스트 키를 확인하지 못함",
        DeviceReason::Auth => "ssh 인증 실패",
        DeviceReason::Closed => "연결이 끊김",
        DeviceReason::NoSsh => "ssh 명령이 없음",
        DeviceReason::BadName => "ssh 별칭에 쓸 수 없는 글자",
        DeviceReason::Other => "ssh 실패",
        DeviceReason::NoAnswer => "답을 끝까지 받지 못함",
        DeviceReason::NoTools => "기본 명령이 없음",
        DeviceReason::NoShell => "/bin/sh를 실행하지 못함",
    }
}

fn particle(version: &str) -> &'static str {
    match version.chars().last() {
        Some('2' | '4' | '5' | '9') => "는",
        _ => "은",
    }
}

/// 접속 전 거절의 장비 쪽 셋(회사 서버, 회사 서버와 같은 ssh 별칭, ssh 별칭 없음)의 글. 그 밖의 까닭은 `None`이다.
/// 줄의 글(`skip_text`)과 `item list`의 의견 칸이 함께 쓴다.
pub fn device_skip_text(skip: &Skip) -> Option<&'static str> {
    match skip {
        Skip::CompanyServer => Some("회사 서버"),
        Skip::CompanyAlias => Some("회사 서버와 같은 ssh 별칭"),
        Skip::NoAlias => Some("ssh 별칭 없음"),
        Skip::NoNewer { .. }
        | Skip::Method(_)
        | Skip::Daemon
        | Skip::OtherSource
        | Skip::OutsideHome
        | Skip::Kind
        | Skip::Changed
        | Skip::NotifyOnly
        | Skip::Never
        | Skip::Resting { .. }
        | Skip::Malicious
        | Skip::NotListed
        | Skip::NotYetOut
        | Skip::NotHigher
        | Skip::PieceMalicious
        | Skip::NotOwnPieces
        | Skip::OldNpm => None,
    }
}

fn skip_text<Tz: TimeZone>(skip: &Skip, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    match skip {
        Skip::NoNewer { waiting: None } => "올릴 버전 없음".to_string(),
        Skip::NoNewer {
            waiting: Some((version, at)),
        } => {
            // 분까지만 적으므로, 초나 그 아래가 있는 순간은 다음 분으로 올려 적는다. 적힌 분이 되면 올릴 수 있다.
            let at = at.with_timezone(tz);
            let rest = chrono::Duration::seconds(i64::from(at.second()))
                + chrono::Duration::nanoseconds(i64::from(at.nanosecond()));
            let at = if rest.is_zero() {
                at
            } else {
                at - rest + chrono::Duration::minutes(1)
            };
            format!(
                "올릴 버전 없음: {version}{} {}부터",
                particle(version),
                at.format("%-m월 %-d일 %H:%M")
            )
        }
        Skip::Method(name) => format!("이 설치 방법은 올리지 못함: {name}"),
        Skip::Daemon => "데몬을 지닌 프로그램".to_string(),
        Skip::OtherSource => "읽는 곳이 깔린 것과 다름".to_string(),
        Skip::OutsideHome => "꾸러미 폴더가 홈 밖".to_string(),
        Skip::CompanyServer | Skip::CompanyAlias | Skip::NoAlias => {
            device_skip_text(skip).unwrap_or_default().to_string()
        }
        Skip::Kind => "아직 올리지 못하는 종류".to_string(),
        Skip::Changed => "설정이 바뀜".to_string(),
        Skip::NotifyOnly => "의견이 알리기만".to_string(),
        Skip::Never => "의견이 손대지 않음".to_string(),
        Skip::Resting { .. } => REST_TEXT.to_string(),
        Skip::Malicious => "올릴 버전이 악성으로 알려짐".to_string(),
        Skip::NotListed => "적은 버전이 판 목록에 없음".to_string(),
        Skip::NotYetOut => "적은 버전의 나온 때가 앞날임".to_string(),
        Skip::NotHigher => "적은 버전이 깔린 것보다 높지 않음".to_string(),
        Skip::PieceMalicious => "그 버전의 조각이 악성으로 알려짐".to_string(),
        Skip::NotOwnPieces => "선택 꾸러미가 자기 것이 아니거나 확인할 수 없음".to_string(),
        Skip::OldNpm => "장비의 npm이 11.17.0보다 낮거나 읽히지 않음".to_string(),
    }
}

fn blocked_text(blocked: &Blocked) -> &'static str {
    match blocked {
        Blocked::Dates { limited: false } => "나온 날을 읽지 못함",
        Blocked::Dates { limited: true } => "나온 날을 읽지 못함: 요청 한도가 참",
        Blocked::NotFound => "프로그램을 찾지 못함",
        Blocked::NoVersion => "버전을 읽지 못함",
        Blocked::Incomparable => "깔린 버전과 견줄 수 없음",
        Blocked::NoPerl => "perl이 없음",
        Blocked::NoPath => "PATH를 읽지 못함",
        Blocked::NoNpm => "npm 없음",
        Blocked::BadValue => "값이 어긋남",
        Blocked::ChangedAfterRead => "읽은 뒤에 바뀜",
        Blocked::NoLog => "기록을 쓸 수 없음",
        Blocked::NoLock => "잠금이 듣지 않음",
        Blocked::Reread => "설정을 다시 읽지 못함",
        Blocked::Late => "장비 하나의 윗값(20분)에 걸려 시작하지 않음",
        Blocked::AttemptsUnwritable => "이 설치의 기록을 쓸 수 없음",
        Blocked::AttemptsUnread => "이 설치의 기록을 읽을 수 없음",
        Blocked::Unverified => "악성 여부를 확인하지 못함",
        Blocked::PiecesNotReady => "자기 조각이 아직 다 올라오지 않았거나 읽지 못함",
    }
}

fn failure_text(why: &Failure) -> String {
    match why {
        Failure::Code(code) => format!("종료 코드 {code}"),
        Failure::Timeout => "시간 초과 (300초)".to_string(),
        Failure::After(version) => format!("올린 뒤 버전이 {version}입니다"),
        Failure::NoAfter => "올린 뒤 버전을 읽지 못했습니다".to_string(),
    }
}

fn closed_text(why: Closed) -> &'static str {
    match why {
        Closed::Unread => "취약점 조회를 읽지 못함",
        Closed::InstalledMalicious => "깔린 버전이 악성으로 알려짐",
        Closed::NoFix => "권고가 적은 고친 버전을 고를 수 없음",
        Closed::FixNotClean => "고친 버전에도 급한 취약점이나 악성 기록이 있음",
        Closed::Optional => "선택 꾸러미가 있는 꾸러미라 예외로 올리지 않음",
        Closed::OldNpm => "장비의 npm이 11.17.0보다 낮거나 읽히지 않음",
        Closed::Resting => "지난번 예외 시도가 실패해 20시간 동안 쉼",
    }
}

fn closed_tail(why: Closed) -> String {
    format!("보안 예외는 열지 않음: {}", closed_text(why))
}

impl Note {
    // `올림`과 `올릴 것` 뒤에 새로 여는 괄호. 꼬리가 없으면 빈 글이다.
    // 조회를 읽지 못했다는 말이 두 번 나올 때는 미확인 글만 남긴다. 이 규칙은 미확인 글을 찍는 이 두 줄에서만 듣는다.
    fn after_upgrade(self) -> String {
        if self.named {
            return format!(" ({NAMED_TAIL})");
        }
        if self.exception {
            return format!(" ({EXCEPTION_TAIL})");
        }
        let closed = self
            .closed
            .filter(|why| !(self.unverified && *why == Closed::Unread))
            .map(closed_tail);
        let unverified = self.unverified.then(|| UNVERIFIED_TAIL.to_string());
        let tails: Vec<String> = closed.into_iter().chain(unverified).collect();
        if tails.is_empty() {
            String::new()
        } else {
            format!(" ({})", tails.join(". "))
        }
    }

    // `올릴 버전 없음`과 쉼의 줄에서 이미 있는 괄호 안에 잇는 글. 올리는 것이 없는 줄이라 예외를 열지 않은 까닭만 본다.
    fn inside_brackets(self) -> String {
        self.closed
            .map(|why| format!(". {}", closed_tail(why)))
            .unwrap_or_default()
    }
}

impl Line {
    pub fn branch(&self) -> Branch {
        match &self.what {
            What::Done { .. } => Branch::Done,
            What::Planned { .. } => Branch::Planned,
            What::Skip(_) => Branch::Skipped,
            What::Blocked(_) | What::Unreachable(_) | What::Unread(_) | What::Busy => {
                Branch::Blocked
            }
            What::Failed { .. } => Branch::Failed,
            What::Unknown => Branch::Unknown,
        }
    }

    /// `<장비> <이름>: ` 뒤의 글.
    pub fn text(&self) -> String {
        self.text_in(&Local)
    }

    pub fn text_in<Tz: TimeZone>(&self, tz: &Tz) -> String
    where
        Tz::Offset: Display,
    {
        match &self.what {
            What::Done { from, to } => format!("{from} → {to} 올림{}", self.note.after_upgrade()),
            What::Planned { from, to } => {
                format!("{from} → {to} 올릴 것{}", self.note.after_upgrade())
            }
            // 까닭은 명령의 앞에 둔다. 명령 뒤에 글을 이으면 복사한 명령에 섞인다.
            What::Skip(Skip::Resting { hint: true }) => format!(
                "올리지 않음 ({REST_TEXT}{}. 지금 하려면 system-ops update program {} --device {})",
                self.note.inside_brackets(),
                shown_name(self.name.as_deref().unwrap_or_default()),
                shown_name(&self.device)
            ),
            What::Skip(skip @ (Skip::NoNewer { .. } | Skip::Resting { hint: false })) => format!(
                "올리지 않음 ({}{})",
                skip_text(skip, tz),
                self.note.inside_brackets()
            ),
            What::Skip(skip) => format!("올리지 않음 ({})", skip_text(skip, tz)),
            What::Blocked(blocked) => format!("하지 못함 ({})", blocked_text(blocked)),
            What::Failed { why, said } => match said {
                Some(said) => format!("실패 ({}: {said})", failure_text(why)),
                None => format!("실패 ({})", failure_text(why)),
            },
            What::Unknown => "결과를 모름 (끊김. 장비에서 계속 돌 수 있음)".to_string(),
            What::Unreachable(reason) => format!("닿지 못했습니다 ({})", device_reason(*reason)),
            What::Unread(reason) => format!("읽지 못했습니다 ({})", device_reason(*reason)),
            What::Busy => "다른 올리기가 돌고 있습니다".to_string(),
        }
    }

    pub fn printed(&self) -> String {
        match &self.name {
            Some(name) => format!(
                "{} {}: {}",
                shown_name(&self.device),
                shown_name(name),
                self.text()
            ),
            None => format!("{}: {}", shown_name(&self.device), self.text()),
        }
    }
}

/// 종료 코드. 하지 못함·실패·결과를 모름·장비 줄이 있으면 3, 직접 시킨 꼴의 올리지 않음(올릴 버전 없음 말고)이 있으면 4, 그 밖은 0.
pub fn exit_code(lines: &[Line], direct: bool) -> i32 {
    if lines.iter().any(|line| {
        matches!(
            line.branch(),
            Branch::Blocked | Branch::Failed | Branch::Unknown
        )
    }) {
        return 3;
    }
    if direct
        && lines.iter().any(
            |line| matches!(&line.what, What::Skip(skip) if !matches!(skip, Skip::NoNewer { .. })),
        )
    {
        return 4;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::DeviceReason as R;
    fn kst() -> chrono::FixedOffset {
        chrono::FixedOffset::east_opt(9 * 3600).unwrap()
    }
    fn on(device: &str, name: &str, what: What) -> Line {
        Line {
            device: device.into(),
            name: Some(name.into()),
            what,
            note: Note::default(),
        }
    }
    fn dev(device: &str, what: What) -> Line {
        Line {
            device: device.into(),
            name: None,
            what,
            note: Note::default(),
        }
    }
    fn sk(skip: Skip) -> What {
        What::Skip(skip)
    }
    fn bl(blocked: Blocked) -> What {
        What::Blocked(blocked)
    }
    fn fail(why: Failure) -> What {
        What::Failed { why, said: None }
    }
    fn none() -> Skip {
        Skip::NoNewer { waiting: None }
    }

    #[test]
    fn device_skip_text_is_the_line_text_of_the_three_device_skips() {
        for skip in [Skip::CompanyServer, Skip::CompanyAlias, Skip::NoAlias] {
            assert_eq!(
                device_skip_text(&skip).map(str::to_string),
                Some(skip_text(&skip, &Utc)),
                "{skip:?}"
            );
        }
        assert_eq!(device_skip_text(&Skip::CompanyServer), Some("회사 서버"));
        for skip in [
            Skip::Daemon,
            Skip::OutsideHome,
            Skip::Kind,
            Skip::NotifyOnly,
            Skip::Never,
            Skip::Method("Homebrew 포뮬러"),
        ] {
            assert_eq!(device_skip_text(&skip), None, "{skip:?}");
        }
    }

    #[test]
    fn every_reason_prints_its_fixed_words() {
        let cases: Vec<(What, &str)> = vec![
            (sk(none()), "올리지 않음 (올릴 버전 없음)"),
            (
                sk(Skip::Method("Homebrew 포뮬러")),
                "올리지 않음 (이 설치 방법은 올리지 못함: Homebrew 포뮬러)",
            ),
            (sk(Skip::Daemon), "올리지 않음 (데몬을 지닌 프로그램)"),
            (
                sk(Skip::OtherSource),
                "올리지 않음 (읽는 곳이 깔린 것과 다름)",
            ),
            (sk(Skip::OutsideHome), "올리지 않음 (꾸러미 폴더가 홈 밖)"),
            (sk(Skip::CompanyServer), "올리지 않음 (회사 서버)"),
            (
                sk(Skip::CompanyAlias),
                "올리지 않음 (회사 서버와 같은 ssh 별칭)",
            ),
            (sk(Skip::NoAlias), "올리지 않음 (ssh 별칭 없음)"),
            (sk(Skip::Kind), "올리지 않음 (아직 올리지 못하는 종류)"),
            (sk(Skip::Changed), "올리지 않음 (설정이 바뀜)"),
            (sk(Skip::NotifyOnly), "올리지 않음 (의견이 알리기만)"),
            (sk(Skip::Never), "올리지 않음 (의견이 손대지 않음)"),
            (
                sk(Skip::NotListed),
                "올리지 않음 (적은 버전이 판 목록에 없음)",
            ),
            (
                sk(Skip::NotYetOut),
                "올리지 않음 (적은 버전의 나온 때가 앞날임)",
            ),
            (
                sk(Skip::NotHigher),
                "올리지 않음 (적은 버전이 깔린 것보다 높지 않음)",
            ),
            (
                sk(Skip::PieceMalicious),
                "올리지 않음 (그 버전의 조각이 악성으로 알려짐)",
            ),
            (
                sk(Skip::NotOwnPieces),
                "올리지 않음 (선택 꾸러미가 자기 것이 아니거나 확인할 수 없음)",
            ),
            (
                sk(Skip::OldNpm),
                "올리지 않음 (장비의 npm이 11.17.0보다 낮거나 읽히지 않음)",
            ),
            (
                bl(Blocked::Unverified),
                "하지 못함 (악성 여부를 확인하지 못함)",
            ),
            (
                bl(Blocked::PiecesNotReady),
                "하지 못함 (자기 조각이 아직 다 올라오지 않았거나 읽지 못함)",
            ),
            (
                bl(Blocked::Dates { limited: false }),
                "하지 못함 (나온 날을 읽지 못함)",
            ),
            (
                bl(Blocked::Dates { limited: true }),
                "하지 못함 (나온 날을 읽지 못함: 요청 한도가 참)",
            ),
            (bl(Blocked::NotFound), "하지 못함 (프로그램을 찾지 못함)"),
            (bl(Blocked::NoVersion), "하지 못함 (버전을 읽지 못함)"),
            (
                bl(Blocked::Incomparable),
                "하지 못함 (깔린 버전과 견줄 수 없음)",
            ),
            (bl(Blocked::NoPerl), "하지 못함 (perl이 없음)"),
            (bl(Blocked::NoPath), "하지 못함 (PATH를 읽지 못함)"),
            (bl(Blocked::NoNpm), "하지 못함 (npm 없음)"),
            (bl(Blocked::BadValue), "하지 못함 (값이 어긋남)"),
            (bl(Blocked::ChangedAfterRead), "하지 못함 (읽은 뒤에 바뀜)"),
            (bl(Blocked::NoLog), "하지 못함 (기록을 쓸 수 없음)"),
            (bl(Blocked::NoLock), "하지 못함 (잠금이 듣지 않음)"),
            (bl(Blocked::Reread), "하지 못함 (설정을 다시 읽지 못함)"),
            (
                bl(Blocked::Late),
                "하지 못함 (장비 하나의 윗값(20분)에 걸려 시작하지 않음)",
            ),
            (fail(Failure::Code(7)), "실패 (종료 코드 7)"),
            (fail(Failure::Timeout), "실패 (시간 초과 (300초))"),
            (
                fail(Failure::After("2.1.97".into())),
                "실패 (올린 뒤 버전이 2.1.97입니다)",
            ),
            (
                fail(Failure::NoAfter),
                "실패 (올린 뒤 버전을 읽지 못했습니다)",
            ),
            (
                What::Unknown,
                "결과를 모름 (끊김. 장비에서 계속 돌 수 있음)",
            ),
        ];
        for (what, want) in cases {
            assert_eq!(on("demo-mini", "claude", what).text_in(&kst()), want);
        }
    }

    #[test]
    fn lines_have_the_fixed_shapes() {
        let done = || What::Done {
            from: "2.1.97".into(),
            to: "2.1.98".into(),
        };
        let planned = What::Planned {
            from: "2.1.97".into(),
            to: "2.1.98".into(),
        };
        let got: Vec<String> = [
            on("demo-mini", "claude", done()),
            on("demo-mini", "claude", planned),
            on("demo-mini", "gh", sk(Skip::Method("Homebrew 포뮬러"))),
            on("demo-server", "codex", bl(Blocked::Dates { limited: true })),
            on("demo-legacy", "node", sk(Skip::CompanyServer)),
            on("demo-old", "claude", sk(Skip::CompanyAlias)),
            dev("demo-server", What::Unreachable(R::Refused)),
            dev("demo-server", What::Unread(R::NoAnswer)),
            dev("demo-server", What::Busy),
        ]
        .iter()
        .map(Line::printed)
        .collect();
        assert_eq!(
            got,
            [
                "demo-mini claude: 2.1.97 → 2.1.98 올림",
                "demo-mini claude: 2.1.97 → 2.1.98 올릴 것",
                "demo-mini gh: 올리지 않음 (이 설치 방법은 올리지 못함: Homebrew 포뮬러)",
                "demo-server codex: 하지 못함 (나온 날을 읽지 못함: 요청 한도가 참)",
                "demo-legacy node: 올리지 않음 (회사 서버)",
                "demo-old claude: 올리지 않음 (회사 서버와 같은 ssh 별칭)",
                "demo-server: 닿지 못했습니다 (연결을 받지 않음)",
                "demo-server: 읽지 못했습니다 (답을 끝까지 받지 못함)",
                "demo-server: 다른 올리기가 돌고 있습니다"
            ]
        );
    }

    #[test]
    fn the_waiting_text_takes_the_particle_from_the_last_digit_and_the_given_zone() {
        let when: DateTime<Utc> = "2026-12-18T18:00:00Z".parse().unwrap();
        let wait = |v: &str| {
            on(
                "demo-server",
                "claude",
                sk(Skip::NoNewer {
                    waiting: Some((v.into(), when)),
                }),
            )
            .text_in(&kst())
        };
        assert_eq!(
            wait("2.1.100"),
            "올리지 않음 (올릴 버전 없음: 2.1.100은 12월 19일 03:00부터)"
        );
        assert_eq!(
            wait("2.1.99"),
            "올리지 않음 (올릴 버전 없음: 2.1.99는 12월 19일 03:00부터)"
        );
        for (digit, particle) in [
            (0, "은"),
            (1, "은"),
            (2, "는"),
            (3, "은"),
            (4, "는"),
            (5, "는"),
            (6, "은"),
            (7, "은"),
            (8, "은"),
            (9, "는"),
        ] {
            assert!(
                wait(&format!("2.1.{digit}")).contains(&format!("2.1.{digit}{particle} ")),
                "{digit}"
            );
        }
    }

    #[test]
    fn the_waiting_minute_is_rounded_up_when_it_has_seconds() {
        let wait = |at: &str| {
            on(
                "demo-server",
                "claude",
                sk(Skip::NoNewer {
                    waiting: Some(("2.1.98".into(), at.parse().unwrap())),
                }),
            )
            .text_in(&Utc)
        };
        let want = |when: &str| format!("올리지 않음 (올릴 버전 없음: 2.1.98은 {when}부터)");
        assert_eq!(wait("2026-12-18T03:04:05Z"), want("12월 18일 03:05"));
        assert_eq!(wait("2026-12-18T03:04:00Z"), want("12월 18일 03:04"));
        assert_eq!(wait("2026-12-18T03:04:00.001Z"), want("12월 18일 03:05"));
        assert_eq!(wait("2026-12-31T23:59:30Z"), want("1월 1일 00:00"));
    }

    #[test]
    fn a_failure_carries_the_programs_line_only_when_given() {
        let said = |why: Failure| {
            on(
                "demo-book",
                "claude",
                What::Failed {
                    why,
                    said: Some("demo error".into()),
                },
            )
            .text_in(&kst())
        };
        assert_eq!(
            (said(Failure::Code(7)), said(Failure::Timeout)),
            (
                "실패 (종료 코드 7: demo error)".to_string(),
                "실패 (시간 초과 (300초): demo error)".to_string()
            )
        );
        assert_eq!(
            on("demo-book", "claude", fail(Failure::Code(7))).text_in(&kst()),
            "실패 (종료 코드 7)"
        );
    }

    #[test]
    fn device_reasons_are_short_fixed_words() {
        let all = [
            R::Timeout,
            R::NoHost,
            R::Refused,
            R::NoRoute,
            R::HostKey,
            R::Auth,
            R::Closed,
            R::NoSsh,
            R::BadName,
            R::Other,
            R::NoAnswer,
            R::NoTools,
            R::NoShell,
        ];
        assert_eq!(
            all.map(device_reason),
            [
                "시간 안에 답이 없음",
                "ssh 별칭으로 장비를 찾지 못함",
                "연결을 받지 않음",
                "장비까지 가는 길이 없음",
                "호스트 키를 확인하지 못함",
                "ssh 인증 실패",
                "연결이 끊김",
                "ssh 명령이 없음",
                "ssh 별칭에 쓸 수 없는 글자",
                "ssh 실패",
                "답을 끝까지 받지 못함",
                "기본 명령이 없음",
                "/bin/sh를 실행하지 못함"
            ]
        );
        for words in all.map(device_reason) {
            assert!(!words.contains('.') && !words.contains('('), "{words}");
        }
    }

    #[test]
    fn names_are_shown_with_control_and_format_characters_escaped() {
        let printed = on("de\u{200b}mo", "a\u{1b}[31mb", What::Unknown).printed();
        assert!(
            !printed.contains('\u{200b}') && !printed.contains('\u{1b}'),
            "{printed}"
        );
        assert!(
            printed.starts_with("de\\u{200b}mo a\\u{1b}[31mb: "),
            "{printed}"
        );
        assert_eq!(shown_name(&"가".repeat(300)).chars().count(), 200);
    }

    #[test]
    fn a_space_other_than_0x20_in_a_name_is_escaped() {
        assert_eq!(
            (shown_name("de\u{a0}mo"), shown_name("de mo")),
            ("de\\u{a0}mo".to_string(), "de mo".to_string())
        );
    }

    #[test]
    fn text_is_the_printed_line_without_its_head() {
        let item = on("demo-mini", "claude", What::Unknown);
        assert_eq!(
            item.printed(),
            format!(
                "{} {}: {}",
                shown_name("demo-mini"),
                shown_name("claude"),
                item.text()
            )
        );
        let device = dev("demo-mini", What::Busy);
        assert_eq!(
            device.printed(),
            format!("{}: {}", shown_name("demo-mini"), device.text())
        );
    }

    #[test]
    fn exit_codes_follow_the_table_and_3_beats_4() {
        let l = |what: What| on("demo-book", "claude", what);
        let done = || {
            l(What::Done {
                from: "1.0.0".into(),
                to: "1.0.1".into(),
            })
        };
        assert_eq!(exit_code(&[], true), 0);
        assert_eq!(
            (
                exit_code(&[done()], true),
                exit_code(
                    &[l(What::Planned {
                        from: "1.0.0".into(),
                        to: "1.0.1".into()
                    })],
                    true
                )
            ),
            (0, 0)
        );
        assert_eq!(
            (
                exit_code(&[l(sk(none()))], true),
                exit_code(&[l(sk(Skip::CompanyServer))], true),
                exit_code(&[l(sk(Skip::CompanyServer))], false)
            ),
            (0, 4, 0)
        );
        let waiting = l(sk(Skip::NoNewer {
            waiting: Some(("1.0.1".into(), "2026-12-18T03:04:05Z".parse().unwrap())),
        }));
        assert_eq!(
            (
                exit_code(std::slice::from_ref(&waiting), true),
                exit_code(std::slice::from_ref(&waiting), false)
            ),
            (0, 0)
        );
        for bad in [
            l(bl(Blocked::Late)),
            l(fail(Failure::Code(1))),
            l(What::Unknown),
            dev("demo-mini", What::Unreachable(R::Refused)),
            dev("demo-mini", What::Unread(R::NoAnswer)),
            dev("demo-mini", What::Busy),
        ] {
            assert_eq!(
                (
                    exit_code(std::slice::from_ref(&bad), true),
                    exit_code(&[done(), bad.clone()], false)
                ),
                (3, 3),
                "{bad:?}"
            );
        }
        assert_eq!(
            exit_code(&[l(sk(Skip::Kind)), l(bl(Blocked::Late))], true),
            3
        );
    }

    #[test]
    fn the_rest_line_has_the_hint_only_on_a_terminal() {
        let rest = |hint| sk(Skip::Resting { hint });
        assert_eq!(
            on("demo-mini", "claude", rest(false)).printed(),
            "demo-mini claude: 올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼)"
        );
        assert_eq!(
            on("demo-mini", "claude", rest(true)).printed(),
            "demo-mini claude: 올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼. 지금 하려면 system-ops update program claude --device demo-mini)"
        );
        // 꼬리의 이름과 장비도 shown_name을 지난다.
        assert_eq!(
            on("demo\u{1b}mini", "cl\u{1b}aude", rest(true)).text_in(&kst()),
            "올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼. 지금 하려면 system-ops update program cl\\u{1b}aude --device demo\\u{1b}mini)"
        );
        for (blocked, want) in [
            (
                Blocked::AttemptsUnwritable,
                "하지 못함 (이 설치의 기록을 쓸 수 없음)",
            ),
            (
                Blocked::AttemptsUnread,
                "하지 못함 (이 설치의 기록을 읽을 수 없음)",
            ),
        ] {
            assert_eq!(
                (
                    on("demo-mini", "claude", bl(blocked.clone()))
                        .text_in(&kst())
                        .as_str(),
                    exit_code(&[on("demo-mini", "claude", bl(blocked))], false)
                ),
                (want, 3)
            );
        }
        assert_eq!(
            exit_code(
                &[
                    on("demo-mini", "claude", rest(false)),
                    on("demo-mini", "claude", rest(true))
                ],
                false
            ),
            0
        );
    }

    #[test]
    fn the_count_line_and_the_none_line() {
        assert_eq!(
            (notify_count(0), notify_count(3).as_deref()),
            (
                None,
                Some("의견이 알리기만인 프로그램 3개는 올리지 않았습니다")
            )
        );
        assert_eq!(NONE_ALLOWED, "올려도 됨인 프로그램이 없습니다");
    }

    fn noted(name: &str, what: What, note: Note) -> Line {
        Line {
            note,
            ..on("demo-mini", name, what)
        }
    }
    fn done() -> What {
        What::Done {
            from: "3.1.0".into(),
            to: "3.2.0".into(),
        }
    }
    fn planned() -> What {
        What::Planned {
            from: "3.1.0".into(),
            to: "3.2.0".into(),
        }
    }
    fn closed(why: Closed) -> Note {
        Note {
            closed: Some(why),
            ..Note::default()
        }
    }

    // 설계 4.6절의 줄, 글자 그대로.
    #[test]
    fn the_exception_tail_is_the_approved_text() {
        let note = Note {
            exception: true,
            ..Note::default()
        };
        let up = |what| noted("codex", what, note).printed();
        assert_eq!(
            up(What::Done {
                from: "0.179.0".into(),
                to: "0.180.1".into()
            }),
            "demo-mini codex: 0.179.0 → 0.180.1 올림 (보안 패치라 3일을 기다리지 않음)"
        );
        assert_eq!(
            up(What::Planned {
                from: "0.179.0".into(),
                to: "0.180.1".into()
            }),
            "demo-mini codex: 0.179.0 → 0.180.1 올릴 것 (보안 패치라 3일을 기다리지 않음)"
        );
    }

    #[test]
    fn every_closed_reason_prints_its_fixed_words() {
        for (why, words) in [
            (Closed::Unread, "취약점 조회를 읽지 못함"),
            (Closed::InstalledMalicious, "깔린 버전이 악성으로 알려짐"),
            (Closed::NoFix, "권고가 적은 고친 버전을 고를 수 없음"),
            (
                Closed::FixNotClean,
                "고친 버전에도 급한 취약점이나 악성 기록이 있음",
            ),
            (
                Closed::Optional,
                "선택 꾸러미가 있는 꾸러미라 예외로 올리지 않음",
            ),
            (
                Closed::OldNpm,
                "장비의 npm이 11.17.0보다 낮거나 읽히지 않음",
            ),
            (Closed::Resting, "지난번 예외 시도가 실패해 20시간 동안 쉼"),
        ] {
            assert_eq!(
                noted("demo-tool", done(), closed(why)).printed(),
                format!("demo-mini demo-tool: 3.1.0 → 3.2.0 올림 (보안 예외는 열지 않음: {words})")
            );
            assert_eq!(
                noted("demo-tool", planned(), closed(why)).text(),
                format!("3.1.0 → 3.2.0 올릴 것 (보안 예외는 열지 않음: {words})")
            );
        }
    }

    // 괄호가 이미 있는 줄에는 그 안에 마침표 뒤로 붙는다.
    #[test]
    fn a_closed_reason_goes_inside_the_brackets_of_a_nothing_newer_line() {
        let when: DateTime<Utc> = "2026-12-18T18:00:00Z".parse().unwrap();
        let waiting = sk(Skip::NoNewer {
            waiting: Some(("2.1.99".into(), when)),
        });
        assert_eq!(
            noted("claude", waiting, closed(Closed::Unread)).text_in(&kst()),
            "올리지 않음 (올릴 버전 없음: 2.1.99는 12월 19일 03:00부터. 보안 예외는 열지 않음: 취약점 조회를 읽지 못함)"
        );
        assert_eq!(
            noted(
                "claude",
                sk(Skip::NoNewer { waiting: None }),
                closed(Closed::NoFix)
            )
            .text(),
            "올리지 않음 (올릴 버전 없음. 보안 예외는 열지 않음: 권고가 적은 고친 버전을 고를 수 없음)"
        );
        // 올릴 버전이 없는 줄에는 악성 여부의 꼬리가 붙지 않는다(올리는 것이 없다)
        let both = Note {
            unverified: true,
            ..closed(Closed::NoFix)
        };
        assert_eq!(
            noted("claude", sk(Skip::NoNewer { waiting: None }), both).text(),
            "올리지 않음 (올릴 버전 없음. 보안 예외는 열지 않음: 권고가 적은 고친 버전을 고를 수 없음)"
        );
        // 겹침 규칙(둘 다 읽지 못함이면 미확인 글 하나만)은 올림·올릴 것의 것이다. 이 줄에서는 까닭이 그대로 남는다
        // (미확인 글은 여기에 찍히지 않으므로, 그 규칙을 따르면 꼬리가 통째로 사라진다).
        let unread_twice = Note {
            unverified: true,
            ..closed(Closed::Unread)
        };
        assert_eq!(
            noted("claude", sk(Skip::NoNewer { waiting: None }), unread_twice).text(),
            "올리지 않음 (올릴 버전 없음. 보안 예외는 열지 않음: 취약점 조회를 읽지 못함)"
        );
    }

    #[test]
    fn the_unverified_tail_is_the_fixed_text() {
        let note = Note {
            unverified: true,
            ..Note::default()
        };
        assert_eq!(
            noted("demo-tool", done(), note).printed(),
            "demo-mini demo-tool: 3.1.0 → 3.2.0 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)"
        );
        assert_eq!(
            noted("demo-tool", planned(), note).text(),
            "3.1.0 → 3.2.0 올릴 것 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)"
        );
    }

    // Review Focus 5: 겹침 규칙. 미확인 글을 찍는 두 줄(올림, 올릴 것)에서만 듣는다.
    #[test]
    fn two_tails_keep_the_exception_reason_first_and_one_tail_when_both_say_unread() {
        let both = |why| Note {
            unverified: true,
            ..closed(why)
        };
        assert_eq!(
            noted("demo-tool", done(), both(Closed::Unread)).text(),
            "3.1.0 → 3.2.0 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)"
        );
        assert_eq!(
            noted("demo-tool", planned(), both(Closed::Unread)).text(),
            "3.1.0 → 3.2.0 올릴 것 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)"
        );
        assert_eq!(
            noted("demo-tool", done(), both(Closed::InstalledMalicious)).text(),
            "3.1.0 → 3.2.0 올림 (보안 예외는 열지 않음: 깔린 버전이 악성으로 알려짐. 취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)"
        );
        // 예외로 올린 줄에는 예외의 꼬리 하나뿐이다
        let all = Note {
            exception: true,
            closed: Some(Closed::NoFix),
            unverified: true,
            named: false,
        };
        assert_eq!(
            noted("demo-tool", done(), all).text(),
            "3.1.0 → 3.2.0 올림 (보안 패치라 3일을 기다리지 않음)"
        );
    }

    // 평소의 72시간 쉼 줄에도 예외를 열지 않은 까닭이 붙는다. 터미널의 꼴에서는 "지금 하려면 …"의 앞이다.
    #[test]
    fn a_closed_reason_goes_before_the_hint_of_a_rest_line() {
        let rest = |hint| sk(Skip::Resting { hint });
        assert_eq!(
            noted("claude", rest(false), closed(Closed::Unread)).printed(),
            "demo-mini claude: 올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼. 보안 예외는 열지 않음: 취약점 조회를 읽지 못함)"
        );
        assert_eq!(
            noted("claude", rest(true), closed(Closed::Resting)).printed(),
            "demo-mini claude: 올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼. 보안 예외는 열지 않음: 지난번 예외 시도가 실패해 20시간 동안 쉼. 지금 하려면 system-ops update program claude --device demo-mini)"
        );
        // 쉼의 줄은 note.closed만 본다: 예외의 꼬리와 미확인 꼬리는 붙지 않는다(올리는 것이 없다)
        let loud = Note {
            exception: true,
            closed: Some(Closed::NoFix),
            unverified: true,
            named: false,
        };
        assert_eq!(
            noted("claude", rest(false), loud).text(),
            "올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼. 보안 예외는 열지 않음: 권고가 적은 고친 버전을 고를 수 없음)"
        );
        // 겹침 규칙(둘 다 읽지 못함이면 미확인 글 하나만)은 여기서 듣지 않는다: 평소가 쉬는 항목에서 조회를 읽지 못한 날의 값이
        // 바로 closed: Unread + unverified: true이고, 그 규칙을 따르면 이 줄의 꼬리가 통째로 사라진다. 까닭은 그대로 남는다.
        let unread_twice = Note {
            unverified: true,
            ..closed(Closed::Unread)
        };
        assert_eq!(
            noted("claude", rest(false), unread_twice).text(),
            "올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼. 보안 예외는 열지 않음: 취약점 조회를 읽지 못함)"
        );
        assert_eq!(
            noted("claude", rest(true), unread_twice).text(),
            "올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼. 보안 예외는 열지 않음: 취약점 조회를 읽지 못함. 지금 하려면 system-ops update program claude --device demo-mini)"
        );
        // 까닭이 없으면 두 꼴 모두 지금 글자 그대로다
        let no_reason = Note {
            exception: true,
            closed: None,
            unverified: true,
            named: false,
        };
        for hint in [false, true] {
            let plain = on("demo-mini", "claude", rest(hint));
            assert_eq!(
                noted("claude", rest(hint), no_reason).printed(),
                plain.printed()
            );
        }
    }

    // 꼬리가 찍히는 줄은 넷뿐이다(올림, 올릴 것, 올릴 버전 없음, 72시간 쉼). 그 밖의 줄은 note가 무엇이든 지금 글자 그대로다.
    #[test]
    fn other_lines_never_carry_a_tail() {
        let loud = Note {
            exception: true,
            closed: Some(Closed::Unread),
            unverified: true,
            named: false,
        };
        for what in [
            fail(Failure::Code(7)),
            What::Failed {
                why: Failure::Timeout,
                said: Some("demo said".into()),
            },
            What::Unknown,
            bl(Blocked::NoVersion),
            sk(Skip::Changed),
            sk(Skip::NotifyOnly),
            sk(Skip::Malicious),
        ] {
            let plain = on("demo-mini", "demo-tool", what.clone());
            assert_eq!(noted("demo-tool", what, loud).printed(), plain.printed());
        }
    }

    // 버전을 적어 시킨 줄의 꼬리는 하나뿐이고, 올림과 올릴 것에만 붙는다. 그 밖의 줄은 꼬리 없는 글자 그대로다.
    #[test]
    fn the_named_tail_is_alone_and_only_after_an_upgrade() {
        let named = Note {
            named: true,
            ..Note::default()
        };
        let loud = Note {
            exception: true,
            closed: Some(Closed::NoFix),
            unverified: true,
            named: true,
        };
        for note in [named, loud] {
            assert_eq!(
                noted("demo-tool", done(), note).printed(),
                "demo-mini demo-tool: 3.1.0 → 3.2.0 올림 (버전을 적어 시켜 3일 대기를 적용하지 않음)"
            );
            assert_eq!(
                noted("demo-tool", planned(), note).text(),
                "3.1.0 → 3.2.0 올릴 것 (버전을 적어 시켜 3일 대기를 적용하지 않음)"
            );
        }
        for what in [
            sk(none()),
            sk(Skip::Resting { hint: true }),
            sk(Skip::OldNpm),
            bl(Blocked::Unverified),
            fail(Failure::Code(7)),
            What::Unknown,
        ] {
            let plain = on("demo-mini", "demo-tool", what.clone());
            assert_eq!(noted("demo-tool", what, named).printed(), plain.printed());
        }
    }

    #[test]
    fn a_malicious_target_is_a_skip_with_its_own_words_and_code_4_when_direct() {
        let line = on("demo-mini", "demo-tool", sk(Skip::Malicious));
        assert_eq!(
            line.printed(),
            "demo-mini demo-tool: 올리지 않음 (올릴 버전이 악성으로 알려짐)"
        );
        assert_eq!(exit_code(std::slice::from_ref(&line), true), 4);
        let notify = on("demo-mini", "demo-tool", sk(Skip::NotifyOnly));
        assert_eq!(
            exit_code(std::slice::from_ref(&line), false),
            exit_code(std::slice::from_ref(&notify), false)
        );
        assert_eq!(device_skip_text(&Skip::Malicious), None);
    }
}
