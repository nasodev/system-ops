//! 읽은 줄마다 올릴지와 그 까닭을 정합니다(설계 6.5의 2. 고르기). 순수 함수이고 나온 날 목록과 취약점의 사실,
//! npm 쪽의 세 답(선택 꾸러미, 장비의 npm, 조각이 올라온 때)은 부르는 쪽이 넘깁니다.
//! 평소 버전은 `pick`이 고르고, 3일 대기의 보안 예외는 `exception`의 판정을 그대로 따릅니다. 닫힌 예외는 평소의 올리기를 막지 않습니다.

use chrono::{DateTime, SubsecRound, Utc};

use crate::collect::lockfile::{PackageKey, matches_private_pattern};
use crate::reach::ProgramOutcome;
use crate::reach::classify::MODULES;
use crate::report::Install;
use crate::rules::program::{
    CLAUDE_REPO, Method, ProgramSource, ProgramSources, Upgrade, install_row, is_daemon,
    vuln_key_of,
};
use crate::update::dates::DatesProblem;
use crate::update::exception::{
    Asking, Exception, Fact, Input, MIN_AGE, Usual, Why, considered, decide, wanted,
};
use crate::update::line::{Blocked, Closed, Note, Skip};
use crate::update::pick::{Picked, WAIT, pick};
use crate::update::version::{Candidate, Exact3, Optional, Own};

/// npm 전역의 예외를 여는(그리고 72시간이 안 된 적은 버전을 올리는) 장비의 npm의 아래.
pub const NPM_FLOOR: Exact3 = Exact3 {
    major: 11,
    minor: 17,
    patch: 0,
};

/// 읽기에서 온 줄 하나.
pub struct Seen<'a> {
    /// 항목 이름.
    pub name: &'a str,
    pub outcome: &'a ProgramOutcome,
    /// 장비가 답한 실제 경로. UTF-8로 읽혔고 `--version`의 두 흐름이 함께 온 줄에만 `Some`.
    pub real: Option<&'a str>,
    /// 깔린 버전에 꼬리가 붙었는가. 붙었으면 ⑤에서 견줄 수 없다(설계가 맡긴 것 결정 19).
    pub tail: bool,
}

/// 올리는 줄이 장비로 보낼 값. Claude 설치 프로그램은 `package`, `prefix`, `before`가 빈 글이다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Go {
    pub from: String,
    pub to: Exact3,
    pub method: Method,
    pub package: String,
    pub prefix: String,
    pub before: String,
    /// 3일 대기의 보안 예외로 고른 버전인가.
    pub exception: bool,
    /// `NpmException`의 줄이 나이 검사에서 함께 뺄 조각의 이름. 다른 줄이거나 조각이 없으면 비어 있다.
    pub pieces: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    Go(Go),
    Skip(Skip),
    Blocked(Blocked),
}

/// 사실을 묻는 함수의 꼴. 둘째 인자는 등급까지 셀 것인가다.
pub type FactsAsk<'a> = dyn FnMut(&[PackageKey], bool) -> Vec<Fact<Exact3>> + 'a;

/// 고르기가 넘겨받는 조회.
pub struct Asks<'a> {
    pub dates: &'a mut dyn FnMut(&ProgramSource) -> Result<Vec<Candidate>, DatesProblem>,
    /// 열쇠마다의 사실(같은 길이, 같은 차례).
    pub facts: &'a mut FactsAsk<'a>,
    /// 그 곳의 그 버전의 선택 꾸러미: 없음, 모두 자기 것(별칭과 조각), 그 밖(남의 것이 있음, 32개를 넘음, 읽지 못함). 이미 읽은 문서로 답한다.
    pub optional: &'a mut dyn FnMut(&ProgramSource, Exact3) -> Optional,
    /// 이 장비에서 그 꾸러미 폴더의 올리기가 쓸 npm의 판. 읽지 못하면 `None`.
    pub npm: &'a mut dyn FnMut(&str) -> Option<Exact3>,
    /// 그 조각의 그 버전이 올라온 때(보안 조회로 이번 실행에서 받는다). 읽지 못하면 None.
    pub pieces: &'a mut dyn FnMut(&str, Exact3) -> Option<DateTime<Utc>>,
}

/// 예외를 여는 조건 가운데 부르는 쪽이 아는 셋. 기본값은 따지지 않음이다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rule {
    /// 취약점 조회의 두 주소가 기본값인가.
    pub trusted: bool,
    /// 이 항목의 예외 시도가 쉬는 중인가.
    pub resting: bool,
    /// npm 레지스트리의 주소가 기본값인가. 조각이 있을 때만 본다.
    pub npm_default: bool,
}

/// 고른 답과 그 줄의 꼬리.
#[derive(Debug, PartialEq, Eq)]
pub struct Chosen {
    pub choice: Choice,
    pub note: Note,
}

impl From<Choice> for Chosen {
    // 꼬리가 없는 답이다: 예외를 따지기 전에 끝난 답이거나, 판정 뒤에 올릴 버전이 악성으로 알려져 건너뛰는 답이다.
    fn from(choice: Choice) -> Chosen {
        Chosen {
            choice,
            note: Note::default(),
        }
    }
}

/// ②~④를 지난 줄의 값: 고른 읽는 곳, 올리는 방법, 꾸러미 이름과 꾸러미 폴더. Claude 설치 프로그램은 뒤의 둘이 빈 글이다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fitted {
    pub source: ProgramSource,
    pub method: Method,
    pub package: String,
    pub prefix: String,
}

/// 걸린 까닭. `fit`은 ②~④의 것만 내고, `choose`와 `choose_named`는 이것을 그대로 `Choice::Skip`과 `Choice::Blocked`로 돌려준다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unfit {
    Skip(Skip),
    Blocked(Blocked),
}

/// `choose`의 ②~④ 그대로다(데몬, 설치 방법 표, 읽는 곳, npm의 꾸러미 이름과 꾸러미 폴더). `install`은 읽기가 가른 설치 방법,
/// `real`은 장비가 답한 실제 경로다. 보고서의 "올릴 수 있는 줄"의 칸도 이 함수로 채워, 화면이 안내한 명령이 `update`에서 거절되지 않게 한다.
pub fn fit(
    name: &str,
    install: &Install,
    real: &str,
    homes: [&str; 2],
    sources: &ProgramSources,
) -> Result<Fitted, Unfit> {
    // ② 데몬, 표에서 올리는 줄인가.
    let kind = install.kind;
    let picked = sources.pick(name, Some(kind));
    if is_daemon(name, &picked) {
        return Err(Unfit::Skip(Skip::Daemon));
    }
    let row = install_row(kind);
    let Upgrade::Run(method) = row.upgrade else {
        return Err(Unfit::Skip(Skip::Method(row.name)));
    };
    // 설치 방법 표는 `NpmException`을 내지 않는다(예외의 줄이지 표의 줄이 아니다). 아래의 갈래에서는 빠뜨리지 않게 `NpmGlobal`과 묶는다.
    // ③ 읽는 곳이 깔린 것의 배포처인가. 비공개 이름(Unknown)도 여기서 걸린다.
    let detail = install.detail.as_deref();
    let same_source = match (method, &picked) {
        (Method::ClaudeNative, ProgramSource::GithubRelease(repo)) => repo == CLAUDE_REPO,
        (Method::NpmGlobal | Method::NpmException, ProgramSource::Npm(package)) => {
            Some(package.as_str()) == detail
        }
        _ => false,
    };
    if !same_source {
        return Err(Unfit::Skip(Skip::OtherSource));
    }
    // ④ (npm) 꾸러미 이름과 꾸러미 폴더.
    let (package, prefix) = match method {
        Method::ClaudeNative => (String::new(), String::new()),
        Method::NpmGlobal | Method::NpmException => {
            let package = detail.unwrap_or_default();
            if !npm_name_ok(package) {
                return Err(Unfit::Blocked(Blocked::BadValue));
            }
            let Some(prefix) = prefix_of(real).filter(|p| under_a_home(p, homes)) else {
                return Err(Unfit::Skip(Skip::OutsideHome));
            };
            (package.to_string(), prefix.to_string())
        }
    };
    Ok(Fitted {
        source: picked,
        method,
        package,
        prefix,
    })
}

// ①~⑤를 지난 줄의 값. `choose`와 `choose_named`가 함께 쓴다.
struct Ready<'a> {
    // 깔린 버전의 글과 견줄 수 있는 값.
    version: &'a str,
    installed: Exact3,
    install: &'a Install,
    fitted: Fitted,
}

// ①~⑤: 읽혔는가, ②~④(fit), 깔린 버전을 견줄 수 있는가. 아무것도 묻지 않는다.
fn ready<'a>(
    seen: &Seen<'a>,
    homes: [&str; 2],
    sources: &ProgramSources,
) -> Result<Ready<'a>, Unfit> {
    // ① 읽혔는가.
    let (version, place) = match seen.outcome {
        ProgramOutcome::Absent => return Err(Unfit::Blocked(Blocked::NotFound)),
        ProgramOutcome::Unread { .. } => return Err(Unfit::Blocked(Blocked::NoVersion)),
        ProgramOutcome::Version { version, place } => (version, place),
    };
    let Some(real) = seen.real else {
        return Err(Unfit::Blocked(Blocked::NoVersion));
    };
    // ②~④ 데몬, 설치 방법 표, 읽는 곳, 꾸러미 이름과 꾸러미 폴더(fit).
    let fitted = fit(seen.name, &place.install, real, homes, sources)?;
    // ⑤ 깔린 버전을 견줄 수 있는가. 꼬리가 붙은 버전은 꼬리를 뗀 수로 견주지 않는다.
    if seen.tail {
        return Err(Unfit::Blocked(Blocked::Incomparable));
    }
    let Some(installed) = Exact3::parse(version) else {
        return Err(Unfit::Blocked(Blocked::Incomparable));
    };
    Ok(Ready {
        version,
        installed,
        install: &place.install,
        fitted,
    })
}

impl Ready<'_> {
    // 이 줄을 to로 올릴 값. method는 Claude 줄이면 ClaudeNative, npm 전역이면 보통의 줄이나 예외의 줄이다.
    fn go(
        &self,
        to: Exact3,
        method: Method,
        exception: bool,
        pieces: Vec<String>,
        now: DateTime<Utc>,
    ) -> Go {
        Go {
            from: self.version.to_string(),
            to,
            method,
            package: self.fitted.package.clone(),
            prefix: self.fitted.prefix.clone(),
            before: match self.fitted.method {
                Method::ClaudeNative => String::new(),
                Method::NpmGlobal | Method::NpmException => before_of(now),
            },
            exception,
            pieces,
        }
    }

    // 이 줄의 올리는 방법. young은 72시간이 안 된 버전을 npm의 나이 검사에서 빼고 올리는가다.
    fn method(&self, young: bool) -> Method {
        match self.fitted.method {
            Method::ClaudeNative => Method::ClaudeNative,
            Method::NpmGlobal | Method::NpmException if young => Method::NpmException,
            Method::NpmGlobal | Method::NpmException => Method::NpmGlobal,
        }
    }
}

// ⑥ 나온 날 목록. 읽지 못하면 하지 못함이다.
fn dates_of(asks: &mut Asks<'_>, source: &ProgramSource) -> Result<Vec<Candidate>, Unfit> {
    (asks.dates)(source).map_err(|problem| {
        Unfit::Blocked(Blocked::Dates {
            limited: problem == DatesProblem::Limited,
        })
    })
}

impl From<Unfit> for Chosen {
    fn from(why: Unfit) -> Chosen {
        match why {
            Unfit::Skip(skip) => Choice::Skip(skip),
            Unfit::Blocked(blocked) => Choice::Blocked(blocked),
        }
        .into()
    }
}

/// 줄 하나를 차례대로 보고 처음 걸린 것을 답한다. 나온 날 목록은 ⑤까지 지난 줄에서만 꼭 한 번 묻고,
/// 취약점의 사실은 그 목록까지 읽은 줄에서만 묻는다: 고르기에 길어야 두 번이고, 예외 버전에 자기 선택 꾸러미가 있을 때만
/// 그것들의 악성 여부를 묻는 한 번이 더해진다. 선택 꾸러미와 장비의 npm, 조각이 올라온 때는 예외가 열리려는 npm 전역 줄에서만 묻는다.
pub fn choose(
    seen: &Seen,
    homes: [&str; 2],
    sources: &ProgramSources,
    private: &[String],
    asks: &mut Asks<'_>,
    rule: Rule,
    now: DateTime<Utc>,
) -> Chosen {
    // npm의 `--before`는 초까지만 적으므로, 고르기와 `--before`가 같은 순간을 쓰게 처음에 초 아래를 버린다.
    let now = now.trunc_subsecs(0);
    // ①~⑤
    let row = match ready(seen, homes, sources) {
        Ok(row) => row,
        Err(why) => return why.into(),
    };
    let installed = row.installed;
    // ⑥ 나온 날 목록.
    let candidates = match dates_of(asks, &row.fitted.source) {
        Ok(list) => list,
        Err(why) => return why.into(),
    };
    // ⑦ 평소 버전.
    let (usual, waiting) = match pick(&candidates, installed, now) {
        Picked::Go(to) => (Some(to), None),
        Picked::Nothing { waiting } => (None, waiting),
    };
    // ⑧ 묻는 열쇠와 범위. 열쇠가 없는 항목(비공개 이름 등)은 묻지 않고, 주소가 기본값이 아니면 악성 거름만 묻는다. 방법은 보지 않는다.
    let key = vuln_key_of(seen.name, Some(row.install), row.version, sources, private);
    let asking = match &key {
        None => Asking::Nothing,
        Some(_) if rule.trusted => Asking::Exception,
        Some(_) => Asking::MaliciousOnly,
    };
    // ⑨ 사실. 고르기의 사실은 물을 것이 없을 때까지, 길어야 두 번 묻는다.
    // 예외 버전에 자기 선택 꾸러미가 있으면 ⑪에서 그것들의 악성 여부를 묻는 한 번이 더해진다.
    let list: Vec<(Exact3, DateTime<Utc>)> = candidates.iter().map(|c| (c.version, c.at)).collect();
    let input = Input {
        installed: &installed,
        list: &list,
        usual: usual.as_ref(),
        facts: &[],
        asking,
        now,
        wait: WAIT,
        min_age: MIN_AGE,
    };
    let mut facts: Vec<(Exact3, Fact<Exact3>)> = Vec::new();
    if let Some(key) = &key {
        for _ in 0..2 {
            let input = Input {
                facts: &facts,
                ..input
            };
            let versions = wanted(&input);
            if versions.is_empty() {
                break;
            }
            let answers = ask_facts(asks, key, &versions, considered(&input));
            facts.extend(versions.into_iter().zip(answers));
        }
    }
    // ⑩ 평소 쪽과 예외 쪽을 함께 정한다.
    let verdict = decide(&Input {
        facts: &facts,
        ..input
    });
    // ⑪ 답. 조각의 이름은 열린 예외의 npm 줄에만 실린다. 평소 버전과 Claude 줄은 늘 빈 목록이다.
    let go = |to: Exact3, exception: bool, pieces: Vec<String>| {
        Choice::Go(row.go(to, row.method(exception), exception, pieces, now))
    };
    if verdict.usual == Usual::Malicious {
        return Choice::Skip(Skip::Malicious).into();
    }
    let closed = match verdict.exception {
        Exception::Open(to) => {
            let opened = match &key {
                Some(key) => {
                    let held = Held {
                        key,
                        private,
                        rule,
                        now,
                    };
                    held_back(asks, &row.fitted, to, &held)
                }
                // 열쇠가 없는 줄은 묻지 않으므로 예외가 열리지 않는다. 그래도 여기에 닿으면 묻지 못한 것으로 닫는다.
                None => Err(Closed::Unread),
            };
            match opened {
                Ok(pieces) => {
                    return Chosen {
                        choice: go(to, true, pieces),
                        note: Note {
                            exception: true,
                            ..Note::default()
                        },
                    };
                }
                Err(why) => Some(why),
            }
        }
        Exception::Closed(why) => closed_of(why),
    };
    let (choice, unverified) = match (verdict.usual, usual) {
        (Usual::Go { unverified }, Some(to)) => (go(to, false, Vec::new()), unverified),
        _ => (
            Choice::Skip(Skip::NoNewer {
                waiting: waiting.map(|(version, at)| (version.to_string(), at)),
            }),
            false,
        ),
    };
    Chosen {
        choice,
        note: Note {
            exception: false,
            closed,
            unverified,
            named: false,
        },
    }
}

/// 버전을 적어 시킨 줄 하나(`--to`).
pub struct Named<'a> {
    pub seen: &'a Seen<'a>,
    /// 적은 글 그대로. `숫자.숫자.숫자` 꼴이 아니면 판 목록에 없는 것과 같다.
    pub to: &'a str,
}

/// 적은 버전 하나만 보고 처음 걸린 것을 답한다. 버전을 고르지 않고, 급한 취약점도 예외의 쉼(`rule.resting`)도 보지 않는다.
/// 나온 지 72시간이 지났으면 보통의 줄이고, 안 됐으면 꼬리가 붙고 npm 전역은 나이 검사에서 빼는 줄로 간다.
/// 악성으로 알려진 것과 악성 여부를 읽지 못한 것은 나온 때와 상관없이 올리지 않는다.
pub fn choose_named(
    named: &Named,
    homes: [&str; 2],
    sources: &ProgramSources,
    private: &[String],
    asks: &mut Asks<'_>,
    rule: Rule,
    now: DateTime<Utc>,
) -> Chosen {
    // `choose`와 같은 순간을 쓰게 초 아래를 버린다.
    let now = now.trunc_subsecs(0);
    match named_go(named, homes, sources, private, asks, rule, now) {
        Ok((go, young)) => Chosen {
            choice: Choice::Go(go),
            note: Note {
                named: young,
                ..Note::default()
            },
        },
        Err(why) => why.into(),
    }
}

// choose_named의 속이다. 답은 올릴 값과, 그 버전이 나온 지 72시간이 안 됐는가다. now는 초 아래를 버린 지금이다.
fn named_go(
    named: &Named,
    homes: [&str; 2],
    sources: &ProgramSources,
    private: &[String],
    asks: &mut Asks<'_>,
    rule: Rule,
    now: DateTime<Utc>,
) -> Result<(Go, bool), Unfit> {
    // 1. `choose`의 ①~⑤.
    let row = ready(named.seen, homes, sources)?;
    // 2. 꼴과 높이. 이미 깔린 버전을 조회의 한도 때문에 하지 못함으로 답하지 않게 나온 날보다 먼저 본다.
    let Some(to) = Exact3::parse(named.to) else {
        return Err(Unfit::Skip(Skip::NotListed));
    };
    if to <= row.installed {
        return Err(Unfit::Skip(Skip::NotHigher));
    }
    // 악성 여부를 묻는 열쇠. 열쇠가 없는 항목(비공개 이름 등)은 묻지 않는다.
    let key = vuln_key_of(
        named.seen.name,
        Some(row.install),
        row.version,
        sources,
        private,
    );
    // 3. 나온 날 목록. 같은 버전이 여러 번 실렸으면 가장 늦은 때로 본다.
    let candidates = match dates_of(asks, &row.fitted.source) {
        Ok(list) => list,
        // 처리 봇은 이 끝에서 급하면 자기 명령으로 깐다. 알려진 악성이면 그렇게 답해 어떤 방법으로도 깔지 않게 한다.
        // 읽지 못했거나 깨끗하면 나온 날의 답 그대로다. 조각은 나온 날의 목록 없이 정할 수 없어 묻지 않는다.
        Err(why) => {
            return Err(match main_malice(asks, key.as_ref(), to) {
                Malice::Known => Unfit::Skip(Skip::Malicious),
                Malice::Unread | Malice::Clean => why,
            });
        }
    };
    let listed = candidates.iter().filter(|c| c.version == to);
    let Some(at) = listed.map(|c| c.at).max() else {
        return Err(Unfit::Skip(Skip::NotListed));
    };
    if at > now {
        return Err(Unfit::Skip(Skip::NotYetOut));
    }
    // 4. 본체의 악성 여부.
    match main_malice(asks, key.as_ref(), to) {
        Malice::Known => return Err(Unfit::Skip(Skip::Malicious)),
        Malice::Unread => return Err(Unfit::Blocked(Blocked::Unverified)),
        Malice::Clean => {}
    }
    // 5. 72시간이 지났으면 보통의 줄이다. 나이 검사를 풀지 않으므로 선택 꾸러미와 npm의 판을 묻지 않는다.
    let young = at + WAIT > now;
    // 6. 안 됐으면 npm 전역만 조건을 더 본다.
    let pieces = match row.fitted.method {
        Method::NpmGlobal | Method::NpmException if young => {
            named_pieces(asks, &row.fitted, to, key.as_ref(), private, rule, now)?
        }
        Method::ClaudeNative | Method::NpmGlobal | Method::NpmException => Vec::new(),
    };
    Ok((row.go(to, row.method(young), false, pieces, now), young))
}

// 적은 버전의 본체의 악성 여부. 등급은 세지 않으므로 조회의 주소를 보지 않는다. 열쇠가 없으면 묻지 않고, 걸린 것이 없는 것으로 답한다.
fn main_malice(asks: &mut Asks<'_>, key: Option<&PackageKey>, to: Exact3) -> Malice {
    key.map_or(Malice::Clean, |key| {
        malice_of(&ask_facts(asks, key, &[to], false))
    })
}

// 72시간이 안 된 적은 버전을 npm의 나이 검사에서 빼고 올려도 되는가. 되면 함께 뺄 조각의 이름들이다.
// 까닭을 가리는 차례가 `held_back`과 다르다: 장비의 npm은 맨 뒤에 본다. 먼저 보면 악성인 조각이 npm의 까닭에 가려진다.
fn named_pieces(
    asks: &mut Asks<'_>,
    fitted: &Fitted,
    to: Exact3,
    key: Option<&PackageKey>,
    private: &[String],
    rule: Rule,
    now: DateTime<Utc>,
) -> Result<Vec<String>, Unfit> {
    let pieces = match ((asks.optional)(&fitted.source, to), key) {
        (Optional::Absent, _) => Vec::new(),
        (Optional::Own(own), Some(key))
            if pieces_allowed(&own.pieces, private, rule.npm_default) =>
        {
            if !own_ready(asks, &own, to, now) {
                return Err(Unfit::Blocked(Blocked::PiecesNotReady));
            }
            match own_malice(asks, &own, key, to) {
                Malice::Known => return Err(Unfit::Skip(Skip::PieceMalicious)),
                Malice::Unread => return Err(Unfit::Blocked(Blocked::Unverified)),
                Malice::Clean => own.pieces,
            }
        }
        // 열쇠가 없으면 자기 것의 악성 여부를 물을 수 없으므로 확인할 수 없는 것이다.
        (Optional::Own(_) | Optional::Present | Optional::Unread, _) => {
            return Err(Unfit::Skip(Skip::NotOwnPieces));
        }
    };
    if (asks.npm)(&fitted.prefix).is_none_or(|npm| npm < NPM_FLOOR) {
        return Err(Unfit::Skip(Skip::OldNpm));
    }
    Ok(pieces)
}

// 예외 버전을 막을지 볼 때 고르기에서 넘겨받는 값: 본체를 물은 열쇠, 비공개 이름의 패턴, 부르는 쪽이 아는 조건,
// 그리고 고르기가 초 아래를 버린 지금이다.
struct Held<'x> {
    key: &'x PackageKey,
    private: &'x [String],
    rule: Rule,
    now: DateTime<Utc>,
}

// 고르기가 낸 예외 버전을 막는 까닭이거나, 막지 않으면 나이 검사에서 함께 뺄 조각의 이름들이다(조각이 없으면 빈 목록).
// 차례대로 보고 처음 걸린 것 하나로 닫는다. 앞에서 걸리면 뒤는 묻지 않는다. Claude 설치 프로그램은 ③만 본다.
//  ① 선택 꾸러미: 없거나 모두 자기 것(자기 이름의 별칭, 같은 scope의 조각)이어야 한다. 조각이 있으면 그 이름들을 내보내도 되어야 한다.
//     장비에도 망에도 닿지 않는다.
//  ② 장비의 npm이 아래 이상인가.
//  ③ 예외의 쉼.
//  ④ 자기 것이 모두 올라와 있는가: 별칭은 이미 읽은 문서로 먼저 보고, 조각은 이름마다 문서를 물어 걸린 첫 조각에서 멈춘다.
//     꼭 기대는 꾸러미나 선택 꾸러미가 딸린 것은 올라온 때가 없는 것으로 온다.
//  ⑤ 자기 것의 악성 여부를 한 번에, 등급 없이 묻는다. 급한 취약점은 따지지 않는다: 별칭의 버전은 예외 버전보다 낮게 읽혀
//     거기서 고친 것이 남아 보일 수 있다.
// 선택 꾸러미가 없으면 ④와 ⑤는 하지 않는다.
fn held_back(
    asks: &mut Asks<'_>,
    fitted: &Fitted,
    to: Exact3,
    held: &Held<'_>,
) -> Result<Vec<String>, Closed> {
    let own = match fitted.method {
        Method::ClaudeNative => None,
        Method::NpmGlobal | Method::NpmException => {
            // ①
            let own = match (asks.optional)(&fitted.source, to) {
                Optional::Absent => None,
                Optional::Own(own)
                    if pieces_allowed(&own.pieces, held.private, held.rule.npm_default) =>
                {
                    Some(own)
                }
                Optional::Own(_) | Optional::Present | Optional::Unread => {
                    return Err(Closed::Optional);
                }
            };
            // ②
            if (asks.npm)(&fitted.prefix).is_none_or(|npm| npm < NPM_FLOOR) {
                return Err(Closed::OldNpm);
            }
            own
        }
    };
    // ③
    if held.rule.resting {
        return Err(Closed::Resting);
    }
    let Some(own) = own else {
        return Ok(Vec::new());
    };
    // ④
    if !own_ready(asks, &own, to, held.now) {
        return Err(Closed::Optional);
    }
    // ⑤
    match own_malice(asks, &own, held.key, to) {
        Malice::Known => Err(Closed::FixNotClean),
        Malice::Unread => Err(Closed::Unread),
        Malice::Clean => Ok(own.pieces),
    }
}

// 자기 것이 모두 올라와 있는가: 올라온 때가 읽혔고 앞날이 아니어야 한다. 본체만 먼저 올라온 틈에 올리면 npm이 아직 없는 것을 조용히 뺀다.
// 별칭을 먼저 보고, 조각은 걸린 첫 이름에서 멈춘다.
fn own_ready(asks: &mut Asks<'_>, own: &Own, to: Exact3, now: DateTime<Utc>) -> bool {
    let published = |at: Option<DateTime<Utc>>| at.is_some_and(|at| at <= now);
    own.aliases.iter().all(|alias| published(alias.at))
        && own
            .pieces
            .iter()
            .all(|name| published((asks.pieces)(name, to)))
}

// 자기 것의 악성 여부를 한 번에, 등급 없이 묻는다. 별칭은 (본체의 이름, 별칭의 버전)으로, 조각은 (조각의 이름, 올릴 버전)으로 묻는다.
fn own_malice(asks: &mut Asks<'_>, own: &Own, key: &PackageKey, to: Exact3) -> Malice {
    let keys: Vec<PackageKey> = own
        .aliases
        .iter()
        .map(|alias| PackageKey {
            version: alias.version.clone(),
            ..key.clone()
        })
        .chain(own.pieces.iter().map(|name| PackageKey {
            ecosystem: key.ecosystem,
            name: name.clone(),
            version: to.to_string(),
        }))
        .collect();
    malice_of(&ask_keys(asks, &keys, false))
}

// 물은 것들의 악성 여부: 하나라도 악성으로 알려짐, 하나라도 읽지 못함, 모두 기록이 없음.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Malice {
    Known,
    Unread,
    Clean,
}

// 악성과 읽지 못함이 함께 있으면 악성이다.
fn malice_of(answers: &[Fact<Exact3>]) -> Malice {
    let malicious = |fact: &Fact<Exact3>| {
        matches!(
            fact,
            Fact::Ungraded { malicious: true }
                | Fact::Graded {
                    malicious: true,
                    ..
                }
        )
    };
    if answers.iter().any(malicious) {
        Malice::Known
    } else if answers.contains(&Fact::Unread) {
        Malice::Unread
    } else {
        Malice::Clean
    }
}

// 열쇠들을 한 번에 묻는다. 돌아온 수가 물은 수와 다르면 어느 답이 어느 열쇠의 것인지 모르므로 모두 읽지 못한 것이다.
fn ask_keys(asks: &mut Asks<'_>, keys: &[PackageKey], grade: bool) -> Vec<Fact<Exact3>> {
    let answers = (asks.facts)(keys, grade);
    if answers.len() == keys.len() {
        answers
    } else {
        vec![Fact::Unread; keys.len()]
    }
}

// 열쇠의 버전만 바꿔 묻는다.
fn ask_facts(
    asks: &mut Asks<'_>,
    key: &PackageKey,
    versions: &[Exact3],
    grade: bool,
) -> Vec<Fact<Exact3>> {
    let keys: Vec<PackageKey> = versions
        .iter()
        .map(|version| PackageKey {
            version: version.to_string(),
            ..key.clone()
        })
        .collect();
    ask_keys(asks, &keys, grade)
}

// 닫힌 까닭을 줄의 꼬리로. 따지지 않았거나, 여는 등급이 없거나, 평소 버전으로 충분하면 꼬리가 없다.
fn closed_of(why: Why) -> Option<Closed> {
    match why {
        Why::NotConsidered | Why::NotNeeded | Why::UsualIsEnough => None,
        Why::Unread => Some(Closed::Unread),
        Why::InstalledMalicious => Some(Closed::InstalledMalicious),
        Why::NoFix => Some(Closed::NoFix),
        Why::FixNotClean => Some(Closed::FixNotClean),
    }
}

/// npm의 `--before=<T>`에 넣을 때: 고를 때 쓴 순간에서 72시간 앞(UTC, `YYYY-MM-DDTHH:MM:SSZ`).
pub fn before_of(now: DateTime<Utc>) -> String {
    (now - WAIT).format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// 장비로 보내도 되는 npm 꾸러미 이름인가. 영문 소문자·숫자로 시작하는 이름이나 `@범위/이름`이고
/// `/`로 나눈 토막의 글자는 소문자·숫자·`.`·`_`·`-`, 모두 214자까지.
pub fn npm_name_ok(name: &str) -> bool {
    fn piece(text: &str) -> bool {
        text.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && text.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
            })
    }
    if name.len() > 214 {
        return false;
    }
    match name.strip_prefix('@') {
        Some(rest) => rest
            .split_once('/')
            .is_some_and(|(scope, base)| piece(scope) && piece(base)),
        None => piece(name),
    }
}

// 조각의 이름을 밖으로 내보내고 나이 검사에서 빼도 되는가. 조각이 없으면 주소를 보지 않는다.
// 이름 하나라도 이름 검사를 지나지 못하거나 비공개 이름의 패턴에 걸리면 전부 거짓이다.
fn pieces_allowed(pieces: &[String], private: &[String], npm_default: bool) -> bool {
    pieces.is_empty()
        || (npm_default
            && pieces
                .iter()
                .all(|name| npm_name_ok(name) && !matches_private_pattern(name, private)))
}

/// 꾸러미 폴더 `<P>`: 실제 경로에서 첫 `/lib/node_modules/`의 앞.
pub fn prefix_of(real: &str) -> Option<&str> {
    real.find(MODULES).map(|at| &real[..at])
}

/// `<P>`가 두 홈 가운데 하나와 같거나 그 아래인가. 견줌은 글자 그대로다. 홈이 빈 글이나 `/`이면 그 홈은 보지 않고,
/// `<P>`는 `/`로 시작하고 그 뒤의 조각에 빈 것·`.`·`..`이 없어야 한다.
pub fn under_a_home(prefix: &str, homes: [&str; 2]) -> bool {
    let Some(rest) = prefix.strip_prefix('/') else {
        return false;
    };
    if rest
        .split('/')
        .any(|piece| piece.is_empty() || piece == "." || piece == "..")
    {
        return false;
    }
    homes.iter().any(|home| {
        !home.is_empty()
            && *home != "/"
            && (prefix == *home
                || prefix
                    .strip_prefix(home)
                    .is_some_and(|tail| tail.starts_with('/')))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::lockfile::Ecosystem;
    use crate::config::{Config, DeviceEntry, ItemConfig, ItemKind};
    use crate::model::{DeviceKind, Scope};
    use crate::reach::Place;
    use crate::report::{Install, InstallKind as K, ProgramProblem};
    use crate::rules::program::INSTALL_TABLE;
    use crate::update::line::{Line, What};
    use crate::update::version::{Alias, npm_optional, npm_ready_at};
    use serde_json::{Value, json};
    use std::cell::RefCell;

    const HOMES: [&str; 2] = ["/opt/demo-home", "/data/opt/demo-home"];
    const CLAUDE: &str = "/opt/demo-home/.local/share/claude/versions/2.1.97";

    fn now() -> DateTime<Utc> {
        "2026-12-18T03:04:05Z".parse().unwrap()
    }

    fn old(version: &str) -> Candidate {
        Candidate {
            version: Exact3::parse(version).unwrap(),
            at: now() - chrono::Duration::days(5),
        }
    }

    // ProgramOutcome::Version { version, place: Place { file: real, real: Some(real), install: Install { kind, detail }, others: [] } }
    fn row(kind: K, detail: Option<&str>, version: &str, real: &str) -> ProgramOutcome {
        ProgramOutcome::Version {
            version: version.to_string(),
            place: Place {
                file: real.to_string(),
                real: Some(real.to_string()),
                install: Install {
                    kind,
                    detail: detail.map(String::from),
                },
                others: vec![],
            },
        }
    }

    // 장비 demo-book에 (이름, 읽는 곳) 항목을 둔 설정으로 지은 ProgramSources. private는 비공개 이름 패턴
    fn sources(listed: &[(&str, &str)], private: &[&str]) -> ProgramSources {
        let items = listed
            .iter()
            .map(|(name, source)| {
                let mut item = ItemConfig::new(ItemKind::Program, name);
                item.device = Some("demo-book".to_string());
                item.source = Some(source.to_string());
                item
            })
            .collect();
        let cfg = Config {
            devices: vec![DeviceEntry {
                name: "demo-book".to_string(),
                kind: DeviceKind::Pc,
                scope: Scope::Personal,
                ssh: None,
            }],
            this_device: Some("demo-book".to_string()),
            items,
            ..Config::default()
        };
        let private: Vec<String> = private.iter().map(|p| p.to_string()).collect();
        ProgramSources::from_items(&cfg, "demo-book", &private)
    }

    fn npm(pkg: &str, prefix: &str) -> (ProgramOutcome, String) {
        let real = format!("{prefix}/lib/node_modules/{pkg}/cli.js");
        (row(K::NpmGlobal, Some(pkg), "1.0.0", &real), real)
    }

    // choose를 부르고 (답, dates를 부른 수). dates는 answer를 돌려준다
    fn run(
        name: &str,
        outcome: &ProgramOutcome,
        real: Option<&str>,
        homes: [&str; 2],
        src: &ProgramSources,
        answer: Result<Vec<Candidate>, DatesProblem>,
    ) -> (Choice, usize) {
        let mut asked = 0;
        let mut dates = |_: &ProgramSource| {
            asked += 1;
            answer.clone()
        };
        let seen = Seen {
            name,
            outcome,
            real,
            tail: false,
        };
        let mut asks = Asks {
            dates: &mut dates,
            facts: &mut all_clean,
            optional: &mut no_optional,
            npm: &mut no_npm,
            pieces: &mut no_pieces,
        };
        let chosen = choose(&seen, homes, src, &[], &mut asks, Rule::default(), now());
        (chosen.choice, asked)
    }

    // 물은 것마다 깨끗하다고 답하는 조회
    fn all_clean(keys: &[PackageKey], _grade: bool) -> Vec<Fact<Exact3>> {
        keys.iter().map(|_| clean()).collect()
    }

    // 불리면 안 되는 세 물음: Claude 줄과 예외가 열리지 않은 줄은 선택 꾸러미도 npm도 묻지 않는다.
    // 조각이 올라온 때는 자기 조각이 있는 예외에서만 묻는다.
    fn no_optional(_: &ProgramSource, _: Exact3) -> Optional {
        panic!("선택 꾸러미를 물었다")
    }

    fn no_npm(_: &str) -> Option<Exact3> {
        panic!("장비의 npm을 물었다")
    }

    fn no_pieces(_: &str, _: Exact3) -> Option<DateTime<Utc>> {
        panic!("조각이 올라온 때를 물었다")
    }

    // 사실을 바꿔 넣어 Claude 줄 하나를 고른다(깔린 것은 2.1.97). 돌려주는 것: 답과, 물은 것(버전들, 등급을 세는가)의 차례.
    fn chosen_with(
        list: Vec<Candidate>,
        rule: Rule,
        private: &[&str],
        facts: &dyn Fn(&str, bool) -> Fact<Exact3>,
    ) -> (Chosen, Vec<(Vec<String>, bool)>) {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let private: Vec<String> = private.iter().map(|p| p.to_string()).collect();
        let mut asked = Vec::new();
        let mut dates = |_: &ProgramSource| Ok::<_, DatesProblem>(list.clone());
        let mut ask = |keys: &[PackageKey], grade: bool| -> Vec<Fact<Exact3>> {
            for key in keys {
                assert_eq!(
                    (key.ecosystem, key.name.as_str()),
                    (Ecosystem::Npm, "@anthropic-ai/claude-code")
                );
            }
            asked.push((keys.iter().map(|k| k.version.clone()).collect(), grade));
            keys.iter().map(|k| facts(&k.version, grade)).collect()
        };
        let seen = Seen {
            name: "claude",
            outcome: &claude,
            real: Some(CLAUDE),
            tail: false,
        };
        let mut asks = Asks {
            dates: &mut dates,
            facts: &mut ask,
            optional: &mut no_optional,
            npm: &mut no_npm,
            pieces: &mut no_pieces,
        };
        let src = sources(&[], &[]);
        let got = choose(&seen, HOMES, &src, &private, &mut asks, rule, now());
        (got, asked)
    }

    fn fresh(version: &str) -> Candidate {
        Candidate {
            version: Exact3::parse(version).unwrap(),
            at: now() - chrono::Duration::days(1),
        }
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

    const TRUSTED: Rule = Rule {
        trusted: true,
        resting: false,
        npm_default: true,
    };

    // 깔린 2.1.97과 평소 2.1.98에 닿고 2.1.99에서 고쳐진 권고(설계 5절의 2번)
    fn fixed_in_99(version: &str, _grade: bool) -> Fact<Exact3> {
        if version == "2.1.99" {
            clean()
        } else {
            open_to("2.1.99")
        }
    }

    // 평소 버전 2.1.98로 가는가(예외가 아님)
    fn goes_the_usual_way(got: &Chosen) -> bool {
        matches!(&got.choice, Choice::Go(go) if go.to.to_string() == "2.1.98" && !go.exception)
    }

    fn ok(list: &[&str]) -> Result<Vec<Candidate>, DatesProblem> {
        Ok(list.iter().map(|v| old(v)).collect())
    }

    // row(kind, detail, version, real)의 자리에서 설치 방법을 꺼낸다.
    fn install_of(outcome: &ProgramOutcome) -> Install {
        match outcome {
            ProgramOutcome::Version { place, .. } => place.install.clone(),
            other => panic!("자리가 있는 줄이 아닙니다: {other:?}"),
        }
    }

    #[test]
    fn fit_passes_the_two_methods_under_a_home() {
        let claude = Install {
            kind: K::ClaudeNative,
            detail: None,
        };
        assert_eq!(
            fit("claude", &claude, CLAUDE, HOMES, &sources(&[], &[])),
            Ok(Fitted {
                source: ProgramSource::GithubRelease(CLAUDE_REPO.to_string()),
                method: Method::ClaudeNative,
                package: String::new(),
                prefix: String::new()
            })
        );
        let (pkg, real) = npm("@demo/pkg", "/opt/demo-home/.npm-global");
        assert_eq!(
            fit(
                "demo-pkg",
                &install_of(&pkg),
                &real,
                HOMES,
                &sources(&[("demo-pkg", "npm:@demo/pkg")], &[])
            ),
            Ok(Fitted {
                source: ProgramSource::Npm("@demo/pkg".into()),
                method: Method::NpmGlobal,
                package: "@demo/pkg".into(),
                prefix: "/opt/demo-home/.npm-global".into()
            })
        );
    }

    #[test]
    fn fit_says_why_for_every_row_it_refuses() {
        let none = sources(&[], &[]);
        for r in INSTALL_TABLE
            .iter()
            .filter(|r| !matches!(r.upgrade, Upgrade::Run(_)))
        {
            let install = Install {
                kind: r.kind,
                detail: None,
            };
            assert_eq!(
                fit("demo-tool", &install, "/opt/demo-home/x", HOMES, &none),
                Err(Unfit::Skip(Skip::Method(r.name)))
            );
        }
        let (pm2, real) = npm("pm2", "/opt/demo-home/.npm-global");
        assert_eq!(
            fit(
                "pm2",
                &install_of(&pm2),
                &real,
                HOMES,
                &sources(&[("pm2", "npm:pm2")], &[])
            ),
            Err(Unfit::Skip(Skip::Daemon))
        );
        let (other, real) = npm("demo-pkg", "/opt/demo-home/.npm-global");
        assert_eq!(
            fit(
                "demo-pkg",
                &install_of(&other),
                &real,
                HOMES,
                &sources(&[("demo-pkg", "npm:demo-other")], &[])
            ),
            Err(Unfit::Skip(Skip::OtherSource))
        );
        let (far, real) = npm("demo-pkg", "/usr/local");
        assert_eq!(
            fit(
                "demo-pkg",
                &install_of(&far),
                &real,
                HOMES,
                &sources(&[("demo-pkg", "npm:demo-pkg")], &[])
            ),
            Err(Unfit::Skip(Skip::OutsideHome))
        );
        let (bad, real) = npm("Demo", "/opt/demo-home/.npm-global");
        assert_eq!(
            fit(
                "Demo",
                &install_of(&bad),
                &real,
                HOMES,
                &sources(&[("Demo", "npm:Demo")], &[])
            ),
            Err(Unfit::Blocked(Blocked::BadValue))
        );
    }

    // 표의 열여섯 줄마다, choose가 ②~④에서 내는 답(날을 묻지 않은 답)이 fit의 답과 같고, 날을 물었으면 fit이 지나보낸다.
    #[test]
    fn choose_and_fit_agree_on_every_install_kind() {
        let src = sources(&[("demo-pkg", "npm:demo-pkg")], &[]);
        let mut asked_rows = 0;
        for r in INSTALL_TABLE.iter() {
            let (name, outcome, real) = match r.kind {
                K::NpmGlobal => {
                    let (out, real) = npm("demo-pkg", "/opt/demo-home/.npm-global");
                    ("demo-pkg", out, real)
                }
                K::ClaudeNative => (
                    "claude",
                    row(r.kind, None, "1.0.0", CLAUDE),
                    CLAUDE.to_string(),
                ),
                _ => (
                    "demo-tool",
                    row(r.kind, None, "1.0.0", "/opt/demo-home/x"),
                    "/opt/demo-home/x".to_string(),
                ),
            };
            let fitted = fit(name, &install_of(&outcome), &real, HOMES, &src);
            match run(name, &outcome, Some(&real), HOMES, &src, ok(&[])) {
                (Choice::Skip(s), 0) => {
                    assert_eq!(fitted, Err(Unfit::Skip(s)), "{}", r.name)
                }
                (Choice::Blocked(b), 0) => {
                    assert_eq!(fitted, Err(Unfit::Blocked(b)), "{}", r.name)
                }
                (choice, 1) => {
                    assert_eq!(
                        choice,
                        Choice::Skip(Skip::NoNewer { waiting: None }),
                        "{}",
                        r.name
                    );
                    assert!(fitted.is_ok(), "{}: {fitted:?}", r.name);
                    asked_rows += 1;
                }
                other => panic!("{}: {other:?}", r.name),
            }
        }
        // 날을 묻는 줄은 표에서 올리는 두 방법(Claude 설치 프로그램, npm 전역)뿐이다.
        assert_eq!(asked_rows, 2);
    }

    #[test]
    fn an_unread_row_stops_first() {
        let unread = ProgramOutcome::Unread {
            problem: ProgramProblem::Failed,
            exit_code: Some(1),
            place: None,
        };
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let src = sources(&[], &[]);
        assert_eq!(
            run(
                "claude",
                &ProgramOutcome::Absent,
                None,
                HOMES,
                &src,
                ok(&[])
            ),
            (Choice::Blocked(Blocked::NotFound), 0)
        );
        assert_eq!(
            run("claude", &unread, None, HOMES, &src, ok(&[])),
            (Choice::Blocked(Blocked::NoVersion), 0)
        );
        assert_eq!(
            run("claude", &claude, None, HOMES, &src, ok(&[])),
            (Choice::Blocked(Blocked::NoVersion), 0)
        );
    }

    // 꼬리가 붙은 깔린 버전은 ⑤에서 견줄 수 없음으로 끝나고 나온 날을 묻지 않는다.
    #[test]
    fn an_installed_version_with_a_tail_is_incomparable_before_any_date_is_asked() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let src = sources(&[], &[]);
        let mut never = |_: &ProgramSource| -> Result<Vec<Candidate>, DatesProblem> {
            panic!("나온 날을 물었다")
        };
        let tailed = Seen {
            name: "claude",
            outcome: &claude,
            real: Some(CLAUDE),
            tail: true,
        };
        let mut asks = Asks {
            dates: &mut never,
            facts: &mut all_clean,
            optional: &mut no_optional,
            npm: &mut no_npm,
            pieces: &mut no_pieces,
        };
        assert_eq!(
            choose(&tailed, HOMES, &src, &[], &mut asks, Rule::default(), now()).choice,
            Choice::Blocked(Blocked::Incomparable)
        );
        // 꼬리가 없는 같은 줄은 지금과 같다(3일 지난 2.1.98로 올림).
        let plain = Seen {
            tail: false,
            ..tailed
        };
        let mut dates = |_: &ProgramSource| Ok::<_, DatesProblem>(vec![old("2.1.98")]);
        let mut asks = Asks {
            dates: &mut dates,
            facts: &mut all_clean,
            optional: &mut no_optional,
            npm: &mut no_npm,
            pieces: &mut no_pieces,
        };
        assert!(matches!(
            choose(&plain, HOMES, &src, &[], &mut asks, Rule::default(), now()).choice,
            Choice::Go(_)
        ));
    }

    // ②~④가 ⑤보다 먼저다. 꼬리가 붙어도 Homebrew 줄은 설치 방법으로 거절된다.
    #[test]
    fn a_method_that_cannot_be_upgraded_still_says_so_with_a_tail() {
        let real = "/opt/homebrew/Cellar/gh/2.83.0-rc.1/bin/gh";
        let brew = row(K::BrewFormula, Some("gh"), "2.83.0", real);
        let src = sources(&[], &[]);
        let mut never = |_: &ProgramSource| -> Result<Vec<Candidate>, DatesProblem> {
            panic!("나온 날을 물었다")
        };
        let seen = Seen {
            name: "gh",
            outcome: &brew,
            real: Some(real),
            tail: true,
        };
        let mut asks = Asks {
            dates: &mut never,
            facts: &mut all_clean,
            optional: &mut no_optional,
            npm: &mut no_npm,
            pieces: &mut no_pieces,
        };
        assert_eq!(
            choose(&seen, HOMES, &src, &[], &mut asks, Rule::default(), now()).choice,
            Choice::Skip(Skip::Method("Homebrew 포뮬러"))
        );
    }

    #[test]
    fn a_method_outside_the_table_is_skipped_with_its_name() {
        assert_eq!(
            run(
                "gh",
                &row(
                    K::BrewFormula,
                    Some("gh"),
                    "2.0.0",
                    "/opt/homebrew/Cellar/gh/2.0.0/bin/gh"
                ),
                Some("/x"),
                HOMES,
                &sources(&[], &[]),
                ok(&[])
            )
            .0,
            Choice::Skip(Skip::Method("Homebrew 포뮬러"))
        );
        for r in INSTALL_TABLE
            .iter()
            .filter(|r| !matches!(r.upgrade, Upgrade::Run(_)))
        {
            assert_eq!(
                run(
                    "demo-tool",
                    &row(r.kind, None, "1.0.0", "/opt/demo-home/x"),
                    Some("/opt/demo-home/x"),
                    HOMES,
                    &sources(&[], &[]),
                    ok(&[])
                ),
                (Choice::Skip(Skip::Method(r.name)), 0)
            );
        }
    }

    #[test]
    fn a_daemon_is_skipped_whatever_the_method() {
        let (pm2, real) = npm("pm2", "/opt/demo-home/.npm-global");
        assert_eq!(
            run(
                "pm2",
                &pm2,
                Some(&real),
                HOMES,
                &sources(&[("pm2", "npm:pm2")], &[]),
                ok(&["9.9.9"])
            ),
            (Choice::Skip(Skip::Daemon), 0)
        );
        // 표에서 올리지 않는 방법으로 깔렸어도 까닭은 데몬이다. 데몬은 표보다 먼저 본다.
        let brew = "/opt/homebrew/Cellar/pm2/5.0.0/bin/pm2";
        assert_eq!(
            run(
                "pm2",
                &row(K::BrewFormula, Some("pm2"), "5.0.0", brew),
                Some(brew),
                HOMES,
                &sources(&[], &[]),
                ok(&["9.9.9"])
            ),
            (Choice::Skip(Skip::Daemon), 0)
        );
        // 이름이 달라도 읽는 곳이 데몬의 것이면 데몬이다.
        let file = "/opt/demo-home/bin/demo-pm";
        assert_eq!(
            run(
                "demo-pm",
                &row(K::PlainFile, None, "5.0.0", file),
                Some(file),
                HOMES,
                &sources(&[("demo-pm", "npm:pm2")], &[]),
                ok(&["9.9.9"])
            ),
            (Choice::Skip(Skip::Daemon), 0)
        );
    }

    #[test]
    fn a_source_that_is_not_the_installed_one_is_skipped() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        assert_eq!(
            run(
                "claude",
                &claude,
                Some(CLAUDE),
                HOMES,
                &sources(&[("claude", "npm:demo")], &[]),
                ok(&[])
            )
            .0,
            Choice::Skip(Skip::OtherSource)
        );
        let (pkg, real) = npm("demo-pkg", "/opt/demo-home/.npm-global");
        assert_eq!(
            run(
                "demo-pkg",
                &pkg,
                Some(&real),
                HOMES,
                &sources(&[("demo-pkg", "npm:demo-other")], &[]),
                ok(&[])
            )
            .0,
            Choice::Skip(Skip::OtherSource)
        );
        assert_eq!(
            run(
                "demo-pkg",
                &pkg,
                Some(&real),
                HOMES,
                &sources(&[("demo-pkg", "npm:demo-pkg")], &["demo-"]),
                ok(&[])
            ),
            (Choice::Skip(Skip::OtherSource), 0)
        );
    }

    #[test]
    fn npm_outside_the_homes_is_skipped() {
        let src = sources(&[("demo-pkg", "npm:demo-pkg")], &[]);
        let at = |prefix: &str, homes: [&str; 2]| {
            let (pkg, real) = npm("demo-pkg", prefix);
            run("demo-pkg", &pkg, Some(&real), homes, &src, ok(&["1.0.1"])).0
        };
        for homes in [["", ""], ["/", "/"]] {
            assert_eq!(
                at("/opt/demo-home/.npm", homes),
                Choice::Skip(Skip::OutsideHome),
                "{homes:?}"
            );
        }
        for prefix in [
            "/opt/demo-home2/.npm",
            "/opt/demo-home/../x",
            "/opt/demo-home/./x",
            "/opt/demo-home//x",
            "",
            "/usr/local",
        ] {
            assert_eq!(
                at(prefix, HOMES),
                Choice::Skip(Skip::OutsideHome),
                "{prefix}"
            );
        }
        assert!(matches!(
            at("/data/opt/demo-home/.npm", HOMES),
            Choice::Go(_)
        ));
        assert!(matches!(at("/opt/demo-home", HOMES), Choice::Go(_)));
    }

    #[test]
    fn an_option_shaped_or_odd_package_name_never_goes() {
        let long = "a".repeat(215);
        // "demo pkg"는 항목의 읽는 곳 규칙(config::item::parse_source)이 받지 않아 ③에서 먼저 걸린다. 어느 쪽이든 조회 없이 가지 않는다.
        for (pkg, want) in [
            ("-x", Choice::Blocked(Blocked::BadValue)),
            ("Demo", Choice::Blocked(Blocked::BadValue)),
            ("demo pkg", Choice::Skip(Skip::OtherSource)),
            ("@demo", Choice::Blocked(Blocked::BadValue)),
            ("@demo/", Choice::Blocked(Blocked::BadValue)),
            (long.as_str(), Choice::Blocked(Blocked::BadValue)),
        ] {
            let real = format!("/opt/demo-home/.npm/lib/node_modules/{pkg}/cli.js");
            let out = row(K::NpmGlobal, Some(pkg), "1.0.0", &real);
            assert_eq!(
                run(
                    pkg,
                    &out,
                    Some(&real),
                    HOMES,
                    &sources(&[(pkg, &format!("npm:{pkg}"))], &[]),
                    ok(&["1.0.1"])
                ),
                (want, 0),
                "{pkg}"
            );
        }
        assert!(!npm_name_ok("demo pkg"));
        assert!(
            npm_name_ok("@demo/pkg")
                && npm_name_ok("demo.pkg_x-1")
                && npm_name_ok(&"a".repeat(214))
        );
    }

    // 방법 번호 3은 꾸러미 이름을 `--min-release-age-exclude=`의 값으로도 쓴다. npm은 그 값을 쉼표로 나눈 목록과 글롭으로 읽으므로,
    // 이름 검사가 그런 글자를 받으면 그 꾸러미가 기대는 것들의 3일까지 풀린다.
    #[test]
    fn a_name_that_could_widen_the_exclude_list_never_passes_the_name_check() {
        for name in [
            "*",
            "demo-*",
            "demo-?",
            "demo-[ab]",
            "demo-{tool,dep}",
            "!demo-tool",
            "demo-tool,demo-dep",
            "demo-tool, demo-dep",
            "demo-tool=1",
            "@demo/*",
            "@*/tool",
            "@demo/tool,@demo/tool-x",
        ] {
            assert!(!npm_name_ok(name), "{name}");
        }
        // 글자가 깨끗한 이름은 지금처럼 지나간다
        assert!(npm_name_ok("demo-tool") && npm_name_ok("@demo/tool-x"));
        // 받는 글자의 집합을 못 박는다(지금 동작 그대로, 0~255의 글자를 모두 돈다). 조각의 몸에 받는 글자는
        // 소문자·숫자·'.'·'_'·'-'뿐이고 조각의 첫 글자는 소문자·숫자뿐이다. 맨이름, 범위, 범위 뒤의 이름이 같은 집합이다.
        // ('@'은 이름의 맨 앞에서만, '/'는 범위와 이름 사이에서 한 번만 뜻을 가진다. 그 밖의 자리에서는 둘 다 받지 않는 글자다)
        for code in 0..=255u8 {
            let c = char::from(code);
            let body = c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-');
            let first = c.is_ascii_lowercase() || c.is_ascii_digit();
            assert_eq!(
                npm_name_ok(&format!("demo{c}tool")),
                body,
                "맨이름의 몸 {code}"
            );
            assert_eq!(
                npm_name_ok(&format!("@de{c}mo/tool")),
                body,
                "범위의 몸 {code}"
            );
            assert_eq!(
                npm_name_ok(&format!("@demo/to{c}ol")),
                body,
                "범위 뒤 이름의 몸 {code}"
            );
            assert_eq!(
                npm_name_ok(&format!("{c}demo")),
                first,
                "맨이름의 첫 글자 {code}"
            );
            assert_eq!(
                npm_name_ok(&format!("@{c}demo/tool")),
                first,
                "범위의 첫 글자 {code}"
            );
            assert_eq!(
                npm_name_ok(&format!("@demo/{c}tool")),
                first,
                "범위 뒤 이름의 첫 글자 {code}"
            );
        }
        // 길이의 위도 지금 그대로다: 214바이트까지
        assert!(npm_name_ok(&"a".repeat(214)) && !npm_name_ok(&"a".repeat(215)));
    }

    #[test]
    fn pieces_allowed_looks_at_every_name_and_the_address() {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let two = list(&["@demo/tool-plat", "@demo/tool-secret"]);
        assert!(pieces_allowed(&two, &[], true));
        assert!(!pieces_allowed(&two, &[], false));
        // P(@demo/tool)는 지나고 조각 하나만 걸리는 패턴. 대소문자는 가리지 않는다
        assert!(!pieces_allowed(&two, &list(&["@demo/tool-secret"]), true));
        assert!(!pieces_allowed(&two, &list(&["@DEMO/tool-s"]), true));
        assert!(pieces_allowed(&two, &list(&["@other/"]), true));
        // 조각이 없으면(별칭뿐) 주소를 보지 않는다
        assert!(pieces_allowed(&[], &list(&["@demo/"]), false));
        let long = format!("@demo/tool-{}", "a".repeat(204)); // 215자
        for odd in [
            "@demo/tool-*",
            "@demo/tool-a,b",
            "@demo/Tool-a",
            "@demo/tool-a\n",
            "",
            &long,
        ] {
            assert!(
                !pieces_allowed(&list(&["@demo/tool-plat", odd]), &[], true),
                "{odd:?}"
            );
        }
    }

    #[test]
    fn an_installed_version_that_is_not_three_parts_cannot_be_compared() {
        let claude = row(K::ClaudeNative, None, "2.1", CLAUDE);
        assert_eq!(
            run(
                "claude",
                &claude,
                Some(CLAUDE),
                HOMES,
                &sources(&[], &[]),
                ok(&["2.1.98"])
            ),
            (Choice::Blocked(Blocked::Incomparable), 0)
        );
    }

    #[test]
    fn dates_are_asked_only_for_rows_that_could_go() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let src = sources(&[], &[]);
        let rows = [
            (ProgramOutcome::Absent, None),
            (row(K::BrewFormula, Some("gh"), "2.0.0", "/x"), Some("/x")),
            (row(K::ClaudeNative, None, "2.1", CLAUDE), Some(CLAUDE)),
            (claude.clone(), Some(CLAUDE)),
            (claude, Some(CLAUDE)),
        ];
        let asked: usize = rows
            .iter()
            .map(|(out, real)| run("claude", out, *real, HOMES, &src, ok(&["2.1.98"])).1)
            .sum();
        assert_eq!(asked, 2);
    }

    #[test]
    fn dates_that_fail_block_the_row() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        for (problem, limited) in [(DatesProblem::Limited, true), (DatesProblem::Failed, false)] {
            assert_eq!(
                run(
                    "claude",
                    &claude,
                    Some(CLAUDE),
                    HOMES,
                    &sources(&[], &[]),
                    Err(problem)
                ),
                (Choice::Blocked(Blocked::Dates { limited }), 1)
            );
        }
    }

    #[test]
    fn nothing_newer_is_a_skip_with_the_waiting_one() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let young = Candidate {
            version: Exact3::parse("2.1.98").unwrap(),
            at: now() - chrono::Duration::days(1),
        };
        let want = Choice::Skip(Skip::NoNewer {
            waiting: Some(("2.1.98".to_string(), young.at + WAIT)),
        });
        assert_eq!(
            run(
                "claude",
                &claude,
                Some(CLAUDE),
                HOMES,
                &sources(&[], &[]),
                Ok(vec![young, old("2.1.97")])
            )
            .0,
            want
        );
        assert_eq!(
            run(
                "claude",
                &claude,
                Some(CLAUDE),
                HOMES,
                &sources(&[], &[]),
                ok(&["2.1.96"])
            )
            .0,
            Choice::Skip(Skip::NoNewer { waiting: None })
        );
    }

    #[test]
    fn a_row_that_goes_carries_the_values_to_send() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let go = Go {
            from: "2.1.97".into(),
            to: Exact3::parse("2.1.98").unwrap(),
            method: Method::ClaudeNative,
            package: "".into(),
            prefix: "".into(),
            before: "".into(),
            exception: false,
            pieces: vec![],
        };
        assert_eq!(
            run(
                "claude",
                &claude,
                Some(CLAUDE),
                HOMES,
                &sources(&[], &[]),
                ok(&["2.1.98"])
            )
            .0,
            Choice::Go(go)
        );
        let (pkg, real) = npm("@demo/pkg", "/opt/demo-home/.npm-global");
        let want = Go {
            from: "1.0.0".into(),
            to: Exact3::parse("1.0.1").unwrap(),
            method: Method::NpmGlobal,
            package: "@demo/pkg".into(),
            prefix: "/opt/demo-home/.npm-global".into(),
            before: before_of(now()),
            exception: false,
            pieces: vec![],
        };
        assert_eq!(
            run(
                "demo-pkg",
                &pkg,
                Some(&real),
                HOMES,
                &sources(&[("demo-pkg", "npm:@demo/pkg")], &[]),
                ok(&["1.0.1"])
            )
            .0,
            Choice::Go(want)
        );
    }

    #[test]
    fn picking_and_before_use_the_same_whole_second() {
        let t: DateTime<Utc> = "2026-12-18T03:04:05Z".parse().unwrap();
        let (pkg, real) = npm("demo-pkg", "/opt/demo-home/.npm-global");
        let src = sources(&[("demo-pkg", "npm:demo-pkg")], &[]);
        // 고르는 순간이 t + 900ms일 때, at에 나온 1.0.1 하나만 있는 목록으로 고른다
        let released_at = |at: DateTime<Utc>| {
            let mut dates = |_: &ProgramSource| {
                Ok::<_, DatesProblem>(vec![Candidate {
                    version: Exact3::parse("1.0.1").unwrap(),
                    at,
                }])
            };
            let seen = Seen {
                name: "demo-pkg",
                outcome: &pkg,
                real: Some(&real),
                tail: false,
            };
            let mut asks = Asks {
                dates: &mut dates,
                facts: &mut all_clean,
                optional: &mut no_optional,
                npm: &mut no_npm,
                pieces: &mut no_pieces,
            };
            let at = t + chrono::Duration::milliseconds(900);
            choose(&seen, HOMES, &src, &[], &mut asks, Rule::default(), at).choice
        };
        let half = t - WAIT + chrono::Duration::milliseconds(500);
        assert_eq!(
            released_at(half),
            Choice::Skip(Skip::NoNewer {
                waiting: Some(("1.0.1".to_string(), half + WAIT)),
            })
        );
        assert_eq!(
            released_at(t - WAIT),
            Choice::Go(Go {
                from: "1.0.0".into(),
                to: Exact3::parse("1.0.1").unwrap(),
                method: Method::NpmGlobal,
                package: "demo-pkg".into(),
                prefix: "/opt/demo-home/.npm-global".into(),
                before: "2026-12-15T03:04:05Z".into(),
                exception: false,
                pieces: vec![],
            })
        );
    }

    #[test]
    fn before_is_the_picking_instant_minus_72_hours() {
        assert_eq!(before_of(now()), "2026-12-15T03:04:05Z");
        assert_eq!(
            prefix_of("/p/lib/node_modules/a/lib/node_modules/b"),
            Some("/p")
        );
        assert_eq!(prefix_of("/p/bin/a"), None);
    }

    // 설계 5절의 2번: 예외 버전으로 곧바로 간다. 묻는 것은 두 번이고 열쇠는 깔린 꾸러미 이름이다.
    #[test]
    fn an_open_exception_goes_with_the_flag_and_asks_twice() {
        let list = vec![old("2.1.98"), fresh("2.1.99")];
        let (got, asked) = chosen_with(list, TRUSTED, &[], &fixed_in_99);
        assert_eq!(
            got,
            Chosen {
                choice: Choice::Go(Go {
                    from: "2.1.97".into(),
                    to: Exact3::parse("2.1.99").unwrap(),
                    method: Method::ClaudeNative,
                    package: "".into(),
                    prefix: "".into(),
                    before: "".into(),
                    exception: true,
                    pieces: vec![],
                }),
                note: Note {
                    exception: true,
                    closed: None,
                    unverified: false,
                    named: false
                },
            }
        );
        let versions = |list: &[&str]| list.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        // 열쇠의 이름과 생태계는 chosen_with가 물음마다 단언한다: npm, "@anthropic-ai/claude-code"
        assert_eq!(
            asked,
            [
                (versions(&["2.1.98", "2.1.97"]), true),
                (versions(&["2.1.99"]), true)
            ]
        );
    }

    // 까닭마다의 꼬리. 닫힌 예외는 평소의 올리기를 막지 않는다.
    #[test]
    fn a_closed_exception_goes_the_usual_way_with_its_reason() {
        let two = || vec![old("2.1.98"), fresh("2.1.99")];
        // clippy의 type_complexity를 피해 이름을 둔다
        type Case<'a> = (&'a dyn Fn(&str, bool) -> Fact<Exact3>, Option<Closed>, bool);
        let cases: [Case<'_>; 7] = [
            // 모두 읽지 못함(5절의 16번): 까닭도 읽지 못함이고 악성 여부도 확인하지 못함
            (&|_: &str, _: bool| Fact::Unread, Some(Closed::Unread), true),
            // KEV만 받지 못함(Review Focus 1)
            (
                &|_: &str, _: bool| Fact::Ungraded { malicious: false },
                Some(Closed::Unread),
                false,
            ),
            // 깔린 버전이 악성(6번)
            (
                &|v: &str, _: bool| {
                    if v == "2.1.97" {
                        Fact::Graded {
                            malicious: true,
                            fixes: vec![],
                            unknown: true,
                        }
                    } else {
                        clean()
                    }
                },
                Some(Closed::InstalledMalicious),
                false,
            ),
            // 고친 버전이 판 목록에 없음(13번): 권고는 2.1.100에서 고쳤다고 적음
            (
                &|v: &str, _: bool| {
                    if v == "2.1.99" {
                        clean()
                    } else {
                        open_to("2.1.100")
                    }
                },
                Some(Closed::NoFix),
                false,
            ),
            // 고친 버전 자신이 깨끗하지 않음(4번)
            (
                &|_: &str, _: bool| open_to("2.1.99"),
                Some(Closed::FixNotClean),
                false,
            ),
            // 여는 등급이 없음(9번), 평소 버전으로 충분(5번): 꼬리 없음
            (&|_: &str, _: bool| clean(), None, false),
            (
                &|v: &str, _: bool| {
                    if v == "2.1.97" {
                        open_to("2.1.98")
                    } else {
                        clean()
                    }
                },
                None,
                false,
            ),
        ];
        for (facts, closed, unverified) in cases {
            let (got, _) = chosen_with(two(), TRUSTED, &[], facts);
            assert!(goes_the_usual_way(&got), "{got:?}");
            assert_eq!(
                got.note,
                Note {
                    exception: false,
                    closed,
                    unverified,
                    named: false
                }
            );
        }
        // 평소 버전이 없으면 올릴 버전 없음의 줄에 까닭이 붙는다(3번)
        let (got, _) = chosen_with(vec![fresh("2.1.98")], TRUSTED, &[], &|_, _| Fact::Unread);
        assert!(matches!(
            got.choice,
            Choice::Skip(Skip::NoNewer { waiting: Some(_) })
        ));
        assert_eq!(
            got.note,
            Note {
                exception: false,
                closed: Some(Closed::Unread),
                unverified: false,
                named: false
            }
        );
    }

    // 설계 4.1의 8: 쉬는 중이면 닫고 같은 실행에서 평소대로 간다. 조회는 그 앞에 이미 끝났다.
    #[test]
    fn a_resting_exception_closes_last() {
        let rule = Rule {
            trusted: true,
            resting: true,
            npm_default: true,
        };
        let two = || vec![old("2.1.98"), fresh("2.1.99")];
        let (got, asked) = chosen_with(two(), rule, &[], &fixed_in_99);
        assert!(goes_the_usual_way(&got), "{got:?}");
        assert_eq!(got.note.closed, Some(Closed::Resting));
        assert_eq!(asked.len(), 2);
        // 다른 까닭이 먼저 걸리면 그 까닭이다(4.1의 차례에서 처음 걸린 것 하나)
        let (got, _) = chosen_with(two(), rule, &[], &|_, _| Fact::Unread);
        assert_eq!(got.note.closed, Some(Closed::Unread));
    }

    // 설계 5절의 7·14번: 평소 버전이 악성이면 아무것도 올리지 않고, 후보도 묻지 않고, 꼬리도 없다.
    #[test]
    fn a_malicious_usual_version_is_a_skip_without_a_note() {
        for rule in [TRUSTED, Rule::default()] {
            let (got, asked) =
                chosen_with(vec![old("2.1.98"), fresh("2.1.99")], rule, &[], &|v, _| {
                    if v == "2.1.98" {
                        Fact::Ungraded { malicious: true }
                    } else {
                        open_to("2.1.99")
                    }
                });
            assert_eq!(
                got,
                Chosen {
                    choice: Choice::Skip(Skip::Malicious),
                    note: Note::default()
                }
            );
            assert_eq!(asked.len(), 1);
        }
    }

    // 설계 5절의 11번과 4.3절: 주소가 기본값이 아니면 평소 버전의 악성 거름만 묻는다. 올릴 것이 없으면 묻지도 않는다.
    #[test]
    fn untrusted_addresses_ask_only_the_usual_version() {
        let only_98 = [(vec!["2.1.98".to_string()], false)];
        let two = vec![old("2.1.98"), fresh("2.1.99")];
        let (got, asked) = chosen_with(two, Rule::default(), &[], &fixed_in_99);
        assert!(goes_the_usual_way(&got), "{got:?}");
        assert_eq!(got.note, Note::default());
        assert_eq!(asked, only_98);
        // 읽지 못하면 평소대로 올리되 꼬리로 알린다
        let unread = |_: &str, _: bool| Fact::Unread;
        let (got, _) = chosen_with(vec![old("2.1.98")], Rule::default(), &[], &unread);
        assert!(goes_the_usual_way(&got), "{got:?}");
        assert_eq!(
            got.note,
            Note {
                exception: false,
                closed: None,
                unverified: true,
                named: false
            }
        );
        // 올릴 것이 없으면 아무것도 묻지 않는다
        let never = |_: &str, _: bool| -> Fact<Exact3> { panic!("물었다") };
        let (got, asked) = chosen_with(vec![fresh("2.1.98")], Rule::default(), &[], &never);
        assert!(asked.is_empty() && got.note == Note::default());
        // 주소가 기본값이어도 더 높은 버전이 없으면 평소 버전만, 등급 없이 묻는다(KEV를 받지 않는다)
        let (_, asked) = chosen_with(vec![old("2.1.98")], TRUSTED, &[], &|_, _| clean());
        assert_eq!(asked, only_98);
    }

    // 묻지 않는 항목(비공개 이름)은 예외도 악성 거름도 없고 꼬리도 없다.
    #[test]
    fn a_row_without_a_key_is_never_asked() {
        let two = vec![old("2.1.98"), fresh("2.1.99")];
        let never = |_: &str, _: bool| -> Fact<Exact3> { panic!("물었다") };
        let (got, asked) = chosen_with(two, TRUSTED, &["@anthropic-ai/"], &never);
        assert!(goes_the_usual_way(&got), "{got:?}");
        assert!(asked.is_empty() && got.note == Note::default());
    }

    // 조회가 물은 수와 다른 수를 답하면 물은 것 모두 읽지 못한 것이다.
    #[test]
    fn a_short_answer_from_the_lookup_is_read_as_unread() {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let seen = Seen {
            name: "claude",
            outcome: &claude,
            real: Some(CLAUDE),
            tail: false,
        };
        // 빈 답, 하나 모자란 답, 하나 남는 답
        for size in [0, 1, 3] {
            let two = vec![old("2.1.98"), fresh("2.1.99")];
            let mut dates = |_: &ProgramSource| Ok::<_, DatesProblem>(two.clone());
            let mut facts = |_: &[PackageKey], _: bool| vec![open_to("2.1.99"); size];
            let mut asks = Asks {
                dates: &mut dates,
                facts: &mut facts,
                optional: &mut no_optional,
                npm: &mut no_npm,
                pieces: &mut no_pieces,
            };
            let src = sources(&[], &[]);
            let got = choose(&seen, HOMES, &src, &[], &mut asks, TRUSTED, now());
            assert!(goes_the_usual_way(&got), "{size}: {got:?}");
            assert_eq!(
                got.note,
                Note {
                    exception: false,
                    closed: Some(Closed::Unread),
                    unverified: true,
                    named: false
                },
                "{size}"
            );
        }
    }

    const PREFIX: &str = "/opt/demo-home/.npm-global";

    // npm 전역 줄 하나를 고른 답과 물은 것들
    struct NpmRun {
        got: Chosen,
        asked: Vec<(Vec<String>, bool)>, // 사실을 물은 차례: (버전들, 등급을 세는가)
        optional_asked: Vec<String>,     // 선택 꾸러미를 물은 버전들
        npm_asked: Vec<String>,          // npm 판을 물은 꾸러미 폴더들
    }

    // npm 전역 줄 하나를 고른다: 이름 demo-pkg, 깔린 것 1.0.0, 읽는 곳 npm:demo-pkg, 꾸러미 폴더 PREFIX, 판 목록은 평소 1.0.1과 갓 나온 1.0.2다.
    fn chosen_npm(
        rule: Rule,
        facts: &dyn Fn(&str, bool) -> Fact<Exact3>,
        optional: Optional,
        npm_version: Option<&str>,
    ) -> NpmRun {
        let (pkg, real) = npm("demo-pkg", PREFIX);
        let src = sources(&[("demo-pkg", "npm:demo-pkg")], &[]);
        let seen = Seen {
            name: "demo-pkg",
            outcome: &pkg,
            real: Some(&real),
            tail: false,
        };
        let (mut asked, mut optional_asked, mut npm_asked) = (Vec::new(), Vec::new(), Vec::new());
        let mut dates =
            |_: &ProgramSource| Ok::<_, DatesProblem>(vec![old("1.0.1"), fresh("1.0.2")]);
        let mut ask = |keys: &[PackageKey], grade: bool| -> Vec<Fact<Exact3>> {
            for key in keys {
                assert_eq!(
                    (key.ecosystem, key.name.as_str()),
                    (Ecosystem::Npm, "demo-pkg")
                );
            }
            asked.push((keys.iter().map(|k| k.version.clone()).collect(), grade));
            keys.iter().map(|k| facts(&k.version, grade)).collect()
        };
        let mut has_optional = |source: &ProgramSource, version: Exact3| {
            assert_eq!(*source, ProgramSource::Npm("demo-pkg".into()));
            optional_asked.push(version.to_string());
            optional.clone()
        };
        let mut npm_of = |prefix: &str| {
            npm_asked.push(prefix.to_string());
            npm_version.map(|v| Exact3::parse(v).unwrap())
        };
        let mut asks = Asks {
            dates: &mut dates,
            facts: &mut ask,
            optional: &mut has_optional,
            npm: &mut npm_of,
            pieces: &mut no_pieces,
        };
        let got = choose(&seen, HOMES, &src, &[], &mut asks, rule, now());
        NpmRun {
            got,
            asked,
            optional_asked,
            npm_asked,
        }
    }

    // 깔린 1.0.0과 평소 1.0.1에 닿고 1.0.2에서 고쳐진 권고
    fn fixed_in_102(version: &str, _grade: bool) -> Fact<Exact3> {
        if version == "1.0.2" {
            clean()
        } else {
            open_to("1.0.2")
        }
    }

    // 설계 4.4절: npm 전역의 예외는 방법 번호 3으로 간다.
    #[test]
    fn an_open_npm_exception_goes_with_method_3() {
        let run = chosen_npm(TRUSTED, &fixed_in_102, Optional::Absent, Some("11.17.0"));
        assert_eq!(
            run.got,
            Chosen {
                choice: Choice::Go(Go {
                    from: "1.0.0".into(),
                    to: Exact3::parse("1.0.2").unwrap(),
                    method: Method::NpmException,
                    package: "demo-pkg".into(),
                    prefix: PREFIX.into(),
                    before: before_of(now()),
                    exception: true,
                    pieces: vec![],
                }),
                note: Note {
                    exception: true,
                    closed: None,
                    unverified: false,
                    named: false
                },
            }
        );
        assert_eq!(
            (run.optional_asked, run.npm_asked),
            (vec!["1.0.2".to_string()], vec![PREFIX.to_string()])
        );
        // 아래의 경계: 꼭 11.17.0이면 열리고 더 높아도 열린다
        assert_eq!(NPM_FLOOR, Exact3::parse("11.17.0").unwrap());
        let higher = chosen_npm(TRUSTED, &fixed_in_102, Optional::Absent, Some("99.0.0"));
        assert!(higher.got.note.exception);
    }

    // 설계 4.1의 차례 6 → 7 → 8. 처음 걸린 것 하나로 닫고 같은 실행에서 평소 버전(방법 번호 2)으로 간다.
    #[test]
    fn the_npm_conditions_close_in_order_and_the_usual_version_goes() {
        let resting = Rule {
            trusted: true,
            resting: true,
            npm_default: true,
        };
        let (floor, low) = (Some("11.17.0"), Some("11.16.999"));
        for (optional, npm, rule, closed, npm_calls) in [
            // 5절의 15번. npm은 읽지 않는다
            (Optional::Present, floor, TRUSTED, Closed::Optional, 0),
            // 읽지 못한 칸도 같은 글
            (Optional::Unread, floor, TRUSTED, Closed::Optional, 0),
            // 5절의 8번: 읽히지 않음
            (Optional::Absent, None, TRUSTED, Closed::OldNpm, 1),
            // 아래보다 낮음
            (Optional::Absent, low, TRUSTED, Closed::OldNpm, 1),
            // 셋 다 걸리면 6
            (Optional::Present, None, resting, Closed::Optional, 0),
            // 7이 8보다 먼저
            (Optional::Absent, None, resting, Closed::OldNpm, 1),
            (Optional::Absent, floor, resting, Closed::Resting, 1),
        ] {
            let run = chosen_npm(rule, &fixed_in_102, optional.clone(), npm);
            assert!(
                matches!(&run.got.choice, Choice::Go(go)
                    if go.to.to_string() == "1.0.1" && go.method == Method::NpmGlobal && !go.exception),
                "{optional:?} {npm:?}: {:?}",
                run.got
            );
            assert_eq!(
                run.got.note,
                Note {
                    exception: false,
                    closed: Some(closed),
                    unverified: false,
                    named: false
                }
            );
            assert_eq!(run.npm_asked.len(), npm_calls, "{optional:?} {npm:?}");
        }
    }

    // 예외가 열리지 않은 줄은 선택 꾸러미도 npm도 묻지 않는다(Claude 줄은 chosen_with의 panic하는 가짜가 붙잡는다).
    #[test]
    fn optional_and_npm_are_asked_only_for_an_open_npm_exception() {
        let run = chosen_npm(TRUSTED, &|_, _| clean(), Optional::Present, None);
        assert!(run.optional_asked.is_empty() && run.npm_asked.is_empty());
        assert_eq!(run.got.note, Note::default());
        let run = chosen_npm(Rule::default(), &fixed_in_102, Optional::Present, None);
        assert!(run.optional_asked.is_empty() && run.npm_asked.is_empty());
        assert_eq!(run.got.note, Note::default());
        let two = vec![old("2.1.98"), fresh("2.1.99")];
        let (got, _) = chosen_with(two, TRUSTED, &[], &fixed_in_99);
        assert!(got.note.exception);
    }

    // npm 전역 줄도 Claude 줄과 같은 물음을 받는다.
    #[test]
    fn npm_rows_are_considered_like_claude_rows() {
        let versions = |list: &[&str]| list.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        let run = chosen_npm(TRUSTED, &fixed_in_102, Optional::Absent, Some("11.17.0"));
        assert_eq!(
            run.asked,
            [
                (versions(&["1.0.1", "1.0.0"]), true),
                (versions(&["1.0.2"]), true)
            ]
        );
        let untrusted = Rule::default();
        let run = chosen_npm(untrusted, &fixed_in_102, Optional::Absent, Some("11.17.0"));
        assert_eq!(run.asked, [(versions(&["1.0.1"]), false)]);
        // 평소 버전이 악성이면 npm 줄도 올리지 않는다
        let bad = |v: &str, _: bool| {
            if v == "1.0.1" {
                Fact::Ungraded { malicious: true }
            } else {
                clean()
            }
        };
        let run = chosen_npm(TRUSTED, &bad, Optional::Absent, Some("11.17.0"));
        assert_eq!(
            run.got,
            Chosen {
                choice: Choice::Skip(Skip::Malicious),
                note: Note::default()
            }
        );
    }

    // 예외의 나이는 평소의 고르기와 같은 "초 아래를 버린 지금"으로 잰다.
    #[test]
    fn the_exception_uses_the_same_whole_second_as_the_pick() {
        let t = now();
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let src = sources(&[], &[]);
        // 고르는 순간이 t + 900ms일 때, 고친 버전 2.1.99가 at에 나온 목록으로 고른다
        let released_at = |at: DateTime<Utc>| {
            let list = vec![
                old("2.1.98"),
                Candidate {
                    version: Exact3::parse("2.1.99").unwrap(),
                    at,
                },
            ];
            let seen = Seen {
                name: "claude",
                outcome: &claude,
                real: Some(CLAUDE),
                tail: false,
            };
            let mut dates = |_: &ProgramSource| Ok::<_, DatesProblem>(list.clone());
            let mut facts = |keys: &[PackageKey], grade: bool| -> Vec<Fact<Exact3>> {
                keys.iter()
                    .map(|k| fixed_in_99(&k.version, grade))
                    .collect()
            };
            let mut asks = Asks {
                dates: &mut dates,
                facts: &mut facts,
                optional: &mut no_optional,
                npm: &mut no_npm,
                pieces: &mut no_pieces,
            };
            let when = t + chrono::Duration::milliseconds(900);
            choose(&seen, HOMES, &src, &[], &mut asks, TRUSTED, when)
        };
        // 꼭 t에 나옴: 최소 나이가 0이라 열린다
        let got = released_at(t);
        assert!(
            matches!(&got.choice, Choice::Go(go) if go.to.to_string() == "2.1.99" && go.exception),
            "{got:?}"
        );
        // t + 500ms는 초 아래를 버린 지금(t)으로는 앞날이다. 버리지 않은 지금으로 재면 열려 버린다.
        // t + 1초는 어느 쪽으로 재든 앞날이다.
        for ms in [500, 1000] {
            let got = released_at(t + chrono::Duration::milliseconds(ms));
            assert!(goes_the_usual_way(&got), "{ms}: {got:?}");
            assert_eq!(got.note.closed, Some(Closed::NoFix), "{ms}");
        }
    }

    // 자기 선택 꾸러미(별칭, 조각)가 있는 npm 전역 줄 하나를 고르는 틀. 조회의 답을 칸마다 바꿔 넣는다.
    struct OwnCase<'t> {
        rule: Rule,
        private: &'t [&'t str],
        optional: Optional,
        npm: Option<&'t str>,
        piece_at: &'t dyn Fn(&str) -> Option<DateTime<Utc>>,
        facts: &'t dyn Fn(&str, &str, bool) -> Fact<Exact3>, // (이름, 버전, 등급)
    }

    // 하루 전에 올라왔다고 답한다.
    fn day_ago(_: &str) -> Option<DateTime<Utc>> {
        Some(now() - chrono::Duration::days(1))
    }

    // 본체(@demo/tool의 세 자리 버전)에는 fixed_in_102와 같이, 별칭과 조각에는 악성 기록이 없다고만 답한다.
    fn own_facts(name: &str, version: &str, grade: bool) -> Fact<Exact3> {
        if name == "@demo/tool" && Exact3::parse(version).is_some() {
            fixed_in_102(version, grade)
        } else {
            Fact::Ungraded { malicious: false }
        }
    }

    // own_facts로 물음 하나를 통째로 답한다.
    fn own_answers(keys: &[PackageKey], grade: bool) -> Vec<Fact<Exact3>> {
        keys.iter()
            .map(|key| own_facts(&key.name, &key.version, grade))
            .collect()
    }

    // 별칭(버전, 올라온 때)들과 조각의 이름들로 지은 "모두 자기 것".
    fn own(aliases: &[(&str, Option<DateTime<Utc>>)], pieces: &[&str]) -> Optional {
        Optional::Own(Own {
            aliases: aliases
                .iter()
                .map(|(version, at)| Alias {
                    version: version.to_string(),
                    at: *at,
                })
                .collect(),
            pieces: pieces.iter().map(|name| name.to_string()).collect(),
        })
    }

    // 별칭 1.0.2-plat과 조각 @demo/tool-plat이 하루 전에 올라와 있고 악성 기록이 없다. 장비의 npm은 11.17.0, 주소는 모두 기본값이다.
    fn own_case() -> OwnCase<'static> {
        OwnCase {
            rule: TRUSTED,
            private: &[],
            optional: own(&[("1.0.2-plat", day_ago(""))], &["@demo/tool-plat"]),
            npm: Some("11.17.0"),
            piece_at: &day_ago,
            facts: &own_facts,
        }
    }

    // 이름 demo-tool, 읽는 곳 npm:@demo/tool, 깔린 것 1.0.0, 판 목록은 평소 1.0.1과 갓 나온 1.0.2.
    // 돌려주는 것: 답과, optional을 물은 때부터의 물음의 차례. 차례의 글은 이 꼴이다:
    //   "optional 1.0.2", "npm", "piece @demo/tool-plat 1.0.2", "facts false @demo/tool@1.0.2-plat @demo/tool-plat@1.0.2"
    fn chosen_own(case: OwnCase<'_>) -> (Chosen, Vec<String>) {
        let per_key = |keys: &[PackageKey], grade: bool| -> Vec<Fact<Exact3>> {
            keys.iter()
                .map(|key| (case.facts)(&key.name, &key.version, grade))
                .collect()
        };
        chosen_own_with(&case, &per_key, now())
    }

    // 사실의 물음 하나를 통째로 받아 답하는 가짜의 꼴.
    type Answers<'t> = dyn Fn(&[PackageKey], bool) -> Vec<Fact<Exact3>> + 't;

    // chosen_own의 속이다. 사실은 물음을 통째로 받는 answer가 답하고(case.facts는 쓰지 않는다), 고르는 순간은 when이다.
    fn chosen_own_with(
        case: &OwnCase<'_>,
        answer: &Answers<'_>,
        when: DateTime<Utc>,
    ) -> (Chosen, Vec<String>) {
        let (pkg, real) = npm("@demo/tool", PREFIX);
        let src = sources(&[("demo-tool", "npm:@demo/tool")], case.private);
        let private: Vec<String> = case.private.iter().map(|p| p.to_string()).collect();
        let seen = Seen {
            name: "demo-tool",
            outcome: &pkg,
            real: Some(&real),
            tail: false,
        };
        let asked = RefCell::new(Vec::<String>::new());
        let mut dates =
            |_: &ProgramSource| Ok::<_, DatesProblem>(vec![old("1.0.1"), fresh("1.0.2")]);
        let mut ask = |keys: &[PackageKey], grade: bool| -> Vec<Fact<Exact3>> {
            assert!(keys.iter().all(|key| key.ecosystem == Ecosystem::Npm));
            // 고르기의 두 번(optional을 묻기 전)은 적지 않는다.
            if !asked.borrow().is_empty() {
                let names: Vec<String> = keys
                    .iter()
                    .map(|key| format!("{}@{}", key.name, key.version))
                    .collect();
                asked
                    .borrow_mut()
                    .push(format!("facts {grade} {}", names.join(" ")));
            }
            answer(keys, grade)
        };
        let mut has_optional = |source: &ProgramSource, version: Exact3| {
            assert_eq!(*source, ProgramSource::Npm("@demo/tool".into()));
            asked.borrow_mut().push(format!("optional {version}"));
            case.optional.clone()
        };
        let mut npm_of = |prefix: &str| {
            assert_eq!(prefix, PREFIX);
            asked.borrow_mut().push("npm".to_string());
            case.npm.map(|v| Exact3::parse(v).unwrap())
        };
        let mut piece_of = |name: &str, version: Exact3| {
            asked.borrow_mut().push(format!("piece {name} {version}"));
            (case.piece_at)(name)
        };
        let mut asks = Asks {
            dates: &mut dates,
            facts: &mut ask,
            optional: &mut has_optional,
            npm: &mut npm_of,
            pieces: &mut piece_of,
        };
        let got = choose(&seen, HOMES, &src, &private, &mut asks, case.rule, when);
        (got, asked.into_inner())
    }

    // 닫힌 줄의 꼴: 평소 버전 1.0.1이 방법 번호 2로 가고 조각은 싣지 않는다. 꼬리는 그 까닭 하나다.
    fn closed_with(why: Closed) -> Chosen {
        Chosen {
            choice: Choice::Go(Go {
                from: "1.0.0".into(),
                to: Exact3::parse("1.0.1").unwrap(),
                method: Method::NpmGlobal,
                package: "@demo/tool".into(),
                prefix: PREFIX.into(),
                before: before_of(now()),
                exception: false,
                pieces: vec![],
            }),
            note: Note {
                exception: false,
                closed: Some(why),
                unverified: false,
                named: false,
            },
        }
    }

    // 열린 줄의 꼴: 예외 버전 1.0.2가 방법 번호 3으로 가고 그 조각들을 싣는다.
    fn opened_with(pieces: &[&str]) -> Chosen {
        Chosen {
            choice: Choice::Go(Go {
                from: "1.0.0".into(),
                to: Exact3::parse("1.0.2").unwrap(),
                method: Method::NpmException,
                package: "@demo/tool".into(),
                prefix: PREFIX.into(),
                before: before_of(now()),
                exception: true,
                pieces: pieces.iter().map(|name| name.to_string()).collect(),
            }),
            note: Note {
                exception: true,
                ..Note::default()
            },
        }
    }

    // 악성 여부를 한 번에 묻는 물음의 글: 별칭은 (P, V-<꼬리>), 조각은 (이름, V)이고 등급은 세지 않는다.
    const MALICE_ASK: &str = "facts false @demo/tool@1.0.2-plat @demo/tool-plat@1.0.2";

    // 설계 4.2절의 "보는 차례": 꼴·이름·주소 → 장비의 npm → 쉼 → 모두 올라와 있음 → 악성 여부. 열리면 조각의 이름이 함께 간다.
    #[test]
    fn own_optional_packages_open_the_exception_in_the_designs_order() {
        let (got, asked) = chosen_own(own_case());
        let Choice::Go(go) = &got.choice else {
            panic!("{got:?}")
        };
        assert_eq!(
            (go.to.to_string().as_str(), go.method, go.exception),
            ("1.0.2", Method::NpmException, true)
        );
        assert_eq!(go.pieces, ["@demo/tool-plat"]);
        assert_eq!(
            got.note,
            Note {
                exception: true,
                ..Note::default()
            }
        );
        assert_eq!(
            asked,
            [
                "optional 1.0.2",
                "npm",
                "piece @demo/tool-plat 1.0.2",
                "facts false @demo/tool@1.0.2-plat @demo/tool-plat@1.0.2",
            ]
        );
    }

    // 설계 4.1절: 별칭뿐이면 레지스트리의 주소를 보지 않고 조각의 문서도 묻지 않는다. 선택 꾸러미가 없으면 물음이 전과 같다.
    #[test]
    fn aliases_alone_open_without_pieces() {
        let other_registry = Rule {
            npm_default: false,
            ..TRUSTED
        };
        let (got, asked) = chosen_own(OwnCase {
            rule: other_registry,
            optional: own(&[("1.0.2-plat", day_ago(""))], &[]),
            ..own_case()
        });
        assert_eq!(got, opened_with(&[]));
        assert_eq!(
            asked,
            ["optional 1.0.2", "npm", "facts false @demo/tool@1.0.2-plat"]
        );
        // 선택 꾸러미가 없으면 optional과 npm 뒤에 묻는 것이 없다
        let (got, asked) = chosen_own(OwnCase {
            rule: other_registry,
            optional: Optional::Absent,
            ..own_case()
        });
        assert_eq!(got, opened_with(&[]));
        assert_eq!(asked, ["optional 1.0.2", "npm"]);
    }

    // 설계 4.1절: 조각이 있으면 npm 레지스트리의 주소도 기본값이어야 한다. 아니면 장비에도 망에도 닿지 않고 닫는다.
    #[test]
    fn pieces_need_the_default_registry() {
        let (got, asked) = chosen_own(OwnCase {
            rule: Rule {
                npm_default: false,
                ..TRUSTED
            },
            ..own_case()
        });
        assert_eq!(got, closed_with(Closed::Optional));
        assert_eq!(asked, ["optional 1.0.2"]);
    }

    // Review Focus 2: P는 지나고 조각만 걸리는 비공개 이름의 패턴. 조각이 하나라도 걸리면 어느 조각의 이름도 물음에 실리지 않는다.
    #[test]
    fn a_private_piece_name_never_leaves() {
        // 물음에 실린 이름을 모두 적는 두 가짜. 사실의 것에는 고르기의 두 번(optional을 묻기 전)도 든다.
        let named = RefCell::new(Vec::<String>::new());
        let facts = |name: &str, version: &str, grade: bool| {
            named.borrow_mut().push(name.to_string());
            own_facts(name, version, grade)
        };
        let piece_at = |name: &str| {
            named.borrow_mut().push(name.to_string());
            day_ago(name)
        };
        let two = own(
            &[("1.0.2-plat", day_ago(""))],
            &["@demo/tool-plat", "@demo/tool-secret"],
        );
        // 조각이 모두 걸리는 패턴과, 둘 가운데 하나만 걸리는 패턴
        for (private, optional) in [
            (&["@demo/tool-"][..], own_case().optional),
            (&["@demo/tool-secret"][..], two),
        ] {
            let (got, asked) = chosen_own(OwnCase {
                private,
                optional,
                piece_at: &piece_at,
                facts: &facts,
                ..own_case()
            });
            assert_eq!(got, closed_with(Closed::Optional), "{private:?}");
            assert_eq!(asked, ["optional 1.0.2"], "{private:?}");
        }
        // 물음에 실린 이름은 본체뿐이다
        let named = named.into_inner();
        assert!(
            !named.is_empty() && named.iter().all(|name| name == "@demo/tool"),
            "{named:?}"
        );
    }

    // 설계 4.2절: npm이 낮거나 쉬는 중이면 조각의 문서도 악성 여부도 더 묻지 않는다.
    #[test]
    fn an_old_npm_or_a_rest_asks_nothing_more() {
        let resting = Rule {
            resting: true,
            ..TRUSTED
        };
        for npm in [Some("11.16.999"), None] {
            let (got, asked) = chosen_own(OwnCase { npm, ..own_case() });
            assert_eq!(got, closed_with(Closed::OldNpm), "{npm:?}");
            assert_eq!(asked, ["optional 1.0.2", "npm"], "{npm:?}");
        }
        let (got, asked) = chosen_own(OwnCase {
            rule: resting,
            ..own_case()
        });
        assert_eq!(got, closed_with(Closed::Resting));
        assert_eq!(asked, ["optional 1.0.2", "npm"]);
        // 남의 선택 꾸러미가 있으면 npm도 낮고 쉬는 중이어도 처음 걸린 그 까닭이고, 장비의 npm도 묻지 않는다
        let (got, asked) = chosen_own(OwnCase {
            rule: resting,
            optional: Optional::Present,
            npm: Some("11.16.999"),
            ..own_case()
        });
        assert_eq!(got, closed_with(Closed::Optional));
        assert_eq!(asked, ["optional 1.0.2"]);
    }

    // Review Focus 3: 본체만 올라온 틈. 별칭이나 조각이 아직 없거나 나온 때가 앞날이면 닫고, 악성 여부는 묻지 않는다.
    #[test]
    fn an_unpublished_own_package_closes_before_the_malicious_question() {
        let late = Some(now() + chrono::Duration::seconds(1));
        // 별칭: 문서에 없음(None), 1초 뒤. 별칭은 조각보다 먼저 보므로 조각의 문서도 묻지 않는다
        for at in [None, late] {
            let (got, asked) = chosen_own(OwnCase {
                optional: own(&[("1.0.2-plat", at)], &["@demo/tool-plat"]),
                ..own_case()
            });
            assert_eq!(got, closed_with(Closed::Optional), "{at:?}");
            assert_eq!(asked, ["optional 1.0.2", "npm"], "{at:?}");
        }
        // 조각: 읽지 못함(None), 1초 뒤
        for at in [None, late] {
            let (got, asked) = chosen_own(OwnCase {
                piece_at: &|_| at,
                ..own_case()
            });
            assert_eq!(got, closed_with(Closed::Optional), "{at:?}");
            assert_eq!(
                asked,
                ["optional 1.0.2", "npm", "piece @demo/tool-plat 1.0.2"],
                "{at:?}"
            );
        }
        let two = || {
            own(
                &[("1.0.2-plat", day_ago(""))],
                &["@demo/tool-plat", "@demo/tool-plat2"],
            )
        };
        // 조각 둘 가운데 둘째만 없음
        let (got, asked) = chosen_own(OwnCase {
            optional: two(),
            piece_at: &|name| day_ago(name).filter(|_| name != "@demo/tool-plat2"),
            ..own_case()
        });
        assert_eq!(got, closed_with(Closed::Optional));
        assert_eq!(
            asked,
            [
                "optional 1.0.2",
                "npm",
                "piece @demo/tool-plat 1.0.2",
                "piece @demo/tool-plat2 1.0.2"
            ]
        );
        // 첫 조각이 없으면 둘째 조각은 묻지 않는다
        let (got, asked) = chosen_own(OwnCase {
            optional: two(),
            piece_at: &|name| day_ago(name).filter(|_| name != "@demo/tool-plat"),
            ..own_case()
        });
        assert_eq!(got, closed_with(Closed::Optional));
        assert_eq!(
            asked,
            ["optional 1.0.2", "npm", "piece @demo/tool-plat 1.0.2"]
        );
        // 꼭 지금 올라온 것은 열린다(최소 나이는 0시간)
        let (got, asked) = chosen_own(OwnCase {
            optional: own(&[("1.0.2-plat", Some(now()))], &["@demo/tool-plat"]),
            piece_at: &|_| Some(now()),
            ..own_case()
        });
        assert_eq!(got, opened_with(&["@demo/tool-plat"]));
        assert_eq!(asked.last().map(String::as_str), Some(MALICE_ASK));
    }

    // 올라온 때도 고르기와 같은 "초 아래를 버린 지금"에 견준다(예외 버전의 나이를 재는 순간과 같다).
    #[test]
    fn own_packages_are_dated_by_the_same_whole_second_as_the_pick() {
        // 고르는 순간은 now() + 900ms다. now() + 500ms는 초 아래를 버린 지금(now())으로는 앞날이다.
        let when = now() + chrono::Duration::milliseconds(900);
        let half = Some(now() + chrono::Duration::milliseconds(500));
        let alias_late = OwnCase {
            optional: own(&[("1.0.2-plat", half)], &["@demo/tool-plat"]),
            ..own_case()
        };
        let (got, asked) = chosen_own_with(&alias_late, &own_answers, when);
        assert_eq!(got, closed_with(Closed::Optional));
        assert_eq!(asked, ["optional 1.0.2", "npm"]);
        let piece_late = OwnCase {
            piece_at: &|_| half,
            ..own_case()
        };
        let (got, asked) = chosen_own_with(&piece_late, &own_answers, when);
        assert_eq!(got, closed_with(Closed::Optional));
        assert_eq!(
            asked,
            ["optional 1.0.2", "npm", "piece @demo/tool-plat 1.0.2"]
        );
        // 꼭 초 아래를 버린 지금에 올라온 것은 그 순간에도 열린다
        let on_time = OwnCase {
            optional: own(&[("1.0.2-plat", Some(now()))], &["@demo/tool-plat"]),
            piece_at: &|_| Some(now()),
            ..own_case()
        };
        let (got, _) = chosen_own_with(&on_time, &own_answers, when);
        assert_eq!(got, opened_with(&["@demo/tool-plat"]));
    }

    // 본체 @demo/tool의 문서: 1.0.2의 선택 꾸러미는 별칭 1.0.2-plat과 조각 @demo/tool-plat이고, 본체와 별칭은 하루 전에 올라왔다.
    // main은 본체의 1.0.2 자리에, alias는 별칭의 자리에 더 적을 칸들이다.
    fn own_doc(main: Value, alias: Value) -> String {
        let at = (now() - chrono::Duration::days(1)).to_rfc3339();
        let mut doc = json!({
            "versions": {"1.0.2": main, "1.0.2-plat": alias},
            "time": {"1.0.2": at, "1.0.2-plat": at},
        });
        doc["versions"]["1.0.2"]["optionalDependencies"] = json!({
            "@demo/tool-any": "npm:@demo/tool@1.0.2-plat",
            "@demo/tool-plat": "1.0.2",
        });
        doc.to_string()
    }

    // 조각 @demo/tool-plat의 문서: 1.0.2가 하루 전에 올라왔다. place는 그 자리의 칸들이다.
    fn piece_doc(place: Value) -> String {
        let at = (now() - chrono::Duration::days(1)).to_rfc3339();
        json!({"versions": {"1.0.2": place}, "time": {"1.0.2": at}}).to_string()
    }

    // 두 문서를 제품의 푸는 함수(npm_optional, npm_ready_at)로 풀어 넣고 고른다.
    fn chosen_from_docs(body: &str, piece: &str) -> (Chosen, Vec<String>) {
        let version = Exact3::parse("1.0.2").unwrap();
        let optional = npm_optional(body, "@demo/tool")
            .into_iter()
            .find(|(have, _)| *have == version)
            .map(|(_, optional)| optional)
            .unwrap();
        chosen_own(OwnCase {
            optional,
            piece_at: &|_| npm_ready_at(piece, version),
            ..own_case()
        })
    }

    // 별칭의 자리나 조각의 자리에 field 칸이 차 있으면 올라오지 않은 것과 같은 까닭으로, 악성 여부를 묻기 전에 닫힌다.
    // 본체의 자리에 있는 것은 보지 않는다.
    fn assert_field_closes_own_packages(field: &str) {
        let with = || json!({field: {"demo-dep": "1.0.0"}});
        let plain = || json!({});
        // 그 칸이 어디에도 없으면 열린다
        let (got, asked) = chosen_from_docs(&own_doc(plain(), plain()), &piece_doc(plain()));
        assert_eq!(got, opened_with(&["@demo/tool-plat"]), "{field}");
        assert_eq!(asked.last().map(String::as_str), Some(MALICE_ASK));
        // 별칭의 자리에만
        let (got, asked) = chosen_from_docs(&own_doc(plain(), with()), &piece_doc(plain()));
        assert_eq!(got, closed_with(Closed::Optional), "{field}");
        assert_eq!(asked, ["optional 1.0.2", "npm"], "{field}");
        // 조각의 자리에만
        let (got, asked) = chosen_from_docs(&own_doc(plain(), plain()), &piece_doc(with()));
        assert_eq!(got, closed_with(Closed::Optional), "{field}");
        assert_eq!(
            asked,
            ["optional 1.0.2", "npm", "piece @demo/tool-plat 1.0.2"],
            "{field}"
        );
        // 본체의 1.0.2 자리에만 있으면 열린다
        let (got, _) = chosen_from_docs(&own_doc(with(), plain()), &piece_doc(plain()));
        assert_eq!(got, opened_with(&["@demo/tool-plat"]), "{field}");
    }

    // 계획이 확인 뒤 더한 조건: 꼭 기대는 꾸러미가 갓 나온 것이면 npm이 조각을 통째로 조용히 뺀다. 새 까닭 없이 같은 글로 닫는다.
    #[test]
    fn dependencies_of_own_packages_close_with_the_same_reason() {
        assert_field_closes_own_packages("dependencies");
    }

    // peerDependencies도 npm이 함께 깔아 같은 식으로 빠질 수 있어 닫아 둔다.
    #[test]
    fn peer_dependencies_of_own_packages_close_with_the_same_reason() {
        assert_field_closes_own_packages("peerDependencies");
    }

    // Review Focus 4: 별칭의 버전은 V보다 낮게 읽혀 V에서 고친 취약점이 실려 올 수 있다. 등급은 보지 않고 악성 기록만 닫는다.
    #[test]
    fn a_severe_alias_opens_and_a_malicious_one_closes() {
        // (별칭의 사실, 조각의 사실)을 넣어 고른다. 두 열쇠는 등급 없이 온다.
        let chosen = |alias: &Fact<Exact3>, piece: &Fact<Exact3>| {
            chosen_own(OwnCase {
                facts: &|name, version, grade| match (name, version) {
                    ("@demo/tool", "1.0.2-plat") => {
                        assert!(!grade);
                        alias.clone()
                    }
                    ("@demo/tool-plat", "1.0.2") => {
                        assert!(!grade);
                        piece.clone()
                    }
                    _ => own_facts(name, version, grade),
                },
                ..own_case()
            })
        };
        let none = Fact::Ungraded { malicious: false };
        let bad = Fact::Ungraded { malicious: true };
        let unread = Fact::Unread;
        // 높음의 권고가 남아 보이고 심각도를 읽지 못한 권고가 있어도 악성 기록이 없으면 열린다
        let severe = Fact::Graded {
            malicious: false,
            fixes: vec![Exact3::parse("1.0.2")],
            unknown: true,
        };
        let (got, asked) = chosen(&severe, &none);
        assert_eq!(got, opened_with(&["@demo/tool-plat"]));
        assert_eq!(asked.last().map(String::as_str), Some(MALICE_ASK));
        // 등급이 딸려 온 답도 악성 기록만 본다
        let graded_bad = Fact::Graded {
            malicious: true,
            fixes: vec![],
            unknown: false,
        };
        for (alias, piece, why) in [
            // 별칭만 악성, 조각만 악성
            (&bad, &none, Closed::FixNotClean),
            (&none, &bad, Closed::FixNotClean),
            (&graded_bad, &none, Closed::FixNotClean),
            // 하나를 읽지 못함
            (&unread, &none, Closed::Unread),
            (&none, &unread, Closed::Unread),
            // 악성과 읽지 못함이 함께면 악성의 까닭이다
            (&bad, &unread, Closed::FixNotClean),
            (&unread, &bad, Closed::FixNotClean),
        ] {
            let (got, asked) = chosen(alias, piece);
            assert_eq!(got, closed_with(why), "{alias:?} {piece:?}");
            assert_eq!(
                asked.last().map(String::as_str),
                Some(MALICE_ASK),
                "{alias:?} {piece:?}"
            );
        }
    }

    // 악성 여부의 답의 수가 물은 수와 다르면 어느 답이 어느 것의 답인지 모른다: 모두 읽지 못한 것이다.
    #[test]
    fn a_short_answer_about_own_packages_is_unread() {
        // 빈 답, 하나 모자란 답, 하나 남는 답. 준 답은 모두 악성 기록이 없다고 한다.
        for size in [0, 1, 3] {
            let answer = |keys: &[PackageKey], grade: bool| -> Vec<Fact<Exact3>> {
                if grade {
                    own_answers(keys, grade)
                } else {
                    vec![Fact::Ungraded { malicious: false }; size]
                }
            };
            let (got, asked) = chosen_own_with(&own_case(), &answer, now());
            assert_eq!(got, closed_with(Closed::Unread), "{size}");
            assert_eq!(asked.last().map(String::as_str), Some(MALICE_ASK), "{size}");
        }
    }

    // 버전을 적어 시킨 npm 전역 줄 하나(이름 demo-tool, 읽는 곳 npm:@demo/tool, 깔린 것 1.2.3)를 고르는 틀.
    // 나온 날의 답과 적은 버전 말고는 OwnCase의 칸을 그대로 쓴다. 비공개 이름의 패턴은 고르기에만 넘긴다(읽는 곳은 그대로 npm이다).
    struct NamedCase<'t> {
        to: &'t str,
        tail: bool,
        dates: Result<Vec<Candidate>, DatesProblem>,
        own: OwnCase<'t>,
    }

    // 다섯 시간 전에 나온 1.3.0. 별칭 1.3.0-plat과 조각 @demo/tool-plat이 올라와 있고, 물은 것은 모두 악성 기록이 없다.
    fn named_case() -> NamedCase<'static> {
        NamedCase {
            to: "1.3.0",
            tail: false,
            dates: Ok(vec![hours_ago("1.3.0", 5)]),
            own: OwnCase {
                optional: own(&[("1.3.0-plat", day_ago(""))], &["@demo/tool-plat"]),
                facts: &not_malicious,
                ..own_case()
            },
        }
    }

    fn hours_ago(version: &str, hours: i64) -> Candidate {
        Candidate {
            version: Exact3::parse(version).unwrap(),
            at: now() - chrono::Duration::hours(hours),
        }
    }

    fn not_malicious(_: &str, _: &str, _: bool) -> Fact<Exact3> {
        Fact::Ungraded { malicious: false }
    }

    // 적은 버전으로 고른 답과, 물은 것의 차례(나온 날과 본체의 악성 여부까지 모두). 글의 꼴은 chosen_own_with와 같고 나온 날은 "dates"다.
    fn chosen_named(case: NamedCase<'_>) -> (Chosen, Vec<String>) {
        let real = format!("{PREFIX}/lib/node_modules/@demo/tool/cli.js");
        let pkg = row(K::NpmGlobal, Some("@demo/tool"), "1.2.3", &real);
        let src = sources(&[("demo-tool", "npm:@demo/tool")], &[]);
        let own = &case.own;
        let private: Vec<String> = own.private.iter().map(|p| p.to_string()).collect();
        let seen = Seen {
            name: "demo-tool",
            outcome: &pkg,
            real: Some(&real),
            tail: case.tail,
        };
        let asked = RefCell::new(Vec::<String>::new());
        let mut dates = |_: &ProgramSource| {
            asked.borrow_mut().push("dates".to_string());
            case.dates.clone()
        };
        let mut ask = |keys: &[PackageKey], grade: bool| -> Vec<Fact<Exact3>> {
            let names: Vec<String> = keys
                .iter()
                .map(|key| format!("{}@{}", key.name, key.version))
                .collect();
            asked
                .borrow_mut()
                .push(format!("facts {grade} {}", names.join(" ")));
            keys.iter()
                .map(|key| (own.facts)(&key.name, &key.version, grade))
                .collect()
        };
        let mut has_optional = |_: &ProgramSource, version: Exact3| {
            asked.borrow_mut().push(format!("optional {version}"));
            own.optional.clone()
        };
        let mut npm_of = |prefix: &str| {
            assert_eq!(prefix, PREFIX);
            asked.borrow_mut().push("npm".to_string());
            own.npm.map(|v| Exact3::parse(v).unwrap())
        };
        let mut piece_of = |name: &str, version: Exact3| {
            asked.borrow_mut().push(format!("piece {name} {version}"));
            (own.piece_at)(name)
        };
        let mut asks = Asks {
            dates: &mut dates,
            facts: &mut ask,
            optional: &mut has_optional,
            npm: &mut npm_of,
            pieces: &mut piece_of,
        };
        let named = Named {
            seen: &seen,
            to: case.to,
        };
        let got = choose_named(&named, HOMES, &src, &private, &mut asks, own.rule, now());
        (got, asked.into_inner())
    }

    // 선택 꾸러미가 없는 꾸러미의 to를 at에 나온 것으로 고른다.
    fn named_npm(to: &str, at: &str) -> Chosen {
        let case = named_case();
        chosen_named(NamedCase {
            to,
            dates: Ok(vec![Candidate {
                version: Exact3::parse(to).unwrap(),
                at: at.parse().unwrap(),
            }]),
            own: OwnCase {
                optional: Optional::Absent,
                ..case.own
            },
            ..case
        })
        .0
    }

    const MAIN_ASK: &str = "facts false @demo/tool@1.3.0";
    const OWN_ASK: &str = "facts false @demo/tool@1.3.0-plat @demo/tool-plat@1.3.0";

    #[test]
    fn a_named_version_changes_at_72_hours() {
        // (나온 때, 방법, 꼬리)
        for (at, method, named) in [
            ("2026-12-15T03:04:05Z", Method::NpmGlobal, false), // 꼭 72시간
            ("2026-12-15T03:04:06Z", Method::NpmException, true), // 1초 모자람
        ] {
            let got = named_npm("1.3.0", at);
            let Choice::Go(go) = got.choice else {
                panic!("{at}")
            };
            assert_eq!(
                (
                    go.to.to_string().as_str(),
                    go.method,
                    go.exception,
                    got.note.named
                ),
                ("1.3.0", method, false, named)
            );
            assert_eq!(
                (go.from.as_str(), go.package.as_str(), go.prefix.as_str()),
                ("1.2.3", "@demo/tool", PREFIX)
            );
            assert_eq!(go.before, before_of(now()));
        }
    }

    // 72시간이 지난 것은 보통의 줄이라 선택 꾸러미도 npm의 판도 묻지 않는다. 안 된 것은 조각의 이름을 싣고 간다.
    #[test]
    fn a_named_version_carries_its_pieces_only_before_72_hours() {
        let (got, asked) = chosen_named(named_case());
        let Choice::Go(go) = &got.choice else {
            panic!("{got:?}")
        };
        assert_eq!(
            (go.method, go.exception, go.pieces.as_slice()),
            (
                Method::NpmException,
                false,
                &["@demo/tool-plat".to_string()][..]
            )
        );
        assert_eq!(
            got.note,
            Note {
                named: true,
                ..Note::default()
            }
        );
        assert_eq!(
            asked,
            [
                "dates",
                MAIN_ASK,
                "optional 1.3.0",
                "piece @demo/tool-plat 1.3.0",
                OWN_ASK,
                "npm"
            ]
        );
        let (got, asked) = chosen_named(NamedCase {
            dates: Ok(vec![hours_ago("1.3.0", 72)]),
            ..named_case()
        });
        let Choice::Go(go) = &got.choice else {
            panic!("{got:?}")
        };
        assert_eq!((go.method, go.pieces.len()), (Method::NpmGlobal, 0));
        assert_eq!(got.note, Note::default());
        assert_eq!(asked, ["dates", MAIN_ASK]);
    }

    // Claude 설치 프로그램은 72시간 앞뒤가 같은 줄이고 꼬리만 갈린다. 선택 꾸러미와 npm은 물으면 panic한다.
    #[test]
    fn a_named_claude_version_differs_only_in_the_tail() {
        for (hours, named) in [(72, false), (5, true), (0, true)] {
            let (got, asked) = named_claude(vec![hours_ago("2.1.99", hours)], "2.1.99", &[]);
            let Choice::Go(go) = &got.choice else {
                panic!("{got:?}")
            };
            assert_eq!(
                (go.to.to_string().as_str(), go.method, go.exception),
                ("2.1.99", Method::ClaudeNative, false)
            );
            assert!(go.pieces.is_empty() && go.before.is_empty());
            assert_eq!(
                got.note,
                Note {
                    named,
                    ..Note::default()
                }
            );
            assert_eq!(asked, ["2.1.99 false"]);
        }
    }

    // 깔린 2.1.97의 Claude 줄을 to로 고른다. 돌려주는 것: 답과, 사실을 물은 (버전, 등급)의 차례.
    fn named_claude(list: Vec<Candidate>, to: &str, private: &[&str]) -> (Chosen, Vec<String>) {
        let claude = row(K::ClaudeNative, None, "2.1.97", CLAUDE);
        let private: Vec<String> = private.iter().map(|p| p.to_string()).collect();
        let mut asked = Vec::new();
        let mut dates = |_: &ProgramSource| Ok::<_, DatesProblem>(list.clone());
        let mut ask = |keys: &[PackageKey], grade: bool| -> Vec<Fact<Exact3>> {
            asked.extend(keys.iter().map(|key| format!("{} {grade}", key.version)));
            keys.iter().map(|_| clean()).collect()
        };
        let seen = Seen {
            name: "claude",
            outcome: &claude,
            real: Some(CLAUDE),
            tail: false,
        };
        let mut asks = Asks {
            dates: &mut dates,
            facts: &mut ask,
            optional: &mut no_optional,
            npm: &mut no_npm,
            pieces: &mut no_pieces,
        };
        let named = Named { seen: &seen, to };
        let src = sources(&[], &[]);
        let rule = Rule::default();
        let got = choose_named(&named, HOMES, &src, &private, &mut asks, rule, now());
        (got, asked)
    }

    #[test]
    fn a_malicious_piece_is_told_before_an_old_npm() {
        // npm 10.0.0, 조각 하나가 악성, 나온 지 5시간
        let case = named_case();
        let (got, asked) = chosen_named(NamedCase {
            own: OwnCase {
                npm: Some("10.0.0"),
                facts: &|name, _, _| Fact::Ungraded {
                    malicious: name == "@demo/tool-plat",
                },
                ..case.own
            },
            ..case
        });
        assert_eq!(got.choice, Choice::Skip(Skip::PieceMalicious));
        assert!(!asked.contains(&"npm".to_string()), "{asked:?}");
    }

    // 갈래마다 한 줄. 줄마다 그 갈래와 그 뒤에서 걸릴 것을 함께 걸어, 앞의 답이 나오고 뒤의 것은 묻지 않음을 본다.
    #[test]
    fn each_named_refusal_in_the_designs_order() {
        let bad = Fact::Ungraded { malicious: true };
        let main_bad = |name: &str, version: &str, _: bool| Fact::Ungraded {
            malicious: (name, version) == ("@demo/tool", "1.3.0"),
        };
        let main_unread = |name: &str, version: &str, _: bool| {
            if (name, version) == ("@demo/tool", "1.3.0") {
                Fact::Unread
            } else {
                bad.clone()
            }
        };
        let alias_bad_piece_unread = |name: &str, version: &str, _: bool| match (name, version) {
            ("@demo/tool", "1.3.0") => Fact::Ungraded { malicious: false },
            ("@demo/tool", _) => bad.clone(),
            _ => Fact::Unread,
        };
        let piece_unread = |name: &str, _: &str, _: bool| {
            if name == "@demo/tool-plat" {
                Fact::Unread
            } else {
                Fact::Ungraded { malicious: false }
            }
        };
        let own_bad = |name: &str, version: &str, _: bool| Fact::Ungraded {
            malicious: (name, version) != ("@demo/tool", "1.3.0"),
        };
        type Facts<'t> = &'t dyn Fn(&str, &str, bool) -> Fact<Exact3>;
        type Case<'t> = (
            (&'t str, bool),
            Result<Vec<Candidate>, DatesProblem>,
            Facts<'t>,
            Optional,
            bool,
            Choice,
            &'t [&'t str],
        );
        let young = || Ok(vec![hours_ago("1.3.0", 5)]);
        let ours = || named_case().own.optional;
        let two_dates = || {
            Ok(vec![
                hours_ago("1.3.0", 100),
                Candidate {
                    version: Exact3::parse("1.3.0").unwrap(),
                    at: now() + chrono::Duration::seconds(1),
                },
            ])
        };
        let skip = Choice::Skip;
        let blocked = Choice::Blocked;
        // ((적은 버전, 깔린 것의 꼬리), 나온 날, 사실, 선택 꾸러미, 조각이 올라와 있는가, 답, 물은 것). 장비의 npm은 늘 낮다.
        let cases: Vec<Case<'_>> = vec![
            // 1: choose의 ①~⑤가 적은 버전의 꼴보다 먼저다
            (
                ("1.3", true),
                Err(DatesProblem::Limited),
                &main_bad,
                Optional::Present,
                false,
                blocked(Blocked::Incomparable),
                &[],
            ),
            // 2: 꼴과 높이가 나온 날보다 먼저다
            (
                ("1.3", false),
                Err(DatesProblem::Limited),
                &main_bad,
                Optional::Present,
                false,
                skip(Skip::NotListed),
                &[],
            ),
            (
                ("1.2.3", false),
                Err(DatesProblem::Limited),
                &main_bad,
                Optional::Present,
                false,
                skip(Skip::NotHigher),
                &[],
            ),
            // 3: 나온 날이 악성보다 먼저다. 나온 날을 읽지 못한 때에만 본체의 악성 여부를 이어 묻고, 알려진 악성이 이긴다
            (
                ("1.3.0", false),
                Err(DatesProblem::Limited),
                &main_bad,
                Optional::Present,
                false,
                skip(Skip::Malicious),
                &["dates", MAIN_ASK],
            ),
            (
                ("1.3.0", false),
                Err(DatesProblem::Failed),
                &main_bad,
                Optional::Present,
                false,
                skip(Skip::Malicious),
                &["dates", MAIN_ASK],
            ),
            // 악성 여부도 읽지 못했거나 깨끗하면 나온 날의 답이고, 조각은 묻지 않는다
            (
                ("1.3.0", false),
                Err(DatesProblem::Limited),
                &main_unread,
                Optional::Present,
                false,
                blocked(Blocked::Dates { limited: true }),
                &["dates", MAIN_ASK],
            ),
            (
                ("1.3.0", false),
                Err(DatesProblem::Failed),
                &main_unread,
                Optional::Present,
                false,
                blocked(Blocked::Dates { limited: false }),
                &["dates", MAIN_ASK],
            ),
            (
                ("1.3.0", false),
                Err(DatesProblem::Limited),
                &own_bad,
                ours(),
                true,
                blocked(Blocked::Dates { limited: true }),
                &["dates", MAIN_ASK],
            ),
            (
                ("1.3.0", false),
                Err(DatesProblem::Failed),
                &own_bad,
                ours(),
                true,
                blocked(Blocked::Dates { limited: false }),
                &["dates", MAIN_ASK],
            ),
            (
                ("1.3.0", false),
                Ok(vec![hours_ago("1.3.1", 100)]),
                &main_bad,
                Optional::Present,
                false,
                skip(Skip::NotListed),
                &["dates"],
            ),
            // 같은 버전이 두 번 실렸으면 하나라도 앞날이면 앞날이다
            (
                ("1.3.0", false),
                two_dates(),
                &main_bad,
                Optional::Present,
                false,
                skip(Skip::NotYetOut),
                &["dates"],
            ),
            // 4: 본체의 악성이 선택 꾸러미보다 먼저다
            (
                ("1.3.0", false),
                young(),
                &main_bad,
                Optional::Present,
                false,
                skip(Skip::Malicious),
                &["dates", MAIN_ASK],
            ),
            (
                ("1.3.0", false),
                young(),
                &main_unread,
                Optional::Present,
                false,
                blocked(Blocked::Unverified),
                &["dates", MAIN_ASK],
            ),
            // 6: 선택 꾸러미 → 올라옴 → 조각의 악성 → 조각을 읽지 못함 → npm
            (
                ("1.3.0", false),
                young(),
                &own_bad,
                Optional::Present,
                false,
                skip(Skip::NotOwnPieces),
                &["dates", MAIN_ASK, "optional 1.3.0"],
            ),
            (
                ("1.3.0", false),
                young(),
                &own_bad,
                Optional::Unread,
                false,
                skip(Skip::NotOwnPieces),
                &["dates", MAIN_ASK, "optional 1.3.0"],
            ),
            (
                ("1.3.0", false),
                young(),
                &own_bad,
                ours(),
                false,
                blocked(Blocked::PiecesNotReady),
                &[
                    "dates",
                    MAIN_ASK,
                    "optional 1.3.0",
                    "piece @demo/tool-plat 1.3.0",
                ],
            ),
            (
                ("1.3.0", false),
                young(),
                &alias_bad_piece_unread,
                ours(),
                true,
                skip(Skip::PieceMalicious),
                &[
                    "dates",
                    MAIN_ASK,
                    "optional 1.3.0",
                    "piece @demo/tool-plat 1.3.0",
                    OWN_ASK,
                ],
            ),
            (
                ("1.3.0", false),
                young(),
                &piece_unread,
                ours(),
                true,
                blocked(Blocked::Unverified),
                &[
                    "dates",
                    MAIN_ASK,
                    "optional 1.3.0",
                    "piece @demo/tool-plat 1.3.0",
                    OWN_ASK,
                ],
            ),
            (
                ("1.3.0", false),
                young(),
                &not_malicious,
                ours(),
                true,
                skip(Skip::OldNpm),
                &[
                    "dates",
                    MAIN_ASK,
                    "optional 1.3.0",
                    "piece @demo/tool-plat 1.3.0",
                    OWN_ASK,
                    "npm",
                ],
            ),
            // 선택 꾸러미가 없으면 npm만 본다
            (
                ("1.3.0", false),
                young(),
                &not_malicious,
                Optional::Absent,
                false,
                skip(Skip::OldNpm),
                &["dates", MAIN_ASK, "optional 1.3.0", "npm"],
            ),
        ];
        for (at, ((to, tail), dates, facts, optional, ready, want, order)) in
            cases.into_iter().enumerate()
        {
            for npm in [Some("11.16.999"), None] {
                let (got, asked) = chosen_named(NamedCase {
                    to,
                    tail,
                    dates: dates.clone(),
                    own: OwnCase {
                        optional: optional.clone(),
                        npm,
                        piece_at: &|name| day_ago(name).filter(|_| ready),
                        facts,
                        ..own_case()
                    },
                });
                assert_eq!(got.choice, want, "{at}");
                assert_eq!(got.note, Note::default(), "{at}");
                assert_eq!(asked, order, "{at}");
            }
        }
    }

    // 꼭 지금 나온 것은 지나가고 1초 뒤에 나올 것은 앞날이다.
    #[test]
    fn a_named_version_that_is_not_out_yet_is_refused() {
        assert!(matches!(
            named_npm("1.3.0", "2026-12-18T03:04:05Z").choice,
            Choice::Go(_)
        ));
        assert_eq!(
            named_npm("1.3.0", "2026-12-18T03:04:06Z").choice,
            Choice::Skip(Skip::NotYetOut)
        );
    }

    // 조각의 주소나 비공개 이름의 조건에 걸리면 자기 것이어도 확인할 수 없는 것이다. 조각의 이름은 어디에도 묻지 않는다.
    #[test]
    fn named_pieces_that_may_not_leave_are_not_own() {
        let other_registry = Rule {
            npm_default: false,
            ..TRUSTED
        };
        for (rule, private) in [
            (other_registry, &[][..]),
            (TRUSTED, &["@demo/tool-plat"][..]),
        ] {
            let case = named_case();
            let (got, asked) = chosen_named(NamedCase {
                own: OwnCase {
                    rule,
                    private,
                    ..case.own
                },
                ..case
            });
            assert_eq!(got.choice, Choice::Skip(Skip::NotOwnPieces), "{private:?}");
            assert_eq!(asked, ["dates", MAIN_ASK, "optional 1.3.0"], "{private:?}");
        }
    }

    // 이미 깔린 버전이나 낮은 버전은 조회의 한도와 상관없이 같은 답이다.
    #[test]
    fn a_named_version_not_higher_asks_nothing() {
        for to in ["1.2.3", "1.2.2", "0.9.9"] {
            for dates in [
                Ok(vec![hours_ago(to, 100)]),
                Err(DatesProblem::Limited),
                Err(DatesProblem::Failed),
            ] {
                let (got, asked) = chosen_named(NamedCase {
                    to,
                    dates,
                    ..named_case()
                });
                assert_eq!(got, Choice::Skip(Skip::NotHigher).into(), "{to}");
                assert!(asked.is_empty(), "{to}: {asked:?}");
            }
        }
    }

    #[test]
    fn a_named_version_outside_three_parts_is_not_listed() {
        for to in ["1.3", "1.3.0-rc.1", "", "v1.3.0", "1.3.0 ", "1.03.0"] {
            let (got, asked) = chosen_named(NamedCase { to, ..named_case() });
            assert_eq!(got, Choice::Skip(Skip::NotListed).into(), "{to:?}");
            assert!(asked.is_empty(), "{to:?}: {asked:?}");
        }
    }

    #[test]
    fn an_unread_malice_never_installs_a_named_version() {
        let unread = Choice::Blocked(Blocked::Unverified);
        // 본체: 72시간이 지난 것도, 취약점 조회의 주소가 기본값이 아닌 것도 같다
        for hours in [5, 72, 1000] {
            for rule in [TRUSTED, Rule::default()] {
                let case = named_case();
                let (got, _) = chosen_named(NamedCase {
                    dates: Ok(vec![hours_ago("1.3.0", hours)]),
                    own: OwnCase {
                        rule,
                        facts: &|_, _, _| Fact::Unread,
                        ..case.own
                    },
                    ..case
                });
                assert_eq!(got.choice, unread, "{hours} {rule:?}");
            }
        }
        // 자기 것 가운데 하나만 읽지 못함: 별칭, 조각
        for unread_one in ["1.3.0-plat", "@demo/tool-plat"] {
            let case = named_case();
            let (got, _) = chosen_named(NamedCase {
                own: OwnCase {
                    facts: &|name, version, _| {
                        if name == unread_one || version == unread_one {
                            Fact::Unread
                        } else {
                            Fact::Ungraded { malicious: false }
                        }
                    },
                    ..case.own
                },
                ..case
            });
            assert_eq!(got.choice, unread, "{unread_one}");
        }
    }

    // 악성은 나온 지 얼마가 됐든, 주소가 기본값이든 아니든 거절한다. 등급이 딸려 온 답도 같다.
    #[test]
    fn a_malicious_named_version_is_refused_at_any_age() {
        for hours in [5, 72, 1000] {
            for rule in [TRUSTED, Rule::default()] {
                let case = named_case();
                let (got, _) = chosen_named(NamedCase {
                    dates: Ok(vec![hours_ago("1.3.0", hours)]),
                    own: OwnCase {
                        rule,
                        facts: &|_, _, _| Fact::Graded {
                            malicious: true,
                            fixes: vec![],
                            unknown: false,
                        },
                        ..case.own
                    },
                    ..case
                });
                assert_eq!(got.choice, Choice::Skip(Skip::Malicious), "{hours}");
            }
        }
    }

    #[test]
    fn a_named_item_without_a_key_is_not_asked() {
        // Claude: 묻지 않고 간다
        for hours in [5, 100] {
            let list = vec![hours_ago("2.1.99", hours)];
            let (got, asked) = named_claude(list, "2.1.99", &["@anthropic-ai/"]);
            assert!(matches!(got.choice, Choice::Go(_)), "{got:?}");
            assert_eq!((asked.len(), got.note.named), (0, hours == 5));
        }
        // npm: 72시간이 지났거나 선택 꾸러미가 없으면 묻지 않고 가고, 안 됐는데 자기 것이 있으면 확인할 수 없는 것이다
        let keyless = |hours: i64, optional: Optional| {
            let case = named_case();
            chosen_named(NamedCase {
                dates: Ok(vec![hours_ago("1.3.0", hours)]),
                own: OwnCase {
                    private: &["@demo/tool"],
                    optional,
                    ..case.own
                },
                ..case
            })
        };
        let alias_only = || own(&[("1.3.0-plat", day_ago(""))], &[]);
        for (hours, optional, goes) in [
            (100, alias_only(), true),
            (5, Optional::Absent, true),
            (5, alias_only(), false),
        ] {
            let (got, asked) = keyless(hours, optional);
            if goes {
                assert!(matches!(got.choice, Choice::Go(_)), "{got:?}");
            } else {
                assert_eq!(got.choice, Choice::Skip(Skip::NotOwnPieces));
            }
            assert!(!asked.iter().any(|a| a.starts_with("facts")), "{asked:?}");
        }
    }

    // 나온 날을 읽지 못한 끝은 처리 봇이 자기 명령으로 깔 수 있는 끝이다. 물을 열쇠가 있으면 악성인지는 묻고 답한다.
    #[test]
    fn unread_dates_still_ask_whether_the_named_version_is_malicious() {
        let malice = |malicious: bool| Fact::Ungraded { malicious };
        for (problem, blocked) in [
            (
                DatesProblem::Failed,
                "demo-book demo-tool: 하지 못함 (나온 날을 읽지 못함)",
            ),
            (
                DatesProblem::Limited,
                "demo-book demo-tool: 하지 못함 (나온 날을 읽지 못함: 요청 한도가 참)",
            ),
        ] {
            let malicious = "demo-book demo-tool: 올리지 않음 (올릴 버전이 악성으로 알려짐)";
            // (악성 여부의 답, 비공개 이름의 패턴, 줄, 물은 것)
            for (fact, private, want, order) in [
                (malice(true), &[][..], malicious, &["dates", MAIN_ASK][..]),
                (Fact::Unread, &[], blocked, &["dates", MAIN_ASK]),
                (malice(false), &[], blocked, &["dates", MAIN_ASK]),
                // 열쇠가 없으면 이름을 밖으로 내보내지 않는다
                (malice(true), &["@demo/tool"], blocked, &["dates"]),
            ] {
                let case = named_case();
                let (got, asked) = chosen_named(NamedCase {
                    dates: Err(problem),
                    own: OwnCase {
                        private,
                        facts: &|_, _, _| fact.clone(),
                        ..case.own
                    },
                    ..case
                });
                assert_eq!(got.note, Note::default());
                let line = Line {
                    device: "demo-book".into(),
                    name: Some("demo-tool".into()),
                    what: match got.choice {
                        Choice::Skip(skip) => What::Skip(skip),
                        Choice::Blocked(why) => What::Blocked(why),
                        Choice::Go(go) => panic!("{go:?}"),
                    },
                    note: got.note,
                };
                assert_eq!(line.printed(), want, "{problem:?} {fact:?} {private:?}");
                assert_eq!(asked, order, "{problem:?} {fact:?} {private:?}");
            }
        }
    }

    // 깔린 버전과 적은 버전에 급한 권고가 있고 고친 버전이 따로 있어도, 등급 없이 악성만 묻고 적은 버전으로만 간다.
    #[test]
    fn an_urgent_vuln_does_not_change_the_named_version() {
        for hours in [5, 100] {
            let case = named_case();
            let (got, asked) = chosen_named(NamedCase {
                dates: Ok(vec![
                    hours_ago("1.2.9", 200),
                    hours_ago("1.3.0", hours),
                    hours_ago("1.4.0", 1),
                    hours_ago("1.3.9", 100),
                ]),
                own: OwnCase {
                    optional: Optional::Absent,
                    facts: &|_, version, _| {
                        if version == "1.4.0" {
                            clean()
                        } else {
                            open_to("1.4.0")
                        }
                    },
                    ..case.own
                },
                ..case
            });
            let Choice::Go(go) = &got.choice else {
                panic!("{got:?}")
            };
            assert_eq!(
                (go.to.to_string().as_str(), go.exception),
                ("1.3.0", false),
                "{hours}"
            );
            assert_eq!((got.note.exception, got.note.closed), (false, None));
            assert_eq!(asked[1], MAIN_ASK, "{hours}");
        }
    }

    #[test]
    fn a_named_try_does_not_rest() {
        let with = |resting: bool| {
            let case = named_case();
            chosen_named(NamedCase {
                own: OwnCase {
                    rule: Rule { resting, ..TRUSTED },
                    ..case.own
                },
                ..case
            })
        };
        assert!(matches!(with(true).0.choice, Choice::Go(_)));
        assert_eq!(with(true), with(false));
    }
}
