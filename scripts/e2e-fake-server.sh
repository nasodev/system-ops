#!/usr/bin/env bash
# 가짜 개인 서버(Ubuntu 24.04 + sshd 컨테이너)로 다른 장비 읽기를 끝까지 확인합니다.
#   맥 실행 파일의 check → 컨테이너를 ssh로 다른 장비로 읽음(.bashrc의 PATH, perl 감춤, 멈춤, 호스트 키, ssh 죽임, docker가 없는 서버의 떠 있는 것, 가짜 docker와 저장소를 둔 서버의 떠 있는 것, 회사 서버와 ssh 별칭이 같은 개인 서버에는 떠 있는 것을 묻지 않음)
#   맥 실행 파일의 update → 컨테이너의 가짜 Claude 설치 프로그램을 올림(dry-run, 3일, 기록과 잠금, 실패, 잠금에 막힘, 회사 서버, 다음 점검의 기록과 실패 결과, 취약점 조회(osv)가 닫힌 포트라 실패한 것이 두 보고서에 보임. 나온 날은 맥 쪽의 가짜 조회 fake-dates.pl)
#   맥 실행 파일의 ui → 화면 서버의 POST /api/update(올려도 됨이 아니면 접속 없이 올리지 않음, 올려도 됨은 올림, 기록의 길 s, 다음 점검의 길 screen)
#   맥 실행 파일의 agent → 이 장비를 이 맥에 묶고 깨움(0) → 목록(--json. 취약점 조회 실패의 알림도) → 올리기(--allowed) → 알렸음 → 다시 깨움(10). 릴리스 실행 파일에 시험이 쓰는 환경 변수 이름이 없음. 끝에서는 봇 둘의 길: 목록(ssh 별칭이 없음) → 넘기기(order) → 받기(orders) → 사용자가 치는 버전을 적은 올리기(--to)가 넘긴 것을 닫음 → 받을 것 없음(10), 조회 봇의 훅(guard)의 허용과 거절, 봇이 한 일(did)이 다음 점검의 보고서에 보임(29단계)
#   맥 실행 파일의 project sync → 컨테이너의 맨몸 저장소를 그 프로젝트만 읽는 임시 열쇠와 임시 홈의 known_hosts 로 받아 와 깨끗한 복사본으로 점검(받아 옴 → 원격에 커밋을 더해 다시 받아 옴 → 바뀐 것 없음 → 열쇠를 빼면 받아 오지 못함과 project.sync-failed)
#   맥 실행 파일의 설정 폴더에 지어낸 GitHub 토큰 파일을 둠 → github_api 가 가짜 조회(api.github.com 이 아닌 주소)라 토큰을 싣지 않고 물음(요청은 받음, Authorization 머리 없음, 데이터 폴더와 남긴 출력에 토큰 없음)
#   맥 실행 파일의 update → 3일 대기의 보안 예외: 취약점 조회(osv)가 닫혀 있어도 올리고 줄의 꼬리로 알림(13·14·17·18·21단계), 가짜 조회가 악성이라고 답한 버전은 깔리지 않음(26단계), 조회 주소가 기본값이 아니면 급한 취약점이 있어도 예외가 열리지 않고 깔린 버전은 묻지도 않음(27단계), 자기 조각이 있는 npm 전역 꾸러미도 그때는 평소대로 올리고 조각의 문서를 묻지 않음(28단계)
#   맥 실행 파일의 item·check·agent → 업데이트 방식과 사람 없이 도는 점검(30단계): --update notify 는 거절, 업데이트 방식을 적지 않은 런타임 이름의 항목은 목록에서 안내만(why runtime)이고 넘기기가 거절되며 --update auto 를 적으면 봇이 까는 항목이 됨, check --unattended 의 결과를 바로 뒤의 agent wake 가 가짜 서버에 들어가지 않고 한 번 쓰고 그다음 agent wake 는 스스로 점검함. schedule 의 명령은 부르지 않음(진짜 launchd 에 닿음)
# 사용법: scripts/e2e-fake-server.sh   (인자를 받지 않습니다)
#
# 안전 규칙: 진짜 서버·~/.ssh·진짜 설정/데이터 폴더를 건드리지 않습니다.
# 모든 것은 임시 폴더와 이 스크립트가 만들었다 지우는 컨테이너 안에서만 일어납니다. 하나만 다릅니다: 21단계에서 릴리스 실행 파일이 이 장비 표시를 이 맥에 묶고 그 묶음을 확인하려고 이 맥의 고유 값을 읽습니다.
# 그 값은 어디에도 적히지 않고 찍히지 않습니다. 적히는 것은 그 값으로 셈한 해시뿐이고, 임시 설정 폴더의 this-device.bound 에 남았다가 임시 폴더와 함께 지워집니다.
# 맥의 system-ops는 임시 홈·설정·데이터 폴더와 이 스크립트의 ssh 설정으로만 돌고, 키 에이전트·프록시 변수를 물려받지 않습니다.
# 22~24단계의 받아 오기는 ssh 설정을 읽지 않습니다(-F /dev/null). system-ops 가 ssh 에 주는 것은 임시 홈의 .ssh 아래에 이 스크립트가 만든 열쇠와 3단계가 받은 known_hosts 의 사본뿐입니다.
# 끝내는 프로세스는 이 스크립트가 뒤로 띄운 점검·올리기와 그 점검의 ssh, 화면 서버, 가짜 조회뿐이며 pid로 고릅니다.
# 컨테이너와 가짜 조회는 127.0.0.1의 빈 포트에만 묶습니다.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

# 인자를 받지 않습니다. 하나라도 있으면(빈 글이어도) 쓰는 법 한 줄만 알리고 끝냅니다. 정리(trap)와 docker 확인보다 앞이라 Docker 없이도 바로 답합니다.
if [ "$#" -ne 0 ]; then
  echo "사용법: scripts/e2e-fake-server.sh   (인자를 받지 않습니다. 실행 파일을 새로 지으려면 먼저 make build)" >&2
  exit 2
fi

# 서버 쪽 사용자와 홈. 홈 경로는 변수로 조립합니다.
fake_user=sysops
fake_home="/home/$fake_user"

# 맥 실행 파일입니다. 컨테이너를 다른 장비로 읽는 단계(4단계부터 끝까지)가 컨테이너 밖에서 띄웁니다.
mac_bin="$root/target/release/system-ops"

pass_count=0
step() { printf '\n== %s ==\n' "$*"; }
ok() {
  pass_count=$((pass_count + 1))
  printf '  OK  %s\n' "$*"
}
fail() {
  printf '  실패: %s\n' "$*" >&2
  exit 1
}

# 실행 파일을 새로 지어야 하면 0을 돌려줍니다. 없거나, 마지막 커밋보다 오래됐거나, 그보다 새로운 소스가 있을 때입니다.
# 커밋하지 않은 소스 변경도 놓치지 않게 소스 파일의 시각을 봅니다.
# if 조건 안에서 부르므로 이 함수 안에서는 set -e가 듣지 않습니다. 줄이 실패해도(git 저장소 밖의 git log 등) 멈추지 않고 다음 줄로 갑니다.
needs_build() {
  local bin="$1" head_time bin_time
  [ -f "$bin" ] || return 0
  head_time="$(git log -1 --format=%ct)"
  bin_time="$(stat -f %m "$bin" 2> /dev/null || stat -c %Y "$bin")"
  [ "$bin_time" -lt "$head_time" ] && return 0
  [ -n "$(find src Cargo.toml Cargo.lock build.rs -newer "$bin" -type f 2> /dev/null | head -1)" ]
}

# ---------- 정리 (어떤 이유로 끝나든) ----------
container="system-ops-e2e-$$"
tmp=""
# 뒤로 띄운 점검의 pid입니다. 끝날 때 남아 있으면 이 pid만 끝냅니다.
check_pid=""
# 18단계가 뒤로 띄운 화면 서버(system-ops ui)의 pid입니다. 걸음이 실패해 끝나도 남지 않게 이 pid만 끝냅니다.
ui_pid=""
# 맥 쪽에서 뒤로 띄운 가짜 조회(fake-dates.pl)의 pid입니다. 끝날 때 이 pid만 끝냅니다.
dates_pid=""
cleanup() {
  local code=$?
  if [ -n "$dates_pid" ]; then
    kill "$dates_pid" > /dev/null 2>&1 || true
    # 끝난 것을 거둬 bash 가 통과 줄 뒤에 Terminated 줄을 찍지 않게 합니다.
    wait "$dates_pid" 2> /dev/null || true
  fi
  if [ -n "$check_pid" ]; then
    kill "$check_pid" > /dev/null 2>&1 || true
  fi
  if [ -n "$ui_pid" ]; then
    kill "$ui_pid" > /dev/null 2>&1 || true
    wait "$ui_pid" 2> /dev/null || true
  fi
  # 컨테이너를 멈춘 채 끝났을 수 있어 지우기 전에 풉니다.
  docker unpause "$container" > /dev/null 2>&1 || true
  docker rm -f "$container" > /dev/null 2>&1 || true
  [ -n "$tmp" ] && rm -rf "$tmp"
  if [ "$code" -ne 0 ]; then
    echo "E2E 실패 (종료 코드 $code)" >&2
  fi
}
trap cleanup EXIT

command -v docker > /dev/null || fail "docker 가 필요합니다"

# ---------- 1. 맥 실행 파일 ----------
step "1. 맥 실행 파일 준비"
if needs_build "$mac_bin"; then
  command -v cargo > /dev/null || fail "cargo 가 필요합니다 (make e2e 는 ~/.cargo/bin 을 PATH 앞에 붙입니다)"
  cargo build --release
else
  ok "기존 맥 실행 파일을 씁니다"
fi

# ---------- 2. 임시 폴더, 키, 컨테이너 ----------
step "2. 임시 폴더·임시 관리자 키·가짜 서버 컨테이너"
tmp="$(mktemp -d)"
mkdir -p "$tmp/keys"
chmod 700 "$tmp/keys"

ssh-keygen -q -t ed25519 -N "" -C system-ops-e2e-admin -f "$tmp/keys/admin"
docker build -q --platform linux/amd64 -t system-ops-fake-server scripts/fake-server > /dev/null
docker run -d --name "$container" --platform linux/amd64 \
  -p 127.0.0.1::22 \
  -e ADMIN_PUBKEY="$(cat "$tmp/keys/admin.pub")" \
  system-ops-fake-server > /dev/null
port="$(docker port "$container" 22/tcp | head -1 | sed 's/.*://')"
[ -n "$port" ] || fail "컨테이너 포트를 알 수 없습니다"
ok "컨테이너 $container (127.0.0.1:$port)"

# ---------- 3. 호스트 키 ----------
step "3. 호스트 키를 임시 known_hosts 에 받기"
: > "$tmp/known_hosts"
for _ in $(seq 1 60); do
  ssh-keyscan -T 3 -p "$port" 127.0.0.1 > "$tmp/known_hosts" 2> /dev/null || true
  [ -s "$tmp/known_hosts" ] && break
  sleep 2
done
[ -s "$tmp/known_hosts" ] || fail "sshd 가 뜨지 않았습니다 (docker logs $container)"
ok "known_hosts: $(wc -l < "$tmp/known_hosts" | tr -d ' ')줄"

# 관리자용 ssh 설정: 별칭이 가짜 서버를 가리킵니다. (진짜 ssh 설정과 별칭은 쓰지 않음)
cat > "$tmp/ssh-admin.conf" << CONF
Host sysops-e2e
  HostName 127.0.0.1
  Port $port
  User $fake_user
  IdentityFile $tmp/keys/admin
  IdentitiesOnly yes
  BatchMode yes
  StrictHostKeyChecking yes
  UserKnownHostsFile $tmp/known_hosts
  GlobalKnownHostsFile /dev/null
  UpdateHostKeys no
CONF
admin() { ssh -F "$tmp/ssh-admin.conf" sysops-e2e "$@"; }

admin 'echo 관리자 키로 접속됨' > /dev/null || fail "관리자 키로 접속하지 못했습니다"
ok "관리자 키로 접속"

# ---------- 4. 다른 장비로 읽을 준비 ----------
step "4. 컨테이너를 다른 장비로 읽을 준비 (가짜 프로그램, .bashrc의 PATH 줄)"
# 가짜 프로그램은 ~/fq-bin에 두고, 그 폴더는 ~/.bashrc 끝의 PATH 줄로만 PATH에 들어갑니다.
# Ubuntu의 .bashrc는 대화형이 아니면 앞에서 돌아가므로 이 줄은 대화형 로그인 셸(.profile이 .bashrc를 읽음)에만 보입니다.
# demo-gone은 일부러 두지 않습니다. demo-hang은 시작했다는 표시를 /tmp에 남기고 멈춥니다.
admin 'sh -s' << 'FAKE'
set -eu
mkdir -p "$HOME/fq-bin"
printf '%s\n' '#!/bin/sh' 'echo "demo-ver 1.2.3"' > "$HOME/fq-bin/demo-ver"
printf '%s\n' '#!/bin/sh' 'echo "demo-fail 2.0.0"' 'exit 3' > "$HOME/fq-bin/demo-fail"
printf '%s\n' '#!/bin/sh' ': > /tmp/fq-hang-started' 'exec sleep 600' > "$HOME/fq-bin/demo-hang"
chmod 755 "$HOME/fq-bin/demo-ver" "$HOME/fq-bin/demo-fail" "$HOME/fq-bin/demo-hang"
printf '%s\n' 'export PATH="$HOME/fq-bin:$PATH"' >> "$HOME/.bashrc"
FAKE
admin 'grep -q bashrc "$HOME/.profile"' || fail "가짜 서버의 ~/.profile 이 ~/.bashrc 를 읽지 않습니다"
if admin 'command -v demo-ver' > /dev/null 2>&1; then fail "대화형이 아닌 셸에도 ~/fq-bin 이 PATH에 있어 .bashrc 의 PATH 줄을 보는 확인이 되지 않습니다"; fi
ok "가짜 프로그램 셋을 ~/fq-bin 에 두고 .bashrc 끝에 PATH 줄 (대화형이 아닌 셸에는 보이지 않음)"

# ---------- 4단계부터 쓰는 맥 쪽 도우미 ----------
# 맥의 system-ops는 임시 홈·설정·데이터 폴더로 띄웁니다. env -i로 환경을 비우고 아래 것만 주므로
# 사용자의 키 에이전트(SSH_AUTH_SOCK), 프록시 변수, SYSTEM_OPS_OFFLINE을 물려받지 않습니다.
# (ssh 설정이 IdentitiesOnly와 임시 키를 적어 키 에이전트가 필요 없습니다. --offline은 다른 장비를 읽지 않아 쓰지 않습니다)
mac="$tmp/mac"
mkdir -p "$mac/home" "$mac/config" "$mac/data" "$mac/ghconfig"
: > "$mac/gitglobal"
personal="$mac/data/reports/personal.json"
mac_env=(
  "PATH=$PATH"
  "HOME=$mac/home"
  "SYSTEM_OPS_CONFIG_DIR=$mac/config"
  "SYSTEM_OPS_DATA_DIR=$mac/data"
  "SYSTEM_OPS_USER_SHELL=/bin/sh"
  "CLAUDE_CONFIG_DIR=$mac/claude"
  "CODEX_HOME=$mac/home/.codex"
  "GH_CONFIG_DIR=$mac/ghconfig"
  "GIT_CONFIG_GLOBAL=$mac/gitglobal"
  "GIT_CONFIG_NOSYSTEM=1"
  "GIT_TERMINAL_PROMPT=0"
)
# 닿지 못하거나 읽지 못한 장비의 지난 결과 증거 끝에 붙는 표시입니다(src/report.rs의 CARRIED_NOTE).
carried='이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다'
# 올릴 버전의 악성 여부를 물었는데 읽지 못한 올림·올릴 것 줄에 붙는 꼬리입니다(src/update/line.rs의 UNVERIFIED_TAIL).
# 25단계까지는 osv 가 닫힌 포트라 그 두 줄마다 붙습니다. 주소가 기본값이 아니라 예외의 꼬리는 나오지 않습니다.
unverified='취약점 조회를 읽지 못해 악성 여부는 확인하지 못함'

# 장비 demo-server(ssh 별칭 sysops-e2e)와 그 장비의 프로그램 항목(인자마다 하나)으로 맥의 설정을 씁니다.
# 이 장비는 등록하지 않습니다. 조회 주소는 모두 닫힌 포트라 점검이 밖으로 나가지 않습니다.
# osv 도 닫힌 포트라, claude 를 등록하는 13단계의 준비부터는 점검마다 취약점 조회가 실패합니다. 그 실패가 "없음"으로 보이지 않는지는 14단계와 21단계가 봅니다.
write_mac_config() {
  local name
  cat > "$mac/config/config.toml" << 'MACCONF'
config_version = 1

[sources]
osv = "http://127.0.0.1:9"
endoflife = "http://127.0.0.1:9"
kev = "http://127.0.0.1:9/kev.json"
epss = "http://127.0.0.1:9/epss"
npm = "http://127.0.0.1:9"
pypi = "http://127.0.0.1:9"
packagist = "http://127.0.0.1:9"
github_api = "http://127.0.0.1:9"

[[devices]]
name = "demo-server"
kind = "server"
scope = "personal"
ssh = "sysops-e2e"
MACCONF
  for name in "$@"; do
    printf '\n[[items]]\ndevice = "demo-server"\nkind = "program"\nname = "%s"\n' "$name" >> "$mac/config/config.toml"
  done
}

# 개인 보고서를 raw(그대로)와 compact(공백·줄바꿈을 뺀 것)에 읽어 둡니다.
read_personal() {
  [ -s "$personal" ] || fail "개인 보고서(reports/personal.json)가 없습니다"
  raw="$(cat "$personal")"
  compact="$(tr -d ' \n' <<< "$raw")"
}

# ssh 설정 $1로 맥의 system-ops check를 한 번 돌리고 보고서를 읽습니다. 출력은 $tmp/$2.out·.err에 남기고 들여 보입니다.
# 흉내 낸 amd64는 느려 제한 시간에 걸릴 수 있어 걸린 시간도 적습니다. 다른 장비가 어떻든 종료 코드는 0이어야 합니다.
mac_check() {
  local conf="$1" name="$2" start=$SECONDS rc=0
  env -i "${mac_env[@]}" SYSTEM_OPS_SSH_CONFIG="$conf" "$mac_bin" check > "$tmp/$name.out" 2> "$tmp/$name.err" || rc=$?
  sed 's/^/    /' "$tmp/$name.out" "$tmp/$name.err"
  printf '    (걸린 시간 %s초)\n' "$((SECONDS - start))"
  [ "$rc" -eq 0 ] || fail "점검이 종료 코드 $rc 로 끝났습니다 ($name)"
  read_personal
}

# demo-server 구역이 읽음이고 셸의 PATH를 읽었는지 봅니다.
section_read_ok() {
  grep -Eq '"name":"demo-server","state":"read","reason":null,"triedAt":"[^"]+","checkedAt":"[^"]+","shellPath":"ok"' <<< "$compact" || fail "demo-server 구역이 읽음(shellPath ok)이 아닙니다: $compact"
}

# 네 줄을 봅니다. demo-ver는 .bashrc가 PATH에 넣은 ~/fq-bin에서 찾은 버전이고 설치 방법은 알 수 없음,
# demo-gone은 없음, demo-fail(종료 코드 3)과 demo-hang(멈춤)은 읽지 못함입니다.
rows_ok() {
  grep -Eq '"name":"demo-ver","status":"unknown","problem":null,"version":"1\.2\.3","latest":null,"readAt":"[^"]+","file":"~/fq-bin/demo-ver","real":null,"install":\{"kind":"unknown","detail":null\},"others":\[\]' <<< "$compact" || fail "demo-ver 줄이 ~/fq-bin/demo-ver 의 버전 1.2.3 이 아닙니다: $compact"
  grep -qF '"name":"demo-gone","status":"absent","problem":null,"version":null' <<< "$compact" || fail "demo-gone 줄이 없음(absent)이 아닙니다: $compact"
  grep -qF '"name":"demo-fail","status":"unread","problem":"failed","version":null' <<< "$compact" || fail "demo-fail 줄이 읽지 못함(failed)이 아닙니다: $compact"
  grep -qF '"name":"demo-hang","status":"unread","problem":"timeout","version":null' <<< "$compact" || fail "demo-hang 줄이 읽지 못함(timeout)이 아닙니다: $compact"
}

# 읽지 못한 두 줄(demo-fail, demo-hang)의 낮음 결과가 있는지 봅니다.
unread_results_ok() {
  local name
  for name in demo-fail demo-hang; do
    grep -qF "\"id\":\"program.unread:demo-server/$name\"" <<< "$compact" || fail "$name 의 program.unread 결과가 없습니다: $compact"
  done
}

# 컨테이너 안에서 $fake_user 계정(실제 uid)으로 도는 프로세스를 "pid 명령" 꼴로 한 줄씩 적습니다.
# docker exec는 root로 돌아 세는 쪽은 세지 않고, ps가 없는 이미지여도 되게 /proc을 읽습니다.
fake_user_procs() {
  docker exec -i "$container" sh -s "$fake_user" << 'PROCS'
u="$(id -u "$1")"
for s in /proc/[0-9]*/status; do
  if grep -q "^Uid:[[:space:]]*$u[[:space:]]" "$s" 2> /dev/null; then
    p="${s#/proc/}"
    p="${p%/status}"
    printf '%s %s\n' "$p" "$(tr '\000' ' ' < "/proc/$p/cmdline" 2> /dev/null)"
  fi
done
PROCS
}

# ---------- 5. 읽기 ----------
step "5. 읽기: .bashrc의 PATH로 버전·없음·읽지 못함"
write_mac_config demo-ver demo-gone demo-fail demo-hang
mac_check "$tmp/ssh-admin.conf" read
section_read_ok
# 6단계가 제 점검이 쓴 구역을 보는지 가릴 수 있게, 이 점검이 쓴 구역의 triedAt(읽으려 해 본 때)을 남겨 둡니다. 점검마다 값이 다릅니다.
# 바로 위의 section_read_ok가 같은 꼴을 이미 요구하므로 아래의 실패 글에는 닿지 않습니다. 위 확인이 바뀌었을 때 까닭 없이 끝나지 않게 둡니다.
tried5="$(grep -Eo '"name":"demo-server","state":"read","reason":null,"triedAt":"[^"]+"' <<< "$compact")" || fail "demo-server 구역의 triedAt 을 읽지 못했습니다: $compact"
rows_ok
if grep -qF '경고: demo-server' "$tmp/read.err"; then fail "읽은 장비에 경고가 나왔습니다: $(cat "$tmp/read.err")"; fi
ok "demo-server 읽음: demo-ver 1.2.3(~/fq-bin, 설치 방법 unknown), demo-gone 없음, demo-fail·demo-hang 읽지 못함(failed·timeout), 경고 없음"
# 읽지 못한 두 줄은 낮음 결과가 되고(실패는 종료 코드와 함께), 없는 줄에는 결과가 없습니다.
unread_results_ok
grep -qF '(종료 코드 3)' <<< "$raw" || fail "demo-fail 의 결과에 종료 코드 3 이 없습니다: $raw"
if grep -qF 'demo-server/demo-gone' <<< "$compact"; then fail "없는 demo-gone 에 결과가 있습니다: $compact"; fi
# 개인 장비의 구역은 개인 보고서에만 들어갑니다.
local_json="$mac/data/reports/local.json"
if [ -f "$local_json" ] && grep -qF 'demo-server' "$local_json"; then fail "회사 보고서(local.json)에 demo-server 가 있습니다"; fi
# 보고서에는 ssh 별칭, 풀어 쓴 홈, 맥의 임시 경로, 프로그램이 낸 글이 들어가지 않습니다.
for word in sysops-e2e "$fake_home" "$tmp" 'demo-ver 1.2.3' '2.0.0'; do
  if grep -qF -- "$word" <<< "$raw"; then fail "개인 보고서에 들어가면 안 되는 글($word)이 있습니다: $raw"; fi
done
ok "읽지 못한 두 줄에 program.unread(실패는 종료 코드 3), 없는 줄에는 결과 없음, local.json 에 demo-server 없음, 보고서에 ssh 별칭·풀어 쓴 홈·임시 경로·프로그램이 낸 글 없음"

# ---------- 6. perl 없이 ----------
step "6. perl 없이도 같은 줄, 경고 없음"
# 감추기 전에 perl이 제한 장치로 쓰일 수 있었는지 봅니다. 아니면 감추기 전부터 timeout이 쓰여 같은 것을 두 번 보게 됩니다.
docker exec "$container" perl -MPOSIX=setsid -e 'exit 0' || fail "가짜 서버의 perl 로 perl -MPOSIX=setsid 가 되지 않습니다"
docker exec "$container" timeout -k 1 5 true || fail "가짜 서버에 timeout 이 없습니다"
# 읽는 스크립트는 /usr/bin:/bin:/usr/sbin:/sbin 에서만 perl을 찾으므로 /usr/bin/perl을 root로 옮겨 감춥니다.
docker exec "$container" mv /usr/bin/perl /opt/fq-hidden-perl
if docker exec "$container" sh -c 'PATH=/usr/bin:/bin:/usr/sbin:/sbin; command -v perl' > /dev/null; then fail "perl 을 감췄는데도 찾아집니다"; fi
mac_check "$tmp/ssh-admin.conf" noperl
docker exec "$container" mv /opt/fq-hidden-perl /usr/bin/perl
section_read_ok
# 구역과 줄의 꼴은 5단계와 같아 그것만으로는 5단계의 보고서가 남아 있어도 지나갑니다. triedAt이 달라진 것으로 이 점검이 장비를 다시 읽어 구역을 새로 썼음을 봅니다.
if grep -qF -- "$tried5" <<< "$compact"; then fail "perl 을 감춘 점검 뒤에도 demo-server 구역의 triedAt 이 5단계 그대로입니다 (이 점검이 구역을 새로 쓰지 않았습니다): $compact"; fi
ok "perl 을 감춘 점검이 demo-server 구역을 새로 씀 (triedAt 이 5단계와 다름)"
rows_ok
ok "perl 을 감춰도 같은 네 줄 (멈춘 demo-hang 은 timeout 이 제한 시간에 끝냄)"
# 제한 장치는 보고서에도 출력에도 없으므로, sh로 떨어졌을 때의 경고가 없는 것으로 timeout이 쓰였음을 봅니다.
if grep -qF 'perl도 timeout도 없습니다' "$tmp/noperl.err"; then fail "timeout 이 있는데 perl도 timeout도 없다는 경고가 나왔습니다"; fi
if grep -qF '경고: demo-server' "$tmp/noperl.err"; then fail "perl 을 감춘 읽기에 경고가 나왔습니다: $(cat "$tmp/noperl.err")"; fi
ok "perl도 timeout도 없다는 경고 없음"

# ---------- 7. 멈춘 컨테이너 ----------
step "7. 멈춘 컨테이너는 닿지 못함"
# stop·start는 포트가 바뀌므로 pause로 멈춥니다. 닿지 못한 까닭은 Docker 환경마다 달라 state만 봅니다.
docker pause "$container" > /dev/null
mac_check "$tmp/ssh-admin.conf" paused
docker unpause "$container" > /dev/null
grep -qF '"name":"demo-server","state":"unreachable"' <<< "$compact" || fail "멈춘 컨테이너인데 demo-server 구역이 닿지 못함이 아닙니다: $compact"
warns="$(grep -c '경고: demo-server 장비' "$tmp/paused.err" || true)"
[ "$warns" = 1 ] || fail "demo-server 경고가 한 줄이 아닙니다 (${warns}줄): $(cat "$tmp/paused.err")"
grep -qF '경고: demo-server 장비에 닿지 못했습니다.' "$tmp/paused.err" || fail "닿지 못함 경고가 없습니다: $(cat "$tmp/paused.err")"
# 줄은 지난 것 그대로이고, 지난 결과는 사라지지 않고 표시가 붙습니다.
rows_ok
unread_results_ok
grep -qF "$carried" <<< "$raw" || fail "닿지 못한 장비의 지난 결과에 표시가 없습니다: $raw"
ok "멈춘 컨테이너: 종료 코드 0, 경고 한 줄, 닿지 못함, 지난 네 줄과 표시 붙은 지난 결과"
admin true || fail "컨테이너를 다시 풀었는데 관리자 키로 접속하지 못했습니다"
mac_check "$tmp/ssh-admin.conf" resumed
section_read_ok
rows_ok
ok "다시 풀면 읽음으로 돌아옴"

# ---------- 8. 모르는 호스트 키 ----------
step "8. 모르는 호스트 키는 host-key, known_hosts는 빈 채"
# 둘째 ssh 설정은 모르는 호스트 키를 받아들이게(StrictHostKeyChecking no) 적고 빈 known_hosts를 가리킵니다.
# system-ops가 명령 줄에 적는 StrictHostKeyChecking=yes·UpdateHostKeys=no가 이 설정을 이겨야 합니다.
: > "$tmp/known_hosts-empty"
cat > "$tmp/ssh-nokey.conf" << CONF
Host sysops-e2e
  HostName 127.0.0.1
  Port $port
  User $fake_user
  IdentityFile $tmp/keys/admin
  IdentitiesOnly yes
  BatchMode yes
  StrictHostKeyChecking no
  UserKnownHostsFile $tmp/known_hosts-empty
  GlobalKnownHostsFile /dev/null
CONF
# 이 설정 그대로의 ssh는 키를 받아들이고 known_hosts에 적습니다(빈 파일을 지키려고 다른 파일로 돌립니다).
# 그래서 아래의 host-key는 설정이 아니라 system-ops의 옵션에서 나온 것입니다.
env -u SSH_AUTH_SOCK ssh -F "$tmp/ssh-nokey.conf" -o UserKnownHostsFile="$tmp/known_hosts-plain" sysops-e2e true 2> /dev/null || fail "StrictHostKeyChecking no 설정으로 ssh 가 접속하지 못했습니다"
[ -s "$tmp/known_hosts-plain" ] || fail "StrictHostKeyChecking no 설정인데 ssh 가 known_hosts 에 키를 적지 않았습니다"
ok "둘째 ssh 설정만 쓴 ssh 는 모르는 키를 받아들이고 known_hosts 에 적음"
mac_check "$tmp/ssh-nokey.conf" nokey
grep -qF '"name":"demo-server","state":"unreachable","reason":"host-key"' <<< "$compact" || fail "모르는 호스트 키인데 demo-server 구역이 host-key 로 닿지 못함이 아닙니다: $compact"
grep -qF '경고: demo-server 장비에 닿지 못했습니다. ssh가 그 장비의 호스트 키를 확인하지 못했습니다.' "$tmp/nokey.err" || fail "호스트 키 경고가 없습니다: $(cat "$tmp/nokey.err")"
{ [ -f "$tmp/known_hosts-empty" ] && [ ! -s "$tmp/known_hosts-empty" ]; } || fail "system-ops 점검 뒤 빈 known_hosts 가 0바이트가 아닙니다"
ok "system-ops 는 host-key 로 닿지 못하고 빈 known_hosts 는 0바이트 그대로"

# ---------- 9. ssh를 죽임 ----------
step "9. ssh를 죽이고 30초 뒤 남은 프로세스 0"
# demo-hang만 둔 설정으로 점검을 뒤로 띄우고, demo-hang이 시작했다는 표시가 생기면 그 점검이 띄운 ssh만 죽입니다.
# 이름으로 찾으면 사용자의 다른 ssh까지 끝나므로 점검 pid의 자식에서만 찾습니다.
# $!가 system-ops의 pid가 되도록 함수나 ( )로 감싸지 않고 한 명령으로 띄웁니다(env는 system-ops로 바뀝니다).
write_mac_config demo-hang
docker exec "$container" rm -f /tmp/fq-hang-started
start=$SECONDS
env -i "${mac_env[@]}" SYSTEM_OPS_SSH_CONFIG="$tmp/ssh-admin.conf" "$mac_bin" check > "$tmp/kill.out" 2> "$tmp/kill.err" &
check_pid=$!
for _ in $(seq 1 120); do
  kill -0 "$check_pid" 2> /dev/null || break
  docker exec "$container" test -e /tmp/fq-hang-started && break
  sleep 0.5
done
# 제한 장치가 demo-hang을 시작 10초 뒤에 끝내므로, 그 안에 ssh를 죽였는지 보이게 걸린 초를 셉니다.
seen=$SECONDS
docker exec "$container" test -e /tmp/fq-hang-started || fail "demo-hang 이 시작하지 않았습니다: $(cat "$tmp/kill.err")"
# 세는 방법이 맞는지 봅니다. demo-hang이 도는 동안에는 sysops 계정의 프로세스가 있어야 합니다.
before="$(fake_user_procs)"
[ -n "$before" ] || fail "demo-hang 이 도는데 $fake_user 계정의 프로세스를 세지 못했습니다"
ssh_pid="$(pgrep -P "$check_pid" -x ssh | head -n 1 || true)"
[ -n "$ssh_pid" ] || fail "점검(pid $check_pid)이 띄운 ssh 를 찾지 못했습니다"
kill -KILL "$ssh_pid" || fail "점검이 띄운 ssh(pid $ssh_pid)를 끝내지 못했습니다"
printf '    (표시 파일을 본 뒤 ssh 를 죽이기까지 %s초, 프로그램 제한은 10초)\n' "$((SECONDS - seen))"
rc=0
wait "$check_pid" || rc=$?
check_pid=""
sed 's/^/    /' "$tmp/kill.out" "$tmp/kill.err"
printf '    (걸린 시간 %s초)\n' "$((SECONDS - start))"
[ "$rc" -eq 0 ] || fail "ssh 를 죽인 점검이 종료 코드 $rc 로 끝났습니다"
read_personal
grep -qF '"name":"demo-server","state":"unread","reason":"no-answer"' <<< "$compact" || fail "ssh 를 죽였는데 demo-server 구역이 닿았지만 읽지 못함(no-answer)이 아닙니다: $compact"
grep -qF '경고: demo-server 장비에 닿았지만 읽지 못했습니다. 장비에 닿았지만 점검 답을 끝까지 받지 못했습니다.' "$tmp/kill.err" || fail "읽지 못함 경고가 없습니다: $(cat "$tmp/kill.err")"
ok "ssh 를 죽인 점검: 종료 코드 0, 닿았지만 읽지 못함(no-answer)"
sleep 30
left="$(fake_user_procs)"
[ -z "$left" ] || fail "ssh 를 죽이고 30초 뒤에도 $fake_user 계정의 프로세스가 남았습니다: $left"
ok "ssh 를 죽이고 30초 뒤 $fake_user 계정의 프로세스 0 (죽이기 전 $(printf '%s\n' "$before" | wc -l | tr -d ' ')개)"

# ---------- 10. docker가 없는 서버의 떠 있는 것 ----------
step "10. docker가 없는 서버의 떠 있는 것은 읽지 못함(no-docker)"
# 가짜 서버에는 docker가 없습니다. 떠 있는 것을 "없다"고 적지 않고 읽지 못한 끝(no-docker)으로 적는지 봅니다.
# 설정은 5단계와 같아(프로젝트 없음) 그 서버에 이을 프로젝트가 없고 읽은 적도 없으므로 경고가 나오지 않아야 합니다.
write_mac_config demo-ver demo-gone demo-fail demo-hang
mac_check "$tmp/ssh-admin.conf" nodocker
section_read_ok
rows_ok
grep -Eq '"name":"demo-server",.*"deploy":\{"state":"no-docker","triedAt":"[^"]+","readAt":null,' <<< "$compact" || fail "demo-server 구역의 deploy 가 no-docker 이고 readAt 이 null 이 아닙니다: $compact"
grep -qxF '  떠 있는 것: 읽지 못함 (방금, 그 서버에서 docker 명령을 찾지 못했습니다) · 읽어 둔 결과 없음' "$tmp/nodocker.out" || fail "글 출력에 docker 를 찾지 못한 떠 있는 것의 줄이 없습니다: $(cat "$tmp/nodocker.out")"
if grep -qF '떠 있는 프로젝트' "$tmp/nodocker.out"; then fail "docker 가 없는 서버의 떠 있는 것을 읽은 꼴로 적었습니다: $(cat "$tmp/nodocker.out")"; fi
if grep -qF '경고: demo-server' "$tmp/nodocker.err"; then fail "docker 가 없고 이을 프로젝트가 없는 서버에 경고가 나왔습니다: $(cat "$tmp/nodocker.err")"; fi
ok "docker 가 없는 서버: deploy 는 no-docker(readAt null), 글 출력은 읽지 못함 줄, 프로그램 네 줄 그대로, 경고 없음"

# ---------- 11. 가짜 docker와 저장소 ----------
step "11. 가짜 서버에 가짜 docker와 저장소를 둠"
# 가짜 docker는 가짜 프로그램과 같은 ~/fq-bin에 두어 .bashrc의 PATH 줄로만 보이게 합니다.
# 걸음이 부르는 두 꼴(ps -aq --no-trunc, inspect --type container --format <틀> <ID…>)만 받고 그 밖의 인자에는 64로 끝납니다.
# 답은 부를 때마다 demo 값과 그 계정의 $HOME으로 지어 16진으로 쌉니다. 받아 적은 답을 쓰지 않습니다.
# 저장소는 ssh로 들어가는 계정이 진짜 git으로 만듭니다. docker exec는 root로 돌아, 그 길로 만든 저장소는 소유자가 달라 unsafe로 읽힙니다.
# compose 폴더 deploy는 저장소의 아래 폴더이고 원격 주소에는 인증 정보가 들어 있습니다. demo-cache의 폴더는 저장소가 아닙니다.
admin 'sh -s' << 'FAKE'
set -eu
mkdir -p "$HOME/srv/demo-blog/deploy" "$HOME/srv/demo-cache"
git -c init.defaultBranch=main init -q "$HOME/srv/demo-blog"
git -C "$HOME/srv/demo-blog" -c user.name=demo -c user.email=demo@example.com commit -q --allow-empty -m demo
git -C "$HOME/srv/demo-blog" remote add origin 'https://demo-cred:demo-secret-token@example.com/demo/demo-blog.git'
cat > "$HOME/fq-bin/docker" << 'DOCKER'
#!/bin/sh
# E2E의 가짜 docker입니다. 걸음이 부르는 두 꼴만 받고, 답은 부를 때마다 demo 값과 $HOME으로 지어 16진으로 쌉니다.
PATH=/usr/bin:/bin
export PATH
# hex TEXT: TEXT의 바이트를 소문자 16진으로 찍습니다(걸음의 글과 같은 꼴). 빈 글이면 아무것도 찍지 않습니다.
hex() { printf '%s' "$1" | od -An -v -tx1 | tr -d ' \n'; }
# cid WORD: 여덟 글자 WORD를 여덟 번 이은 64자 ID를 찍습니다.
cid() { i=$1$1; i=$i$i; printf '%s' "$i$i"; }
web=$(cid d0000001) worker=$(cid d0000002) db=$(cid d0000003) cache=$(cid d0000004)
blog=$HOME/srv/demo-blog/deploy
# row ID NAME IMAGE PROJECT SERVICE FOLDER SOURCE: 컨테이너 하나를 틀이 찍는 꼴(낱말 열셋)로 찍습니다.
# 상태는 running, 상태 확인과 커밋 라벨은 없고, 다시 시작 0번, 종료 코드 0입니다. 빈 값은 키 뒤를 비웁니다.
row() {
  printf 'FQC %s nm=%s im=%s st=%s hl= rc=0 ec=0 pj=%s sv=%s wd=%s rv= so=%s\n' "$1" "$(hex "/$2")" "$(hex "$3")" "$(hex running)" "$(hex "$4")" "$(hex "$5")" "$(hex "$6")" "$(hex "$7")"
}
if [ "$#" -eq 3 ] && [ "$1 $2 $3" = 'ps -aq --no-trunc' ]; then
  printf '%s\n' "$web" "$worker" "$db" "$cache"
  exit 0
fi
if [ "$#" -lt 6 ] || [ "$1 $2 $3 $4" != 'inspect --type container --format' ]; then
  exit 64
fi
# 틀의 글자는 Rust의 시험이 봅니다. 여기서는 앞머리만 봅니다.
case $5 in 'FQC {{.Id}} '*) ;; *) exit 64 ;; esac
shift 5
for c in "$@"; do
  case $c in
  "$web") row "$c" demo-blog-web-1 demo-blog-web:4f2a9c1d0e3b demo-blog web "$blog" '' ;;
  "$worker") row "$c" demo-blog-worker-1 demo-blog-worker:4f2a9c1d0e3b demo-blog worker "$blog" https://github.com/demo-other/demo-base ;;
  "$db") row "$c" demo-blog-db-1 postgres:16.4 demo-blog db "$blog" '' ;;
  "$cache") row "$c" demo-cache-redis-1 redis:7.2 demo-cache redis "$HOME/srv/demo-cache" '' ;;
  *) exit 1 ;;
  esac
done
DOCKER
chmod 755 "$HOME/fq-bin/docker"
FAKE
if admin 'command -v docker' > /dev/null 2>&1; then fail "대화형이 아닌 셸에도 docker 가 보여 .bashrc 의 PATH 줄로만 찾는지 볼 수 없습니다"; fi
code=0
admin '"$HOME/fq-bin/docker" version' > /dev/null 2>&1 || code=$?
[ "$code" = 64 ] || fail "가짜 docker 가 두 꼴 밖의 인자(version)에 64 로 끝나지 않았습니다 (종료 코드 $code)"
ids="$(admin '"$HOME/fq-bin/docker" ps -aq --no-trunc' | wc -l | tr -d ' ')" || fail "가짜 docker 의 ps 를 부르지 못했습니다"
[ "$ids" = 4 ] || fail "가짜 docker 의 ps 가 넉 줄이 아닙니다 (${ids}줄)"
url="$(admin 'git -C "$HOME/srv/demo-blog/deploy" config --local --get remote.origin.url')" || fail "가짜 서버의 저장소 원격을 읽지 못했습니다"
grep -qF 'demo-cred:demo-secret-token@' <<< "$url" || fail "가짜 서버의 저장소 원격에 인증 정보가 없습니다"
ok "가짜 docker 를 ~/fq-bin 에 둠 (대화형이 아닌 셸에는 보이지 않음, 두 꼴 밖의 인자에 64, ps 넉 줄), demo-blog 저장소의 원격에 인증 정보"

# ---------- 12. 떠 있는 것을 읽음 ----------
step "12. 떠 있는 것: 등록한 프로젝트에 이어지고 인증 정보는 실리지 않음"
# 설정을 따로 씁니다. 5~10단계의 설정에 프로젝트를 더하면 그 걸음들의 "경고 없음" 확인이 조용한 예외를 보지 못합니다.
# demo-blog는 이 맥에 폴더 없이 등록해 이 맥의 git을 부르지 않고, 견준 끝은 "폴더 없음"입니다. 원격의 주인 demo는 개인 계정 목록에 둡니다.
write_deploy_config() {
  write_mac_config demo-ver
  cat >> "$mac/config/config.toml" << 'MACCONF'

[identity]
personal_github_logins = ["demo"]

[[projects]]
name = "demo-blog"
scope = "personal"
remote = "https://example.com/demo/demo-blog.git"
deployed = "demo-server"
MACCONF
}
write_deploy_config
mac_check "$tmp/ssh-admin.conf" deploy
section_read_ok
# demo-blog 묶음의 셋은 compose 폴더의 원격으로 이어집니다. 커밋을 말하는 것은 꼬리표의 web 하나라 일부가 아닙니다(partial 거짓).
grep -Eq '"deploy":\{"state":"read","triedAt":"[^"]+","readAt":"[^"]+","unsorted":0,"withheld":0,"projects":\[\{"name":"demo-blog","linkedBy":"folder-remote","lastSeenAt":"[^"]+","commit":\{"value":"4f2a9c1d0e3b","source":"image-tag","partial":false\},"compare":\{"result":"not-comparable","reason":"no-folder",[^}]*\},"folders":\[\{"path":"~/srv/demo-blog/deploy","branch":[^}]*\}\],"containers":\[\{"name":"demo-blog-db-1",[^]]*\},\{"name":"demo-blog-web-1",[^]]*\},\{"name":"demo-blog-worker-1",[^]]*\}\]\}\],"unregistered":' <<< "$compact" || fail "demo-blog 가 폴더의 원격으로 이어진 읽음 줄(커밋 4f2a9c1d0e3b, 폴더 ~/srv/demo-blog/deploy, 컨테이너 셋)이 아닙니다: $compact"
grep -qxF '  demo-blog: 견줄 수 없음 (system-ops를 켠 장비에 폴더 없음) · 반영 4f2a9c1 (이미지 꼬리표) · 컨테이너 3개' "$tmp/deploy.out" || fail "글 출력에 demo-blog 의 떠 있는 줄이 없습니다: $(cat "$tmp/deploy.out")"
ok "떠 있는 것 읽음: demo-blog 는 폴더의 원격으로 이어짐(커밋 4f2a9c1d0e3b 이미지 꼬리표, 폴더 ~/srv/demo-blog/deploy, 컨테이너 셋), 글 출력의 프로젝트 줄"
# [Q1] 이어지지 않은 demo-cache 묶음은 등록하지 않은 것의 줄 하나입니다. 그 폴더는 저장소가 아니라 저장소를 적지 않습니다.
grep -Eq '"unregistered":\[\{"name":"demo-cache","compose":true,"repo":null,"repoFromParent":false,"repoHost":null,"sameRepoAs":\[\],"unread":null,"containers":\[\{"name":"demo-cache-redis-1",[^]]*\}\]\}\]\}' <<< "$compact" || fail "등록하지 않은 것이 demo-cache 묶음 한 줄이 아닙니다: $compact"
grep -qxF '  떠 있는 프로젝트 1개 · 등록하지 않은 것 1 (방금)' "$tmp/deploy.out" || fail "글 출력에 떠 있는 것의 첫 줄이 없습니다: $(cat "$tmp/deploy.out")"
ok "이어지지 않은 demo-cache 묶음은 등록하지 않은 것 한 줄, 글 출력의 첫 줄에 그 수"
# 원격 주소의 인증 정보는 서버 밖으로 나오지 않습니다. 인증 정보가 있었다는 것만 결과로 남습니다.
for file in "$personal" "$tmp/deploy.out" "$tmp/deploy.err"; do
  if grep -qE 'demo-secret-token|demo-cred' "$file"; then fail "원격 주소의 인증 정보가 $file 에 있습니다"; fi
done
if [ -f "$local_json" ] && grep -qE 'demo-secret-token|demo-cred' "$local_json"; then fail "원격 주소의 인증 정보가 회사 보고서(local.json)에 있습니다"; fi
grep -qF '"id":"deploy.repo-token:demo-server/demo-blog"' <<< "$compact" || fail "deploy.repo-token 결과가 없습니다: $compact"
grep -qF '"폴더: ~/srv/demo-blog/deploy (위쪽 폴더의 저장소)"' <<< "$raw" || fail "deploy.repo-token 의 증거가 저장소의 아래 폴더 줄이 아닙니다: $raw"
ok "원격 주소의 인증 정보는 두 보고서와 출력 어디에도 없고, deploy.repo-token 의 증거는 저장소의 아래 폴더 줄"
# 5단계와 같이 보고서에는 ssh 별칭, 풀어 쓴 홈, 맥의 임시 경로, 프로그램이 낸 글이 들어가지 않습니다. deploy 칸이 생긴 뒤에도 그대로입니다.
for word in sysops-e2e "$fake_home" "$tmp" 'demo-ver 1.2.3'; do
  if grep -qF -- "$word" <<< "$raw"; then fail "개인 보고서에 들어가면 안 되는 글($word)이 있습니다: $raw"; fi
done
grep -qF '"name":"demo-ver","status":"unknown","problem":null,"version":"1.2.3"' <<< "$compact" || fail "떠 있는 것을 읽은 점검에서 demo-ver 줄이 1.2.3 이 아닙니다: $compact"
if grep -qF '경고: demo-server' "$tmp/deploy.err"; then fail "떠 있는 것을 읽은 서버에 경고가 나왔습니다: $(cat "$tmp/deploy.err")"; fi
ok "떠 있는 것을 읽은 보고서에도 ssh 별칭·풀어 쓴 홈·임시 경로·프로그램이 낸 글 없음, demo-ver 줄 그대로, 경고 없음"

# ---------- 13~19단계의 준비 (확인 없음) ----------
# 가짜 Claude 설치 프로그램은 진짜와 같은 꼴입니다: ~/.local/share/claude/versions/<버전>이 실행 파일이고 ~/.local/bin/claude가 그것을 가리키는 링크입니다.
# 버전은 제 파일 이름입니다. install <버전>을 받으면 제 파일을 그 버전의 이름으로 베끼고 링크를 바꿉니다. 받은 인자는 모두 ~/fq-claude.args에 적습니다.
# ~/fq-fail이 있으면 install이 demo failure text를 찍고 7로 끝나고, ~/fq-hold가 있으면 ~/fq-started를 만들고 ~/fq-hold가 없어질 때까지 기다립니다.
# ~/.local/bin은 4단계의 PATH 줄과 같이 ~/.bashrc 끝의 줄로 PATH에 넣습니다.
admin 'sh -s' << 'FAKE'
set -eu
d="$HOME/.local/share/claude/versions"
mkdir -p "$d" "$HOME/.local/bin"
cat > "$d/2.1.97" << 'CLAUDE'
#!/bin/sh
# 가짜 Claude 설치 프로그램 (e2e). 버전은 제 파일 이름이다.
self=$(readlink "$0" 2>/dev/null || printf '%s' "$0")
printf '%s\n' "$*" >>"$HOME/fq-claude.args"
case $1 in
--version) echo "${self##*/} (Claude Code)" ;;
install)
  [ -e "$HOME/fq-fail" ] && { echo "demo failure text"; exit 7; }
  if [ -e "$HOME/fq-hold" ]; then : >"$HOME/fq-started"; while [ -e "$HOME/fq-hold" ]; do sleep 0.1; done; fi
  d=$HOME/.local/share/claude/versions
  cp "$self" "$d/$2" && ln -sf "$d/$2" "$HOME/.local/bin/claude" ;;
esac
CLAUDE
chmod 755 "$d/2.1.97"
ln -s "$d/2.1.97" "$HOME/.local/bin/claude"
printf '%s\n' 'export PATH="$HOME/.local/bin:$PATH"' >> "$HOME/.bashrc"
FAKE

# 가짜 조회는 맥 쪽에서 도는 perl 하나입니다. 나온 날 목록은 지금에서 잰 때로 짓습니다: v2.1.98은 5일 전(3일이 지남), v2.1.99는 1일 전(3일이 안 됨).
mkdir -p "$tmp/dates"
perl > "$tmp/dates/releases.json" << 'DATES'
use strict;
use warnings;
my $now = time;
sub ago {
  my @t = gmtime($now - $_[0] * 86400);
  return sprintf('%04d-%02d-%02dT%02d:%02d:%02dZ', $t[5] + 1900, $t[4] + 1, $t[3], $t[2], $t[1], $t[0]);
}
my $row = '{"tag_name":"v%s","published_at":"%s","prerelease":false,"draft":false}';
printf("[%s,%s]\n", sprintf($row, '2.1.99', ago(1)), sprintf($row, '2.1.98', ago(5)));
DATES
perl scripts/fake-server/fake-dates.pl "$tmp/dates" "$tmp/dates.port" &
dates_pid=$!
for _ in $(seq 1 50); do
  [ -s "$tmp/dates.port" ] && break
  sleep 0.1
done
[ -s "$tmp/dates.port" ] || fail "가짜 조회(fake-dates.pl)가 포트를 적지 않았습니다"
dates_port="$(cat "$tmp/dates.port")"
# 가짜 조회가 Authorization 머리를 알아보는지 먼저 봅니다(대소문자를 섞은 이름, 지어낸 값). 알아보지 못하면 25단계의 "한 번도 받지 않음"이 뜻을 잃습니다.
# 본 뒤에는 기록을 지워, 25단계가 세는 것은 맥 실행 파일이 보낸 요청뿐이게 합니다.
curl -q --silent --show-error --noproxy '*' --max-time 10 -H 'aUTHORIZATION: demo-value' -o /dev/null "http://127.0.0.1:$dates_port/repos/anthropics/claude-code/releases" || fail "가짜 조회에 요청을 보내지 못했습니다"
[ "$(cat "$tmp/dates/requests.log")" = 'authorization yes' ] || fail "가짜 조회가 Authorization 머리를 알아보지 못했습니다"
rm "$tmp/dates/requests.log"

# 설정: 5단계의 꼴에 claude 항목 하나, github_api만 가짜 조회(나머지는 닫힌 포트 그대로).
# 회사 서버 demo-corp은 같은 컨테이너를 가리키는 다른 별칭 sysops-e2e-corp를 지닙니다. 그 별칭은 이 걸음들의 ssh 설정에만 있습니다.
write_mac_config claude
sed "s|^github_api = .*|github_api = \"http://127.0.0.1:$dates_port\"|" "$mac/config/config.toml" > "$tmp/config.toml.new"
mv "$tmp/config.toml.new" "$mac/config/config.toml"
grep -qxF "github_api = \"http://127.0.0.1:$dates_port\"" "$mac/config/config.toml" || fail "설정의 github_api 를 가짜 조회로 바꾸지 못했습니다"
# 지어낸 GitHub 토큰을 설정 폴더에 둡니다. github_api 가 api.github.com 이 아니므로 이 토큰은 어디로도 나가지 않아야 합니다(25단계가 봅니다).
github_token='demo-token-1'
printf '%s\n' "$github_token" > "$mac/config/github-token"
chmod 600 "$mac/config/github-token"
cat >> "$mac/config/config.toml" << 'MACCONF'

[[devices]]
name = "demo-corp"
kind = "server"
scope = "company"
ssh = "sysops-e2e-corp"

[[items]]
device = "demo-corp"
kind = "program"
name = "claude"
MACCONF
# 별칭 sysops-e2e-corp 의 블록은 관리자 설정의 블록(하나뿐)을 이름만 바꿔 베껴, 관리자 블록과 같은 곳에 같은 키로 닿습니다.
cp "$tmp/ssh-admin.conf" "$tmp/ssh-update.conf"
sed 's/^Host sysops-e2e$/Host sysops-e2e-corp/' "$tmp/ssh-admin.conf" >> "$tmp/ssh-update.conf"
[ "$(grep -cx 'Host sysops-e2e-corp' "$tmp/ssh-update.conf" || true)" = 1 ] || fail "올리기 걸음들의 ssh 설정에 별칭 sysops-e2e-corp 의 블록이 하나가 아닙니다: $(cat "$tmp/ssh-update.conf")"

# 맥의 system-ops를 올리기 걸음들의 ssh 설정으로 한 번 돌립니다(인자는 그대로 넘김). 13~17단계와 19단계의 update, 21단계의 device·item·agent·update 명령, 22~24단계의 identity·project 명령, 26~28단계의 update, 29단계의 agent·update 명령, 30단계의 item·check·agent 명령이 이것으로 돕니다(받아 오는 ssh 는 이 ssh 설정을 읽지 않습니다).
# 표준 입력은 그대로 물려줍니다. 줄 것이 있으면 <<< 로만 줍니다(파이프 뒤에 두면 서브셸에서 돌아 up_rc 가 사라집니다).
# 출력은 $tmp/up.out·.err에 남기고 들여 보이며, 종료 코드는 up_rc에 둡니다. 모두 이어 붙인 것은 $tmp/up.all 입니다(25단계가 봅니다).
mac_update() {
  local start=$SECONDS
  up_rc=0
  env -i "${mac_env[@]}" SYSTEM_OPS_SSH_CONFIG="$tmp/ssh-update.conf" "$mac_bin" "$@" > "$tmp/up.out" 2> "$tmp/up.err" || up_rc=$?
  cat "$tmp/up.out" "$tmp/up.err" >> "$tmp/up.all"
  sed 's/^/    /' "$tmp/up.out" "$tmp/up.err"
  printf '    (종료 코드 %s, 걸린 시간 %s초)\n' "$up_rc" "$((SECONDS - start))"
}

# 가짜 서버의 sshd 가 남긴 키 로그인 줄의 수입니다.
logins() { docker logs "$container" 2>&1 | grep -c 'Accepted publickey' || true; }

# 별칭 sysops-e2e-corp 로 한 번 들어가고, 이 접속의 줄(내 포트가 든 키 로그인 줄)이 sshd 의 기록에 보일 때까지 기다립니다. 그때의 수를 login_count 에 둡니다.
# 들어가기 전에 키 로그인 줄의 수를 세어 두고, 기다림과 그 뒤의 확인은 그 수보다 뒤에 붙은 줄만 봅니다. 앞서 같은 클라이언트 포트를 쓴 접속의 줄에서 기다림이 끝나지 않게 합니다.
# 기록의 줄은 접속한 차례대로 붙으므로, 이 접속의 줄이 보이면 그 앞의 접속들의 줄도 모두 보입니다.
login_count=0
corp_login() {
  local was out port
  was="$(logins)"
  out="$(ssh -F "$tmp/ssh-update.conf" sysops-e2e-corp 'printf "FQPORT %s\n" "${SSH_CLIENT#* }"')" || fail "별칭 sysops-e2e-corp 로 가짜 서버에 들어가지 못했습니다"
  port="$(awk '$1 == "FQPORT" { print $2; exit }' <<< "$out")"
  case "$port" in
    '' | *[!0-9]*) fail "별칭 sysops-e2e-corp 로 들어가 받은 내 포트가 숫자가 아닙니다: $out" ;;
  esac
  # grep -q 로 일찍 끝내면 docker logs 가 SIGPIPE 로 끝나 pipefail 아래에서 실패로 보이므로, 끝까지 읽고 버립니다.
  for _ in $(seq 1 100); do
    docker logs "$container" 2>&1 | grep 'Accepted publickey' | tail -n +"$((was + 1))" | grep " port $port " > /dev/null && break
    sleep 0.1
  done
  docker logs "$container" 2>&1 | grep 'Accepted publickey' | tail -n +"$((was + 1))" | grep " port $port " > /dev/null || fail "별칭 sysops-e2e-corp 로 들어갔는데 가짜 서버의 기록에 내 포트($port)의 키 로그인 줄이 보이지 않습니다"
  login_count="$(logins)"
}

# 업데이트 방식: demo-server의 claude를 올려도 됨으로 켭니다. 표준 입력이 터미널이 아니라 --yes로 저장합니다.
env -i "${mac_env[@]}" "$mac_bin" item edit program claude --device demo-server --update allow --yes > "$tmp/allow.out" 2> "$tmp/allow.err" || fail "올려도 됨으로 켜지 못했습니다: $(cat "$tmp/allow.out" "$tmp/allow.err")"

# ---------- 13. dry-run ----------
step "13. dry-run은 아무것도 바꾸지 않음"
mac_update update --allowed --dry-run
[ "$up_rc" -eq 0 ] || fail "update --allowed --dry-run 이 종료 코드 $up_rc 로 끝났습니다"
grep -qxF "demo-server claude: 2.1.97 → 2.1.98 올릴 것 ($unverified)" "$tmp/up.out" || fail "dry-run 의 줄이 꼬리(악성 여부 미확인)가 붙은 2.1.97 → 2.1.98 올릴 것이 아닙니다: $(cat "$tmp/up.out")"
args="$(admin 'cat "$HOME/fq-claude.args"')" || fail "가짜 Claude 의 인자 기록을 읽지 못했습니다"
if grep -qF install <<< "$args"; then fail "dry-run 뒤의 인자 기록에 install 이 있습니다: $args"; fi
grep -qxF -- '--version' <<< "$args" || fail "dry-run 뒤의 인자 기록에 --version 이 없습니다 (읽기가 돌지 않았습니다): $args"
admin 'test ! -e "$HOME/.local/state/system-ops"' || fail "dry-run 뒤에 가짜 서버에 ~/.local/state/system-ops 가 생겼습니다"
ok "dry-run: 종료 코드 0, 2.1.97 → 2.1.98 올릴 것(꼬리: 악성 여부는 확인하지 못함), 버전만 읽고 install 은 부르지 않음, 상태 폴더 없음"

# ---------- 14. 올림 ----------
step "14. 3일 지난 새 버전이 깔리고 기록 두 줄이 남고 잠금이 풀림"
mac_update update --allowed
[ "$up_rc" -eq 0 ] || fail "update --allowed 가 종료 코드 $up_rc 로 끝났습니다"
grep -qxF "demo-server claude: 2.1.97 → 2.1.98 올림 ($unverified)" "$tmp/up.out" || fail "올린 줄이 꼬리(악성 여부 미확인)가 붙은 2.1.97 → 2.1.98 올림이 아닙니다: $(cat "$tmp/up.out")"
args="$(admin 'cat "$HOME/fq-claude.args"')" || fail "가짜 Claude 의 인자 기록을 읽지 못했습니다"
grep -qxF 'install 2.1.98' <<< "$args" || fail "인자 기록에 install 2.1.98 이 없습니다: $args"
ok "update --allowed: 취약점 조회가 닫혀 있어도 종료 코드 0, 2.1.97 → 2.1.98 올림(꼬리: 악성 여부는 확인하지 못함), 가짜 Claude 가 install 2.1.98 을 받음"
admin 'cat "$HOME/.local/state/system-ops/updates.log"' > "$tmp/updates.log" || fail "가짜 서버의 updates.log 를 읽지 못했습니다"
lines="$(wc -l < "$tmp/updates.log" | tr -d ' ')"
[ "$lines" = 2 ] || fail "updates.log 가 두 줄이 아닙니다 (${lines}줄): $(cat "$tmp/updates.log")"
[ "$(sed -n 1p "$tmp/updates.log" | cut -c 1-5)" = 'u1 s ' ] || fail "updates.log 의 첫 줄이 시작 줄(u1 s)이 아닙니다: $(cat "$tmp/updates.log")"
[ "$(sed -n 2p "$tmp/updates.log" | cut -c 1-5)" = 'u1 e ' ] || fail "updates.log 의 둘째 줄이 끝 줄(u1 e)이 아닙니다: $(cat "$tmp/updates.log")"
[ "$(awk 'NR == 1 { print $5 }' "$tmp/updates.log")" = a ] || fail "시작 줄의 길이 a(올려도 됨)가 아닙니다: $(cat "$tmp/updates.log")"
[ "$(awk 'NR == 2 { print $5 }' "$tmp/updates.log")" = 0 ] || fail "끝 줄의 종료 코드가 0 이 아닙니다: $(cat "$tmp/updates.log")"
# 올리는 글이 장비에 남기는 것은 상태 폴더의 lock 과 updates.log 둘뿐입니다.
names="$(admin 'ls -A "$HOME/.local/state/system-ops"')" || fail "가짜 서버의 상태 폴더를 나열하지 못했습니다"
[ "$names" = "$(printf 'lock\nupdates.log')" ] || fail "가짜 서버의 상태 폴더에 lock 과 updates.log 둘만 있지 않습니다: $names"
mode="$(admin 'stat -c %a "$HOME/.local/state/system-ops"')" || fail "가짜 서버의 상태 폴더 권한을 읽지 못했습니다"
[ "$mode" = 700 ] || fail "가짜 서버의 상태 폴더 권한이 700 이 아닙니다 ($mode)"
# 잠금이 풀렸는지는 가짜 서버에서 lock 을 새로 열어 기다리지 않는 잠금이 잡히는지로 봅니다.
admin 'sh -s' << 'LOCK' || fail "올리기가 끝났는데 가짜 서버의 lock 에 기다리지 않는 잠금이 잡히지 않습니다"
perl -e 'use Fcntl qw(:flock); open(F, ">>", "$ENV{HOME}/.local/state/system-ops/lock") or exit 2; exit(flock(F, LOCK_EX | LOCK_NB) ? 0 : 1)'
LOCK
ok "updates.log 두 줄(시작 줄 길 a, 끝 줄 코드 0), 상태 폴더에는 lock 과 updates.log 뿐, 상태 폴더 권한 700, 끝난 뒤 lock 잠금이 풀려 있음"
mac_check "$tmp/ssh-update.conf" log-done
grep -qF '"updateLog":{"state":"read"' <<< "$compact" || fail "다음 점검의 보고서에 읽은 기록 칸이 없습니다: $compact"
grep -qF '"route":"allowed","kind":"program","name":"claude","from":"2.1.97","to":"2.1.98","after":"2.1.98","result":"done"' <<< "$compact" || fail "다음 점검의 보고서에 2.1.97 → 2.1.98 올림(길 allowed) 기록이 없습니다: $compact"
if grep -qF 'program.update-failed' <<< "$compact"; then fail "올린 뒤의 점검에 실패 결과가 있습니다: $compact"; fi
names="$(admin 'ls -A "$HOME/.local/state/system-ops"')" || fail "가짜 서버의 상태 폴더를 나열하지 못했습니다"
[ "$names" = "$(printf 'lock\nupdates.log')" ] || fail "점검 뒤에 가짜 서버의 상태 폴더에 lock 과 updates.log 둘만 있지 않습니다: $names"
lines="$(admin 'wc -l < "$HOME/.local/state/system-ops/updates.log"' | tr -d ' ')" || fail "가짜 서버의 updates.log 를 세지 못했습니다"
[ "$lines" = 2 ] || fail "점검 뒤에 updates.log 가 두 줄이 아닙니다 (${lines}줄)"
ok "다음 점검의 보고서에 기록이 보임: 읽음, 2.1.97 → 2.1.98, 길 allowed, done, 실패 결과 없음, 점검 뒤에도 상태 폴더는 lock 과 updates.log(두 줄) 그대로"
# 취약점 조회의 주소(osv)는 닫힌 포트라 이 점검은 claude 의 취약점을 묻지 못했습니다. 묻지 못한 것이 "취약점 없음"으로 보이지 않는지 봅니다.
# 회사 서버 demo-corp 의 claude 도 묻는 줄이라, 회사 보고서에도 같은 실패와 같은 표시가 있어야 합니다.
# 무늬는 claude 줄 하나 안에서만 봅니다. 줄의 끝(짝 없는 })을 넘지 않아 다른 줄의 vulnMissed 에는 맞지 않습니다.
missed_row='"name":"claude","status":"[a-z-]+","problem":null,"version":"2\.1\.98",([^{}]|\{[^{}]*\})*"vulnMissed":true'
grep -qF '경고: 공개 정보 조회 실패 (osv)' "$tmp/log-done.err" || fail "취약점 조회가 실패했는데 점검의 표준 오류에 (osv) 경고가 없습니다: $(cat "$tmp/log-done.err")"
[ -s "$local_json" ] || fail "회사 보고서(reports/local.json)가 없거나 비었습니다"
corp="$(tr -d ' \n' < "$local_json")"
for report in "$compact" "$corp"; do
  grep -qF '"id":"lookup.failed:osv"' <<< "$report" || fail "취약점 조회가 실패했는데 lookup.failed:osv 결과가 없습니다: $report"
  grep -Eq "$missed_row" <<< "$report" || fail "취약점을 묻지 못한 claude 2.1.98 줄에 vulnMissed 가 없습니다: $report"
  if grep -qF '"id":"program.vuln:' <<< "$report"; then fail "묻지 못했고 읽어 둔 것도 없는데 program.vuln 결과가 있습니다: $report"; fi
done
ok "취약점 조회(osv)가 실패한 점검: 경고, 두 보고서의 lookup.failed:osv, 두 claude 줄의 vulnMissed, 지어낸 program.vuln 결과 없음"

# ---------- 15. 3일이 안 된 버전 ----------
step "15. 3일이 안 된 버전은 깔리지 않음"
mac_update update program claude --device demo-server
[ "$up_rc" -eq 0 ] || fail "update program claude 가 종료 코드 $up_rc 로 끝났습니다"
grep -qxE 'demo-server claude: 올리지 않음 \(올릴 버전 없음: 2\.1\.99는 [0-9]+월 [0-9]+일 [0-9]{2}:[0-9]{2}부터\)' "$tmp/up.out" || fail "3일이 안 된 2.1.99 를 기다리는 줄이 아닙니다: $(cat "$tmp/up.out")"
args="$(admin 'cat "$HOME/fq-claude.args"')" || fail "가짜 Claude 의 인자 기록을 읽지 못했습니다"
if grep -qF 'install 2.1.99' <<< "$args"; then fail "인자 기록에 install 2.1.99 가 있습니다: $args"; fi
ok "3일이 안 된 2.1.99: 종료 코드 0, 올리지 않음 (올릴 버전 없음: 2.1.99는 …부터), install 2.1.99 를 부르지 않음"

# ---------- 16. 실패 ----------
step "16. 가짜 올리기가 실패하면 종료 코드 3과 실패 기록"
admin 'ln -sf "$HOME/.local/share/claude/versions/2.1.97" "$HOME/.local/bin/claude" && rm "$HOME/.local/share/claude/versions/2.1.98" && : > "$HOME/fq-fail"' || fail "가짜 Claude 를 2.1.97 로 되돌리지 못했습니다"
mac_update update program claude --device demo-server
[ "$up_rc" -eq 3 ] || fail "실패한 올리기가 종료 코드 3 이 아니라 $up_rc 로 끝났습니다"
grep -qxF 'demo-server claude: 실패 (종료 코드 7)' "$tmp/up.out" || fail "실패 줄이 실패 (종료 코드 7)이 아닙니다: $(cat "$tmp/up.out")"
if grep -qF 'demo failure text' "$tmp/up.out" "$tmp/up.err"; then fail "터미널이 아닌데 프로그램이 찍은 글이 출력에 있습니다"; fi
last="$(admin 'tail -n 1 "$HOME/.local/state/system-ops/updates.log"')" || fail "가짜 서버의 updates.log 를 읽지 못했습니다"
[ "$(cut -c 1-5 <<< "$last")" = 'u1 e ' ] || fail "updates.log 의 마지막 줄이 끝 줄(u1 e)이 아닙니다: $last"
[ "$(awk '{ print $5 }' <<< "$last")" = 7 ] || fail "updates.log 의 마지막 끝 줄의 종료 코드가 7 이 아닙니다: $last"
admin 'rm "$HOME/fq-fail"' || fail "가짜 서버의 ~/fq-fail 을 지우지 못했습니다"
ok "가짜 올리기 실패: 종료 코드 3, 실패 (종료 코드 7), 프로그램이 찍은 글은 출력에 없음, 기록의 끝 줄 코드 7"
mac_check "$tmp/ssh-update.conf" log-failed
grep -qF '"id":"program.update-failed:demo-server/claude"' <<< "$compact" || fail "실패한 올리기 뒤의 점검에 program.update-failed:demo-server/claude 가 없습니다: $compact"
grep -Eq '"records":\[\{"at":"[^"]+","route":"direct","kind":"program","name":"claude","from":"2\.1\.97","to":"2\.1\.98",("after":"[^"]*",)?"code":7,"result":"failed"' <<< "$compact" || fail "가장 새 기록이 길 direct, 2.1.97 → 2.1.98, 코드 7의 실패가 아닙니다: $compact"
if grep -rqF 'demo failure text' "$mac/data/reports"; then fail "보고서에 프로그램이 찍은 글(demo failure text)이 있습니다"; fi
ok "가짜 올리기가 실패한 뒤의 점검에 실패 결과가 보임: program.update-failed:demo-server/claude, 가장 새 기록은 길 direct, 코드 7의 failed, 프로그램이 찍은 글은 보고서에 없음"
# 같은 점검이 회사 서버 demo-corp(같은 컨테이너, 별칭 sysops-e2e-corp)도 읽었고, 그 구역과 결과는 회사 보고서(local.json)에 들어갑니다.
# 회사 서버에는 등록한 프로그램의 버전만 묻고 올리기의 기록은 묻지 않으므로, 기록이 있는 같은 컨테이너인데도 그 보고서에는 기록 칸도 실패 결과도 없어야 합니다.
[ -s "$local_json" ] || fail "회사 보고서(reports/local.json)가 없거나 비었습니다"
corp="$(tr -d ' \n' < "$local_json")"
grep -qF '"name":"demo-corp","state":"read"' <<< "$corp" || fail "회사 보고서에 demo-corp 의 읽은 구역이 없습니다: $corp"
grep -Eq '"name":"claude","status":"[a-z]+","problem":null,"version":"2\.1\.97"' <<< "$corp" || fail "회사 보고서의 demo-corp 구역에 claude 2.1.97 을 읽은 줄이 없습니다: $corp"
if grep -qF '"updateLog"' <<< "$corp"; then fail "회사 보고서에 기록 칸(updateLog)이 있습니다: $corp"; fi
if grep -qF 'program.update-failed' <<< "$corp"; then fail "회사 보고서에 실패 결과(program.update-failed)가 있습니다: $corp"; fi
ok "회사 서버 demo-corp 의 구역은 읽음(claude 2.1.97)인데 기록 칸과 실패 결과가 없음 (같은 컨테이너의 demo-server 에는 있음)"

# ---------- 17. 잠금 ----------
step "17. 올리기가 도는 동안의 두 번째 올리기는 잠금에 막힘"
# 첫 올리기는 ~/fq-hold 때문에 install 안에서 기다립니다. $!가 system-ops의 pid가 되도록 9단계와 같이 한 명령으로 띄웁니다.
admin ': > "$HOME/fq-hold"; rm -f "$HOME/fq-started"' || fail "가짜 서버에 ~/fq-hold 를 두지 못했습니다"
env -i "${mac_env[@]}" SYSTEM_OPS_SSH_CONFIG="$tmp/ssh-update.conf" "$mac_bin" update program claude --device demo-server > "$tmp/up1.out" 2> "$tmp/up1.err" &
check_pid=$!
for _ in $(seq 1 120); do
  kill -0 "$check_pid" 2> /dev/null || break
  admin 'test -e "$HOME/fq-started"' && break
  sleep 0.5
done
admin 'test -e "$HOME/fq-started"' || fail "첫 올리기가 install 에 닿지 않았습니다: $(cat "$tmp/up1.out" "$tmp/up1.err")"
mac_update update program claude --device demo-server
[ "$up_rc" -eq 3 ] || fail "잠금에 막힌 둘째 올리기가 종료 코드 3 이 아니라 $up_rc 로 끝났습니다"
grep -qxF 'demo-server: 다른 올리기가 돌고 있습니다' "$tmp/up.out" || fail "둘째 올리기의 줄이 다른 올리기가 돌고 있습니다가 아닙니다: $(cat "$tmp/up.out")"
ok "첫 올리기가 도는 동안의 둘째 올리기: 종료 코드 3, demo-server: 다른 올리기가 돌고 있습니다"
admin 'rm "$HOME/fq-hold"' || fail "가짜 서버의 ~/fq-hold 를 지우지 못했습니다"
rc=0
wait "$check_pid" || rc=$?
check_pid=""
sed 's/^/    /' "$tmp/up1.out" "$tmp/up1.err"
[ "$rc" -eq 0 ] || fail "첫 올리기가 종료 코드 $rc 로 끝났습니다"
grep -qxF "demo-server claude: 2.1.97 → 2.1.98 올림 ($unverified)" "$tmp/up1.out" || fail "첫 올리기의 줄이 꼬리(악성 여부 미확인)가 붙은 2.1.97 → 2.1.98 올림이 아닙니다: $(cat "$tmp/up1.out")"
ok "~/fq-hold 를 지우면 첫 올리기가 종료 코드 0, 2.1.97 → 2.1.98 올림(꼬리: 악성 여부는 확인하지 못함)"
mac_check "$tmp/ssh-update.conf" log-again
if grep -qF 'program.update-failed' <<< "$compact"; then fail "다시 올린 뒤의 점검에 실패 결과가 남았습니다: $compact"; fi
ok "다시 올린 뒤의 점검에서 실패 결과가 사라짐"

# ---------- 18. 화면 서버의 올리기 길 ----------
step "18. 화면 서버의 올리기 길: 올려도 됨이 아니면 접속 없이 올리지 않음, 올려도 됨은 올리고 기록의 길이 화면"
# 화면 서버는 위의 도우미 환경과 올리기 걸음들의 ssh 설정으로만, 빈 포트(--port 0)에 브라우저를 열지 않고 띄웁니다. SYSTEM_OPS_OFFLINE 은 주지 않습니다.
# 표준 출력과 표준 오류는 임시 파일로만 받고 찍지 않습니다. 토큰은 머리글 파일에만 적고 셸 변수와 요청 도구의 인자에 두지 않습니다.
# 실패 글에 출력을 붙일 때는 ui_shown 이 #token= 뒤를 가립니다.
ui_shown() { sed 's/#token=.*/#token=(가림)/' "$tmp/ui.out" "$tmp/ui.err"; }
# POST /api/update 를 한 번 보냅니다. 상태 코드는 ui_code, 앞의 공백을 뗀 몸은 ui_text 에 둡니다(몸은 공백 0개 이상과 JSON 값 하나).
# --max-time 은 스크립트가 끝없이 멈추지 않게 하는 윗값입니다(가장 긴 한 요청 468초보다 넉넉히). 화면 서버의 제한이 아닙니다.
ui_post() {
  ui_code="$(curl -q --silent --show-error --noproxy '*' --max-time 900 -H @"$tmp/ui.header" -H 'Content-Type: application/json' --data "$1" -o "$tmp/ui.body" -w '%{http_code}' "http://127.0.0.1:$ui_port/api/update")" || fail "화면 서버에 POST /api/update 를 보내지 못했습니다: $(ui_shown)"
  ui_text="$(sed 's/^ *//' "$tmp/ui.body")"
}
ui_body='{"device":"demo-server","kind":"program","name":"claude"}'

# 17단계가 다시 올린 가짜 Claude 를 2.1.97 로 되돌립니다(16단계와 같은 꼴. ~/fq-fail 은 두지 않습니다).
admin 'ln -sf "$HOME/.local/share/claude/versions/2.1.97" "$HOME/.local/bin/claude" && rm "$HOME/.local/share/claude/versions/2.1.98"' || fail "가짜 Claude 를 2.1.97 로 되돌리지 못했습니다"

# $!가 system-ops의 pid가 되도록 17단계와 같이 한 명령으로 띄웁니다(env는 system-ops로 바뀝니다).
env -i "${mac_env[@]}" SYSTEM_OPS_SSH_CONFIG="$tmp/ssh-update.conf" "$mac_bin" ui --no-open --port 0 > "$tmp/ui.out" 2> "$tmp/ui.err" &
ui_pid=$!
for _ in $(seq 1 100); do
  grep -q '^화면 주소: ' "$tmp/ui.out" && break
  kill -0 "$ui_pid" 2> /dev/null || break
  sleep 0.1
done
ui_port="$(sed -n 's|^화면 주소: http://127\.0\.0\.1:\([0-9][0-9]*\)/#token=[0-9a-f]\{64\}$|\1|p' "$tmp/ui.out")"
[ -n "$ui_port" ] || fail "화면 서버가 화면 주소 줄을 찍지 않았습니다: $(ui_shown)"
sed -n 's|^화면 주소: http://127\.0\.0\.1:[0-9][0-9]*/#token=\([0-9a-f]\{64\}\)$|X-System-Ops-Token: \1|p' "$tmp/ui.out" > "$tmp/ui.header"
[ "$(wc -l < "$tmp/ui.header" | tr -d ' ')" = 1 ] || fail "화면 주소 줄에서 토큰을 꺼내지 못했습니다: $(ui_shown)"

# 1) 올려도 됨이 아니면 접속하지 않고 200 의 올리지 않음입니다. 키 로그인 줄은 19단계와 같은 꼴로 요청의 앞뒤에서 셉니다.
env -i "${mac_env[@]}" "$mac_bin" item edit program claude --device demo-server --update auto > "$tmp/notify.out" 2> "$tmp/notify.err" || fail "올려도 됨을 --update auto 로 끄지 못했습니다: $(cat "$tmp/notify.out" "$tmp/notify.err")"
corp_login
before="$login_count"
ui_post "$ui_body"
corp_login
after="$login_count"
[ "$ui_code" = 200 ] || fail "올려도 됨이 아닌 항목의 요청이 200 이 아니라 $ui_code 입니다: $ui_text"
[ "$ui_text" = '{"branch":"skipped","text":"올리지 않음 (올려도 됨이 아님)"}' ] || fail "올려도 됨이 아닌 항목의 답이 올리지 않음 (올려도 됨이 아님)이 아닙니다: $ui_text"
[ "$after" -eq "$((before + 1))" ] || fail "올려도 됨이 아닌 항목을 화면 서버로 보냈는데 가짜 서버의 키 로그인 줄이 내 접속 하나보다 더 늘었습니다 ($before → $after)"
ok "화면 서버의 POST /api/update: 올려도 됨이 아니면 200 skipped, 올리지 않음 (올려도 됨이 아님), 키 로그인 줄은 내 접속 하나만 늘어남 ($before → $after)"

# 2) 다시 올려도 됨으로 켜면 같은 요청이 그 프로그램을 올립니다.
env -i "${mac_env[@]}" "$mac_bin" item edit program claude --device demo-server --update allow --yes > "$tmp/allow.out" 2> "$tmp/allow.err" || fail "다시 올려도 됨으로 켜지 못했습니다: $(cat "$tmp/allow.out" "$tmp/allow.err")"
installs_before="$(admin 'grep -cx "install 2.1.98" "$HOME/fq-claude.args"' || true)"
log_before="$(admin 'wc -l < "$HOME/.local/state/system-ops/updates.log"' | tr -d ' ')" || fail "가짜 서버의 updates.log 를 세지 못했습니다"
ui_post "$ui_body"
[ "$ui_code" = 200 ] || fail "올려도 됨인 항목의 요청이 200 이 아니라 $ui_code 입니다: $ui_text"
grep -Eq '^ *\{' "$tmp/ui.body" || fail "올린 답의 몸이 공백과 JSON 값 하나가 아닙니다: $ui_text"
[ "$ui_text" = '{"branch":"done","text":"2.1.97 → 2.1.98 올림 ('"$unverified"')"}' ] || fail "올려도 됨인 항목의 답이 꼬리(악성 여부 미확인)가 붙은 2.1.97 → 2.1.98 올림이 아닙니다: $ui_text"
installs_after="$(admin 'grep -cx "install 2.1.98" "$HOME/fq-claude.args"' || true)"
[ "$installs_after" -eq "$((installs_before + 1))" ] || fail "화면의 올리기 뒤 가짜 Claude 가 받은 install 2.1.98 이 한 번 늘지 않았습니다 ($installs_before → $installs_after)"
ok "화면 서버의 POST /api/update: 올려도 됨이면 200 done, 2.1.97 → 2.1.98 올림(꼬리: 악성 여부는 확인하지 못함), 가짜 Claude 가 install 2.1.98 을 한 번 더 받음"

# 화면 서버를 Ctrl-C 한 번(INT)으로 끝냅니다. 도는 올리기가 없으니 곧바로 0 으로 끝나야 합니다.
kill -INT "$ui_pid" || fail "화면 서버가 이미 끝나 있습니다: $(ui_shown)"
for _ in $(seq 1 100); do
  kill -0 "$ui_pid" 2> /dev/null || break
  sleep 0.1
done
if kill -0 "$ui_pid" 2> /dev/null; then fail "화면 서버가 Ctrl-C 한 번에 끝나지 않았습니다: $(ui_shown)"; fi
rc=0
wait "$ui_pid" || rc=$?
ui_pid=""
[ "$rc" -eq 0 ] || fail "화면 서버가 종료 코드 $rc 로 끝났습니다: $(ui_shown)"
grep -qF '하던 일(점검, 올리기, 폴더 고르는 창)이 끝나면 닫습니다' "$tmp/ui.err" || fail "화면 서버가 첫 Ctrl-C 의 안내를 찍지 않았습니다: $(ui_shown)"

# 3) 가짜 서버의 기록: 이 요청이 두 줄을 붙였고, 시작 줄의 길이 s(화면), 끝 줄의 코드가 0 입니다.
admin 'cat "$HOME/.local/state/system-ops/updates.log"' > "$tmp/updates.log" || fail "가짜 서버의 updates.log 를 읽지 못했습니다"
lines="$(wc -l < "$tmp/updates.log" | tr -d ' ')"
[ "$lines" -eq "$((log_before + 2))" ] || fail "화면의 올리기 뒤 updates.log 가 두 줄 늘지 않았습니다 ($log_before → $lines): $(cat "$tmp/updates.log")"
start_line="$(tail -n 2 "$tmp/updates.log" | sed -n 1p)"
end_line="$(tail -n 1 "$tmp/updates.log")"
[ "$(cut -c 1-5 <<< "$start_line")" = 'u1 s ' ] && [ "$(awk '{ print $5 }' <<< "$start_line")" = s ] || fail "화면의 올리기의 시작 줄이 길 s(화면)의 시작 줄이 아닙니다: $start_line"
[ "$(cut -c 1-5 <<< "$end_line")" = 'u1 e ' ] && [ "$(awk '{ print $5 }' <<< "$end_line")" = 0 ] || fail "화면의 올리기의 끝 줄이 코드 0 의 끝 줄이 아닙니다: $end_line"
ok "화면의 올리기가 updates.log 에 두 줄을 붙임: 시작 줄의 길 s(화면), 끝 줄 코드 0"

# 4) 그 뒤의 점검 보고서: 가장 새 기록이 길 screen 의 done 이고 실패 결과가 없습니다.
mac_check "$tmp/ssh-update.conf" ui-log
grep -Eq '"records":\[\{"at":"[^"]+","route":"screen","kind":"program","name":"claude","from":"2\.1\.97","to":"2\.1\.98","after":"2\.1\.98","result":"done"' <<< "$compact" || fail "화면의 올리기 뒤의 점검에 가장 새 기록이 길 screen, 2.1.97 → 2.1.98, done 이 아닙니다: $compact"
if grep -qF 'program.update-failed' <<< "$compact"; then fail "화면의 올리기 뒤의 점검에 실패 결과가 있습니다: $compact"; fi
ok "화면의 올리기 뒤의 점검 보고서: 가장 새 기록이 길 screen, 2.1.97 → 2.1.98, done, 실패 결과 없음"

# ---------- 19. 회사 서버 ----------
step "19. 회사 서버는 접속 기록이 없음"
# 가짜 서버의 sshd 가 남긴 키 로그인 줄을 올리기의 앞뒤로 세고, 셀 때마다 이 스크립트가 먼저 별칭 sysops-e2e-corp 로 한 번 들어갑니다.
# 앞의 접속은 그 별칭이 가짜 서버에 닿고 그 접속이 기록에 줄로 남는다는 것을 보입니다. 그래서 system-ops 가 그 별칭으로 들어갔다면 줄이 남았을 것입니다.
# 뒤의 접속은 그 줄이 보일 때까지 기다리므로, 그 앞의 줄(system-ops 가 남겼을 줄도)이 모두 기록에 들어온 뒤에 셉니다.
# 그래서 뒤의 수는 앞의 수보다 이 스크립트의 접속 하나만큼만 커야 합니다.
corp_login
before="$login_count"
mac_update update program claude --device demo-corp
corp_login
after="$login_count"
[ "$up_rc" -eq 4 ] || fail "회사 서버의 올리기가 종료 코드 4 가 아니라 $up_rc 로 끝났습니다"
grep -qxF 'demo-corp claude: 올리지 않음 (회사 서버)' "$tmp/up.out" || fail "회사 서버의 줄이 올리지 않음 (회사 서버)가 아닙니다: $(cat "$tmp/up.out")"
[ "$after" -eq "$((before + 1))" ] || fail "회사 서버에 올리기를 시켰는데 가짜 서버의 키 로그인 줄이 내 접속 하나보다 더 늘었습니다 ($before → $after)"
ok "회사 서버 demo-corp: 종료 코드 4, 올리지 않음 (회사 서버), 별칭 sysops-e2e-corp 로는 들어가지는데 올리기 앞뒤의 키 로그인 줄은 내 접속 하나만 늘어남 ($before → $after)"

# ---------- 20. 회사 서버와 같은 ssh 별칭 ----------
step "20. 회사 서버와 ssh 별칭이 같은 개인 서버에는 떠 있는 것을 묻지 않음"
# 여기까지 개인 서버 demo-server(별칭 sysops-e2e)에는 점검마다 떠 있는 것을 물었고, 마지막 점검의 보고서에도 그 칸(deploy)이 있습니다.
read_personal
grep -qF '"name":"demo-server","state":"read"' <<< "$compact" || fail "별칭을 바꾸기 전의 demo-server 구역이 읽음이 아닙니다: $compact"
grep -qF '"deploy":{"state":"' <<< "$compact" || fail "별칭을 바꾸기 전의 개인 보고서에 떠 있는 것의 칸(deploy)이 없습니다: $compact"
# 그 개인 서버의 ssh 별칭을 회사 서버 demo-corp 의 것(sysops-e2e-corp)과 글자 그대로 같게 고칩니다. 그 별칭도 가짜 docker 와 저장소를 둔 같은 컨테이너에 닿습니다.
# 그 별칭으로 가는 접속은 회사 서버에 닿는 것으로 치므로 점검은 등록한 프로그램의 버전만 묻습니다. 떠 있는 것을 물었다면 칸이 다시 생겼을 것입니다.
# 지난 칸과 지난 결과도 이어받지 않고, 올리기의 기록도 묻지 않아 기록 칸이 없어야 합니다.
sed 's/^ssh = "sysops-e2e"$/ssh = "sysops-e2e-corp"/' "$mac/config/config.toml" > "$tmp/config.toml.new"
mv "$tmp/config.toml.new" "$mac/config/config.toml"
[ "$(grep -cx 'ssh = "sysops-e2e-corp"' "$mac/config/config.toml" || true)" = 2 ] || fail "설정에서 demo-server 의 ssh 별칭을 sysops-e2e-corp 로 바꾸지 못했습니다: $(cat "$mac/config/config.toml")"
mac_check "$tmp/ssh-update.conf" twin
grep -qF '"name":"demo-server","state":"read"' <<< "$compact" || fail "회사 서버와 같은 ssh 별칭으로 바꾼 demo-server 구역이 읽음이 아닙니다: $compact"
grep -Eq '"name":"claude","status":"[a-z-]+","problem":null,"version":"2\.1\.98"' <<< "$compact" || fail "회사 서버와 같은 ssh 별칭으로 바꾼 demo-server 구역에 claude 2.1.98 을 읽은 줄이 없습니다: $compact"
if grep -qF '"deploy":{' <<< "$compact"; then fail "회사 서버와 ssh 별칭이 같은 개인 서버의 보고서에 떠 있는 것의 칸(deploy)이 있습니다: $compact"; fi
if grep -qF '"id":"deploy.' <<< "$compact"; then fail "회사 서버와 ssh 별칭이 같은 개인 서버의 보고서에 떠 있는 것의 결과(deploy.)가 있습니다: $compact"; fi
if grep -qF '"updateLog"' <<< "$compact"; then fail "회사 서버와 ssh 별칭이 같은 개인 서버의 보고서에 기록 칸(updateLog)이 있습니다: $compact"; fi
ok "회사 서버와 ssh 별칭이 같은 개인 서버 demo-server: 구역은 읽음(claude 2.1.98)인데 떠 있는 것의 칸과 결과, 기록 칸이 없음 (별칭을 바꾸기 전에는 떠 있는 것의 칸이 있었음)"

# ---------- 21. 에이전트 줄 ----------
step "21. 에이전트 줄: 깨움 → 목록 → 올리기 → 알렸음 → 다시 깨움"
# 시험은 기계의 값과 패닉을 디버그 빌드에서만 읽는 환경 변수(SYSTEM_OPS_TEST_MACHINE, SYSTEM_OPS_TEST_PANIC)로 넘깁니다. 릴리스 실행 파일에는 그 이름이 없어야 합니다.
# 먼저 찾는 방법이 이름을 보는지 봅니다. SYSTEM_OPS_DATA_DIR 은 도우미 환경이 주고 릴리스 실행 파일이 읽는 변수라 그 이름이 있어야 합니다. 같은 꼴의 grep 이 그것을 하나도 세지 못하면 아래의 0 은 그 이름들이 없다는 뜻이 되지 못합니다.
known_names="$(LC_ALL=C grep -c 'SYSTEM_OPS_DATA_DIR' "$mac_bin" || true)"
[ "$known_names" -ge 1 ] || fail "릴리스 실행 파일에서 SYSTEM_OPS_DATA_DIR 이름을 찾지 못했습니다 (찾는 방법이 이름을 보지 못합니다)"
test_names="$(LC_ALL=C grep -c 'SYSTEM_OPS_TEST_' "$mac_bin" || true)"
[ "$test_names" = 0 ] || fail "릴리스 실행 파일에 SYSTEM_OPS_TEST_ 로 시작하는 이름이 있습니다 ($test_names)"
ok "릴리스 실행 파일에 SYSTEM_OPS_TEST_ 로 시작하는 이름이 없음"

# 준비(확인 없음) 1: 20단계가 바꾼 demo-server 의 ssh 별칭을 sysops-e2e 로 되돌립니다. 회사 서버 demo-corp 의 sysops-e2e-corp 는 그대로입니다.
mac_update device edit demo-server --ssh sysops-e2e
[ "$up_rc" -eq 0 ] || fail "demo-server 의 ssh 별칭을 sysops-e2e 로 되돌리지 못했습니다"
# 준비 2: 18단계가 올린 가짜 Claude 를 2.1.97 로 되돌립니다(16단계와 같은 꼴. ~/fq-fail 은 두지 않습니다).
admin 'ln -sf "$HOME/.local/share/claude/versions/2.1.97" "$HOME/.local/bin/claude" && rm "$HOME/.local/share/claude/versions/2.1.98"' || fail "가짜 Claude 를 2.1.97 로 되돌리지 못했습니다"
# 가짜 서버의 올리기 기록도 지웁니다. 버전만 되돌리면 2.1.98 을 올렸다는 18단계의 기록과 읽은 버전 2.1.97 이 어긋나 실패한 시도로 읽히고, agent wake 는 같은 버전으로 다시 깨우지 않습니다.
# 기록 파일이 없으면 기록 없음으로 읽힙니다. 이 뒤에는 이 파일의 줄을 세거나 앞의 기록에 기대는 걸음이 없고, 아래의 update --allowed 가 파일을 새로 만듭니다.
admin 'rm "$HOME/.local/state/system-ops/updates.log"' || fail "가짜 서버의 updates.log 를 지우지 못했습니다"

# 이 장비 demo-mac 을 등록하며 표시를 이 맥에 묶습니다. 릴리스 실행 파일이라 이 맥의 고유 값을 절대 경로의 프로그램으로 읽습니다.
# 고유 값은 어디에도 적히지 않고, 해시만 임시 설정 폴더의 this-device.bound 에 남았다가 정리(trap)가 임시 폴더와 함께 지웁니다.
mac_update device add demo-mac --kind pc --scope personal --this
[ "$up_rc" -eq 0 ] || fail "device add demo-mac --this 가 종료 코드 $up_rc 로 끝났습니다"
grep -qF '이 장비 표시를 이 기계에 묶었습니다' "$tmp/up.err" || fail "device add --this 가 표시를 묶었다는 줄을 찍지 않았습니다(이 맥의 고유 값을 읽지 못했을 수 있습니다): $(cat "$tmp/up.out" "$tmp/up.err")"
bound="$mac/config/this-device.bound"
[ -f "$bound" ] || fail "묶은 뒤에 설정 폴더에 this-device.bound 가 없습니다"
mode="$(stat -f %Lp "$bound" 2> /dev/null || stat -c %a "$bound")"
[ "$mode" = 600 ] || fail "this-device.bound 의 권한이 600 이 아닙니다 ($mode)"
[ "$(grep -c '' "$bound")" = 1 ] && grep -Eqx 'machine [0-9a-f]{64}' "$bound" || fail "this-device.bound 가 machine <16진 64자> 한 줄이 아닙니다"
ok "device add --this가 표시를 이 기계에 묶음"
# 묶을 때 올려도 됨이 모두 꺼지므로 그 뒤에 다시 켭니다.
mac_update item edit program claude --device demo-server --update allow --yes
[ "$up_rc" -eq 0 ] || fail "묶은 뒤 다시 올려도 됨으로 켜지 못했습니다"

# 상태 파일(agent.json)이 없으니 첫 깨움은 주간 요약입니다. 올려도 됨인 demo-server 의 claude 는 5일 된 2.1.98 이 올릴 것입니다.
mac_update agent wake
[ "$up_rc" -eq 0 ] || fail "agent wake 가 깨움(0)이 아니라 종료 코드 $up_rc 로 끝났습니다"
[ "$(grep -c '' "$tmp/up.out")" = 1 ] && grep -Eqx '깨움: 올릴 것 1, 새 알림 [0-9]+, 주간 요약' "$tmp/up.out" || fail "agent wake 의 표준 출력이 깨움: 올릴 것 1, 새 알림 N, 주간 요약 한 줄이 아닙니다 / 지금 목록: $(env -i "${mac_env[@]}" "$mac_bin" agent list --json 2>&1 || true)"
[ ! -s "$tmp/up.err" ] || fail "깨운 agent wake 가 표준 오류에 찍었습니다"
ok "agent wake가 깨움(0)"

mac_update agent list --json
[ "$up_rc" -eq 0 ] || fail "agent list --json 이 종료 코드 $up_rc 로 끝났습니다"
[ "$(grep -c '' "$tmp/up.out")" = 1 ] || fail "agent list --json 이 한 줄이 아닙니다"
grep -qF '"upgrades":[{"device":"demo-server","item":"claude","from":"2.1.97","to":"2.1.98"}]' "$tmp/up.out" || fail "agent list --json 의 upgrades 가 demo-server claude 2.1.97 → 2.1.98 하나가 아닙니다"
cp "$tmp/up.out" "$tmp/list.json"
# 맞는 까닭으로 깨웠는지 봅니다. 무늬는 demo-server 의 claude 줄 하나 안에서만 봅니다(줄의 끝인 짝 없는 }를 넘지 않습니다).
ready='"device":"demo-server","item":"claude",([^{}]|\{[^{}]*\})*"hands":"install",([^{}]|\{[^{}]*\})*"settled":\{"version":"2\.1\.98"[^{}]*\},([^{}]|\{[^{}]*\})*"last":null'
grep -Eq "$ready" "$tmp/list.json" || fail "demo-server claude의 줄이 깔 수 있음, 3일이 지난 2.1.98, 지난 시도 없음이 아닙니다: $(cat "$tmp/list.json")"
ok "agent list --json에 올릴 것"
# 깨운 점검도 취약점을 묻지 못했으므로 목록에 조회 실패의 알림(kind lookup, word osv)이 있습니다. 아는 취약점이 없으니 vuln 알림은 없습니다.
osv_notice='"kind":"lookup"[^}]*"word":"osv"'
grep -Eq "$osv_notice" "$tmp/list.json" || fail "agent list --json 에 취약점 조회 실패(lookup, osv)의 알림이 없습니다: $(cat "$tmp/list.json")"
if grep -qF '"kind":"vuln"' "$tmp/list.json"; then fail "아는 취약점이 없는데 agent list --json 에 vuln 알림이 있습니다: $(cat "$tmp/list.json")"; fi
ok "agent list --json에 취약점 조회 실패(lookup, osv)의 알림이 있고 vuln 알림은 없음"

mac_update update --allowed
[ "$up_rc" -eq 0 ] || fail "update --allowed 가 종료 코드 $up_rc 로 끝났습니다"
grep -qxF "demo-server claude: 2.1.97 → 2.1.98 올림 ($unverified)" "$tmp/up.out" || fail "update --allowed 의 줄이 꼬리(악성 여부 미확인)가 붙은 2.1.97 → 2.1.98 올림이 아닙니다"
# 보내기 전에 쓴 시도의 기록은 올림으로 끝나 지워집니다(파일은 남습니다). 파일은 14단계의 update --allowed 때부터 있으므로, 이 걸음이 기록을 썼는지는 아래의 claude 줄이 남지 않았다는 확인으로만 봅니다.
[ -f "$mac/data/allowed-attempts.json" ] || fail "update --allowed 뒤에 시도의 기록 파일(allowed-attempts.json)이 없습니다"
if grep -qF '"claude"' "$mac/data/allowed-attempts.json"; then fail "올린 뒤에도 시도의 기록에 claude 가 남았습니다"; fi
ok "update --allowed가 올림(꼬리: 악성 여부는 확인하지 못함)"

mac_update agent told
[ "$up_rc" -eq 0 ] || fail "agent told 가 종료 코드 $up_rc 로 끝났습니다"
grep -Eqx '알렸음으로 표시했습니다: [0-9]+개, 주간 요약' "$tmp/up.out" || fail "agent told 의 줄이 알렸음으로 표시했습니다: N개, 주간 요약이 아닙니다"
ok "agent told가 표시함"

# 다시 깨우면 할 일이 없습니다. 올린 뒤의 2.1.99 는 하루 된 버전이라 고르지 않고(올릴 버전 없음), 첫 목록의 알림은 agent told 가 모두 표시했고 주간의 때도 적혔습니다.
mac_update agent wake
[ "$up_rc" -eq 10 ] || fail "다시 돌린 agent wake 가 건너뜀(10)이 아니라 종료 코드 $up_rc 로 끝났습니다. 첫 목록: $(cat "$tmp/list.json") / 지금 목록: $(env -i "${mac_env[@]}" "$mac_bin" agent list 2>&1 || true)"
[ "$(grep -c '' "$tmp/up.out")" = 1 ] && grep -qxF '건너뜀: 할 일이 없습니다' "$tmp/up.out" || fail "다시 돌린 agent wake 의 표준 출력이 건너뜀: 할 일이 없습니다 한 줄이 아닙니다"
[ ! -s "$tmp/up.err" ] || fail "다시 돌린 agent wake 가 표준 오류에 찍었습니다"
ok "다시 agent wake는 건너뜀(10)"

# ---------- 22~24단계의 준비 (확인 없음) ----------
# 가짜 서버에 맨몸 저장소 demo-copy.git 을 둡니다(기본 가지 main, requirements.txt 한 줄을 담은 커밋 하나).
# 11단계처럼 ssh로 들어가는 계정이 진짜 git으로 만듭니다. 커밋은 작업 저장소 demo-copy-work 에서 짓고 맨몸 저장소로 넘깁니다.
admin 'sh -s' << 'FAKE'
set -eu
git -c init.defaultBranch=main init -q "$HOME/demo-copy-work"
printf '%s\n' 'demo-one==1.0.0' > "$HOME/demo-copy-work/requirements.txt"
git -C "$HOME/demo-copy-work" add requirements.txt
git -C "$HOME/demo-copy-work" -c user.name=demo -c user.email=demo@example.com commit -q -m demo-one
git clone -q --bare "$HOME/demo-copy-work" "$HOME/demo-copy.git"
FAKE
# 이 프로젝트만 읽는 열쇠(기본 이름이 아닌 demo-copy-read)를 임시 홈의 .ssh 에 만들어 공개 열쇠를 그 계정의 authorized_keys 에 더하고,
# 3단계가 받은 호스트 열쇠를 임시 홈의 .ssh/known_hosts 로 베낍니다. 받아 오는 ssh 는 설정을 읽지 않고(-F /dev/null) 이 둘만 받습니다.
# ssh 에 주는 두 경로는 영문자·숫자·. _ - / 뿐이어야 합니다(아니면 odd-path). 임시 폴더가 그런 자리가 아니면 여기서 알립니다.
case "$mac/home" in
  *[!A-Za-z0-9._/-]*) fail "임시 홈의 경로에 영문자·숫자·. _ - / 밖의 글자가 있어 ssh 주소의 복사본을 받을 수 없습니다 (TMPDIR 을 바꿔 다시 돌립니다): $mac/home" ;;
esac
# 임시 홈의 .ssh 폴더입니다. 그 아래의 파일은 이 변수로 적습니다(경로를 한 글자열로 이어 적으면 저장소의 커밋 훅이 홈 경로의 꼴로 보고 막습니다).
copy_ssh="$mac/home/.ssh"
mkdir -p "$copy_ssh"
chmod 700 "$copy_ssh"
ssh-keygen -q -t ed25519 -N "" -C system-ops-e2e-copy -f "$copy_ssh/demo-copy-read"
admin 'cat >> "$HOME/.ssh/authorized_keys"' < "$copy_ssh/demo-copy-read.pub" || fail "공개 열쇠를 가짜 서버의 authorized_keys 에 더하지 못했습니다"
cp "$tmp/known_hosts" "$copy_ssh/known_hosts"

# 포트를 적어야 해서 scp 꼴이 아닌 ssh:// 꼴입니다. 주소의 주인은 경로의 첫 마디(home)라 개인 계정 목록에 먼저 더합니다(identity add → project add → project sync → check 의 차례).
copy_url="ssh://$fake_user@127.0.0.1:$port$fake_home/demo-copy.git"
mac_update identity add home
[ "$up_rc" -eq 0 ] || fail "identity add home 이 종료 코드 $up_rc 로 끝났습니다"
# --key 의 값은 작은따옴표 안에 둡니다. 셸이 ~ 를 풀지 않아 설정에 받은 글 그대로 적히고, 받아 올 때 system-ops 가 제 홈(임시 홈)으로 풉니다.
mac_update project add --remote "$copy_url" --name demo-copy --scope personal --key '~/.ssh/demo-copy-read'
[ "$up_rc" -eq 0 ] || fail "project add --remote --key 가 종료 코드 $up_rc 로 끝났습니다"
grep -qF '~/.ssh/demo-copy-read' "$mac/config/config.toml" || fail "설정의 key 가 받은 글(~/.ssh/demo-copy-read) 그대로가 아닙니다"

# 가짜 서버의 demo-copy.git 의 main 커밋의 앞 7자입니다. project sync 가 찍는 짧은 커밋과 글자 그대로 견줍니다.
copy_remote_short() { admin 'git -C "$HOME/demo-copy.git" rev-parse refs/heads/main' | cut -c 1-7; }
# project sync 를 돌려 종료 코드 0, 표준 출력이 "demo-copy: $1 (main $2)" 한 줄, 빈 표준 오류(진짜 git 과 ssh 가 찍은 글이 새지 않음)인지 봅니다.
copy_sync_ok() {
  mac_update project sync
  [ "$up_rc" -eq 0 ] || fail "project sync 가 종료 코드 $up_rc 로 끝났습니다"
  [ "$(grep -c '' "$tmp/up.out")" = 1 ] && grep -qxF "demo-copy: $1 (main $2)" "$tmp/up.out" || fail "project sync 의 표준 출력이 demo-copy: $1 (main $2) 한 줄이 아닙니다"
  [ ! -s "$tmp/up.err" ] || fail "받아 온 project sync 가 표준 오류에 찍었습니다"
}
# 상태 파일을 공백·줄바꿈을 뺀 copy_status 에 읽습니다. 줄은 demo-copy 하나여야 합니다.
read_copy_status() {
  [ -f "$mac/data/copy-status.json" ] || fail "데이터 폴더에 copy-status.json 이 없습니다"
  copy_status="$(tr -d ' \n' < "$mac/data/copy-status.json")"
  [ "$(grep -o '"name":"[^"]*"' <<< "$copy_status")" = '"name":"demo-copy"' ] || fail "상태 파일의 줄이 demo-copy 하나가 아닙니다: $copy_status"
}
# 개인 보고서의 프로젝트 줄이 demo-copy 하나이고, 그 줄이 복사본의 기준 가지로 점검한 줄(remoteBase, skipped null)이며
# lock 파일(requirements.txt)의 패키지가 $1개인지 봅니다. 보고서는 패키지의 이름을 싣지 않고 수만 싣습니다.
copy_row_ok() {
  local rows
  rows="$(grep -Eo '"projects":\[.*\],"devices":\[' <<< "$compact" || true)"
  [ "$(grep -o '"skipped":' <<< "$rows" | wc -l | tr -d ' ')" = 1 ] || fail "개인 보고서의 프로젝트 줄이 하나가 아닙니다: $rows"
  grep -Eq '^"projects":\[\{"scope":"personal","name":"demo-copy",.*"lockfiles":\["requirements\.txt"\].*"from":"remoteBase".*"packages":\{"total":'"$1"',"private":0\}.*"skipped":null\}\],"devices":\[$' <<< "$rows" || fail "demo-copy 줄이 복사본으로 점검한 줄(requirements.txt, 패키지 $1개, skipped null)이 아닙니다: $rows"
}

# ---------- 22. 받아 와 점검 ----------
step "22. 깨끗한 복사본을 받아 와 점검한다"
short1="$(copy_remote_short)" || fail "가짜 서버의 demo-copy.git 에서 main 의 커밋을 읽지 못했습니다"
grep -Eqx '[0-9a-f]{7}' <<< "$short1" || fail "가짜 서버의 main 커밋이 16진 7자가 아닙니다: $short1"
copy_sync_ok '받아 옴' "$short1"
cmp -s "$tmp/known_hosts" "$copy_ssh/known_hosts" || fail "받아 온 뒤 임시 홈의 known_hosts 가 3단계가 받은 것과 다릅니다"
ok "project sync: 종료 코드 0, demo-copy: 받아 옴 (main $short1), 표준 오류 없음, 임시 홈의 known_hosts 그대로"
# 복사본은 copies 아래 32자 16진 이름의 폴더 하나이고, 풀어 둔 파일 없이 .git 뿐입니다.
copy_names="$(ls -A "$mac/data/copies")" || fail "데이터 폴더에 copies 가 없습니다"
[ "$(grep -c '' <<< "$copy_names")" = 1 ] && grep -Eqx '[0-9a-f]{32}' <<< "$copy_names" || fail "copies 아래가 32자 16진 이름 하나가 아닙니다: $copy_names"
copy_dir="$mac/data/copies/$copy_names"
[ -d "$copy_dir" ] && [ ! -L "$copy_dir" ] || fail "복사본의 자리가 진짜 폴더가 아닙니다"
[ "$(ls -A "$copy_dir")" = .git ] || fail "복사본 폴더에 .git 밖의 것이 있습니다: $(ls -A "$copy_dir")"
ok "copies 아래 폴더 하나(32자 16진 이름)에 .git 뿐"
read_copy_status
grep -qF "\"url\":\"$copy_url\"" <<< "$copy_status" || fail "상태 파일의 줄에 받아 온 주소(url)가 없습니다: $copy_status"
grep -Eq '"okAt":"[^"]+"' <<< "$copy_status" || fail "상태 파일의 줄에 마지막으로 된 때(okAt)가 없습니다: $copy_status"
if grep -qF '"reason"' <<< "$copy_status"; then fail "받아 온 뒤의 상태 파일에 reason 이 있습니다: $copy_status"; fi
ok "copy-status.json 의 demo-copy 줄에 url 과 okAt 이 있고 reason 이 없음"
mac_check "$tmp/ssh-update.conf" copy1
copy_row_ok 1
if grep -qE '"id":"project\.(copy-missing|sync-failed):' <<< "$compact"; then fail "받아 온 복사본에 copy-missing 이나 sync-failed 결과가 있습니다: $compact"; fi
ok "점검: demo-copy 는 점검하지 못한 줄이 아니고 복사본의 기준 가지에서 requirements.txt 의 패키지 1개를 읽음"

# ---------- 23. 원격에 커밋을 더함 ----------
step "23. 원격에 커밋을 더한 뒤 다시 맞추면 결과가 바뀐다"
admin 'sh -s' << 'FAKE'
set -eu
printf '%s\n' 'demo-two==2.0.0' >> "$HOME/demo-copy-work/requirements.txt"
git -C "$HOME/demo-copy-work" -c user.name=demo -c user.email=demo@example.com commit -q -a -m demo-two
git -C "$HOME/demo-copy-work" push -q "$HOME/demo-copy.git" main
FAKE
short2="$(copy_remote_short)" || fail "가짜 서버의 demo-copy.git 에서 main 의 커밋을 읽지 못했습니다"
grep -Eqx '[0-9a-f]{7}' <<< "$short2" && [ "$short2" != "$short1" ] || fail "가짜 서버의 main 이 새 커밋으로 옮겨지지 않았습니다 ($short1 → $short2)"
copy_sync_ok '받아 옴' "$short2"
ok "원격에 커밋을 더한 뒤 project sync: demo-copy: 받아 옴 (main $short2), 짧은 커밋이 $short1 에서 바뀜"
copy_sync_ok '바뀐 것 없음' "$short2"
ok "다시 돌린 project sync: demo-copy: 바뀐 것 없음 (main $short2)"
# 24단계가 견줄 값입니다. 받아 오기가 될 때마다 okAt 이 새로 적히므로 마지막으로 된 맞추기 뒤에 읽어 둡니다.
read_copy_status
ok_at="$(grep -Eo '"okAt":"[^"]+"' <<< "$copy_status")" || fail "상태 파일의 줄에 okAt 이 없습니다: $copy_status"
mac_check "$tmp/ssh-update.conf" copy2
copy_row_ok 2
ok "다시 점검: demo-copy 의 패키지가 2개 (원격에 더한 demo-two 가 보임)"

# ---------- 24. 열쇠를 뺌 ----------
step "24. 열쇠를 빼면 받아 오지 못한다"
# 상태 파일의 때는 초까지입니다. 받아 오지 못한 맞추기가 okAt 을 고쳐 썼다면 값이 달라지게 1초를 둡니다.
sleep 1
mac_update project edit demo-copy --no-key
[ "$up_rc" -eq 0 ] || fail "project edit demo-copy --no-key 가 종료 코드 $up_rc 로 끝났습니다"
if grep -qF 'demo-copy-read' "$mac/config/config.toml"; then fail "--no-key 뒤에도 설정에 key 가 남았습니다"; fi
mac_update project sync
[ "$up_rc" -eq 3 ] || fail "열쇠를 뺀 project sync 가 3 이 아니라 종료 코드 $up_rc 로 끝났습니다"
[ "$(grep -c '' "$tmp/up.out")" = 1 ] && grep -qxF 'demo-copy: 받아 오지 못함 (열쇠 파일이 없음)' "$tmp/up.out" || fail "열쇠를 뺀 project sync 의 표준 출력이 demo-copy: 받아 오지 못함 (열쇠 파일이 없음) 한 줄이 아닙니다"
ok "열쇠를 뺀 project sync: 종료 코드 3, demo-copy: 받아 오지 못함 (열쇠 파일이 없음)"
read_copy_status
grep -qF '"reason":"no-key"' <<< "$copy_status" || fail "상태 파일의 reason 이 no-key 가 아닙니다: $copy_status"
grep -qF "\"url\":\"$copy_url\"" <<< "$copy_status" && grep -qF -- "$ok_at" <<< "$copy_status" || fail "받아 오지 못한 맞추기가 상태 파일의 url 이나 okAt 을 바꿨습니다 (앞의 값 $ok_at): $copy_status"
ok "상태 파일의 reason 이 no-key, url 과 okAt 은 그대로"
mac_check "$tmp/ssh-update.conf" copy3
copy_row_ok 2
grep -Eq '"id":"project\.sync-failed:demo-copy",[^}]*"evidence":\["열쇠 파일이 없음"\]' <<< "$raw" || fail "project.sync-failed:demo-copy (근거 열쇠 파일이 없음) 결과가 없습니다: $raw"
if grep -qF '"id":"project.copy-missing:' <<< "$compact"; then fail "받아 둔 복사본이 있는데 copy-missing 결과가 있습니다: $compact"; fi
ok "점검: project.sync-failed:demo-copy (근거 열쇠 파일이 없음), demo-copy 는 여전히 복사본으로 점검됨(패키지 2개)"

# ---------- 25. GitHub 토큰 ----------
step "25. 다른 주소의 github_api에는 GitHub 토큰이 나가지 않는다"
# 데이터 폴더와 남긴 출력에 $1 이 없는지 봅니다. grep 의 1(찾지 못함)만 통과이고 2(읽지 못한 파일이 있음)는 실패입니다. 찾으면 파일 이름만 알립니다.
left_nowhere() {
  local rc=0 hits
  hits="$(grep -rlF -e "$1" -- "$mac/data" "$tmp"/*.out "$tmp"/*.err "$tmp/ui.body" "$tmp/up.all")" || rc=$?
  [ "$rc" -eq 1 ] || fail "$2 (grep 종료 코드 $rc): $hits"
}
asked="$(grep -c '^authorization ' "$tmp/dates/requests.log" || true)"
[ "${asked:-0}" -ge 1 ] || fail "토큰 파일을 둔 뒤 가짜 조회가 요청을 하나도 받지 않았습니다"
ok "토큰 파일을 둔 뒤 가짜 조회가 맥 실행 파일의 요청을 받음 (${asked}번)"

# 토큰 파일이 쓸 만한데 싣지 않은 것인지 봅니다. 쓸 만한 토큰을 한 번도 싣지 않았으면 github-token 이라는 출처는 어디에도 나오지 않습니다.
left_nowhere 'github-token' "토큰을 싣지 않아야 하는데 출처 github-token 이 남았습니다"
# 맥 실행 파일이 이 파일을 정말 읽는지는 권한을 넓혀 봅니다. 읽지 않는다면 아래의 경고가 나오지 않고, 머리가 없다는 확인은 아무것도 말하지 못합니다.
chmod 644 "$mac/config/github-token"
mac_check "$tmp/ssh-update.conf" token-wide
chmod 600 "$mac/config/github-token"
grep -qF '경고: 공개 정보 조회 실패 (github-token): 토큰 파일을 쓰지 않음 (권한이 넓음)' "$tmp/token-wide.err" || fail "권한을 넓힌 토큰 파일에 경고가 없습니다 (맥 실행 파일이 토큰 파일을 읽지 않습니다)"
if grep -qxF 'authorization yes' "$tmp/dates/requests.log"; then fail "가짜 조회가 Authorization 머리를 받았습니다"; fi
ok "맥 실행 파일이 토큰 파일을 읽는데도 가짜 조회는 Authorization 머리를 한 번도 받지 않음"

# 찾는 글자가 토큰 파일에 있는지 먼저 봅니다. 없으면 아래의 "없음"이 뜻을 잃습니다.
grep -qxF -- "$github_token" "$mac/config/github-token" || fail "설정 폴더의 토큰 파일이 처음에 둔 것과 다릅니다"
left_nowhere "$github_token" "GitHub 토큰의 글자가 남았습니다"
ok "데이터 폴더와 남긴 출력에 GitHub 토큰의 글자가 없음"

# ---------- 26·27단계의 준비 (확인 없음) ----------
# 여기부터 설정의 osv 도 가짜 조회입니다. 앞의 걸음들은 osv 가 닫힌 포트인 것에 기대므로(14·21단계의 조회 실패, 올린 줄의 꼬리) 두 걸음과 28·29·30단계를 끝에 둡니다. kev 는 닫힌 채입니다.
# 번호와 권고는 모두 지어낸 것입니다. 상세의 칸은 src/lookup/osv.rs 시험의 demo_detail 이 짓는 꼴입니다.
sed "s|^osv = .*|osv = \"http://127.0.0.1:$dates_port\"|" "$mac/config/config.toml" > "$tmp/config.toml.new"
mv "$tmp/config.toml.new" "$mac/config/config.toml"
grep -qxF "osv = \"http://127.0.0.1:$dates_port\"" "$mac/config/config.toml" || fail "설정의 osv 를 가짜 조회로 바꾸지 못했습니다"
mkdir -p "$tmp/dates/osv"
# 가짜 조회가 버전 $1 에 권고 $2 하나가 닿는다고 답하게 합니다. 꾸러미의 이름은 보지 않으므로 claude 에도 28단계의 꾸러미에도 씁니다.
osv_says() {
  printf '{"vulns":[{"id":"%s","modified":"2026-12-01T00:00:00Z"}]}\n' "$2" > "$tmp/dates/osv/$1.json"
}
# 21단계가 올린 가짜 Claude 를 2.1.97 로 되돌립니다(16단계와 같은 꼴. ~/fq-fail 은 두지 않습니다).
admin 'ln -sf "$HOME/.local/share/claude/versions/2.1.97" "$HOME/.local/bin/claude" && rm "$HOME/.local/share/claude/versions/2.1.98"' || fail "가짜 Claude 를 2.1.97 로 되돌리지 못했습니다"

# ---------- 26. 악성으로 알려진 버전 ----------
step "26. 올릴 버전이 악성으로 알려졌으면 깔리지 않는다"
osv_says 2.1.98 MAL-2099-0001
cat > "$tmp/dates/osv/v-MAL-2099-0001.json" << 'ADVISORY'
{"id":"MAL-2099-0001","modified":"2026-12-01T00:00:00Z","affected":[{"package":{"ecosystem":"npm","name":"@anthropic-ai/claude-code"},"ranges":[{"type":"SEMVER","events":[{"introduced":"0"}]}]}]}
ADVISORY
installs_before="$(admin 'grep -cx "install 2.1.98" "$HOME/fq-claude.args"' || true)"
mac_update update program claude --device demo-server
[ "$up_rc" -eq 4 ] || fail "올릴 버전이 악성인 올리기가 종료 코드 4 가 아니라 $up_rc 로 끝났습니다"
grep -qxF 'demo-server claude: 올리지 않음 (올릴 버전이 악성으로 알려짐)' "$tmp/up.out" || fail "올릴 버전이 악성인 줄이 올리지 않음 (올릴 버전이 악성으로 알려짐)이 아닙니다: $(cat "$tmp/up.out")"
installs_after="$(admin 'grep -cx "install 2.1.98" "$HOME/fq-claude.args"' || true)"
# 앞의 걸음들이 2.1.98 을 깔았으므로 0 이면 기록을 읽지 못한 것이고, 그때의 "같음"은 뜻이 없습니다.
[ "${installs_before:-0}" -ge 1 ] || fail "가짜 Claude 의 인자 기록에서 앞의 걸음들이 남긴 install 2.1.98 을 세지 못했습니다"
[ "$installs_after" = "$installs_before" ] || fail "악성으로 알려진 2.1.98 의 install 을 가짜 Claude 가 받았습니다 ($installs_before → $installs_after)"
ok "가짜 조회가 2.1.98 을 악성이라고 답함: 종료 코드 4, 올리지 않음 (올릴 버전이 악성으로 알려짐), 가짜 Claude 가 install 2.1.98 을 더 받지 않음"

# ---------- 27. 기본값이 아닌 조회 주소 ----------
step "27. 주소가 기본값이 아니면 급한 취약점이 있어도 예외는 열리지 않는다"
# 26단계에서 아무것도 깔리지 않아 가짜 Claude 는 2.1.97 그대로입니다. 깔린 2.1.97 에도 올릴 2.1.98 에도 높음의 권고가 닿고, 고친 버전 2.1.99 는 하루 된 버전입니다.
# 주소 검사가 깨지면 깔린 2.1.97 도 묻습니다(아래의 물은 버전이 2.1.98 하나라는 확인이 그것을 봅니다). 가짜 조회는 기본 주소가 아니므로 평소 버전의 악성 여부만 묻고 평소대로 올려야 합니다.
rm "$tmp/dates/osv-asked.log" "$tmp/dates/osv/v-MAL-2099-0001.json" || fail "26단계의 물음 기록과 악성 자료를 치우지 못했습니다"
osv_says 2.1.97 GHSA-demo-0001
osv_says 2.1.98 GHSA-demo-0001
cat > "$tmp/dates/osv/v-GHSA-demo-0001.json" << 'ADVISORY'
{"id":"GHSA-demo-0001","modified":"2026-12-01T00:00:00Z","database_specific":{"severity":"HIGH"},"affected":[{"package":{"ecosystem":"npm","name":"@anthropic-ai/claude-code"},"ranges":[{"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"2.1.99"}]}]}]}
ADVISORY
mac_update update program claude --device demo-server
[ "$up_rc" -eq 0 ] || fail "주소가 기본값이 아닌 올리기가 종료 코드 $up_rc 로 끝났습니다"
grep -qxF 'demo-server claude: 2.1.97 → 2.1.98 올림' "$tmp/up.out" || fail "주소가 기본값이 아닌 올리기의 줄이 꼬리 없는 2.1.97 → 2.1.98 올림이 아닙니다: $(cat "$tmp/up.out")"
ok "가짜 조회가 급한 취약점을 답해도 평소대로 올림: 종료 코드 0, 2.1.97 → 2.1.98 올림(조회를 읽었으므로 꼬리 없음)"
asked="$(cat "$tmp/dates/osv-asked.log")" || fail "가짜 조회가 취약점의 물음을 받지 않았습니다"
[ "$asked" = 2.1.98 ] || fail "가짜 조회에 물은 버전이 2.1.98 하나가 아닙니다: $asked"
# 아래는 3일이 안 된 2.1.99 가 깔리지 않았다는 것만 봅니다. kev 가 닫혀 있어 주소 검사가 깨져도 깔리지 않으므로, 주소 검사는 위의 물은 버전이 봅니다.
args="$(admin 'cat "$HOME/fq-claude.args"')" || fail "가짜 Claude 의 인자 기록을 읽지 못했습니다"
if grep -qF 'install 2.1.99' <<< "$args"; then fail "인자 기록에 install 2.1.99 가 있습니다: $args"; fi
ok "예외는 열리지 않음: 물은 버전은 2.1.98 하나(깔린 2.1.97 도 고친 2.1.99 도 묻지 않음), install 2.1.99 를 부르지 않음"
if grep -qxF 'authorization yes' "$tmp/dates/requests.log"; then fail "가짜 조회가 Authorization 머리를 받았습니다"; fi
ok "취약점을 묻는 요청에도 Authorization 머리가 없음"

# ---------- 28단계의 준비 (확인 없음) ----------
# 가짜 npm 전역 꾸러미 @demo/tool 은 진짜와 같은 꼴입니다: 꾸러미 폴더(~/.npm-global) 아래 lib/node_modules/@demo/tool/cli.js 가 실행 파일이고, 4단계가 PATH 에 넣은 ~/fq-bin 의 demo-tool 이 그것을 가리키는 링크입니다.
# 버전은 ~/fq-demo-tool.version 의 글입니다. 가짜 npm(~/.npm-global/bin/npm)은 받은 인자를 ~/fq-npm.args 에 한 줄로 적고, install 이면 끝 인자의 마지막 @ 뒤를 그 버전 파일에 적습니다.
admin 'sh -s' << 'FAKE'
set -eu
p="$HOME/.npm-global"
mkdir -p "$p/lib/node_modules/@demo/tool" "$p/bin"
cat > "$p/lib/node_modules/@demo/tool/cli.js" << 'CLI'
#!/bin/sh
# 가짜 npm 전역 꾸러미 (e2e). 버전은 파일의 글이다.
cat "$HOME/fq-demo-tool.version"
CLI
cat > "$p/bin/npm" << 'NPM'
#!/bin/sh
# 가짜 npm (e2e). 꾸러미를 받지 않고 버전 파일만 바꾼다.
printf '%s\n' "$*" >>"$HOME/fq-npm.args"
case $1 in
install)
  for last in "$@"; do :; done
  printf '%s\n' "${last##*@}" >"$HOME/fq-demo-tool.version" ;;
esac
NPM
chmod 755 "$p/lib/node_modules/@demo/tool/cli.js" "$p/bin/npm"
ln -s "$p/lib/node_modules/@demo/tool/cli.js" "$HOME/fq-bin/demo-tool"
printf '%s\n' '3.1.0' > "$HOME/fq-demo-tool.version"
FAKE
# npm 문서도 지금에서 잰 때로 짓습니다(13단계의 준비와 같은 셈): 3.1.0 은 30일 전, 3.1.1 은 5일 전(3일이 지남), 3.1.2 는 1일 전(3일이 안 됨)이고 자기 조각 하나가 있습니다.
# 조각의 문서(@demo%2Ftool-plat.json)는 두지 않습니다. 물으면 404 이고, 물은 이름은 npm-asked.log 에 남습니다.
mkdir -p "$tmp/dates/npm"
perl > "$tmp/dates/npm/@demo%2Ftool.json" << 'DATES'
use strict;
use warnings;
my $now = time;
sub ago {
  my @t = gmtime($now - $_[0] * 86400);
  return sprintf('%04d-%02d-%02dT%02d:%02d:%02dZ', $t[5] + 1900, $t[4] + 1, $t[3], $t[2], $t[1], $t[0]);
}
my $versions = '{"3.1.0":{},"3.1.1":{},"3.1.2":{"optionalDependencies":{"@demo/tool-plat":"3.1.2"}}}';
my $times = sprintf('{"3.1.0":"%s","3.1.1":"%s","3.1.2":"%s"}', ago(30), ago(5), ago(1));
print '{"name":"@demo/tool","dist-tags":{"latest":"3.1.2"},"versions":', $versions, ',"time":', $times, "}\n";
DATES
# 설정의 npm 도 가짜 조회로 바꾸고 항목 하나를 끝에 붙입니다.
sed "s|^npm = .*|npm = \"http://127.0.0.1:$dates_port\"|" "$mac/config/config.toml" > "$tmp/config.toml.new"
mv "$tmp/config.toml.new" "$mac/config/config.toml"
grep -qxF "npm = \"http://127.0.0.1:$dates_port\"" "$mac/config/config.toml" || fail "설정의 npm 을 가짜 조회로 바꾸지 못했습니다"
cat >> "$mac/config/config.toml" << 'MACCONF'

[[items]]
device = "demo-server"
kind = "program"
name = "demo-tool"
source = "npm:@demo/tool"
MACCONF
# 27단계와 같은 자리입니다: 깔린 3.1.0 에도 올릴 3.1.1 에도 높음의 권고가 닿고, 고친 버전 3.1.2 는 하루 된 버전입니다. 가짜 조회는 꾸러미의 이름을 보지 않고 버전만 봅니다.
rm -f "$tmp/dates/osv-asked.log" "$tmp/dates/npm-asked.log"
osv_says 3.1.0 GHSA-demo-0002
osv_says 3.1.1 GHSA-demo-0002
cat > "$tmp/dates/osv/v-GHSA-demo-0002.json" << 'ADVISORY'
{"id":"GHSA-demo-0002","modified":"2026-12-01T00:00:00Z","database_specific":{"severity":"HIGH"},"affected":[{"package":{"ecosystem":"npm","name":"@demo/tool"},"ranges":[{"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"3.1.2"}]}]}]}
ADVISORY

# ---------- 28. 자기 조각이 있는 npm 꾸러미 ----------
step "28. 주소가 기본값이 아니면 자기 조각이 있는 npm 꾸러미도 평소대로 올리고 조각은 묻지 않는다"
# 이 단계는 취약점 조회의 주소에서 이미 닫힙니다. kev 도 닫혀 있어 그 주소 검사가 깨져도 조각까지 가지 않으므로, 그 검사는 아래의 물은 버전이 3.1.1 하나라는 확인이 봅니다. npm 주소의 검사는 고르기의 시험이 봅니다.
mac_update update program demo-tool --device demo-server
[ "$up_rc" -eq 0 ] || fail "npm 전역 항목의 올리기가 종료 코드 $up_rc 로 끝났습니다"
grep -qxF 'demo-server demo-tool: 3.1.0 → 3.1.1 올림' "$tmp/up.out" || fail "npm 전역 항목의 줄이 꼬리 없는 3.1.0 → 3.1.1 올림이 아닙니다: $(cat "$tmp/up.out")"
ok "npm 전역 항목이 평소대로 올라감: 종료 코드 0, 3.1.0 → 3.1.1 올림(꼬리 없음)"
asked="$(cat "$tmp/dates/npm-asked.log")" || fail "가짜 조회가 npm 문서의 물음을 받지 않았습니다"
[ "$asked" = '@demo%2Ftool' ] || fail "가짜 조회에 물은 npm 문서가 @demo/tool 하나가 아닙니다: $asked"
asked="$(cat "$tmp/dates/osv-asked.log")" || fail "가짜 조회가 취약점의 물음을 받지 않았습니다"
[ "$asked" = 3.1.1 ] || fail "가짜 조회에 물은 버전이 3.1.1 하나가 아닙니다: $asked"
ok "조각의 문서를 묻지 않음: 물은 npm 문서는 @demo/tool 하나, 취약점을 물은 버전은 3.1.1 하나"
args="$(admin 'cat "$HOME/fq-npm.args"')" || fail "가짜 npm 의 인자 기록을 읽지 못했습니다"
[ "$(grep -c '^install ' <<< "$args")" = 1 ] && grep -q -- ' -- @demo/tool@3\.1\.1$' <<< "$args" || fail "가짜 npm 이 받은 install 이 @demo/tool@3.1.1 하나가 아닙니다: $args"
if grep -qF -- '--min-release-age-exclude' <<< "$args"; then fail "예외가 아닌데 나이 검사에서 빼는 인자가 있습니다: $args"; fi
ok "가짜 npm 이 받은 install 은 @demo/tool@3.1.1 하나이고 나이 검사에서 빼는 인자가 없음"
if grep -qxF 'authorization yes' "$tmp/dates/requests.log"; then fail "가짜 조회가 Authorization 머리를 받았습니다"; fi
ok "npm 문서를 묻는 요청에도 Authorization 머리가 없음"

# ---------- 29. 봇 둘 ----------
step "29. 조회 봇이 넘긴 것만 받는 쪽에 나가고 사용자가 친 올리기가 그것을 닫으며, 봇이 한 일이 다음 점검까지 이어진다"
# 28단계가 남긴 자리입니다: demo-tool 은 3.1.1 이고 고친 버전 3.1.2 는 하루 된 버전, claude 는 2.1.98 이고 고친 버전 2.1.99 도 하루 된 버전입니다. kev 는 닫힌 채입니다.
# (가) 목록. 깨움의 코드는 앞 단계들의 알림에 달려 있어 0·10·11 을 가리지 않고, 돌지 못함(1)만 아니면 됩니다. 28단계가 더한 demo-tool 은 이 깨움의 점검이 처음 읽습니다.
# 목록은 만든 지 한 시간이 지나면 넘길 수 없으므로 (가)와 (나) 사이에 오래 걸리는 것을 두지 않습니다.
asked_before="$(grep -c '^authorization ' "$tmp/dates/requests.log" || true)"
mac_update agent wake
[ "$up_rc" -ne 1 ] || fail "agent wake 가 돌지 못하고 종료 코드 1 로 끝났습니다: $(cat "$tmp/up.err")"
asked_after="$(grep -c '^authorization ' "$tmp/dates/requests.log" || true)"
[ "$asked_after" -gt "$asked_before" ] || fail "agent wake 가 가짜 조회에 아무것도 묻지 않았습니다 ($asked_before → $asked_after)"
if grep -qxF 'authorization yes' "$tmp/dates/requests.log"; then fail "가짜 조회가 Authorization 머리를 받았습니다"; fi
mac_update agent list --json
[ "$up_rc" -eq 0 ] || fail "agent list --json 이 종료 코드 $up_rc 로 끝났습니다"
[ "$(grep -c '' "$tmp/up.out")" = 1 ] || fail "agent list --json 이 한 줄이 아닙니다"
# demo-tool 의 줄 하나를 칸의 차례대로 봅니다(차례는 src/agent/model.rs 의 Item). 3일이 지난 더 높은 버전이 없어 settled 는 null 입니다.
# exploited 는 kev 를 읽지 못했으므로 null 이어야 합니다. false 이면 모르는 것을 "악용되지 않음"으로 적은 것입니다.
tool_row='"device":"demo-server","item":"demo-tool","deviceKind":"server","reach":"ssh","hands":"install","install":"npm-global","method":"run","daemon":false,"version":"3\.1\.1","latest":\{"version":"3\.1\.2","ageHours":[0-9][0-9]*,"malicious":"clean"\},"settled":null,"fix":\{"version":"3\.1\.2","ageHours":[0-9][0-9]*,"malicious":"clean"\},"vuln":\{[^{}]*"exploited":null'
grep -Eq "$tool_row" "$tmp/up.out" || fail "agent list --json 의 demo-tool 줄이 깔 수 있음, 3.1.1, 하루 된 3.1.2(최신이고 고친 버전), 악용 여부는 모름이 아닙니다: $(cat "$tmp/up.out")"
# 웹을 읽는 봇이 받는 글이라 장비에 들어가는 별칭이 어느 칸에도 없어야 합니다.
if grep -qF '"ssh":' "$tmp/up.out"; then fail "agent list --json 에 ssh 칸이 있습니다: $(cat "$tmp/up.out")"; fi
if grep -qF 'sysops-e2e' "$tmp/up.out"; then fail "agent list --json 에 ssh 별칭이 있습니다: $(cat "$tmp/up.out")"; fi
ok "봇의 목록: demo-tool 의 사실(깔린 3.1.1, 하루 된 3.1.2, 악성 아님, 악용 여부는 모름)이 실리고 ssh 별칭이 없음, 깨움이 묻는 요청에도 Authorization 머리가 없음"

# (나) 넘기기 → 받기 → 사용자가 치는 버전을 적은 올리기 → 받을 것 없음. 처리 봇은 이 올리기를 부르지 않고 자기 명령으로 깝니다((라)가 그 길입니다). 여기서는 사용자가 친 올리기도 넘긴 것을 닫는지 봅니다. 3일이 안 된 2.1.99 라 옵션 없는 올리기로는 깔리지 않던 버전입니다(15·27단계).
mac_update agent order program claude --device demo-server --to 2.1.99 --why urgent
[ "$up_rc" -eq 0 ] || fail "agent order 가 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.err")"
[ "$(cat "$tmp/up.out")" = '넘겼습니다' ] || fail "agent order 의 표준 출력이 넘겼습니다 한 줄이 아닙니다: $(cat "$tmp/up.out")"
mac_update agent orders --json
[ "$up_rc" -eq 0 ] || fail "넘긴 것이 있는데 agent orders --json 이 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.err")"
# 줄 전체를 견줍니다. 처리 봇에게 건너가는 칸은 이것뿐이고(method 칸은 없습니다), 넘긴 것도 이 하나뿐이어야 합니다.
handed='\{"schema":1,"orders":\[\{"device":"demo-server","item":"claude","deviceKind":"server","reach":"ssh","ssh":"sysops-e2e","install":"claude-native","daemon":false,"version":"2\.1\.98","to":"2\.1\.99","why":"urgent","early":true,"at":"[0-9TZ:-]*"\}\],"cut":0\}'
[ "$(grep -c '' "$tmp/up.out")" = 1 ] && grep -Eqx "$handed" "$tmp/up.out" || fail "agent orders --json 이 넘긴 claude 2.1.98 → 2.1.99 하나만 실은 한 줄이 아닙니다: $(cat "$tmp/up.out")"
mac_update update program claude --device demo-server --to 2.1.99
[ "$up_rc" -eq 0 ] || fail "버전을 적은 올리기가 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.err")"
# 꼬리의 글은 src/update/line.rs 의 NAMED_TAIL 입니다.
grep -qxF 'demo-server claude: 2.1.98 → 2.1.99 올림 (버전을 적어 시켜 3일 대기를 적용하지 않음)' "$tmp/up.out" || fail "버전을 적은 올리기의 줄이 꼬리(3일 대기를 적용하지 않음)가 붙은 2.1.98 → 2.1.99 올림이 아닙니다: $(cat "$tmp/up.out")"
installs="$(admin 'grep -cx "install 2.1.99" "$HOME/fq-claude.args"' || true)"
[ "$installs" = 1 ] || fail "가짜 Claude 가 받은 install 2.1.99 가 꼭 한 번이 아닙니다 (${installs:-0}번)"
mac_update agent orders
[ "$up_rc" -eq 10 ] || fail "넘긴 것을 깐 뒤의 agent orders 가 10 이 아니라 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.out" "$tmp/up.err")"
[ "$(cat "$tmp/up.out")" = '넘긴 것이 없습니다' ] || fail "agent orders 의 표준 출력이 넘긴 것이 없습니다 한 줄이 아닙니다: $(cat "$tmp/up.out")"
grep -Eq '"device":"demo-server","name":"claude","to":"2\.1\.99",[^{}]*"end":"ok"' "$mac/data/agent-orders.json" || fail "agent-orders.json 의 claude 2.1.99 줄에 끝(end ok)이 적히지 않았습니다: $(cat "$mac/data/agent-orders.json" 2>&1 || true)"
ok "넘긴 것이 받는 쪽에 나가고 사용자가 친 올리기가 닫음: 넘겼습니다 → 받은 줄 하나(method 칸 없음, claude 2.1.98 → 2.1.99, 급함) → 3일이 안 된 2.1.99 를 올림(install 은 한 번) → 넘긴 것이 없습니다(10), 넘긴 것의 끝은 ok"

# (다) 조회 봇의 훅. 훅은 링크를 푼 실행 파일의 경로와 견주므로, 지침 글이 찍는 풀어 쓴 경로를 씁니다.
mac_update agent prompt --role watch
[ "$up_rc" -eq 0 ] || fail "agent prompt --role watch 가 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.err")"
bot_exe="$(sed -n 's/^`\([^ ]*\) agent list --json`.*/\1/p' "$tmp/up.out")"
[ -n "$bot_exe" ] || fail "조회 봇의 지침 글에서 목록을 읽는 명령의 실행 파일 경로를 찾지 못했습니다"
guard_log="$mac/data/agent-guard.log"
[ ! -e "$guard_log" ] || fail "훅을 부르기 전인데 agent-guard.log 가 있습니다: $(cat "$guard_log")"
mac_update agent guard <<< "{\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"$bot_exe agent list --json\"}}"
[ "$up_rc" -eq 0 ] || fail "훅이 목록 읽기를 지나가게 하지 않고 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.out")"
grep -qF '"permissionDecision":"allow"' "$tmp/up.out" || fail "목록 읽기에 대한 훅의 답이 allow 가 아닙니다: $(cat "$tmp/up.out")"
mac_update agent guard <<< "{\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"$bot_exe update program claude --device demo-server --to 2.1.99\"}}"
[ "$up_rc" -eq 2 ] || fail "훅이 올리기를 막는 종료 코드 2 가 아니라 $up_rc 로 끝났습니다: $(cat "$tmp/up.out")"
grep -qF '"permissionDecision":"deny"' "$tmp/up.out" || fail "올리기에 대한 훅의 답이 deny 가 아닙니다: $(cat "$tmp/up.out")"
[ "$(grep -c '' "$guard_log" || true)" = 2 ] || fail "agent-guard.log 가 두 줄이 아닙니다: $(cat "$guard_log" 2>&1 || true)"
sed -n 1p "$guard_log" | grep -Eq '^[^ ]+ allow list Bash ' || fail "agent-guard.log 의 첫 줄이 목록 읽기의 허용이 아닙니다: $(cat "$guard_log")"
sed -n 2p "$guard_log" | grep -Eq '^[^ ]+ deny command Bash ' || fail "agent-guard.log 의 둘째 줄이 올리기의 거절이 아닙니다: $(cat "$guard_log")"
ok "조회 봇의 훅: 목록 읽기는 지나가고(0, allow) 올리기는 막힘(2, deny), agent-guard.log 에 두 줄"

# (라) 처리 봇이 자기 명령으로 깐 것. 가짜 꾸러미의 버전 파일만 바꿔 깐 것으로 삼습니다. 봇의 말은 다음 점검이 읽은 버전과 견줘 표시가 붙습니다.
admin 'printf "%s\n" 3.1.2 > "$HOME/fq-demo-tool.version"' || fail "가짜 꾸러미의 버전을 3.1.2 로 바꾸지 못했습니다"
mac_update agent did program demo-tool --device demo-server --from 3.1.1 --to 3.1.2 --result ok
[ "$up_rc" -eq 0 ] || fail "agent did 가 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.err")"
[ "$(cat "$tmp/up.out")" = '적었습니다' ] || fail "agent did 의 표준 출력이 적었습니다 한 줄이 아닙니다: $(cat "$tmp/up.out")"
mac_check "$tmp/ssh-update.conf" bot-log
section_read_ok
grep -Eq '"name":"demo-tool","status":"[a-z-]+","problem":null,"version":"3\.1\.2"' <<< "$compact" || fail "다음 점검이 demo-tool 3.1.2 를 읽지 못했습니다: $compact"
grep -Eq '"botLog":\[\{"at":"[^"]+","name":"demo-tool","from":"3\.1\.1","to":"3\.1\.2","result":"ok","mark":"confirmed"\}\]' <<< "$compact" || fail "다음 점검의 보고서에 봇이 한 일(demo-tool 3.1.1 → 3.1.2, ok, confirmed) 하나가 없습니다: $compact"
ok "봇이 한 일: agent did 로 적은 demo-tool 3.1.1 → 3.1.2 가 다음 점검의 보고서(botLog)에 실리고, 읽은 버전과 맞아 confirmed"

# ---------- 30. 업데이트 방식과 사람 없이 도는 점검 ----------
step "30. 업데이트 방식의 낱말, 적지 않은 런타임, 사람 없이 도는 점검의 결과를 한 번 쓰는 깨움"
# schedule 의 명령(on, run, status, off)은 이 스크립트에서 부르지 않습니다. 릴리스 실행 파일이라 진짜 launchd 와 홈의 Library 에 닿습니다. 그 명령은 지어낸 launchd 를 쓰는 시험이 봅니다.
# 29단계가 남긴 자리입니다: demo-server 의 claude 는 올려도 됨이고 demo-tool 은 3.1.2 입니다. 가짜 npm 문서의 최신은 하루 된 3.1.2 입니다.

# (가) --update notify 는 더 받지 않습니다. 정해진 글(src/cli.rs 의 NOTIFY_GONE)로 거절하고 설정 파일을 바꾸지 않습니다.
notify_gone='--update notify는 더 받지 않습니다. 봇이 올리게 하려면 --update auto, 알리기만 하려면 --update never를 쓰세요'
cp "$mac/config/config.toml" "$tmp/config.before"
mac_update item edit program claude --device demo-server --update notify
[ "$up_rc" -eq 1 ] || fail "--update notify 가 1 이 아니라 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.out" "$tmp/up.err")"
[ "$(cat "$tmp/up.err")" = "오류: $notify_gone" ] || fail "--update notify 의 표준 오류가 정해진 글 한 줄이 아닙니다: $(cat "$tmp/up.err")"
[ ! -s "$tmp/up.out" ] || fail "거절된 --update notify 가 표준 출력에 찍었습니다: $(cat "$tmp/up.out")"
cmp -s "$tmp/config.before" "$mac/config/config.toml" || fail "거절된 --update notify 가 설정 파일을 바꿨습니다"
ok "--update notify 는 거절: 종료 코드 1, 정해진 오류 글 한 줄, 표준 출력 없음, 설정 파일은 그대로"

# 준비(확인 없음) 1: claude 의 올려도 됨을 --update auto 로 끕니다. 올려도 됨인 프로그램이 있으면 agent wake 의 마른 고르기가 그 장비의 버전을 ssh 로 읽어, (다)의 "새로 들어가지 않음"을 볼 수 없습니다.
# claude 는 런타임 꼴이 아니라 칸이 지워지고 "auto"는 적히지 않습니다.
mac_update item edit program claude --device demo-server --update auto
[ "$up_rc" -eq 0 ] || fail "claude 의 올려도 됨을 --update auto 로 끄지 못했습니다: $(cat "$tmp/up.out" "$tmp/up.err")"
if grep -qE '^update = "(allow|auto)"$' "$mac/config/config.toml"; then fail "런타임 꼴이 아닌 claude 에 --update auto 를 친 뒤에도 설정에 update 값이 있습니다: $(grep -n '^update = ' "$mac/config/config.toml")"; fi
# 준비 2: 런타임 이름의 프로그램 항목 하나를 더합니다. 가짜 서버에는 런타임 꼴의 프로그램이 없어, 버전 3.1.1 만 찍는 가짜 프로그램 bun 을 ~/fq-bin 에 두고(4단계의 demo-ver 와 같은 꼴)
# 설정의 끝에 항목을 붙입니다(28단계의 demo-tool 과 같은 꼴). 이름이 런타임 목록(src/mode.rs 의 RUNTIME_NAMES)에 있어 업데이트 방식을 적지 않으면 안내만입니다.
# 읽는 곳은 demo-tool 과 같은 가짜 npm 문서라 더 높은 3.1.2 가 보이고, 그래서 봇의 목록에 줄이 생깁니다. 설치 방법은 알 수 없음이고 이 단계는 그 칸을 보지 않습니다.
admin 'sh -s' << 'FAKE'
set -eu
printf '%s\n' '#!/bin/sh' 'echo "3.1.1"' > "$HOME/fq-bin/bun"
chmod 755 "$HOME/fq-bin/bun"
FAKE
cat >> "$mac/config/config.toml" << 'MACCONF'

[[items]]
device = "demo-server"
kind = "program"
name = "bun"
source = "npm:@demo/tool"
MACCONF

# (나) check --unattended 는 깨끗한 복사본을 맞추고 점검한 뒤 한 줄만 찍습니다. 그 끝은 데이터 폴더의 unattended.json 에 손으로 친 것(hand)의 줄로 남습니다.
# 앞의 깨움 셋(21·29단계)은 이 파일 없이 돌았고 만들지도 않았어야 합니다(예약을 켜지 않은 설치는 전과 같습니다).
runs_file="$mac/data/unattended.json"
[ ! -e "$runs_file" ] || fail "check --unattended 를 돌리기 전인데 unattended.json 이 있습니다: $(cat "$runs_file")"
mac_update check --unattended
[ "$up_rc" -eq 0 ] || fail "check --unattended 가 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.err") / 기록: $(cat "$mac/data/unattended.log" 2>&1 || true)"
[ "$(cat "$tmp/up.out")" = '점검을 마쳤습니다' ] || fail "check --unattended 의 표준 출력이 점검을 마쳤습니다 한 줄이 아닙니다: $(cat "$tmp/up.out")"
[ ! -s "$tmp/up.err" ] || fail "잘 끝난 check --unattended 가 표준 오류에 찍었습니다: $(cat "$tmp/up.err")"
mode="$(stat -f %Lp "$runs_file" 2> /dev/null || stat -c %a "$runs_file")"
[ "$mode" = 600 ] || fail "unattended.json 의 권한이 600 이 아닙니다 ($mode)"
# 줄 하나 안에서만 봅니다. 칸의 차례는 src/agent/runs.rs 의 Row 입니다.
grep -Eq '"hand":\{[^{}]*"end":"good","offline":false,"used":false\}' <<< "$(tr -d ' \n' < "$runs_file")" || fail "unattended.json 의 손으로 친 줄이 잘 끝남(good), 오프라인 아님, 아직 쓰지 않음이 아닙니다: $(cat "$runs_file")"
ok "check --unattended: 종료 코드 0, 점검을 마쳤습니다 한 줄, 표준 오류 없음, unattended.json(600)의 손으로 친 줄이 good 이고 아직 쓰지 않음(그 앞에는 이 파일이 없었음)"

# (다) 바로 뒤의 agent wake 는 그 결과를 한 번 씁니다. 복사본을 맞추지도 점검하지도 않아 가짜 서버에 새로 들어가지 않습니다.
# 키 로그인 줄은 19단계와 같은 꼴로 앞뒤에서 셉니다: 뒤의 수는 내 접속 하나만큼만 커야 합니다. 깨움의 코드는 알림에 달려 있어 0·10·11 을 가리지 않습니다.
wake_log="$mac/data/agent-wake.log"
# agent-wake.log 에서 결과를 쓴다는 줄의 수입니다. 파일이 없으면 0 입니다.
used_lines() { cat "$wake_log" 2> /dev/null | grep -c '의 결과를 씁니다' || true; }
[ "$(used_lines)" = 0 ] || fail "결과를 쓰기 전인데 agent-wake.log 에 결과를 쓴다는 줄이 있습니다: $(cat "$wake_log")"
corp_login
before="$login_count"
mac_update agent wake
corp_login
after="$login_count"
case "$up_rc" in
  0 | 10 | 11) ;;
  *) fail "agent wake 가 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.err")" ;;
esac
[ "$after" -eq "$((before + 1))" ] || fail "사람 없이 돈 점검의 결과를 써야 하는 agent wake 가 가짜 서버에 들어갔습니다 ($before → $after)"
[ "$(used_lines)" = 1 ] || fail "agent-wake.log 에 결과를 쓴다는 줄이 꼭 한 줄이 아닙니다: $(cat "$wake_log" 2>&1 || true)"
grep -Eq '"hand":\{[^{}]*"end":"good","offline":false,"used":true\}' <<< "$(tr -d ' \n' < "$runs_file")" || fail "agent wake 가 쓴 뒤인데 unattended.json 의 손으로 친 줄이 쓴 것(used true)이 아닙니다: $(cat "$runs_file")"
ok "바로 뒤의 agent wake 는 그 결과를 씀: 키 로그인 줄은 내 접속 하나만 늘고($before → $after), agent-wake.log 에 결과를 쓴다는 한 줄, unattended.json 의 그 줄이 쓴 것으로 바뀜"

# 그 깨움이 저장한 목록에서 bun 의 줄을 봅니다(건너뛴 실행의 목록에도 항목이 실립니다). 업데이트 방식을 적지 않은 런타임은 봇이 깔지 않고(hands notify) 까닭은 runtime 입니다.
# 칸의 차례는 src/agent/model.rs 의 Item 입니다.
mac_update agent list --json
[ "$up_rc" -eq 0 ] || fail "agent list --json 이 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.err")"
grep -qF '"device":"demo-server","item":"bun","deviceKind":"server","reach":"ssh","hands":"notify","why":"runtime",' "$tmp/up.out" || fail "agent list --json 의 bun 줄이 hands notify, why runtime 이 아닙니다: $(cat "$tmp/up.out")"
# 넘기기는 거절되고 넘긴 것의 파일은 그대로입니다. 글은 src/agent/orders.rs 의 NOT_YOURS 입니다.
cp "$mac/data/agent-orders.json" "$tmp/orders.before"
mac_update agent order program bun --device demo-server --to 3.1.2 --why urgent
[ "$up_rc" -eq 2 ] || fail "적지 않은 런타임의 agent order 가 거절(2)이 아니라 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.out" "$tmp/up.err")"
[ "$(cat "$tmp/up.err")" = '오류: 봇이 까는 항목이 아닙니다' ] || fail "적지 않은 런타임의 agent order 의 표준 오류가 봇이 까는 항목이 아닙니다 한 줄이 아닙니다: $(cat "$tmp/up.err")"
cmp -s "$tmp/orders.before" "$mac/data/agent-orders.json" || fail "거절된 agent order 가 넘긴 것의 파일(agent-orders.json)을 바꿨습니다"
ok "업데이트 방식을 적지 않은 런타임 bun: 목록에서 hands notify, why runtime, agent order 는 2 와 봇이 까는 항목이 아닙니다, 넘긴 것의 파일은 그대로"

# (라) --update auto 를 적으면 봇이 까는 항목이 됩니다. 런타임 꼴이라 설정에 "auto"가 적히고, 설정 전체에서 그 한 줄뿐입니다.
mac_update item edit program bun --device demo-server --update auto
[ "$up_rc" -eq 0 ] || fail "bun 에 --update auto 를 적지 못했습니다: $(cat "$tmp/up.out" "$tmp/up.err")"
[ "$(grep -cxF 'update = "auto"' "$mac/config/config.toml" || true)" = 1 ] || fail "설정에 update = \"auto\" 가 꼭 한 줄이 아닙니다: $(grep -n '^update = ' "$mac/config/config.toml" || true)"
# 다음 agent wake 는 쓸 결과가 없어(위에서 이미 썼습니다) 스스로 맞추고 점검합니다. 가짜 서버에 들어가므로 키 로그인 줄이 내 접속보다 더 늘고, 결과를 쓴다는 기록은 늘지 않습니다.
corp_login
before="$login_count"
mac_update agent wake
corp_login
after="$login_count"
case "$up_rc" in
  0 | 10 | 11) ;;
  *) fail "스스로 점검하는 agent wake 가 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.err")" ;;
esac
[ "$after" -gt "$((before + 1))" ] || fail "쓸 결과가 없는 agent wake 가 가짜 서버에 들어가지 않았습니다 ($before → $after). 같은 결과를 두 번 쓴 것입니다"
[ "$(used_lines)" = 1 ] || fail "둘째 agent wake 뒤에 agent-wake.log 의 결과를 쓴다는 줄이 한 줄 그대로가 아닙니다: $(cat "$wake_log" 2>&1 || true)"
ok "그다음 agent wake 는 스스로 점검함: 키 로그인 줄이 내 접속보다 더 늘고($before → $after), 결과를 쓴다는 기록은 한 줄 그대로"
mac_update agent list --json
[ "$up_rc" -eq 0 ] || fail "agent list --json 이 종료 코드 $up_rc 로 끝났습니다: $(cat "$tmp/up.err")"
grep -qF '"device":"demo-server","item":"bun","deviceKind":"server","reach":"ssh","hands":"install","install":' "$tmp/up.out" || fail "--update auto 를 적은 bun 의 줄이 hands install(까닭 칸 없음)이 아닙니다: $(cat "$tmp/up.out")"
ok "--update auto 를 적은 런타임 bun: 설정에 update = \"auto\" 한 줄, 스스로 점검한 깨움의 목록에서 hands install"

printf '\nE2E 통과 (확인 %s개)\n' "$pass_count"
