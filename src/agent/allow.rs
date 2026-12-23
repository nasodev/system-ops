// 에이전트에게 열리는 Bash 명령 셋을 짓는 한 곳입니다. 검사(guard.rs)와 지침 글이 여기서 가져갑니다.
// <exe>는 돌고 있는 실행 파일의 풀어 쓴 절대 경로이고, 글자 규칙(exe_ok) 밖이면 쓰지 않습니다.

// 올리는 글을 허용할 때 Bash 도구의 timeout(밀리초)이 꼭 이 값이어야 합니다.
pub const UPDATE_TIMEOUT_MS: u64 = 600_000;

// 허용 글 셋입니다. 셋 모두 앞에 <exe>와 빈칸 하나가 붙습니다.
pub struct Allowed {
    pub list: String,
    pub update: String,
    pub told: String,
}

pub fn allowed(exe: &str) -> Allowed {
    Allowed {
        list: format!("{exe} agent list --json"),
        update: format!("{exe} update --allowed"),
        told: format!("{exe} agent told"),
    }
}

// 훅이 부르는 명령입니다.
pub fn guard_command(exe: &str) -> String {
    format!("{exe} agent guard")
}

// 따옴표 없이 글자 그대로 견주려고, `/`로 시작하고 영문·숫자·`.`·`_`·`-`·`/`만 든 경로만 받습니다.
pub fn exe_ok(exe: &str) -> bool {
    exe.starts_with('/')
        && exe
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
}

// 돌고 있는 실행 파일의 경로를 링크를 따라가 푼 글입니다. 어느 걸음이든 안 되면 None이고, 글자 규칙은 부르는 쪽이 exe_ok로 봅니다.
pub fn current_exe() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    std::fs::canonicalize(exe)
        .ok()?
        .into_os_string()
        .into_string()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = "/opt/demo-home/.local/bin/system-ops";

    #[test]
    fn the_three_strings_come_from_one_place() {
        let a = allowed(EXE);
        assert_eq!(
            [
                a.list.as_str(),
                a.update.as_str(),
                a.told.as_str(),
                guard_command(EXE).as_str()
            ],
            [
                "/opt/demo-home/.local/bin/system-ops agent list --json",
                "/opt/demo-home/.local/bin/system-ops update --allowed",
                "/opt/demo-home/.local/bin/system-ops agent told",
                "/opt/demo-home/.local/bin/system-ops agent guard"
            ]
        );
        assert_eq!(UPDATE_TIMEOUT_MS, 600_000);
        // 세 글의 꼬리는 이 파일에만 있다. src/agent의 다른 파일은 시험 밖에서(주석에도) 적지 않고 allowed를 부른다.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/agent");
        for path in std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.extension().is_some_and(|ext| ext == "rs") && !path.ends_with("allow.rs")
            })
        {
            let text = std::fs::read_to_string(&path).unwrap();
            let own = text.split("mod tests {").next().unwrap();
            assert!(
                [" agent list --json", " update --allowed", " agent told"]
                    .iter()
                    .all(|tail| !own.contains(tail)),
                "{}",
                path.display()
            );
        }
    }

    #[test]
    fn exe_ok_takes_only_the_six_kinds_of_characters() {
        assert!(
            [EXE, "/opt/demo-home/bin/system-ops", "/a/B_c-d.9"]
                .iter()
                .all(|good| exe_ok(good))
        );
        for bad in [
            "",
            "system-ops",
            "./system-ops",
            "bin/system-ops",
            "~/bin/system-ops",
            "/opt/demo home/system-ops",
            "/opt/demo\"/system-ops",
            "/opt/demo'/system-ops",
            "/opt/데모/system-ops",
            "/opt/$HOME/system-ops",
            "/opt/demo;x/system-ops",
            "/opt/demo\\/system-ops",
            "/opt/demo\n/system-ops",
            "/opt/demo\u{a0}/system-ops",
        ] {
            assert!(!exe_ok(bad), "{bad:?}");
        }
    }
}
