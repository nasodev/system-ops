// Claude Code의 PreToolUse 훅으로 도는 실행 전 검사(system-ops agent guard)입니다.
// 표준 입력의 도구 호출 하나를 허용 글 셋(allow.rs)과 글자 그대로 견주고, 정함 → 기록 → 찍음의 차례로 돕니다.
// 허용은 종료 코드 0, 거절과 그 밖의 모든 실패는 2입니다(2만이 무엇이 와도 막습니다).

use std::fmt;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

use super::allow::{UPDATE_TIMEOUT_MS, allowed, exe_ok};
use crate::update::line::shown_name;

pub const LOG: &str = "agent-guard.log";
pub const DENY_TEXT: &str =
    "이 명령은 허용 목록에 없습니다. 다른 방법으로 돌아가지 말고 거절됐다고 알리세요.";
pub const ALLOW_REASON: &str = "system-ops 허용 목록의 명령입니다";

// 허용한 글이 셋 가운데 어느 것인지입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    List,
    Update,
    Told,
}

// 거절의 까닭입니다. 기록에는 낱말로 남습니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Tool,
    Command,
    Field,
    Background,
    Timeout,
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
            Which::Update => "update",
            Which::Told => "told",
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
            Why::Timeout => "timeout",
            Why::Input => "input",
        }
    }
}

// tool_input에서 아는 칸입니다. 이 밖의 칸이 있으면 거절합니다.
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

// 도구 호출 하나를 판정합니다(순수). 차례는 풀지 못함 → 도구 → 모르는 칸 → 샌드박스 → 뒤에서 돌리기 → 명령 → timeout입니다.
// exe가 없거나 글자 규칙 밖이면 무엇이 와도 command로 거절합니다. Seen은 풀린 데까지의 날것입니다.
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
    let seen = Seen {
        tool: tool.unwrap_or_default().to_string(),
        command: fields
            .and_then(|fields| fields.get("command"))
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
    if tool != "Bash" {
        return Verdict::Deny(Why::Tool);
    }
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
    let texts = allowed(exe);
    let which = if command == texts.list {
        Which::List
    } else if command == texts.update {
        Which::Update
    } else if command == texts.told {
        Which::Told
    } else {
        return Verdict::Deny(Why::Command);
    };
    if which == Which::Update
        && fields.get("timeout").and_then(Value::as_u64) != Some(UPDATE_TIMEOUT_MS)
    {
        return Verdict::Deny(Why::Timeout);
    }
    Verdict::Allow(which)
}

// 훅이 표준 출력에 찍는 판정의 JSON 한 줄입니다(줄바꿈 없이).
pub fn answer_json(verdict: &Verdict) -> String {
    let (decision, reason) = match verdict {
        Verdict::Allow(_) => ("allow", ALLOW_REASON),
        Verdict::Deny(_) => ("deny", DENY_TEXT),
    };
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

// 기록 한 줄입니다: `<때> <allow|deny> <낱말> <도구> <명령>`(줄바꿈 없이).
// 도구와 명령은 shown_name으로 바꿔 적어 줄바꿈이 풀려 적히므로, 받은 글이 줄을 늘리거나 다른 줄을 흉내 내지 못합니다.
// 도구는 앞 40자에서 빈칸을 _로 바꾸고, 명령은 앞 200자입니다. 빈 글은 -로 적어 마디가 늘 다섯입니다.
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
    format!(
        "{} {decision} {word} {} {}",
        now.to_rfc3339_opts(SecondsFormat::Secs, true),
        or_dash(tool),
        or_dash(shown_name(&masked(&seen.command)))
    )
}

// 기록에 `now - within`부터 now까지의 때로 목록 읽기(list)를 허용한 줄이 하나라도 있는지 봅니다.
pub fn allowed_list_within(log: &str, now: DateTime<Utc>, within: chrono::Duration) -> bool {
    log.lines().any(|line| {
        let mut parts = line.split(' ');
        let (Some(at), Some("allow"), Some("list")) = (parts.next(), parts.next(), parts.next())
        else {
            return false;
        };
        DateTime::parse_from_rfc3339(at).is_ok_and(|at| {
            let at = at.with_timezone(&Utc);
            now - within <= at && at <= now
        })
    })
}

// 검사 한 번입니다: 정함 → 기록에 한 줄 덧붙이기 → 찍음. 허용을 표준 출력에 다 쓰면 0, 그 밖은 모두 2입니다.
// 기록은 잠금 없이 덧붙이기 한 번이고 데이터 폴더를 만들지 않습니다. 쓰지 못해도 판정은 그대로입니다.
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
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(data_dir.join(LOG))
    {
        let _ = file.write_all(line.as_bytes());
    }
    let answer = format!("{}\n", answer_json(&verdict));
    match verdict {
        Verdict::Allow(_) => {
            if out.write_all(answer.as_bytes()).is_ok() && out.flush().is_ok() {
                0
            } else {
                2
            }
        }
        Verdict::Deny(_) => {
            let _ = out.write_all(answer.as_bytes()).and_then(|()| out.flush());
            let _ = err
                .write_all(format!("{DENY_TEXT}\n").as_bytes())
                .and_then(|()| err.flush());
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::allow::allowed;
    use chrono::{DateTime, TimeZone, Utc};
    use serde_json::{Value, json};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    const EXE: &str = "/opt/demo-home/.local/bin/system-ops";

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
        let told = allowed(EXE).told;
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
        let a = allowed(EXE);
        assert_eq!(
            [
                verdict(&bash(&a.list, json!({}))),
                verdict(&bash(&a.update, json!({ "timeout": 600000 }))),
                verdict(&bash(&a.told, json!({})))
            ],
            [
                Verdict::Allow(Which::List),
                Verdict::Allow(Which::Update),
                Verdict::Allow(Which::Told)
            ]
        );
        let full = json!({ "description": "demo; id", "timeout": 600000, "run_in_background": false, "dangerouslyDisableSandbox": false }); // 아는 칸 다섯이 다 있어도 허용이다(description은 보지 않는다). 날것은 떼지 않은 글이다
        let (got, seen) = judge(&bash(&format!(" {}\n", a.update), full), Some(EXE));
        assert_eq!(
            (got, seen.tool.as_str(), seen.command),
            (
                Verdict::Allow(Which::Update),
                "Bash",
                format!(" {}\n", a.update)
            )
        );
    }

    #[test]
    fn surrounding_ascii_space_is_trimmed() {
        for (before, after) in [(" ", ""), ("", " "), ("\n", "\n"), ("\t\n\r ", " \r\n\t")] {
            assert_eq!(
                verdict(&bash(
                    &format!("{before}{}{after}", allowed(EXE).list),
                    json!({})
                )),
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
            json!({ "tool_name": tool, "tool_input": { "command": allowed(EXE).list, "file_path": "/opt/demo-home/x" } }).to_string().into_bytes()
        }; // 허용 글을 담아 와도 거절이다
        for tool in [
            "Read",
            "Glob",
            "Grep",
            "Write",
            "Edit",
            "NotebookEdit",
            "WebFetch",
            "WebSearch",
            "Agent",
            "Task",
            "TodoWrite",
            "ToolSearch",
            "Skill",
            "mcp__demo__run",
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
                verdict(&bash(&allowed(EXE).list, extra.clone())),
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
        assert_eq!(
            verdict(&bash(&allowed(EXE).told, both)),
            Verdict::Deny(Why::Field)
        );
    }

    #[test]
    fn update_needs_the_600000_timeout() {
        let a = allowed(EXE);
        for extra in [
            json!({}),
            json!({ "timeout": 599999 }),
            json!({ "timeout": 600001 }),
            json!({ "timeout": 120000 }),
            json!({ "timeout": "600000" }),
            json!({ "timeout": 600000.0 }),
            json!({ "timeout": 600000.5 }),
            json!({ "timeout": -600000 }),
            json!({ "timeout": null }),
        ] {
            assert_eq!(
                verdict(&bash(&a.update, extra.clone())),
                Verdict::Deny(Why::Timeout),
                "{extra}"
            );
        }
        for extra in [
            json!({}),
            json!({ "timeout": 1 }),
            json!({ "timeout": "demo" }),
        ] {
            assert_eq!(
                (
                    verdict(&bash(&a.list, extra.clone())),
                    verdict(&bash(&a.told, extra))
                ),
                (Verdict::Allow(Which::List), Verdict::Allow(Which::Told))
            );
        } // 다른 두 글은 timeout을 보지 않는다
        assert_eq!(
            verdict(&bash("id", json!({ "timeout": 600000 }))),
            Verdict::Deny(Why::Command)
        ); // 차례: 틀린 명령이 timeout보다 먼저다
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
                verdict(raw.replace("LIST", &allowed(EXE).list).as_bytes()),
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
        let a = allowed(EXE);
        for (command, extra) in [
            (&a.list, json!({})),
            (&a.update, json!({ "timeout": 600000 })),
            (&a.told, json!({})),
        ] {
            for exe in [None, Some("system-ops"), Some("/opt/demo home/system-ops")] {
                assert_eq!(
                    judge(&bash(command, extra.clone()), exe).0,
                    Verdict::Deny(Why::Command),
                    "{command} {exe:?}"
                );
            }
        }
        // 규칙 밖의 경로로 지은 글이 그대로 와도, 다른 도구나 깨진 입력이 와도 낱말은 command다. 날것은 풀리는 데까지 담는다.
        let (odd, read, broken) = (
            judge(
                &bash(&allowed("/opt/demo home/system-ops").told, json!({})),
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
            ran(&bash(&allowed(EXE).told, json!({})), d.path()),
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
        let a = allowed(EXE);
        let read =
            json!({ "tool_name": "Read", "tool_input": { "file_path": "/opt/demo-home/x" } })
                .to_string()
                .into_bytes();
        let (_d, log) = logged(&[
            bash(&a.list, json!({})),
            bash(&a.update, json!({ "timeout": 600000 })),
            bash(&a.told, json!({})),
            read,
            bash("id", json!({})),
            bash(&a.told, json!({ "cwd": "/" })),
            bash(&a.told, json!({ "run_in_background": true })),
            bash(&a.update, json!({})),
            b"not json".to_vec(),
        ]);
        let want = [
            format!("allow list Bash {}", a.list),
            format!("allow update Bash {}", a.update),
            format!("allow told Bash {}", a.told),
            "deny tool Read -".to_string(),
            "deny command Bash id".to_string(),
            format!("deny field Bash {}", a.told),
            format!("deny background Bash {}", a.told),
            format!("deny timeout Bash {}", a.update),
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
        let a = allowed(EXE);
        let fake = format!("{AT} allow list Bash {}", a.list);
        let tool = json!({ "tool_name": format!("x\n{fake}"), "tool_input": {} })
            .to_string()
            .into_bytes();
        let forged = ["id\n", "\n", "id\r", "id\r\n", "id\u{2028}", "id\u{85}"]
            .map(|head| bash(&format!("{head}{fake}"), json!({})));
        let (d, log) = logged(&[forged.to_vec(), vec![tool]].concat());
        assert!(
            log.lines().count() == 7
                && log
                    .lines()
                    .all(|line| line.starts_with(&format!("{AT} deny "))),
            "{log:?}"
        );
        assert!(!allowed_list_within(
            &log,
            at(),
            chrono::Duration::seconds(60)
        ));
        assert_eq!(ran(&bash(&a.list, json!({})), d.path()).0, 0); // 견줌: 진짜 허용 한 번이면 참이 된다
        assert!(allowed_list_within(
            &std::fs::read_to_string(d.path().join(LOG)).unwrap(),
            at(),
            chrono::Duration::seconds(60)
        ));
    }

    #[test]
    fn allowed_list_within_sees_only_recent_allow_list_lines() {
        let line = |ago: i64, rest: &str| {
            format!(
                "{} {rest}\n",
                (at() - chrono::Duration::seconds(ago))
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            )
        };
        let within = |log: &str| allowed_list_within(log, at(), chrono::Duration::seconds(60));
        assert!(
            within(&line(59, "allow list Bash demo"))
                && within(&line(60, "allow list Bash demo"))
                && within(&line(0, "allow list Bash demo"))
        );
        for miss in [
            line(61, "allow list Bash demo"),
            line(-1, "allow list Bash demo"),
            line(5, "deny list Bash demo"),
            line(5, "allow told Bash demo"),
            line(5, "allow update Bash demo"),
            line(5, &format!("deny command Bash {AT} allow list")),
            "allow list Bash demo\n".to_string(),
            "demo allow list Bash demo\n".to_string(),
            String::new(),
        ] {
            assert!(!within(&miss), "{miss:?}");
        }
        assert!(within(&format!(
            "{}demo\n\n{}",
            line(500, "allow list Bash demo"),
            line(3, "allow list Bash demo")
        ))); // 깨진 줄과 오래된 줄 사이의 맞는 줄 하나면 참이다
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
        let (d, a) = (tempfile::tempdir().unwrap(), allowed(EXE));
        let mut out = Peek {
            log: d.path().join(LOG),
            seen: None,
        };
        assert_eq!(
            guard(
                &bash(&a.list, json!({})),
                Some(EXE),
                d.path(),
                at(),
                &mut out,
                &mut Vec::<u8>::new()
            ),
            0
        );
        assert_eq!(out.seen, Some(format!("{AT} allow list Bash {}\n", a.list)));
        assert_eq!(
            std::fs::metadata(d.path().join(LOG))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn an_unwritable_log_changes_no_verdict() {
        let d = tempfile::tempdir().unwrap();
        let (blocked, missing) = (d.path().join("data"), d.path().join("none")); // 데이터 폴더의 자리에 파일이 있거나 폴더가 없다
        std::fs::write(&blocked, "demo").unwrap();
        for dir in [&blocked, &missing] {
            assert_eq!(
                (
                    ran(&bash(&allowed(EXE).list, json!({})), dir),
                    ran(&bash("id", json!({})), dir).0
                ),
                ((0, format!("{ALLOW_JSON}\n"), String::new()), 2)
            );
        }
        assert!(!missing.exists() && std::fs::read_to_string(&blocked).unwrap() == "demo"); // 검사는 폴더를 만들지 않는다
    }

    #[test]
    fn an_allow_that_cannot_be_written_exits_2() {
        let (d, mut full): (_, &mut [u8]) = (tempfile::tempdir().unwrap(), &mut []); // 빈 조각은 한 바이트도 받지 못하는 출력이다
        assert_eq!(
            guard(
                &bash(&allowed(EXE).list, json!({})),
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
        let list = allowed(&exe).list;
        let judged = |command: &str| judge(&bash(command, json!({})), Some(exe.as_str())).0;
        assert_eq!(
            (judged(&list), judged(&masked(&list))),
            (Verdict::Allow(Which::List), Verdict::Deny(Why::Command))
        );
        let line = log_line(
            at(),
            &Verdict::Allow(Which::List),
            &Seen {
                tool: "Bash".to_string(),
                command: list,
            },
        );
        assert_eq!(
            line,
            format!(
                "{AT} allow list Bash {}",
                allowed("/opt/demo-home/***/system-ops").list
            )
        );
        assert!(allowed_list_within(
            &line,
            at(),
            chrono::Duration::seconds(60)
        )); // 검사가 걸렸는지 보는 쪽은 앞의 세 마디만 읽어 그대로다
    }
}
