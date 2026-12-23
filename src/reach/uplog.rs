// 장비에 남은 올리기의 기록(updates.log)을 읽은 답입니다. 읽는 글의 걸음(uplog.sh)이 보낸 줄을 받아 담습니다.
// 줄의 내용은 푼 바이트 그대로 듭니다. 기록 파일은 믿지 않는 글이라, 줄의 뜻을 매기고 거르는 것은 기록을 푸는 쪽이 합니다.

use super::answer::{Fields, number, unhex};
use super::update::LOG_LINE_MAX;

// 걸음이 파일의 끝에서 자르는 바이트 수입니다(스크립트의 @LB@).
pub const LOG_READ_BYTES: usize = 65_536;
// 걸음이 보내는 줄 수의 윗값입니다(스크립트의 @LN@). 답에서도 여기까지만 담습니다.
pub const LOG_READ_LINES: usize = 60;

// 기록의 줄 하나입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogLine {
    // 줄바꿈을 뺀 줄의 바이트입니다. 한 바이트 이상이고 LOG_LINE_MAX - 1바이트까지입니다.
    Text(Vec<u8>),
    // 걸음이 내용 없이 자리만 보낸 줄입니다(빈 줄이거나 줄바꿈까지 LOG_LINE_MAX바이트를 넘는 줄).
    Skipped,
}

// lend의 st입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LendState {
    // 읽었습니다.
    Ok,
    // 기록 파일이 없습니다.
    None,
    // 그 자리에 놓인 것이 링크이거나 보통 파일이 아닙니다.
    Odd,
    // 읽지 못했습니다(홈이 절대 경로가 아님, 들어갈 수 없는 폴더, 읽는 명령의 실패).
    Fail,
    // 읽는 명령이 제한 시간을 넘겼습니다.
    Timeout,
    // 장비의 시계를 읽지 못했습니다.
    NoClock,
}

// 처음 받은 바른 끝 기록입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LendLine {
    pub state: LendState,
    // n입니다. 장비가 보낸 ulog 기록의 수입니다.
    pub count: usize,
    // t입니다. 장비의 시계(epoch 초)이고, "-"면 None입니다.
    pub clock: Option<u64>,
}

// 답에서 풀어 낸 올리기의 기록의 줄입니다. 묻지 않은 장비의 답에서는 비어 있습니다.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UplogLines {
    // 받은 차례입니다. LOG_READ_LINES개까지만 담습니다.
    pub lines: Vec<LogLine>,
    // 받은 ulog 줄의 수입니다. 버린 줄과 담지 않은 줄도 셉니다.
    pub count: usize,
    pub end: Option<LendLine>,
    // 종류가 ulog·lend인데 버린 줄의 수입니다.
    pub dropped: usize,
}

impl UplogLines {
    // parse_answer가 종류가 ulog·lend인 줄마다 부릅니다. fields가 None이면 토막이 어긋난 줄입니다.
    pub(super) fn take(&mut self, kind: &str, fields: Option<&Fields<'_>>) {
        let kept = match (kind, fields) {
            ("ulog", fields) => {
                // 번호는 받은 차례입니다. 이 줄 앞까지 받은 ulog의 수와 같아야 하고, 버린 줄도 차례를 차지합니다.
                let at = self.count;
                self.count += 1;
                match fields.and_then(|fields| read_ulog(fields, at)) {
                    // 끝 기록 뒤에 온 줄은 꼴이 발라도 버립니다.
                    Some(line) if self.end.is_none() => {
                        // 윗값을 넘은 바른 줄은 담지 않지만 버린 줄로 세지도 않습니다. 받은 수와 담은 수가 달라 interpret_uplog가 가려냅니다.
                        if self.lines.len() < LOG_READ_LINES {
                            self.lines.push(line);
                        }
                        true
                    }
                    _ => false,
                }
            }
            // 처음 받은 바른 끝 기록만 둡니다. 깨진 끝 기록 뒤의 바른 것은 받습니다.
            ("lend", Some(fields)) if self.end.is_none() => {
                self.end = read_lend(fields);
                self.end.is_some()
            }
            _ => false,
        };
        if !kept {
            self.dropped += 1;
        }
    }
}

// ulog 줄을 읽습니다. 키는 i와 l 둘뿐이거나 i와 skip=1 둘뿐이고, i는 받은 차례(at)와 같아야 합니다.
// l은 16진이고 푼 것이 1바이트에서 LOG_LINE_MAX - 1바이트까지입니다. 걸음은 값이 빈 토막을 보내지 않습니다.
fn read_ulog(fields: &Fields<'_>, at: usize) -> Option<LogLine> {
    if fields.len() != 2 || number(fields.get("i")?)? != at {
        return None;
    }
    match (fields.get("l"), fields.get("skip").copied()) {
        (Some(hex), None) => {
            let bytes = unhex(hex)?;
            (1..LOG_LINE_MAX)
                .contains(&bytes.len())
                .then_some(LogLine::Text(bytes))
        }
        (None, Some("1")) => Some(LogLine::Skipped),
        _ => None,
    }
}

// lend 줄을 읽습니다. 키는 st·n·t 셋뿐이고, st는 여섯 낱말 가운데 하나입니다. 모르는 낱말이면 줄을 버립니다.
fn read_lend(fields: &Fields<'_>) -> Option<LendLine> {
    if fields.len() != 3 {
        return None;
    }
    let state = match *fields.get("st")? {
        "ok" => LendState::Ok,
        "none" => LendState::None,
        "odd" => LendState::Odd,
        "fail" => LendState::Fail,
        "timeout" => LendState::Timeout,
        "noclock" => LendState::NoClock,
        _ => return None,
    };
    let count = number(fields.get("n")?)?;
    let clock = match *fields.get("t")? {
        "-" => None,
        text => Some(clock(text)?),
    };
    Some(LendLine {
        state,
        count,
        clock,
    })
}

// 장비의 시계를 읽습니다. 0이거나, 0으로 시작하지 않는 숫자 열다섯 자까지입니다. 걸음이 시계의 답을 받는 꼴과 같습니다.
fn clock(text: &str) -> Option<u64> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let fits = text == "0" || (!text.starts_with('0') && text.len() <= 15);
    if !(digits && fits) {
        return None;
    }
    text.parse().ok()
}

// 기록을 읽은 끝입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogEnd {
    // 읽었습니다. 줄이 하나도 없을 수 있습니다.
    Read,
    // 기록 파일이 없습니다.
    Absent,
    // 이번에 읽지 못했습니다.
    Unread,
}

// 장비 하나의 올리기의 기록을 읽은 답입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogRead {
    pub end: LogEnd,
    // 장비의 시계(epoch 초)입니다. end가 Read일 때만 있습니다.
    pub clock: Option<u64>,
    // 파일의 차례 그대로입니다(뒤가 새 줄). end가 Read일 때만 채웁니다.
    pub lines: Vec<LogLine>,
}

// 받은 줄로 기록을 읽은 답을 짓습니다. 묻지 않았으면 None, 물었으면 반드시 Some입니다.
// 읽음은 끝 기록이 ok이고, 버린 줄이 없고, 끝 기록의 수가 받은 수와 같고, 받은 수가 담은 수와 같고(윗값을 넘지 않음), 시계가 있을 때뿐입니다.
// 없음도 앞뒤가 맞는 답에서만 믿습니다(버린 줄이 없고 수가 맞음). 없음으로 합치면 지난 기록이 지워지기 때문입니다.
// 그 밖은 모두 읽지 못함입니다. 읽음이 아니면 받은 줄이 있어도 싣지 않습니다. 일부만 받은 목록이 기록의 전부로 읽히지 않게 합니다.
pub fn interpret_uplog(asked: bool, lines: &UplogLines) -> Option<LogRead> {
    if !asked {
        return None;
    }
    let whole = |end: &LendLine| {
        lines.dropped == 0 && end.count == lines.count && lines.count == lines.lines.len()
    };
    let read = match &lines.end {
        Some(end) if whole(end) => match (end.state, end.clock) {
            (LendState::Ok, Some(clock)) => Some(LogRead {
                end: LogEnd::Read,
                clock: Some(clock),
                lines: lines.lines.clone(),
            }),
            (LendState::None, None) if end.count == 0 => Some(LogRead {
                end: LogEnd::Absent,
                clock: None,
                lines: Vec::new(),
            }),
            _ => None,
        },
        _ => None,
    };
    Some(read.unwrap_or(LogRead {
        end: LogEnd::Unread,
        clock: None,
        lines: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reach::answer::parse_answer;

    const N: &str = "0123456789abcdef0123456789abcdef";

    // 몸마다 이번 nonce를 붙인 줄로 이어 읽은 답에서 기록의 줄 묶음만 돌려줍니다.
    fn taken(bodies: &[&str]) -> UplogLines {
        let text: String = bodies
            .iter()
            .map(|body| format!("FQ1 {N} {body}\n"))
            .collect();
        parse_answer(text.as_bytes(), N).uplog
    }

    // 읽지 못함입니다. 시계도 줄도 싣지 않습니다.
    fn unread() -> Option<LogRead> {
        Some(LogRead {
            end: LogEnd::Unread,
            clock: None,
            lines: vec![],
        })
    }

    #[test]
    fn ulog_and_lend_lines_are_taken_in_order() {
        let answer = parse_answer(
            format!("FQ1 {N} ulog i=0 l=6162\nFQ1 {N} ulog i=1 skip=1\nFQ1 {N} lend st=ok n=2 t=1700000300\n").as_bytes(),
            N,
        );
        assert_eq!(
            answer.uplog.lines,
            vec![LogLine::Text(b"ab".to_vec()), LogLine::Skipped]
        );
        assert_eq!(answer.uplog.count, 2);
        assert_eq!(
            answer.uplog.end,
            Some(LendLine {
                state: LendState::Ok,
                count: 2,
                clock: Some(1_700_000_300)
            })
        );
        assert_eq!(answer.uplog.dropped, 0);
    }

    // 꼴이 어긋난 ulog 줄은 받은 수에는 들고 담기지는 않으며 버린 수에 듭니다.
    #[test]
    fn a_ulog_line_that_does_not_fit_is_counted_and_dropped() {
        // 푼 것이 512바이트라 줄 하나의 윗값(줄바꿈까지 512바이트)을 넘는 값입니다.
        let over = format!("ulog i=0 l={}", "61".repeat(512));
        // 저마다 답의 첫 ulog 줄입니다. 번호가 맞는 것(i=0)은 다른 곳이 어긋났습니다.
        let alone = [
            // 번호가 차례가 아닙니다(처음인데 5).
            "ulog i=5 l=61",
            // 16진이 아닌 글자, 길이가 홀수, 빈 값, 대문자입니다.
            "ulog i=0 l=zz",
            "ulog i=0 l=616",
            "ulog i=0 l=",
            "ulog i=0 l=6A",
            // l과 skip이 함께 있거나 둘 다 없습니다.
            "ulog i=0 l=61 skip=1",
            "ulog i=0",
            // skip의 값은 1뿐입니다.
            "ulog i=0 skip=2",
            "ulog i=0 skip=",
            // 모르는 키가 더 있습니다.
            "ulog i=0 l=61 x=1",
            "ulog i=0 skip=1 x=1",
            // 토막이 어긋났습니다(공백 둘). 키와 값으로 나뉘지 않습니다.
            "ulog i=0  l=61",
            // 번호가 없거나 수가 아닙니다.
            "ulog l=61",
            "ulog i=x l=61",
            "ulog i=-0 l=61",
            // 종류뿐입니다.
            "ulog",
            over.as_str(),
        ];
        for body in alone {
            let lines = taken(&[body]);
            assert_eq!(
                (lines.count, lines.dropped, lines.lines.len()),
                (1, 1, 0),
                "{body}"
            );
        }
        // 같은 번호가 둘이면 뒤의 것을 버립니다.
        let twice = taken(&["ulog i=0 l=61", "ulog i=0 l=62"]);
        assert_eq!((twice.count, twice.dropped), (2, 1));
        assert_eq!(twice.lines, vec![LogLine::Text(b"a".to_vec())]);
        // 번호는 받은 차례입니다. 버린 줄도 차례를 차지하므로, 버린 줄 뒤에 제 번호로 온 줄은 받습니다.
        let after_bad = taken(&["ulog i=0 l=zz", "ulog i=1 l=62", "ulog i=1 l=63"]);
        assert_eq!((after_bad.count, after_bad.dropped), (3, 2));
        assert_eq!(after_bad.lines, vec![LogLine::Text(b"b".to_vec())]);
        // 끝 기록 뒤에 온 ulog는 꼴이 바라도 버립니다.
        let late = taken(&["lend st=ok n=0 t=1700000300", "ulog i=0 l=61"]);
        assert_eq!((late.count, late.dropped, late.lines.len()), (1, 1, 0));
        assert_eq!(
            late.end,
            Some(LendLine {
                state: LendState::Ok,
                count: 0,
                clock: Some(1_700_000_300)
            })
        );
        // 푼 것이 꼭 511바이트(줄바꿈까지 512바이트)인 값은 받습니다.
        let most = taken(&[format!("ulog i=0 l={}", "61".repeat(511)).as_str()]);
        assert_eq!((most.count, most.dropped), (1, 0));
        assert_eq!(most.lines, vec![LogLine::Text(vec![b'a'; 511])]);
        // 글이 아닌 바이트도 그대로 받습니다. 뜻을 매기는 것은 기록을 푸는 쪽입니다.
        let bytes = taken(&["ulog i=0 l=00ff1b0d"]);
        assert_eq!((bytes.count, bytes.dropped), (1, 0));
        assert_eq!(
            bytes.lines,
            vec![LogLine::Text(vec![0x00, 0xff, 0x1b, 0x0d])]
        );
    }

    // 담는 줄은 예순까지입니다. 넘은 바른 줄은 버린 수에 세지 않고, 받은 수와 담은 수가 달라 읽지 못함이 됩니다.
    #[test]
    fn the_answer_keeps_at_most_60_lines() {
        assert_eq!(LOG_READ_LINES, 60);
        let mut bodies: Vec<String> = (0..61).map(|i| format!("ulog i={i} l=61")).collect();
        bodies.push("lend st=ok n=61 t=1700000300".to_string());
        let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
        let lines = taken(&bodies);
        assert_eq!(lines.lines.len(), 60);
        assert_eq!((lines.count, lines.dropped), (61, 0));
        assert_eq!(
            lines.end,
            Some(LendLine {
                state: LendState::Ok,
                count: 61,
                clock: Some(1_700_000_300)
            })
        );
        assert_eq!(interpret_uplog(true, &lines), unread());
        // 꼭 예순 줄이면 읽음입니다.
        let mut bodies: Vec<String> = (0..60).map(|i| format!("ulog i={i} l=61")).collect();
        bodies.push("lend st=ok n=60 t=1700000300".to_string());
        let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
        let lines = taken(&bodies);
        assert_eq!((lines.lines.len(), lines.count, lines.dropped), (60, 60, 0));
        assert_eq!(
            interpret_uplog(true, &lines).map(|read| (read.end, read.lines.len())),
            Some((LogEnd::Read, 60))
        );
    }

    // 끝 기록은 처음 받은 바른 것 하나만 둡니다.
    #[test]
    fn only_the_first_good_lend_is_kept() {
        let none = LendLine {
            state: LendState::None,
            count: 0,
            clock: None,
        };
        // st가 모르는 낱말인 것은 버리고, 그 뒤의 바른 것을 받습니다.
        let lines = taken(&["lend st=what n=0 t=-", "lend st=none n=0 t=-"]);
        assert_eq!((lines.end, lines.dropped), (Some(none.clone()), 1));
        // 바른 것 뒤의 것은 바른 꼴이어도 버립니다.
        let lines = taken(&["lend st=none n=0 t=-", "lend st=ok n=0 t=1700000300"]);
        assert_eq!((lines.end, lines.dropped), (Some(none), 1));
        // 낱말 여섯입니다. t가 -이면 시계가 없습니다.
        let words = [
            ("ok", LendState::Ok),
            ("none", LendState::None),
            ("odd", LendState::Odd),
            ("fail", LendState::Fail),
            ("timeout", LendState::Timeout),
            ("noclock", LendState::NoClock),
        ];
        for (word, state) in words {
            let lines = taken(&[format!("lend st={word} n=3 t=-").as_str()]);
            let want = LendLine {
                state,
                count: 3,
                clock: None,
            };
            assert_eq!((lines.end, lines.dropped), (Some(want), 0), "{word}");
        }
        // 때는 0이거나 0으로 시작하지 않는 숫자 열다섯 자까지입니다.
        for (t, clock) in [
            ("0", 0),
            ("7", 7),
            ("1700000300", 1_700_000_300),
            ("999999999999999", 999_999_999_999_999),
        ] {
            let lines = taken(&[format!("lend st=ok n=0 t={t}").as_str()]);
            let want = LendLine {
                state: LendState::Ok,
                count: 0,
                clock: Some(clock),
            };
            assert_eq!((lines.end, lines.dropped), (Some(want), 0), "{t}");
        }
        // 그 밖의 꼴은 그 끝 기록을 버립니다. 저마다 답의 하나뿐인 끝 기록입니다.
        let bad = [
            // 0으로 시작하는 수, 글자, 숫자 열여섯 자, 빈 값, 부호가 붙은 수입니다.
            "lend st=ok n=0 t=0123",
            "lend st=ok n=0 t=abc",
            "lend st=ok n=0 t=1700000300000000",
            "lend st=ok n=0 t=",
            "lend st=ok n=0 t=+5",
            "lend st=ok n=0 t=--",
            // n이 없거나 수가 아닙니다.
            "lend st=ok t=5",
            "lend st=ok n=x t=5",
            "lend st=ok n= t=5",
            // 모르는 키가 더 있습니다.
            "lend st=ok n=0 t=5 x=1",
            // st나 t가 없습니다.
            "lend n=0 t=5",
            "lend st=ok n=0",
            // 낱말은 소문자 그대로만 받습니다.
            "lend st=OK n=0 t=5",
            "lend st= n=0 t=5",
            // 토막이 어긋났습니다(공백 둘).
            "lend st=ok  n=0 t=5",
            "lend",
        ];
        for body in bad {
            let lines = taken(&[body]);
            assert_eq!((lines.end, lines.dropped), (None, 1), "{body}");
        }
    }

    // nonce가 다른 줄과 줄바꿈 없이 끊긴 마지막 줄은 parse_answer가 먼저 버려, 받은 수에도 버린 수에도 들지 않습니다.
    #[test]
    fn lines_of_another_nonce_or_without_a_newline_are_not_seen() {
        let other = "f".repeat(32);
        let text = format!(
            "FQ1 {other} ulog i=0 l=61\nFQ1 {other} lend st=ok n=1 t=5\nFQ1 {N} ulog i=0 l=62"
        );
        let lines = parse_answer(text.as_bytes(), N).uplog;
        assert_eq!(lines, UplogLines::default());
        assert_eq!(
            (lines.count, lines.dropped, lines.lines.len(), lines.end),
            (0, 0, 0, None)
        );
        // 같은 줄이 줄바꿈으로 끝나면 보입니다. 위에서 보이지 않은 것은 줄바꿈이 없어서입니다.
        let whole = parse_answer(format!("{text}\n").as_bytes(), N).uplog;
        assert_eq!((whole.count, whole.dropped), (1, 0));
        assert_eq!(whole.lines, vec![LogLine::Text(b"b".to_vec())]);
    }

    #[test]
    fn interpret_uplog_tells_read_absent_and_unread() {
        // 묻지 않았으면 줄이 있어도 None입니다.
        let good = taken(&[
            "ulog i=0 l=6162",
            "ulog i=1 skip=1",
            "lend st=ok n=2 t=1700000300",
        ]);
        assert_eq!(interpret_uplog(false, &good), None);
        assert_eq!(interpret_uplog(false, &UplogLines::default()), None);
        // st=ok이고 n이 받은 수와 같고 버린 줄이 없고 시계가 있으면 읽음입니다. 시계와 줄을 그대로 싣습니다.
        assert_eq!(
            interpret_uplog(true, &good),
            Some(LogRead {
                end: LogEnd::Read,
                clock: Some(1_700_000_300),
                lines: vec![LogLine::Text(b"ab".to_vec()), LogLine::Skipped],
            })
        );
        // 줄이 하나도 없는 읽음도 읽음입니다(빈 파일).
        assert_eq!(
            interpret_uplog(true, &taken(&["lend st=ok n=0 t=1700000300"])),
            Some(LogRead {
                end: LogEnd::Read,
                clock: Some(1_700_000_300),
                lines: vec![],
            })
        );
        // st=none이면 없음입니다.
        assert_eq!(
            interpret_uplog(true, &taken(&["lend st=none n=0 t=-"])),
            Some(LogRead {
                end: LogEnd::Absent,
                clock: None,
                lines: vec![],
            })
        );
        // 그 밖은 모두 읽지 못함이고 줄을 싣지 않습니다.
        let unread_answers: &[&[&str]] = &[
            // 끝 기록이 없습니다.
            &[],
            &["ulog i=0 l=61"],
            // st=ok인데 n이 받은 수와 다릅니다.
            &["ulog i=0 l=61", "lend st=ok n=2 t=1700000300"],
            &["ulog i=0 l=61", "lend st=ok n=0 t=1700000300"],
            // 버린 ulog가 있습니다(n이 받은 수와 같아도). 뒤의 것은 같은 번호가 둘인 답입니다.
            &["ulog i=0 l=zz", "lend st=ok n=1 t=1700000300"],
            &[
                "ulog i=0 l=61",
                "ulog i=0 l=62",
                "lend st=ok n=2 t=1700000300",
            ],
            // 버린 끝 기록이 있습니다.
            &["lend st=what n=0 t=-", "lend st=ok n=0 t=1700000300"],
            // 시계가 없습니다.
            &["ulog i=0 l=61", "lend st=ok n=1 t=-"],
            // 읽지 못한 끝 넷입니다. 읽다가 끊긴 답은 줄이 있어도 싣지 않습니다.
            &["lend st=odd n=0 t=-"],
            &["lend st=fail n=0 t=1700000300"],
            &["ulog i=0 l=61", "lend st=timeout n=1 t=1700000300"],
            &["lend st=noclock n=0 t=-"],
            // 없음이라면서 줄이 함께 온 답과 버린 줄이 있는 답은 앞뒤가 맞지 않아 없음으로 믿지 않습니다.
            &["ulog i=0 l=61", "lend st=none n=0 t=-"],
            &["ulog i=0 l=zz", "lend st=none n=1 t=-"],
            &["ulog i=0 l=61", "lend st=none n=1 t=-"],
            // 없음이라면서 시계가 함께 온 답도 걸음이 보내지 않는 꼴이라 믿지 않습니다.
            &["lend st=none n=0 t=1700000300"],
            // 끝 기록이 ulog보다 먼저 온 답입니다. 끝 기록 뒤의 ulog는 버린 줄입니다.
            &["lend st=ok n=1 t=1700000300", "ulog i=0 l=61"],
            // ulog가 end 뒤에 온 답입니다. 끝 기록 뒤라 버린 줄입니다.
            &[
                "ulog i=0 l=61",
                "lend st=ok n=1 t=1700000300",
                "end n=0",
                "ulog i=1 l=62",
            ],
            // 끝 기록 없이 end 뒤에 온 ulog는 받지만, 끝 기록이 없어 읽지 못함입니다.
            &["end n=0", "ulog i=0 l=61"],
        ];
        for bodies in unread_answers {
            assert_eq!(
                interpret_uplog(true, &taken(bodies)),
                unread(),
                "{bodies:?}"
            );
        }
        // 받은 수가 담은 줄 수와 다른 답입니다(예순 줄을 넘는 답). 끝 기록의 수가 받은 수와 같고 버린 줄이 없어도 읽지 못함입니다.
        let mut over: Vec<String> = (0..61).map(|i| format!("ulog i={i} l=61")).collect();
        over.push("lend st=ok n=61 t=1700000300".to_string());
        let over: Vec<&str> = over.iter().map(String::as_str).collect();
        let over = taken(&over);
        assert_eq!((over.count, over.lines.len(), over.dropped), (61, 60, 0));
        assert_eq!(interpret_uplog(true, &over), unread());
    }

    // 끝 기록의 시계와 기록 줄의 때는 서로 견주므로 같은 꼴만 받아야 한다. 한쪽만 넓어지면 모든 줄이 앞날의 줄이 되거나 그 반대가 된다.
    // 낱말마다 두 쪽이 같은 답을 내는지 보고, 둘이 함께 틀린 것도 잡도록 바라는 답과도 견준다.
    #[test]
    fn the_clock_takes_the_words_a_log_lines_time_takes() {
        // (낱말, 받는지)입니다. 끝의 것은 ASCII가 아닌 숫자(전각 1)입니다.
        let table = [
            ("0", true),
            ("1", true),
            ("10", true),
            ("1700000300", true),
            ("999999999999999", true),
            ("", false),
            ("00", false),
            ("01", false),
            ("1000000000000000", false),
            (" 1", false),
            ("1 ", false),
            ("-1", false),
            ("+1", false),
            ("1.0", false),
            ("1e3", false),
            ("\u{ff11}", false),
        ];
        assert_eq!(table[4].0.len(), 15);
        assert_eq!(table[8].0.len(), 16);
        for (word, takes) in table {
            assert_eq!(clock(word).is_some(), takes, "시계: {word:?}");
            assert_eq!(
                crate::update::log::plain_number(word, 15),
                takes,
                "기록 줄의 때: {word:?}"
            );
        }
    }
}
