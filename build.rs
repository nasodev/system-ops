// 빌드 스크립트: web/dist/index.html이 없으면 안내 문구만 든 페이지를 만듭니다.
// 덕분에 Node 없이도 `cargo build`가 됩니다. (화면은 web 폴더에서 npm run build 로 만듭니다)

use std::path::PathBuf;

const NOTICE: &str = "화면이 빌드되지 않았습니다. web 폴더에서 npm run build 를 실행하세요";

fn main() {
    // 빌드 스크립트는 패키지 폴더에서 실행되지만, 환경변수로 한 번 더 확실히 합니다.
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR이 없습니다");
    let dist = PathBuf::from(manifest).join("web").join("dist");
    let index = dist.join("index.html");

    if !index.exists() {
        std::fs::create_dir_all(&dist).expect("web/dist 폴더를 만들 수 없습니다");
        let html = format!(
            "<!doctype html><meta charset=\"utf-8\"><title>system-ops</title><p>{NOTICE}</p>\n"
        );
        std::fs::write(&index, html).expect("web/dist/index.html을 쓸 수 없습니다");
    }

    // 화면을 다시 빌드하면 바이너리에 담긴 파일도 새로 담기도록 합니다.
    println!("cargo:rerun-if-changed=web/dist");
}
