// 올리는 글(update.sh)을 짓습니다. 장비 하나에 한 번 보내고, 그 장비에서 올릴 항목을 모두 담습니다.
// 장비로 가는 값은 16진 낱말이나 수로만 가고, 글은 풀고 난 값을 한 번 더 봅니다.

use super::answer::{Hello, number, parse_answer, read_fields, unhex};
use super::script::{end_marker, hex};
use super::{Edge, Limits, Target, launch_with, ssh};
use crate::devices::ssh_alias_problem;
use crate::exec::FedLimits;
use crate::report::DeviceReason;
use crate::rules::program::Method;
use std::time::Duration;

// 올리는 글입니다. 고정된 글이라 실행 파일에 넣어 두고, 보낼 때마다 nonce, 제한 시간, 항목 줄을 채웁니다.
// 읽는 글(gather.sh)과 함께 쓰는 네 대목은 그 글의 글자 그대로입니다.
pub const UPDATE: &str = include_str!("update.sh");

// 기록 파일 한 줄의 윗값(바이트)입니다. 줄바꿈까지 셉니다. 쓰는 쪽과 읽는 쪽이 이 상수 하나를 씁니다.
pub const LOG_LINE_MAX: usize = 512;

// 기록의 끝 줄 마지막 칸에 싣는 올린 뒤 첫 줄의 윗값(바이트)입니다. 올리는 글의 `@LA@`이고, 읽는 쪽(`update::log`)이 같은 수를 씁니다.
pub const LOG_AFTER_MAX: usize = 100;

// 기록 파일의 앞을 자르는 윗값(줄)입니다. 줄 수가 이것을 넘거나 크기가 `LOG_OVER × LOG_LINE_MAX`바이트를 넘으면 자릅니다.
pub const LOG_OVER: usize = 200;

// 앞을 자를 때 남기는 끝의 줄 수입니다. 그 가운데 첫 시작 줄 앞의 줄은 버립니다.
pub const LOG_KEEP: usize = 100;

// 장비 하나에서 올릴 항목 하나에 보내는 값입니다. 글의 항목 줄 하나가 됩니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpItem {
    // 답의 줄과 기록의 짝 표시를 항목에 맞추는 번호입니다.
    pub number: usize,
    // 설정의 명령 낱말(없으면 이름)입니다. 글이 읽는 글과 같은 규칙으로 파일을 다시 찾습니다.
    pub command: String,
    // 읽기에서 장비가 답한 실제 경로입니다. 답한 바이트 그대로입니다.
    pub real: Vec<u8>,
    // 읽기에서 받은 --version의 표준 출력입니다. 답한 바이트 그대로입니다.
    pub stdout: Vec<u8>,
    // 읽기에서 받은 --version의 표준 오류입니다. 답한 바이트 그대로입니다.
    pub stderr: Vec<u8>,
    // 올리는 방법입니다. 설치 방법 표의 방법(번호 1, 2)이거나, 보안 예외로 고른 버전의 npm 줄(번호 3)입니다. 글에는 그 번호가 갑니다.
    pub method: Method,
    // 찍을 버전입니다. 숫자.숫자.숫자 꼴입니다.
    pub version: String,
    // (npm) 꾸러미 이름입니다. 다른 방법에서는 빈 글입니다.
    pub package: String,
    // (npm) 꾸러미 폴더 <P>입니다. 다른 방법에서는 빈 글입니다.
    pub prefix: String,
    // (npm) --before에 줄 때 <T>입니다. UTC의 고정 꼴 YYYY-MM-DDTHH:MM:SSZ입니다. 다른 방법에서는 빈 글입니다.
    pub before: String,
    // 기록에 적을 이름입니다. 글은 16진 그대로 적고 풀지 않습니다.
    pub name: String,
    // 올리기 전 버전입니다. 기록에 적습니다.
    pub from: String,
    // 들어온 길입니다. d(직접), a(`--allowed`), s(화면의 단추) 가운데 하나입니다.
    pub route: char,
    // (npm의 예외) 나이 검사에서 함께 뺄 조각의 이름들입니다. 다른 방법에서는 비어 있습니다. 항목 줄의 끝에 하나씩 붙습니다.
    pub pieces: Vec<String>,
}

// 올리는 글의 시간(초)과 크기(바이트)의 한도입니다. 읽는 글과 함께 쓰는 한도(PATH 읽기, --version)는 Limits에 있습니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateLimits {
    // 올리는 명령 하나에 주는 시간입니다. 지나면 TERM을 보냅니다.
    pub upgrade: u64,
    // TERM 뒤 KILL을 보내기까지의 시간입니다.
    pub grace: u64,
    // 항목 하나의 예산입니다. 올리는 명령과 TERM 뒤의 기다림, 두 번의 --version, 덤을 더한 것입니다.
    pub budget: u64,
    // 장비 하나의 윗값입니다. 지난 시간에 항목 하나의 예산을 더해 이것을 넘으면 그 항목은 시작하지 않습니다.
    pub cap: u64,
    // 올리는 명령의 출력에서 받는 앞부분의 크기입니다.
    pub output: usize,
    // 올리는 글의 답에서 받는 크기입니다.
    pub answer: usize,
    // 이 맥의 기다림 끝에 더하는 덤입니다.
    pub margin: u64,
}

impl Default for UpdateLimits {
    fn default() -> Self {
        UpdateLimits {
            upgrade: 300,
            grace: 10,
            budget: 340,
            cap: 1200,
            output: 8192,
            answer: 4 << 20,
            margin: 30,
        }
    }
}

// 항목 하나를 항목 줄로 바꿉니다. 꼴은 `fq_up <번호> x<명령> x<실제 경로> x<표준 출력> x<표준 오류> <방법 번호> x<버전> x<꾸러미> x<P> x<T> x<기록 이름> x<전 버전> <길>`이고, 조각이 있으면 그 뒤에 조각마다 ` x<조각>`이 붙습니다.
// 조각은 방법을 보지 않고 있는 대로 붙입니다. 다른 방법에 잘못 실린 조각을 여기서 조용히 빼지 않고 장비가 거절하게 둡니다.
// 16진 낱말마다 앞에 x를 붙여, 빈 값도 낱말 하나가 되고 자리가 밀리지 않게 합니다.
// 줄에 드는 글자는 영문 소문자, 숫자, `_`, 공백뿐입니다. 길은 영문 소문자일 때만 그대로 적고, 다른 글자는 글이 받지 않는 `_`로 적습니다.
pub fn up_line(item: &UpItem) -> String {
    let x = |bytes: &[u8]| format!("x{}", hex(bytes));
    let route = if item.route.is_ascii_lowercase() {
        item.route
    } else {
        '_'
    };
    let mut line = format!(
        "fq_up {} {} {} {} {} {} {} {} {} {} {} {} {}",
        item.number,
        x(item.command.as_bytes()),
        x(&item.real),
        x(&item.stdout),
        x(&item.stderr),
        item.method.number(),
        x(item.version.as_bytes()),
        x(item.package.as_bytes()),
        x(item.prefix.as_bytes()),
        x(item.before.as_bytes()),
        x(item.name.as_bytes()),
        x(item.from.as_bytes()),
        route,
    );
    for piece in &item.pieces {
        line.push(' ');
        line.push_str(&x(piece.as_bytes()));
    }
    line
}

// 올리는 글을 만듭니다. 자리 표시를 채우고, 항목 줄을 마지막에 넣어 그 줄이 다른 자리 표시에 닿지 않게 합니다.
// nonce는 new_nonce가 만든 16진수만 들어온다고 보고 따로 보지 않습니다.
pub fn build_update_script(
    nonce: &str,
    items: &[UpItem],
    limits: &Limits,
    up: &UpdateLimits,
) -> String {
    let lines: String = items
        .iter()
        .map(|item| format!("{}\n", up_line(item)))
        .collect();
    UPDATE
        .replace("@NONCE@", nonce)
        .replace("@TI@", &limits.path.to_string())
        .replace("@TP@", &limits.program.to_string())
        .replace("@TU@", &up.upgrade.to_string())
        .replace("@TG@", &up.grace.to_string())
        .replace("@TB@", &up.budget.to_string())
        .replace("@TM@", &up.cap.to_string())
        .replace("@OC@", &up.output.to_string())
        .replace("@LM@", &LOG_LINE_MAX.to_string())
        .replace("@LA@", &LOG_AFTER_MAX.to_string())
        .replace("@LO@", &LOG_OVER.to_string())
        .replace("@LK@", &LOG_KEEP.to_string())
        .replace("@UPS@", &lines)
}

// 이 맥이 올리는 글의 답을 기다리는 시간입니다. 장비 안의 제한의 합보다 길어 장비가 먼저 끝내고 답하게 합니다.
// connect + start + path + spare + min(cap, budget × 항목 수) + margin초이고, 셈이 넘치면 가장 큰 값으로 멈춥니다.
pub fn update_wait(limits: &Limits, up: &UpdateLimits, items: usize) -> Duration {
    let run = u64::try_from(items)
        .unwrap_or(u64::MAX)
        .saturating_mul(up.budget)
        .min(up.cap);
    let secs = limits
        .connect
        .saturating_add(limits.start)
        .saturating_add(limits.path)
        .saturating_add(limits.spare)
        .saturating_add(run)
        .saturating_add(up.margin);
    Duration::from_secs(secs)
}

// 장비째 아무것도 올리지 않고 멈춘 까닭입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceStop {
    // 다른 장비에 닿지 못함입니다. ssh가 찍은 글은 싣지 않습니다.
    Unreachable(DeviceReason),
    // 장비를 읽지 못함입니다(셸을 띄우지 못함, hello가 없음, hello ok=0).
    Unread(DeviceReason),
    // dev st=busy: 다른 올리기가 잠금을 쥐고 있습니다.
    Busy,
    // dev st=noperl: perl 갈래의 시간 제한 장치가 없습니다.
    NoPerl,
    // dev st=nopath: PATH를 읽지 못했습니다.
    NoPath,
    // dev st=nostate: 상태 폴더나 두 파일을 쓸 수 없습니다.
    NoState,
    // dev st=nolock: 잠금이 듣지 않습니다.
    NoLock,
}

// 항목 하나의 답입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemAnswer {
    // st=bad: 값이 어긋남입니다.
    Bad,
    // st=changed: 읽은 뒤에 바뀜입니다.
    Changed,
    // st=nonpm: npm 없음입니다.
    NoNpm,
    // st=nolog: 기록을 쓸 수 없음입니다.
    NoLog,
    // st=late: 장비 하나의 윗값에 걸려 시작하지 않음입니다.
    Late,
    // st=ran: 명령을 돌렸습니다. code가 None이면 시간 초과입니다. after는 올린 뒤 --version의 첫 줄, output은 명령의 출력 앞부분입니다.
    Ran {
        code: Option<u16>,
        after: Vec<u8>,
        output: Vec<u8>,
    },
    // 그 번호의 바른 up 줄이 없습니다. 결과를 모름입니다.
    Missing,
}

// 장비 하나에 보낸 올리는 글의 답입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateAnswer {
    // 장비째 멈췄으면 그 까닭입니다.
    pub stop: Option<DeviceStop>,
    // 보낸 항목마다의 답입니다. 보낸 차례이고 길이가 같습니다.
    pub items: Vec<ItemAnswer>,
    // end 기록을 받았는지입니다. 지금은 시험만 읽습니다.
    pub ended: bool,
}

// 올리는 글의 답을 읽습니다. numbers는 보낸 항목의 번호를 보낸 차례로 담습니다.
// hello와 path는 읽는 글의 답과 같이 parse_answer로 읽습니다. hello가 없으면 Unread(NoAnswer), ok=0이면 Unread(NoTools)입니다.
// dev·up·end는 같은 법으로 가릅니다: 줄바꿈으로 끝난 줄만, 이번 nonce가 붙은 줄만 봅니다. up 줄은 마지막 낱말이 z=1이고
// 그 갈래의 칸만 바르게 있을 때만 읽고, 어긋난 줄은 줄째 버립니다. 번호마다 처음의 바른 줄을 쓰고, 줄이 없는 번호는 Missing입니다.
pub fn parse_update_answer(bytes: &[u8], nonce: &str, numbers: &[usize]) -> UpdateAnswer {
    let mut stop = match parse_answer(bytes, nonce).hello {
        None => Some(DeviceStop::Unread(DeviceReason::NoAnswer)),
        Some(Hello::NotOk) => Some(DeviceStop::Unread(DeviceReason::NoTools)),
        Some(Hello::Ok { .. }) => None,
    };
    let head = format!("FQ1 {nonce} ");
    let mut items = vec![ItemAnswer::Missing; numbers.len()];
    let mut taken = vec![false; numbers.len()];
    let mut ended = false;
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
        match kind {
            "dev" => {
                let Some(fields) = read_fields(tokens) else {
                    continue;
                };
                let found = match fields.get("st").copied() {
                    Some("noperl") => Some(DeviceStop::NoPerl),
                    Some("nopath") => Some(DeviceStop::NoPath),
                    Some("nostate") => Some(DeviceStop::NoState),
                    Some("busy") => Some(DeviceStop::Busy),
                    Some("nolock") => Some(DeviceStop::NoLock),
                    // locked와 모르는 낱말은 멈춤이 아닙니다.
                    _ => None,
                };
                if stop.is_none() {
                    stop = found;
                }
            }
            "up" => {
                // 마지막 낱말이 z=1이어야 줄이 끝까지 온 것입니다. 끊긴 줄 뒤에 다른 글의 줄바꿈이 붙은 꼴을 거릅니다.
                if !rest.ends_with(" z=1") {
                    continue;
                }
                let Some((index, answer)) = read_fields(tokens).and_then(|f| read_up(&f)) else {
                    continue;
                };
                if let Some(at) = numbers.iter().position(|&n| n == index)
                    && !taken[at]
                {
                    taken[at] = true;
                    items[at] = answer;
                }
            }
            // end 기록은 `end n=<수>` 한 꼴입니다.
            "end"
                if read_fields(tokens).is_some_and(|f| {
                    f.len() == 1 && f.get("n").and_then(|n| number(n)).is_some()
                }) =>
            {
                ended = true;
            }
            // hello와 path는 위에서 읽었고, 찾는 규칙이 찍는 item과 oth 줄, 모르는 종류는 버립니다.
            _ => {}
        }
    }
    UpdateAnswer { stop, items, ended }
}

// up 줄의 칸을 읽어 번호와 답을 돌려줍니다. 칸은 꼭 그 갈래의 것만 있어야 합니다.
fn read_up(fields: &super::answer::Fields<'_>) -> Option<(usize, ItemAnswer)> {
    let index = number(fields.get("i")?)?;
    if fields.get("z").copied() != Some("1") {
        return None;
    }
    let state = fields.get("st").copied()?;
    let plain = |answer: ItemAnswer| (fields.len() == 3).then_some(answer);
    let answer = match state {
        "bad" => plain(ItemAnswer::Bad)?,
        "changed" => plain(ItemAnswer::Changed)?,
        "nonpm" => plain(ItemAnswer::NoNpm)?,
        "nolog" => plain(ItemAnswer::NoLog)?,
        "late" => plain(ItemAnswer::Late)?,
        "ran" => {
            if fields.len() != 7 {
                return None;
            }
            let code = match fields.get("code").copied()? {
                "t" => None,
                text => Some(u16::try_from(number(text)?).ok().filter(|&c| c <= 255)?),
            };
            if !matches!(fields.get("npm").copied()?, "p" | "s" | "-") {
                return None;
            }
            ItemAnswer::Ran {
                code,
                after: unhex(fields.get("after")?)?,
                output: unhex(fields.get("out")?)?,
            }
        }
        _ => return None,
    };
    Some((index, answer))
}

// 시험 빌드에서만 도는 지킴입니다. 올리는 글이 Rig(crate::update::testing)가 만든 홈과 가짜 ssh, 가짜 npm에만 가게 합니다.
// 하나라도 걸리면 글을 띄우기 전에 panic합니다.
fn rig_guard(target: &Target, items: &[UpItem], edge: &Edge) {
    use std::os::unix::ffi::OsStrExt;
    const MARK: &str = ".fq-update-rig";
    assert!(
        edge.home.join(MARK).is_file(),
        "올리는 글은 {MARK} 표시 파일이 있는 홈에서만 띄웁니다: {}",
        edge.home.display()
    );
    let root = edge.home.parent();
    let device_home = match target {
        Target::ThisDevice => edge.home.clone(),
        Target::Ssh { alias } => {
            let ssh = std::path::Path::new(&edge.ssh);
            assert!(
                root.is_some() && ssh.parent() == root && ssh.is_file(),
                "ssh는 {MARK} 홈의 윗폴더에 있는 가짜만 씁니다: {:?}",
                edge.ssh
            );
            root.unwrap_or(&edge.home)
                .join(format!("remote-{alias}"))
                .join("home")
        }
    };
    // npm을 돌리는 방법은 둘입니다(평소의 줄과 예외의 줄). 아래의 두 지킴은 둘 모두에 듭니다.
    // 방법을 빠짐없이 갈라 두어, 방법이 늘면 그것이 npm을 돌리는지를 여기서 정해야 컴파일됩니다.
    let runs_npm = |item: &UpItem| match item.method {
        Method::ClaudeNative => false,
        Method::NpmGlobal | Method::NpmException => true,
    };
    if items.iter().any(runs_npm) {
        let fakes_only = std::fs::read_to_string(device_home.join(MARK))
            .is_ok_and(|text| text.contains("path=fakes-only"));
        assert!(
            device_home.join("bin/npm").symlink_metadata().is_ok() || fakes_only,
            "npm 전역 항목은 가짜 npm이 있는 {MARK} 홈에서만 올립니다: {}",
            device_home.display()
        );
    }
    // 글은 항목의 실제 경로를 돌리고, npm이면 <P>/bin/npm을 먼저 씁니다. 둘 다 Rig 안이어야 합니다.
    // 글자의 앞부분이 아니라 경로의 마디로 견주고, `..` 마디가 든 경로는 밖으로 봅니다.
    let under = |path: &std::path::Path, base: &std::path::Path| {
        path.starts_with(base)
            && !path
                .components()
                .any(|part| part == std::path::Component::ParentDir)
    };
    for item in items {
        let real = std::path::Path::new(std::ffi::OsStr::from_bytes(&item.real));
        assert!(
            root.is_some_and(|root| under(real, root)),
            "항목의 실제 경로는 {MARK} 홈의 윗폴더 아래에만 둡니다: {}",
            real.display()
        );
        if runs_npm(item) {
            assert!(
                under(std::path::Path::new(&item.prefix), &device_home),
                "npm 전역 항목의 꾸러미 폴더는 {MARK} 홈 아래에만 둡니다: {}",
                item.prefix
            );
        }
    }
}

// 장비 하나에 올리는 글을 보내고 답을 항목마다의 결과로 풉니다. nonce는 new_nonce가 만든 것입니다.
// 아무것도 찍지 않고, ssh가 찍은 글을 돌려주지 않습니다. 멈춘 답의 items는 모두 Missing이고 길이는 늘 items.len()입니다.
pub fn send_update(
    target: &Target,
    items: &[UpItem],
    edge: &Edge,
    up: &UpdateLimits,
    nonce: &str,
) -> UpdateAnswer {
    if cfg!(test) {
        rig_guard(target, items, edge);
    }
    let stopped = |stop: DeviceStop| UpdateAnswer {
        stop: Some(stop),
        items: vec![ItemAnswer::Missing; items.len()],
        ended: false,
    };
    // 별칭은 ssh의 명령 줄에 들어가므로 띄우기 바로 전에 다시 봅니다.
    if let Target::Ssh { alias } = target
        && ssh_alias_problem(alias).is_some()
    {
        return stopped(DeviceStop::Unreachable(DeviceReason::BadName));
    }
    let text = build_update_script(nonce, items, &edge.limits, up);
    let limits = FedLimits {
        total: update_wait(&edge.limits, up, items.len()),
        cap: up.answer,
        end_marker: Some(end_marker(nonce)),
        after_end: Duration::from_secs(edge.limits.after_end),
    };
    let launched = match launch_with(target, &text, &limits, edge) {
        Ok(launched) => launched,
        // 띄우지 못한 것이 이 장비의 셸이면 장비를 읽지 못한 것이고, ssh면 다른 장비에 닿지 못한 것입니다.
        Err(_) => {
            return stopped(match target {
                Target::ThisDevice => DeviceStop::Unread(DeviceReason::NoShell),
                Target::Ssh { .. } => DeviceStop::Unreachable(DeviceReason::NoSsh),
            });
        }
    };
    let numbers: Vec<usize> = items.iter().map(|item| item.number).collect();
    let mut answer = parse_update_answer(&launched.stdout, nonce, &numbers);
    // hello가 없을 때입니다. 읽는 길과 같이, 255로 끝났거나 hello도 없이 기다림이 다 된 ssh만 닿지 못한 것으로 봅니다.
    if answer.stop == Some(DeviceStop::Unread(DeviceReason::NoAnswer))
        && matches!(target, Target::Ssh { .. })
        && (launched.code == Some(255) || launched.timed_out)
    {
        answer.stop = Some(DeviceStop::Unreachable(ssh::unreachable_reason(
            &launched.stderr,
            launched.timed_out,
            launched.code,
        )));
    }
    if answer.stop.is_some() {
        answer.items = vec![ItemAnswer::Missing; items.len()];
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reach::answer::{ItemRecord, Mix, parse_answer};
    use crate::reach::script::tests::{cut_places, shells, top_lines};
    use crate::reach::script::{GATHER, build_script};
    use crate::reach::{DeviceAsks, ProgramAsk};
    use crate::reach::{Edge, Target};
    use crate::report::DeviceReason;
    use crate::rules::program::{INSTALL_TABLE, Upgrade};
    use crate::update::testing::Rig as Dev;
    use crate::update::testing::Rig;
    use std::collections::BTreeSet;
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    const NONCE: &str = "00112233445566778899aabbccddeeff";
    // 글을 넣은 셸 하나가 끝나기를 기다리는 시간(초)입니다. 넘기면 그 셸을 끝내고 시험이 떨어집니다.
    const WATCHDOG_SECS: u64 = 120;
    // 글을 넣는 셸이 물려받는 PATH입니다. 시스템 폴더뿐입니다.
    const BASE_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
    // 셸이 풀어 읽으면 홈에 pwned 파일을 남기는 글입니다. 작은따옴표를 닫는 꼴, 명령 치환, 백틱, 줄바꿈, 큰따옴표가 들었고 `-x`로 시작합니다.
    // 줄바꿈으로 끝나지 않아, 풀어 담은 값을 다시 16진으로 바꿔 견주는 검사는 지나갑니다.
    const HOSTILE: &str = "-x'; touch \"$HOME/pwned\"; '$(touch $HOME/pwned)`touch $HOME/pwned`\n\"; touch $HOME/pwned; \"";
    // 함께 쓰는 네 대목의 닻입니다: 시작 줄, 끝 줄, 끝 줄을 넣는가. 첫 시험의 것과 같습니다.
    const SHARED: [(&str, &str, bool); 4] = [
        ("FQ_M=FQ1 FQ_N=@NONCE@\n", "# fq_item INDEX HEX", false),
        (
            "  fq_c=$(fq_unhex \"$2\") || fq_c=\n",
            "  fq_fr=\"file=",
            false,
        ),
        ("  fq_mix=$(\n", "  fq_rec \"item i=$1 st=ran", false),
        (
            "  FQ_P0=$PATH\n",
            "  fq_rec \"path src=$fq_src i=$fq_i\"\n",
            true,
        ),
    ];

    // 올리는 글을 셸에 넣어 받은 답입니다.
    struct Ran {
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    }

    impl Ran {
        // 이번 nonce의 기록들입니다(앞머리를 뗀 것). 줄바꿈으로 끝난 줄만 읽습니다.
        fn records(&self) -> Vec<String> {
            let head = format!("FQ1 {NONCE} ");
            let text = String::from_utf8_lossy(&self.stdout);
            let mut pieces: Vec<&str> = text.split('\n').collect();
            pieces.pop();
            pieces
                .into_iter()
                .filter_map(|line| line.strip_prefix(&head))
                .map(str::to_string)
                .collect()
        }

        // up 줄들의 낱말(`up`을 뗀 것)입니다. `z=1`로 끝난 줄만 읽습니다.
        fn ups(&self) -> Vec<Vec<String>> {
            self.records()
                .iter()
                .filter_map(|rec| rec.strip_prefix("up "))
                .map(|rest| rest.split(' ').map(str::to_string).collect::<Vec<_>>())
                .filter(|words| words.last().is_some_and(|last| last == "z=1"))
                .collect()
        }

        // 그 번호의 up 줄의 `st=` 낱말. 줄이 없으면 None
        fn up(&self, number: usize) -> Option<String> {
            self.field(number, "st")
        }

        // 그 번호의 up 줄의 `key=` 값
        fn field(&self, number: usize, key: &str) -> Option<String> {
            let wanted = format!("i={number}");
            let head = format!("{key}=");
            self.ups()
                .into_iter()
                .find(|words| words.first() == Some(&wanted))?
                .iter()
                .find_map(|word| word.strip_prefix(&head).map(str::to_string))
        }

        // 그 번호의 up 줄의 `key=` 값(16진)을 풀어 글로. 칸이 없거나 값이 16진이 아니면 panic
        fn text(&self, number: usize, key: &str) -> String {
            let Some(value) = self.field(number, key) else {
                panic!("up i={number} 줄에 {key} 칸이 없습니다");
            };
            assert!(
                value.len().is_multiple_of(2)
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "{key}: {value}"
            );
            let bytes: Vec<u8> = (0..value.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&value[at..at + 2], 16).unwrap())
                .collect();
            String::from_utf8_lossy(&bytes).into_owned()
        }

        // up 줄의 번호를 온 차례로
        fn up_numbers(&self) -> Vec<usize> {
            self.ups()
                .iter()
                .filter_map(|words| words.first()?.strip_prefix("i=")?.parse().ok())
                .collect()
        }

        // dev 줄들의 st 낱말
        fn dev(&self) -> Vec<String> {
            self.records()
                .iter()
                .filter_map(|rec| rec.strip_prefix("dev st="))
                .map(str::to_string)
                .collect()
        }

        // end 줄이 있는가
        fn ended(&self) -> bool {
            self.records().iter().any(|rec| rec.starts_with("end n="))
        }
    }

    // 임시 홈에서 읽는 글과 올리는 글을 돌리는 법입니다.
    trait Feed {
        // 읽는 글(build_script)로 그 명령을 한 번 읽어 real·stdout·stderr를 장비가 답한 바이트 그대로 채움.
        // method ClaudeNative, version "2.1.98", from "2.1.97", name은 command, route 'd', 나머지는 빈 글
        fn item(&self, shell: &str, number: usize, command: &str) -> UpItem;
        // npm_pkg(pkg, from)을 놓고 읽은 항목. method NpmGlobal, package pkg, prefix <P>, before "2026-12-15T03:04:05Z", version to
        fn npm_item(
            &self,
            shell: &str,
            number: usize,
            pkg: &str,
            from: &str,
            to: &str,
        ) -> (UpItem, PathBuf);
        // build_update_script(NONCE, items, &Limits::default(), &UpdateLimits::default())를 run_text로
        fn run(&self, shell: &str, items: &[UpItem]) -> Ran;
        fn run_with(&self, shell: &str, items: &[UpItem], up: &UpdateLimits) -> Ran;
        // SHELL=/bin/sh
        fn run_text(&self, shell: &str, text: &str) -> Ran;
        fn run_text_as(&self, shell: &str, text: &str, user_shell: &str) -> Ran;
        // run과 같은 환경으로 띄우기만 한다. 표준 오류는 버린다. 셸은 다섯 신호를 기본값으로 돌려놓는 perl 한 줄이 띄운다
        fn start(&self, shell: &str, items: &[UpItem]) -> Running;
        // start와 같되 셸을 새 프로세스 묶음의 머리로 띄운다. 그 묶음 전체에 신호를 보내 보는 시험만 쓴다
        fn start_leading(&self, shell: &str, items: &[UpItem]) -> Leading;
        // run_text의 바이트 꼴(잘린 글)
        fn run_bytes(&self, shell: &str, bytes: &[u8]) -> Ran;
    }

    impl Feed for Dev {
        fn item(&self, shell: &str, number: usize, command: &str) -> UpItem {
            let asks = DeviceAsks {
                programs: vec![ProgramAsk {
                    name: command.to_string(),
                    command: command.to_string(),
                }],
                deploy: false,
                uplog: false,
            };
            let script = build_script(NONCE, &asks, &Limits::default());
            assert_eq!(script.sent, 1, "{command}");
            let ran = self.run_text(shell, &script.text);
            let answer = parse_answer(&ran.stdout, NONCE);
            let Some(ItemRecord::Ran {
                real,
                mix: Some(Mix { stdout, stderr, .. }),
                ..
            }) = answer.items.get(&0).cloned()
            else {
                panic!(
                    "{shell}: {command}을 읽지 못했습니다: {}",
                    String::from_utf8_lossy(&ran.stdout)
                );
            };
            UpItem {
                number,
                command: command.to_string(),
                real,
                stdout,
                stderr,
                method: Method::ClaudeNative,
                version: "2.1.98".into(),
                package: String::new(),
                prefix: String::new(),
                before: String::new(),
                name: command.to_string(),
                from: "2.1.97".into(),
                route: 'd',
                pieces: Vec::new(),
            }
        }

        fn npm_item(
            &self,
            shell: &str,
            number: usize,
            pkg: &str,
            from: &str,
            to: &str,
        ) -> (UpItem, PathBuf) {
            let prefix = self.npm_pkg(pkg, from);
            let item = UpItem {
                method: Method::NpmGlobal,
                version: to.to_string(),
                package: pkg.to_string(),
                prefix: prefix.to_str().unwrap().to_string(),
                before: "2026-12-15T03:04:05Z".into(),
                from: from.to_string(),
                ..self.item(shell, number, pkg)
            };
            (item, prefix)
        }

        fn run(&self, shell: &str, items: &[UpItem]) -> Ran {
            self.run_with(shell, items, &UpdateLimits::default())
        }

        fn run_with(&self, shell: &str, items: &[UpItem], up: &UpdateLimits) -> Ran {
            self.run_text(
                shell,
                &build_update_script(NONCE, items, &Limits::default(), up),
            )
        }

        fn run_text(&self, shell: &str, text: &str) -> Ran {
            self.run_text_as(shell, text, "/bin/sh")
        }

        fn run_text_as(&self, shell: &str, text: &str, user_shell: &str) -> Ran {
            feed_with(self, shell, text.as_bytes(), user_shell, BASE_PATH)
        }

        fn start(&self, shell: &str, items: &[UpItem]) -> Running {
            start_shell(self, shell, items, false)
        }

        fn start_leading(&self, shell: &str, items: &[UpItem]) -> Leading {
            Leading(start_shell(self, shell, items, true))
        }

        fn run_bytes(&self, shell: &str, bytes: &[u8]) -> Ran {
            feed_with(self, shell, bytes, "/bin/sh", BASE_PATH)
        }
    }

    // start와 start_leading의 몸입니다. lead가 참이면 셸을 새 프로세스 묶음의 머리로 띄웁니다. 그때는 띄운 자식의 번호가 곧 그 묶음의 번호입니다.
    fn start_shell(dev: &Dev, shell: &str, items: &[UpItem], lead: bool) -> Running {
        use std::os::unix::process::CommandExt;
        let text = build_update_script(NONCE, items, &Limits::default(), &UpdateLimits::default());
        // 시험을 돌리는 쪽이 신호를 무시로 물려줘도 셸은 기본값으로 시작한다. 무시로 물려받은 신호에는 셸이 처리기를 둘 수 없다.
        // perl은 제 자리에서 셸로 바뀌므로(exec) 띄운 자식의 번호가 그대로 셸의 번호다.
        let mut command = Command::new("/usr/bin/perl");
        command
            .arg("-e")
            .arg("$SIG{$_} = \"DEFAULT\" for qw(HUP INT QUIT TERM PIPE); exec @ARGV")
            .arg(shell)
            .arg("-s")
            .env_clear()
            .env("HOME", &dev.home)
            .env("USER", "demo-user")
            .env("LOGNAME", "demo-user")
            .env("PATH", BASE_PATH)
            .env("SHELL", "/bin/sh")
            .current_dir(&dev.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if lead {
            command.process_group(0);
        }
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        // 셸이 다 읽기 전에 끝나면 쓰기가 BrokenPipe로 끝나므로 그 오류는 버립니다.
        thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
        let stdout = child.stdout.take();
        Running { child, stdout }
    }

    // 홈에서 본 상태 폴더의 윗폴더, 상태 폴더, 그 안의 두 파일입니다. 글에 박힌 고정 경로를 시험이 따로 적어 둔 것입니다.
    const STATE: [&str; 4] = [
        ".local/state",
        ".local/state/system-ops",
        ".local/state/system-ops/lock",
        ".local/state/system-ops/updates.log",
    ];

    // 띄워 둔 올리는 글입니다. 도는 동안 신호를 보내거나 읽는 끝을 닫아 볼 수 있습니다.
    struct Running {
        child: std::process::Child,
        stdout: Option<std::process::ChildStdout>,
    }

    impl Running {
        // `/bin/kill -<name> <pid>`. 셸 하나에만 보낸다(묶음이 아니다)
        fn signal(&self, name: &str) {
            let pid = self.child.id();
            assert!(pid > 1, "{pid}");
            let status = Command::new("/bin/kill")
                .arg(format!("-{name}"))
                .arg(pid.to_string())
                .status()
                .unwrap();
            assert!(status.success(), "{name}");
        }

        // 읽는 끝을 닫는다(이 맥이 기다리기를 그만둔 꼴)
        fn close_reader(&mut self) {
            drop(self.stdout.take());
        }

        // try_wait를 50ms마다 600번까지. 넘으면 panic
        fn wait_exit(&mut self) {
            for _ in 0..600 {
                if self.child.try_wait().unwrap().is_some() {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            panic!("띄운 셸이 30초 안에 끝나지 않았습니다");
        }

        // 이 셸이 띄운 프로세스 가운데 시간 제한 장치와 올리는 명령(그 묶음)을 뺀 나머지의 pid입니다. 글의 하위 셸들과 출력을 읽는 쪽입니다.
        // 올리는 명령은 시간 제한 장치가 새 세션에 띄우므로, 이 셸 아래에서 제 pid가 묶음 번호인 하나이고 그 부모가 시간 제한 장치입니다. 명령이 도는 동안에 부릅니다.
        fn helpers(&self) -> Vec<u32> {
            let out = Command::new("/bin/ps")
                .args(["-A", "-o", "pid=,ppid=,pgid="])
                .output()
                .unwrap();
            assert!(out.status.success());
            let rows: Vec<[u32; 3]> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|line| {
                    let numbers: Vec<u32> = line
                        .split_whitespace()
                        .filter_map(|word| word.parse().ok())
                        .collect();
                    <[u32; 3]>::try_from(numbers).ok()
                })
                .collect();
            let mut under = vec![self.child.id()];
            let mut at = 0;
            while at < under.len() {
                let parent = under[at];
                under.extend(rows.iter().filter(|row| row[1] == parent).map(|row| row[0]));
                at += 1;
            }
            let under = &under[1..];
            let leaders: Vec<&[u32; 3]> = rows
                .iter()
                .filter(|row| row[0] == row[2] && under.contains(&row[0]))
                .collect();
            assert_eq!(leaders.len(), 1, "{leaders:?}");
            let (command, timer) = (leaders[0][0], leaders[0][1]);
            assert!(under.contains(&timer), "{timer}");
            let rest: Vec<u32> = rows
                .iter()
                .filter(|row| under.contains(&row[0]) && row[0] != timer && row[2] != command)
                .map(|row| row[0])
                .collect();
            assert!(!rest.is_empty());
            rest
        }

        // 이 셸이 머리인 프로세스 묶음에 아직 살아 있는 것들의 pid입니다. 끝났으나 거두지 않은 것(ps의 상태가 Z로 시작)은 뺍니다.
        // start_leading으로 띄운 셸에서만 뜻이 있고, 그 셸을 거두기 전에 부릅니다. 거두지 않은 동안에는 그 번호가 이 묶음의 것입니다.
        fn alive_in_group(&self) -> Vec<u32> {
            let group = self.child.id();
            let out = Command::new("/bin/ps")
                .args(["-A", "-o", "pid=,pgid=,stat="])
                .output()
                .unwrap();
            assert!(out.status.success());
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|line| {
                    let mut words = line.split_whitespace();
                    let pid: u32 = words.next()?.parse().ok()?;
                    let pgid: u32 = words.next()?.parse().ok()?;
                    let state = words.next()?;
                    (pgid == group && !state.starts_with('Z')).then_some(pid)
                })
                .collect()
        }

        // 표준 출력을 끝까지 읽고 기다린다(120초 감시)
        fn finish(mut self) -> Ran {
            let Some(mut stdout) = self.stdout.take() else {
                panic!("읽는 끝을 이미 닫았습니다");
            };
            let (sender, receiver) = mpsc::channel();
            thread::spawn(move || {
                let mut out = Vec::new();
                let _ = stdout.read_to_end(&mut out);
                let _ = sender.send(out);
            });
            let Ok(stdout) = receiver.recv_timeout(Duration::from_secs(WATCHDOG_SECS)) else {
                let _ = self.child.kill();
                panic!("띄운 셸이 {WATCHDOG_SECS}초 안에 끝나지 않았습니다");
            };
            self.child.wait().unwrap();
            Ran {
                stdout,
                stderr: Vec::new(),
            }
        }
    }

    // 새 프로세스 묶음의 머리로 띄워 둔 올리는 글입니다. 할 수 있는 일은 그 묶음 전체에 신호를 한 번 보내는 것뿐이고, 보내면 보통의 Running이 됩니다.
    // 이 값인 동안에는 띄운 자식을 거두는 함수가 없습니다. 거두지 않은 자식의 번호는 다른 프로세스가 다시 쓸 수 없으므로, 그 번호의 묶음은 이 시험이 만든 바로 그 묶음입니다.
    struct Leading(Running);

    impl Leading {
        // 묶음 전체에 신호를 보낸다(`/bin/kill -<name> -- -<pid>`). 한 묶음에 한 번뿐이다(보내면 이 값이 없어진다). 시험이 kill에 음수를 주는 곳은 여기 하나다.
        // 보내기 전에 본다: 신호가 HUP·INT·TERM 가운데 하나이고, 번호가 1보다 크고, 그 번호의 프로세스가 지금 이 시험의 바로 아래 자식이며(아직 거두지 않았다)
        // 제 묶음의 머리이고(`ps -o pgid=`의 답이 그 번호다), 그 묶음이 이 시험이 든 묶음이 아니다. 하나라도 어긋나면 아무것도 보내지 않고 떨어진다.
        fn signal_group(self, name: &str) -> Running {
            assert!(["HUP", "INT", "TERM"].contains(&name), "{name}");
            let (pid, own) = (self.0.child.id(), std::process::id());
            assert!(pid > 1, "{pid}");
            assert_eq!(
                ps_numbers(&["-o", "ppid=,pgid=", "-p", &pid.to_string()]),
                [own, pid],
                "{pid}: 이 시험이 띄워 아직 거두지 않은, 제 묶음의 머리인 자식이 아닙니다"
            );
            let mine = ps_numbers(&["-o", "pgid=", "-p", &own.to_string()]);
            assert!(
                mine.len() == 1 && mine[0] != pid,
                "{pid}: 이 시험이 든 묶음입니다: {mine:?}"
            );
            let status = Command::new("/bin/kill")
                .arg(format!("-{name}"))
                .arg("--")
                .arg(format!("-{pid}"))
                .status()
                .unwrap();
            assert!(status.success(), "{name}");
            self.0
        }
    }

    // `/bin/ps <args>`가 찍은 수들입니다. ps가 실패했거나(그런 프로세스가 없다) 수가 아닌 낱말이 섞여 있으면 빈 목록입니다.
    fn ps_numbers(args: &[&str]) -> Vec<u32> {
        let out = Command::new("/bin/ps").args(args).output().unwrap();
        if !out.status.success() {
            return Vec::new();
        }
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .map(|word| word.parse().ok())
            .collect::<Option<Vec<u32>>>()
            .unwrap_or_default()
    }

    // 그 일이 일어나는지를 50ms마다 tries번까지 봅니다. 일어나면 곧 참을, 끝까지 일어나지 않으면 거짓을 돌려줍니다.
    // 일어나지 않아야 할 일을 정해 둔 동안 지켜볼 때 씁니다. 일어나야 할 일은 Rig의 wait_for와 wait_until로 기다립니다.
    fn happens_within(tries: u32, what: impl Fn() -> bool) -> bool {
        for _ in 0..tries {
            if what() {
                return true;
            }
            thread::sleep(Duration::from_millis(50));
        }
        false
    }

    // 그 프로세스들을 한 번에 끝내고(`/bin/kill -KILL`) 모두 사라질 때까지 기다립니다. 이미 끝난 것이 섞여 있어도 됩니다.
    fn end_all(pids: &[u32]) {
        assert!(pids.iter().all(|pid| *pid > 1), "{pids:?}");
        let _ = Command::new("/bin/kill")
            .arg("-KILL")
            .args(pids.iter().map(u32::to_string))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        for _ in 0..600 {
            if !pids.iter().any(|pid| Dev::alive(*pid)) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        panic!("끝낸 프로세스가 30초 안에 사라지지 않았습니다");
    }

    // 따옴표 밖의 `>`·`>>` 뒤의 낱말들(앞의 서술자 번호는 뺀다). 셸이 여는 곳을 찾는 데 씁니다.
    // 낱말은 공백을 건너뛴 자리부터 따옴표 밖의 공백, `;`, `)`, `|`, `<`, `>` 앞까지이고, `&`는 낱말의 첫 글자일 때만 낱말에 듭니다. 낱말 안의 따옴표는 그대로 둡니다.
    fn redirect_targets(line: &str) -> Vec<String> {
        let bytes = line.as_bytes();
        let (mut single, mut double) = (false, false);
        let mut found = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            match bytes[at] {
                b'\'' if !double => single = !single,
                b'"' if !single => double = !double,
                // 작은따옴표 밖의 역사선은 다음 글자를 글자 그대로 둡니다.
                b'\\' if !single => at += 1,
                b'>' if !single && !double => {
                    let mut from = at + 1;
                    if bytes.get(from) == Some(&b'>') {
                        from += 1;
                    }
                    while matches!(bytes.get(from), Some(b' ' | b'\t')) {
                        from += 1;
                    }
                    let (mut in_single, mut in_double) = (false, false);
                    let mut end = from;
                    while end < bytes.len() {
                        let b = bytes[end];
                        if in_single {
                            in_single = b != b'\'';
                        } else if in_double {
                            if b == b'\\' {
                                end += 1;
                            } else if b == b'"' {
                                in_double = false;
                            }
                        } else {
                            match b {
                                b'\'' => in_single = true,
                                b'"' => in_double = true,
                                b' ' | b'\t' | b';' | b')' | b'|' | b'<' | b'>' => break,
                                b'&' if end > from => break,
                                _ => {}
                            }
                        }
                        end += 1;
                    }
                    let end = end.min(bytes.len());
                    found.push(line[from..end].to_string());
                    at = end;
                    continue;
                }
                _ => {}
            }
            at += 1;
        }
        found
    }

    // 옛 기록의 줄들입니다. 0부터 세어 짝수째는 시작 줄, 홀수째는 그 짝의 끝 줄입니다. 짝 표시의 번호는 줄 번호를 2로 나눈 몫입니다.
    fn old_lines(count: usize) -> Vec<String> {
        let nonce = "0".repeat(32);
        (0..count)
            .map(|line| {
                let pair = line / 2;
                if line.is_multiple_of(2) {
                    format!("u1 s {nonce}-{pair} 1700000000 d p 636c61756465 322e312e30 322e312e31")
                } else {
                    format!("u1 e {nonce}-{pair} 1700000001 0 322e312e31")
                }
            })
            .collect()
    }

    // 글의 바이트를 16진수로 씁니다. 기대값을 제품의 함수로 짓지 않으려고 시험이 따로 둡니다.
    fn hex_of(text: &str) -> String {
        text.bytes().map(|b| format!("{b:02x}")).collect()
    }

    // 이 맥의 시계로 1970년부터 지난 초입니다.
    fn epoch_now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    // 그 폴더 아래의 모든 경로입니다(그 폴더에서 본 길, 글자 차례). 링크는 따라가지 않습니다.
    fn all_under(root: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut folders = vec![root.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                found.push(
                    path.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
                if path.symlink_metadata().unwrap().is_dir() {
                    folders.push(path);
                }
            }
        }
        found.sort();
        found
    }

    // run_text_as의 몸입니다. 환경을 비우고 다섯 변수만 주어 `<shell> -s`의 표준 입력에 글을 넣습니다. 지금 폴더는 임시 뿌리라, 글이 홈으로 옮기지 않으면 드러납니다.
    // 표준 오류는 이름 없는 임시 파일로 받습니다. path는 그 셸이 물려받는 PATH입니다. 글은 바이트로 받아, 어느 자리에서 자른 글도 넣을 수 있습니다.
    fn feed_with(dev: &Dev, shell: &str, input: &[u8], user_shell: &str, path: &str) -> Ran {
        feed_at(&Seat::of(dev), shell, input, user_shell, path)
    }

    // 글을 넣을 셸이 뜨는 자리입니다. 보통의 자리(of)는 HOME이 임시 홈의 절대 경로, 지금 폴더가 임시 뿌리이고, umask는 시험을 돌리는 쪽의 것 그대로입니다.
    struct Seat {
        // HOME에 주는 값입니다. 상대 경로도 줄 수 있습니다.
        home: PathBuf,
        // 셸을 띄우는 지금 폴더입니다.
        dir: PathBuf,
        // 셸의 umask입니다(8진수 글). None이면 물려받은 대로 둡니다.
        umask: Option<&'static str>,
    }

    impl Seat {
        fn of(dev: &Dev) -> Seat {
            Seat {
                home: dev.home.clone(),
                dir: dev.root.clone(),
                umask: None,
            }
        }
    }

    // feed_with의 몸입니다. 셸을 그 자리에서 띄웁니다. 나머지는 feed_with에 적은 그대로입니다.
    fn feed_at(seat: &Seat, shell: &str, input: &[u8], user_shell: &str, path: &str) -> Ran {
        let mut err = tempfile::tempfile().unwrap();
        // umask는 프로세스마다 하나라, 이 시험 프로세스의 것을 바꾸면 함께 도는 다른 시험에 닿는다.
        // umask를 줄 때는 perl이 제 것을 바꾼 뒤 제 자리에서 셸로 바뀐다(exec). 환경과 지금 폴더는 그대로 물려간다.
        let mut command = match seat.umask {
            Some(mask) => {
                let mut perl = Command::new("/usr/bin/perl");
                perl.args([
                    "-e",
                    "umask(oct(shift @ARGV)); exec @ARGV; exit 127",
                    mask,
                    shell,
                ]);
                perl
            }
            None => Command::new(shell),
        };
        let mut child = command
            .arg("-s")
            .env_clear()
            .env("HOME", &seat.home)
            .env("USER", "demo-user")
            .env("LOGNAME", "demo-user")
            .env("PATH", path)
            .env("SHELL", user_shell)
            .current_dir(&seat.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(err.try_clone().unwrap())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let input = input.to_vec();
        // 셸이 다 읽기 전에 끝나면 쓰기가 BrokenPipe로 끝나므로 그 오류는 버립니다.
        let writer = thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        let mut stdout = child.stdout.take().unwrap();
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut out = Vec::new();
            let _ = stdout.read_to_end(&mut out);
            let _ = sender.send(out);
        });
        let Ok(stdout) = receiver.recv_timeout(Duration::from_secs(WATCHDOG_SECS)) else {
            let _ = child.kill();
            panic!("{shell}가 {WATCHDOG_SECS}초 안에 끝나지 않았습니다");
        };
        child.wait().unwrap();
        writer.join().unwrap();
        let mut stderr = Vec::new();
        err.seek(SeekFrom::Start(0)).unwrap();
        err.read_to_end(&mut stderr).unwrap();
        Ran { stdout, stderr }
    }

    // 글 칸마다 사나운 글이 든 항목입니다. 바이트 칸에도 같은 글입니다. route는 'd', number 1
    fn hostile_item() -> UpItem {
        UpItem {
            number: 1,
            command: HOSTILE.into(),
            real: HOSTILE.as_bytes().to_vec(),
            stdout: HOSTILE.as_bytes().to_vec(),
            stderr: HOSTILE.as_bytes().to_vec(),
            method: Method::NpmGlobal,
            version: HOSTILE.into(),
            package: HOSTILE.into(),
            prefix: HOSTILE.into(),
            before: HOSTILE.into(),
            name: HOSTILE.into(),
            from: HOSTILE.into(),
            route: 'd',
            pieces: vec![],
        }
    }

    // good의 칸 하나만 사나운 글로: 0 command, 1 version, 2 package, 3 prefix, 4 before
    // (2~4는 method를 NpmGlobal로 하고 나머지 npm 칸은 멀쩡한 값)
    fn with_hostile(good: &UpItem, field: usize) -> UpItem {
        let npm = UpItem {
            method: Method::NpmGlobal,
            package: "demo-pkg".into(),
            prefix: "/demo/prefix".into(),
            before: "2026-12-15T03:04:05Z".into(),
            ..good.clone()
        };
        match field {
            0 => UpItem {
                command: HOSTILE.into(),
                ..good.clone()
            },
            1 => UpItem {
                version: HOSTILE.into(),
                ..good.clone()
            },
            2 => UpItem {
                package: HOSTILE.into(),
                ..npm
            },
            3 => UpItem {
                prefix: HOSTILE.into(),
                ..npm
            },
            4 => UpItem {
                before: HOSTILE.into(),
                ..npm
            },
            _ => panic!("칸은 0부터 4까지입니다: {field}"),
        }
    }

    // 공백으로 가른 at번째 낱말을 new로 바꾼 줄
    fn word(line: &str, at: usize, new: &str) -> String {
        let mut words: Vec<&str> = line.split(' ').collect();
        words[at] = new;
        words.join(" ")
    }

    // scope가 붙은 npm 전역 꾸러미 `@demo/tool`(명령 이름은 demo-tool)을 3.1.0으로 놓고 읽은 예외의 항목과 꾸러미 폴더 <P>입니다.
    // number 1, method NpmException, version "3.1.1", before "2026-12-15T03:04:05Z"이고, 조각은 받은 그대로 싣습니다.
    fn scoped_item(dev: &Dev, shell: &str, pieces: &[&str]) -> (UpItem, PathBuf) {
        let prefix = dev.npm_pkg_as("@demo/tool", "demo-tool", "3.1.0");
        let item = UpItem {
            method: Method::NpmException,
            version: "3.1.1".into(),
            package: "@demo/tool".into(),
            prefix: prefix.to_str().unwrap().to_string(),
            before: "2026-12-15T03:04:05Z".into(),
            from: "3.1.0".into(),
            pieces: pieces.iter().map(|piece| piece.to_string()).collect(),
            ..dev.item(shell, 1, "demo-tool")
        };
        (item, prefix)
    }

    // 읽는 글에서 닻으로 자른 네 대목입니다.
    fn shared_parts() -> Vec<&'static str> {
        SHARED
            .iter()
            .map(|(start, end, with_end)| {
                let from = GATHER.find(start).unwrap();
                let to = from
                    + GATHER[from..].find(end).unwrap()
                    + if *with_end { end.len() } else { 0 };
                &GATHER[from..to]
            })
            .collect()
    }

    // 함께 쓰는 네 대목(첫 시험의 닻)을 뺀 글
    fn own_text(script: &str) -> String {
        let mut own = script.to_string();
        for part in shared_parts() {
            assert_eq!(own.matches(part).count(), 1, "{part}");
            own = own.replacen(part, "", 1);
        }
        own
    }

    // 작은따옴표 밖의 `$`마다 (자리, 큰따옴표 안인가). 따옴표는 그 줄 안에서 여닫는 것만 셉니다.
    fn shell_dollars(line: &str) -> Vec<(usize, bool)> {
        let (mut single, mut double) = (false, false);
        let mut found = Vec::new();
        let mut chars = line.char_indices();
        while let Some((at, c)) = chars.next() {
            match c {
                '\'' if !double => single = !single,
                '"' if !single => double = !double,
                // 작은따옴표 밖의 역사선은 다음 글자를 글자 그대로 둡니다.
                '\\' if !single => {
                    chars.next();
                }
                '$' if !single => found.push((at, double)),
                _ => {}
            }
        }
        found
    }

    // `@이름@`의 이름들(이름은 대문자 A-Z만. 글의 `"$@"`를 잡지 않게. 겹침 없이, 글자 차례)
    fn placeholders(text: &str) -> Vec<String> {
        let bytes = text.as_bytes();
        let mut names = BTreeSet::new();
        let mut at = 0;
        while at < bytes.len() {
            if bytes[at] == b'@' {
                let name = bytes[at + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_uppercase())
                    .count();
                let end = at + 1 + name;
                if name > 0 && bytes.get(end) == Some(&b'@') {
                    names.insert(text[at + 1..end].to_string());
                    at = end + 1;
                    continue;
                }
            }
            at += 1;
        }
        names.into_iter().collect()
    }

    // 그 번호의 항목이 값을 다시 보는 걸음과 다시 찾아 견주는 걸음을 지나갔는가. 답이 있고 bad도 changed도 아니면 지나간 것입니다.
    // 지나간 뒤의 답이 무엇인지는 묻지 않아, 그 뒤의 걸음이 생겨도 같은 뜻으로 남습니다.
    fn passed(ran: &Ran, number: usize) -> bool {
        !matches!(
            ran.up(number).as_deref(),
            None | Some("bad") | Some("changed")
        )
    }

    // 지은 글의 시계 자리(date +%s)를 작은따옴표로 싼 가짜 시계의 경로로 바꿉니다. 글이 시계를 읽는 곳은 하나라 그 수를 먼저 봅니다.
    // 읽는 글의 시험이 떠 있는 것을 읽는 걸음의 시계를 바꾸는 것과 같은 법입니다.
    fn with_clock(text: &str, clock: &Path) -> String {
        assert_eq!(text.matches("date +%s").count(), 1);
        text.replace("date +%s", &format!("'{}'", clock.display()))
    }

    // 글자·숫자·`_`가 아닌 글자에서 가른 낱말
    fn words(text: &str) -> Vec<&str> {
        text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|word| !word.is_empty())
            .collect()
    }

    #[test]
    fn the_shared_parts_are_the_read_script_to_the_letter() {
        // (시작 줄, 끝 줄, 끝 줄을 넣는가, 줄 수)
        let parts: [(&str, &str, bool, Option<usize>); 4] = [
            (
                "FQ_M=FQ1 FQ_N=@NONCE@\n",
                "# fq_item INDEX HEX",
                false,
                None,
            ),
            (
                "  fq_c=$(fq_unhex \"$2\") || fq_c=\n",
                "  fq_fr=\"file=",
                false,
                Some(44),
            ),
            (
                "  fq_mix=$(\n",
                "  fq_rec \"item i=$1 st=ran",
                false,
                Some(12),
            ),
            (
                "  FQ_P0=$PATH\n",
                "  fq_rec \"path src=$fq_src i=$fq_i\"\n",
                true,
                Some(55),
            ),
        ];
        for (start, end, with_end, lines) in parts {
            let from = GATHER.find(start).unwrap();
            let to =
                from + GATHER[from..].find(end).unwrap() + if with_end { end.len() } else { 0 };
            let part = &GATHER[from..to];
            if let Some(lines) = lines {
                assert_eq!(part.lines().count(), lines, "{start}");
            }
            assert_eq!(UPDATE.matches(part).count(), 1, "{start}");
        }
    }

    #[test]
    fn only_the_last_line_runs() {
        let text = build_update_script(
            NONCE,
            &[hostile_item()],
            &Limits::default(),
            &UpdateLimits::default(),
        );
        let loose = top_lines(&text);
        // 글 전체가 한 묶음이다: 첫 줄이 `{`, 끝 줄이 `}`이다(닫는 `}`가 와야 돈다. 머리의 22번).
        assert!(text.starts_with("{\n"));
        let (open, rest) = loose.split_first().unwrap();
        assert_eq!(*open, "{");
        let (top, tail) = rest.split_last_chunk::<3>().unwrap();
        assert_eq!(tail, &["</dev/null fq_main", "exit 0", "}"]);
        for line in top {
            // 고정된 대입뿐이다: `이름=값`들이고 값에 명령을 돌리는 글자가 없다.
            let fixed = line.split(' ').all(|w| {
                w.split_once('=').is_some_and(|(k, v)| {
                    k.starts_with("FQ_") && !v.contains(['`', '(', ';', '|', '&', '<', '>'])
                })
            });
            assert!(fixed, "{line}");
        }
        assert!(text.ends_with("</dev/null fq_main\nexit 0\n}\n"));
        // 끝 줄이 잘려 다른 함수의 이름이 되는 일이 없다.
        for cut in 1.."fq_main".len() {
            assert!(
                !text.contains(&format!("\n{}() {{", &"fq_main"[..cut])),
                "{cut}"
            );
        }
    }

    #[test]
    fn there_is_no_eval_and_no_sudo() {
        let text = build_update_script(
            NONCE,
            &[hostile_item()],
            &Limits::default(),
            &UpdateLimits::default(),
        );
        for word in words(&text) {
            assert!(!["eval", "sudo"].contains(&word), "{word}");
        }
        assert!(!text.contains("<<"), "here-document가 있습니다");
    }

    #[test]
    fn sent_values_are_used_only_inside_double_quotes() {
        // 제 글(함께 쓰는 대목 밖)에서는 작은따옴표 밖의 펼침이 모두 큰따옴표 안에 있다. 받은 값만 가려 보지 않고 모두 본다.
        let own = own_text(UPDATE);
        for (number, line) in own.lines().enumerate() {
            if line.trim_start().starts_with('#') {
                continue;
            }
            for (at, quoted) in shell_dollars(line) {
                let next = line[at + 1..].chars().next().unwrap_or(' ');
                if "?#!$-".contains(next) {
                    continue;
                } // 셸의 특수 값
                if next == '(' && (line[at + 1..].starts_with("((") || line[..at].ends_with('=')) {
                    continue;
                } // 셈의 치환과 대입의 오른쪽에 온 명령 치환. 그 밖의 명령 치환(인자 자리)은 아래에서 큰따옴표 안이어야 한다
                assert!(quoted, "줄 {}: {line}", number + 1);
            }
        }
        // 제 글이 새로 두는 변수는 fqu_로 시작한다. 함께 쓰는 대목의 이름에 값을 넣는 줄이 제 글에 없다.
        for shared in [
            "fq_r=", "fq_p=", "fq_t=", "fq_g=", "fq_s=", "fq_n=", "fq_i=", "fq_k=", "fq_d=",
            "fq_h=", "fq_o=", "fq_b=", "fq_v=", "fq_u=",
        ] {
            assert!(
                !own.lines()
                    .any(|l| l.split_whitespace().any(|w| w.starts_with(shared))),
                "{shared}"
            );
        }
    }

    #[test]
    fn item_lines_hold_only_hex_words_numbers_and_one_letter() {
        let line = up_line(&hostile_item());
        let words: Vec<&str> = line.split(' ').collect();
        assert_eq!((words.len(), words[0]), (14, "fq_up"));
        for at in [2, 3, 4, 5, 7, 8, 9, 10, 11, 12] {
            let hex = words[at].strip_prefix('x').unwrap();
            assert!(
                hex.len().is_multiple_of(2)
                    && hex
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "{at}: {}",
                words[at]
            );
        }
        assert!(
            words[1].bytes().all(|b| b.is_ascii_digit())
                && ["1", "2"].contains(&words[6])
                && ["d", "a", "s"].contains(&words[13])
        );
        // 빈 값은 x 하나다. 낱말 수가 줄지 않는다.
        let empty = UpItem {
            number: 2,
            stderr: vec![],
            package: String::new(),
            prefix: String::new(),
            before: String::new(),
            ..hostile_item()
        };
        assert_eq!(up_line(&empty).split(' ').filter(|w| *w == "x").count(), 4);
        // 조각의 덤 낱말도 x와 0-9a-f뿐이다. 앞의 낱말은 조각이 없는 줄과 글자까지 같다.
        let pieced = up_line(&UpItem {
            pieces: vec![HOSTILE.into()],
            ..hostile_item()
        });
        let extra = pieced.strip_prefix(&format!("{line} ")).unwrap();
        let hex = extra.strip_prefix('x').unwrap();
        assert!(
            !hex.is_empty()
                && hex.len().is_multiple_of(2)
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{extra}"
        );
        // 항목 줄은 fq_ups의 몸 안에만 있다.
        let text = build_update_script(
            NONCE,
            &[hostile_item(), empty],
            &Limits::default(),
            &UpdateLimits::default(),
        );
        assert_eq!(text.lines().filter(|l| l.starts_with("fq_up ")).count(), 2);
        assert!(text.contains("fq_ups() {\n:\nfq_up "));
    }

    // 조각은 길 뒤에 하나씩 16진 낱말로 붙는다. 쉼표나 글롭 글자, 줄바꿈이 든 이름도 낱말 하나다.
    #[test]
    fn pieces_follow_the_route_one_hex_word_each() {
        let none = UpItem {
            method: Method::NpmException,
            ..hostile_item()
        };
        let line = up_line(&none);
        assert_eq!(line.split(' ').count(), 14); // fq_up과 낱말 13개
        let two = UpItem {
            pieces: vec!["@demo/tool-plat".into(), "@demo/tool-*,\n'$(x)".into()],
            ..none
        };
        let want = format!(
            "{line} x{} x{}",
            hex_of("@demo/tool-plat"),
            hex_of("@demo/tool-*,\n'$(x)")
        );
        assert_eq!(up_line(&two), want);
    }

    #[test]
    fn the_placeholders_are_exactly_these() {
        assert_eq!(
            placeholders(UPDATE),
            [
                "LA", "LK", "LM", "LO", "NONCE", "OC", "TB", "TG", "TI", "TM", "TP", "TU", "UPS"
            ]
        );
        let text = build_update_script(
            NONCE,
            &[hostile_item()],
            &Limits::default(),
            &UpdateLimits::default(),
        );
        assert_eq!(placeholders(&text), Vec::<String>::new());
    }

    // 올린 뒤 첫 줄의 윗값은 상수 하나에서 온다.
    #[test]
    fn the_after_line_cap_is_the_constant() {
        assert_eq!(LOG_AFTER_MAX, 100);
        assert!(
            UPDATE.contains("substr($_, 0, @LA@)"),
            "자르는 줄이 자리 표시를 쓰지 않는다"
        );
        assert!(!UPDATE.contains("substr($_, 0, 100)"));
    }

    #[test]
    fn command_lines_equal_the_install_table() {
        let mut want: Vec<String> = INSTALL_TABLE
            .iter()
            .filter_map(|row| match row.upgrade {
                Upgrade::Run(method) => Some(method.script_line()),
                _ => None,
            })
            .collect();
        // 예외의 줄은 표가 내지 않는다(표의 줄이 아니라 고르기가 정한다). 표의 두 줄 뒤에 온다.
        want.push(Method::NpmException.script_line());
        assert_eq!(want.len(), 3);
        let own = own_text(UPDATE);
        let code: Vec<&str> = own
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with('#'))
            .collect();
        // 조각의 낱말을 본 값으로 바꾸며 돌리는 두 줄. 명령 낱말은 없다.
        const TURN: [&str; 2] = [
            r#"case "$((fqu_i > 13))" in 0) set -- "$@" "$fqu_w"; continue ;; esac"#,
            r#"set -- "$@" "--min-release-age-exclude=$fqu_q""#,
        ];
        // 인자를 다시 짓는 줄(set --)은 위의 둘, 그 뒤에 표의 두 줄과 예외의 한 줄뿐이고 이 차례다.
        let got: Vec<&str> = code
            .iter()
            .copied()
            .filter(|line| line.contains("set --"))
            .collect();
        let want_set: Vec<&str> = TURN
            .into_iter()
            .chain(want.iter().map(String::as_str))
            .collect();
        assert_eq!(got, want_set);
        // "$@"가 든 줄은 다섯이다: 낱말을 돌리는 머리, 위의 둘, 예외의 한 줄, 그리고 도는 한 줄.
        // 다시 지은 인자는 고친 것 없이 그 한 곳에서만 돈다. 제 글이 시간 제한 장치를 부르는 곳도 그 한 줄이다.
        let all: Vec<&str> = code
            .iter()
            .copied()
            .filter(|line| line.contains("\"$@\""))
            .collect();
        assert_eq!(all.len(), 5, "{all:?}");
        assert_eq!(
            all[..4],
            [
                r#"for fqu_w in "$@"; do"#,
                TURN[0],
                TURN[1],
                want[2].as_str()
            ]
        );
        assert!(
            all[4].starts_with(r#"fq_limit @TG@ @TU@ "$fqu_path" "$@" 2>&1"#),
            "{}",
            all[4]
        );
        assert_eq!(
            code.iter()
                .filter(|line| line.contains("fq_limit "))
                .count(),
            1
        );
        for word in [
            "--ignore-scripts",
            "--registry=",
            "--force",
            "npx",
            "curl",
            "wget",
        ] {
            assert!(!own.contains(word), "{word}");
        }
    }

    #[test]
    fn claude_native_runs_the_real_file_with_install_and_the_version() {
        for shell in shells() {
            let dev = Dev::new();
            let real = dev.claude("2.1.97");
            let item = dev.item(shell, 1, "claude");
            assert_eq!(item.real, real.to_str().unwrap().as_bytes(), "{shell}");
            let ran = dev.run(shell, &[item]);
            assert_eq!(
                (
                    ran.up(1).as_deref(),
                    ran.field(1, "code").as_deref(),
                    ran.field(1, "npm").as_deref()
                ),
                (Some("ran"), Some("0"), Some("-")),
                "{shell}"
            );
            assert_eq!(
                (ran.text(1, "after"), ran.text(1, "out")),
                ("2.1.98 (Claude Code)".to_string(), String::new()),
                "{shell}"
            );
            // 돈 것은 찾은 링크가 아니라 다시 확인한 실제 경로의 파일이다. 인자는 install과 찍은 버전뿐이다.
            assert_eq!(
                dev.lines("fq-ran-file"),
                [real.to_str().unwrap()],
                "{shell}"
            );
            assert_eq!(
                dev.args(),
                ["--version", "--version", "install 2.1.98", "--version"],
                "{shell}"
            );
            assert_eq!(
                std::fs::read_link(dev.home.join(".local/bin/claude")).unwrap(),
                dev.home.join(".local/share/claude/versions/2.1.98"),
                "{shell}"
            );
            assert!(
                ran.ended() && ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
        }
    }

    #[test]
    fn npm_global_runs_the_fixed_words_with_the_prefix_npm_first() {
        let read_path = |dev: &Dev| {
            format!(
                "{h}/bin:{h}/.local/bin:/usr/bin:/bin",
                h = dev.home.display()
            )
        };
        for shell in shells() {
            // <P>/bin/npm이 있으면 그것을 쓰고 <P>/bin을 PATH 맨 앞에 둔다.
            let dev = Dev::new();
            let (item, prefix) = dev.npm_item(shell, 1, "demo-pkg", "1.0.0", "1.0.1");
            let ran = dev.run(shell, &[item]);
            assert_eq!(
                (
                    ran.up(1).as_deref(),
                    ran.field(1, "code").as_deref(),
                    ran.field(1, "npm").as_deref()
                ),
                (Some("ran"), Some("0"), Some("p")),
                "{shell}"
            );
            assert_eq!(ran.text(1, "after"), "1.0.1", "{shell}");
            assert_eq!(
                dev.lines("fq-npm-args"),
                [format!(
                    "install -g --prefix {} --before=2026-12-15T03:04:05Z --replace-registry-host=never -- demo-pkg@1.0.1",
                    prefix.display()
                )],
                "{shell}"
            );
            assert_eq!(
                (dev.lines("fq-npm-which"), dev.lines("fq-npm-path")),
                (
                    vec!["prefix".to_string()],
                    vec![format!("{}/bin:{}", prefix.display(), read_path(&dev))]
                ),
                "{shell}"
            );
            // 없거나 실행할 수 없으면 읽은 PATH의 npm이고, PATH는 읽은 그대로다.
            for missing in [true, false] {
                let dev = Dev::new();
                let (item, prefix) = dev.npm_item(shell, 1, "demo-pkg", "1.0.0", "1.0.1");
                if missing {
                    std::fs::remove_file(prefix.join("bin/npm")).unwrap();
                } else {
                    dev.chmod("prefix/bin/npm", 0o644);
                }
                let ran = dev.run(shell, &[item]);
                assert_eq!(
                    (
                        ran.field(1, "code").as_deref(),
                        ran.field(1, "npm").as_deref()
                    ),
                    (Some("0"), Some("s")),
                    "{shell}: {missing}"
                );
                assert_eq!(
                    (dev.lines("fq-npm-which"), dev.lines("fq-npm-path")),
                    (vec!["path".to_string()], vec![read_path(&dev)]),
                    "{shell}: {missing}"
                );
            }
            // 어디에도 없으면 돌리지 않는다. 진짜 npm이 잡히지 않게 PATH가 가짜 폴더뿐인 홈에서 본다.
            let dev = Dev::fakes_only();
            let (item, prefix) = dev.npm_item(shell, 1, "demo-pkg", "1.0.0", "1.0.1");
            std::fs::remove_file(prefix.join("bin/npm")).unwrap();
            std::fs::remove_file(dev.bin.join("npm")).unwrap();
            let ran = dev.run(shell, &[item]);
            assert_eq!(
                (ran.up(1).as_deref(), ran.ended()),
                (Some("nonpm"), true),
                "{shell}"
            );
            assert!(
                dev.lines("fq-npm-args").is_empty() && dev.lines("fq-pkg-version") == ["1.0.0"],
                "{shell}"
            );
        }
    }

    #[test]
    fn npm_exception_runs_the_fixed_words_with_the_exclude_flag() {
        for shell in shells() {
            let dev = Dev::new();
            let (item, prefix) = dev.npm_item(shell, 1, "demo-pkg", "1.0.0", "1.0.1");
            let item = UpItem {
                method: Method::NpmException,
                ..item
            };
            let ran = dev.run(shell, &[item]);
            assert_eq!(
                (
                    ran.up(1).as_deref(),
                    ran.field(1, "code").as_deref(),
                    ran.field(1, "npm").as_deref()
                ),
                (Some("ran"), Some("0"), Some("p")),
                "{shell}"
            );
            assert_eq!(ran.text(1, "after"), "1.0.1", "{shell}");
            assert_eq!(
                dev.lines("fq-npm-args"),
                [format!(
                    "install -g --prefix {} --before=2026-12-15T03:04:05Z --min-release-age-exclude=demo-pkg --replace-registry-host=never -- demo-pkg@1.0.1",
                    prefix.display()
                )],
                "{shell}"
            );
            // npm을 정하는 차례는 방법 2와 같다: <P>/bin/npm이 없으면 읽은 PATH의 npm
            let dev = Dev::new();
            let (item, prefix) = dev.npm_item(shell, 1, "demo-pkg", "1.0.0", "1.0.1");
            std::fs::remove_file(prefix.join("bin/npm")).unwrap();
            let ran = dev.run(
                shell,
                &[UpItem {
                    method: Method::NpmException,
                    ..item
                }],
            );
            assert_eq!(
                (
                    ran.field(1, "code").as_deref(),
                    ran.field(1, "npm").as_deref()
                ),
                (Some("0"), Some("s")),
                "{shell}"
            );
            assert_eq!(dev.lines("fq-npm-which"), ["path"], "{shell}");
        }
    }

    // 예외의 줄은 13개 뒤의 낱말을 조각의 이름으로 받아, 꾸러미 뒤에 이름마다 나이 검사에서 빼는 인자 하나를 받은 차례로 붙입니다.
    // 조각이 없으면 붙는 인자가 없어, 꾸러미 하나만 빼는 줄 그대로입니다. 글롭도 쉼표 목록도 쓰지 않습니다.
    #[test]
    fn each_piece_becomes_one_exclude_argument() {
        let many: Vec<String> = (1..=32).map(|n| format!("@demo/tool-plat{n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        for shell in shells() {
            for pieces in [&[][..], &["@demo/tool-plat"][..], &many[..]] {
                let dev = Dev::new();
                let (item, prefix) = scoped_item(&dev, shell, pieces);
                let ran = dev.run(shell, &[item]);
                assert_eq!(
                    ran.field(1, "code").as_deref(),
                    Some("0"),
                    "{shell} {}",
                    pieces.len()
                );
                assert_eq!(ran.text(1, "after"), "3.1.1", "{shell}");
                let extra: String = pieces
                    .iter()
                    .map(|p| format!(" --min-release-age-exclude={p}"))
                    .collect();
                assert_eq!(
                    dev.lines("fq-npm-args"),
                    [format!(
                        "install -g --prefix {} --before=2026-12-15T03:04:05Z --min-release-age-exclude=@demo/tool{extra} --replace-registry-host=never -- @demo/tool@3.1.1",
                        prefix.display()
                    )],
                    "{shell}"
                );
                // 기록에는 조각의 이름이 없다. 16진으로도 없다
                let log =
                    std::fs::read_to_string(dev.home.join(".local/state/system-ops/updates.log"))
                        .unwrap();
                assert_eq!(log.lines().count(), 2, "{shell}");
                assert!(
                    !log.contains("tool-plat") && !log.contains(&hex_of("tool-plat")),
                    "{shell}"
                );
            }
        }
    }

    // 인자의 경계를 봅니다. 가짜 npm의 기록(fq-npm-args)은 인자를 공백으로 이어 한 줄로 적어, 인자 둘과 공백이 든 인자 하나가 같은 글이 됩니다.
    // 여기서는 받은 인자의 수와 인자를 한 줄에 하나씩 적는 가짜 npm을 그 자리에 놓습니다. 조각이 없으면 빈 인자도 끼지 않습니다.
    #[test]
    fn pieces_arrive_as_separate_arguments() {
        for shell in shells() {
            for pieces in [&[][..], &["@demo/tool-plat", "@demo/tool-two"][..]] {
                let dev = Dev::new();
                let (item, prefix) = scoped_item(&dev, shell, pieces);
                // 꾸러미의 버전은 가짜 npm과 같은 법으로 적는다(끝 인자의 @ 뒤).
                dev.fake(
                    "prefix/bin/npm",
                    "printf '%s\\n' \"$#\" \"$@\" >>\"$HOME/fq-npm-each\"\nfor last; do :; done\ncase $1 in install) printf '%s\\n' \"${last##*@}\" >\"$HOME/fq-pkg-version\" ;; esac",
                );
                let ran = dev.run(shell, &[item]);
                assert_eq!(
                    ran.field(1, "code").as_deref(),
                    Some("0"),
                    "{shell} {}",
                    pieces.len()
                );
                assert_eq!(ran.text(1, "after"), "3.1.1", "{shell}");
                let mut want: Vec<String> = vec![
                    (9 + pieces.len()).to_string(),
                    "install".into(),
                    "-g".into(),
                    "--prefix".into(),
                    prefix.display().to_string(),
                    "--before=2026-12-15T03:04:05Z".into(),
                    "--min-release-age-exclude=@demo/tool".into(),
                ];
                want.extend(
                    pieces
                        .iter()
                        .map(|piece| format!("--min-release-age-exclude={piece}")),
                );
                want.extend(
                    ["--replace-registry-host=never", "--", "@demo/tool@3.1.1"].map(String::from),
                );
                // 가짜 npm은 한 번만 불렸다(두 번 불리면 줄이 두 묶음이 된다).
                assert_eq!(dev.lines("fq-npm-each"), want, "{shell} {}", pieces.len());
            }
        }
    }

    // 장비는 조각의 이름을 하나하나 다시 봅니다. 어긋난 것이 하나라도 있으면 그 항목은 돌리지 않고(st=bad) 기록에도 남기지 않습니다.
    // 조각 하나만 실은 줄과, 멀쩡한 조각 뒤에 그것을 실은 줄을 모두 봅니다. 뒤의 것은 낱말을 돌리다가 가운데에서 그친 줄입니다.
    #[test]
    fn odd_pieces_are_bad_and_run_nothing() {
        // (무엇인지, 조각). 꾸러미는 @demo/tool이다. 0 바이트가 든 조각은 아래에서 따로 돌린다.
        let odd: [(&str, &str); 16] = [
            ("빈 꼬리", "@demo/tool-"),
            ("꾸러미와 같은 이름", "@demo/tool"),
            ("꾸러미 뒤가 -가 아님", "@demo/toolbox"),
            ("같은 scope의 다른 꾸러미", "@demo/other-plat"),
            ("scope 없는 이름", "demo-tool-plat"),
            ("글롭", "@demo/tool-*"),
            ("쉼표", "@demo/tool-a,b"),
            ("대문자", "@demo/tool-A"),
            ("꼬리의 점", "@demo/tool-a.b"),
            ("꼬리의 밑줄", "@demo/tool-a_b"),
            ("꼬리의 빗금", "@demo/tool-a/b"),
            ("공백", "@demo/tool-a b"),
            ("줄바꿈으로 끝남", "@demo/tool-a\n"),
            ("가운데의 줄바꿈", "@demo/tool-a\nb"),
            ("빈 글", ""),
            ("사나운 글", HOSTILE),
        ];
        for shell in shells() {
            let dev = Dev::new();
            let (base, _) = scoped_item(&dev, shell, &[]);
            let with = |package: &str, pieces: &[&str]| UpItem {
                package: package.to_string(),
                pieces: pieces.iter().map(|piece| piece.to_string()).collect(),
                ..base.clone()
            };
            let mut cases: Vec<(String, UpItem)> = Vec::new();
            for (what, piece) in odd {
                cases.push((what.to_string(), with("@demo/tool", &[piece])));
                cases.push((
                    format!("멀쩡한 조각 뒤: {what}"),
                    with("@demo/tool", &["@demo/tool-plat", piece]),
                ));
            }
            // 글자의 범위를 보는 줄만 붙잡는 입력이다. 그런 글자가 꾸러미 쪽에 있으면 조각은 "꾸러미-로 시작"과 꼬리의 규칙을 지나간다.
            for package in ["@demo/to*l", "@demo/to,l"] {
                let piece = format!("{package}-plat");
                cases.push((
                    format!("꾸러미 {package}"),
                    with(package, &[piece.as_str()]),
                ));
            }
            // 꾸러미의 이름을 글자 그대로 견주는지 보는 입력이다. 이름이 패턴으로 읽히면 멀쩡해 보이는 이 조각이 "꾸러미-로 시작"을 지나간다.
            for package in ["@demo/t*", "@demo/t??l", "@demo/[t]ool"] {
                cases.push((
                    format!("패턴으로 읽힐 꾸러미 {package}"),
                    with(package, &["@demo/tool-plat"]),
                ));
            }
            // 모두 한 글에 실어 셸을 한 번만 띄운다. 줄마다 답이 따로 오므로 어느 줄이 어긋났는지는 번호로 안다.
            let items: Vec<UpItem> = cases
                .iter()
                .enumerate()
                .map(|(at, (_, item))| UpItem {
                    number: at + 1,
                    ..item.clone()
                })
                .collect();
            let ran = dev.run(shell, &items);
            for (at, (what, _)) in cases.iter().enumerate() {
                assert_eq!(ran.up(at + 1).as_deref(), Some("bad"), "{shell}: {what}");
            }
            assert!(
                ran.ended() && ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
            // 0 바이트가 든 조각이다. 셸에 따라 명령 치환이 0 바이트를 버리며 경고를 찍으므로 표준 오류는 보지 않는다.
            let nul = "@demo/tool-a\0";
            let ran = dev.run(
                shell,
                &[
                    with("@demo/tool", &[nul]),
                    UpItem {
                        number: 2,
                        ..with("@demo/tool", &["@demo/tool-plat", nul])
                    },
                ],
            );
            assert_eq!(
                (ran.up(1).as_deref(), ran.up(2).as_deref(), ran.ended()),
                (Some("bad"), Some("bad"), true),
                "{shell}"
            );
            // 아무것도 돌지 않았고, 기록 파일은 생기지도 않았다. 사나운 글은 셸이 풀어 읽지 않았다.
            assert!(
                dev.lines("fq-npm-args").is_empty()
                    && dev.log().is_empty()
                    && !dev.home.join(STATE[3]).exists(),
                "{shell}: {:?}",
                dev.log()
            );
            assert!(!dev.home.join("pwned").exists(), "{shell}");
            // 멀쩡한 조각 하나만 실은 같은 항목은 올라간다. 위의 줄들이 돌아간 까닭은 조각 하나뿐이다.
            let ran = dev.run(shell, &[with("@demo/tool", &["@demo/tool-plat"])]);
            assert_eq!(
                (ran.up(1).as_deref(), ran.field(1, "code").as_deref()),
                (Some("ran"), Some("0")),
                "{shell}"
            );
        }
    }

    // 조각은 32개까지입니다. 넘는 줄은 낱말의 수에서 걸려, 조각을 하나도 풀지 않고 끝납니다.
    #[test]
    fn thirty_three_pieces_are_bad() {
        let names = |count: usize| -> Vec<String> {
            (1..=count).map(|n| format!("@demo/tool-plat{n}")).collect()
        };
        for shell in shells() {
            let dev = Dev::new();
            let (base, _) = scoped_item(&dev, shell, &[]);
            // 33개(낱말 46개)와, 낱말의 수가 14로 시작하는 세 자리인 127개(낱말 140개)다.
            let items: Vec<UpItem> = [33, 127]
                .into_iter()
                .enumerate()
                .map(|(at, count)| UpItem {
                    number: at + 1,
                    pieces: names(count),
                    ..base.clone()
                })
                .collect();
            assert_eq!(
                [&items[0], &items[1]].map(|item| up_line(item).split(' ').count() - 1),
                [46, 140]
            );
            let ran = dev.run(shell, &items);
            assert_eq!(
                (ran.up(1).as_deref(), ran.up(2).as_deref(), ran.ended()),
                (Some("bad"), Some("bad"), true),
                "{shell}"
            );
            assert!(
                ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
            assert!(
                dev.lines("fq-npm-args").is_empty() && dev.log().is_empty(),
                "{shell}: {:?}",
                dev.log()
            );
        }
    }

    // scope 없는 꾸러미는 조각을 받지 않습니다. 같은 앞부분의 이름은 다른 임자가 올린 것일 수 있습니다.
    // 조각이 없는 같은 항목이 도는 것은 npm_exception_runs_the_fixed_words_with_the_exclude_flag가 봅니다.
    #[test]
    fn an_unscoped_package_takes_no_piece() {
        for shell in shells() {
            let dev = Dev::new();
            let (item, _) = dev.npm_item(shell, 1, "demo-pkg", "1.0.0", "1.0.1");
            let ran = dev.run(
                shell,
                &[UpItem {
                    method: Method::NpmException,
                    pieces: vec!["demo-pkg-plat".into()],
                    ..item
                }],
            );
            assert_eq!(
                (ran.up(1).as_deref(), ran.ended()),
                (Some("bad"), true),
                "{shell}"
            );
            assert!(
                ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
            assert!(
                dev.lines("fq-npm-args").is_empty() && dev.log().is_empty(),
                "{shell}: {:?}",
                dev.log()
            );
        }
    }

    // 조각의 낱말도 풀기 전에 1024바이트의 위를 봅니다. 풀기에는 시간 제한이 없습니다.
    // 장비가 보는 것은 낱말마다의 위뿐입니다. 이름의 길이(214자)는 이 맥이 봅니다.
    #[test]
    fn a_piece_over_1024_bytes_is_bad() {
        let long = |bytes: usize| format!("@demo/tool-{}", "a".repeat(bytes - "@demo/tool-".len()));
        assert_eq!((long(1024).len(), long(1025).len()), (1024, 1025));
        for shell in shells() {
            let dev = Dev::new();
            let (base, prefix) = scoped_item(&dev, shell, &[]);
            let with = |piece: String| UpItem {
                pieces: vec![piece],
                ..base.clone()
            };
            // 1025바이트는 꼴이 맞아도 받지 않는다.
            let ran = dev.run(shell, &[with(long(1025))]);
            assert_eq!(
                (ran.up(1).as_deref(), ran.ended()),
                (Some("bad"), true),
                "{shell}"
            );
            // 아주 긴 조각도 곧바로 끝난다. 위의 단언이 먼저라, 윗값이 없는 글은 끝나지 않을 이 값을 받기 전에 떨어진다.
            let ran = dev.run(shell, &[with(long(200_000))]);
            assert_eq!(
                (ran.up(1).as_deref(), ran.ended()),
                (Some("bad"), true),
                "{shell}"
            );
            assert!(
                ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
            assert!(
                dev.lines("fq-npm-args").is_empty() && dev.log().is_empty(),
                "{shell}: {:?}",
                dev.log()
            );
            // 1024바이트는 받는다. 풀어서 보고 인자 하나로 돌린다.
            let piece = long(1024);
            let ran = dev.run(shell, &[with(piece.clone())]);
            assert_eq!(
                (ran.up(1).as_deref(), ran.field(1, "code").as_deref()),
                (Some("ran"), Some("0")),
                "{shell}"
            );
            assert_eq!(
                dev.lines("fq-npm-args"),
                [format!(
                    "install -g --prefix {} --before=2026-12-15T03:04:05Z --min-release-age-exclude=@demo/tool --min-release-age-exclude={piece} --replace-registry-host=never -- @demo/tool@3.1.1",
                    prefix.display()
                )],
                "{shell}"
            );
        }
    }

    // 조각의 낱말은 풀기 전에 꼴을 봅니다: x로 시작하고, 나머지는 비지 않은 짝수 길이의 0-9a-f입니다(빈 낱말 x는 위의 "빈 글"이 봅니다).
    // 항목 줄의 조각 낱말 하나만 바꾼 글(이 시험만 하는 바꿈)로 봅니다.
    #[test]
    fn a_piece_word_with_an_odd_shape_is_bad() {
        for shell in shells() {
            let dev = Dev::new();
            let (item, _) = scoped_item(&dev, shell, &["@demo/tool-plat"]);
            let g = up_line(&item);
            // fq_up과 낱말 13개, 그 뒤가 조각의 낱말이다.
            assert_eq!(
                g.split(' ').nth(14),
                Some(format!("x{}", hex_of("@demo/tool-plat")).as_str()),
                "{shell}"
            );
            // 첫 줄은 멀쩡한 조각의 16진에서 앞의 x만 뗀 낱말이다. 풀면 멀쩡한 이름이라, x를 보는 줄만 붙잡는다.
            let plain = hex_of("@demo/tool-plat");
            let cases = [
                ("앞의 x가 없는 낱말", plain.as_str()),
                ("홀수 길이의 16진", "x406"),
                ("16진이 아닌 글자", "x40GG"),
                ("대문자 16진", "x40AA"),
            ];
            let lines: String = cases
                .iter()
                .enumerate()
                .map(|(at, (_, new))| {
                    format!("{}\n", word(&word(&g, 1, &(at + 1).to_string()), 14, new))
                })
                .collect();
            let text = build_update_script(
                NONCE,
                std::slice::from_ref(&item),
                &Limits::default(),
                &UpdateLimits::default(),
            );
            assert_eq!(text.matches(&format!("{g}\n")).count(), 1, "{shell}");
            let ran = dev.run_text(shell, &text.replace(&format!("{g}\n"), &lines));
            for (at, (what, _)) in cases.iter().enumerate() {
                assert_eq!(ran.up(at + 1).as_deref(), Some("bad"), "{shell}: {what}");
            }
            assert!(
                ran.ended() && ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
            assert!(
                dev.lines("fq-npm-args").is_empty() && dev.log().is_empty(),
                "{shell}: {:?}",
                dev.log()
            );
            // 손대지 않은 줄은 올라간다. 위의 줄들이 돌아간 까닭은 바꾼 낱말 하나뿐이다.
            let ran = dev.run_text(shell, &text);
            assert_eq!(ran.field(1, "code").as_deref(), Some("0"), "{shell}");
        }
    }

    // 덤 낱말은 방법 번호 3의 줄만 받습니다. 방법 1과 2의 줄에 조각이 붙어 오면 그 항목을 돌리지 않습니다. 조각만 조용히 버리고 올리는 일이 없습니다.
    #[test]
    fn extra_words_are_only_for_method_3() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            let native = dev.item(shell, 1, "claude");
            // 방법 2의 항목은 scope가 붙은 꾸러미의 것이다. scope 없는 꾸러미면 조각의 지킴(@ 검사)이 먼저 걸려 방법의 검사를 붙잡지 못한다.
            let (scoped, _) = scoped_item(&dev, shell, &["@demo/tool-plat"]);
            let global = UpItem {
                number: 2,
                method: Method::NpmGlobal,
                ..scoped.clone()
            };
            let unknown = UpItem {
                number: 3,
                ..scoped
            };
            let line = up_line(&unknown);
            assert_eq!(line.split(' ').count(), 15, "{shell}"); // fq_up과 낱말 14개
            let text = build_update_script(
                NONCE,
                &[
                    UpItem {
                        pieces: vec!["@demo/tool-plat".into()],
                        ..native.clone()
                    },
                    global.clone(),
                    unknown,
                ],
                &Limits::default(),
                &UpdateLimits::default(),
            );
            assert_eq!(text.matches(&line).count(), 1, "{shell}");
            // 셋째 줄은 방법 번호만 4로 바꾼 14개짜리 줄이다(이 시험만 하는 바꿈).
            let ran = dev.run_text(shell, &text.replace(&line, &word(&line, 6, "4")));
            assert_eq!(
                [1, 2, 3].map(|number| ran.up(number)),
                ["bad", "bad", "bad"].map(|state| Some(state.to_string())),
                "{shell}"
            );
            assert!(
                ran.ended() && ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
            assert!(
                !dev.args().iter().any(|a| a.starts_with("install"))
                    && dev.lines("fq-npm-args").is_empty()
                    && dev.log().is_empty(),
                "{shell}: {:?}",
                dev.log()
            );
            // 조각을 싣지 않은 같은 두 항목은 올라간다. 위에서 돌지 않은 까닭은 덤 낱말 하나뿐이다.
            let ran = dev.run(
                shell,
                &[
                    native,
                    UpItem {
                        pieces: Vec::new(),
                        ..global
                    },
                ],
            );
            assert_eq!(
                [1, 2].map(|number| ran.field(number, "code")),
                [Some("0".to_string()), Some("0".to_string())],
                "{shell}"
            );
        }
    }

    // 어긋난 조각에서 낱말을 돌리다가 그친 항목 뒤에도 다음 항목은 제 낱말로 돕니다. 앞 항목의 표시와 낱말이 다음 항목에 남지 않습니다.
    #[test]
    fn a_bad_piece_does_not_stop_the_next_item() {
        for shell in shells() {
            let dev = Dev::new();
            let (good, prefix) = scoped_item(&dev, shell, &["@demo/tool-two"]);
            // 첫 항목은 멀쩡한 조각 하나를 인자로 바꾼 뒤에 둘째 조각에서 그친다.
            let bad = UpItem {
                pieces: vec!["@demo/tool-plat".into(), "@demo/other-plat".into()],
                ..good.clone()
            };
            let ran = dev.run(shell, &[bad, UpItem { number: 2, ..good }]);
            assert_eq!(ran.up_numbers(), [1, 2], "{shell}");
            assert_eq!(
                (
                    ran.up(1).as_deref(),
                    ran.up(2).as_deref(),
                    ran.field(2, "code").as_deref()
                ),
                (Some("bad"), Some("ran"), Some("0")),
                "{shell}"
            );
            // 둘째 항목의 인자에는 제 조각뿐이다.
            assert_eq!(
                dev.lines("fq-npm-args"),
                [format!(
                    "install -g --prefix {} --before=2026-12-15T03:04:05Z --min-release-age-exclude=@demo/tool --min-release-age-exclude=@demo/tool-two --replace-registry-host=never -- @demo/tool@3.1.1",
                    prefix.display()
                )],
                "{shell}"
            );
            assert!(
                String::from_utf8_lossy(&ran.stdout).contains(&format!("\nFQ1 {NONCE} end n=2\n")),
                "{shell}"
            );
            // 기록에는 둘째 항목의 시작 줄과 끝 줄뿐이다.
            let log = dev.log();
            assert!(
                log.len() == 2
                    && log
                        .iter()
                        .all(|line| line.contains(&format!(" {NONCE}-2 "))),
                "{shell}: {log:?}"
            );
            assert!(
                ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
        }
    }

    #[test]
    fn the_command_runs_at_home_with_no_input() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            dev.knob("fq-probe");
            // 도우미는 셸을 임시 뿌리(홈이 아닌 폴더)에서 띄운다.
            let ran = dev.run(shell, &[dev.item(shell, 1, "claude")]);
            assert_eq!(ran.field(1, "code").as_deref(), Some("0"), "{shell}");
            assert_eq!(dev.lines("fq-cwd"), [dev.home.to_str().unwrap()], "{shell}");
            assert_eq!(dev.lines("fq-stdin"), ["0"], "{shell}"); // 표준 입력에서 읽을 것이 없다
        }
    }

    #[test]
    fn a_failing_command_reports_its_code_and_output() {
        let run = |shell: &str, knob: &str| {
            let dev = Dev::new();
            dev.claude("2.1.97");
            dev.knob(knob);
            dev.run(shell, &[dev.item(shell, 1, "claude")])
        };
        for shell in shells() {
            // 0이 아닌 종료 코드와, 두 흐름을 합친 출력. 올린 뒤의 버전은 그대로다.
            let ran = run(shell, "fq-fail");
            assert_eq!(
                (ran.up(1).as_deref(), ran.field(1, "code").as_deref()),
                (Some("ran"), Some("7")),
                "{shell}"
            );
            assert_eq!(
                (ran.text(1, "out"), ran.text(1, "after")),
                (
                    "demo failure text\ndemo error line\n".to_string(),
                    "2.1.97 (Claude Code)".to_string()
                ),
                "{shell}"
            );
            // 0으로 끝났지만 아무것도 바꾸지 않은 명령. 판정은 이 맥이 after로 한다.
            let ran = run(shell, "fq-noop");
            assert_eq!(
                (ran.field(1, "code").as_deref(), ran.text(1, "after")),
                (Some("0"), "2.1.97 (Claude Code)".to_string()),
                "{shell}"
            );
            // 올린 뒤 --version이 아무것도 찍지 않으면 after는 빈 값이다.
            let ran = run(shell, "fq-break");
            assert_eq!(
                (
                    ran.field(1, "code").as_deref(),
                    ran.field(1, "after").as_deref()
                ),
                (Some("0"), Some("")),
                "{shell}"
            );
        }
    }

    #[test]
    fn the_line_after_is_the_first_nonempty_line_cut_at_100_bytes() {
        for shell in shells() {
            for (after, want) in [
                (
                    format!(
                        "printf '\\n  \\n%s\\nsecond\\n' {}",
                        "y".repeat(LOG_AFTER_MAX + 50)
                    ),
                    "y".repeat(LOG_AFTER_MAX),
                ),
                (
                    "echo 'only on stderr 9.9.9' >&2".to_string(),
                    "only on stderr 9.9.9".to_string(),
                ),
                (
                    "printf 'no newline 1.2.3'".to_string(),
                    "no newline 1.2.3".to_string(),
                ),
            ] {
                let dev = Dev::new();
                let body = format!(
                    "case $1 in\n--version) if [ -e \"$HOME/fq-done\" ]; then {after}; else echo 1.0.0; fi ;;\ninstall) : >\"$HOME/fq-done\" ;;\nesac"
                );
                let real = dev.fake(".local/share/claude/versions/x", &body);
                dev.link(&real, ".local/bin/claude");
                let ran = dev.run(shell, &[dev.item(shell, 1, "claude")]);
                assert_eq!(
                    (ran.field(1, "code").as_deref(), ran.text(1, "after")),
                    (Some("0"), want),
                    "{shell}: {after}"
                );
            }
        }
    }

    // 깨 보다 떠올려 미리 막은 것입니다. 읽는 글과 함께 쓰는 16진 풀기(fq_unhex)는 같은 글자가 이어진 긴 값에서 길이의 세제곱만큼 일이 듭니다
    // (같은 글자 4096바이트에 셸에 따라 수십 초가 걸립니다). 올린 뒤 첫 줄을 그 풀기로 고르면, --version이 같은 글자를 길게 찍는 프로그램에서 글이 그만큼 멈춥니다.
    // 그래서 첫 줄은 perl 한 번으로 고릅니다. --version의 표준 출력에서 받는 윗값(4096바이트)을 같은 글자로 채워도 답이 곧 옵니다.
    #[test]
    fn a_long_line_after_is_cut_without_a_stall() {
        for shell in shells() {
            let dev = Dev::new();
            let body = "case $1 in\n--version) if [ -e \"$HOME/fq-done\" ]; then head -c 4096 /dev/zero | tr '\\000' z; else echo 1.0.0; fi ;;\ninstall) : >\"$HOME/fq-done\" ;;\nesac";
            let real = dev.fake(".local/share/claude/versions/x", body);
            dev.link(&real, ".local/bin/claude");
            let item = dev.item(shell, 1, "claude");
            let started = std::time::Instant::now();
            let ran = dev.run(shell, &[item]);
            assert!(
                started.elapsed() < std::time::Duration::from_secs(20),
                "{shell}: {:?}",
                started.elapsed()
            );
            assert_eq!(
                (ran.field(1, "code").as_deref(), ran.text(1, "after")),
                (Some("0"), "z".repeat(LOG_AFTER_MAX)),
                "{shell}"
            );
        }
    }

    #[test]
    fn a_command_over_the_limit_is_a_timeout_and_leaves_no_process() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            dev.knob("fq-sleep");
            let up = UpdateLimits {
                upgrade: 2,
                grace: 1,
                ..UpdateLimits::default()
            };
            let ran = dev.run_with(shell, &[dev.item(shell, 1, "claude")], &up);
            assert_eq!(
                (ran.up(1).as_deref(), ran.field(1, "code").as_deref()),
                (Some("ran"), Some("t")),
                "{shell}"
            );
            assert_eq!(ran.text(1, "after"), "2.1.97 (Claude Code)", "{shell}");
            let pid = dev.pid("fq-pid");
            dev.wait_until(|| !Dev::alive(pid)); // 제한에 걸린 명령은 묶음째 끝났다
        }
    }

    #[test]
    fn output_is_capped_and_a_child_holding_the_pipe_does_not_block() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            dev.knob("fq-noise");
            let started = std::time::Instant::now();
            let ran = dev.run(shell, &[dev.item(shell, 1, "claude")]);
            // 가짜가 남긴 자식(새 세션에서 60초)이 파이프를 쥐고 있어도 답은 곧 온다.
            assert!(
                started.elapsed() < std::time::Duration::from_secs(30),
                "{shell}: {:?}",
                started.elapsed()
            );
            assert_eq!(
                (ran.up(1).as_deref(), ran.field(1, "code").as_deref()),
                (Some("ran"), Some("0")),
                "{shell}"
            );
            let out = ran.text(1, "out");
            assert_eq!(
                (out.len(), out.bytes().all(|b| b == b'x')),
                (8192, true),
                "{shell}"
            );
            dev.wait_for("fq-holder-pid");
            // 출력을 쥔 자식이 남아 있어도 끝 줄이 남고 잠금이 풀리고 끝 기록이 온다.
            assert!(
                ran.ended() && dev.log().len() == 2 && dev.lock_is_free(),
                "{shell}"
            );
            Dev::kill(dev.pid("fq-holder-pid"));
            // 출력이 윗값보다 짧을 때에도 같다. 어느 꼴에서든 읽기를 끝내는 것은 명령이 끝난 뒤 글이 찍는 끝 표시 줄이다.
            // 위의 가짜는 윗값보다 많이 찍고 자식을 남기고, 아래의 가짜는 짧은 글만 찍고 파이프를 쥔 자식을 남긴다.
            let dev = Dev::new();
            let holder = "exit if fork; POSIX::setsid(); open(F, \">\", \"$ENV{HOME}/fq-holder-pid.part\"); print F $$; close F; rename(\"$ENV{HOME}/fq-holder-pid.part\", \"$ENV{HOME}/fq-holder-pid\"); sleep 60";
            let body = format!(
                "case $1 in\n--version) echo 1.0.0 ;;\ninstall) echo 'demo short text'; /usr/bin/perl -MPOSIX -e '{holder}' ;;\nesac"
            );
            let real = dev.fake(".local/share/claude/versions/x", &body);
            dev.link(&real, ".local/bin/claude");
            let started = std::time::Instant::now();
            let ran = dev.run(shell, &[dev.item(shell, 1, "claude")]);
            assert!(
                started.elapsed() < std::time::Duration::from_secs(30),
                "{shell}: {:?}",
                started.elapsed()
            );
            assert_eq!(
                (ran.up(1).as_deref(), ran.field(1, "code").as_deref()),
                (Some("ran"), Some("0")),
                "{shell}"
            );
            assert_eq!(
                (ran.text(1, "out"), ran.text(1, "after")),
                ("demo short text\n".to_string(), "1.0.0".to_string()),
                "{shell}"
            );
            dev.wait_for("fq-holder-pid");
            let pid = dev.pid("fq-holder-pid");
            // 남은 자식은 아직 살아 있다. 답이 그 자식이 끝나기를 기다리지 않았다.
            assert!(Dev::alive(pid), "{shell}");
            assert!(
                ran.ended() && dev.log().len() == 2 && dev.lock_is_free(),
                "{shell}"
            );
            Dev::kill(pid);
        }
    }

    // 새 세션에서 60초 동안 자며 물려받은 파이프를 쥐는 자식을 남기는 가짜의 글 조각입니다. 자식은 제 번호를 fq-holder-pid에 적고, 조각은 그 파일이 생긴 뒤에 끝납니다.
    // 기다리지 않고 끝나면, 자식이 새 세션으로 옮기기 전에 시간 제한 장치가 묶음에 보내는 KILL을 맞을 수 있습니다.
    const LEAVE_A_HOLDER: &str = "/usr/bin/perl -MPOSIX -e 'exit if fork; POSIX::setsid(); open(F, \">\", \"$ENV{HOME}/fq-holder-pid.part\"); print F $$; close F; rename(\"$ENV{HOME}/fq-holder-pid.part\", \"$ENV{HOME}/fq-holder-pid\"); sleep 60'; while [ ! -s \"$HOME/fq-holder-pid\" ]; do /bin/sleep 0.1; done";

    // 설치 갈래가 그 글을 돌리는 가짜 Claude를 놓습니다. --version은 늘 1.0.0을 찍습니다.
    fn claude_installing_with(dev: &Dev, install: &str) {
        let body = format!("case $1 in\n--version) echo 1.0.0 ;;\ninstall) {install} ;;\nesac");
        let real = dev.fake(".local/share/claude/versions/x", &body);
        dev.link(&real, ".local/bin/claude");
    }

    // 끝 표시를 찍는 줄을 뺀 글입니다. 그 줄이 지은 글에 꼭 한 번 있음을 먼저 봅니다.
    fn without_the_end_mark(text: &str) -> String {
        let print = "printf 'FQE%s\\n' \"$FQ_N\"";
        assert_eq!(text.matches(print).count(), 1);
        let line = format!("        {print}\n");
        assert_eq!(text.matches(&line).count(), 1);
        text.replace(&line, "")
    }

    // 올리는 명령이 출력의 윗값보다 많이 찍어도 명령은 끊기지 않습니다. 윗값에서 읽기를 끝내면, 그 뒤에 찍는 명령은 닫힌 파이프에 쓰다가 깔던 중에 죽습니다(종료 141).
    // 읽는 쪽은 앞 8192바이트만 넘기고 나머지를 명령이 끝날 때까지 읽어 버립니다.
    // 가짜는 글을 제 셸이 직접 찍습니다. 자식 파이프라인이 찍으면 죽는 것은 그 자식이고 가짜의 셸은 살아서 0으로 끝나, 끊긴 것이 드러나지 않습니다.
    // 찍는 양은 파이프가 맡아 둘 수 있는 것보다 많아야 합니다. 12,000바이트쯤(줄 250개)이면 읽는 쪽이 윗값에서 끝나도 가짜는 남은 글을 파이프의 버퍼에 다 쓰고 0으로 끝납니다
    // (윗값에서 끝나게 바꾼 읽는 쪽으로 두 셸에서 여덟 번씩 돌려 여덟 번 모두). 읽는 쪽이 한 번에 읽는 65,536바이트와 파이프의 버퍼 65,536바이트를 윗값에 더한 것보다 많이 찍으면,
    // 윗값에서 끝나는 읽는 쪽 앞에서 가짜는 반드시 닫힌 파이프에 쓰게 됩니다.
    #[test]
    fn a_command_that_prints_past_the_cap_is_not_cut() {
        // 가짜가 찍는 글이다. 50바이트쯤의 줄 3000개이고, 가짜는 다 찍은 뒤에 표시 파일을 만든다.
        let dots = ".".repeat(28);
        let printed: String = (0..3000)
            .map(|i| format!("demo progress line {i} {dots}\n"))
            .collect();
        assert!(printed.len() > 8192 + 2 * 65536 + 64, "{}", printed.len());
        let loud = format!(
            "i=0; while [ \"$i\" -lt 3000 ]; do echo \"demo progress line $i {dots}\"; i=$((i + 1)); done; : >\"$HOME/fq-loud-done\""
        );
        for shell in shells() {
            // 둘째 꼴은 다 찍고 표시 파일을 만든 뒤에 새 세션의 자식(60초)을 남겨 파이프를 쥐게 한다.
            for held in [false, true] {
                let dev = Dev::new();
                let install = if held {
                    format!("{loud}; {LEAVE_A_HOLDER}")
                } else {
                    loud.clone()
                };
                claude_installing_with(&dev, &install);
                let item = dev.item(shell, 1, "claude");
                let started = std::time::Instant::now();
                let ran = dev.run(shell, &[item]);
                let took = started.elapsed();
                // 남긴 자식은 답이 온 뒤에도 살아 있다. 그 번호로 끝낸다.
                let holder = held.then(|| {
                    dev.wait_for("fq-holder-pid");
                    let pid = dev.pid("fq-holder-pid");
                    let alive = Dev::alive(pid);
                    Dev::kill(pid);
                    alive
                });
                assert!(took < Duration::from_secs(30), "{shell}: {held}: {took:?}");
                // 표시 파일이 있다. 가짜가 끝까지 돌았다.
                assert_eq!(
                    (
                        ran.up(1).as_deref(),
                        ran.field(1, "code").as_deref(),
                        dev.home.join("fq-loud-done").exists()
                    ),
                    (Some("ran"), Some("0"), true),
                    "{shell}: {held}"
                );
                let out = ran.text(1, "out");
                assert_eq!(
                    (out.len(), out == printed[..8192]),
                    (8192, true),
                    "{shell}: {held}"
                );
                assert_eq!(holder, held.then_some(true), "{shell}");
            }
            // 셋째 꼴은 끝 표시와 꼴이 같은 줄을 찍는다. 이번 실행의 nonce가 든 줄만 끝 표시다.
            let dev = Dev::new();
            let other = format!("FQE{}", "0".repeat(32));
            claude_installing_with(&dev, &format!("echo {other}; echo 'still here'"));
            let ran = dev.run(shell, &[dev.item(shell, 1, "claude")]);
            assert_eq!(
                (ran.up(1).as_deref(), ran.field(1, "code").as_deref()),
                (Some("ran"), Some("0")),
                "{shell}"
            );
            assert_eq!(
                ran.text(1, "out"),
                format!("{other}\nstill here\n"),
                "{shell}"
            );
        }
    }

    // 끝 표시가 두 번의 쓰기로 나뉘어 나가면, 파이프를 쥐고 계속 찍는 자식의 글이 그 사이에 끼어 읽는 쪽이 표시를 놓칩니다. 그러면 답은 그 자식이 그칠 때까지 오지 않습니다.
    // 줄마다 쓰기를 따로 하는 셸(macOS의 /bin/sh)에서는 줄바꿈으로 시작하는 표시가 그렇게 나뉩니다. 그래서 표시는 줄 하나로 찍고, 읽는 쪽은 흐름의 어디에서든 그 줄을 찾습니다.
    #[test]
    fn a_child_that_keeps_writing_does_not_delay_the_answer() {
        // 새 세션에서 20초 동안 쉬지 않고, 물려받은 파이프에 줄바꿈 없는 글을 찍는 자식이다. 제 번호를 fq-writer-pid에 적은 뒤에 찍기 시작한다.
        // 읽는 쪽이 사라져 쓰기가 실패하면 찍기를 그만두고 20초가 찰 때까지 남아 있어, 시험이 끝에 그 번호로 끝낼 수 있다.
        let writer = "exit if fork; POSIX::setsid(); $SIG{PIPE} = \"IGNORE\"; open(F, \">\", \"$ENV{HOME}/fq-writer-pid.part\"); print F $$; close F; rename(\"$ENV{HOME}/fq-writer-pid.part\", \"$ENV{HOME}/fq-writer-pid\"); $e = time + 20; $x = \"x\" x 1024; while (time < $e) { last unless defined syswrite(STDOUT, $x) } sleep 1 while time < $e";
        for shell in shells() {
            let dev = Dev::new();
            claude_installing_with(
                &dev,
                &format!(
                    "echo 'demo short text'; /usr/bin/perl -MPOSIX -e '{writer}'; while [ ! -s \"$HOME/fq-writer-pid\" ]; do /bin/sleep 0.1; done"
                ),
            );
            let item = dev.item(shell, 1, "claude");
            let started = std::time::Instant::now();
            let ran = dev.run(shell, &[item]);
            let took = started.elapsed();
            dev.wait_for("fq-writer-pid");
            Dev::kill(dev.pid("fq-writer-pid"));
            assert!(took < Duration::from_secs(10), "{shell}: {took:?}");
            assert_eq!(
                (ran.up(1).as_deref(), ran.field(1, "code").as_deref()),
                (Some("ran"), Some("0")),
                "{shell}"
            );
            assert!(
                ran.text(1, "out").starts_with("demo short text\n"),
                "{shell}"
            );
        }
    }

    // 끝 표시가 오지 않아도 읽는 쪽은 명령의 제한에 5초를 더한 때에 스스로 끝납니다. 그때 쥐고 있던 글을 넘기고, 표준 오류에 아무것도 찍지 않습니다.
    // 끝 표시를 찍는 줄을 뺀 글(이 시험만 하는 바꿈)에서, 명령이 남긴 자식이 파이프를 쥐고 있을 때를 봅니다.
    #[test]
    fn the_reader_ends_by_itself_when_no_end_mark_comes() {
        // 읽는 쪽이 스스로 끝나는 때는 2 + 1 + 5 = 8초다.
        let up = UpdateLimits {
            upgrade: 2,
            grace: 1,
            ..UpdateLimits::default()
        };
        for shell in shells() {
            let dev = Dev::new();
            claude_installing_with(&dev, &format!("echo 'demo short text'; {LEAVE_A_HOLDER}"));
            let item = dev.item(shell, 1, "claude");
            let text =
                build_update_script(NONCE, std::slice::from_ref(&item), &Limits::default(), &up);
            let started = std::time::Instant::now();
            let ran = dev.run_text(shell, &without_the_end_mark(&text));
            let took = started.elapsed();
            // 남긴 자식은 답이 온 뒤에도 살아 있다. 그 번호로 끝낸다.
            dev.wait_for("fq-holder-pid");
            let pid = dev.pid("fq-holder-pid");
            let alive = Dev::alive(pid);
            Dev::kill(pid);
            assert!(
                took > Duration::from_secs(6) && took < Duration::from_secs(20),
                "{shell}: {took:?}"
            );
            assert_eq!(
                (ran.up(1).as_deref(), ran.field(1, "code").as_deref()),
                (Some("ran"), Some("0")),
                "{shell}"
            );
            assert_eq!(ran.text(1, "out"), "demo short text\n", "{shell}");
            assert!(
                ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
            assert!(alive, "{shell}");
        }
    }

    // 고치면서 더한 시험입니다. 읽는 쪽은 표시가 걸칠 수 있는 끝의 몇십 바이트를 쥐고 있다가 끝날 때 넘깁니다.
    // 명령이 찍은 글의 끝이 끝 표시의 앞 조각과 같아도 그 글은 명령의 것이라, 잃지도 않고 표시로 치지도 않습니다.
    // 표시도 제한도 오기 전에 입력이 닫히는 끝(끝 표시를 찍는 줄을 뺀 글에서 파이프를 쥔 자식이 없을 때)에도 쥐고 있던 글이 넘어옵니다.
    #[test]
    fn what_the_reader_still_holds_is_passed_on_at_the_mark_and_at_the_end_of_input() {
        // 줄바꿈 없이 끝나는 글이고, 그 끝은 이번 실행의 끝 표시에서 줄바꿈만 뺀 것이다.
        let tail = format!("demo tail FQE{NONCE}");
        for shell in shells() {
            let dev = Dev::new();
            claude_installing_with(&dev, &format!("printf '%s' '{tail}'"));
            let ran = dev.run(shell, &[dev.item(shell, 1, "claude")]);
            assert_eq!(
                (ran.field(1, "code").as_deref(), ran.text(1, "out")),
                (Some("0"), tail.clone()),
                "{shell}"
            );
            // 끝 표시가 오지 않고 입력이 닫힌다. 답은 읽는 쪽의 제한(기본값으로 315초)을 기다리지 않고 온다.
            let dev = Dev::new();
            claude_installing_with(&dev, "echo 'demo short text'");
            let item = dev.item(shell, 1, "claude");
            let text = build_update_script(
                NONCE,
                std::slice::from_ref(&item),
                &Limits::default(),
                &UpdateLimits::default(),
            );
            let started = std::time::Instant::now();
            let ran = dev.run_text(shell, &without_the_end_mark(&text));
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "{shell}: {:?}",
                started.elapsed()
            );
            assert_eq!(
                (
                    ran.up(1).as_deref(),
                    ran.field(1, "code").as_deref(),
                    ran.text(1, "out")
                ),
                (Some("ran"), Some("0"), "demo short text\n".to_string()),
                "{shell}"
            );
            assert!(
                ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
        }
    }

    #[test]
    fn an_item_past_the_device_cap_is_not_started() {
        let built = |items: &[UpItem], clock: &Path| {
            with_clock(
                &build_update_script(NONCE, items, &Limits::default(), &UpdateLimits::default()),
                clock,
            )
        };
        for shell in shells() {
            // 첫 항목의 올리기가 시계를 860초 뒤로 돌려 놓으면 둘째는 돈다(860 + 340 = 1200). 861초면 시작하지 않는다.
            for (tick, second) in [("1860", "ran"), ("1861", "late")] {
                let dev = Dev::with_claude("2.1.97");
                let clock = dev.clock(1000);
                std::fs::write(dev.home.join("fq-tick"), tick).unwrap();
                let (pkg, _) = dev.npm_item(shell, 2, "demo-pkg", "1.0.0", "1.0.1");
                let ran = dev.run_text(shell, &built(&[dev.item(shell, 1, "claude"), pkg], &clock));
                assert_eq!(
                    (ran.up(1).as_deref(), ran.up(2).as_deref(), ran.ended()),
                    (Some("ran"), Some(second), true),
                    "{shell}: {tick}"
                );
                assert_eq!(
                    dev.lines("fq-npm-args").is_empty(),
                    second == "late",
                    "{shell}: {tick}"
                );
                // 시작하지 않은 항목은 기록하지 않는다.
                assert_eq!(
                    dev.log().len(),
                    if second == "late" { 2 } else { 4 },
                    "{shell}: {tick}"
                );
            }
            // 시계를 읽지 못하면 아무것도 시작하지 않는다.
            let dev = Dev::with_claude("2.1.97");
            let clock = dev.fake("fq-clock", "exit 1");
            let ran = dev.run_text(shell, &built(&[dev.item(shell, 1, "claude")], &clock));
            assert_eq!(
                (ran.up(1).as_deref(), ran.ended()),
                (Some("late"), true),
                "{shell}"
            );
            assert!(
                !dev.args().iter().any(|a| a.starts_with("install")),
                "{shell}"
            );
        }
    }

    // 깨 보다 찾은 것입니다. 시계의 답이 숫자뿐이어도 셸의 셈이 그대로 읽지 못하는 글이 있습니다. 0으로 시작하는 여러 자리는 8진수로 읽히고
    // (08은 8진수가 아니라서 셸이 그 자리에서 글을 끝냅니다), 자리가 너무 많으면 셈이 넘치거나 셸이 글을 끝냅니다. 글이 끝나면 끝 기록도 남은 항목의 답도 오지 않습니다.
    // 그런 답도 시계를 읽지 못한 것으로 쳐서 그 항목을 시작하지 않습니다. 숫자가 아닌 답(셸의 셈이 풀어 읽을 글도)을 함께 봅니다.
    #[test]
    fn a_clock_answer_the_shell_cannot_count_with_starts_nothing() {
        let built = |items: &[UpItem], clock: &Path| {
            with_clock(
                &build_update_script(NONCE, items, &Limits::default(), &UpdateLimits::default()),
                clock,
            )
        };
        // 불린 수를 세어, 처음에는 fq-clock-first의 글을, 그 뒤에는 fq-clock-later의 글을 찍는 가짜 시계다. 글이 시계를 처음 읽는 곳이 시작의 때다.
        const CLOCK: &str = "n=0\n[ -f \"$HOME/fq-clock-n\" ] && read -r n <\"$HOME/fq-clock-n\"\nn=$((n + 1))\nprintf '%s\\n' \"$n\" >\"$HOME/fq-clock-n\"\ncase $n in 1) cat \"$HOME/fq-clock-first\" ;; *) cat \"$HOME/fq-clock-later\" ;; esac";
        // 가짜 시계를 놓고 항목 하나의 글을 짓는다. 시계의 두 답은 돌릴 때마다 적는다.
        let set_up = |shell: &str| {
            let dev = Dev::with_claude("2.1.97");
            let clock = dev.fake("fq-clock", CLOCK);
            let text = built(&[dev.item(shell, 1, "claude")], &clock);
            (dev, text)
        };
        let run = |dev: &Dev, shell: &str, text: &str, first: &str, later: &str| {
            std::fs::write(dev.home.join("fq-clock-first"), first).unwrap();
            std::fs::write(dev.home.join("fq-clock-later"), later).unwrap();
            dev.release("fq-clock-n");
            dev.run_text(shell, text)
        };
        for shell in shells() {
            // 시작하지 않은 돌림은 홈을 바꾸지 않으므로 같은 홈과 같은 글을 이어 쓴다.
            let (dev, text) = set_up(shell);
            for odd in [
                "08",
                "0100",
                "9999999999999999",
                "99999999999999999999999999",
                "-5",
                "a[$(touch \"$HOME/fq-odd\")]",
            ] {
                // 시작의 때로 읽은 답이 그런 때와, 항목 앞에서 읽은 답이 그런 때.
                for (first, later) in [(odd, "1000"), ("1000", odd)] {
                    let ran = run(&dev, shell, &text, first, later);
                    assert_eq!(
                        (ran.up(1).as_deref(), ran.ended()),
                        (Some("late"), true),
                        "{shell}: {first:?} {later:?}"
                    );
                    assert!(
                        ran.stderr.is_empty(),
                        "{shell}: {first:?} {later:?}: {}",
                        String::from_utf8_lossy(&ran.stderr)
                    );
                    assert!(
                        !dev.args().iter().any(|a| a.starts_with("install"))
                            && !dev.home.join("fq-odd").exists(),
                        "{shell}: {first:?} {later:?}"
                    );
                }
            }
            // 셀 수 있는 답이면 위에서 시작하지 않던 바로 그 글이 돈다. 시계는 네 번 읽는다: 시작의 때, 항목 앞, 기록의 시작 줄, 끝 줄.
            let ran = run(&dev, shell, &text, "1000", "1000");
            assert_eq!(
                (
                    ran.up(1).as_deref(),
                    ran.field(1, "code").as_deref(),
                    dev.lines("fq-clock-n")
                ),
                (Some("ran"), Some("0"), vec!["4".to_string()]),
                "{shell}"
            );
            // 0 하나와 열다섯 자리도 셀 수 있는 답이다.
            for plain in ["0", "999999999999999"] {
                let (dev, text) = set_up(shell);
                let ran = run(&dev, shell, &text, plain, plain);
                assert_eq!(
                    (ran.up(1).as_deref(), ran.field(1, "code").as_deref()),
                    (Some("ran"), Some("0")),
                    "{shell}: {plain}"
                );
            }
        }
    }

    // 깨 보다 찾은 것입니다. PATH는 쌍점으로 폴더를 가르므로, 쌍점이 든 <P>의 bin 폴더는 PATH의 폴더 하나가 될 수 없습니다.
    // 그대로 앞에 두면 PATH에 다른 두 폴더가 생깁니다(쌍점의 앞쪽과, /로 시작하지 않아 지금 폴더에서 찾게 되는 뒤쪽). 프로그램에 주는 PATH에는 절대 경로 폴더만 둔다는 규칙이 깨집니다.
    // 그런 <P>에서는 <P>/bin/npm을 쓰지 않고, 읽은 PATH의 npm을 읽은 PATH 그대로 씁니다. 꾸러미를 놓을 곳(--prefix)은 받은 <P> 그대로입니다.
    #[test]
    fn a_prefix_with_a_colon_is_not_put_on_the_path() {
        for shell in shells() {
            let dev = Dev::new();
            // 가짜 꾸러미를 놓은 뒤 꾸러미 폴더의 이름을 쌍점이 든 것으로 바꾸고, 명령 낱말의 링크가 옮긴 파일을 가리키게 한다.
            let plain = dev.npm_pkg("demo-pkg", "1.0.0");
            let prefix = dev.home.join("pre:fix");
            std::fs::rename(&plain, &prefix).unwrap();
            dev.link(
                &prefix.join("lib/node_modules/demo-pkg/cli"),
                "bin/demo-pkg",
            );
            let item = UpItem {
                method: Method::NpmGlobal,
                version: "1.0.1".into(),
                package: "demo-pkg".into(),
                prefix: prefix.to_str().unwrap().to_string(),
                before: "2026-12-15T03:04:05Z".into(),
                from: "1.0.0".into(),
                ..dev.item(shell, 1, "demo-pkg")
            };
            // <P>/bin/npm은 실행할 수 있는 보통 파일로 그대로 있다. 없어서 읽은 PATH의 것을 쓰는 것이 아니다.
            assert!(prefix.join("bin/npm").is_file(), "{shell}");
            let ran = dev.run(shell, &[item]);
            assert_eq!(
                (
                    ran.up(1).as_deref(),
                    ran.field(1, "code").as_deref(),
                    ran.field(1, "npm").as_deref()
                ),
                (Some("ran"), Some("0"), Some("s")),
                "{shell}"
            );
            assert_eq!(
                (dev.lines("fq-npm-which"), dev.lines("fq-npm-path")),
                (
                    vec!["path".to_string()],
                    vec![format!(
                        "{h}/bin:{h}/.local/bin:/usr/bin:/bin",
                        h = dev.home.display()
                    )]
                ),
                "{shell}"
            );
            assert_eq!(
                dev.lines("fq-npm-args"),
                [format!(
                    "install -g --prefix {} --before=2026-12-15T03:04:05Z --replace-registry-host=never -- demo-pkg@1.0.1",
                    prefix.display()
                )],
                "{shell}"
            );
            assert_eq!(ran.text(1, "after"), "1.0.1", "{shell}");
        }
    }

    #[test]
    fn items_run_in_order_and_a_failure_does_not_stop_the_next() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            dev.knob("fq-fail");
            let (pkg, _) = dev.npm_item(shell, 2, "demo-pkg", "1.0.0", "1.0.1");
            let ran = dev.run(shell, &[dev.item(shell, 1, "claude"), pkg]);
            assert_eq!(ran.up_numbers(), [1, 2], "{shell}");
            assert_eq!(
                (
                    ran.field(1, "code").as_deref(),
                    ran.field(2, "code").as_deref()
                ),
                (Some("7"), Some("0")),
                "{shell}"
            );
            assert_eq!(ran.text(2, "after"), "1.0.1", "{shell}");
            assert!(
                String::from_utf8_lossy(&ran.stdout).contains(&format!("\nFQ1 {NONCE} end n=2\n")),
                "{shell}"
            );
        }
    }

    // 깨 보다 떠올려 미리 막은 것입니다. 명령 줄을 고르는 자리가 모르는 방법 번호를 받으면 인자를 다시 짓지 못합니다. 그 자리에 오기 전에 앞의 낱말 13개를 버리므로 항목 줄의 낱말이 명령이 되지는 않지만,
    // 막지 않으면 지은 명령이 없는 채로 돌리는 걸음에 갑니다. 이 시험이 지금 붙잡는 것은 그 자리의 끝 갈래(`*)`)가 빠지는 것입니다. 값을 다시 보는 걸음이 그런 번호를 막지만, 뒤에 방법이 늘 때 명령 줄을 빠뜨려도 돌지 않게 그 자리에서도 막습니다.
    // 값을 다시 보는 걸음의 그 줄을 뺀 글(이 시험만 하는 바꿈)에 방법 번호 4를 넣어 봅니다.
    #[test]
    fn an_unknown_method_number_never_runs_the_item_words() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            // 항목 줄의 첫 낱말(번호 1)과 이름이 같은 가짜다. 사용자 셸의 PATH 맨 앞 폴더에 있고, 불리면 받은 인자를 적는다.
            dev.fake("bin/1", "printf '%s\\n' \"$*\" >>\"$HOME/fq-one-called\"");
            let item = dev.item(shell, 1, "claude");
            let text = build_update_script(
                NONCE,
                std::slice::from_ref(&item),
                &Limits::default(),
                &UpdateLimits::default(),
            );
            let check = "  case \"$6\" in 1 | 2 | 3) ;; *) fqu_e=1 ;; esac\n";
            let line = up_line(&item);
            assert_eq!(
                (text.matches(check).count(), text.matches(&line).count()),
                (1, 1),
                "{shell}"
            );
            let loose = text.replace(check, "").replace(&line, &word(&line, 6, "4"));
            let ran = dev.run_text(shell, &loose);
            assert_eq!(
                (ran.up(1).as_deref(), ran.ended()),
                (Some("bad"), true),
                "{shell}"
            );
            assert!(
                ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
            assert!(
                dev.lines("fq-one-called").is_empty()
                    && !dev.args().iter().any(|a| a.starts_with("install")),
                "{shell}"
            );
            // 그 줄을 뺀 글도 아는 방법 번호의 항목은 그대로 올린다. 위에서 돌지 않은 것이 글이 망가져서가 아니다.
            let ran = dev.run_text(shell, &text.replace(check, ""));
            assert_eq!(
                (ran.up(1).as_deref(), ran.field(1, "code").as_deref()),
                (Some("ran"), Some("0")),
                "{shell}"
            );
        }
    }

    // 명령의 출력을 받은 글에 종료 상태(:N:)가 없으면 명령이 어떻게 끝났는지 알 수 없습니다. 그 항목에는 답하지 않아 받는 쪽에서 결과를 모름이 되고,
    // 지어낸 종료 코드를 싣지 않습니다. 남은 항목은 이어서 하고 끝 기록은 모든 항목을 셉니다. 상태를 찍는 줄을 뺀 글(이 시험만 하는 바꿈)로 봅니다.
    #[test]
    fn a_capture_without_a_status_answers_nothing_for_that_item() {
        for shell in shells() {
            // 첫 항목의 명령은 글자 1 하나만 찍는다. 그 16진수 31은 숫자뿐이라, 상태가 없는 글을 그대로 가르면 종료 코드 31로 읽힌다. 둘째 항목은 아무것도 찍지 않는다.
            let dev = Dev::new();
            let real = dev.fake(".local/share/claude/versions/x", "case $1 in\n--version) echo 1.0.0 ;;\ninstall) : >\"$HOME/fq-done\"; printf 1 ;;\nesac");
            dev.link(&real, ".local/bin/claude");
            let (pkg, _) = dev.npm_item(shell, 2, "demo-pkg", "1.0.0", "1.0.1");
            let text = build_update_script(
                NONCE,
                &[dev.item(shell, 1, "claude"), pkg],
                &Limits::default(),
                &UpdateLimits::default(),
            );
            // 올리는 명령을 돌리는 줄 바로 뒤의 상태 줄이다. --version을 받는 꼴(함께 쓰는 대목)의 상태 줄은 그대로 둔다.
            let status = "\"$@\" 2>&1\n        printf ':%s:' \"$?\" >&4\n";
            assert_eq!(text.matches(status).count(), 1, "{shell}");
            let ran = dev.run_text(shell, &text.replace(status, "\"$@\" 2>&1\n"));
            assert_eq!(
                (ran.up_numbers(), ran.stderr.is_empty()),
                (vec![], true),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
            assert!(
                String::from_utf8_lossy(&ran.stdout).contains(&format!("\nFQ1 {NONCE} end n=2\n")),
                "{shell}"
            );
            // 명령은 둘 다 돌았다. 답이 없는 것은 돌지 않아서가 아니다.
            assert!(
                dev.home.join("fq-done").exists() && dev.lines("fq-npm-args").len() == 1,
                "{shell}"
            );
            // 상태 줄이 있는 글은 같은 꼴의 홈에서 두 항목 모두에 답한다. 찍은 글자 1은 종료 코드가 아니라 출력으로 온다.
            let dev = Dev::new();
            let real = dev.fake(
                ".local/share/claude/versions/x",
                "case $1 in\n--version) echo 1.0.0 ;;\ninstall) printf 1 ;;\nesac",
            );
            dev.link(&real, ".local/bin/claude");
            let (pkg, _) = dev.npm_item(shell, 2, "demo-pkg", "1.0.0", "1.0.1");
            let ran = dev.run(shell, &[dev.item(shell, 1, "claude"), pkg]);
            assert_eq!(
                (ran.up_numbers(), ran.field(1, "code"), ran.text(1, "out")),
                (vec![1, 2], Some("0".to_string()), "1".to_string()),
                "{shell}"
            );
        }
    }

    #[test]
    fn odd_values_are_refused_as_bad() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            let good = dev.item(shell, 1, "claude");
            let npm = UpItem {
                method: Method::NpmGlobal,
                package: "demo-pkg".into(),
                prefix: "/demo/prefix".into(),
                before: "2026-12-15T03:04:05Z".into(),
                ..good.clone()
            };
            let h = |text: &str| format!("x{}", hex(text.as_bytes()));
            let (g, n) = (up_line(&good), up_line(&npm));
            let cases: Vec<(&str, String)> = vec![
                ("빈 버전", word(&g, 7, "x")),
                ("16진이 아닌 글", word(&g, 7, "xzz")),
                ("홀수 길이의 16진", word(&g, 7, "x322e312e3")),
                ("앞의 x가 없는 낱말", word(&g, 7, "322e312e3938")),
                ("버전 2.0.0-0", word(&g, 7, &h("2.0.0-0"))),
                ("버전 1.2", word(&g, 7, &h("1.2"))),
                ("버전 1.2.3.4", word(&g, 7, &h("1.2.3.4"))),
                ("버전 앞의 공백", word(&g, 7, &h(" 1.2.3"))),
                ("버전 뒤의 줄바꿈", word(&g, 7, &h("1.2.3\n"))),
                ("빈 명령 낱말", word(&g, 2, "x")),
                ("빈 실제 경로", word(&g, 3, "x")),
                (
                    "/로 시작하지 않는 실제 경로",
                    word(&g, 3, &h("demo/claude")),
                ),
                ("방법 번호 4", word(&g, 6, "4")),
                ("길 z", word(&g, 13, "z")),
                ("빈 기록 이름", word(&g, 11, "x")),
                ("16진이 아닌 기록 이름", word(&g, 11, "xzz")),
                ("npm: 빈 꾸러미", word(&n, 8, "x")),
                ("npm: -로 시작하는 꾸러미", word(&n, 8, &h("-x"))),
                ("npm: 대문자로 시작하는 꾸러미", word(&n, 8, &h("Demo"))),
                ("npm: 빈 P", word(&n, 9, "x")),
                ("npm: /로 시작하지 않는 P", word(&n, 9, &h("demo/prefix"))),
                ("npm: 꼴이 다른 T", word(&n, 10, &h("2026-12-15 03:04:05"))),
                ("npm: 빈 T", word(&n, 10, "x")),
            ];
            let text = build_update_script(
                NONCE,
                std::slice::from_ref(&good),
                &Limits::default(),
                &UpdateLimits::default(),
            );
            for (what, line) in cases {
                let ran = dev.run_text(shell, &text.replace(&g, &line));
                assert_eq!(
                    (ran.up(1).as_deref(), ran.ended()),
                    (Some("bad"), true),
                    "{shell}: {what}"
                );
                // 돌려보낸 항목은 기록에 한 줄도 남기지 않는다. 모르는 방법 번호는 값을 다시 보는 걸음에서 막힌다. 명령 줄을 고르는 자리에서야 막히면 답은 같아도 시작 줄이 이미 써져 있다.
                assert!(dev.log().is_empty(), "{shell}: {what}: {:?}", dev.log());
            }
            assert!(
                !dev.args().iter().any(|a| a.starts_with("install"))
                    && !dev.home.join("x").exists(),
                "{shell}"
            );
        }
    }

    #[test]
    fn a_file_that_moved_or_another_real_path_is_changed() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            let item = dev.item(shell, 1, "claude");
            // 기대하는 실제 경로가 다르다.
            let other = UpItem {
                real: b"/demo/other/claude".to_vec(),
                ..item.clone()
            };
            assert_eq!(
                dev.run(shell, &[other]).up(1).as_deref(),
                Some("changed"),
                "{shell}"
            );
            // 링크가 같은 글을 찍는 다른 파일을 가리키게 바뀌었다.
            let second = dev.fake(
                ".local/share/claude/versions/2.1.50",
                "echo '2.1.97 (Claude Code)'",
            );
            dev.link(&second, ".local/bin/claude");
            assert_eq!(
                dev.run(shell, std::slice::from_ref(&item)).up(1).as_deref(),
                Some("changed"),
                "{shell}"
            );
            // 파일이 없어졌다.
            std::fs::remove_file(dev.home.join(".local/bin/claude")).unwrap();
            assert_eq!(
                dev.run(shell, &[item]).up(1).as_deref(),
                Some("changed"),
                "{shell}"
            );
        }
    }

    #[test]
    fn a_version_output_that_only_contains_the_old_one_is_changed() {
        for shell in shells() {
            let dev = Dev::new();
            let real = dev.fake(".local/share/claude/versions/x", "echo 2.1.9");
            dev.link(&real, ".local/bin/claude");
            let item = dev.item(shell, 1, "claude"); // 2.1.9를 읽었다
            std::fs::write(&real, "#!/bin/sh\necho 2.1.98\n").unwrap(); // 읽은 뒤 스스로 올라갔다. 2.1.98에는 2.1.9가 들어 있다
            assert_eq!(
                dev.run(shell, &[item]).up(1).as_deref(),
                Some("changed"),
                "{shell}"
            );
        }
    }

    #[test]
    fn versions_on_stderr_or_on_both_streams_still_match() {
        for shell in shells() {
            for body in [
                "echo 2.1.97 >&2",
                "echo out-2.1.97; echo err-0123456789abcdef >&2; echo more",
                "printf 'a\\nb\\n'; printf '0:1:2\\n' >&2",
                ":",
            ] {
                let dev = Dev::new();
                let real = dev.fake(".local/share/claude/versions/x", body);
                dev.link(&real, ".local/bin/claude");
                assert_eq!(
                    dev.run(shell, &[dev.item(shell, 1, "claude")])
                        .up(1)
                        .as_deref(),
                    Some("ran"),
                    "{shell}: {body}"
                );
            }
            // 표준 오류만 달라져도 바뀐 것이다.
            let dev = Dev::new();
            let real = dev.fake(
                ".local/share/claude/versions/x",
                "echo 2.1.97; echo one >&2",
            );
            dev.link(&real, ".local/bin/claude");
            let item = dev.item(shell, 1, "claude");
            std::fs::write(&real, "#!/bin/sh\necho 2.1.97; echo two >&2\n").unwrap();
            assert_eq!(
                dev.run(shell, &[item]).up(1).as_deref(),
                Some("changed"),
                "{shell}"
            );
        }
    }

    #[test]
    fn hostile_values_run_nothing() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            let good = dev.item(shell, 1, "claude");
            let mut items = vec![hostile_item()];
            items.extend((0..5).map(|field| with_hostile(&good, field)));
            // npm 칸이 사나운 셋은 예외의 방법 번호로도 보낸다. 값 검사는 방법 2와 같아야 한다.
            items.extend((2..5).map(|field| UpItem {
                method: Method::NpmException,
                ..with_hostile(&good, field)
            }));
            for (at, item) in items.iter_mut().enumerate() {
                item.number = at + 1;
            }
            let ran = dev.run(shell, &items);
            for number in 1..=items.len() {
                assert!(
                    matches!(ran.up(number).as_deref(), Some("bad" | "changed")),
                    "{shell}: {number} {:?}",
                    ran.up(number)
                );
            }
            assert!(
                ran.ended() && ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
            assert!(
                !dev.home.join("pwned").exists()
                    && !dev.args().iter().any(|a| a.starts_with("install")),
                "{shell}"
            );
        }
    }

    #[test]
    fn without_perl_or_without_a_path_nothing_starts() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            let text = build_update_script(
                NONCE,
                &[dev.item(shell, 1, "claude")],
                &Limits::default(),
                &UpdateLimits::default(),
            );
            // perl이 없는 장비를 흉내 낸다: 글이 perl을 찾는 낱말 하나를 없는 이름으로 바꾼다(이 시험만 하는 바꿈).
            assert_eq!(text.matches("command -v perl").count(), 1);
            let no_perl = text.replace("command -v perl", "command -v fq-no-such-perl");
            let ran = dev.run_text(shell, &no_perl);
            assert_eq!(
                (ran.dev(), ran.up(1), ran.ended()),
                (vec!["noperl".to_string()], None, true),
                "{shell}"
            );
            // PATH를 읽지 못하는 장비: 사용자 셸이 sh 꼴이 아니다.
            let ran = dev.run_text_as(shell, &text, "/bin/demo-shell");
            assert_eq!(
                (ran.dev(), ran.up(1), ran.ended()),
                (vec!["nopath".to_string()], None, true),
                "{shell}"
            );
            // 둘 다면 perl이 먼저다.
            assert_eq!(
                dev.run_text_as(shell, &no_perl, "/bin/demo-shell").dev(),
                ["noperl"],
                "{shell}"
            );
            assert_eq!(dev.args(), ["--version"], "{shell}"); // 도우미의 읽기 한 번뿐
        }
    }

    // 글이 맨 위 줄의 낱말 가운데에서 끊기면 셸은 그 조각(f, fq)을 명령으로 돌리고, 물려받은 PATH에 그 이름의 프로그램이 있으면 그것이 돕니다.
    // 글 전체가 한 묶음이면 셸은 닫는 `}`를 읽기 전에는 아무것도 돌리지 않습니다. 조각이 생기는 자리마다 잘라 넣어 그 이름의 가짜가 불리지 않음을 봅니다.
    #[test]
    fn a_text_cut_inside_a_word_starts_no_program() {
        // 가짜 f와 fq가 불리면 제 이름을 적는 파일입니다.
        const CALLED: &str = "fq-cut-called";
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            // 불리면 제 이름을 한 파일에 적는 가짜 둘이다. 그 밖의 일은 하지 않는다. 이 폴더가 셸이 물려받는 PATH의 맨 앞이다.
            for name in ["f", "fq"] {
                dev.fake(
                    &format!("other/{name}"),
                    &format!("printf '%s\\n' {name} >>\"$HOME/{CALLED}\""),
                );
            }
            let path = format!("{}:{BASE_PATH}", dev.home.join("other").display());
            // 가짜가 그 이름으로 불리는 PATH인지 먼저 본다. 그렇지 않으면 아래에서 가짜가 불리지 않은 것이 아무것도 말해 주지 않는다.
            feed_with(&dev, shell, b"f\nfq\n", "/bin/sh", &path);
            assert_eq!(dev.lines(CALLED), ["f", "fq"], "{shell}");
            dev.release(CALLED);
            let text = build_update_script(
                NONCE,
                &[dev.item(shell, 1, "claude")],
                &Limits::default(),
                &UpdateLimits::default(),
            );
            let cuts = cut_places(&text);
            // 자리를 찾는 식이 빈 목록을 내면 아래가 아무것도 보지 않는다.
            assert!(cuts.len() > 20, "{shell}: {cuts:?}");
            let head = format!("FQ1 {NONCE} ");
            // 가짜 Claude가 불린 수다. 여기까지는 도우미의 읽기 한 번뿐이다.
            let mut calls = dev.args().len();
            let (mut called, mut early, mut silent) = (Vec::new(), Vec::new(), Vec::new());
            for &cut in &cuts {
                let sent = &text.as_bytes()[..cut];
                let ran = feed_with(&dev, shell, sent, "/bin/sh", &path);
                // 끊긴 줄에서 간 데까지다. 떨어질 때 어느 조각에서인지 보인다.
                let from = sent
                    .iter()
                    .rposition(|b| *b == b'\n')
                    .map_or(0, |at| at + 1);
                let piece = String::from_utf8_lossy(&sent[from..]).into_owned();
                let names = dev.lines(CALLED);
                dev.release(CALLED);
                if !names.is_empty() {
                    called.push((cut, piece.clone(), names));
                }
                let more = dev.args().len() - calls;
                calls += more;
                if cut + 1 >= text.len() {
                    // ⑷의 두 자리다. 닫는 `}`가 왔으니 글이 돌아 답이 온다.
                    if !(ran.up(1).is_some() && ran.ended()) {
                        silent.push(cut);
                    }
                } else if String::from_utf8_lossy(&ran.stdout).contains(&head) || more > 0 {
                    // 닫는 `}`가 오기 전이다. 답이 없고 가짜 Claude가 불리지 않는다.
                    early.push((cut, piece));
                }
            }
            assert!(
                called.is_empty(),
                "{shell}: 가짜 f·fq가 불린 자리가 {}곳입니다: {called:?}",
                called.len()
            );
            assert!(
                early.is_empty(),
                "{shell}: 닫는 줄이 오기 전에 답이 왔거나 가짜 Claude가 불린 자리가 {}곳입니다: {early:?}",
                early.len()
            );
            assert!(
                silent.is_empty(),
                "{shell}: 닫는 줄이 왔는데 답이 없는 자리입니다: {silent:?}"
            );
        }
    }

    // 깨 보다 찾은 것입니다. 읽는 글과 함께 쓰는 16진 풀기(fq_unhex)는 같은 글자가 이어진 긴 값에서 길이의 세제곱만큼 일이 듭니다
    // (같은 글자 4096바이트를 푸는 데 셸에 따라 수십 초가 걸립니다). 푸는 데에는 시간 제한이 없습니다.
    // 그래서 풀어 담는 값은 1024바이트까지만 받고, 넘는 값은 풀기 전에 어긋난 값으로 끝냅니다.
    #[test]
    fn values_over_1024_bytes_are_refused_as_bad() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            let good = dev.item(shell, 1, "claude");
            let npm = UpItem {
                method: Method::NpmGlobal,
                package: "demo-pkg".into(),
                prefix: "/demo/prefix".into(),
                before: "2026-12-15T03:04:05Z".into(),
                ..good.clone()
            };
            let long =
                |head: &str, bytes: usize| format!("{head}{}", "a".repeat(bytes - head.len()));
            let digits = |bytes: usize| format!("{}.1.1", "1".repeat(bytes - 4));
            let numbered = |items: Vec<UpItem>| -> Vec<UpItem> {
                items
                    .into_iter()
                    .enumerate()
                    .map(|(at, item)| UpItem {
                        number: at + 1,
                        ..item
                    })
                    .collect()
            };
            // 1024바이트는 받는다. 풀어서 보고, 그런 파일이 없거나 실제 경로가 달라 읽은 뒤에 바뀐 것으로 끝난다.
            let at_the_cap = numbered(vec![
                UpItem {
                    command: long("/demo/", 1024),
                    ..good.clone()
                },
                UpItem {
                    real: long("/demo/", 1024).into_bytes(),
                    ..good.clone()
                },
            ]);
            let ran = dev.run(shell, &at_the_cap);
            assert_eq!(
                [ran.up(1).as_deref(), ran.up(2).as_deref()],
                [Some("changed"), Some("changed")],
                "{shell}"
            );
            // 1025바이트는 값의 꼴이 맞아도 받지 않는다.
            let over = numbered(vec![
                UpItem {
                    command: long("/demo/", 1025),
                    ..good.clone()
                },
                UpItem {
                    real: long("/demo/", 1025).into_bytes(),
                    ..good.clone()
                },
                UpItem {
                    version: digits(1025),
                    ..good.clone()
                },
                UpItem {
                    package: long("demo-", 1025),
                    ..npm.clone()
                },
                UpItem {
                    prefix: long("/demo/", 1025),
                    ..npm.clone()
                },
            ]);
            let ran = dev.run(shell, &over);
            for number in 1..=over.len() {
                assert_eq!(ran.up(number).as_deref(), Some("bad"), "{shell}: {number}");
            }
            // 아주 긴 값도 곧바로 끝난다. 위의 단언이 먼저라, 윗값이 없는 글은 끝나지 않을 이 값을 받기 전에 떨어진다.
            let huge = UpItem {
                version: digits(200_000),
                ..good.clone()
            };
            let ran = dev.run(shell, &[huge]);
            assert_eq!(
                (ran.up(1).as_deref(), ran.ended()),
                (Some("bad"), true),
                "{shell}"
            );
            assert!(
                ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
            // 어느 항목도 --version까지 가지 않았다. 도우미의 읽기 한 번뿐이다.
            assert_eq!(dev.args(), ["--version"], "{shell}");
        }
    }

    // 깨 보다 찾은 것입니다. 길의 글자를 그대로 줄에 적으면 큰따옴표나 백틱 하나로 글 전체가 풀리지 않아 답이 하나도 오지 않고,
    // `&`나 `|`로는 그 항목이 딴 프로세스에서 돌아 답의 줄이나 끝 기록의 수가 사라집니다.
    // 그래서 영문 소문자가 아닌 길은 `_`로 가고, 글이 그 항목을 어긋난 값으로 끝냅니다.
    #[test]
    fn a_route_that_is_not_a_small_letter_is_sent_as_an_underscore() {
        let good = hostile_item();
        let with_underscore = word(&up_line(&good), 13, "_");
        for route in [
            '"', '\'', '`', '$', '(', ')', '&', '|', ';', '<', '>', '\n', ' ', '\t', '#', '*', '~',
            '\\', '=', 'D', '1', '_', '가', '\0',
        ] {
            let line = up_line(&UpItem {
                route,
                ..good.clone()
            });
            assert_eq!(line, with_underscore, "{route:?}");
            assert!(
                line.bytes()
                    .all(|b| matches!(b, b'a'..=b'z' | b'_' | b'0'..=b'9' | b' ')),
                "{route:?}"
            );
        }
        // 영문 소문자는 그대로 간다. 받을지는 글이 정한다.
        for route in ['d', 'a', 's', 'z'] {
            let line = up_line(&UpItem {
                route,
                ..good.clone()
            });
            assert_eq!(line, word(&up_line(&good), 13, &route.to_string()));
        }
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            // 뒤의 항목은 실제 경로가 달라 올리는 데까지 가지 않는다. 앞줄의 길이 글을 깨뜨리지 않아 그 줄도 제 답을 얻음을 본다.
            let after = UpItem {
                real: b"/demo/other/claude".to_vec(),
                ..dev.item(shell, 2, "claude")
            };
            let odd = UpItem {
                number: 1,
                route: '"',
                ..after.clone()
            };
            let ran = dev.run(shell, &[odd, after]);
            assert_eq!(
                (ran.up(1).as_deref(), ran.up(2).as_deref(), ran.ended()),
                (Some("bad"), Some("changed"), true),
                "{shell}"
            );
            assert_eq!(ran.up_numbers(), [1, 2], "{shell}");
            assert!(
                ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
        }
    }

    // 깨 보다 찾은 것입니다. 두 흐름을 가르지 않고 "표준 출력 다음에 표준 오류"의 차례로 통째로 견주는 글도 위의 시험을 모두 지나갔습니다.
    // 섞인 글에서 두 흐름과 상태가 놓이는 차례는 정해져 있지 않습니다. 표준 오류가 제 윗값을 먼저 채우면 그쪽이 먼저 오고,
    // 표준 출력이 제 윗값을 먼저 채우면 상태가 가운데에 옵니다. 프로그램으로는 그 차례를 틀림없이 만들 수 없으므로,
    // --version을 받는 대목(③)을 정해 둔 글 하나로 바꿔(이 시험만 하는 바꿈) 견주는 걸음만 봅니다.
    #[test]
    fn the_two_streams_match_wherever_they_land_in_the_capture() {
        // 표준 출력의 16진수가 숫자 둘(37)로 끝나게 둔다. 아래의 "쌍점이 하나이고 그 뒤가 숫자"가 기대는 것이다.
        let (stdout, stderr) = (&b"out\n2.1.97"[..], &b"err 0:1:2\n"[..]);
        // 표준 오류의 16진수를 g-v로 옮긴 글
        let letters = |bytes: &[u8]| -> String {
            hex(bytes)
                .bytes()
                .map(|b| match b {
                    b'0'..=b'9' => (b - b'0' + b'g') as char,
                    _ => (b - b'a' + b'q') as char,
                })
                .collect()
        };
        let (out, err) = (hex(stdout), letters(stderr));
        // 두 흐름을 한 글자씩 번갈아 놓은 글
        let woven: String = out
            .chars()
            .zip(err.chars())
            .flat_map(|(o, e)| [o, e])
            .chain(out.chars().skip(err.len()))
            .chain(err.chars().skip(out.len()))
            .collect();
        assert_eq!(woven.len(), out.len() + err.len());
        // 같은 두 흐름이 놓이는 자리만 다른 글들입니다. 모두 지나가야 합니다.
        let same: Vec<(&str, String)> = vec![
            ("상태, 표준 출력, 표준 오류", format!(":0:{out}{err}")),
            ("표준 오류가 먼저", format!("{err}:0:{out}")),
            ("상태가 가운데", format!("{out}:0:{err}")),
            ("상태가 끝이고 0이 아님", format!("{err}{out}:1:")),
            (
                "글자마다 섞이고 상태가 그 사이",
                format!("{}:127:{}", &woven[..7], &woven[7..]),
            ),
        ];
        // 받는 꼴이 아니거나 두 흐름 가운데 하나가 다른 글들입니다. 모두 바뀐 것입니다.
        let other: Vec<(&str, String)> = vec![
            ("상태가 없음", format!("{out}{err}")),
            ("쌍점이 하나", format!(":0{out}{err}")),
            // 쌍점 둘을 먼저 보지 않으면, 쌍점 뒤의 숫자가 상태로도 읽히고 표준 출력의 끝으로도 읽혀 같은 것으로 지나간다.
            (
                "쌍점이 하나이고 그 뒤가 숫자",
                format!("{err}{}:{}", &out[..out.len() - 2], &out[out.len() - 2..]),
            ),
            ("빈 상태", format!("::{out}{err}")),
            ("숫자가 아닌 상태", format!(":a:{out}{err}")),
            ("네 자리 상태", format!(":1000:{out}{err}")),
            ("상태가 둘", format!(":0:{out}:0:{err}")),
            ("받는 글자가 아닌 글자", format!(":0:{out}w{err}")),
            ("표준 출력이 한 글자 더", format!(":0:{out}0{err}")),
            ("표준 오류가 한 글자 더", format!(":0:{out}{err}g")),
            ("표준 출력이 빔", format!(":0:{err}")),
            ("표준 오류가 빔", format!(":0:{out}")),
            (
                "두 흐름이 서로 바뀜",
                format!(":0:{}{}", hex(stderr), letters(stdout)),
            ),
        ];
        let capture = shared_parts()[2].replace("@TP@", &Limits::default().program.to_string());
        // 그 홈의 가짜 Claude를 가리키는 항목 하나의 글에서, 받는 대목을 정해 둔 글로 바꿔 돌립니다. 읽는 글은 돌리지 않습니다.
        let run_fixed = |dev: &Dev, shell: &str, mix: &str| -> Ran {
            let real = dev.home.join(".local/share/claude/versions/2.1.97");
            let item = UpItem {
                number: 1,
                command: "claude".into(),
                real: real.to_str().unwrap().as_bytes().to_vec(),
                stdout: stdout.to_vec(),
                stderr: stderr.to_vec(),
                method: Method::ClaudeNative,
                version: "2.1.98".into(),
                package: String::new(),
                prefix: String::new(),
                before: String::new(),
                name: "claude".into(),
                from: "2.1.97".into(),
                route: 'd',
                pieces: Vec::new(),
            };
            let text =
                build_update_script(NONCE, &[item], &Limits::default(), &UpdateLimits::default());
            assert_eq!(text.matches(&capture).count(), 1, "{shell}");
            dev.run_text(
                shell,
                &text.replace(&capture, &format!("  fq_mix='{mix}'\n")),
            )
        };
        for shell in shells() {
            for (what, mix) in &same {
                // 지나간 항목은 그 뒤의 걸음으로 가므로, 홈을 줄마다 새로 둔다.
                let dev = Dev::with_claude("2.1.97");
                let ran = run_fixed(&dev, shell, mix);
                assert!(
                    passed(&ran, 1) && ran.ended(),
                    "{shell}: {what}: {:?}",
                    ran.up(1)
                );
                assert!(
                    ran.stderr.is_empty(),
                    "{shell}: {what}: {}",
                    String::from_utf8_lossy(&ran.stderr)
                );
            }
            let dev = Dev::with_claude("2.1.97");
            for (what, mix) in &other {
                let ran = run_fixed(&dev, shell, mix);
                assert_eq!(
                    (ran.up(1).as_deref(), ran.ended()),
                    (Some("changed"), true),
                    "{shell}: {what}"
                );
                assert!(
                    ran.stderr.is_empty(),
                    "{shell}: {what}: {}",
                    String::from_utf8_lossy(&ran.stderr)
                );
            }
            // 바꾼 글은 프로그램을 돌리지 않는다.
            assert_eq!(dev.args(), Vec::<String>::new(), "{shell}");
        }
    }

    // 풀어 담는 값마다, 푼 것을 다시 16진으로 바꾼 글이 받은 낱말과 같아야 합니다. 위의 시험은 버전의 줄바꿈 하나만 봅니다.
    // 셸은 명령 치환에서 끝의 줄바꿈과 0 바이트를 떼므로, 이 견줌이 없으면 보낸 값과 다른 값이 그대로 쓰입니다.
    #[test]
    fn a_value_that_changes_when_decoded_is_bad_in_every_decoded_field() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            let good = dev.item(shell, 1, "claude");
            let (npm, prefix) = dev.npm_item(shell, 1, "demo-pkg", "1.0.0", "1.0.1");
            let real = String::from_utf8(good.real.clone()).unwrap();
            let prefix = prefix.to_str().unwrap();
            let h = |text: &str| format!("x{}", hex(text.as_bytes()));
            let (g, n) = (up_line(&good), up_line(&npm));
            let mut cases: Vec<(String, String)> = Vec::new();
            for (what, tail) in [("줄바꿈으로 끝남", "\n"), ("0 바이트로 끝남", "\0")]
            {
                cases.extend([
                    (
                        format!("명령 낱말: {what}"),
                        word(&g, 2, &h(&format!("claude{tail}"))),
                    ),
                    (
                        format!("실제 경로: {what}"),
                        word(&g, 3, &h(&format!("{real}{tail}"))),
                    ),
                    (
                        format!("버전: {what}"),
                        word(&g, 7, &h(&format!("2.1.98{tail}"))),
                    ),
                    (
                        format!("꾸러미: {what}"),
                        word(&n, 8, &h(&format!("demo-pkg{tail}"))),
                    ),
                    (
                        format!("P: {what}"),
                        word(&n, 9, &h(&format!("{prefix}{tail}"))),
                    ),
                    (
                        format!("T: {what}"),
                        word(&n, 10, &h(&format!("2026-12-15T03:04:05Z{tail}"))),
                    ),
                ]);
            }
            cases.extend([
                (
                    "명령 낱말: 가운데의 0 바이트".to_string(),
                    word(&g, 2, &h("cla\0ude")),
                ),
                (
                    "버전: 가운데의 0 바이트".to_string(),
                    word(&g, 7, &h("2.1\0.98")),
                ),
                (
                    "꾸러미: 가운데의 0 바이트".to_string(),
                    word(&n, 8, &h("demo\0-pkg")),
                ),
            ]);
            let text = build_update_script(
                NONCE,
                std::slice::from_ref(&good),
                &Limits::default(),
                &UpdateLimits::default(),
            );
            assert_eq!(text.matches(&g).count(), 1, "{shell}");
            for (what, line) in cases {
                let ran = dev.run_text(shell, &text.replace(&g, &line));
                assert_eq!(
                    (ran.up(1).as_deref(), ran.ended()),
                    (Some("bad"), true),
                    "{shell}: {what}"
                );
            }
            // 손대지 않은 두 줄은 지나간다. 위의 줄들이 떨어진 까닭은 바꾼 낱말 하나뿐이다.
            // 지나간 항목은 그 뒤의 걸음으로 가므로 끝에서 본다.
            for (what, item) in [("claude", good), ("npm", npm)] {
                let ran = dev.run(shell, &[item]);
                assert!(passed(&ran, 1), "{shell}: {what}: {:?}", ran.up(1));
            }
        }
    }

    // 제 글이 정한 것 셋을 붙들어 둡니다. 방법 1의 줄은 낱말이 열셋이 아니면 어긋난 값입니다(방법 2도 같고, 방법 3만 그 뒤에 조각의 이름을 32개까지 더 받습니다). 번호가 숫자가 아닌 줄에는 답하지 않습니다(그 번호를 답에 실을 수 없습니다).
    // 끝 기록의 수는 fq_up이 불린 수이고, 아무것도 시작하지 않은 장비에서는 0입니다.
    #[test]
    fn a_line_with_the_wrong_number_of_words_is_bad_and_every_line_is_counted() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            // 실제 경로가 달라 올리는 데까지 가지 않는 항목이다. 낱말이 맞는 줄은 바뀐 것으로 끝난다.
            let item = UpItem {
                real: b"/demo/other/claude".to_vec(),
                ..dev.item(shell, 1, "claude")
            };
            let g = up_line(&item);
            let numbered = |number: usize| word(&g, 1, &number.to_string());
            let lines = [
                numbered(1),
                // 길이 빠져 낱말이 열둘이다.
                numbered(2).rsplit_once(' ').unwrap().0.to_string(),
                // 낱말이 하나 더 있다.
                format!("{} d", numbered(3)),
                // 번호가 숫자가 아니다.
                word(&g, 1, "4x"),
                // 낱말이 하나도 없다.
                "fq_up".to_string(),
                numbered(6),
            ];
            let text =
                build_update_script(NONCE, &[item], &Limits::default(), &UpdateLimits::default());
            assert_eq!(text.matches(&format!("{g}\n")).count(), 1, "{shell}");
            let all: String = lines.iter().map(|line| format!("{line}\n")).collect();
            let ran = dev.run_text(shell, &text.replace(&format!("{g}\n"), &all));
            // 번호가 숫자가 아닌 줄과 낱말이 없는 줄은 up 줄을 남기지 않는다. 번호를 읽지 못할 줄도 없다.
            assert_eq!(ran.ups().len(), 4, "{shell}");
            assert_eq!(ran.up_numbers(), [1, 2, 3, 6], "{shell}");
            assert_eq!(
                [1, 2, 3, 6].map(|number| ran.up(number)),
                ["changed", "bad", "bad", "changed"].map(|state| Some(state.to_string())),
                "{shell}"
            );
            let last = |ran: &Ran| ran.records().last().cloned();
            assert_eq!(last(&ran).as_deref(), Some("end n=6"), "{shell}");
            assert!(
                ran.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
            // 항목이 없는 글도 끝까지 돈다. 줄이 없으니 0이다.
            let none = dev.run(shell, &[]);
            assert_eq!(
                (none.ups().len(), last(&none).as_deref()),
                (0, Some("end n=0")),
                "{shell}"
            );
            assert!(
                none.stderr.is_empty(),
                "{shell}: {}",
                String::from_utf8_lossy(&none.stderr)
            );
            // 아무것도 시작하지 않은 장비의 끝 기록은 0이다.
            let no_perl = text.replace("command -v perl", "command -v fq-no-such-perl");
            assert_eq!(
                last(&dev.run_text(shell, &no_perl)).as_deref(),
                Some("end n=0"),
                "{shell}"
            );
            assert_eq!(
                last(&dev.run_text_as(shell, &text, "/bin/demo-shell")).as_deref(),
                Some("end n=0"),
                "{shell}"
            );
        }
    }

    #[test]
    fn the_script_writes_only_to_the_state_folder_and_its_two_files() {
        // 세 경로는 함수 밖의 고정 대입이고 글에 한 번씩만 있다.
        for fixed in [
            "FQ_DIR=\"$HOME/.local/state/system-ops\"",
            "FQ_LOCK=\"$FQ_DIR/lock\"",
            "FQ_LOG=\"$FQ_DIR/updates.log\"",
        ] {
            assert_eq!(
                top_lines(UPDATE)
                    .iter()
                    .filter(|line| **line == fixed)
                    .count(),
                1,
                "{fixed}"
            );
            assert_eq!(
                UPDATE
                    .matches(&fixed[..fixed.find('=').unwrap() + 1])
                    .count(),
                1,
                "{fixed}"
            );
        }
        let own = own_text(UPDATE);
        for line in own
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with('#'))
        {
            // 셸이 여는 곳은 서술자, /dev/null, 두 파일뿐이다.
            for target in redirect_targets(line) {
                let descriptor = target == "&-"
                    || (target.len() == 2
                        && target.starts_with('&')
                        && target.as_bytes()[1].is_ascii_digit());
                assert!(
                    descriptor
                        || ["/dev/null", "\"$FQ_LOCK\"", "\"$FQ_LOG\""].contains(&target.as_str()),
                    "{target}: {line}"
                );
            }
            // 파일을 만들거나 옮기거나 지우는 낱말이 없다. 명령 줄의 인자 install은 인자를 다시 짓는 다섯 줄 가운데 세 줄(표의 두 줄과 예외의 한 줄)에만 있다.
            // 나머지 두 줄은 조각의 낱말을 돌리는 줄이다. 다섯 줄의 글은 command_lines_equal_the_install_table이 글자로 못 박는다.
            if !line.contains("set --") {
                for word in words(line) {
                    assert!(
                        ![
                            "rm", "mv", "cp", "tee", "mktemp", "touch", "ln", "dd", "rmdir",
                            "install", "unlink", "rename", "symlink", "sysopen"
                        ]
                        .contains(&word),
                        "{word}: {line}"
                    );
                }
            }
            // mkdir와 chmod가 받는 경로는 상태 폴더와 그 위의 두 폴더뿐이다(그 줄에는 다른 큰따옴표 글을 두지 않는다).
            if words(line)
                .iter()
                .any(|word| *word == "mkdir" || *word == "chmod")
            {
                for (at, piece) in line.split('"').enumerate() {
                    if at % 2 == 1 {
                        assert!(
                            ["$HOME/.local", "$HOME/.local/state", "$FQ_DIR"].contains(&piece),
                            "{piece}: {line}"
                        );
                    } else {
                        assert!(
                            !piece.replace("/dev/null", "").contains('/'),
                            "{piece}: {line}"
                        );
                    }
                }
            }
            // perl이 여는 것은 서술자 9와, 글이 인자로 넘긴 두 파일뿐이다.
            if line.contains("\"$FQ_PERL\"") {
                for (at, _) in line.match_indices("open(") {
                    let call = &line[at..at + line[at..].find(')').unwrap()];
                    let last = call.rsplit(',').next().unwrap().trim();
                    assert!(last == "9" || last.starts_with("$ARGV["), "{call}");
                }
                let args = line.rsplit('\'').next().unwrap();
                for word in args
                    .split_whitespace()
                    .map(|word| word.trim_end_matches([';', ')']))
                    .filter(|word| word.contains('/') || word.contains("$F"))
                {
                    assert!(
                        ["\"$FQ_LOCK\"", "\"$FQ_LOG\"", "2>/dev/null", ">/dev/null"]
                            .contains(&word),
                        "{word}: {line}"
                    );
                }
            }
        }
        // 기록의 두 줄은 fq_up 안에서 바로 쓰고, 끝 줄은 결과(`st=ran`)를 찍기 전에 쓴다.
        let body = &UPDATE[UPDATE.find("\nfq_up() {\n").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        let answer = body.find("st=ran").unwrap();
        assert!(
            body[..answer].matches(">>\"$FQ_LOG\"").count() == 2
                && !body[answer..].contains("FQ_LOG")
        );
    }

    #[test]
    fn the_folder_is_private_and_holds_only_the_two_files() {
        use std::os::unix::fs::PermissionsExt;
        let names = |dir: &Path| {
            let mut all: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            all.sort();
            all
        };
        for shell in shells() {
            for premade in [None, Some(0o755), Some(0o777)] {
                let dev = Dev::with_claude("2.1.97");
                if let Some(mode) = premade {
                    dev.mkdir(STATE[1]);
                    dev.chmod(STATE[1], mode);
                }
                let item = dev.item(shell, 1, "claude");
                let before = names(&dev.root);
                let ran = dev.run(shell, &[item]);
                assert_eq!(
                    (ran.dev(), ran.up(1).as_deref()),
                    (vec!["locked".to_string()], Some("ran")),
                    "{shell}: {premade:?}"
                );
                // 홈에 새로 생긴 것은 이 넷뿐이고(가짜가 만든 것은 files가 뺀다) 셸을 띄운 폴더에는 생긴 것이 없다.
                assert_eq!(dev.files(), STATE, "{shell}: {premade:?}");
                assert_eq!(names(&dev.root), before, "{shell}: {premade:?}");
                let mode = std::fs::metadata(dev.home.join(STATE[1]))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o7777;
                assert_eq!(mode, 0o700, "{shell}: {premade:?}");
            }
        }
    }

    #[test]
    fn a_link_or_an_odd_file_in_place_stops_everything() {
        type Setup = (&'static str, fn(&Dev));
        let cases: [Setup; 8] = [
            (
                "상태 폴더가 다른 폴더를 가리키는 링크",
                |d| {
                    d.mkdir(STATE[0]);
                    std::fs::create_dir(d.root.join("elsewhere")).unwrap();
                    d.link(&d.root.join("elsewhere"), STATE[1]);
                },
            ),
            ("상태 폴더 자리에 보통 파일", |d| {
                d.mkdir(STATE[0]);
                std::fs::write(d.home.join(STATE[1]), "").unwrap();
            }),
            ("~/.local/state 자리에 보통 파일", |d| {
                std::fs::write(d.home.join(STATE[0]), "").unwrap()
            }),
            ("lock이 없는 곳을 가리키는 링크", |d| {
                d.mkdir(STATE[1]);
                d.link(&d.root.join("elsewhere-lock"), STATE[2]);
            }),
            ("updates.log가 없는 곳을 가리키는 링크", |d| {
                d.mkdir(STATE[1]);
                d.link(&d.root.join("elsewhere-log"), STATE[3]);
            }),
            ("updates.log가 있는 파일을 가리키는 링크", |d| {
                d.mkdir(STATE[1]);
                std::fs::write(d.root.join("elsewhere-log"), "keep\n").unwrap();
                d.link(&d.root.join("elsewhere-log"), STATE[3]);
            }),
            ("updates.log 자리에 폴더", |d| d.mkdir(STATE[3])),
            ("lock 자리에 이름 붙은 파이프", |d| {
                d.mkdir(STATE[1]);
                d.mkfifo(STATE[2]);
            }),
        ];
        for shell in shells() {
            for (what, setup) in cases {
                let dev = Dev::with_claude("2.1.97");
                let item = dev.item(shell, 1, "claude");
                setup(&dev);
                let ran = dev.run(shell, &[item]);
                assert_eq!(
                    (ran.dev(), ran.up(1), ran.ended()),
                    (vec!["nostate".to_string()], None, true),
                    "{shell}: {what}"
                );
                assert!(
                    !dev.args().iter().any(|a| a.starts_with("install")),
                    "{shell}: {what}"
                );
                // 링크가 가리키던 곳에는 생기거나 바뀐 것이 없다.
                assert!(!dev.root.join("elsewhere-lock").exists(), "{shell}: {what}");
                assert!(
                    std::fs::read_dir(dev.root.join("elsewhere"))
                        .map_or(true, |mut inside| inside.next().is_none()),
                    "{shell}: {what}"
                );
                assert!(
                    std::fs::read_to_string(dev.root.join("elsewhere-log"))
                        .map_or(true, |text| text == "keep\n"),
                    "{shell}: {what}"
                );
            }
        }
    }

    // HOME이 상대 경로면 아무것도 만들지 않고 nostate와 끝 기록으로 끝납니다. 글은 먼저 홈으로 옮겨 가므로, 상대 경로인 HOME은 그 뒤에 홈 안에서 다시 풀려 홈이 아닌 폴더를 가리킵니다.
    // 그대로 가면 상태 폴더와 두 파일이 그 폴더에 생기고 올리기가 돕니다. 빈 HOME도 /로 시작하지 않는 값이라 글의 같은 줄이 막습니다. 빈 HOME으로는 글을 돌리지 않습니다(글을 돌릴 때 HOME은 늘 임시 폴더입니다).
    // 가짜는 불리면 받은 인자를 임시 뿌리의 파일에 적습니다. 적는 곳이 HOME에 기대지 않아, 상대 경로인 HOME으로 불려도 남습니다.
    // 명령 낱말은 절대 경로로 적습니다. 다시 풀린 HOME에는 .profile이 없어, 이름만 적으면 가짜를 찾을 PATH가 없습니다.
    // 두 셸에서 본 것을 모아 끝에서 한 번에 견줍니다. 어긋나면 두 셸에서 본 것이 함께 보입니다.
    #[test]
    fn a_relative_home_makes_nothing_and_stops_everything() {
        // 꼴마다: HOME에 주는 값, 셸을 띄우는 폴더(임시 뿌리에서 본 길), 미리 만드는 폴더(홈에서 본 길).
        // 첫째는 홈의 아래 폴더에서 띄운 `..`이다. 홈으로 옮긴 뒤에는 홈의 윗폴더(임시 뿌리)를 가리킨다.
        // 둘째는 홈의 윗폴더에서 띄운 `home`이다. 홈으로 옮긴 뒤에는 홈 안의 home을 가리킨다. 그 폴더가 없으면 만들 곳이 없어 어차피 nostate이므로, 미리 두어 만들 수 있는 꼴로 본다.
        let shapes = [("..", "home/sub", "sub"), ("home", "", "home")];
        let mut seen = Vec::new();
        for shell in shells() {
            for (home, dir, premade) in shapes {
                let dev = Dev::new();
                dev.mkdir(premade);
                let called = dev.root.join("fq-called");
                let real = dev.fake(
                    ".local/share/claude/versions/x",
                    &format!(
                        "printf '%s\\n' \"$*\" >>'{}'\ncase $1 in\n--version) echo 1.0.0 ;;\nesac",
                        called.display()
                    ),
                );
                dev.link(&real, ".local/bin/claude");
                let command = dev.home.join(".local/bin/claude");
                let item = UpItem {
                    name: "claude".into(),
                    ..dev.item(shell, 1, command.to_str().unwrap())
                };
                let text = build_update_script(
                    NONCE,
                    &[item],
                    &Limits::default(),
                    &UpdateLimits::default(),
                );
                let before = all_under(&dev.root);
                let seat = Seat {
                    home: home.into(),
                    dir: dev.root.join(dir),
                    umask: None,
                };
                let ran = feed_at(&seat, shell, text.as_bytes(), "/bin/sh", BASE_PATH);
                let made: Vec<String> = all_under(&dev.root)
                    .into_iter()
                    .filter(|path| !before.contains(path))
                    .collect();
                let calls: Vec<String> = std::fs::read_to_string(&called)
                    .unwrap()
                    .lines()
                    .map(str::to_string)
                    .collect();
                // 차례로: 셸, HOME, dev 줄, 마지막 기록, 항목의 답, 가짜가 받은 인자(항목을 읽을 때의 한 번뿐이다), 임시 뿌리 아래에 새로 생긴 경로.
                seen.push((
                    shell,
                    home,
                    ran.dev(),
                    ran.records().last().cloned(),
                    ran.up(1),
                    calls,
                    made,
                ));
            }
        }
        let want: Vec<_> = shells()
            .into_iter()
            .flat_map(|shell| {
                shapes.map(|(home, _, _)| {
                    (
                        shell,
                        home,
                        vec!["nostate".to_string()],
                        Some("end n=0".to_string()),
                        None,
                        vec!["--version".to_string()],
                        Vec::new(),
                    )
                })
            })
            .collect();
        assert_eq!(seen, want);
    }

    #[test]
    fn log_lines_have_exactly_these_columns() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            let item = UpItem {
                name: "demo name".into(),
                route: 'a',
                ..dev.item(shell, 7, "claude")
            };
            let before = epoch_now();
            let ran = dev.run(shell, &[item]);
            let after = epoch_now();
            assert_eq!(ran.field(7, "code").as_deref(), Some("0"), "{shell}");
            let raw = std::fs::read_to_string(dev.home.join(STATE[3])).unwrap();
            assert!(
                raw.ends_with('\n') && !raw.contains('\r') && !raw.contains("  "),
                "{shell}: {raw:?}"
            );
            let log = dev.log();
            assert_eq!(log.len(), 2, "{shell}: {log:?}");
            // 넷째 칸(때)만 빼고 글자 그대로 견준다.
            let rest = |line: &str| {
                line.split(' ')
                    .enumerate()
                    .filter(|(at, _)| *at != 3)
                    .map(|(_, word)| word)
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            assert_eq!(
                rest(&log[0]),
                format!(
                    "u1 s {NONCE}-7 a p {} {} {}",
                    hex_of("demo name"),
                    hex_of("2.1.97"),
                    hex_of("2.1.98")
                ),
                "{shell}"
            );
            assert_eq!(
                rest(&log[1]),
                format!("u1 e {NONCE}-7 0 {}", hex_of("2.1.98 (Claude Code)")),
                "{shell}"
            );
            for line in &log {
                let at: u64 = line.split(' ').nth(3).unwrap().parse().unwrap();
                assert!((before..=after).contains(&at), "{shell}: {line}");
            }
            // 끝 줄의 종료 코드와 올린 뒤 첫 줄: 실패는 그 수, 시간 초과는 t, 읽지 못했으면 -
            let same = hex_of("2.1.97 (Claude Code)");
            for (knob, upgrade, code, line) in [
                ("fq-fail", 300, "7", same.as_str()),
                ("fq-sleep", 2, "t", same.as_str()),
                ("fq-break", 300, "0", "-"),
            ] {
                let dev = Dev::with_claude("2.1.97");
                dev.knob(knob);
                dev.run_with(
                    shell,
                    &[dev.item(shell, 1, "claude")],
                    &UpdateLimits {
                        upgrade,
                        grace: 1,
                        ..UpdateLimits::default()
                    },
                );
                let log = dev.log();
                let e: Vec<&str> = log[1].split(' ').collect();
                assert_eq!(
                    (log.len(), e.len(), e[4], e[5]),
                    (2, 6, code, line),
                    "{shell}: {knob}"
                );
            }
        }
    }

    #[test]
    fn the_start_line_is_there_before_the_command_runs() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            dev.knob("fq-peek");
            dev.run(shell, &[dev.item(shell, 1, "claude")]);
            let seen = dev.lines("fq-log-at-install");
            assert!(
                seen.len() == 1 && seen[0].starts_with(&format!("u1 s {NONCE}-1 ")),
                "{shell}: {seen:?}"
            );
            assert_eq!(dev.log().len(), 2, "{shell}");
        }
    }

    #[test]
    fn refused_items_write_nothing() {
        for shell in shells() {
            let dev = Dev::fakes_only();
            dev.claude("2.1.97");
            let good = dev.item(shell, 1, "claude");
            let (pkg, prefix) = dev.npm_item(shell, 4, "demo-pkg", "1.0.0", "1.0.1");
            std::fs::remove_file(prefix.join("bin/npm")).unwrap();
            std::fs::remove_file(dev.bin.join("npm")).unwrap();
            let items = [
                UpItem {
                    version: "2.1".into(),
                    ..good.clone()
                },
                UpItem {
                    number: 2,
                    real: b"/demo/other".to_vec(),
                    ..good.clone()
                },
                UpItem {
                    number: 3,
                    stdout: b"other\n".to_vec(),
                    ..good
                },
                pkg,
            ];
            let ran = dev.run(shell, &items);
            assert_eq!(
                [1, 2, 3, 4].map(|number| ran.up(number).unwrap()),
                ["bad", "changed", "changed", "nonpm"],
                "{shell}"
            );
            assert!(
                dev.log().is_empty() && ran.ended(),
                "{shell}: {:?}",
                dev.log()
            );
        }
    }

    #[test]
    fn a_name_too_long_for_one_line_is_not_upgraded() {
        for shell in shells() {
            // 시작 줄의 길이는 82 + 이름의 16진 길이다(epoch가 열 자리일 때). 이름이 215바이트면 줄바꿈까지 512바이트로 꼭 맞고 216바이트면 넘는다.
            for (len, want) in [(215, "ran"), (216, "nolog")] {
                let dev = Dev::with_claude("2.1.97");
                // 이름이 긴 항목 뒤에 보통 항목을 하나 둔다.
                let (pkg, _) = dev.npm_item(shell, 2, "demo-pkg", "1.0.0", "1.0.1");
                let ran = dev.run(
                    shell,
                    &[
                        UpItem {
                            name: "n".repeat(len),
                            ..dev.item(shell, 1, "claude")
                        },
                        pkg,
                    ],
                );
                assert_eq!(ran.up(1).as_deref(), Some(want), "{shell}: {len}");
                let raw = std::fs::read(dev.home.join(STATE[3])).unwrap_or_default();
                let log = dev.log();
                // 이름이 긴 항목이 기록에 남긴 줄의 수다. 꼭 맞으면 시작 줄과 끝 줄, 넘치면 없다.
                let own = log
                    .iter()
                    .filter(|line| line.contains(&format!(" {NONCE}-1 ")))
                    .count();
                if want == "ran" {
                    assert_eq!(
                        (raw.iter().position(|&b| b == b'\n'), own),
                        (Some(LOG_LINE_MAX - 1), 2),
                        "{shell}"
                    );
                } else {
                    assert!(
                        own == 0 && !dev.args().iter().any(|a| a.starts_with("install")),
                        "{shell}: {log:?}"
                    );
                }
                // 뒤의 보통 항목은 두 꼴 모두에서 올라가고, 제 시작 줄과 끝 줄이 기록의 마지막 두 줄이다.
                // 줄이 길어서 쓰지 않은 것은 쓰기의 실패가 아니라서, 이 실행의 남은 항목을 막지 않는다.
                assert_eq!(
                    (ran.up(2).as_deref(), ran.field(2, "code").as_deref()),
                    (Some("ran"), Some("0")),
                    "{shell}: {len}"
                );
                assert_eq!(log.len(), own + 2, "{shell}: {len}: {log:?}");
                assert!(
                    log[own].starts_with(&format!("u1 s {NONCE}-2 "))
                        && log[own].ends_with(&format!(
                            " d p {} {} {}",
                            hex_of("demo-pkg"),
                            hex_of("1.0.0"),
                            hex_of("1.0.1")
                        ))
                        && log[own + 1].starts_with(&format!("u1 e {NONCE}-2 "))
                        && log[own + 1].ends_with(&format!(" 0 {}", hex_of("1.0.1"))),
                    "{shell}: {len}: {log:?}"
                );
            }
        }
    }

    #[test]
    fn a_log_that_cannot_be_appended_stops_the_item() {
        for shell in shells() {
            let dev = Dev::new();
            if dev.is_root() {
                eprintln!("루트는 권한에 막히지 않아 이 시험을 건너뜁니다");
                return;
            }
            dev.claude("2.1.97");
            dev.write_log(&[]);
            dev.chmod(STATE[3], 0o400);
            let ran = dev.run(shell, &[dev.item(shell, 1, "claude")]);
            assert_eq!(
                (ran.dev(), ran.up(1).as_deref(), ran.ended()),
                (vec!["locked".to_string()], Some("nolog"), true),
                "{shell}"
            );
            assert!(
                !dev.args().iter().any(|a| a.starts_with("install")),
                "{shell}"
            );
            // 잠금 파일을 열 수 없으면 글이 그 자리에서 죽지 않고 nostate와 끝 기록으로 끝난다.
            let dev = Dev::with_claude("2.1.97");
            dev.write_log(&[]);
            std::fs::write(dev.home.join(STATE[2]), "").unwrap();
            dev.chmod(STATE[2], 0o000);
            let ran = dev.run(shell, &[dev.item(shell, 1, "claude")]);
            assert_eq!(
                (ran.dev(), ran.up(1), ran.ended()),
                (vec!["nostate".to_string()], None, true),
                "{shell}"
            );
        }
    }

    // 소유자의 쓰기를 지우는 umask(0222)에서는 글이 새로 만드는 잠금 파일이 쓸 수 없는 파일(0444)이 됩니다. 만들면서 여는 것은 되고, 그렇게 생긴 파일을 다시 여는 것은 되지 않습니다.
    // 그 다시 열기에서 글이 죽으면 답에 dev도 end도 없어, 아무것도 돌지 않았는데 이 맥이 항목마다 결과를 모름으로 알립니다. 죽지 않고 nostate와 끝 기록으로 끝나야 합니다.
    // 상태 폴더의 윗폴더는 쓸 수 있는 꼴로 미리 둡니다. 그 umask로 글이 새로 만든 윗폴더에는 상태 폴더를 만들 수 없어 이 자리까지 오지 않습니다.
    // 두 셸에서 본 것을 모아 끝에서 한 번에 견줍니다. 어긋나면 두 셸에서 본 것이 함께 보입니다.
    #[test]
    fn a_umask_that_leaves_the_new_lock_read_only_stops_everything() {
        let mut seen = Vec::new();
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            if dev.is_root() {
                eprintln!("루트는 권한에 막히지 않아 이 시험을 건너뜁니다");
                return;
            }
            dev.mkdir(STATE[0]);
            let text = build_update_script(
                NONCE,
                &[dev.item(shell, 1, "claude")],
                &Limits::default(),
                &UpdateLimits::default(),
            );
            let seat = Seat {
                umask: Some("0222"),
                ..Seat::of(&dev)
            };
            let ran = feed_at(&seat, shell, text.as_bytes(), "/bin/sh", BASE_PATH);
            // 차례로: 셸, dev 줄, 마지막 기록, 항목의 답, 가짜가 받은 인자(항목을 읽을 때의 한 번뿐이다), 기록 파일이 있는가, 표준 오류.
            seen.push((
                shell,
                ran.dev(),
                ran.records().last().cloned(),
                ran.up(1),
                dev.args(),
                dev.home.join(STATE[3]).symlink_metadata().is_ok(),
                String::from_utf8_lossy(&ran.stderr).into_owned(),
            ));
        }
        let want: Vec<_> = shells()
            .into_iter()
            .map(|shell| {
                (
                    shell,
                    vec!["nostate".to_string()],
                    Some("end n=0".to_string()),
                    None,
                    vec!["--version".to_string()],
                    false,
                    String::new(),
                )
            })
            .collect();
        assert_eq!(seen, want);
    }

    #[test]
    fn a_log_over_the_bound_is_cut_at_the_front() {
        for shell in shells() {
            // 200줄은 넘은 것이 아니다. 201줄이면 끝의 100줄(101번째부터)에서 첫 시작 줄(102번째)부터 남는다.
            for (count, kept_from) in [(200, 0), (201, 102), (350, 250)] {
                let dev = Dev::with_claude("2.1.97");
                let old = old_lines(count);
                dev.write_log(&old);
                let ran = dev.run(shell, &[dev.item(shell, 1, "claude")]);
                assert_eq!(ran.up(1).as_deref(), Some("ran"), "{shell}: {count}");
                let (log, kept) = (dev.log(), &old[kept_from..]);
                assert_eq!(log.len(), kept.len() + 2, "{shell}: {count}");
                assert_eq!(&log[..kept.len()], kept, "{shell}: {count}");
                assert!(
                    log[kept.len()].starts_with(&format!("u1 s {NONCE}-1 "))
                        && log[kept.len() + 1].starts_with(&format!("u1 e {NONCE}-1 ")),
                    "{shell}: {count}"
                );
                assert_eq!(dev.files(), STATE, "{shell}: {count}"); // 임시 파일이 남지 않는다
            }
        }
    }

    #[test]
    fn a_huge_foreign_log_is_cut_by_size() {
        for shell in shells() {
            // 줄바꿈이 없는 1 MiB: 크기로 걸리고, 남길 시작 줄이 없어 비운 뒤 이번의 두 줄만 남는다.
            let dev = Dev::with_claude("2.1.97");
            dev.write_log(&[]);
            std::fs::write(dev.home.join(STATE[3]), vec![b'z'; 1 << 20]).unwrap();
            let ran = dev.run(shell, &[dev.item(shell, 1, "claude")]);
            let log = dev.log();
            assert_eq!(
                (ran.up(1).as_deref(), log.len()),
                (Some("ran"), 2),
                "{shell}"
            );
            assert!(
                log[0].starts_with("u1 s ") && log[1].starts_with("u1 e "),
                "{shell}: {log:?}"
            );
            // 맞는 줄 5000개(줄 수와 크기를 모두 넘는다): 끝의 100줄이 남는다.
            let dev = Dev::with_claude("2.1.97");
            let old = old_lines(5000);
            dev.write_log(&old);
            dev.run(shell, &[dev.item(shell, 1, "claude")]);
            let log = dev.log();
            assert_eq!((log.len(), &log[..100]), (102, &old[4900..]), "{shell}");
        }
    }

    #[test]
    fn a_second_run_is_busy_while_the_first_holds_the_lock() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            dev.knob("fq-hold");
            let item = dev.item(shell, 1, "claude");
            let first = dev.start(shell, std::slice::from_ref(&item));
            dev.wait_for("fq-started");
            let second = dev.run(shell, &[item]);
            assert_eq!(
                (second.dev(), second.up(1), second.ended()),
                (vec!["busy".to_string()], None, true),
                "{shell}"
            );
            assert_eq!(dev.log().len(), 1, "{shell}"); // 첫 실행의 시작 줄뿐
            dev.release("fq-hold");
            let first = first.finish();
            assert_eq!(
                (first.up(1).as_deref(), first.field(1, "code").as_deref()),
                (Some("ran"), Some("0")),
                "{shell}"
            );
            assert!(dev.lock_is_free() && dev.log().len() == 2, "{shell}");
        }
    }

    #[test]
    fn killing_the_script_keeps_the_lock_while_the_command_runs() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            dev.knob("fq-hold");
            let item = dev.item(shell, 1, "claude");
            let mut first = dev.start(shell, std::slice::from_ref(&item));
            dev.wait_for("fq-started");
            let rest = first.helpers();
            first.signal("KILL");
            first.wait_exit();
            // 글은 죽었지만 시간 제한 장치가 잠금을 쥐고 있고 명령은 그대로 돈다.
            assert!(!dev.lock_is_free(), "{shell}");
            // 글의 하위 셸과 출력을 읽는 쪽도 잠금의 서술자를 쥐고 있어, 위의 줄만으로는 누가 쥐고 있는지를 가리지 못한다.
            // 그것들까지 끝내 시간 제한 장치와 명령만 남겨도 잠금은 그대로다. 시간 제한 장치가 쥐지 않는 서술자(3이나 4)에 잠금을 걸면 여기서 풀린다.
            end_all(&rest);
            assert!(!dev.lock_is_free(), "{shell}");
            assert_eq!(dev.run(shell, &[item]).dev(), ["busy"], "{shell}");
            dev.release("fq-hold");
            dev.wait_until(|| dev.lock_is_free());
            // 명령은 끝까지 갔고, 끝 줄을 쓸 글이 없어 기록에는 시작 줄만 남는다(셋째 계획이 "끝을 모름"으로 읽는 꼴).
            assert!(
                dev.home
                    .join(".local/share/claude/versions/2.1.98")
                    .exists(),
                "{shell}"
            );
            assert_eq!(dev.log().len(), 1, "{shell}");
        }
    }

    #[test]
    fn a_daemon_left_by_the_program_does_not_hold_the_lock() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            dev.knob("fq-daemon");
            let ran = dev.run(shell, &[dev.item(shell, 1, "claude")]);
            assert_eq!(
                (ran.up(1).as_deref(), ran.field(1, "code").as_deref()),
                (Some("ran"), Some("0")),
                "{shell}"
            );
            let pid = dev.pid("fq-daemon-pid");
            assert!(Dev::alive(pid) && dev.lock_is_free(), "{shell}"); // 데몬은 살아 있고 잠금은 풀려 있다
            Dev::kill(pid);
        }
    }

    #[test]
    fn a_lock_that_does_not_hold_stops_everything() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            let text = build_update_script(
                NONCE,
                &[dev.item(shell, 1, "claude")],
                &Limits::default(),
                &UpdateLimits::default(),
            );
            // 듣지 않는 잠금을 흉내 낸다: 거는 쪽(글에서 먼저 나오는 것)이 아무것도 걸지 않고 성공을 답하게 바꾼다(이 시험만 하는 바꿈).
            assert_eq!(text.matches("LOCK_EX | LOCK_NB").count(), 2);
            let ran = dev.run_text(shell, &text.replacen("LOCK_EX | LOCK_NB", "LOCK_UN", 1));
            assert_eq!(
                (ran.dev(), ran.up(1), ran.ended()),
                (vec!["nolock".to_string()], None, true),
                "{shell}"
            );
            assert!(
                dev.log().is_empty() && !dev.args().iter().any(|a| a.starts_with("install")),
                "{shell}"
            );
        }
    }

    #[test]
    fn when_the_reader_goes_away_the_end_line_is_written_and_the_lock_is_freed() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            dev.knob("fq-hold");
            let (pkg, _) = dev.npm_item(shell, 2, "demo-pkg", "1.0.0", "1.0.1");
            let mut run = dev.start(shell, &[dev.item(shell, 1, "claude"), pkg]);
            dev.wait_for("fq-started");
            run.close_reader();
            dev.release("fq-hold");
            run.wait_exit();
            // 돌던 항목은 끝 줄까지 썼고, 읽는 쪽이 없어진 것을 안 뒤의 항목은 시작하지 않았다.
            let log = dev.log();
            assert_eq!(log.len(), 2, "{shell}: {log:?}");
            assert!(
                log[1].starts_with(&format!("u1 e {NONCE}-1 "))
                    && log[1].ends_with(&format!(" 0 {}", hex_of("2.1.98 (Claude Code)"))),
                "{shell}: {log:?}"
            );
            assert!(
                dev.lines("fq-npm-args").is_empty() && dev.lock_is_free(),
                "{shell}"
            );
        }
    }

    #[test]
    fn a_signal_lets_the_running_item_finish_and_starts_no_more() {
        for shell in shells() {
            for signal in ["HUP", "INT", "QUIT", "TERM", "PIPE"] {
                let dev = Dev::with_claude("2.1.97");
                dev.knob("fq-hold");
                let (pkg, _) = dev.npm_item(shell, 2, "demo-pkg", "1.0.0", "1.0.1");
                let run = dev.start(shell, &[dev.item(shell, 1, "claude"), pkg]);
                dev.wait_for("fq-started");
                run.signal(signal);
                dev.release("fq-hold");
                let ran = run.finish();
                // 돌던 항목은 끝까지 가고 답도 온다. 남은 항목은 up 줄 없이 시작하지 않는다. 끝 기록은 찍힌다.
                assert_eq!(
                    (
                        ran.up(1).as_deref(),
                        ran.field(1, "code").as_deref(),
                        ran.up(2),
                        ran.ended()
                    ),
                    (Some("ran"), Some("0"), None, true),
                    "{shell} {signal}"
                );
                assert!(
                    dev.log().len() == 2
                        && dev.lines("fq-npm-args").is_empty()
                        && dev.lock_is_free(),
                    "{shell} {signal}"
                );
            }
        }
    }

    #[test]
    fn the_command_gets_default_dispositions() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            dev.knob("fq-sig");
            dev.start(shell, &[dev.item(shell, 1, "claude")]).finish();
            assert_eq!(
                dev.lines("fq-sig-out"),
                ["HUP=DEFAULT INT=DEFAULT QUIT=DEFAULT TERM=DEFAULT PIPE=DEFAULT"],
                "{shell}"
            );
        }
    }

    #[test]
    fn a_cut_script_runs_all_or_nothing() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            let text = build_update_script(
                NONCE,
                &[dev.item(shell, 1, "claude")],
                &Limits::default(),
                &UpdateLimits::default(),
            );
            let len = text.len();
            let (mut all, mut nothing) = (0, 0);
            for cut in (0..len).step_by(331).chain(len - 40..=len) {
                dev.again("2.1.97");
                let ran = dev.run_bytes(shell, &text.as_bytes()[..cut]);
                let out = String::from_utf8_lossy(&ran.stdout);
                if out.contains(&format!("FQ1 {NONCE} ")) {
                    // 하나라도 찍혔으면 끝까지 간 것이다: 올렸고, 두 줄을 썼고, 끝 기록이 있다.
                    assert!(
                        ran.up(1).as_deref() == Some("ran") && ran.ended() && dev.log().len() == 2,
                        "{shell} {cut}: {out}"
                    );
                    // 도는 것은 묶음을 닫는 `}`가 온 때뿐이다(그 뒤에 남는 것은 줄바꿈 1바이트).
                    assert!(cut + 1 >= len, "{shell} {cut}: 닫는 줄이 오기 전에 돌았다");
                    all += 1;
                } else {
                    // 아무것도 찍히지 않았으면 아무것도 돌지 않았다: 가짜는 불리지 않았고 홈에 생긴 것이 없다.
                    assert!(
                        dev.args().is_empty() && dev.files().is_empty(),
                        "{shell} {cut}: {out}"
                    );
                    assert!(cut + 1 < len, "{shell} {cut}: 닫는 줄이 왔는데 돌지 않았다");
                    nothing += 1;
                }
            }
            assert!(
                all > 0 && nothing > 0,
                "{shell}: all {all}, nothing {nothing}"
            );
        }
    }

    // 손으로 깨 보다 찾은 것입니다. 전 버전은 기록의 시작 줄의 칸입니다. 빈 값으로 오면 칸 하나가 빈 줄(공백 둘)이 되어 줄의 꼴이 깨진 채로 올리게 됩니다.
    // 기록 이름과 같이 빈 전 버전도 값이 어긋난 것으로 보고 시작하지 않습니다. 이 맥은 깔린 버전을 늘 보냅니다.
    #[test]
    fn an_item_without_an_old_version_is_bad_and_writes_nothing() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            let ran = dev.run(
                shell,
                &[UpItem {
                    from: String::new(),
                    ..dev.item(shell, 1, "claude")
                }],
            );
            assert_eq!(
                (ran.dev(), ran.up(1).as_deref(), ran.ended()),
                (vec!["locked".to_string()], Some("bad"), true),
                "{shell}"
            );
            assert!(
                dev.log().is_empty() && !dev.args().iter().any(|a| a.starts_with("install")),
                "{shell}: {:?}",
                dev.log()
            );
        }
    }

    // 만들면서 더한 것입니다. 기록 줄의 때 칸은 장비의 시계가 답한 글입니다. 수가 아닌 답이 그대로 줄에 들어가면 칸이 깨집니다(빈 답은 공백 둘, 여러 낱말이나 여러 줄은 칸과 줄이 늘어남).
    // 시작 줄의 때가 수가 아니면 장비 하나의 윗값 걸음과 같이 그 항목을 시작하지 않고(late), 끝 줄의 때가 수가 아니면 끝 줄만 쓰지 않고 결과는 찍습니다.
    #[test]
    fn a_clock_answer_that_is_not_a_number_never_reaches_the_log() {
        // 불린 수를 세어, fq-clock-<몇 번째>가 있으면 그 글을, 없으면 1000을 찍는 가짜 시계다. 셋째 읽기가 시작 줄의 때, 넷째 읽기가 끝 줄의 때다.
        const CLOCK: &str = "n=0\n[ -f \"$HOME/fq-clock-n\" ] && read -r n <\"$HOME/fq-clock-n\"\nn=$((n + 1))\nprintf '%s\\n' \"$n\" >\"$HOME/fq-clock-n\"\nif [ -f \"$HOME/fq-clock-$n\" ]; then cat \"$HOME/fq-clock-$n\"; else echo 1000; fi";
        for shell in shells() {
            for odd in ["", "08", "1000 2000", "1000\nFQ1 x", "-5"] {
                for call in [3, 4] {
                    let dev = Dev::with_claude("2.1.97");
                    let clock = dev.fake("fq-clock", CLOCK);
                    std::fs::write(dev.home.join(format!("fq-clock-{call}")), odd).unwrap();
                    let text = with_clock(
                        &build_update_script(
                            NONCE,
                            &[dev.item(shell, 1, "claude")],
                            &Limits::default(),
                            &UpdateLimits::default(),
                        ),
                        &clock,
                    );
                    let ran = dev.run_text(shell, &text);
                    let installed = dev.args().iter().any(|a| a.starts_with("install"));
                    let log = dev.log();
                    // 수가 아닌 답은 바로 그 읽기에 갔다: 시작 줄에서 멈춘 돌림은 세 번, 끝까지 간 돌림은 네 번 읽는다.
                    assert_eq!(
                        dev.lines("fq-clock-n"),
                        [call.to_string()],
                        "{shell}: {odd:?} {call}"
                    );
                    if call == 3 {
                        assert_eq!(
                            (ran.up(1).as_deref(), ran.ended(), installed),
                            (Some("late"), true, false),
                            "{shell}: {odd:?}"
                        );
                        assert!(log.is_empty(), "{shell}: {odd:?}: {log:?}");
                    } else {
                        assert_eq!(
                            (
                                ran.up(1).as_deref(),
                                ran.field(1, "code").as_deref(),
                                ran.ended(),
                                installed
                            ),
                            (Some("ran"), Some("0"), true, true),
                            "{shell}: {odd:?}"
                        );
                        assert_eq!(log.len(), 1, "{shell}: {odd:?}: {log:?}");
                        assert!(
                            log[0].starts_with(&format!("u1 s {NONCE}-1 1000 d p ")),
                            "{shell}: {odd:?}: {log:?}"
                        );
                    }
                }
            }
            // 시작 줄의 때를 읽지 못해 돌아간 항목 뒤에 보통 항목을 하나 둔다. 뒤의 항목은 올라가고, 기록에는 그 항목의 시작 줄과 끝 줄만 있다.
            // 시계의 답이 수가 아니어서 쓰지 않은 것은 쓰기의 실패가 아니라서, 이 실행의 남은 항목을 막지 않는다.
            let dev = Dev::with_claude("2.1.97");
            let clock = dev.fake("fq-clock", CLOCK);
            std::fs::write(dev.home.join("fq-clock-3"), "").unwrap();
            let (pkg, _) = dev.npm_item(shell, 2, "demo-pkg", "1.0.0", "1.0.1");
            let text = with_clock(
                &build_update_script(
                    NONCE,
                    &[dev.item(shell, 1, "claude"), pkg],
                    &Limits::default(),
                    &UpdateLimits::default(),
                ),
                &clock,
            );
            let ran = dev.run_text(shell, &text);
            assert_eq!(
                (ran.up(1).as_deref(), ran.up(2).as_deref(), ran.ended()),
                (Some("late"), Some("ran"), true),
                "{shell}"
            );
            // 첫 항목이 셋째 읽기에서 멈췄고, 둘째 항목이 세 번(윗값, 시작 줄, 끝 줄) 더 읽었다.
            assert_eq!(dev.lines("fq-clock-n"), ["6"], "{shell}");
            assert_eq!(
                dev.log(),
                [
                    format!(
                        "u1 s {NONCE}-2 1000 d p {} {} {}",
                        hex_of("demo-pkg"),
                        hex_of("1.0.0"),
                        hex_of("1.0.1")
                    ),
                    format!("u1 e {NONCE}-2 1000 0 {}", hex_of("1.0.1")),
                ],
                "{shell}"
            );
        }
    }

    // 만들면서 더한 것입니다. 끝 줄도 시작 줄과 같은 윗값을 지킵니다. 번호가 아주 길고 올린 뒤 첫 줄이 100바이트를 채우면, 시작 줄은 윗값 안인데 끝 줄은 넘습니다.
    // 그런 끝 줄은 쓰지 않고 결과는 찍습니다. 이 맥은 그렇게 긴 번호를 보내지 않으므로 지은 글의 번호를 바꿔 넣습니다(이 시험만 하는 바꿈).
    #[test]
    fn an_end_line_over_the_line_bound_is_not_written() {
        let big = "7".repeat(350);
        for shell in shells() {
            for (after, lines) in [
                ("echo 9.9.9".to_string(), 2),
                (
                    format!("printf '%s\\n' {}", "y".repeat(LOG_AFTER_MAX + 50)),
                    1,
                ),
            ] {
                let dev = Dev::new();
                let body = format!(
                    "case $1 in\n--version) if [ -e \"$HOME/fq-done\" ]; then {after}; else echo 1.0.0; fi ;;\ninstall) : >\"$HOME/fq-done\" ;;\nesac"
                );
                let real = dev.fake(".local/share/claude/versions/x", &body);
                dev.link(&real, ".local/bin/claude");
                let text = build_update_script(
                    NONCE,
                    &[dev.item(shell, 1, "claude")],
                    &Limits::default(),
                    &UpdateLimits::default(),
                );
                assert_eq!(text.matches("\nfq_up 1 x").count(), 1);
                let ran = dev.run_text(
                    shell,
                    &text.replace("\nfq_up 1 x", &format!("\nfq_up {big} x")),
                );
                let out = String::from_utf8_lossy(&ran.stdout);
                assert!(
                    out.contains(&format!("\nFQ1 {NONCE} up i={big} st=ran code=0 "))
                        && ran.ended(),
                    "{shell}: {lines}: {out}"
                );
                let raw = std::fs::read(dev.home.join(STATE[3])).unwrap();
                let log: Vec<&[u8]> = raw.split_inclusive(|&b| b == b'\n').collect();
                assert_eq!(log.len(), lines, "{shell}");
                assert!(
                    log.iter()
                        .all(|line| line.len() <= LOG_LINE_MAX && line.ends_with(b"\n")),
                    "{shell}: {lines}"
                );
                assert!(
                    log[0].starts_with(format!("u1 s {NONCE}-{big} ").as_bytes())
                        && (lines == 1
                            || log[1].starts_with(format!("u1 e {NONCE}-{big} ").as_bytes())),
                    "{shell}: {lines}"
                );
            }
        }
    }

    // 만들면서 더한 것입니다. 끝 기록의 수는 fq_up이 불린 수입니다(위의 a_line_with_the_wrong_number_of_words_is_bad_and_every_line_is_counted가 붙든 것).
    // 신호를 받은 뒤에 시작하지 않은 항목도 불리기는 했으므로 그 수에 듭니다. 멈추는 줄을 세는 줄보다 앞에 두기만 하면 그 항목이 수에서 빠집니다.
    #[test]
    fn an_item_not_started_after_a_signal_is_still_counted_in_the_end_record() {
        for shell in shells() {
            let dev = Dev::with_claude("2.1.97");
            dev.knob("fq-hold");
            let (pkg, _) = dev.npm_item(shell, 2, "demo-pkg", "1.0.0", "1.0.1");
            let run = dev.start(shell, &[dev.item(shell, 1, "claude"), pkg]);
            dev.wait_for("fq-started");
            run.signal("TERM");
            dev.release("fq-hold");
            let ran = run.finish();
            assert_eq!(
                (ran.up(1).as_deref(), ran.up(2)),
                (Some("ran"), None),
                "{shell}"
            );
            assert_eq!(
                ran.records().last().cloned().as_deref(),
                Some("end n=2"),
                "{shell}"
            );
        }
    }

    // 검토가 찾은 것입니다. 기록 파일의 끝 바이트가 줄바꿈이 아니면(붙여 쓰기가 줄 가운데에서 끊겼거나 손으로 고친 파일), 이번 실행의 시작 줄이 파일의 마지막 줄 뒤에 붙어 한 줄이 됩니다.
    // 그 줄은 기록의 꼴이 아니어서 읽는 쪽이 버리고, 이번 올리기는 시작 줄 없이 짝 없는 끝 줄만 남습니다. 앞을 자르는 때에도 남긴 것의 끝에 그 마지막 줄이 그대로 있어 같습니다.
    // 잠금을 잡은 직후의 걸음이 끝에 줄바꿈 하나를 채워, 파일의 마지막 줄도 이번의 두 줄도 제 줄로 남게 합니다. 끝이 줄바꿈인 파일과 빈 파일에는 아무것도 더하지 않습니다.
    #[test]
    fn a_log_that_ends_inside_a_line_gets_a_line_break_first() {
        let cut_start = "u1 s 00000000000000000000000000000000-7 17000".to_string();
        let old = old_lines(5000);
        // 꼴마다: 이름, 처음의 파일 글, 이번 실행의 두 줄 앞에 제 줄로 남아야 할 줄들.
        // 앞의 둘은 견주는 꼴이다: 빈 파일과 끝이 줄바꿈인 파일에는 아무것도 더하지 않는다(빈 줄이 생기지 않는다). 나머지는 끝이 줄바꿈이 아니다.
        // 200줄은 넘은 것이 아니라 자르지 않는다. 201줄은 줄 수로, 5000줄은 크기로도 넘어 앞을 자른다.
        // 자른 뒤에 남는 줄은 a_log_over_the_bound_is_cut_at_the_front와 a_huge_foreign_log_is_cut_by_size가 보는 것과 같다.
        let shapes: [(&str, String, &[String]); 6] = [
            ("빈 파일", String::new(), &[]),
            (
                "온전한 두 줄(끝이 줄바꿈)",
                format!("{}\n{}\n", old[0], old[1]),
                &old[..2],
            ),
            (
                "끊긴 시작 줄 하나",
                cut_start.clone(),
                std::slice::from_ref(&cut_start),
            ),
            (
                "200줄에서 마지막 줄바꿈만 없음",
                old[..200].join("\n"),
                &old[..200],
            ),
            (
                "201줄에서 마지막 줄바꿈만 없음",
                old[..201].join("\n"),
                &old[102..201],
            ),
            (
                "5000줄에서 마지막 줄바꿈만 없음",
                old.join("\n"),
                &old[4900..],
            ),
        ];
        for shell in shells() {
            for (what, before, kept) in &shapes {
                let dev = Dev::with_claude("2.1.97");
                dev.write_log(&[]);
                std::fs::write(dev.home.join(STATE[3]), before).unwrap();
                let ran = dev.run(shell, &[dev.item(shell, 1, "claude")]);
                assert_eq!(
                    (ran.dev(), ran.up(1).as_deref(), ran.ended()),
                    (vec!["locked".to_string()], Some("ran"), true),
                    "{shell}: {what}"
                );
                let raw = std::fs::read_to_string(dev.home.join(STATE[3])).unwrap();
                assert!(raw.ends_with('\n'), "{shell}: {what}");
                // 남긴 옛 줄은 모두 제 줄이고(끊긴 마지막 줄도 한 줄), 바로 뒤에 이번 실행의 시작 줄과 끝 줄이 제 줄로 온다. 그 밖의 줄(빈 줄)은 없다.
                let log = dev.log();
                assert_eq!(log.len(), kept.len() + 2, "{shell}: {what}: {log:?}");
                assert_eq!(&log[..kept.len()], *kept, "{shell}: {what}");
                assert!(
                    log[kept.len()].starts_with(&format!("u1 s {NONCE}-1 "))
                        && log[kept.len() + 1].starts_with(&format!("u1 e {NONCE}-1 ")),
                    "{shell}: {what}: {log:?}"
                );
                assert_eq!(dev.files(), STATE, "{shell}: {what}"); // 임시 파일이 남지 않는다
            }
        }
    }

    // 검토 뒤에 정한 것입니다. 글의 프로세스 묶음 전체에 신호가 오면 글의 하위 셸과 시간 제한 장치는 죽고, 올리는 명령은 제 세션에서 이어 돕니다.
    // 출력을 읽는 쪽(fq_take)까지 그 신호에 죽으면 잠금의 서술자를 쥔 것이 남지 않아, 그 사이에 넣은 둘째 실행이 잠금을 잡고 같은 설치를 함께 돌립니다.
    // 읽는 쪽이 HUP·INT·QUIT·TERM·PIPE를 무시하므로 남아서 명령의 출력을 읽어 버리고 잠금을 쥡니다. 잠금은 명령의 출력이 끝난 때에 풀립니다. KILL은 막지 못합니다.
    // 신호는 이 시험이 스스로 만든 묶음에만, 꼴마다 한 번 보냅니다(보내기 전에 보는 것은 Leading::signal_group에 있습니다).
    // 보낸 뒤에는 띄운 셸이 끝나기를 기다리지 않습니다. /bin/sh는 INT에서 설치가 끝날 때까지 남습니다.
    // QUIT는 보내지 않습니다. macOS는 QUIT의 기본 동작으로 죽는 프로세스마다 사용자의 진짜 홈에 충돌 보고서를 쓰기 때문입니다.
    // QUIT의 동작도 다른 셋과 같습니다. 끝의 단언이 무시 목록을 글자 그대로 붙들어 둡니다.
    #[test]
    fn a_signal_to_the_whole_group_keeps_the_lock_while_the_command_runs() {
        // 둘째 실행은 같은 항목을, 올리는 명령의 제한만 2초로 줄인 글로 넣는다. 잠금이 지켜지면 그 제한은 쓰이지 않는다(busy로 곧 끝난다).
        // 지켜지지 않아 둘째 설치가 시작하면 fq-hold에 잡힌 그 설치가 제한에 끝나 답이 오므로, 시험이 멈춰 서지 않고 본 것을 적으며 떨어진다.
        let short = UpdateLimits {
            upgrade: 2,
            grace: 1,
            ..UpdateLimits::default()
        };
        for shell in shells() {
            for signal in ["HUP", "INT", "TERM"] {
                let dev = Dev::with_claude("2.1.97");
                dev.knob("fq-hold");
                let item = dev.item(shell, 1, "claude");
                let first = dev.start_leading(shell, std::slice::from_ref(&item));
                dev.wait_for("fq-started");
                let mut first = first.signal_group(signal);
                let sent = std::time::Instant::now();
                // 읽는 쪽이 신호를 무시하지 않는 글은 신호 뒤 곧 잠금을 놓는다. 잠금이 풀리는지를 1초 넘게 지켜본다.
                // 풀리지 않는다는 것에는 기다릴 표시가 없어 정해 둔 동안 지켜보고, 풀리는 것을 보면 더 지켜보지 않는다. 그 뒤의 둘째 실행도 잠금을 잡으려 하기까지 0.5초쯤 더 걸린다.
                let freed = happens_within(20, || dev.lock_is_free()).then(|| sent.elapsed());
                let second = dev.run_with(shell, std::slice::from_ref(&item), &short);
                let installs = dev
                    .args()
                    .iter()
                    .filter(|a| a.starts_with("install"))
                    .count();
                let seen = format!(
                    "{shell} {signal}: 잠금이 풀린 때 {freed:?}, 둘째 실행의 답 {:?} {:?}, install 줄 {installs}",
                    second.dev(),
                    second.up(1)
                );
                // 잠금은 풀리지 않았고, 둘째 실행은 잠금을 잡지 못했고, 설치는 한 번뿐이다.
                assert!(freed.is_none(), "{seen}");
                assert_eq!(
                    (second.dev(), second.up(1), second.ended()),
                    (vec!["busy".to_string()], None, true),
                    "{seen}"
                );
                assert_eq!(installs, 1, "{seen}");
                dev.release("fq-hold");
                dev.wait_until(|| dev.lock_is_free());
                // 첫 설치는 끝까지 갔고, 끝 줄을 쓸 하위 셸이 죽어 기록에는 시작 줄만 남는다.
                assert!(
                    dev.home
                        .join(".local/share/claude/versions/2.1.98")
                        .exists(),
                    "{shell} {signal}"
                );
                let log = dev.log();
                assert!(
                    log.len() == 1 && log[0].starts_with(&format!("u1 s {NONCE}-1 ")),
                    "{shell} {signal}: {log:?}"
                );
                // 그 묶음에 남은 프로세스가 없다. 스스로 끝나기를 기다리고, 묶음에 다시 신호를 보내지 않는다.
                dev.wait_until(|| first.alive_in_group().is_empty());
                first.wait_exit();
            }
        }
        // 읽는 쪽의 무시 목록을 글자 그대로 붙든다. QUIT나 PIPE가 빠지는 것은 위의 세 신호 꼴로는 보이지 않는다.
        assert_eq!(
            UPDATE
                .matches(r#"$SIG{$_} = "IGNORE" for qw(HUP INT QUIT TERM PIPE);"#)
                .count(),
            1,
            "읽는 쪽의 무시 목록이 글에 한 번 있어야 한다"
        );
    }

    // 검토 뒤에 정한 것입니다. 한 실행에서 기록 줄(시작 줄이나 끝 줄)의 붙여 쓰기가 한 번 실패하면 그 실행의 남은 항목은 올리지 않습니다(nolog).
    // 쓰다가 끊긴 줄 뒤에 다음 항목의 시작 줄이 붙어 한 줄이 되면, 그 항목은 돌았는데 제 시작 줄이 기록에 없게 됩니다.
    // 가짜는 기록 파일의 권한을 바꿔 쓰기를 한 번만 막습니다. 둘째 항목이 시작 줄을 쓰려는 때에는 파일이 다시 쓸 수 있는 꼴이라, 둘째 항목을 막는 것은 글이 세운 표시뿐입니다.
    #[test]
    fn a_failed_log_write_stops_the_rest_of_the_run() {
        use std::os::unix::fs::PermissionsExt;
        // --version은 늘 1.0.0을 찍는다. 설치가 프로그램을 바꾸지 않으므로 같은 프로그램을 가리키는 둘째 항목이 changed로 돌아가지 않고 기록을 쓰는 자리까지 간다.
        // fq-calls가 있으면 --version이 불린 차례를 세고, fq-mode-<차례>가 있으면 거기 적힌 권한으로 기록 파일을 바꾼다. install은 fq-mode-install이 있으면 그 권한으로 바꾼다.
        const FAKE: &str = r#"printf '%s\n' "$*" >>"$HOME/fq-args"
log="$HOME/.local/state/system-ops/updates.log"
case $1 in
--version)
  echo 1.0.0
  if [ -f "$HOME/fq-calls" ]; then
    read -r n <"$HOME/fq-calls"
    n=$((n + 1))
    printf '%s\n' "$n" >"$HOME/fq-calls"
    if [ -f "$HOME/fq-mode-$n" ]; then read -r m <"$HOME/fq-mode-$n"; /bin/chmod "$m" "$log"; fi
  fi
  ;;
install)
  if [ -f "$HOME/fq-mode-install" ]; then read -r m <"$HOME/fq-mode-install"; /bin/chmod "$m" "$log"; fi
  ;;
esac"#;
        // 꼴마다: 이름, 가짜의 손잡이(파일과 거기 적는 권한), 두 항목의 답, install 줄의 수, 기록의 줄 수, 글이 --version을 부른 수.
        // 글이 부르는 --version은 항목마다 다시 읽기 한 번, 올린 항목은 올린 뒤에 한 번 더다.
        // 첫째 꼴: 첫 항목의 다시 읽기(첫째 부름)에서 0400이 되어 그 시작 줄을 쓰지 못하고, 둘째 항목의 다시 읽기(둘째 부름)에서 0600으로 돌아온다.
        // 둘째 꼴: 첫 항목의 설치가 도는 동안 0400이 되어 그 끝 줄을 쓰지 못하고, 둘째 항목의 다시 읽기(셋째 부름)에서 0600으로 돌아온다.
        type Shape = (
            &'static str,
            [(&'static str, &'static str); 2],
            [&'static str; 2],
            usize,
            usize,
            usize,
        );
        let shapes: [Shape; 2] = [
            (
                "첫 항목의 시작 줄을 쓰지 못함",
                [("fq-mode-1", "400"), ("fq-mode-2", "600")],
                ["nolog", "nolog"],
                0,
                0,
                2,
            ),
            (
                "첫 항목의 끝 줄을 쓰지 못함",
                [("fq-mode-install", "400"), ("fq-mode-3", "600")],
                ["ran", "nolog"],
                1,
                1,
                3,
            ),
        ];
        for shell in shells() {
            for (what, knobs, answers, installs, lines, calls) in shapes {
                let dev = Dev::new();
                if dev.is_root() {
                    eprintln!("루트는 권한에 막히지 않아 이 시험을 건너뜁니다");
                    return;
                }
                let real = dev.fake(".local/share/claude/versions/x", FAKE);
                dev.link(&real, ".local/bin/claude");
                let first = dev.item(shell, 1, "claude");
                let second = UpItem {
                    number: 2,
                    ..first.clone()
                };
                dev.write_log(&[]);
                // 항목을 읽은 뒤에 세기 시작한다. 읽는 걸음의 --version은 차례에 들지 않는다.
                for (knob, mode) in knobs {
                    std::fs::write(dev.home.join(knob), format!("{mode}\n")).unwrap();
                }
                std::fs::write(dev.home.join("fq-calls"), "0\n").unwrap();
                let ran = dev.run(shell, &[first, second]);
                let log = dev.log();
                let mode = std::fs::metadata(dev.home.join(STATE[3]))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777;
                let mode = format!("{mode:o}");
                // 둘째 항목은 기록을 쓰는 자리까지 갔고(--version이 그만큼 불렸다) 그때 기록 파일은 쓸 수 있는 꼴이었다(0600). 그래도 쓰지 않고 돌리지 않았다.
                assert_eq!(
                    (
                        ran.dev(),
                        [1, 2].map(|number| ran.up(number)),
                        ran.ended(),
                        dev.args()
                            .iter()
                            .filter(|a| a.starts_with("install"))
                            .count(),
                        log.len(),
                        dev.lines("fq-calls"),
                        mode
                    ),
                    (
                        vec!["locked".to_string()],
                        answers.map(|st| Some(st.to_string())),
                        true,
                        installs,
                        lines,
                        vec![calls.to_string()],
                        "600".to_string()
                    ),
                    "{shell}: {what}: {log:?}"
                );
                // 남은 한 줄은 첫 항목의 시작 줄이다.
                assert!(
                    log.iter()
                        .all(|line| line.starts_with(&format!("u1 s {NONCE}-1 "))),
                    "{shell}: {what}: {log:?}"
                );
            }
        }
    }

    const HELLO: &str = "hello v=1 ok=1 lim=perl os=44617277696e home=2f686f6d652f64656d6f realhome=2f686f6d652f64656d6f shell=2f62696e2f7368";

    fn rec(body: &str) -> String {
        format!("FQ1 {NONCE} {body}\n")
    }

    fn parsed(bodies: &[&str], numbers: &[usize]) -> UpdateAnswer {
        parse_update_answer(
            bodies
                .iter()
                .map(|body| rec(body))
                .collect::<String>()
                .as_bytes(),
            NONCE,
            numbers,
        )
    }

    fn ran(code: Option<u16>, after: &str, output: &str) -> ItemAnswer {
        ItemAnswer::Ran {
            code,
            after: after.as_bytes().to_vec(),
            output: output.as_bytes().to_vec(),
        }
    }

    #[test]
    fn the_wait_is_longer_than_the_device_limits() {
        let (limits, up) = (Limits::default(), UpdateLimits::default());
        assert_eq!(update_wait(&limits, &up, 1), Duration::from_secs(448)); // 10 + 3 + 60 + 5 + 340 + 30
        assert_eq!(update_wait(&limits, &up, 3), Duration::from_secs(1128));
        assert_eq!(update_wait(&limits, &up, 4), Duration::from_secs(1308)); // 넷부터는 장비 하나의 윗값 1200초
        assert_eq!(
            update_wait(&limits, &up, usize::MAX),
            Duration::from_secs(1308)
        ); // 넘치지 않는다
        // 항목 하나의 예산은 장비가 그 항목에 쓸 수 있는 시간보다 짧지 않다: 올리는 명령의 제한과 TERM 뒤의 기다림, 두 번의 --version(읽기 하나의 제한과 KILL까지의 기다림).
        assert!(up.budget >= up.upgrade + up.grace + 2 * (limits.program + limits.kill)); // 340 >= 300 + 10 + 2 × (10 + 2)
    }

    #[test]
    fn answers_become_item_results() {
        let got = parsed(
            &[
                HELLO,
                "path src=interactive i=ok",
                "dev st=locked",
                "item i=1 st=absent",
                "oth i=1 file=2f61 real=2f61",
                "up i=1 st=ran code=0 npm=- after=322e312e3938 out= z=1",
                "up i=2 st=ran code=7 npm=p after= out=6f6f7073 z=1",
                "up i=3 st=ran code=t npm=s after=31 out= z=1",
                "up i=4 st=bad z=1",
                "up i=5 st=changed z=1",
                "up i=6 st=nonpm z=1",
                "up i=7 st=nolog z=1",
                "up i=8 st=late z=1",
                "end n=9",
            ],
            &[1, 2, 3, 4, 5, 6, 7, 8, 9],
        );
        assert_eq!((got.stop, got.ended), (None, true));
        assert_eq!(
            got.items,
            [
                ran(Some(0), "2.1.98", ""),
                ran(Some(7), "", "oops"),
                ran(None, "1", ""),
                ItemAnswer::Bad,
                ItemAnswer::Changed,
                ItemAnswer::NoNpm,
                ItemAnswer::NoLog,
                ItemAnswer::Late,
                ItemAnswer::Missing
            ]
        );
        // 보낸 번호만, 보낸 차례로 놓는다. 같은 번호는 처음 것만 읽는다. 찾는 규칙이 찍는 item과 oth 줄은 버린다.
        let got = parsed(
            &[
                HELLO,
                "up i=7 st=bad z=1",
                "up i=7 st=changed z=1",
                "up i=3 st=late z=1",
                "up i=99 st=bad z=1",
            ],
            &[3, 7],
        );
        assert_eq!(
            (got.items, got.ended),
            (vec![ItemAnswer::Late, ItemAnswer::Bad], false)
        );
    }

    #[test]
    fn a_cut_answer_never_reads_as_done() {
        let full = [
            rec(HELLO),
            rec("dev st=locked"),
            rec("up i=1 st=ran code=0 npm=- after=322e312e3938 out=6f6b z=1"),
        ]
        .concat();
        // 답을 모든 자리에서 잘라 본다. 마지막 줄바꿈까지 온 것만 결과이고 그 앞에서 끊기면 결과를 모름이다(2.1.98이 2.1.9로 읽히지 않는다).
        for cut in rec(HELLO).len()..full.len() {
            assert_eq!(
                parse_update_answer(&full.as_bytes()[..cut], NONCE, &[1]).items,
                [ItemAnswer::Missing],
                "{cut}"
            );
        }
        assert_eq!(
            parse_update_answer(full.as_bytes(), NONCE, &[1]).items,
            [ran(Some(0), "2.1.98", "ok")]
        );
        // z=1로 끝나지 않는 줄은 줄바꿈이 있어도 읽지 않는다(끊긴 줄 뒤에 다른 글의 줄바꿈이 붙은 꼴).
        for line in [
            "up i=1 st=ran code=0 npm=- after=322e312e39",
            "up i=1 st=ran code=0 npm=- after=322e312e3938 out=6f6b",
            "up i=1 st=bad",
            "up i=1 st=ran code=0 npm=- after=322e312e3938 out=6f6b z=",
            "up i=1 st=ran code=0 npm=- after=322e312e3938 out=6f6b z=10",
        ] {
            assert_eq!(
                parsed(&[HELLO, line], &[1]).items,
                [ItemAnswer::Missing],
                "{line}"
            );
        }
    }

    #[test]
    fn odd_fields_are_not_a_result() {
        for line in [
            "up i=1 st=ran code=256 npm=- after= out= z=1",
            "up i=1 st=ran code=-1 npm=- after= out= z=1",
            "up i=1 st=ran code= npm=- after= out= z=1",
            "up i=1 st=ran code=T npm=- after= out= z=1",
            "up i=1 st=ran code=0 npm=x after= out= z=1",
            "up i=1 st=ran code=0 after= out= z=1",
            "up i=1 st=ran code=0 npm=- out= z=1",
            "up i=1 st=ran code=0 npm=- after= z=1",
            "up i=1 st=ran code=0 npm=- after=3 out= z=1",
            "up i=1 st=ran code=0 npm=- after=3G out= z=1",
            "up i=1 st=ran code=0 npm=- after= out= z=1 z=1",
            "up i=1 st=ran code=0 npm=- after= out=  z=1",
            "up i=1 st=ready z=1",
            "up i=1 st=done z=1",
            "up i=x st=bad z=1",
            "up st=bad z=1",
            "up i=1 z=1",
            "up i=1 st=bad z=1 extra",
            "up i=1 st=bad z=1 x=1",
            // z=1이 마지막 낱말이 아닌 줄: 칸은 모두 바르지만 줄이 끝까지 왔다고 볼 수 없다.
            "up i=1 z=1 st=bad",
            "up i=1 st=ran code=0 npm=- z=1 after= out=",
        ] {
            assert_eq!(
                parsed(&[HELLO, line], &[1]).items,
                [ItemAnswer::Missing],
                "{line}"
            );
        }
        // 다른 nonce의 줄과 nonce가 없는 줄은 읽지 않는다(프로그램이 찍은 글이 결과가 되지 않는다).
        let text = [
            rec(HELLO),
            "FQ1 ffffffffffffffffffffffffffffffff up i=1 st=bad z=1\n".to_string(),
            "up i=1 st=bad z=1\n".to_string(),
        ]
        .concat();
        assert_eq!(
            parse_update_answer(text.as_bytes(), NONCE, &[1]).items,
            [ItemAnswer::Missing]
        );
    }

    #[test]
    fn device_stops_are_read_from_dev_and_hello() {
        assert_eq!(
            parsed(&[], &[1]).stop,
            Some(DeviceStop::Unread(DeviceReason::NoAnswer))
        ); // hello가 없다
        assert_eq!(
            parsed(&["hello v=1 ok=0"], &[1]).stop,
            Some(DeviceStop::Unread(DeviceReason::NoTools))
        );
        for (word, want) in [
            ("noperl", DeviceStop::NoPerl),
            ("nopath", DeviceStop::NoPath),
            ("nostate", DeviceStop::NoState),
            ("busy", DeviceStop::Busy),
            ("nolock", DeviceStop::NoLock),
        ] {
            let got = parsed(&[HELLO, &format!("dev st={word}"), "end n=0"], &[1]);
            assert_eq!(
                (got.stop, got.items, got.ended),
                (Some(want), vec![ItemAnswer::Missing], true),
                "{word}"
            );
        }
        // locked와 모르는 낱말은 멈춤이 아니다.
        assert_eq!(
            (
                parsed(&[HELLO, "dev st=locked"], &[1]).stop,
                parsed(&[HELLO, "dev st=odd"], &[1]).stop
            ),
            (None, None)
        );
    }

    #[test]
    fn send_update_upgrades_the_fake_and_decodes_the_answer() {
        let rig = Rig::with_claude("2.1.97");
        let edge = rig.edge();
        let item = rig.read_item(&edge, &Target::ThisDevice, 1, "claude");
        let got = send_update(
            &Target::ThisDevice,
            &[item],
            &edge,
            &UpdateLimits::default(),
            NONCE,
        );
        assert_eq!(
            (got.stop, got.items, got.ended),
            (None, vec![ran(Some(0), "2.1.98 (Claude Code)", "")], true)
        );
        // 다른 장비: 가짜 ssh가 그 별칭의 홈으로 보낸다. 기록은 그 장비의 홈에 남는다.
        let remote = rig.remote("demo-mini-alias");
        remote.claude("2.1.97");
        let target = Target::Ssh {
            alias: "demo-mini-alias".to_string(),
        };
        let item = rig.read_item(&edge, &target, 1, "claude");
        let got = send_update(&target, &[item], &edge, &UpdateLimits::default(), NONCE);
        assert_eq!(
            (got.stop, got.items, got.ended),
            (None, vec![ran(Some(0), "2.1.98 (Claude Code)", "")], true)
        );
        assert_eq!((rig.log().len(), remote.log().len()), (2, 2));
    }

    #[test]
    fn an_ssh_that_cannot_connect_is_unreachable_and_a_missing_shell_is_unread() {
        let rig = Rig::with_claude("2.1.97");
        let edge = rig.edge();
        let item = rig.read_item(&edge, &Target::ThisDevice, 1, "claude");
        let send = |target: Target, edge: &Edge| {
            send_update(
                &target,
                std::slice::from_ref(&item),
                edge,
                &UpdateLimits::default(),
                NONCE,
            )
        };
        let ssh = |alias: &str| Target::Ssh {
            alias: alias.to_string(),
        };
        // 가짜 ssh가 모르는 별칭: 255로 끝나고 이름을 풀지 못했다고 찍는다.
        let got = send(ssh("demo-none"), &edge);
        assert_eq!(
            (got.stop, got.items, got.ended),
            (
                Some(DeviceStop::Unreachable(DeviceReason::NoHost)),
                vec![ItemAnswer::Missing],
                false
            )
        );
        // 연결을 받지 않는 장비
        rig.remote("demo-down-alias").knob("fq-ssh-down");
        assert_eq!(
            send(ssh("demo-down-alias"), &edge).stop,
            Some(DeviceStop::Unreachable(DeviceReason::Refused))
        );
        // 별칭 규칙에 어긋나면 ssh를 띄우지 않는다.
        let calls = rig.ssh_calls().len();
        assert_eq!(
            send(ssh("-oProxyCommand=demo"), &edge).stop,
            Some(DeviceStop::Unreachable(DeviceReason::BadName))
        );
        assert_eq!(rig.ssh_calls().len(), calls);
        // 이 장비의 셸을 띄우지 못하면 읽지 못한 것이다.
        let mut no_shell = rig.edge();
        no_shell.sh = rig.root.join("no-such-sh").into_os_string();
        assert_eq!(
            send(Target::ThisDevice, &no_shell).stop,
            Some(DeviceStop::Unread(DeviceReason::NoShell))
        );
        assert!(rig.log().is_empty());
    }

    #[test]
    fn the_update_goes_through_the_ssh_options_in_its_own_process_group() {
        let rig = Rig::new();
        let remote = rig.remote("demo-mini-alias");
        remote.claude("2.1.97");
        let edge = rig.edge();
        let target = Target::Ssh {
            alias: "demo-mini-alias".to_string(),
        };
        let item = rig.read_item(&edge, &target, 1, "claude");
        send_update(&target, &[item], &edge, &UpdateLimits::default(), NONCE);
        // 읽기와 올리기가 같은 옵션 줄로 간다(묻지 않고 실패, 열쇠 에이전트를 빌려주지 않음, 모르는 호스트 키 거절).
        let calls = rig.ssh_calls();
        assert_eq!((calls.len(), &calls[0]), (2, &calls[1]));
        for option in [
            "BatchMode=yes",
            "ForwardAgent=no",
            "StrictHostKeyChecking=yes",
            "-- demo-mini-alias /bin/sh -s",
        ] {
            assert!(calls[1].contains(option), "{option}: {}", calls[1]);
        }
        // 띄운 ssh는 제 프로세스 묶음의 우두머리다(터미널의 Ctrl-C가 닿지 않는다).
        assert!(remote.home.join("fq-own-group").exists());
    }

    #[test]
    fn a_wait_that_runs_out_leaves_the_items_missing() {
        let rig = Rig::with_claude("2.1.97");
        let mut edge = rig.edge();
        let item = rig.read_item(&edge, &Target::ThisDevice, 1, "claude");
        rig.knob("fq-hold");
        // 이 맥의 기다림만 11초로 줄인다(0 + 0 + 10 + 0 + 1 + 0). 장비 안의 제한(300초)은 그대로다.
        edge.limits = Limits {
            connect: 0,
            start: 0,
            path: 10,
            spare: 0,
            ..Limits::default()
        };
        let up = UpdateLimits {
            budget: 1,
            margin: 0,
            ..UpdateLimits::default()
        };
        let started = std::time::Instant::now();
        let got = send_update(&Target::ThisDevice, &[item], &edge, &up, NONCE);
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(
            (got.stop, got.items, got.ended),
            (None, vec![ItemAnswer::Missing], false)
        );
        // 장비에서는 올리기가 이어 돈다. 손잡이를 풀면 명령이 끝나고 잠금이 풀린다.
        assert!(rig.home.join("fq-started").exists() && !rig.lock_is_free());
        rig.release("fq-hold");
        rig.wait_until(|| rig.lock_is_free());
        assert!(
            rig.home
                .join(".local/share/claude/versions/2.1.98")
                .exists()
        );
    }

    #[test]
    #[should_panic(expected = "fq-update-rig")]
    fn the_guard_refuses_a_home_without_the_rig_mark() {
        let dir = tempfile::tempdir().unwrap();
        send_update(
            &Target::ThisDevice,
            &[],
            &Edge::new(dir.path().to_path_buf()),
            &UpdateLimits::default(),
            NONCE,
        );
    }

    // Rig 뿌리 밖의 새 임시 폴더 `<폴더>/<rel>`에 가짜 하나를 둔다. 불리면 `<폴더>/called`를 남기고 255로 끝난다.
    // 폴더(떨어질 때 지운다), 가짜의 경로, 기록 파일의 경로를 돌려준다.
    fn outside_fake(rel: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (fake, called) = (dir.path().join(rel), dir.path().join("called"));
        std::fs::create_dir_all(fake.parent().unwrap()).unwrap();
        std::fs::write(
            &fake,
            format!("#!/bin/sh\n: >'{}'\nexit 255\n", called.display()),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, fake, called)
    }

    // 지킴이 그 부름을 글을 띄우기 전에 `.fq-update-rig`를 적은 글로 막는지 본다. panic하지 않으면 시험이 떨어진다.
    fn assert_guard_refuses(send: impl FnOnce() -> UpdateAnswer) {
        let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(send)) else {
            panic!("지킴이 막지 않았다");
        };
        let text = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        assert!(text.contains("fq-update-rig"), "{text}");
    }

    #[test]
    fn the_guard_refuses_an_ssh_that_is_not_the_rigs_fake() {
        let rig = Rig::new();
        // 뿌리 밖의 가짜 ssh다. 지킴이 빠져도 진짜 ssh는 뜨지 않고 기록만 남는다.
        let (_outside, ssh, called) = outside_fake("ssh");
        let mut edge = rig.edge();
        edge.ssh = ssh.into_os_string();
        assert_guard_refuses(|| {
            send_update(
                &Target::Ssh {
                    alias: "demo-mini-alias".to_string(),
                },
                &[],
                &edge,
                &UpdateLimits::default(),
                NONCE,
            )
        });
        assert!(!called.exists());
    }

    #[test]
    fn the_guard_refuses_an_item_whose_real_path_is_outside_the_rig() {
        // PATH가 가짜 폴더뿐인 홈이다. 실제 경로는 뿌리 밖의 가짜다.
        let rig = Rig::fakes_only();
        let (_outside, real, called) = outside_fake("claude");
        let item = UpItem {
            number: 1,
            command: "claude".into(),
            real: real.into_os_string().into_encoded_bytes(),
            stdout: b"2.1.97 (Claude Code)\n".to_vec(),
            stderr: Vec::new(),
            method: Method::ClaudeNative,
            version: "2.1.98".into(),
            package: String::new(),
            prefix: String::new(),
            before: String::new(),
            name: "claude".into(),
            from: "2.1.97".into(),
            route: 'd',
            pieces: Vec::new(),
        };
        assert_guard_refuses(|| {
            send_update(
                &Target::ThisDevice,
                &[item],
                &rig.edge(),
                &UpdateLimits::default(),
                NONCE,
            )
        });
        assert!(!called.exists());
    }

    #[test]
    fn the_guard_refuses_an_npm_item_whose_prefix_is_outside_the_device_home() {
        // npm을 돌리는 두 방법(평소의 줄, 예외의 줄)을 모두 본다. 틀과 뿌리 밖의 가짜는 돌 때마다 새로 짓는다.
        for method in [Method::NpmGlobal, Method::NpmException] {
            // 꾸러미와 실제 경로는 홈 안이고, 꾸러미 폴더 <P>만 뿌리 밖이다. <P>/bin/npm은 기록만 하는 가짜다.
            let rig = Rig::fakes_only();
            let inside = rig.npm_pkg("demo-pkg", "1.0.0");
            let (outside, _npm, called) = outside_fake("bin/npm");
            let item = UpItem {
                number: 1,
                command: "demo-pkg".into(),
                real: inside
                    .join("lib/node_modules/demo-pkg/cli")
                    .into_os_string()
                    .into_encoded_bytes(),
                stdout: b"1.0.0\n".to_vec(),
                stderr: Vec::new(),
                method,
                version: "1.0.1".into(),
                package: "demo-pkg".into(),
                prefix: outside.path().to_str().unwrap().into(),
                before: "2026-12-15T03:04:05Z".into(),
                name: "demo-pkg".into(),
                from: "1.0.0".into(),
                route: 'd',
                pieces: Vec::new(),
            };
            assert_guard_refuses(|| {
                send_update(
                    &Target::ThisDevice,
                    &[item],
                    &rig.edge(),
                    &UpdateLimits::default(),
                    NONCE,
                )
            });
            assert!(!called.exists(), "{method:?}");
        }
    }

    // 아래의 사나운 항목은 실제 경로의 지킴에도 걸린다. npm 지킴이 빠지면 이 시험이 떨어지도록, 그 지킴의 글에만 있는 낱말로 붙든다.
    #[test]
    #[should_panic(expected = "가짜 npm이 있는")]
    fn the_guard_refuses_an_npm_item_without_a_fake_npm() {
        let rig = Rig::new();
        std::fs::remove_file(rig.bin.join("npm")).unwrap(); // PATH에 /usr/bin이 있는 홈에서 가짜 npm이 없으면 장비의 진짜 npm이 잡힐 수 있다
        send_update(
            &Target::ThisDevice,
            &[UpItem {
                method: Method::NpmGlobal,
                ..hostile_item()
            }],
            &rig.edge(),
            &UpdateLimits::default(),
            NONCE,
        );
    }

    // 예외의 방법 번호도 npm을 돌린다. 같은 지킴이 방법 3에도 들어야 한다(넓히기가 빠지면 실제 경로의 지킴이 다른 글로 먼저 멈춰 이 시험이 떨어진다).
    #[test]
    #[should_panic(expected = "가짜 npm이 있는")]
    fn the_guard_refuses_an_npm_exception_item_without_a_fake_npm() {
        let rig = Rig::new();
        std::fs::remove_file(rig.bin.join("npm")).unwrap(); // PATH에 /usr/bin이 있는 홈에서 가짜 npm이 없으면 장비의 진짜 npm이 잡힐 수 있다
        send_update(
            &Target::ThisDevice,
            &[UpItem {
                method: Method::NpmException,
                ..hostile_item()
            }],
            &rig.edge(),
            &UpdateLimits::default(),
            NONCE,
        );
    }
}
