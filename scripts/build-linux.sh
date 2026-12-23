#!/usr/bin/env bash
# 리눅스 장비(x86_64)에 설치를 따로 둘 때 쓰는 system-ops 실행 파일을 Docker로 만듭니다. 다른 장비를 읽는 데는 쓰지 않습니다.
# 결과: target/linux/release/system-ops  (x86_64-unknown-linux-gnu, glibc 2.39에서 돕니다)
#
# 방식: arm64 맥에서 도는 rust:1-bookworm 컨테이너 안에서 x86_64로 "교차 빌드"합니다.
# 컴퓨터 전체를 흉내 내는 에뮬레이션(QEMU)보다 훨씬 빠릅니다. reqwest가 rustls를 써서 OpenSSL이 필요 없습니다.
# 화면(web/dist)은 컴파일할 때 바이너리에 담기므로, 먼저 `make web`으로 만들어 두세요.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

target=x86_64-unknown-linux-gnu
out_dir="target/linux/release"

command -v docker > /dev/null || {
  echo "docker를 찾지 못했습니다. Docker Desktop을 켜고 다시 실행하세요." >&2
  exit 1
}

if [ ! -f web/dist/index.html ]; then
  echo "안내: web/dist가 없어 화면 없이 빌드됩니다. 화면까지 넣으려면 먼저 'make web'을 실행하세요." >&2
fi

echo "== 리눅스(x86_64) 실행 파일을 빌드합니다 (처음에는 이미지와 의존성을 받느라 오래 걸립니다) =="

if [ "${SYSTEM_OPS_BUILD_EMULATED:-0}" = "1" ]; then
  # 대안(느림): amd64 에뮬레이션 컨테이너에서 그대로 빌드합니다. 교차 빌드가 안 될 때만 씁니다.
  docker run --rm --platform linux/amd64 \
    -v "$PWD":/src -w /src \
    -v system-ops-cargo-registry-amd64:/usr/local/cargo/registry \
    -v system-ops-cargo-git-amd64:/usr/local/cargo/git \
    -e RUSTUP_TOOLCHAIN=stable \
    rust:1-bookworm \
    bash -c "touch src/ui/assets.rs && cargo build --release --target-dir target/linux && chown -R $(id -u):$(id -g) target/linux"
else
  # 기본: arm64 컨테이너에서 교차 빌드합니다. cargo 내려받기 캐시는 이름 있는 볼륨에 남겨 두 번째부터 빠릅니다.
  # RUSTUP_TOOLCHAIN=stable: rust-toolchain.toml이 rustfmt·clippy까지 내려받지 않게 합니다.
  # 컨테이너는 root로 돌기 때문에 끝에 결과 폴더의 주인을 지금 사용자로 되돌립니다.
  docker run --rm --platform linux/arm64 \
    -v "$PWD":/src -w /src \
    -v system-ops-cargo-registry:/usr/local/cargo/registry \
    -v system-ops-cargo-git:/usr/local/cargo/git \
    -e RUSTUP_TOOLCHAIN=stable \
    -e CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    rust:1-bookworm \
    bash -c "set -euo pipefail
      apt-get update -qq
      apt-get install -y -qq gcc-x86-64-linux-gnu > /dev/null
      rustup target add $target
      touch src/ui/assets.rs
      cargo build --release --target $target --target-dir target/linux
      mkdir -p $out_dir
      cp target/linux/$target/release/system-ops $out_dir/system-ops
      chown -R $(id -u):$(id -g) target/linux"
fi

bin="$out_dir/system-ops"
echo "== 결과 확인 =="
file "$bin"

# x86-64 바이너리인지 확인합니다.
file "$bin" | grep -q 'x86-64' || {
  echo "x86-64 실행 파일이 아닙니다." >&2
  exit 1
}

# Ubuntu 24.04(glibc 2.39)에서 실제로 도는지 봅니다. (에뮬레이션이라 한 번만 짧게 실행)
echo "== ubuntu:24.04(amd64)에서 실행해 봅니다 =="
docker run --rm --platform linux/amd64 -v "$PWD/$out_dir":/b:ro ubuntu:24.04 /b/system-ops --version
echo "빌드 완료: $bin"
