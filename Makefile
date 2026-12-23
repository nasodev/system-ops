# system-ops 빌드 스크립트. `make build` 한 번으로 화면(web)과 실행 파일(release)을 모두 만듭니다.
.PHONY: web release build install install-to need-host test lint linux e2e
.DEFAULT_GOAL := build

# cargo가 PATH에 없는 셸(예: 비대화형)에서도 돌도록 rustup 위치를 앞에 붙입니다.
export PATH := $(HOME)/.cargo/bin:$(PATH)

# 화면을 빌드해 web/dist에 만듭니다.
# --replace-registry-host=never: package-lock.json에 적힌 주소를 그대로 씁니다.
# (npm이 주소를 설정된 레지스트리 프록시로 바꿔 쓰면, 프록시에 따라 tarball을 404로 돌려줄 수 있기 때문입니다)
web:
	cd web && npm ci --replace-registry-host=never && npm run build

# web/dist는 바이너리에 담기는데, cargo는 파일 안이 바뀐 것을 놓칠 수 있어
# assets.rs를 touch해서 담긴 화면 파일을 매번 새로 만들게 합니다.
release:
	touch src/ui/assets.rs && cargo build --release

# 화면을 먼저 빌드한 뒤 release 빌드 (결과: target/release/system-ops)
build: web
	$(MAKE) release

# 실행 파일을 ~/.local/bin 에 설치합니다. (폴더가 없으면 만듭니다)
install: build
	install -d $(HOME)/.local/bin
	install -m 755 target/release/system-ops $(HOME)/.local/bin/system-ops

# make install-to 의 앞선 과녁입니다. HOST 는 명령 줄에 적은 ssh 별칭이어야 합니다(영문, 숫자, ., _, - 만. - 로 시작하지 않음).
# 값은 make 가 글로 끼워 넣지 않고 셸이 환경 변수로 읽습니다.
need-host:
	@if [ '$(origin HOST)' != 'command line' ]; then echo 'HOST=<ssh 별칭>을 주세요 (영문, 숫자, ., _, - 만 됩니다)' >&2; exit 2; fi
	@case "$${HOST:-}" in ''|-*|*[!A-Za-z0-9._-]*) echo 'HOST=<ssh 별칭>을 주세요 (영문, 숫자, ., _, - 만 됩니다)' >&2; exit 2 ;; esac

# 이 맥에서 지은 실행 파일을 HOST 의 ~/.local/bin/system-ops 로 보냅니다. 두 기계의 uname -sm 이 다르면 보내지 않습니다.
# 임시 이름(.system-ops.new)으로 올린 뒤 이름을 바꿔, 반쯤 쓰인 실행 파일이 그 이름으로 남지 않게 합니다. 이름을 바꾸기 전에 새 파일이 임시 이름인 채로 제 버전을 찍습니다.
# 새 파일이 뜨지 못해 버전을 찍지 못하면 이름을 바꾸지 않아, 옛 실행 파일이 그대로 남고 make 가 오류로 끝납니다. 그때 남은 임시 파일은 다음 실행이 올리기 전에 지웁니다
# (같은 파일을 제자리에서 덮어쓰면 macOS 가 기억해 둔 옛 서명 정보 때문에 새 파일이 뜨지 못할 수 있습니다). 사용자가 부르는 길이고 시험은 돌리지 않습니다.
install-to: need-host build
	@here="$$(uname -sm)"; there="$$(ssh "$$HOST" uname -sm)" || exit 1; \
	if [ "$$here" != "$$there" ]; then echo "두 기계의 종류가 다릅니다: 이 맥 $$here, $$HOST $$there" >&2; exit 1; fi
	ssh "$$HOST" 'mkdir -p .local/bin && rm -f .local/bin/.system-ops.new'
	scp target/release/system-ops "$$HOST:.local/bin/.system-ops.new"
	ssh "$$HOST" 'chmod 755 .local/bin/.system-ops.new && .local/bin/.system-ops.new --version && mv .local/bin/.system-ops.new .local/bin/system-ops'

test:
	cargo test
	cd web && npm test

lint:
	cargo clippy --all-targets -- -D warnings
	cargo fmt --check
	cd web && npm run lint
	cd web && npm run format

# 리눅스(x86_64) 실행 파일을 Docker로 만듭니다 (결과: target/linux/release/system-ops). 리눅스 장비에 설치를 따로 둘 때 씁니다. 화면이 필요하면 먼저 make web
linux:
	bash scripts/build-linux.sh

# 가짜 서버(Docker)를 띄우고 맥 실행 파일로 그 컨테이너를 다른 장비로 읽어 봅니다. 진짜 서버는 건드리지 않습니다.
e2e:
	bash scripts/e2e-fake-server.sh
