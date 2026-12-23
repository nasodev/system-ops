// 공개 정보 조회의 중심입니다. 하루 캐시를 쓰고, 출처별로 성공·실패를 기록합니다.
// 출처가 시간 초과·연결 실패를 한 번 내면 그 실행이 끝날 때까지 그 출처로는 요청하지 않고(차단기),
// 실행 전체 시한이 지나도 남은 요청을 보내지 않습니다.
// 출처가 요청 한도(429, 머리가 달린 403)를 알리면 그 실행이 끝날 때까지 그 출처로는 요청하지 않고,
// 다시 찰 때를 알면 캐시 폴더에 적어 다음 실행도 그때까지 묻지 않습니다(지금 + 61분을 넘지 않게).
// 한 실행에서 같은 캐시 열쇠로는 요청을 한 번만 보냅니다. 다시 물으면 읽어 둔 값으로 답합니다.
// get_quiet만 다릅니다. 오프라인과 시한과 한도는 똑같이 지키지만, 한 번 묻기만 하고 기록·차단기·캐시를 건드리지 않습니다.

pub mod cache;
pub mod http;

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::config::Sources;
use crate::model::Scope;
use cache::Cache;
use http::{Http, NetError, RateLimit};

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

// 조용히 한 번 물은 결과(Net::get_quiet)입니다.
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
    // 이 실행에서 요청을 실제로 보낸 캐시 열쇠입니다. fetch·fetch_refresh와 get_quiet가 적습니다.
    // 캐시로 답했거나 오프라인이거나 건너뛴 요청의 열쇠는 적지 않습니다. 여기에 있는 열쇠로는 다시 보내지 않습니다.
    requested: HashSet<String>,
    // 요청 한도에 걸린 출처와 다시 찰 때(모르면 None)입니다. 이 실행이 끝날 때까지 요청하지 않습니다.
    // 이 실행에서 걸린 것과, 캐시 폴더에 적혀 있어 처음 볼 때 읽어 온 것이 함께 들어갑니다.
    limited: HashMap<String, Option<DateTime<Utc>>>,
    // 이 실행에서 없다는 답(404)을 받은 열쇠입니다. 다시 물으면 지난 실행의 캐시가 있어도 없음으로 답합니다.
    not_found: HashSet<String>,
    // 이 실행에서 받았지만 캐시에 쓰지 못한 본문입니다(열쇠 → 본문). 다시 물으면 캐시보다 먼저 이것으로 답합니다.
    unsaved: HashMap<String, String>,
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
            now,
        }
    }

    // 경고를 모읍니다.
    pub fn warn(&mut self, message: String) {
        self.warnings.push(message);
    }

    // GET 조회입니다. 순서는 이렇습니다.
    // 1) 24시간 안 캐시 2) offline이면 오래된 캐시라도 3) 요청 성공 시 캐시에 쓰고 ok 기록
    // 4) 실패하면 실패 기록 후 오래된 캐시라도 있으면 그것
    // 캐시에서 준 출처는 cached 기록으로 남습니다.
    // 404는 실패가 아니라 "없음"입니다. ok로 기록하고 None을 돌려주며 캐시에 쓰지 않습니다.
    // 요청을 실제로 보냈으면 답이 무엇이든 그 열쇠를 적어 둡니다. (get_quiet가 같은 곳을 다시 묻지 않습니다)
    // 같은 열쇠는 한 실행에 한 번만 보냅니다. 다시 물으면 요청 없이 읽어 둔 값(없으면 None)으로 답하고,
    // 그 실행에서 404를 받은 열쇠면 지난 실행의 캐시가 있어도 처음처럼 None이고,
    // 받은 본문을 캐시에 쓰지 못한 열쇠면 지난 실행의 캐시가 있어도 그 본문입니다.
    // 요청 한도에 걸린 출처에는 보내지 않고 실패로 적은 뒤 오래된 캐시라도 있으면 그것을 줍니다.
    pub fn fetch(&mut self, source: &str, key: &str, url: &str) -> Option<String> {
        self.fetch_inner(source, key, url, false)
    }

    // fetch와 같지만 24시간 안의 캐시가 있어도 먼저 요청합니다. 캐시가 낡았다고 이미 알 때 씁니다.
    // 요청하지 못하면(실패·오프라인·차단) 오래된 캐시를 그대로 줍니다.
    pub fn fetch_refresh(&mut self, source: &str, key: &str, url: &str) -> Option<String> {
        self.fetch_inner(source, key, url, true)
    }

    fn fetch_inner(
        &mut self,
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
        // (처음 요청이 fetch였으면 그 기록이 있고, get_quiet였으면 기록은 그 부르는 쪽이 정했습니다)
        if self.requested.contains(key) {
            return self.answer_again(key);
        }
        let result = self.request_get(source, url);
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
        self.request_get(source, url)
    }

    // get_result와 같은 길(오프라인, 건너뛰기, 출처 기록)이고 몸만 cap바이트까지 읽습니다.
    // 넘으면 TooLarge이고 실패로 적히지만 연결 오류가 아니라 그 출처를 차단하지 않습니다.
    pub fn get_result_capped(
        &mut self,
        source: &str,
        url: &str,
        cap: usize,
    ) -> Result<String, NetError> {
        if self.offline {
            self.record_offline(source);
            return Err(NetError::Skipped);
        }
        if self.skip_request(source) {
            return Err(NetError::Skipped);
        }
        let result = self.http.get_text_capped(url, cap);
        self.record_result(source, &result);
        result
    }

    // 그 출처가 요청 한도로 막혔는지 봅니다. (이 실행에서 걸렸거나, 캐시 폴더에 적힌 다시 찰 때가 아직입니다)
    pub fn is_limited(&mut self, source: &str) -> bool {
        self.limit_of(source).is_some()
    }

    // 요청을 보내고 결과를 출처 기록에 남깁니다. fetch와 get이 함께 씁니다.
    fn request_get(&mut self, source: &str, url: &str) -> Result<String, NetError> {
        if self.skip_request(source) {
            return Err(NetError::Skipped);
        }
        let result = self.http.get_text(url);
        self.record_result(source, &result);
        result
    }

    // 조용히 한 번 묻는 GET입니다. 읽어 둔 값이 낡았는지 한 번 확인할 때 씁니다.
    // 아래 가운데 하나라도 맞으면 아무것도 보내지 않고 아무것도 적지 않고 NotAsked입니다.
    //  - 오프라인입니다.
    //  - 이 실행이 그 열쇠(key)로 이미 요청을 보냈습니다. (답을 받았든 받지 못했든)
    //  - 그 출처의 조회 기록이 이미 실패입니다.
    //  - 실행 전체 시한이 지났습니다.
    //  - 그 출처가 요청 한도로 막혔습니다. (이 실행에서 걸렸거나, 캐시 폴더에 적힌 다시 찰 때가 아직 지나지 않았습니다)
    // 아니면 열쇠를 적어 두고 요청을 한 번 보냅니다. 성공이면 Body(본문)이고 그 밖은 모두(404도) Failed입니다.
    // 어느 쪽이든 조회 기록(statuses)과 차단 목록(down)과 캐시를 건드리지 않고 경고도 내지 않습니다.
    // 다만 답이 요청 한도이면 보통 요청처럼 그 출처를 이 실행에서 막고, 다시 찰 때를 알면 캐시 폴더에 적습니다.
    // (그 파일을 쓰지 못해도 말없이 넘어갑니다)
    // 캐시를 바꿀지, 기록을 남길지(record_network)는 받은 본문을 읽어 본 부르는 쪽이 정합니다.
    pub fn get_quiet(&mut self, source: &str, key: &str, url: &str) -> QuietGet {
        let failed = self.statuses.iter().any(|s| s.source == source && !s.ok);
        let late = self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline);
        if self.offline
            || self.requested.contains(key)
            || failed
            || late
            || self.limit_of(source).is_some()
        {
            return QuietGet::NotAsked;
        }
        self.requested.insert(key.to_string());
        match self.http.get_text(url) {
            Ok(body) => QuietGet::Body(body),
            Err(NetError::RateLimited(limit)) => {
                // 파일을 쓰지 못한 오류는 버립니다. 이 길은 기록도 경고도 남기지 않습니다.
                let _ = self.note_limit(source, &limit);
                QuietGet::Failed
            }
            Err(_) => QuietGet::Failed,
        }
    }

    // 캐시를 쓰지 않는 POST입니다. offline이면 요청하지 않고 None입니다.
    // 캐시는 부르는 쪽이 키를 정해서 따로 합니다.
    pub fn post(&mut self, source: &str, url: &str, body: &serde_json::Value) -> Option<String> {
        if self.offline {
            self.record_offline(source);
            return None;
        }
        if self.skip_request(source) {
            return None;
        }
        let result = self.http.post_json(url, body);
        self.record_result(source, &result);
        result.ok()
    }

    // 요청을 보내지 말아야 하면 그 사실을 기록하고 true를 돌려줍니다.
    // 1) 이 출처가 요청 한도로 막혔다(이 실행에서, 또는 캐시 폴더에 적힌 다시 찰 때가 아직 지나지 않음)
    // 2) 이 출처가 이미 시간 초과·연결 실패를 냈다 3) 실행 전체 시한이 지났다
    // 한도로 막힌 출처의 문구에는 `(이후 요청 생략)`을 붙이지 않습니다.
    fn skip_request(&mut self, source: &str) -> bool {
        if let Some(until) = self.limit_of(source) {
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
    // 요청 한도(RateLimited)도 그 출처를 막고, 다시 찰 때를 알면 캐시 폴더에 적은 뒤 그 때를 문구에 씁니다.
    fn record_result(&mut self, source: &str, result: &Result<String, NetError>) {
        match result {
            Ok(_) | Err(NetError::NotFound) => self.record(source, Event::Network),
            Err(NetError::RateLimited(limit)) => {
                let (until, written) = self.note_limit(source, limit);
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

    // 그 출처가 요청 한도로 막혔으면 Some(다시 찰 때, 모르면 None)입니다.
    // 이 실행에서 처음 보는 출처면 캐시 폴더에 적힌 때를 읽어, 아직 지나지 않았으면 이 실행 동안 막습니다.
    fn limit_of(&mut self, source: &str) -> Option<Option<DateTime<Utc>>> {
        if let Some(until) = self.limited.get(source) {
            return Some(*until);
        }
        let until = self.cache.limit_until(source)?;
        self.limited.insert(source.to_string(), Some(until));
        Some(Some(until))
    }

    // 받은 요청 한도로 그 출처를 이 실행 동안 막고 다시 찰 때를 정합니다.
    // retry-after(초)가 있으면 지금 + 그 초, 없으면 x-ratelimit-reset(epoch 초)입니다.
    // 그 때가 지금보다 늦지 않으면 모르는 것으로 보고, 지금 + LIMIT_MAX보다 늦으면 거기서 자릅니다.
    // 때를 알면 캐시 폴더에 적습니다. 돌려주는 값은 (그 때, 파일을 쓰지 못했으면 그 오류)입니다.
    fn note_limit(
        &mut self,
        source: &str,
        limit: &RateLimit,
    ) -> (Option<DateTime<Utc>>, Option<anyhow::Error>) {
        let now = self.now;
        let cap = now + LIMIT_MAX;
        let until = match limit.retry_after {
            // 자를 때보다 긴 초는 자른 때와 같으므로, 더하기 전에 줄여 넘침을 막습니다.
            Some(secs) => {
                let secs = i64::try_from(secs)
                    .unwrap_or(i64::MAX)
                    .min(LIMIT_MAX.num_seconds());
                Some(now + chrono::Duration::seconds(secs))
            }
            None => limit
                .reset_at
                .and_then(|reset| DateTime::from_timestamp(reset, 0)),
        }
        .filter(|until| *until > now)
        .map(|until| until.min(cap));
        self.limited.insert(source.to_string(), until);
        let written = until.and_then(|until| self.cache.put_limit(source, until).err());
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

    // 그 출처에 네트워크 성공을 적습니다. get_quiet로 받은 본문에서 쓸 값을 읽어 낸 부르는 쪽이 부릅니다.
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
}
