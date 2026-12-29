// 켜는 걸음의 찍고 묻는 차례입니다. (설계 6.2의 "켜는 걸음")
// item edit·item add의 --update allow가 이 걸음을 거칩니다. 차례 1(미리 짓기)과 차례 4(잠금 안의 다시 견줌)는
// manage가 하고, 여기서는 그 사이의 찍기와 묻기, 그리고 끝의 오류에 덧붙는 줄의 표시를 씌우는 일을 합니다.
// --no-wait의 찍기와 묻기(agree_no_wait)도 여기 있습니다. 둘을 함께 주면 부르는 쪽(main)이 그것을 먼저 부릅니다.
// 터미널인지와 답은 값으로 받습니다(Terminal). std::io::IsTerminal은 main만 봅니다.

use std::io::{BufRead, Write};
use std::path::Path;

use anyhow::Context;

use crate::check::{CheckError, check_running};
use crate::config::ItemConfig;
use crate::manage::{self, AddItem, EditItem, ItemRef, NoWaitLook, Preview, SetOpinion};
use crate::opinion::{NotSaved, PrintedValues, mark_still_allowed, not_saved, reason_of, shown};
use crate::save_lock::SaveLockBusy;

// 묻는 글입니다. 끝에 공백 하나를 두고 줄을 바꾸지 않습니다. 표준 오류에 찍습니다.
pub const ASK: &str = "이 항목을 올려도 됨으로 둘까요? y를 치면 저장합니다: ";

// 기다리지 않음을 켤 때 묻는 글입니다. 꼴은 ASK와 같습니다.
pub const ASK_NO_WAIT: &str = "이 항목에 기다리지 않음을 켤까요? y를 치면 저장합니다: ";

// 값을 찍지 못한 끝의 글입니다. 저장하지 않은 까닭(NotSaved)이 아니라 쓰기 오류를 감싼 글입니다.
const NOT_PRINTED: &str = "저장하지 않았습니다. 값을 찍지 못했습니다";

// 걸음이 쓰는 터미널입니다. 표준 입력과 표준 오류가 터미널인지, --yes, 값과 묻는 글을 찍을 곳(표준 오류),
// 답을 읽을 곳(표준 입력)입니다. 시험은 터미널인지와 답을 값으로 줍니다.
pub struct Terminal<'a> {
    pub stdin_tty: bool,
    pub stderr_tty: bool,
    pub yes: bool,
    pub err: &'a mut dyn Write,
    pub answer: &'a mut dyn BufRead,
}

// 켜는 걸음이 찍고 받아 낸 올려도 됨의 값입니다. 칸이 비공개라 시험 밖에서는 confirm만 이 값을 짓습니다.
// manage는 이 값으로만 올려도 됨을 저장하므로, 찍고 묻는 걸음을 거치지 않은 올려도 됨은 컴파일되지 않습니다.
#[derive(Clone)]
pub struct Confirmed(PrintedValues);

impl Confirmed {
    // 찍은 값입니다. 저장할 때 다시 지은 값과 견줍니다.
    pub fn printed(&self) -> &PrintedValues {
        &self.0
    }

    // 시험이 켜는 걸음을 거치지 않고 값을 짓는 길입니다.
    #[cfg(test)]
    pub fn for_test(printed: PrintedValues) -> Confirmed {
        Confirmed(printed)
    }
}

// 묻는 걸음이 받아 낸 값입니다. 칸이 비공개라 시험 밖에서는 agree_no_wait만 짓습니다.
// manage는 이 값으로만 기다리지 않음을 켜므로, 묻는 걸음을 거치지 않고 켜는 길은 컴파일되지 않습니다.
#[derive(Clone)]
pub struct AgreedNoWait(());

impl AgreedNoWait {
    // 시험이 묻는 걸음을 거치지 않고 값을 짓는 길입니다.
    #[cfg(test)]
    pub fn for_test() -> AgreedNoWait {
        AgreedNoWait(())
    }
}

// 기다리지 않음이 무엇을 뜻하는지 찍고 받아들였는지를 봅니다. 봇이 올리지 않는 항목이면 한 줄을 더 찍습니다.
// --yes면 묻지 않습니다. 받지 못한 끝은 confirm과 같은 두 까닭(NoAnswer, NotTerminal)이고, 올려도 됨과 상관없어
// 덧붙는 줄의 표시는 씌우지 않습니다. 어느 잠금도 쥐지 않고 아무것도 저장하지 않습니다.
pub fn agree_no_wait(look: &NoWaitLook, term: &mut Terminal) -> anyhow::Result<AgreedNoWait> {
    let device = look
        .device
        .as_deref()
        .map_or_else(|| "—".to_string(), shown);
    writeln!(
        term.err,
        "기다리지 않음을 켤 항목: {device} {}. 새 버전이 나오면 72시간을 기다리지 않고 봇이 바로 올립니다",
        shown(&look.name)
    )
    .context(NOT_PRINTED)?;
    if !look.installs {
        writeln!(
            term.err,
            "봇이 올리지 않는 항목이라(잠금, 런타임 기본, 회사 서버, ssh 별칭 없음) 지금은 켜 두어도 올라가지 않습니다"
        )
        .context(NOT_PRINTED)?;
    }
    if !(term.yes || answered_y(term, ASK_NO_WAIT)?) {
        return Err(NotSaved::NoAnswer.into());
    }
    Ok(AgreedNoWait(()))
}

// 차례 2~3입니다. 어느 잠금도 쥐지 않습니다.
// 값을 찍고, 찍기만 하고 저장하지 않는 때에 걸리면 그 까닭으로 끝납니다(--yes가 있어도, 터미널이 아니어도).
// --yes면 묻지 않고 저장하기로 합니다. 표준 입력과 표준 오류 가운데 하나라도 터미널이 아니면 NotTerminal입니다.
// 그 밖에는 묻는 글을 찍고 한 줄을 읽어, 줄 끝의 \n 하나와 그 앞의 \r 하나만 뗀 글이 y와 글자 그대로 같을 때만
// 저장하기로 합니다. 다시 묻지 않습니다. 저장하기로 한 끝에서만 찍은 값을 Confirmed로 돌려줍니다.
fn confirm(printed: PrintedValues, term: &mut Terminal) -> anyhow::Result<Confirmed> {
    for line in printed.lines() {
        writeln!(term.err, "{line}").context(NOT_PRINTED)?;
    }
    if let Some(reason) = printed.refusal() {
        return Err(reason.into());
    }
    let saving = term.yes || answered_y(term, ASK)?;
    if !saving {
        return Err(NotSaved::NoAnswer.into());
    }
    Ok(Confirmed(printed))
}

// --yes가 없을 때의 묻기입니다. 둘 가운데 하나라도 터미널이 아니면 NotTerminal로 끝나고, 아니면 묻는 글(ask)을 찍고
// 읽은 답이 y인지를 돌려줍니다.
fn answered_y(term: &mut Terminal, ask: &str) -> anyhow::Result<bool> {
    if !(term.stdin_tty && term.stderr_tty) {
        return Err(NotSaved::NotTerminal.into());
    }
    write!(term.err, "{ask}")
        .and_then(|()| term.err.flush())
        .context(NOT_PRINTED)?;
    let mut line = String::new();
    let read = term.answer.read_line(&mut line);
    // 답 줄이 줄바꿈 없이 끝났으면(입력의 끝, 읽기 오류 포함) 줄을 한 번 바꿔 뒤의 글이 묻는 글에 붙지 않게 합니다.
    // 이 줄바꿈을 쓰지 못해도 끝은 바꾸지 않습니다(값과 묻는 글은 이미 찍혔습니다).
    if !line.ends_with('\n') {
        let _ = writeln!(term.err);
    }
    // trim을 쓰지 않습니다. 앞뒤 공백이 붙은 y와, \n 없이 \r로 끝난 y는 y가 아닙니다.
    let answer = match line.strip_suffix('\n') {
        Some(rest) => rest.strip_suffix('\r').unwrap_or(rest),
        None => line.as_str(),
    };
    Ok(read.is_ok() && answer == "y")
}

// item edit … --update allow입니다. 차례 1에서 점검이 돌고 있으면 설정을 읽기 전에 CheckError::Busy로 끝납니다(감싸지 않음).
// 고치기의 검사에 걸리면 아무것도 찍지 않고 그 오류 그대로 끝납니다. 값을 찍고 물은 뒤 저장하기로 했으면, 찍은 값을 넘겨
// manage::edit_item이 점검 잠금 → 설정 저장의 잠금 안에서 다시 견주고 저장합니다.
// 저장하지 않고 끝났는데 그 항목이 이미 올려도 됨이었으면(차례 1에서 읽은 설정) 덧붙는 줄의 표시를 씌웁니다:
// 찍기와 묻기의 끝, 차례 4에서 점검 잠금이나 설정 저장의 잠금을 쥐지 못한 끝. 다시 읽은 뒤의 끝은 manage가 씌웁니다.
pub fn edit(
    cfg_path: &Path,
    data_dir: &Path,
    home: &Path,
    cwd: &Path,
    item: ItemRef,
    mut req: EditItem,
    term: &mut Terminal,
) -> anyhow::Result<(ItemConfig, usize)> {
    if check_running(data_dir) {
        return Err(CheckError::Busy.into());
    }
    let Preview {
        printed,
        was_allowed,
    } = manage::preview_edit_item(cfg_path, home, cwd, &item, &req)?;
    let confirmed = match confirm(printed, term) {
        Ok(confirmed) => confirmed,
        Err(err) => {
            return Err(match reason_of(&err) {
                Some(reason) if was_allowed => not_saved(reason, true),
                _ => err,
            });
        }
    };
    req.update = Some(SetOpinion::Allow(confirmed));
    manage::edit_item(cfg_path, data_dir, home, cwd, item, req).map_err(|err| {
        let busy = matches!(err.downcast_ref::<CheckError>(), Some(CheckError::Busy))
            || err.downcast_ref::<SaveLockBusy>().is_some();
        if busy && was_allowed {
            mark_still_allowed(err)
        } else {
            err
        }
    })
}

// item add program … --update allow입니다. 점검 잠금을 보지 않습니다. 등록의 검사에 걸리면 아무것도 찍지 않고 그 오류
// 그대로 끝납니다. 값을 찍고 물은 뒤 저장하기로 했으면, 찍은 값을 넘겨 manage::add_item_noted가 설정 저장의 잠금 안에서
// 다시 견주고 더합니다. 새 항목이라 어떤 끝에도 덧붙는 줄의 표시를 씌우지 않습니다.
pub fn add(
    cfg_path: &Path,
    home: &Path,
    cwd: &Path,
    mut req: AddItem,
    term: &mut Terminal,
) -> anyhow::Result<(ItemConfig, Vec<String>)> {
    let printed = manage::preview_add_item(cfg_path, home, cwd, &req)?;
    let confirmed = confirm(printed, term)?;
    req.allow = Some(confirmed);
    manage::add_item_noted(cfg_path, home, cwd, req)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, ItemConfig, ItemKind, Opinion};
    use crate::manage::{self, AddDevice, AddItem, EditItem, ItemRef};
    use crate::model::{DeviceKind, Scope};
    use crate::opinion::{NotSaved, reason_of, still_allowed};
    use std::io::BufRead;
    use std::path::PathBuf;

    struct Env {
        _dir: tempfile::TempDir,
        cfg: PathBuf,
        data: PathBuf,
        home: PathBuf,
    }

    // 이 장비 demo-book(개발 PC·개인), 장비 demo-mini(개발 PC·개인, ssh 별칭 demo-mini-alias)와 그 프로그램 demo-cli
    // (명령 demo, 읽는 곳 github:demo/demo-cli)를 둡니다. 점검 잠금을 쥐는 길을 거치지 않아 데이터 폴더와 check.lock은 없습니다.
    fn setup() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let e = Env {
            cfg: dir.path().join("config/config.toml"),
            data: dir.path().join("data"),
            home,
            _dir: dir,
        };
        device(&e, "demo-book", DeviceKind::Pc, Scope::Personal, None);
        device(
            &e,
            "demo-mini",
            DeviceKind::Pc,
            Scope::Personal,
            Some("demo-mini-alias"),
        );
        crate::devices::write_marker(&e.cfg, "demo-book").unwrap();
        let req = AddItem {
            kind: ItemKind::Program,
            name: Some("demo-cli".into()),
            scope: None,
            path: None,
            remote: None,
            command: Some("demo".into()),
            source: Some("github:demo/demo-cli".into()),
            device: Some("demo-mini".into()),
            allow: None,
            no_wait: None,
        };
        manage::add_item(&e.cfg, &e.home, &e.home, req).unwrap();
        e
    }

    // 이 장비가 되지 않는 장비를 더합니다.
    fn device(e: &Env, name: &str, kind: DeviceKind, scope: Scope, ssh: Option<&str>) {
        let req = AddDevice {
            name: name.into(),
            kind,
            scope,
            this: false,
            ssh: ssh.map(str::to_string),
        };
        manage::add_device(&e.cfg, &e.data, req).unwrap();
    }

    fn keep() -> EditItem {
        EditItem {
            scope: None,
            path: None,
            remote: None,
            command: None,
            source: None,
            update: None,
            no_wait: None,
        }
    }

    fn text(e: &Env) -> String {
        std::fs::read_to_string(&e.cfg).unwrap()
    }

    // demo-mini의 demo-cli가 올려도 됨인지입니다.
    fn allowed(e: &Env) -> bool {
        let cfg = Config::load(&e.cfg).unwrap();
        let at = cfg
            .item_index_on(Some("demo-mini"), ItemKind::Program, "demo-cli")
            .unwrap();
        cfg.items[at].opinion() == Opinion::Allow
    }

    // 걸음을 거치지 않고 설정 파일에 손으로 올려도 됨을 적습니다. (점검 잠금을 쥐지 않습니다)
    fn hand_allow(e: &Env) {
        let marked = text(e).replace(
            "name = \"demo-cli\"\n",
            "name = \"demo-cli\"\nupdate = \"allow\"\n",
        );
        std::fs::write(&e.cfg, marked).unwrap();
        assert!(allowed(e));
    }

    fn mini_cli() -> ItemRef {
        ItemRef {
            device: Some("demo-mini".into()),
            kind: ItemKind::Program,
            name: "demo-cli".into(),
        }
    }

    // demo-mini의 demo-cli에 edit을 한 번 부릅니다. 표준 오류에 찍힌 글과 결과를 돌려줍니다.
    fn edit_with(
        e: &Env,
        tty: (bool, bool),
        yes: bool,
        answer: &mut dyn BufRead,
        req: EditItem,
    ) -> (String, anyhow::Result<(ItemConfig, usize)>) {
        let mut err = Vec::new();
        let mut term = Terminal {
            stdin_tty: tty.0,
            stderr_tty: tty.1,
            yes,
            err: &mut err,
            answer,
        };
        let result = edit(
            &e.cfg,
            &e.data,
            &e.home,
            &e.home,
            mini_cli(),
            req,
            &mut term,
        );
        (String::from_utf8(err).unwrap(), result)
    }

    // tty는 (표준 입력, 표준 오류)가 터미널인지, answer는 표준 입력에 든 글입니다.
    fn walk(
        e: &Env,
        tty: (bool, bool),
        yes: bool,
        answer: &str,
        req: EditItem,
    ) -> (String, anyhow::Result<(ItemConfig, usize)>) {
        let mut answer = answer.as_bytes();
        edit_with(e, tty, yes, &mut answer, req)
    }

    // 답을 읽으려는 첫 read에서 on_read를 한 번 부른 뒤 y\n을 주는 표준 입력입니다.
    struct Asking<F: FnMut()> {
        on_read: Option<F>,
        rest: &'static [u8],
    }

    impl<F: FnMut()> std::io::Read for Asking<F> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if let Some(mut on_read) = self.on_read.take() {
                on_read();
            }
            self.rest.read(buf)
        }
    }

    // walk와 같되 둘 다 터미널이고 --yes가 없습니다. 묻는 동안의 일(on_read)을 시험이 끼워 넣습니다.
    fn walk_asking(
        e: &Env,
        on_read: impl FnMut(),
        req: EditItem,
    ) -> (String, anyhow::Result<(ItemConfig, usize)>) {
        let mut answer = std::io::BufReader::new(Asking {
            on_read: Some(on_read),
            rest: b"y\n",
        });
        edit_with(e, (true, true), false, &mut answer, req)
    }

    // 둘 다 터미널이고 --yes 없이 demo-mini의 새 프로그램 demo-new(이름만 적음)에 add를 부릅니다.
    fn add_walk(e: &Env, answer: &str) -> (String, anyhow::Result<(ItemConfig, Vec<String>)>) {
        let (mut err, mut answer) = (Vec::new(), answer.as_bytes());
        let req = AddItem {
            kind: ItemKind::Program,
            name: Some("demo-new".into()),
            scope: None,
            path: None,
            remote: None,
            command: None,
            source: None,
            device: Some("demo-mini".into()),
            allow: None,
            no_wait: None,
        };
        let mut term = Terminal {
            stdin_tty: true,
            stderr_tty: true,
            yes: false,
            err: &mut err,
            answer: &mut answer,
        };
        let result = add(&e.cfg, &e.home, &e.home, req, &mut term);
        (String::from_utf8(err).unwrap(), result)
    }

    const VALUES: &str = "올려도 됨으로 둘 항목\n  장비: demo-mini (개발 PC · 개인)\n  들어가는 길: ssh 별칭 demo-mini-alias\n  프로그램: demo-cli\n  명령 낱말: demo\n  읽는 곳: github:demo/demo-cli\n";

    // (터미널인지, --yes, 답) → (묻는지, 끝). 끝이 None이면 저장한다.
    #[test]
    fn asking_and_saving_follow_the_terminals_the_flag_and_the_answer() {
        let (t, no, not_tty) = (
            (true, true),
            Some(NotSaved::NoAnswer),
            Some(NotSaved::NotTerminal),
        );
        let cases = [
            (t, false, "y\n", true, None),
            (t, false, "Y\n", true, no),
            (t, false, "yes\n", true, no),
            (t, false, " y\n", true, no),
            (t, false, "y \n", true, no),
            (t, false, "n\n", true, no),
            (t, false, "\n", true, no),
            (t, false, "", true, no),
            (t, true, "", false, None),
            // 둘 가운데 하나라도 터미널이 아니면 --yes가 없을 때 찍기만 한다. 답을 읽지 않는다(읽었다면 y라서 저장됐을 것이다).
            ((false, true), false, "y\n", false, not_tty),
            ((true, false), false, "y\n", false, not_tty),
            ((false, false), false, "y\n", false, not_tty),
            ((false, true), true, "", false, None),
            ((true, false), true, "", false, None),
            ((false, false), true, "", false, None),
        ];
        for (tty, yes, answer, asked, end) in cases {
            let (e, what) = (setup(), format!("{tty:?} {yes} {answer:?}"));
            let before = text(&e);
            let (out, result) = walk(
                &e,
                tty,
                yes,
                answer,
                EditItem {
                    command: Some(Some("demo2".into())),
                    ..keep()
                },
            );
            // 값은 늘 찍힌다(같은 명령에 적은 명령 낱말은 고친 뒤의 값으로). 묻는 글은 물을 때만 찍힌다.
            assert!(
                out.starts_with(&VALUES.replace("낱말: demo\n", "낱말: demo2\n")),
                "{what}: {out}"
            );
            assert_eq!(out.contains(ASK), asked, "{what}");
            assert_eq!(result.as_ref().err().and_then(reason_of), end, "{what}");
            assert!(!result.as_ref().err().is_some_and(still_allowed), "{what}");
            match end {
                None => assert!(
                    allowed(&e) && text(&e).contains("command = \"demo2\""),
                    "{what}"
                ),
                // 저장하지 않으면 함께 적은 변경도 남지 않는다. 차례 4에 가지 않아 점검 잠금 파일도 생기지 않는다(지난 줄과 결과는 그 잠금 안에서만 지운다).
                Some(_) => assert!(
                    text(&e) == before && !e.data.join("check.lock").exists(),
                    "{what}"
                ),
            }
        }
    }

    #[test]
    fn the_answer_is_y_after_dropping_one_line_end() {
        for (answer, saved) in [
            ("y\n", true),
            ("y", true),
            ("y\r\n", true),
            ("y\n\n", true),
            ("y\r", false),
            ("y\r\r\n", false),
        ] {
            let e = setup();
            let (out, result) = walk(&e, (true, true), false, answer, keep());
            assert_eq!((result.is_ok(), allowed(&e)), (saved, saved), "{answer:?}");
            // 찍힌 것은 값과 묻는 글뿐이다. 답 줄이 줄바꿈 없이 끝났으면 줄을 한 번 바꿔, 뒤의 글이 묻는 글에 붙지 않는다.
            let ended = if answer.ends_with('\n') { "" } else { "\n" };
            assert_eq!(out, format!("{VALUES}{ASK}{ended}"), "{answer:?}");
        }
        assert_eq!(ASK, "이 항목을 올려도 됨으로 둘까요? y를 치면 저장합니다: ");
    }

    #[test]
    fn the_company_alias_line_ends_without_asking_even_with_yes() {
        let e = setup();
        device(
            &e,
            "demo-legacy",
            DeviceKind::Server,
            Scope::Company,
            Some("demo-mini-alias"),
        );
        let before = text(&e);
        let more = "  같은 ssh 별칭(demo-mini-alias)을 쓰는 장비: demo-legacy (서버 · 회사)\n  회사 서버와 ssh 별칭이 같아 system-ops는 이 항목을 올리지 않습니다.\n";
        // 터미널이 아니고 --yes도 없을 때에도 터미널이 아니라는 글이 아니라 회사 서버의 글이다.
        for (tty, yes) in [
            ((true, true), false),
            ((true, true), true),
            ((false, false), false),
        ] {
            let (out, result) = walk(&e, tty, yes, "y\n", keep());
            assert_eq!(out, format!("{VALUES}{more}"), "{tty:?} {yes}");
            assert_eq!(
                reason_of(&result.unwrap_err()),
                Some(NotSaved::CompanyAlias),
                "{tty:?} {yes}"
            );
        }
        assert_eq!(text(&e), before);
    }

    #[test]
    fn unclear_values_are_printed_escaped_and_never_saved() {
        // 손으로 고친 설정의 값이다. (등록하는 길은 앞뒤 공백을 떼고 명령 낱말의 글자를 본다)
        for (written, printed) in [
            ("demo\u{200b}", "demo\\u{200b}"),
            ("de\u{3164}mo", "de\\u{3164}mo"),
            ("de  mo", "de  mo"),
            ("demo ", "demo "),
        ] {
            let e = setup();
            let odd = text(&e).replace("command = \"demo\"", &format!("command = \"{written}\""));
            std::fs::write(&e.cfg, &odd).unwrap();
            let (out, result) = walk(&e, (true, true), true, "y\n", keep());
            assert!(out.contains(&format!("  명령 낱말: {printed}\n")), "{out}");
            assert_eq!(
                reason_of(&result.unwrap_err()),
                Some(NotSaved::Unclear),
                "{written:?}"
            );
            assert_eq!(text(&e), odd);
        }
    }

    #[test]
    fn a_written_alias_on_this_device_is_shown_in_the_way() {
        let e = setup();
        // 표시 파일이 demo-mini를 가리키게 되면 demo-mini가 이 장비이고, 적어 둔 별칭은 쓰지 않는다.
        crate::devices::write_marker(&e.cfg, "demo-mini").unwrap();
        let (out, _) = walk(&e, (false, false), false, "", keep());
        assert!(
            out.contains("  들어가는 길: 이 장비 (적힌 ssh 별칭 demo-mini-alias은 쓰지 않음)\n"),
            "{out}"
        );
    }

    #[test]
    fn an_item_that_is_already_allowed_is_asked_again_and_keeps_the_mark_when_not_saved() {
        let e = setup();
        hand_allow(&e);
        let before = text(&e);
        let (out, result) = walk(&e, (true, true), false, "n\n", keep());
        assert_eq!(out, format!("{VALUES}{ASK}"));
        let err = result.unwrap_err();
        assert_eq!(
            (reason_of(&err), still_allowed(&err)),
            (Some(NotSaved::NoAnswer), true)
        );
        // 찍기만 하고 끝난 때(터미널이 아님)에도 표시가 붙는다.
        let (_, result) = walk(&e, (false, false), false, "", keep());
        assert!(still_allowed(&result.unwrap_err()));
        assert_eq!(text(&e), before);
    }

    #[test]
    fn a_check_running_at_the_start_ends_the_edit_before_anything_is_printed() {
        let e = setup();
        hand_allow(&e);
        let before = text(&e);
        std::fs::create_dir_all(&e.data).unwrap();
        let held = std::fs::File::create(e.data.join("check.lock")).unwrap();
        crate::testutil::lock_soon(&held);
        let (out, result) = walk(&e, (true, true), true, "", keep());
        let err = result.unwrap_err();
        // 설정을 읽기 전에 끝났으므로 찍힌 값도, 덧붙는 줄의 표시도 없다.
        assert_eq!(
            (
                format!("{err:#}").as_str(),
                out.as_str(),
                still_allowed(&err)
            ),
            ("다른 점검이 이미 돌고 있습니다", "", false)
        );
        assert_eq!(text(&e), before);
    }

    #[test]
    fn no_lock_is_held_while_asking() {
        let e = setup();
        let mut seen = None;
        // 묻는 동안: 점검이 돌고 있지 않고(점검 잠금이 비어 있음), 다른 저장이 곧바로 된다(설정 저장의 잠금이 비어 있음).
        let look = || {
            seen = Some((
                crate::check::check_running(&e.data),
                manage::add_login(&e.cfg, "demo-login").is_ok(),
            ))
        };
        let (_, result) = walk_asking(&e, look, keep());
        assert_eq!(seen, Some((false, true)));
        // 그 저장은 찍은 값을 바꾸지 않았으므로 y로 저장된다.
        assert!(result.is_ok() && allowed(&e));
    }

    #[test]
    fn a_check_that_starts_while_asking_ends_the_edit_without_saving() {
        let e = setup();
        hand_allow(&e);
        let before = text(&e);
        let mut check = None;
        let start_check = || {
            std::fs::create_dir_all(&e.data).unwrap();
            let file = std::fs::File::create(e.data.join("check.lock")).unwrap();
            crate::testutil::lock_soon(&file);
            check = Some(file);
        };
        let (out, result) = walk_asking(
            &e,
            start_check,
            EditItem {
                command: Some(Some("demo2".into())),
                ..keep()
            },
        );
        let err = result.unwrap_err();
        assert_eq!(format!("{err:#}"), "다른 점검이 이미 돌고 있습니다");
        // 이미 올려도 됨이던 항목이라 덧붙는 줄의 표시가 붙는다. (마지막으로 읽은 설정은 차례 1의 것이다)
        assert!(out.ends_with(ASK) && still_allowed(&err), "{out}");
        assert_eq!(text(&e), before);
        drop(check);
    }

    #[test]
    fn a_save_lock_taken_while_asking_ends_the_edit_without_saving() {
        use crate::save_lock::testing;
        let e = setup();
        hand_allow(&e);
        let before = text(&e);
        // 저장이 잠금을 기다리는 윗값을 줄인다. 잠금은 걸음이 끝날 때까지 쥐고 있으므로 그 길이는 끝을 바꾸지 않는다.
        testing::set_wait(&e.cfg, std::time::Duration::from_millis(50));
        let mut held = None;
        let take_save_lock = || held = Some(testing::hold(&e.cfg));
        let (out, result) = walk_asking(
            &e,
            take_save_lock,
            EditItem {
                command: Some(Some("demo2".into())),
                ..keep()
            },
        );
        let err = result.unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "저장하지 않았습니다. 다른 명령이나 화면 서버가 설정을 저장하고 있습니다. 잠시 뒤에 다시 하세요"
        );
        // 이미 올려도 됨이던 항목이라 덧붙는 줄의 표시가 붙는다.
        assert!(out.ends_with(ASK) && still_allowed(&err), "{out}");
        assert_eq!(text(&e), before);
        drop(held);
    }

    #[test]
    fn item_add_walks_the_same_way_and_adds_nothing_when_not_saved() {
        let e = setup();
        let before = text(&e);
        let (out, result) = add_walk(&e, "\n");
        let head = "올려도 됨으로 둘 항목\n  장비: demo-mini (개발 PC · 개인)\n  들어가는 길: ssh 별칭 demo-mini-alias\n  프로그램: demo-new\n  명령 낱말: demo-new\n  읽는 곳: 적지 않음\n";
        assert_eq!(out, format!("{head}{ASK}"));
        let err = result.unwrap_err();
        assert_eq!(
            (reason_of(&err), still_allowed(&err)),
            (Some(NotSaved::NoAnswer), false)
        );
        assert_eq!(text(&e), before);
        // 점검 잠금이 쥐어져 있어도 y면 더한다. (item add는 점검 잠금을 보지 않는다)
        std::fs::create_dir_all(&e.data).unwrap();
        let held = std::fs::File::create(e.data.join("check.lock")).unwrap();
        crate::testutil::lock_soon(&held);
        assert_eq!(add_walk(&e, "y\n").1.unwrap().0.opinion(), Opinion::Allow);
    }

    #[test]
    fn values_that_cannot_be_printed_are_not_saved() {
        struct Broken;
        impl std::io::Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("demo closed"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let e = setup();
        let before = text(&e);
        let item = ItemRef {
            device: Some("demo-mini".into()),
            kind: ItemKind::Program,
            name: "demo-cli".into(),
        };
        let mut term = Terminal {
            stdin_tty: true,
            stderr_tty: true,
            yes: true,
            err: &mut Broken,
            answer: &mut "y\n".as_bytes(),
        };
        let err = edit(&e.cfg, &e.data, &e.home, &e.home, item, keep(), &mut term).unwrap_err();
        assert!(
            format!("{err:#}").starts_with("저장하지 않았습니다. 값을 찍지 못했습니다"),
            "{err:#}"
        );
        assert_eq!(text(&e), before);
    }

    #[test]
    fn an_edit_the_checks_refuse_prints_nothing() {
        let e = setup();
        let before = text(&e);
        // 프로그램에는 구분을 쓸 수 없다. 지금의 검사에 걸린 고치기는 찍지도 묻지도 않고 지금의 오류로 끝난다.
        let (out, result) = walk(
            &e,
            (true, true),
            true,
            "y\n",
            EditItem {
                scope: Some(Scope::Personal),
                ..keep()
            },
        );
        assert!(result.is_err() && out.is_empty(), "{out}");
        assert_eq!(text(&e), before);
    }

    // src 아래 모든 .rs의 (src에서 본 길, `mod tests {` 앞의 글)입니다. 길의 차례로 늘어섭니다.
    fn own_texts() -> Vec<(String, String)> {
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut own = Vec::new();
        let mut folders = vec![src.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") {
                    continue;
                }
                let shown = path
                    .strip_prefix(&src)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                own.push((shown, own_part(&std::fs::read_to_string(&path).unwrap())));
            }
        }
        own.sort();
        own
    }

    // 글에서 `mod tests {`가 든 줄 앞까지입니다. 줄마다 끝에 \n을 둡니다.
    fn own_part(text: &str) -> String {
        text.lines()
            .take_while(|line| !line.contains("mod tests {"))
            .map(|line| format!("{line}\n"))
            .collect()
    }

    // src 아래 모든 .rs의 `mod tests {` 앞에서 needle이 든 줄을 (src에서 본 길, 줄)로 돌려줍니다.
    fn own_lines(needle: &str) -> Vec<(String, String)> {
        own_texts()
            .into_iter()
            .flat_map(|(path, text)| {
                text.lines()
                    .filter(|line| line.contains(needle))
                    .map(|line| (path.clone(), line.to_string()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    // src/<file>의 `mod tests {` 앞의 글입니다.
    fn own_text(file: &str) -> String {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join(file);
        own_part(&std::fs::read_to_string(path).unwrap())
    }

    #[test]
    fn only_the_turn_on_step_makes_a_confirmed_value() {
        let made: Vec<(String, String)> = own_lines("Confirmed(")
            .into_iter()
            .filter(|(_, l)| !l.contains("struct Confirmed("))
            .collect();
        assert_eq!(
            made.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
            ["turn_on.rs", "turn_on.rs"],
            "{made:?}"
        ); // confirm의 몸과 for_test
        let own = own_text("turn_on.rs");
        // impl Confirmed 안에서 Self(...)로 짓는 길도 없습니다.
        assert!(!own.contains("Self("), "turn_on.rs에 Self(가 있습니다");
        let confirm = &own[own.find("fn confirm(").unwrap()..];
        assert!(confirm[..confirm.find("\n}\n").unwrap()].contains("Confirmed("));
        let lines: Vec<&str> = own.lines().collect();
        let at = lines
            .iter()
            .position(|l| l.contains("pub fn for_test("))
            .unwrap();
        assert_eq!(lines[at - 1].trim(), "#[cfg(test)]");
    }

    #[test]
    fn no_wait_is_agreed_only_by_y_or_the_flag() {
        // (둘 다 터미널인가, --yes, 답) → (묻는가, 끝). 끝이 None이면 값을 돌려준다
        let cases = [
            (true, false, "y\n", true, None),
            (true, false, "yes\n", true, Some(NotSaved::NoAnswer)),
            (true, false, "", true, Some(NotSaved::NoAnswer)),
            (false, false, "y\n", false, Some(NotSaved::NotTerminal)),
            (false, true, "", false, None),
        ];
        for (tty, yes, answer, asked, end) in cases {
            for installs in [true, false] {
                let look = NoWaitLook {
                    device: Some("demo-mini".into()),
                    name: "demo-cli".into(),
                    installs,
                };
                let (mut err, mut input) = (Vec::new(), answer.as_bytes());
                let mut term = Terminal {
                    stdin_tty: tty,
                    stderr_tty: tty,
                    yes,
                    err: &mut err,
                    answer: &mut input,
                };
                let got = agree_no_wait(&look, &mut term);
                let out = String::from_utf8(err).unwrap();
                // 봇이 올리지 않는 항목이면 까닭의 줄이 하나 더 있고, 물으면 묻는 글이 그 뒤다
                let rest = out
                    .strip_prefix("기다리지 않음을 켤 항목: demo-mini demo-cli. 새 버전이 나오면 72시간을 기다리지 않고 봇이 바로 올립니다\n")
                    .unwrap_or_else(|| panic!("{out}"));
                let told = "봇이 올리지 않는 항목이라(잠금, 런타임 기본, 회사 서버, ssh 별칭 없음) 지금은 켜 두어도 올라가지 않습니다\n";
                assert_eq!(rest.starts_with(told), !installs, "{out}");
                assert_eq!(rest.contains("봇이 올리지 않는"), !installs, "{out}");
                assert_eq!(out.contains(ASK_NO_WAIT), asked, "{out}");
                assert_eq!(got.as_ref().err().and_then(reason_of), end, "{answer:?}");
            }
        }
    }

    #[test]
    fn only_the_asking_step_makes_an_agreed_no_wait() {
        let made: Vec<(String, String)> = own_lines("AgreedNoWait(")
            .into_iter()
            .filter(|(_, l)| !l.contains("struct AgreedNoWait("))
            .collect();
        // agree_no_wait의 몸과 for_test
        assert_eq!(
            made.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
            ["turn_on.rs", "turn_on.rs"],
            "{made:?}"
        );
    }
}
