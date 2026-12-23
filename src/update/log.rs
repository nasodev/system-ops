//! 장비의 올리기 기록(`updates.log`)의 줄을 엄격히 풀어 기록으로 짓는다.
//! 기록 파일은 그 계정의 어느 프로세스든 쓸 수 있는 믿지 않는 글이다. 규칙에 맞는 줄만 기록이 되고, 맞지 않는 줄은 버리고 수만 센다.
//! 프로그램이 찍은 글(끝 줄의 올린 뒤 첫 줄)은 싣지 않고 버전 풀이가 뽑은 버전만 싣는다. 이름은 바꿔 적은 글로 싣는다.
//! 순수 함수뿐이다. 파일, 시계, 환경을 읽지 않는다.

use chrono::{DateTime, Utc};

use crate::reach::update::{LOG_AFTER_MAX, LOG_LINE_MAX};
use crate::reach::uplog::{LogEnd, LogLine, LogRead};
use crate::report::{
    UpdateKind, UpdateLog, UpdateLogState, UpdateRecord, UpdateResult, UpdateRoute,
};
use crate::update::line::shown_name;
use crate::update::version::{AfterCheck, Exact3, check_after};

/// 끝 줄이 없는 올리기를 도는 중으로 보는 동안(초)이다. 장비의 시계로 잰다. 넘으면 끝을 모른다.
pub const RUNNING_SECS: u64 = 1_800;
/// 보고서에 싣는 기록의 수의 윗값이다. 새 것부터 센다.
pub const LOG_RECORDS_MAX: usize = 30;

/// 기록 줄을 푼 답이다.
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    /// 새 것부터(파일의 차례를 거꾸로) `LOG_RECORDS_MAX`개까지다.
    pub records: Vec<UpdateRecord>,
    /// 버리고 센 줄의 수다. 넘치면 `u32::MAX`다.
    pub dropped: u32,
}

/// 기록 줄을 파일의 차례대로 풀어 기록을 짓는다. `device_now`는 장비의 지금 시각(epoch 초)이다.
/// 맞지 않는 줄, 때가 `device_now`보다 앞날인 줄, 짝이 없는 끝 줄(그 짝 표시의 시작 줄이 파일에서 앞에 없음)은 버리고 센다.
/// 같은 짝 표시의 둘째 시작 줄과 둘째 끝 줄은 버리되 세지 않는다(앞 자르기가 남길 수 있는 겹친 줄이다). 먼저 온 줄이 이긴다.
/// 기록의 차례는 때가 아니라 파일 안의 차례다.
pub fn parse_log(lines: &[LogLine], device_now: u64) -> Parsed {
    let mut dropped: u32 = 0;
    // 넣은 차례를 지킨다. 줄이 예순 개까지라 짝 표시의 글로 차례로 찾는다.
    let mut pairs: Vec<(Start, Option<End>)> = Vec::new();
    for line in lines {
        let read = match line {
            LogLine::Text(bytes) => read_line(bytes, device_now),
            LogLine::Skipped => None,
        };
        match read {
            None => dropped = dropped.saturating_add(1),
            Some(Line::Start(start)) => {
                if !pairs.iter().any(|(seen, _)| seen.pair == start.pair) {
                    pairs.push((start, None));
                }
            }
            Some(Line::End(end)) => {
                match pairs.iter_mut().find(|(seen, _)| seen.pair == end.pair) {
                    Some((_, slot)) => {
                        if slot.is_none() {
                            *slot = Some(end);
                        }
                    }
                    None => dropped = dropped.saturating_add(1),
                }
            }
        }
    }
    let records = pairs
        .into_iter()
        .rev()
        .take(LOG_RECORDS_MAX)
        .map(|(start, end)| record(start, end, device_now))
        .collect();
    Parsed { records, dropped }
}

/// 기록을 읽은 답으로 장비 구역의 기록 칸을 짓는다. `at`은 이번에 읽으려 해 본 때다.
pub fn log_section(read: &LogRead, at: DateTime<Utc>) -> UpdateLog {
    let empty = |state: UpdateLogState, read_at: Option<DateTime<Utc>>| UpdateLog {
        state,
        tried_at: at,
        read_at,
        dropped: 0,
        records: Vec::new(),
    };
    match (read.end, read.clock) {
        (LogEnd::Read, Some(clock)) => {
            let parsed = parse_log(&read.lines, clock);
            UpdateLog {
                state: UpdateLogState::Read,
                tried_at: at,
                read_at: Some(at),
                dropped: parsed.dropped,
                records: parsed.records,
            }
        }
        (LogEnd::Absent, _) => empty(UpdateLogState::Absent, Some(at)),
        // 시계가 없는 읽음은 interpret_uplog가 만들지 않지만, 오면 읽지 못함으로 다룬다.
        (LogEnd::Read, None) | (LogEnd::Unread, _) => empty(UpdateLogState::Unread, None),
    }
}

/// 푼 시작 줄이다.
struct Start {
    pair: String,
    secs: u64,
    at: DateTime<Utc>,
    route: UpdateRoute,
    name: String,
    from: String,
    to: String,
    target: Exact3,
}

/// 푼 끝 줄이다. 때는 규칙을 지키는지만 보고 담지 않는다.
struct End {
    pair: String,
    code: Code,
    after: Option<Vec<u8>>,
}

/// 끝 줄의 종료 코드다.
#[derive(Clone, Copy)]
enum Code {
    Exit(u8),
    TimedOut,
}

enum Line {
    Start(Start),
    End(End),
}

/// 줄 하나를 푼다. 시작 줄은 칸 꼭 아홉(`u1 s <짝> <때> <길> p <이름> <앞> <찍은>`), 끝 줄은 꼭 여섯(`u1 e <짝> <때> <코드> <뒤>`)이다.
fn read_line(bytes: &[u8], device_now: u64) -> Option<Line> {
    // 줄바꿈을 뺀 길이가 LOG_LINE_MAX - 1바이트까지이고, 모든 바이트가 ASCII의 보이는 글자나 공백이다.
    if bytes.len() > LOG_LINE_MAX - 1 || !bytes.iter().all(|b| (0x20..=0x7e).contains(b)) {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let fields: Vec<&str> = text.split(' ').collect();
    if fields.iter().any(|field| field.is_empty()) {
        return None;
    }
    match fields.as_slice() {
        ["u1", "s", pair, at, route, "p", name, from, to] => {
            let route = match *route {
                "d" => UpdateRoute::Direct,
                "a" => UpdateRoute::Allowed,
                "s" => UpdateRoute::Screen,
                _ => return None,
            };
            let (secs, at) = epoch(at, device_now)?;
            let (from, _) = version(from)?;
            let (to, target) = version(to)?;
            Some(Line::Start(Start {
                pair: pair_mark(pair)?,
                secs,
                at,
                route,
                name: String::from_utf8(unhex(name)?).ok()?,
                from,
                to,
                target,
            }))
        }
        ["u1", "e", pair, at, code, after] => {
            epoch(at, device_now)?;
            let after = match *after {
                "-" => None,
                hex if hex.len() <= 2 * LOG_AFTER_MAX => Some(unhex(hex)?),
                _ => return None,
            };
            Some(Line::End(End {
                pair: pair_mark(pair)?,
                code: exit_code(code)?,
                after,
            }))
        }
        _ => None,
    }
}

/// 짝 표시: `[0-9a-f]` 서른두 자, `-`, 번호(`0`이거나 0으로 시작하지 않는 숫자 한 자에서 네 자).
fn pair_mark(text: &str) -> Option<String> {
    let (nonce, number) = text.split_once('-')?;
    let nonce_fits = nonce.len() == 32
        && nonce
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let number_fits = plain_number(number, 4);
    (nonce_fits && number_fits).then(|| text.to_string())
}

/// 때: `0`이거나 0으로 시작하지 않는 숫자 열다섯 자까지이고, 장비의 지금 시각 이하이며, `DateTime`으로 바뀐다.
fn epoch(text: &str, device_now: u64) -> Option<(u64, DateTime<Utc>)> {
    if !plain_number(text, 15) {
        return None;
    }
    let secs: u64 = text.parse().ok()?;
    if secs > device_now {
        return None;
    }
    let at = DateTime::from_timestamp(i64::try_from(secs).ok()?, 0)?;
    Some((secs, at))
}

/// `[0-9a-f]`만이고 길이가 짝수이며 비지 않은 16진을 푼다. 대문자는 받지 않는다.
fn unhex(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    bytes
        .chunks(2)
        .map(|two| Some(digit(two[0])? << 4 | digit(two[1])?))
        .collect()
}

/// 끝 줄의 코드: `t`(시간 초과)이거나, `0`이거나 0으로 시작하지 않는 숫자 세 자까지이고 255 이하.
fn exit_code(text: &str) -> Option<Code> {
    if text == "t" {
        return Some(Code::TimedOut);
    }
    if !plain_number(text, 3) {
        return None;
    }
    text.parse().ok().map(Code::Exit)
}

/// 16진으로 싼 버전: 푼 글이 UTF-8이고 `Exact3::parse`를 지난다. 푼 글 그대로와 그 버전을 돌려준다.
fn version(text: &str) -> Option<(String, Exact3)> {
    let text = String::from_utf8(unhex(text)?).ok()?;
    let version = Exact3::parse(&text)?;
    Some((text, version))
}

/// `0`이거나, 0으로 시작하지 않는 ASCII 숫자 `most`자까지인지 본다.
pub(crate) fn plain_number(text: &str, most: usize) -> bool {
    let digits = !text.is_empty() && text.len() <= most && text.bytes().all(|b| b.is_ascii_digit());
    digits && (text == "0" || !text.starts_with('0'))
}

/// 짝 하나로 기록 하나를 짓는다. 결과는 넷이다: 끝 줄이 있고 코드가 0이고 올린 뒤 버전이 찍은 버전 이상이면 올림,
/// 끝 줄이 있는 그 밖은 실패, 끝 줄이 없고 시작한 지 RUNNING_SECS 안이면 도는 중, 넘었으면 끝을 모름이다.
fn record(start: Start, end: Option<End>, device_now: u64) -> UpdateRecord {
    let (result, after, code, timed_out) = match end {
        None => {
            // 때가 device_now 이하임은 줄을 풀 때 지켰다.
            let result = if device_now.saturating_sub(start.secs) <= RUNNING_SECS {
                UpdateResult::Running
            } else {
                UpdateResult::Lost
            };
            (result, None, None, false)
        }
        Some(end) => {
            let check = end
                .after
                .as_deref()
                .map_or(AfterCheck::Unread, |after| check_after(after, start.target));
            let reached = matches!(check, AfterCheck::Reached(_));
            let after = match check {
                AfterCheck::Reached(found) | AfterCheck::Short(found) => Some(found),
                AfterCheck::Unread => None,
            };
            match end.code {
                Code::TimedOut => (UpdateResult::Failed, after, None, true),
                Code::Exit(0) if reached => (UpdateResult::Done, after, None, false),
                Code::Exit(code) => (UpdateResult::Failed, after, Some(u16::from(code)), false),
            }
        }
    };
    UpdateRecord {
        at: start.at,
        route: start.route,
        kind: UpdateKind::Program,
        name: shown_name(&start.name),
        from: start.from,
        to: start.to,
        after,
        code,
        timed_out,
        result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::device::parse_version;
    use crate::reach::unsafe_to_show;

    const NOW: u64 = 1_700_010_000;
    const NONCE: &str = "5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e";
    const P0: &str = "5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e-0";
    const P1: &str = "5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e-1";

    fn hex(text: &str) -> String {
        text.bytes().map(|b| format!("{b:02x}")).collect()
    }

    // 시작 줄의 글자 그대로입니다: u1 s <pair> <at> <route> p <hex(name)> <hex(from)> <hex(to)>
    fn s(pair: &str, at: u64, route: char, name: &str, from: &str, to: &str) -> LogLine {
        raw(&format!(
            "u1 s {pair} {at} {route} p {} {} {}",
            hex(name),
            hex(from),
            hex(to)
        ))
    }

    // 끝 줄입니다: u1 e <pair> <at> <code> <hex(after)나 ->
    fn e(pair: &str, at: u64, code: &str, after: Option<&str>) -> LogLine {
        let after = after.map_or_else(|| "-".to_string(), hex);
        raw(&format!("u1 e {pair} {at} {code} {after}"))
    }

    fn raw(text: &str) -> LogLine {
        LogLine::Text(text.as_bytes().to_vec())
    }

    fn at(secs: u64) -> DateTime<Utc> {
        DateTime::from_timestamp(i64::try_from(secs).unwrap(), 0).unwrap()
    }

    fn bytes(line: &LogLine) -> Vec<u8> {
        match line {
            LogLine::Text(bytes) => bytes.clone(),
            LogLine::Skipped => Vec::new(),
        }
    }

    fn good_start() -> LogLine {
        s(P0, NOW - 600, 'a', "claude", "2.1.97", "2.1.98")
    }

    fn good_end() -> LogLine {
        e(P0, NOW - 590, "0", Some("2.1.98 (Claude Code)"))
    }

    fn done_pair() -> Vec<LogLine> {
        vec![good_start(), good_end()]
    }

    fn printed_pair() -> Vec<LogLine> {
        let printed = "2.1.97 \u{1b}[31m$(rm -rf x) demo failure text";
        vec![
            s(P0, NOW - 60, 'd', "claude", "2.1.97", "2.1.98"),
            e(P0, NOW - 50, "0", Some(printed)),
        ]
    }

    // 실패의 꼴 여섯입니다. 끝 줄의 코드와 올린 뒤 글만 다릅니다.
    fn failure_inputs() -> Vec<Vec<LogLine>> {
        let start = || s(P0, NOW - 600, 'a', "claude", "2.1.97", "2.1.98");
        [
            ("7", None),
            ("t", None),
            ("0", Some("2.1.97 (Claude Code)")),
            ("0", None),
            ("0", Some("demo failure text")),
            ("7", Some("2.1.98 (Claude Code)")),
        ]
        .into_iter()
        .map(|(code, after)| vec![start(), e(P0, NOW - 590, code, after)])
        .collect()
    }

    fn route_inputs() -> Vec<Vec<LogLine>> {
        ['d', 'a', 's']
            .into_iter()
            .map(|route| vec![s(P0, NOW - 60, route, "claude", "2.1.97", "2.1.98")])
            .collect()
    }

    // 바른 시작 줄의 칸 아홉입니다(good_start와 같습니다).
    fn start_fields() -> Vec<String> {
        [
            "u1".to_string(),
            "s".to_string(),
            P0.to_string(),
            (NOW - 600).to_string(),
            "a".to_string(),
            "p".to_string(),
            hex("claude"),
            hex("2.1.97"),
            hex("2.1.98"),
        ]
        .to_vec()
    }

    // 바른 끝 줄의 칸 여섯입니다(good_end와 같습니다).
    fn end_fields() -> Vec<String> {
        [
            "u1".to_string(),
            "e".to_string(),
            P0.to_string(),
            (NOW - 590).to_string(),
            "0".to_string(),
            hex("2.1.98 (Claude Code)"),
        ]
        .to_vec()
    }

    fn joined(fields: &[String]) -> LogLine {
        raw(&fields.join(" "))
    }

    // 시작 줄의 칸 하나를 바꾼 줄입니다.
    fn start_with(at: usize, value: &str) -> LogLine {
        let mut fields = start_fields();
        fields[at] = value.to_string();
        joined(&fields)
    }

    // 끝 줄의 칸 하나를 바꾼 줄입니다.
    fn end_with(at: usize, value: &str) -> LogLine {
        let mut fields = end_fields();
        fields[at] = value.to_string();
        joined(&fields)
    }

    // 짝 P0의 시작 줄을 길이가 꼭 len바이트가 되게 이름을 늘려 짓습니다. 길이의 홀짝은 때의 자릿수로 맞춥니다.
    fn start_of_len(len: usize) -> LogLine {
        for when in [NOW - 600, 999_999_999] {
            let base = bytes(&s(P0, when, 'a', "", "2.1.97", "2.1.98")).len();
            if (len - base).is_multiple_of(2) {
                let line = s(
                    P0,
                    when,
                    'a',
                    &"a".repeat((len - base) / 2),
                    "2.1.97",
                    "2.1.98",
                );
                assert_eq!(bytes(&line).len(), len);
                return line;
            }
        }
        unreachable!()
    }

    // 맞지 않는 줄 하나를 바른 짝 하나에 섞은 입력들입니다.
    // 시작 줄의 꼴은 바른 시작 줄 앞에 둡니다. 받아들였다면 바른 시작 줄이 같은 짝의 둘째 줄이 되어 세지 않거나, 짝이 둘이 됩니다.
    // 끝 줄의 꼴은 바른 시작 줄과 바른 끝 줄 사이에 둡니다. 받아들였다면 바른 끝 줄이 같은 짝의 둘째 끝 줄이 되어 세지 않습니다.
    fn misfit_inputs() -> Vec<(String, Vec<LogLine>)> {
        let start_text = String::from_utf8(bytes(&good_start())).unwrap();
        let with_byte = |byte: u8| {
            let mut line = bytes(&good_start());
            line.push(byte);
            LogLine::Text(line)
        };
        let starts: Vec<(&str, LogLine)> = vec![
            ("u1로 시작하지 않음", raw("demo line")),
            ("첫 칸 x1", start_with(0, "x1")),
            ("첫 칸 U1", start_with(0, "U1")),
            ("u2", start_with(0, "u2")),
            ("둘째 칸 x", start_with(1, "x")),
            ("칸 여덟", joined(&start_fields()[..8])),
            ("칸 열", {
                let mut fields = start_fields();
                fields.push("61".to_string());
                joined(&fields)
            }),
            ("공백 둘", raw(&start_text.replacen(' ', "  ", 1))),
            ("끝의 공백", raw(&format!("{start_text} "))),
            ("탭", raw(&start_text.replacen(' ', "\t", 1))),
            ("길 z", start_with(4, "z")),
            ("길 da", start_with(4, "da")),
            ("종류 t", start_with(5, "t")),
            (
                "nonce 서른한 자",
                start_with(2, &format!("{}-0", &NONCE[..31])),
            ),
            ("nonce 서른세 자", start_with(2, &format!("{NONCE}a-0"))),
            (
                "nonce 대문자",
                start_with(2, &format!("{}-0", NONCE.to_uppercase())),
            ),
            ("번호 01", start_with(2, &format!("{NONCE}-01"))),
            ("번호 다섯 자", start_with(2, &format!("{NONCE}-12345"))),
            ("번호 빔", start_with(2, &format!("{NONCE}-"))),
            ("짝 표시에 - 없음", start_with(2, &format!("{NONCE}0"))),
            ("때 0123", start_with(3, "0123")),
            ("때 열여섯 자", start_with(3, "1700009400000000")),
            ("때 12a", start_with(3, "12a")),
            ("때 빔", start_with(3, "")),
            ("이름 16진 홀수", start_with(6, "636")),
            ("이름 16진 zz", start_with(6, "zz")),
            (
                "이름 16진 대문자",
                start_with(6, &hex("claude").to_uppercase()),
            ),
            ("이름 빔", start_with(6, "")),
            ("이름이 UTF-8이 아님", start_with(6, "ff")),
            ("앞 버전 2.1", start_with(7, &hex("2.1"))),
            ("앞 버전 02.1.3", start_with(7, &hex("02.1.3"))),
            ("찍은 버전 2.1.98-rc.1", start_with(8, &hex("2.1.98-rc.1"))),
            ("512바이트", start_of_len(512)),
            ("ASCII가 아닌 바이트", with_byte(0x80)),
            ("0x7f", with_byte(0x7f)),
            ("Skipped", LogLine::Skipped),
            ("줄바꿈이 빠져 줄 둘이 붙음", {
                let end_text = String::from_utf8(bytes(&good_end())).unwrap();
                raw(&format!("{start_text} {end_text}"))
            }),
        ];
        let ends: Vec<(&str, LogLine)> = vec![
            ("끝 줄의 칸 다섯", joined(&end_fields()[..5])),
            ("끝 줄의 칸 일곱", {
                let mut fields = end_fields();
                fields.push("-".to_string());
                joined(&fields)
            }),
            ("코드 256", end_with(4, "256")),
            ("코드 007", end_with(4, "007")),
            ("코드 -1", end_with(4, "-1")),
            ("코드 x", end_with(4, "x")),
            ("코드 네 자", end_with(4, "1000")),
            ("올린 뒤 16진 홀수", end_with(5, "322")),
            (
                "올린 뒤 16진이 두 자 김",
                end_with(5, &"61".repeat(LOG_AFTER_MAX + 1)),
            ),
            (
                "올린 뒤 16진 대문자",
                end_with(5, &hex("2.1.98").to_uppercase()),
            ),
        ];
        let mut inputs: Vec<(String, Vec<LogLine>)> = starts
            .into_iter()
            .map(|(label, line)| (label.to_string(), vec![line, good_start(), good_end()]))
            .collect();
        inputs.extend(
            ends.into_iter()
                .map(|(label, line)| (label.to_string(), vec![good_start(), line, good_end()])),
        );
        inputs
    }

    fn future_input() -> Vec<LogLine> {
        vec![
            s(P1, NOW + 1, 'a', "claude", "2.1.97", "2.1.98"),
            e(P1, NOW + 2, "0", Some("2.1.98")),
            s(P0, NOW, 'a', "claude", "2.1.97", "2.1.98"),
        ]
    }

    fn orphan_inputs() -> Vec<Vec<LogLine>> {
        vec![
            vec![e(P0, NOW - 590, "0", Some("2.1.98"))],
            vec![
                e(P0, NOW - 590, "0", Some("2.1.98")),
                s(P0, NOW - 600, 'a', "claude", "2.1.97", "2.1.98"),
            ],
        ]
    }

    fn same_pair_inputs() -> Vec<Vec<LogLine>> {
        vec![
            vec![good_start(), good_start()],
            vec![
                good_start(),
                e(P0, NOW - 590, "7", Some("2.1.98")),
                e(P0, NOW - 580, "0", Some("2.1.98")),
            ],
            vec![
                good_start(),
                s(P0, NOW - 500, 'a', "demo-other", "2.1.97", "2.1.98"),
            ],
        ]
    }

    fn two_runs_input() -> Vec<LogLine> {
        let other = "0123456789abcdef0123456789abcdef-0";
        vec![
            s(P0, NOW - 600, 'a', "demo-one", "2.1.97", "2.1.98"),
            s(other, NOW - 500, 'd', "demo-two", "1.0.0", "1.0.1"),
            e(other, NOW - 490, "7", Some("1.0.0")),
            e(P0, NOW - 480, "0", Some("2.1.98")),
        ]
    }

    fn older_end_input() -> Vec<LogLine> {
        vec![
            s(P0, NOW - 60, 'a', "claude", "2.1.97", "2.1.98"),
            e(P0, NOW - 600, "0", Some("2.1.98")),
        ]
    }

    // 짝 서른하나입니다. 파일에서 뒤의 짝일수록 때가 옛것입니다.
    fn thirty_one_input() -> Vec<LogLine> {
        (0..31u64)
            .flat_map(|i| {
                let pair = format!("{NONCE}-{i}");
                let when = NOW - 100 - 10 * i;
                [
                    s(&pair, when, 'a', &format!("demo-{i}"), "2.1.97", "2.1.98"),
                    e(&pair, when, "0", Some("2.1.98")),
                ]
            })
            .collect()
    }

    const CONTROL_NAME: &str = "de\u{1b}mo\u{202e}";

    fn control_name_input() -> Vec<LogLine> {
        vec![s(P0, NOW - 60, 'a', CONTROL_NAME, "2.1.97", "2.1.98")]
    }

    // 시작 줄을 마지막 칸(찍은 버전의 16진, 열두 자)의 안쪽 자리마다 자른 줄입니다. (남긴 16진의 길이, 줄)입니다.
    fn cut_inputs() -> Vec<(usize, LogLine)> {
        let whole = bytes(&s(P0, NOW - 60, 'a', "claude", "2.1.97", "2.1.98"));
        let last = hex("2.1.98").len();
        (1..last)
            .map(|kept| {
                (
                    kept,
                    LogLine::Text(whole[..whole.len() - last + kept].to_vec()),
                )
            })
            .collect()
    }

    #[test]
    fn a_start_and_an_end_make_one_done_record() {
        let lines = [
            s(P0, NOW - 600, 'a', "claude", "2.1.97", "2.1.98"),
            e(P0, NOW - 590, "0", Some("2.1.98 (Claude Code)")),
        ];
        let parsed = parse_log(&lines, NOW);
        assert_eq!(parsed.dropped, 0);
        assert_eq!(
            parsed.records,
            vec![UpdateRecord {
                at: at(NOW - 600),
                route: UpdateRoute::Allowed,
                kind: UpdateKind::Program,
                name: "claude".into(),
                from: "2.1.97".into(),
                to: "2.1.98".into(),
                after: Some("2.1.98".into()),
                code: None,
                timed_out: false,
                result: UpdateResult::Done,
            }]
        );
    }

    // 프로그램이 찍은 글은 어디에도 실리지 않는다. 버전 풀이가 뽑은 버전만 남는다.
    #[test]
    fn the_text_a_program_printed_never_reaches_the_record() {
        let printed = "2.1.97 \u{1b}[31m$(rm -rf x) demo failure text";
        let lines = [
            s(P0, NOW - 60, 'd', "claude", "2.1.97", "2.1.98"),
            e(P0, NOW - 50, "0", Some(printed)),
        ];
        let parsed = parse_log(&lines, NOW);
        assert_eq!(parsed.records[0].after.as_deref(), Some("2.1.97"));
        assert_eq!(parsed.records[0].result, UpdateResult::Failed);
        let json = serde_json::to_string(&parsed.records).unwrap();
        for word in ["demo", "rm -rf", "\\u001b", "failure"] {
            assert!(!json.contains(word), "{word}: {json}");
        }
    }

    // 끝 줄이 없는 짝은 장비의 시계로 30분까지 도는 중이고 그 뒤로는 끝을 모른다.
    #[test]
    fn a_start_without_an_end_is_running_for_30_minutes_then_lost() {
        let result = |ago: u64| {
            parse_log(&[s(P0, NOW - ago, 'a', "claude", "2.1.97", "2.1.98")], NOW).records[0].result
        };
        assert_eq!(result(0), UpdateResult::Running);
        assert_eq!(result(RUNNING_SECS), UpdateResult::Running);
        assert_eq!(result(RUNNING_SECS + 1), UpdateResult::Lost);
        // 30분은 장비 하나의 윗값에 마지막 항목의 제한을 더한 것보다 길다. 그보다 짧으면 도는 중인 올리기가 끝을 모름으로 읽힌다.
        let limits = crate::reach::update::UpdateLimits::default();
        assert!(RUNNING_SECS > limits.cap + limits.upgrade);
    }

    // 실패마다 그 까닭(코드, 시간 초과, 올린 뒤 버전)이 기록에 남는다.
    #[test]
    fn each_failure_keeps_its_cause() {
        // (결과, code, timed_out, after)입니다. failure_inputs의 차례와 같습니다.
        let want: [(UpdateResult, Option<u16>, bool, Option<&str>); 6] = [
            (UpdateResult::Failed, Some(7), false, None),
            (UpdateResult::Failed, None, true, None),
            (UpdateResult::Failed, Some(0), false, Some("2.1.97")),
            (UpdateResult::Failed, Some(0), false, None),
            (UpdateResult::Failed, Some(0), false, None),
            // 코드가 0이 아니면 버전이 닿아도 실패다.
            (UpdateResult::Failed, Some(7), false, Some("2.1.98")),
        ];
        let inputs = failure_inputs();
        assert_eq!(inputs.len(), want.len());
        for (lines, want) in inputs.iter().zip(want) {
            let parsed = parse_log(lines, NOW);
            assert_eq!(parsed.dropped, 0, "{lines:?}");
            assert_eq!(parsed.records.len(), 1, "{lines:?}");
            let r = &parsed.records[0];
            assert_eq!(
                (r.result, r.code, r.timed_out, r.after.as_deref()),
                want,
                "{lines:?}"
            );
        }
    }

    #[test]
    fn the_routes_read_as_their_words() {
        let words: Vec<UpdateRoute> = route_inputs()
            .iter()
            .map(|lines| parse_log(lines, NOW).records[0].route)
            .collect();
        assert_eq!(
            words,
            [
                UpdateRoute::Direct,
                UpdateRoute::Allowed,
                UpdateRoute::Screen
            ]
        );
    }

    #[test]
    fn lines_that_do_not_fit_are_dropped_and_counted() {
        // 칸 목록으로 짓는 틀린 줄들이 바른 줄에서 갈라져 나왔음을 묶어 둔다.
        assert_eq!(bytes(&joined(&start_fields())), bytes(&good_start()));
        assert_eq!(bytes(&joined(&end_fields())), bytes(&good_end()));
        // 바른 짝만 있으면 버린 줄이 없고 기록이 하나입니다.
        let alone = parse_log(&done_pair(), NOW);
        assert_eq!((alone.dropped, alone.records.len()), (0, 1));
        for (label, lines) in misfit_inputs() {
            let parsed = parse_log(&lines, NOW);
            assert_eq!(
                (parsed.dropped, parsed.records.len()),
                (1, 1),
                "{label}: {parsed:?}"
            );
            // 남은 기록은 바른 짝의 것입니다.
            let r = &parsed.records[0];
            assert_eq!(
                (r.name.as_str(), r.result, r.code),
                ("claude", UpdateResult::Done, None),
                "{label}"
            );
        }
        // 때가 숫자 열다섯 자이고 장비의 시계 이하여도 DateTime으로 바뀌지 않으면 버립니다(시계도 열다섯 자인 장비).
        let far = 999_999_999_999_999;
        let lines = [start_with(3, &far.to_string()), good_start(), good_end()];
        let parsed = parse_log(&lines, far);
        assert_eq!((parsed.dropped, parsed.records.len()), (1, 1), "{parsed:?}");
    }

    #[test]
    fn a_line_at_the_length_cap_is_kept() {
        let line = start_of_len(511);
        assert_eq!(bytes(&line).len(), 511);
        let parsed = parse_log(&[line], NOW);
        assert_eq!((parsed.dropped, parsed.records.len()), (0, 1));
        assert!(parsed.records[0].name.bytes().all(|b| b == b'a'));
        // 올린 뒤 칸이 꼭 2 × LOG_AFTER_MAX(200) 글자인 끝 줄도 받습니다.
        let after = format!("2.1.98 {}", "x".repeat(93));
        assert_eq!(hex(&after).len(), 200);
        let parsed = parse_log(&[good_start(), e(P0, NOW - 590, "0", Some(&after))], NOW);
        assert_eq!((parsed.dropped, parsed.records.len()), (0, 1));
        assert_eq!(
            (parsed.records[0].result, parsed.records[0].after.as_deref()),
            (UpdateResult::Done, Some("2.1.98"))
        );
    }

    #[test]
    fn a_line_from_the_future_is_dropped() {
        // 때가 장비의 시계보다 1초 앞날인 시작 줄과 그 짝의 끝 줄을 버리고 셉니다. 때가 꼭 시계인 줄은 받습니다.
        let parsed = parse_log(&future_input(), NOW);
        assert_eq!(parsed.dropped, 2);
        assert_eq!(parsed.records.len(), 1);
        assert_eq!(parsed.records[0].at, at(NOW));
        // 앞날의 끝 줄만 있어도 버리고 셉니다(시작 줄은 받음).
        let end_ahead = [
            s(P0, NOW - 10, 'a', "claude", "2.1.97", "2.1.98"),
            e(P0, NOW + 1, "0", Some("2.1.98")),
        ];
        let parsed = parse_log(&end_ahead, NOW);
        assert_eq!(parsed.dropped, 1);
        assert_eq!(parsed.records[0].result, UpdateResult::Running);
    }

    #[test]
    fn an_end_without_a_start_is_dropped_and_counted() {
        let inputs = orphan_inputs();
        let only_end = parse_log(&inputs[0], NOW);
        assert_eq!((only_end.dropped, only_end.records.len()), (1, 0));
        // 끝 줄이 제 시작 줄보다 파일에서 앞에 있으면 끝 줄을 버리고, 시작 줄은 끝 없는 짝으로 남습니다.
        let end_first = parse_log(&inputs[1], NOW);
        assert_eq!(end_first.dropped, 1);
        assert_eq!(end_first.records.len(), 1);
        let r = &end_first.records[0];
        assert_eq!(
            (r.result, r.after.as_deref(), r.code),
            (UpdateResult::Running, None, None)
        );
    }

    #[test]
    fn lines_with_the_same_pair_mark_count_once() {
        let inputs = same_pair_inputs();
        let twice = parse_log(&inputs[0], NOW);
        assert_eq!((twice.dropped, twice.records.len()), (0, 1));
        // 먼저 온 끝 줄이 이깁니다.
        let two_ends = parse_log(&inputs[1], NOW);
        assert_eq!((two_ends.dropped, two_ends.records.len()), (0, 1));
        assert_eq!(
            (two_ends.records[0].result, two_ends.records[0].code),
            (UpdateResult::Failed, Some(7))
        );
        // 같은 짝 표시에 이름이 다른 둘째 시작 줄은 버리고 첫째의 이름이 남습니다.
        let renamed = parse_log(&inputs[2], NOW);
        assert_eq!((renamed.dropped, renamed.records.len()), (0, 1));
        assert_eq!(renamed.records[0].name, "claude");
        assert_eq!(renamed.records[0].at, at(NOW - 600));
    }

    #[test]
    fn two_runs_keep_their_own_pairs() {
        let parsed = parse_log(&two_runs_input(), NOW);
        assert_eq!(parsed.dropped, 0);
        let seen: Vec<(&str, UpdateResult, Option<u16>, Option<&str>)> = parsed
            .records
            .iter()
            .map(|r| (r.name.as_str(), r.result, r.code, r.after.as_deref()))
            .collect();
        assert_eq!(
            seen,
            [
                ("demo-two", UpdateResult::Failed, Some(7), Some("1.0.0")),
                ("demo-one", UpdateResult::Done, None, Some("2.1.98")),
            ]
        );
    }

    #[test]
    fn an_end_line_older_than_its_start_still_pairs() {
        let parsed = parse_log(&older_end_input(), NOW);
        assert_eq!(parsed.dropped, 0);
        assert_eq!(parsed.records.len(), 1);
        assert_eq!(parsed.records[0].result, UpdateResult::Done);
        assert_eq!(parsed.records[0].at, at(NOW - 60));
    }

    #[test]
    fn records_come_newest_first_and_stop_at_30() {
        let parsed = parse_log(&thirty_one_input(), NOW);
        assert_eq!(parsed.dropped, 0);
        assert_eq!(parsed.records.len(), 30);
        assert_eq!(parsed.records[0].name, "demo-30");
        assert!(parsed.records.iter().all(|r| r.name != "demo-0"));
        // 파일의 마지막 짝의 때가 기록 서른 가운데 가장 옛 때입니다. 차례는 때가 아니라 파일 안의 차례입니다.
        let oldest = parsed.records.iter().map(|r| r.at).min().unwrap();
        assert_eq!(parsed.records[0].at, oldest);
        assert_eq!(parsed.records[0].at, at(NOW - 100 - 10 * 30));
    }

    #[test]
    fn a_name_with_control_and_format_characters_is_rewritten() {
        let parsed = parse_log(&control_name_input(), NOW);
        assert_eq!(parsed.records.len(), 1);
        let name = &parsed.records[0].name;
        assert_eq!(name, &shown_name(CONTROL_NAME));
        assert!(!name.chars().any(unsafe_to_show), "{name:?}");
    }

    #[test]
    fn the_parser_never_makes_a_catch_all_word() {
        let mut inputs: Vec<Vec<LogLine>> = vec![
            done_pair(),
            printed_pair(),
            future_input(),
            two_runs_input(),
            older_end_input(),
            thirty_one_input(),
            control_name_input(),
            vec![start_of_len(511)],
        ];
        inputs.extend(
            [0, RUNNING_SECS, RUNNING_SECS + 1]
                .map(|ago| vec![s(P0, NOW - ago, 'a', "claude", "2.1.97", "2.1.98")]),
        );
        inputs.extend(failure_inputs());
        inputs.extend(route_inputs());
        inputs.extend(misfit_inputs().into_iter().map(|(_, lines)| lines));
        inputs.extend(orphan_inputs());
        inputs.extend(same_pair_inputs());
        inputs.extend(cut_inputs().into_iter().map(|(_, line)| vec![line]));
        let mut seen = 0;
        for lines in &inputs {
            for r in parse_log(lines, NOW).records {
                seen += 1;
                assert_ne!(r.result, UpdateResult::Unknown, "{lines:?}");
                assert_ne!(r.route, UpdateRoute::Unknown, "{lines:?}");
                assert_ne!(r.kind, UpdateKind::Unknown, "{lines:?}");
            }
        }
        assert!(seen > 0);
    }

    // 설계 13절의 한계를 글로 남긴다. 줄바꿈이 채워진 뒤에는 끝 칸의 가운데에서 끊긴 줄을 가려낼 수 없다.
    #[test]
    fn a_line_cut_inside_its_last_field_drops_or_reads_shorter() {
        let mut read = Vec::new();
        for (kept, line) in cut_inputs() {
            let parsed = parse_log(&[line], NOW);
            if kept % 2 == 1 {
                // 16진의 길이가 홀수인 자리는 버려집니다.
                assert_eq!((parsed.dropped, parsed.records.len()), (1, 0), "{kept}");
            } else if kept == 10 {
                // 푼 글이 2.1.9로 Exact3를 지나 그 버전의 기록으로 읽힙니다.
                assert_eq!((parsed.dropped, parsed.records.len()), (0, 1), "{kept}");
                assert_eq!(parsed.records[0].to, "2.1.9");
                read.push(kept);
            } else {
                // 푼 글(2, 2., 2.1, 2.1.)이 Exact3가 아니라 버려집니다.
                assert_eq!((parsed.dropped, parsed.records.len()), (1, 0), "{kept}");
            }
        }
        assert_eq!(read, [10]);
    }

    #[test]
    fn garbage_never_panics_and_every_record_keeps_the_rules() {
        // 새 의존성 없이 씨를 고정한 u64의 선형 합동입니다.
        let mut state: u64 = 0x5eed_0ff0;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            state >> 33
        };
        let alphabet = b"u1se p-0123456789abcdef";
        let mut sets: Vec<Vec<LogLine>> = Vec::new();
        let mut garbage = Vec::new();
        for _ in 0..2_000 {
            let len = usize::try_from(next() % 600).unwrap();
            let line: Vec<u8> = (0..len)
                .map(|_| {
                    let pick = next();
                    if pick % 2 == 0 {
                        u8::try_from(pick % 256).unwrap()
                    } else {
                        alphabet[usize::try_from(pick % alphabet.len() as u64).unwrap()]
                    }
                })
                .collect();
            garbage.push(LogLine::Text(line));
        }
        for chunk in garbage.chunks(60) {
            let mut lines = vec![good_start()];
            lines.extend_from_slice(chunk);
            lines.push(good_end());
            sets.push(lines);
        }
        let start = bytes(&good_start());
        let end = bytes(&good_end());
        for cut in 0..=start.len() {
            sets.push(vec![LogLine::Text(start[..cut].to_vec()), good_end()]);
        }
        for cut in 0..=end.len() {
            sets.push(vec![good_start(), LogLine::Text(end[..cut].to_vec())]);
        }
        for byte in [0x00, 0x20, 0x7f, 0xff, b'\'', b'$', b'`'] {
            for spot in 0..start.len() {
                let mut line = start.clone();
                line[spot] = byte;
                sets.push(vec![LogLine::Text(line), good_end()]);
            }
            for spot in 0..end.len() {
                let mut line = end.clone();
                line[spot] = byte;
                sets.push(vec![good_start(), LogLine::Text(line)]);
            }
        }
        // 올린 뒤 칸에 경로, 따옴표·달러·백틱, 제어 글자, 16진으로 싼 긴 글을 넣은 끝 줄입니다.
        let long_after = format!("{}2.1.98", "y".repeat(LOG_AFTER_MAX - 6));
        for after in [
            "../../",
            "'$(x)`x`'",
            "\u{1b}[2J\r\n2.1.98\u{7}",
            long_after.as_str(),
        ] {
            sets.push(vec![good_start(), e(P0, NOW - 590, "0", Some(after))]);
        }
        // 이름에 줄바꿈과 탭, 오른쪽에서 왼쪽으로 쓰게 하는 서식 글자, 200자가 넘는 글을 넣은 시작 줄입니다.
        let long_name = "n".repeat(201);
        for name in [
            "de\nmo",
            "de\tmo",
            "de\u{202e}mo\u{2066}",
            long_name.as_str(),
        ] {
            sets.push(vec![s(P0, NOW - 60, 'a', name, "2.1.97", "2.1.98")]);
        }
        let mut seen = 0;
        for lines in &sets {
            for r in parse_log(lines, NOW).records {
                seen += 1;
                assert!(Exact3::parse(&r.from).is_some(), "{r:?}");
                assert!(Exact3::parse(&r.to).is_some(), "{r:?}");
                assert!(r.at <= at(NOW), "{r:?}");
                assert!(!r.name.chars().any(unsafe_to_show), "{r:?}");
                assert!(r.name.chars().count() <= 200, "{r:?}");
                if let Some(after) = &r.after {
                    assert_eq!(
                        parse_version(after).as_deref(),
                        Some(after.as_str()),
                        "{r:?}"
                    );
                }
            }
        }
        assert!(seen > 0);
    }

    #[test]
    fn log_section_maps_the_three_ends() {
        let when = at(NOW + 30);
        let read = LogRead {
            end: LogEnd::Read,
            clock: Some(NOW),
            lines: done_pair(),
        };
        let log = log_section(&read, when);
        assert_eq!(log.state, UpdateLogState::Read);
        assert_eq!((log.tried_at, log.read_at), (when, Some(when)));
        assert_eq!((log.dropped, log.records.len()), (0, 1));
        let absent = LogRead {
            end: LogEnd::Absent,
            clock: None,
            lines: vec![],
        };
        let log = log_section(&absent, when);
        assert_eq!(
            (
                log.state,
                log.tried_at,
                log.read_at,
                log.dropped,
                log.records.len()
            ),
            (UpdateLogState::Absent, when, Some(when), 0, 0)
        );
        let unread = LogRead {
            end: LogEnd::Unread,
            clock: None,
            lines: vec![],
        };
        let log = log_section(&unread, when);
        assert_eq!(
            (
                log.state,
                log.tried_at,
                log.read_at,
                log.dropped,
                log.records.len()
            ),
            (UpdateLogState::Unread, when, None, 0, 0)
        );
        // 시계가 없는 읽음은 interpret_uplog가 만들지 않지만, 오면 읽지 못함으로 다룹니다.
        let no_clock = LogRead {
            clock: None,
            ..read
        };
        let log = log_section(&no_clock, when);
        assert_eq!(
            (log.state, log.read_at, log.records.len()),
            (UpdateLogState::Unread, None, 0)
        );
        // 줄의 때는 이 맥의 시계가 아니라 장비의 시계로 견준다. 두 시계가 두 시간 어긋나도 답이 같다.
        for mac in [NOW + 7200, NOW - 7200] {
            let read = LogRead {
                end: LogEnd::Read,
                clock: Some(NOW),
                lines: vec![s(P0, NOW - 60, 'a', "claude", "2.1.97", "2.1.98")],
            };
            let log = log_section(&read, at(mac));
            assert_eq!((log.dropped, log.records.len()), (0, 1), "{mac}");
            assert_eq!(log.records[0].result, UpdateResult::Running, "{mac}");
        }
        // 버린 줄의 수가 칸에 실린다.
        let mut lines = done_pair();
        lines.push(raw("u1 x"));
        let read = LogRead {
            end: LogEnd::Read,
            clock: Some(NOW),
            lines,
        };
        let log = log_section(&read, when);
        assert_eq!((log.dropped, log.records.len()), (1, 1));
    }

    // 받는 범위의 윗끝(코드 255와 신호로 죽은 137, 143, 짝 번호 9999, 때 0)은 버리지 않고 그대로 읽는다.
    #[test]
    fn the_ends_of_the_accepted_ranges_are_kept() {
        for code in [255u16, 137, 143] {
            let lines = [good_start(), e(P0, NOW - 590, &code.to_string(), None)];
            let parsed = parse_log(&lines, NOW);
            assert_eq!((parsed.dropped, parsed.records.len()), (0, 1), "{code}");
            let r = &parsed.records[0];
            assert_eq!(
                (r.result, r.code, r.timed_out),
                (UpdateResult::Failed, Some(code), false),
                "{code}"
            );
        }
        let last = format!("{NONCE}-9999");
        let lines = [
            s(&last, NOW - 600, 'a', "claude", "2.1.97", "2.1.98"),
            e(&last, NOW - 590, "0", Some("2.1.98 (Claude Code)")),
        ];
        let parsed = parse_log(&lines, NOW);
        assert_eq!((parsed.dropped, parsed.records.len()), (0, 1));
        assert_eq!(parsed.records[0].result, UpdateResult::Done);
        let lines = [
            s(P0, 0, 'a', "claude", "2.1.97", "2.1.98"),
            e(P0, 0, "0", Some("2.1.98 (Claude Code)")),
        ];
        let parsed = parse_log(&lines, NOW);
        assert_eq!((parsed.dropped, parsed.records.len()), (0, 1));
        assert_eq!(parsed.records[0].result, UpdateResult::Done);
        assert_eq!(
            parsed.records[0].at,
            DateTime::from_timestamp(0, 0).unwrap()
        );
    }

    // 같은 한 번의 올리기를 터미널의 줄(`verdict`)과 보고서의 기록(`record`)이 같게 판정한다.
    #[test]
    fn the_report_judges_a_run_like_the_terminal() {
        use crate::reach::update::ItemAnswer;
        use crate::update::line::{Failure, What};
        let rows: [(Option<u16>, &str); 8] = [
            (Some(0), "2.1.98 (Claude Code)"),
            (Some(0), "2.1.99"),
            (Some(0), "2.1.9 (Claude Code)"),
            (Some(0), "2.1"),
            (Some(0), ""),
            (Some(0), "no digits"),
            (Some(7), "2.1.98"),
            (None, "2.1.98"),
        ];
        for (code, after) in rows {
            let answer = ItemAnswer::Ran {
                code,
                after: after.as_bytes().to_vec(),
                output: b"demo".to_vec(),
            };
            let target = Exact3::parse("2.1.98").unwrap();
            let terminal = crate::update::verdict("2.1.97", target, &answer, None);
            let code_text = code.map_or_else(|| "t".to_string(), |n| n.to_string());
            let after_field = (!after.is_empty()).then_some(after);
            let lines = [
                s(P0, NOW - 600, 'a', "claude", "2.1.97", "2.1.98"),
                e(P0, NOW - 590, &code_text, after_field),
            ];
            let parsed = parse_log(&lines, NOW);
            assert_eq!(
                (parsed.dropped, parsed.records.len()),
                (0, 1),
                "{code:?} {after}"
            );
            let r = &parsed.records[0];
            let fields = (r.result, r.code, r.timed_out, r.after.as_deref());
            let label = format!("{code:?} {after:?} {terminal:?} {fields:?}");
            match terminal {
                What::Done { .. } => assert_eq!(r.result, UpdateResult::Done, "{label}"),
                What::Failed {
                    why: Failure::Timeout,
                    ..
                } => {
                    assert_eq!(
                        (r.result, r.timed_out),
                        (UpdateResult::Failed, true),
                        "{label}"
                    );
                    if after == "2.1.98" {
                        assert_eq!(r.after.as_deref(), Some("2.1.98"), "{label}");
                    }
                }
                What::Failed {
                    why: Failure::Code(n),
                    ..
                } => {
                    assert_ne!(n, 0, "{label}");
                    assert_eq!(
                        (r.result, r.timed_out, r.code),
                        (UpdateResult::Failed, false, Some(n)),
                        "{label}"
                    );
                }
                What::Failed {
                    why: Failure::After(v),
                    ..
                } => assert_eq!(
                    (r.result, r.timed_out, r.code, r.after.as_deref()),
                    (UpdateResult::Failed, false, Some(0), Some(v.as_str())),
                    "{label}"
                ),
                What::Failed {
                    why: Failure::NoAfter,
                    ..
                } => assert_eq!(
                    (r.result, r.timed_out, r.code, r.after.as_deref()),
                    (UpdateResult::Failed, false, Some(0), None),
                    "{label}"
                ),
                other => panic!("{label}: {other:?}"),
            }
        }
    }
}
