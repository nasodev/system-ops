// 목록이 글자로 나가는 한 곳입니다(설계 6.3.5, 6.3.6, 6.4). 저장된 목록을 차례대로 세워 200개와 24,000바이트에서 자르고,
// 고정된 꼴의 JSON 한 줄과 사람이 읽는 글 꼴로 찍습니다. 찍는 꼴은 상태 파일에 적는 꼴과 따로 지어 key를 싣지 않고, 풀이(meaning)는 찍을 때만 짓고 상태 파일에 적지 않습니다.
// 항목(items)만은 저장된 꼴 그대로 찍습니다(그 문자열도 Name, Ver, Word뿐입니다).
// 찍는 문자열은 Name, Ver, Word의 as_str이거나 이 파일과 meaning.rs에 박힌 글뿐이고, 때는 초까지의 UTC(JSON)나 넘겨받은 시간대의 시각(글 꼴)입니다.

use std::cmp::Reverse;
use std::fmt::Display;

use chrono::{DateTime, SecondsFormat, TimeZone, Utc};
use serde::Serialize;

use crate::agent::items;
use crate::agent::meaning::meaning;
use crate::agent::model::{Item, Kind, Notice, SavedList, Upgrade};
use crate::agent::notice::Built;
use crate::agent::state::secs;
use crate::config::ItemKind;
use crate::model::Severity;
use crate::update::line::EXCEPTION_TAIL;

// 저장하는 목록에 남기는 알림의 수입니다.
pub const MAX_NOTICES: usize = 200;
// JSON 한 줄의 바이트 수의 윗값입니다(upgrades만으로 넘으면 넘은 채 찍습니다).
pub const MAX_BYTES: usize = 24_000;

// 쪽지의 까닭을 묻는 길을 알리는 글 꼴의 끝 줄입니다.
const CHECK_GUIDE: &str = "쪽지의 까닭은 그 장비에서 system-ops check 를 직접 돌려 보세요";

// 쪽지 → 새 것 → 등급(urgent, high, medium, low, 없음) → 키의 차례로 세웁니다.
pub fn arrange(notices: &mut [Notice]) {
    notices.sort_by(|a, b| order(a).cmp(&order(b)));
}

fn order(notice: &Notice) -> (bool, bool, Reverse<Option<Severity>>, &str) {
    (
        notice.kind != Kind::Note,
        !notice.fresh,
        Reverse(notice.severity),
        notice.key.as_str(),
    )
}

// arrange한 뒤 앞의 max개만 남깁니다. 뺀 수를 돌려줍니다.
pub fn cut_to(notices: &mut Vec<Notice>, max: usize) -> u32 {
    arrange(notices);
    let dropped = notices.len().saturating_sub(max);
    notices.truncate(max);
    u32::try_from(dropped).unwrap_or(u32::MAX)
}

// 지은 표와 항목의 줄들을 저장할 목록으로 바꿉니다. 알림은 200개에서 자르고 뺀 수를 cut에 둡니다. uncompared는 버립니다.
// 항목은 여기서 크기에 맞춰 자르고(items::cut) 뺀 수를 items_cut에 둡니다. 찍을 때는 자르지 않습니다.
pub fn saved(built: Built, items: Vec<Item>, made_at: DateTime<Utc>, weekly: bool) -> SavedList {
    let Built {
        upgrades,
        mut notices,
        withheld,
        others,
        uncompared: _,
    } = built;
    let cut = cut_to(&mut notices, MAX_NOTICES);
    let (items, items_cut) = items::cut(items);
    SavedList {
        made_at: secs(made_at),
        weekly,
        upgrades,
        items,
        items_cut,
        notices,
        withheld,
        others,
        cut,
    }
}

// 내줄 목록입니다(내줄 때 붙인 쪽지까지).
#[derive(Clone, Debug)]
pub struct Shown {
    pub list: SavedList,
    pub last_good_check: Option<DateTime<Utc>>,
}

// 찍은 글과, 찍은 알림의 키(찍은 차례), 찍은 weekly입니다.
#[derive(Debug)]
pub struct Printed {
    pub text: String,
    pub keys: Vec<String>,
    pub weekly: bool,
}

// JSON 한 줄의 꼴입니다. 칸의 차례는 설계 6.3.6의 본보기 그대로이고, 알림의 맨 끝에 meaning이 붙습니다.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LineOut<'a> {
    schema: u32,
    made_at: String,
    last_good_check: Option<String>,
    weekly: bool,
    upgrades: Vec<UpgradeOut<'a>>,
    // 항목은 상태 파일에 적는 꼴 그대로입니다(찍지 않을 칸이 없습니다). 때만 초까지로 자릅니다.
    items: Vec<Item>,
    items_cut: u32,
    notices: Vec<NoticeOut<'a>>,
    withheld: WithheldOut,
    others: OthersOut,
    cut: u32,
}

#[derive(Serialize)]
struct UpgradeOut<'a> {
    device: &'a str,
    item: &'a str,
    from: &'a str,
    to: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    security_fix: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NoticeOut<'a> {
    kind: &'static str,
    fresh: bool,
    device: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    item: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    item_kind: Option<&'static str>,
    word: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    severity: Option<&'static str>,
    version: &'a str,
    latest: &'a str,
    since: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    meaning: Option<&'static str>,
}

#[derive(Serialize)]
struct WithheldOut {
    company: u32,
    accepted: u32,
}

#[derive(Serialize)]
struct OthersOut {
    project: u32,
    deploy: u32,
}

// 이 목록의 판 번호입니다.
const SCHEMA: u32 = 1;

// JSON 한 줄(줄바꿈 없음)입니다. 알림은 arrange의 차례로 찍고, 줄이 MAX_BYTES를 넘으면 차례의 뒤에서부터 알림을 빼며
// 뺀 수를 찍는 cut에 더합니다. upgrades와 items는 빼지 않습니다. key는 찍지 않습니다.
pub fn json_line(shown: &Shown) -> Printed {
    let list = &shown.list;
    let mut notices = list.notices.clone();
    arrange(&mut notices);
    let mut out = LineOut {
        schema: SCHEMA,
        made_at: utc(list.made_at),
        last_good_check: shown.last_good_check.map(utc),
        weekly: list.weekly,
        upgrades: list.upgrades.iter().map(upgrade_out).collect(),
        items: list.items.iter().map(item_out).collect(),
        items_cut: list.items_cut,
        notices: notices.iter().map(notice_out).collect(),
        withheld: WithheldOut {
            company: list.withheld.company,
            accepted: list.withheld.accepted,
        },
        others: OthersOut {
            project: list.others.project,
            deploy: list.others.deploy,
        },
        cut: list.cut,
    };
    let mut text = serialized(&out);
    while text.len() > MAX_BYTES && !out.notices.is_empty() {
        out.notices.pop();
        out.cut = out.cut.saturating_add(1);
        text = serialized(&out);
    }
    let keys = notices
        .iter()
        .take(out.notices.len())
        .map(|notice| notice.key.clone())
        .collect();
    Printed {
        text,
        keys,
        weekly: list.weekly,
    }
}

fn serialized(out: &LineOut) -> String {
    // 칸은 글, 수, 참거짓뿐이라 풀어 쓰기가 실패하지 않습니다.
    serde_json::to_string(out).expect("목록의 JSON을 짓지 못했습니다")
}

fn upgrade_out(upgrade: &Upgrade) -> UpgradeOut<'_> {
    UpgradeOut {
        device: upgrade.device.as_str(),
        item: upgrade.item.as_str(),
        from: upgrade.from.as_str(),
        to: upgrade.to.as_str(),
        security_fix: upgrade.security_fix,
    }
}

fn item_out(item: &Item) -> Item {
    let mut item = item.clone();
    item.told = item.told.map(secs);
    if let Some(last) = item.last.as_mut() {
        last.at = secs(last.at);
    }
    if let Some(order) = item.order.as_mut() {
        order.at = secs(order.at);
    }
    item
}

fn notice_out(notice: &Notice) -> NoticeOut<'_> {
    NoticeOut {
        kind: kind_word(notice.kind),
        fresh: notice.fresh,
        device: notice.device.as_str(),
        item: notice.item.as_ref().map(|item| item.as_str()),
        item_kind: notice.item_kind.map(item_kind_word),
        word: notice.word.as_str(),
        severity: notice.severity.map(severity_word),
        version: notice.version.as_str(),
        latest: notice.latest.as_str(),
        since: utc(notice.since),
        count: notice.count,
        meaning: meaning(
            notice.kind,
            notice.word.as_str(),
            notice.hands.as_str(),
            notice.why.as_str(),
        ),
    }
}

// 초까지의 UTC(`2026-12-21T07:03:10Z`)입니다.
pub(crate) fn utc(t: DateTime<Utc>) -> String {
    secs(t).to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn kind_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Newer => "newer",
        Kind::Ended => "ended",
        Kind::Unfit => "unfit",
        Kind::Unread => "unread",
        Kind::Failed => "failed",
        Kind::Plan => "plan",
        Kind::Device => "device",
        Kind::Item => "item",
        Kind::Lookup => "lookup",
        Kind::Note => "note",
        Kind::Vuln => "vuln",
    }
}

fn item_kind_word(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Program => "program",
        ItemKind::Tool => "tool",
        ItemKind::ClaudePlugin => "claude-plugin",
        ItemKind::Marketplace => "marketplace",
        ItemKind::Skill => "skill",
    }
}

pub(crate) fn severity_word(severity: Severity) -> &'static str {
    match severity {
        Severity::Low => "low",
        Severity::Medium => "medium",
        Severity::High => "high",
        Severity::Urgent => "urgent",
    }
}

// 넘겨받은 시간대의 `M월 D일 HH:MM`입니다.
pub fn stamp<Tz: TimeZone>(t: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    t.with_timezone(tz).format("%-m월 %-d일 %H:%M").to_string()
}

// 사람이 읽는 글 꼴입니다. 줄을 `\n`으로 잇고 끝에 줄바꿈을 두지 않습니다. 알림은 arrange의 차례로 적고 자르지 않습니다.
pub fn text<Tz: TimeZone>(shown: &Shown, last_told: Option<DateTime<Utc>>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    let list = &shown.list;
    let when = |t: Option<DateTime<Utc>>| match t {
        Some(t) => stamp(t, tz),
        None => "없음".to_string(),
    };
    let mut lines = vec![
        format!("만든 때: {}", stamp(list.made_at, tz)),
        format!("마지막으로 잘 끝난 점검: {}", when(shown.last_good_check)),
        format!("마지막으로 알린 때: {}", when(last_told)),
    ];
    if list.weekly {
        lines.push("주간 요약 차례".to_string());
    }
    lines.push(format!("올릴 것 {}개", list.upgrades.len()));
    for upgrade in &list.upgrades {
        let tail = if upgrade.security_fix {
            format!(" ({EXCEPTION_TAIL})")
        } else {
            String::new()
        };
        lines.push(format!(
            "  {} {}: {} → {}{tail}",
            upgrade.device.as_str(),
            upgrade.item.as_str(),
            upgrade.from.as_str(),
            upgrade.to.as_str()
        ));
    }
    // 싣지도 자르지도 않았으면 묶음째 적지 않습니다.
    if !list.items.is_empty() || list.items_cut > 0 {
        lines.push(format!("새 버전이 있는 것 {}개", list.items.len()));
        lines.extend(list.items.iter().map(item_text));
        if list.items_cut > 0 {
            lines.push(format!("  싣지 못한 것 {}개", list.items_cut));
        }
    }
    let mut notices = list.notices.clone();
    arrange(&mut notices);
    let fresh = notices.iter().filter(|notice| notice.fresh).count();
    lines.push(format!("알림 {}개 (새 것 {fresh}개)", notices.len()));
    for notice in &notices {
        lines.push(notice_text(notice, tz));
    }
    lines.push(format!(
        "싣지 않은 것: 회사 쪽 {}, 수용 {}, 프로젝트 결과 {}, 떠 있는 것 {}, 잘림 {}",
        list.withheld.company,
        list.withheld.accepted,
        list.others.project,
        list.others.deploy,
        list.cut
    ));
    lines.push(CHECK_GUIDE.to_string());
    lines.join("\n")
}

// 항목 한 줄입니다. 오른쪽 버전은 latest이고, 없으면 settled, 그것도 없으면 fix입니다.
fn item_text(item: &Item) -> String {
    let newer = [&item.latest, &item.settled, &item.fix]
        .into_iter()
        .flatten()
        .next()
        .map_or("", |cell| cell.version.as_str());
    let mut line = format!(
        "  {} {}: {} → {newer}",
        item.device.as_str(),
        item.item.as_str(),
        item.version.as_str()
    );
    match &item.settled {
        Some(settled) if item.no_wait() => {
            line.push_str(&format!(" (기다리지 않음 {})", settled.version.as_str()));
        }
        Some(settled) => {
            line.push_str(&format!(" (3일이 지난 것 {})", settled.version.as_str()));
        }
        None if item.no_wait() => line.push_str(" (기다리지 않음)"),
        None => {}
    }
    if item.hands.as_str() == "notify" {
        line.push_str(" (안내만)");
    }
    line
}

// 알림 한 줄입니다. 빈칸 둘 뒤에 있는 것만 빈칸 하나로 잇습니다.
fn notice_text<Tz: TimeZone>(notice: &Notice, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    let mut parts: Vec<String> = Vec::new();
    if notice.fresh {
        parts.push("새".to_string());
    }
    parts.push(kind_word(notice.kind).to_string());
    let mut put = |part: &str| {
        if !part.is_empty() {
            parts.push(part.to_string());
        }
    };
    put(notice.device.as_str());
    put(notice.item.as_ref().map_or("", |item| item.as_str()));
    put(notice.word.as_str());
    match (notice.version.as_str(), notice.latest.as_str()) {
        ("", latest) => put(latest),
        (version, "") => put(version),
        (version, latest) => put(&format!("{version} → {latest}")),
    }
    if let Some(count) = notice.count {
        parts.push(format!("{count}개"));
    }
    parts.push(format!("({}부터)", stamp(notice.since, tz)));
    format!("  {}", parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::model::{
        Cell, Handed, Item, Kind, Last, Name, NoteWord, Notice, Others, SavedList, Upgrade, Ver,
        VulnCell, VulnFacts, Withheld, Word,
    };
    use crate::agent::notice::{Built, given_note, note};
    use crate::{config::ItemKind, model::Severity};
    use chrono::{DateTime, Utc};
    use std::collections::BTreeSet;
    const EXAMPLE: &str = r#"{"schema":1,"madeAt":"2026-12-21T07:03:10Z","lastGoodCheck":"2026-12-21T07:02:55Z","weekly":false,"upgrades":[{"device":"demo-server","item":"demo-cli","from":"1.2.3","to":"1.2.5"}],"items":[],"itemsCut":0,"notices":[{"kind":"newer","fresh":true,"device":"demo-mini","item":"claude","itemKind":"program","word":"behind","severity":"low","version":"2.1.0","latest":"2.1.4","since":"2026-12-19T07:01:30Z","meaning":"깔린 버전이 뒤처졌고, 안내만이라 올리지 않습니다"}],"withheld":{"company":2,"accepted":0},"others":{"project":3,"deploy":0},"cut":0}"#;
    // 설계 4.1절의 본보기의 항목에서 별칭을 뺀 것입니다(두 봇 설계 덧글 3.2절). 넘겨 기다리는 것이 있으면 told 뒤에 ORDER가 붙습니다.
    const ORDER: &str = r#","order":{"to":"1.2.4","why":"urgent","at":"2099-01-05T07:10:00Z"}"#;
    const ITEM: &str = r#"{"device":"demo-home","item":"demo-cli","deviceKind":"server","reach":"ssh","hands":"install","install":"npm-global","method":"run","daemon":false,"version":"1.2.3","latest":{"version":"1.3.0","ageHours":5,"malicious":"clean"},"settled":null,"fix":{"version":"1.2.4","ageHours":9,"malicious":"clean"},"vuln":{"count":1,"severity":"high","exploited":true,"malicious":false,"partial":false},"last":null,"opinion":"notify","told":null}"#;
    const GUIDE: &str = "쪽지의 까닭은 그 장비에서 system-ops check 를 직접 돌려 보세요";
    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }
    fn n(key: &str, kind: Kind, fresh: bool, severity: Option<Severity>) -> Notice {
        Notice {
            key: key.into(),
            kind,
            fresh,
            device: Name::of("demo-mini"),
            item: Some(Name::of("claude")),
            item_kind: Some(ItemKind::Program),
            word: Word::fixed("behind"),
            severity,
            version: Ver::of(Some("2.1.0")),
            latest: Ver::of(Some("2.1.4")),
            since: at("2026-12-19T07:01:30Z"),
            count: None,
            hands: Word::none(),
            why: Word::none(),
        }
    }
    fn with(notices: Vec<Notice>) -> Shown {
        let upgrade = Upgrade {
            device: Name::of("demo-server"),
            item: Name::of("demo-cli"),
            from: Ver::of(Some("1.2.3")),
            to: Ver::of(Some("1.2.5")),
            security_fix: false,
        };
        Shown {
            list: SavedList {
                made_at: at("2026-12-21T07:03:10Z"),
                weekly: false,
                upgrades: vec![upgrade],
                items: vec![],
                items_cut: 0,
                notices,
                withheld: Withheld {
                    company: 2,
                    accepted: 0,
                },
                others: Others {
                    project: 3,
                    deploy: 0,
                },
                cut: 0,
            },
            last_good_check: Some(at("2026-12-21T07:02:55Z")),
        }
    }
    fn example() -> Shown {
        with(vec![n(
            "newer:demo-mini/claude:behind",
            Kind::Newer,
            true,
            Some(Severity::Low),
        )])
    }
    fn cell(version: &str, age_hours: u32) -> Cell {
        Cell {
            version: Ver::of(Some(version)),
            age_hours: Some(age_hours),
            malicious: Word::fixed("clean"),
        }
    }
    // ITEM이 말하는 항목입니다.
    fn demo_item() -> Item {
        Item {
            device: Name::of("demo-home"),
            item: Name::of("demo-cli"),
            device_kind: Word::fixed("server"),
            reach: Word::fixed("ssh"),
            hands: Word::fixed("install"),
            why: None,
            install: Word::fixed("npm-global"),
            method: Word::fixed("run"),
            daemon: false,
            version: Ver::of(Some("1.2.3")),
            latest: Some(cell("1.3.0", 5)),
            settled: None,
            fix: Some(cell("1.2.4", 9)),
            vuln: Some(VulnCell::Known(VulnFacts {
                count: 1,
                severity: Word::fixed("high"),
                exploited: Some(true),
                malicious: false,
                partial: false,
            })),
            last: None,
            opinion: Word::fixed("notify"),
            wait_hours: None,
            told: None,
            order: None,
        }
    }
    fn with_items(items: Vec<Item>) -> Shown {
        let mut shown = example();
        shown.list.items = items;
        shown
    }
    fn unchecked() -> Notice {
        Notice {
            item: None,
            item_kind: None,
            word: Word::fixed("items-unchecked"),
            version: Ver::of(None),
            latest: Ver::of(None),
            count: Some(2),
            ..n(
                "device:demo-mini:items-unchecked",
                Kind::Device,
                false,
                None,
            )
        }
    }
    fn long(count: usize) -> Vec<Notice> {
        (0..count)
            .map(|i| Notice {
                device: Name::of(&"가".repeat(200)),
                ..n(&format!("newer:demo-{i:03}"), Kind::Newer, false, None)
            })
            .collect()
    }
    fn planted() -> Shown {
        Shown {
            list: saved(
                crate::agent::notice::tests::planted_built(),
                vec![],
                at("2026-12-21T07:03:10Z"),
                false,
            ),
            last_good_check: None,
        }
    }
    fn parsed(shown: &Shown) -> (Printed, serde_json::Value) {
        let printed = json_line(shown);
        let value = serde_json::from_str(&printed.text).unwrap();
        (printed, value)
    }
    fn kst() -> chrono::FixedOffset {
        chrono::FixedOffset::east_opt(9 * 3600).unwrap()
    }

    #[test]
    fn a_security_fix_is_marked_in_both_forms() {
        let mut shown = example();
        shown.list.upgrades[0].security_fix = true;
        let (_, json) = parsed(&shown);
        assert_eq!(json["upgrades"][0]["security_fix"], true);
        let printed = text(&shown, None, &kst());
        assert!(
            printed.lines().any(|line| line
                == "  demo-server demo-cli: 1.2.3 → 1.2.5 (보안 패치라 3일을 기다리지 않음)"),
            "{printed}"
        );
        // 아니면 칸이 없고 줄에 꼬리가 없다
        let plain = example();
        let (_, json) = parsed(&plain);
        assert!(json["upgrades"][0].get("security_fix").is_none());
        assert!(
            text(&plain, None, &kst())
                .lines()
                .any(|line| line == "  demo-server demo-cli: 1.2.3 → 1.2.5")
        );
    }

    #[test]
    fn the_json_line_is_the_design_example_letter_for_letter() {
        let printed = json_line(&example());
        assert_eq!(
            (printed.text.as_str(), printed.keys, printed.weekly),
            (
                EXAMPLE,
                vec!["newer:demo-mini/claude:behind".to_string()],
                false
            )
        );
    }

    #[test]
    fn the_item_line_is_the_design_example_letter_for_letter() {
        let handed = |at: DateTime<Utc>| Item {
            order: Some(Handed {
                to: Ver::of(Some("1.2.4")),
                why: Word::fixed("urgent"),
                at,
            }),
            ..demo_item()
        };
        let whole = at("2099-01-05T07:10:00Z");
        let with_order = format!("{}{ORDER}}}", ITEM.strip_suffix('}').unwrap());
        for (item, line) in [
            (demo_item(), ITEM.to_string()),
            (handed(whole), with_order.clone()),
        ] {
            let printed = json_line(&with_items(vec![item.clone()]));
            assert!(
                printed
                    .text
                    .contains(&format!(r#""items":[{line}],"itemsCut":0,"notices":["#)),
                "{}",
                printed.text
            );
            // 저장했다 읽어도 같은 줄이다
            assert_eq!(serde_json::from_str::<Item>(&line).unwrap(), item);
        }
        // 넘긴 때의 초 아래는 찍지 않는다
        let fine = whole + chrono::Duration::milliseconds(987);
        let printed = json_line(&with_items(vec![handed(fine)])).text;
        assert!(printed.contains(&with_order), "{printed}");
    }

    #[test]
    fn a_no_wait_item_prints_its_wait_in_both_forms() {
        let on = Item {
            wait_hours: Some(0),
            ..demo_item()
        };
        let line = ITEM.replace(
            r#""opinion":"notify","#,
            r#""opinion":"notify","waitHours":0,"#,
        );
        assert_ne!(line, ITEM);
        let printed = json_line(&with_items(vec![on.clone()])).text;
        assert!(printed.contains(&line), "{printed}");
        assert_eq!(serde_json::from_str::<Item>(&line).unwrap(), on);
        assert_eq!(
            item_text(&on),
            "  demo-home demo-cli: 1.2.3 → 1.3.0 (기다리지 않음)"
        );
        let ready = Item {
            settled: Some(cell("1.3.0", 5)),
            ..on
        };
        assert_eq!(
            item_text(&ready),
            "  demo-home demo-cli: 1.2.3 → 1.3.0 (기다리지 않음 1.3.0)"
        );
        let told = Item {
            hands: Word::fixed("notify"),
            ..ready
        };
        assert_eq!(
            item_text(&told),
            "  demo-home demo-cli: 1.2.3 → 1.3.0 (기다리지 않음 1.3.0) (안내만)"
        );
    }

    // 없는 칸(order, why)은 칸째 빠지고, 낱말뿐인 취약점은 낱말로, 때는 초까지의 UTC로 나간다. 저장했다 읽어도 같다.
    #[test]
    fn an_item_that_is_only_told_prints_why_and_no_order() {
        let fine = at("2026-12-20T16:03:10.987+09:00");
        let item = Item {
            order: None,
            hands: Word::fixed("notify"),
            why: Some(Word::fixed("held")),
            vuln: Some(VulnCell::Word(Word::fixed("unread"))),
            last: Some(Last {
                to: Ver::of(Some("1.3.0")),
                result: Word::fixed("failed"),
                by: Word::fixed("bot"),
                at: fine,
                early: true,
            }),
            told: Some(fine),
            ..demo_item()
        };
        let line = json_line(&with_items(vec![item.clone()])).text;
        for part in [
            r#""reach":"ssh","hands":"notify","why":"held","install":"npm-global""#,
            r#""vuln":"unread","last":{"to":"1.3.0","result":"failed","by":"bot","at":"2026-12-20T07:03:10Z","early":true},"opinion":"notify","told":"2026-12-20T07:03:10Z"}],"itemsCut":0"#,
        ] {
            assert!(line.contains(part), "{line}");
        }
        let kept = serde_json::to_string(&item).unwrap();
        assert_eq!(serde_json::from_str::<Item>(&kept).unwrap(), item);
    }

    // 자르는 것은 저장할 때이고 뺀 수가 남는다. 찍을 때는 자르지 않는다: 24,000을 넘으면 알림을 뺀다.
    #[test]
    fn items_are_cut_when_saved_and_not_when_printed() {
        let many = vec![demo_item(); 60];
        let list = saved(
            Built::default(),
            many.clone(),
            at("2026-12-21T07:03:10Z"),
            false,
        );
        assert!(
            !list.items.is_empty()
                && list.items_cut > 0
                && list.items.len() + usize::try_from(list.items_cut).unwrap() == 60,
            "{} {}",
            list.items.len(),
            list.items_cut
        );
        let mut shown = with(long(3));
        (shown.list.items, shown.list.items_cut) = (many, 7);
        let (printed, value) = parsed(&shown);
        assert_eq!(
            (
                value["items"].as_array().unwrap().len(),
                &value["itemsCut"],
                value["notices"].as_array().unwrap().len(),
                &value["cut"]
            ),
            (60, &serde_json::json!(7), 0, &serde_json::json!(3))
        );
        assert!(printed.text.len() > MAX_BYTES);
    }

    #[test]
    fn the_key_is_never_printed() {
        let shown = with(vec![
            n("demo-key-newer", Kind::Newer, true, None),
            given_note(NoteWord::Late, at("2026-12-21T07:03:10Z")),
            note(NoteWord::Late, at("2026-12-20T07:00:00Z")),
        ]);
        for out in [json_line(&shown).text, text(&shown, None, &chrono::Utc)] {
            assert!(
                !out.contains("key")
                    && !out.contains("given:")
                    && !out.contains("note:")
                    && !out.contains('@'),
                "{out}"
            );
        }
    }

    #[test]
    fn absent_fields_are_left_out() {
        let bare = Notice {
            item: None,
            item_kind: None,
            ..n("device:demo-mini:unreachable", Kind::Device, false, None)
        };
        assert!(json_line(&with(vec![bare])).text.contains(r#""notices":[{"kind":"device","fresh":false,"device":"demo-mini","word":"behind","version":"2.1.0","latest":"2.1.4","since":"2026-12-19T07:01:30Z"}]"#));
    }

    #[test]
    fn a_note_prints_an_empty_device_and_its_word() {
        assert!(json_line(&with(vec![given_note(NoteWord::Late, at("2026-12-21T07:03:10Z"))])).text.contains(r#""notices":[{"kind":"note","fresh":true,"device":"","word":"late","version":"","latest":"","since":"2026-12-21T07:03:10Z","meaning":"시간이 모자라 올릴 것을 고르지 못했거나 일부 항목의 사실을 읽지 못했을 수 있습니다"}]"#));
    }

    #[test]
    fn a_notice_prints_the_text_of_its_own_hands() {
        let newer = |hands: &'static str, why: &'static str| Notice {
            hands: Word::fixed(hands),
            why: Word::fixed(why),
            ..n("program:demo-mini/claude:behind", Kind::Newer, true, None)
        };
        for (hands, why, meaning) in [
            (
                "install",
                "",
                "깔린 버전이 뒤처졌고, 봇이 급하다고 보면 바로, 아니면 나온 지 3일이 지난 버전을 올립니다",
            ),
            (
                "notify",
                "held",
                "깔린 버전이 뒤처졌고, 안내만으로 잠가 두어 봇이 올리지 않습니다",
            ),
            (
                "notify",
                "runtime",
                "깔린 버전이 뒤처졌고, 런타임은 기본이 안내만이라 봇이 올리지 않습니다",
            ),
        ] {
            let line = json_line(&with(vec![newer(hands, why)])).text;
            assert!(
                line.contains(&format!(r#""meaning":"{meaning}"}}]"#)),
                "{line}"
            );
        }
        // 옛 상태 파일의 줄에는 두 칸이 없고, 전의 글이다
        let saved = serde_json::to_string(&n(
            "program:demo-mini/claude:behind",
            Kind::Newer,
            true,
            None,
        ))
        .unwrap();
        assert!(
            !saved.contains("hands") && !saved.contains("why"),
            "{saved}"
        );
        let old: Notice = serde_json::from_str(&saved).unwrap();
        let line = json_line(&with(vec![old])).text;
        assert!(
            line.contains(r#""meaning":"깔린 버전이 뒤처졌고, 안내만이라 올리지 않습니다"}]"#),
            "{line}"
        );
    }

    #[test]
    fn items_unchecked_prints_its_count() {
        assert!(json_line(&with(vec![unchecked()])).text.contains(r#""device":"demo-mini","word":"items-unchecked","version":"","latest":"","since":"2026-12-19T07:01:30Z","count":2,"meaning":"다른 장비에 등록해 점검하지 않는 도구나 플러그인이 있습니다"}]"#));
    }

    #[test]
    fn the_meaning_is_the_last_field_and_is_left_out_for_an_unknown_word() {
        let vuln = |word: Word| Notice {
            word,
            count: Some(2),
            ..n(
                "vuln:demo-mini/claude:urgent:0123abcd",
                Kind::Vuln,
                true,
                Some(Severity::Urgent),
            )
        };
        let line = json_line(&with(vec![vuln(Word::fixed("malicious"))])).text;
        assert!(
            line.contains(r#""count":2,"meaning":"깔린 버전이 악성으로 알려져, 지우고 그 장비에서 쓰던 비밀값을 바꿔야 합니다"}]"#),
            "{line}"
        );
        let shown = with(vec![vuln(Word::fixed("demo-word"))]);
        let line = json_line(&shown).text;
        assert!(
            line.contains(r#""count":2}]"#) && !line.contains("meaning"),
            "{line}"
        );
        // 상태 파일에 적는 꼴과 사람이 읽는 글 꼴에는 없다
        let shown = with(vec![vuln(Word::fixed("malicious"))]);
        for out in [
            serde_json::to_string(&shown.list).unwrap(),
            text(&shown, None, &kst()),
        ] {
            assert!(!out.contains("meaning") && !out.contains("비밀값"), "{out}");
        }
    }

    #[test]
    fn last_good_check_is_null_when_there_is_none() {
        let line = json_line(&Shown {
            last_good_check: None,
            ..example()
        })
        .text;
        assert!(
            line.starts_with(r#"{"schema":1,"madeAt":"2026-12-21T07:03:10Z","lastGoodCheck":null,"weekly":false,"#),
            "{line}"
        );
    }

    #[test]
    fn times_print_in_utc_to_the_second() {
        let (fine, mut shown) = (at("2026-12-21T16:03:10.987+09:00"), example());
        (
            shown.list.made_at,
            shown.last_good_check,
            shown.list.notices[0].since,
        ) = (fine, Some(fine), fine);
        let line = json_line(&shown).text;
        assert!(
            line.matches("\"2026-12-21T07:03:10Z\"").count() == 3
                && !line.contains("987")
                && !line.contains("+09"),
            "{line}"
        );
    }

    #[test]
    fn the_order_is_notes_then_fresh_then_severity_then_key() {
        use Severity::{High, Low, Medium, Urgent};
        let mut notices = [
            n("d", Kind::Newer, false, None),
            n("b", Kind::Newer, false, Some(Low)),
            n("f", Kind::Unread, true, None),
            note(NoteWord::Late, at("2026-12-20T07:00:00Z")),
            n("a", Kind::Item, false, Some(Low)),
            n("c", Kind::Ended, true, Some(Medium)),
            n("e", Kind::Newer, false, Some(High)),
            given_note(NoteWord::Stale, at("2026-12-21T07:03:10Z")),
            n("g", Kind::Newer, true, Some(High)),
            n("h", Kind::Newer, true, Some(Urgent)),
        ];
        arrange(&mut notices);
        assert_eq!(
            notices.iter().map(|x| x.key.as_str()).collect::<Vec<_>>(),
            [
                "given:stale",
                "note:late@2026-12-20T07:00:00Z",
                "h",
                "g",
                "c",
                "f",
                "e",
                "a",
                "b",
                "d"
            ]
        );
    }

    #[test]
    fn the_saved_list_keeps_200_notices_and_counts_the_rest() {
        let notices: Vec<Notice> = (0..201)
            .rev()
            .map(|i| n(&format!("newer:demo-{i:03}"), Kind::Newer, i == 200, None))
            .collect();
        let built = Built {
            upgrades: vec![],
            notices,
            withheld: Withheld {
                company: 2,
                accepted: 1,
            },
            others: Others {
                project: 3,
                deploy: 4,
            },
            uncompared: BTreeSet::from(["demo-book/tool/demo-tools".to_string()]),
        };
        let list = saved(built, vec![], at("2026-12-21T07:03:10.500Z"), true);
        assert_eq!(
            (list.notices.len(), list.cut, list.weekly, list.made_at),
            (MAX_NOTICES, 1, true, at("2026-12-21T07:03:10Z"))
        );
        assert_eq!(
            (
                list.notices[0].key.as_str(),
                list.notices[199].key.as_str(),
                list.withheld,
                list.others
            ),
            (
                "newer:demo-200",
                "newer:demo-198",
                Withheld {
                    company: 2,
                    accepted: 1
                },
                Others {
                    project: 3,
                    deploy: 4
                }
            )
        );
        let mut few = vec![
            n("b", Kind::Newer, false, None),
            n("a", Kind::Newer, false, None),
        ];
        assert_eq!((cut_to(&mut few, 1), few[0].key.as_str()), (1, "a"));
    }

    #[test]
    fn the_json_line_stays_inside_24000_bytes() {
        let mut shown = with(long(200));
        shown.list.cut = 7;
        let (printed, value) = parsed(&shown);
        let kept = value["notices"].as_array().unwrap().len();
        assert!(
            printed.text.len() <= MAX_BYTES && kept > 0 && kept < 200,
            "{} {kept}",
            printed.text.len()
        );
        assert_eq!(value["cut"], serde_json::json!(7 + 200 - kept));
        // 윗값은 24,000바이트이고, 이 알림들로는 28개가 남습니다(하나를 더 실으면 그 값을 넘습니다).
        assert_eq!(MAX_BYTES, 24_000);
        assert_eq!(kept, 28);
    }

    #[test]
    fn an_urgent_vuln_notice_survives_the_cut() {
        let key = "vuln:demo-mini/claude:urgent:0123abcd";
        // 새 것인 높음 200개와 긴급 vuln 하나: 200개 자르기와 24,000바이트 자르기를 모두 지난다
        let given = |fresh: bool| {
            let mut notices: Vec<Notice> = long(MAX_NOTICES)
                .into_iter()
                .map(|one| Notice {
                    fresh: true,
                    severity: Some(Severity::High),
                    ..one
                })
                .collect();
            notices.push(Notice {
                word: Word::fixed("no-fix"),
                count: Some(1),
                ..n(key, Kind::Vuln, fresh, Some(Severity::Urgent))
            });
            let built = Built {
                notices,
                ..Built::default()
            };
            let list = saved(built, vec![], at("2026-12-21T07:03:10Z"), false);
            assert_eq!((list.notices.len(), list.cut), (MAX_NOTICES, 1));
            parsed(&Shown {
                list,
                last_good_check: None,
            })
        };
        let (printed, value) = given(true);
        let kept = printed.keys.len();
        assert!(
            printed.text.len() <= MAX_BYTES && kept > 1 && kept < MAX_NOTICES,
            "{kept}"
        );
        assert_eq!(printed.keys[0], key);
        assert_eq!(
            (&value["notices"][0]["kind"], &value["cut"]),
            (
                &serde_json::json!("vuln"),
                &serde_json::json!(1 + MAX_NOTICES - kept)
            )
        );
        // 이미 알린 날(새 것이 아님)에는 새 알림들 뒤에 서서 잘린다
        assert!(!given(false).0.keys.contains(&key.to_string()));
    }

    #[test]
    fn upgrades_are_never_cut() {
        let mut shown = with(long(3));
        shown.list.upgrades = (0..120)
            .map(|i| Upgrade {
                device: Name::of(&"가".repeat(100)),
                item: Name::of(&format!("demo-{i}")),
                from: Ver::of(Some("1.2.3")),
                to: Ver::of(Some("1.2.5")),
                security_fix: false,
            })
            .collect();
        let (printed, value) = parsed(&shown);
        assert_eq!(
            (
                value["upgrades"].as_array().unwrap().len(),
                value["notices"].as_array().unwrap().len(),
                &value["cut"],
                printed.keys.len()
            ),
            (120, 0, &serde_json::json!(3), 0)
        );
        assert!(printed.text.len() > MAX_BYTES);
    }

    #[test]
    fn printed_keys_are_those_of_the_printed_notices_only() {
        let (printed, value) = parsed(&with(long(200)));
        let kept = value["notices"].as_array().unwrap().len();
        assert_eq!(
            (kept < 200, printed.keys),
            (
                true,
                (0..kept)
                    .map(|i| format!("newer:demo-{i:03}"))
                    .collect::<Vec<_>>()
            )
        );
    }

    #[test]
    fn a_sentence_in_any_device_field_never_reaches_the_json_line() {
        for out in [json_line(&planted()).text, text(&planted(), None, &kst())] {
            assert!(
                out.contains("gh") && !out.contains("planted") && !out.contains("ignore"),
                "{out}"
            );
        }
    }

    #[test]
    fn a_config_name_with_control_characters_is_rewritten() {
        let shown = with(vec![Notice {
            device: Name::of("demo\n-mini"),
            item: Some(Name::of("cla\u{202e}ude")),
            ..n("k", Kind::Newer, true, None)
        }]);
        assert!(
            json_line(&shown)
                .text
                .contains(r#""device":"demo\\n-mini","item":"cla\\u{202e}ude""#)
        );
        assert!(
            text(&shown, None, &kst()).contains(r"  새 newer demo\n-mini cla\u{202e}ude behind")
        );
    }

    #[test]
    fn a_version_outside_the_rule_prints_as_empty() {
        assert!(json_line(&planted()).text.contains(r#""item":"gh","itemKind":"program","word":"behind","severity":"low","version":"","latest":"","#));
    }

    #[test]
    fn the_json_line_is_one_line_that_parses_back() {
        let odd = Notice {
            device: Name::of("demo\n-mini\u{2028}"),
            ..n("k", Kind::Newer, true, None)
        };
        let (printed, value) = parsed(&with(vec![
            odd,
            given_note(NoteWord::Stale, at("2026-12-21T07:03:10Z")),
        ]));
        assert!(!printed.text.contains(['\n', '\r', '\u{2028}']));
        assert_eq!(
            (
                &value["schema"],
                value["notices"].as_array().unwrap().len(),
                &value["upgrades"][0]["to"]
            ),
            (&serde_json::json!(1), 2, &serde_json::json!("1.2.5"))
        );
    }

    #[test]
    fn the_text_form_lists_upgrades_notices_and_counts() {
        let mut shown = with(vec![
            unchecked(),
            n(
                "newer:demo-mini/claude:behind",
                Kind::Newer,
                false,
                Some(Severity::Low),
            ),
        ]);
        (
            shown.list.withheld.accepted,
            shown.list.others.deploy,
            shown.list.cut,
        ) = (1, 4, 5);
        shown.list.items = vec![
            demo_item(),
            Item {
                item: Name::of("demo-tool"),
                hands: Word::fixed("notify"),
                why: Some(Word::fixed("held")),
                settled: Some(cell("1.2.9", 80)),
                ..demo_item()
            },
            Item {
                item: Name::of("demo-old"),
                latest: None,
                settled: Some(cell("1.2.9", 80)),
                ..demo_item()
            },
            Item {
                item: Name::of("demo-fix"),
                latest: None,
                ..demo_item()
            },
        ];
        shown.list.items_cut = 6;
        let lines = [
            "만든 때: 12월 21일 16:03",
            "마지막으로 잘 끝난 점검: 12월 21일 16:02",
            "마지막으로 알린 때: 12월 20일 16:05",
            "올릴 것 1개",
            "  demo-server demo-cli: 1.2.3 → 1.2.5",
            "새 버전이 있는 것 4개",
            "  demo-home demo-cli: 1.2.3 → 1.3.0",
            "  demo-home demo-tool: 1.2.3 → 1.3.0 (3일이 지난 것 1.2.9) (안내만)",
            "  demo-home demo-old: 1.2.3 → 1.2.9 (3일이 지난 것 1.2.9)",
            "  demo-home demo-fix: 1.2.3 → 1.2.4",
            "  싣지 못한 것 6개",
            "알림 2개 (새 것 0개)",
            "  newer demo-mini claude behind 2.1.0 → 2.1.4 (12월 19일 16:01부터)",
            "  device demo-mini items-unchecked 2개 (12월 19일 16:01부터)",
            "싣지 않은 것: 회사 쪽 2, 수용 1, 프로젝트 결과 3, 떠 있는 것 4, 잘림 5",
            GUIDE,
        ];
        assert_eq!(
            text(&shown, Some(at("2026-12-20T07:05:00Z")), &kst()),
            lines.join("\n")
        );
    }

    #[test]
    fn the_text_form_marks_fresh_and_weekly_and_ends_with_the_check_guide() {
        let mut shown = Shown {
            last_good_check: None,
            ..example()
        };
        (shown.list.weekly, shown.list.upgrades) = (true, vec![]);
        shown.list.notices.push(Notice {
            word: Word::none(),
            version: Ver::of(None),
            ..n("ended:demo-mini/node", Kind::Ended, false, None)
        });
        let out = text(&shown, None, &kst());
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines[1..8],
            [
                "마지막으로 잘 끝난 점검: 없음",
                "마지막으로 알린 때: 없음",
                "주간 요약 차례",
                "올릴 것 0개",
                "알림 2개 (새 것 1개)",
                "  새 newer demo-mini claude behind 2.1.0 → 2.1.4 (12월 19일 16:01부터)",
                "  ended demo-mini claude 2.1.4 (12월 19일 16:01부터)"
            ]
        );
        assert_eq!((lines.len(), lines[9]), (10, GUIDE));
    }

    #[test]
    fn every_kind_item_kind_and_severity_word_is_spelled_as_designed() {
        use Kind::{Device, Ended, Failed, Item, Lookup, Newer, Note, Plan, Unfit, Unread, Vuln};
        use Severity::{High, Low, Medium, Urgent};
        assert_eq!(
            [
                Newer, Ended, Unfit, Unread, Failed, Plan, Device, Item, Lookup, Note, Vuln
            ]
            .map(kind_word),
            [
                "newer", "ended", "unfit", "unread", "failed", "plan", "device", "item", "lookup",
                "note", "vuln"
            ]
        );
        assert_eq!(
            [
                ItemKind::Program,
                ItemKind::Tool,
                ItemKind::ClaudePlugin,
                ItemKind::Marketplace,
                ItemKind::Skill
            ]
            .map(item_kind_word),
            ["program", "tool", "claude-plugin", "marketplace", "skill"]
        );
        assert_eq!(
            [Low, Medium, High, Urgent].map(severity_word),
            ["low", "medium", "high", "urgent"]
        );
    }

    #[test]
    fn a_notice_with_a_version_and_no_latest_prints_the_version_only() {
        let shown = with(vec![Notice {
            word: Word::fixed("absent"),
            latest: Ver::of(None),
            ..n("unread:demo-mini/claude:absent", Kind::Unread, false, None)
        }]);
        assert!(
            text(&shown, None, &kst())
                .lines()
                .any(|line| line == "  unread demo-mini claude absent 2.1.0 (12월 19일 16:01부터)")
        );
    }

    #[test]
    fn the_text_form_prints_local_time() {
        let late = at("2026-12-31T15:30:00Z");
        assert_eq!(
            (stamp(late, &kst()), stamp(late, &chrono::Utc)),
            ("1월 1일 00:30".to_string(), "12월 31일 15:30".to_string())
        );
        assert!(text(&example(), None, &chrono::Utc).starts_with("만든 때: 12월 21일 07:03\n"));
    }
}
