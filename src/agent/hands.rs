// 항목 하나를 봇이 깔 수 있는지, 알리기만 하는지를 정하는 한 곳입니다(봇 판단 설계 4.7절의 "hands를 정하는 차례").
// 봇은 이 답을 읽기만 합니다. 취약점과 장비의 종류는 보지 않습니다. 업데이트 방식과 런타임 꼴은 mode가 정합니다.

use crate::config::{Config, DeviceEntry, ItemConfig};
use crate::mode::{Mode, mode_of};
use crate::update::line::Skip;
use crate::update::target::refuse_device;

// 봇이 할 일(install, notify)과, notify일 때의 까닭입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hands {
    pub hands: &'static str,
    pub why: Option<&'static str>,
}

// 위에서부터 처음 걸린 것입니다: 안내만으로 잠금 → 적지 않은 런타임 → 회사 서버(별칭이 같은 장비도) → ssh 별칭 없음 → 깔 수 있음.
// 적지 않은 런타임은 봇의 길에서만 막고, 사용자가 치는 올리기는 이 답을 보지 않습니다.
// 장비의 거절은 system-ops의 올리는 명령과 같은 함수에 묻습니다.
pub fn hands(cfg: &Config, device: &DeviceEntry, item: &ItemConfig) -> Hands {
    let told = |why| Hands {
        hands: "notify",
        why: Some(why),
    };
    match mode_of(item) {
        Some(Mode::Locked) => return told("held"),
        Some(Mode::RuntimeDefault) => return told("runtime"),
        Some(Mode::Auto | Mode::AutoAllowed) | None => {}
    }
    match refuse_device(cfg, device) {
        None => Hands {
            hands: "install",
            why: None,
        },
        Some(Skip::NoAlias) => told("no-alias"),
        // 회사 서버 둘(CompanyServer, CompanyAlias)입니다. 거절의 까닭이 늘어도 깔지 않는 쪽입니다.
        Some(_) => told("company-server"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ItemKind;
    use crate::model::{
        DeviceKind::{self, Pc, Server},
        Scope::{self, Company, Personal},
    };

    fn dev(name: &str, kind: DeviceKind, scope: Scope, ssh: Option<&str>) -> DeviceEntry {
        DeviceEntry {
            name: name.into(),
            kind,
            scope,
            ssh: ssh.map(String::from),
        }
    }

    fn conf() -> Config {
        Config {
            devices: vec![
                dev("demo-book", Pc, Company, None),
                dev("demo-mini", Pc, Personal, Some("demo-mini")),
                dev("demo-home", Server, Personal, Some("demo-home")),
                dev("demo-work", Server, Company, Some("demo-work-alias")),
                dev("demo-twin", Server, Personal, Some("demo-work-alias")),
                dev("demo-far", Pc, Personal, None),
            ],
            this_device: Some("demo-book".into()),
            ..Config::default()
        }
    }

    // 그 장비의 그 이름과 업데이트 방식의 항목에 대한 답입니다.
    fn of(
        cfg: &Config,
        device: &str,
        name: &str,
        opinion: Option<&str>,
    ) -> (&'static str, Option<&'static str>) {
        let entry = cfg.devices.iter().find(|d| d.name == device).unwrap();
        let item = ItemConfig {
            device: Some(device.into()),
            update: opinion.map(String::from),
            ..ItemConfig::new(ItemKind::Program, name)
        };
        let got = hands(cfg, entry, &item);
        (got.hands, got.why)
    }

    #[test]
    fn hands_goes_by_the_order_of_the_design() {
        let cfg = conf();
        // 1. 안내만으로 잠근 것은 어느 장비든 먼저다
        for device in &cfg.devices {
            assert_eq!(
                of(&cfg, &device.name, "demo-tool", Some("never")),
                ("notify", Some("held")),
                "{}",
                device.name
            );
        }
        for opinion in [None, Some("allow")] {
            for (device, want) in [
                // 2. 회사 서버와, 회사 서버와 별칭이 같은 개인 서버. 올려도 됨이어도 같다
                ("demo-work", ("notify", Some("company-server"))),
                ("demo-twin", ("notify", Some("company-server"))),
                // 3. 이 장비(별칭이 없어도, 회사 구분이어도), 별칭이 있는 맥과 개인 서버
                ("demo-book", ("install", None)),
                ("demo-mini", ("install", None)),
                ("demo-home", ("install", None)),
                // 4. 별칭이 없는 다른 장비
                ("demo-far", ("notify", Some("no-alias"))),
            ] {
                assert_eq!(
                    of(&cfg, device, "demo-tool", opinion),
                    want,
                    "{device} {opinion:?}"
                );
            }
        }
    }

    // 적지 않은 런타임은 어느 장비든 안내만이고, 까닭은 장비보다 먼저다. 잠근 것이 그보다 먼저다.
    #[test]
    fn a_runtime_is_only_told_unless_something_is_written() {
        let cfg = conf();
        for device in &cfg.devices {
            let name = device.name.as_str();
            assert_eq!(
                of(&cfg, name, "node", None),
                ("notify", Some("runtime")),
                "{name}"
            );
            assert_eq!(
                of(&cfg, name, "node", Some("never")),
                ("notify", Some("held")),
                "{name}"
            );
            // 적은 것은 런타임이 아닌 항목과 같은 답이다
            for opinion in [Some("auto"), Some("allow")] {
                assert_eq!(
                    of(&cfg, name, "node", opinion),
                    of(&cfg, name, "demo-tool", None),
                    "{name} {opinion:?}"
                );
            }
        }
        assert_eq!(
            of(&cfg, "demo-mini", "node", Some("auto")),
            ("install", None)
        );
        assert_eq!(
            of(&cfg, "demo-work", "node", Some("auto")),
            ("notify", Some("company-server"))
        );
    }

    // 봇이 회사 서버에서 돌아도 그 장비 자신은 안내만이다.
    #[test]
    fn a_company_server_is_only_told_even_when_it_is_this_device() {
        let cfg = Config {
            this_device: Some("demo-work".into()),
            ..conf()
        };
        assert_eq!(
            of(&cfg, "demo-work", "demo-tool", Some("allow")),
            ("notify", Some("company-server"))
        );
        // 이 장비를 모르면 별칭이 없는 장비는 길이 없다
        let cfg = Config {
            this_device: None,
            ..conf()
        };
        assert_eq!(
            of(&cfg, "demo-book", "demo-tool", None),
            ("notify", Some("no-alias"))
        );
    }
}
