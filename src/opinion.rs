// 프로그램 항목의 의견을 켤 때 찍는 값과 그 판단입니다. (설계 6.2의 "켜는 걸음")

use crate::config::{
    Config, DeviceEntry, ItemConfig, Opinion, Way, company_server, kind_ko, scope_ko,
};
use crate::model::{DeviceKind, Scope};
use crate::reach::unsafe_to_show;

// 덧붙는 줄입니다. 저장하지 않고 끝났는데 그 항목의 의견이 이미 올려도 됨이었으면 오류 줄 뒤에 찍습니다.
pub const STILL_ALLOWED_LINE: &str =
    "이 항목의 의견은 올려도 됨 그대로입니다. 끄려면 --update notify를 쓰세요";

// 값 살피기의 첫째 조건입니다. 유니코드 글자 수로 이보다 길면 긴 글입니다.
const LONGEST: usize = 200;

// 그 장비에 적힌 ssh 별칭과 글자 그대로 같은 별칭이 적힌 다른 등록 장비입니다(설정의 차례).
// 별칭이 없거나 빈 글이면 빈 목록입니다. 그 장비가 이 장비여도 적힌 별칭으로 견줍니다.
pub fn same_alias_devices<'a>(cfg: &'a Config, device: &DeviceEntry) -> Vec<&'a DeviceEntry> {
    let Some(alias) = device.ssh.as_deref().filter(|alias| !alias.is_empty()) else {
        return Vec::new();
    };
    cfg.devices
        .iter()
        .filter(|other| other.name != device.name && other.ssh.as_deref() == Some(alias))
        .collect()
}

// 그 장비에 적힌 ssh 별칭과 글자 그대로 같은 별칭이 적힌 다른 등록 장비 가운데 회사 서버입니다(설정의 차례).
// 별칭이 없거나 빈 글이면 빈 목록입니다. 그 장비 자신은 들지 않습니다.
pub fn company_servers_on_alias<'a>(cfg: &'a Config, device: &DeviceEntry) -> Vec<&'a DeviceEntry> {
    same_alias_devices(cfg, device)
        .into_iter()
        .filter(|other| other.is_company_server())
        .collect()
}

// 그 장비가 회사 서버이거나, 그 장비에 적힌 ssh 별칭이 회사 서버에 적힌 것과 글자 그대로 같은지입니다(그 별칭으로 가는 접속은 회사 서버에 닿습니다).
// 이 장비인지는 보지 않습니다. 점검은 이런 장비에 올리기의 기록을 묻지 않고, update는 같은 둘을 회사 서버와 회사 서버와 같은 ssh 별칭으로 거절합니다.
// 점검 안에서 이 가름이 드는 곳은 모두 이 함수를 부릅니다. (설계 6.8, 결정 25)
pub fn lands_on_company_server(cfg: &Config, device: &DeviceEntry) -> bool {
    device.is_company_server() || !company_servers_on_alias(cfg, device).is_empty()
}

// 숨은 글자입니다. 읽는 길이 바꿔 적는 글자(unsafe_to_show)와, 그 목록에 없는 보이지 않는 서식·채움 글자입니다.
fn hidden(c: char) -> bool {
    unsafe_to_show(c)
        || matches!(
            c,
            '\u{00AD}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{180E}'
                | '\u{206A}'..='\u{206F}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FFA0}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0001}'
                | '\u{E0020}'..='\u{E007F}'
        )
}

// 0x20이 아닌 공백 글자입니다(탭, U+00A0, U+3000 등).
pub(crate) fn odd_space(c: char) -> bool {
    c.is_whitespace() && c != ' '
}

// 찍힌 줄이 다른 줄처럼 보이거나 읽은 글과 실제 값이 다를 수 있는 값인지 봅니다. 바꿔 적기 전의 글로 봅니다.
// 다섯 조건 가운데 하나라도 걸리면 참입니다: 200자를 넘음, 앞이나 뒤가 공백(0x20), 공백(0x20)이 둘 이상 이어짐,
// 0x20이 아닌 공백 글자가 있음, 숨은 글자가 있음.
pub fn unclear(value: &str) -> bool {
    value.chars().count() > LONGEST
        || value.starts_with(' ')
        || value.ends_with(' ')
        || value.contains("  ")
        || value.chars().any(|c| odd_space(c) || hidden(c))
}

// 설정에서 온 글을 터미널에 찍을 꼴로 바꿔 적습니다. 숨은 글자와 0x20이 아닌 공백 글자는 char::escape_default로
// 적고(ssh::last_line의 꼴), 나머지는 그대로 둡니다. 다듬지 않고 자르지 않습니다.
pub fn shown(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if hidden(c) || odd_space(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

// 찍는 줄의 장비 하나입니다. 이름, 종류, 구분입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub name: String,
    pub kind: DeviceKind,
    pub scope: Scope,
}

impl Named {
    fn of(device: &DeviceEntry) -> Named {
        Named {
            name: device.name.clone(),
            kind: device.kind,
            scope: device.scope,
        }
    }

    // 종류 서버·구분 회사인 장비입니다. (config::company_server)
    fn is_company_server(&self) -> bool {
        company_server(self.kind, self.scope)
    }

    // `<장비> (<종류> · <구분>)`입니다.
    fn line(&self) -> String {
        format!(
            "{} ({} · {})",
            shown(&self.name),
            kind_ko(self.kind),
            scope_ko(&self.scope)
        )
    }
}

// 켜는 걸음이 찍는 값입니다. 바꿔 적기 전의 값이고, `==`가 저장할 때 다시 견주는 "찍은 줄의 값 전부"입니다
// (같은 별칭의 장비는 차례까지).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintedValues {
    pub device: Named,
    pub is_this: bool,
    pub alias: Option<String>,
    pub name: String,
    pub command: String,
    pub source: Option<String>,
    pub same_alias: Vec<Named>,
}

impl PrintedValues {
    // 그 장비의 그 항목을 올려도 됨으로 둘 때 찍는 값입니다. 별칭은 그 장비에 적힌 그대로입니다(이 장비여도).
    pub fn of(cfg: &Config, device: &DeviceEntry, item: &ItemConfig) -> PrintedValues {
        PrintedValues {
            device: Named::of(device),
            is_this: cfg.way_to(device) == Way::This,
            alias: device.ssh.clone(),
            name: item.name.clone(),
            command: item.command_name().to_string(),
            source: item.source.clone(),
            same_alias: same_alias_devices(cfg, device)
                .into_iter()
                .map(Named::of)
                .collect(),
        }
    }

    // 같은 별칭의 장비 가운데 회사 서버가 있는지입니다. 있으면 여덟째 줄을 찍고 저장하지 않습니다.
    fn company_alias(&self) -> bool {
        self.same_alias.iter().any(Named::is_company_server)
    }

    // 설계 6.2의 여덟 줄입니다. 일곱째 줄은 같은 별칭의 장비가 있을 때만, 여덟째 줄은 그 가운데 회사 서버가 있을 때만입니다.
    // 설정에서 온 글은 모두 바꿔 적습니다.
    pub fn lines(&self) -> Vec<String> {
        let way = match (self.is_this, self.alias.as_deref()) {
            (true, None) => "이 장비".to_string(),
            (true, Some(alias)) => format!("이 장비 (적힌 ssh 별칭 {}은 쓰지 않음)", shown(alias)),
            (false, Some(alias)) => format!("ssh 별칭 {}", shown(alias)),
            (false, None) => "ssh 별칭 없음".to_string(),
        };
        let source = match self.source.as_deref() {
            Some(source) => shown(source),
            None => "적지 않음".to_string(),
        };
        let mut lines = vec![
            "올려도 됨으로 둘 항목".to_string(),
            format!("  장비: {}", self.device.line()),
            format!("  들어가는 길: {way}"),
            format!("  프로그램: {}", shown(&self.name)),
            format!("  명령 낱말: {}", shown(&self.command)),
            format!("  읽는 곳: {source}"),
        ];
        if !self.same_alias.is_empty() {
            let devices: Vec<String> = self.same_alias.iter().map(Named::line).collect();
            lines.push(format!(
                "  같은 ssh 별칭({})을 쓰는 장비: {}",
                shown(self.alias.as_deref().unwrap_or_default()),
                devices.join(", ")
            ));
        }
        if self.company_alias() {
            lines.push(
                "  회사 서버와 ssh 별칭이 같아 system-ops는 이 항목을 올리지 않습니다.".to_string(),
            );
        }
        lines
    }

    // 찍기만 하고 저장하지 않는 까닭입니다. 여덟째 줄이 있으면 회사 서버의 것이 먼저이고, 아니면 값 가운데
    // 하나라도 값 살피기(unclear)에 걸리는지입니다. 걸리지 않으면 None입니다.
    pub fn refusal(&self) -> Option<NotSaved> {
        if self.company_alias() {
            return Some(NotSaved::CompanyAlias);
        }
        let mut values = vec![
            self.device.name.as_str(),
            self.name.as_str(),
            self.command.as_str(),
        ];
        values.extend(self.alias.as_deref());
        values.extend(self.source.as_deref());
        values.extend(self.same_alias.iter().map(|named| named.name.as_str()));
        values.into_iter().any(unclear).then_some(NotSaved::Unclear)
    }
}

// 켜는 걸음이 저장하지 않고 끝나는 까닭입니다. 글은 설계 6.2의 "끝과 종료 코드"의 표 그대로입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotSaved {
    #[error("저장하지 않았습니다. y를 받지 못했습니다")]
    NoAnswer,
    #[error(
        "저장하지 않았습니다. 표준 입력이나 표준 오류가 터미널이 아니면 --yes가 있어야 저장합니다"
    )]
    NotTerminal,
    #[error(
        "저장하지 않았습니다. 회사 서버와 ssh 별칭이 같은 장비의 항목은 올려도 됨으로 둘 수 없습니다"
    )]
    CompanyAlias,
    #[error("저장하지 않았습니다. 값에 긴 글이나 보이지 않는 글자가 있습니다")]
    Unclear,
    #[error(
        "저장하지 않았습니다. 그사이 설정이 바뀌어 위에 찍은 값과 다릅니다. 다시 실행해 새 값을 확인하세요"
    )]
    Changed,
    #[error(
        "이 항목의 장비가 정해지지 않아 올려도 됨으로 둘 수 없습니다. system-ops device this <이름>으로 이 장비를 먼저 정하세요"
    )]
    NoDevice,
}

// 덧붙는 줄의 표시입니다. 글은 안쪽 오류 그대로이고, main이 오류 줄 뒤에 STILL_ALLOWED_LINE을 더 찍습니다.
#[derive(Debug, thiserror::Error)]
#[error("{0:#}")]
pub struct StillAllowed(pub anyhow::Error);

// 저장하지 않은 끝의 오류입니다. 그 항목이 이미 올려도 됨이었으면 덧붙는 줄의 표시를 씌웁니다.
pub fn not_saved(reason: NotSaved, was_allowed: bool) -> anyhow::Error {
    let err = anyhow::Error::new(reason);
    if was_allowed {
        mark_still_allowed(err)
    } else {
        err
    }
}

// 어떤 오류든 덧붙는 줄의 표시를 씌웁니다. 글은 바꾸지 않습니다. 이미 씌운 오류는 그대로 돌려줍니다.
pub fn mark_still_allowed(err: anyhow::Error) -> anyhow::Error {
    if still_allowed(&err) {
        err
    } else {
        anyhow::Error::new(StillAllowed(err))
    }
}

// 저장하지 않은 까닭입니다. 그 오류가 NotSaved이거나, 덧붙는 줄의 표시 안에 NotSaved가 있을 때입니다.
pub fn reason_of(err: &anyhow::Error) -> Option<NotSaved> {
    err.downcast_ref::<NotSaved>().copied().or_else(|| {
        err.downcast_ref::<StillAllowed>()
            .and_then(|marked| marked.0.downcast_ref::<NotSaved>().copied())
    })
}

// 덧붙는 줄의 표시를 씌운 오류인지입니다.
pub fn still_allowed(err: &anyhow::Error) -> bool {
    err.downcast_ref::<StillAllowed>().is_some()
}

// 올려도 됨인 의견이 기대는 바탕입니다. 그 항목의 장비가 devices 안에서 차지한 자리, 그 장비의 종류·구분·적힌 ssh 별칭,
// 그 장비가 이 장비인지, 항목의 명령 낱말과 읽는 곳입니다. 장비는 이름이 아니라 자리로 보아 이름만 바꾼 장비가 같은 장비입니다.
// 표시 파일의 글은 보지 않고, 설정에서 정해진 이 장비(Config::way_to)로 봅니다. (설계 6.2의 "저절로 알리기만으로 돌아가는 때")
#[derive(PartialEq)]
struct Basis {
    at: usize,
    kind: DeviceKind,
    scope: Scope,
    alias: Option<String>,
    is_this: bool,
    command: String,
    source: Option<String>,
}

// 그 설정에서 그 항목의 바탕입니다. 장비가 정해지지 않았거나 등록되지 않은 이름이면 None입니다(없는 것끼리는 같습니다).
fn basis(cfg: &Config, item: &ItemConfig) -> Option<Basis> {
    let name = cfg.item_device(item)?;
    let at = cfg.devices.iter().position(|device| device.name == name)?;
    let device = &cfg.devices[at];
    Some(Basis {
        at,
        kind: device.kind,
        scope: device.scope,
        alias: device.ssh.clone(),
        is_this: cfg.way_to(device) == Way::This,
        command: item.command_name().to_string(),
        source: item.source.clone(),
    })
}

// 명령 앞(before)과 뒤(after)의 설정을 items의 같은 자리끼리 견주어, 뒤에서 올려도 됨인 항목의 바탕이 앞의 같은 자리 항목의
// 바탕과 다르면(그 자리가 앞에 없어도) 그 의견을 지워 알리기만으로 돌립니다. keep의 자리는 건너뜁니다(같은 명령에 올려도 됨을
// 함께 적은 고치기). 돌린 수를 돌려줍니다. 장비와 항목을 더하는 곳은 끝에 붙이고 고치는 곳은 차례를 바꾸지 않으므로 같은
// 자리끼리 견줍니다. 옛 모양에서 옮겨 오는 항목은 적힌 항목 뒤에 붙고 의견이 없어 적힌 항목의 자리를 바꾸지 않습니다.
pub fn revert_changed(before: &Config, after: &mut Config, keep: Option<usize>) -> usize {
    let changed: Vec<usize> = after
        .items
        .iter()
        .enumerate()
        .filter(|(at, item)| Some(*at) != keep && item.opinion() == Opinion::Allow)
        .filter(|(at, item)| {
            before
                .items
                .get(*at)
                .is_none_or(|old| basis(before, old) != basis(after, item))
        })
        .map(|(at, _)| at)
        .collect();
    for at in &changed {
        after.items[*at].update = None;
    }
    changed.len()
}

// 의견이 올려도 됨인 모든 항목을, 어느 장비의 것이든 바탕이 달라졌는지와 상관없이 알리기만으로 돌립니다(update를 지움).
// 이 장비 표시를 이 기계에 처음 묶거나 묶음의 값이 바뀔 때 씁니다(설계 6.8, 가53). 돌린 수를 돌려줍니다.
pub fn revert_all(cfg: &mut Config) -> usize {
    let mut count = 0;
    for item in cfg
        .items
        .iter_mut()
        .filter(|item| item.opinion() == Opinion::Allow)
    {
        item.update = None;
        count += 1;
    }
    count
}

// 저절로 알리기만으로 돌린 의견이 있을 때 명령이 표준 오류에 찍는 줄입니다. 0이면 None입니다.
pub fn reverted_line(count: usize) -> Option<String> {
    (count > 0).then(|| {
        format!(
            "올려도 됨이던 의견 {count}개가 알리기만으로 돌아갔습니다. 다시 켜려면 system-ops item edit program <이름> --device <장비> --update allow를 쓰세요"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, DeviceEntry, ItemConfig, ItemKind};
    use crate::model::{DeviceKind, Scope};

    fn dev(name: &str, kind: DeviceKind, scope: Scope, ssh: Option<&str>) -> DeviceEntry {
        DeviceEntry {
            name: name.to_string(),
            kind,
            scope,
            ssh: ssh.map(str::to_string),
        }
    }

    // 설계 6.2의 본보기입니다. demo-book이 이 장비이고, 항목은 demo-mini의 프로그램 demo-cli입니다.
    fn demo() -> (Config, ItemConfig) {
        let devices = vec![
            dev("demo-book", DeviceKind::Pc, Scope::Personal, None),
            dev(
                "demo-mini",
                DeviceKind::Pc,
                Scope::Personal,
                Some("demo-mini-alias"),
            ),
        ];
        let cfg = Config {
            devices,
            this_device: Some("demo-book".into()),
            ..Config::default()
        };
        let mut item = ItemConfig::new(ItemKind::Program, "demo-cli");
        item.device = Some("demo-mini".into());
        item.command = Some("demo".into());
        item.source = Some("github:demo/demo-cli".into());
        (cfg, item)
    }

    #[test]
    fn revert_all_turns_every_allow_off_on_every_device() {
        let (mut cfg, cli) = demo();
        let on = |device: &str, name: &str, update: Option<&str>| {
            let mut item = ItemConfig::new(ItemKind::Program, name);
            (item.device, item.update) = (Some(device.into()), update.map(str::to_string));
            item
        };
        // 다른 장비의 것, 이 장비의 것, 등록하지 않은 장비의 것이 올려도 됨이고 하나는 알리기만이다.
        cfg.items = vec![
            ItemConfig {
                update: Some("allow".into()),
                ..cli
            },
            on("demo-book", "demo-a", Some("allow")),
            on("demo-gone", "demo-b", Some("allow")),
            on("demo-mini", "demo-c", None),
        ];
        assert_eq!(
            (
                revert_all(&mut cfg),
                cfg.items
                    .iter()
                    .all(|item| item.update.is_none() && item.opinion() == Opinion::Notify),
                revert_all(&mut cfg)
            ),
            (3, true, 0)
        );
    }

    fn printed(cfg: &Config, at: usize, item: &ItemConfig) -> PrintedValues {
        PrintedValues::of(cfg, &cfg.devices[at], item)
    }

    #[test]
    fn same_alias_devices_are_the_other_devices_with_the_very_same_written_alias() {
        fn names(cfg: &Config, at: usize) -> Vec<String> {
            same_alias_devices(cfg, &cfg.devices[at])
                .iter()
                .map(|d| d.name.clone())
                .collect()
        }
        let (mut cfg, _) = demo();
        cfg.devices.push(dev(
            "demo-legacy",
            DeviceKind::Server,
            Scope::Company,
            Some("demo-mini-alias"),
        ));
        cfg.devices.push(dev(
            "demo-upper",
            DeviceKind::Pc,
            Scope::Personal,
            Some("Demo-Mini-Alias"),
        ));
        cfg.devices.push(dev(
            "demo-twin",
            DeviceKind::Pc,
            Scope::Personal,
            Some("demo-mini-alias"),
        ));
        cfg.devices
            .push(dev("demo-empty", DeviceKind::Pc, Scope::Personal, Some("")));
        cfg.devices.push(dev(
            "demo-empty-2",
            DeviceKind::Pc,
            Scope::Personal,
            Some(""),
        ));
        // 설정의 차례이고, 저 자신과 글자가 다른 별칭은 빠진다. 별칭이 없는 장비와 빈 글끼리는 견주지 않는다.
        assert_eq!(names(&cfg, 1), ["demo-legacy", "demo-twin"]);
        assert_eq!(names(&cfg, 2), ["demo-mini", "demo-twin"]);
        assert!(names(&cfg, 0).is_empty() && names(&cfg, 5).is_empty());
        // 그 장비가 이 장비여도 적힌 별칭으로 견준다.
        cfg.this_device = Some("demo-mini".into());
        assert_eq!(names(&cfg, 1), ["demo-legacy", "demo-twin"]);
    }

    #[test]
    fn company_servers_on_alias_are_the_company_servers_with_the_very_same_written_alias() {
        fn names(cfg: &Config, at: usize) -> Vec<String> {
            company_servers_on_alias(cfg, &cfg.devices[at])
                .iter()
                .map(|d| d.name.clone())
                .collect()
        }
        let (mut cfg, _) = demo();
        // 차례는 demo-book, demo-mini(별칭 demo-mini-alias)에 이어 아래의 장비들이다.
        for (name, kind, scope, ssh) in [
            (
                "demo-legacy",
                DeviceKind::Server,
                Scope::Company,
                Some("demo-mini-alias"),
            ),
            (
                "demo-office",
                DeviceKind::Pc,
                Scope::Company,
                Some("demo-mini-alias"),
            ),
            (
                "demo-home",
                DeviceKind::Server,
                Scope::Personal,
                Some("demo-mini-alias"),
            ),
            (
                "demo-twin",
                DeviceKind::Pc,
                Scope::Personal,
                Some("demo-mini-alias"),
            ),
            (
                "demo-work",
                DeviceKind::Server,
                Scope::Company,
                Some("demo-mini-alias"),
            ),
            (
                "demo-upper",
                DeviceKind::Server,
                Scope::Personal,
                Some("Demo-Mini-Alias"),
            ),
            ("demo-empty", DeviceKind::Server, Scope::Personal, Some("")),
            ("demo-bare", DeviceKind::Server, Scope::Personal, None),
            ("demo-quiet", DeviceKind::Server, Scope::Company, None),
            ("demo-blank", DeviceKind::Server, Scope::Company, Some("")),
        ] {
            cfg.devices.push(dev(name, kind, scope, ssh));
        }
        // 회사 서버 둘을 설정의 차례로 낸다. 회사 PC, 개인 서버, 개인 PC는 별칭이 같아도 빠진다.
        assert_eq!(names(&cfg, 1), ["demo-legacy", "demo-work"]);
        assert_eq!(names(&cfg, 4), ["demo-legacy", "demo-work"]);
        // 저 자신은 제 목록에 들지 않는다.
        assert_eq!(names(&cfg, 2), ["demo-work"]);
        assert_eq!(names(&cfg, 6), ["demo-legacy"]);
        // 대소문자만 다른 별칭, 빈 글, 별칭이 없는 장비는 빈 목록이다. 빈 글의 회사 서버와 빈 글끼리도 견주지 않는다.
        for at in [0, 7, 8, 9, 10, 11] {
            assert!(names(&cfg, at).is_empty(), "{}", cfg.devices[at].name);
        }
    }

    // 회사 서버이거나, 적힌 ssh 별칭이 회사 서버에 적힌 것과 글자 그대로 같은 장비만 참이다(결정 25). 이 장비인지는 보지 않는다.
    #[test]
    fn lands_on_company_server_is_a_company_server_or_its_very_same_alias() {
        fn lands(cfg: &Config) -> Vec<bool> {
            cfg.devices
                .iter()
                .map(|d| lands_on_company_server(cfg, d))
                .collect()
        }
        let (mut cfg, _) = demo();
        cfg.devices.push(dev(
            "demo-legacy",
            DeviceKind::Server,
            Scope::Company,
            Some("demo-mini-alias"),
        ));
        cfg.devices.push(dev(
            "demo-upper",
            DeviceKind::Pc,
            Scope::Personal,
            Some("Demo-Mini-Alias"),
        ));
        cfg.devices
            .push(dev("demo-quiet", DeviceKind::Server, Scope::Company, None));
        cfg.devices.push(dev(
            "demo-work",
            DeviceKind::Server,
            Scope::Personal,
            Some("demo-work"),
        ));
        cfg.devices.push(dev(
            "demo-office",
            DeviceKind::Pc,
            Scope::Company,
            Some("demo-office"),
        ));
        assert_eq!(lands(&cfg), [false, true, true, false, true, false, false]);
        // 이 장비 demo-book에 회사 서버의 별칭을 적으면 demo-book도 참이다.
        cfg.devices[0].ssh = Some("demo-mini-alias".into());
        assert!(lands_on_company_server(&cfg, &cfg.devices[0]));
        // 이 장비가 회사 서버여도 참이다.
        cfg.this_device = Some("demo-quiet".into());
        let quiet = cfg.devices.iter().find(|d| d.name == "demo-quiet").unwrap();
        assert!(lands_on_company_server(&cfg, quiet));
    }

    #[test]
    fn unclear_is_true_for_each_of_the_five_conditions() {
        let (long, exact) = ("가".repeat(201), "가".repeat(200));
        let hits = [
            long.as_str(),
            " demo",
            "demo ",
            "de  mo",
            "de\tmo",
            "de\u{a0}mo",
            "de\u{3000}mo",
            "de\u{7}mo",
            "de\u{61c}mo",
            "de\u{200b}mo",
            "de\u{200f}mo",
            "de\u{2028}mo",
            "de\u{2029}mo",
            "de\u{202e}mo",
            "de\u{2060}mo",
            "de\u{2069}mo",
            "de\u{feff}mo",
            "de\u{ad}mo",
            "de\u{115f}mo",
            "de\u{1160}mo",
            "de\u{180e}mo",
            "de\u{206a}mo",
            "de\u{206f}mo",
            "de\u{2800}mo",
            "de\u{3164}mo",
            "de\u{ffa0}mo",
            "de\u{fff9}mo",
            "de\u{fffb}mo",
            "de\u{e0001}mo",
            "de\u{e0020}mo",
            "de\u{e007f}mo",
        ];
        hits.iter()
            .for_each(|value| assert!(unclear(value), "{value:?}"));
        let fine = [
            exact.as_str(),
            "",
            "demo",
            "de mo",
            "데모 프로그램",
            "github:demo/demo-cli",
            "demo-mini-alias",
        ];
        fine.iter()
            .for_each(|value| assert!(!unclear(value), "{value:?}"));
    }

    #[test]
    fn shown_escapes_what_unclear_looks_for_and_cuts_nothing() {
        let odd = "de\u{200b}mo\tx\u{a0}y\u{3164}z\u{e0001}";
        assert_eq!(shown(odd), "de\\u{200b}mo\\tx\\u{a0}y\\u{3164}z\\u{e0001}");
        assert_eq!(shown("데모 프로그램 demo-cli"), "데모 프로그램 demo-cli");
        assert_eq!(shown(&"가".repeat(300)).chars().count(), 300);
    }

    #[test]
    fn the_lines_are_the_design_lines() {
        let (mut cfg, item) = demo();
        let first = [
            "올려도 됨으로 둘 항목",
            "  장비: demo-mini (개발 PC · 개인)",
            "  들어가는 길: ssh 별칭 demo-mini-alias",
            "  프로그램: demo-cli",
            "  명령 낱말: demo",
            "  읽는 곳: github:demo/demo-cli",
        ];
        assert_eq!(printed(&cfg, 1, &item).lines(), first);
        // 같은 별칭의 장비가 있으면 일곱째 줄이(설정의 차례로), 그 가운데 회사 서버가 있으면 여덟째 줄이 더 붙는다.
        // 명령과 읽는 곳을 적지 않은 항목은 이름과 "적지 않음"이다.
        cfg.devices.push(dev(
            "demo-legacy",
            DeviceKind::Server,
            Scope::Company,
            Some("demo-mini-alias"),
        ));
        cfg.devices.push(dev(
            "demo-twin",
            DeviceKind::Pc,
            Scope::Personal,
            Some("demo-mini-alias"),
        ));
        let mut plain = ItemConfig::new(ItemKind::Program, "demo-cli");
        plain.device = Some("demo-mini".into());
        let more = [
            "  명령 낱말: demo-cli",
            "  읽는 곳: 적지 않음",
            "  같은 ssh 별칭(demo-mini-alias)을 쓰는 장비: demo-legacy (서버 · 회사), demo-twin (개발 PC · 개인)",
            "  회사 서버와 ssh 별칭이 같아 system-ops는 이 항목을 올리지 않습니다.",
        ];
        assert_eq!(printed(&cfg, 1, &plain).lines()[4..], more);
        // 들어가는 길의 나머지 셋: 이 장비, 다른 장비인데 별칭이 없음, 이 장비인데 별칭이 적혀 있음.
        let way = |cfg: &Config, at: usize| printed(cfg, at, &item).lines()[2].clone();
        cfg.devices
            .push(dev("demo-bare", DeviceKind::Pc, Scope::Company, None));
        assert_eq!(way(&cfg, 0), "  들어가는 길: 이 장비");
        assert_eq!(way(&cfg, 4), "  들어가는 길: ssh 별칭 없음");
        cfg.this_device = Some("demo-mini".into());
        assert_eq!(
            way(&cfg, 1),
            "  들어가는 길: 이 장비 (적힌 ssh 별칭 demo-mini-alias은 쓰지 않음)"
        );
    }

    #[test]
    fn refusal_is_the_company_alias_first_and_then_unclear_values() {
        let (mut cfg, mut item) = demo();
        assert_eq!(printed(&cfg, 1, &item).refusal(), None);
        // 같은 별칭의 장비가 회사 서버가 아니면 일곱째 줄만 찍고 막지 않는다.
        cfg.devices.push(dev(
            "demo-twin",
            DeviceKind::Server,
            Scope::Personal,
            Some("demo-mini-alias"),
        ));
        let twin = printed(&cfg, 1, &item);
        assert_eq!(
            twin.lines()[6],
            "  같은 ssh 별칭(demo-mini-alias)을 쓰는 장비: demo-twin (서버 · 개인)"
        );
        assert_eq!((twin.lines().len(), twin.refusal()), (7, None));
        // 값 가운데 어느 것이든 다섯 조건에 걸리면 막는다. 찍는 줄에는 바꿔 적은 글이 온다.
        item.command = Some("de\u{200b}mo".into());
        let odd = printed(&cfg, 1, &item);
        assert_eq!(
            (odd.lines()[4].as_str(), odd.refusal()),
            ("  명령 낱말: de\\u{200b}mo", Some(NotSaved::Unclear))
        );
        item.command = None;
        cfg.devices[2].name = "demo twin ".into(); // 일곱째 줄의 장비 이름
        assert_eq!(printed(&cfg, 1, &item).refusal(), Some(NotSaved::Unclear));
        // 둘 다 걸리면 회사 서버의 글이다.
        cfg.devices[2].scope = Scope::Company;
        assert_eq!(
            printed(&cfg, 1, &item).refusal(),
            Some(NotSaved::CompanyAlias)
        );
        // 다른 값도 하나씩 본다: 장비 이름, 항목 이름, 별칭, 읽는 곳. 그 값의 줄에는 바꿔 적은 글이 오고, 긴 글은 자르지 않는다.
        let long = format!("demo-{}", "x".repeat(196));
        assert_eq!(long.chars().count(), 201);
        type Set = fn(&mut Config, &mut ItemConfig, String);
        let cases: [(String, Set, usize, String); 7] = [
            (
                "demo-\u{200b}mini".into(),
                |cfg, _, value| cfg.devices[1].name = value,
                1,
                "  장비: demo-\\u{200b}mini (개발 PC · 개인)".into(),
            ),
            (
                "demo-\u{1b}mini".into(),
                |cfg, _, value| cfg.devices[1].name = value,
                1,
                "  장비: demo-\\u{1b}mini (개발 PC · 개인)".into(),
            ),
            (
                "demo-\u{200b}cli".into(),
                |_, item, value| item.name = value,
                3,
                "  프로그램: demo-\\u{200b}cli".into(),
            ),
            (
                long.clone(),
                |cfg, _, value| cfg.devices[1].ssh = Some(value),
                2,
                format!("  들어가는 길: ssh 별칭 {long}"),
            ),
            (
                long.clone(),
                |_, item, value| item.source = Some(value),
                5,
                format!("  읽는 곳: {long}"),
            ),
            (
                "demo-mini\u{200b}-alias".into(),
                |cfg, _, value| cfg.devices[1].ssh = Some(value),
                2,
                "  들어가는 길: ssh 별칭 demo-mini\\u{200b}-alias".into(),
            ),
            (
                "npm:de\u{200b}mo".into(),
                |_, item, value| item.source = Some(value),
                5,
                "  읽는 곳: npm:de\\u{200b}mo".into(),
            ),
        ];
        for (value, set, at, line) in cases {
            let (mut cfg, mut item) = demo();
            set(&mut cfg, &mut item, value.clone());
            let odd = printed(&cfg, 1, &item);
            assert_eq!(
                (odd.lines()[at].as_str(), odd.refusal()),
                (line.as_str(), Some(NotSaved::Unclear)),
                "{value:?}"
            );
        }
    }

    #[test]
    fn the_endings_carry_the_design_texts() {
        let texts = [
            (
                NotSaved::NoAnswer,
                "저장하지 않았습니다. y를 받지 못했습니다",
            ),
            (
                NotSaved::NotTerminal,
                "저장하지 않았습니다. 표준 입력이나 표준 오류가 터미널이 아니면 --yes가 있어야 저장합니다",
            ),
            (
                NotSaved::CompanyAlias,
                "저장하지 않았습니다. 회사 서버와 ssh 별칭이 같은 장비의 항목은 올려도 됨으로 둘 수 없습니다",
            ),
            (
                NotSaved::Unclear,
                "저장하지 않았습니다. 값에 긴 글이나 보이지 않는 글자가 있습니다",
            ),
            (
                NotSaved::Changed,
                "저장하지 않았습니다. 그사이 설정이 바뀌어 위에 찍은 값과 다릅니다. 다시 실행해 새 값을 확인하세요",
            ),
            (
                NotSaved::NoDevice,
                "이 항목의 장비가 정해지지 않아 올려도 됨으로 둘 수 없습니다. system-ops device this <이름>으로 이 장비를 먼저 정하세요",
            ),
        ];
        for (reason, text) in texts {
            // 덧붙는 줄의 표시를 씌워도 오류 줄의 글과 갈래는 그대로다.
            let (plain, marked) = (not_saved(reason, false), not_saved(reason, true));
            assert_eq!(
                (format!("{plain:#}"), format!("{marked:#}")),
                (text.to_string(), text.to_string())
            );
            assert_eq!(
                (reason_of(&plain), reason_of(&marked)),
                (Some(reason), Some(reason))
            );
            assert_eq!(
                (still_allowed(&plain), still_allowed(&marked)),
                (false, true)
            );
        }
        // 표에 있는 다른 끝(잠금을 쥐지 못함)은 글을 바꾸지 않고 표시만 씌운다.
        let busy = mark_still_allowed(anyhow::anyhow!("demo busy"));
        assert_eq!(
            (format!("{busy:#}"), still_allowed(&busy), reason_of(&busy)),
            ("demo busy".to_string(), true, None)
        );
        assert_eq!(
            STILL_ALLOWED_LINE,
            "이 항목의 의견은 올려도 됨 그대로입니다. 끄려면 --update notify를 쓰세요"
        );
    }

    #[test]
    fn the_reverted_line_counts_and_names_the_command() {
        assert_eq!(reverted_line(0), None);
        let two = "올려도 됨이던 의견 2개가 알리기만으로 돌아갔습니다. 다시 켜려면 system-ops item edit program <이름> --device <장비> --update allow를 쓰세요";
        assert_eq!(reverted_line(2).as_deref(), Some(two));
    }
}
