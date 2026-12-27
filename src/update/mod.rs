pub mod able;
pub mod attempts;
pub mod choose;
pub mod dates;
pub mod exception;
pub mod facts;
pub mod gather;
pub mod line;
pub mod log;
pub mod pick;
pub mod target;
#[cfg(test)]
pub mod testing;
pub mod trim;
pub mod version;

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::Path;

use chrono::{DateTime, Utc};

use crate::check::private_patterns;
use crate::collect::lockfile::PackageKey;
use crate::config::{Config, DeviceEntry, ItemKind, Loaded, Way};
use crate::flock;
use crate::net::Net;
use crate::net::cache::Cache;
use crate::net::http::Http;
use crate::net::token::{self, TokenFile};
use crate::reach::script::new_nonce;
use crate::reach::update::{DeviceStop, ItemAnswer, UpItem, UpdateLimits, send_update};
use crate::reach::{
    DeviceAnswer, DeviceAsks, DeviceRead, Edge, ProgramAsk, ProgramOutcome, RawRow, Target,
    read_device_raw,
};
use crate::report::ProgramProblem;
use crate::rules::program::{ProgramSource, ProgramSources};
use attempts::{Attempt, End, Unreadable};
use choose::{Asks, Choice, FactsAsk, Go, Named, Rule, Seen, choose, choose_named};
use dates::{Dates, DatesProblem};
use facts::Lookups;
use line::{Blocked, Failure, Line, NONE_ALLOWED, Note, Skip, What, exit_code, notify_count};
use target::{Aim, Selected};
use version::{AfterCheck, Candidate, Exact3, Optional, check_after};

/// 무엇을 올릴지. 직접 시킨 꼴은 그 장비의 그 항목 하나, 의견대로는 의견이 `올려도 됨`인 프로그램 항목이다.
/// 장비가 `None`이면 직접 시킨 꼴은 이 장비, 의견대로는 모든 장비다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    One {
        device: Option<String>,
        kind: ItemKind,
        name: String,
    },
    Allowed {
        device: Option<String>,
    },
}

/// 올리기가 들어온 길: 직접 시킨 명령, 의견대로의 명령, 화면의 단추.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Direct,
    Allowed,
    Screen,
}

impl Route {
    /// 기록 줄에 적는 글자 하나.
    pub fn letter(self) -> char {
        match self {
            Route::Direct => 'd',
            Route::Allowed => 'a',
            Route::Screen => 's',
        }
    }
}

/// 어디에도 닿기 전에 시작하지 못한 까닭. 명령은 `오류: …`와 종료 코드 1로 끝낸다.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// 설정을 처음 읽고 검사하지 못함.
    #[error("{0:#}")]
    Config(anyhow::Error),
    /// 이 장비 표시 파일이 있는데 읽지 못함.
    #[error("이 장비 표시 파일을 읽지 못했습니다")]
    Marker,
    /// 이 장비가 없는데 직접 시킨 꼴이 장비를 적지 않음.
    #[error("{}", crate::manage::NO_THIS_DEVICE)]
    NoThisDevice,
    /// 적은 장비나 항목을 찾지 못함. 글은 `item` 명령의 것 그대로다.
    #[error("{0:#}")]
    NotFound(anyhow::Error),
    /// 표시가 이 기계에 묶여 있지 않음(묶이지 않음, 어긋남, 확인 못 함). 담은 글은 그 상태의 고정된 글(`MarkState::text`)이다.
    #[error("{0}")]
    Mark(&'static str),
}

/// 무엇을 어떻게 올릴지. 짓는 함수 넷(`direct`, `named`, `allowed`, `screen`)으로만 짓는다. `src/update` 밖에서는 화면의 길을 의견을 보지 않게, 터미널인 것처럼, 버전을 적어 지을 수 없다.
pub struct Request {
    pick: Pick,
    /// 적은 버전(`--to`). 있으면 버전을 고르지 않고 이것만 올린다. `named`만 채운다.
    to: Option<String>,
    /// 고를 때와 보내기 직전에 의견이 올려도 됨이어야 한다(화면의 단추).
    must_allow: bool,
    /// 기록 줄에 적는 길.
    route: Route,
    /// 표준 출력이 터미널인가. 부르는 쪽이 보고 넘긴다. 참일 때만 실패의 줄에 프로그램이 찍은 글의 다듬은 마지막 줄이 붙는다.
    tty: bool,
    /// 읽고 고르기만 하고 보내지 않는다.
    dry_run: bool,
}

impl Request {
    /// 터미널에서 이름을 적어 직접 시킨 것. 올려도 됨인지는 보지 않고 손대지 않음만 거절한다(must_allow: false). 길 `d`.
    pub fn direct(
        device: Option<String>,
        kind: ItemKind,
        name: String,
        tty: bool,
        dry_run: bool,
    ) -> Request {
        Request {
            pick: Pick::One { device, kind, name },
            to: None,
            must_allow: false,
            route: Route::Direct,
            tty,
            dry_run,
        }
    }

    /// 버전까지 적어 직접 시킨 것(`--to`). 적은 버전 말고는 `direct`와 같다. 길 `d`.
    pub fn named(
        device: Option<String>,
        kind: ItemKind,
        name: String,
        to: String,
        tty: bool,
        dry_run: bool,
    ) -> Request {
        Request {
            to: Some(to),
            ..Request::direct(device, kind, name, tty, dry_run)
        }
    }

    /// `--allowed`. 길 `a`. 의견은 고를 때 본다(must_allow: false, Pick::Allowed).
    pub fn allowed(device: Option<String>, tty: bool, dry_run: bool) -> Request {
        Request {
            pick: Pick::Allowed { device },
            to: None,
            must_allow: false,
            route: Route::Allowed,
            tty,
            dry_run,
        }
    }

    /// 화면의 단추. 언제나 must_allow: true, tty: false, dry_run: false, 길 `s`, Pick::One { device: Some(device), .. }.
    pub fn screen(device: String, kind: ItemKind, name: String) -> Request {
        Request {
            pick: Pick::One {
                device: Some(device),
                kind,
                name,
            },
            to: None,
            must_allow: true,
            route: Route::Screen,
            tty: false,
            dry_run: false,
        }
    }
}

/// 바깥과 만나는 값. 부르는 쪽이 넘기고, 이 모듈은 환경이나 터미널을 스스로 읽지 않는다.
pub struct Env<'a> {
    /// 설정을 읽고 검사하는 법(`Config::load_telling`). 처음에 한 번, 그리고 장비마다 보내기 직전에 부른다.
    pub load: &'a dyn Fn() -> anyhow::Result<Loaded>,
    /// 장비에 닿을 때 쓰는 값.
    pub edge: &'a Edge,
    /// 데이터 폴더. 조회는 그 아래 `cache`의 한도 기억만 본다. 의견대로의 길은 그 안의 시도 기록(`attempts::FILE`)을 읽고 쓴다.
    pub data_dir: &'a Path,
    /// GitHub 토큰 파일의 자리(설정 파일 옆). 부르는 쪽이 정하고 여기서는 읽기만 한다.
    pub token_file: &'a Path,
    /// 고르는 순간. 72시간과 npm의 `--before`가 이 값 하나로 정해진다.
    pub now: DateTime<Utc>,
}

/// 처음 읽기와 대상 찾기까지 끝낸 부름(설계 7.3의 6번까지). 여기까지는 장비에도 조회에도 닿지 않았다.
pub struct Started<'a> {
    req: Request,
    env: Env<'a>,
    // 처음 읽은 설정.
    cfg: Config,
    // 처음 읽을 때 설정 파일이 있었는가. 다시 읽을 때 없어졌으면 다시 읽지 못한 것이다.
    had_file: bool,
    selected: Selected,
}

/// 나머지 걸음이 쓰는 조회, nonce, 시간. `finish`가 이 부름 안에서 새로 짓고, 시험은 바꿔 넣는다.
pub(crate) struct Parts<'p> {
    pub dates: &'p mut dyn FnMut(&ProgramSource) -> Result<Vec<Candidate>, DatesProblem>,
    /// 보안 조회: 열쇠마다의 사실.
    pub facts: &'p mut FactsAsk<'p>,
    /// 그 곳의 그 버전의 선택 꾸러미: 없음, 모두 자기 것(별칭과 조각), 그 밖(남의 것이 있음, 32개를 넘음, 읽지 못함). 이미 읽은 나온 날의 문서로 답한다.
    pub optional: &'p mut dyn FnMut(&ProgramSource, Exact3) -> Optional,
    /// 그 장비에서 그 꾸러미 폴더의 올리기가 쓸 npm의 판.
    pub npm: &'p mut dyn FnMut(&Target, &str) -> Option<Exact3>,
    /// 그 조각의 그 버전이 올라온 때. 보안 조회로 이번 실행에서 받는다. 읽지 못하면 `None`.
    pub pieces: &'p mut dyn FnMut(&str, Exact3) -> Option<DateTime<Utc>>,
    /// 취약점 조회의 두 주소가 기본값이라 3일 대기의 보안 예외를 따져도 되는가.
    pub trusted: bool,
    /// npm 레지스트리의 주소가 기본값이라 그 문서에 적힌 조각의 이름을 나이 검사에서 빼도 되는가.
    pub npm_default: bool,
    pub nonce: &'p mut dyn FnMut() -> anyhow::Result<String>,
    pub limits: UpdateLimits,
}

/// 부름 하나의 끝. 줄은 찍을 차례다.
pub struct Finished {
    pub lines: Vec<Line>,
    /// 의견대로에서 의견이 알리기만이라 고르지 않은 프로그램의 수.
    pub notify_only: usize,
    /// 의견대로인데 올려도 됨인 프로그램이 하나도 없다.
    pub none_allowed: bool,
    /// 올리는 글을 띄우기 직전까지 간 장비가 있다.
    pub sent: bool,
    /// 줄이 아닌 안쪽 오류. 그때까지의 줄은 `lines`에 있다.
    pub error: Option<anyhow::Error>,
}

/// 사실 모으기까지 한 부름의 끝.
pub struct Gathered {
    /// 물은 차례의 답.
    pub answers: Vec<gather::Answer>,
    /// None이면 시간이 지나 고르지 않았다.
    pub finished: Option<Finished>,
}

/// 처음 읽기와 검사, 이 장비 표시 파일, 대상 찾기를 끝낸다. 장비에도 조회에도 닿지 않는다.
pub fn start<'a>(req: Request, env: Env<'a>) -> Result<Started<'a>, StartError> {
    let loaded = (env.load)().map_err(StartError::Config)?;
    if loaded.marker_unreadable {
        return Err(StartError::Marker);
    }
    // 묶이지 않음·어긋남·확인 못 함이면 어느 꼴(--dry-run, 다른 장비를 적은 꼴 포함)도 시작하지 않는다. 없음은 지금 그대로다.
    if let Some(text) = loaded.mark.text() {
        return Err(StartError::Mark(text));
    }
    let selected = target::select(&loaded.cfg, &req.pick)?;
    Ok(Started {
        req,
        env,
        cfg: loaded.cfg,
        had_file: !loaded.file_missing,
        selected,
    })
}

impl Started<'_> {
    /// 처음 읽은 설정의 이 장비 이름. 표시가 없거나 등록하지 않은 장비를 가리키면 `None`.
    pub fn this_device(&self) -> Option<&str> {
        self.cfg.this_device().map(|device| device.name.as_str())
    }

    /// 나머지(읽기 → 고르기 → 다시 읽기 → 보내기 → 줄)를 한다. 조회는 이 부름 안에서 새로 짓고 부름이 끝나면 버린다.
    pub fn finish(self) -> Finished {
        self.look_up(&[], &|| false).1
    }

    /// `finish`와 같되 그 앞에서 `asks`마다의 사실을 모은다. 모으기와 고르기가 나온 날의 조회와 보안 조회(60초)를 하나씩 함께 쓴다.
    /// 고를 대상이 없어도 모은다. 모은 뒤 `late`가 참이고 고를 대상이 있으면 고르지 않는다.
    pub fn gather_and_finish(self, asks: &[gather::Ask], late: &dyn Fn() -> bool) -> Gathered {
        let (answers, finished, chosen) = self.look_up(asks, late);
        Gathered {
            answers,
            finished: chosen.then_some(finished),
        }
    }

    // 두 부름이 함께 쓰는 속이다. 돌려주는 것: asks와 같은 차례의 답, 부름의 끝, 늦어서 건너뛰지 않고 끝까지 갔는가.
    // 고를 대상도 물을 것도 없으면 조회를 짓지 않고 끝난다.
    fn look_up(
        self,
        asks: &[gather::Ask],
        late: &dyn Fn() -> bool,
    ) -> (Vec<gather::Answer>, Finished, bool) {
        if self.selected.aims.is_empty() && asks.is_empty() {
            return (Vec::new(), self.begin(), true);
        }
        // 쓸 수 없는 토큰 파일은 기록하지도 찍지도 않는다: 올리기의 조회 기록은 finish가 끝나면 버려지고, 알리는 일은 점검이 한다.
        let built = match token::read(self.env.token_file) {
            TokenFile::Ready(token) => Http::with_token(token),
            TokenFile::Absent | TokenFile::Unusable(_) => Http::new(),
        };
        self.look_up_over(built, asks, late)
    }

    // look_up의 나머지다. 지은 클라이언트를 받는다: 짓지 못했으면 답은 모두 기본값이고 까닭은 부름의 끝에 싣는다.
    fn look_up_over(
        self,
        built: anyhow::Result<Http>,
        asks: &[gather::Ask],
        late: &dyn Fn() -> bool,
    ) -> (Vec<gather::Answer>, Finished, bool) {
        let http = match built {
            Ok(http) => http,
            Err(error) => {
                let mut out = self.begin();
                out.error = Some(error);
                return (vec![gather::Answer::default(); asks.len()], out, true);
            }
        };
        let now = self.env.now;
        let cache = Cache::new(self.env.data_dir.join("cache"), now);
        let sources = self.cfg.sources.normalized();
        let mut net = Net::new(&http, &cache, &sources, false, now);
        // 나온 날의 물음과 선택 꾸러미의 물음이 조회 하나를 함께 쓴다. 두 물음은 겹쳐 불리지 않는다.
        let dates = RefCell::new(Dates::new(&mut net));
        let mut ask = |source: &ProgramSource| dates.borrow_mut().of(source);
        let mut optional =
            |source: &ProgramSource, version: Exact3| dates.borrow().optional_of(source, version);
        let edge = self.env.edge;
        let mut npm = |target: &Target, prefix: &str| npm_version_of(target, prefix, edge);
        // 보안 조회는 자기만의 Net으로 한다: 위의 것은 Dates가 쥐고 있고, 보안 조회는 제 Net의 시한을 바꾼다.
        let mut vuln_net = Net::new(&http, &cache, &sources, false, now);
        // 사실의 물음과 조각의 문서의 물음이 조회 하나를 함께 써 60초도 함께 쓴다. 두 물음은 겹쳐 불리지 않는다.
        let lookups = Lookups::new(&mut vuln_net, facts::CAP, std::time::Instant::now);
        let lookups = RefCell::new(lookups);
        let mut facts = |keys: &[PackageKey], grade: bool| lookups.borrow_mut().facts(keys, grade);
        let mut pieces =
            |name: &str, version: Exact3| lookups.borrow_mut().piece_ready_at(name, version);
        // 사실 모으기를 고르기보다 먼저 한다. 같은 조회라 고르기는 여기서 읽은 답을 다시 묻지 않는다.
        let mut exploited = |key: &PackageKey| lookups.borrow_mut().exploited(key);
        let mut wells = gather::Wells {
            dates: &mut ask,
            facts: &mut facts,
            exploited: &mut exploited,
        };
        let answers = gather::gather(asks, &mut wells, late, now);
        // 모으기는 모든 항목을 한 묶음으로 묻는다. 거기서 읽지 못한 것은 고르기가 자기 물음으로 다시 묻는다.
        lookups.borrow_mut().forget_unread();
        if !self.selected.aims.is_empty() && late() {
            return (answers, self.begin(), false);
        }
        let mut nonce =
            || new_nonce().map_err(|e| anyhow::anyhow!("올리는 글을 만들지 못했습니다: {e}"));
        let finished = self.finish_with(Parts {
            dates: &mut ask,
            facts: &mut facts,
            optional: &mut optional,
            npm: &mut npm,
            pieces: &mut pieces,
            trusted: sources.vuln_sources_are_default(),
            npm_default: sources.npm_source_is_default(),
            nonce: &mut nonce,
            limits: UpdateLimits::default(),
        });
        (answers, finished, true)
    }

    /// `finish`와 같되 조회, nonce, 시간을 받는다.
    pub(crate) fn finish_with(self, mut parts: Parts<'_>) -> Finished {
        let mut out = self.begin();
        if self.selected.aims.is_empty() {
            return out;
        }
        // 비공개 이름 패턴은 점검과 같다: 설정의 것에 이 장비 홈의 `.npmrc`가 적은 범위를 더한다.
        let patterns = private_patterns(&self.cfg, &self.env.edge.home);
        // 장비는 설정의 장비 차례로, 한 장비 안에서는 항목의 차례로 다룬다.
        for device in &self.cfg.devices {
            let aims: Vec<&Aim> = self
                .selected
                .aims
                .iter()
                .filter(|aim| aim.device == device.name)
                .collect();
            if aims.is_empty() {
                continue;
            }
            let mut slots: Vec<Option<What>> = vec![None; aims.len()];
            let mut notes = vec![Note::default(); aims.len()];
            let turn = Turn {
                slots: &mut slots,
                notes: &mut notes,
                sent: &mut out.sent,
            };
            let turn = self.device_turn(device, &aims, &mut parts, &patterns, turn);
            let (tail, error) = match turn {
                Ok(tail) => (tail, None),
                Err(error) => (None, Some(error)),
            };
            for ((aim, what), note) in aims.iter().zip(slots).zip(notes) {
                if let Some(what) = what {
                    out.lines.push(Line {
                        device: device.name.clone(),
                        name: Some(aim.name.clone()),
                        what,
                        note,
                    });
                }
            }
            if let Some(what) = tail {
                out.lines.push(Line {
                    device: device.name.clone(),
                    name: None,
                    what,
                    note: Note::default(),
                });
            }
            if error.is_some() {
                out.error = error;
                break;
            }
        }
        out
    }

    // 아무 장비에도 닿기 전의 끝.
    fn begin(&self) -> Finished {
        Finished {
            lines: Vec::new(),
            notify_only: self.selected.notify_only,
            none_allowed: matches!(self.req.pick, Pick::Allowed { .. })
                && self.selected.aims.is_empty(),
            sent: false,
            error: None,
        }
    }

    // 장비 하나: 거절 → 읽기 → 고르기 → (보낼 것이 있을 때만) 설정 다시 읽기 → 보내기.
    // 항목의 줄과 고를 때의 꼬리는 turn에 채우고, 장비 줄이 있으면 돌려준다. 오류는 nonce를 만들지 못한 것뿐이다.
    fn device_turn(
        &self,
        device: &DeviceEntry,
        aims: &[&Aim],
        parts: &mut Parts<'_>,
        patterns: &[String],
        turn: Turn<'_>,
    ) -> anyhow::Result<Option<What>> {
        let Turn { slots, notes, sent } = turn;
        let (cfg, req) = (&self.cfg, &self.req);
        // 1. 접속 전의 거절. 남은 것의 자리와 명령 낱말.
        let mut left: Vec<(usize, String)> = Vec::new();
        for (at, aim) in aims.iter().enumerate() {
            if let Some(skip) = target::refuse(cfg, aim, req.must_allow) {
                slots[at] = Some(What::Skip(skip));
                continue;
            }
            match cfg.item_index_on(Some(&aim.device), aim.kind, &aim.name) {
                Some(index) => left.push((at, cfg.items[index].command_name().to_string())),
                None => slots[at] = Some(What::Skip(Skip::Changed)),
            }
        }
        if left.is_empty() {
            return Ok(None);
        }
        // 2. 길과 읽기. 길은 읽는 길과 같은 함수(way_to)로 정한다.
        let target = match cfg.way_to(device) {
            Way::This => Target::ThisDevice,
            Way::Ssh(alias) => Target::Ssh {
                alias: alias.to_string(),
            },
            // 거절(refuse)이 이미 거른다.
            Way::NoAlias => {
                for (at, _) in left {
                    slots[at] = Some(What::Skip(Skip::NoAlias));
                }
                return Ok(None);
            }
        };
        let asks = DeviceAsks {
            programs: left
                .iter()
                .map(|(at, command)| ProgramAsk {
                    name: aims[*at].name.clone(),
                    command: command.clone(),
                })
                .collect(),
            deploy: false,
            uplog: false,
        };
        let (read, raw) = read_device_raw(&target, &asks, self.env.edge);
        let answer = match read {
            DeviceRead::Unreachable { reason, .. } => return Ok(Some(What::Unreachable(reason))),
            DeviceRead::Unread { reason } => return Ok(Some(What::Unread(reason))),
            DeviceRead::Read(answer) => answer,
        };
        // 3. 고르기.
        let sources = ProgramSources::from_items(cfg, &device.name, patterns);
        let homes = homes_of(&answer);
        // 의견대로의 길만 이 설치의 시도 기록을 읽는다(직접 꼴과 화면은 열지 않는다). 이 차례에 읽은 버전으로 치운 목록이다.
        let record = (req.route == Route::Allowed).then(|| self.read_record(device, &answer, &raw));
        // 그 항목의 시도가 쉬는 중인가. 예외의 시도와 평소의 시도는 따로 쉰다. 기록을 읽지 않는 길과 읽지 못한 기록에서는 거짓이다.
        let resting = |name: &str, exception: bool| {
            let list = record.as_ref().and_then(|got| got.as_ref().ok());
            list.is_some_and(|list| {
                attempts::resting(list, &device.name, name, exception, self.env.now).is_some()
            })
        };
        let mut goes: Vec<Going> = Vec::new();
        for (k, ((at, command), row)) in left.into_iter().zip(raw).enumerate() {
            let Some(program) = answer.programs.get(k) else {
                slots[at] = Some(What::Blocked(Blocked::NoVersion));
                continue;
            };
            let real = real_of(row.as_ref());
            let seen = Seen {
                name: &aims[at].name,
                outcome: &program.outcome,
                real,
                tail: row.as_ref().is_some_and(|row| row.tail),
            };
            let rule = Rule {
                trusted: parts.trusted,
                resting: resting(&aims[at].name, true),
                npm_default: parts.npm_default,
            };
            // 장비의 npm은 이 줄을 고르는 도중에, 올리는 글을 보내기 전에 읽는다. 미리 보기에서도 읽는다.
            let mut npm = |prefix: &str| (parts.npm)(&target, prefix);
            let mut asks = Asks {
                dates: &mut *parts.dates,
                facts: &mut *parts.facts,
                optional: &mut *parts.optional,
                npm: &mut npm,
                pieces: &mut *parts.pieces,
            };
            let now = self.env.now;
            let chosen = match &req.to {
                None => choose(&seen, homes, &sources, patterns, &mut asks, rule, now),
                Some(to) => {
                    let named = Named { seen: &seen, to };
                    choose_named(&named, homes, &sources, patterns, &mut asks, rule, now)
                }
            };
            // 줄이 무엇으로 끝나든 고를 때의 꼬리를 싣는다. 찍을지는 줄이 정한다.
            notes[at] = chosen.note;
            match chosen.choice {
                Choice::Skip(skip) => slots[at] = Some(What::Skip(skip)),
                Choice::Blocked(blocked) => slots[at] = Some(What::Blocked(blocked)),
                // 기록을 읽을 수 없으면 아무것도 올리지 않는다.
                Choice::Go(_) if matches!(record, Some(Err(_))) => {
                    slots[at] = Some(What::Blocked(Blocked::AttemptsUnread))
                }
                // 지난번에 평소 버전으로 올리지 못한 항목은 72시간 쉰다. 예외는 이 쉼에 막히지 않는다.
                Choice::Go(ref go) if !go.exception && resting(&aims[at].name, false) => {
                    slots[at] = Some(What::Skip(Skip::Resting { hint: req.tty }))
                }
                Choice::Go(go) if req.dry_run => {
                    slots[at] = Some(What::Planned {
                        from: go.from,
                        to: go.to.to_string(),
                    })
                }
                Choice::Go(go) => match row {
                    Some(row) => goes.push(Going {
                        at,
                        command,
                        row,
                        go,
                    }),
                    None => slots[at] = Some(What::Blocked(Blocked::NoVersion)),
                },
            }
        }
        if goes.is_empty() {
            return Ok(None);
        }
        // 4. 보내기 직전에 설정을 다시 읽는다. 오류, 읽지 못한 표시 파일, 묶임이 아니게 된 표시, 없어진 설정 파일은
        //    다시 읽지 못한 것이다.
        let again = match (self.env.load)() {
            Ok(loaded)
                if !loaded.marker_unreadable
                    && loaded.mark.text().is_none()
                    && !(self.had_file && loaded.file_missing) =>
            {
                loaded.cfg
            }
            _ => {
                for going in goes {
                    slots[going.at] = Some(What::Blocked(Blocked::Reread));
                }
                return Ok(None);
            }
        };
        let need_allow = req.must_allow || matches!(req.pick, Pick::Allowed { .. });
        goes.retain(|going| {
            let aim = aims[going.at];
            let same = target::basis(cfg, aim)
                .is_some_and(|first| target::still_same(&first, &again, aim, need_allow));
            if !same {
                slots[going.at] = Some(What::Skip(Skip::Changed));
            }
            same
        });
        if goes.is_empty() {
            return Ok(None);
        }
        // 5. 보낸다. 번호는 1부터 센 차례이고, 실제 경로와 두 흐름은 읽기에서 장비가 답한 바이트 그대로다.
        let items: Vec<UpItem> = goes
            .iter()
            .enumerate()
            .map(|(n, going)| UpItem {
                number: n + 1,
                command: going.command.clone(),
                real: going.row.real.clone(),
                stdout: going.row.stdout.clone(),
                stderr: going.row.stderr.clone(),
                method: going.go.method,
                version: going.go.to.to_string(),
                package: going.go.package.clone(),
                prefix: going.go.prefix.clone(),
                before: going.go.before.clone(),
                name: aims[going.at].name.clone(),
                from: going.go.from.clone(),
                route: req.route.letter(),
                pieces: going.go.pieces.clone(),
            })
            .collect();
        let nonce = (parts.nonce)()?;
        // 의견대로의 길은 보내기 바로 전에 보낼 항목마다 시도를 끝의 낱말 없이 적는다. 적지 못하면 이 장비에는 보내지 않는다.
        if record.is_some() {
            let written = attempts::change(self.env.data_dir, flock::SHORT_WAIT, |all| {
                for going in &goes {
                    attempts::put(
                        all,
                        Attempt {
                            device: device.name.clone(),
                            name: aims[going.at].name.clone(),
                            to: going.go.to.to_string(),
                            started: self.env.now,
                            end: None,
                            exception: going.go.exception,
                        },
                    );
                }
            });
            if written.is_err() {
                for going in goes {
                    slots[going.at] = Some(What::Blocked(Blocked::AttemptsUnwritable));
                }
                return Ok(None);
            }
        }
        *sent = true;
        let answer_up = send_update(&target, &items, self.env.edge, &parts.limits, &nonce);
        // 6. 답을 줄로.
        let tail = if let Some(stop) = &answer_up.stop {
            let names: Vec<String> = goes
                .iter()
                .map(|going| aims[going.at].name.clone())
                .collect();
            // 항목의 줄은 보낸 차례로 온다.
            let mut spots = goes.iter().map(|going| going.at);
            let mut tail = None;
            for line in stop_lines(&device.name, &names, stop) {
                match line.name {
                    None => tail = Some(line.what),
                    Some(_) => {
                        if let Some(at) = spots.next() {
                            slots[at] = Some(line.what);
                        }
                    }
                }
            }
            tail
        } else {
            for (going, item) in goes.iter().zip(&answer_up.items) {
                // 프로그램이 찍은 글은 터미널일 때, 명령을 돌린 답에서만 다듬은 마지막 줄 하나로 붙는다.
                let said = match item {
                    ItemAnswer::Ran { output, .. } if req.tty => trim::last_line(output, homes),
                    _ => None,
                };
                slots[going.at] = Some(verdict(&going.go.from, going.go.to, item, said));
            }
            None
        };
        // 답을 받은 뒤 시도를 닫는다: 올림이면 지우고 그 밖이면 끝의 낱말을 적는다. 쓰지 못해도 줄은 그대로이고,
        // 낱말 없이 남은 기록은 끊긴 것(cut)으로 읽힌다.
        if record.is_some() {
            let _ = attempts::change(self.env.data_dir, flock::SHORT_WAIT, |all| {
                for going in &goes {
                    attempts::close(
                        all,
                        &device.name,
                        &aims[going.at].name,
                        going.go.exception,
                        end_after(tail.as_ref(), slots[going.at].as_ref()),
                    );
                }
            });
        }
        Ok(tail)
    }

    // 이 설치의 시도 기록을 읽어, 이 차례에 읽은 버전과 지금의 설정으로 치운 목록을 돌려준다.
    // 진짜 실행이고 치운 것이 있으면 파일에서도 같이 치운다(실패는 버린다. 다음 실행이 다시 치운다). --dry-run은 쓰지 않는다.
    fn read_record(
        &self,
        device: &DeviceEntry,
        answer: &DeviceAnswer,
        raw: &[Option<RawRow>],
    ) -> Result<Vec<Attempt>, Unreadable> {
        // 꼬리 없이 버전을 읽은 프로그램의 (이름, 버전)
        let seen: Vec<(&str, &str)> = answer
            .programs
            .iter()
            .zip(raw)
            .filter_map(|(program, row)| match &program.outcome {
                ProgramOutcome::Version { version, .. }
                    if !row.as_ref().is_some_and(|row| row.tail) =>
                {
                    Some((program.name.as_str(), version.as_str()))
                }
                _ => None,
            })
            .collect();
        let installed = |on: &str, name: &str| -> Option<String> {
            if on != device.name {
                return None;
            }
            seen.iter()
                .find(|(seen_name, _)| *seen_name == name)
                .map(|(_, version)| version.to_string())
        };
        let mut list = attempts::read(self.env.data_dir)?;
        if attempts::sweep(&mut list, &self.cfg, &installed) > 0 && !self.req.dry_run {
            let _ = attempts::change(self.env.data_dir, flock::SHORT_WAIT, |all| {
                attempts::sweep(all, &self.cfg, &installed);
            });
        }
        Ok(list)
    }
}

/// 그 꾸러미 폴더의 올리기가 쓸 npm의 판을 지금의 읽기 글로 묻는다. 올리는 글처럼, `<P>/bin`에 쌍점이 있으면 `<P>/bin/npm`을 묻지 않는다.
/// 장비나 판을 읽지 못하면 까닭 없이 `None`이다(예외가 닫힌다).
fn npm_version_of(target: &Target, prefix: &str, edge: &Edge) -> Option<Exact3> {
    let at_prefix = Some(format!("{prefix}/bin"))
        .filter(|bin| !bin.contains(':'))
        .map(|bin| format!("{bin}/npm"));
    let asks = DeviceAsks {
        programs: at_prefix
            .iter()
            .cloned()
            .chain(["npm".to_string()])
            .map(|command| ProgramAsk {
                name: "npm".to_string(),
                command,
            })
            .collect(),
        deploy: false,
        uplog: false,
    };
    let (read, raw) = read_device_raw(target, &asks, edge);
    let DeviceRead::Read(answer) = read else {
        return None;
    };
    // 답은 물은 차례로 온다. 날것이 없는 줄은 꼬리를 모르므로 붙은 것으로 친다.
    let rows: Vec<(&ProgramOutcome, bool)> = answer
        .programs
        .iter()
        .zip(&raw)
        .map(|(program, row)| (&program.outcome, row.as_ref().is_none_or(|row| row.tail)))
        .collect();
    match (at_prefix, rows.as_slice()) {
        (Some(_), [at_prefix, on_path]) => npm_answer(Some(*at_prefix), Some(*on_path)),
        (None, [on_path]) => npm_answer(None, Some(*on_path)),
        _ => None,
    }
}

/// `<P>/bin/npm`의 답과 PATH의 npm의 답(읽은 줄, 버전 뒤에 꼬리가 붙었는가. 묻지 않았으면 `None`)에서 올리는 글이 쓸 npm의 판 하나를 고른다.
/// 올리는 글이 PATH로 넘어가는 때(없음, 실행할 수 없음, 쓰지 않음)에만 PATH의 답을 보고, 그 밖의 읽지 못함은 읽지 못한 것이다.
fn npm_answer(
    at_prefix: Option<(&ProgramOutcome, bool)>,
    on_path: Option<(&ProgramOutcome, bool)>,
) -> Option<Exact3> {
    let used = match at_prefix {
        None
        | Some((
            ProgramOutcome::Absent
            | ProgramOutcome::Unread {
                problem: ProgramProblem::NotExecutable,
                ..
            },
            _,
        )) => on_path,
        read => read,
    };
    match used {
        Some((ProgramOutcome::Version { version, .. }, false)) => Exact3::parse(version),
        _ => None,
    }
}

// 답을 받은 뒤 시도의 끝. 장비 줄이 있으면 보낸 항목 모두 device, 올림은 None(지운다), 실패는 failed, 하지 못함은 blocked,
// 그 밖(결과를 모름, 줄이 없음)은 unknown이다.
fn end_after(tail: Option<&What>, what: Option<&What>) -> Option<End> {
    if tail.is_some() {
        return Some(End::Device);
    }
    match what {
        Some(What::Done { .. }) => None,
        Some(What::Failed { .. }) => Some(End::Failed),
        Some(What::Blocked(_)) => Some(End::Blocked),
        _ => Some(End::Unknown),
    }
}

// 장비 하나의 차례가 채우는 것: 항목의 줄과 그 꼬리(aims와 같은 차례), 보내기 직전까지 갔는가.
struct Turn<'t> {
    slots: &'t mut [Option<What>],
    notes: &'t mut [Note],
    sent: &'t mut bool,
}

// 보낼 것 하나: 그 항목의 자리, 물은 명령 낱말, 읽기의 날것, 고른 값.
struct Going {
    at: usize,
    command: String,
    row: RawRow,
    go: Go,
}

/// 고르기가 받는 두 홈: 장비가 답한 홈과 실제 홈을 이 차례로. 점검의 같은 판단을 견주는 시험도 이 함수로 짓는다.
pub(crate) fn homes_of(answer: &DeviceAnswer) -> [&str; 2] {
    [answer.home.as_str(), answer.real_home.as_str()]
}

/// 고르기가 받는 실제 경로: 날것 줄의 실제 경로가 UTF-8일 때만 그 글이다. 줄이 없거나 UTF-8이 아니면 `None`이다.
pub(crate) fn real_of(row: Option<&RawRow>) -> Option<&str> {
    row.and_then(|row| std::str::from_utf8(&row.real).ok())
}

// 장비째 멈춘 답이 장비 줄 하나인지, 보낸 항목마다의 하지 못함인지.
enum Stopped {
    Device(What),
    Items(Blocked),
}

fn stopped(stop: &DeviceStop) -> Stopped {
    match stop {
        DeviceStop::Unreachable(reason) => Stopped::Device(What::Unreachable(*reason)),
        DeviceStop::Unread(reason) => Stopped::Device(What::Unread(*reason)),
        DeviceStop::Busy => Stopped::Device(What::Busy),
        DeviceStop::NoPerl => Stopped::Items(Blocked::NoPerl),
        DeviceStop::NoPath => Stopped::Items(Blocked::NoPath),
        DeviceStop::NoState => Stopped::Items(Blocked::NoLog),
        DeviceStop::NoLock => Stopped::Items(Blocked::NoLock),
    }
}

/// 장비째 멈춘 답의 줄. 닿지 못함·읽지 못함·다른 올리기는 장비 줄 하나, 그 밖은 보낸 항목마다 하지 못함이다.
fn stop_lines(device: &str, names: &[String], stop: &DeviceStop) -> Vec<Line> {
    match stopped(stop) {
        Stopped::Device(what) => vec![Line {
            device: device.to_string(),
            name: None,
            what,
            note: Note::default(),
        }],
        Stopped::Items(blocked) => names
            .iter()
            .map(|name| Line {
                device: device.to_string(),
                name: Some(name.clone()),
                what: What::Blocked(blocked.clone()),
                note: Note::default(),
            })
            .collect(),
    }
}

/// 항목 하나의 답을 줄로 판정한다. 성공은 종료 코드가 0이고 올린 뒤 읽은 버전이 찍은 버전(`to`) 이상일 때다.
/// `said`(다듬은 마지막 줄)는 실패에만 붙는다. 올린 뒤 버전은 `parse_version`이 찾은 글(숫자와 점)만 줄에 들어간다.
fn verdict(from: &str, to: Exact3, answer: &ItemAnswer, said: Option<String>) -> What {
    let failed = |why: Failure| What::Failed { why, said };
    match answer {
        ItemAnswer::Ran { code: None, .. } => failed(Failure::Timeout),
        ItemAnswer::Ran {
            code: Some(code), ..
        } if *code != 0 => failed(Failure::Code(*code)),
        ItemAnswer::Ran { after, .. } => match check_after(after, to) {
            AfterCheck::Reached(_) => What::Done {
                from: from.to_string(),
                to: to.to_string(),
            },
            AfterCheck::Short(found) => failed(Failure::After(found)),
            AfterCheck::Unread => failed(Failure::NoAfter),
        },
        ItemAnswer::Bad => What::Blocked(Blocked::BadValue),
        ItemAnswer::Changed => What::Blocked(Blocked::ChangedAfterRead),
        ItemAnswer::NoNpm => What::Blocked(Blocked::NoNpm),
        ItemAnswer::NoLog => What::Blocked(Blocked::NoLog),
        ItemAnswer::Late => What::Blocked(Blocked::Late),
        ItemAnswer::Missing => What::Unknown,
    }
}

/// 끝난 부름을 무엇을 찍고 어느 코드로 끝낼지로 바꾼다: (표준 출력의 줄들, 표준 오류의 줄, 종료 코드).
/// 표준 출력은 줄들, (의견대로에 올려도 됨이 없으면) `NONE_ALLOWED`, 알리기만의 수의 줄 차례다.
/// 안쪽 오류가 있으면 `오류: …`이고 보낸 뒤면 3, 아니면 1이다. 없으면 `exit_code`다. `direct`는 직접 시킨 꼴인가.
pub fn outcome(finished: &Finished, direct: bool) -> (Vec<String>, Option<String>, i32) {
    let mut out: Vec<String> = finished.lines.iter().map(Line::printed).collect();
    if finished.none_allowed {
        out.push(NONE_ALLOWED.to_string());
    }
    if let Some(line) = notify_count(finished.notify_only) {
        out.push(line);
    }
    match &finished.error {
        Some(e) => {
            let code = if finished.sent { 3 } else { 1 };
            (out, Some(format!("오류: {e:#}")), code)
        }
        None => {
            let code = exit_code(&finished.lines, direct);
            (out, None, code)
        }
    }
}

/// 오프라인인가: 플래그이거나 `SYSTEM_OPS_OFFLINE`이 꼭 `1`이다. 값을 읽는 법은 부르는 쪽이 넘긴다.
pub fn offline_from(flag: bool, var: impl Fn(&str) -> Option<OsString>) -> bool {
    flag || var("SYSTEM_OPS_OFFLINE").is_some_and(|value| value == "1")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, DeviceEntry, ItemConfig, ItemKind};
    use crate::devices::MarkState;
    use crate::model::{DeviceKind, Scope};
    use crate::rules::program::ProgramSource;
    use crate::update::{
        choose::NPM_FLOOR,
        dates::DatesProblem,
        exception::Fact,
        line::{Blocked, Failure, Line, Note, What},
        version::{Alias, Candidate, Exact3, Own},
    };
    use crate::{
        reach::{
            Place,
            update::{DeviceStop, ItemAnswer},
        },
        report::{DeviceReason, Install, InstallKind},
        update::testing::{Rig, item_at},
    };
    use std::cell::Cell;

    const NONCE: &str = "00112233445566778899aabbccddeeff";

    fn now() -> DateTime<Utc> {
        "2026-12-18T03:04:05Z".parse().unwrap()
    }

    fn old(version: &str) -> Candidate {
        Candidate {
            version: Exact3::parse(version).unwrap(),
            at: now() - chrono::Duration::days(5),
        }
    }

    fn one(device: Option<&str>, name: &str) -> Request {
        Request::direct(
            device.map(str::to_string),
            ItemKind::Program,
            name.to_string(),
            false,
            false,
        )
    }

    fn allowed(device: Option<&str>) -> Request {
        Request::allowed(device.map(str::to_string), false, false)
    }

    // lines는 Line::printed()들, asked는 조회를 부른 수, loads는 설정을 읽은 수
    struct Run {
        lines: Vec<String>,
        finished: Finished,
        asked: usize,
        loads: usize,
    }

    // start → finish_with. Env는 rig.edge(), rig.data_dir(), now(). 읽는 법은 n번째(1부터) 읽기 직전에 at_load(n)을 부르고 rig.load()를 돌려준다.
    // dates는 어느 곳을 묻든 그 답이다. nonce는 fail_at번째(1부터. 0이면 없음) 부름에서 Err(anyhow!("demo nonce error")), 그 밖에는 NONCE. limits는 기본값. 시작이 오류면 panic
    fn run_parts(
        rig: &Rig,
        req: Request,
        at_load: &dyn Fn(usize),
        dates: Result<Vec<Candidate>, DatesProblem>,
        fail_at: usize,
    ) -> Run {
        run_when(rig, req, at_load, dates, fail_at, now())
    }

    // run_parts와 같되 Env.now가 when이다.
    fn run_when(
        rig: &Rig,
        req: Request,
        at_load: &dyn Fn(usize),
        dates: Result<Vec<Candidate>, DatesProblem>,
        fail_at: usize,
        when: DateTime<Utc>,
    ) -> Run {
        let loads = Cell::new(0);
        let load = || {
            loads.set(loads.get() + 1);
            at_load(loads.get());
            rig.load()
        };
        let (edge, data) = (rig.edge(), rig.data_dir());
        let token_file = crate::net::token::beside(&rig.cfg_path());
        let env = Env {
            load: &load,
            edge: &edge,
            data_dir: &data,
            token_file: &token_file,
            now: when,
        };
        let started = match start(req, env) {
            Ok(started) => started,
            Err(e) => panic!("시작하지 못했습니다: {e}"),
        };
        let mut asked = 0;
        let mut ask = |_: &ProgramSource| {
            asked += 1;
            dates.clone()
        };
        let mut calls = 0;
        let mut nonce = || {
            calls += 1;
            if calls == fail_at {
                Err(anyhow::anyhow!("demo nonce error"))
            } else {
                Ok(NONCE.to_string())
            }
        };
        let mut facts = |keys: &[PackageKey], _: bool| keys.iter().map(|_| clean()).collect();
        let finished = started.finish_with(Parts {
            dates: &mut ask,
            facts: &mut facts,
            optional: &mut |_, _| Optional::Absent,
            npm: &mut |_, _| Some(NPM_FLOOR),
            pieces: &mut no_pieces,
            trusted: false,
            npm_default: false,
            nonce: &mut nonce,
            limits: UpdateLimits::default(),
        });
        Run {
            lines: finished.lines.iter().map(Line::printed).collect(),
            finished,
            asked,
            loads: loads.get(),
        }
    }

    // 보안 조회를 바꿔 넣은 한 번의 실행. 돌려주는 것: 실행의 답과, 물은 것(버전들, 등급을 세는가)의 차례.
    fn run_sec(
        rig: &Rig,
        req: Request,
        dates: Vec<Candidate>,
        trusted: bool,
        facts: &dyn Fn(&str, bool) -> Fact<Exact3>,
        when: DateTime<Utc>,
    ) -> (Run, Vec<(Vec<String>, bool)>) {
        let loads = Cell::new(0);
        let load = || {
            loads.set(loads.get() + 1);
            rig.load()
        };
        let (edge, data) = (rig.edge(), rig.data_dir());
        let token_file = crate::net::token::beside(&rig.cfg_path());
        let env = Env {
            load: &load,
            edge: &edge,
            data_dir: &data,
            token_file: &token_file,
            now: when,
        };
        let started = match start(req, env) {
            Ok(started) => started,
            Err(e) => panic!("시작하지 못했습니다: {e}"),
        };
        let mut asked = 0;
        let mut ask = |_: &ProgramSource| {
            asked += 1;
            Ok(dates.clone())
        };
        let mut questions = Vec::new();
        let mut answer = |keys: &[PackageKey], grade: bool| -> Vec<Fact<Exact3>> {
            questions.push((keys.iter().map(|k| k.version.clone()).collect(), grade));
            keys.iter().map(|k| facts(&k.version, grade)).collect()
        };
        let finished = started.finish_with(Parts {
            dates: &mut ask,
            facts: &mut answer,
            optional: &mut |_, _| Optional::Absent,
            npm: &mut |_, _| Some(NPM_FLOOR),
            pieces: &mut no_pieces,
            trusted,
            npm_default: false,
            nonce: &mut || Ok(NONCE.to_string()),
            limits: UpdateLimits::default(),
        });
        let run = Run {
            lines: finished.lines.iter().map(Line::printed).collect(),
            finished,
            asked,
            loads: loads.get(),
        };
        (run, questions)
    }

    // 불리면 안 되는 물음: 선택 꾸러미가 없는 줄과 예외를 따지지 않는 줄은 조각이 올라온 때를 묻지 않는다.
    fn no_pieces(name: &str, _: Exact3) -> Option<DateTime<Utc>> {
        unasked(name)
    }

    // 같은 가짜를 이름만 받는 꼴로 둔 것(run_npm_with의 pieces 자리에 넣는다).
    fn unasked(_: &str) -> Option<DateTime<Utc>> {
        panic!("조각이 올라온 때를 물었다")
    }

    fn fresh(version: &str) -> Candidate {
        Candidate {
            version: Exact3::parse(version).unwrap(),
            at: now() - chrono::Duration::days(1),
        }
    }

    fn two_ahead() -> Vec<Candidate> {
        vec![old("2.1.98"), fresh("2.1.99")]
    }

    fn clean() -> Fact<Exact3> {
        Fact::Graded {
            malicious: false,
            fixes: vec![],
            unknown: false,
        }
    }

    fn open_to(fix: &str) -> Fact<Exact3> {
        Fact::Graded {
            malicious: false,
            fixes: vec![Exact3::parse(fix)],
            unknown: false,
        }
    }

    // 깔린 2.1.97과 평소 2.1.98에 닿고 2.1.99에서 고쳐진 권고(설계 5절의 2번)
    fn fixed_in_99(version: &str, _grade: bool) -> Fact<Exact3> {
        if version == "2.1.99" {
            clean()
        } else {
            open_to("2.1.99")
        }
    }

    fn run(rig: &Rig, req: Request) -> Run {
        run_parts(rig, req, &|_| (), Ok(vec![old("2.1.98")]), 0)
    }

    fn run_hooked(rig: &Rig, req: Request, at_load: &dyn Fn(usize)) -> Run {
        run_parts(rig, req, at_load, Ok(vec![old("2.1.98")]), 0)
    }

    // start → finish(): 진짜 조회의 길(설정의 주소는 닫힌 포트나 mockito). asked는 0
    fn run_real(rig: &Rig, req: Request) -> Run {
        let loads = Cell::new(0);
        let load = || {
            loads.set(loads.get() + 1);
            rig.load()
        };
        let (edge, data) = (rig.edge(), rig.data_dir());
        let token_file = crate::net::token::beside(&rig.cfg_path());
        let env = Env {
            load: &load,
            edge: &edge,
            data_dir: &data,
            token_file: &token_file,
            now: now(),
        };
        let started = match start(req, env) {
            Ok(started) => started,
            Err(e) => panic!("시작하지 못했습니다: {e}"),
        };
        let finished = started.finish();
        Run {
            lines: finished.lines.iter().map(Line::printed).collect(),
            finished,
            asked: 0,
            loads: loads.get(),
        }
    }

    // start만 하고 this_device()를 돌려준다
    fn try_start(rig: &Rig, req: Request) -> Result<Option<String>, StartError> {
        let load = || rig.load();
        let (edge, data) = (rig.edge(), rig.data_dir());
        let token_file = crate::net::token::beside(&rig.cfg_path());
        let env = Env {
            load: &load,
            edge: &edge,
            data_dir: &data,
            token_file: &token_file,
            now: now(),
        };
        start(req, env).map(|started| started.this_device().map(str::to_string))
    }

    fn item_mut<'c>(c: &'c mut Config, device: &str, name: &str) -> &'c mut ItemConfig {
        let at = item_at(c, device, name);
        &mut c.items[at]
    }

    fn installs(rig: &Rig) -> usize {
        rig.args()
            .iter()
            .filter(|a| a.starts_with("install"))
            .count()
    }

    // 그 아래의 보통 파일 수(폴더가 없으면 0)
    fn files_under(dir: &Path) -> usize {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        let mut count = 0;
        for entry in entries {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                count += files_under(&entry.path());
            } else if kind.is_file() {
                count += 1;
            }
        }
        count
    }

    // 표준 설정과, 이 장비(demo-book)의 가짜 Claude 2.1.97
    fn book() -> Rig {
        let rig = Rig::new();
        rig.demo();
        rig.claude("2.1.97");
        rig
    }

    use crate::update::attempts::{Attempt, End};

    const REST_LINE: &str = "demo-book claude: 올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼)";
    const UP_LINE: &str = "demo-book claude: 2.1.97 → 2.1.98 올림";
    const FAIL_LINE: &str = "demo-book claude: 실패 (종료 코드 7)";
    const EXC_LINE: &str =
        "demo-book claude: 2.1.97 → 2.1.99 올림 (보안 패치라 3일을 기다리지 않음)";
    // UP_LINE과, 닫힌 조회 주소로 물어 악성 여부를 확인하지 못한 꼬리
    const UP_UNVERIFIED: &str = "demo-book claude: 2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)";

    fn book_only() -> Request {
        allowed(Some("demo-book"))
    }

    // now()에서 그만큼 뒤를 지금으로 돌린다(run_when으로), 기록 파일의 글, 읽은 기록, demo-book claude 2.1.98의 기록 하나, 기록 파일을 그 목록으로 쓰기
    fn later(rig: &Rig, req: Request, hours: i64, minutes: i64) -> Run {
        run_when(
            rig,
            req,
            &|_| (),
            Ok(vec![old("2.1.98")]),
            0,
            now() + chrono::Duration::minutes(hours * 60 + minutes),
        )
    }

    fn record(rig: &Rig) -> Option<String> {
        std::fs::read_to_string(rig.data_dir().join(attempts::FILE)).ok()
    }

    fn kept(rig: &Rig) -> Vec<Attempt> {
        attempts::read(&rig.data_dir()).unwrap()
    }

    fn attempt(started: DateTime<Utc>, end: Option<End>) -> Attempt {
        Attempt {
            device: "demo-book".into(),
            name: "claude".into(),
            to: "2.1.98".into(),
            started,
            end,
            exception: false,
        }
    }

    fn exc_attempt(started: DateTime<Utc>, end: Option<End>) -> Attempt {
        Attempt {
            exception: true,
            to: "2.1.99".into(),
            ..attempt(started, end)
        }
    }

    fn seed(rig: &Rig, list: &[Attempt]) {
        attempts::change(&rig.data_dir(), std::time::Duration::ZERO, |all| {
            *all = list.to_vec()
        })
        .unwrap();
    }

    #[test]
    fn an_unreadable_marker_stops_the_start_and_nothing_is_called() {
        let rig = book();
        rig.marker_dir();
        for req in [
            one(None, "claude"),
            allowed(None),
            Request {
                dry_run: true,
                ..one(Some("demo-mini"), "claude")
            },
        ] {
            let err = try_start(&rig, req).unwrap_err();
            assert!(matches!(err, StartError::Marker), "{err}");
            assert_eq!(err.to_string(), "이 장비 표시 파일을 읽지 못했습니다");
        }
        assert!(rig.args().is_empty() && rig.ssh_calls().is_empty());
    }

    const NOT_BOUND: [MarkState; 3] = [
        MarkState::Unbound,
        MarkState::Mismatch,
        MarkState::Unverified,
    ];

    // 묶인 표시를 그 상태로 바꾼다: 묶음 파일을 지운다, 기계의 값이 다르다, 기계의 값을 읽지 못한다
    fn spoil(rig: &Rig, state: MarkState) {
        match state {
            MarkState::Unbound => {
                std::fs::remove_file(crate::devices::bound_path(&rig.cfg_path())).unwrap()
            }
            MarkState::Mismatch => {
                crate::machine::testing::set(&rig.cfg_path(), Some(crate::machine::testing::OTHER))
            }
            MarkState::Unverified => crate::machine::testing::set(&rig.cfg_path(), None),
            MarkState::Absent | MarkState::Bound => {
                unreachable!("묶임이 아닌 세 상태만 받습니다")
            }
        }
    }

    #[test]
    fn start_refuses_every_form_when_the_mark_is_not_bound() {
        for state in NOT_BOUND {
            let rig = book();
            rig.remote("demo-mini-alias").claude("2.1.97");
            spoil(&rig, state);
            // 직접 꼴, --device를 적은 직접 꼴(이 장비와 다른 장비), --allowed, --allowed --device, --dry-run의 두 꼴
            let forms = [
                one(None, "claude"),
                one(Some("demo-book"), "claude"),
                one(Some("demo-mini"), "claude"),
                allowed(None),
                allowed(Some("demo-mini")),
                Request {
                    dry_run: true,
                    ..allowed(None)
                },
                Request {
                    dry_run: true,
                    ..one(Some("demo-mini"), "claude")
                },
            ];
            for req in forms {
                let err = try_start(&rig, req).unwrap_err();
                assert!(
                    matches!(err, StartError::Mark(got) if Some(got) == state.text()),
                    "{state:?}: {err}"
                );
                assert_eq!(Some(err.to_string().as_str()), state.text());
            }
            assert!(
                rig.args().is_empty() && rig.ssh_calls().is_empty(),
                "{state:?}"
            );
        }
    }

    #[test]
    fn start_goes_on_when_bound_and_without_a_marker() {
        // 묶임: 지금처럼 올린다.
        let rig = book();
        assert_eq!(
            (
                rig.load().unwrap().mark,
                run(&rig, allowed(Some("demo-book"))).lines
            ),
            (
                MarkState::Bound,
                vec!["demo-book claude: 2.1.97 → 2.1.98 올림".to_string()]
            )
        );
        // 없음: 지금처럼 이 장비가 없고 다른 장비를 다룬다(가50).
        let rig = book();
        rig.mark(None);
        rig.remote("demo-mini-alias").claude("2.1.97");
        assert_eq!(
            (
                rig.load().unwrap().mark,
                try_start(&rig, allowed(None)).unwrap()
            ),
            (MarkState::Absent, None)
        );
        assert!(matches!(
            try_start(&rig, one(None, "claude")),
            Err(StartError::NoThisDevice)
        ));
        assert_eq!(
            run(&rig, one(Some("demo-mini"), "claude")).lines,
            ["demo-mini claude: 2.1.97 → 2.1.98 올림"]
        );
    }

    #[test]
    fn a_mark_that_stops_being_bound_before_the_send_blocks_it() {
        for state in NOT_BOUND {
            // 이 장비(demo-book)의 두 꼴과 다른 장비(demo-mini)의 두 꼴
            let forms = [
                (one(None, "claude"), "demo-book"),
                (allowed(Some("demo-book")), "demo-book"),
                (one(Some("demo-mini"), "claude"), "demo-mini"),
                (allowed(Some("demo-mini")), "demo-mini"),
            ];
            for (req, device) in forms {
                let rig = book();
                let mini = rig.remote("demo-mini-alias");
                mini.claude("2.1.97");
                // 고르기와 보내기 사이(둘째 읽기의 바로 앞)에 묶임이 아니게 된다.
                let got = run_hooked(&rig, req, &|n| {
                    if n == 2 {
                        spoil(&rig, state)
                    }
                });
                assert_eq!(
                    got.lines,
                    [format!(
                        "{device} claude: 하지 못함 (설정을 다시 읽지 못함)"
                    )],
                    "{state:?} {device}"
                );
                assert!(
                    !got.finished.sent
                        && got.finished.error.is_none()
                        && installs(&rig) == 0
                        && installs(&mini) == 0
                        && rig.files().is_empty()
                        && got.loads == 2,
                    "{state:?} {device}"
                );
                // 다른 장비에는 읽기의 ssh 한 번만 닿는다.
                assert_eq!(
                    rig.ssh_calls().len(),
                    usize::from(device == "demo-mini"),
                    "{state:?} {device}"
                );
            }
        }
    }

    #[test]
    fn a_missing_marker_means_no_this_device() {
        let rig = book();
        assert_eq!(
            try_start(&rig, one(None, "claude")).unwrap().as_deref(),
            Some("demo-book")
        );
        rig.mark(None);
        assert_eq!(try_start(&rig, allowed(None)).unwrap(), None);
        assert!(matches!(
            try_start(&rig, one(None, "claude")),
            Err(StartError::NoThisDevice)
        ));
        // 이 장비가 없으면 등록한 장비가 모두 다른 장비다. 별칭이 없는 demo-book에는 갈 길이 없다.
        assert_eq!(
            run(&rig, one(Some("demo-book"), "claude")).lines,
            ["demo-book claude: 올리지 않음 (ssh 별칭 없음)"]
        );
        assert!(rig.args().is_empty());
    }

    #[test]
    fn a_broken_config_stops_the_start() {
        let rig = Rig::new();
        rig.demo();
        let good = std::fs::read_to_string(rig.cfg_path()).unwrap();
        // 깨진 글도, 검사에 걸리는 값도 시작의 오류다(읽는 법이 읽고 검사한다).
        for (text, want) in [
            (
                "[[devices".to_string(),
                "설정 파일 형식이 올바르지 않습니다: ",
            ),
            (
                good.replacen("update = \"allow\"", "update = \"maybe\"", 1),
                "allow, notify, never만 쓸 수 있습니다",
            ),
        ] {
            std::fs::write(rig.cfg_path(), text).unwrap();
            let err = try_start(&rig, allowed(None)).unwrap_err();
            assert!(
                matches!(err, StartError::Config(_)) && err.to_string().contains(want),
                "{err}"
            );
        }
    }

    #[test]
    fn start_finds_the_target_or_says_why() {
        let rig = Rig::new();
        rig.demo();
        let text = |req: Request| try_start(&rig, req).unwrap_err().to_string();
        assert_eq!(
            text(one(Some("demo-none"), "claude")),
            "장비를 찾을 수 없습니다: demo-none"
        );
        assert!(
            text(one(Some("demo-mini"), "demo-x")).starts_with("장비 항목을 찾을 수 없습니다: ")
        );
        assert_eq!(
            text(allowed(Some("demo-none"))),
            "장비를 찾을 수 없습니다: demo-none"
        );
        // 올려도 됨이 하나도 없으면 그렇게만 알리고 아무것도 부르지 않는다. 알리기만인 프로그램은 수만 센다(일곱).
        rig.edit(|c| c.items.iter_mut().for_each(|item| item.update = None));
        let got = run(&rig, allowed(None));
        assert!(
            got.lines.is_empty() && got.finished.none_allowed && !got.finished.sent,
            "{:?}",
            got.lines
        );
        assert_eq!((got.finished.notify_only, got.asked, got.loads), (7, 0, 1));
        // 설정 파일이 없으면 빈 설정이다.
        std::fs::remove_file(rig.cfg_path()).unwrap();
        let got = run(&rig, allowed(None));
        assert!(
            got.lines.is_empty()
                && got.finished.none_allowed
                && got.finished.notify_only == 0
                && rig.ssh_calls().is_empty()
        );
    }

    #[test]
    fn a_direct_upgrade_reads_picks_sends_and_says_done() {
        let rig = book();
        let got = run(&rig, one(None, "claude"));
        assert_eq!(got.lines, ["demo-book claude: 2.1.97 → 2.1.98 올림"]);
        assert!(got.finished.sent && got.finished.error.is_none() && !got.finished.none_allowed);
        // 읽기, 글의 다시 확인, 올리기, 올린 뒤 읽기. 조회는 한 번, 설정은 처음과 보내기 직전의 두 번이다.
        assert_eq!(
            rig.args(),
            ["--version", "--version", "install 2.1.98", "--version"]
        );
        assert_eq!((got.asked, got.loads), (1, 2));
        // 기록의 짝 표시는 nonce와 1부터 센 번호이고, 이름·전 버전·찍은 버전이 16진으로 간다.
        let log = rig.log();
        assert!(
            log[0].starts_with(&format!("u1 s {NONCE}-1 "))
                && log[0].ends_with(" d p 636c61756465 322e312e3937 322e312e3938"),
            "{log:?}"
        );
        // 다른 장비: ssh는 읽기와 올리기의 두 번이고 기록은 그 장비에 남는다.
        let remote = rig.remote("demo-mini-alias");
        remote.claude("2.1.97");
        assert_eq!(
            run(&rig, one(Some("demo-mini"), "claude")).lines,
            ["demo-mini claude: 2.1.97 → 2.1.98 올림"]
        );
        assert_eq!(
            (
                rig.ssh_calls().len(),
                installs(&remote),
                remote.log().len(),
                rig.log().len()
            ),
            (2, 1, 2, 2)
        );
    }

    // 화면의 길은 언제나 의견을 보고, 터미널이 아니고, 미리 보기가 아니다. 장비는 꼭 적힌다.
    #[test]
    fn the_screen_request_always_minds_the_opinion_and_is_never_a_terminal() {
        let req = Request::screen("demo-mini".into(), ItemKind::Program, "claude".into());
        assert!(req.must_allow);
        assert!(!req.tty && !req.dry_run);
        assert_eq!(req.route.letter(), 's');
        assert_eq!(
            req.pick,
            Pick::One {
                device: Some("demo-mini".into()),
                kind: ItemKind::Program,
                name: "claude".into()
            }
        );
    }

    // 명령의 두 꼴은 의견을 꼭 보지 않고, 받은 tty와 dry_run을 그대로 지닌다.
    #[test]
    fn the_command_requests_keep_their_shape() {
        for (tty, dry_run) in [(false, false), (true, false), (false, true), (true, true)] {
            let direct = Request::direct(
                Some("demo-mini".into()),
                ItemKind::Tool,
                "demo-tool".into(),
                tty,
                dry_run,
            );
            assert!(!direct.must_allow);
            assert_eq!(
                (direct.route.letter(), direct.tty, direct.dry_run),
                ('d', tty, dry_run)
            );
            assert_eq!(
                direct.pick,
                Pick::One {
                    device: Some("demo-mini".into()),
                    kind: ItemKind::Tool,
                    name: "demo-tool".into()
                }
            );
            let by_opinion = Request::allowed(None, tty, dry_run);
            assert!(!by_opinion.must_allow);
            assert_eq!(
                (
                    by_opinion.route.letter(),
                    by_opinion.tty,
                    by_opinion.dry_run
                ),
                ('a', tty, dry_run)
            );
            assert_eq!(by_opinion.pick, Pick::Allowed { device: None });
        }
        // 장비를 적지 않은 직접 시킨 꼴은 장비가 None 그대로다(이 장비를 뜻한다).
        assert_eq!(
            Request::direct(None, ItemKind::Program, "claude".into(), false, false).pick,
            Pick::One {
                device: None,
                kind: ItemKind::Program,
                name: "claude".into()
            }
        );
    }

    #[test]
    fn the_route_letter_reaches_the_log() {
        for (req, letter) in [
            (
                Request::direct(None, ItemKind::Program, "claude".into(), false, false),
                "d",
            ),
            (
                Request::allowed(Some("demo-book".into()), false, false),
                "a",
            ),
            (
                Request::screen("demo-book".into(), ItemKind::Program, "claude".into()),
                "s",
            ),
        ] {
            let rig = book();
            run(&rig, req);
            let log = rig.log();
            assert_eq!(
                (log.len(), log[0].split(' ').nth(4)),
                (2, Some(letter)),
                "{log:?}"
            );
        }
    }

    #[test]
    fn refusals_call_no_ssh() {
        let rig = book();
        let cases = [
            (
                "demo-legacy",
                ItemKind::Program,
                "node",
                "demo-legacy node: 올리지 않음 (회사 서버)",
            ),
            (
                "demo-old",
                ItemKind::Program,
                "claude",
                "demo-old claude: 올리지 않음 (회사 서버와 같은 ssh 별칭)",
            ),
            (
                "demo-bare",
                ItemKind::Program,
                "claude",
                "demo-bare claude: 올리지 않음 (ssh 별칭 없음)",
            ),
            (
                "demo-mini",
                ItemKind::Tool,
                "demo-tool",
                "demo-mini demo-tool: 올리지 않음 (아직 올리지 못하는 종류)",
            ),
        ];
        for (device, kind, name, want) in cases {
            let got = run(
                &rig,
                Request::direct(Some(device.into()), kind, name.into(), false, false),
            );
            assert_eq!(got.lines, [want]);
            assert_eq!(
                (got.finished.sent, got.asked, got.loads),
                (false, 0, 1),
                "{want}"
            );
        }
        assert!(rig.ssh_calls().is_empty() && rig.args().is_empty());
        // 의견대로: 장비는 설정의 장비 차례다(항목은 demo-mini의 것이 먼저 적혀 있다). 거절한 장비에는 ssh가 가지 않는다.
        let (mini, server) = (
            rig.remote("demo-mini-alias"),
            rig.remote("demo-server-alias"),
        );
        mini.claude("2.1.97");
        server.claude("2.1.97");
        let got = run(&rig, allowed(None));
        assert_eq!(
            got.lines,
            [
                "demo-book claude: 2.1.97 → 2.1.98 올림",
                "demo-mini claude: 2.1.97 → 2.1.98 올림",
                "demo-server claude: 2.1.97 → 2.1.98 올림",
                "demo-legacy node: 올리지 않음 (회사 서버)",
                "demo-old claude: 올리지 않음 (회사 서버와 같은 ssh 별칭)",
                "demo-bare claude: 올리지 않음 (ssh 별칭 없음)",
            ]
        );
        assert_eq!((got.finished.notify_only, rig.ssh_calls().len()), (1, 4)); // 알리기만은 demo-mini의 gh 하나
        assert!(
            !rig.ssh_calls()
                .iter()
                .any(|call| call.contains("demo-corp-alias")),
            "{:?}",
            rig.ssh_calls()
        );
    }

    // 손대지 않음은 직접 시킨 꼴도 화면의 꼴도 이 장비와 다른 장비 어디에도 닿지 않는다.
    #[test]
    fn a_never_item_reaches_no_device() {
        let rig = book();
        rig.edit(|c| {
            for device in ["demo-book", "demo-mini"] {
                let at = item_at(c, device, "claude");
                c.items[at].update = Some("never".into());
            }
        });
        let remote = rig.remote("demo-mini-alias");
        remote.claude("2.1.97");
        for device in ["demo-book", "demo-mini"] {
            for req in [
                one(Some(device), "claude"),
                Request::screen(device.into(), ItemKind::Program, "claude".to_string()),
            ] {
                let got = run_parts(&rig, req, &|_| {}, Ok(vec![old("2.1.98")]), 0);
                let whats: Vec<&What> = got.finished.lines.iter().map(|l| &l.what).collect();
                assert_eq!(whats, [&What::Skip(Skip::Never)], "{device}");
                assert_eq!(
                    got.lines,
                    [format!("{device} claude: 올리지 않음 (의견이 손대지 않음)")]
                );
                assert_eq!(
                    (got.finished.sent, got.asked, got.loads),
                    (false, 0, 1),
                    "{device}"
                );
                assert_eq!(outcome(&got.finished, true).2, 4, "{device}");
            }
        }
        assert!(rig.ssh_calls().is_empty() && rig.args().is_empty());
        assert!(remote.args().is_empty());
    }

    #[test]
    fn must_allow_refuses_a_notify_item_without_connecting() {
        let rig = Rig::new();
        rig.demo();
        let remote = rig.remote("demo-mini-alias");
        remote.claude("2.1.97");
        let screen =
            |name: &str| Request::screen("demo-mini".into(), ItemKind::Program, name.to_string());
        let got = run(&rig, screen("gh"));
        assert_eq!(got.lines, ["demo-mini gh: 올리지 않음 (의견이 알리기만)"]);
        assert!(rig.ssh_calls().is_empty() && got.loads == 1);
        // 올려도 됨이면 간다. 기록의 길은 s다.
        assert_eq!(
            run(&rig, screen("claude")).lines,
            ["demo-mini claude: 2.1.97 → 2.1.98 올림"]
        );
        assert_eq!(remote.log()[0].split(' ').nth(4), Some("s"));
    }

    #[test]
    fn an_unreachable_device_is_one_line_and_the_next_device_goes_on() {
        let rig = book();
        rig.remote("demo-server-alias").claude("2.1.97"); // demo-mini-alias의 홈은 없다: 가짜 ssh가 이름을 풀지 못한다
        let got = run(&rig, allowed(None));
        assert_eq!(
            got.lines[..3],
            [
                "demo-book claude: 2.1.97 → 2.1.98 올림",
                "demo-mini: 닿지 못했습니다 (ssh 별칭으로 장비를 찾지 못함)",
                "demo-server claude: 2.1.97 → 2.1.98 올림"
            ]
        );
        assert_eq!(got.lines.len(), 6);
        // 답이 없는 장비는 읽지 못한 것이다. 그 장비의 항목 줄은 없다.
        rig.remote("demo-mini-alias").knob("fq-ssh-mute");
        let got = run(&rig, allowed(Some("demo-mini")));
        assert_eq!(
            got.lines,
            ["demo-mini: 읽지 못했습니다 (답을 끝까지 받지 못함)"]
        );
        assert!(!got.finished.sent);
    }

    #[test]
    fn dry_run_reads_and_picks_but_sends_nothing() {
        let rig = book();
        let got = run(
            &rig,
            Request {
                dry_run: true,
                ..one(None, "claude")
            },
        );
        assert_eq!(got.lines, ["demo-book claude: 2.1.97 → 2.1.98 올릴 것"]);
        // 보내지 않으므로 설정을 다시 읽지 않고, 장비에 남는 것이 없다.
        assert_eq!((got.finished.sent, got.loads, got.asked), (false, 1, 1));
        assert_eq!(
            (rig.args(), rig.files()),
            (vec!["--version".to_string()], Vec::<String>::new())
        );
    }

    #[test]
    fn rows_that_do_not_go_say_why_and_send_nothing() {
        let rig = book();
        // 깔린 것이 가장 높다 / 더 새 것은 아직 3일이 안 됐다 / 프로그램이 없다
        let got = run_parts(
            &rig,
            one(None, "claude"),
            &|_| (),
            Ok(vec![old("2.1.97")]),
            0,
        );
        assert_eq!(
            got.lines,
            ["demo-book claude: 올리지 않음 (올릴 버전 없음)"]
        );
        let young = Candidate {
            version: Exact3::parse("2.1.98").unwrap(),
            at: now() - chrono::Duration::days(1),
        };
        let got = run_parts(&rig, one(None, "claude"), &|_| (), Ok(vec![young]), 0);
        assert!(
            got.lines[0]
                .starts_with("demo-book claude: 올리지 않음 (올릴 버전 없음: 2.1.98은 12월 "),
            "{:?}",
            got.lines
        );
        rig.edit(|c| item_mut(c, "demo-book", "claude").command = Some("demo-absent".into()));
        let got = run(&rig, one(None, "claude"));
        assert_eq!(
            got.lines,
            ["demo-book claude: 하지 못함 (프로그램을 찾지 못함)"]
        );
        assert!(
            !got.finished.sent && got.loads == 1 && installs(&rig) == 0 && rig.files().is_empty()
        );
    }

    #[test]
    fn an_npm_item_carries_the_package_the_prefix_and_the_instant() {
        let rig = Rig::new();
        rig.demo();
        let prefix = rig.npm_pkg("demo-pkg", "1.0.0");
        rig.edit(|c| {
            let mut pkg = ItemConfig::new(ItemKind::Program, "demo-pkg");
            (pkg.device, pkg.source) = (Some("demo-book".into()), Some("npm:demo-pkg".into()));
            c.items.push(pkg);
        });
        let got = run_parts(
            &rig,
            one(None, "demo-pkg"),
            &|_| (),
            Ok(vec![old("1.0.1")]),
            0,
        );
        assert_eq!(got.lines, ["demo-book demo-pkg: 1.0.0 → 1.0.1 올림"]);
        // 꾸러미, 꾸러미 폴더, 고른 순간(now())에서 72시간을 뺀 때가 그대로 간다. 보낼 때 다시 재지 않는다.
        assert_eq!(
            rig.lines("fq-npm-args"),
            [format!(
                "install -g --prefix {} --before=2026-12-15T03:04:05Z --replace-registry-host=never -- demo-pkg@1.0.1",
                prefix.display()
            )]
        );
        // 비공개 이름 패턴에 걸리는 꾸러미는 묻지도 올리지도 않는다.
        rig.edit(|c| c.security.private_name_patterns = vec!["demo-".into()]);
        let got = run_parts(
            &rig,
            one(None, "demo-pkg"),
            &|_| (),
            Ok(vec![old("1.0.2")]),
            0,
        );
        assert_eq!(
            (got.lines, got.asked),
            (
                vec!["demo-book demo-pkg: 올리지 않음 (읽는 곳이 깔린 것과 다름)".to_string()],
                0
            )
        );
        assert_eq!(rig.lines("fq-npm-args").len(), 1);
    }

    #[test]
    fn a_scope_that_the_home_npmrc_sends_elsewhere_is_not_asked() {
        let rig = Rig::new();
        rig.demo();
        // 깔린 꾸러미가 읽는 곳과 같은 `@demo/pkg`라, 비공개로 보지 않으면 묻고 올린다.
        let prefix = rig.npm_pkg("@demo/pkg", "1.0.0");
        rig.link(
            &prefix.join("lib/node_modules/@demo/pkg/cli"),
            "bin/demo-pkg",
        );
        std::fs::write(
            rig.edge().home.join(".npmrc"),
            "@demo:registry=https://example.invalid/\n",
        )
        .unwrap();
        rig.edit(|c| {
            let mut pkg = ItemConfig::new(ItemKind::Program, "demo-pkg");
            (pkg.device, pkg.source) = (Some("demo-book".into()), Some("npm:@demo/pkg".into()));
            c.items.push(pkg);
        });
        let got = run_parts(
            &rig,
            one(None, "demo-pkg"),
            &|_| (),
            Ok(vec![old("1.0.1")]),
            0,
        );
        assert_eq!(
            (got.lines, got.asked),
            (
                vec!["demo-book demo-pkg: 올리지 않음 (읽는 곳이 깔린 것과 다름)".to_string()],
                0
            )
        );
        assert!(rig.lines("fq-npm-args").is_empty());
    }

    #[test]
    fn dates_are_asked_anew_on_every_call_and_once_per_source() {
        let mut server = mockito::Server::new();
        let body = r#"[{"tag_name":"v2.1.98","published_at":"2026-12-13T00:00:00Z","prerelease":false,"draft":false}]"#;
        let releases = server
            .mock("GET", "/repos/anthropics/claude-code/releases?per_page=30")
            .with_body(body)
            .expect(2)
            .create();
        let rig = Rig::new();
        rig.demo_at(&server.url());
        let homes = [
            rig.remote("demo-mini-alias"),
            rig.remote("demo-server-alias"),
        ];
        for round in 0..2 {
            rig.again("2.1.97");
            homes.iter().for_each(|home| home.again("2.1.97"));
            // 세 장비의 claude가 같은 곳을 읽는다: 한 부름에 요청은 한 번이다.
            let got = run_real(&rig, allowed(None));
            assert_eq!(
                got.lines[..3],
                [
                    "demo-book claude: 2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)",
                    "demo-mini claude: 2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)",
                    "demo-server claude: 2.1.97 → 2.1.98 올림 (취약점 조회를 읽지 못해 악성 여부는 확인하지 못함)"
                ],
                "{round}"
            );
        }
        // 두 부름에 꼭 두 번이다: 부름 사이에 남긴 것이 없고 캐시에서 읽지 않았다. 캐시 폴더에 적은 것도 없다.
        releases.assert();
        assert_eq!(files_under(&rig.data_dir().join("cache")), 0);
    }

    #[test]
    fn dates_that_cannot_be_read_block_the_item() {
        let rig = Rig::new();
        rig.demo(); // 조회 주소는 닫힌 포트다
        rig.claude("2.1.97");
        assert_eq!(
            run_real(&rig, one(None, "claude")).lines,
            ["demo-book claude: 하지 못함 (나온 날을 읽지 못함)"]
        );
        let got = run_parts(
            &rig,
            one(None, "claude"),
            &|_| (),
            Err(DatesProblem::Limited),
            0,
        );
        assert_eq!(
            got.lines,
            ["demo-book claude: 하지 못함 (나온 날을 읽지 못함: 요청 한도가 참)"]
        );
        assert!(!got.finished.sent && got.loads == 1 && installs(&rig) == 0);
    }

    #[test]
    fn a_changed_config_before_sending_skips_the_item() {
        fn off(rig: &Rig) {
            rig.edit(|c| item_mut(c, "demo-book", "claude").update = None)
        }
        fn source(rig: &Rig) {
            rig.edit(|c| item_mut(c, "demo-book", "claude").source = Some("npm:demo".into()))
        }
        fn gone(rig: &Rig) {
            rig.edit(|c| {
                let at = item_at(c, "demo-book", "claude");
                c.items.remove(at);
            })
        }
        type Case = (fn() -> Request, fn(&Rig), &'static str);
        let cases: [Case; 5] = [
            (
                || allowed(Some("demo-book")),
                off,
                "올리지 않음 (설정이 바뀜)",
            ),
            (
                || Request::screen("demo-book".into(), ItemKind::Program, "claude".into()),
                off,
                "올리지 않음 (설정이 바뀜)",
            ),
            (|| one(None, "claude"), off, "2.1.97 → 2.1.98 올림"), // 직접 시킨 꼴은 의견을 보지 않는다
            (|| one(None, "claude"), source, "올리지 않음 (설정이 바뀜)"),
            (|| one(None, "claude"), gone, "올리지 않음 (설정이 바뀜)"),
        ];
        for (at, (req, change, want)) in cases.into_iter().enumerate() {
            let rig = book();
            let got = run_hooked(&rig, req(), &|n| {
                if n == 2 {
                    change(&rig)
                }
            });
            assert_eq!(got.lines, [format!("demo-book claude: {want}")], "{at}");
            let went = want.ends_with("올림");
            assert_eq!(
                (got.finished.sent, installs(&rig), got.loads),
                (went, usize::from(went), 2),
                "{at}"
            );
        }
    }

    #[test]
    fn a_config_that_cannot_be_read_again_blocks_the_item_and_sends_nothing() {
        fn broken(rig: &Rig) {
            std::fs::write(rig.cfg_path(), "[[devices").unwrap()
        }
        fn missing(rig: &Rig) {
            std::fs::remove_file(rig.cfg_path()).unwrap()
        }
        let changes: [fn(&Rig); 3] = [broken, missing, Rig::marker_dir];
        for (at, change) in changes.into_iter().enumerate() {
            let rig = book();
            let got = run_hooked(&rig, one(None, "claude"), &|n| {
                if n == 2 {
                    change(&rig)
                }
            });
            // 까닭은 이 낱말뿐이다(읽기 오류의 글을 붙이지 않는다). 안쪽 오류가 아니라 줄이다. 없어진 파일을 빈 설정으로 읽으면 `설정이 바뀜`이 되어 틀린다.
            assert_eq!(
                got.lines,
                ["demo-book claude: 하지 못함 (설정을 다시 읽지 못함)"],
                "{at}"
            );
            assert!(
                !got.finished.sent
                    && got.finished.error.is_none()
                    && installs(&rig) == 0
                    && rig.files().is_empty(),
                "{at}"
            );
        }
    }

    #[test]
    fn a_removed_marker_is_a_changed_config() {
        let rig = book();
        // 표시 파일이 없어진 것은 읽지 못한 것이 아니라 이 장비가 없음으로 바뀐 것이다.
        let got = run_hooked(&rig, one(Some("demo-book"), "claude"), &|n| {
            if n == 2 {
                rig.mark(None)
            }
        });
        assert_eq!(got.lines, ["demo-book claude: 올리지 않음 (설정이 바뀜)"]);
        assert_eq!(installs(&rig), 0);
    }

    #[test]
    fn a_company_twin_added_after_the_read_is_a_changed_config() {
        let rig = Rig::new();
        rig.demo();
        let remote = rig.remote("demo-mini-alias");
        remote.claude("2.1.97");
        let twin = |c: &mut Config| {
            c.devices.push(DeviceEntry {
                name: "demo-corp2".into(),
                kind: DeviceKind::Server,
                scope: Scope::Company,
                ssh: Some("demo-mini-alias".into()),
            })
        };
        let got = run_hooked(&rig, one(Some("demo-mini"), "claude"), &|n| {
            if n == 2 {
                rig.edit(twin)
            }
        });
        assert_eq!(got.lines, ["demo-mini claude: 올리지 않음 (설정이 바뀜)"]);
        // ssh는 읽기 한 번뿐이고 그 장비에서 올리는 명령은 돌지 않았다.
        assert_eq!(
            (rig.ssh_calls().len(), installs(&remote), got.finished.sent),
            (1, 0, false)
        );
    }

    #[test]
    fn an_item_that_only_moved_is_still_sent() {
        let rig = book();
        let first = |c: &mut Config| {
            let mut item = ItemConfig::new(ItemKind::Program, "demo-first");
            item.device = Some("demo-book".into());
            c.items.insert(0, item);
        };
        let got = run_hooked(&rig, one(None, "claude"), &|n| {
            if n == 2 {
                rig.edit(first)
            }
        });
        assert_eq!(got.lines, ["demo-book claude: 2.1.97 → 2.1.98 올림"]);
    }

    #[test]
    fn the_next_device_reads_again_at_its_turn() {
        let rig = book();
        let (mini, server) = (
            rig.remote("demo-mini-alias"),
            rig.remote("demo-server-alias"),
        );
        mini.claude("2.1.97");
        server.claude("2.1.97");
        let good = std::fs::read(rig.cfg_path()).unwrap();
        let got = run_hooked(&rig, allowed(None), &|n| match n {
            2 => std::fs::write(rig.cfg_path(), "[[devices").unwrap(), // demo-book의 차례 앞에서 깨진다
            3 => std::fs::write(rig.cfg_path(), &good).unwrap(), // demo-mini의 차례 앞에서 돌아온다
            4 => rig.edit(|c| item_mut(c, "demo-server", "claude").update = None), // demo-server의 차례 앞에서 의견이 꺼진다
            _ => {}
        });
        assert_eq!(
            got.lines[..3],
            [
                "demo-book claude: 하지 못함 (설정을 다시 읽지 못함)",
                "demo-mini claude: 2.1.97 → 2.1.98 올림",
                "demo-server claude: 올리지 않음 (설정이 바뀜)"
            ]
        );
        assert_eq!(
            (
                got.loads,
                got.finished.sent,
                installs(&rig),
                installs(&mini),
                installs(&server)
            ),
            (4, true, 0, 1, 0)
        );
    }

    #[test]
    fn a_failed_upgrade_carries_the_trimmed_line_only_on_a_terminal() {
        for (tty, want) in [
            (false, "demo-book claude: 실패 (종료 코드 7)"),
            (
                true,
                "demo-book claude: 실패 (종료 코드 7: demo error line)",
            ),
        ] {
            let rig = book();
            rig.knob("fq-fail");
            let got = run(
                &rig,
                Request {
                    tty,
                    ..one(None, "claude")
                },
            );
            assert_eq!(got.lines, [want]);
            assert!(got.finished.sent && got.finished.error.is_none());
            // 올림의 줄에는 터미널이어도 프로그램의 글이 붙지 않는다.
            rig.release("fq-fail");
            rig.knob("fq-chatty");
            assert_eq!(
                run(
                    &rig,
                    Request {
                        tty,
                        ..one(None, "claude")
                    }
                )
                .lines,
                ["demo-book claude: 2.1.97 → 2.1.98 올림"]
            );
        }
    }

    #[test]
    fn an_older_version_after_the_upgrade_is_a_failure() {
        // 종료 코드는 0인데 버전이 그대로다 / 올린 뒤 --version이 아무것도 찍지 않는다
        for (knob, want) in [
            (
                "fq-noop",
                "demo-book claude: 실패 (올린 뒤 버전이 2.1.97입니다)",
            ),
            (
                "fq-break",
                "demo-book claude: 실패 (올린 뒤 버전을 읽지 못했습니다)",
            ),
        ] {
            let rig = book();
            rig.knob(knob);
            assert_eq!(run(&rig, one(None, "claude")).lines, [want], "{knob}");
        }
    }

    #[test]
    fn every_answer_has_its_verdict() {
        let ran = |code: Option<u16>, after: &str| ItemAnswer::Ran {
            code,
            after: after.as_bytes().to_vec(),
            output: b"demo".to_vec(),
        };
        let done = || What::Done {
            from: "2.1.97".into(),
            to: "2.1.98".into(),
        };
        let failed = |why: Failure| What::Failed {
            why,
            said: Some("demo".into()),
        };
        let cases = [
            (ran(Some(0), "2.1.98 (Claude Code)"), done()),
            (ran(Some(0), "2.1.99"), done()), // 찍은 버전 이상이면 성공이고 줄에는 찍은 버전을 적는다
            (
                ran(Some(0), "2.1.9 (Claude Code)"),
                failed(Failure::After("2.1.9".into())),
            ),
            (ran(Some(0), "2.1"), failed(Failure::After("2.1".into()))),
            (ran(Some(0), ""), failed(Failure::NoAfter)),
            (ran(Some(0), "no digits"), failed(Failure::NoAfter)),
            (ran(Some(7), "2.1.98"), failed(Failure::Code(7))), // 종료 코드가 0이 아니면 버전이 올라가 있어도 실패다
            (ran(None, "2.1.98"), failed(Failure::Timeout)),
            (ItemAnswer::Bad, What::Blocked(Blocked::BadValue)),
            (
                ItemAnswer::Changed,
                What::Blocked(Blocked::ChangedAfterRead),
            ),
            (ItemAnswer::NoNpm, What::Blocked(Blocked::NoNpm)),
            (ItemAnswer::NoLog, What::Blocked(Blocked::NoLog)),
            (ItemAnswer::Late, What::Blocked(Blocked::Late)),
            (ItemAnswer::Missing, What::Unknown), // 프로그램의 글은 실패에만 붙는다
        ];
        for (answer, want) in cases {
            assert_eq!(
                verdict(
                    "2.1.97",
                    Exact3::parse("2.1.98").unwrap(),
                    &answer,
                    Some("demo".into())
                ),
                want,
                "{answer:?}"
            );
        }
    }

    #[test]
    fn two_items_on_one_file_upgrade_once() {
        let rig = book();
        rig.edit(|c| {
            let mut two = ItemConfig::new(ItemKind::Program, "claude-two");
            (two.device, two.command) = (Some("demo-book".into()), Some("claude".into()));
            (two.source, two.update) = (
                Some("github:anthropics/claude-code".into()),
                Some("allow".into()),
            );
            c.items.push(two);
        });
        let got = run(&rig, allowed(Some("demo-book")));
        // 첫 줄이 올린 뒤 둘째 줄은 실제 경로가 달라져 있다. 다시 올리지도, 낮은 버전을 다시 깔지도 않는다.
        assert_eq!(
            got.lines,
            [
                "demo-book claude: 2.1.97 → 2.1.98 올림",
                "demo-book claude-two: 하지 못함 (읽은 뒤에 바뀜)"
            ]
        );
        assert_eq!((installs(&rig), rig.log().len()), (1, 2));
    }

    #[test]
    fn device_stops_become_lines() {
        let names = ["claude".to_string(), "gh".to_string()];
        let printed = |stop: DeviceStop| {
            stop_lines("demo-mini", &names, &stop)
                .iter()
                .map(Line::printed)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            printed(DeviceStop::Unreachable(DeviceReason::Refused)),
            ["demo-mini: 닿지 못했습니다 (연결을 받지 않음)"]
        );
        assert_eq!(
            printed(DeviceStop::Unread(DeviceReason::NoAnswer)),
            ["demo-mini: 읽지 못했습니다 (답을 끝까지 받지 못함)"]
        );
        assert_eq!(
            printed(DeviceStop::Busy),
            ["demo-mini: 다른 올리기가 돌고 있습니다"]
        );
        // 장비 줄이 아닌 멈춤은 항목마다 한 줄이다.
        for (stop, why) in [
            (DeviceStop::NoPerl, "perl이 없음"),
            (DeviceStop::NoPath, "PATH를 읽지 못함"),
            (DeviceStop::NoState, "기록을 쓸 수 없음"),
            (DeviceStop::NoLock, "잠금이 듣지 않음"),
        ] {
            assert_eq!(
                printed(stop),
                [
                    format!("demo-mini claude: 하지 못함 ({why})"),
                    format!("demo-mini gh: 하지 못함 ({why})")
                ]
            );
        }
    }

    #[test]
    fn a_device_stop_puts_one_line_per_sent_item_in_order() {
        let rig = book();
        rig.npm_pkg("demo-pkg", "1.0.0");
        rig.edit(|c| {
            let mut pkg = ItemConfig::new(ItemKind::Program, "demo-pkg");
            (pkg.device, pkg.source) = (Some("demo-book".into()), Some("npm:demo-pkg".into()));
            pkg.update = Some("allow".into());
            c.items.push(pkg);
        });
        // 상태 폴더 자리에 보통 파일이 있으면 그 장비는 기록을 쓸 수 없어 아무것도 올리지 않는다.
        rig.mkdir(".local/state");
        std::fs::write(rig.edge().home.join(".local/state/system-ops"), "").unwrap();
        let got = run_parts(
            &rig,
            allowed(Some("demo-book")),
            &|_| (),
            Ok(vec![old("2.1.98")]),
            0,
        );
        assert_eq!(
            got.lines,
            [
                "demo-book claude: 하지 못함 (기록을 쓸 수 없음)",
                "demo-book demo-pkg: 하지 못함 (기록을 쓸 수 없음)"
            ]
        );
        assert!(got.finished.sent && got.finished.error.is_none());
        assert_eq!(installs(&rig), 0);
        assert!(rig.lines("fq-npm-args").is_empty());
    }

    #[test]
    fn an_inner_error_comes_back_with_the_lines_and_whether_anything_was_sent() {
        let rig = book();
        rig.remote("demo-mini-alias").claude("2.1.97");
        // 첫 장비에서 나면 줄도 없고 보낸 것도 없다(부르는 쪽의 종료 코드 1).
        let got = run_parts(&rig, allowed(None), &|_| (), Ok(vec![old("2.1.98")]), 1);
        assert!(got.lines.is_empty() && !got.finished.sent && installs(&rig) == 0);
        assert_eq!(
            got.finished
                .error
                .as_ref()
                .map(|e| e.to_string())
                .as_deref(),
            Some("demo nonce error")
        );
        // 둘째 장비에서 나면 그때까지의 줄과 보냈음이 함께 온다(종료 코드 3).
        let got = run_parts(&rig, allowed(None), &|_| (), Ok(vec![old("2.1.98")]), 2);
        assert_eq!(got.lines, ["demo-book claude: 2.1.97 → 2.1.98 올림"]);
        assert!(got.finished.sent && got.finished.error.is_some());
    }

    #[test]
    fn the_update_module_prints_nothing_and_takes_no_signal() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files: Vec<_> = std::fs::read_dir(root.join("update"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap() != "testing.rs")
            .collect();
        files.push(root.join("reach/update.rs"));
        assert!(files.len() >= 9, "{files:?}");
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            let own = text.split("mod tests {").next().unwrap();
            // 찍지 않는다. 신호 처리기를 두지 않는다. 터미널인지와 환경을 스스로 읽지 않는다(값으로 받는다).
            for word in [
                "println!",
                "eprintln!",
                "print!(",
                "eprint!(",
                "dbg!(",
                "io::stdout",
                "io::stderr",
                "signal",
                "ctrlc",
                "is_terminal",
                "IsTerminal",
                "env::var",
            ] {
                assert!(!own.contains(word), "{word}: {}", file.display());
            }
        }
    }

    #[test]
    fn offline_is_the_flag_or_the_variable_being_1() {
        let var = |value: &'static str| {
            move |key: &str| (key == "SYSTEM_OPS_OFFLINE").then(|| std::ffi::OsString::from(value))
        };
        assert!(offline_from(true, |_| None) && offline_from(false, var("1")));
        for value in ["0", "", "true", "1 ", "yes"] {
            assert!(!offline_from(false, var(value)), "{value:?}");
        }
        assert!(!offline_from(false, |_| None));
    }

    // src 아래 모든 .rs의 `mod tests {` 앞에서 needle이 든 줄을 (src에서 본 길, 줄)로 돌려준다.
    // 규칙은 src/manage.rs의 own_texts와 같다: 시험만 쓰는 파일(src/testutil.rs와 이름이 testing.rs인 것)은 뺀다.
    fn own_lines(needle: &str) -> Vec<(String, String)> {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut folders = vec![src.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs")
                    || path.file_name().is_some_and(|name| name == "testing.rs")
                {
                    continue;
                }
                let shown = path
                    .strip_prefix(&src)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if shown == "testutil.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for line in text
                    .lines()
                    .take_while(|line| !line.contains("mod tests {"))
                {
                    if line.contains(needle) {
                        found.push((shown.clone(), line.to_string()));
                    }
                }
            }
        }
        found.sort();
        found
    }

    // 주석이 아닌 줄에서 따옴표 밖에 온전한 낱말 update가 있는지 본다(update_log 같은 이름과 따옴표 안의 글은 아니다).
    fn names_update(line: &str) -> bool {
        if line.trim_start().starts_with("//") {
            return false;
        }
        let bytes = line.as_bytes();
        let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        let mut quoted = false;
        for at in 0..bytes.len() {
            if bytes[at] == b'"' {
                quoted = !quoted;
            }
            if !quoted
                && bytes[at..].starts_with(b"update")
                && (at == 0 || !word(bytes[at - 1]))
                && bytes.get(at + 6).is_none_or(|b| !word(*b))
            {
                return true;
            }
        }
        false
    }

    // 점검의 길은 올리는 길의 이름을 부르지 않는다. 이름마다 잡히는 줄이 있어 빈 목록에 속지 않는다.
    // 올리는 길의 이름은 허락한 다섯 파일에만 있다: 올리는 명령의 세 파일(main.rs, reach/update.rs, update/mod.rs), 화면 서버의
    // 올리는 길(ui/update.rs), 그리고 agent/wake.rs다. agent/wake.rs는 깨울지를 정하려고 update::start로 보내지 않는 고르기
    // (--dry-run)만 하고 아무것도 올리지 않는다. 점검(check.rs)과 프로그램 규칙(rules/program.rs)이 update에서
    // 가져오는 것은 정해 둔 모듈(올릴 수 있는지와 기록 풀이, 이름 바꿔 적기와 버전)뿐이다. 화면 서버의 점검 처리기가 있는
    // ui/api.rs가 올리는 길을 가리키는 것은 길을 붙이는 줄(super::update::routes()) 하나뿐이다. 이 세 파일에서 주석이 아니고
    // 따옴표 밖에 온전한 낱말 update가 있는 줄은 모두 정해 둔 글을 담아야 하므로, 묶어 가져오기나 다른 이름으로
    // 가져오기도 걸린다.
    #[test]
    fn the_check_never_reaches_the_update_code() {
        let allowed = [
            "main.rs",
            "reach/update.rs",
            "ui/update.rs",
            "update/mod.rs",
            "agent/wake.rs",
        ];
        for needle in [
            "update::start",
            "Started<",
            "build_update_script",
            "send_update",
            "UpItem",
        ] {
            let found = own_lines(needle);
            assert!(!found.is_empty(), "{needle}");
            assert!(
                found
                    .iter()
                    .all(|(path, _)| allowed.contains(&path.as_str())),
                "{needle}: {found:?}"
            );
        }
        let tables: [(&str, &[&str]); 3] = [
            ("check.rs", &["update::able::", "update::log::"]),
            ("rules/program.rs", &["update::line::", "update::version::"]),
            ("ui/api.rs", &["super::update::routes()"]),
        ];
        for (file, modules) in tables {
            let found: Vec<(String, String)> = own_lines("update")
                .into_iter()
                .filter(|(path, line)| path == file && names_update(line))
                .collect();
            assert!(!found.is_empty(), "{file}");
            for (_, line) in &found {
                assert!(
                    modules.iter().any(|module| line.contains(module)),
                    "{file}: {line}"
                );
            }
        }
    }

    #[test]
    fn an_inner_error_keeps_the_lines_and_ends_with_3_after_sending_or_1_before() {
        let done = Line {
            device: "demo-book".into(),
            name: Some("claude".into()),
            what: What::Done {
                from: "2.1.97".into(),
                to: "2.1.98".into(),
            },
            note: Note::default(),
        };
        let f =
            |lines: Vec<Line>, sent: bool, error: bool, none_allowed: bool, notify_only: usize| {
                Finished {
                    lines,
                    notify_only,
                    none_allowed,
                    sent,
                    error: error.then(|| anyhow::anyhow!("demo")),
                }
            };
        assert_eq!(
            outcome(&f(vec![done], true, true, false, 0), false),
            (
                vec!["demo-book claude: 2.1.97 → 2.1.98 올림".to_string()],
                Some("오류: demo".to_string()),
                3
            )
        );
        assert_eq!(
            outcome(&f(vec![], false, true, false, 0), true),
            (vec![], Some("오류: demo".to_string()), 1)
        );
        assert_eq!(
            outcome(&f(vec![], false, false, true, 2), false),
            (
                vec![
                    NONE_ALLOWED.to_string(),
                    "의견이 알리기만인 프로그램 2개는 올리지 않았습니다".to_string()
                ],
                None,
                0
            )
        );
    }

    #[test]
    fn no_dead_code_allowance_is_left() {
        // 이 계획 앞부터 있던 src/model.rs의 하나만 남는다
        assert_eq!(
            own_lines("allow(dead_code)")
                .iter()
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>(),
            ["model.rs"]
        );
    }

    #[test]
    fn offline_is_read_in_one_place() {
        let found = own_lines("\"SYSTEM_OPS_OFFLINE\"");
        assert_eq!(
            found
                .iter()
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>(),
            ["update/mod.rs"],
            "{found:?}"
        );
    }

    // 회사 서버에 닿는 장비의 가름(결정 25)은 opinion.rs 한 곳에 적는다. 별칭을 견주는 함수는 그 파일 안에서만 부르고,
    // 점검의 두 곳(check.rs, config.rs)과 올리기의 거절(update/target.rs)은 그 가름을 부른다.
    // 시험 밖의 주석에 두 이름을 괄호와 함께 적으면 그 파일도 잡힌다.
    // 두 이름 없이 회사 서버인지를 따로 견주는 곳이 생기지 않게, 장비가 회사 서버인지 묻는 이름을 적은 파일도 정의(config.rs),
    // 그 가름(opinion.rs), 올리기의 거절(update/target.rs)의 셋으로 붙잡는다.
    // 화면의 장비 모양(ui/devices.rs)은 같은 별칭의 회사 서버를 opinion.rs의 함수에 물어 받는다.
    #[test]
    fn landing_on_a_company_server_is_decided_in_one_place() {
        let paths = |needle: &str| -> Vec<String> {
            let mut paths: Vec<String> = own_lines(needle)
                .into_iter()
                .map(|(path, _)| path)
                .collect();
            paths.dedup();
            paths
        };
        assert_eq!(paths("same_alias_devices("), ["opinion.rs"]);
        assert_eq!(
            paths("lands_on_company_server("),
            ["check.rs", "config.rs", "opinion.rs", "update/target.rs"]
        );
        assert_eq!(
            paths("is_company_server"),
            ["config.rs", "opinion.rs", "update/target.rs"]
        );
        assert_eq!(
            paths("company_servers_on_alias("),
            ["opinion.rs", "ui/devices.rs"]
        );
    }

    // 올리기 전의 읽기는 올리기의 기록을 묻지 않는다. 그 읽기는 진짜 글을 진짜 셸로 보내므로 받은 DeviceAsks를 가로챌 가짜가 없다.
    // 그래서 글로 붙잡는다: update/ 아래의 제품 코드에서 그 칸의 이름이 낱말로 든 줄은 모두 거짓을 넣는 한 줄이다(줄여 쓰기나
    // 뒤에 바꿔 넣기도 걸린다). 다른 이름의 일부(interpret_uplog)와 모듈 길(reach::uplog::)은 그 칸이 아니라 뺀다.
    // 그 묶음을 짓는 줄은 점검, 묶음의 정의, 올리는 명령의 세 파일에만 있어 다른 곳의 도움 함수가 대신 지어 주지 않는다.
    #[test]
    fn the_read_before_an_update_does_not_ask_the_log() {
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        let holds_field = |line: &str| {
            line.match_indices("uplog").any(|(at, _)| {
                let rest = &line[at + "uplog".len()..];
                !word(line[..at].chars().next_back())
                    && !word(rest.chars().next())
                    && !rest.starts_with("::")
            })
        };
        let found: Vec<(String, String)> = own_lines("uplog")
            .into_iter()
            .filter(|(path, line)| path.starts_with("update/") && holds_field(line))
            .collect();
        assert!(
            !found.is_empty(),
            "update/ 아래에서 그 칸을 짓는 줄을 찾지 못했다"
        );
        for (path, line) in &found {
            assert_eq!(line.trim(), "uplog: false,", "{path}");
        }
        let mut builders: Vec<String> = own_lines("DeviceAsks {")
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        builders.dedup();
        assert_eq!(builders, ["check.rs", "reach/mod.rs", "update/mod.rs"]);
    }

    #[test]
    fn load_telling_tells_a_missing_file_and_an_unreadable_marker() {
        let rig = Rig::new();
        let told = |rig: &Rig| {
            rig.load().map(|l| {
                (
                    l.file_missing,
                    l.marker_unreadable,
                    l.cfg.this_device().map(|d| d.name.clone()),
                )
            })
        };
        assert_eq!(told(&rig).unwrap(), (true, false, None)); // 파일이 없다: 빈 설정
        rig.demo();
        assert_eq!(
            told(&rig).unwrap(),
            (false, false, Some("demo-book".to_string()))
        );
        rig.mark(None); // 표시 파일이 없는 것은 읽지 못한 것이 아니다
        assert_eq!(told(&rig).unwrap(), (false, false, None));
        rig.marker_dir();
        assert_eq!(told(&rig).unwrap(), (false, true, None));
        std::fs::write(rig.cfg_path(), "[[devices").unwrap(); // 읽고 검사한다: 깨진 글은 오류다
        assert!(told(&rig).is_err());
    }

    #[test]
    fn an_attempt_is_written_before_the_send() {
        let rig = book();
        rig.knob("fq-hold");
        let (seen, got) = std::thread::scope(|s| {
            let going = s.spawn(|| run(&rig, book_only()));
            // 가짜 프로그램이 올리는 꼴로 불려 막혀 있는 동안의 기록을 본다(단언은 막은 것을 푼 뒤에 한다).
            rig.wait_for("fq-started");
            let seen = (attempts::read(&rig.data_dir()).ok(), record(&rig));
            rig.release("fq-hold");
            (seen, going.join().unwrap())
        });
        // 그 항목이 끝의 낱말 없이 있다.
        assert_eq!(
            (
                seen.0,
                seen.1.is_some_and(|text| !text.contains("\"end\"")),
                got.lines
            ),
            (
                Some(vec![attempt(now(), None)]),
                true,
                vec![UP_LINE.to_string()]
            )
        );
    }

    #[test]
    fn a_done_item_removes_its_attempt() {
        let rig = book();
        let other = Attempt {
            device: "demo-mini".into(),
            ..attempt(now(), Some(End::Failed))
        };
        // 다른 장비의 쉬는 기록은 건드리지 않는다.
        seed(&rig, std::slice::from_ref(&other));
        assert_eq!(
            (run(&rig, book_only()).lines, kept(&rig)),
            (vec![UP_LINE.to_string()], vec![other])
        );
        // 기록이 없던 설치: 썼다가 지워 빈 목록의 파일이 남는다.
        let rig = book();
        assert_eq!(
            (
                run(&rig, book_only()).lines,
                kept(&rig).len(),
                record(&rig).is_some()
            ),
            (vec![UP_LINE.to_string()], 0, true)
        );
    }

    #[test]
    fn each_other_end_writes_its_word() {
        let (done, failed) = (
            What::Done {
                from: "2.1.97".into(),
                to: "2.1.98".into(),
            },
            What::Failed {
                why: Failure::Code(7),
                said: None,
            },
        );
        // 순수한 표: 장비 줄이 있으면 보낸 항목 모두 device, 올림은 None(지운다), 줄이 없으면 unknown
        assert_eq!(
            [
                end_after(None, Some(&done)),
                end_after(None, Some(&failed)),
                end_after(None, Some(&What::Unknown)),
                end_after(None, Some(&What::Blocked(Blocked::NoLog))),
                end_after(None, None),
                end_after(Some(&What::Busy), None),
                end_after(Some(&What::Unread(DeviceReason::NoAnswer)), Some(&done))
            ],
            [
                None,
                Some(End::Failed),
                Some(End::Unknown),
                Some(End::Blocked),
                Some(End::Unknown),
                Some(End::Device),
                Some(End::Device)
            ]
        );
        let ends = |rig: &Rig| {
            kept(rig)
                .iter()
                .map(|a| (a.device.clone(), a.end, a.started == now()))
                .collect::<Vec<_>>()
        };
        // 실패
        let rig = book();
        rig.knob("fq-fail");
        assert_eq!(
            (run(&rig, book_only()).lines, ends(&rig)),
            (
                vec![FAIL_LINE.to_string()],
                vec![("demo-book".to_string(), Some(End::Failed), true)]
            )
        );
        // 보낸 뒤의 하지 못함(장비가 제 기록을 쓸 수 없음)
        let rig = book();
        rig.mkdir(".local/state");
        std::fs::write(rig.edge().home.join(".local/state/system-ops"), "").unwrap();
        assert_eq!(
            (run(&rig, book_only()).lines, ends(&rig)),
            (
                vec!["demo-book claude: 하지 못함 (기록을 쓸 수 없음)".to_string()],
                vec![("demo-book".to_string(), Some(End::Blocked), true)]
            )
        );
        // 장비 줄: 읽은 뒤 보내기 직전에 닿지 못하게 된다.
        let rig = book();
        let mini = rig.remote("demo-mini-alias");
        mini.claude("2.1.97");
        let got = run_hooked(&rig, allowed(Some("demo-mini")), &|n| {
            if n == 2 {
                mini.knob("fq-ssh-down")
            }
        });
        assert_eq!(
            (got.lines, ends(&rig)),
            (
                vec!["demo-mini: 닿지 못했습니다 (연결을 받지 않음)".to_string()],
                vec![("demo-mini".to_string(), Some(End::Device), true)]
            )
        );
    }

    #[test]
    fn an_item_rests_inside_72_hours_and_goes_again_after() {
        let rig = book();
        rig.knob("fq-fail");
        assert_eq!(run(&rig, book_only()).lines, [FAIL_LINE]);
        // 다음에는 될 것이어도 쉰다. 시작한 바로 그때부터 72시간이 차기 전까지다.
        rig.release("fq-fail");
        for (hours, minutes) in [(0, 0), (1, 0), (71, 59)] {
            assert_eq!(
                (
                    later(&rig, book_only(), hours, minutes).lines,
                    installs(&rig)
                ),
                (vec![REST_LINE.to_string()], 1),
                "{hours}:{minutes}"
            );
        }
        // 꼭 72시간 뒤에는 다시 고른다.
        assert_eq!(
            (later(&rig, book_only(), 72, 0).lines, kept(&rig).len()),
            (vec![UP_LINE.to_string()], 0)
        );
    }

    #[test]
    fn an_attempt_dated_in_the_future_does_not_rest() {
        let rig = book();
        // 시계가 틀렸던 기록: 시작한 때가 지금보다 뒤다.
        seed(
            &rig,
            &[attempt(
                now() + chrono::Duration::seconds(1),
                Some(End::Failed),
            )],
        );
        assert_eq!(run(&rig, book_only()).lines, [UP_LINE]);
        // 순수한 경계: started <= now < started + 72시간, 장비와 이름, 예외 여부가 모두 같을 때만
        let list = [attempt(now(), None)];
        let rests = |secs: i64, device: &str, name: &str| {
            attempts::resting(
                &list,
                device,
                name,
                false,
                now() + chrono::Duration::seconds(secs),
            )
            .is_some()
        };
        assert_eq!(
            [
                rests(-1, "demo-book", "claude"),
                rests(0, "demo-book", "claude"),
                rests(72 * 3600 - 1, "demo-book", "claude"),
                rests(72 * 3600, "demo-book", "claude"),
                rests(0, "demo-mini", "claude"),
                rests(0, "demo-book", "gh")
            ],
            [false, true, true, false, false, false]
        );
    }

    #[test]
    fn the_rest_line_exits_0_and_sends_nothing() {
        let hint = "demo-book claude: 올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼. 지금 하려면 system-ops update program claude --device demo-book)";
        for (tty, line) in [(false, REST_LINE), (true, hint)] {
            let rig = book();
            // 끝의 낱말이 없는(끊긴) 기록도 쉬게 한다.
            seed(&rig, &[attempt(now() - chrono::Duration::hours(1), None)]);
            let before = record(&rig);
            let got = run(&rig, Request::allowed(Some("demo-book".into()), tty, false));
            // 꼬리는 Request의 tty가 참일 때만 붙는다.
            assert_eq!(got.lines, [line], "{tty}");
            assert_eq!(
                (
                    outcome(&got.finished, false).2,
                    got.finished.sent,
                    got.finished.error.is_none(),
                    installs(&rig),
                    rig.log().len(),
                    got.loads,
                    record(&rig) == before
                ),
                (0, false, true, 0, 0, 1, true),
                "{tty}"
            );
        }
    }

    #[test]
    fn a_new_failure_after_the_rest_writes_a_new_start() {
        let rig = book();
        rig.knob("fq-fail");
        run(&rig, book_only());
        // 72시간 뒤 다시 골라 또 실패한다.
        assert_eq!(later(&rig, book_only(), 72, 0).lines, [FAIL_LINE]);
        // 하나뿐이고 시작한 때가 새로 쓰였다.
        assert_eq!(
            kept(&rig),
            [attempt(now() + attempts::REST, Some(End::Failed))]
        );
        rig.release("fq-fail");
        // 새 때부터 다시 72시간 쉰다.
        assert_eq!(later(&rig, book_only(), 143, 59).lines, [REST_LINE]);
    }

    #[test]
    fn an_unwritable_record_sends_nothing_and_exits_3() {
        let rig = book();
        rig.npm_pkg("demo-pkg", "1.0.0");
        rig.edit(|c| {
            let mut pkg = ItemConfig::new(ItemKind::Program, "demo-pkg");
            (pkg.device, pkg.source, pkg.update) = (
                Some("demo-book".into()),
                Some("npm:demo-pkg".into()),
                Some("allow".into()),
            );
            c.items.push(pkg);
        });
        // 잠금 파일의 자리에 폴더: 기록은 없는 것으로 읽히지만 쓸 수 없다.
        std::fs::create_dir_all(rig.data_dir().join(attempts::LOCK)).unwrap();
        let got = run(&rig, book_only());
        // 보낼 항목마다
        assert_eq!(
            got.lines,
            [
                "demo-book claude: 하지 못함 (이 설치의 기록을 쓸 수 없음)",
                "demo-book demo-pkg: 하지 못함 (이 설치의 기록을 쓸 수 없음)"
            ]
        );
        assert_eq!(
            (
                outcome(&got.finished, false).2,
                got.finished.sent,
                got.finished.error.is_none(),
                installs(&rig),
                rig.lines("fq-npm-args").len(),
                rig.log().len(),
                record(&rig)
            ),
            (3, false, true, 0, 0, 0, None)
        );
    }

    #[test]
    fn the_record_holds_only_the_items_that_are_sent() {
        // demo-book의 둘째 올려도 됨(demo-pkg)은 올릴 것이 없거나(깔린 2.1.98), 두 읽기 사이에 알리기만으로 바뀐다.
        // claude만 보내져 실패하고, 기록에는 claude 하나만 남는다.
        for changed in [false, true] {
            let rig = book();
            rig.knob("fq-fail");
            rig.npm_pkg("demo-pkg", if changed { "1.0.0" } else { "2.1.98" });
            rig.edit(|c| {
                let mut pkg = ItemConfig::new(ItemKind::Program, "demo-pkg");
                (pkg.device, pkg.source, pkg.update) = (
                    Some("demo-book".into()),
                    Some("npm:demo-pkg".into()),
                    Some("allow".into()),
                );
                c.items.push(pkg);
            });
            let got = run_hooked(&rig, book_only(), &|n| {
                if changed && n == 2 {
                    rig.edit(|c| item_mut(c, "demo-book", "demo-pkg").update = None);
                }
            });
            let second = if changed {
                "demo-book demo-pkg: 올리지 않음 (설정이 바뀜)"
            } else {
                "demo-book demo-pkg: 올리지 않음 (올릴 버전 없음)"
            };
            assert_eq!(got.lines, [FAIL_LINE, second], "{changed}");
            assert_eq!(
                (kept(&rig), rig.lines("fq-npm-args").len()),
                (vec![attempt(now(), Some(End::Failed))], 0),
                "{changed}"
            );
        }
    }

    #[test]
    fn a_version_with_a_tail_keeps_the_record_in_a_real_run() {
        // 장비가 꼬리가 붙은 버전을 답한다. 꼬리 없이 읽은 버전만 치우기에 쓰므로, 2.1.98로 가는 기록은 진짜 실행에도 남는다.
        let rig = Rig::new();
        rig.demo();
        rig.claude("2.1.98-rc.1");
        let list = [attempt(
            now() - chrono::Duration::hours(1),
            Some(End::Failed),
        )];
        seed(&rig, &list);
        let got = run(&rig, book_only());
        assert_eq!(
            (got.lines, got.finished.sent, kept(&rig)),
            (
                vec!["demo-book claude: 하지 못함 (깔린 버전과 견줄 수 없음)".to_string()],
                false,
                list.to_vec()
            )
        );
    }

    #[test]
    fn an_unreadable_record_updates_nothing() {
        for broken in ["{", r#"{"schema":2,"attempts":[]}"#] {
            for dry_run in [false, true] {
                let rig = book();
                std::fs::create_dir_all(rig.data_dir()).unwrap();
                std::fs::write(rig.data_dir().join(attempts::FILE), broken).unwrap();
                let got = run(
                    &rig,
                    Request {
                        dry_run,
                        ..book_only()
                    },
                );
                assert_eq!(
                    got.lines,
                    ["demo-book claude: 하지 못함 (이 설치의 기록을 읽을 수 없음)"],
                    "{broken} {dry_run}"
                );
                assert_eq!(
                    (
                        outcome(&got.finished, false).2,
                        got.finished.sent,
                        installs(&rig),
                        rig.log().len(),
                        got.loads,
                        record(&rig).as_deref()
                    ),
                    (3, false, 0, 0, 1, Some(broken)),
                    "{broken} {dry_run}"
                );
            }
        }
        // 기록의 자리에 폴더가 있어도 읽을 수 없음이다.
        let rig = book();
        std::fs::create_dir_all(rig.data_dir().join(attempts::FILE)).unwrap();
        assert_eq!(
            run(&rig, book_only()).lines,
            ["demo-book claude: 하지 못함 (이 설치의 기록을 읽을 수 없음)"]
        );
    }

    #[test]
    fn a_dry_run_reads_but_never_writes() {
        let rig = book();
        let dry = || Request {
            dry_run: true,
            ..book_only()
        };
        let planned = "demo-book claude: 2.1.97 → 2.1.98 올릴 것";
        // 기록이 없으면 파일도 잠금도 만들지 않는다.
        assert_eq!(
            (run(&rig, dry()).lines, files_under(&rig.data_dir())),
            (vec![planned.to_string()], 0)
        );
        let rests = attempt(now() - chrono::Duration::hours(1), Some(End::Failed));
        seed(
            &rig,
            &[
                rests.clone(),
                Attempt {
                    device: "demo-gone".into(),
                    ..attempt(now(), None)
                },
            ],
        );
        let before = record(&rig);
        // 쉼의 줄은 나오고, 치울 것(등록에 없는 장비의 기록)이 있어도 바이트가 그대로다.
        assert_eq!(
            (run(&rig, dry()).lines, record(&rig) == before),
            (vec![REST_LINE.to_string()], true)
        );
        // 거울: 진짜 실행은 같은 기록에서 치울 것을 치운다.
        assert_eq!(
            (run(&rig, book_only()).lines, kept(&rig)),
            (vec![REST_LINE.to_string()], vec![rests])
        );
        seed(
            &rig,
            &[Attempt {
                to: "2.1.97".into(),
                ..attempt(now(), Some(End::Failed))
            }],
        );
        let before = record(&rig);
        // 치운 것처럼 셈한다: 깔린 버전이 기록의 버전 이상이면 쉬지 않고, 파일은 그대로다.
        assert_eq!(
            (run(&rig, dry()).lines, record(&rig) == before),
            (vec![planned.to_string()], true)
        );
    }

    #[test]
    fn the_direct_form_ignores_the_record() {
        let rig = book();
        // 쉬는 기록이 있어도 직접 꼴은 올리고 기록은 그대로다(가59).
        seed(&rig, &[attempt(now(), Some(End::Failed))]);
        let before = record(&rig);
        assert_eq!(
            (run(&rig, one(None, "claude")).lines, record(&rig) == before),
            (vec![UP_LINE.to_string()], true)
        );
        for unwritable in [false, true] {
            // 깨진 기록도 쓸 수 없는 기록도 직접 꼴을 막지 않고, 데이터 폴더에 파일이 생기지 않는다.
            let rig = book();
            if unwritable {
                std::fs::create_dir_all(rig.data_dir().join(attempts::LOCK)).unwrap();
            } else {
                std::fs::create_dir_all(rig.data_dir()).unwrap();
                std::fs::write(rig.data_dir().join(attempts::FILE), "{").unwrap();
            }
            let files = files_under(&rig.data_dir());
            assert_eq!(
                (
                    run(&rig, one(None, "claude")).lines,
                    files_under(&rig.data_dir())
                ),
                (vec![UP_LINE.to_string()], files),
                "{unwritable}"
            );
        }
    }

    #[test]
    fn a_failed_second_write_leaves_the_lines_and_a_cut_attempt() {
        let rig = book();
        rig.knob("fq-hold");
        let (swapped, got) = std::thread::scope(|s| {
            let going = s.spawn(|| run(&rig, book_only()));
            // 첫 쓰기는 끝났고 가짜 프로그램이 막혀 있다. 그 사이 잠금 파일의 자리를 폴더로 바꾼다.
            rig.wait_for("fq-started");
            let lock = rig.data_dir().join(attempts::LOCK);
            let swapped = std::fs::remove_file(&lock).and_then(|()| std::fs::create_dir(&lock));
            rig.release("fq-hold");
            (swapped, going.join().unwrap())
        });
        swapped.unwrap();
        let list = kept(&rig);
        // 줄은 그대로다.
        assert_eq!(
            (got.lines, got.finished.sent, got.finished.error.is_none()),
            (vec![UP_LINE.to_string()], true, true)
        );
        // 지우지 못한 기록은 끊긴 것으로 읽힌다.
        assert_eq!(
            (list.len(), list[0].end, attempts::word(&list[0])),
            (1, None, "cut")
        );
    }

    const RELEASES: &str = r#"[{"tag_name":"v2.1.98","published_at":"2026-12-13T00:00:00Z","prerelease":false,"draft":false}]"#;

    // 나온 날의 물음을 받는 모의 답이다. login이 None이면 머리가 없는 물음만 받는다.
    fn dates_mock(
        server: &mut mockito::Server,
        login: Option<&str>,
        status: usize,
        times: usize,
    ) -> mockito::Mock {
        let login = login.map_or(mockito::Matcher::Missing, |t| {
            mockito::Matcher::Exact(format!("Bearer {t}"))
        });
        server
            .mock("GET", "/repos/anthropics/claude-code/releases?per_page=30")
            .match_header("authorization", login)
            .with_status(status)
            .with_body(RELEASES)
            .expect(times)
            .create()
    }

    // 토큰은 나온 날의 물음에 실리고, 거절되거나 파일을 쓰지 못해도 올리기의 줄은 토큰이 없을 때와 같다.
    #[test]
    fn token_goes_with_the_dates_question_and_never_stops_an_update() {
        // (토큰 파일의 권한. None이면 파일이 없음, 머리 있는 물음의 답, 머리 있는 횟수, 머리 없는 횟수)
        for (mode, status, signed_times, plain_times) in [
            (None, 200, 0, 1),
            (Some(0o600), 200, 1, 0),
            (Some(0o600), 401, 1, 1),
            (Some(0o644), 200, 0, 1),
        ] {
            let mut server = mockito::Server::new();
            let signed = dates_mock(&mut server, Some("demo-token-1"), status, signed_times);
            let plain = dates_mock(&mut server, None, 200, plain_times);
            let rig = Rig::new();
            rig.demo_at(&server.url());
            rig.claude("2.1.97");
            if let Some(mode) = mode {
                rig.put_token("demo-token-1\n", mode);
            }
            let _origin = crate::net::http::test_origin(&server.url());
            let got = run_real(&rig, one(None, "claude"));
            signed.assert();
            plain.assert();
            assert_eq!(got.lines, [UP_UNVERIFIED]);
            assert!(got.finished.error.is_none());
            assert_eq!(files_under(&rig.data_dir().join("cache")), 0);
        }
    }

    // 토큰 파일을 바꾸면 다음 올리기부터 새 토큰을 쓴다.
    #[test]
    fn token_file_is_read_again_on_every_update() {
        let mut server = mockito::Server::new();
        let first = dates_mock(&mut server, Some("demo-token-1"), 200, 1);
        let second = dates_mock(&mut server, Some("demo-token-2"), 200, 1);
        let rig = Rig::new();
        rig.demo_at(&server.url());
        rig.claude("2.1.97");
        rig.put_token("demo-token-1\n", 0o600);
        let _origin = crate::net::http::test_origin(&server.url());
        assert_eq!(run_real(&rig, one(None, "claude")).lines, [UP_UNVERIFIED]);
        rig.again("2.1.97");
        rig.put_token("demo-token-2\n", 0o600);
        assert_eq!(run_real(&rig, one(None, "claude")).lines, [UP_UNVERIFIED]);
        first.assert();
        second.assert();
    }

    // 로그인 없는 쪽의 요청 한도가 이미 찬 망에서 토큰을 놓은 뒤의 올리기다. 답의 나온 날은 닷새 전이라 3일 규칙을 지나 올린다.
    #[test]
    fn token_reads_the_dates_while_the_plain_limit_is_full() {
        let mut server = mockito::Server::new();
        let signed = dates_mock(&mut server, Some("demo-token-1"), 200, 1);
        let plain = dates_mock(&mut server, None, 200, 0);
        let rig = Rig::new();
        rig.demo_at(&server.url());
        rig.claude("2.1.97");
        rig.put_token("demo-token-1\n", 0o600);
        let cache = Cache::new(rig.data_dir().join("cache"), now());
        let until = now() + chrono::Duration::minutes(30);
        cache.put_limit(crate::lookup::GITHUB, until).unwrap();
        let _origin = crate::net::http::test_origin(&server.url());
        let got = run_real(&rig, one(None, "claude"));
        signed.assert();
        plain.assert();
        assert_eq!(got.lines, [UP_UNVERIFIED]);
        assert!(got.finished.error.is_none());
        // 캐시 폴더에는 미리 적어 둔 한도(본문과 시각의 두 파일)만 그대로 있다. github-login의 한도는 없다.
        assert_eq!(cache.limit_until(crate::lookup::GITHUB), Some(until));
        assert_eq!(files_under(&rig.data_dir().join("cache")), 2);
    }

    // 토큰 파일의 자리는 네 곳 모두 설정 파일의 옆이고, 읽는 곳은 점검과 올리기 둘뿐이다.
    // main.rs와 agent/wake.rs의 자리는 단위 시험이 부르지 않는 함수 안이라 글로 붙잡는다.
    // 이 시험은 길을 붙여 부른 꼴(token::read( 처럼)만 본다. 함수를 들여와 이름만으로 부른 것은 보지 못한다.
    #[test]
    fn token_file_is_always_beside_the_config_file() {
        let found = |needle: &str| -> Vec<String> {
            own_lines(needle)
                .into_iter()
                .filter(|(path, _)| !path.starts_with("net/"))
                .map(|(path, line)| format!("{path}: {}", line.trim()))
                .collect()
        };
        assert_eq!(
            found("token::beside("),
            [
                "agent/wake.rs: let token_file = token::beside(&cfg_path);",
                "check.rs: let token_file = token::beside(config_file);",
                "main.rs: let token_file = net::token::beside(&cfg_path);",
                "ui/update.rs: let token_file = token::beside(&state.config_path);",
            ]
        );
        let passed = ["agent/wake.rs", "check.rs", "main.rs", "ui/update.rs"]
            .map(|p| format!("{p}: token_file: &token_file,"));
        assert_eq!(found("token_file: &token_file,"), passed);
        // 파일을 읽는 곳은 점검과 올리기 둘뿐이다.
        let readers = found("token::read(");
        assert!(
            readers.len() == 2
                && readers[0].starts_with("check.rs: ")
                && readers[1].starts_with("update/mod.rs: "),
            "{readers:?}"
        );
        // 토큰으로 클라이언트를 짓는 곳도 그 둘뿐이고, "붙여도 된다"는 값은 한 곳(release_login)에서만 나온다.
        let builders = found("Http::with_token(");
        assert!(
            builders.len() == 2
                && builders[0].starts_with("check.rs: ")
                && builders[1].starts_with("update/mod.rs: "),
            "{builders:?}"
        );
        assert_eq!(
            found("Login::Allowed"),
            ["lookup/registry.rs: Login::Allowed"]
        );
    }

    // SYSTEM_OPS_CONFIG_DIR을 주지 않은 설치의 자리다. 환경 변수도 파일도 읽지 않는다.
    #[test]
    fn token_file_of_a_plain_install_is_in_the_home_config_folder() {
        let cfg_path =
            crate::paths::config_dir_from(None, Path::new("/opt/demo-home")).join("config.toml");
        assert_eq!(
            crate::net::token::beside(&cfg_path),
            Path::new("/opt/demo-home/.config/system-ops/github-token")
        );
    }

    // 장비에 간 설치의 줄들
    fn sent_installs(rig: &Rig) -> Vec<String> {
        rig.args()
            .into_iter()
            .filter(|a| a.starts_with("install"))
            .collect()
    }

    // 설계 5절의 2번: 예외 버전만 깔린다. 평소 버전을 거치지 않는다.
    #[test]
    fn an_open_exception_installs_the_fixed_version_only() {
        let rig = book();
        let req = one(None, "claude");
        let (got, _) = run_sec(&rig, req, two_ahead(), true, &fixed_in_99, now());
        assert_eq!(got.lines, [EXC_LINE]);
        assert_eq!(sent_installs(&rig), ["install 2.1.99"]);
    }

    // 세 길이 같은 답을 낸다. 직접 시킨 꼴은 의견을 보지 않는다(알리기만인 항목도 직접 시키면 같은 규칙).
    #[test]
    fn the_three_routes_answer_the_same_for_an_open_exception() {
        let screen = Request::screen("demo-book".into(), ItemKind::Program, "claude".into());
        for req in [one(None, "claude"), book_only(), screen] {
            let rig = book();
            let (got, _) = run_sec(&rig, req, two_ahead(), true, &fixed_in_99, now());
            assert_eq!(got.lines, [EXC_LINE]);
        }
        // 의견이 알리기만(update 칸 없음)이어도 직접 시킨 꼴은 같은 답이다
        let rig = book();
        rig.edit(|c| item_mut(c, "demo-book", "claude").update = None);
        let req = one(None, "claude");
        let (got, _) = run_sec(&rig, req, two_ahead(), true, &fixed_in_99, now());
        assert_eq!(got.lines, [EXC_LINE]);
    }

    // 설계 5절의 17번: 예외 버전의 설치가 실패하면 실패 줄 하나이고, 같은 실행에서 평소 버전으로 물러나지 않는다.
    #[test]
    fn a_failed_exception_does_not_fall_back_and_is_recorded_as_one() {
        let rig = book();
        rig.knob("fq-fail");
        let (got, _) = run_sec(&rig, book_only(), two_ahead(), true, &fixed_in_99, now());
        assert_eq!(got.lines, [FAIL_LINE]);
        assert_eq!(sent_installs(&rig), ["install 2.1.99"]);
        assert_eq!(kept(&rig), [exc_attempt(now(), Some(End::Failed))]);
    }

    // 예외 시도의 한살이: 실패는 예외의 열쇠에 남아 예외만 쉬게 하고(평소의 쉼에는 걸리지 않음),
    // 20시간 뒤에 예외로 올리면 그 기록이 지워진다. 넣기, 쉼, 닫기 가운데 하나라도 평소의 열쇠를 쓰면 떨어진다.
    #[test]
    fn an_exception_attempt_lives_under_its_own_key() {
        let rig = book();
        rig.knob("fq-fail");
        let (got, _) = run_sec(&rig, book_only(), two_ahead(), true, &fixed_in_99, now());
        assert_eq!(got.lines, [FAIL_LINE]);
        rig.release("fq-fail");
        // 네 시간 뒤: 평소 버전이 간다. 예외의 기록은 그대로다.
        let soon = now() + chrono::Duration::hours(4);
        let (got, _) = run_sec(&rig, book_only(), two_ahead(), true, &fixed_in_99, soon);
        assert_eq!(
            got.lines,
            [
                "demo-book claude: 2.1.97 → 2.1.98 올림 (보안 예외는 열지 않음: 지난번 예외 시도가 실패해 20시간 동안 쉼)"
            ]
        );
        assert_eq!(kept(&rig), [exc_attempt(now(), Some(End::Failed))]);
        // 20시간 뒤: 예외로 가고, 올렸으므로 예외의 기록이 닫힌다.
        let later = now() + attempts::EXCEPTION_REST;
        let (got, _) = run_sec(&rig, book_only(), two_ahead(), true, &fixed_in_99, later);
        assert_eq!(
            got.lines,
            ["demo-book claude: 2.1.98 → 2.1.99 올림 (보안 패치라 3일을 기다리지 않음)"]
        );
        assert!(kept(&rig).is_empty());
    }

    // 설계 5절의 12번: 예외의 쉼 20시간 안에는 평소 버전이 가고 까닭이 붙는다. 20시간이 지나면 다시 연다.
    #[test]
    fn a_resting_exception_goes_the_usual_way_until_20_hours_pass() {
        let failed =
            |hours: i64| exc_attempt(now() - chrono::Duration::hours(hours), Some(End::Failed));
        let rig = book();
        seed(&rig, &[failed(4)]);
        let (got, _) = run_sec(&rig, book_only(), two_ahead(), true, &fixed_in_99, now());
        assert_eq!(
            got.lines,
            [
                "demo-book claude: 2.1.97 → 2.1.98 올림 (보안 예외는 열지 않음: 지난번 예외 시도가 실패해 20시간 동안 쉼)"
            ]
        );
        // 평소의 올림은 평소의 열쇠만 닫는다: 예외의 기록은 그대로 남아 있다
        assert_eq!(kept(&rig).iter().filter(|a| a.exception).count(), 1);
        // 다른 틀에서: 시작한 때부터 꼭 20시간 뒤의 실행은 다시 예외로 간다
        let rig = book();
        seed(&rig, &[failed(20)]);
        let (got, _) = run_sec(&rig, book_only(), two_ahead(), true, &fixed_in_99, now());
        assert_eq!(got.lines, [EXC_LINE]);
        // 직접 시킨 꼴은 기록을 읽지 않는다: 쉬는 중이어도 예외로 간다
        let rig = book();
        seed(&rig, &[failed(4)]);
        let req = one(None, "claude");
        let (got, _) = run_sec(&rig, req, two_ahead(), true, &fixed_in_99, now());
        assert_eq!(got.lines, [EXC_LINE]);
    }

    // 설계 4.5절: 평소의 쉼과 예외의 쉼은 서로 막지 않는다.
    #[test]
    fn the_usual_rest_does_not_stop_an_open_exception() {
        let usual_failed = attempt(now() - chrono::Duration::hours(4), Some(End::Failed));
        let rig = book();
        seed(&rig, std::slice::from_ref(&usual_failed));
        let (got, _) = run_sec(&rig, book_only(), two_ahead(), true, &fixed_in_99, now());
        assert_eq!(got.lines, [EXC_LINE]);
        // 예외가 열리지 않는 날에는 지금처럼 72시간 쉰다(여는 등급이 없으면 까닭도 붙지 않는다)
        let rig = book();
        seed(&rig, std::slice::from_ref(&usual_failed));
        let none = |_: &str, _: bool| clean();
        let (got, _) = run_sec(&rig, book_only(), two_ahead(), true, &none, now());
        assert_eq!(got.lines, [REST_LINE]);
    }

    // 설계 4.6절: 평소가 쉬는 항목도 예외를 따졌는데 열리지 않았으면 쉼의 줄에 그 까닭이 붙는다.
    #[test]
    fn a_resting_line_says_why_the_exception_stayed_closed() {
        let four_ago = now() - chrono::Duration::hours(4);
        let usual_failed = attempt(four_ago, Some(End::Failed));
        let unread = |_: &str, _: bool| Fact::Unread;
        // 조회를 읽지 못한 날: 미확인 꼬리는 붙지 않는다(올리는 것이 없다). 예외의 까닭만 붙는다.
        // 이 줄의 note는 closed: Unread와 unverified: true다. 올림·올릴 것의 겹침 규칙(미확인 글 하나만)을
        // 여기서도 따르면 꼬리가 통째로 사라져 REST_LINE과 같아진다.
        let rig = book();
        seed(&rig, std::slice::from_ref(&usual_failed));
        let (got, _) = run_sec(&rig, book_only(), two_ahead(), true, &unread, now());
        assert_eq!(
            got.lines,
            [
                "demo-book claude: 올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼. 보안 예외는 열지 않음: 취약점 조회를 읽지 못함)"
            ]
        );
        assert_eq!(installs(&rig), 0);
        // 두 쉼이 겹친 날: 평소도 예외도 쉬면 예외의 쉼이 까닭이다. 두 기록은 그대로 남는다.
        let rig = book();
        let both = [
            usual_failed.clone(),
            exc_attempt(four_ago, Some(End::Failed)),
        ];
        seed(&rig, &both);
        let (got, _) = run_sec(&rig, book_only(), two_ahead(), true, &fixed_in_99, now());
        assert_eq!(
            got.lines,
            [
                "demo-book claude: 올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼. 보안 예외는 열지 않음: 지난번 예외 시도가 실패해 20시간 동안 쉼)"
            ]
        );
        assert_eq!((installs(&rig), kept(&rig).len()), (0, 2));
        // 터미널이면(hint) 까닭은 "지금 하려면 …"의 앞이다
        let rig = book();
        seed(&rig, &[usual_failed]);
        let on_tty = Request::allowed(Some("demo-book".into()), true, false);
        let (got, _) = run_sec(&rig, on_tty, two_ahead(), true, &unread, now());
        assert_eq!(
            got.lines,
            [
                "demo-book claude: 올리지 않음 (지난번에 올리지 못해 72시간 동안 쉼. 보안 예외는 열지 않음: 취약점 조회를 읽지 못함. 지금 하려면 system-ops update program claude --device demo-book)"
            ]
        );
    }

    // 설계 5절의 7·14번: 평소 버전이 악성이면 아무 명령도 가지 않는다.
    #[test]
    fn a_malicious_usual_version_sends_nothing() {
        let rig = book();
        let bad = |v: &str, _: bool| {
            if v == "2.1.98" {
                Fact::Ungraded { malicious: true }
            } else {
                clean()
            }
        };
        let (got, _) = run_sec(&rig, one(None, "claude"), two_ahead(), false, &bad, now());
        assert_eq!(
            got.lines,
            ["demo-book claude: 올리지 않음 (올릴 버전이 악성으로 알려짐)"]
        );
        assert!(!got.finished.sent && installs(&rig) == 0);
        assert_eq!(exit_code(&got.finished.lines, true), 4);
    }

    // 주소가 기본값이 아닌 실행은 여는 사실이 와도 평소대로 간다: 평소 버전 하나만, 등급 없이 묻는다.
    #[test]
    fn an_untrusted_run_never_opens_the_exception() {
        let rig = book();
        let req = one(None, "claude");
        let (got, asked) = run_sec(&rig, req, two_ahead(), false, &fixed_in_99, now());
        assert_eq!(got.lines, [UP_LINE]);
        assert_eq!(asked, [(vec!["2.1.98".to_string()], false)]);
    }

    // 미리 보기: 같은 꼬리가 붙고 아무것도 쓰지 않는다.
    #[test]
    fn a_dry_run_shows_the_exception_and_writes_nothing() {
        let rig = book();
        let dry = Request::allowed(Some("demo-book".into()), false, true);
        let (got, _) = run_sec(&rig, dry, two_ahead(), true, &fixed_in_99, now());
        assert_eq!(
            got.lines,
            ["demo-book claude: 2.1.97 → 2.1.99 올릴 것 (보안 패치라 3일을 기다리지 않음)"]
        );
        assert!(installs(&rig) == 0 && kept(&rig).is_empty());
    }

    // 설계 5절의 16번: 조회를 읽지 못해도 평소의 올리기는 그대로다.
    #[test]
    fn an_unread_lookup_goes_the_usual_way_with_the_unverified_tail() {
        let rig = book();
        let unread = |_: &str, _: bool| Fact::Unread;
        let (got, _) = run_sec(&rig, one(None, "claude"), two_ahead(), true, &unread, now());
        assert_eq!(got.lines, [UP_UNVERIFIED]);
    }

    // KEV만 받지 못한 날: 예외는 닫히고, 악성 여부는 OSV의 답으로 확인했으므로 미확인 꼬리는 없다.
    #[test]
    fn a_missing_kev_closes_the_exception_without_the_unverified_tail() {
        let rig = book();
        let ungraded = |_: &str, _: bool| Fact::Ungraded { malicious: false };
        let (got, _) = run_sec(
            &rig,
            one(None, "claude"),
            two_ahead(),
            true,
            &ungraded,
            now(),
        );
        assert_eq!(
            got.lines,
            [
                "demo-book claude: 2.1.97 → 2.1.98 올림 (보안 예외는 열지 않음: 취약점 조회를 읽지 못함)"
            ]
        );
    }

    // 설계 5절의 3번: 평소 버전이 없고 조회를 읽지 못한 날의 줄은 "취약점이 없음"으로 읽히지 않는다.
    #[test]
    fn nothing_newer_with_an_unread_lookup_says_so() {
        let rig = book();
        let unread = |_: &str, _: bool| Fact::Unread;
        let req = one(None, "claude");
        let (got, _) = run_sec(&rig, req, vec![fresh("2.1.98")], true, &unread, now());
        assert_eq!(got.lines.len(), 1);
        let line = &got.lines[0];
        assert!(
            line.starts_with("demo-book claude: 올리지 않음 (올릴 버전 없음: 2.1.98은 ")
                && line.ends_with("부터. 보안 예외는 열지 않음: 취약점 조회를 읽지 못함)"),
            "{line}"
        );
        assert_eq!(installs(&rig), 0);
    }

    // 장비가 여럿이어도 같은 규칙이고, 줄마다 제 꼬리를 가진다.
    #[test]
    fn each_device_line_keeps_its_own_note() {
        let rig = Rig::new();
        rig.demo();
        rig.again("2.1.97");
        rig.remote("demo-mini-alias").again("2.1.98");
        rig.remote("demo-server-alias").again("2.1.99");
        let (got, _) = run_sec(&rig, allowed(None), two_ahead(), true, &fixed_in_99, now());
        assert_eq!(
            got.lines[..3],
            [
                EXC_LINE,
                // 평소 버전이 없고 예외가 열림
                "demo-mini claude: 2.1.98 → 2.1.99 올림 (보안 패치라 3일을 기다리지 않음)",
                // 더 높은 버전이 없어 따지지 않음: 꼬리 없음
                "demo-server claude: 올리지 않음 (올릴 버전 없음)"
            ]
        );
    }

    // 한 장비의 두 항목도 저마다 제 꼬리를 가진다: 앞의 것은 예외, 뒤의 npm 전역 줄은 더 높은 버전이 없어 꼬리가 없다.
    #[test]
    fn each_item_line_on_one_device_keeps_its_own_note() {
        let rig = book();
        rig.npm_pkg("demo-pkg", "2.1.99");
        rig.edit(|c| {
            let mut pkg = ItemConfig::new(ItemKind::Program, "demo-pkg");
            (pkg.device, pkg.source, pkg.update) = (
                Some("demo-book".into()),
                Some("npm:demo-pkg".into()),
                Some("allow".into()),
            );
            c.items.push(pkg);
        });
        let dry = Request::allowed(Some("demo-book".into()), false, true);
        let (got, _) = run_sec(&rig, dry, two_ahead(), true, &fixed_in_99, now());
        assert_eq!(
            got.lines,
            [
                "demo-book claude: 2.1.97 → 2.1.99 올릴 것 (보안 패치라 3일을 기다리지 않음)",
                "demo-book demo-pkg: 올리지 않음 (올릴 버전 없음)"
            ]
        );
    }

    // npm 전역 항목 demo-pkg(깔린 것 1.0.0, 의견은 올려도 됨)를 둔 틀과 그 꾸러미 폴더.
    fn npm_book() -> (Rig, std::path::PathBuf) {
        let rig = Rig::new();
        rig.demo();
        let prefix = rig.npm_pkg("demo-pkg", "1.0.0");
        rig.edit(|c| {
            let mut pkg = ItemConfig::new(ItemKind::Program, "demo-pkg");
            (pkg.device, pkg.source, pkg.update) = (
                Some("demo-book".into()),
                Some("npm:demo-pkg".into()),
                Some("allow".into()),
            );
            c.items.push(pkg);
        });
        (rig, prefix)
    }

    // run_sec에 npm 쪽의 두 답을 더한 것: 주소는 기본값(trusted), 지금은 now(), 판 목록은 평소 1.0.1과 갓 나온 1.0.2다.
    // 돌려주는 것: 실행의 답과, npm 판을 물은 꾸러미 폴더들. 조각이 올라온 때를 물으면 panic한다.
    fn run_npm(
        rig: &Rig,
        req: Request,
        facts: &dyn Fn(&str, bool) -> Fact<Exact3>,
        optional: Optional,
        npm: Option<&str>,
    ) -> (Run, Vec<String>) {
        let by_version = |key: &PackageKey, grade: bool| facts(&key.version, grade);
        run_npm_with(rig, req, &by_version, optional, npm, &unasked)
    }

    // run_npm의 속이다. 사실은 열쇠(이름까지)를 보고 답하고, 조각이 올라온 때는 pieces가 이름으로 답한다.
    // npm 레지스트리의 주소도 기본값으로 친다(npm_default).
    fn run_npm_with(
        rig: &Rig,
        req: Request,
        facts: &dyn Fn(&PackageKey, bool) -> Fact<Exact3>,
        optional: Optional,
        npm: Option<&str>,
        pieces: &dyn Fn(&str) -> Option<DateTime<Utc>>,
    ) -> (Run, Vec<String>) {
        let loads = Cell::new(0);
        let load = || {
            loads.set(loads.get() + 1);
            rig.load()
        };
        let (edge, data) = (rig.edge(), rig.data_dir());
        let token_file = crate::net::token::beside(&rig.cfg_path());
        let env = Env {
            load: &load,
            edge: &edge,
            data_dir: &data,
            token_file: &token_file,
            now: now(),
        };
        let started = match start(req, env) {
            Ok(started) => started,
            Err(e) => panic!("시작하지 못했습니다: {e}"),
        };
        let mut asked = 0;
        let mut ask = |_: &ProgramSource| {
            asked += 1;
            Ok(vec![old("1.0.1"), fresh("1.0.2")])
        };
        let mut answer = |keys: &[PackageKey], grade: bool| -> Vec<Fact<Exact3>> {
            keys.iter().map(|key| facts(key, grade)).collect()
        };
        let mut npm_asked = Vec::new();
        let mut npm_of = |target: &Target, prefix: &str| {
            assert_eq!(*target, Target::ThisDevice);
            npm_asked.push(prefix.to_string());
            npm.map(|v| Exact3::parse(v).unwrap())
        };
        // 조각은 늘 예외 버전(1.0.2)으로 묻는다.
        let mut piece_of = |name: &str, version: Exact3| {
            assert_eq!(version.to_string(), "1.0.2", "{name}");
            pieces(name)
        };
        let finished = started.finish_with(Parts {
            dates: &mut ask,
            facts: &mut answer,
            optional: &mut |_, _| optional.clone(),
            npm: &mut npm_of,
            pieces: &mut piece_of,
            trusted: true,
            npm_default: true,
            nonce: &mut || Ok(NONCE.to_string()),
            limits: UpdateLimits::default(),
        });
        let run = Run {
            lines: finished.lines.iter().map(Line::printed).collect(),
            finished,
            asked,
            loads: loads.get(),
        };
        (run, npm_asked)
    }

    // 깔린 1.0.0과 평소 1.0.1에 닿고 1.0.2에서 고쳐진 권고
    fn fixed_in_102(version: &str, _grade: bool) -> Fact<Exact3> {
        if version == "1.0.2" {
            clean()
        } else {
            open_to("1.0.2")
        }
    }

    // 한 장비의 두 줄에 서로 다른 꼬리가 붙는다: Claude 줄은 예외, npm 전역 줄은 예외를 열지 않은 까닭이다.
    #[test]
    fn two_item_lines_on_one_device_carry_different_tails() {
        let (rig, _) = npm_book();
        rig.claude("1.0.0");
        let dry = Request::allowed(Some("demo-book".into()), false, true);
        let (got, _) = run_npm(&rig, dry, &fixed_in_102, Optional::Present, None);
        assert_eq!(
            got.lines,
            [
                "demo-book claude: 1.0.0 → 1.0.2 올릴 것 (보안 패치라 3일을 기다리지 않음)",
                "demo-book demo-pkg: 1.0.0 → 1.0.1 올릴 것 (보안 예외는 열지 않음: 선택 꾸러미가 있는 꾸러미라 예외로 올리지 않음)"
            ]
        );
    }

    // npm_answer: 올리는 글이 npm을 정하는 차례 그대로.
    #[test]
    fn npm_answer_follows_the_order_of_the_update_script() {
        let ver = |version: &str| ProgramOutcome::Version {
            version: version.to_string(),
            place: Place {
                file: "/opt/demo-home/bin/npm".into(),
                real: None,
                install: Install {
                    kind: InstallKind::PlainFile,
                    detail: None,
                },
                others: vec![],
            },
        };
        let unread = |problem: ProgramProblem| ProgramOutcome::Unread {
            problem,
            exit_code: None,
            place: None,
        };
        let (floor, high, two) = (ver("11.17.0"), ver("99.0.0"), ver("11.17"));
        let absent = ProgramOutcome::Absent;
        let not_exec = unread(ProgramProblem::NotExecutable);
        let some = |text: &str| Some(Exact3::parse(text).unwrap());
        // (<P>/bin/npm의 줄, PATH의 줄) → 답
        for (at_prefix, on_path, want) in [
            (Some((&floor, false)), Some((&high, false)), some("11.17.0")),
            // 꼬리가 붙은 판: PATH로 넘어가지 않는다
            (Some((&floor, true)), Some((&high, false)), None),
            // 세 자리 숫자가 아님
            (Some((&two, false)), Some((&high, false)), None),
            (
                Some((&absent, false)),
                Some((&floor, false)),
                some("11.17.0"),
            ),
            (
                Some((&not_exec, false)),
                Some((&floor, false)),
                some("11.17.0"),
            ),
            // 쌍점이 든 꾸러미 폴더
            (None, Some((&floor, false)), some("11.17.0")),
            (Some((&absent, false)), Some((&absent, false)), None),
            (Some((&absent, false)), None, None),
            // PATH의 것도 같은 법으로 읽는다
            (Some((&absent, false)), Some((&floor, true)), None),
            (Some((&absent, false)), Some((&two, false)), None),
            (Some((&absent, false)), Some((&not_exec, false)), None),
            (None, None, None),
        ] {
            assert_eq!(
                npm_answer(at_prefix, on_path),
                want,
                "{at_prefix:?} {on_path:?}"
            );
        }
        // 그 밖의 읽지 못함은 읽지 못한 것이다: PATH의 것으로 넘어가지 않는다
        for problem in [
            ProgramProblem::BadCommand,
            ProgramProblem::NoPath,
            ProgramProblem::NoAccess,
            ProgramProblem::Timeout,
            ProgramProblem::NotStarted,
            ProgramProblem::Failed,
            ProgramProblem::NoVersion,
            ProgramProblem::Cut,
        ] {
            let row = unread(problem);
            let got = npm_answer(Some((&row, false)), Some((&floor, false)));
            assert_eq!(got, None, "{problem:?}");
        }
    }

    // 진짜 읽기 글로 가짜 npm에 묻는다. 읽은 PATH에 진짜 npm이 잡히지 않게 홈은 모두 가짜 폴더만 둔 것이다.
    #[test]
    fn npm_version_of_reads_the_npm_the_update_would_use() {
        let read = |rig: &Rig, prefix: &Path| {
            let prefix = prefix.to_str().unwrap();
            let got = npm_version_of(&Target::ThisDevice, prefix, &rig.edge());
            // 물은 것은 판뿐이다
            let args = rig.lines("fq-npm-args");
            assert!(args.iter().all(|line| line == "--version"), "{args:?}");
            got.map(|version| version.to_string())
        };
        let with_pkg = || {
            let rig = Rig::fakes_only();
            let prefix = rig.npm_pkg("demo-pkg", "1.0.0");
            (rig, prefix)
        };
        // <P>/bin/npm이 판을 찍지 않는다: PATH의 것으로 넘어가지 않는다
        let (rig, prefix) = with_pkg();
        rig.npm_says("bin/npm", "99.0.0");
        assert_eq!(read(&rig, &prefix), None);
        // <P>/bin/npm의 판
        let (rig, prefix) = with_pkg();
        rig.npm_says("prefix/bin/npm", "11.17.0");
        rig.npm_says("bin/npm", "99.0.0");
        assert_eq!(read(&rig, &prefix).as_deref(), Some("11.17.0"));
        // <P>/bin/npm이 없으면 읽은 PATH의 npm
        let (rig, prefix) = with_pkg();
        std::fs::remove_file(prefix.join("bin/npm")).unwrap();
        rig.npm_says("bin/npm", "99.0.0");
        assert_eq!(read(&rig, &prefix).as_deref(), Some("99.0.0"));
        // <P>/bin/npm이 있는데 실행할 수 없어도 그렇다
        let (rig, prefix) = with_pkg();
        rig.npm_says("prefix/bin/npm", "11.17.0");
        rig.chmod("prefix/bin/npm", 0o644);
        rig.npm_says("bin/npm", "99.0.0");
        assert_eq!(read(&rig, &prefix).as_deref(), Some("99.0.0"));
        // 어디에도 없다
        let (rig, prefix) = with_pkg();
        std::fs::remove_file(prefix.join("bin/npm")).unwrap();
        std::fs::remove_file(rig.bin.join("npm")).unwrap();
        assert_eq!(read(&rig, &prefix), None);
        assert!(rig.lines("fq-npm-args").is_empty());
        // 쌍점이 든 꾸러미 폴더: 올리는 글처럼 <P>/bin/npm을 쓰지 않으므로 묻지도 않는다
        let rig = Rig::fakes_only();
        rig.npm_says("pre:fix/bin/npm", "11.17.0");
        rig.npm_says("bin/npm", "99.0.0");
        let prefix = rig.home.join("pre:fix");
        assert_eq!(read(&rig, &prefix).as_deref(), Some("99.0.0"));
        assert_eq!(rig.lines("fq-npm-args"), ["--version"]);
        // 읽지 못한 장비(띄우지 못한 셸)
        let (rig, prefix) = with_pkg();
        rig.npm_says("prefix/bin/npm", "11.17.0");
        let mut edge = rig.edge();
        edge.sh = rig.root.join("demo-none").into_os_string();
        let prefix = prefix.to_str().unwrap();
        assert_eq!(npm_version_of(&Target::ThisDevice, prefix, &edge), None);
    }

    // 예외면 방법 번호 3의 줄이 가고, 의견대로의 길의 기록은 예외의 것이다.
    #[test]
    fn an_open_npm_exception_sends_method_3_and_records_it() {
        let (rig, prefix) = npm_book();
        let (floor, req) = (Some("11.17.0"), one(None, "demo-pkg"));
        let (got, npm_asked) = run_npm(&rig, req, &fixed_in_102, Optional::Absent, floor);
        assert_eq!(
            got.lines,
            ["demo-book demo-pkg: 1.0.0 → 1.0.2 올림 (보안 패치라 3일을 기다리지 않음)"]
        );
        assert_eq!(npm_asked, [prefix.to_str().unwrap()]);
        assert_eq!(
            rig.lines("fq-npm-args"),
            [format!(
                "install -g --prefix {} --before=2026-12-15T03:04:05Z --min-release-age-exclude=demo-pkg --replace-registry-host=never -- demo-pkg@1.0.2",
                prefix.display()
            )]
        );
        // 미리 보기도 장비의 npm을 읽고 같은 꼬리를 보이되 아무것도 보내지 않는다
        let (rig, _) = npm_book();
        let dry = Request {
            dry_run: true,
            ..one(None, "demo-pkg")
        };
        let (got, npm_asked) = run_npm(&rig, dry, &fixed_in_102, Optional::Absent, floor);
        assert_eq!(
            got.lines,
            ["demo-book demo-pkg: 1.0.0 → 1.0.2 올릴 것 (보안 패치라 3일을 기다리지 않음)"]
        );
        assert!(npm_asked.len() == 1 && rig.lines("fq-npm-args").is_empty());
        // 의견대로의 길에서 그 설치가 실패하면: 실패 줄, 예외의 기록 하나, 평소 버전의 명령 줄은 가지 않는다
        let (rig, _) = npm_book();
        rig.fake(
            "prefix/bin/npm",
            "printf '%s\\n' \"$*\" >>\"$HOME/fq-npm-args\"; exit 7",
        );
        let (got, _) = run_npm(&rig, book_only(), &fixed_in_102, Optional::Absent, floor);
        assert!(
            got.lines
                .contains(&"demo-book demo-pkg: 실패 (종료 코드 7)".to_string()),
            "{:?}",
            got.lines
        );
        let sent = rig.lines("fq-npm-args");
        assert!(
            sent.len() == 1 && sent[0].ends_with("demo-pkg@1.0.2"),
            "{sent:?}"
        );
        let mine: Vec<Attempt> = kept(&rig)
            .into_iter()
            .filter(|a| a.name == "demo-pkg")
            .collect();
        assert_eq!(
            mine,
            [Attempt {
                name: "demo-pkg".into(),
                to: "1.0.2".into(),
                exception: true,
                ..attempt(now(), Some(End::Failed))
            }]
        );
    }

    // 설계 5절의 15번과 8번: 닫히면 같은 실행에서 평소 버전이 방법 번호 2로 간다.
    #[test]
    fn a_closed_npm_exception_installs_the_usual_version_in_the_same_run() {
        let usual = |prefix: &Path| {
            format!(
                "install -g --prefix {} --before=2026-12-15T03:04:05Z --replace-registry-host=never -- demo-pkg@1.0.1",
                prefix.display()
            )
        };
        // 선택 꾸러미가 있음: 장비의 npm 판은 읽지 않는다
        let (rig, prefix) = npm_book();
        let (floor, req) = (Some("11.17.0"), one(None, "demo-pkg"));
        let (got, npm_asked) = run_npm(&rig, req, &fixed_in_102, Optional::Present, floor);
        assert_eq!(
            got.lines,
            [
                "demo-book demo-pkg: 1.0.0 → 1.0.1 올림 (보안 예외는 열지 않음: 선택 꾸러미가 있는 꾸러미라 예외로 올리지 않음)"
            ]
        );
        assert!(npm_asked.is_empty());
        assert_eq!(rig.lines("fq-npm-args"), [usual(&prefix)]);
        // 장비의 npm이 읽히지 않거나 낮음
        for npm in [None, Some("11.16.999")] {
            let (rig, prefix) = npm_book();
            let req = one(None, "demo-pkg");
            let (got, npm_asked) = run_npm(&rig, req, &fixed_in_102, Optional::Absent, npm);
            assert_eq!(
                got.lines,
                [
                    "demo-book demo-pkg: 1.0.0 → 1.0.1 올림 (보안 예외는 열지 않음: 장비의 npm이 11.17.0보다 낮거나 읽히지 않음)"
                ]
            );
            assert_eq!(npm_asked.len(), 1, "{npm:?}");
            assert_eq!(rig.lines("fq-npm-args"), [usual(&prefix)], "{npm:?}");
        }
    }

    // scope가 붙은 npm 전역 꾸러미 @demo/tool을 둔 틀과 그 꾸러미 폴더. 명령과 항목의 이름은 demo-tool, 깔린 것은 1.0.0, 의견은 올려도 됨이다.
    fn scoped_book() -> (Rig, std::path::PathBuf) {
        let rig = Rig::new();
        rig.demo();
        let prefix = rig.npm_pkg_as("@demo/tool", "demo-tool", "1.0.0");
        rig.edit(|c| {
            let mut tool = ItemConfig::new(ItemKind::Program, "demo-tool");
            (tool.device, tool.source, tool.update) = (
                Some("demo-book".into()),
                Some("npm:@demo/tool".into()),
                Some("allow".into()),
            );
            c.items.push(tool);
        });
        (rig, prefix)
    }

    // 하루 전에 올라왔다고 답한다.
    fn day_ago(_: &str) -> Option<DateTime<Utc>> {
        Some(now() - chrono::Duration::days(1))
    }

    const TWO_PIECES: [&str; 2] = ["@demo/tool-plat", "@demo/tool-plat2"];

    // 1.0.2의 선택 꾸러미가 모두 자기 것이다: 하루 전에 올라온 별칭 1.0.2-plat과 그 이름의 조각들.
    fn own_with(pieces: &[&str]) -> Optional {
        Optional::Own(Own {
            aliases: vec![Alias {
                version: "1.0.2-plat".into(),
                at: day_ago(""),
            }],
            pieces: pieces.iter().map(|name| name.to_string()).collect(),
        })
    }

    // 본체 @demo/tool에는 fixed_in_102와 같이, 별칭(꼬리가 붙은 버전)과 조각(다른 이름)에는 악성 기록이 없다고만 답한다.
    fn own_facts(key: &PackageKey, grade: bool) -> Fact<Exact3> {
        if key.name == "@demo/tool" && Exact3::parse(&key.version).is_some() {
            fixed_in_102(&key.version, grade)
        } else {
            Fact::Ungraded { malicious: false }
        }
    }

    const TOOL_EXC_LINE: &str =
        "demo-book demo-tool: 1.0.0 → 1.0.2 올림 (보안 패치라 3일을 기다리지 않음)";

    // 열린 예외는 문서에서 읽은 조각의 이름을 모두, 그 차례로 장비에 보낸다. 장비는 이름마다 나이 검사에서 빼는 인자 하나를 붙인다.
    #[test]
    fn an_open_exception_sends_every_piece_to_the_device() {
        let (rig, prefix) = scoped_book();
        let (floor, req) = (Some("11.17.0"), one(None, "demo-tool"));
        let own = own_with(&TWO_PIECES);
        let (got, npm_asked) = run_npm_with(&rig, req, &own_facts, own, floor, &day_ago);
        assert_eq!(got.lines, [TOOL_EXC_LINE]);
        assert_eq!(npm_asked, [prefix.to_str().unwrap()]);
        assert_eq!(
            rig.lines("fq-npm-args"),
            [format!(
                "install -g --prefix {} --before=2026-12-15T03:04:05Z --min-release-age-exclude=@demo/tool --min-release-age-exclude=@demo/tool-plat --min-release-age-exclude=@demo/tool-plat2 --replace-registry-host=never -- @demo/tool@1.0.2",
                prefix.display()
            )]
        );
        // 별칭뿐이면 나이 검사에서 빼는 이름은 본체 하나이고, 조각이 올라온 때는 묻지 않는다
        let (rig, prefix) = scoped_book();
        let req = one(None, "demo-tool");
        let (got, _) = run_npm_with(&rig, req, &own_facts, own_with(&[]), floor, &unasked);
        assert_eq!(got.lines, [TOOL_EXC_LINE]);
        let sent = rig.lines("fq-npm-args");
        assert_eq!(
            sent,
            [format!(
                "install -g --prefix {} --before=2026-12-15T03:04:05Z --min-release-age-exclude=@demo/tool --replace-registry-host=never -- @demo/tool@1.0.2",
                prefix.display()
            )]
        );
        assert_eq!(sent[0].matches("--min-release-age-exclude=").count(), 1);
    }

    // 미리 보기도 조각이 올라온 때와 악성 여부를 묻고 같은 꼬리를 보이되, 아무것도 보내지 않는다.
    #[test]
    fn a_preview_asks_about_the_pieces_and_sends_nothing() {
        let (rig, _) = scoped_book();
        let dry = Request {
            dry_run: true,
            ..one(None, "demo-tool")
        };
        // 조각이 올라온 때를 물은 이름과, 등급 없이(악성 여부만) 물은 열쇠를 물은 차례로 적는다
        let asked = RefCell::new(Vec::<String>::new());
        let facts = |key: &PackageKey, grade: bool| {
            if !grade {
                asked
                    .borrow_mut()
                    .push(format!("{}@{}", key.name, key.version));
            }
            own_facts(key, grade)
        };
        let pieces = |name: &str| {
            asked.borrow_mut().push(name.to_string());
            day_ago(name)
        };
        let (own, floor) = (own_with(&TWO_PIECES), Some("11.17.0"));
        let (got, npm_asked) = run_npm_with(&rig, dry, &facts, own, floor, &pieces);
        assert_eq!(
            got.lines,
            ["demo-book demo-tool: 1.0.0 → 1.0.2 올릴 것 (보안 패치라 3일을 기다리지 않음)"]
        );
        assert_eq!(
            asked.into_inner(),
            [
                "@demo/tool-plat",
                "@demo/tool-plat2",
                "@demo/tool@1.0.2-plat",
                "@demo/tool-plat@1.0.2",
                "@demo/tool-plat2@1.0.2"
            ]
        );
        assert!(npm_asked.len() == 1 && rig.lines("fq-npm-args").is_empty());
    }

    // 설계 4.2절: 조각 하나를 읽지 못하면 닫고 같은 실행에서 평소 버전이 간다. 예외를 시도한 것이 아니라 예외의 쉼이 생기지 않고,
    // 조각을 모두 읽은 다음 실행이 연다.
    #[test]
    fn an_unread_piece_installs_the_usual_version_and_leaves_no_rest() {
        let (rig, prefix) = scoped_book();
        let floor = Some("11.17.0");
        let second_unread = |name: &str| day_ago(name).filter(|_| name != "@demo/tool-plat2");
        let own = own_with(&TWO_PIECES);
        let (got, _) = run_npm_with(&rig, book_only(), &own_facts, own, floor, &second_unread);
        let closed = "demo-book demo-tool: 1.0.0 → 1.0.1 올림 (보안 예외는 열지 않음: 선택 꾸러미가 있는 꾸러미라 예외로 올리지 않음)";
        assert!(got.lines.contains(&closed.to_string()), "{:?}", got.lines);
        let sent = rig.lines("fq-npm-args");
        assert_eq!(
            sent,
            [format!(
                "install -g --prefix {} --before=2026-12-15T03:04:05Z --replace-registry-host=never -- @demo/tool@1.0.1",
                prefix.display()
            )]
        );
        assert!(!sent[0].contains("--min-release-age-exclude"));
        // 평소 버전이 올라가 그 시도의 기록은 지워졌고, 예외의 기록은 생긴 적이 없다
        let left = kept(&rig);
        assert!(left.is_empty(), "{left:?}");
        // 이어서 조각을 모두 읽은 실행: 깔린 것은 이제 1.0.1이고, 쉬지 않고 예외로 열린다
        let own = own_with(&TWO_PIECES);
        let (got, _) = run_npm_with(&rig, book_only(), &own_facts, own, floor, &day_ago);
        let opened = "demo-book demo-tool: 1.0.1 → 1.0.2 올림 (보안 패치라 3일을 기다리지 않음)";
        assert!(got.lines.contains(&opened.to_string()), "{:?}", got.lines);
        let sent = rig.lines("fq-npm-args");
        assert_eq!(
            sent.last(),
            Some(&format!(
                "install -g --prefix {} --before=2026-12-15T03:04:05Z --min-release-age-exclude=@demo/tool --min-release-age-exclude=@demo/tool-plat --min-release-age-exclude=@demo/tool-plat2 --replace-registry-host=never -- @demo/tool@1.0.2",
                prefix.display()
            ))
        );
        assert_eq!(sent.len(), 2);
    }

    // 조각 하나에 악성 기록이 있으면 닫고 같은 실행에서 평소 버전이 간다.
    #[test]
    fn a_malicious_piece_installs_the_usual_version() {
        let (rig, prefix) = scoped_book();
        let bad_piece = |key: &PackageKey, grade: bool| {
            if key.name == "@demo/tool-plat2" {
                Fact::Ungraded { malicious: true }
            } else {
                own_facts(key, grade)
            }
        };
        let (floor, req) = (Some("11.17.0"), one(None, "demo-tool"));
        let own = own_with(&TWO_PIECES);
        let (got, _) = run_npm_with(&rig, req, &bad_piece, own, floor, &day_ago);
        assert_eq!(
            got.lines,
            [
                "demo-book demo-tool: 1.0.0 → 1.0.1 올림 (보안 예외는 열지 않음: 고친 버전에도 급한 취약점이나 악성 기록이 있음)"
            ]
        );
        assert_eq!(
            rig.lines("fq-npm-args"),
            [format!(
                "install -g --prefix {} --before=2026-12-15T03:04:05Z --replace-registry-host=never -- @demo/tool@1.0.1",
                prefix.display()
            )]
        );
    }

    // 이 장비의 그 항목을 버전을 적어 시킨 것(터미널이 아님).
    fn named(name: &str, to: &str, dry_run: bool) -> Request {
        Request::named(
            None,
            ItemKind::Program,
            name.into(),
            to.into(),
            false,
            dry_run,
        )
    }

    // 버전을 적어 시킨 꼴: 의견을 꼭 보지 않고, 길은 d이고, 적은 버전과 받은 tty, dry_run을 그대로 지닌다. 다른 꼴은 적은 버전이 없다.
    #[test]
    fn only_the_named_request_carries_a_version() {
        for (tty, dry_run) in [(false, false), (true, false), (false, true), (true, true)] {
            let req = Request::named(
                Some("demo-mini".into()),
                ItemKind::Program,
                "claude".into(),
                "2.1.99".into(),
                tty,
                dry_run,
            );
            assert_eq!(
                (req.must_allow, req.route.letter(), req.tty, req.dry_run),
                (false, 'd', tty, dry_run)
            );
            assert_eq!(req.to.as_deref(), Some("2.1.99"));
            assert_eq!(
                req.pick,
                Pick::One {
                    device: Some("demo-mini".into()),
                    kind: ItemKind::Program,
                    name: "claude".into()
                }
            );
        }
        let screen = Request::screen("demo-book".into(), ItemKind::Program, "claude".into());
        for req in [one(None, "claude"), allowed(None), screen] {
            assert_eq!(req.to, None);
        }
    }

    // 평소 1.0.1과 갓 나온 1.0.2가 있고 급한 권고가 1.0.2에서 고쳐졌다. 어느 것이든 적은 버전만 가고, 방법의 줄과 꼬리는 나온 때가 정한다.
    #[test]
    fn a_named_request_sends_the_direct_route_and_the_named_version() {
        let floor = Some("11.17.0");
        let (rig, prefix) = scoped_book();
        let (own, req) = (own_with(&TWO_PIECES), named("demo-tool", "1.0.2", false));
        let (got, _) = run_npm_with(&rig, req, &own_facts, own, floor, &day_ago);
        assert_eq!(
            got.lines,
            ["demo-book demo-tool: 1.0.0 → 1.0.2 올림 (버전을 적어 시켜 3일 대기를 적용하지 않음)"]
        );
        assert_eq!(
            rig.lines("fq-npm-args"),
            [format!(
                "install -g --prefix {} --before=2026-12-15T03:04:05Z --min-release-age-exclude=@demo/tool --min-release-age-exclude=@demo/tool-plat --min-release-age-exclude=@demo/tool-plat2 --replace-registry-host=never -- @demo/tool@1.0.2",
                prefix.display()
            )]
        );
        // 기록의 길은 d이고 찍은 버전은 1.0.2다
        let log = rig.log();
        assert!(
            log[0].ends_with(" d p 64656d6f2d746f6f6c 312e302e30 312e302e32"),
            "{log:?}"
        );
        // 72시간이 지난 버전은 보통의 줄이고 꼬리가 없다. 장비의 npm과 조각은 묻지 않는다. 급한 권고가 있어도 1.0.2로 가지 않는다
        let (rig, prefix) = scoped_book();
        let (own, req) = (own_with(&TWO_PIECES), named("demo-tool", "1.0.1", false));
        let (got, npm_asked) = run_npm_with(&rig, req, &own_facts, own, floor, &unasked);
        assert_eq!(got.lines, ["demo-book demo-tool: 1.0.0 → 1.0.1 올림"]);
        assert!(npm_asked.is_empty());
        assert_eq!(
            rig.lines("fq-npm-args"),
            [format!(
                "install -g --prefix {} --before=2026-12-15T03:04:05Z --replace-registry-host=never -- @demo/tool@1.0.1",
                prefix.display()
            )]
        );
        // 직접 시킨 꼴처럼 이 설치의 시도 기록을 읽지도 쓰지도 않는다
        assert_eq!(record(&rig), None);
        // Claude 설치 프로그램
        let rig = book();
        let req = named("claude", "2.1.99", false);
        let (got, asked) = run_sec(&rig, req, two_ahead(), false, &fixed_in_99, now());
        assert_eq!(
            got.lines,
            ["demo-book claude: 2.1.97 → 2.1.99 올림 (버전을 적어 시켜 3일 대기를 적용하지 않음)"]
        );
        assert_eq!(sent_installs(&rig), ["install 2.1.99"]);
        assert_eq!(asked, [(vec!["2.1.99".to_string()], false)]);
    }

    #[test]
    fn a_named_dry_run_prints_the_tail() {
        let rig = book();
        for (to, want) in [
            (
                "2.1.99",
                "demo-book claude: 2.1.97 → 2.1.99 올릴 것 (버전을 적어 시켜 3일 대기를 적용하지 않음)",
            ),
            ("2.1.98", "demo-book claude: 2.1.97 → 2.1.98 올릴 것"),
        ] {
            let req = named("claude", to, true);
            let (got, _) = run_sec(&rig, req, two_ahead(), true, &fixed_in_99, now());
            assert_eq!(got.lines, [want]);
            assert!(!got.finished.sent);
            assert_eq!(outcome(&got.finished, true).2, 0);
        }
        assert_eq!(installs(&rig), 0);
        assert!(rig.log().is_empty());
    }

    // 올리지 않음은 4, 하지 못함은 3이고 아무것도 보내지 않는다.
    #[test]
    fn named_lines_exit_with_4_and_3() {
        let rig = book();
        let bad = |_: &str, _: bool| Fact::Ungraded { malicious: true };
        let unread = |_: &str, _: bool| Fact::Unread;
        type Facts<'t> = &'t dyn Fn(&str, bool) -> Fact<Exact3>;
        let cases: [(&str, Facts<'_>, &str, i32); 4] = [
            (
                "2.1.100",
                &fixed_in_99,
                "demo-book claude: 올리지 않음 (적은 버전이 판 목록에 없음)",
                4,
            ),
            (
                "2.1.97",
                &fixed_in_99,
                "demo-book claude: 올리지 않음 (적은 버전이 깔린 것보다 높지 않음)",
                4,
            ),
            (
                "2.1.99",
                &bad,
                "demo-book claude: 올리지 않음 (올릴 버전이 악성으로 알려짐)",
                4,
            ),
            (
                "2.1.99",
                &unread,
                "demo-book claude: 하지 못함 (악성 여부를 확인하지 못함)",
                3,
            ),
        ];
        for (to, facts, want, code) in cases {
            let req = named("claude", to, false);
            let (got, _) = run_sec(&rig, req, two_ahead(), true, facts, now());
            assert_eq!(
                outcome(&got.finished, true),
                (vec![want.to_string()], None, code)
            );
            assert!(!got.finished.sent, "{want}");
        }
        assert_eq!(installs(&rig), 0);
    }

    // 버전을 적어도 손대지 않음과 회사 서버는 접속 전에 거절하고, 읽은 뒤에 손대지 않음이 된 항목은 보내지 않는다.
    #[test]
    fn a_named_request_is_refused_like_the_direct_one() {
        let rig = book();
        let on = |device: &str, name: &str| {
            Request::named(
                Some(device.into()),
                ItemKind::Program,
                name.into(),
                "2.1.98".into(),
                false,
                false,
            )
        };
        let never = |rig: &Rig| {
            rig.edit(|c| item_mut(c, "demo-book", "claude").update = Some("never".into()))
        };
        for (device, name, want) in [
            ("demo-legacy", "node", "올리지 않음 (회사 서버)"),
            (
                "demo-old",
                "claude",
                "올리지 않음 (회사 서버와 같은 ssh 별칭)",
            ),
        ] {
            let got = run(&rig, on(device, name));
            assert_eq!(got.lines, [format!("{device} {name}: {want}")]);
            assert_eq!((got.finished.sent, got.asked), (false, 0), "{want}");
        }
        let got = run_hooked(&rig, on("demo-book", "claude"), &|n| {
            if n == 2 {
                never(&rig)
            }
        });
        assert_eq!(got.lines, ["demo-book claude: 올리지 않음 (설정이 바뀜)"]);
        assert_eq!((got.finished.sent, got.loads), (false, 2));
        let asked_before = rig.args().len();
        let got = run(&rig, on("demo-book", "claude"));
        assert_eq!(
            got.lines,
            ["demo-book claude: 올리지 않음 (의견이 손대지 않음)"]
        );
        assert_eq!((rig.args().len(), got.asked), (asked_before, 0));
        assert!(rig.ssh_calls().is_empty() && installs(&rig) == 0);
    }

    // own_lines에서 주석 줄을 빼고, 줄마다 앞뒤 공백을 뗀 것.
    fn code_lines(needle: &str) -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> = own_lines(needle)
            .into_iter()
            .map(|(path, line)| (path, line.trim().to_string()))
            .filter(|(_, line)| !line.starts_with("//"))
            .collect();
        found.sort();
        found
    }

    fn assert_code_lines(found: Vec<(String, String)>, expected: &[(&str, &str)]) {
        let found: Vec<(&str, &str)> = found
            .iter()
            .map(|(path, line)| (path.as_str(), line.as_str()))
            .collect();
        assert_eq!(found, expected);
    }

    // 제품 코드에서 예외를 따져도 되는가를 채우는 곳은 주소 검사의 답 한 줄뿐이다. src 전체를 본다.
    // 낱말 trusted가 든 줄을 모두 글자까지 못 박는다: 줄임 꼴(Rule { trusted, .. })도 대입도 새로 읽는 곳도 여기서 걸린다.
    #[test]
    fn the_exception_is_trusted_only_by_the_address_check() {
        let mut lines = code_lines("trusted");
        lines.retain(|(_, line)| {
            line.split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|word| word == "trusted")
        });
        assert_code_lines(
            lines,
            &[
                (
                    "update/choose.rs",
                    "Some(_) if rule.trusted => Asking::Exception,",
                ),
                ("update/choose.rs", "pub trusted: bool,"),
                ("update/mod.rs", "pub trusted: bool,"),
                ("update/mod.rs", "trusted: parts.trusted,"),
                (
                    "update/mod.rs",
                    "trusted: sources.vuln_sources_are_default(),",
                ),
            ],
        );
        let calls: Vec<String> = own_lines("vuln_sources_are_default(")
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        assert_eq!(calls, ["config.rs", "update/mod.rs"]);
    }

    // finish가 잇는 나머지(선택 꾸러미, 장비의 npm 판, 보안 조회와 그 위, 조각의 문서, npm 주소의 검사)도 제품 코드에 꼭 한 번씩 있다.
    // 예외가 열리는 시험은 이것들을 지어낸 답으로 넣으므로, 잘못 이은 것은 여기서만 걸린다.
    #[test]
    fn finish_wires_the_real_answers_into_the_exception() {
        assert_code_lines(
            code_lines("optional_of("),
            &[
                (
                    "update/dates.rs",
                    "pub fn optional_of(&self, source: &ProgramSource, version: Exact3) -> Optional {",
                ),
                (
                    "update/mod.rs",
                    "|source: &ProgramSource, version: Exact3| dates.borrow().optional_of(source, version);",
                ),
            ],
        );
        assert_code_lines(
            code_lines("npm_version_of("),
            &[
                (
                    "update/mod.rs",
                    "fn npm_version_of(target: &Target, prefix: &str, edge: &Edge) -> Option<Exact3> {",
                ),
                (
                    "update/mod.rs",
                    "let mut npm = |target: &Target, prefix: &str| npm_version_of(target, prefix, edge);",
                ),
            ],
        );
        assert_code_lines(
            code_lines("Lookups::new("),
            &[(
                "update/mod.rs",
                "let lookups = Lookups::new(&mut vuln_net, facts::CAP, std::time::Instant::now);",
            )],
        );
        // 조각의 문서는 그 보안 조회(60초 하나)로 받는다: 받는 함수와 그것을 부르는 한 줄뿐이다.
        assert_code_lines(
            code_lines("piece_ready_at("),
            &[
                (
                    "update/facts.rs",
                    "pub fn piece_ready_at(&mut self, name: &str, version: Exact3) -> Option<DateTime<Utc>> {",
                ),
                (
                    "update/mod.rs",
                    "|name: &str, version: Exact3| lookups.borrow_mut().piece_ready_at(name, version);",
                ),
            ],
        );
        // npm 레지스트리의 주소가 기본값인지는 주소 검사의 답 한 줄로만 채운다.
        assert_code_lines(
            code_lines("npm_source_is_default("),
            &[
                ("config.rs", "pub fn npm_source_is_default(&self) -> bool {"),
                (
                    "update/mod.rs",
                    "npm_default: sources.npm_source_is_default(),",
                ),
            ],
        );
        // 낱말 npm_default가 든 줄을 모두 글자까지 못 박는다: 그 값을 읽는 곳은 조각의 이름을 내보내도 되는지 보는 함수 하나이고, 예외와 적은 버전이 그것을 한 번씩 부른다.
        let mut lines = code_lines("npm_default");
        lines.retain(|(_, line)| {
            line.split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|word| word == "npm_default")
        });
        assert_code_lines(
            lines,
            &[
                (
                    "update/choose.rs",
                    "fn pieces_allowed(pieces: &[String], private: &[String], npm_default: bool) -> bool {",
                ),
                (
                    "update/choose.rs",
                    "if pieces_allowed(&own.pieces, held.private, held.rule.npm_default) =>",
                ),
                (
                    "update/choose.rs",
                    "if pieces_allowed(&own.pieces, private, rule.npm_default) =>",
                ),
                ("update/choose.rs", "pub npm_default: bool,"),
                ("update/choose.rs", "|| (npm_default"),
                ("update/mod.rs", "npm_default: parts.npm_default,"),
                (
                    "update/mod.rs",
                    "npm_default: sources.npm_source_is_default(),",
                ),
                ("update/mod.rs", "pub npm_default: bool,"),
            ],
        );
    }

    // start → gather_and_finish(): run_real과 같은 진짜 조회의 길이다.
    fn run_gather(
        rig: &Rig,
        req: Request,
        asks: &[gather::Ask],
        late: &dyn Fn() -> bool,
    ) -> Gathered {
        let load = || rig.load();
        let (edge, data) = (rig.edge(), rig.data_dir());
        let token_file = crate::net::token::beside(&rig.cfg_path());
        let env = Env {
            load: &load,
            edge: &edge,
            data_dir: &data,
            token_file: &token_file,
            now: now(),
        };
        match start(req, env) {
            Ok(started) => started.gather_and_finish(asks, late),
            Err(e) => panic!("시작하지 못했습니다: {e}"),
        }
    }

    // demo-book의 claude 2.1.97에 대해 물을 것. 보고서에 취약점 결과가 있다.
    fn claude_ask() -> gather::Ask {
        gather::Ask {
            source: ProgramSource::GithubRelease(crate::rules::program::CLAUDE_REPO.into()),
            installed: "2.1.97".into(),
            latest: Some("2.1.98".into()),
            fix: None,
            key: Some(PackageKey {
                ecosystem: crate::collect::lockfile::Ecosystem::Npm,
                name: crate::rules::program::CLAUDE_PACKAGE.into(),
                version: "2.1.97".into(),
            }),
            flagged: true,
            wait: pick::WAIT,
        }
    }

    fn printed(finished: &Finished) -> Vec<String> {
        finished.lines.iter().map(Line::printed).collect()
    }

    // 그 버전 하나만 묻는 묶음 물음에 그 번호들로 답한다. 꼭 한 번이다.
    fn osv_mock(server: &mut mockito::Server, version: &str, ids: &[&str]) -> mockito::Mock {
        let vulns: Vec<_> = ids
            .iter()
            .map(|id| serde_json::json!({"id": id, "modified": "2026-12-01T00:00:00Z"}))
            .collect();
        server
            .mock("POST", "/v1/querybatch")
            .match_body(mockito::Matcher::Json(serde_json::json!({"queries": [{
                "package": {"name": crate::rules::program::CLAUDE_PACKAGE, "ecosystem": "npm"},
                "version": version,
            }]})))
            .with_body(serde_json::json!({"results": [{"vulns": vulns}]}).to_string())
            .expect(1)
            .create()
    }

    // 사실 모으기와 고르기가 나온 날의 조회와 보안 조회를 하나씩 함께 쓴다: 같은 곳과 같은 열쇠를 묻는 요청은 한 번뿐이다.
    #[test]
    fn gathering_shares_the_dates_and_the_lookups_with_choosing() {
        let mut server = mockito::Server::new();
        let releases = dates_mock(&mut server, None, 200, 1);
        let installed = osv_mock(&mut server, "2.1.97", &["GHSA-demo-0001"]);
        // 모으기의 악성 물음과 고르기의 악성 거름이 같은 열쇠를 쓴다
        let usual = osv_mock(&mut server, "2.1.98", &[]);
        let detail = server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .with_body(r#"{"id":"GHSA-demo-0001","aliases":["CVE-2099-0001"]}"#)
            .expect(1)
            .create();
        let kev = server
            .mock("GET", "/")
            .with_body(r#"{"vulnerabilities":[{"cveID":"CVE-2099-0001"}]}"#)
            .expect(1)
            .create();
        let rig = Rig::new();
        rig.demo_at(&server.url());
        rig.claude("2.1.97");
        let got = run_gather(&rig, book_only(), &[claude_ask()], &|| false);
        let answer = &got.answers[0];
        assert_eq!(
            (answer.latest.as_deref(), answer.settled.as_deref()),
            (Some("2.1.98"), Some("2.1.98"))
        );
        assert_eq!(answer.at("2.1.98"), "2026-12-13T00:00:00Z".parse().ok());
        assert_eq!(answer.malice_of("2.1.98"), gather::Malice::Clean);
        assert_eq!(answer.exploited, Some(true));
        assert_eq!(printed(&got.finished.unwrap()), [UP_LINE]);
        for mock in [releases, installed, usual, detail, kev] {
            mock.assert();
        }
    }

    // 모으기는 모든 항목을 한 묶음으로 묻는다. 고를 대상이 아닌 항목의 답이 잘려 묶음 전체를 읽지 못해도,
    // 고르기는 자기 물음을 전처럼 따로 물어 같은 답을 받는다. 모은 답은 읽지 못함 그대로다.
    #[test]
    fn a_cut_answer_of_another_item_does_not_change_the_choice() {
        let mut server = mockito::Server::new();
        let releases = dates_mock(&mut server, None, 200, 1);
        let installed = osv_mock(&mut server, "2.1.97", &[]);
        let query = |name: &str, version: &str| serde_json::json!({"package": {"name": name, "ecosystem": "npm"}, "version": version});
        let together = server
            .mock("POST", "/v1/querybatch")
            .match_body(mockito::Matcher::Json(serde_json::json!({"queries": [
                query(crate::rules::program::CLAUDE_PACKAGE, "2.1.98"),
                query("demo-tool", "1.3.0"),
            ]})))
            .with_body(r#"{"results":[{},{"next_page_token":"demo-next"}]}"#)
            .expect(1)
            .create();
        let alone = osv_mock(&mut server, "2.1.98", &[]);
        let rig = Rig::new();
        rig.demo_at(&server.url());
        rig.claude("2.1.97");
        let other = gather::Ask {
            source: ProgramSource::Unknown,
            installed: "1.2.3".into(),
            latest: Some("1.3.0".into()),
            fix: None,
            key: Some(PackageKey {
                ecosystem: crate::collect::lockfile::Ecosystem::Npm,
                name: "demo-tool".into(),
                version: "1.2.3".into(),
            }),
            flagged: false,
            wait: pick::WAIT,
        };
        let got = run_gather(&rig, book_only(), &[claude_ask(), other], &|| false);
        assert_eq!(got.answers[0].malice_of("2.1.98"), gather::Malice::Unread);
        assert_eq!(got.answers[1].malice_of("1.3.0"), gather::Malice::Unread);
        assert_eq!(printed(&got.finished.unwrap()), [UP_LINE]);
        for mock in [releases, installed, together, alone] {
            mock.assert();
        }
    }

    #[test]
    fn gathering_works_without_an_allowed_item() {
        let mut server = mockito::Server::new();
        let releases = dates_mock(&mut server, None, 200, 1);
        let rig = Rig::new();
        rig.demo_at(&server.url());
        rig.claude("2.1.97");
        rig.edit(|c| c.items.iter_mut().for_each(|item| item.update = None));
        let got = run_gather(&rig, book_only(), &[claude_ask()], &|| false);
        assert_eq!(got.answers[0].settled.as_deref(), Some("2.1.98"));
        // 취약점 조회는 답을 읽지 못했다(모의 서버에 그 길이 없다)
        assert_eq!(got.answers[0].malice_of("2.1.98"), gather::Malice::Unread);
        assert_eq!(got.answers[0].exploited, None);
        let finished = got.finished.unwrap();
        assert!(finished.none_allowed && finished.lines.is_empty() && finished.error.is_none());
        assert!(!finished.sent && finished.notify_only == 1);
        releases.assert();
        // 장비에는 닿지 않았다
        assert!(rig.args().is_empty() && rig.ssh_calls().is_empty());
    }

    // 클라이언트를 짓지 못하면 물은 수만큼의 답이 모두 읽지 못함이고, 까닭이 끝에 실린다. 장비에는 닿지 않는다.
    #[test]
    fn a_client_that_cannot_be_built_leaves_every_answer_unread() {
        let rig = Rig::new();
        rig.demo();
        rig.claude("2.1.97");
        let load = || rig.load();
        let (edge, data) = (rig.edge(), rig.data_dir());
        let token_file = crate::net::token::beside(&rig.cfg_path());
        let env = Env {
            load: &load,
            edge: &edge,
            data_dir: &data,
            token_file: &token_file,
            now: now(),
        };
        let Ok(started) = start(book_only(), env) else {
            panic!("시작하지 못했습니다");
        };
        let asks = [claude_ask(), claude_ask()];
        let (answers, finished, chosen) =
            started.look_up_over(Err(anyhow::anyhow!("demo")), &asks, &|| false);
        assert_eq!(answers, vec![gather::Answer::default(); 2]);
        assert_eq!(answers[0].malice_of("2.1.98"), gather::Malice::Unread);
        assert!(chosen && finished.lines.is_empty() && !finished.sent);
        assert_eq!(finished.error.unwrap().to_string(), "demo");
        assert!(rig.args().is_empty() && record(&rig).is_none());
    }

    #[test]
    fn late_after_gathering_does_not_choose() {
        let mut server = mockito::Server::new();
        let releases = dates_mock(&mut server, None, 200, 1);
        let rig = Rig::new();
        rig.demo_at(&server.url());
        rig.claude("2.1.97");
        // 물을 것은 나온 날뿐이고, 그것을 읽은 뒤에 늦는다
        let dates_only = gather::Ask {
            key: None,
            flagged: false,
            ..claude_ask()
        };
        let got = run_gather(&rig, book_only(), &[dates_only], &|| releases.matched());
        assert_eq!(got.answers[0].settled.as_deref(), Some("2.1.98"));
        assert!(got.finished.is_none());
        assert!(rig.args().is_empty() && record(&rig).is_none());
        // 고를 대상이 없으면 늦어도 고르기는 끝난 것(빈 줄)이다. 물음은 하나도 나가지 않는다.
        rig.edit(|c| c.items.iter_mut().for_each(|item| item.update = None));
        let got = run_gather(&rig, book_only(), &[claude_ask()], &|| true);
        assert_eq!(got.answers[0].dates, None);
        assert_eq!(got.answers[0].malice_of("2.1.98"), gather::Malice::Unread);
        let finished = got.finished.unwrap();
        assert!(finished.none_allowed && finished.lines.is_empty());
        releases.assert();
    }

    #[test]
    fn finish_is_the_same_as_before_with_nothing_to_gather() {
        let mut server = mockito::Server::new();
        // 두 길에 한 번씩
        let releases = dates_mock(&mut server, None, 200, 2);
        let rig = Rig::new();
        rig.demo_at(&server.url());
        for gathering in [false, true] {
            rig.again("2.1.97");
            let finished = if gathering {
                let got = run_gather(&rig, book_only(), &[], &|| false);
                assert!(got.answers.is_empty());
                got.finished.unwrap()
            } else {
                run_real(&rig, book_only()).finished
            };
            assert_eq!(
                outcome(&finished, false),
                (vec![UP_UNVERIFIED.to_string()], None, 0),
                "{gathering}"
            );
            assert!(finished.sent);
        }
        // 고를 대상도 물을 것도 없으면 아무 데도 묻지 않고 끝난다
        rig.edit(|c| c.items.iter_mut().for_each(|item| item.update = None));
        for finished in [
            run_real(&rig, book_only()).finished,
            run_gather(&rig, book_only(), &[], &|| true)
                .finished
                .unwrap(),
        ] {
            assert!(finished.none_allowed && finished.lines.is_empty() && !finished.sent);
        }
        releases.assert();
    }
}
