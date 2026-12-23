// 등록한 항목(도구, Claude 플러그인, 마켓플레이스, 스킬)의 버전과 원본 상태를 점검합니다.
// 보고서에 들어가는 PluginStatus에는 경로나 명령을 넣지 않습니다. 둘 다 사용자 설정이기 때문입니다. 프로그램 줄은 다릅니다. 읽은 프로그램 파일의 경로가 들어갑니다.

pub mod claude;
pub mod skill;
pub mod tool;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::config::ItemKind;
use crate::model::Scope;
use crate::versions::compare_versions;
use std::cmp::Ordering;

// 원본(원격 저장소 또는 최신 릴리스)과 견준 상태입니다. (JSON에서는 "up-to-date" 등)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum UpstreamState {
    UpToDate,
    // 원본에 우리가 아직 못 받은 것이 있습니다.
    Behind,
    // 우리에게 원본에 올리지 않은 커밋이 있습니다.
    Ahead,
    Diverged,
    // 확인하지 못했습니다(명령 실패, 시간 초과, 브랜치 없음, 기록 파일을 읽지 못함 등).
    Unknown,
    // 확인하지 않았습니다. 원본과 견주지 않은 까닭은 다음 가운데 하나입니다.
    // - 오프라인입니다.
    // - 점검의 시간 제한이 지나 도구·마켓플레이스의 원격 확인을 건너뛰었습니다. (명령 하나가 제 시간을 넘긴 것은 Unknown입니다)
    // - 견줄 원격이 저장소 자신의 설정에 없습니다. (도구는 항목에 적은 원격이고 적지 않았으면 origin, 마켓플레이스는 origin)
    // - 항목을 찾지 못했습니다. (found=false인 줄에 남는 기본값입니다)
    #[default]
    NotChecked,
}

// 등록한 항목 하나의 점검 결과입니다. 보고서의 플러그인 줄입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PluginStatus {
    pub name: String,
    // 항목의 종류입니다. (tool | claude-plugin | marketplace | skill. 프로그램은 이 줄이 되지 않습니다)
    pub kind: ItemKind,
    pub scope: Scope,
    pub version: Option<String>,
    pub head: Option<String>,
    pub latest: Option<String>,
    pub upstream: UpstreamState,
    pub dirty: u32,
    pub found: bool,
    pub marketplace: Option<String>,
    // 그 항목이 있는 장비의 이름입니다. 점검(check_items)이 이 장비 이름을 찍고, 생성자(empty, unknown)는 빈 글로 둡니다.
    // 결과 이름의 장비와 host가 이 칸에서 나옵니다. 판 6 보고서는 읽지 않으므로 serde 기본값을 두지 않습니다.
    pub device: String,
}

impl PluginStatus {
    // 아직 아무것도 확인하지 않은 상태입니다. (found=false, 장비는 빈 글, 나머지는 기본값)
    // 없다는 것을 확인했을 때 그대로 돌려주면 "찾을 수 없음"입니다.
    pub fn empty(name: &str, kind: ItemKind, scope: Scope) -> PluginStatus {
        PluginStatus {
            name: name.to_string(),
            kind,
            scope,
            version: None,
            head: None,
            latest: None,
            upstream: UpstreamState::NotChecked,
            dirty: 0,
            found: false,
            marketplace: None,
            device: String::new(),
        }
    }

    // 있는지 없는지 알 수 없는 상태입니다. (기록 파일을 읽지 못함 등)
    // 찾을 수 없음으로 알리지 않도록 found=true, 원본은 Unknown으로 두고 나머지는 기본값입니다.
    pub fn unknown(name: &str, kind: ItemKind, scope: Scope) -> PluginStatus {
        PluginStatus {
            found: true,
            upstream: UpstreamState::Unknown,
            ..PluginStatus::empty(name, kind, scope)
        }
    }
}

// 현재 버전을 최신 버전과 견줍니다. 최신보다 낮으면 Behind, 같거나 높으면 UpToDate입니다.
// 둘 중 하나를 알 수 없거나 읽을 수 없으면 Unknown입니다.
fn compare_with_latest(version: Option<&str>, latest: Option<&str>) -> UpstreamState {
    let (Some(version), Some(latest)) = (version, latest) else {
        return UpstreamState::Unknown;
    };
    match compare_versions(version, latest) {
        Some(Ordering::Less) => UpstreamState::Behind,
        Some(_) => UpstreamState::UpToDate,
        None => UpstreamState::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_not_found_and_unknown_is_found_but_unknown() {
        let empty = PluginStatus::empty("demo", ItemKind::Tool, Scope::Company);
        assert!(!empty.found);
        assert_eq!(empty.upstream, UpstreamState::NotChecked);
        let unknown =
            PluginStatus::unknown("demo@demo-market", ItemKind::ClaudePlugin, Scope::Personal);
        assert!(unknown.found);
        assert_eq!(unknown.upstream, UpstreamState::Unknown);
        assert_eq!(unknown.kind, ItemKind::ClaudePlugin);
        assert_eq!(unknown.scope, Scope::Personal);
        // 생성자는 장비를 빈 글로 둡니다. (점검이 이 장비 이름을 찍습니다)
        assert_eq!((empty.device.as_str(), unknown.device.as_str()), ("", ""));
        assert_eq!(
            (
                unknown.version,
                unknown.head,
                unknown.latest,
                unknown.marketplace
            ),
            (None, None, None, None)
        );
        assert_eq!(unknown.dirty, 0);
    }

    #[test]
    fn kind_is_written_as_the_item_kind_text() {
        let json = serde_json::to_value(PluginStatus::empty(
            "demo@demo-market",
            ItemKind::ClaudePlugin,
            Scope::Personal,
        ))
        .unwrap();
        assert_eq!(json["kind"], "claude-plugin");
        // 옛 종류 글("git" 등)은 읽지 않습니다.
        let mut old = json.clone();
        old["kind"] = "git".into();
        assert!(serde_json::from_value::<PluginStatus>(old).is_err());
    }

    #[test]
    fn upstream_state_serializes_as_kebab_case() {
        let json = serde_json::to_string(&[
            UpstreamState::UpToDate,
            UpstreamState::Behind,
            UpstreamState::Ahead,
            UpstreamState::Diverged,
            UpstreamState::Unknown,
            UpstreamState::NotChecked,
        ])
        .unwrap();
        assert_eq!(
            json,
            r#"["up-to-date","behind","ahead","diverged","unknown","not-checked"]"#
        );
    }
}
