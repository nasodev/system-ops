//! 올릴 대상을 고르고(설계 6.5의 1), 접속하기 전에 거절하는 넷(7.3의 7~11번)을 보고, 보내기 직전의 다시 읽기를 견줍니다(6.5의 3).

use crate::config::{Config, DeviceEntry, ItemConfig, ItemKind, Opinion, Way};
use crate::manage::{ManageError, item_not_found, target_device};
use crate::model::{DeviceKind, Scope};
use crate::opinion::lands_on_company_server;
use crate::update::line::Skip;
use crate::update::{Pick, StartError};

/// 올릴 대상 하나: 장비 이름, 종류, 이름. 설정의 자리(순번)는 담지 않는다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Aim {
    pub device: String,
    pub kind: ItemKind,
    pub name: String,
}

/// 고른 대상과, 의견대로에서 의견이 알리기만이라 고르지 않은 프로그램 항목의 수.
#[derive(Debug, PartialEq, Eq)]
pub struct Selected {
    pub aims: Vec<Aim>,
    pub notify_only: usize,
}

/// 설정에서 대상을 고른다. 직접 시킨 꼴은 종류를 보지 않고 찾기만 한다(거절은 `refuse`). 오류의 글은 `item` 명령의 것이다.
pub fn select(cfg: &Config, pick: &Pick) -> Result<Selected, StartError> {
    match pick {
        Pick::One { device, kind, name } => {
            let device = target_device(cfg, device.as_deref())
                .map_err(|e| StartError::NotFound(e.into()))?
                .ok_or(StartError::NoThisDevice)?;
            if cfg.item_index_on(Some(&device), *kind, name).is_none() {
                return Err(StartError::NotFound(item_not_found(
                    cfg,
                    Some(&device),
                    *kind,
                    name,
                )));
            }
            Ok(Selected {
                aims: vec![Aim {
                    device,
                    kind: *kind,
                    name: name.clone(),
                }],
                notify_only: 0,
            })
        }
        Pick::Allowed { device } => {
            // 장비가 적혔을 때만 등록됐는지 보고 그 장비의 것만 고른다.
            let only = match device {
                // 빈 글을 적은 것은 적지 않은 것이 아니다. 장비 하나로 좁히려던 부름이 모든 장비로 가지 않게 한다.
                Some(wanted) if wanted.trim().is_empty() => {
                    return Err(StartError::NotFound(
                        ManageError::DeviceNotFound(wanted.clone()).into(),
                    ));
                }
                Some(wanted) => {
                    target_device(cfg, Some(wanted)).map_err(|e| StartError::NotFound(e.into()))?
                }
                None => None,
            };
            let mut aims = Vec::new();
            let mut notify_only = 0;
            for item in &cfg.items {
                if item.kind != ItemKind::Program {
                    continue;
                }
                // 장비를 정할 수 없는 항목(이 장비가 없을 때 장비 칸이 빈 항목)은 고르지도 세지도 않는다.
                let Some(on) = cfg.item_device(item) else {
                    continue;
                };
                if only.as_deref().is_some_and(|only| only != on) {
                    continue;
                }
                match item.opinion() {
                    Opinion::Allow => aims.push(Aim {
                        device: on.to_string(),
                        kind: item.kind,
                        name: item.name.clone(),
                    }),
                    Opinion::Notify => notify_only += 1,
                    // 손대지 않음은 고르지도 않고, 알리기만의 수에도 넣지 않는다.
                    Opinion::Never => {}
                }
            }
            Ok(Selected { aims, notify_only })
        }
    }
}

// 그 장비의 그 항목입니다. 이름은 글자 그대로 견줍니다(item_index_on).
fn item_of<'a>(cfg: &'a Config, aim: &Aim) -> Option<&'a ItemConfig> {
    cfg.item_index_on(Some(&aim.device), aim.kind, &aim.name)
        .map(|i| &cfg.items[i])
}

fn device_of<'a>(cfg: &'a Config, aim: &Aim) -> Option<&'a DeviceEntry> {
    cfg.devices.iter().find(|d| d.name == aim.device)
}

/// 접속하기 전의 거절. 아래 차례로 보고 처음 걸린 것을 돌려준다(설계 6.5의 1, 7.3의 7~11번).
/// 종류 → 손대지 않음 → (`must_allow`면) 의견 → 회사 서버 → 회사 서버와 같은 ssh 별칭 → ssh 별칭 없음.
pub fn refuse(cfg: &Config, aim: &Aim, must_allow: bool) -> Option<Skip> {
    if aim.kind != ItemKind::Program {
        return Some(Skip::Kind);
    }
    // 의견은 그 장비가 어떤 장비인지 보기 전이다. 손대지 않음은 어느 꼴이든 거절한다. 항목을 찾지 못해도 알리기만이다.
    match item_of(cfg, aim).map(ItemConfig::opinion) {
        Some(Opinion::Never) => return Some(Skip::Never),
        Some(Opinion::Notify) | None if must_allow => return Some(Skip::NotifyOnly),
        Some(Opinion::Notify | Opinion::Allow) | None => {}
    }
    // 고른 뒤에 장비가 설정에서 없어졌으면 그 장비가 어떤 장비인지 몰라 보내지 않는다.
    let Some(device) = device_of(cfg, aim) else {
        return Some(Skip::Changed);
    };
    refuse_device(cfg, device)
}

/// 접속 전 거절의 장비 쪽 셋. 회사 서버 → 회사 서버와 같은 ssh 별칭 → ssh 별칭 없음의 차례로 보고 처음 걸린 것을 돌려준다.
/// 회사 둘은 점검이 기록을 묻지 않는 장비(결정 25)와 같은 가름으로 가르고, 낱말만 그 장비가 회사 서버인지로 고른다.
pub fn refuse_device(cfg: &Config, device: &DeviceEntry) -> Option<Skip> {
    // 이 장비인지는 보지 않는다. 별칭은 적힌 것으로 견준다(이 장비여도 같다).
    if lands_on_company_server(cfg, device) {
        return Some(if device.is_company_server() {
            Skip::CompanyServer
        } else {
            Skip::CompanyAlias
        });
    }
    if cfg.way_to(device) == Way::NoAlias {
        return Some(Skip::NoAlias);
    }
    None
}

/// 처음 읽은 설정에서 본 그 항목의 바탕. 보내기 직전의 다시 읽기가 이것과 견준다. 순번은 담지 않는다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Basis {
    kind: DeviceKind,
    scope: Scope,
    ssh: Option<String>,
    this: bool,
    // 실제로 보내는 명령 낱말(command_name)입니다. 설정의 칸이 아니라 쓰이는 낱말로 견줍니다.
    command: String,
    source: Option<String>,
}

/// 그 항목의 바탕. 항목이나 장비가 설정에 없으면 `None`이다.
pub fn basis(cfg: &Config, aim: &Aim) -> Option<Basis> {
    let item = item_of(cfg, aim)?;
    let device = device_of(cfg, aim)?;
    Some(Basis {
        kind: device.kind,
        scope: device.scope,
        ssh: device.ssh.clone(),
        this: cfg.way_to(device) == Way::This,
        command: item.command_name().to_string(),
        source: item.source.clone(),
    })
}

/// 다시 읽은 설정(`cfg_now`)에서도 그 항목이 그대로인지. 바탕이 같고, 의견이 손대지 않음이 아니고(`need_allow`면
/// 올려도 됨이고), 그때의 설정으로 본 회사 서버와 같은 ssh 별칭에 걸리지 않아야 참이다.
pub fn still_same(first: &Basis, cfg_now: &Config, aim: &Aim, need_allow: bool) -> bool {
    if basis(cfg_now, aim).as_ref() != Some(first) {
        return false;
    }
    match item_of(cfg_now, aim).map(ItemConfig::opinion) {
        Some(Opinion::Never) => return false,
        Some(Opinion::Notify) | None if need_allow => return false,
        Some(Opinion::Notify | Opinion::Allow) | None => {}
    }
    refuse(cfg_now, aim, false) != Some(Skip::CompanyAlias)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, DeviceEntry, ItemConfig, ItemKind};
    use crate::model::{DeviceKind, Scope};
    use crate::update::line::Skip;
    use crate::update::{Pick, StartError};

    fn dev(name: &str, kind: DeviceKind, scope: Scope, ssh: Option<&str>) -> DeviceEntry {
        DeviceEntry {
            name: name.to_string(),
            kind,
            scope,
            ssh: ssh.map(str::to_string),
        }
    }

    // 장비가 None이면 이 장비의 항목(장비 칸이 빈 항목)이다. 나머지 칸은 비운다.
    fn item(device: Option<&str>, kind: ItemKind, name: &str, opinion: Option<&str>) -> ItemConfig {
        let mut item = ItemConfig::new(kind, name);
        item.device = device.map(str::to_string);
        item.update = opinion.map(str::to_string);
        item
    }

    fn aim(device: &str, name: &str) -> Aim {
        Aim {
            device: device.to_string(),
            kind: ItemKind::Program,
            name: name.to_string(),
        }
    }

    fn one(device: Option<&str>, name: &str) -> Pick {
        Pick::One {
            device: device.map(str::to_string),
            kind: ItemKind::Program,
            name: name.to_string(),
        }
    }

    // 장비 여섯과 항목 여덟을 이 차례로 넣고 이 장비를 demo-book으로 둔다.
    fn demo() -> Config {
        let devices = vec![
            dev("demo-book", DeviceKind::Pc, Scope::Personal, None),
            dev(
                "demo-mini",
                DeviceKind::Pc,
                Scope::Personal,
                Some("demo-mini-alias"),
            ),
            dev(
                "demo-server",
                DeviceKind::Server,
                Scope::Personal,
                Some("demo-server-alias"),
            ),
            dev(
                "demo-legacy",
                DeviceKind::Server,
                Scope::Company,
                Some("demo-corp-alias"),
            ),
            dev(
                "demo-old",
                DeviceKind::Pc,
                Scope::Personal,
                Some("demo-corp-alias"),
            ),
            dev("demo-bare", DeviceKind::Pc, Scope::Personal, None),
        ];
        let items = vec![
            item(None, ItemKind::Program, "claude", Some("allow")),
            item(
                Some("demo-mini"),
                ItemKind::Program,
                "claude",
                Some("allow"),
            ),
            item(Some("demo-mini"), ItemKind::Program, "gh", Some("notify")),
            item(Some("demo-server"), ItemKind::Program, "codex", None),
            item(Some("demo-server"), ItemKind::Tool, "demo-tool", None),
            item(
                Some("demo-legacy"),
                ItemKind::Program,
                "node",
                Some("allow"),
            ),
            item(Some("demo-old"), ItemKind::Program, "claude", Some("allow")),
            item(
                Some("demo-bare"),
                ItemKind::Program,
                "claude",
                Some("allow"),
            ),
        ];
        Config {
            devices,
            items,
            this_device: Some("demo-book".into()),
            ..Config::default()
        }
    }

    #[test]
    fn direct_finds_the_item_on_the_named_device_or_on_this_device() {
        let c = demo();
        assert_eq!(
            select(&c, &one(Some("demo-mini"), "gh")).unwrap(),
            Selected {
                aims: vec![aim("demo-mini", "gh")],
                notify_only: 0
            }
        );
        // --device가 없으면 이 장비다. 직접 시킨 꼴은 알리기만인 항목도 고른다(gh는 notify였다).
        assert_eq!(
            select(&c, &one(None, "claude")).unwrap().aims,
            vec![aim("demo-book", "claude")]
        );
        assert_eq!(
            select(&c, &one(Some("demo-book"), "claude")).unwrap().aims,
            vec![aim("demo-book", "claude")]
        );
        // 프로그램이 아닌 종류도 찾는다. 거절은 refuse가 한다.
        let tool = Pick::One {
            device: Some("demo-server".into()),
            kind: ItemKind::Tool,
            name: "demo-tool".into(),
        };
        assert_eq!(select(&c, &tool).unwrap().aims[0].kind, ItemKind::Tool);
    }

    #[test]
    fn direct_errors_are_the_item_commands_words() {
        let c = demo();
        let text = |cfg: &Config, pick: &Pick| select(cfg, pick).unwrap_err().to_string();
        assert_eq!(
            text(&c, &one(Some("demo-none"), "claude")),
            "장비를 찾을 수 없습니다: demo-none"
        );
        assert!(
            text(&c, &one(Some("demo-mini"), "demo-x"))
                .starts_with("장비 항목을 찾을 수 없습니다: ")
        );
        assert!(matches!(
            select(&c, &one(Some("demo-mini"), "demo-x")),
            Err(StartError::NotFound(_))
        ));
        assert_eq!(
            text(
                &c,
                &Pick::Allowed {
                    device: Some("demo-none".into())
                }
            ),
            "장비를 찾을 수 없습니다: demo-none"
        );
        let mut none = demo();
        none.this_device = None;
        assert!(matches!(
            select(&none, &one(None, "claude")),
            Err(StartError::NoThisDevice)
        ));
        assert_eq!(
            text(&none, &one(None, "claude")),
            "이 장비를 등록하지 않았습니다. 이 장비를 먼저 등록하세요. 다른 장비의 프로그램이면 --device <장비 이름>을 붙이세요"
        );
    }

    #[test]
    fn allowed_with_a_blank_device_is_not_found_with_or_without_this_device() {
        let mut none = demo();
        none.this_device = None;
        for c in [demo(), none] {
            for blank in ["", "  "] {
                let pick = Pick::Allowed {
                    device: Some(blank.into()),
                };
                let got = select(&c, &pick);
                assert!(
                    matches!(got, Err(StartError::NotFound(_))),
                    "{blank:?} {:?}",
                    c.this_device
                );
                assert_eq!(
                    got.unwrap_err().to_string(),
                    format!("장비를 찾을 수 없습니다: {blank}")
                );
            }
        }
    }

    #[test]
    fn names_are_compared_to_the_letter() {
        let c = demo();
        for name in ["claude ", " claude", "Claude", "claud\u{0435}"] {
            assert!(
                matches!(
                    select(&c, &one(Some("demo-mini"), name)),
                    Err(StartError::NotFound(_))
                ),
                "{name:?}"
            );
        }
    }

    #[test]
    fn allowed_takes_only_allow_programs_in_config_order_and_counts_notify() {
        let c = demo();
        let all = select(&c, &Pick::Allowed { device: None }).unwrap();
        let want = [
            ("demo-book", "claude"),
            ("demo-mini", "claude"),
            ("demo-legacy", "node"),
            ("demo-old", "claude"),
            ("demo-bare", "claude"),
        ];
        assert_eq!(all.aims, want.map(|(d, n)| aim(d, n)).to_vec());
        assert_eq!(all.notify_only, 2); // demo-mini의 gh(notify)와 demo-server의 codex(키 없음). 프로그램이 아닌 항목은 세지 않는다.
        let mini = select(
            &c,
            &Pick::Allowed {
                device: Some("demo-mini".into()),
            },
        )
        .unwrap();
        assert_eq!(
            (mini.aims, mini.notify_only),
            (vec![aim("demo-mini", "claude")], 1)
        );
        // 이 장비를 이름으로 적으면 장비 칸이 빈 항목이 그 장비의 것이다.
        let book = select(
            &c,
            &Pick::Allowed {
                device: Some("demo-book".into()),
            },
        )
        .unwrap();
        assert_eq!(
            (book.aims, book.notify_only),
            (vec![aim("demo-book", "claude")], 0)
        );
        let server = select(
            &c,
            &Pick::Allowed {
                device: Some("demo-server".into()),
            },
        )
        .unwrap();
        assert_eq!((server.aims, server.notify_only), (vec![], 1));
    }

    #[test]
    fn allowed_without_this_device_takes_only_other_devices() {
        let mut c = demo();
        c.this_device = None;
        let all = select(&c, &Pick::Allowed { device: None }).unwrap();
        assert_eq!(all.aims.len(), 4);
        assert!(all.aims.iter().all(|a| a.device != "demo-book"));
    }

    #[test]
    fn the_four_refusals_come_in_order_and_the_first_one_is_the_reason() {
        let c = demo();
        let cases = [
            ("demo-book", ItemKind::Program, "claude", None),
            ("demo-mini", ItemKind::Program, "claude", None),
            ("demo-server", ItemKind::Tool, "demo-tool", Some(Skip::Kind)),
            (
                "demo-legacy",
                ItemKind::Skill,
                "demo-skill",
                Some(Skip::Kind),
            ), // 종류가 회사 서버보다 먼저다
            (
                "demo-legacy",
                ItemKind::Program,
                "node",
                Some(Skip::CompanyServer),
            ),
            (
                "demo-old",
                ItemKind::Program,
                "claude",
                Some(Skip::CompanyAlias),
            ),
            (
                "demo-bare",
                ItemKind::Program,
                "claude",
                Some(Skip::NoAlias),
            ),
        ];
        for (device, kind, name, want) in cases {
            assert_eq!(
                refuse(
                    &c,
                    &Aim {
                        device: device.into(),
                        kind,
                        name: name.into()
                    },
                    false
                ),
                want,
                "{device} {name}"
            );
        }
        // 회사 서버가 다른 회사 서버와 별칭이 같아도, 별칭이 없어도 까닭은 회사 서버다.
        let mut twin = demo();
        twin.devices.push(dev(
            "demo-corp2",
            DeviceKind::Server,
            Scope::Company,
            Some("demo-corp-alias"),
        ));
        assert_eq!(
            refuse(&twin, &aim("demo-corp2", "node"), false),
            Some(Skip::CompanyServer)
        );
        twin.devices[3].ssh = None;
        assert_eq!(
            refuse(&twin, &aim("demo-legacy", "node"), false),
            Some(Skip::CompanyServer)
        );
    }

    #[test]
    fn must_allow_puts_the_opinion_between_the_kind_and_the_device() {
        let mut c = demo();
        c.items.push(item(
            Some("demo-legacy"),
            ItemKind::Program,
            "gh",
            Some("notify"),
        ));
        // 의견(설계 7.3의 8번)은 그 장비가 어떤 장비인지 보기 전이다.
        assert_eq!(
            refuse(&c, &aim("demo-legacy", "gh"), true),
            Some(Skip::NotifyOnly)
        );
        assert_eq!(
            refuse(&c, &aim("demo-legacy", "gh"), false),
            Some(Skip::CompanyServer)
        );
        assert_eq!(
            refuse(&c, &aim("demo-server", "codex"), true),
            Some(Skip::NotifyOnly)
        ); // 키가 없는 것도 알리기만
        // 종류(7번)가 의견보다 먼저다.
        assert_eq!(
            refuse(
                &c,
                &Aim {
                    device: "demo-server".into(),
                    kind: ItemKind::Tool,
                    name: "demo-tool".into()
                },
                true
            ),
            Some(Skip::Kind)
        );
        // 올려도 됨이면 뒤의 거절로 간다.
        assert_eq!(
            refuse(&c, &aim("demo-legacy", "node"), true),
            Some(Skip::CompanyServer)
        );
        assert_eq!(refuse(&c, &aim("demo-mini", "claude"), true), None);
    }

    #[test]
    fn the_same_alias_rule_reads_the_written_alias_even_on_this_device() {
        let mut c = demo();
        // 이 장비의 칸에 회사 서버와 같은 별칭이 적혀 있으면 이 장비의 항목도 거절한다.
        c.devices[0].ssh = Some("demo-corp-alias".into());
        assert_eq!(
            refuse(&c, &aim("demo-book", "claude"), false),
            Some(Skip::CompanyAlias)
        );
        // 글자가 다르면 걸리지 않는다. 다듬지 않고 대소문자도 맞추지 않는다. 빈 글은 견주지 않는다.
        for other in ["Demo-Corp-Alias", "demo-corp-alias ", ""] {
            c.devices[0].ssh = Some(other.into());
            assert_eq!(
                refuse(&c, &aim("demo-book", "claude"), false),
                None,
                "{other:?}"
            );
        }
        // 회사 서버가 아닌 장비와 같으면 걸리지 않는다.
        c.devices[0].ssh = Some("demo-mini-alias".into());
        assert_eq!(refuse(&c, &aim("demo-book", "claude"), false), None);
        // 회사 서버의 칸에 별칭이 없으면 이 거절은 듣지 않는다(설계 13절의 한계).
        let mut bare = demo();
        bare.devices[3].ssh = None;
        assert_eq!(refuse(&bare, &aim("demo-old", "claude"), false), None);
    }

    #[test]
    fn a_company_server_is_refused_even_when_it_is_this_device() {
        let mut c = demo();
        c.this_device = Some("demo-legacy".into());
        assert_eq!(
            refuse(&c, &aim("demo-legacy", "node"), false),
            Some(Skip::CompanyServer)
        );
    }

    #[test]
    fn refuse_device_gives_the_three_device_reasons_in_order() {
        let c = demo();
        let on = |name: &str| refuse_device(&c, c.devices.iter().find(|d| d.name == name).unwrap());
        assert_eq!(on("demo-legacy"), Some(Skip::CompanyServer));
        assert_eq!(on("demo-old"), Some(Skip::CompanyAlias));
        assert_eq!(on("demo-bare"), Some(Skip::NoAlias));
        assert_eq!((on("demo-book"), on("demo-mini")), (None, None));
    }

    // 점검이 기록을 묻지 않는 장비(결정 25)와 회사 둘로 거절하는 장비는 같다. 이 장비에 회사 서버의 별칭을 적어도 같다.
    #[test]
    fn refuse_device_and_lands_on_company_server_agree() {
        let mut c = demo();
        let company = |c: &Config| -> Vec<String> {
            c.devices
                .iter()
                .filter(|d| {
                    let refused = matches!(
                        refuse_device(c, d),
                        Some(Skip::CompanyServer | Skip::CompanyAlias)
                    );
                    assert_eq!(refused, lands_on_company_server(c, d), "{}", d.name);
                    refused
                })
                .map(|d| d.name.clone())
                .collect()
        };
        assert_eq!(company(&c), ["demo-legacy", "demo-old"]);
        c.devices
            .iter_mut()
            .find(|d| d.name == "demo-book")
            .unwrap()
            .ssh = Some("demo-corp-alias".into());
        assert_eq!(company(&c), ["demo-book", "demo-legacy", "demo-old"]);
    }

    #[test]
    fn basis_changes_are_caught_and_moves_are_not() {
        let c = demo();
        let a = aim("demo-mini", "claude");
        let first = basis(&c, &a).unwrap();
        assert!(still_same(&first, &c, &a, true));
        type Change = (&'static str, fn(&mut Config));
        let changed: [Change; 12] = [
            ("장비의 종류", |c| {
                c.devices[1].kind = DeviceKind::Server
            }),
            ("장비의 구분", |c| c.devices[1].scope = Scope::Company),
            ("ssh 별칭이 바뀜", |c| {
                c.devices[1].ssh = Some("demo-other".into())
            }),
            ("ssh 별칭이 없어짐", |c| c.devices[1].ssh = None),
            ("이 장비가 됨", |c| {
                c.this_device = Some("demo-mini".into())
            }),
            ("명령 낱말", |c| {
                c.items[1].command = Some("claude2".into())
            }),
            ("읽는 곳", |c| {
                c.items[1].source = Some("npm:demo".into())
            }),
            ("항목이 없어짐", |c| drop(c.items.remove(1))),
            ("장비가 없어짐", |c| drop(c.devices.remove(1))),
            ("장비의 이름이 바뀜", |c| {
                c.devices[1].name = "demo-mini2".into()
            }),
            ("같은 별칭의 회사 서버가 더해짐", |c| {
                c.devices.push(dev(
                    "demo-corp3",
                    DeviceKind::Server,
                    Scope::Company,
                    Some("demo-mini-alias"),
                ))
            }),
            (
                "다른 장비가 같은 별칭의 회사 서버로 바뀜",
                |c| {
                    c.devices[2].scope = Scope::Company;
                    c.devices[2].ssh = Some("demo-mini-alias".into());
                },
            ),
        ];
        for (what, change) in changed {
            let mut now = demo();
            change(&mut now);
            assert!(!still_same(&first, &now, &a, true), "{what}");
        }
        let same: [Change; 6] = [
            ("앞에 다른 항목이 더해져 자리가 밀림", |c| {
                c.items.insert(
                    0,
                    item(Some("demo-server"), ItemKind::Program, "demo-new", None),
                )
            }),
            ("앞에 다른 장비가 더해짐", |c| {
                c.devices
                    .insert(0, dev("demo-new", DeviceKind::Pc, Scope::Personal, None))
            }),
            ("다른 장비의 별칭이 바뀜", |c| {
                c.devices[2].ssh = Some("demo-x".into())
            }),
            (
                "회사 서버가 아닌 장비가 같은 별칭으로 더해짐",
                |c| {
                    c.devices.push(dev(
                        "demo-twin",
                        DeviceKind::Server,
                        Scope::Personal,
                        Some("demo-mini-alias"),
                    ))
                },
            ),
            ("다른 항목의 의견이 꺼짐", |c| {
                c.items[0].update = None
            }),
            ("이름과 같은 낱말을 명령 칸에 적음", |c| {
                c.items[1].command = Some("claude".into())
            }),
        ];
        for (what, change) in same {
            let mut now = demo();
            change(&mut now);
            assert!(still_same(&first, &now, &a, true), "{what}");
        }
        // 이 장비 표시가 없어지면 이 장비였던 장비의 항목은 바뀐 것이다.
        let b = aim("demo-book", "claude");
        let first_b = basis(&c, &b).unwrap();
        let mut none = demo();
        none.this_device = None;
        assert!(!still_same(&first_b, &none, &b, false));
        // 없는 항목에는 바탕이 없다.
        assert_eq!(basis(&c, &aim("demo-mini", "demo-x")), None);
    }

    #[test]
    fn the_opinion_counts_only_when_it_must() {
        let c = demo();
        let a = aim("demo-mini", "claude");
        let first = basis(&c, &a).unwrap();
        for off in [Some("notify".to_string()), None] {
            let mut now = demo();
            now.items[1].update = off;
            assert!(!still_same(&first, &now, &a, true)); // 의견대로와 단추
            assert!(still_same(&first, &now, &a, false)); // 직접 시킨 꼴은 알리기만이어도 보낸다
        }
    }

    // ---- 손대지 않음 ----

    // demo()에 이 장비(demo-book)의 프로그램 demo-cli를 손대지 않음으로 더한 설정이다.
    fn with_never() -> Config {
        let mut c = demo();
        c.items
            .push(item(None, ItemKind::Program, "demo-cli", Some("never")));
        c
    }

    #[test]
    fn never_is_refused_in_every_form() {
        let cfg = with_never();
        // 화면의 단추(must_allow)와 직접 시킨 꼴이 같은 까닭이다.
        for must_allow in [false, true] {
            assert_eq!(
                refuse(&cfg, &aim("demo-book", "demo-cli"), must_allow),
                Some(Skip::Never)
            );
        }
        // 의견대로는 고르지도, 알리기만으로 세지도 않는다.
        let all = select(&cfg, &Pick::Allowed { device: None }).unwrap();
        assert!(all.aims.iter().all(|a| a.name != "demo-cli"));
        assert_eq!(all.notify_only, 2); // demo-mini의 gh와 demo-server의 codex. never는 빠진다.
        let book = select(
            &cfg,
            &Pick::Allowed {
                device: Some("demo-book".into()),
            },
        )
        .unwrap();
        assert_eq!(
            (book.aims, book.notify_only),
            (vec![aim("demo-book", "claude")], 0)
        );
    }

    #[test]
    fn never_comes_before_the_company_server_and_after_the_kind() {
        let mut cfg = demo();
        cfg.items.push(item(
            Some("demo-legacy"),
            ItemKind::Program,
            "demo-cli",
            Some("never"),
        ));
        // 도구에 손으로 적힌 never다. 읽을 때 비우는 칸이지만 여기서는 비우지 않은 채로 본다.
        cfg.items.push(item(
            Some("demo-legacy"),
            ItemKind::Tool,
            "demo-kit",
            Some("never"),
        ));
        let tool = Aim {
            device: "demo-legacy".into(),
            kind: ItemKind::Tool,
            name: "demo-kit".into(),
        };
        for must_allow in [false, true] {
            assert_eq!(
                refuse(&cfg, &aim("demo-legacy", "demo-cli"), must_allow),
                Some(Skip::Never)
            );
            assert_eq!(refuse(&cfg, &tool, must_allow), Some(Skip::Kind));
        }
    }

    #[test]
    fn never_set_after_the_first_read_is_not_sent() {
        let a = aim("demo-mini", "claude");
        let first = basis(&demo(), &a).unwrap();
        let mut now_never = demo();
        now_never.items[1].update = Some("never".into());
        // 바탕은 같고 의견만 바뀌었다.
        assert_eq!(basis(&now_never, &a).as_ref(), Some(&first));
        for need_allow in [false, true] {
            assert!(!still_same(&first, &now_never, &a, need_allow));
        }
    }
}
