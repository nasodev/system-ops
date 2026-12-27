//! 보고서의 "올릴 수 있는 줄"의 칸을 채웁니다(설계 6.10). `update`가 거절하는 차례 그대로 장비 쪽(`refuse_device`)을 먼저,
//! 그다음 줄 쪽(`fit`)을 보아, 화면이 안내한 명령이 `update`에서 거절되는 일이 없게 합니다.

use crate::collect::device::Updatable;
use crate::config::{Config, DeviceEntry};
use crate::report::{Install, NoUpdateReason};
use crate::rules::program::ProgramSources;
use crate::update::choose::{Unfit, fit};
use crate::update::line::Skip;
use crate::update::target::refuse_device;

/// 거절의 까닭을 보고서의 낱말로 옮긴다. 늘 그런 일곱 까닭만 낱말이 있고, 그 밖의 일곱(`NoNewer`, `Kind`, `Changed`, `NotifyOnly`, `Never`, `Resting`, `Malicious`)과 버전을 적어 시킨 꼴에서만 나오는 여섯은 `None`이다.
pub fn reason_of(skip: &Skip) -> Option<NoUpdateReason> {
    match skip {
        Skip::Method(_) => Some(NoUpdateReason::Method),
        Skip::Daemon => Some(NoUpdateReason::Daemon),
        Skip::OtherSource => Some(NoUpdateReason::OtherSource),
        Skip::OutsideHome => Some(NoUpdateReason::OutsideHome),
        Skip::CompanyServer => Some(NoUpdateReason::CompanyServer),
        Skip::CompanyAlias => Some(NoUpdateReason::CompanyAlias),
        Skip::NoAlias => Some(NoUpdateReason::NoAlias),
        Skip::NoNewer { .. }
        | Skip::Kind
        | Skip::Changed
        | Skip::NotifyOnly
        | Skip::Never
        | Skip::Resting { .. }
        | Skip::Malicious
        | Skip::NotListed
        | Skip::NotYetOut
        | Skip::NotHigher
        | Skip::PieceMalicious
        | Skip::NotOwnPieces
        | Skip::OldNpm => None,
    }
}

/// 그 장비의 그 줄을 system-ops가 올릴 수 있는지. 장비 쪽의 거절이 먼저이고, 그다음 `fit`의 답이다.
/// `fit`이 막은 갈래(`Unfit::Blocked`)는 일곱 까닭에 없어 낱말 없이 올리지 못함이다.
/// 깔린 버전을 견줄 수 없는 것, 나온 날을 읽지 못한 것, 올릴 버전이 없는 것은 거절이 아니라 이 칸이 말하지 않는다.
pub fn updatable(
    cfg: &Config,
    device: &DeviceEntry,
    name: &str,
    install: &Install,
    real: &str,
    homes: [&str; 2],
    sources: &ProgramSources,
) -> Updatable {
    if let Some(skip) = refuse_device(cfg, device) {
        return Updatable {
            ok: false,
            why: reason_of(&skip),
        };
    }
    match fit(name, install, real, homes, sources) {
        Ok(_) => Updatable {
            ok: true,
            why: None,
        },
        Err(Unfit::Skip(skip)) => Updatable {
            ok: false,
            why: reason_of(&skip),
        },
        Err(Unfit::Blocked(_)) => Updatable {
            ok: false,
            why: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ItemConfig, ItemKind};
    use crate::model::{DeviceKind, Scope};
    use crate::report::InstallKind;

    const HOMES: [&str; 2] = ["/opt/demo-home", "/opt/demo-home"];

    // 장비 넷(demo-book 이 장비이고 별칭 없음, demo-mini 개인 PC 별칭 demo-mini-alias, demo-legacy 회사 서버 별칭 demo-corp-alias,
    // demo-bare 개인 PC 별칭 없음)과 그 장비마다의 claude 항목이다.
    fn demo() -> Config {
        let dev = |name: &str, kind: DeviceKind, scope: Scope, ssh: Option<&str>| DeviceEntry {
            name: name.to_string(),
            kind,
            scope,
            ssh: ssh.map(str::to_string),
        };
        let devices = vec![
            dev("demo-book", DeviceKind::Pc, Scope::Personal, None),
            dev(
                "demo-mini",
                DeviceKind::Pc,
                Scope::Personal,
                Some("demo-mini-alias"),
            ),
            dev(
                "demo-legacy",
                DeviceKind::Server,
                Scope::Company,
                Some("demo-corp-alias"),
            ),
            dev("demo-bare", DeviceKind::Pc, Scope::Personal, None),
        ];
        let items = devices
            .iter()
            .map(|d| ItemConfig {
                device: Some(d.name.clone()),
                ..ItemConfig::new(ItemKind::Program, "claude")
            })
            .collect();
        Config {
            devices,
            items,
            this_device: Some("demo-book".to_string()),
            ..Config::default()
        }
    }

    fn device<'a>(cfg: &'a Config, name: &str) -> &'a DeviceEntry {
        cfg.devices.iter().find(|d| d.name == name).unwrap()
    }

    // 항목에 읽는 곳을 적지 않은 표(ProgramSources::from_items(&demo(), "demo-mini", &[])). Claude는 알려진 표에서 읽는 곳을 얻는다.
    fn none() -> ProgramSources {
        ProgramSources::from_items(&demo(), "demo-mini", &[])
    }

    #[test]
    fn the_device_reasons_come_before_the_row_reasons() {
        let cfg = demo();
        let brew = Install {
            kind: InstallKind::BrewFormula,
            detail: Some("gh".into()),
        };
        let got = updatable(
            &cfg,
            device(&cfg, "demo-legacy"),
            "gh",
            &brew,
            "/opt/homebrew/Cellar/gh/2.0.0/bin/gh",
            HOMES,
            &none(),
        );
        assert_eq!(
            got,
            Updatable {
                ok: false,
                why: Some(NoUpdateReason::CompanyServer)
            }
        );
        let got = updatable(
            &cfg,
            device(&cfg, "demo-mini"),
            "gh",
            &brew,
            "/opt/homebrew/Cellar/gh/2.0.0/bin/gh",
            HOMES,
            &none(),
        );
        assert_eq!(
            got,
            Updatable {
                ok: false,
                why: Some(NoUpdateReason::Method)
            }
        );
    }

    #[test]
    fn each_skip_maps_to_its_word() {
        let words = [
            (
                Skip::Method("Homebrew 포뮬러"),
                Some(NoUpdateReason::Method),
            ),
            (Skip::Daemon, Some(NoUpdateReason::Daemon)),
            (Skip::OtherSource, Some(NoUpdateReason::OtherSource)),
            (Skip::OutsideHome, Some(NoUpdateReason::OutsideHome)),
            (Skip::CompanyServer, Some(NoUpdateReason::CompanyServer)),
            (Skip::CompanyAlias, Some(NoUpdateReason::CompanyAlias)),
            (Skip::NoAlias, Some(NoUpdateReason::NoAlias)),
            (Skip::NoNewer { waiting: None }, None),
            (Skip::Kind, None),
            (Skip::Changed, None),
            (Skip::NotifyOnly, None),
            (Skip::Never, None),
            (Skip::Malicious, None),
        ];
        for (skip, want) in words {
            assert_eq!(reason_of(&skip), want, "{skip:?}");
            assert_ne!(reason_of(&skip), Some(NoUpdateReason::Unknown));
        }
    }

    // 꾸러미 이름이 장비로 보낼 수 없는 꼴이면 올리지 못하지만 일곱 까닭에 없는 갈래라 낱말이 없다.
    #[test]
    fn a_bad_package_name_is_not_ok_and_has_no_word() {
        let mut cfg = demo();
        cfg.items.push(ItemConfig {
            device: Some("demo-mini".to_string()),
            source: Some("npm:Demo".to_string()),
            ..ItemConfig::new(ItemKind::Program, "Demo")
        });
        let sources = ProgramSources::from_items(&cfg, "demo-mini", &[]);
        let npm = Install {
            kind: InstallKind::NpmGlobal,
            detail: Some("Demo".into()),
        };
        let got = updatable(
            &cfg,
            device(&cfg, "demo-mini"),
            "Demo",
            &npm,
            "/opt/demo-home/.npm-global/lib/node_modules/Demo/cli.js",
            HOMES,
            &sources,
        );
        assert_eq!(
            got,
            Updatable {
                ok: false,
                why: None
            }
        );
    }

    // 이 장비는 ssh 별칭이 없어도 올릴 수 있고, 같은 줄을 별칭이 없는 다른 장비에 두면 까닭은 별칭 없음이다.
    #[test]
    fn this_device_needs_no_alias() {
        let cfg = demo();
        let claude = Install {
            kind: InstallKind::ClaudeNative,
            detail: None,
        };
        let real = "/opt/demo-home/.local/share/claude/versions/2.1.97";
        let on = |name: &str| {
            updatable(
                &cfg,
                device(&cfg, name),
                "claude",
                &claude,
                real,
                HOMES,
                &none(),
            )
        };
        assert_eq!(
            on("demo-book"),
            Updatable {
                ok: true,
                why: None
            }
        );
        assert_eq!(
            on("demo-bare"),
            Updatable {
                ok: false,
                why: Some(NoUpdateReason::NoAlias)
            }
        );
    }

    #[test]
    fn reason_of_and_device_skip_text_give_nothing_for_resting() {
        for hint in [false, true] {
            let skip = Skip::Resting { hint };
            assert_eq!(
                (
                    reason_of(&skip),
                    crate::update::line::device_skip_text(&skip)
                ),
                (None, None),
                "{hint}"
            );
        }
    }
}
