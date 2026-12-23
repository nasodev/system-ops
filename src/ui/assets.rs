// 바이너리에 담긴 화면 파일(web/dist)을 내줍니다.
// RustEmbed: 빌드할 때 폴더의 파일을 실행 파일 안에 넣어 주는 derive입니다. (디버그 빌드는 디스크에서 읽습니다)

use axum::body::Body;
use axum::http::{HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "web/dist"]
struct Assets;

const NO_STORE: &str = "no-store";
// 파일 이름에 해시가 들어 있어 내용이 바뀌면 주소도 바뀌므로, 오래 캐시해도 됩니다.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

// /api 아래 경로인지 봅니다.
pub fn is_api_path(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/")
}

// 화면 파일을 내줍니다. 파일이 없는 경로는 index.html입니다. (SPA: 화면 안에서 주소를 해석합니다)
pub fn serve_static(method: &Method, uri: &Uri) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = uri.path().trim_start_matches('/');
    // `..`로 폴더 밖을 읽으려는 요청은 막습니다.
    if path.split('/').any(|part| part == "..") {
        return StatusCode::NOT_FOUND.into_response();
    }

    let is_asset = path.starts_with("assets/");
    if !path.is_empty() {
        if let Some(file) = Assets::get(path) {
            let cache = if is_asset { IMMUTABLE } else { NO_STORE };
            return file_response(path, file.data.into_owned(), cache);
        }
        // 없는 해시 파일을 index.html로 대신 주면 그 응답이 오래 캐시되므로 404로 둡니다.
        if is_asset {
            return StatusCode::NOT_FOUND.into_response();
        }
    }
    match Assets::get("index.html") {
        Some(file) => file_response("index.html", file.data.into_owned(), NO_STORE),
        None => (StatusCode::NOT_FOUND, "index.html이 없습니다").into_response(),
    }
}

fn file_response(path: &str, bytes: Vec<u8>, cache: &'static str) -> Response {
    // 확장자로 Content-Type을 정합니다. 글 파일에는 문자 집합도 붙입니다.
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let content_type = if mime.type_() == mime_guess::mime::TEXT {
        format!("{}; charset=utf-8", mime.essence_str())
    } else {
        mime.essence_str().to_string()
    };
    let mut response = Response::new(Body::from(bytes));
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&content_type) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}
