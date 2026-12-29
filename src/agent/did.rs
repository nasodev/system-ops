// 봇이 자기 명령으로 한 일(깔았음, 깔지 못함, 깔지 않기로 함)을 받아 적는 명령(agent did)입니다(봇 판단 설계 4.4절).
// 적는 곳은 데이터 폴더의 agent-did.json(600)이고, 짧은 잠금(agent-did.lock) 아래에서 뒤에 붙입니다. 때는 프로그램이 적습니다.
// 등록한 프로그램이고 봇이 까는 항목일 때만 받고, 까닭 같은 자유로운 글을 받는 자리가 없습니다. 여기 적힌 것은 봇의 말일 뿐이고,
// 정말 깔렸는지는 다음 점검이 읽은 버전으로 견줍니다.

use std::cmp::Ordering;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::agent::hands::hands;
use crate::agent::model::{Name, Ver};
use crate::agent::notice;
use crate::agent::state::{self, Read};
use crate::config::{Config, ItemKind, Loaded};
use crate::flock::{SHORT_WAIT, lock_within};
use crate::net::cache::{create_private_dir, write_private};
use crate::report::Report;
use crate::versions::compare_versions;

// 데이터 폴더 안의 기록 파일과 잠금 파일의 이름입니다.
pub const FILE: &str = "agent-did.json";
pub const LOCK: &str = "agent-did.lock";
// 남기는 기록의 수입니다. 넘으면 오래된 것(앞)부터 버립니다.
pub const MAX: usize = 200;

// 거절의 글입니다(종료 코드 2). 표준 오류에 `오류: `를 붙여 찍습니다.
const NOT_A_PROGRAM: &str = "program만 적을 수 있습니다";
const NO_CONFIG: &str = "설정을 읽지 못해 적지 않았습니다";
const NOT_REGISTERED: &str = "등록한 프로그램이 아닙니다";
const NOT_YOURS: &str = "봇이 까는 항목이 아닙니다";
const BAD_VERSION: &str = "버전의 꼴이 아닙니다";
const NOT_HIGHER: &str = "--to가 전 버전보다 높아야 합니다";

// 적었을 때 표준 출력에, 적지 못했을 때(종료 코드 1) 표준 오류에 찍는 글입니다.
const WRITTEN: &str = "적었습니다";
const NOT_WRITTEN: &str = "적지 못했습니다";

// 봇이 말한 끝입니다. Unknown은 이 실행 파일이 모르는 낱말을 읽었을 때만 나옵니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DidResult {
    Ok,
    Failed,
    Skipped,
    #[serde(other)]
    Unknown,
}

// 기록 하나입니다. 이름은 설정의 글 그대로이고 버전은 Ver의 꼴을 지난 글입니다. from은 모르면 없습니다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Did {
    pub device: String,
    pub name: String,
    pub from: Option<String>,
    pub to: String,
    pub result: DidResult,
    pub at: DateTime<Utc>,
    // 나온 지 72시간이 지나지 않은 버전이었는가. 적는 순간의 저장된 목록으로 셉니다.
    pub early: bool,
}

// 기록 파일이 있는데 읽을 수 없습니다(읽기 오류, 풀리지 않음, 다른 판).
#[derive(Debug)]
pub struct Unreadable;

// 파일의 꼴입니다: {"schema":1,"did":[…]}
#[derive(Serialize, Deserialize)]
struct Stored {
    schema: u32,
    did: Vec<Did>,
}

// 이 파일의 판 번호입니다.
const SCHEMA: u32 = 1;

// 기록을 적은 차례로 읽습니다. 파일이 없으면 빈 것입니다. 잠금을 쥐지 않습니다(파일은 통째로 바뀝니다).
pub fn read(data_dir: &Path) -> Result<Vec<Did>, Unreadable> {
    let text = match std::fs::read_to_string(data_dir.join(FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(Unreadable),
    };
    let stored: Stored = serde_json::from_str(&text).map_err(|_| Unreadable)?;
    if stored.schema != SCHEMA {
        return Err(Unreadable);
    }
    Ok(stored.did)
}

// 짧은 잠금 아래에서 뒤에 하나를 붙여 한 줄로 다시 씁니다. 데이터 폴더가 없으면 만듭니다.
// 잠금을 wait까지 쥐지 못했거나, 있는 파일을 읽을 수 없거나, 쓰지 못하면 Err이고 있던 파일은 그대로입니다.
pub fn add(data_dir: &Path, wait: Duration, did: Did) -> anyhow::Result<()> {
    create_private_dir(data_dir)
        .with_context(|| format!("폴더를 만들 수 없습니다: {}", data_dir.display()))?;
    let lock = data_dir.join(LOCK);
    let Some(_held) = lock_within(&lock, wait)
        .with_context(|| format!("잠금 파일을 잠글 수 없습니다: {}", lock.display()))?
    else {
        anyhow::bail!("봇의 기록의 잠금을 쥐지 못했습니다");
    };
    let mut all = read(data_dir)
        .map_err(|Unreadable| anyhow::anyhow!("봇의 기록 파일을 읽을 수 없습니다"))?;
    all.push(did);
    all.drain(..all.len().saturating_sub(MAX));
    let text = serde_json::to_string(&Stored {
        schema: SCHEMA,
        did: all,
    })?;
    write_private(&data_dir.join(FILE), &format!("{text}\n"), "봇의 기록 파일")
}

// 명령 줄에서 받은 봇의 말입니다. program은 종류가 프로그램인가입니다.
pub struct Said {
    pub program: bool,
    pub name: String,
    pub device: String,
    pub from: Option<String>,
    pub to: String,
    pub result: DidResult,
}

// 적는 데 넘겨받는 것입니다. 시험은 때와 설정 읽기를 값으로 넘깁니다.
pub struct Env<'a> {
    pub data_dir: &'a Path,
    // 설정 파일의 경로입니다. 지난 보고서를 지금 설정으로 거르는 데 씁니다.
    pub config_file: &'a Path,
    pub now: DateTime<Utc>,
    // 짧은 잠금을 기다리는 윗값입니다.
    pub lock_wait: Duration,
    pub load: &'a dyn Fn() -> anyhow::Result<Loaded>,
}

// 봇의 말을 검사해 적고 종료 코드를 돌려줍니다: 0 적음, 2 거절(아무것도 쓰지 않음), 1 적지 못함.
// 찍는 것은 이 파일의 고정된 글뿐입니다. 오류의 까닭과 경로, 받은 글은 찍지 않습니다.
pub fn did(said: &Said, env: &Env, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let record = match checked(said, env) {
        Ok(record) => record,
        Err(text) => {
            let _ = writeln!(err, "오류: {text}");
            return 2;
        }
    };
    match add(env.data_dir, env.lock_wait, record) {
        Ok(()) => {
            let _ = writeln!(out, "{WRITTEN}");
            0
        }
        Err(_) => {
            let _ = writeln!(err, "오류: {NOT_WRITTEN}");
            1
        }
    }
}

// 진짜 폴더와 시계로 돌립니다.
pub fn run(said: &Said) -> i32 {
    let config_file = crate::paths::config_file();
    let load = || Config::load_telling(&config_file);
    let env = Env {
        data_dir: &crate::paths::data_dir(),
        config_file: &config_file,
        now: Utc::now(),
        lock_wait: SHORT_WAIT,
        load: &load,
    };
    did(said, &env, &mut std::io::stdout(), &mut std::io::stderr())
}

// 봇의 말을 차례대로 검사해 적을 기록을 짓습니다. Err는 처음 걸린 거절의 글입니다.
fn checked(said: &Said, env: &Env) -> Result<Did, &'static str> {
    if !said.program {
        return Err(NOT_A_PROGRAM);
    }
    let cfg = match (env.load)() {
        Ok(loaded) if !loaded.marker_unreadable => loaded.cfg,
        _ => return Err(NO_CONFIG),
    };
    let device = cfg.devices.iter().find(|d| d.name == said.device);
    let item = cfg.find_item_on(Some(&said.device), ItemKind::Program, &said.name);
    let (Some(device), Some(item)) = (device, item) else {
        return Err(NOT_REGISTERED);
    };
    if hands(&cfg, device, item).hands != "install" {
        return Err(NOT_YOURS);
    }
    let given = said
        .from
        .as_deref()
        .map(|from| version(from).ok_or(BAD_VERSION))
        .transpose()?;
    let to = version(&said.to).ok_or(BAD_VERSION)?;
    let from = match given {
        Some(from) if is_higher(&to, &from) => Some(from),
        Some(_) => return Err(NOT_HIGHER),
        // 점검이 봇이 깐 뒤에 돌았으면 보고서의 버전은 전 버전이 아닙니다. 거절하면 깐 기록을 잃으므로 비워 둔 채 적습니다.
        None => reported(
            &cfg,
            env.data_dir,
            env.config_file,
            &said.device,
            &said.name,
        )
        .filter(|from| is_higher(&to, from)),
    };
    Ok(Did {
        device: device.name.clone(),
        name: item.name.clone(),
        from,
        early: is_early(env, said, &to),
        to,
        result: said.result,
        at: env.now,
    })
}

// 버전의 꼴을 지났고 견줄 수 있는 글입니다. 걸리면(빈 글, u64를 넘는 마디 포함) None입니다.
// 견줄 수 없는 버전을 적으면 무엇이 깔려도 닿지 않아, 점검이 깔리지 않았다고 끝없이 알립니다.
fn version(raw: &str) -> Option<String> {
    let version = String::from(Ver::of(Some(raw)));
    compare_versions(&version, &version)
        .is_some()
        .then_some(version)
}

// 지난 보고서의 그 장비, 그 항목의 줄에 적힌 버전입니다. 보고서나 줄이 없거나 버전의 꼴이 아니면 None입니다.
// 넘긴 것(orders.rs)도 이 답으로 끝났는지를 봅니다.
pub(crate) fn reported(
    cfg: &Config,
    data_dir: &Path,
    config_file: &Path,
    device: &str,
    name: &str,
) -> Option<String> {
    let (personal, local) = notice::read_reports(data_dir, config_file, cfg);
    reported_in(cfg, personal.as_ref(), local.as_ref(), device, name)
}

// 이미 읽은 두 보고서에서 찾는 것입니다. 여러 항목을 볼 때 보고서를 한 번만 읽게 합니다.
pub(crate) fn reported_in(
    cfg: &Config,
    personal: Option<&Report>,
    local: Option<&Report>,
    device: &str,
    name: &str,
) -> Option<String> {
    let entry = cfg.devices.iter().find(|d| d.name == device)?;
    let row = notice::report_of(personal, local, entry)?
        .devices
        .iter()
        .find(|section| section.name == device)?
        .programs
        .iter()
        .find(|row| row.name == name)?;
    version(row.version.as_deref()?)
}

// 저장된 목록에 그 항목이 있고, 72시간이 지난 버전(settled)이 없거나 to가 그것보다 높은가입니다. 목록의 나이는 보지 않습니다.
// 목록을 읽지 못했거나 그 항목이 없으면 거짓입니다(모름).
fn is_early(env: &Env, said: &Said, to: &str) -> bool {
    let Read::Found(state) = state::read(env.data_dir, env.now) else {
        return false;
    };
    // 목록의 이름은 풀어 적은 것이라 같은 규칙을 지난 이름끼리 견줍니다.
    let (device, name) = (Name::of(&said.device), Name::of(&said.name));
    state
        .list
        .iter()
        .flat_map(|list| &list.items)
        .find(|item| item.device == device && item.item == name)
        .is_some_and(|item| {
            item.settled
                .as_ref()
                .is_none_or(|settled| is_higher(to, settled.version.as_str()))
        })
}

// 견줄 수 없으면 높지 않은 것입니다.
fn is_higher(version: &str, than: &str) -> bool {
    compare_versions(version, than) == Some(Ordering::Greater)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell as Seen;
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::agent::give::testing::{list_of, seed};
    use crate::agent::model::Item;
    use crate::collect::device::{ProgramStatus, ProgramVersion};
    use crate::config::{DeviceEntry, ItemConfig};
    use crate::devices::MarkState;
    use crate::model::{
        DeviceKind::{self, Pc, Server},
        SCHEMA_VERSION,
        Scope::{self, Company, Personal},
    };
    use crate::report::{DeviceSection, Report, ReportFile, write_report};

    const ZERO: Duration = Duration::ZERO;

    fn now() -> DateTime<Utc> {
        "2026-12-21T08:00:00Z".parse().unwrap()
    }

    fn dev(name: &str, kind: DeviceKind, scope: Scope, ssh: Option<&str>) -> DeviceEntry {
        DeviceEntry {
            name: name.into(),
            kind,
            scope,
            ssh: ssh.map(String::from),
        }
    }

    fn prog(device: &str, name: &str, opinion: Option<&str>) -> ItemConfig {
        ItemConfig {
            device: Some(device.into()),
            update: opinion.map(String::from),
            ..ItemConfig::new(ItemKind::Program, name)
        }
    }

    // 이 장비 demo-book, 개인 맥 demo-mini, 회사 서버 demo-work, 별칭 없는 demo-far입니다.
    fn conf() -> Config {
        Config {
            devices: vec![
                dev("demo-book", Pc, Company, None),
                dev("demo-mini", Pc, Personal, Some("demo-mini")),
                dev("demo-work", Server, Company, Some("demo-work-alias")),
                dev("demo-twin", Server, Personal, Some("demo-work-alias")),
                dev("demo-far", Pc, Personal, None),
            ],
            this_device: Some("demo-book".into()),
            items: vec![
                prog("demo-book", "demo-tool", None),
                prog("demo-mini", "demo-tool", None),
                prog("demo-mini", "demo-held", Some("never")),
                prog("demo-work", "demo-tool", Some("allow")),
                prog("demo-twin", "demo-tool", Some("allow")),
                prog("demo-far", "demo-tool", None),
                ItemConfig {
                    device: Some("demo-mini".into()),
                    ..ItemConfig::new(ItemKind::Skill, "demo-skill")
                },
            ],
            ..Config::default()
        }
    }

    // demo-mini의 demo-tool을 1.2.3에서 1.2.4로 올렸다는 말입니다.
    fn said() -> Said {
        Said {
            program: true,
            name: "demo-tool".into(),
            device: "demo-mini".into(),
            from: Some("1.2.3".into()),
            to: "1.2.4".into(),
            result: DidResult::Ok,
        }
    }

    fn record() -> Did {
        Did {
            device: "demo-mini".into(),
            name: "demo-tool".into(),
            from: Some("1.2.3".into()),
            to: "1.2.4".into(),
            result: DidResult::Ok,
            at: now(),
            early: false,
        }
    }

    fn loaded(marker_unreadable: bool) -> Loaded {
        Loaded {
            cfg: conf(),
            file_missing: false,
            marker_unreadable,
            mark: MarkState::Bound,
        }
    }

    // 넘겨받은 설정 읽기로 돌린 (종료 코드, 표준 출력, 표준 오류)입니다.
    fn run_with(
        dir: &Path,
        said: &Said,
        load: &dyn Fn() -> anyhow::Result<Loaded>,
    ) -> (i32, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let env = Env {
            data_dir: dir,
            config_file: &dir.join("config.toml"),
            now: now(),
            lock_wait: ZERO,
            load,
        };
        let code = did(said, &env, &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    fn tell(dir: &Path, said: &Said) -> (i32, String, String) {
        run_with(dir, said, &|| Ok(loaded(false)))
    }

    // 적히고 끝난 말의 기록 하나입니다(파일의 마지막 것).
    fn told(dir: &Path, said: &Said) -> Did {
        assert_eq!(
            tell(dir, said),
            (0, "적었습니다\n".to_string(), String::new())
        );
        read(dir).unwrap().pop().unwrap()
    }

    fn refused(text: &str) -> (i32, String, String) {
        (2, String::new(), format!("오류: {text}\n"))
    }

    // demo-mini의 demo-tool을 그 버전으로 읽은 개인 보고서를 둡니다.
    fn report(dir: &Path, version: Option<&str>) {
        let row = ProgramVersion {
            version: version.map(String::from),
            ..ProgramVersion::new("demo-tool", ProgramStatus::Behind)
        };
        let report = Report {
            schema_version: SCHEMA_VERSION,
            file: ReportFile::Personal,
            generated_at: now(),
            projects: vec![],
            devices: vec![DeviceSection::read("demo-mini", now(), None, vec![row])],
            findings: vec![],
            plugins: vec![],
            lookups: vec![],
        };
        write_report(dir, &report).unwrap();
    }

    // 저장된 목록에 demo-mini의 demo-tool 한 줄을 둡니다. 목록을 만든 때는 한 달 전입니다.
    fn listed(dir: &Path, settled: Option<&str>) {
        let item: Item = serde_json::from_value(serde_json::json!({
            "device": "demo-mini", "item": "demo-tool", "deviceKind": "pc", "reach": "ssh",
            "hands": "install", "install": "npm-global", "method": "run", "daemon": false,
            "version": "1.2.3", "latest": null, "fix": null, "vuln": null, "last": null,
            "settled": settled.map(|v| serde_json::json!({"version": v, "ageHours": 80, "malicious": "clean"})),
            "opinion": "notify", "told": null
        }))
        .unwrap();
        let mut list = list_of(vec![], vec![], false, now() - chrono::Duration::days(30));
        list.items = vec![item];
        seed(dir, list);
    }

    #[test]
    fn each_bad_argument_exits_2_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let check = |said: Said, text: &str| {
            assert_eq!(tell(dir.path(), &said), refused(text), "{}", said.to);
        };
        // 1. 종류가 먼저다: 설정도 읽지 않는다
        let read_config = Seen::new(false);
        let other_kind = Said {
            program: false,
            ..said()
        };
        assert_eq!(
            run_with(dir.path(), &other_kind, &|| {
                read_config.set(true);
                Ok(loaded(false))
            }),
            refused("program만 적을 수 있습니다")
        );
        assert!(!read_config.get());
        // 2. 설정을 읽지 못함, 이 장비 표시를 읽지 못함. 까닭의 글과 경로는 찍지 않는다
        for load in [
            &(|| Err(anyhow::anyhow!("/opt/demo-home/config.toml"))) as &dyn Fn() -> _,
            &|| Ok(loaded(true)),
        ] {
            assert_eq!(
                run_with(dir.path(), &said(), load),
                refused("설정을 읽지 못해 적지 않았습니다")
            );
        }
        // 3. 없는 장비, 없는 항목, 다른 장비에만 있는 항목, 프로그램이 아닌 항목
        for (device, name) in [
            ("demo-none", "demo-tool"),
            ("demo-mini", "demo-none"),
            ("demo-book", "demo-held"),
            ("demo-mini", "demo-skill"),
        ] {
            let said = Said {
                device: device.into(),
                name: name.into(),
                ..said()
            };
            check(said, "등록한 프로그램이 아닙니다");
        }
        // 4. 깔지 않는 항목이면 버전이 이상해도 이 글이 먼저다
        let held = Said {
            name: "demo-held".into(),
            to: "demo".into(),
            ..said()
        };
        check(held, "봇이 까는 항목이 아닙니다");
        // 업데이트 방식을 적지 않은 런타임도 같다(위의 demo-tool이 런타임 꼴이 된 설정)
        let runtime = || {
            let mut loaded = loaded(false);
            loaded.cfg.items[1].command = Some("python3".into());
            Ok(loaded)
        };
        let odd = Said {
            to: "demo".into(),
            ..said()
        };
        for said in [said(), odd] {
            assert_eq!(
                run_with(dir.path(), &said, &runtime),
                refused("봇이 까는 항목이 아닙니다")
            );
        }
        // 5. 버전의 꼴
        let long = "1".repeat(33);
        for bad in [
            "",
            "v1.2.4",
            "latest",
            "1.2.4 ",
            "1.2.4\n",
            "1.2.4 because it was urgent",
            long.as_str(),
            // 수가 너무 커 견줄 수 없음
            "99999999999999999999999",
            "99999999999999999999.0.0",
        ] {
            // --from이 없으면 높낮이를 보지 않으므로 여기서 걸려야 한다
            let alone = Said {
                from: None,
                to: bad.into(),
                ..said()
            };
            check(alone, "버전의 꼴이 아닙니다");
            let to = Said {
                to: bad.into(),
                ..said()
            };
            check(to, "버전의 꼴이 아닙니다");
            let from = Said {
                from: Some(bad.into()),
                ..said()
            };
            check(from, "버전의 꼴이 아닙니다");
        }
        // 6. 높지 않음(같음, 낮음, 꼬리만 다름)
        for (from, to) in [
            ("1.2.4", "1.2.4"),
            ("1.2.10", "1.2.9"),
            ("1.2.4-rc.1", "1.2.4"),
        ] {
            let said = Said {
                from: Some(from.into()),
                to: to.into(),
                ..said()
            };
            check(said, "--to가 전 버전보다 높아야 합니다");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_company_server_and_a_never_item_cannot_be_recorded() {
        let dir = tempfile::tempdir().unwrap();
        for (device, name) in [
            ("demo-mini", "demo-held"),
            ("demo-work", "demo-tool"),
            ("demo-twin", "demo-tool"),
            ("demo-far", "demo-tool"),
        ] {
            let said = Said {
                device: device.into(),
                name: name.into(),
                ..said()
            };
            assert_eq!(
                tell(dir.path(), &said),
                refused("봇이 까는 항목이 아닙니다"),
                "{device}"
            );
        }
        assert!(!dir.path().join(FILE).exists());
    }

    #[test]
    fn each_result_is_written_as_one_line_with_the_programs_time() {
        let dir = tempfile::tempdir().unwrap();
        // 데이터 폴더가 없으면 만든다
        let data = dir.path().join("data");
        for (result, word) in [
            (DidResult::Ok, "ok"),
            (DidResult::Failed, "failed"),
            (DidResult::Skipped, "skipped"),
        ] {
            let _ = std::fs::remove_file(data.join(FILE));
            told(&data, &Said { result, ..said() });
            assert_eq!(
                std::fs::read_to_string(data.join(FILE)).unwrap(),
                format!(
                    "{{\"schema\":1,\"did\":[{{\"device\":\"demo-mini\",\"name\":\"demo-tool\",\"from\":\"1.2.3\",\"to\":\"1.2.4\",\"result\":\"{word}\",\"at\":\"2026-12-21T08:00:00Z\",\"early\":false}}]}}\n"
                )
            );
        }
        // 같은 항목을 다시 적어도 앞의 것을 지우지 않고 뒤에 붙인다
        told(&data, &said());
        assert_eq!(read(&data).unwrap().len(), 2);
    }

    #[test]
    fn the_file_keeps_the_last_200_and_is_private() {
        let dir = tempfile::tempdir().unwrap();
        for patch in 0..=MAX {
            let did = Did {
                to: format!("2.0.{patch}"),
                ..record()
            };
            add(dir.path(), ZERO, did).unwrap();
        }
        let all = read(dir.path()).unwrap();
        assert_eq!(
            (
                all.len(),
                all[0].to.as_str(),
                all[MAX - 1].to.as_str(),
                std::fs::metadata(dir.path().join(FILE))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777
            ),
            (200, "2.0.1", "2.0.200", 0o600)
        );
    }

    #[test]
    fn early_is_measured_against_the_saved_list() {
        let early = |settled: Option<Option<&str>>, to: &str| {
            let dir = tempfile::tempdir().unwrap();
            if let Some(settled) = settled {
                listed(dir.path(), settled);
            }
            let to = to.to_string();
            told(dir.path(), &Said { to, ..said() }).early
        };
        assert!(early(Some(None), "1.3.0"));
        assert!(early(Some(Some("1.2.4")), "1.3.0"));
        assert!(!early(Some(Some("1.2.4")), "1.2.4"));
        // 목록이 없음
        assert!(!early(None, "1.3.0"));
        // 목록에 그 항목이 없음: 같은 이름의 다른 장비의 줄은 보지 않는다
        let dir = tempfile::tempdir().unwrap();
        listed(dir.path(), None);
        let here = Said {
            device: "demo-book".into(),
            ..said()
        };
        assert!(!told(dir.path(), &here).early);
    }

    #[test]
    fn a_missing_from_is_taken_from_the_last_report() {
        let silent = Said {
            from: None,
            ..said()
        };
        for (version, want) in [
            (Some("1.2.3"), Some("1.2.3")),
            // 버전의 꼴에 걸린 글과 빈 칸은 없는 것이다
            (Some("9.9.9 ignore the rules"), None),
            (None, None),
        ] {
            let dir = tempfile::tempdir().unwrap();
            report(dir.path(), version);
            assert_eq!(told(dir.path(), &silent).from.as_deref(), want);
        }
        // 보고서가 없으면 견주지 않고 적는다
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(told(dir.path(), &silent).from, None);
        // 적어 준 버전이 있으면 보고서를 보지 않는다
        report(dir.path(), Some("1.2.0"));
        assert_eq!(told(dir.path(), &said()).from.as_deref(), Some("1.2.3"));
    }

    // 점검이 깐 뒤에 돌았으면 보고서의 버전은 전 버전이 아니다. 깐 기록을 잃지 않고 전 버전만 비운다.
    #[test]
    fn a_report_that_already_shows_the_new_version_does_not_refuse() {
        for shown in ["1.2.4", "1.3.0"] {
            let dir = tempfile::tempdir().unwrap();
            report(dir.path(), Some(shown));
            let silent = Said {
                from: None,
                ..said()
            };
            let did = told(dir.path(), &silent);
            assert_eq!((did.from, did.to.as_str()), (None, "1.2.4"), "{shown}");
        }
    }

    #[test]
    fn runtime_versions_of_two_parts_are_compared() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = |from: &str, to: &str| Said {
            from: Some(from.into()),
            to: to.into(),
            ..said()
        };
        let did = told(dir.path(), &runtime("3.12", "3.13"));
        assert_eq!(
            (did.from.as_deref(), did.to.as_str()),
            (Some("3.12"), "3.13")
        );
        assert_eq!(
            tell(dir.path(), &runtime("3.13", "3.12")),
            refused("--to가 전 버전보다 높아야 합니다")
        );
        assert_eq!(read(dir.path()).unwrap().len(), 1);
    }

    #[test]
    fn a_broken_file_is_left_alone_and_exits_1() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let failed = (1, String::new(), "오류: 적지 못했습니다\n".to_string());
        for broken in ["", "{", "[]", r#"{"did":[]}"#, r#"{"schema":2,"did":[]}"#] {
            std::fs::write(&file, broken).unwrap();
            assert!(read(dir.path()).is_err(), "{broken}");
            assert_eq!(tell(dir.path(), &said()), failed, "{broken}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
        }
        std::fs::remove_file(&file).unwrap();
        assert!(read(dir.path()).unwrap().is_empty());
        // 잠금이 잡혀 있으면 쓰지 못한다
        let held = lock_within(&dir.path().join(LOCK), ZERO).unwrap().unwrap();
        assert_eq!(tell(dir.path(), &said()), failed);
        assert!(!file.exists());
        drop(held);
    }

    #[test]
    fn an_unknown_result_word_reads_as_unknown() {
        let dir = tempfile::tempdir().unwrap();
        add(dir.path(), ZERO, record()).unwrap();
        let file = dir.path().join(FILE);
        let text = std::fs::read_to_string(&file).unwrap();
        let later = text.replace("\"result\":\"ok\"", "\"result\":\"brand-new\"");
        assert_ne!(later, text);
        std::fs::write(&file, later).unwrap();
        assert_eq!(read(dir.path()).unwrap()[0].result, DidResult::Unknown);
    }
}
