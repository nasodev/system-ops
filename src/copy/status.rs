// 복사본의 상태 파일 `copy-status.json`입니다. 점검이 복사본을 읽어도 되는지와 쓸기가 무엇을 지우는지가 이 파일의 줄에서 나옵니다.
// 읽기는 잠금 없이 하고(파일은 통째로 바뀝니다) 쓰기는 부르는 쪽이 점검 잠금을 쥐고 합니다.

use std::path::Path;

use chrono::{DateTime, SubsecRound, Utc};
use serde::{Deserialize, Serialize};

use super::{place, reason::Reason};
use crate::net::cache::{create_private_dir, write_private};

pub const FILE: &str = "copy-status.json";

// 이 파일의 판 번호입니다. 다른 값이면 깨진 것으로 읽습니다.
const SCHEMA: u32 = 1;

// 프로젝트 하나의 줄입니다. 없는 칸(url, okAt, reason)은 파일에서 빠집니다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub name: String,
    // place::folder_name(name)과 같아야 합니다.
    pub folder: String,
    // 마지막으로 받아 온 주소입니다. 받아 오기가 됐을 때 적습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    // 해 본 때입니다.
    pub tried_at: DateTime<Utc>,
    // 마지막으로 된 때입니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ok_at: Option<DateTime<Utc>>,
    // 마지막으로 해 본 것이 실패일 때만 있습니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    // 까닭 git으로 이어서 끝난 횟수입니다.
    pub git_failures: u32,
}

impl Line {
    // 복사본을 지우고 줄을 남길 때 받아 온 주소와 마지막으로 된 때를 비웁니다.
    pub fn clear_fetch(&mut self) {
        self.url = None;
        self.ok_at = None;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    // 이 파일을 쓴 설정 파일의 경로 글입니다.
    pub config: String,
    pub projects: Vec<Line>,
}

impl Status {
    pub fn new(config_file: &Path) -> Status {
        Status {
            config: config_text(config_file),
            projects: Vec::new(),
        }
    }

    pub fn line(&self, name: &str) -> Option<&Line> {
        self.projects.iter().find(|line| line.name == name)
    }

    pub fn line_mut(&mut self, name: &str) -> Option<&mut Line> {
        self.projects.iter_mut().find(|line| line.name == name)
    }

    // 프로젝트를 시작할 때 해 본 때만 적습니다. 없는 줄은 만듭니다(결정 18).
    pub fn start(&mut self, name: &str, now: DateTime<Utc>) -> &mut Line {
        let at = match self.projects.iter().position(|line| line.name == name) {
            Some(at) => at,
            None => {
                self.projects.push(Line {
                    name: name.to_string(),
                    folder: place::folder_name(name),
                    url: None,
                    tried_at: now,
                    ok_at: None,
                    reason: None,
                    git_failures: 0,
                });
                self.projects.len() - 1
            }
        };
        let line = &mut self.projects[at];
        line.tried_at = now;
        line
    }

    pub fn drop_line(&mut self, name: &str) -> Option<Line> {
        let at = self.projects.iter().position(|line| line.name == name)?;
        Some(self.projects.remove(at))
    }
}

// 파일의 꼴입니다. 칸의 차례가 파일의 차례입니다.
#[derive(Serialize, Deserialize)]
struct Stored {
    schema: u32,
    config: String,
    projects: Vec<Line>,
}

// 읽은 상태입니다. Missing은 파일이 없음, Ours는 지금 설정의 것, Foreign은 다른 설정의 것, Broken은 깨져 읽지 못함입니다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    Missing,
    Ours(Status),
    Foreign,
    Broken,
}

impl Seen {
    // 상태 파일에 그 프로젝트가 적혀 있는가입니다. 다른 설정의 것이거나 깨졌으면 어느 이름이나 적힌 것으로 봅니다.
    // 부르는 쪽이 복사본을 두는 프로젝트에만 묻습니다.
    pub fn lists(&self, project: &str) -> bool {
        match self {
            Seen::Missing => false,
            Seen::Ours(status) => status.projects.iter().any(|line| line.name == project),
            Seen::Foreign | Seen::Broken => true,
        }
    }

    // 지금 설정의 것일 때만 그 프로젝트의 줄입니다.
    pub fn line(&self, project: &str) -> Option<&Line> {
        match self {
            Seen::Ours(status) => status.projects.iter().find(|line| line.name == project),
            Seen::Missing | Seen::Foreign | Seen::Broken => None,
        }
    }
}

// 상태 파일에 적고 견주는 설정 파일의 경로 글입니다. 상대 경로에만 지금 폴더가 앞에 붙습니다(결정 36).
fn config_text(config_file: &Path) -> String {
    place::rooted(config_file).to_string_lossy().into_owned()
}

// 잠금 없이 읽기만 합니다. 폴더도 만들지 않습니다.
pub fn read(data_dir: &Path, config_file: &Path) -> Seen {
    let path = data_dir.join(FILE);
    // 심볼릭 링크를 따라가지 않습니다. 보통 파일이 아니면 읽지 않습니다.
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Seen::Missing,
        Ok(meta) if meta.file_type().is_file() => {}
        _ => return Seen::Broken,
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Seen::Broken;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Seen::Broken;
    };
    let Some(top) = value.as_object() else {
        return Seen::Broken;
    };
    // 다른 설정의 것인지를 schema와 줄보다 먼저 봅니다. 다른 설정이 쓴 파일을 깨진 것으로 보아 새로 쓰지 않게 하려는 것입니다.
    let written_by = top.get("config").and_then(|config| config.as_str());
    if written_by != Some(config_text(config_file).as_str()) {
        return Seen::Foreign;
    }
    let Ok(stored) = serde_json::from_value::<Stored>(value) else {
        return Seen::Broken;
    };
    if stored.schema != SCHEMA {
        return Seen::Broken;
    }
    // 폴더 이름은 프로젝트 이름에서 셈한 값뿐입니다. 상태 파일의 글이 지울 폴더를 고르지 못합니다.
    let mut names = std::collections::BTreeSet::new();
    for line in &stored.projects {
        if !names.insert(line.name.as_str()) || line.folder != place::folder_name(&line.name) {
            return Seen::Broken;
        }
    }
    Seen::Ours(Status {
        config: stored.config,
        projects: stored.projects,
    })
}

// 줄을 이름의 차례로 놓고 때를 초까지만 적어 통째로 바꿔 씁니다. 부르는 쪽이 점검 잠금을 쥡니다.
pub fn write(data_dir: &Path, status: &Status) -> anyhow::Result<()> {
    let mut projects = status.projects.clone();
    projects.sort_by(|a, b| a.name.cmp(&b.name));
    for line in &mut projects {
        line.tried_at = line.tried_at.trunc_subsecs(0);
        line.ok_at = line.ok_at.map(|at| at.trunc_subsecs(0));
    }
    let text = serde_json::to_string(&Stored {
        schema: SCHEMA,
        config: status.config.clone(),
        projects,
    })?;
    create_private_dir(data_dir)?;
    write_private(&data_dir.join(FILE), &text, "복사본의 상태 파일")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    const CFG: &str = "/opt/demo-home/.config/system-ops/config.toml";
    const BLOG: &str = "git@example.com:demo/demo-blog.git";

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn cfg() -> &'static Path {
        Path::new(CFG)
    }

    // 03:00:00에 해 본 것만 적힌 줄입니다.
    fn line(name: &str) -> Line {
        Line {
            name: name.into(),
            folder: place::folder_name(name),
            url: None,
            tried_at: at("2026-12-21T03:00:00Z"),
            ok_at: None,
            reason: None,
            git_failures: 0,
        }
    }

    // 임시 폴더와 그 안의 데이터 폴더 경로입니다(폴더는 만들지 않는다).
    fn data() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("data");
        (t, d)
    }

    // 상태 파일의 글입니다. projects는 줄들의 JSON이고, row는 줄 하나(extra는 triedAt 뒤에 끼우는 칸들)입니다.
    fn file_text(projects: &str) -> String {
        format!("{{\"schema\":1,\"config\":\"{CFG}\",\"projects\":[{projects}]}}")
    }

    fn row(name: &str, folder: &str, extra: &str) -> String {
        format!(
            "{{\"name\":\"{name}\",\"folder\":\"{folder}\",\"triedAt\":\"2026-12-21T03:00:00Z\"{extra},\"gitFailures\":0}}"
        )
    }

    // 그 글을 상태 파일로 둔 데이터 폴더를 읽습니다.
    fn seen_of(text: &str) -> Seen {
        let (_t, d) = data();
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join(FILE), text).unwrap();
        read(&d, cfg())
    }

    #[test]
    fn a_written_status_reads_back_as_ours() {
        let (_t, d) = data(); // 데이터 폴더가 아직 없다
        let full = Line {
            url: Some(BLOG.into()),
            ok_at: Some(at("2026-12-21T02:59:00Z")),
            reason: Some(Reason::Timeout),
            git_failures: 1,
            ..line("demo-site")
        };
        let late = Line {
            tried_at: at("2026-12-21T03:00:07.900Z"),
            ..line("demo-blog")
        };
        let status = Status {
            config: CFG.into(),
            projects: vec![full.clone(), late],
        };
        write(&d, &status).unwrap();
        let mode = std::fs::metadata(d.join(FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        // 초 아래는 버린다
        let back = Line {
            tried_at: at("2026-12-21T03:00:07Z"),
            ..line("demo-blog")
        };
        // 이름의 차례
        assert_eq!(
            read(&d, cfg()),
            Seen::Ours(Status {
                config: CFG.into(),
                projects: vec![back, full]
            })
        );
    }

    #[test]
    fn a_missing_file_is_missing() {
        let (_t, d) = data();
        assert_eq!(read(&d, cfg()), Seen::Missing); // 데이터 폴더도 없다
        std::fs::create_dir(&d).unwrap();
        assert_eq!(read(&d, cfg()), Seen::Missing);
    }

    #[test]
    fn another_config_path_is_foreign() {
        let (_t, d) = data();
        let status = Status {
            config: CFG.into(),
            projects: vec![line("demo-blog")],
        };
        write(&d, &status).unwrap();
        assert!(matches!(read(&d, cfg()), Seen::Ours(_)));
        // 경로를 풀지 않고 글 그대로 견준다
        for other in [
            "/opt/demo-home/other/config.toml",
            "/opt/demo-home/.config/system-ops/./config.toml",
            "/opt/demo-home/.config/system-ops/config.toml/",
        ] {
            assert_eq!(read(&d, Path::new(other)), Seen::Foreign, "{other}");
        }
        // 다른 설정의 것인지를 먼저 본다(깨진 것으로 보아 새로 쓰지 않는다)
        let other_and_newer = file_text("")
            .replace(CFG, "/opt/demo-home/other/config.toml")
            .replace("\"schema\":1", "\"schema\":2");
        assert_eq!(seen_of(&other_and_newer), Seen::Foreign);
        // 상대 경로의 설정 파일은 지금 폴더를 앞에 붙인 글로 적고 견준다(결정 36): 다른 폴더에서 돌린 같은 상대 경로가 같은 설정으로 읽히지 않는다
        let relative = Status::new(Path::new("conf/config.toml"));
        assert_eq!(
            relative.config,
            std::env::current_dir()
                .unwrap()
                .join("conf/config.toml")
                .to_string_lossy()
        );
        assert_eq!(Status::new(cfg()).config, CFG);
        write(&d, &relative).unwrap();
        assert!(matches!(
            read(&d, Path::new("conf/config.toml")),
            Seen::Ours(_)
        ));
        assert_eq!(read(&d, cfg()), Seen::Foreign);
    }

    #[test]
    fn a_status_without_a_config_path_is_foreign() {
        let quoted = format!("\"{CFG}\"");
        for text in [
            "{\"schema\":1,\"projects\":[]}".to_string(),
            "{}".to_string(),
            file_text("").replace(&quoted, "7"),
            file_text("").replace(&quoted, "null"),
        ] {
            assert_eq!(seen_of(&text), Seen::Foreign, "{text}");
        }
    }

    #[test]
    fn a_broken_file_is_broken() {
        let good = place::folder_name("demo-blog");
        // 도우미가 지은 글은 읽힌다
        assert!(matches!(
            seen_of(&file_text(&row("demo-blog", &good, ""))),
            Seen::Ours(_)
        ));
        for text in [
            // JSON이 아니거나 맨 위가 객체가 아니다
            "not json".to_string(),
            String::new(),
            "[]".to_string(),
            "\"demo\"".to_string(),
            // schema가 다르거나 없다
            file_text("").replace("\"schema\":1", "\"schema\":2"),
            file_text("").replace("\"schema\":1,", ""),
            // 모르는 까닭 낱말
            file_text(&row("demo-blog", &good, ",\"reason\":\"demo-word\"")),
            // 같은 이름 둘
            file_text(&format!("{0},{0}", row("demo-blog", &good, ""))),
            // folder가 그 이름의 셈과 다르다
            file_text(&row("demo-blog", &place::folder_name("demo-site"), "")),
            file_text(&row("demo-blog", "../../demo", "")),
            // 있어야 할 칸이 없다
            file_text(&row("demo-blog", &good, "").replace(",\"gitFailures\":0", "")),
        ] {
            assert_eq!(seen_of(&text), Seen::Broken, "{text}");
        }
    }

    #[test]
    fn a_symlinked_status_file_is_broken() {
        let (t, d) = data();
        std::fs::create_dir(&d).unwrap();
        let real = t.path().join("real.json");
        std::fs::write(&real, file_text("")).unwrap(); // 보통 파일이었으면 우리 것으로 읽힐 글
        std::os::unix::fs::symlink(&real, d.join(FILE)).unwrap();
        assert_eq!(read(&d, cfg()), Seen::Broken); // 링크 너머를 읽지 않는다
        // 쓰기는 링크 자리를 보통 파일로 바꾸고 링크 너머는 그대로 둔다
        write(&d, &Status::new(cfg())).unwrap();
        assert!(
            std::fs::symlink_metadata(d.join(FILE))
                .unwrap()
                .file_type()
                .is_file()
        );
        assert_eq!(std::fs::read_to_string(&real).unwrap(), file_text(""));
        // 그 자리가 폴더
        std::fs::remove_file(d.join(FILE)).unwrap();
        std::fs::create_dir(d.join(FILE)).unwrap();
        assert_eq!(read(&d, cfg()), Seen::Broken);
    }

    #[test]
    fn lists_is_true_for_any_name_when_foreign_or_broken() {
        let ours = Seen::Ours(Status {
            config: CFG.into(),
            projects: vec![line("demo-blog")],
        });
        assert!(ours.lists("demo-blog") && !ours.lists("demo-site") && !ours.lists("Demo-Blog"));
        assert_eq!(
            (ours.line("demo-blog"), ours.line("demo-site")),
            (Some(&line("demo-blog")), None)
        );
        for seen in [Seen::Foreign, Seen::Broken] {
            assert!(
                seen.lists("demo-blog") && seen.lists("demo-none"),
                "{seen:?}"
            );
            assert_eq!(seen.line("demo-blog"), None);
        }
        assert!(!Seen::Missing.lists("demo-blog"));
        assert_eq!(Seen::Missing.line("demo-blog"), None);
    }

    #[test]
    fn the_file_shape_is_pinned() {
        let (_t, d) = data();
        let blog = Line {
            url: Some(BLOG.into()),
            ok_at: Some(at("2026-12-21T03:00:00Z")),
            ..line("demo-blog")
        };
        let site = Line {
            tried_at: at("2026-12-21T03:00:05Z"),
            reason: Some(Reason::NoKey),
            ..line("demo-site")
        };
        let status = Status {
            config: CFG.into(),
            projects: vec![site, blog],
        };
        write(&d, &status).unwrap();
        // 한 줄, 칸의 차례 그대로, 없는 칸(url, okAt, reason)은 빠진다
        assert_eq!(
            std::fs::read_to_string(d.join(FILE)).unwrap(),
            format!(
                "{{\"schema\":1,\"config\":\"/opt/demo-home/.config/system-ops/config.toml\",\"projects\":[{{\"name\":\"demo-blog\",\"folder\":\"{}\",\"url\":\"git@example.com:demo/demo-blog.git\",\"triedAt\":\"2026-12-21T03:00:00Z\",\"okAt\":\"2026-12-21T03:00:00Z\",\"gitFailures\":0}},{{\"name\":\"demo-site\",\"folder\":\"{}\",\"triedAt\":\"2026-12-21T03:00:05Z\",\"reason\":\"no-key\",\"gitFailures\":0}}]}}",
                place::folder_name("demo-blog"),
                place::folder_name("demo-site")
            )
        );
    }

    #[test]
    fn clearing_a_line_drops_the_address_and_the_last_success() {
        let mut l = Line {
            url: Some(BLOG.into()),
            ok_at: Some(at("2026-12-21T02:00:00Z")),
            reason: Some(Reason::Git),
            git_failures: 2,
            ..line("demo-blog")
        };
        l.clear_fetch();
        assert_eq!(
            l,
            Line {
                reason: Some(Reason::Git),
                git_failures: 2,
                ..line("demo-blog")
            }
        );
    }

    #[test]
    fn starting_a_project_writes_only_the_tried_time() {
        let later = at("2026-12-21T04:00:00Z");
        let mut status = Status::new(cfg());
        assert_eq!((status.config.as_str(), status.projects.len()), (CFG, 0));
        // 새 줄: url·ok_at·reason이 없고 횟수 0
        assert_eq!(
            *status.start("demo-blog", later),
            Line {
                tried_at: later,
                ..line("demo-blog")
            }
        );
        let old = Line {
            url: Some(BLOG.into()),
            ok_at: Some(at("2026-12-21T02:00:00Z")),
            reason: Some(Reason::Denied),
            git_failures: 1,
            ..line("demo-site")
        };
        status.projects.push(old.clone());
        // 있던 줄은 tried_at만 바뀐다
        assert_eq!(
            *status.start("demo-site", later),
            Line {
                tried_at: later,
                ..old
            }
        );
        assert_eq!(status.projects.len(), 2);
        status.line_mut("demo-blog").unwrap().git_failures = 3;
        assert_eq!(
            (
                status.line("demo-blog").map(|l| l.git_failures),
                status.line("demo-none")
            ),
            (Some(3), None)
        );
        assert_eq!(
            status.drop_line("demo-blog").map(|l| l.git_failures),
            Some(3)
        );
        assert_eq!(
            (status.drop_line("demo-blog"), status.projects.len()),
            (None, 1)
        );
    }

    #[test]
    fn reading_never_writes() {
        let mut kinds = Vec::new();
        for text in [
            None,
            Some(file_text("")),
            Some(file_text("").replace(CFG, "/opt/demo-home/other/config.toml")),
            Some("not json".to_string()),
        ] {
            let (_t, d) = data();
            std::fs::create_dir(&d).unwrap();
            if let Some(text) = &text {
                std::fs::write(d.join(FILE), text).unwrap();
            }
            let before = crate::testutil::snapshot(&d);
            kinds.push(read(&d, cfg()));
            assert_eq!(crate::testutil::snapshot(&d), before, "{text:?}");
        }
        // 네 경우 모두
        assert_eq!(
            kinds,
            [
                Seen::Missing,
                Seen::Ours(Status::new(cfg())),
                Seen::Foreign,
                Seen::Broken
            ]
        );
        // 없는 데이터 폴더를 만들지도 않는다
        let (_t, d) = data();
        read(&d, cfg());
        assert!(!d.exists());
    }
}
