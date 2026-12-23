#!/usr/bin/env bash
# 스테이징된 변경의 "추가 줄"에 금지 문자열이 있으면 커밋을 막는다.
# - 일반 패턴: 홈 디렉터리 형태의 경로 (정규식)
# - 로컬 목록: ${SYSTEM_OPS_CONFIG_DIR:-$HOME/.config/system-ops}/forbidden.txt (고정 문자열, 저장소 밖)
# 검사 도중 오류가 나면(목록을 못 읽음, git/grep 실패 등) 통과시키지 않고 커밋을 막는다(fail closed).
set -euo pipefail

list_file="${SYSTEM_OPS_CONFIG_DIR:-$HOME/.config/system-ops}/forbidden.txt"

die() {
  echo "금지 문자열 검사 중 오류가 나서 커밋을 막았습니다: $1" >&2
  exit 2
}

tmp_dir="$(mktemp -d)" || die "임시 폴더를 만들 수 없습니다"
trap 'rm -rf "$tmp_dir"' EXIT

# grep은 종료 코드 0=찾음, 1=못 찾음, 2 이상=오류다. 1만 "정상(없음)"으로 취급한다.
# 사용법: run_grep "오류 설명" grep 인자...   (표준 출력은 호출자가 리다이렉트)
run_grep() {
  local what="$1"
  shift
  local rc=0
  "$@" || rc=$?
  if [ "$rc" -gt 1 ]; then
    die "$what (grep 종료 코드 $rc)"
  fi
  return 0
}

# 추가 줄만 뽑는다: '+'로 시작하되 파일 헤더('+++ ')는 제외.
diff_file="$tmp_dir/diff.txt"
git diff --cached -U0 > "$diff_file" || die "git diff 실패"

plus_lines="$tmp_dir/plus.txt"
run_grep "추가 줄 추출 실패" grep '^+' "$diff_file" > "$plus_lines"
added="$tmp_dir/added.txt"
run_grep "파일 헤더 제거 실패" grep -v '^+++ ' "$plus_lines" > "$added"

hits="$tmp_dir/hits.txt"
: > "$hits"

# 1) 일반 패턴 (정규식)
run_grep "일반 패턴 검사 실패" grep -E -e '/Users/[A-Za-z0-9._-]+/' -e '/home/[A-Za-z0-9._-]+/' "$added" >> "$hits"

# 2) 로컬 목록 (고정 문자열). 파일이 "없으면" 조용히 건너뛰지만, 있는데 못 읽으면 오류다.
# 목록이 든 폴더가 있는데 들어갈 수 없으면(-x 없음) -e가 "없음"으로 오판하므로 먼저 막는다.
list_dir="$(dirname "$list_file")"
if [ -d "$list_dir" ] && [ ! -x "$list_dir" ]; then
  die "목록 폴더에 들어갈 수 없습니다"
fi
if [ -e "$list_file" ]; then
  [ -f "$list_file" ] && [ -r "$list_file" ] || die "목록 파일을 읽을 수 없습니다"
  # 윈도우식 줄 끝(\r)을 지우고, 빈 줄(공백만 있는 줄 포함)은 무시한다.
  # 빈 패턴이 하나라도 있으면 grep -F가 모든 줄에 걸리기 때문이다.
  cleaned="$tmp_dir/cleaned.txt"
  tr -d '\r' < "$list_file" > "$cleaned" || die "목록 파일을 읽는 중 실패"
  patterns="$tmp_dir/patterns.txt"
  run_grep "목록 정리 실패" grep -v '^[[:space:]]*$' "$cleaned" > "$patterns"
  if [ -s "$patterns" ]; then
    run_grep "목록 검사 실패" grep -F -f "$patterns" "$added" >> "$hits"
  fi
fi

if [ -s "$hits" ]; then
  sort -u "$hits"
  echo "금지 문자열이 들어 있어 커밋을 막았습니다." >&2
  exit 1
fi
exit 0
