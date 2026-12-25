// 공개 정보 조회 모듈 모음입니다.

pub mod endoflife;
pub mod osv;
pub mod priority;
pub mod registry;

// 응답을 받았지만 내용을 읽지 못했을 때 남기는 문구입니다. 주소나 패키지 이름은 넣지 않습니다.
pub const PARSE_FAILED: &str = "응답 형식을 읽지 못했습니다";

// 조회 출처 이름입니다. 조회 기록(LookupStatus.source), 범위별 출처 기록, 판정이 모두 이 이름을 씁니다.
pub const ENDOFLIFE: &str = "endoflife";
pub const OSV: &str = "osv";
pub const KEV: &str = "kev";
pub const EPSS: &str = "epss";
pub const NPM: &str = "npm";
pub const PYPI: &str = "pypi";
pub const PACKAGIST: &str = "packagist";
pub const GITHUB: &str = "github";
pub const GITHUB_TOKEN: &str = "github-token";
