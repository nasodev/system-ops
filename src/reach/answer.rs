// 장비를 읽는 스크립트의 답(표준 출력)을 레코드로 읽습니다.
// 이번 nonce가 붙은 줄만 받고 꼴이 어긋난 줄은 통째로 버려, 셸 시작 파일이나 프로그램이 찍은 글이 섞이지 않게 합니다.

use super::Limiter;
use super::deploy::DeployLines;
use super::uplog::UplogLines;
use crate::report::ShellPath;
use std::collections::BTreeMap;

// 답에서 읽은 레코드입니다. 값은 16진수를 푼 바이트 그대로이고, 뜻을 매기는 것은 풀이가 합니다.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    // 처음 받은 바른 hello입니다.
    pub hello: Option<Hello>,
    // 처음 받은 바른 path의 i입니다. None은 path 레코드가 없다는 뜻입니다.
    pub path: Option<ShellPath>,
    // i마다 처음 받은 바른 item입니다.
    pub items: BTreeMap<usize, ItemRecord>,
    // i마다 받은 차례대로의 oth 모두입니다.
    pub others: BTreeMap<usize, Vec<OtherRecord>>,
    // 떠 있는 것(ctr, repo, dend)의 줄입니다. 묻지 않은 장비의 답에서는 비어 있습니다.
    pub deploy: DeployLines,
    // 올리기의 기록(ulog, lend)의 줄입니다. 묻지 않은 장비의 답에서는 비어 있습니다.
    pub uplog: UplogLines,
}

// hello 레코드입니다. 스크립트가 느린 일 앞에 한 번 찍습니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hello {
    // ok=0입니다. od·tr·head -c가 돌지 않습니다.
    NotOk,
    // ok=1입니다. os·home·realhome을 푼 바이트이고, 빠진 키는 빈 값입니다.
    Ok {
        limiter: Limiter,
        os: Vec<u8>,
        home: Vec<u8>,
        real_home: Vec<u8>,
    },
}

// item 레코드입니다. 등록한 프로그램 하나를 찾고 돌린 끝입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemRecord {
    // st=absent입니다.
    Absent,
    // st=noaccess입니다.
    NoAccess,
    // st=nopath입니다.
    NoPath,
    // st=notexec입니다.
    NotExec {
        file: Vec<u8>,
        real: Vec<u8>,
    },
    // st=ran입니다. mix가 없거나 나뉘지 않으면 mix는 None입니다.
    Ran {
        file: Vec<u8>,
        real: Vec<u8>,
        mix: Option<Mix>,
    },
}

// oth 레코드입니다. 실행하지 않은 다른 사본 하나입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OtherRecord {
    // PATH의 뒤 폴더에서 찾은 같은 이름의 파일입니다.
    pub file: Vec<u8>,
    // 그 실제 경로입니다. 모르면 빈 값입니다.
    pub real: Vec<u8>,
}

// st=ran의 mix를 나눈 것입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mix {
    // 표준 출력입니다. 스크립트가 4096바이트에서 자릅니다.
    pub stdout: Vec<u8>,
    // 표준 오류입니다. 1024바이트에서 자릅니다.
    pub stderr: Vec<u8>,
    // 끝 상태 N입니다. 124는 시간 제한입니다.
    pub code: u16,
}

// 답의 바이트를 레코드로 읽습니다. 이번 nonce가 붙은 바른 줄만 받습니다.
pub fn parse_answer(bytes: &[u8], nonce: &str) -> Answer {
    let head = format!("FQ1 {nonce} ");
    let mut answer = Answer::default();
    let mut pieces = bytes.split(|&b| b == b'\n');
    // 마지막 조각은 빈 조각이거나 줄바꿈 없이 끊긴 줄입니다. 끊긴 줄은 값이 잘렸을 수 있어 버립니다.
    pieces.next_back();
    for piece in pieces {
        let Ok(line) = std::str::from_utf8(piece) else {
            continue;
        };
        let Some(rest) = line.strip_prefix(head.as_str()) else {
            continue;
        };
        let mut tokens = rest.split(' ');
        let Some(kind) = tokens.next() else {
            continue;
        };
        let fields = read_fields(tokens);
        // 떠 있는 것의 줄은 어긋난 줄도 세어야 하므로 그대로 넘깁니다.
        if matches!(kind, "ctr" | "repo" | "dend") {
            answer.deploy.take(kind, fields.as_ref());
            continue;
        }
        // 올리기의 기록의 줄도 같습니다. 어긋난 줄이 하나라도 있으면 그 기록을 읽지 못한 것으로 봅니다.
        if matches!(kind, "ulog" | "lend") {
            answer.uplog.take(kind, fields.as_ref());
            continue;
        }
        let Some(fields) = fields else {
            continue;
        };
        // 바른 줄만 담아, 버린 줄이 처음 것의 자리를 차지하지 않게 합니다.
        match kind {
            "hello" => {
                if let Some(hello) = read_hello(&fields) {
                    answer.hello.get_or_insert(hello);
                }
            }
            "path" => {
                if let Some(path) = read_path(&fields) {
                    answer.path.get_or_insert(path);
                }
            }
            "oth" => {
                if let Some((index, other)) = read_other(&fields) {
                    answer.others.entry(index).or_default().push(other);
                }
            }
            "item" => {
                if let Some((index, item)) = read_item(&fields) {
                    answer.items.entry(index).or_insert(item);
                }
            }
            // end는 담을 것이 없습니다(n은 읽는 곳이 없습니다). 모르는 종류는 줄째 버립니다.
            _ => {}
        }
    }
    answer
}

// mix 글을 두 흐름과 상태로 나눕니다. 꼴이 어긋나면 None입니다.
pub fn split_mix(mix: &str) -> Option<Mix> {
    // 상태의 숫자는 표준 출력의 16진수와 같은 글자라 `:` 둘로만 가려집니다. 끝 상태는 0~255라 1~3자리입니다.
    let (before, rest) = mix.split_once(':')?;
    let (status, after) = rest.split_once(':')?;
    if after.contains(':')
        || !(1..=3).contains(&status.len())
        || !status.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let code = status.parse().ok()?;
    // 상태의 앞뒤를 이어 글자마다 가릅니다. 스크립트가 표준 오류의 16진수를 g-v로 옮겨 실었기 때문입니다.
    let mut stdout = String::new();
    let mut stderr = String::new();
    for byte in before.bytes().chain(after.bytes()) {
        match byte {
            b'0'..=b'9' | b'a'..=b'f' => stdout.push(char::from(byte)),
            b'g'..=b'p' => stderr.push(char::from(byte - b'g' + b'0')),
            b'q'..=b'v' => stderr.push(char::from(byte - b'q' + b'a')),
            _ => return None,
        }
    }
    Some(Mix {
        stdout: unhex(&stdout)?,
        stderr: unhex(&stderr)?,
        code,
    })
}

// 한 줄의 키와 값입니다.
pub(super) type Fields<'a> = BTreeMap<&'a str, &'a str>;

// 종류 뒤의 토막을 첫 `=`에서 키와 값으로 나눕니다.
// `=`가 없는 토막(공백 둘이나 끝 공백이 만드는 빈 토막도)이나 다시 나온 키가 있으면, 줄이 어긋난 것이라 None입니다.
pub(super) fn read_fields<'a>(tokens: impl Iterator<Item = &'a str>) -> Option<Fields<'a>> {
    let mut fields = Fields::new();
    for token in tokens {
        let (key, value) = token.split_once('=')?;
        if fields.insert(key, value).is_some() {
            return None;
        }
    }
    Some(fields)
}

// hello를 읽습니다. 담지 않는 키(ok=0의 lim, shell)도 있으면 값을 봅니다.
fn read_hello(fields: &Fields<'_>) -> Option<Hello> {
    if fields.get("v").copied() != Some("1") {
        return None;
    }
    let ok = match fields.get("ok").copied() {
        Some("0") => false,
        Some("1") => true,
        _ => return None,
    };
    let limiter = match fields.get("lim").copied() {
        Some("perl") => Some(Limiter::Perl),
        Some("timeout") => Some(Limiter::Timeout),
        Some("sh") => Some(Limiter::Sh),
        Some(_) => return None,
        None => None,
    };
    let os = hex_key(fields, "os")?;
    let home = hex_key(fields, "home")?;
    let real_home = hex_key(fields, "realhome")?;
    // shell은 읽는 곳이 없어 담지 않습니다.
    hex_key(fields, "shell")?;
    if !ok {
        return Some(Hello::NotOk);
    }
    // ok=1인데 lim이 없으면 시간 제한 장치를 모르므로 줄을 버립니다.
    Some(Hello::Ok {
        limiter: limiter?,
        os,
        home,
        real_home,
    })
}

// path를 읽어 i를 돌려줍니다. src는 읽는 곳이 없어 담지 않지만 값은 봅니다.
fn read_path(fields: &Fields<'_>) -> Option<ShellPath> {
    if !matches!(fields.get("src").copied(), Some("interactive" | "none")) {
        return None;
    }
    match fields.get("i").copied() {
        Some("ok") => Some(ShellPath::Ok),
        Some("fail") => Some(ShellPath::Failed),
        Some("unsupported") => Some(ShellPath::Unsupported),
        _ => None,
    }
}

// oth를 읽어 i와 다른 사본을 돌려줍니다.
fn read_other(fields: &Fields<'_>) -> Option<(usize, OtherRecord)> {
    let index = number(fields.get("i")?)?;
    let file = hex_key(fields, "file")?;
    let real = hex_key(fields, "real")?;
    Some((index, OtherRecord { file, real }))
}

// item을 읽어 i와 레코드를 돌려줍니다. 담지 않는 file·real(st=absent 등)도 있으면 값을 보고, mix는 st=ran일 때만 봅니다.
fn read_item(fields: &Fields<'_>) -> Option<(usize, ItemRecord)> {
    let index = number(fields.get("i")?)?;
    let state = fields.get("st").copied()?;
    let file = hex_key(fields, "file")?;
    let real = hex_key(fields, "real")?;
    let record = match state {
        "absent" => ItemRecord::Absent,
        "noaccess" => ItemRecord::NoAccess,
        "nopath" => ItemRecord::NoPath,
        "notexec" => ItemRecord::NotExec { file, real },
        // mix가 나뉘지 않아도 파일은 찾았으므로 줄은 버리지 않고 mix만 비웁니다.
        "ran" => ItemRecord::Ran {
            file,
            real,
            mix: fields.get("mix").and_then(|mix| split_mix(mix)),
        },
        _ => return None,
    };
    Some((index, record))
}

// 16진수 키를 풉니다. 키가 없으면 빈 값이고, 있는데 꼴이 어긋나면 None입니다.
fn hex_key(fields: &Fields<'_>, key: &str) -> Option<Vec<u8>> {
    match fields.get(key) {
        Some(value) => unhex(value),
        None => Some(Vec::new()),
    }
}

// 번호를 읽습니다. 비지 않고 모두 ASCII 숫자여야 하며(앞의 0도 받습니다), usize에 들어가야 합니다.
pub(super) fn number(text: &str) -> Option<usize> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

// 16진수 글을 바이트로 풉니다. 짝수 길이이고 모두 0-9a-f여야 하며, 빈 글은 빈 값입니다.
// 스크립트는 소문자만 내므로 대문자는 꼴이 어긋난 것으로 봅니다.
pub(super) fn unhex(text: &str) -> Option<Vec<u8>> {
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|&[high, low]| Some((hex_digit(high)? << 4) | hex_digit(low)?))
        .collect()
}

// 16진수 글자 하나의 값입니다.
fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: &str = "0123456789abcdef0123456789abcdef";

    fn answer(lines: &[&str]) -> Vec<u8> {
        lines
            .iter()
            .flat_map(|line| format!("FQ1 {NONCE} {line}\n").into_bytes())
            .collect()
    }
    fn parsed(lines: &[&str]) -> Answer {
        parse_answer(&answer(lines), NONCE)
    }
    fn hex(text: &str) -> String {
        text.bytes().map(|b| format!("{b:02x}")).collect()
    }
    fn hello_line(lim: &str) -> String {
        format!(
            "hello v=1 ok=1 lim={lim} os={} home={} realhome={} shell={}",
            hex("Darwin"),
            hex("/opt/demo-link"),
            hex("/opt/demo-home"),
            hex("/opt/demo/zsh")
        )
    }
    fn hello_ok(limiter: Limiter) -> Hello {
        Hello::Ok {
            limiter,
            os: b"Darwin".to_vec(),
            home: b"/opt/demo-link".to_vec(),
            real_home: b"/opt/demo-home".to_vec(),
        }
    }
    fn other(file: &str, real: &str) -> OtherRecord {
        OtherRecord {
            file: file.as_bytes().to_vec(),
            real: real.as_bytes().to_vec(),
        }
    }

    #[test]
    fn lines_without_the_nonce_are_noise() {
        let other_nonce = "fedcba9876543210fedcba9876543210";
        let bytes = format!(
            "Last login: Mon Dec  1 09:00:00\nFQ1 {other_nonce} item i=1 st=absent\nFQ1 {NONCE}item i=2 st=absent\nfq1 {NONCE} item i=3 st=absent\n FQ1 {NONCE} item i=5 st=absent\nFQ1 {NONCE} hullo i=6\nFQ1 {NONCE} item i=4 st=absent\n"
        );
        let got = parse_answer(bytes.as_bytes(), NONCE);
        assert_eq!(got.items, BTreeMap::from([(4, ItemRecord::Absent)]));
        assert_eq!(got.hello, None);
        assert_eq!(got.path, None);
        assert!(got.others.is_empty(), "{got:?}");
    }

    #[test]
    fn a_last_line_without_newline_is_dropped() {
        let ran = format!(
            "item i=0 st=ran file=2f6f7074 real= mix=:0:{}",
            hex("demo 1.2.3\n")
        );
        let full = answer(&["path src=interactive i=ok", ran.as_str()]);
        let whole = parse_answer(&full, NONCE);
        assert_eq!(whole.path, Some(ShellPath::Ok));
        assert!(
            matches!(
                whole.items.get(&0),
                Some(ItemRecord::Ran { mix: Some(_), .. })
            ),
            "{whole:?}"
        );
        let cut = parse_answer(&full[..full.len() - 1], NONCE);
        assert_eq!(cut.path, Some(ShellPath::Ok));
        assert_eq!(cut.items, BTreeMap::new());
    }

    #[test]
    fn the_first_of_a_repeated_record_wins() {
        let got = parsed(&[
            "hello v=2 ok=0",
            hello_line("perl").as_str(),
            hello_line("sh").as_str(),
            "path src=login i=ok",
            "path src=none i=fail",
            "path src=interactive i=ok",
            "item i=0 st=absent",
            "item i=0 st=nopath",
            "item i=1 st=noaccess",
        ]);
        // v=2와 src=login은 버린 줄이라, 그 뒤의 바른 줄이 처음 것입니다.
        assert_eq!(got.hello, Some(hello_ok(Limiter::Perl)));
        assert_eq!(got.path, Some(ShellPath::Failed));
        assert_eq!(
            got.items,
            BTreeMap::from([(0, ItemRecord::Absent), (1, ItemRecord::NoAccess)])
        );
    }

    #[test]
    fn an_unknown_key_is_dropped_but_a_bad_value_drops_the_line() {
        let kept = parsed(&[
            format!("{} color=red", hello_line("timeout")).as_str(),
            "path src=none i=unsupported future=1",
            "item i=0 st=nopath note=x",
        ]);
        assert_eq!(kept.hello, Some(hello_ok(Limiter::Timeout)));
        assert_eq!(kept.path, Some(ShellPath::Unsupported));
        assert_eq!(kept.items, BTreeMap::from([(0, ItemRecord::NoPath)]));

        // 아는 키의 모르는 값, 빠진 필수 키는 줄을 버립니다.
        let dropped = parsed(&[
            hello_line("zsh").as_str(),
            "hello v=1 ok=2",
            "hello v=1 ok=1",
            "path src=none",
            "path src=none i=failed",
            "path src=login i=ok",
            "item i=0 st=gone",
            "item i=x st=absent",
            "item i=1",
            "oth file=2f6f7074",
        ]);
        assert_eq!(dropped, Answer::default());

        // 빠진 16진수 키는 빈 값입니다.
        let empty = parsed(&[
            "hello v=1 ok=1 lim=sh",
            "item i=0 st=notexec",
            "oth i=2 file=2f6f7074",
        ]);
        assert_eq!(
            empty.hello,
            Some(Hello::Ok {
                limiter: Limiter::Sh,
                os: vec![],
                home: vec![],
                real_home: vec![]
            })
        );
        assert_eq!(
            empty.items,
            BTreeMap::from([(
                0,
                ItemRecord::NotExec {
                    file: vec![],
                    real: vec![]
                }
            )])
        );
        assert_eq!(empty.others, BTreeMap::from([(2, vec![other("/opt", "")])]));
    }

    #[test]
    fn a_repeated_key_or_bad_hex_drops_the_line() {
        let lines = answer(&[
            "hello v=1 v=1 ok=0",
            "item i=0 st=absent st=nopath",
            "item i=1 st=notexec file=2f6",
            "item i=2 st=notexec file=2F6F",
            "item i=3 st=notexec file=2f6g",
            "item i=4 st=absent junk",
            "item i=5  st=absent",
            "item i=6 st=notexec file=2f6f7074",
        ]);
        // UTF-8이 아닌 줄도 버립니다.
        let bytes = [
            lines,
            format!("FQ1 {NONCE} item i=7 st=notexec file=").into_bytes(),
            vec![0xff, 0xfe, b'\n'],
        ]
        .concat();
        let got = parse_answer(&bytes, NONCE);
        assert_eq!(got.hello, None);
        assert_eq!(
            got.items,
            BTreeMap::from([(
                6,
                ItemRecord::NotExec {
                    file: b"/opt".to_vec(),
                    real: vec![]
                }
            )])
        );
    }

    // 떠 있는 것의 줄 셋(바른 것과 깨진 것)을 사이사이에 섞어도 hello, path, item, oth는 섞지 않은 답과 같습니다.
    #[test]
    fn the_new_kinds_leave_the_program_records_alone() {
        let hello = hello_line("perl");
        let oth = format!("oth i=0 file={} real=", hex("/opt/demo/bin/demo"));
        let plain = parsed(&[
            hello.as_str(),
            "path src=interactive i=ok",
            "item i=0 st=absent",
            oth.as_str(),
        ]);
        let ctr = format!(
            "ctr id={} nm={} im= st= hl= rc=0 ec=0 pj= sv= wd= rv= so=",
            "a".repeat(64),
            hex("/demo-web-1")
        );
        let mixed = parsed(&[
            "dend st=ok c=1 r=0",
            hello.as_str(),
            ctr.as_str(),
            "path src=interactive i=ok",
            "repo wd= st=ok",
            "item i=0 st=absent",
            "ctr id=x",
            oth.as_str(),
        ]);
        assert_eq!(plain.hello, Some(hello_ok(Limiter::Perl)));
        assert_eq!(plain.items, BTreeMap::from([(0, ItemRecord::Absent)]));
        assert_eq!(mixed.hello, plain.hello);
        assert_eq!(mixed.path, plain.path);
        assert_eq!(mixed.items, plain.items);
        assert_eq!(mixed.others, plain.others);
        // 새 줄은 deploy에만 담깁니다: 바른 ctr 하나와 끝 기록, 깨진 줄 둘입니다.
        assert_eq!((mixed.deploy.ctrs.len(), mixed.deploy.dropped), (1, 2));
        assert!(mixed.deploy.end.is_some());
        assert_eq!(plain.deploy, Answer::default().deploy);
    }

    #[test]
    fn others_are_kept_for_every_item() {
        let got = parsed(&[
            "oth i=0 file=2f6f7074 real=2f6f7074",
            "oth i=0 file=2f6f70742f61 real=2f6f7074",
            "item i=0 st=ran file=2f6f70742f62 real= mix=:0:",
            "oth i=0 file=2f6f70742f63 real=",
            "oth i=3 file=2f6f70742f64 real=2f6f7074",
        ]);
        // 같은 실제 경로도, 제 item 뒤에 온 것도 모두 받습니다. 겹침을 거르는 것은 풀이입니다.
        let expected = BTreeMap::from([
            (
                0,
                vec![
                    other("/opt", "/opt"),
                    other("/opt/a", "/opt"),
                    other("/opt/c", ""),
                ],
            ),
            (3, vec![other("/opt/d", "/opt")]),
        ]);
        assert_eq!(got.others, expected);
        assert_eq!(got.items.len(), 1);
    }

    #[test]
    fn mix_splits_both_streams_and_one_status() {
        assert_eq!(
            split_mix("6162:0:"),
            Some(Mix {
                stdout: b"ab".to_vec(),
                stderr: vec![],
                code: 0
            })
        );
        // stdout 61 62와 stderr 65 72 72 6f 72(g-v로 옮김)가 섞이고, 상태가 가운데 끼었습니다.
        assert_eq!(
            split_mix("61mlni:3:62nimvni"),
            Some(Mix {
                stdout: b"ab".to_vec(),
                stderr: b"error".to_vec(),
                code: 3
            })
        );
        assert_eq!(
            split_mix(":124:"),
            Some(Mix {
                stdout: vec![],
                stderr: vec![],
                code: 124
            })
        );
        // 상태가 한 바이트의 두 글자 사이에 끼어도 됩니다.
        assert_eq!(
            split_mix("6:127:1"),
            Some(Mix {
                stdout: b"a".to_vec(),
                stderr: vec![],
                code: 127
            })
        );
        let ran = format!(
            "item i=0 st=ran file=2f6f7074 real= mix=:0:{}",
            hex("demo 1.2.3\n")
        );
        let got = parsed(&[ran.as_str()]);
        let mix = Mix {
            stdout: b"demo 1.2.3\n".to_vec(),
            stderr: vec![],
            code: 0,
        };
        assert_eq!(
            got.items[&0],
            ItemRecord::Ran {
                file: b"/opt".to_vec(),
                real: vec![],
                mix: Some(mix)
            }
        );
    }

    #[test]
    fn a_mix_without_one_status_is_not_split() {
        for bad in [
            "",
            "6162",
            "6162::",
            ":1234:",
            ":0:6162:1:",
            ":a:",
            "616:0:",
            "6162:0:m",
            "6162:0:w",
            "6162:0:6G",
            "61 62:0:",
            ":0",
            "0:",
        ] {
            assert_eq!(split_mix(bad), None, "{bad:?}");
        }
        // mix가 나뉘지 않거나 없어도 줄은 버리지 않고 mix만 없습니다. 파일은 찾았기 때문입니다.
        let got = parsed(&[
            "item i=0 st=ran file=2f6f7074 mix=6162",
            "item i=1 st=ran file=2f6f7074",
        ]);
        let ran = ItemRecord::Ran {
            file: b"/opt".to_vec(),
            real: vec![],
            mix: None,
        };
        assert_eq!(got.items, BTreeMap::from([(0, ran.clone()), (1, ran)]));
    }
}
