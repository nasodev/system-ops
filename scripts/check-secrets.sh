#!/usr/bin/env bash
# 커밋 검사: 스테이징된 더해진 줄에 GitHub 토큰의 꼴이 있는지 봅니다.
# 꼴은 gh 뒤에 p·o·u·s·r 가운데 하나와 _, 또는 github_pat_ 이고, 그 뒤에 영숫자와 _ 가 20자 이상입니다.
# 같은 꼴을 src/agent/guard.rs의 masked도 찾습니다(실행 전 검사의 기록에서 가립니다). 한쪽을 바꾸면 함께 바꿉니다.
# 찾으면 파일과 줄 번호만 찍습니다. 맞은 글자는 찍지 않습니다.
# 종료 코드: 0 없음, 1 찾음, 2 읽지 못함.
# 훅에서 돌 때 git이 준 GIT_INDEX_FILE을 그대로 씁니다. (git commit -a의 임시 색인이 거기 있습니다)
set -uo pipefail
export LC_ALL=C

unreadable() {
  echo '스테이징된 줄을 읽지 못해 커밋을 막습니다' >&2
  exit 2
}

# 아래 폴더에서 돌려도 모든 폴더의 줄을 보도록 뿌리로 갑니다. (diff.relative가 켜진 설정)
root="$(git rev-parse --show-toplevel)" || unreadable
cd "$root" || unreadable

# {20,}이 awk마다 듣는지에 기대지 않으려고 글자 묶음을 스무 번 이어 붙입니다.
# 찾아도 끝까지 읽습니다. 일찍 끝내면 git이 SIGPIPE로 끝나 "읽지 못함"과 섞입니다.
scan='
BEGIN {
  for (i = 0; i < 20; i++) tail = tail "[A-Za-z0-9_]"
  shape = "(gh[pousr]_|github_pat_)" tail
}
/^diff --git / { hunk = 0; next }
!hunk && /^\+\+\+ / {
  file = substr($0, 5)
  sub(/\t$/, "", file)
  # 이름에 따옴표 같은 글자가 있으면 git이 이름 전체를 따옴표로 감쌉니다.
  if (substr(file, 1, 3) == "\"b/") file = "\"" substr(file, 4)
  else if (substr(file, 1, 2) == "b/") file = substr(file, 3)
  next
}
/^@@ / {
  hunk = 1
  split(substr($3, 2), start, ",")
  line = start[1] + 0
  next
}
hunk && /^\+/ {
  if (substr($0, 2) ~ shape) { print file ":" line; found = 1 }
  line++
  next
}
hunk && /^( |$)/ { line++ }
END { exit found + 0 }
'

# NUL 바이트에서 줄을 끊어 읽는 awk가 있어 빈칸으로 바꿔 넘깁니다.
git -c core.quotePath=false diff --cached -U0 --text --no-color --no-ext-diff --no-textconv --no-renames --src-prefix=a/ --dst-prefix=b/ \
  | tr '\000' ' ' | awk "$scan" >&2
codes=("${PIPESTATUS[@]}")

if [ "${codes[0]}" -ne 0 ] || [ "${codes[1]}" -ne 0 ] || [ "${codes[2]}" -gt 1 ]; then
  unreadable
fi
if [ "${codes[2]}" -eq 1 ]; then
  echo 'GitHub 토큰의 꼴이 든 줄이 있어 커밋을 막습니다. 위의 파일과 줄을 보세요 (맞은 글자는 찍지 않습니다)' >&2
  exit 1
fi
