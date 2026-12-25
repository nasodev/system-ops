// 공개 정보 조회의 중심입니다. 하루 캐시를 쓰고, 출처별로 성공·실패를 기록합니다.
// 출처가 시간 초과·연결 실패를 한 번 내면 그 실행이 끝날 때까지 그 출처로는 요청하지 않고(차단기),
// 실행 전체 시한이 지나도 남은 요청을 보내지 않습니다.
// 출처가 요청 한도(429, 머리가 달린 403)를 알리면 그 실행이 끝날 때까지 그 한도의 열쇠로는 요청하지 않고,
// 다시 찰 때를 알면 캐시 폴더에 적어 다음 실행도 그때까지 묻지 않습니다(지금 + 61분을 넘지 않게).
// 한도는 한도의 열쇠마다 따로 기억합니다. 열쇠는 출처 이름이고, GitHub 토큰을 실은 요청만 github-login입니다. 차단기와 조회 기록은 어느 쪽이든 출처 이름을 씁니다.
// 한 실행에서 같은 캐시 열쇠로는 요청을 한 번만 보냅니다. 다시 물으면 읽어 둔 값으로 답합니다.
// get_quiet_with만 다릅니다. 오프라인과 시한과 한도는 똑같이 지키지만, 기록·차단기·캐시를 건드리지 않습니다. 요청은 한 번만 보내고, 토큰을 실은 요청이 거절된 때만 아래 줄대로 토큰 없이 한 번 더 보냅니다. 토큰을 실은 요청이 응답을 받으면 github-token의 기록만은 이 길에서도 남깁니다.
// fetch_fresh도 다릅니다. 조회 캐시를 읽지도 쓰지도 않고 이번 실행에서 망으로 받은 것만 주며, 이미 물은 열쇠를 fetch 쪽과 따로 기억합니다.
// GitHub 토큰을 실은 요청이 거절되면(401, 한도 표시 없는 403) 같은 주소를 토큰 없이 한 번 다시 묻고, 거절은 github-token의 기록에 남깁니다.
// 401, 둘째 403, 권한이 붙은 토큰(x-oauth-scopes) 뒤에는 그 실행이 끝날 때까지 토큰을 싣지 않습니다.

pub mod cache;
pub mod http;
pub mod token;

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::config::Sources;
use crate::lookup::GITHUB_TOKEN;
use crate::model::Scope;
use cache::Cache;
use http::{Http, Login, LoginBody, NetError, RateLimit};

// 캐시 유효 기간은 24시간입니다.
pub const DAY: chrono::Duration = chrono::Duration::hours(24);

// 오프라인이라 조회하지 못한 출처에 남기는 오류 문구입니다.
// 이 문구가 있는 기록은 조회 실패 finding을 만들지 않습니다.
pub const OFFLINE_ERROR: &str = "오프라인이라 조회하지 않음";

// 실행 전체 시한이 지나 요청하지 않은 출처에 남기는 오류 문구입니다.
pub const DEADLINE_ERROR: &str = "시간 제한으로 생략";

// 차단기가 열린 뒤 요청을 건너뛴 출처의 오류 문구 끝에 붙는 말입니다. 예: `시간 초과 (이후 요청 생략)`
const SKIPPED_SUFFIX: &str = " (이후 요청 생략)";

// 요청 한도에 걸린 출처에 남기는 오류 문구입니다. 다시 찰 때를 알면 limit_error가 그 시각을 덧붙입니다.
pub const LIMIT_ERROR: &str = "요청 한도가 참";

// 한도의 다시 찰 때를 기억하는 가장 긴 동안입니다. 적을 때는 여기서 자르고, 읽을 때 더 먼 때는 버립니다.
pub const LIMIT_MAX: chrono::Duration = chrono::Duration::minutes(61);

// GitHub 토큰을 실은 요청의 한도 열쇠입니다. 싣지 않은 요청의 한도 열쇠는 출처 이름입니다.
pub const LOGIN_LIMIT: &str = "github-login";

// 토큰을 실은 요청이 401을 받았을 때 github-token의 기록에 남기는 글입니다.
const TOKEN_REFUSED: &str = "토큰이 거절됨";

// 토큰을 실은 요청이 한도 표시 없는 403을 받았을 때 github-token의 기록에 남기는 글입니다.
const TOKEN_BLOCKED: &str = "토큰으로 읽지 못함 (403)";

// 토큰을 실은 요청의 성공한 응답에 권한 머리(x-oauth-scopes)의 값이 있었을 때 github-token의 기록에 남기는 글입니다.
const TOKEN_SCOPED: &str = "권한이 있는 토큰임";

// 요청 하나의 한도 열쇠입니다. carried는 그 요청이 토큰을 싣는가입니다.
fn limit_key(carried: bool, source: &str) -> &str {
    if carried { LOGIN_LIMIT } else { source }
}

// 토큰을 실은 요청의 결과가 거절(401, 한도 표시 없는 403)인가입니다. 거절된 물음은 토큰 없이 한 번 다시 묻습니다.
// 한도 표시가 있는 403은 RateLimited로 풀리므로 여기에 닿지 않습니다.
// 토큰을 실은 요청의 결과에만 묻습니다. 싣지 않은 요청이 받은 같은 상태는 보통 실패입니다.
// 거절의 기록과 토큰 버리기는 note_login_answer가 합니다. 거절로 보는 상태의 목록은 두 곳이 같아야 합니다. 한쪽을 바꾸면 함께 바꿉니다.
fn refused(result: &Result<String, NetError>) -> bool {
    matches!(result, Err(NetError::Status(401 | 403)))
}

// 한도의 오류 문구입니다. 시각은 이 맥의 시간대로 씁니다. 예: `요청 한도가 참 (04:39 뒤에 다시 읽음)`
pub fn limit_error(until: Option<DateTime<Utc>>) -> String {
    limit_error_in(until, &chrono::Local)
}

// limit_error와 같지만 시간대를 받습니다. 시험이 이 맥의 시간대에 기대지 않게 하려고 나눴습니다.
pub(crate) fn limit_error_in<Tz: TimeZone>(until: Option<DateTime<Utc>>, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    match until {
        Some(until) => format!(
            "{LIMIT_ERROR} ({} 뒤에 다시 읽음)",
            until.with_timezone(tz).format("%H:%M")
        ),
        None => LIMIT_ERROR.to_string(),
    }
}

// 출처 하나의 조회 결과입니다. 한 번이라도 실패하면 ok=false이고 첫 오류 문구를 남깁니다.
// cached=true는 네트워크 요청 없이 캐시로만 채운 출처이고, 그때 at은 캐시에 저장된 시각입니다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LookupStatus {
    pub source: String,
    pub ok: bool,
    pub error: Option<String>,
    pub at: DateTime<Utc>,
    // #[serde(default)]: 예전 보고서에는 이 필드가 없으므로 false로 읽습니다.
    #[serde(default)]
    pub cached: bool,
}

impl LookupStatus {
    // 오프라인이라 조회하지 않은 기록인지 봅니다.
    pub fn is_offline(&self) -> bool {
        self.error.as_deref() == Some(OFFLINE_ERROR)
    }
}

// 범위마다 이번 점검에서 쓴 조회 출처 이름입니다. 요청을 계획하는 곳(check.rs)에서 채웁니다.
// 보고서에는 그 범위가 쓴 출처의 조회 기록과 조회 실패(lookup.failed)만 넣습니다.
// 예: 회사 프로젝트만 쓴 packagist는 local.json에만 들어가고 personal.json에는 없습니다.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsedSources {
    personal: HashSet<String>,
    company: HashSet<String>,
}

impl UsedSources {
    // 이 범위가 출처를 썼다고 적습니다. 여러 번 적어도 한 번만 남습니다.
    pub fn add(&mut self, scope: Scope, source: &str) {
        let set = match scope {
            Scope::Personal => &mut self.personal,
            Scope::Company => &mut self.company,
        };
        set.insert(source.to_string());
    }

    pub fn contains(&self, scope: Scope, source: &str) -> bool {
        match scope {
            Scope::Personal => self.personal.contains(source),
            Scope::Company => self.company.contains(source),
        }
    }
}

// 출처 기록에 남길 사건 하나입니다.
enum Event {
    // 네트워크로 받는 데 성공했습니다.
    Network,
    // 캐시로 채웠습니다. 값은 캐시에 저장된 시각입니다.
    Cache(DateTime<Utc>),
    // 실패했습니다. 값은 오류 문구입니다.
    Failure(String),
}

// 조용히 한 번 물은 결과(Net::get_quiet_with)입니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuietGet {
    // 요청이 성공했습니다. 값은 받은 본문입니다.
    Body(String),
    // 요청을 보냈지만 본문을 받지 못했습니다. (응답 오류, 404, 시간 초과·연결 실패)
    Failed,
    // 요청을 보내지 않았습니다.
    NotAsked,
}

// 'a: 이 구조체가 빌려 쓰는 http·cache·sources보다 오래 살 수 없다는 표시입니다.
pub struct Net<'a> {
    pub http: &'a Http,
    pub cache: &'a Cache,
    pub sources: &'a Sources,
    pub offline: bool,
    pub statuses: Vec<LookupStatus>,
    // 이 시각이 지나면 남은 요청을 보내지 않습니다. None이면 시한이 없습니다.
    pub deadline: Option<Instant>,
    // 점검 중 생긴 경고입니다. (stderr에 바로 쓰지 않고 모아서 부르는 쪽이 보여 줍니다)
    pub warnings: Vec<String>,
    // OSV querybatch 응답에서 얻은 취약점 id별 modified 값입니다. 상세 캐시가 아직 맞는지 볼 때 씁니다.
    pub osv_modified: HashMap<String, String>,
    // 시간 초과·연결 실패가 난 출처입니다. 이 실행이 끝날 때까지 요청하지 않습니다.
    down: HashSet<String>,
    // 이 실행에서 요청을 실제로 보낸 캐시 열쇠입니다. fetch·fetch_refresh와 get_quiet_with가 적습니다.
    // 캐시로 답했거나 오프라인이거나 건너뛴 요청의 열쇠는 적지 않습니다. 여기에 있는 열쇠로는 다시 보내지 않습니다.
    requested: HashSet<String>,
    // 요청 한도에 걸린 한도의 열쇠(출처 이름이거나 github-login)와 다시 찰 때(모르면 None)입니다. 이 실행이 끝날 때까지 요청하지 않습니다.
    // 이 실행에서 걸린 것과, 캐시 폴더에 적혀 있어 처음 볼 때 읽어 온 것이 함께 들어갑니다.
    limited: HashMap<String, Option<DateTime<Utc>>>,
    // 이 실행에서 없다는 답(404)을 받은 열쇠입니다. 다시 물으면 지난 실행의 캐시가 있어도 없음으로 답합니다.
    not_found: HashSet<String>,
    // 이 실행에서 받았지만 캐시에 쓰지 못한 본문입니다(열쇠 → 본문). 다시 물으면 캐시보다 먼저 이것으로 답합니다.
    unsaved: HashMap<String, String>,
    // fetch_fresh가 이 실행에서 이미 물은 열쇠와 그때의 답입니다(받은 본문, 받지 못했으면 None). 그 함수만 읽고 적습니다.
    fresh: HashMap<String, Option<String>>,
    // 윗값 있는 물음(get_result_capped_with)이 마지막으로 쓴 한도 열쇠입니다. 오프라인이나 건너뛰기로 보내지 않은 물음의 것도 남습니다.
    // 그런 물음이 아직 없었으면 None입니다. last_limited가 이 열쇠를 봅니다.
    last_limit: Option<String>,
    // 이 실행에서 토큰을 버렸으면 true이고 끝날 때까지 싣지 않습니다. 디스크에는 적지 않습니다.
    token_off: bool,
    // 이 실행에서 토큰을 실은 요청이 받은 한도 표시 없는 403의 수입니다. 2가 되면 토큰을 버립니다.
    plain_403: u8,
    now: DateTime<Utc>,
}

impl<'a> Net<'a> {
    pub fn new(
        http: &'a Http,
        cache: &'a Cache,
        sources: &'a Sources,
        offline: bool,
        now: DateTime<Utc>,
    ) -> Net<'a> {
        Net {
            http,
            cache,
            sources,
            offline,
            statuses: Vec::new(),
            deadline: None,
            warnings: Vec::new(),
            osv_modified: HashMap::new(),
            down: HashSet::new(),
            requested: HashSet::new(),
            limited: HashMap::new(),
            not_found: HashSet::new(),
            unsaved: HashMap::new(),
            fresh: HashMap::new(),
            last_limit: None,
            token_off: false,
            plain_403: 0,
            now,
        }
    }

    // 경고를 모읍니다.
    pub fn warn(&mut self, message: String) {
        self.warnings.push(message);
    }

    // login이 Allowed이고 클라이언트가 그 주소에 토큰을 실을 수 있을 때만 토큰을 싣습니다.
    // GET 조회입니다. 순서는 이렇습니다.
    // 1) 24시간 안 캐시 2) offline이면 오래된 캐시라도 3) 요청 성공 시 캐시에 쓰고 ok 기록
    // 4) 실패하면 실패 기록 후 오래된 캐시라도 있으면 그것
    // 캐시에서 준 출처는 cached 기록으로 남습니다.
    // 404는 실패가 아니라 "없음"입니다. ok로 기록하고 None을 돌려주며 캐시에 쓰지 않습니다.
    // 요청을 실제로 보냈으면 답이 무엇이든 그 열쇠를 적어 둡니다. (get_quiet_with가 같은 곳을 다시 묻지 않습니다) 토큰을 실은 요청이 거절된 뒤 다시 묻기를 보내지 못한 때도 적습니다.
    // 같은 열쇠는 한 실행에 한 번만 보냅니다. 다시 물으면 요청 없이 읽어 둔 값(없으면 None)으로 답하고,
    // 그 실행에서 404를 받은 열쇠면 지난 실행의 캐시가 있어도 처음처럼 None이고,
    // 받은 본문을 캐시에 쓰지 못한 열쇠면 지난 실행의 캐시가 있어도 그 본문입니다.
    // 그 물음의 한도 열쇠가 요청 한도에 걸려 있으면 보내지 않고 실패로 적은 뒤 오래된 캐시라도 있으면 그것을 줍니다.
    pub fn fetch_with(
        &mut self,
        login: Login,
        source: &str,
        key: &str,
        url: &str,
    ) -> Option<String> {
        self.fetch_inner(login, source, key, url, false)
    }

    // 토큰을 붙이지 않는 물음입니다. 같은 이름의 _with를 Login::Never로 부릅니다.
    pub fn fetch(&mut self, source: &str, key: &str, url: &str) -> Option<String> {
        self.fetch_with(Login::Never, source, key, url)
    }

    // fetch와 같지만 24시간 안의 캐시가 있어도 먼저 요청합니다. 캐시가 낡았다고 이미 알 때 씁니다.
    // 요청하지 못하면(실패·오프라인·차단) 오래된 캐시를 그대로 줍니다.
    pub fn fetch_refresh(&mut self, source: &str, key: &str, url: &str) -> Option<String> {
        self.fetch_inner(Login::Never, source, key, url, true)
    }

    fn fetch_inner(
        &mut self,
        login: Login,
        source: &str,
        key: &str,
        url: &str,
        skip_fresh_cache: bool,
    ) -> Option<String> {
        // 이 실행에서 받은 답은 캐시보다 먼저 봅니다. 404를 받은 열쇠는 없음이고,
        // 받았지만 캐시에 쓰지 못한 열쇠는 그 본문입니다. 다시 물은 것은 새 기록을 남기지 않습니다.
        if self.not_found.contains(key) {
            return None;
        }
        if let Some(body) = self.unsaved.get(key) {
            return Some(body.clone());
        }
        if !skip_fresh_cache && let Some(body) = self.cache.get(key, DAY) {
            self.record_cache_hit(source, key);
            return Some(body);
        }
        if self.offline {
            let stale = self.cache.get_any_age(key);
            if stale.is_some() {
                self.record_cache_hit(source, key);
            } else {
                self.record_offline(source);
            }
            return stale;
        }
        // 이 실행에서 이미 보낸 열쇠는 다시 보내지 않고 새 기록도 남기지 않습니다.
        // (처음 요청이 fetch였으면 그 기록이 있고, get_quiet_with였으면 기록은 그 부르는 쪽이 정했습니다)
        if self.requested.contains(key) {
            return self.answer_again(key);
        }
        let result = self.request_get(login, source, url);
        // 건너뛴 요청(Skipped: 차단된 출처, 한도에 걸린 출처, 지난 시한)이 아니면 이 열쇠로 요청을 실제로 보낸 것입니다.
        if !matches!(result, Err(NetError::Skipped)) {
            self.requested.insert(key.to_string());
        }
        match result {
            Ok(body) => {
                if let Err(e) = self.cache.put(key, &body) {
                    self.warn(format!("경고: 캐시를 쓰지 못했습니다: {e:#}"));
                    self.unsaved.insert(key.to_string(), body.clone());
                }
                Some(body)
            }
            Err(NetError::NotFound) => {
                self.not_found.insert(key.to_string());
                None
            }
            Err(_) => self.cache.get_any_age(key),
        }
    }

    // 이 실행에서 이미 요청을 보낸 열쇠를 다시 물었을 때의 답입니다. 읽어 둔 값(없으면 None)입니다.
    // (404를 받았거나 받은 본문을 캐시에 쓰지 못한 열쇠는 fetch_inner가 처음에 이미 답했습니다)
    fn answer_again(&self, key: &str) -> Option<String> {
        self.cache.get_any_age(key)
    }

    // fetch와 같지만, 반드시 있어야 하는 주소(endoflife 제품, OSV 상세, KEV 목록)에 씁니다.
    // 온라인에서 None이면 404였거나 이미 실패로 남은 경우입니다. 404도 조회 실패로 남깁니다.
    // (실패 기록은 첫 문구만 남으므로, 이미 다른 실패가 있으면 그 문구가 그대로입니다)
    pub fn fetch_required(&mut self, source: &str, key: &str, url: &str) -> Option<String> {
        let body = self.fetch(source, key, url);
        self.require(source, body)
    }

    // fetch_required와 같지만 fetch_refresh처럼 24시간 안의 캐시가 있어도 먼저 요청합니다.
    pub fn fetch_required_refresh(&mut self, source: &str, key: &str, url: &str) -> Option<String> {
        let body = self.fetch_refresh(source, key, url);
        self.require(source, body)
    }

    // 이번 실행에서 망으로 받은 본문만 돌려주는 GET입니다. 토큰을 싣지 않습니다.
    // 조회 캐시를 읽지도 쓰지도 지우지도 않습니다. 어느 실패도(404 포함) 캐시의 본문으로 돌아가지 않고 None입니다.
    // key는 이 실행에서 이미 물은 것을 다시 찾는 이름일 뿐입니다. 다시 물으면 보내지 않고 그때의 답(받지 못했으면 None)을 줍니다.
    // 오프라인이거나 건너뛴 요청(한도, 차단된 출처, 지난 시한)은 보내지 않은 것이라 기억하지 않습니다.
    // fetch 쪽의 장부(requested, not_found, unsaved)는 건드리지 않습니다.
    // 요청 한도의 기억(`_limits/…`)은 지금처럼 읽고 적습니다.
    pub fn fetch_fresh(&mut self, source: &str, key: &str, url: &str) -> Option<String> {
        if let Some(answer) = self.fresh.get(key) {
            return answer.clone();
        }
        if self.offline {
            self.record_offline(source);
            return None;
        }
        let answer = match self.request_get(Login::Never, source, url) {
            Err(NetError::Skipped) => return None,
            result => result.ok(),
        };
        self.fresh.insert(key.to_string(), answer.clone());
        answer
    }

    fn require(&mut self, source: &str, body: Option<String>) -> Option<String> {
        if body.is_none() && !self.offline {
            self.record_not_found(source);
        }
        body
    }

    // 반드시 있어야 하는 주소가 404로 답했을 때 실패로 남깁니다.
    // fetch_required와, get·post로 받는 필수 주소(OSV querybatch, EPSS)가 함께 씁니다.
    pub fn record_not_found(&mut self, source: &str) {
        self.record_failure(source, NetError::NotFound.to_string());
    }

    // 캐시를 쓰지 않는 GET입니다. offline이면 요청하지 않고 None입니다.
    // 404는 ok로 기록하고 None을 돌려줍니다. 없다는 것이 문제인지는 부르는 쪽이 정합니다.
    // 그 밖의 오류는 실패로 기록하고 None입니다. 캐시는 부르는 쪽이 키를 정해서 따로 합니다.
    pub fn get(&mut self, source: &str, url: &str) -> Option<String> {
        self.get_result(source, url).ok()
    }

    // get과 같지만 결과를 그대로 돌려줍니다. 부르는 쪽이 404(NotFound)와 다른 실패를 가려야 할 때 씁니다.
    // offline이면 요청하지 않고 오프라인 기록을 남긴 뒤 Skipped입니다. 출처 기록은 get과 같습니다(404는 ok).
    pub fn get_result(&mut self, source: &str, url: &str) -> Result<String, NetError> {
        if self.offline {
            self.record_offline(source);
            return Err(NetError::Skipped);
        }
        self.request_get(Login::Never, source, url)
    }

    // login이 Allowed이고 클라이언트가 그 주소에 토큰을 실을 수 있을 때만 토큰을 싣습니다.
    // get_result와 같은 길(오프라인, 건너뛰기, 출처 기록)이고 몸만 cap바이트까지 읽습니다.
    // 넘으면 TooLarge이고 실패로 적히지만 연결 오류가 아니라 그 출처를 차단하지 않습니다.
    pub fn get_result_capped_with(
        &mut self,
        login: Login,
        source: &str,
        url: &str,
        cap: usize,
    ) -> Result<String, NetError> {
        let carried = self.sends_token(login, url);
        let limit = limit_key(carried, source);
        self.last_limit = Some(limit.to_string());
        if self.offline {
            self.record_offline(source);
            return Err(NetError::Skipped);
        }
        if self.skip_request(source, limit) {
            return Err(NetError::Skipped);
        }
        let result = self.send(carried, url, Some(cap));
        if carried && refused(&result) {
            // 다시 묻는 요청은 로그인 없는 쪽의 열쇠를 씁니다. 보내지 못해도 그 열쇠를 남깁니다.
            self.last_limit = Some(source.to_string());
            return self.again_without_login(source, url, Some(cap), result);
        }
        self.record_result(source, limit, &result);
        result
    }

    // 토큰을 붙이지 않는 물음입니다. 같은 이름의 _with를 Login::Never로 부릅니다.
    // 지금은 시험만 부릅니다. 제품 코드는 붙여도 되는지를 말하는 _with를 부릅니다.
    #[cfg(test)]
    pub fn get_result_capped(
        &mut self,
        source: &str,
        url: &str,
        cap: usize,
    ) -> Result<String, NetError> {
        self.get_result_capped_with(Login::Never, source, url, cap)
    }

    // 그 한도의 열쇠(출처 이름이거나 github-login)가 요청 한도로 막혔는지 봅니다. (이 실행에서 걸렸거나, 캐시 폴더에 적힌 다시 찰 때가 아직입니다)
    fn is_limited(&mut self, limit: &str) -> bool {
        self.limit_of(limit).is_some()
    }

    // 마지막 윗값 있는 물음(get_result_capped_with)이 쓴 한도 열쇠가 요청 한도로 막혔는지 봅니다.
    // 그 물음이 실패한 까닭이 한도인지를 가릴 때 씁니다. 그런 물음이 아직 없었으면 false입니다.
    pub fn last_limited(&mut self) -> bool {
        let Some(limit) = self.last_limit.clone() else {
            return false;
        };
        self.is_limited(&limit)
    }

    // 요청을 보내고 결과를 출처 기록에 남깁니다. fetch, fetch_fresh, get이 함께 씁니다.
    fn request_get(&mut self, login: Login, source: &str, url: &str) -> Result<String, NetError> {
        let carried = self.sends_token(login, url);
        let limit = limit_key(carried, source);
        if self.skip_request(source, limit) {
            return Err(NetError::Skipped);
        }
        let result = self.send(carried, url, None);
        if carried && refused(&result) {
            return self.again_without_login(source, url, None, result);
        }
        self.record_result(source, limit, &result);
        result
    }

    // 토큰을 실은 요청이 거절된 물음을 토큰 없이 한 번 다시 묻습니다. 기록을 남기는 두 길(request_get, get_result_capped_with)이 씁니다.
    // first는 토큰을 실은 요청의 결과입니다. 그 결과는 출처의 기록에 적지 않습니다(거절은 github-token의 기록에 남아 있습니다).
    // 로그인 없는 쪽의 한도, 차단, 실행 시한 때문에 보내지 못하면 skip_request가 출처에 적은 실패만 남기고 first를 그대로 돌려줍니다.
    // Skipped로 바꾸지 않습니다. 요청은 실제로 나갔으므로 fetch_inner가 그 열쇠를 물은 것으로 적어야 합니다.
    // 보냈으면 그 결과를 로그인 없는 쪽의 한도 열쇠(출처 이름)로 출처의 기록에 남기고 돌려줍니다.
    fn again_without_login(
        &mut self,
        source: &str,
        url: &str,
        cap: Option<usize>,
        first: Result<String, NetError>,
    ) -> Result<String, NetError> {
        if self.skip_request(source, source) {
            return first;
        }
        let again = self.send(false, url, cap);
        self.record_result(source, source, &again);
        again
    }

    // 이 물음을 이 주소로 보내면 토큰이 실리는가입니다. Net이 클라이언트에 이것을 묻는 곳은 여기 하나입니다.
    // 이 실행에서 토큰을 버렸으면 붙여도 되는 물음에도 싣지 않습니다.
    fn sends_token(&self, login: Login, url: &str) -> bool {
        !self.token_off && self.http.carries(url, login)
    }

    // 요청 하나를 보냅니다. Net이 클라이언트의 GET을 부르는 곳은 여기 하나입니다.
    // carried가 false면 토큰 없이 보냅니다. true면 토큰을 실어 보내고 그 결과를 note_login_answer에 보입니다.
    // cap이 있으면 몸을 그 바이트까지만 받습니다.
    fn send(&mut self, carried: bool, url: &str, cap: Option<usize>) -> Result<String, NetError> {
        if !carried {
            return match cap {
                Some(cap) => self.http.get_text_capped(url, cap),
                None => self.http.get_text(url),
            };
        }
        let answer = match cap {
            Some(cap) => self.http.get_text_capped_login(url, cap),
            None => self.http.get_text_login(url),
        };
        self.note_login_answer(&answer);
        answer.map(|answer| answer.body)
    }

    // 토큰을 실은 요청의 결과를 보고 github-token의 기록을 남깁니다. 거절로 보는 상태(401, 한도 표시 없는 403)는 위의 refused와 같아야 합니다. 한쪽을 바꾸면 함께 바꿉니다.
    // 401이면 실패로 적고 이 실행에서 토큰을 버립니다.
    // 한도 표시 없는 403이면 실패로 적고 수를 셉니다. 이 실행의 둘째에서 토큰을 버립니다(첫째 뒤에는 다른 물음에 계속 싣습니다).
    // 성공한 응답에 권한 머리의 값이 있었으면 실패로 적고 토큰을 버립니다. 받은 본문은 부르는 쪽이 그대로 씁니다.
    // 거절이 아니고 응답을 받았으면 성공입니다. 연결 오류가 아닌 결과(성공, 404, 한도, 다른 상태, 너무 큼)는 모두 응답을 받은 것으로 봅니다.
    // 시간 초과·연결 실패로 응답을 받지 못했으면 성공도 실패도 적지 않습니다.
    // 기록은 첫 실패의 글만 남기고 성공이 실패를 되돌리지 않으므로, 남는 글은 먼저 일어난 거절 하나이고 성공 뒤에 온 거절도 실패로 바뀝니다.
    fn note_login_answer(&mut self, answer: &Result<LoginBody, NetError>) {
        match answer {
            Err(NetError::Transport(_)) => {}
            Err(NetError::Status(401)) => {
                self.token_off = true;
                self.record(GITHUB_TOKEN, Event::Failure(TOKEN_REFUSED.to_string()));
            }
            Err(NetError::Status(403)) => {
                self.plain_403 = self.plain_403.saturating_add(1);
                if self.plain_403 >= 2 {
                    self.token_off = true;
                }
                self.record(GITHUB_TOKEN, Event::Failure(TOKEN_BLOCKED.to_string()));
            }
            // 결정 31. 이 갈래를 지우면 권한 머리를 보지 않습니다.
            Ok(body) if body.scoped => {
                self.token_off = true;
                self.record(GITHUB_TOKEN, Event::Failure(TOKEN_SCOPED.to_string()));
            }
            _ => self.record(GITHUB_TOKEN, Event::Network),
        }
    }

    // login이 Allowed이고 클라이언트가 그 주소에 토큰을 실을 수 있을 때만 토큰을 싣습니다.
    // 조용히 한 번 묻는 GET입니다. 읽어 둔 값이 낡았는지 한 번 확인할 때 씁니다.
    // 아래 가운데 하나라도 맞으면 아무것도 보내지 않고 아무것도 적지 않고 NotAsked입니다.
    //  - 오프라인입니다.
    //  - 이 실행이 그 열쇠(key)로 이미 요청을 보냈습니다. (답을 받았든 받지 못했든)
    //  - 그 출처의 조회 기록이 이미 실패이고 그 글이 한도의 글(LIMIT_ERROR로 시작)이 아닙니다.
    //  - 실행 전체 시한이 지났습니다.
    //  - 그 출처가 시간 초과·연결 실패로 차단돼 있습니다.
    //  - 이 요청의 한도 열쇠가 요청 한도로 막혔습니다. (이 실행에서 걸렸거나, 캐시 폴더에 적힌 다시 찰 때가 아직 지나지 않았습니다)
    // 아니면 열쇠를 적어 두고 요청을 한 번 보냅니다. 성공이면 Body(본문)이고 그 밖은 모두(404도) Failed입니다.
    // 어느 쪽이든 조회 기록(statuses)과 차단 목록(down)과 캐시를 건드리지 않고 경고도 내지 않습니다. 토큰을 실은 요청이 응답을 받았을 때의 github-token의 기록만은 남깁니다.
    // 다만 답이 요청 한도이면 보통 요청처럼 그 한도의 열쇠를 이 실행에서 막고, 다시 찰 때를 알면 캐시 폴더에 적습니다.
    // (그 파일을 쓰지 못해도 말없이 넘어갑니다)
    // 캐시를 바꿀지, 기록을 남길지(record_network)는 받은 본문을 읽어 본 부르는 쪽이 정합니다.
    // 토큰을 실은 요청이 거절되면 시한과 로그인 없는 쪽의 한도만 다시 보고 토큰 없이 한 번 더 묻습니다. 보내지 못하면 Failed입니다.
    pub fn get_quiet_with(&mut self, login: Login, source: &str, key: &str, url: &str) -> QuietGet {
        let carried = self.sends_token(login, url);
        let limit = limit_key(carried, source);
        // 한도의 글로 실패한 기록은 여기서 세지 않습니다. 한도는 아래 맨 끝에서 이 요청의 한도 열쇠로 봅니다.
        let failed = self.statuses.iter().any(|s| {
            s.source == source
                && !s.ok
                && !s
                    .error
                    .as_deref()
                    .is_some_and(|error| error.starts_with(LIMIT_ERROR))
        });
        let late = self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline);
        // 한도는 캐시 폴더의 파일을 읽을 수 있어 맨 끝에 둡니다.
        if self.offline
            || self.requested.contains(key)
            || failed
            || late
            || self.down.contains(source)
            || self.limit_of(limit).is_some()
        {
            return QuietGet::NotAsked;
        }
        self.requested.insert(key.to_string());
        let first = self.send(carried, url, None);
        let (result, limit) = if carried && refused(&first) {
            // 거절된 요청은 토큰 없이 한 번 다시 묻습니다. 그 앞에 실행 시한(이 자리에서 다시 잽니다)과 로그인 없는 쪽의 한도만 다시 봅니다.
            // 이 부름의 처음에 본 나머지 조건은 그 사이에 바뀌지 않습니다. 다시 물은 요청의 한도 열쇠는 출처 이름입니다.
            let late = self
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline);
            if late || self.limit_of(source).is_some() {
                return QuietGet::Failed;
            }
            (self.send(false, url, None), source)
        } else {
            (first, limit)
        };
        match result {
            Ok(body) => QuietGet::Body(body),
            Err(NetError::RateLimited(hit)) => {
                // 파일을 쓰지 못한 오류는 버립니다. 이 길은 기록도 경고도 남기지 않습니다.
                let _ = self.note_limit(limit, &hit);
                QuietGet::Failed
            }
            Err(_) => QuietGet::Failed,
        }
    }

    // 토큰을 붙이지 않는 물음입니다. 같은 이름의 _with를 Login::Never로 부릅니다.
    // 지금은 시험만 부릅니다. 제품 코드는 붙여도 되는지를 말하는 _with를 부릅니다.
    #[cfg(test)]
    pub fn get_quiet(&mut self, source: &str, key: &str, url: &str) -> QuietGet {
        self.get_quiet_with(Login::Never, source, key, url)
    }

    // 캐시를 쓰지 않는 POST입니다. offline이면 요청하지 않고 None입니다.
    // 캐시는 부르는 쪽이 키를 정해서 따로 합니다.
    pub fn post(&mut self, source: &str, url: &str, body: &serde_json::Value) -> Option<String> {
        if self.offline {
            self.record_offline(source);
            return None;
        }
        if self.skip_request(source, source) {
            return None;
        }
        let result = self.http.post_json(url, body);
        self.record_result(source, source, &result);
        result.ok()
    }

    // 요청을 보내지 말아야 하면 그 사실을 기록하고 true를 돌려줍니다.
    // 1) 이 요청의 한도 열쇠(limit)가 요청 한도로 막혔다(이 실행에서, 또는 캐시 폴더에 적힌 다시 찰 때가 아직 지나지 않음)
    // 2) 이 출처가 이미 시간 초과·연결 실패를 냈다 3) 실행 전체 시한이 지났다
    // 한도로 건너뛴 때의 문구에는 `(이후 요청 생략)`을 붙이지 않습니다.
    fn skip_request(&mut self, source: &str, limit: &str) -> bool {
        if let Some(until) = self.limit_of(limit) {
            self.record(source, Event::Failure(limit_error(until)));
            return true;
        }
        if self.down.contains(source) {
            self.mark_skipped(source);
            return true;
        }
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.record(source, Event::Failure(DEADLINE_ERROR.to_string()));
            return true;
        }
        false
    }

    // 차단된 출처의 오류 문구 끝에 `(이후 요청 생략)`을 한 번만 붙입니다.
    fn mark_skipped(&mut self, source: &str) {
        let found = self.statuses.iter_mut().find(|s| s.source == source);
        if let Some(status) = found
            && let Some(error) = &mut status.error
            && !status.ok
            && !error.ends_with(SKIPPED_SUFFIX)
        {
            error.push_str(SKIPPED_SUFFIX);
        }
    }

    // 요청 결과를 출처 기록에 남깁니다. 404는 "없음"이라 성공입니다.
    // 시간 초과·연결 실패(Transport)는 그 출처를 차단합니다.
    // 요청 한도(RateLimited)도 그 요청의 한도 열쇠를 막고, 다시 찰 때를 알면 캐시 폴더에 적은 뒤 그 때를 문구에 씁니다.
    fn record_result(&mut self, source: &str, limit: &str, result: &Result<String, NetError>) {
        match result {
            Ok(_) | Err(NetError::NotFound) => self.record(source, Event::Network),
            Err(NetError::RateLimited(hit)) => {
                let (until, written) = self.note_limit(limit, hit);
                if let Some(e) = written {
                    self.warn(format!("경고: 캐시를 쓰지 못했습니다: {e:#}"));
                }
                self.record(source, Event::Failure(limit_error(until)));
            }
            Err(e) => {
                if matches!(e, NetError::Transport(_)) {
                    self.down.insert(source.to_string());
                }
                self.record(source, Event::Failure(e.to_string()));
            }
        }
    }

    // 그 한도의 열쇠가 요청 한도로 막혔으면 Some(다시 찰 때, 모르면 None)입니다.
    // 이 실행에서 처음 보는 열쇠면 캐시 폴더에 적힌 때를 읽어, 아직 지나지 않았으면 이 실행 동안 막습니다.
    fn limit_of(&mut self, limit: &str) -> Option<Option<DateTime<Utc>>> {
        if let Some(until) = self.limited.get(limit) {
            return Some(*until);
        }
        let until = self.cache.limit_until(limit)?;
        self.limited.insert(limit.to_string(), Some(until));
        Some(Some(until))
    }

    // 받은 요청 한도로 그 한도의 열쇠를 이 실행 동안 막고 다시 찰 때를 정합니다.
    // retry-after(초)가 있으면 지금 + 그 초, 없으면 x-ratelimit-reset(epoch 초)입니다.
    // 그 때가 지금보다 늦지 않으면 모르는 것으로 보고, 지금 + LIMIT_MAX보다 늦으면 거기서 자릅니다.
    // 때를 알면 캐시 폴더에 적습니다. 돌려주는 값은 (그 때, 파일을 쓰지 못했으면 그 오류)입니다.
    fn note_limit(
        &mut self,
        limit: &str,
        hit: &RateLimit,
    ) -> (Option<DateTime<Utc>>, Option<anyhow::Error>) {
        let now = self.now;
        let cap = now + LIMIT_MAX;
        let until = match hit.retry_after {
            // 자를 때보다 긴 초는 자른 때와 같으므로, 더하기 전에 줄여 넘침을 막습니다.
            Some(secs) => {
                let secs = i64::try_from(secs)
                    .unwrap_or(i64::MAX)
                    .min(LIMIT_MAX.num_seconds());
                Some(now + chrono::Duration::seconds(secs))
            }
            None => hit
                .reset_at
                .and_then(|reset| DateTime::from_timestamp(reset, 0)),
        }
        .filter(|until| *until > now)
        .map(|until| until.min(cap));
        self.limited.insert(limit.to_string(), until);
        let written = until.and_then(|until| self.cache.put_limit(limit, until).err());
        (until, written)
    }

    // 캐시에서 값을 준 출처를 기록합니다. 시각은 캐시에 저장된 시각입니다.
    pub fn record_cache_hit(&mut self, source: &str, key: &str) {
        let saved_at = self.cache.saved_at(key).unwrap_or(self.now);
        self.record(source, Event::Cache(saved_at));
    }

    // 오프라인이라 조회하지 못했다는 기록을 남깁니다. 캐시에도 없어서 값을 못 얻은 출처에 씁니다.
    // 출처당 한 줄이라 여러 번 불러도 한 번만 남습니다.
    pub fn record_offline(&mut self, source: &str) {
        self.record(source, Event::Failure(OFFLINE_ERROR.to_string()));
    }

    // 요청은 성공했지만 내용을 쓸 수 없을 때처럼, 부르는 쪽이 알게 된 실패를 남깁니다.
    // 앞서 ok로 기록됐어도 실패로 바뀝니다.
    pub fn record_failure(&mut self, source: &str, error: String) {
        self.record(source, Event::Failure(error));
    }

    // 그 출처에 네트워크 성공을 적습니다. get_quiet_with로 받은 본문에서 쓸 값을 읽어 낸 부르는 쪽이 부릅니다.
    // 캐시로만 채운 기록은 네트워크 기록으로 바뀌고, 실패 기록은 되돌리지 않습니다. (아래 record의 규칙 그대로)
    pub fn record_network(&mut self, source: &str) {
        self.record(source, Event::Network);
    }

    // 출처당 한 줄만 둡니다. 처음 기록이 줄을 만듭니다.
    // - 실패는 ok=false로 바꾸고 첫 오류 문구만 남깁니다. 이후 성공은 실패를 되돌리지 않습니다.
    // - 캐시로만 채운 줄(cached)에 네트워크 성공이 오면 cached=false가 되고 시각은 이번 실행 시각입니다.
    // - 캐시로만 채운 줄에 다른 캐시 기록이 오면 가장 오래된 저장 시각을 남깁니다.
    fn record(&mut self, source: &str, event: Event) {
        let now = self.now;
        // iter_mut().find: 같은 출처의 기록을 고칠 수 있는 참조로 찾습니다.
        match self.statuses.iter_mut().find(|s| s.source == source) {
            Some(status) => match event {
                Event::Failure(error) if status.ok => {
                    status.ok = false;
                    status.error = Some(error);
                    status.cached = false;
                    status.at = now;
                }
                Event::Network if status.ok && status.cached => {
                    status.cached = false;
                    status.at = now;
                }
                Event::Cache(saved_at) if status.ok && status.cached && saved_at < status.at => {
                    status.at = saved_at;
                }
                _ => {}
            },
            None => {
                let (ok, error, cached, at) = match event {
                    Event::Network => (true, None, false, now),
                    Event::Cache(saved_at) => (true, None, true, saved_at),
                    Event::Failure(error) => (false, Some(error), false, now),
                };
                self.statuses.push(LookupStatus {
                    source: source.to_string(),
                    ok,
                    error,
                    at,
                    cached,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Sources;
    use cache::Cache;
    use chrono::{TimeZone, Utc};
    use http::{Http, RateLimit};

    fn t0() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    #[test]
    fn fetch_uses_fresh_cache_without_network() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/data")
            .with_body("net")
            .expect(0)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        cache.put("eol/data", "cached").unwrap();
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/data", server.url());
        assert_eq!(
            net.fetch("eol", "eol/data", &url).as_deref(),
            Some("cached")
        );
        mock.assert();
        // 캐시로만 채웠으니 cached 기록이 하나 남고, 시각은 캐시에 저장된 시각입니다.
        assert_eq!(net.statuses.len(), 1);
        assert!(net.statuses[0].ok && net.statuses[0].cached);
    }

    #[test]
    fn fetch_falls_back_to_stale_cache_on_error() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/data")
            .with_status(500)
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        Cache::new(dir.path().into(), t0())
            .put("eol/data", "old")
            .unwrap();
        let now = t0() + chrono::Duration::hours(25);
        let cache = Cache::new(dir.path().into(), now);
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, now);
        let url = format!("{}/data", server.url());
        assert_eq!(net.fetch("eol", "eol/data", &url).as_deref(), Some("old"));
        mock.assert();
        assert_eq!(net.statuses.len(), 1);
        assert_eq!(net.statuses[0].source, "eol");
        assert!(!net.statuses[0].ok);
        assert_eq!(net.statuses[0].error.as_deref(), Some("응답 오류 (500)"));
        assert_eq!(net.statuses[0].at, now);
    }

    #[test]
    fn successful_fetch_is_cached_and_recorded_ok() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/data")
            .with_body("fresh")
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/data", server.url());
        assert_eq!(net.fetch("eol", "eol/data", &url).as_deref(), Some("fresh"));
        // 두 번째는 캐시에서 나오므로 서버는 한 번만 불립니다.
        assert_eq!(net.fetch("eol", "eol/data", &url).as_deref(), Some("fresh"));
        mock.assert();
        assert_eq!(cache.get_any_age("eol/data").as_deref(), Some("fresh"));
        assert_eq!(net.statuses.len(), 1);
        assert!(net.statuses[0].ok);
        assert_eq!(net.statuses[0].error, None);
    }

    #[test]
    fn offline_never_calls_network() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/data")
            .with_body("net")
            .expect(0)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, true, t0());
        let url = format!("{}/data", server.url());
        assert_eq!(net.fetch("eol", "eol/data", &url), None);
        let body = serde_json::json!({"a": 1});
        assert_eq!(net.post("osv", &format!("{}/q", server.url()), &body), None);
        mock.assert();
        // 캐시에 없어서 얻지 못한 출처는 오프라인 기록이 하나씩 남습니다.
        assert_eq!(net.statuses.len(), 2);
        assert_eq!(net.statuses[0].source, "eol");
        assert_eq!(net.statuses[1].source, "osv");
        assert!(net.statuses.iter().all(|s| !s.ok && s.is_offline()));
        assert_eq!(net.statuses[0].error.as_deref(), Some(OFFLINE_ERROR));
    }

    #[test]
    fn offline_records_each_source_once_and_not_on_cache_hit() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        cache.put("eol/have", "cached").unwrap();
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, true, t0());
        // 캐시에 있으면 오프라인 기록이 아니라 cached 기록을 남깁니다.
        assert_eq!(
            net.fetch("eol", "eol/have", "http://127.0.0.1:9/x")
                .as_deref(),
            Some("cached")
        );
        assert_eq!(net.statuses.len(), 1);
        assert!(net.statuses[0].ok && net.statuses[0].cached);
        assert!(!net.statuses[0].is_offline());
        // 없으면 여러 번 불러도 출처당 한 줄입니다. get도 같습니다.
        net.fetch("npm", "npm/a", "http://127.0.0.1:9/a");
        net.fetch("npm", "npm/b", "http://127.0.0.1:9/b");
        net.get("npm", "http://127.0.0.1:9/c");
        net.get("github", "http://127.0.0.1:9/d");
        assert_eq!(net.statuses.len(), 3);
        assert_eq!(net.statuses[1].source, "npm");
        assert_eq!(net.statuses[2].source, "github");
        assert!(net.statuses[1..].iter().all(LookupStatus::is_offline));
        // 오프라인 기록은 오프라인으로만 알아봅니다. 일반 실패는 해당하지 않습니다.
        let failed = LookupStatus {
            source: "osv".into(),
            ok: false,
            error: Some("응답 오류 (500)".into()),
            at: t0(),
            cached: false,
        };
        assert!(!failed.is_offline());
    }

    #[test]
    fn offline_uses_stale_cache() {
        let dir = tempfile::tempdir().unwrap();
        Cache::new(dir.path().into(), t0())
            .put("eol/data", "old")
            .unwrap();
        let now = t0() + chrono::Duration::days(30);
        let cache = Cache::new(dir.path().into(), now);
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, true, now);
        assert_eq!(
            net.fetch("eol", "eol/data", "http://127.0.0.1:9/never")
                .as_deref(),
            Some("old")
        );
    }

    #[test]
    fn not_found_is_none_and_ok() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/data")
            .with_status(404)
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/data", server.url());
        assert_eq!(net.fetch("npm", "npm/data", &url), None);
        mock.assert();
        assert_eq!(net.statuses.len(), 1);
        assert!(net.statuses[0].ok);
        // 404는 캐시에 쓰지 않습니다.
        assert_eq!(cache.get_any_age("npm/data"), None);
    }

    #[test]
    fn error_text_has_no_url() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        // 닫힌 포트로 요청하면 연결 실패가 납니다.
        assert_eq!(
            net.fetch("eol", "eol/data", "http://127.0.0.1:9/secret-path"),
            None
        );
        // 영어 원문은 붙이지 않고 한국어 문구만 남깁니다.
        let error = net.statuses[0].error.clone().unwrap();
        assert_eq!(error, "연결 실패");
        assert!(!error.contains("127.0.0.1"), "{error}");
        assert!(!error.contains("secret-path"), "{error}");
    }

    #[test]
    fn timeout_and_other_transport_errors_are_korean() {
        let mut server = mockito::Server::new();
        // 머리는 바로 보내고 본문은 2초 뒤에 씁니다. 클라이언트 제한은 1초라서 시간 초과입니다.
        server
            .mock("GET", "/slow")
            .with_chunked_body(|w| {
                std::thread::sleep(std::time::Duration::from_secs(2));
                w.write_all(b"late")
            })
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::with_timeout(std::time::Duration::from_secs(1)).unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/slow", server.url());
        assert_eq!(net.get("osv", &url), None);
        assert_eq!(net.statuses[0].error.as_deref(), Some("시간 초과"));
        // 주소가 아닌 값처럼 연결·시간 초과가 아닌 오류는 "요청 실패"입니다.
        assert_eq!(net.get("npm", "not a url"), None);
        assert_eq!(net.statuses[1].error.as_deref(), Some("요청 실패"));
    }

    #[test]
    fn first_error_is_kept_and_success_does_not_clear_failure() {
        let mut server = mockito::Server::new();
        server.mock("GET", "/bad").with_status(500).create();
        server.mock("GET", "/worse").with_status(503).create();
        server.mock("GET", "/good").with_body("ok").create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();
        net.fetch("osv", "osv/a", &format!("{base}/good"));
        assert!(net.statuses[0].ok);
        net.fetch("osv", "osv/b", &format!("{base}/bad"));
        net.fetch("osv", "osv/c", &format!("{base}/worse"));
        net.fetch("osv", "osv/d", &format!("{base}/good"));
        assert_eq!(net.statuses.len(), 1);
        assert!(!net.statuses[0].ok);
        assert_eq!(net.statuses[0].error.as_deref(), Some("응답 오류 (500)"));
    }

    #[test]
    fn get_is_uncached_and_records_status() {
        let mut server = mockito::Server::new();
        let ok = server
            .mock("GET", "/ok")
            .with_body("fresh")
            .expect(2)
            .create();
        server.mock("GET", "/missing").with_status(404).create();
        server.mock("GET", "/bad").with_status(500).create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();
        // 캐시를 쓰지 않으니 두 번 다 서버로 갑니다.
        assert_eq!(
            net.get("epss", &format!("{base}/ok")).as_deref(),
            Some("fresh")
        );
        assert_eq!(
            net.get("epss", &format!("{base}/ok")).as_deref(),
            Some("fresh")
        );
        ok.assert();
        assert!(net.statuses[0].ok);
        // 404는 ok로 남고 None입니다.
        assert_eq!(net.get("epss", &format!("{base}/missing")), None);
        assert!(net.statuses[0].ok);
        assert_eq!(net.get("epss", &format!("{base}/bad")), None);
        assert!(!net.statuses[0].ok);
        assert_eq!(net.statuses[0].error.as_deref(), Some("응답 오류 (500)"));
        // offline이면 요청하지 않습니다.
        let mut offline = Net::new(&http, &cache, &sources, true, t0());
        assert_eq!(offline.get("epss", &format!("{base}/ok")), None);
        assert_eq!(offline.statuses.len(), 1);
        assert!(offline.statuses[0].is_offline());
    }

    #[test]
    fn post_sends_json_and_records_failure() {
        let mut server = mockito::Server::new();
        let ok = server
            .mock("POST", "/ok")
            .match_body(mockito::Matcher::Json(serde_json::json!({"q": 1})))
            .with_body("answer")
            .expect(1)
            .create();
        server.mock("POST", "/bad").with_status(502).create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let body = serde_json::json!({"q": 1});
        let base = server.url();
        assert_eq!(
            net.post("osv", &format!("{base}/ok"), &body).as_deref(),
            Some("answer")
        );
        ok.assert();
        assert_eq!(net.post("epss", &format!("{base}/bad"), &body), None);
        assert_eq!(net.statuses.len(), 2);
        assert!(net.statuses[0].ok);
        assert_eq!(net.statuses[1].source, "epss");
        assert!(!net.statuses[1].ok);
    }

    #[test]
    fn lookup_status_serializes_camel_case() {
        let status = LookupStatus {
            source: "osv".into(),
            ok: false,
            error: Some("x".into()),
            at: t0(),
            cached: true,
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["source"], "osv");
        assert_eq!(json["ok"], false);
        assert_eq!(json["error"], "x");
        assert!(json["at"].is_string());
        assert_eq!(json["cached"], true);
        let back: LookupStatus = serde_json::from_value(json).unwrap();
        assert_eq!(back, status);
    }

    #[test]
    fn old_reports_without_cached_field_read_as_false() {
        let json = serde_json::json!({
            "source": "osv", "ok": true, "error": null, "at": "2026-11-03T00:00:00Z"
        });
        let status: LookupStatus = serde_json::from_value(json).unwrap();
        assert!(!status.cached);
    }

    #[test]
    fn cache_hits_are_recorded_as_cached() {
        let mut server = mockito::Server::new();
        server.mock("GET", "/net").with_body("fresh").create();
        server.mock("GET", "/bad").with_status(500).create();
        let dir = tempfile::tempdir().unwrap();
        let saved = t0();
        let now = t0() + chrono::Duration::hours(1);
        let writer = Cache::new(dir.path().into(), saved);
        writer.put("eol/a", "a").unwrap();
        writer.put("npm/a", "a").unwrap();
        writer.put("pypi/a", "a").unwrap();
        let cache = Cache::new(dir.path().into(), now);
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, now);
        let base = server.url();

        // 캐시로만 채운 출처: ok=true, cached=true, at=캐시 저장 시각
        assert_eq!(
            net.fetch("eol", "eol/a", "http://127.0.0.1:9/x").as_deref(),
            Some("a")
        );
        assert_eq!(net.statuses.len(), 1);
        assert!(net.statuses[0].ok && net.statuses[0].cached);
        assert_eq!(net.statuses[0].error, None);
        assert_eq!(net.statuses[0].at, saved);

        // 캐시 뒤에 네트워크 성공이 오면 cached=false, 시각은 이번 실행 시각
        assert_eq!(
            net.fetch("npm", "npm/a", "http://127.0.0.1:9/x").as_deref(),
            Some("a")
        );
        assert!(net.statuses[1].cached);
        assert_eq!(
            net.fetch("npm", "npm/b", &format!("{base}/net")).as_deref(),
            Some("fresh")
        );
        assert!(net.statuses[1].ok && !net.statuses[1].cached);
        assert_eq!(net.statuses[1].at, now);
        // 이후 캐시 적중이 와도 네트워크 성공 기록은 그대로입니다.
        net.fetch("npm", "npm/a", "http://127.0.0.1:9/x");
        assert!(!net.statuses[1].cached);

        // 네트워크로 처음 성공한 출처는 cached=false
        net.fetch("kev", "kev/x", &format!("{base}/net"));
        assert!(net.statuses[2].ok && !net.statuses[2].cached);

        // 캐시 뒤의 실패는 실패로 바뀌고 cached가 꺼집니다. 이후 캐시 적중이 와도 실패는 그대로입니다.
        net.fetch("pypi", "pypi/a", "http://127.0.0.1:9/x");
        assert!(net.statuses[3].cached);
        net.fetch("pypi", "pypi/b", &format!("{base}/bad"));
        assert!(!net.statuses[3].ok && !net.statuses[3].cached);
        assert_eq!(net.statuses[3].error.as_deref(), Some("응답 오류 (500)"));
        net.fetch("pypi", "pypi/a", "http://127.0.0.1:9/x");
        assert!(!net.statuses[3].ok);

        // 오프라인에서 오래된 캐시를 준 경우도 cached 기록입니다.
        let mut offline = Net::new(&http, &cache, &sources, true, now);
        offline.fetch("eol", "eol/a", "http://127.0.0.1:9/x");
        assert!(offline.statuses[0].ok && offline.statuses[0].cached);
        assert_eq!(offline.statuses[0].at, saved);
    }

    #[test]
    fn hung_source_is_skipped_after_first_timeout() {
        let mut server = mockito::Server::new();
        // 머리는 바로 보내고 본문은 늦게 보냅니다. 클라이언트 제한(0.3초)보다 길어서 시간 초과입니다.
        let slow = server
            .mock("GET", "/slow")
            .with_chunked_body(|w| {
                std::thread::sleep(std::time::Duration::from_millis(800));
                w.write_all(b"late")
            })
            .expect(1)
            .create();
        // 느린 응답이 서버를 붙잡고 있을 수 있어서, 다른 출처는 다른 서버로 시험합니다.
        let mut other_server = mockito::Server::new();
        let other = other_server
            .mock("GET", "/other")
            .with_body("ok")
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        // 오래된 캐시가 있으면 차단 뒤에도 그것을 줍니다.
        cache.put("osv/old", "stale").unwrap();
        let http = Http::with_timeout(std::time::Duration::from_millis(300)).unwrap();
        let sources = Sources::default();
        let now = t0() + chrono::Duration::days(3);
        let cache = Cache::new(dir.path().into(), now);
        let mut net = Net::new(&http, &cache, &sources, false, now);
        let base = server.url();

        assert_eq!(net.get("osv", &format!("{base}/slow")), None);
        assert_eq!(net.statuses[0].error.as_deref(), Some("시간 초과"));
        // 첫 시간 초과 뒤에는 get·post·fetch 모두 요청 없이 끝납니다. (slow는 한 번만 불렸습니다)
        assert_eq!(net.get("osv", &format!("{base}/slow")), None);
        let body = serde_json::json!({"q": 1});
        assert_eq!(net.post("osv", &format!("{base}/slow"), &body), None);
        assert_eq!(net.fetch("osv", "osv/new", &format!("{base}/slow")), None);
        assert_eq!(
            net.fetch("osv", "osv/old", &format!("{base}/slow"))
                .as_deref(),
            Some("stale")
        );
        slow.assert();
        assert_eq!(net.statuses.len(), 1);
        assert!(!net.statuses[0].ok);
        assert_eq!(
            net.statuses[0].error.as_deref(),
            Some("시간 초과 (이후 요청 생략)")
        );
        // 다른 출처는 영향을 받지 않습니다.
        assert_eq!(
            net.get("npm", &format!("{}/other", other_server.url()))
                .as_deref(),
            Some("ok")
        );
        other.assert();
        assert!(net.statuses[1].ok);
    }

    #[test]
    fn deadline_skips_requests_and_serves_stale_cache() {
        let mut server = mockito::Server::new();
        let mock = server.mock("GET", "/x").with_body("net").expect(0).create();
        let dir = tempfile::tempdir().unwrap();
        Cache::new(dir.path().into(), t0())
            .put("eol/old", "stale")
            .unwrap();
        let now = t0() + chrono::Duration::days(3);
        let cache = Cache::new(dir.path().into(), now);
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, now);
        // 시한이 이미 지났습니다.
        net.deadline = Some(Instant::now() - std::time::Duration::from_secs(1));
        let url = format!("{}/x", server.url());
        assert_eq!(net.fetch("eol", "eol/old", &url).as_deref(), Some("stale"));
        assert_eq!(net.fetch("eol", "eol/none", &url), None);
        assert_eq!(net.get("npm", &url), None);
        assert_eq!(net.post("osv", &url, &serde_json::json!({})), None);
        mock.assert();
        assert_eq!(net.statuses.len(), 3);
        for status in &net.statuses {
            assert!(!status.ok);
            assert_eq!(status.error.as_deref(), Some("시간 제한으로 생략"));
        }
        // 시한 안이면 평소처럼 요청합니다.
        let mut ok_net = Net::new(&http, &cache, &sources, false, now);
        ok_net.deadline = Some(Instant::now() + std::time::Duration::from_secs(60));
        let live = server.mock("GET", "/live").with_body("live").create();
        assert_eq!(
            ok_net
                .get("npm", &format!("{}/live", server.url()))
                .as_deref(),
            Some("live")
        );
        live.assert();
    }

    // 캐시에 그 열쇠의 싱싱한 본문이 있어도 그것을 돌려주지 않고 망으로 받는다. 같은 Net의 두 번째는 받은 것을 다시 준다(요청은 한 번).
    // 받은 것은 캐시에 적지 않는다: 있던 글은 그대로이고, 없던 열쇠는 생기지 않는다.
    #[test]
    fn fetch_fresh_returns_only_what_this_run_received() {
        let mut server = mockito::Server::new();
        let live = server
            .mock("GET", "/kev")
            .with_body("new")
            .expect(2)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        cache.put("kev/catalog", "cached").unwrap();
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let url = format!("{}/kev", server.url());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        assert_eq!(
            net.fetch_fresh("kev", "kev/catalog", &url).as_deref(),
            Some("new")
        );
        assert_eq!(
            net.fetch_fresh("kev", "kev/catalog", &url).as_deref(),
            Some("new")
        );
        assert_eq!(cache.get_any_age("kev/catalog").as_deref(), Some("cached")); // 캐시의 글은 그대로다
        assert_eq!(cache.saved_at("kev/catalog"), Some(t0())); // 적어 둔 때도 그대로다
        // 캐시에 없던 열쇠: 받은 뒤에도 생기지 않는다(빈 폴더에 파일이 하나도 생기지 않는다). 다른 Net이라 요청은 한 번 더 나간다.
        let empty = tempfile::tempdir().unwrap();
        let bare = Cache::new(empty.path().into(), t0());
        let mut other = Net::new(&http, &bare, &sources, false, t0());
        assert_eq!(
            other.fetch_fresh("kev", "kev/catalog", &url).as_deref(),
            Some("new")
        );
        assert_eq!(bare.get_any_age("kev/catalog"), None);
        assert_eq!(std::fs::read_dir(empty.path()).unwrap().count(), 0);
        live.assert();
    }

    // 실패하면 캐시가 있어도 None이고, 같은 실행에서 다시 보내지 않는다.
    #[test]
    fn fetch_fresh_never_falls_back_to_the_cache() {
        let mut server = mockito::Server::new();
        let broken = server
            .mock("GET", "/kev")
            .with_status(500)
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        cache.put("kev/catalog", "cached").unwrap();
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let url = format!("{}/kev", server.url());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        assert_eq!(net.fetch_fresh("kev", "kev/catalog", &url), None);
        assert_eq!(net.fetch_fresh("kev", "kev/catalog", &url), None);
        broken.assert();
        assert_eq!(cache.get_any_age("kev/catalog").as_deref(), Some("cached")); // 캐시는 그대로다
        // 닫힌 포트, 지난 시한, 오프라인도 None이다. 뒤의 둘은 요청이 나가지 않는다.
        let idle = server.mock("GET", "/idle").expect(0).create();
        let idle_url = format!("{}/idle", server.url());
        let mut closed = Net::new(&http, &cache, &sources, false, t0());
        assert_eq!(
            closed.fetch_fresh("kev", "kev/catalog", "http://127.0.0.1:9/kev"),
            None
        );
        let mut late = Net::new(&http, &cache, &sources, false, t0());
        late.deadline = Some(Instant::now() - std::time::Duration::from_secs(1));
        assert_eq!(late.fetch_fresh("kev", "kev/catalog", &idle_url), None);
        let mut offline = Net::new(&http, &cache, &sources, true, t0());
        assert_eq!(offline.fetch_fresh("kev", "kev/catalog", &idle_url), None);
        idle.assert();
    }

    #[test]
    fn fetch_fresh_reads_404_as_nothing_and_does_not_ask_again() {
        let mut server = mockito::Server::new();
        let gone = server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .with_status(404)
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/v1/vulns/GHSA-demo-0001", server.url());
        assert_eq!(net.fetch_fresh("osv", "osv/v/GHSA-demo-0001", &url), None);
        assert_eq!(net.fetch_fresh("osv", "osv/v/GHSA-demo-0001", &url), None);
        gone.assert();
    }

    // 토큰을 든 클라이언트로, 토큰이 허용된 주소에 물어도 머리가 실리지 않는다.
    #[test]
    fn fetch_fresh_sends_no_login() {
        let mut server = mockito::Server::new();
        let bare = server
            .mock("GET", "/v1/vulns/GHSA-demo-0001")
            .match_header("authorization", mockito::Matcher::Missing)
            .with_body("{}")
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = login_http(&server.url());
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/v1/vulns/GHSA-demo-0001", server.url());
        assert_eq!(
            net.fetch_fresh("osv", "osv/v/GHSA-demo-0001", &url)
                .as_deref(),
            Some("{}")
        );
        bare.assert();
    }

    // 알리기 쪽의 받기는 그대로다: 같은 Net에서 fetch_fresh가 무엇을 받았든 fetch는 제 캐시와 제 장부만 본다.
    #[test]
    fn the_other_fetches_are_unchanged_beside_fetch_fresh() {
        let mut server = mockito::Server::new();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        // (가) 싱싱한 캐시가 있는 열쇠: fetch_fresh는 망의 것을, 뒤의 fetch는 캐시의 것을 준다. 요청은 한 번이고 캐시는 그대로다.
        cache.put("kev/catalog", "cached").unwrap();
        let live = server
            .mock("GET", "/kev")
            .with_body("new")
            .expect(1)
            .create();
        let url = format!("{}/kev", server.url());
        assert_eq!(
            net.fetch_fresh("kev", "kev/catalog", &url).as_deref(),
            Some("new")
        );
        assert_eq!(
            net.fetch("kev", "kev/catalog", &url).as_deref(),
            Some("cached")
        );
        live.assert();
        assert_eq!(cache.get_any_age("kev/catalog").as_deref(), Some("cached"));
        // (나) 캐시에 없는 열쇠: fetch_fresh가 받은 뒤에도 캐시에는 없고, fetch는 스스로 받아 제 캐시에 적는다
        //      (fetch_fresh가 그 열쇠를 fetch의 장부에 "물은 것"으로 적지 않았다). 요청은 둘이다.
        let again = server
            .mock("GET", "/other")
            .with_body("body")
            .expect(2)
            .create();
        let other_url = format!("{}/other", server.url());
        assert_eq!(
            net.fetch_fresh("kev", "demo/other", &other_url).as_deref(),
            Some("body")
        );
        assert_eq!(cache.get_any_age("demo/other"), None);
        assert_eq!(
            net.fetch("kev", "demo/other", &other_url).as_deref(),
            Some("body")
        );
        assert_eq!(cache.get_any_age("demo/other").as_deref(), Some("body"));
        again.assert();
    }

    #[test]
    fn fetch_refresh_ignores_fresh_cache_but_keeps_it_on_failure() {
        let mut server = mockito::Server::new();
        let ok = server
            .mock("GET", "/ok")
            .with_body("new")
            .expect(1)
            .create();
        server.mock("GET", "/bad").with_status(500).create();
        let dir = tempfile::tempdir().unwrap();
        // osv/v/a는 지난 값, osv/v/b는 24시간 안의 값입니다.
        Cache::new(dir.path().into(), t0() - chrono::Duration::hours(25))
            .put("osv/v/a", "old")
            .unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        cache.put("osv/v/b", "old-b").unwrap();
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();
        // 실패하면 읽어 둔 값을 그대로 줍니다.
        assert_eq!(
            net.fetch_refresh("osv", "osv/v/a", &format!("{base}/bad"))
                .as_deref(),
            Some("old")
        );
        // 24시간 안의 값이 있어도 먼저 요청하고, 받은 본문으로 캐시를 바꿉니다.
        assert_eq!(
            net.fetch_refresh("osv", "osv/v/b", &format!("{base}/ok"))
                .as_deref(),
            Some("new")
        );
        ok.assert();
        assert_eq!(cache.get_any_age("osv/v/b").as_deref(), Some("new"));
        // 이 실행에서 이미 보낸 열쇠는 다시 보내지 않고 읽어 둔 값으로 답합니다.
        assert_eq!(
            net.fetch_refresh("osv", "osv/v/a", &format!("{base}/ok"))
                .as_deref(),
            Some("old")
        );
        ok.assert();
    }

    #[test]
    fn get_quiet_asks_once_and_touches_nothing() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/demo")
            .with_body("new")
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        cache.put("npm/demo", "old").unwrap();
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/demo", server.url());
        // 읽어 둔 값으로 한 번 답합니다(요청 없음, 기록은 cached).
        assert_eq!(net.fetch("npm", "npm/demo", &url).as_deref(), Some("old"));
        let before = net.statuses.clone();
        assert_eq!(
            net.get_quiet("npm", "npm/demo", &url),
            QuietGet::Body("new".to_string())
        );
        assert_eq!(net.get_quiet("npm", "npm/demo", &url), QuietGet::NotAsked); // 같은 곳은 한 번만
        mock.assert();
        assert_eq!(net.statuses, before); // 기록은 그대로
        assert_eq!(cache.get("npm/demo", DAY).as_deref(), Some("old")); // 읽어 둔 값도 그대로
        assert!(net.warnings.is_empty());
        // record_network는 캐시로만 채운 기록을 네트워크 기록으로 바꿉니다.
        net.record_network("npm");
        assert!(net.statuses[0].ok && !net.statuses[0].cached);
    }

    #[test]
    fn get_quiet_is_not_asked_when_the_key_was_requested_or_the_source_failed() {
        let mut server = mockito::Server::new();
        let once = server
            .mock("GET", "/demo")
            .with_body("net")
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let url = format!("{}/demo", server.url());
        // (가) 이번 실행에서 fetch가 요청을 보낸 열쇠
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        assert_eq!(net.fetch("npm", "npm/demo", &url).as_deref(), Some("net"));
        assert_eq!(net.get_quiet("npm", "npm/demo", &url), QuietGet::NotAsked);
        // (나) 오프라인: 오프라인 기록도 남기지 않습니다.
        let mut net = Net::new(&http, &cache, &sources, true, t0());
        assert_eq!(net.get_quiet("npm", "npm/other", &url), QuietGet::NotAsked);
        assert!(net.statuses.is_empty());
        // (다) 그 출처가 이미 실패: 열쇠가 달라도 묻지 않고 기록의 글도 그대로입니다.
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        net.record_failure("npm", "demo".to_string());
        let before = net.statuses.clone();
        assert_eq!(net.get_quiet("npm", "npm/other", &url), QuietGet::NotAsked);
        assert_eq!(net.statuses, before);
        // (라) 시한이 지남: "시간 제한으로 생략" 기록도 남기지 않습니다.
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        net.deadline = Some(Instant::now() - std::time::Duration::from_secs(1));
        assert_eq!(net.get_quiet("npm", "npm/other", &url), QuietGet::NotAsked);
        assert!(net.statuses.is_empty());
        once.assert(); // 네 경우를 통틀어 요청은 (가)의 fetch 한 번뿐입니다.
    }

    #[test]
    fn a_failed_quiet_get_records_nothing_and_does_not_block_the_source() {
        // 500, 없다는 답(404), 머리 없는 403입니다.
        for status in [500, 404, 403] {
            let mut server = mockito::Server::new();
            let failing = server
                .mock("GET", "/demo")
                .with_status(status)
                .expect(1)
                .create();
            let next = server
                .mock("GET", "/other")
                .with_body("ok")
                .expect(1)
                .create();
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            cache.put("github/demo", "old").unwrap();
            let http = Http::new().unwrap();
            let sources = Sources::default();
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let base = server.url();
            assert_eq!(
                net.fetch("github", "github/demo", &format!("{base}/demo"))
                    .as_deref(),
                Some("old")
            );
            let before = net.statuses.clone();
            assert_eq!(
                net.get_quiet("github", "github/demo", &format!("{base}/demo")),
                QuietGet::Failed,
                "{status}"
            );
            failing.assert();
            assert_eq!(net.statuses, before, "{status}");
            assert_eq!(
                cache.get("github/demo", DAY).as_deref(),
                Some("old"),
                "{status}"
            );
            assert!(net.warnings.is_empty(), "{status}");
            // 그 출처는 막히지 않습니다. 같은 실행의 다음 보통 요청이 나갑니다.
            assert_eq!(
                net.fetch("github", "github/other", &format!("{base}/other"))
                    .as_deref(),
                Some("ok"),
                "{status}"
            );
            next.assert();
        }
    }

    // 요청 한도로 답하는 mock입니다. 403, 남은 수 0, 다시 찰 때(epoch 초)를 보냅니다.
    fn limited(server: &mut mockito::Server, path: &str, reset: DateTime<Utc>) -> mockito::Mock {
        server
            .mock("GET", path)
            .with_status(403)
            .with_header("x-ratelimit-remaining", "0")
            .with_header("x-ratelimit-reset", &reset.timestamp().to_string())
            .expect(1)
            .create()
    }

    // 그 출처의 조회 기록입니다.
    fn status_of<'n>(net: &'n Net, source: &str) -> &'n LookupStatus {
        net.statuses.iter().find(|s| s.source == source).unwrap()
    }

    #[test]
    fn limit_text_reads_in_the_given_time_zone() {
        let until = Utc.with_ymd_and_hms(2026, 11, 2, 19, 39, 0).unwrap();
        let seoul = chrono::FixedOffset::east_opt(9 * 3600).unwrap();
        assert_eq!(
            limit_error_in(Some(until), &seoul),
            "요청 한도가 참 (04:39 뒤에 다시 읽음)"
        );
        assert_eq!(limit_error_in(None, &seoul), "요청 한도가 참");
        assert_eq!(
            NetError::RateLimited(RateLimit {
                retry_after: None,
                reset_at: None
            })
            .to_string(),
            LIMIT_ERROR
        );
    }

    #[test]
    fn a_rate_limit_stops_only_that_source_for_the_rest_of_the_run() {
        let mut server = mockito::Server::new();
        let until = t0() + chrono::Duration::minutes(30);
        let a = limited(&mut server, "/a", until);
        let b = server.mock("GET", "/b").with_body("new").expect(0).create();
        let x = server.mock("GET", "/x").with_body("npm").expect(1).create();
        let dir = tempfile::tempdir().unwrap();
        // github/b의 캐시는 24시간이 지나 요청 차례까지 옵니다.
        Cache::new(dir.path().into(), t0() - chrono::Duration::hours(25))
            .put("github/b", "old")
            .unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();
        assert_eq!(net.fetch("github", "github/a", &format!("{base}/a")), None);
        // 한도에 걸린 출처에는 보내지 않고 읽어 둔 값을 나이와 상관없이 줍니다.
        assert_eq!(
            net.fetch("github", "github/b", &format!("{base}/b"))
                .as_deref(),
            Some("old")
        );
        // 다른 출처는 막히지 않습니다.
        assert_eq!(
            net.fetch("npm", "npm/x", &format!("{base}/x")).as_deref(),
            Some("npm")
        );
        a.assert();
        b.assert();
        x.assert();
        let github = status_of(&net, "github");
        assert!(!github.ok);
        assert_eq!(github.error, Some(limit_error(Some(until))));
        assert!(
            !github
                .error
                .as_deref()
                .unwrap()
                .ends_with(" (이후 요청 생략)")
        );
        assert!(status_of(&net, "npm").ok);
        assert_eq!(cache.limit_until("github"), Some(until));
    }

    #[test]
    fn a_remembered_limit_stops_the_next_run_until_it_refills() {
        let mut server = mockito::Server::new();
        let until = t0() + chrono::Duration::minutes(30);
        let a = limited(&mut server, "/a", until);
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let base = server.url();

        // 첫 실행(t0): github/a가 한도에 걸립니다.
        let cache = Cache::new(dir.path().into(), t0());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        assert_eq!(net.fetch("github", "github/a", &format!("{base}/a")), None);
        a.assert();

        // 둘째 실행(t0+10분, 같은 폴더): 다시 차기 전이라 github에는 보내지 않습니다.
        let early = server.mock("GET", "/b").with_body("new").expect(0).create();
        let keyless = server.mock("GET", "/c").with_body("new").expect(0).create();
        let posted = server
            .mock("POST", "/q")
            .with_body("new")
            .expect(0)
            .create();
        let x = server.mock("GET", "/x").with_body("npm").expect(1).create();
        let second = t0() + chrono::Duration::minutes(10);
        let cache = Cache::new(dir.path().into(), second);
        let mut net = Net::new(&http, &cache, &sources, false, second);
        assert_eq!(net.fetch("github", "github/b", &format!("{base}/b")), None);
        // 캐시 열쇠가 없는 get_result와 post도 같은 자리에서 막힙니다.
        assert!(matches!(
            net.get_result("github", &format!("{base}/c")),
            Err(NetError::Skipped)
        ));
        assert_eq!(
            net.post("github", &format!("{base}/q"), &serde_json::json!({})),
            None
        );
        assert_eq!(
            net.fetch("npm", "npm/x", &format!("{base}/x")).as_deref(),
            Some("npm")
        );
        early.assert();
        keyless.assert();
        posted.assert();
        x.assert();
        assert_eq!(
            status_of(&net, "github").error,
            Some(limit_error(Some(until)))
        );
        early.remove();

        // 셋째 실행(t0+31분, 같은 폴더): 다시 찼으니 묻습니다.
        let late = server.mock("GET", "/b").with_body("new").expect(1).create();
        let third = t0() + chrono::Duration::minutes(31);
        let cache = Cache::new(dir.path().into(), third);
        let mut net = Net::new(&http, &cache, &sources, false, third);
        assert_eq!(
            net.fetch("github", "github/b", &format!("{base}/b"))
                .as_deref(),
            Some("new")
        );
        late.assert();
        assert!(status_of(&net, "github").ok);
    }

    #[test]
    fn a_limit_too_far_ahead_is_cut_when_written_and_dropped_when_read() {
        let mut server = mockito::Server::new();
        let a = limited(&mut server, "/a", t0() + chrono::Duration::hours(3));
        let b = server.mock("GET", "/b").with_body("new").expect(1).create();
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let base = server.url();
        let cache = Cache::new(dir.path().into(), t0());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        assert_eq!(net.fetch("github", "github/a", &format!("{base}/a")), None);
        a.assert();
        // 지금 + 61분에서 자르고, 자른 때를 글과 파일에 함께 씁니다.
        let cut = t0() + chrono::Duration::minutes(61);
        assert_eq!(
            status_of(&net, "github").error,
            Some(limit_error(Some(cut)))
        );
        assert_eq!(cache.limit_until("github"), Some(cut));

        // 시계가 20분 뒤로 간 실행: 적힌 때가 81분 뒤라 버리고 묻습니다.
        let back = t0() - chrono::Duration::minutes(20);
        let cache = Cache::new(dir.path().into(), back);
        assert_eq!(cache.limit_until("github"), None);
        let mut net = Net::new(&http, &cache, &sources, false, back);
        assert_eq!(
            net.fetch("github", "github/b", &format!("{base}/b"))
                .as_deref(),
            Some("new")
        );
        b.assert();
    }

    #[test]
    fn a_limit_without_a_usable_time_stops_only_this_run() {
        // (가) 429, 머리 없음 (나) 403, 남은 수 0, 다시 찰 때가 이미 지남(t0-5분)
        let cases = [None, Some(t0() - chrono::Duration::minutes(5))];
        for reset in cases {
            let mut server = mockito::Server::new();
            let a = match reset {
                None => server.mock("GET", "/a").with_status(429).expect(1).create(),
                Some(reset) => limited(&mut server, "/a", reset),
            };
            let early = server.mock("GET", "/b").with_body("new").expect(0).create();
            let dir = tempfile::tempdir().unwrap();
            let http = Http::new().unwrap();
            let sources = Sources::default();
            let base = server.url();

            let cache = Cache::new(dir.path().into(), t0());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            assert_eq!(net.fetch("github", "github/a", &format!("{base}/a")), None);
            assert_eq!(net.fetch("github", "github/b", &format!("{base}/b")), None);
            a.assert();
            early.assert();
            assert_eq!(
                status_of(&net, "github").error.as_deref(),
                Some("요청 한도가 참"),
                "{reset:?}"
            );
            assert_eq!(cache.limit_until("github"), None, "{reset:?}");
            assert!(
                !dir.path().join("_limits/github.json").exists(),
                "{reset:?}"
            );
            early.remove();

            // 다음 실행(t0+1분)은 다시 묻습니다.
            let late = server.mock("GET", "/b").with_body("new").expect(1).create();
            let next = t0() + chrono::Duration::minutes(1);
            let cache = Cache::new(dir.path().into(), next);
            let mut net = Net::new(&http, &cache, &sources, false, next);
            assert_eq!(
                net.fetch("github", "github/b", &format!("{base}/b"))
                    .as_deref(),
                Some("new"),
                "{reset:?}"
            );
            late.assert();
        }
    }

    #[test]
    fn the_same_key_is_sent_once_per_run() {
        let mut server = mockito::Server::new();
        let bad = server
            .mock("GET", "/bad")
            .with_status(500)
            .expect(1)
            .create();
        let gone = server
            .mock("GET", "/gone")
            .with_status(404)
            .expect(1)
            .create();
        let ok = server
            .mock("GET", "/ok")
            .with_body("new")
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let writer = Cache::new(dir.path().into(), t0() - chrono::Duration::hours(25));
        writer.put("npm/bad", "old").unwrap();
        writer.put("npm/gone", "old").unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();

        // 500을 두 번 묻기: 요청 1, 두 답 모두 읽어 둔 값입니다.
        for _ in 0..2 {
            assert_eq!(
                net.fetch("npm", "npm/bad", &format!("{base}/bad"))
                    .as_deref(),
                Some("old")
            );
        }
        bad.assert();
        // 404를 두 번 묻기: 지난 캐시가 있어도 두 답 모두 없음입니다.
        for _ in 0..2 {
            assert_eq!(
                net.fetch_refresh("npm", "npm/gone", &format!("{base}/gone")),
                None
            );
        }
        gone.assert();
        // 성공한 열쇠를 fetch_refresh로 다시: 둘째 답은 받은 본문입니다.
        for _ in 0..2 {
            assert_eq!(
                net.fetch_refresh("npm", "npm/ok", &format!("{base}/ok"))
                    .as_deref(),
                Some("new")
            );
        }
        ok.assert();
        // 그 뒤 get_quiet는 지금처럼 묻지 않습니다.
        assert_eq!(
            net.get_quiet("npm", "npm/ok", &format!("{base}/ok")),
            QuietGet::NotAsked
        );
        ok.assert();
    }

    #[test]
    fn a_404_in_this_run_beats_a_fresh_cache() {
        let mut server = mockito::Server::new();
        let gone = server
            .mock("GET", "/gone")
            .with_status(404)
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        // 24시간 안의 캐시가 있는 열쇠입니다.
        let cache = Cache::new(dir.path().into(), t0());
        cache.put("npm/gone", "old").unwrap();
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/gone", server.url());
        assert_eq!(net.fetch_refresh("npm", "npm/gone", &url), None);
        let before = net.statuses.clone();
        // 그 뒤의 보통 fetch도 캐시가 아니라 없음으로 답하고, 새 기록을 남기지 않습니다.
        assert_eq!(net.fetch("npm", "npm/gone", &url), None);
        gone.assert();
        assert_eq!(net.statuses, before);
    }

    #[test]
    fn a_body_that_could_not_be_cached_still_answers_the_run() {
        let mut server = mockito::Server::new();
        let x = server.mock("GET", "/x").with_body("new").expect(1).create();
        let dir = tempfile::tempdir().unwrap();
        // <캐시 폴더>/npm이 보통 파일이라 npm/x를 쓰지 못합니다.
        std::fs::write(dir.path().join("npm"), "").unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/x", server.url());

        // 두 번 묻기: 요청 1, 두 답 모두 받은 본문입니다. 둘째 물음은 기록도 경고도 새로 남기지 않습니다.
        assert_eq!(net.fetch("npm", "npm/x", &url).as_deref(), Some("new"));
        let (statuses, warnings) = (net.statuses.clone(), net.warnings.clone());
        assert_eq!(warnings.len(), 1);
        assert_eq!(net.fetch("npm", "npm/x", &url).as_deref(), Some("new"));
        x.assert();
        assert_eq!(net.statuses, statuses);
        assert_eq!(net.warnings, warnings);
    }

    #[test]
    fn a_refreshed_body_that_could_not_be_cached_beats_the_older_fresh_cache() {
        use std::os::unix::fs::PermissionsExt;
        let mut server = mockito::Server::new();
        let y = server.mock("GET", "/y").with_body("new").expect(1).create();
        let dir = tempfile::tempdir().unwrap();
        // npm/y에는 24시간 안의 캐시가 있고, 그 폴더는 읽기만 됩니다.
        let cache = Cache::new(dir.path().into(), t0());
        cache.put("npm/y", "old").unwrap();
        let folder = dir.path().join("npm");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        // root는 폴더 권한과 상관없이 쓰므로 이 시험이 볼 것이 없습니다.
        if std::fs::write(folder.join("probe"), "").is_ok() {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
            return;
        }
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/y", server.url());

        // fetch_refresh로 받은 본문을 쓰지 못했으면, 뒤의 보통 fetch는 24시간 안의 옛 캐시가 아니라 그 본문입니다.
        let refreshed = net.fetch_refresh("npm", "npm/y", &url);
        let again = net.fetch("npm", "npm/y", &url);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(refreshed.as_deref(), Some("new"));
        assert_eq!(again.as_deref(), Some("new"));
        y.assert();
        assert_eq!(net.warnings.len(), 1);
    }

    #[test]
    fn get_quiet_follows_the_rate_limit() {
        let http = Http::new().unwrap();
        let sources = Sources::default();

        // (가) 같은 실행: fetch가 한도를 받은 뒤에는 다른 열쇠로도 묻지 않습니다.
        let mut server = mockito::Server::new();
        let a = limited(&mut server, "/a", t0() + chrono::Duration::minutes(30));
        let other = server
            .mock("GET", "/other")
            .with_body("new")
            .expect(0)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();
        assert_eq!(net.fetch("github", "github/a", &format!("{base}/a")), None);
        assert_eq!(
            net.get_quiet("github", "github/other", &format!("{base}/other")),
            QuietGet::NotAsked
        );
        a.assert();
        other.assert();

        // (나) get_quiet가 429 + retry-after: 600을 받습니다.
        let mut server = mockito::Server::new();
        let quiet = server
            .mock("GET", "/demo")
            .with_status(429)
            .with_header("retry-after", "600")
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        cache.put("github/demo", "old").unwrap();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/demo", server.url());
        assert_eq!(
            net.get_quiet("github", "github/demo", &url),
            QuietGet::Failed
        );
        quiet.assert();
        assert!(net.statuses.is_empty());
        assert!(net.warnings.is_empty());
        assert_eq!(
            cache.limit_until("github"),
            Some(t0() + chrono::Duration::minutes(10))
        );
        quiet.remove();

        // (다) 새 실행(t0+5분, 같은 폴더): fetch는 캐시로 답하고 get_quiet는 묻지 않습니다.
        let again = server
            .mock("GET", "/demo")
            .with_body("new")
            .expect(0)
            .create();
        let later = t0() + chrono::Duration::minutes(5);
        let cache = Cache::new(dir.path().into(), later);
        let mut net = Net::new(&http, &cache, &sources, false, later);
        assert_eq!(
            net.fetch("github", "github/demo", &url).as_deref(),
            Some("old")
        );
        assert_eq!(
            net.get_quiet("github", "github/demo", &url),
            QuietGet::NotAsked
        );
        again.assert();
    }

    #[test]
    fn a_limit_received_by_post_stops_the_fetches_of_that_source() {
        let mut server = mockito::Server::new();
        let posted = server
            .mock("POST", "/q")
            .with_status(429)
            .expect(1)
            .create();
        let after = server.mock("GET", "/b").with_body("new").expect(0).create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();
        assert_eq!(
            net.post("osv", &format!("{base}/q"), &serde_json::json!({})),
            None
        );
        assert_eq!(net.fetch("osv", "osv/b", &format!("{base}/b")), None);
        posted.assert();
        after.assert();
        assert_eq!(
            status_of(&net, "osv").error.as_deref(),
            Some("요청 한도가 참")
        );
    }

    // 429를 머리들과 함께 받은 뒤 적힌 다시 찰 때입니다.
    fn limit_written_for(headers: &[(&str, &str)]) -> Option<DateTime<Utc>> {
        let mut server = mockito::Server::new();
        let mut mock = server.mock("GET", "/a").with_status(429).expect(1);
        for (name, value) in headers {
            mock = mock.with_header(*name, value);
        }
        let mock = mock.create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        assert_eq!(
            net.fetch("github", "github/a", &format!("{}/a", server.url())),
            None
        );
        mock.assert();
        cache.limit_until("github")
    }

    #[test]
    fn retry_after_wins_over_the_reset_time() {
        let reset = (t0() + chrono::Duration::minutes(30))
            .timestamp()
            .to_string();
        assert_eq!(
            limit_written_for(&[("retry-after", "600"), ("x-ratelimit-reset", &reset)]),
            Some(t0() + chrono::Duration::minutes(10))
        );
    }

    #[test]
    fn a_huge_retry_after_is_cut_before_it_is_added() {
        assert_eq!(
            limit_written_for(&[("retry-after", "18446744073709551615")]),
            Some(t0() + chrono::Duration::minutes(61))
        );
    }

    #[test]
    fn a_quiet_limit_without_a_time_stops_the_rest_of_the_run() {
        let mut server = mockito::Server::new();
        let quiet = server
            .mock("GET", "/demo")
            .with_status(429)
            .expect(1)
            .create();
        let other = server
            .mock("GET", "/other")
            .with_body("new")
            .expect(0)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let sources = Sources::default();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();
        assert_eq!(
            net.get_quiet("github", "github/demo", &format!("{base}/demo")),
            QuietGet::Failed
        );
        assert_eq!(cache.limit_until("github"), None);
        assert_eq!(
            net.fetch("github", "github/other", &format!("{base}/other")),
            None
        );
        quiet.assert();
        other.assert();
    }

    // 몸의 길이를 알리지 않는(chunked) 답으로 읽는 쪽의 윗값을 본다.
    #[test]
    fn a_capped_read_ends_at_the_cap_and_does_not_trip_the_breaker() {
        let mut server = mockito::Server::new();
        let big = server
            .mock("GET", "/big")
            .with_chunked_body(|w| w.write_all(&[b'x'; 11]))
            .expect(2)
            .create();
        server
            .mock("GET", "/fit")
            .with_chunked_body(|w| w.write_all(&[b'x'; 10]))
            .create();
        let (dir, http, sources) = (
            tempfile::tempdir().unwrap(),
            Http::new().unwrap(),
            Sources::default(),
        );
        let cache = Cache::new(dir.path().into(), t0());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = |path: &str| format!("{}{path}", server.url());
        for _ in 0..2 {
            assert!(matches!(
                net.get_result_capped("github", &url("/big"), 10),
                Err(NetError::TooLarge)
            ));
        }
        big.assert(); // 차단하지 않아 둘째 요청도 나갔다
        assert_eq!(
            net.get_result_capped("github", &url("/fit"), 10).unwrap(),
            "x".repeat(10)
        );
    }

    const BEARER: &str = "Bearer demo-token-1";
    const A: Option<Login> = Some(Login::Allowed);
    const N: Option<Login> = Some(Login::Never);

    // 토큰이 든 클라이언트입니다. origin(모의 서버의 주소)이 허용 주소입니다.
    fn login_http(origin: &str) -> Http {
        Http::with_token_at(token::demo_token("demo-token-1"), origin).unwrap()
    }

    // 세 길입니다.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Way {
        Fetch,
        Quiet,
        Capped,
    }
    const WAYS: [Way; 3] = [Way::Fetch, Way::Quiet, Way::Capped];

    // 그 길로 출처 github에 `{base}/{name}`을 한 번 묻습니다. 캐시 열쇠는 `github/{name}`입니다.
    // login이 None이면 옛 이름(fetch, get_quiet, get_result_capped)으로 묻습니다. 받은 본문이 없으면 None입니다.
    fn ask(
        net: &mut Net,
        way: Way,
        login: Option<Login>,
        base: &str,
        name: &str,
    ) -> Option<String> {
        let (key, url) = (format!("github/{name}"), format!("{base}/{name}"));
        let body = |got: QuietGet| match got {
            QuietGet::Body(body) => Some(body),
            _ => None,
        };
        match (way, login) {
            (Way::Fetch, None) => net.fetch("github", &key, &url),
            (Way::Fetch, Some(login)) => net.fetch_with(login, "github", &key, &url),
            (Way::Quiet, None) => body(net.get_quiet("github", &key, &url)),
            (Way::Quiet, Some(login)) => body(net.get_quiet_with(login, "github", &key, &url)),
            (Way::Capped, None) => net.get_result_capped("github", &url, 1 << 20).ok(),
            (Way::Capped, Some(login)) => net
                .get_result_capped_with(login, "github", &url, 1 << 20)
                .ok(),
        }
    }

    // 머리가 맞는 GET만 받는 mock의 앞부분입니다. bearer가 true면 토큰을 실은 요청만, false면 authorization 머리가 없는 요청만 받습니다.
    fn on(server: &mut mockito::Server, path: &str, bearer: bool) -> mockito::Mock {
        let header = if bearer {
            mockito::Matcher::from(BEARER)
        } else {
            mockito::Matcher::Missing
        };
        server
            .mock("GET", path)
            .match_header("authorization", header)
    }

    // 토큰이 없는 클라이언트에서는 새 이름에 Login::Allowed를 주어도 옛 이름과 똑같습니다.
    // 같은 물음 일곱을 옛 이름으로 한 번, 새 이름으로 한 번 돌려 받은 답, 조회 기록, 경고, 한도 파일을 견줍니다.
    #[test]
    fn without_a_token_the_login_ways_are_the_plain_ways() {
        let until = t0() + chrono::Duration::minutes(30);
        let run = |login: Option<Login>| {
            let mut server = mockito::Server::new();
            let mocks = [
                on(&mut server, "/one", false)
                    .with_body("new")
                    .expect(1)
                    .create(),
                on(&mut server, "/two", false)
                    .with_body("new")
                    .expect(1)
                    .create(),
                on(&mut server, "/three", false)
                    .with_body("new")
                    .expect(1)
                    .create(),
                on(&mut server, "/gone", false)
                    .with_status(404)
                    .expect(1)
                    .create(),
                limited(&mut server, "/limit", until),
                on(&mut server, "/after", false).expect(0).create(),
                on(&mut server, "/late", false).expect(0).create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            let (http, sources) = (Http::new().unwrap(), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let asks = [
                (Way::Fetch, "one"),
                (Way::Quiet, "two"),
                (Way::Capped, "three"),
                (Way::Fetch, "gone"),
                (Way::Capped, "limit"),
                (Way::Fetch, "after"),
                (Way::Quiet, "late"),
            ];
            let got = asks.map(|(way, name)| ask(&mut net, way, login, &server.url(), name));
            mocks.iter().for_each(|mock| mock.assert());
            let files = ["github", "github-login"]
                .map(|key| dir.path().join(format!("_limits/{key}.json")).exists());
            (got, net.statuses.clone(), net.warnings.clone(), files)
        };
        let (old, new) = (run(None), run(A));
        assert_eq!(old, new);
        let body = || Some("new".to_string());
        assert_eq!(new.0, [body(), body(), body(), None, None, None, None]);
        assert_eq!(new.3, [true, false]); // 한도 파일은 지금의 이름 하나뿐입니다
        assert_eq!(new.1.len(), 1, "{:?}", new.1); // github 한 줄뿐이고 github-token의 줄은 없습니다
        assert_eq!(new.1[0].error, Some(limit_error(Some(until))));
    }

    #[test]
    fn the_old_names_never_carry_the_token() {
        let mut server = mockito::Server::new();
        let plain = on(&mut server, "/x", false)
            .with_body("ok")
            .expect(6)
            .create();
        let posted = server
            .mock("POST", "/x")
            .match_header("authorization", mockito::Matcher::Missing)
            .with_body("ok")
            .expect(1)
            .create();
        // 토큰을 실은 GET은 어느 경로로도 오지 않아야 합니다.
        let carried = server
            .mock("GET", mockito::Matcher::Any)
            .match_header("authorization", BEARER)
            .expect(0)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let (http, sources) = (login_http(&server.url()), Sources::default());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/x", server.url());
        // 토큰이 붙을 수 있는 주소입니다. 그런데도 옛 이름으로는 붙지 않습니다.
        assert!(http.carries(&url, Login::Allowed));
        assert_eq!(net.fetch("github", "github/a", &url).as_deref(), Some("ok"));
        assert_eq!(
            net.fetch_refresh("github", "github/b", &url).as_deref(),
            Some("ok")
        );
        assert_eq!(net.get("github", &url).as_deref(), Some("ok"));
        assert_eq!(net.get_result("github", &url).unwrap(), "ok");
        assert_eq!(net.get_result_capped("github", &url, 10).unwrap(), "ok");
        assert_eq!(
            net.get_quiet("github", "github/c", &url),
            QuietGet::Body("ok".to_string())
        );
        assert_eq!(
            net.post("github", &url, &serde_json::json!({})).as_deref(),
            Some("ok")
        );
        plain.assert();
        posted.assert();
        carried.assert();
        assert!(
            net.statuses.iter().all(|s| s.source != "github-token"),
            "{:?}",
            net.statuses
        );
    }

    #[test]
    fn a_token_rides_only_when_the_caller_allows_it() {
        for way in WAYS {
            let mut server = mockito::Server::new();
            let mocks = [
                on(&mut server, "/a", true)
                    .with_body("login")
                    .expect(1)
                    .create(),
                on(&mut server, "/a", false).expect(0).create(),
                on(&mut server, "/b", false)
                    .with_body("plain")
                    .expect(1)
                    .create(),
                on(&mut server, "/b", true).expect(0).create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let base = server.url();
            assert_eq!(
                ask(&mut net, way, A, &base, "a").as_deref(),
                Some("login"),
                "{way:?}"
            );
            assert_eq!(
                ask(&mut net, way, N, &base, "b").as_deref(),
                Some("plain"),
                "{way:?}"
            );
            mocks.iter().for_each(|mock| mock.assert());
            let mark = status_of(&net, "github-token");
            assert!(
                mark.ok && !mark.cached && mark.error.is_none(),
                "{way:?}: {mark:?}"
            );
            if way == Way::Quiet {
                // 조용한 길은 github의 줄을 건드리지 않습니다.
                assert_eq!(net.statuses.len(), 1, "{way:?}: {:?}", net.statuses);
            } else {
                assert!(status_of(&net, "github").ok, "{way:?}");
            }
        }
    }

    #[test]
    fn github_token_is_marked_only_when_an_answer_came() {
        // (가) 토큰을 실은 요청이 500을 받았습니다. 응답을 받았으니 github-token은 성공이고, 실패는 github의 것입니다.
        let mut server = mockito::Server::new();
        let mocks = [
            on(&mut server, "/bad", true)
                .with_status(500)
                .expect(1)
                .create(),
            on(&mut server, "/bad", false).expect(0).create(),
        ];
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let (http, sources) = (login_http(&server.url()), Sources::default());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        assert_eq!(ask(&mut net, Way::Fetch, A, &server.url(), "bad"), None);
        mocks.iter().for_each(|mock| mock.assert());
        assert!(status_of(&net, "github-token").ok);
        assert_eq!(
            status_of(&net, "github").error.as_deref(),
            Some("응답 오류 (500)")
        );

        // (나) 캐시로 답한 물음은 요청을 보내지 않아 github-token의 줄이 없습니다.
        let mut server = mockito::Server::new();
        let unasked = on(&mut server, "/have", true).expect(0).create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        cache.put("github/have", "kept").unwrap();
        let (http, sources) = (login_http(&server.url()), Sources::default());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        assert_eq!(
            ask(&mut net, Way::Fetch, A, &server.url(), "have").as_deref(),
            Some("kept")
        );
        unasked.assert();
        assert!(
            net.statuses.iter().all(|s| s.source != "github-token"),
            "{:?}",
            net.statuses
        );

        // (다) 토큰을 실은 요청이 404를 받았습니다. 응답을 받았으니 github-token은 성공이고, 거절이 아니라 토큰 없이 다시 묻지 않습니다.
        for way in WAYS {
            let mut server = mockito::Server::new();
            let mocks = [
                on(&mut server, "/gone", true)
                    .with_status(404)
                    .expect(1)
                    .create(),
                on(&mut server, "/gone", false).expect(0).create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let base = server.url();
            assert_eq!(ask(&mut net, way, A, &base, "gone"), None, "{way:?}");
            if way == Way::Fetch {
                // 그 열쇠를 없음으로 기억해 다시 보내지 않습니다.
                assert_eq!(ask(&mut net, way, A, &base, "gone"), None, "{way:?}");
            }
            mocks.iter().for_each(|mock| mock.assert());
            let token = status_of(&net, "github-token");
            assert_eq!(
                (token.ok, token.cached, token.error.as_deref()),
                (true, false, None),
                "{way:?}"
            );
            if way == Way::Quiet {
                assert_eq!(net.statuses.len(), 1, "{:?}", net.statuses);
            } else {
                let github = status_of(&net, "github");
                assert_eq!(
                    (github.ok, github.error.as_deref()),
                    (true, None),
                    "{way:?}"
                );
            }
        }

        // (라) 토큰을 실은 요청의 몸이 윗값을 넘었습니다. 응답을 받았으니 github-token은 성공이고, 실패는 github의 것입니다.
        let mut server = mockito::Server::new();
        let mocks = [
            on(&mut server, "/big", true)
                .with_body("12345678901")
                .expect(1)
                .create(),
            on(&mut server, "/big", false).expect(0).create(),
        ];
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let (http, sources) = (login_http(&server.url()), Sources::default());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let url = format!("{}/big", server.url());
        let got = net.get_result_capped_with(Login::Allowed, "github", &url, 10);
        assert!(matches!(got, Err(NetError::TooLarge)), "{got:?}");
        mocks.iter().for_each(|mock| mock.assert());
        assert!(status_of(&net, "github-token").ok);
        assert_eq!(
            status_of(&net, "github").error.as_deref(),
            Some("응답이 너무 큼")
        );
    }

    #[test]
    fn each_limit_key_stops_only_its_own_requests() {
        let until = t0() + chrono::Duration::minutes(30);
        for way in WAYS {
            // (가) 로그인 없는 쪽의 한도가 적혀 있어도 토큰을 실은 요청은 갑니다. 싣지 않은 요청은 가지 않습니다.
            let mut server = mockito::Server::new();
            let mocks = [
                on(&mut server, "/a", true)
                    .with_body("login")
                    .expect(1)
                    .create(),
                on(&mut server, "/b", false).expect(0).create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            cache.put_limit("github", until).unwrap();
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let base = server.url();
            assert_eq!(
                ask(&mut net, way, A, &base, "a").as_deref(),
                Some("login"),
                "{way:?}"
            );
            assert_eq!(ask(&mut net, way, N, &base, "b"), None, "{way:?}");
            mocks.iter().for_each(|mock| mock.assert());

            // (나) 토큰을 실은 쪽의 한도가 적혀 있어도 싣지 않은 요청은 갑니다. 토큰을 실은 요청은 가지 않습니다.
            let mut server = mockito::Server::new();
            let mocks = [
                on(&mut server, "/b", false)
                    .with_body("plain")
                    .expect(1)
                    .create(),
                on(&mut server, "/a", true).expect(0).create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            cache.put_limit(LOGIN_LIMIT, until).unwrap();
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let base = server.url();
            assert_eq!(
                ask(&mut net, way, N, &base, "b").as_deref(),
                Some("plain"),
                "{way:?}"
            );
            assert_eq!(ask(&mut net, way, A, &base, "a"), None, "{way:?}");
            mocks.iter().for_each(|mock| mock.assert());
        }
    }

    #[test]
    fn a_limit_on_a_carried_request_is_kept_under_github_login() {
        assert_eq!(
            (LOGIN_LIMIT, GITHUB_TOKEN),
            ("github-login", "github-token")
        );
        let until = t0() + chrono::Duration::minutes(30);
        for way in WAYS {
            // 한도의 표시가 달린 403(다시 찰 때를 앎)과 머리 없는 429(모름)입니다.
            for answer in ["한도", "429"] {
                let timed = answer == "한도";
                let mut server = mockito::Server::new();
                let hit = on(&mut server, "/a", true);
                let hit = if timed {
                    hit.with_status(403)
                        .with_header("x-ratelimit-remaining", "0")
                        .with_header("x-ratelimit-reset", &until.timestamp().to_string())
                } else {
                    hit.with_status(429)
                };
                let mocks = [
                    hit.expect(1).create(),
                    on(&mut server, "/a", false).expect(0).create(),
                    on(&mut server, "/b", true).expect(0).create(),
                    on(&mut server, "/c", false)
                        .with_body("plain")
                        .expect(1)
                        .create(),
                ];
                let dir = tempfile::tempdir().unwrap();
                let cache = Cache::new(dir.path().into(), t0());
                let (http, sources) = (login_http(&server.url()), Sources::default());
                let mut net = Net::new(&http, &cache, &sources, false, t0());
                let (base, case) = (server.url(), format!("{way:?} {answer}"));
                // 로그인 없이 다시 묻지 않습니다.
                assert_eq!(ask(&mut net, way, A, &base, "a"), None, "{case}");
                // 같은 열쇠(github-login)의 다음 물음은 막힙니다.
                assert_eq!(ask(&mut net, way, A, &base, "b"), None, "{case}");
                // 다른 쪽(github)은 묻습니다.
                assert_eq!(
                    ask(&mut net, way, N, &base, "c").as_deref(),
                    Some("plain"),
                    "{case}"
                );
                mocks.iter().for_each(|mock| mock.assert());
                if timed {
                    assert_eq!(cache.limit_until(LOGIN_LIMIT), Some(until), "{case}");
                    assert!(
                        dir.path().join("_limits/github-login.json").exists(),
                        "{case}"
                    );
                } else {
                    assert_eq!(cache.limit_until(LOGIN_LIMIT), None, "{case}");
                }
                assert_eq!(cache.limit_until("github"), None, "{case}");
                assert!(!dir.path().join("_limits/github.json").exists(), "{case}");
                assert!(status_of(&net, "github-token").ok, "{case}");
                if way == Way::Quiet {
                    assert_eq!(net.statuses.len(), 1, "{case}: {:?}", net.statuses);
                } else {
                    let text = if timed {
                        limit_error(Some(until))
                    } else {
                        "요청 한도가 참".to_string()
                    };
                    assert_eq!(status_of(&net, "github").error, Some(text), "{case}");
                }
            }
        }
    }

    #[test]
    fn both_sides_share_the_day_cache_and_the_asked_keys() {
        let mut server = mockito::Server::new();
        let tool = on(&mut server, "/tool", true)
            .with_body("body")
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let (http, sources) = (login_http(&server.url()), Sources::default());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let (base, url) = (server.url(), format!("{}/tool", server.url()));
        assert_eq!(
            ask(&mut net, Way::Fetch, A, &base, "tool").as_deref(),
            Some("body")
        );
        // 같은 실행에서 이미 보낸 열쇠는 어느 쪽으로도 조용히 다시 묻지 않습니다.
        assert_eq!(
            net.get_quiet_with(Login::Allowed, "github", "github/tool", &url),
            QuietGet::NotAsked
        );
        assert_eq!(
            net.get_quiet("github", "github/tool", &url),
            QuietGet::NotAsked
        );
        // 같은 캐시로 지은 토큰 없는 새 Net은 토큰을 실어 받아 둔 본문을 24시간 캐시에서 읽습니다.
        let plain = Http::new().unwrap();
        let mut net = Net::new(&plain, &cache, &sources, false, t0());
        assert_eq!(
            ask(&mut net, Way::Fetch, None, &base, "tool").as_deref(),
            Some("body")
        );
        tool.assert(); // 여전히 한 번입니다
    }

    #[test]
    fn a_plain_limit_does_not_stop_a_carried_quiet_ask() {
        let until = t0() + chrono::Duration::minutes(30);
        let sources = Sources::default();

        // (가) 토큰이 있으면, 로그인 없는 요청이 한도에 걸린 뒤에도 토큰을 실은 조용한 물음은 갑니다.
        let mut server = mockito::Server::new();
        let tree = limited(&mut server, "/tree", until);
        let tool = on(&mut server, "/tool", true)
            .with_body("new")
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = login_http(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();
        assert_eq!(
            net.fetch("github", "github/trees/demo/skill", &format!("{base}/tree")),
            None
        );
        assert_eq!(
            net.get_quiet_with(
                Login::Allowed,
                "github",
                "github/tool",
                &format!("{base}/tool")
            ),
            QuietGet::Body("new".to_string())
        );
        tree.assert();
        tool.assert();
        assert_eq!(
            status_of(&net, "github").error,
            Some(limit_error(Some(until)))
        );

        // (나) 토큰이 없으면 지금처럼 묻지 않습니다.
        let mut server = mockito::Server::new();
        let tree = limited(&mut server, "/tree", until);
        let tool = server.mock("GET", "/tool").expect(0).create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();
        assert_eq!(
            net.fetch("github", "github/trees/demo/skill", &format!("{base}/tree")),
            None
        );
        assert_eq!(
            net.get_quiet_with(
                Login::Allowed,
                "github",
                "github/tool",
                &format!("{base}/tool")
            ),
            QuietGet::NotAsked
        );
        tree.assert();
        tool.assert();
        assert_eq!(
            status_of(&net, "github").error,
            Some(limit_error(Some(until)))
        );

        // (다) 한도가 아닌 실패가 적힌 출처에는 토큰이 있어도 묻지 않습니다.
        let mut server = mockito::Server::new();
        let tool = on(&mut server, "/tool", true).expect(0).create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = login_http(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        net.record_failure("github", "demo".to_string());
        assert_eq!(
            net.get_quiet_with(
                Login::Allowed,
                "github",
                "github/tool",
                &format!("{}/tool", server.url())
            ),
            QuietGet::NotAsked
        );
        tool.assert();
    }

    #[test]
    fn a_quiet_ask_is_not_sent_to_a_source_that_went_down_after_a_limit() {
        let until = t0() + chrono::Duration::minutes(30);
        let mut server = mockito::Server::new();
        let tree = limited(&mut server, "/tree", until);
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        // 닫힌 포트가 허용 주소입니다. 토큰을 실은 요청은 연결 실패로 끝납니다.
        let (http, sources) = (login_http("http://127.0.0.1:9"), Sources::default());
        assert!(http.carries("http://127.0.0.1:9/a", Login::Allowed));
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        // ① 로그인 없는 요청이 한도에 걸립니다. github의 기록은 한도의 글입니다.
        assert_eq!(
            net.fetch(
                "github",
                "github/trees/demo/skill",
                &format!("{}/tree", server.url())
            ),
            None
        );
        // ② 토큰을 실은 요청이 연결 실패로 끝나 출처가 차단됩니다. 기록에는 첫 실패의 글이 남습니다.
        assert_eq!(
            net.fetch_with(Login::Allowed, "github", "github/a", "http://127.0.0.1:9/a"),
            None
        );
        // ③ 조용한 물음은 차단 목록을 보고 보내지 않습니다. 보지 않으면 보내서 Failed가 됩니다.
        assert_eq!(
            net.get_quiet_with(Login::Allowed, "github", "github/b", "http://127.0.0.1:9/b"),
            QuietGet::NotAsked
        );
        tree.assert();
        assert_eq!(
            status_of(&net, "github").error,
            Some(limit_error(Some(until)))
        );
        // 응답을 받지 못했으니 github-token의 줄은 없습니다.
        assert!(
            net.statuses.iter().all(|s| s.source != "github-token"),
            "{:?}",
            net.statuses
        );
    }

    #[test]
    fn last_limited_looks_at_the_key_of_the_last_capped_ask() {
        // 짝은 (마지막 윗값 있는 물음의 한도 열쇠가 막혔는가, 로그인 없는 쪽의 열쇠가 막혔는가)입니다.
        fn pair(net: &mut Net) -> (bool, bool) {
            (net.last_limited(), net.is_limited("github"))
        }
        let until = t0() + chrono::Duration::minutes(30);
        let sources = Sources::default();

        // (가) 토큰이 없으면 붙여도 되는 물음도 github 열쇠를 씁니다.
        let mut server = mockito::Server::new();
        let a = server.mock("GET", "/a").with_status(429).expect(1).create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = Http::new().unwrap();
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        assert!(!net.last_limited()); // 윗값 있는 물음을 아직 하지 않았습니다
        assert_eq!(ask(&mut net, Way::Capped, A, &server.url(), "a"), None);
        a.assert();
        assert_eq!(pair(&mut net), (true, true));

        // (나) 오프라인이라 보내지 않았어도 쓰려던 열쇠가 남습니다. 서버는 두지 않습니다.
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        cache.put_limit("github", until).unwrap();
        let mut net = Net::new(&http, &cache, &sources, true, t0());
        assert_eq!(
            ask(&mut net, Way::Capped, None, "http://127.0.0.1:9", "a"),
            None
        );
        assert_eq!(pair(&mut net), (true, true));

        // (다) 토큰을 실은 물음이 한도가 아닌 까닭으로 실패하면, 로그인 없는 쪽이 막혀 있어도 답은 false입니다.
        let mut server = mockito::Server::new();
        let a = on(&mut server, "/a", true)
            .with_status(500)
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        cache.put_limit("github", until).unwrap();
        let http = login_http(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        assert_eq!(ask(&mut net, Way::Capped, A, &server.url(), "a"), None);
        a.assert();
        assert_eq!(pair(&mut net), (false, true));

        // (라) 토큰을 실은 물음이 한도에 걸리면 막힌 것은 github-login입니다. 이어서 로그인 없이 물으면 github 열쇠를 봅니다.
        let mut server = mockito::Server::new();
        let a = on(&mut server, "/a", true)
            .with_status(429)
            .expect(1)
            .create();
        let b = on(&mut server, "/b", false)
            .with_body("plain")
            .expect(1)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let http = login_http(&server.url());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        assert_eq!(ask(&mut net, Way::Capped, A, &server.url(), "a"), None);
        assert_eq!(pair(&mut net), (true, false));
        assert_eq!(
            ask(&mut net, Way::Capped, N, &server.url(), "b").as_deref(),
            Some("plain")
        );
        assert_eq!(pair(&mut net), (false, false));
        a.assert();
        b.assert();
    }

    // 한 물음의 결과입니다. 조용한 길은 QuietGet을 그대로, 나머지 두 길은 받은 본문(없으면 None)을 담습니다.
    #[derive(Debug, PartialEq)]
    enum Got {
        Quiet(QuietGet),
        Body(Option<String>),
    }

    // 그 길로 `{base}/a`를 붙여도 되는 물음으로 한 번 묻습니다. 캐시 열쇠는 `github/a`입니다.
    // ask와 달리 조용한 길의 Failed(보냈지만 받지 못함)와 NotAsked(보내지 않음)를 가려 돌려줍니다.
    fn ask_a(net: &mut Net, way: Way, base: &str) -> Got {
        if way == Way::Quiet {
            let url = format!("{base}/a");
            Got::Quiet(net.get_quiet_with(Login::Allowed, "github", "github/a", &url))
        } else {
            Got::Body(ask(net, way, A, base, "a"))
        }
    }

    // 본문을 받지 못한 물음의 결과입니다. 조용한 길은 요청을 보냈지만 받지 못한 것(Failed)입니다.
    fn no_body(way: Way) -> Got {
        if way == Way::Quiet {
            Got::Quiet(QuietGet::Failed)
        } else {
            Got::Body(None)
        }
    }

    #[test]
    fn a_401_drops_the_token_and_asks_once_more_without_it() {
        for way in WAYS {
            let mut server = mockito::Server::new();
            let mocks = [
                on(&mut server, "/ok", true)
                    .with_body("login")
                    .expect(1)
                    .create(),
                on(&mut server, "/a", true)
                    .with_status(401)
                    .expect(1)
                    .create(),
                on(&mut server, "/a", false)
                    .with_body("plain-a")
                    .expect(1)
                    .create(),
                on(&mut server, "/b", true).expect(0).create(),
                on(&mut server, "/b", false)
                    .with_body("plain-b")
                    .expect(1)
                    .create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let base = server.url();
            assert_eq!(
                ask(&mut net, way, A, &base, "ok").as_deref(),
                Some("login"),
                "{way:?}"
            );
            assert!(status_of(&net, "github-token").ok, "{way:?}");
            // 401을 받은 물음은 토큰 없이 한 번 다시 물어 답을 받습니다.
            assert_eq!(
                ask(&mut net, way, A, &base, "a").as_deref(),
                Some("plain-a"),
                "{way:?}"
            );
            // 뒤 요청은 붙여도 되는 물음이어도 토큰 없이 갑니다.
            assert_eq!(
                ask(&mut net, way, A, &base, "b").as_deref(),
                Some("plain-b"),
                "{way:?}"
            );
            mocks.iter().for_each(|mock| mock.assert());
            // 성공 뒤에 온 거절도 실패로 바뀝니다.
            assert_eq!(
                status_of(&net, "github-token").error.as_deref(),
                Some("토큰이 거절됨"),
                "{way:?}"
            );
            if way == Way::Quiet {
                // 조용한 길은 github의 줄을 건드리지 않습니다.
                assert_eq!(net.statuses.len(), 1, "{way:?}: {:?}", net.statuses);
            } else {
                assert!(status_of(&net, "github").ok, "{way:?}");
            }
        }
    }

    #[test]
    fn after_a_401_the_second_ask_obeys_the_limit_and_the_deadline() {
        // 401을 받고도 다시 묻지 못한 물음 뒤의 모습을 봅니다. text는 github의 줄에 남는 글이고, limited는 last_limited의 답입니다.
        fn check(net: &mut Net, way: Way, got: Got, text: String, limited: bool, case: &str) {
            assert_eq!(got, no_body(way), "{case}");
            match way {
                // 조용한 길은 github의 줄을 건드리지 않습니다. 남는 것은 github-token의 줄 하나입니다.
                Way::Quiet => assert_eq!(net.statuses.len(), 1, "{case}: {:?}", net.statuses),
                Way::Fetch => {
                    assert_eq!(status_of(net, "github").error, Some(text), "{case}");
                    // 요청이 실제로 나갔으니 그 열쇠는 물은 것으로 적힙니다.
                    assert!(net.requested.contains("github/a"), "{case}");
                }
                Way::Capped => {
                    assert_eq!(status_of(net, "github").error, Some(text), "{case}");
                    assert_eq!(net.last_limited(), limited, "{case}");
                }
            }
            assert_eq!(
                status_of(net, "github-token").error.as_deref(),
                Some("토큰이 거절됨"),
                "{case}"
            );
        }
        let until = t0() + chrono::Duration::minutes(30);
        for way in WAYS {
            // (한도) 로그인 없는 쪽이 이미 요청 한도로 막혀 있습니다. 다시 묻지 않습니다.
            let mut server = mockito::Server::new();
            let mocks = [
                on(&mut server, "/a", true)
                    .with_status(401)
                    .expect(1)
                    .create(),
                on(&mut server, "/a", false).expect(0).create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            cache.put_limit("github", until).unwrap();
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let got = ask_a(&mut net, way, &server.url());
            mocks.iter().for_each(|mock| mock.assert());
            let case = format!("{way:?} 한도");
            check(&mut net, way, got, limit_error(Some(until)), true, &case);

            // (시한) 401이 실행 시한 뒤에 옵니다. 처음 요청은 시한 안에 나가고, 다시 묻기 전에는 시한이 지나 있습니다.
            // 여유 300ms로 먼저 해 보고, 처음 요청이 시한 안에 나가지 못한 때만 여유 3초로 한 번 더 합니다.
            for margin in [300, 3000] {
                let mut server = mockito::Server::new();
                let plain = on(&mut server, "/a", false).expect(0).create();
                let dir = tempfile::tempdir().unwrap();
                let cache = Cache::new(dir.path().into(), t0());
                let (http, sources) = (login_http(&server.url()), Sources::default());
                let mut net = Net::new(&http, &cache, &sources, false, t0());
                // 시한은 Net을 지은 뒤 물음 바로 앞에서 정합니다. 클라이언트를 짓는 시간이 여유를 먹지 않습니다.
                let deadline = Instant::now() + std::time::Duration::from_millis(margin);
                // 본문 콜백은 답의 머리를 보내기 전에 불리므로, 401은 시한 + 50ms 뒤에 닿습니다.
                let late = on(&mut server, "/a", true)
                    .with_status(401)
                    .with_body_from_request(move |_| {
                        let left = deadline.saturating_duration_since(Instant::now());
                        std::thread::sleep(left + std::time::Duration::from_millis(50));
                        Vec::new()
                    })
                    .expect(1)
                    .create();
                net.deadline = Some(deadline);
                let got = ask_a(&mut net, way, &server.url());
                if margin == 300 && !late.matched() {
                    continue; // 처음 요청이 나가기 전에 시한이 지났습니다. 더 긴 여유로 다시 합니다.
                }
                late.assert();
                plain.assert();
                let case = format!("{way:?} 시한");
                check(&mut net, way, got, DEADLINE_ERROR.to_string(), false, &case);
                break;
            }
        }
    }

    #[test]
    fn without_a_carried_token_401_and_403_stay_plain_failures() {
        // (가) 토큰이 없는 클라이언트입니다. 붙여도 되는 물음이어도 다시 묻지 않고 github-token의 줄도 없습니다.
        for status in [401, 403] {
            let mut server = mockito::Server::new();
            let a = server
                .mock("GET", "/a")
                .with_status(status)
                .expect(1)
                .create();
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            let (http, sources) = (Http::new().unwrap(), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            assert_eq!(
                ask(&mut net, Way::Fetch, A, &server.url(), "a"),
                None,
                "{status}"
            );
            a.assert();
            assert_eq!(net.statuses.len(), 1, "{status}: {:?}", net.statuses);
            assert_eq!(
                status_of(&net, "github").error,
                Some(format!("응답 오류 ({status})")),
                "{status}"
            );
        }

        // (나) 토큰이 든 클라이언트라도 붙이지 않는 물음이 받은 401은 보통 실패입니다. 토큰은 그대로입니다.
        let mut server = mockito::Server::new();
        let mocks = [
            on(&mut server, "/a", false)
                .with_status(401)
                .expect(1)
                .create(),
            on(&mut server, "/a", true).expect(0).create(),
            on(&mut server, "/b", true)
                .with_body("login")
                .expect(1)
                .create(),
        ];
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let (http, sources) = (login_http(&server.url()), Sources::default());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();
        assert_eq!(ask(&mut net, Way::Fetch, N, &base, "a"), None);
        assert!(
            net.statuses.iter().all(|s| s.source != "github-token"),
            "{:?}",
            net.statuses
        );
        assert_eq!(
            ask(&mut net, Way::Fetch, A, &base, "b").as_deref(),
            Some("login")
        );
        mocks.iter().for_each(|mock| mock.assert());
    }

    #[test]
    fn a_plain_403_asks_again_without_the_token_and_the_second_one_drops_it() {
        for way in WAYS {
            let mut server = mockito::Server::new();
            let mocks = [
                on(&mut server, "/a", true)
                    .with_status(403)
                    .expect(1)
                    .create(),
                on(&mut server, "/a", false)
                    .with_body("plain-a")
                    .expect(1)
                    .create(),
                on(&mut server, "/b", true)
                    .with_body("login-b")
                    .expect(1)
                    .create(),
                on(&mut server, "/c", true)
                    .with_status(403)
                    .expect(1)
                    .create(),
                on(&mut server, "/c", false)
                    .with_body("plain-c")
                    .expect(1)
                    .create(),
                on(&mut server, "/d", true).expect(0).create(),
                on(&mut server, "/d", false)
                    .with_body("plain-d")
                    .expect(1)
                    .create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let base = server.url();
            // a와 c는 403을 받고 토큰 없이 다시 물은 답입니다. b는 첫 403 뒤에도 토큰을 실은 답이고,
            // d는 둘째 403 뒤라 처음부터 토큰 없이 간 답입니다.
            let asks = [
                ("a", "plain-a"),
                ("b", "login-b"),
                ("c", "plain-c"),
                ("d", "plain-d"),
            ];
            for (name, body) in asks {
                assert_eq!(
                    ask(&mut net, way, A, &base, name).as_deref(),
                    Some(body),
                    "{way:?} {name}"
                );
            }
            mocks.iter().for_each(|mock| mock.assert());
            assert_eq!(
                status_of(&net, "github-token").error.as_deref(),
                Some("토큰으로 읽지 못함 (403)"),
                "{way:?}"
            );
            if way == Way::Quiet {
                // 조용한 길은 github의 줄을 건드리지 않습니다.
                assert_eq!(net.statuses.len(), 1, "{way:?}: {:?}", net.statuses);
            } else {
                assert!(status_of(&net, "github").ok, "{way:?}");
            }
        }
    }

    #[test]
    fn a_403_whose_second_ask_is_not_sent_still_counts_the_key_as_asked() {
        let until = t0() + chrono::Duration::minutes(30);
        let mut server = mockito::Server::new();
        let mocks = [
            on(&mut server, "/a", true)
                .with_status(403)
                .expect(1)
                .create(),
            on(&mut server, "/a", false).expect(0).create(),
        ];
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        cache.put_limit("github", until).unwrap();
        let (http, sources) = (login_http(&server.url()), Sources::default());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();
        // 403을 받았지만 로그인 없는 쪽이 요청 한도로 막혀 있어 다시 묻지 못합니다.
        assert_eq!(ask(&mut net, Way::Fetch, A, &base, "a"), None);
        // 첫 403 뒤라 토큰은 아직 살아 있습니다. 그 열쇠를 물은 것으로 적지 않았다면 토큰을 실은 요청이 한 번 더 나갑니다.
        assert_eq!(
            net.get_quiet_with(Login::Allowed, "github", "github/a", &format!("{base}/a")),
            QuietGet::NotAsked
        );
        mocks.iter().for_each(|mock| mock.assert());
        assert_eq!(
            status_of(&net, "github").error,
            Some(limit_error(Some(until)))
        );
        assert_eq!(
            status_of(&net, "github-token").error.as_deref(),
            Some("토큰으로 읽지 못함 (403)")
        );
    }

    #[test]
    fn after_a_refusal_last_limited_looks_at_the_plain_key() {
        let until = t0() + chrono::Duration::minutes(30);
        for status in [401, 403] {
            let mut server = mockito::Server::new();
            let mut mocks = vec![
                on(&mut server, "/a", true)
                    .with_status(status)
                    .expect(1)
                    .create(),
                on(&mut server, "/a", false)
                    .with_status(403)
                    .with_header("x-ratelimit-remaining", "0")
                    .with_header("x-ratelimit-reset", &until.timestamp().to_string())
                    .expect(1)
                    .create(),
            ];
            if status == 401 {
                mocks.push(on(&mut server, "/b", true).expect(0).create());
                mocks.push(on(&mut server, "/b", false).expect(0).create());
            } else {
                let login = on(&mut server, "/b", true).with_body("login");
                mocks.push(login.expect(1).create());
            }
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let base = server.url();
            // 거절된 물음을 토큰 없이 다시 물었고, 그 요청이 로그인 없는 쪽의 요청 한도에 걸렸습니다.
            assert_eq!(ask(&mut net, Way::Capped, A, &base, "a"), None, "{status}");
            assert_eq!(
                (net.last_limited(), net.is_limited("github")),
                (true, true),
                "{status}"
            );
            assert_eq!(
                (cache.limit_until("github"), cache.limit_until(LOGIN_LIMIT)),
                (Some(until), None),
                "{status}"
            );
            assert_eq!(
                status_of(&net, "github").error,
                Some(limit_error(Some(until))),
                "{status}"
            );
            if status == 401 {
                // 토큰을 버려 다음 물음은 처음부터 로그인 없는 쪽의 열쇠를 씁니다. 그 열쇠는 막혀 있습니다.
                assert_eq!(ask(&mut net, Way::Capped, A, &base, "b"), None, "{status}");
                assert!(net.last_limited(), "{status}");
            } else {
                // 첫 403 뒤에는 토큰이 살아 있어 다음 물음은 다시 github-login을 씁니다.
                assert_eq!(
                    ask(&mut net, Way::Capped, A, &base, "b").as_deref(),
                    Some("login"),
                    "{status}"
                );
                assert!(!net.last_limited(), "{status}");
            }
            mocks.iter().for_each(|mock| mock.assert());
        }
    }

    #[test]
    fn the_first_refusal_is_the_text_that_stays() {
        let mut server = mockito::Server::new();
        let mocks = [
            on(&mut server, "/a", true)
                .with_status(403)
                .expect(1)
                .create(),
            on(&mut server, "/a", false)
                .with_body("plain-a")
                .expect(1)
                .create(),
            on(&mut server, "/b", true)
                .with_status(401)
                .expect(1)
                .create(),
            on(&mut server, "/b", false)
                .with_body("plain-b")
                .expect(1)
                .create(),
            on(&mut server, "/c", true).expect(0).create(),
            on(&mut server, "/c", false)
                .with_body("plain-c")
                .expect(1)
                .create(),
        ];
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into(), t0());
        let (http, sources) = (login_http(&server.url()), Sources::default());
        let mut net = Net::new(&http, &cache, &sources, false, t0());
        let base = server.url();
        for (name, body) in [("a", "plain-a"), ("b", "plain-b"), ("c", "plain-c")] {
            assert_eq!(
                ask(&mut net, Way::Fetch, A, &base, name).as_deref(),
                Some(body),
                "{name}"
            );
        }
        mocks.iter().for_each(|mock| mock.assert());
        // 먼저 일어난 거절(403)의 글이 남습니다. 뒤에 온 401은 글을 바꾸지 않습니다.
        assert_eq!(
            status_of(&net, "github-token").error.as_deref(),
            Some("토큰으로 읽지 못함 (403)")
        );
    }

    // 거절의 상태와 그때 github-token의 줄에 남는 글입니다.
    const REFUSALS: [(usize, &str); 2] =
        [(401, "토큰이 거절됨"), (403, "토큰으로 읽지 못함 (403)")];

    #[test]
    fn a_refused_ask_whose_second_answer_is_404_is_remembered_as_absent() {
        for way in WAYS {
            for (status, text) in REFUSALS {
                let mut server = mockito::Server::new();
                let mocks = [
                    on(&mut server, "/a", true)
                        .with_status(status)
                        .expect(1)
                        .create(),
                    on(&mut server, "/a", false)
                        .with_status(404)
                        .expect(1)
                        .create(),
                ];
                let dir = tempfile::tempdir().unwrap();
                let cache = Cache::new(dir.path().into(), t0());
                let (http, sources) = (login_http(&server.url()), Sources::default());
                let mut net = Net::new(&http, &cache, &sources, false, t0());
                let (base, case) = (server.url(), format!("{way:?} {status}"));
                assert_eq!(ask_a(&mut net, way, &base), no_body(way), "{case}");
                if way == Way::Quiet {
                    assert_eq!(net.statuses.len(), 1, "{case}: {:?}", net.statuses);
                } else {
                    // 다시 물은 요청의 404는 "없음"이라 github의 기록은 성공입니다.
                    assert!(status_of(&net, "github").ok, "{case}");
                }
                assert_eq!(
                    status_of(&net, "github-token").error.as_deref(),
                    Some(text),
                    "{case}"
                );
                assert_eq!(
                    (cache.limit_until("github"), cache.limit_until(LOGIN_LIMIT)),
                    (None, None),
                    "{case}"
                );
                assert!(!net.down.contains("github"), "{case}");
                if way == Way::Fetch {
                    // 없다는 답을 기억해, 같은 열쇠를 다시 물어도 요청 없이 없음입니다.
                    assert!(net.not_found.contains("github/a"), "{case}");
                    assert_eq!(ask(&mut net, way, A, &base, "a"), None, "{case}");
                }
                if way == Way::Capped {
                    assert!(!net.last_limited(), "{case}");
                }
                // 두 mock은 한 번씩만 불렸습니다.
                mocks.iter().for_each(|mock| mock.assert());
            }
        }
    }

    #[test]
    fn a_403_on_the_second_ask_is_a_plain_failure_and_is_not_counted() {
        for way in WAYS {
            let mut server = mockito::Server::new();
            let mocks = [
                on(&mut server, "/a", true)
                    .with_status(403)
                    .expect(1)
                    .create(),
                on(&mut server, "/a", false)
                    .with_status(403)
                    .expect(1)
                    .create(),
                on(&mut server, "/b", true)
                    .with_body("login")
                    .expect(1)
                    .create(),
                on(&mut server, "/b", false).expect(0).create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let base = server.url();
            assert_eq!(ask_a(&mut net, way, &base), no_body(way), "{way:?}");
            // 다시 물은 요청이 받은 403은 세지 않습니다. 토큰이 살아 있어 다음 물음에 실리고, 또 다시 묻지도 않습니다.
            assert_eq!(
                ask(&mut net, way, A, &base, "b").as_deref(),
                Some("login"),
                "{way:?}"
            );
            mocks.iter().for_each(|mock| mock.assert());
            assert_eq!(
                status_of(&net, "github-token").error.as_deref(),
                Some("토큰으로 읽지 못함 (403)"),
                "{way:?}"
            );
            if way == Way::Quiet {
                assert_eq!(net.statuses.len(), 1, "{way:?}: {:?}", net.statuses);
            } else {
                // 다시 물은 요청의 403은 github의 보통 실패입니다.
                assert_eq!(
                    status_of(&net, "github").error.as_deref(),
                    Some("응답 오류 (403)"),
                    "{way:?}"
                );
            }
        }
    }

    #[test]
    fn a_refused_ask_whose_second_ask_cannot_connect_takes_the_source_down() {
        for way in WAYS {
            for (status, text) in REFUSALS {
                let mut server = mockito::Server::new();
                let mocks = [
                    on(&mut server, "/a", true)
                        .with_status(status)
                        .expect(1)
                        .create(),
                    // 토큰을 싣지 않은 요청은 넘겨 보내기를 지금처럼 따라가, 닫힌 포트에서 연결 실패로 끝납니다.
                    on(&mut server, "/a", false)
                        .with_status(302)
                        .with_header("location", "http://127.0.0.1:9/a")
                        .expect(1)
                        .create(),
                    on(&mut server, "/b", true).expect(0).create(),
                    on(&mut server, "/b", false).expect(0).create(),
                ];
                let dir = tempfile::tempdir().unwrap();
                let cache = Cache::new(dir.path().into(), t0());
                let (http, sources) = (login_http(&server.url()), Sources::default());
                let mut net = Net::new(&http, &cache, &sources, false, t0());
                let (base, case) = (server.url(), format!("{way:?} {status}"));
                assert_eq!(ask_a(&mut net, way, &base), no_body(way), "{case}");
                assert_eq!(
                    status_of(&net, "github-token").error.as_deref(),
                    Some(text),
                    "{case}"
                );
                if way == Way::Quiet {
                    // 조용한 길은 github의 줄과 차단 목록을 건드리지 않습니다.
                    assert_eq!(net.statuses.len(), 1, "{case}: {:?}", net.statuses);
                    assert!(!net.down.contains("github"), "{case}");
                } else {
                    assert!(net.down.contains("github"), "{case}");
                    assert_eq!(
                        status_of(&net, "github").error.as_deref(),
                        Some("연결 실패"),
                        "{case}"
                    );
                    // 차단된 출처로는 토큰이 살아 있어도(첫 403 뒤) 보내지 않습니다.
                    assert_eq!(ask(&mut net, way, A, &base, "b"), None, "{case}");
                    assert_eq!(
                        status_of(&net, "github").error.as_deref(),
                        Some("연결 실패 (이후 요청 생략)"),
                        "{case}"
                    );
                }
                mocks.iter().for_each(|mock| mock.assert());
            }
        }
    }

    #[test]
    fn a_token_with_scopes_is_dropped_after_its_answer_is_used() {
        for way in WAYS {
            let mut server = mockito::Server::new();
            let mocks = [
                on(&mut server, "/a", true)
                    .with_header("x-oauth-scopes", "repo")
                    .with_body("scoped")
                    .expect(1)
                    .create(),
                on(&mut server, "/b", true).expect(0).create(),
                on(&mut server, "/b", false)
                    .with_body("plain-b")
                    .expect(1)
                    .create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let base = server.url();
            // 권한 머리가 달린 응답이어도 받은 본문은 그대로 씁니다.
            assert_eq!(
                ask(&mut net, way, A, &base, "a").as_deref(),
                Some("scoped"),
                "{way:?}"
            );
            // 그 뒤 요청은 붙여도 되는 물음이어도 토큰 없이 갑니다.
            assert_eq!(
                ask(&mut net, way, A, &base, "b").as_deref(),
                Some("plain-b"),
                "{way:?}"
            );
            mocks.iter().for_each(|mock| mock.assert());
            assert_eq!(
                status_of(&net, "github-token").error.as_deref(),
                Some("권한이 있는 토큰임"),
                "{way:?}"
            );
            if way != Way::Quiet {
                assert!(status_of(&net, "github").ok, "{way:?}");
            }
        }
    }

    #[test]
    fn a_missing_or_empty_scopes_header_keeps_the_token() {
        // (가) 권한 머리가 없습니다. (나) 권한 머리의 값이 비어 있습니다.
        for scopes in [None, Some("")] {
            let mut server = mockito::Server::new();
            let a = on(&mut server, "/a", true).with_body("one").expect(1);
            let a = match scopes {
                Some(scopes) => a.with_header("x-oauth-scopes", scopes),
                None => a,
            };
            let mocks = [
                a.create(),
                on(&mut server, "/b", true)
                    .with_body("two")
                    .expect(1)
                    .create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let base = server.url();
            assert_eq!(
                ask(&mut net, Way::Fetch, A, &base, "a").as_deref(),
                Some("one"),
                "{scopes:?}"
            );
            assert_eq!(
                ask(&mut net, Way::Fetch, A, &base, "b").as_deref(),
                Some("two"),
                "{scopes:?}"
            );
            mocks.iter().for_each(|mock| mock.assert());
            assert!(status_of(&net, "github-token").ok, "{scopes:?}");
        }
    }

    #[test]
    fn a_limit_on_the_quiet_second_ask_is_kept_under_the_plain_key() {
        let until = t0() + chrono::Duration::minutes(30);
        for (status, text) in REFUSALS {
            let mut server = mockito::Server::new();
            let mocks = [
                on(&mut server, "/a", true)
                    .with_status(status)
                    .expect(1)
                    .create(),
                on(&mut server, "/a", false)
                    .with_status(403)
                    .with_header("x-ratelimit-remaining", "0")
                    .with_header("x-ratelimit-reset", &until.timestamp().to_string())
                    .expect(1)
                    .create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            assert_eq!(
                ask_a(&mut net, Way::Quiet, &server.url()),
                no_body(Way::Quiet),
                "{status}"
            );
            mocks.iter().for_each(|mock| mock.assert());
            assert_eq!(
                (cache.limit_until("github"), cache.limit_until(LOGIN_LIMIT)),
                (Some(until), None),
                "{status}"
            );
            assert_eq!(
                (net.is_limited("github"), net.is_limited(LOGIN_LIMIT)),
                (true, false),
                "{status}"
            );
            assert_eq!(net.statuses.len(), 1, "{status}: {:?}", net.statuses);
            assert_eq!(
                status_of(&net, "github-token").error.as_deref(),
                Some(text),
                "{status}"
            );
            assert!(net.warnings.is_empty(), "{status}");
        }
    }

    #[test]
    fn the_second_ask_of_a_capped_ask_keeps_the_cap() {
        for (status, text) in REFUSALS {
            let mut server = mockito::Server::new();
            let mocks = [
                on(&mut server, "/a", true)
                    .with_status(status)
                    .expect(1)
                    .create(),
                on(&mut server, "/a", false)
                    .with_body("x".repeat(11))
                    .expect(1)
                    .create(),
            ];
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::new(dir.path().into(), t0());
            let (http, sources) = (login_http(&server.url()), Sources::default());
            let mut net = Net::new(&http, &cache, &sources, false, t0());
            let url = format!("{}/a", server.url());
            let got = net.get_result_capped_with(Login::Allowed, "github", &url, 10);
            assert!(matches!(got, Err(NetError::TooLarge)), "{status}: {got:?}");
            mocks.iter().for_each(|mock| mock.assert());
            assert_eq!(
                status_of(&net, "github").error.as_deref(),
                Some("응답이 너무 큼"),
                "{status}"
            );
            assert_eq!(
                status_of(&net, "github-token").error.as_deref(),
                Some(text),
                "{status}"
            );
            assert!(!net.down.contains("github"), "{status}");
        }
    }

    #[test]
    fn a_plain_capped_401_or_403_is_not_asked_again() {
        for status in [401, 403] {
            // (가) 토큰 없는 클라이언트에 Login::Allowed (나) 토큰이 든 클라이언트에 Login::Never
            for with_token in [false, true] {
                let mut server = mockito::Server::new();
                let a = server
                    .mock("GET", "/a")
                    .match_header("authorization", mockito::Matcher::Missing)
                    .with_status(status)
                    .expect(1)
                    .create();
                let dir = tempfile::tempdir().unwrap();
                let cache = Cache::new(dir.path().into(), t0());
                let http = if with_token {
                    login_http(&server.url())
                } else {
                    Http::new().unwrap()
                };
                let sources = Sources::default();
                let mut net = Net::new(&http, &cache, &sources, false, t0());
                let login = if with_token { N } else { A };
                assert_eq!(
                    ask(&mut net, Way::Capped, login, &server.url(), "a"),
                    None,
                    "{status} {with_token}"
                );
                a.assert();
                assert_eq!(net.statuses.len(), 1, "{status}: {:?}", net.statuses);
                assert_eq!(
                    status_of(&net, "github").error,
                    Some(format!("응답 오류 ({status})")),
                    "{status} {with_token}"
                );
            }
        }
    }
}
