// 서버에 떠 있는 것을 보고서에 적는 묶음입니다. 장비 구역(DeviceSection)의 deploy 칸에 들어갑니다.
// 값이 없는 칸은 빼지 않고 null로 씁니다. 키째 빼는 칸은 장비 구역의 deploy 하나입니다.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{
    CommitSource, CompareReason, CompareResult, ContainerHealth, ContainerStatus, DeployState,
    LinkedBy, UnreadReason,
};

// 그 서버에 떠 있는 것입니다. 장비 구역의 deploy 칸에 들어갑니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DeploySection {
    // 마지막으로 읽으려 해 본 끝입니다. read만 읽은 것입니다.
    pub state: DeployState,
    // 마지막으로 읽으려 해 본 때입니다.
    pub tried_at: DateTime<Utc>,
    // 마지막으로 read로 끝난 때입니다. 아래의 두 수와 두 목록은 이때의 값입니다. 읽은 적이 없으면 null이고 두 수는 0, 두 목록은 빕니다.
    pub read_at: Option<DateTime<Utc>>,
    // 가르지 못한 묶음의 수입니다. 0이 아니면 못 찾은 줄이 뚜렷한 답이 아닙니다.
    pub unsorted: u32,
    // 가린 컨테이너의 수입니다. 거르개 때문에 적지 않은 컨테이너를 하나씩 셉니다.
    pub withheld: u32,
    // 그 서버에 떠 있다고 적은 프로젝트의 줄입니다. 설정 순서이고, 서버에서 찾지 못한 것도 줄입니다.
    pub projects: Vec<DeployedProject>,
    // [Q1] 떠 있다고 적은 프로젝트에 이어지지 않았고 가리지 않은 묶음입니다. (이름 순)
    pub unregistered: Vec<UnregisteredDeploy>,
}

// 그 서버에 떠 있다고 적은 프로젝트 하나의 줄입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DeployedProject {
    // 설정에 등록한 프로젝트 이름입니다.
    pub name: String,
    // 무엇으로 이었는지입니다. null이면 이어진 것이 없는 줄(못 찾은 줄)입니다.
    pub linked_by: Option<LinkedBy>,
    // 그 서버에서 이 프로젝트의 컨테이너를 마지막으로 본 때입니다. 본 적이 없으면 null입니다.
    pub last_seen_at: Option<DateTime<Utc>>,
    // 반영된 커밋입니다.
    pub commit: DeployedCommit,
    // 받아 둔 기준 가지와 견준 끝입니다.
    pub compare: DeployCompare,
    // 이어진 컨테이너의 compose 폴더입니다. compose 폴더가 없으면 빕니다.
    pub folders: Vec<DeployedFolder>,
    // 이어진 컨테이너입니다. (이름 순)
    pub containers: Vec<DeployedContainer>,
}

// 반영된 커밋과 그것을 읽은 곳입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DeployedCommit {
    // 소문자 16진 7~64자입니다(읽은 길이 그대로). source가 mixed나 unknown이면 null입니다.
    pub value: Option<String>,
    // 어디서 읽었는지입니다.
    pub source: CommitSource,
    // 이어진 컨테이너 가운데 일부에서만 읽었으면 참입니다.
    pub partial: bool,
}

// 반영된 커밋을 받아 둔 기준 가지와 견준 끝입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DeployCompare {
    // 견준 끝입니다.
    pub result: CompareResult,
    // result가 not-comparable이나 unknown일 때의 까닭입니다. 그 밖에는 null입니다.
    pub reason: Option<CompareReason>,
    // 견준 기준 가지의 이름입니다.
    pub base: Option<String>,
    // 견준 기준 가지의 짧은 커밋입니다.
    pub base_commit: Option<String>,
    // 반영된 커밋이 기준 가지보다 뒤처진 커밋 수입니다. 세지 못했으면 null입니다.
    pub behind: Option<u32>,
    // 반영된 커밋이 기준 가지보다 앞선 커밋 수입니다. 세지 못했으면 null입니다.
    pub ahead: Option<u32>,
}

// 이어진 컨테이너의 compose 폴더 하나입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DeployedFolder {
    // 서버의 홈을 ~로 줄인 폴더입니다.
    pub path: String,
    // 커밋의 근원으로 쓸 수 있는 폴더의 가지입니다. 그 밖에는 null입니다.
    pub branch: Option<String>,
}

// 컨테이너 하나입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DeployedContainer {
    // 컨테이너 이름입니다.
    pub name: String,
    // compose 서비스입니다. 없으면 null입니다.
    pub service: Option<String>,
    // 이미지 글입니다. 글자 규칙에 어긋나면 null입니다.
    pub image: Option<String>,
    // 상태입니다.
    pub status: ContainerStatus,
    // 상태 확인의 끝입니다.
    pub health: ContainerHealth,
    // 다시 시작 수입니다. 모르면 null입니다.
    pub restarts: Option<u32>,
    // 종료 코드입니다. docker가 준 그대로라 도는 컨테이너도 0이고, 모르면 null입니다.
    pub exit_code: Option<i32>,
    // 그 컨테이너의 이미지 라벨이나 꼬리표에서 읽은 커밋입니다. 등록하지 않은 것의 줄에서는 null입니다.
    pub commit: Option<String>,
}

// [Q1] 떠 있다고 적은 프로젝트에 이어지지 않은 묶음 하나입니다. compose 묶음마다 한 줄이고 compose 밖의 컨테이너는 하나가 한 줄입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UnregisteredDeploy {
    // compose 묶음의 이름(compose가 참)이거나 컨테이너 이름(거짓)입니다.
    pub name: String,
    // compose 묶음인지입니다.
    pub compose: bool,
    // 그 묶음에서 읽은 저장소(주인/이름)입니다. 주인이 개인 계정 목록에 있을 때만 적습니다.
    pub repo: Option<String>,
    // repo를 저장소의 아래 폴더인 폴더의 원격에서만 읽었으면 참입니다. 키가 없으면 거짓으로 읽습니다.
    #[serde(default)]
    pub repo_from_parent: bool,
    // 등록할 때 원격 주소를 채우는 데 쓰는 호스트입니다. github.com이거나 null입니다.
    pub repo_host: Option<String>,
    // 같은 저장소로 등록한 프로젝트 가운데 이 서버에 떠 있다고 적지 않은 것의 이름입니다. (설정 순서)
    pub same_repo_as: Vec<String>,
    // 가르지 못한 묶음이면 그 까닭입니다. 다 읽은 묶음은 null입니다.
    pub unread: Option<UnreadReason>,
    // 그 묶음의 컨테이너입니다. (이름 순)
    pub containers: Vec<DeployedContainer>,
}

impl DeploySection {
    // 이 칸을 읽은 때에 이어진 줄인지입니다. linked_by가 있고 last_seen_at이 read_at보다 앞서지 않은 줄입니다.
    // 지난 줄을 그대로 둔 줄과 못 찾은 줄은 거짓이고, read_at이나 last_seen_at이 없는 맞지 않는 값도 거짓입니다.
    pub fn is_current(&self, row: &DeployedProject) -> bool {
        match (row.linked_by, self.read_at, row.last_seen_at) {
            (Some(_), Some(read_at), Some(seen)) => seen >= read_at,
            _ => false,
        }
    }
}

impl DeployedProject {
    // 서버에서 찾지 못한 줄입니다. 이어진 것이 없고 커밋과 견준 끝은 모름이며 폴더와 컨테이너는 빕니다.
    // 마지막으로 본 때는 받은 값 그대로입니다.
    pub fn not_found(name: &str, last_seen_at: Option<DateTime<Utc>>) -> DeployedProject {
        DeployedProject {
            name: name.to_string(),
            linked_by: None,
            last_seen_at,
            commit: DeployedCommit {
                value: None,
                source: CommitSource::Unknown,
                partial: false,
            },
            compare: DeployCompare {
                result: CompareResult::Unknown,
                reason: Some(CompareReason::NoCommit),
                base: None,
                base_commit: None,
                behind: None,
                ahead: None,
            },
            folders: Vec::new(),
            containers: Vec::new(),
        }
    }
}

impl DeployedCommit {
    // 증거 줄과 글 출력이 함께 쓰는 반영된 커밋의 글입니다. 앞 7자 뒤의 괄호에 근원을 적습니다.
    // 근원의 글은 `이미지 라벨`, `이미지 꼬리표`, `서버 폴더, 도는 것과 다를 수 있음`이고, 글이 없는 근원(mixed, unknown)은
    // 괄호 없이 앞 7자만 적습니다. 커밋을 모르면 None입니다.
    pub fn short_with_source(&self) -> Option<String> {
        let value = self.value.as_deref()?;
        // 손으로 고친 보고서의 값이어도 글자 경계에서 자르도록 바이트가 아니라 글자로 셉니다.
        let short: String = value.chars().take(7).collect();
        let source = match self.source {
            CommitSource::ImageLabel => "이미지 라벨",
            CommitSource::ImageTag => "이미지 꼬리표",
            CommitSource::ServerFolder => "서버 폴더, 도는 것과 다를 수 있음",
            CommitSource::Mixed | CommitSource::Unknown => return Some(short),
        };
        Some(format!("{short} ({source})"))
    }
}

impl DeployCompare {
    // 견준 기준 가지의 글입니다. 가지 이름과 짧은 커밋 가운데 있는 것만 빈칸 하나로 잇고, 둘 다 없으면 None입니다.
    // None만 없는 값으로 봅니다. 빈 글은 견주는 쪽이 None으로 바꿔 적습니다.
    pub fn base_text(&self) -> Option<String> {
        let parts: Vec<&str> = [self.base.as_deref(), self.base_commit.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::{Value, json};

    // 설계의 본보기에서 구역의 deploy 값입니다.
    fn example() -> Value {
        serde_json::from_str(&crate::report::tests::deploy_example()).unwrap()
    }

    // 값을 묶음으로 읽습니다.
    fn read(value: Value) -> DeploySection {
        serde_json::from_value(value).unwrap()
    }

    // 묶음 일곱 어디에 이 실행 파일이 모르는 키가 와도 건너뛰어 읽고, 다시 쓰면 그 키가 빠집니다.
    #[test]
    fn unknown_keys_inside_deploy_are_skipped() {
        // 묶음 타입마다 한 자리입니다. 빈 글은 묶음 전체(DeploySection)입니다.
        let places = [
            "",
            "/projects/0",
            "/projects/0/commit",
            "/projects/0/compare",
            "/projects/0/folders/0",
            "/projects/0/containers/0",
            // [Q1] 등록하지 않은 것의 줄입니다.
            "/unregistered/0",
        ];
        for place in places {
            let mut given = example();
            let later = json!({"state": "brand-new", "rows": [1, null]});
            let object = given.pointer_mut(place).unwrap().as_object_mut().unwrap();
            assert!(
                object.insert("later".to_string(), later).is_none(),
                "{place}"
            );
            let wrote = serde_json::to_value(read(given)).unwrap();
            assert_eq!(wrote, example(), "{place}");
        }
    }

    // 설계의 본보기를 읽어 다시 쓰면 칸의 차례까지 같은 글이 되고, 칸마다 설계의 값으로 읽힙니다.
    #[test]
    fn the_design_example_deploy_reads_and_writes_back_the_same() {
        let deploy = read(example());
        assert_eq!(serde_json::to_value(&deploy).unwrap(), example());
        let compact: String = crate::report::tests::deploy_example()
            .split_whitespace()
            .collect();
        assert_eq!(serde_json::to_string(&deploy).unwrap(), compact);

        assert_eq!(deploy.state, DeployState::Read);
        assert_eq!((deploy.unsorted, deploy.withheld), (1, 0));
        let blog = &deploy.projects[0];
        assert_eq!(blog.linked_by, Some(LinkedBy::SourceLabel));
        assert_eq!(blog.commit.value, Some("a".repeat(40)));
        assert_eq!(blog.commit.source, CommitSource::ImageLabel);
        assert_eq!(blog.compare.result, CompareResult::Behind);
        assert_eq!(
            (blog.compare.behind, blog.compare.ahead),
            (Some(3), Some(0))
        );
        assert_eq!(blog.containers[0].status, ContainerStatus::Running);
        assert_eq!(blog.containers[0].health, ContainerHealth::Healthy);
        let wiki = &deploy.projects[1];
        assert_eq!(wiki.linked_by, None);
        assert_eq!(wiki.compare.reason, Some(CompareReason::NoCommit));
        // [Q1] 등록하지 않은 것의 줄입니다.
        assert_eq!(deploy.unregistered[0].unread, Some(UnreadReason::Timeout));
        assert_eq!(
            deploy.unregistered[1].repo.as_deref(),
            Some("demo/demo-shop")
        );
        assert_eq!(
            deploy.unregistered[1].repo_host.as_deref(),
            Some("github.com")
        );
    }

    // 묶음 안의 낱말 자리마다 이 실행 파일이 모르는 글이 와도 읽히고, 다시 쓰면 그 자리만 받아 주는 낱말이 됩니다.
    #[test]
    fn unknown_words_inside_deploy_become_catch_alls() {
        let places = [
            ("/state", "unknown"),
            ("/projects/0/linkedBy", "other"),
            ("/projects/0/commit/source", "unknown"),
            ("/projects/0/compare/result", "unknown"),
            ("/projects/1/compare/reason", "other"),
            ("/projects/0/containers/0/status", "other"),
            ("/projects/0/containers/0/health", "other"),
            // [Q1] 등록하지 않은 것의 줄입니다.
            ("/unregistered/0/unread", "other"),
        ];
        for (place, caught) in places {
            let mut given = example();
            assert!(given.pointer(place).unwrap().is_string(), "{place}");
            *given.pointer_mut(place).unwrap() = json!("new-word");
            let mut want = example();
            *want.pointer_mut(place).unwrap() = json!(caught);
            let wrote = serde_json::to_value(read(given)).unwrap();
            assert_eq!(wrote, want, "{place}");
        }
    }

    // [Q1] 등록하지 않은 것의 줄에 repoFromParent 키가 없으면 거짓으로 읽고, 참은 참으로 읽어 그대로 씁니다.
    #[test]
    fn a_missing_repo_from_parent_reads_as_false() {
        let mut without = example();
        let row = without
            .pointer_mut("/unregistered/1")
            .unwrap()
            .as_object_mut()
            .unwrap();
        assert!(row.remove("repoFromParent").is_some());
        let deploy = read(without);
        assert!(!deploy.unregistered[1].repo_from_parent);
        assert_eq!(serde_json::to_value(&deploy).unwrap(), example());

        let mut given = example();
        *given.pointer_mut("/unregistered/1/repoFromParent").unwrap() = json!(true);
        let deploy = read(given.clone());
        assert!(deploy.unregistered[1].repo_from_parent);
        assert_eq!(serde_json::to_value(&deploy).unwrap(), given);
    }

    // 값이 없는 칸은 키를 빼지 않고 null로 쓰고 null을 없는 값으로 읽습니다. 종료 코드는 음수도 그대로입니다.
    #[test]
    fn null_values_and_a_negative_exit_code_read_and_write_back() {
        let never = DeploySection {
            state: DeployState::Timeout,
            tried_at: Utc.with_ymd_and_hms(2026, 12, 12, 1, 0, 13).unwrap(),
            read_at: None,
            unsorted: 0,
            withheld: 0,
            projects: Vec::new(),
            unregistered: Vec::new(),
        };
        let never_json = json!({
            "state": "timeout", "triedAt": "2026-12-12T01:00:13Z", "readAt": null,
            "unsorted": 0, "withheld": 0, "projects": [], "unregistered": [],
        });
        assert_eq!(serde_json::to_value(&never).unwrap(), never_json);
        assert_eq!(
            serde_json::from_value::<DeploySection>(never_json).unwrap(),
            never
        );

        let folder = DeployedFolder {
            path: "~/dev/demo-blog".to_string(),
            branch: None,
        };
        let folder_json = json!({"path": "~/dev/demo-blog", "branch": null});
        assert_eq!(serde_json::to_value(&folder).unwrap(), folder_json);
        assert_eq!(
            serde_json::from_value::<DeployedFolder>(folder_json).unwrap(),
            folder
        );

        let exited = DeployedContainer {
            name: "demo-blog-web-1".to_string(),
            service: None,
            image: None,
            status: ContainerStatus::Exited,
            health: ContainerHealth::None,
            restarts: None,
            exit_code: Some(-1),
            commit: None,
        };
        let exited_json = json!({
            "name": "demo-blog-web-1", "service": null, "image": null, "status": "exited",
            "health": "none", "restarts": null, "exitCode": -1, "commit": null,
        });
        assert_eq!(serde_json::to_value(&exited).unwrap(), exited_json);
        assert_eq!(
            serde_json::from_value::<DeployedContainer>(exited_json.clone()).unwrap(),
            exited
        );

        let unknown_code = DeployedContainer {
            exit_code: None,
            ..exited
        };
        let mut unknown_code_json = exited_json;
        unknown_code_json["exitCode"] = json!(null);
        assert_eq!(
            serde_json::to_value(&unknown_code).unwrap(),
            unknown_code_json
        );
        assert_eq!(
            serde_json::from_value::<DeployedContainer>(unknown_code_json).unwrap(),
            unknown_code
        );

        let compare = DeployCompare {
            result: CompareResult::NotComparable,
            reason: Some(CompareReason::Shallow),
            base: Some("main".to_string()),
            base_commit: Some("a1b2c3d".to_string()),
            behind: None,
            ahead: None,
        };
        let compare_json = json!({
            "result": "not-comparable", "reason": "shallow", "base": "main",
            "baseCommit": "a1b2c3d", "behind": null, "ahead": null,
        });
        assert_eq!(serde_json::to_value(&compare).unwrap(), compare_json);
        assert_eq!(
            serde_json::from_value::<DeployCompare>(compare_json).unwrap(),
            compare
        );
    }
}
