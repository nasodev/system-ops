// 날마다 정해진 시각의 점검(check --unattended)을 launchd에 등록하고, 지금 한 번 돌리고, 끝을 보고, 지웁니다(macOS만).
// 홈의 Library/LaunchAgents에 예약 파일 하나를 두고 launchctl로 올리고 내립니다.
// 홈, launchctl, 잠, 때의 글은 모두 값으로 받습니다(Parts). 진짜 것은 run이 짓습니다.

use std::fmt;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use anyhow::bail;
use chrono::{DateTime, Utc};

use crate::agent::list;
use crate::agent::prompt::{self, BAD_EXE};
use crate::agent::runs::{self, End};
use crate::agent::unattended::SCHEDULED_ENV;
use crate::cli::ScheduleCmd;
use crate::copy::env::PROXY_NAMES;
use crate::net::cache::{create_private_dir, write_private};
use crate::paths;

// launchd가 이 예약을 부르는 이름입니다. 예약 파일의 이름은 여기에 .plist를 붙인 것입니다.
pub const LABEL: &str = "local.system-ops.check";
// launchd가 띄운 실행의 표준 출력과 표준 오류가 가는 파일입니다(데이터 폴더).
// unattended.log와 나누는 까닭: 그 파일은 줄일 때 새 파일로 바뀌어, launchd가 연 파일과 갈립니다.
pub const OUT_LOG: &str = "schedule.log";

// launchctl 하나가 끝나기를 기다리는 윗값입니다.
const LAUNCHCTL_LIMIT: Duration = Duration::from_secs(10);
// 내린 예약이 launchd에서 사라졌는지 다시 보는 간격과 횟수입니다.
const DOWN_RETRY: Duration = Duration::from_millis(200);
const DOWN_TRIES: u32 = 25;

// 바꾸거나 끄다가 실패했을 때, 앞의 예약이 지금 어떤지를 말하는 줄들입니다.
const KEPT: &str = "앞의 예약 파일은 그대로 두었습니다. 지금은 launchd에 올라 있지 않고, 이 계정으로 다시 로그인하면 그 시각으로 켜집니다. 지금 켜려면 system-ops schedule on 을 다시 치세요";
const GONE: &str = "앞의 예약도 꺼졌습니다. system-ops schedule on 으로 다시 켜세요";
const UNSURE: &str = "예약의 상태를 확인하지 못했습니다. system-ops schedule off 로 끈 뒤 system-ops schedule on 으로 다시 켜세요";
const LOOK: &str =
    "앞의 예약이 내려갔을 수 있습니다. system-ops schedule status 로 지금의 상태를 보세요";
// 읽지 못하는 옛 파일 때문에 켜기를 멈췄을 때, 나갈 길을 말하는 줄입니다.
const CLEAR: &str = "system-ops schedule off 로 지운 뒤 다시 켜세요";

// 날마다 돌 시각입니다(이 장비의 지역 시각).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct At {
    pub hour: u8,
    pub minute: u8,
}

#[derive(Debug, thiserror::Error)]
#[error("HH:MM 꼴이어야 합니다 (00:00부터 23:59까지)")]
pub struct BadAt;

impl FromStr for At {
    type Err = BadAt;

    // 꼭 숫자 둘, `:`, 숫자 둘만 받습니다.
    fn from_str(raw: &str) -> Result<At, BadAt> {
        let two = |a: u8, b: u8| {
            (a.is_ascii_digit() && b.is_ascii_digit()).then(|| (a - b'0') * 10 + (b - b'0'))
        };
        let &[h1, h2, b':', m1, m2] = raw.as_bytes() else {
            return Err(BadAt);
        };
        match (two(h1, h2), two(m1, m2)) {
            (Some(hour @ 0..=23), Some(minute @ 0..=59)) => Ok(At { hour, minute }),
            _ => Err(BadAt),
        }
    }
}

impl fmt::Display for At {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

// launchctl 하나의 끝입니다. text는 표준 오류의 첫 줄, 없으면 표준 출력의 첫 줄입니다. 찍을 때 제어 글자를 빈칸으로 바꿉니다.
#[derive(Debug)]
pub struct Ctl {
    pub ok: bool,
    pub text: String,
}

// 명령이 쓰는 부품입니다. run이 진짜 것을 짓고 시험은 지어낸 것을 넘깁니다.
pub struct Parts<'a> {
    pub macos: bool,
    pub home: &'a Path,
    // 예약 실행이 쓸 데이터 폴더(기본 자리)입니다.
    pub data_dir: &'a Path,
    pub exe: Option<&'a str>,
    pub uid: u32,
    // 이 셸에 있는 환경 변수의 이름들입니다(값은 받지 않습니다).
    pub env_names: &'a [String],
    pub launchctl: &'a dyn Fn(&[&str]) -> anyhow::Result<Ctl>,
    pub sleep: &'a dyn Fn(Duration),
    pub stamp: &'a dyn Fn(DateTime<Utc>) -> String,
}

// 명령 하나의 끝입니다. out은 표준 출력의, err는 표준 오류의 줄들입니다.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Done {
    pub code: i32,
    pub out: Vec<String>,
    pub err: Vec<String>,
}

fn told(lines: &[&str]) -> Done {
    Done {
        out: lines.iter().map(|line| line.to_string()).collect(),
        ..Done::default()
    }
}

fn failed(why: &str) -> Done {
    Done {
        code: 1,
        err: vec![format!("오류: {why}")],
        ..Done::default()
    }
}

// 예약 파일의 글입니다. 넣는 글은 XML 꼴로 바꿉니다.
pub fn plist(exe: &str, at: At, log: &str) -> String {
    let xml = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let (exe, log) = (xml(exe), xml(log));
    let At { hour, minute } = at;
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe}</string>
    <string>check</string>
    <string>--unattended</string>
  </array>
  <key>StartCalendarInterval</key>
  <dict>
    <key>Hour</key>
    <integer>{hour}</integer>
    <key>Minute</key>
    <integer>{minute}</integer>
  </dict>
  <key>EnvironmentVariables</key>
  <dict>
    <key>{SCHEDULED_ENV}</key>
    <string>1</string>
  </dict>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#
    )
}

// 예약 파일의 글에서 시각을 읽습니다. 없거나 숫자가 아니거나 범위 밖이면 None입니다.
fn at_in(text: &str) -> Option<At> {
    let number = |key: &str| -> Option<u8> {
        let (_, after) = text.split_once(&format!("<key>{key}</key>"))?;
        let (digits, _) = after
            .trim_start()
            .strip_prefix("<integer>")?
            .split_once("</integer>")?;
        // parse는 `+6`도 받으므로 숫자만 있는지 먼저 봅니다.
        digits
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| digits.parse().ok())?
    };
    let at = At {
        hour: number("Hour")?,
        minute: number("Minute")?,
    };
    (at.hour < 24 && at.minute < 60).then_some(at)
}

// 명령 하나를 합니다. 모두 launchd에 올라 있는지(print)를 먼저 보고, launchctl을 부르지 못하면 아무 파일도 쓰지 않습니다.
pub fn schedule(cmd: &ScheduleCmd, parts: &Parts) -> Done {
    if !parts.macos {
        return failed("schedule은 macOS에서만 쓸 수 있습니다");
    }
    let done = match cmd {
        ScheduleCmd::On { at } => on(*at, parts),
        ScheduleCmd::Run => run_now(parts),
        ScheduleCmd::Status => status(parts),
        ScheduleCmd::Off => off(parts),
    };
    // 네 함수의 Err는 launchctl을 부르지 못한 것뿐입니다. 그 밖의 실패는 저마다 글을 지어 Ok로 돌려줍니다.
    done.unwrap_or_else(|e| uncalled(&e))
}

fn uncalled(e: &anyhow::Error) -> Done {
    failed(&format!("launchctl을 부르지 못했습니다: {e:#}"))
}

impl Parts<'_> {
    fn file(&self) -> PathBuf {
        self.home
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist"))
    }

    fn domain(&self) -> String {
        format!("gui/{}", self.uid)
    }

    fn target(&self) -> String {
        format!("{}/{LABEL}", self.domain())
    }

    // launchd에 올라 있는지입니다. 종료 코드만 보고 찍은 글은 읽지 않습니다.
    fn loaded(&self) -> anyhow::Result<bool> {
        Ok((self.launchctl)(&["print", &self.target()])?.ok)
    }

    // 내리고, 올라 있지 않다고 할 때까지 봅니다. 끝내 남아 있으면 stuck의 글로 실패합니다.
    // 도중에 launchctl을 부르지 못하면 내려갔는지 알 수 없으므로, 상태를 보라는 줄을 더해 실패합니다.
    fn take_down(&self, stuck: &str) -> Result<(), Done> {
        match self.goes_down() {
            Ok(true) => Ok(()),
            Ok(false) => Err(failed(stuck)),
            Err(e) => {
                let mut done = uncalled(&e);
                done.err.push(LOOK.to_string());
                Err(done)
            }
        }
    }

    // 내리기는 뒤늦게 끝날 수 있어 그 종료 코드는 보지 않고 print로 확인합니다.
    fn goes_down(&self) -> anyhow::Result<bool> {
        (self.launchctl)(&["bootout", &self.target()])?;
        for _ in 0..DOWN_TRIES {
            if !self.loaded()? {
                return Ok(true);
            }
            (self.sleep)(DOWN_RETRY);
        }
        Ok(!self.loaded()?)
    }

    // 켜지 못했을 때 예약 파일을 치기 전의 것(old)으로 맞추고, 앞의 예약이 있었으면 지금의 상태를 말하는 줄을 더합니다.
    // 되돌리지 못하면 파일을 없앱니다: 새 파일이 남으면 다음 로그인에 저절로 켜집니다.
    // maybe_up은 새 예약이 launchd에 올라 있을 수 있는지입니다. 그렇거나 파일을 없애지도 못했으면 상태를 모른다고만 말합니다.
    fn undo(&self, old: Option<&str>, loaded: bool, maybe_up: bool, mut done: Done) -> Done {
        let file = self.file();
        let kept = old.is_some_and(|old| {
            // 새 파일을 쓰지 못한 때는 옛 파일이 아직 그 자리에 있습니다.
            std::fs::read_to_string(&file).is_ok_and(|now| now == old)
                || write_private(&file, old, "예약 파일").is_ok()
        });
        let left = !kept && std::fs::remove_file(&file).is_err() && !absent(&file);
        if maybe_up || left {
            done.err.push(UNSURE.to_string());
        } else if kept {
            done.err.push(KEPT.to_string());
        } else if old.is_some() || loaded {
            done.err.push(GONE.to_string());
        }
        done
    }
}

// 있는 예약 파일의 글입니다. 없으면 None입니다. 폴더나 끊어진 링크처럼 있는데 읽지 못하는 것은 Err입니다.
fn old_text(file: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(Some(text)),
        Err(_) if absent(file) => Ok(None),
        Err(e) => Err(e),
    }
}

// 그 자리에 아무것도 없는지입니다. 끊어진 링크는 있는 것이고, 볼 수 없으면 있는 것으로 봅니다.
// NotADirectory: 윗자리가 폴더가 아니면 이 파일도 없습니다(폴더를 만들 때 드러납니다).
fn absent(file: &Path) -> bool {
    std::fs::symlink_metadata(file)
        .is_err_and(|e| matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory))
}

// launchctl이 말한 까닭입니다.
fn why(ctl: &Ctl) -> String {
    if ctl.text.trim().is_empty() {
        return "launchctl이 실패했습니다".to_string();
    }
    ctl.text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn on(at: At, parts: &Parts) -> anyhow::Result<Done> {
    let Some(exe) = parts.exe.filter(|exe| prompt::exe_ok(exe)) else {
        return Ok(failed(BAD_EXE));
    };
    let unwritten = |e: anyhow::Error| failed(&format!("예약 파일을 쓰지 못했습니다: {e:#}"));
    let (file, log) = (parts.file(), parts.data_dir.join(OUT_LOG));
    let loaded = parts.loaded()?;
    // 켜지 못하면 되돌릴 옛 파일의 글입니다. 되돌릴 수 없는 것이면 아무것도 바꾸지 않습니다.
    let old = match old_text(&file) {
        Ok(old) => old,
        Err(e) => {
            let mut done = failed(&format!("앞의 예약 파일을 읽지 못했습니다: {e}"));
            done.err.push(CLEAR.to_string());
            return Ok(done);
        }
    };
    // 만들지 못하면 앞의 예약은 그대로입니다.
    if let Err(e) = make_places(&file, &log) {
        return Ok(unwritten(e.into()));
    }
    if loaded
        && let Err(done) =
            parts.take_down("앞의 예약을 내리지 못했습니다. 예약 파일은 그대로입니다")
    {
        return Ok(done);
    }
    // 여기부터는 올라 있는 예약이 없습니다(앞의 것을 내렸거나 처음부터 없었음). 실패하면 예약 파일을 치기 전의 것으로 맞춥니다.
    let undo = |maybe_up: bool, done: Done| parts.undo(old.as_deref(), loaded, maybe_up, done);
    let text = plist(exe, at, &log.to_string_lossy());
    if let Err(e) = write_private(&file, &text, "예약 파일") {
        return Ok(undo(false, unwritten(e)));
    }
    match (parts.launchctl)(&["bootstrap", &parts.domain(), &file.to_string_lossy()]) {
        Ok(up) if up.ok => {}
        Ok(up) => {
            let done = failed(&format!("예약을 등록하지 못했습니다: {}", why(&up)));
            return Ok(undo(false, done));
        }
        Err(e) => {
            // 시한을 넘긴 것이면 launchd가 이미 올렸을 수 있어 한 번 내립니다. 불렸으면 그 끝은 보지 않고,
            // 부르지도 못했으면 새 예약이 올라 있을 수 있습니다.
            let maybe_up = (parts.launchctl)(&["bootout", &parts.target()]).is_err();
            return Ok(undo(maybe_up, uncalled(&e)));
        }
    }
    let mut done = told(&[
        &format!("날마다 {at}에 점검합니다"),
        "system-ops schedule run 으로 한 번 돌려 보고, system-ops schedule status 로 끝을 봅니다",
    ]);
    let left = left_behind(parts.env_names);
    if !left.is_empty() {
        done.err.push(format!(
            "이 셸의 환경 변수는 예약 실행에 넘어가지 않습니다: {}",
            left.join(", ")
        ));
    }
    Ok(done)
}

// 예약 파일의 폴더, 데이터 폴더, 표준 출력이 갈 파일(600)을 만듭니다. 이미 있는 것은 건드리지 않습니다.
fn make_places(file: &Path, log: &Path) -> std::io::Result<()> {
    for path in [file, log] {
        if let Some(dir) = path.parent() {
            create_private_dir(dir)?;
        }
    }
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(log);
    match made {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

// 이 셸에는 있지만 예약 실행에는 없는, 점검이 읽는 환경 변수의 이름들입니다(글자 차례).
fn left_behind(names: &[String]) -> Vec<&str> {
    let mut left: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| {
            *name == "CLAUDE_CONFIG_DIR"
                || name.starts_with("SYSTEM_OPS_")
                || PROXY_NAMES.contains(name)
                || ["HTTP_PROXY", "http_proxy"].contains(name)
        })
        .collect();
    left.sort_unstable();
    left
}

fn run_now(parts: &Parts) -> anyhow::Result<Done> {
    if !parts.loaded()? {
        return Ok(failed(
            "예약이 꺼져 있습니다. 먼저 system-ops schedule on 으로 켜세요",
        ));
    }
    // 도는 것을 죽이는 -k는 주지 않습니다.
    let asked = (parts.launchctl)(&["kickstart", &parts.target()])?;
    if !asked.ok {
        return Ok(failed(&format!(
            "점검을 시키지 못했습니다: {}",
            why(&asked)
        )));
    }
    Ok(told(&[
        "launchd에게 점검을 시켰습니다. 끝은 system-ops schedule status 로 봅니다",
    ]))
}

fn off(parts: &Parts) -> anyhow::Result<Done> {
    let file = parts.file();
    let loaded = parts.loaded()?;
    // symlink_metadata: 끊어진 링크도 있는 파일로 봅니다.
    if !loaded && std::fs::symlink_metadata(&file).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
        return Ok(told(&["이미 꺼져 있습니다"]));
    }
    if loaded && let Err(done) = parts.take_down("예약을 내리지 못했습니다") {
        return Ok(done);
    }
    match std::fs::remove_file(&file) {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Ok(failed(&format!("예약 파일을 지우지 못했습니다: {e}")))
        }
        _ => Ok(told(&["예약을 껐습니다"])),
    }
}

fn status(parts: &Parts) -> anyhow::Result<Done> {
    let loaded = parts.loaded()?;
    // 바깥 Option은 파일이 있는지, 안쪽은 시각을 읽었는지입니다. 있는데 읽지 못한 파일은 시각을 모르는 것입니다.
    let file = match std::fs::read_to_string(parts.file()) {
        Ok(text) => Some(at_in(&text)),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(_) => Some(None),
    };
    let first = match (loaded, file) {
        (true, Some(Some(at))) => format!("켜져 있습니다: 날마다 {at}"),
        (true, Some(None)) => {
            "켜져 있습니다 (시각은 예약 파일에서 읽지 못했습니다)".to_string()
        }
        (true, None) => {
            "켜져 있지만 예약 파일이 없습니다. system-ops schedule on 으로 다시 켜세요".to_string()
        }
        (false, Some(_)) => {
            "예약 파일은 있지만 launchd에 없어 돌지 않습니다. system-ops schedule on 으로 다시 켜세요"
                .to_string()
        }
        (false, None) => "꺼져 있습니다".to_string(),
    };
    Ok(told(&[&first, &last_run(parts)]))
}

// 예약이 띄운 마지막 실행의 줄입니다. 손으로 친 것은 보지 않습니다.
fn last_run(parts: &Parts) -> String {
    let Some(row) = runs::read(parts.data_dir).schedule else {
        return "예약이 띄운 실행이 아직 없습니다".to_string();
    };
    let end = match (row.end, row.ended) {
        (Some(End::Good), Some(ended)) => format!("{} 잘 끝남", (parts.stamp)(ended)),
        (Some(End::Failed), Some(ended)) => format!(
            "{} 실패 (자세한 것은 데이터 폴더의 unattended.log)",
            (parts.stamp)(ended)
        ),
        _ => "끝이 적히지 않음 (아직 돌고 있거나 끊겼습니다)".to_string(),
    };
    format!("마지막 실행: {} 시작, {end}", (parts.stamp)(row.started))
}

// 진짜 launchctl을 부르는 하나뿐인 자리입니다. 시험과 디버그 빌드에서는 환경이 무엇이든 부르기 전에 실패합니다.
// 시험이 띄우는 실행 파일은 늘 디버그 빌드라, 어떤 시험도 이 장비의 launchd에 닿지 않습니다.
fn real_launchctl(args: &[&str]) -> anyhow::Result<Ctl> {
    if cfg!(test) || cfg!(debug_assertions) {
        bail!("시험에서는 launchctl을 부르지 않습니다");
    }
    let done = crate::exec::run_with_timeout("/bin/launchctl", args, None, LAUNCHCTL_LIMIT)?;
    let first = |text: &str| text.lines().next().unwrap_or_default().to_string();
    let mut text = first(&done.stderr);
    if text.is_empty() {
        text = first(&done.stdout);
    }
    Ok(Ctl { ok: done.ok, text })
}

// 진짜 부품을 지어 schedule을 부르고, 줄들을 표준 출력과 표준 오류에 씁니다.
pub fn run(cmd: ScheduleCmd) -> i32 {
    let macos = cfg!(target_os = "macos");
    let home = paths::home_dir();
    // launchd의 사용자 번호는 홈 폴더의 주인입니다. macOS가 아니면 쓰지 않습니다.
    let uid = match std::fs::metadata(&home) {
        Ok(meta) => meta.uid(),
        Err(_) if !macos => 0,
        Err(e) => {
            let _ = writeln!(
                std::io::stderr(),
                "오류: 홈 폴더의 주인을 읽지 못했습니다: {e}"
            );
            return 1;
        }
    };
    let env_names: Vec<String> = std::env::vars_os()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect();
    let done = schedule(
        &cmd,
        &Parts {
            macos,
            home: &home,
            // 예약 실행에는 이 셸의 환경 변수가 없어 데이터 폴더의 기본 자리를 씁니다.
            data_dir: &paths::data_dir_from(None, &home),
            exe: prompt::current_exe().as_deref(),
            uid,
            env_names: &env_names,
            launchctl: &real_launchctl,
            sleep: &std::thread::sleep,
            stamp: &|t| list::stamp(t, &chrono::Local),
        },
    );
    for line in &done.out {
        let _ = writeln!(std::io::stdout(), "{line}");
    }
    for line in &done.err {
        let _ = writeln!(std::io::stderr(), "{line}");
    }
    done.code
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::runs::{By, Row};
    use std::cell::{Cell, RefCell};

    const ON: ScheduleCmd = ScheduleCmd::On {
        at: At { hour: 6, minute: 0 },
    };

    // 예약 파일의 본보기입니다.
    const EXAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>local.system-ops.check</string>
  <key>ProgramArguments</key>
  <array>
    <string>/opt/demo-home/.local/bin/system-ops</string>
    <string>check</string>
    <string>--unattended</string>
  </array>
  <key>StartCalendarInterval</key>
  <dict>
    <key>Hour</key>
    <integer>6</integer>
    <key>Minute</key>
    <integer>0</integer>
  </dict>
  <key>EnvironmentVariables</key>
  <dict>
    <key>SYSTEM_OPS_SCHEDULED</key>
    <string>1</string>
  </dict>
  <key>StandardOutPath</key>
  <string>/opt/demo-home/.local/share/system-ops/schedule.log</string>
  <key>StandardErrorPath</key>
  <string>/opt/demo-home/.local/share/system-ops/schedule.log</string>
</dict>
</plist>
"#;

    fn at(raw: &str) -> DateTime<Utc> {
        raw.parse().unwrap()
    }

    // 지어낸 launchd와 임시 홈입니다. bootstrap은 그 경로의 파일이 있을 때만 올립니다.
    struct Fake {
        dir: tempfile::TempDir,
        macos: bool,
        exe: Option<&'static str>,
        env: RefCell<Vec<String>>,
        loaded: Cell<bool>,
        calls: RefCell<Vec<String>>,
        sleeps: Cell<u32>,
        // 이 하위 명령은 이 글을 말하고 실패합니다.
        fail: Cell<Option<(&'static str, &'static str)>>,
        // 이 하위 명령들은 부르지 못합니다("print"가 들면 처음부터).
        broken: Cell<&'static [&'static str]>,
        stuck: Cell<bool>,
        meanwhile: Cell<Option<Meanwhile>>,
    }

    // 이 하위 명령을 부르는 바로 그때 일어나는 일입니다.
    type Meanwhile = (&'static str, fn(&Fake));

    impl Fake {
        fn new() -> Fake {
            Fake::with_exe(Some("/opt/demo-home/.local/bin/system-ops"))
        }

        fn with_exe(exe: Option<&'static str>) -> Fake {
            Fake {
                dir: tempfile::tempdir().unwrap(),
                macos: true,
                exe,
                env: RefCell::default(),
                loaded: Cell::new(false),
                calls: RefCell::default(),
                sleeps: Cell::new(0),
                fail: Cell::new(None),
                broken: Cell::new(&[]),
                stuck: Cell::new(false),
                meanwhile: Cell::new(None),
            }
        }

        fn elsewhere() -> Fake {
            Fake {
                macos: false,
                ..Fake::new()
            }
        }

        fn home(&self) -> PathBuf {
            self.dir.path().to_path_buf()
        }

        fn data(&self) -> PathBuf {
            self.home().join(".local/share/system-ops")
        }

        fn plist_path(&self) -> PathBuf {
            self.home()
                .join("Library/LaunchAgents/local.system-ops.check.plist")
        }

        fn plist_bytes(&self) -> Vec<u8> {
            std::fs::read(self.plist_path()).unwrap()
        }

        fn plist_exists(&self) -> bool {
            self.plist_path().exists()
        }

        fn write_plist(&self, text: &str) {
            std::fs::write(self.plist_path(), text).unwrap();
        }

        fn remove_plist(&self) {
            std::fs::remove_file(self.plist_path()).unwrap();
        }

        fn env(&self, names: &[&str]) {
            *self.env.borrow_mut() = names.iter().map(|name| name.to_string()).collect();
        }

        fn fail(&self, word: &'static str, text: &'static str) {
            self.fail.set(Some((word, text)));
        }

        fn broken(&self) {
            self.broken.set(&["print"]);
        }

        fn stuck(&self, on: bool) {
            self.stuck.set(on);
        }

        fn unload(&self) {
            self.loaded.set(false);
        }

        fn loaded(&self) -> bool {
            self.loaded.get()
        }

        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }

        fn clear_calls(&self) {
            self.calls.borrow_mut().clear();
        }

        fn sleeps(&self) -> u32 {
            self.sleeps.get()
        }

        // 부른 하위 명령의 이름들입니다.
        fn words(&self) -> Vec<String> {
            self.calls()
                .iter()
                .map(|call| call.split(' ').next().unwrap().to_string())
                .collect()
        }

        fn chmod_agents(&self, mode: u32) {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                self.plist_path().parent().unwrap(),
                std::fs::Permissions::from_mode(mode),
            )
            .unwrap();
        }

        fn launchctl(&self, args: &[&str]) -> anyhow::Result<Ctl> {
            self.calls.borrow_mut().push(args.join(" "));
            if self.broken.get().contains(&args[0]) {
                bail!("demo-error");
            }
            if let Some((word, happens)) = self.meanwhile.get()
                && word == args[0]
            {
                happens(self);
            }
            if let Some((word, text)) = self.fail.get()
                && word == args[0]
            {
                return Ok(Ctl {
                    ok: false,
                    text: text.to_string(),
                });
            }
            let ok = match args[0] {
                "print" => self.loaded.get(),
                "bootstrap" => {
                    self.loaded.set(Path::new(args[2]).is_file());
                    self.loaded.get()
                }
                "bootout" => {
                    self.loaded.set(self.stuck.get());
                    true
                }
                "kickstart" => self.loaded.get(),
                other => panic!("정하지 않은 하위 명령: {other}"),
            };
            Ok(Ctl {
                ok,
                text: String::new(),
            })
        }

        fn run(&self, cmd: &ScheduleCmd) -> Done {
            schedule(
                cmd,
                &Parts {
                    macos: self.macos,
                    home: &self.home(),
                    data_dir: &self.data(),
                    exe: self.exe,
                    uid: 501,
                    env_names: &self.env.borrow(),
                    launchctl: &|args| self.launchctl(args),
                    sleep: &|_| self.sleeps.set(self.sleeps.get() + 1),
                    stamp: &|t| list::stamp(t, &Utc),
                },
            )
        }
    }

    #[test]
    fn at_takes_only_two_digit_hours_and_minutes() {
        for (raw, want) in [("06:00", (6, 0)), ("00:00", (0, 0)), ("23:59", (23, 59))] {
            let at: At = raw.parse().unwrap();
            assert_eq!(
                ((at.hour, at.minute), at.to_string()),
                (want, raw.to_string())
            );
        }
        for raw in [
            "", "6:00", "06:0", "24:00", "23:60", "06-00", "06:00:00", " 06:00", "+6:00", "0６:00",
        ] {
            assert!(raw.parse::<At>().is_err(), "{raw}");
        }
    }

    #[test]
    fn the_plist_is_the_example_letter_for_letter() {
        let at = At { hour: 6, minute: 0 };
        let text = plist(
            "/opt/demo-home/.local/bin/system-ops",
            at,
            "/opt/demo-home/.local/share/system-ops/schedule.log",
        );
        assert_eq!(text, EXAMPLE);
        assert!(
            plist("/opt/demo", at, "/opt/a&b<c>")
                .contains("<string>/opt/a&amp;b&lt;c&gt;</string>")
        );
    }

    #[test]
    fn on_writes_the_file_and_bootstraps_it() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fake::new();
        let done = f.run(&ON);
        assert_eq!(
            (done.code, done.out[0].as_str(), done.err.len()),
            (0, "날마다 06:00에 점검합니다", 0)
        );
        let file = f
            .home()
            .join("Library/LaunchAgents/local.system-ops.check.plist");
        assert_eq!(
            f.calls(),
            [
                "print gui/501/local.system-ops.check".to_string(),
                format!("bootstrap gui/501 {}", file.display()),
            ]
        );
        for path in [file, f.data().join("schedule.log")] {
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn on_again_takes_the_old_one_down_first() {
        let f = Fake::new();
        f.run(&ON);
        f.clear_calls();
        let done = f.run(&ScheduleCmd::On {
            at: At {
                hour: 5,
                minute: 30,
            },
        });
        assert_eq!(
            (done.code, done.out[0].as_str()),
            (0, "날마다 05:30에 점검합니다")
        );
        let words: Vec<String> = f
            .calls()
            .iter()
            .map(|c| c.split(' ').next().unwrap().to_string())
            .collect();
        assert_eq!(words, ["print", "bootout", "print", "bootstrap"]);
        assert_eq!(
            f.run(&ScheduleCmd::Status).out[0],
            "켜져 있습니다: 날마다 05:30"
        );
    }

    #[test]
    fn on_keeps_the_old_one_when_it_does_not_go_down() {
        let f = Fake::new();
        f.run(&ON);
        let before = f.plist_bytes();
        f.stuck(true);
        let done = f.run(&ScheduleCmd::On {
            at: At {
                hour: 5,
                minute: 30,
            },
        });
        assert_eq!(
            (done.code, done.err),
            (
                1,
                vec!["오류: 앞의 예약을 내리지 못했습니다. 예약 파일은 그대로입니다".to_string()]
            )
        );
        assert_eq!((f.sleeps(), f.plist_bytes()), (25, before));
    }

    #[test]
    fn a_failed_bootstrap_leaves_it_off() {
        let f = Fake::new();
        f.fail("bootstrap", "demo-reason\u{1b}");
        let done = f.run(&ON);
        assert_eq!(
            (done.code, done.err),
            (
                1,
                vec!["오류: 예약을 등록하지 못했습니다: demo-reason ".to_string()]
            )
        );
        assert_eq!(f.run(&ScheduleCmd::Status).out[0], "꺼져 있습니다");
    }

    // 올리는 부름 자체가 되지 않아도 새 파일을 남기지 않습니다(남으면 다음 로그인에 저절로 켜집니다).
    #[test]
    fn a_bootstrap_that_cannot_start_leaves_no_file() {
        let f = Fake::new();
        f.broken.set(&["bootstrap"]);
        let done = f.run(&ON);
        assert_eq!(
            (done.code, done.err),
            (
                1,
                vec!["오류: launchctl을 부르지 못했습니다: demo-error".to_string()]
            )
        );
        assert!(!f.plist_exists());
    }

    #[test]
    fn on_names_the_variables_that_do_not_carry_over() {
        let f = Fake::new();
        f.env(&[
            "PATH",
            "SYSTEM_OPS_DATA_DIR",
            "CLAUDE_CONFIG_DIR",
            "HTTPS_PROXY",
            "no_proxy",
            "http_proxy",
            "HOME",
        ]);
        let done = f.run(&ON);
        assert_eq!(
            done.err,
            [
                "이 셸의 환경 변수는 예약 실행에 넘어가지 않습니다: CLAUDE_CONFIG_DIR, HTTPS_PROXY, SYSTEM_OPS_DATA_DIR, http_proxy, no_proxy"
            ]
        );
        let text = String::from_utf8(f.plist_bytes()).unwrap();
        for name in [
            "CLAUDE_CONFIG_DIR",
            "HTTPS_PROXY",
            "SYSTEM_OPS_DATA_DIR",
            "http_proxy",
            "no_proxy",
        ] {
            assert!(!text.contains(name), "{name}");
        }
    }

    #[test]
    fn on_names_every_proxy_variable() {
        let f = Fake::new();
        f.env(&[
            "HTTPS_PROXY",
            "https_proxy",
            "NO_PROXY",
            "no_proxy",
            "ALL_PROXY",
            "all_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ]);
        let done = f.run(&ON);
        assert_eq!(
            done.err,
            [
                "이 셸의 환경 변수는 예약 실행에 넘어가지 않습니다: ALL_PROXY, HTTPS_PROXY, HTTP_PROXY, NO_PROXY, all_proxy, http_proxy, https_proxy, no_proxy"
            ]
        );
    }

    #[test]
    fn an_odd_executable_path_is_refused_before_anything() {
        for exe in [None, Some("/opt/demo home/system-ops")] {
            let f = Fake::with_exe(exe);
            let done = f.run(&ON);
            assert_eq!(
                (done.code, done.err),
                (1, vec![format!("오류: {}", prompt::BAD_EXE)])
            );
            assert!(f.calls().is_empty() && !f.home().join("Library").exists());
        }
    }

    // 켜진 상태(06:00의 파일이 있고 올라 있음)와 그 파일의 바이트입니다. 부른 것은 비워 둡니다.
    fn turned_on() -> (Fake, Vec<u8>) {
        let f = Fake::new();
        assert_eq!(f.run(&ON).code, 0);
        f.clear_calls();
        let bytes = f.plist_bytes();
        (f, bytes)
    }

    const LATER: ScheduleCmd = ScheduleCmd::On {
        at: At {
            hour: 5,
            minute: 30,
        },
    };
    const KEPT_LINE: &str = "앞의 예약 파일은 그대로 두었습니다. 지금은 launchd에 올라 있지 않고, 이 계정으로 다시 로그인하면 그 시각으로 켜집니다. 지금 켜려면 system-ops schedule on 을 다시 치세요";
    const GONE_LINE: &str = "앞의 예약도 꺼졌습니다. system-ops schedule on 으로 다시 켜세요";
    const UNSURE_LINE: &str = "예약의 상태를 확인하지 못했습니다. system-ops schedule off 로 끈 뒤 system-ops schedule on 으로 다시 켜세요";

    #[test]
    fn a_failed_change_keeps_the_old_file() {
        use std::os::unix::fs::PermissionsExt;
        let (f, before) = turned_on();
        f.fail("bootstrap", "demo-reason");
        let done = f.run(&LATER);
        assert_eq!(
            (done.code, done.out.len(), done.err),
            (
                1,
                0,
                vec![
                    "오류: 예약을 등록하지 못했습니다: demo-reason".to_string(),
                    KEPT_LINE.to_string()
                ]
            )
        );
        assert_eq!((f.loaded(), f.plist_bytes()), (false, before));
        let mode = std::fs::metadata(f.plist_path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        // 올라 있었지만 되돌릴 파일이 없으면 새 파일을 지우고 앞의 예약도 꺼졌다고 말합니다.
        let (f, _) = turned_on();
        f.remove_plist();
        f.fail("bootstrap", "demo-reason");
        assert_eq!(f.run(&LATER).err[1..], [GONE_LINE.to_string()]);
        assert!(!f.plist_exists());
    }

    // 시한을 넘긴 bootstrap은 이미 올렸을 수 있어 한 번 내립니다.
    #[test]
    fn a_change_that_cannot_call_bootstrap_boots_out_and_keeps_the_old_file() {
        let (f, before) = turned_on();
        f.broken.set(&["bootstrap"]);
        let done = f.run(&LATER);
        assert_eq!(
            (done.code, done.err),
            (
                1,
                vec![
                    "오류: launchctl을 부르지 못했습니다: demo-error".to_string(),
                    KEPT_LINE.to_string()
                ]
            )
        );
        assert_eq!(
            f.words(),
            ["print", "bootout", "print", "bootstrap", "bootout"]
        );
        assert_eq!(f.plist_bytes(), before);
    }

    // 올리는 부름도 뒤따른 내리는 부름도 되지 않으면 launchd에 무엇이 올라 있는지 모릅니다. 처음 켜는 때도 같습니다.
    #[test]
    fn a_bootstrap_and_bootout_that_both_cannot_be_called_say_unsure() {
        let want = [
            "오류: launchctl을 부르지 못했습니다: demo-error",
            UNSURE_LINE,
        ];

        let (f, before) = turned_on();
        // 앞의 예약을 내리는 bootout은 되고, 그다음부터 둘 다 부르지 못합니다.
        f.meanwhile.set(Some(("bootout", |f| {
            f.broken.set(&["bootstrap", "bootout"])
        })));
        let done = f.run(&LATER);
        assert_eq!((done.code, done.out.len()), (1, 0));
        assert_eq!(done.err, want);
        assert_eq!(
            f.words(),
            ["print", "bootout", "print", "bootstrap", "bootout"]
        );
        assert_eq!(f.plist_bytes(), before);

        let f = Fake::new();
        f.broken.set(&["bootstrap", "bootout"]);
        let done = f.run(&ON);
        assert_eq!((done.code, done.out.len()), (1, 0));
        assert_eq!(done.err, want);
        assert_eq!(f.words(), ["print", "bootstrap", "bootout"]);
        assert!(!f.plist_exists());
    }

    // 새 파일이 남으면 다음 로그인에 켜질 수 있으므로 꺼졌다고도 그대로라고도 말하지 않습니다. 처음 켜는 때도 같습니다.
    #[test]
    fn a_file_that_can_be_neither_restored_nor_removed_says_unsure() {
        for (f, cmd) in [(turned_on().0, LATER), (Fake::new(), ON)] {
            f.fail("bootstrap", "demo-reason");
            f.meanwhile
                .set(Some(("bootstrap", |f| f.chmod_agents(0o500))));
            let done = f.run(&cmd);
            f.chmod_agents(0o700);
            assert_eq!((done.code, done.out.len()), (1, 0));
            assert_eq!(
                done.err,
                ["오류: 예약을 등록하지 못했습니다: demo-reason", UNSURE_LINE]
            );
            assert!(f.plist_exists());
        }
    }

    #[test]
    fn a_file_that_was_not_loaded_survives_a_failed_on() {
        let (f, before) = turned_on();
        f.unload();
        f.fail("bootstrap", "demo-reason");
        let done = f.run(&LATER);
        assert_eq!(
            (done.code, &done.err[1..]),
            (1, &[KEPT_LINE.to_string()][..])
        );
        assert_eq!(f.words(), ["print", "bootstrap"]);
        assert_eq!(f.plist_bytes(), before);
    }

    #[test]
    fn a_first_on_that_fails_says_one_line() {
        let f = Fake::new();
        f.fail("bootstrap", "demo-reason");
        assert_eq!(
            f.run(&ON),
            Done {
                code: 1,
                out: vec![],
                err: vec!["오류: 예약을 등록하지 못했습니다: demo-reason".into()]
            }
        );
        assert!(!f.plist_exists());
    }

    #[test]
    fn a_launchctl_that_stops_while_taking_down_says_to_look() {
        // bootout을 부르지 못한 때와, 그 뒤의 print를 부르지 못한 때입니다.
        let stops: [fn(&Fake); 2] = [
            |f| f.broken.set(&["bootout"]),
            |f| f.meanwhile.set(Some(("bootout", |f| f.broken()))),
        ];
        for stop in stops {
            for cmd in [LATER, ScheduleCmd::Off] {
                let (f, before) = turned_on();
                stop(&f);
                assert_eq!(
                    f.run(&cmd),
                    Done {
                        code: 1,
                        out: vec![],
                        err: vec![
                            "오류: launchctl을 부르지 못했습니다: demo-error".into(),
                            "앞의 예약이 내려갔을 수 있습니다. system-ops schedule status 로 지금의 상태를 보세요".into()
                        ]
                    }
                );
                assert_eq!(f.plist_bytes(), before);
            }
        }
    }

    // 되돌릴 수 없는 것 위에는 쓰지 않습니다: 폴더, 글이 아닌 바이트, 끊어진 링크입니다.
    #[test]
    fn an_old_file_that_cannot_be_read_stops_on_before_anything() {
        let odd: [fn(&Path); 3] = [
            |place| std::fs::create_dir(place).unwrap(),
            |place| std::fs::write(place, [0xff, 0x00]).unwrap(),
            |place| std::os::unix::fs::symlink("demo-missing", place).unwrap(),
        ];
        for put in odd {
            let f = Fake::new();
            f.loaded.set(true);
            let place = f.plist_path();
            std::fs::create_dir_all(place.parent().unwrap()).unwrap();
            put(&place);
            let look = || {
                let meta = std::fs::symlink_metadata(&place).unwrap();
                (meta.file_type(), meta.ino(), meta.mtime_nsec(), meta.len())
            };
            let before = look();
            let done = f.run(&ON);
            assert_eq!((done.code, done.out.len(), done.err.len()), (1, 0, 2));
            assert_eq!(
                done.err[1],
                "system-ops schedule off 로 지운 뒤 다시 켜세요"
            );
            assert!(
                done.err[0].starts_with("오류: 앞의 예약 파일을 읽지 못했습니다: "),
                "{:?}",
                done.err
            );
            assert_eq!((f.words(), f.loaded()), (vec!["print".to_string()], true));
            assert_eq!(look(), before);
            assert!(!f.data().exists());
        }
    }

    // 있는 schedule.log는 내용도 권한도 그대로 두고, 없던 폴더는 700으로 만듭니다.
    #[test]
    fn on_leaves_an_existing_log_and_makes_a_private_folder() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fake::new();
        std::fs::create_dir_all(f.data()).unwrap();
        let log = f.data().join("schedule.log");
        std::fs::write(&log, "demo\n").unwrap();
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert_eq!(f.run(&ON).code, 0);
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "demo\n");
        assert_eq!(
            (mode(&log), mode(f.plist_path().parent().unwrap())),
            (0o640, 0o700)
        );
    }

    // 폴더를 만들지 못하면 앞의 예약을 내리지 않습니다. 내린 뒤에 파일을 쓰지 못하면 옛 파일을 그대로 두고,
    // 되돌려 쓰지도 지우지도 못하면 상태를 모른다고 말합니다.
    #[test]
    fn an_unwritable_place_is_told_and_never_half_on() {
        let f = Fake::new();
        std::fs::write(f.home().join("Library"), "demo").unwrap();
        f.loaded.set(true);
        let done = f.run(&ON);
        assert_eq!((done.code, done.out.len()), (1, 0));
        assert!(done.err[0].starts_with("오류: 예약 파일을 쓰지 못했습니다: "));
        assert_eq!((f.loaded(), f.calls().len()), (true, 1));

        // 내리는 사이에 폴더에 쓸 수 없게 됩니다. 옛 파일은 그 자리에 남아 있습니다.
        let (f, before) = turned_on();
        f.meanwhile
            .set(Some(("bootout", |f| f.chmod_agents(0o500))));
        let done = f.run(&LATER);
        f.chmod_agents(0o700);
        assert!(done.err[0].starts_with("오류: 예약 파일을 쓰지 못했습니다: "));
        assert_eq!(done.err[1..], [KEPT_LINE.to_string()]);
        assert_eq!((done.code, f.loaded(), f.plist_bytes()), (1, false, before));
        assert_eq!(f.words(), ["print", "bootout", "print"]);

        // 내리는 사이에 그 자리가 폴더가 되어, 새 파일도 옛 파일도 쓰지 못합니다.
        let (f, _) = turned_on();
        f.meanwhile.set(Some(("bootout", |f| {
            f.remove_plist();
            std::fs::create_dir(f.plist_path()).unwrap();
        })));
        let done = f.run(&LATER);
        assert!(done.err[0].starts_with("오류: 예약 파일을 쓰지 못했습니다: "));
        assert_eq!(done.err[1..], [UNSURE_LINE.to_string()]);
        assert_eq!((done.code, f.loaded()), (1, false));
        assert_eq!(f.words(), ["print", "bootout", "print"]);
    }

    #[test]
    fn run_asks_launchd_and_refuses_when_off() {
        let f = Fake::new();
        let off = f.run(&ScheduleCmd::Run);
        assert_eq!(
            (off.code, off.err),
            (
                1,
                vec![
                    "오류: 예약이 꺼져 있습니다. 먼저 system-ops schedule on 으로 켜세요"
                        .to_string()
                ]
            )
        );
        f.run(&ON);
        f.clear_calls();
        assert_eq!(f.run(&ScheduleCmd::Run).code, 0);
        assert_eq!(f.calls()[1], "kickstart gui/501/local.system-ops.check");
        // 까닭의 글이 비어 있으면 정해진 글입니다.
        f.fail("kickstart", "");
        assert_eq!(
            f.run(&ScheduleCmd::Run),
            Done {
                code: 1,
                out: vec![],
                err: vec!["오류: 점검을 시키지 못했습니다: launchctl이 실패했습니다".into()]
            }
        );
    }

    #[test]
    fn off_removes_the_file_and_is_0_when_already_off() {
        let f = Fake::new();
        assert_eq!(
            f.run(&ScheduleCmd::Off),
            Done {
                code: 0,
                out: vec!["이미 꺼져 있습니다".into()],
                err: vec![]
            }
        );
        f.run(&ON);
        assert_eq!(
            f.run(&ScheduleCmd::Off),
            Done {
                code: 0,
                out: vec!["예약을 껐습니다".into()],
                err: vec![]
            }
        );
        assert_eq!((f.loaded(), f.plist_exists()), (false, false));
        // launchd에는 없고 파일만 남은 때도 지웁니다
        f.run(&ON);
        f.unload();
        assert_eq!(
            (f.run(&ScheduleCmd::Off).code, f.plist_exists()),
            (0, false)
        );
        // 내려가지 않으면 파일을 둡니다
        f.run(&ON);
        f.stuck(true);
        assert_eq!((f.run(&ScheduleCmd::Off).code, f.plist_exists()), (1, true));
    }

    #[test]
    fn status_tells_when_the_file_and_launchd_disagree() {
        let f = Fake::new();
        assert_eq!(
            f.run(&ScheduleCmd::Status),
            Done {
                code: 0,
                out: vec![
                    "꺼져 있습니다".into(),
                    "예약이 띄운 실행이 아직 없습니다".into()
                ],
                err: vec![],
            }
        );
        f.run(&ON);
        f.unload();
        assert_eq!(
            f.run(&ScheduleCmd::Status).out[0],
            "예약 파일은 있지만 launchd에 없어 돌지 않습니다. system-ops schedule on 으로 다시 켜세요"
        );
        f.run(&ON);
        // 범위 밖이거나 숫자만이 아닌 시각도 읽지 못한 것입니다.
        let odd = |hour: &str| EXAMPLE.replace("<integer>6<", &format!("<integer>{hour}<"));
        for text in ["demo".to_string(), odd("24"), odd("+6"), odd("")] {
            f.write_plist(&text);
            assert_eq!(
                f.run(&ScheduleCmd::Status).out[0],
                "켜져 있습니다 (시각은 예약 파일에서 읽지 못했습니다)"
            );
        }
        f.remove_plist();
        assert_eq!(
            f.run(&ScheduleCmd::Status).out[0],
            "켜져 있지만 예약 파일이 없습니다. system-ops schedule on 으로 다시 켜세요"
        );
    }

    #[test]
    fn status_shows_only_the_run_that_the_schedule_started() {
        let f = Fake::new();
        std::fs::create_dir_all(f.data()).unwrap();
        let row = |end: Option<End>| Row {
            started: at("2001-01-02T06:00:00Z"),
            ended: end.map(|_| at("2001-01-02T06:03:00Z")),
            end,
            offline: false,
            used: true,
        };
        runs::put(&f.data(), By::Hand, row(Some(End::Good)), Duration::ZERO).unwrap();
        assert_eq!(
            f.run(&ScheduleCmd::Status).out[1],
            "예약이 띄운 실행이 아직 없습니다"
        );
        for (end, want) in [
            (
                Some(End::Good),
                "마지막 실행: 1월 2일 06:00 시작, 1월 2일 06:03 잘 끝남",
            ),
            (
                Some(End::Failed),
                "마지막 실행: 1월 2일 06:00 시작, 1월 2일 06:03 실패 (자세한 것은 데이터 폴더의 unattended.log)",
            ),
            (
                None,
                "마지막 실행: 1월 2일 06:00 시작, 끝이 적히지 않음 (아직 돌고 있거나 끊겼습니다)",
            ),
        ] {
            runs::put(&f.data(), By::Schedule, row(end), Duration::ZERO).unwrap();
            assert_eq!(f.run(&ScheduleCmd::Status).out[1], want);
        }
    }

    #[test]
    fn every_command_says_macos_only_elsewhere() {
        let f = Fake::elsewhere();
        for cmd in [ON, ScheduleCmd::Run, ScheduleCmd::Status, ScheduleCmd::Off] {
            assert_eq!(
                f.run(&cmd),
                Done {
                    code: 1,
                    out: vec![],
                    err: vec!["오류: schedule은 macOS에서만 쓸 수 있습니다".into()]
                }
            );
        }
        assert!(f.calls().is_empty());
    }

    #[test]
    fn a_launchctl_that_cannot_start_writes_nothing() {
        let f = Fake::new();
        f.broken();
        for cmd in [ON, ScheduleCmd::Run, ScheduleCmd::Status, ScheduleCmd::Off] {
            assert_eq!(
                f.run(&cmd),
                Done {
                    code: 1,
                    out: vec![],
                    err: vec!["오류: launchctl을 부르지 못했습니다: demo-error".into()]
                }
            );
        }
        assert!(!f.home().join("Library").exists());
    }

    // src 아래 모든 .rs의 `mod tests {` 앞에서 needle이 든 줄마다 src에서 본 파일의 길을 돌려줍니다.
    // 시험만 쓰는 파일(src/testutil.rs와 이름이 testing.rs인 것)은 뺍니다.
    fn own_lines(needle: &str) -> Vec<String> {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut folders = vec![src.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let shown = path.strip_prefix(&src).unwrap().to_string_lossy();
                if path.extension().is_none_or(|ext| ext != "rs")
                    || path.file_name().is_some_and(|name| name == "testing.rs")
                    || shown == "testutil.rs"
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let hits = text
                    .lines()
                    .take_while(|line| !line.contains("mod tests {"))
                    .filter(|line| line.contains(needle))
                    .count();
                found.extend(std::iter::repeat_n(shown.to_string(), hits));
            }
        }
        found.sort();
        found
    }

    #[test]
    fn the_real_launchctl_is_called_from_one_place_and_never_in_tests() {
        assert!(real_launchctl(&["print", "demo"]).is_err());
        let needle = concat!("/bin/", "launchctl");
        // src 아래 모든 파일의 시험 밖 줄에서 이 글자를 셉니다: src/schedule.rs의 한 줄뿐입니다.
        assert_eq!(own_lines(needle), ["schedule.rs"]);
        // 이름만으로 부르는 줄도 다른 파일에는 없습니다.
        let mut files = own_lines(concat!("launch", "ctl"));
        files.dedup();
        assert_eq!(files, ["schedule.rs"]);
    }

    // 막는 줄은 하나뿐이고, 진짜 것을 부르는 함수 안에서 부르는 줄보다 앞에 있습니다.
    #[test]
    fn the_guard_comes_before_the_call() {
        let own: Vec<&str> = include_str!("schedule.rs")
            .lines()
            .take_while(|line| !line.contains("mod tests {"))
            .collect();
        let at = |needle: &str| -> Vec<usize> {
            (0..own.len())
                .filter(|&i| own[i].contains(needle))
                .collect()
        };
        let guard = at(concat!("cfg!(debug_", "assertions)"));
        let start = at(concat!("fn real_", "launchctl("));
        let call = at(concat!("/bin/", "launchctl"));
        assert_eq!((guard.len(), start.len(), call.len()), (1, 1, 1));
        assert!(start[0] < guard[0] && guard[0] < call[0]);
    }
}
