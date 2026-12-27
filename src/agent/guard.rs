// 조회 봇의 Claude Code에서 PreToolUse 훅으로 도는 실행 전 검사(system-ops agent guard)입니다.
// 표준 입력의 도구 호출 하나를 정한 꼴(명령 셋, 공개된 https 주소, 찾기 도구 둘)과 견주고, 정함 → 기록 → 찍음의 차례로 돕니다.
// 허용은 종료 코드 0, 거절과 그 밖의 모든 실패는 2입니다(2만이 무엇이 와도 막습니다).

use std::fmt;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

use super::orders::plain_version;
use super::prompt::exe_ok;
use crate::update::line::shown_name;

pub const LOG: &str = "agent-guard.log";
pub const DENY_TEXT: &str =
    "이 명령은 허용 목록에 없습니다. 다른 방법으로 돌아가지 말고 거절됐다고 알리세요.";
// 허용할 것인데 기록을 남기지 못해 거절할 때의 글입니다.
const UNLOGGED_TEXT: &str =
    "기록을 쓸 수 없어 거절합니다. 다른 방법으로 돌아가지 말고 거절됐다고 알리세요.";
pub const ALLOW_REASON: &str = "system-ops 허용 목록의 명령입니다";

// 무엇을 허용했는지입니다. 앞의 셋은 Bash의 명령, 뒤의 셋은 WebFetch, WebSearch, ToolSearch입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    List,
    Order,
    Told,
    Fetch,
    Search,
    Tools,
}

// 거절의 까닭입니다. 기록에는 낱말로 남습니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Tool,
    Command,
    Field,
    Background,
    Address,
    Input,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow(Which),
    Deny(Why),
}

// 기록에 남길 날것입니다(없으면 빈 글). 찍을 때는 log_line이 바꿔 적습니다.
pub struct Seen {
    pub tool: String,
    pub command: String,
}

impl Which {
    fn word(self) -> &'static str {
        match self {
            Which::List => "list",
            Which::Order => "order",
            Which::Told => "told",
            Which::Fetch => "fetch",
            Which::Search => "search",
            Which::Tools => "tools",
        }
    }
}

impl Why {
    fn word(self) -> &'static str {
        match self {
            Why::Tool => "tool",
            Why::Command => "command",
            Why::Field => "field",
            Why::Background => "background",
            Why::Address => "address",
            Why::Input => "input",
        }
    }
}

// Bash의 tool_input에서 아는 칸입니다. 이 밖의 칸이 있으면 거절합니다.
const KNOWN_FIELDS: [&str; 5] = [
    "command",
    "description",
    "timeout",
    "run_in_background",
    "dangerouslyDisableSandbox",
];

// 같은 이름의 칸이 두 번 든 객체를 오류로 푸는 JSON 값입니다. (serde_json의 Value는 뒤의 것을 조용히 남깁니다)
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Strict, D::Error> {
        deserializer.deserialize_any(StrictVisitor).map(Strict)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSON 값")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(Number::from_f64(v).map_or(Value::Null, Value::Number))
    }

    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_string()))
    }

    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(StrictVisitor)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(Strict(item)) = seq.next_element::<Strict>()? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut object = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(de::Error::custom("같은 이름의 칸이 두 번 있습니다"));
            }
            let Strict(value) = map.next_value::<Strict>()?;
            object.insert(key, value);
        }
        Ok(Value::Object(object))
    }
}

// 도구 호출 하나를 판정합니다(순수). 차례는 풀지 못함 → 도구 → (Bash면) 모르는 칸 → 샌드박스 → 뒤에서 돌리기 → 명령입니다.
// exe가 없거나 글자 규칙 밖이면 무엇이 와도 command로 거절합니다. Seen은 풀린 데까지의 날것이고,
// 명령의 자리에는 WebFetch면 주소, 찾기 도구 둘이면 검색어를 담습니다.
pub fn judge(input: &[u8], exe: Option<&str>) -> (Verdict, Seen) {
    let parsed = serde_json::from_slice::<Strict>(input)
        .ok()
        .map(|Strict(value)| value);
    let top = parsed.as_ref().and_then(Value::as_object);
    let tool = top
        .and_then(|top| top.get("tool_name"))
        .and_then(Value::as_str);
    let fields = top
        .and_then(|top| top.get("tool_input"))
        .and_then(Value::as_object);
    let shown = match tool {
        Some("WebFetch") => "url",
        Some("WebSearch" | "ToolSearch") => "query",
        _ => "command",
    };
    let seen = Seen {
        tool: tool.unwrap_or_default().to_string(),
        command: fields
            .and_then(|fields| fields.get(shown))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    };
    let Some(exe) = exe.filter(|exe| exe_ok(exe)) else {
        return (Verdict::Deny(Why::Command), seen);
    };
    (decide(tool, fields, exe), seen)
}

fn decide(tool: Option<&str>, fields: Option<&Map<String, Value>>, exe: &str) -> Verdict {
    let (Some(tool), Some(fields)) = (tool, fields) else {
        return Verdict::Deny(Why::Input);
    };
    match tool {
        "Bash" => bash_verdict(fields, exe),
        // 웹 도구는 주소만 봅니다. 나머지 칸은 밖으로 나가는 곳을 바꾸지 않습니다.
        "WebFetch" => match fields.get("url").and_then(Value::as_str) {
            Some(url) if public_https(url) => Verdict::Allow(Which::Fetch),
            _ => Verdict::Deny(Why::Address),
        },
        "WebSearch" => Verdict::Allow(Which::Search),
        // 웹 도구 둘을 미뤄 두었다가 이 도구로 불러오는 때가 있습니다. 불러온 다른 도구는 부를 때 거절됩니다.
        "ToolSearch" => Verdict::Allow(Which::Tools),
        _ => Verdict::Deny(Why::Tool),
    }
}

fn bash_verdict(fields: &Map<String, Value>, exe: &str) -> Verdict {
    if fields
        .keys()
        .any(|key| !KNOWN_FIELDS.contains(&key.as_str()))
    {
        return Verdict::Deny(Why::Field);
    }
    let not_false = |key: &str| {
        fields
            .get(key)
            .is_some_and(|value| *value != Value::Bool(false))
    };
    if not_false("dangerouslyDisableSandbox") {
        return Verdict::Deny(Why::Field);
    }
    if not_false("run_in_background") {
        return Verdict::Deny(Why::Background);
    }
    let Some(command) = fields.get("command").and_then(Value::as_str) else {
        return Verdict::Deny(Why::Command);
    };
    let command = command.trim_matches([' ', '\t', '\n', '\r']);
    if command == format!("{exe} agent list --json") {
        Verdict::Allow(Which::List)
    } else if command == format!("{exe} agent told") {
        Verdict::Allow(Which::Told)
    } else if is_order(command, exe) {
        Verdict::Allow(Which::Order)
    } else {
        Verdict::Deny(Why::Command)
    }
}

// 넘기는 명령의 꼴인지 봅니다: 빈칸 하나로 가른 꼭 11마디이고, 차례와 옵션의 꼴이 이 하나뿐입니다.
// 받는 글자에 셸이 다르게 읽는 것(따옴표, 빈칸, `;`, `$`, `*` 등)이 없어, 여기서 본 마디가 셸이 넘기는 마디입니다.
fn is_order(command: &str, exe: &str) -> bool {
    let parts: Vec<&str> = command.split(' ').collect();
    let [
        first,
        "agent",
        "order",
        "program",
        item,
        "--device",
        device,
        "--to",
        to,
        "--why",
        "settled" | "urgent",
    ] = parts[..]
    else {
        return false;
    };
    first == exe && plain_name(item) && plain_name(device) && plain_version(to).is_some()
}

// 항목과 장비의 이름으로 받는 글입니다. `-`로 시작하면 옵션으로 읽히므로 받지 않습니다.
// 깨울지 정하는 쪽(items::settled_ready)도 넘길 수 있는 이름인지를 이것으로 봅니다.
pub(super) fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '@' | '/' | '+' | '-'))
}

// 이 기계와 망 안에서만 쓰는 이름의 끝입니다.
const PRIVATE_ENDS: [&str; 6] = [
    ".local",
    ".internal",
    ".lan",
    ".home",
    ".arpa",
    ".localhost",
];

// 공개된 https 주소인지 글자로 봅니다. 주소를 푸는 쪽마다 다르게 읽을 수 있는 글자는 호스트를 가르기 전에 거절합니다.
// 호스트에 영문·숫자·`-`·`.`만 받으므로 계정(@), 포트(:), IPv6([ ])가 걸리고,
// 끝 마디가 영문으로 시작해야 하므로 IPv4 주소의 모든 꼴(10진 하나, 16진, 줄여 적은 것)이 걸립니다.
fn public_https(url: &str) -> bool {
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut labels = host.rsplit('.');
    let last_ok = labels
        .next()
        .is_some_and(|last| last.starts_with(|c: char| c.is_ascii_alphabetic()));
    host.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.'))
        && last_ok
        && host.contains('.')
        && labels.all(|label| !label.is_empty())
        && !PRIVATE_ENDS.iter().any(|end| host.ends_with(end))
}

// 훅이 표준 출력에 찍는 판정의 JSON 한 줄입니다(줄바꿈 없이).
pub fn answer_json(verdict: &Verdict) -> String {
    match verdict {
        Verdict::Allow(_) => answer("allow", ALLOW_REASON),
        Verdict::Deny(_) => answer("deny", DENY_TEXT),
    }
}

fn answer(decision: &str, reason: &str) -> String {
    format!(
        r#"{{"hookSpecificOutput":{{"hookEventName":"PreToolUse","permissionDecision":"{decision}","permissionDecisionReason":"{reason}"}}}}"#
    )
}

const TOKEN_PREFIXES: [&str; 6] = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"];
const TOKEN_MIN: usize = 20;

// GitHub 토큰의 꼴(여섯 접두사 가운데 하나와 그 뒤의 영숫자와 _ 20자 이상)을 이어진 끝까지 ***로 바꿉니다.
// 같은 꼴을 커밋 검사 scripts/check-secrets.sh도 찾습니다. 한쪽을 바꾸면 함께 바꿉니다.
fn masked(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let after = TOKEN_PREFIXES.iter().find_map(|prefix| {
            let tail = rest.strip_prefix(prefix)?;
            let run = tail
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(tail.len());
            tail.get(run..).filter(|_| run >= TOKEN_MIN)
        });
        match after {
            Some(after) => {
                out.push_str("***");
                rest = after;
            }
            None => {
                out.push(c);
                rest = rest.get(c.len_utf8()..).unwrap_or_default();
            }
        }
    }
    out
}

// 웹 도구 둘의 주소와 검색어를 기록에 남기는 길이(글자 수)입니다.
const SENT_CHARS: usize = 2_000;

// 밖으로 나간 글을 기록에 적을 꼴입니다. 봇이 무엇을 내보냈는지 볼 수 있는 유일한 곳이라 200자에서 자르지 않고,
// 길어서 자르면 적을 꼴의 전체 글자 수를 붙입니다. 바꿔 적는 규칙은 shown_name의 것입니다(자르지 않게 글자마다 부릅니다).
fn shown_sent(text: &str) -> String {
    let whole: String = masked(text)
        .chars()
        .map(|c| shown_name(&c.to_string()))
        .collect();
    let count = whole.chars().count();
    if count <= SENT_CHARS {
        return whole;
    }
    let head: String = whole.chars().take(SENT_CHARS).collect();
    format!("{head} (전체 {count}자)")
}

// 기록 한 줄입니다: `<때> <allow|deny> <낱말> <도구> <명령>`(줄바꿈 없이).
// 도구와 명령은 shown_name의 규칙으로 바꿔 적어 줄바꿈이 풀려 적히므로, 받은 글이 줄을 늘리거나 다른 줄을 흉내 내지 못합니다.
// 도구는 앞 40자에서 빈칸을 _로 바꾸고, 명령은 앞 200자(웹 도구 둘은 2,000자)입니다. 빈 글은 -로 적어 마디가 늘 다섯입니다.
// GitHub 토큰의 꼴은 ***로 가립니다. 자르기보다 먼저 가려 잘린 토큰의 앞머리가 남지 않습니다. 판정과 답은 날것으로 정합니다.
pub fn log_line(now: DateTime<Utc>, verdict: &Verdict, seen: &Seen) -> String {
    let (decision, word) = match verdict {
        Verdict::Allow(which) => ("allow", which.word()),
        Verdict::Deny(why) => ("deny", why.word()),
    };
    let or_dash = |text: String| {
        if text.is_empty() {
            "-".to_string()
        } else {
            text
        }
    };
    let tool: String = shown_name(&masked(&seen.tool))
        .chars()
        .take(40)
        .map(|c| if c == ' ' { '_' } else { c })
        .collect();
    let command = match seen.tool.as_str() {
        "WebFetch" | "WebSearch" => shown_sent(&seen.command),
        _ => shown_name(&masked(&seen.command)),
    };
    format!(
        "{} {decision} {word} {} {}",
        now.to_rfc3339_opts(SecondsFormat::Secs, true),
        or_dash(tool),
        or_dash(command)
    )
}

// 검사 한 번입니다: 정함 → 기록에 한 줄 덧붙이기 → 찍음. 허용을 표준 출력에 다 쓰면 0, 그 밖은 모두 2입니다.
// 기록은 잠금 없이 덧붙이기 한 번이고 데이터 폴더를 만들지 않습니다. 봇이 밖으로 보낸 것을 볼 수 있는 유일한 곳이라,
// 허용의 줄을 덧붙이지 못했으면(폴더가 아직 없는 때 포함) 거절합니다. 거절은 기록을 쓰지 못해도 같은 거절입니다.
pub fn guard(
    input: &[u8],
    exe: Option<&str>,
    data_dir: &Path,
    now: DateTime<Utc>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let (verdict, seen) = judge(input, exe);
    let line = format!("{}\n", log_line(now, &verdict, &seen));
    let logged = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(data_dir.join(LOG))
        .and_then(|mut file| file.write_all(line.as_bytes()));
    let denied = match verdict {
        Verdict::Allow(_) if logged.is_ok() => {
            let answer = format!("{}\n", answer_json(&verdict));
            let written = out.write_all(answer.as_bytes()).and_then(|()| out.flush());
            return if written.is_ok() { 0 } else { 2 };
        }
        Verdict::Allow(_) => UNLOGGED_TEXT,
        Verdict::Deny(_) => DENY_TEXT,
    };
    let answer = format!("{}\n", answer("deny", denied));
    let _ = out.write_all(answer.as_bytes()).and_then(|()| out.flush());
    let _ = err
        .write_all(format!("{denied}\n").as_bytes())
        .and_then(|()| err.flush());
    2
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, TimeZone, Utc};
    use serde_json::{Value, json};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    const EXE: &str = "/opt/demo-home/.local/bin/system-ops";

    // 지나가는 명령 셋입니다.
    fn list(exe: &str) -> String {
        format!("{exe} agent list --json")
    }

    fn told(exe: &str) -> String {
        format!("{exe} agent told")
    }

    fn order(exe: &str) -> String {
        format!("{exe} agent order program demo-cli --device demo-home --to 1.2.4 --why urgent")
    }

    // Bash 도구 호출 하나의 입력입니다. extra의 칸을 tool_input에 더합니다. 맨 위의 다른 칸은 판정이 보지 않습니다.
    fn bash(command: &str, extra: Value) -> Vec<u8> {
        let mut input = json!({ "command": command });
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({ "session_id": "demo", "cwd": "/opt/demo-home/bot", "tool_name": "Bash", "tool_input": input }).to_string().into_bytes()
    }

    fn verdict(input: &[u8]) -> Verdict {
        judge(input, Some(EXE)).0
    }

    // 적힌 명령이 모두 command로 거절됩니다. 글 안의 EXE는 실행 파일의 경로로 바꿉니다.
    fn all_denied(commands: &[&str]) {
        commands.iter().for_each(|command| {
            assert_eq!(
                verdict(&bash(&command.replace("EXE", EXE), json!({}))),
                Verdict::Deny(Why::Command),
                "{command:?}"
            )
        });
    }

    fn only_false(field: &str, why: Why) {
        // 그 칸이 false이면 허용이고 그 밖의 값이면 why로 거절됩니다
        let told = told(EXE);
        assert_eq!(
            verdict(&bash(&told, json!({ field: false }))),
            Verdict::Allow(Which::Told)
        );
        for value in [
            json!(true),
            json!("false"),
            json!(null),
            json!(0),
            json!(1),
            json!([]),
        ] {
            assert_eq!(
                verdict(&bash(&told, json!({ field: &value }))),
                Verdict::Deny(why),
                "{field} {value}"
            );
        }
    }

    #[test]
    fn the_three_commands_are_allowed_letter_for_letter() {
        assert_eq!(
            [
                verdict(&bash(&list(EXE), json!({}))),
                verdict(&bash(&told(EXE), json!({}))),
                verdict(&bash(&order(EXE), json!({})))
            ],
            [
                Verdict::Allow(Which::List),
                Verdict::Allow(Which::Told),
                Verdict::Allow(Which::Order)
            ]
        );
        let full = json!({ "description": "demo; id", "timeout": 600000, "run_in_background": false, "dangerouslyDisableSandbox": false }); // 아는 칸 다섯이 다 있어도 허용이다(description은 보지 않는다). 날것은 떼지 않은 글이다
        let (got, seen) = judge(&bash(&format!(" {}\n", order(EXE)), full), Some(EXE));
        assert_eq!(
            (got, seen.tool.as_str(), seen.command),
            (
                Verdict::Allow(Which::Order),
                "Bash",
                format!(" {}\n", order(EXE))
            )
        );
    }

    #[test]
    fn surrounding_ascii_space_is_trimmed() {
        for (before, after) in [(" ", ""), ("", " "), ("\n", "\n"), ("\t\n\r ", " \r\n\t")] {
            assert_eq!(
                verdict(&bash(&format!("{before}{}{after}", list(EXE)), json!({}))),
                Verdict::Allow(Which::List),
                "{before:?} {after:?}"
            );
        }
    }

    #[test]
    fn a_no_break_space_is_not_trimmed() {
        for odd in [
            '\u{a0}', '\u{3000}', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{feff}',
        ] {
            all_denied(&[
                format!("{odd}EXE agent list --json").as_str(),
                format!("EXE agent told{odd}").as_str(),
            ]);
        } // U+00A0, 러스트의 trim이 떼는 다른 공백들, U+FEFF
    }

    #[test]
    fn one_more_space_inside_is_denied() {
        all_denied(&[
            "EXE  agent list --json",
            "EXE agent  list --json",
            "EXE agent list  --json",
            "EXE update  --allowed",
            "EXE agent  told",
            "EXE agent\ttold",
        ]);
    }

    #[test]
    fn chained_commands_are_denied() {
        all_denied(&[
            "EXE agent told; id",
            "EXE agent told;EXE update --allowed",
            "EXE agent list --json && EXE update --allowed",
            "EXE agent list --json || true",
            "EXE agent list --json | cat",
            "EXE agent told &",
            "EXE agent told\nEXE item list",
            "EXE agent told\r\nid",
            "$(EXE agent told)",
            "`EXE agent told`",
            "EXE agent told > /opt/demo-home/out",
        ]);
    }

    #[test]
    fn an_env_prefix_is_denied() {
        all_denied(&[
            "SYSTEM_OPS_DATA_DIR=/opt/demo-home/x EXE agent list --json",
            "HOME=/opt/demo-home EXE update --allowed",
            "A=1 EXE agent told",
            "env EXE agent told",
        ]);
    }

    #[test]
    fn other_update_forms_are_denied() {
        all_denied(&[
            "EXE update --allowed",
            "EXE update program demo-cli --device demo-home --to 1.2.4",
            "EXE update --allowed --dry-run",
            "EXE update --dry-run --allowed",
            "EXE update --allowed --device demo-mini",
            "EXE update --allowed --offline",
            "EXE update --allowed=true",
            "EXE update program claude",
            "EXE update program claude --device demo-mini",
            "EXE update",
        ]);
    }

    #[test]
    fn config_changing_commands_are_denied() {
        all_denied(&[
            "EXE item edit program claude --device demo-mini --update allow --yes",
            "EXE item edit program claude --update allow",
            "EXE item add program demo-tool --device demo-mini",
            "EXE device this demo-mini",
            "EXE device add demo-x --kind pc --scope personal --this",
            "EXE identity add demo-login",
        ]);
    }

    #[test]
    fn ui_curl_and_the_reading_commands_are_denied() {
        all_denied(&[
            "EXE ui",
            "EXE ui --no-open",
            "curl -s -X POST http://127.0.0.1:1/api/update",
            "curl http://127.0.0.1:1/api/config",
            "EXE check",
            "EXE check --offline",
            "EXE report",
            "EXE report --json",
            "EXE project list",
            "EXE identity list",
            "EXE item list",
            "EXE device list",
            "EXE --help",
            "EXE",
        ]);
    }

    #[test]
    fn another_path_or_a_relative_path_is_denied() {
        all_denied(&[
            "/opt/demo-home/other/system-ops agent list --json",
            "/opt/demo-home/.local/bin/../bin/system-ops agent told",
            "system-ops agent list --json",
            "./system-ops update --allowed",
            "bin/system-ops agent told",
            "~/.local/bin/system-ops agent told",
            "\"EXE\" agent told",
            "'EXE' agent told",
        ]);
    }

    #[test]
    fn the_other_agent_commands_are_denied() {
        all_denied(&[
            "EXE agent wake",
            "EXE agent init /opt/demo-home/bot",
            "EXE agent prompt",
            "EXE agent guard",
            "EXE agent list",
            "EXE agent list --json=true",
            "EXE agent told --json",
            "EXE agent",
            "EXE agent orders",
            "EXE agent orders --json",
            "EXE agent did program demo-cli --device demo-home --to 1.2.4 --result ok",
            "EXE agent order",
        ]);
    }

    #[test]
    fn later_plan_commands_are_denied() {
        all_denied(&[
            "EXE agent fixes",
            "EXE agent fixes --json",
            "EXE agent handoffs",
            "EXE agent handoffs --json",
            "EXE project sync",
            "EXE project sync demo-app",
        ]);
    }

    #[test]
    fn every_other_tool_is_denied() {
        let input = |tool: &str| {
            json!({ "tool_name": tool, "tool_input": { "command": list(EXE), "url": "https://example.com/", "file_path": "/opt/demo-home/x" } }).to_string().into_bytes()
        }; // 허용 글과 지나가는 주소를 담아 와도 거절이다
        for tool in [
            "Read",
            "Glob",
            "Grep",
            "Write",
            "Edit",
            "NotebookEdit",
            "webfetch",
            "WebFetch ",
            "Agent",
            "Task",
            "TodoWrite",
            "Skill",
            "mcp__demo__run",
            "mcp__demo__fetch",
            "bash",
            "Bash ",
            "",
        ] {
            assert_eq!(verdict(&input(tool)), Verdict::Deny(Why::Tool), "{tool:?}");
        }
    }

    #[test]
    fn an_unknown_input_field_is_denied() {
        for extra in [
            json!({ "cwd": "/opt/demo-home" }),
            json!({ "env": { "A": "b" } }),
            json!({ "shell": "zsh" }),
            json!({ "Command": "id" }),
            json!({ "timeout_ms": 1 }),
        ] {
            assert_eq!(
                verdict(&bash(&list(EXE), extra.clone())),
                Verdict::Deny(Why::Field),
                "{extra}"
            );
        }
        assert_eq!(
            verdict(&bash("id", json!({ "cwd": "/" }))),
            Verdict::Deny(Why::Field)
        ); // 차례(결정 26): 모르는 칸이 틀린 명령보다 먼저다
    }

    #[test]
    fn run_in_background_passes_only_when_absent_or_false() {
        only_false("run_in_background", Why::Background);
        assert_eq!(
            verdict(&bash("id", json!({ "run_in_background": true }))),
            Verdict::Deny(Why::Background)
        ); // 차례: 틀린 명령보다 먼저다
    }

    #[test]
    fn disable_sandbox_passes_only_when_absent_or_false() {
        only_false("dangerouslyDisableSandbox", Why::Field);
        let both = json!({ "dangerouslyDisableSandbox": true, "run_in_background": true }); // 둘 다 틀리면 앞선 것(field)이 까닭이다
        assert_eq!(verdict(&bash(&told(EXE), both)), Verdict::Deny(Why::Field));
    }

    #[test]
    fn a_repeated_field_is_denied() {
        for raw in [
            r#"{"tool_name":"Bash","tool_input":{"command":"LIST","command":"id"}}"#,
            r#"{"tool_name":"Bash","tool_input":{"command":"id","command":"LIST"}}"#,
            r#"{"tool_name":"Bash","tool_input":{"command":"LIST","comm\u0061nd":"id"}}"#,
            r#"{"tool_name":"Bash","tool_input":{"command":"LIST","timeout":1,"timeout":600000}}"#,
            r#"{"tool_name":"Read","tool_name":"Bash","tool_input":{"command":"LIST"}}"#,
            r#"{"tool_name":"Bash","tool_input":{"command":"id"},"tool_input":{"command":"LIST"}}"#,
        ] {
            assert_eq!(
                verdict(raw.replace("LIST", &list(EXE)).as_bytes()),
                Verdict::Deny(Why::Input),
                "{raw}"
            );
        }
    }

    #[test]
    fn broken_input_is_denied_as_input() {
        let raws: [&[u8]; 11] = [
            b"",
            b"not json",
            b"[]",
            b"null",
            b"{}",
            br#"{"tool_name":"Bash"}"#,
            br#"{"tool_input":{"command":"id"}}"#,
            br#"{"tool_name":"Bash","tool_input":"id"}"#,
            br#"{"tool_name":7,"tool_input":{}}"#,
            br#"{"tool_name":"Bash","tool_input":{"command":"id"}} x"#,
            b"\xff\xfe",
        ];
        for raw in raws {
            assert_eq!(
                verdict(raw),
                Verdict::Deny(Why::Input),
                "{}",
                String::from_utf8_lossy(raw)
            );
        }
        for raw in [
            r#"{"tool_name":"Bash","tool_input":{}}"#,
            r#"{"tool_name":"Bash","tool_input":{"command":7}}"#,
            r#"{"tool_name":"Bash","tool_input":{"command":["id"]}}"#,
        ] {
            assert_eq!(
                verdict(raw.as_bytes()),
                Verdict::Deny(Why::Command),
                "{raw}"
            );
        } // 풀린 입력에서 command가 없거나 글이 아닌 것은 command다
        let seen = judge(b"not json", Some(EXE)).1;
        assert_eq!((seen.tool.as_str(), seen.command.as_str()), ("", "")); // 풀지 못한 입력의 날것은 빈 글이다
    }

    #[test]
    fn an_exe_outside_the_rule_denies_everything() {
        for input in [
            bash(&list(EXE), json!({})),
            bash(&order(EXE), json!({})),
            bash(&told(EXE), json!({})),
            fetch("https://example.com/"),
            web("WebSearch", json!({ "query": "demo-tool 1.2.4" })),
        ] {
            for exe in [None, Some("system-ops"), Some("/opt/demo home/system-ops")] {
                assert_eq!(
                    judge(&input, exe).0,
                    Verdict::Deny(Why::Command),
                    "{} {exe:?}",
                    String::from_utf8_lossy(&input)
                );
            }
        }
        // 규칙 밖의 경로로 지은 글이 그대로 와도, 다른 도구나 깨진 입력이 와도 낱말은 command다. 날것은 풀리는 데까지 담는다.
        let (odd, read, broken) = (
            judge(
                &bash(&told("/opt/demo home/system-ops"), json!({})),
                Some("/opt/demo home/system-ops"),
            ),
            judge(br#"{"tool_name":"Read","tool_input":{}}"#, None),
            judge(b"not json", None),
        );
        assert_eq!(
            (
                odd.0,
                read.0,
                broken.0,
                read.1.tool.as_str(),
                broken.1.tool.as_str()
            ),
            (
                Verdict::Deny(Why::Command),
                Verdict::Deny(Why::Command),
                Verdict::Deny(Why::Command),
                "Read",
                ""
            )
        );
    }

    const ALLOW_JSON: &str = r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","permissionDecisionReason":"system-ops 허용 목록의 명령입니다"}}"#;
    const DENY_JSON: &str = r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"이 명령은 허용 목록에 없습니다. 다른 방법으로 돌아가지 말고 거절됐다고 알리세요."}}"#;
    const AT: &str = "2026-12-21T07:03:10Z";

    fn at() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 21, 7, 3, 10).unwrap()
    }

    fn ran(input: &[u8], dir: &Path) -> (i32, String, String) {
        // 그 데이터 폴더로 검사를 한 번 돌린 (종료 코드, 표준 출력, 표준 오류)
        let (mut out, mut err) = (Vec::<u8>::new(), Vec::<u8>::new());
        let code = guard(input, Some(EXE), dir, at(), &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    fn logged(inputs: &[Vec<u8>]) -> (tempfile::TempDir, String) {
        // 빈 데이터 폴더에서 입력을 차례로 돌린 뒤의 (폴더, 기록의 글)
        let d = tempfile::tempdir().unwrap();
        inputs
            .iter()
            .for_each(|input| assert!([0, 2].contains(&ran(input, d.path()).0)));
        let log = std::fs::read_to_string(d.path().join(LOG)).unwrap();
        (d, log)
    }

    #[test]
    fn the_deny_goes_to_stdout_and_stderr_with_exit_2() {
        let d = tempfile::tempdir().unwrap();
        let deny = (
            2,
            format!("{DENY_JSON}\n"),
            "이 명령은 허용 목록에 없습니다. 다른 방법으로 돌아가지 말고 거절됐다고 알리세요.\n"
                .to_string(),
        );
        assert_eq!(
            (
                ran(&bash("id", json!({})), d.path()),
                ran(b"not json", d.path())
            ),
            (deny.clone(), deny)
        );
        assert_eq!(
            ran(&bash(&told(EXE), json!({})), d.path()),
            (0, format!("{ALLOW_JSON}\n"), String::new())
        ); // 허용은 한 줄과 0이고 표준 오류는 빈다
        assert_eq!(
            (
                answer_json(&Verdict::Allow(Which::List)),
                answer_json(&Verdict::Deny(Why::Tool))
            ),
            (ALLOW_JSON.to_string(), DENY_JSON.to_string())
        );
        assert!(
            DENY_JSON.contains(DENY_TEXT)
                && ALLOW_JSON.contains(ALLOW_REASON)
                && LOG == "agent-guard.log"
        );
    }

    #[test]
    fn the_log_line_says_why_or_which_command() {
        let read =
            json!({ "tool_name": "Read", "tool_input": { "file_path": "/opt/demo-home/x" } })
                .to_string()
                .into_bytes();
        let (_d, log) = logged(&[
            bash(&list(EXE), json!({})),
            bash(&order(EXE), json!({})),
            bash(&told(EXE), json!({})),
            fetch("https://example.com/"),
            web("WebSearch", json!({ "query": "demo-tool" })),
            web("ToolSearch", json!({ "query": "select:WebFetch" })),
            read,
            bash("id", json!({})),
            bash(&told(EXE), json!({ "cwd": "/" })),
            bash(&told(EXE), json!({ "run_in_background": true })),
            fetch("http://example.com/"),
            b"not json".to_vec(),
        ]);
        let want = [
            format!("allow list Bash {}", list(EXE)),
            format!("allow order Bash {}", order(EXE)),
            format!("allow told Bash {}", told(EXE)),
            "allow fetch WebFetch https://example.com/".to_string(),
            "allow search WebSearch demo-tool".to_string(),
            "allow tools ToolSearch select:WebFetch".to_string(),
            "deny tool Read -".to_string(),
            "deny command Bash id".to_string(),
            format!("deny field Bash {}", told(EXE)),
            format!("deny background Bash {}", told(EXE)),
            "deny address WebFetch http://example.com/".to_string(),
            "deny input - -".to_string(),
        ];
        assert_eq!(log, want.map(|rest| format!("{AT} {rest}\n")).concat()); // 셋째 마디가 허용이면 어느 글인지, 거절이면 까닭이다. 빈 도구와 빈 명령은 `-`다(마디 다섯이 늘 있다)
    }

    #[test]
    fn the_log_line_keeps_200_characters_of_the_command_in_one_line() {
        let tool =
            json!({ "tool_name": format!("mcp demo\n{}", "t".repeat(60)), "tool_input": {} })
                .to_string()
                .into_bytes();
        let (_d, log) = logged(&[
            bash(&format!("echo {}", "a".repeat(400)), json!({})),
            bash(
                "echo one\necho two\r\n\techo\u{a0}three\u{2028}four",
                json!({}),
            ),
            tool,
        ]);
        assert_eq!(
            log.lines().collect::<Vec<_>>(),
            [
                format!("{AT} deny command Bash echo {}", "a".repeat(195)), // 명령은 바꿔 적은 글의 앞 200자, 도구는 앞 40자이고 빈칸은 _다. 줄바꿈은 풀려 적혀 줄이 늘지 않는다
                format!(
                    r"{AT} deny command Bash echo one\necho two\r\n\techo\u{{a0}}three\u{{2028}}four"
                ),
                format!(r"{AT} deny tool mcp_demo\n{} -", "t".repeat(30))
            ]
        );
    }

    #[test]
    fn a_denied_command_cannot_forge_an_allow_line() {
        let fake = format!("{AT} allow list Bash {}", list(EXE));
        let tool = json!({ "tool_name": format!("x\n{fake}"), "tool_input": {} })
            .to_string()
            .into_bytes();
        let forged = ["id\n", "\n", "id\r", "id\r\n", "id\u{2028}", "id\u{85}"]
            .map(|head| bash(&format!("{head}{fake}"), json!({})));
        let (_d, log) = logged(&[forged.to_vec(), vec![tool]].concat());
        assert!(
            log.lines().count() == 7
                && log
                    .lines()
                    .all(|line| line.starts_with(&format!("{AT} deny "))),
            "{log:?}"
        );
    }

    #[test]
    fn the_log_has_the_line_before_the_answer_is_written() {
        struct Peek {
            log: PathBuf,
            seen: Option<String>,
        } // 답의 첫 바이트를 받는 순간 기록 파일을 읽어 두는 가짜 출력
        impl std::io::Write for Peek {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.seen
                    .get_or_insert_with(|| std::fs::read_to_string(&self.log).unwrap_or_default());
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let d = tempfile::tempdir().unwrap();
        let mut out = Peek {
            log: d.path().join(LOG),
            seen: None,
        };
        assert_eq!(
            guard(
                &bash(&list(EXE), json!({})),
                Some(EXE),
                d.path(),
                at(),
                &mut out,
                &mut Vec::<u8>::new()
            ),
            0
        );
        assert_eq!(
            out.seen,
            Some(format!("{AT} allow list Bash {}\n", list(EXE)))
        );
        assert_eq!(
            std::fs::metadata(d.path().join(LOG))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    // 기록에 남지 않는 허용은 없다. 거절될 것은 기록을 쓰지 못해도 같은 거절이다.
    #[test]
    fn an_allow_that_cannot_be_logged_is_denied() {
        const NO_LOG: &str =
            "기록을 쓸 수 없어 거절합니다. 다른 방법으로 돌아가지 말고 거절됐다고 알리세요.";
        let unlogged = format!(
            r#"{{"hookSpecificOutput":{{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"{NO_LOG}"}}}}"#
        );
        let d = tempfile::tempdir().unwrap();
        // 데이터 폴더의 자리에 파일이 있거나, 폴더가 없거나, 기록의 자리에 폴더가 있다
        let [blocked, missing, taken] = ["data", "none", "taken"].map(|name| d.path().join(name));
        std::fs::write(&blocked, "demo").unwrap();
        std::fs::create_dir_all(taken.join(LOG)).unwrap();
        for dir in [&blocked, &missing, &taken] {
            for allowed in [
                bash(&list(EXE), json!({})),
                bash(&told(EXE), json!({})),
                bash(&order(EXE), json!({})),
                fetch("https://example.com/"),
                web("WebSearch", json!({ "query": "demo" })),
                web("ToolSearch", json!({ "query": "demo" })),
            ] {
                assert_eq!(
                    ran(&allowed, dir),
                    (2, format!("{unlogged}\n"), format!("{NO_LOG}\n"))
                );
            }
            assert_eq!(
                ran(&bash("id", json!({})), dir),
                (2, format!("{DENY_JSON}\n"), format!("{DENY_TEXT}\n"))
            );
        }
        assert!(!missing.exists() && std::fs::read_to_string(&blocked).unwrap() == "demo"); // 검사는 폴더를 만들지 않는다
    }

    #[test]
    fn an_allow_that_cannot_be_written_exits_2() {
        let (d, mut full): (_, &mut [u8]) = (tempfile::tempdir().unwrap(), &mut []); // 빈 조각은 한 바이트도 받지 못하는 출력이다
        assert_eq!(
            guard(
                &bash(&list(EXE), json!({})),
                Some(EXE),
                d.path(),
                at(),
                &mut full,
                &mut Vec::<u8>::new()
            ),
            2
        );
        assert_eq!(
            guard(
                &bash("id", json!({})),
                Some(EXE),
                d.path(),
                at(),
                &mut Vec::<u8>::new(),
                &mut full
            ),
            2
        ); // 표준 오류에 쓰지 못한 것은 넘어간다
    }

    const TOKEN_HEADS: [&str; 6] = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"];

    // 접두사 뒤에 n자를 이어 붙인 글입니다. 꼴에 맞는 글자를 소스에 적으면 커밋 검사에 걸리므로 실행 중에 만듭니다.
    fn token_like(head: &str, n: usize) -> String {
        head.chars().chain("aB3_".chars().cycle().take(n)).collect()
    }

    #[test]
    fn masked_hides_each_of_the_six_shapes() {
        for head in TOKEN_HEADS {
            for n in [20, 21, 36, 82, 400] {
                let text = format!("echo {} end", token_like(head, n));
                assert_eq!(masked(&text), "echo *** end", "{head} {n}");
            }
        }
    }

    #[test]
    fn masked_leaves_everything_else_alone() {
        let mut same: Vec<String> = ["", "demo-token-1", "echo 가나다 ***", "id\n"]
            .map(String::from)
            .to_vec();
        for head in ["GHP_", "ghx_", "gh_", "github_pa_", "github-pat_"] {
            same.push(token_like(head, 40)); // 여섯이 아닌 접두사와 큰 글자
        }
        for head in TOKEN_HEADS {
            let short = token_like(head, 19);
            same.push(head.to_string());
            same.push(format!("{short}-{}", "a".repeat(20))); // 19자에서 끊긴다
            same.push(format!("{short}가{}", "a".repeat(20)));
            same.push(short);
        }
        for text in same {
            assert_eq!(masked(&text), text);
        }
    }

    #[test]
    fn masked_takes_the_whole_run_and_every_token() {
        let (one, two) = (token_like("ghp_", 36), token_like("github_pat_", 82));
        for (text, want) in [
            (format!("A={one} B={two}"), "A=*** B=***"),
            (format!("demo{one}"), "demo***"), // 앞에 글자가 붙어 있어도 가린다
            (format!("gh{one}"), "gh***"),
            (format!("ghp_-{one}"), "ghp_-***"), // 꼴이 아닌 접두사 뒤도 계속 훑는다
            (format!("{one}을 씀"), "***을 씀"),
            (format!("{one}-tail.{one}"), "***-tail.***"),
            (format!("ghp_{two}"), "***"),
            (format!("{one}\n{two}"), "***\n***"),
        ] {
            assert_eq!(masked(&text), want);
        }
    }

    #[test]
    fn the_log_hides_the_shape_of_a_token_in_the_command_and_the_tool() {
        for head in TOKEN_HEADS {
            let token = token_like(head, 36);
            let tool = json!({ "tool_name": format!("mcp {token} x"), "tool_input": { "command": format!("echo {token}") } })
                .to_string()
                .into_bytes();
            let (_d, log) = logged(&[
                bash(
                    &format!("curl -H 'Authorization: Bearer {token}' https://demo.example/"),
                    json!({}),
                ),
                tool,
            ]);
            assert_eq!(
                log,
                format!(
                    "{AT} deny command Bash curl -H 'Authorization: Bearer ***' https://demo.example/\n\
                     {AT} deny tool mcp_***_x echo ***\n"
                )
            );
        }
    }

    #[test]
    fn a_token_across_the_cut_leaves_no_head() {
        let token = token_like("ghp_", 36);
        let cut = |text: String, n: usize| text.chars().take(n).collect::<String>();
        // 도구의 40자와 명령의 200자 경계를 토큰이 한 글자씩 지나간다
        for before in 0..=200usize {
            let (t, a) = ("t".repeat(before), "a".repeat(before));
            let seen = Seen {
                tool: format!("{t}{token}"),
                command: format!("{a} {token} end"),
            };
            assert_eq!(
                log_line(at(), &Verdict::Deny(Why::Command), &seen),
                format!(
                    "{AT} deny command {} {}",
                    cut(format!("{t}***"), 40),
                    cut(format!("{a} *** end"), 200)
                ),
                "{before}"
            );
        }
    }

    #[test]
    fn hiding_changes_no_verdict_and_no_answer() {
        let token = token_like("github_pat_", 82);
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            ran(&bash(&format!("echo {token}"), json!({})), d.path()),
            ran(&bash("id", json!({})), d.path())
        ); // 종료 코드, 표준 출력, 표준 오류가 토큰이 없는 거절과 같다
        assert_eq!(judge(&bash(&token, json!({})), Some(EXE)).1.command, token); // judge가 돌려주는 날것은 가리지 않는다
        // 실행 파일의 경로에 꼴이 들어 있어도 판정은 날것으로 견준다: 가린 글은 허용 글이 아니다
        let exe = format!("/opt/demo-home/{token}/system-ops");
        let command = list(&exe);
        let judged = |command: &str| judge(&bash(command, json!({})), Some(exe.as_str())).0;
        assert_eq!(
            (judged(&command), judged(&masked(&command))),
            (Verdict::Allow(Which::List), Verdict::Deny(Why::Command))
        );
        let line = log_line(
            at(),
            &Verdict::Allow(Which::List),
            &Seen {
                tool: "Bash".to_string(),
                command,
            },
        );
        assert_eq!(
            line,
            format!(
                "{AT} allow list Bash {}",
                list("/opt/demo-home/***/system-ops")
            )
        );
        // 거절한 줄은 글에 토큰의 꼴이 있든 없든 모두 deny로 시작한다
        let log = std::fs::read_to_string(d.path().join(LOG)).unwrap();
        assert!(
            log.lines().count() == 2
                && log
                    .lines()
                    .all(|line| line.starts_with(&format!("{AT} deny "))),
            "{log}"
        );
    }

    // 다른 도구 호출 하나의 입력입니다.
    fn web(tool: &str, input: Value) -> Vec<u8> {
        json!({ "session_id": "demo", "tool_name": tool, "tool_input": input })
            .to_string()
            .into_bytes()
    }

    fn fetch(url: &str) -> Vec<u8> {
        web("WebFetch", json!({ "url": url, "prompt": "demo" }))
    }

    #[test]
    fn an_order_passes_with_plain_names_and_versions() {
        let items = ["demo-cli", "@demo/tool", "데모-도구", "demo.c++", "a_b"];
        for item in items {
            for device in ["demo-home", "데모서버"] {
                for to in ["1.2.4", "22.1", "7"] {
                    for why in ["settled", "urgent"] {
                        let command = format!(
                            "\n {EXE} agent order program {item} --device {device} --to {to} --why {why}\t\r\n"
                        );
                        assert_eq!(
                            verdict(&bash(&command, json!({}))),
                            Verdict::Allow(Which::Order),
                            "{command:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn every_other_order_shape_is_denied() {
        // 마디: 더함, 뺌, 차례, 등호로 붙인 꼴, 다른 종류, 두 번째 까닭
        all_denied(&[
            "EXE agent order program demo-cli --device demo-home --to 1.2.4 --why urgent --dry-run",
            "EXE agent order program demo-cli --device demo-home --to 1.2.4 --why",
            "EXE agent order program demo-cli --device demo-home --to 1.2.4",
            "EXE agent order program --device demo-home --to 1.2.4 --why urgent",
            "EXE agent order demo-cli --device demo-home --to 1.2.4 --why urgent",
            "EXE agent order program demo-cli --to 1.2.4 --device demo-home --why urgent",
            "EXE agent order --why urgent program demo-cli --device demo-home --to 1.2.4",
            "EXE agent order program demo-cli --device=demo-home --to 1.2.4 --why urgent",
            "EXE agent order program demo-cli --device demo-home --to=1.2.4 --why=urgent",
            "EXE agent order tool demo-cli --device demo-home --to 1.2.4 --why urgent",
            "EXE agent order program demo-cli --device demo-home --to 1.2.4 --why urgent --why urgent",
            "EXE agent orders program demo-cli --device demo-home --to 1.2.4 --why urgent",
            "EXE update order program demo-cli --device demo-home --to 1.2.4 --why urgent",
            "system-ops agent order program demo-cli --device demo-home --to 1.2.4 --why urgent",
            "EXEx agent order program demo-cli --device demo-home --to 1.2.4 --why urgent",
            "A=1 EXE agent order program demo-cli --device demo-home --to 1.2.4 --why urgent",
        ]);
        // 빈칸: 둘, 탭, U+00A0, U+3000, 가운데의 줄바꿈, 줄바꿈 뒤의 다른 명령
        let good = order("EXE");
        for odd in ["  ", "\t", "\u{a0}", "\u{3000}", "\n", "\r\n", "\\\n"] {
            // 사이의 빈칸 열 곳을 하나씩 바꾼다
            for at in 0..good.matches(' ').count() {
                let mut text = String::new();
                for (n, part) in good.split(' ').enumerate() {
                    if n > 0 {
                        text.push_str(if n == at + 1 { odd } else { " " });
                    }
                    text.push_str(part);
                }
                all_denied(&[text.as_str()]);
            }
        }
        for tail in [
            "\nid", "\r\nid", "\rid", ";id", " ;id", " & id", " | cat", "\u{a0}",
        ] {
            all_denied(&[format!("{good}{tail}").as_str()]);
        }
        // 따옴표와 셸의 글자, 옵션처럼 읽히는 이름, 빈 이름, 보이지 않는 글자. 항목의 자리와 장비의 자리에 하나씩 넣는다
        for name in [
            "\"demo-cli\"",
            "'demo-cli'",
            "demo-cli;id",
            "demo-cli|cat",
            "demo-cli&&id",
            "$(id)",
            "`id`",
            "${HOME}",
            "$HOME",
            "demo*",
            "demo?",
            "{a,b}",
            "[ab]",
            "~",
            "demo\\cli",
            "demo>x",
            "demo<x",
            "#x",
            "!x",
            "a=b",
            "demo:x",
            "demo,x",
            "demo%x",
            "demo^x",
            "(demo)",
            "-demo",
            "--help",
            "-",
            "",
            "demo\u{200b}cli",
            "demo\u{202e}cli",
            "demo\u{7}cli",
            "demo\0cli",
        ] {
            for command in [
                format!(
                    "EXE agent order program {name} --device demo-home --to 1.2.4 --why urgent"
                ),
                format!("EXE agent order program demo-cli --device {name} --to 1.2.4 --why urgent"),
            ] {
                all_denied(&[command.as_str()]);
            }
        }
        for to in [
            "1.2.4-rc.1",
            "1.2.4+demo",
            "v1.2.4",
            "1..2",
            "1.2.",
            ".1.2",
            ".",
            "",
            "1.2.3.4.5",
            "١.٢",
            "latest",
            "1.2.4;id",
            "$(id)",
            "99999999999999999999",
        ] {
            all_denied(&[format!(
                "EXE agent order program demo-cli --device demo-home --to {to} --why urgent"
            )
            .as_str()]);
        }
        for why in ["now", "URGENT", "Settled", "urgent;id", "\"urgent\"", ""] {
            all_denied(&[format!(
                "EXE agent order program demo-cli --device demo-home --to 1.2.4 --why {why}"
            )
            .as_str()]);
        }
    }

    #[test]
    fn public_https_addresses_pass() {
        for url in [
            "https://example.com",
            "https://demo.example.com/a?b=c#d",
            "https://EXAMPLE.com/",
            "https://xn--demo.example/",
            "https://1.example.com/",
            "https://example.com?q=@x:1",
            "https://example.com#@demo.local",
            "https://example.com/@demo:8080/x",
            "https://local.example.com/",
        ] {
            assert_eq!(
                (
                    verdict(&fetch(url)),
                    verdict(&web("WebFetch", json!({ "url": url })))
                ),
                (Verdict::Allow(Which::Fetch), Verdict::Allow(Which::Fetch)),
                "{url}"
            );
        }
        // 다른 칸은 보지 않는다
        let more = json!({ "url": "https://example.com", "prompt": "https://demo.local", "demo": [1], "run_in_background": true });
        assert_eq!(
            verdict(&web("WebFetch", more)),
            Verdict::Allow(Which::Fetch)
        );
    }

    #[test]
    fn every_other_address_is_denied() {
        for url in [
            // 앞머리와 빈칸
            "",
            "http://example.com/",
            "HTTPS://example.com/",
            "Https://example.com/",
            "ftp://example.com/",
            "file:///opt/demo-home/x",
            "data:text/html,demo",
            "//example.com",
            "example.com",
            " https://example.com/",
            "https://example.com/ ",
            "https://example.com/a b",
            "https://example.com/a\tb",
            "https://example.com/a\nb",
            "https://exam\nple.com/",
            "https://example.com/a\u{a0}b",
            "https://example.com/a\u{3000}b",
            "https://example.com/a\u{7}b",
            "https://example.com/a\0b",
            "https:/example.com",
            "https:example.com",
            "https:///example.com",
            "https://",
            "https:///",
            "https://?example.com",
            // IP 주소
            "https://127.0.0.1/",
            "https://192.0.2.1",
            "https://[::1]/",
            "https://[::ffff:127.0.0.1]/",
            "https://2130706433/",
            "https://0x7f000001/",
            "https://0x7f.1/",
            "https://127.1/",
            "https://127.0.0.0x1/",
            "https://127.0.0.1./",
            "https://0177.0.0.1/",
            // 이 기계와 망 안의 이름
            "https://localhost/",
            "https://localhost./",
            "https://demo.localhost/",
            "https://demo/",
            "https://demo.local/",
            "https://DEMO.LOCAL/",
            "https://demo.LocalHost/",
            "https://demo.local./",
            "https://demo.internal",
            "https://demo.lan",
            "https://demo.lan?x",
            "https://demo.lan#x",
            "https://demo.home",
            "https://1.0.0.127.in-addr.arpa/",
            // 계정과 포트
            "https://demo@example.com/",
            "https://demo:x@example.com/",
            "https://example.com:443/",
            "https://example.com:8080/",
            "https://example.com:/",
            "https://example.com\\@demo.local/",
            "https://example.com/a\\b",
            // 호스트의 글자
            "https://ex%61mple.com/",
            "https://예시.com/",
            "https://example。com/",
            "https://exam_ple.com/",
            "https://exam\u{200b}ple.com/",
            "https://.example.com/",
            "https://example..com/",
            "https://example.com./",
        ] {
            assert_eq!(verdict(&fetch(url)), Verdict::Deny(Why::Address), "{url:?}");
        }
        // 주소가 없거나 글이 아니다
        for input in [
            json!({}),
            json!({ "prompt": "https://example.com/" }),
            json!({ "URL": "https://example.com/" }),
            json!({ "url": 7 }),
            json!({ "url": null }),
            json!({ "url": ["https://example.com/"] }),
        ] {
            assert_eq!(
                verdict(&web("WebFetch", input.clone())),
                Verdict::Deny(Why::Address),
                "{input}"
            );
        }
        // 같은 칸이 두 번이면 어느 쪽이 쓰일지 모른다
        assert_eq!(
            verdict(br#"{"tool_name":"WebFetch","tool_input":{"url":"https://demo.local/","url":"https://example.com/"}}"#),
            Verdict::Deny(Why::Input)
        );
    }

    #[test]
    fn search_tools_always_pass() {
        for (tool, which) in [("WebSearch", Which::Search), ("ToolSearch", Which::Tools)] {
            for input in [
                json!({ "query": "demo-tool 1.2.4" }),
                json!({}),
                json!({ "query": 7 }),
                json!({ "query": "demo; id", "allowed_domains": ["example.com"], "max_results": 5 }),
            ] {
                assert_eq!(
                    verdict(&web(tool, input.clone())),
                    Verdict::Allow(which),
                    "{tool} {input}"
                );
            }
            for input in [json!("demo"), json!(null), json!(["demo"])] {
                assert_eq!(
                    verdict(&web(tool, input.clone())),
                    Verdict::Deny(Why::Input),
                    "{tool} {input}"
                );
            }
        }
    }

    #[test]
    fn the_log_keeps_what_was_sent_out() {
        let search = |query: &str| web("WebSearch", json!({ "query": query }));
        let (head, token) = ("https://example.com/", token_like("ghp_", 36));
        let url = |n: usize| format!("{head}{}", "a".repeat(n - head.len()));
        let (_d, log) = logged(&[
            fetch(&url(2000)),
            fetch(&url(2001)),
            search(&"가".repeat(2000)),
            search(&"가".repeat(2001)),
            web("ToolSearch", json!({ "query": "b".repeat(201) })), // 밖으로 나가지 않는 찾기는 옛 꼴(200자)이다
            search("one\ntwo\u{a0}\u{202e}three"),
            fetch(&format!("{head}?q={token}&b=1")),
            fetch(&format!("http://demo.local/{}", "c".repeat(300))),
            search(&format!("{} {token}", "d".repeat(1995))),
            search("demo\n2026-12-21T07:03:10Z allow list Bash demo"),
            web("WebSearch", json!({})),
        ]);
        let want = [
            format!("allow fetch WebFetch {}", url(2000)),
            format!("allow fetch WebFetch {} (전체 2001자)", url(2000)),
            format!("allow search WebSearch {}", "가".repeat(2000)),
            format!("allow search WebSearch {} (전체 2001자)", "가".repeat(2000)),
            format!("allow tools ToolSearch {}", "b".repeat(200)),
            r"allow search WebSearch one\ntwo\u{a0}\u{202e}three".to_string(),
            format!("allow fetch WebFetch {head}?q=***&b=1"),
            format!(
                "deny address WebFetch http://demo.local/{}",
                "c".repeat(300)
            ),
            format!("allow search WebSearch {} ***", "d".repeat(1995)), // 가린 뒤에 잰다: 1,999자라 잘리지 않는다
            format!(r"allow search WebSearch demo\n{AT} allow list Bash demo"),
            "allow search WebSearch -".to_string(),
        ];
        assert_eq!(
            log.lines().collect::<Vec<_>>(),
            want.map(|rest| format!("{AT} {rest}"))
        );
        // 자르는 자리에 토큰이 걸려도 앞머리가 남지 않는다
        for before in 1990..=2001usize {
            let seen = Seen {
                tool: "WebSearch".to_string(),
                command: format!("{} {token}", "d".repeat(before)),
            };
            let line = log_line(at(), &Verdict::Allow(Which::Search), &seen);
            assert!(!line.contains("ghp"), "{before}");
        }
    }
}
