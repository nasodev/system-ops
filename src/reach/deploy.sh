# system-ops deploy v1. 떠 있는 것을 읽는 걸음입니다. 묻는 장비의 스크립트에만 들어갑니다. docker는 ps와 inspect 둘, git은 읽는 명령 넷만 부릅니다.
# 장비가 답한 글 가운데 다음 명령의 인자가 되는 것은 컨테이너 ID(16진 64자인지 본 것)와 compose 폴더 라벨의 폴더(-C 다음의 인자 하나) 둘뿐입니다.

# fqd_end WORD: 읽지 못한 걸음의 끝 기록을 냅니다. 수는 늘 0입니다.
fqd_end() { fq_rec "dend st=$1 c=0 r=0"; }

# fqd_find NAME: 프로그램에 주는 PATH(사용자 셸의 PATH에서 절대 경로 폴더만)의 앞에서부터 실행할 수 있는 NAME을 찾아 fqd_f에 둡니다.
fqd_find() {
  fqd_f=
  fqd_ifs=$IFS
  IFS=:
  set -f
  for fqd_x in $FQ_PR; do
    [ -n "$fqd_f" ] || { [ -f "$fqd_x/$1" ] && [ -x "$fqd_x/$1" ] && fqd_f=$fqd_x/$1; }
  done
  IFS=$fqd_ifs
  set +f
}

# fqd_left: 다음 명령에 줄 시간(fqd_tl)을 정합니다. 걸음에 남은 시간이 없으면 1입니다. 시계를 읽지 못하면 명령마다의 제한만 둡니다.
fqd_left() {
  fqd_tl=@TC@
  [ -n "$fqd_t0" ] || return 0
  fqd_tn=$(date +%s 2>/dev/null)
  # 수가 아닌 답, 0으로 시작하는 여러 자리 수, 16자리 이상인 수는 읽지 못한 것으로 칩니다. 셈에 넣으면 셸이 8진으로 읽거나 넘쳐서 거기서 끝납니다.
  case $fqd_tn in '' | *[!0-9]* | 0?* | ????????????????*) return 0 ;; esac
  fqd_tn=$((@TD@ - (fqd_tn - fqd_t0)))
  [ "$fqd_tn" -ge 1 ] || return 1
  [ "$fqd_tn" -ge @TC@ ] || fqd_tl=$fqd_tn
}

# 줄 바꿈 한 글자입니다. 상태 줄을 찾고 답을 줄로 나눌 때 씁니다.
fqd_nl='
'

# fqd_out BYTES COMMAND…: COMMAND의 표준 출력을 BYTES까지 찍고 상태 줄을 붙입니다. 0 바이트를 덧붙여 읽기가 반드시 끝나게 합니다.
fqd_out() {
  fqd_cb=$1
  shift
  {
    "$@" 2>/dev/null
    printf '\nFQS%s %s.\n' "$FQ_N" "$?"
    head -c "$fqd_cb" /dev/zero
  } | head -c "$fqd_cb" | tr -d '\000'
}

# fqd_err BYTES COMMAND…: COMMAND의 표준 오류만 BYTES까지 찍습니다. 실패한 까닭을 가를 때만 부릅니다.
fqd_err() {
  fqd_cb=$1
  shift
  {
    "$@" 2>&1 >/dev/null
    head -c "$fqd_cb" /dev/zero
  } | head -c "$fqd_cb" | tr -d '\000'
}

# fqd_split TEXT: fqd_out이 찍은 글에서 상태를 fqd_st에, 그 앞의 글을 fqd_bd에 둡니다. 상태 줄이 없으면(BYTES를 넘김) fqd_st는 빈 글입니다.
fqd_split() {
  fqd_st= fqd_bd=$1
  case $1 in
  *"${fqd_nl}FQS$FQ_N "*.)
    fqd_st=${1##*"${fqd_nl}FQS$FQ_N "}
    fqd_bd=${1%"${fqd_nl}FQS$FQ_N $fqd_st"}
    fqd_st=${fqd_st%.}
    case $fqd_st in '' | *[!0-9]*) fqd_st= ;; esac
    ;;
  esac
}

# fqd_unhex HEX: HEX가 나타내는 글을 찍습니다. 16진이 아닌 글자가 있으면 1입니다. 6단계의 16진 풀기와 같은 답을 냅니다.
# 앞의 두 글자는 가장 긴 꼬리 떼기로 고릅니다. 가장 짧은 꼬리 떼기는 같은 글자가 이어진 값에서 길이의 세제곱만큼 일이 듭니다.
fqd_unhex() {
  case $1 in *[!0-9a-f]*) return 1 ;; esac
  fqd_uh=$1 fqd_uo=
  while :; do
    case $fqd_uh in ??*) ;; *) break ;; esac
    fqd_ut=${fqd_uh#??}
    fqd_ub=$((0x${fqd_uh%%"$fqd_ut"}))
    fqd_uh=$fqd_ut
    fqd_uo="$fqd_uo\\0$((fqd_ub / 64))$((fqd_ub / 8 % 8))$((fqd_ub % 8))"
  done
  printf '%b' "$fqd_uo"
}

# fqd_key URL: 주소를 "호스트 경로"로 줄여 fqd_kv에 둡니다. 줄이지 못하면 1입니다.
# 사용자 정보와 포트는 버리고, 남은 글에 허용 글자 밖의 글자가 하나라도 있으면 줄이지 않습니다.
fqd_key() {
  fqd_kv=
  case $1 in
  *://*)
    fqd_ka=${1%%://*} fqd_kq=${1#*://}
    case $fqd_ka in '' | *[!A-Za-z0-9+.-]* | [Ff][Ii][Ll][Ee]) return 1 ;; esac
    case $fqd_kq in */*) ;; *) return 1 ;; esac
    fqd_ka=${fqd_kq%%/*} fqd_kq=${fqd_kq#*/}
    fqd_ka=${fqd_ka##*@}
    fqd_ka=${fqd_ka%%:*}
    ;;
  *:*)
    fqd_ka=${1%%:*} fqd_kq=${1#*:}
    case $fqd_ka in */*) return 1 ;; esac
    fqd_ka=${fqd_ka##*@}
    ;;
  *) return 1 ;;
  esac
  case $fqd_ka in '' | *[!A-Za-z0-9._-]*) return 1 ;; esac
  while :; do
    case $fqd_kq in /*) fqd_kq=${fqd_kq#/} ;; */) fqd_kq=${fqd_kq%/} ;; *) break ;; esac
  done
  fqd_kq=${fqd_kq%.git}
  while :; do
    case $fqd_kq in */) fqd_kq=${fqd_kq%/} ;; *) break ;; esac
  done
  case $fqd_kq in '' | *[!A-Za-z0-9._/-]*) return 1 ;; esac
  case /$fqd_kq/ in *//* | */./* | */../*) return 1 ;; esac
  case $fqd_kq in */*) ;; *) return 1 ;; esac
  [ "${#fqd_ka}" -le 253 ] || return 1
  fqd_kv="$fqd_ka $fqd_kq"
  [ "${#fqd_kv}" -le 300 ] || { fqd_kv=; return 1; }
}

# fqd_tok WORD KEY: WORD가 "KEY=" 다음에 16진(빈 글도 됨)이나 - 하나만 오는 꼴인지 봅니다.
fqd_tok() {
  case $1 in "$2=-") return 0 ;; "$2="*) ;; *) return 1 ;; esac
  case ${1#"$2="} in *[!0-9a-f]*) return 1 ;; esac
}

# fqd_ctr LINE: inspect가 찍은 한 줄의 꼴을 보고 ctr 기록으로 냅니다. 꼴이 어긋나면 아무것도 내지 않고 1입니다.
# 소스 라벨은 여기서 열쇠로 줄이고, 폴더 라벨은 처음 본 것만 차례대로 모읍니다(16진 낱말 그대로).
fqd_ctr() {
  # 값마다 윗값까지 채운 줄이 4,186바이트입니다. 그보다 긴 줄은 틀이 찍은 것이 아니므로 낱말로 나누기 전에 버립니다.
  [ "${#1}" -le 4186 ] || return 1
  set -f
  set -- $1
  set +f
  [ "$#" = 13 ] && [ "$1" = FQC ] || return 1
  case $2 in *[!0-9a-f]*) return 1 ;; esac
  [ "${#2}" = 64 ] || return 1
  fqd_tok "$3" nm && fqd_tok "$4" im && fqd_tok "$5" st && fqd_tok "$6" hl || return 1
  case $7 in rc= | rc=*[!0-9]*) return 1 ;; rc=*) ;; *) return 1 ;; esac
  case $8 in ec= | ec=- | ec=?*-* | ec=*[!0-9-]*) return 1 ;; ec=*) ;; *) return 1 ;; esac
  fqd_tok "$9" pj && fqd_tok "${10}" sv && fqd_tok "${11}" wd && fqd_tok "${12}" rv && fqd_tok "${13}" so || return 1
  fqd_so=${13#so=}
  case $fqd_so in
  '' | -) ;;
  *)
    # 끝의 줄 바꿈이 떼이지 않게 x를 붙였다 뗍니다. 풀어 낸 글이 16진이 말한 바이트와 다르면(0 바이트가 든 값 등) 줄이지 않습니다.
    fqd_x=$(fqd_unhex "$fqd_so" && printf x) || fqd_x=
    fqd_x=${fqd_x%x}
    if [ "$((${#fqd_x} * 2))" = "${#fqd_so}" ] && fqd_key "$fqd_x"; then fqd_so=$(fq_x "$fqd_kv"); else fqd_so='?'; fi
    ;;
  esac
  fqd_x=${11#wd=}
  case $fqd_x in
  '' | -) ;;
  *)
    case " $fqd_ws " in
    *" $fqd_x "*) ;;
    *) fqd_ws="$fqd_ws $fqd_x" fqd_wn=$((fqd_wn + 1)) ;;
    esac
    ;;
  esac
  fq_rec "ctr id=$2 $3 $4 $5 $6 $7 $8 $9 ${10} ${11} ${12} so=$fqd_so"
  fqd_c=$((fqd_c + 1))
}

# fqd_take COUNT: inspect의 답을 한 줄씩 읽어 ctr 기록을 내고 끝 기록을 냅니다. 파이프의 끝이라 딸린 셸에서 돕니다.
# 줄을 다 받은 뒤에는 모은 폴더마다 repo 기록을 하나씩 냅니다.
fqd_take() {
  fqd_c=0 fqd_ws= fqd_wn=0 fqd_st= fqd_bad=
  while IFS= read -r fqd_ln; do
    case $fqd_ln in
    '') ;;
    "FQS$FQ_N "*.)
      fqd_st=${fqd_ln#"FQS$FQ_N "}
      fqd_st=${fqd_st%.}
      ;;
    *) fqd_ctr "$fqd_ln" || fqd_bad=1 ;;
    esac
  done
  if [ -n "$fqd_bad" ] || [ "$fqd_st" != 0 ] || [ "$fqd_c" != "$1" ]; then
    case $fqd_st in 124) fqd_end timeout ;; *) fqd_end fail ;; esac
    return
  fi
  [ "$fqd_wn" -le 64 ] || { fqd_end toomany; return; }
  fqd_r=0
  for fqd_w in $fqd_ws; do
    fqd_repo "$fqd_w"
    fqd_r=$((fqd_r + 1))
  done
  fq_rec "dend st=ok c=$fqd_c r=$fqd_r"
}

# fqd_tv EXPR MAX: 틀에 값 하나를 더합니다. 값이 비면 아무것도, MAX바이트를 넘으면 - 를, 그 밖에는 16진을 찍게 합니다.
fqd_tv() {
  fqd_tm="$fqd_tm{{with $1}}{{if lt (len .) $(($2 + 1))}}{{printf \"%x\" .}}{{else}}-{{end}}{{end}}"
}

# fqd_tb NAME MAX: 틀에 라벨 하나를 더합니다. 라벨 묶음도 라벨도 없을 수 있어 둘 다 index로 읽습니다.
fqd_tb() {
  fqd_tm="$fqd_tm{{with index .Config \"Labels\"}}"
  fqd_tv "index . \"$1\"" "$2"
  fqd_tm="$fqd_tm{{end}}"
}

# fqd_git ARG…: 폴더 fqd_d에서 git의 읽는 명령 하나를 부릅니다. 폴더는 -C 다음의 인자 하나로만 들어갑니다.
fqd_git() {
  fq_limit 2 "$fqd_tl" "$FQ_PR" "$fqd_gt" -C "$fqd_d" -c core.fsmonitor=false -c safe.bareRepository=explicit "$@" </dev/null
}

# fqd_ask BYTES COMMAND…: 명령 하나를 불러 상태를 fqd_st에, 답(끝의 줄 바꿈 하나를 뗌)을 fqd_bd에 둡니다.
# 걸음에 시간이 남지 않았거나, 시간을 넘겼거나, 답이 BYTES를 넘겼으면 폴더의 끝(fqd_rs)을 적고 1입니다.
fqd_ask() {
  fqd_left || { fqd_rs=skip; return 1; }
  fqd_o=$(fqd_out "$@")
  fqd_split "$fqd_o"
  fqd_bd=${fqd_bd%"$fqd_nl"}
  case $fqd_st in
  124) fqd_rs=timeout; return 1 ;;
  '') fqd_rs=fail; return 1 ;;
  esac
}

# fqd_rread: 폴더 fqd_d의 git을 읽습니다. 읽지 못하면 fqd_rs에 까닭을 둡니다.
# 읽은 값은 fqd_sub, fqd_hd, fqd_br, fqd_rk, fqd_cr에 둡니다.
fqd_rread() {
  fqd_ask 4096 fqd_git rev-parse --show-prefix || return
  if [ "$fqd_st" != 0 ]; then
    # 첫 명령이 실패했을 때만 같은 명령을 한 번 더 불러, git이 찍은 글의 정해진 머리와 꼬리로 까닭을 가릅니다.
    fqd_left || { fqd_rs=skip; return; }
    fqd_e=$(fqd_err 2048 fqd_git rev-parse --show-prefix)
    case $fqd_e in
    'fatal: not a git repository (or any '* | 'fatal: cannot use bare repository'*) fqd_rs=norepo ;;
    "fatal: cannot change to '"*"': No such file or directory" | "fatal: cannot change to '"*"': Not a directory") fqd_rs=nodir ;;
    'fatal: detected dubious ownership'*) fqd_rs=unsafe ;;
    *) fqd_rs=fail ;;
    esac
    return
  fi
  [ -z "$fqd_bd" ] || fqd_sub=1

  fqd_ask 4096 fqd_git rev-parse --verify -q HEAD || return
  case $fqd_st in
  0)
    case $fqd_bd in '' | *[!0-9a-f]*) fqd_rs=fail; return ;; esac
    case ${#fqd_bd} in 40 | 64) fqd_hd=$fqd_bd ;; *) fqd_rs=fail; return ;; esac
    ;;
  1) ;;
  *) fqd_rs=fail; return ;;
  esac

  fqd_ask 4096 fqd_git symbolic-ref --short -q HEAD || return
  case $fqd_st in
  0) if [ "${#fqd_bd}" -le 255 ]; then fqd_br=$(fq_x "$fqd_bd"); else fqd_br=-; fi ;;
  1) ;;
  *) fqd_rs=fail; return ;;
  esac

  fqd_ask 16384 fqd_git config --local --get-regexp '^remote\..*\.url$' || return
  case $fqd_st in
  0) fqd_rpick "$fqd_bd" ;;
  1) ;;
  *) fqd_rs=fail; return ;;
  esac
}

# fqd_repo HEX: 폴더 하나를 읽어 repo 기록 하나를 냅니다. HEX는 docker가 찍은 그대로이고 기록의 wd에 그대로 싣습니다.
fqd_repo() {
  fqd_d=$(fqd_unhex "$1" && printf x) || fqd_d=
  fqd_d=${fqd_d%x}
  fqd_rs=ok
  fqd_sub=0 fqd_hd= fqd_br= fqd_rk= fqd_cr=0
  # 풀어 낸 글이 16진이 말한 바이트와 다르면(0 바이트가 든 값 등) 그 폴더로 가지 않습니다.
  if [ "$((${#fqd_d} * 2))" != "${#1}" ]; then
    fqd_rs=fail
  else
    case $fqd_d in /*) ;; *) fqd_rs=fail ;; esac
  fi
  if [ "$fqd_rs" = ok ] && [ -z "$fqd_gt" ]; then
    fqd_rs=nogit
  fi
  [ "$fqd_rs" != ok ] || fqd_rread
  [ "$fqd_rs" != ok ] || { fq_rec "repo wd=$1 st=ok sub=$fqd_sub hd=$fqd_hd br=$fqd_br rk=$fqd_rk cr=$fqd_cr"; return; }
  fq_rec "repo wd=$1 st=$fqd_rs sub=0 hd= br= rk= cr=0"
}

# fqd_cred URL: http(s) 주소의 호스트 앞에 사용자 정보가 있으면 참입니다. 이 맥의 url_has_credentials와 같은 규칙입니다.
fqd_cred() {
  case $1 in
  [Hh][Tt][Tt][Pp]://* | [Hh][Tt][Tt][Pp][Ss]://*)
    fqd_ka=${1#*://}
    fqd_ka=${fqd_ka%%[/?#]*}
    case $fqd_ka in ?*@*) return 0 ;; esac
    ;;
  esac
  return 1
}

# fqd_rpick TEXT: "remote.이름.url 주소" 꼴의 줄들에서 origin의 처음 값을, origin이 없으면 먼저 나온 원격을 골라 열쇠로 줄입니다.
# 원격의 이름에 빈칸이 있을 수 있어 마지막 ".url " 뒤를 주소로 봅니다. 인증 정보는 모든 원격에서 봅니다.
# 값 없이 적힌 줄(".url"로 끝나고 뒤에 빈칸이 없음)과 빈 값 줄은 주소가 빈 원격으로 셉니다. 고른 원격이 그것이면 줄이지 못한 것입니다.
fqd_rpick() {
  fqd_ro= fqd_rh= fqd_rf= fqd_rn=0
  fqd_ifs=$IFS
  IFS=$fqd_nl
  set -f
  for fqd_x in $1; do
    case $fqd_x in
    'remote.origin.url' | 'remote.origin.url '*)
      fqd_x=${fqd_x#'remote.origin.url'}
      fqd_x=${fqd_x#' '}
      [ -n "$fqd_rh" ] || fqd_rh=1 fqd_ro=$fqd_x
      ;;
    'remote.'*'.url '*)
      # 주소는 마지막 ".url " 뒤의 글입니다. 값에 ".url "이 든 주소는 앞부분이 떼여 나가므로, 인증 정보는 떼기 전에 첫 ".url " 뒤의 글로도 한 번 봅니다.
      fqd_ru=${fqd_x#*'.url '}
      if fqd_cred "$fqd_ru"; then fqd_cr=1; fi
      fqd_x=${fqd_x##*'.url '}
      ;;
    'remote.'*'.url') fqd_x= ;;
    *) continue ;;
    esac
    fqd_rn=$((fqd_rn + 1))
    [ "$fqd_rn" != 1 ] || fqd_rf=$fqd_x
    if fqd_cred "$fqd_x"; then fqd_cr=1; fi
  done
  IFS=$fqd_ifs
  set +f
  [ -z "$fqd_rh" ] || fqd_rf=$fqd_ro
  if [ "$fqd_rn" != 0 ] && fqd_key "$fqd_rf"; then
    fqd_rk=$(fq_x "$fqd_kv")
  else
    fqd_rk='?'
  fi
}

fq_deploy() {
  # 사용자 셸의 PATH를 읽지 못했으면 docker를 찾지 않습니다. 대신 쓸 PATH는 없습니다.
  [ "$fq_i" = ok ] || { fqd_end nopath; return; }
  fqd_find docker
  fqd_dk=$fqd_f
  [ -n "$fqd_dk" ] || { fqd_end nodocker; return; }
  fqd_find git
  fqd_gt=$fqd_f
  # git에 주는 환경 다섯과 지우는 환경입니다. 첫 git 호출보다 앞에 둡니다.
  GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0 GIT_ALLOW_PROTOCOL= GIT_NO_LAZY_FETCH=1 LC_ALL=C
  export GIT_OPTIONAL_LOCKS GIT_TERMINAL_PROMPT GIT_ALLOW_PROTOCOL GIT_NO_LAZY_FETCH LC_ALL
  unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_CONFIG GIT_CONFIG_PARAMETERS GIT_CONFIG_COUNT GIT_CONFIG_GLOBAL GIT_CONFIG_SYSTEM
  unset GIT_COMMON_DIR GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_NAMESPACE GIT_CEILING_DIRECTORIES GIT_REFERENCE_BACKEND
  unset GIT_CONFIG_KEY_0 GIT_CONFIG_KEY_1 GIT_CONFIG_KEY_2 GIT_CONFIG_KEY_3 GIT_CONFIG_KEY_4 GIT_CONFIG_KEY_5 GIT_CONFIG_KEY_6 GIT_CONFIG_KEY_7 GIT_CONFIG_KEY_8 GIT_CONFIG_KEY_9
  unset GIT_CONFIG_VALUE_0 GIT_CONFIG_VALUE_1 GIT_CONFIG_VALUE_2 GIT_CONFIG_VALUE_3 GIT_CONFIG_VALUE_4 GIT_CONFIG_VALUE_5 GIT_CONFIG_VALUE_6 GIT_CONFIG_VALUE_7 GIT_CONFIG_VALUE_8 GIT_CONFIG_VALUE_9
  unset GIT_TRACE GIT_TRACE_CURL GIT_TRACE_CURL_NO_DATA GIT_TRACE_FSMONITOR GIT_TRACE_PACKET GIT_TRACE_PACKFILE GIT_TRACE_PACK_ACCESS GIT_TRACE_PERFORMANCE GIT_TRACE_REDACT GIT_TRACE_REFS GIT_TRACE_SETUP GIT_TRACE_SHALLOW
  unset GIT_TRACE2 GIT_TRACE2_BRIEF GIT_TRACE2_CONFIG_PARAMS GIT_TRACE2_DST_DEBUG GIT_TRACE2_ENV_VARS GIT_TRACE2_EVENT GIT_TRACE2_EVENT_BRIEF GIT_TRACE2_EVENT_NESTING GIT_TRACE2_PERF GIT_TRACE2_PERF_BRIEF
  fqd_t0=$(date +%s 2>/dev/null)
  # 시계의 첫 답도 fqd_left와 같은 꼴로 봅니다. 읽지 못했으면 비워 두고 명령마다의 제한만 둡니다.
  case $fqd_t0 in '' | *[!0-9]* | 0?* | ????????????????*) fqd_t0= ;; esac

  fqd_left || { fqd_end timeout; return; }
  fqd_o=$(fqd_out 65536 fq_limit 2 "$fqd_tl" "$FQ_PR" "$fqd_dk" ps -aq --no-trunc </dev/null)
  fqd_split "$fqd_o"
  # 빈 줄이 아닌 줄은 모두 ID여야 합니다. ID인 줄만 인자 목록에 넣고, 아닌 줄이 하나라도 있으면 아무것도 읽지 않습니다.
  set --
  fqd_bad=
  fqd_ifs=$IFS
  IFS=$fqd_nl
  set -f
  for fqd_x in $fqd_bd; do
    case $fqd_x in
    *[!0-9a-f]*) fqd_bad=1 ;;
    *) if [ "${#fqd_x}" = 64 ]; then set -- "$@" "$fqd_x"; else fqd_bad=1; fi ;;
    esac
  done
  IFS=$fqd_ifs
  set +f
  case $fqd_st in
  0) ;;
  124) fqd_end timeout; return ;;
  '') if [ "$#" -gt 200 ]; then fqd_end toomany; else fqd_end fail; fi; return ;;
  # 띄울 수 없는 파일(126, 127)은 한 번 더 부르지 않습니다. perl을 쓰지 않는 갈래에서는 띄우는 쪽이 찍는 "Permission denied"가 권한 글로 읽힙니다.
  126 | 127) fqd_end fail; return ;;
  *)
    # ps가 실패했을 때만 같은 명령을 한 번 더 불러, docker가 찍은 글로 까닭을 가릅니다. 권한 글을 먼저 봅니다.
    fqd_left || { fqd_end timeout; return; }
    case $(fqd_err 2048 fq_limit 2 "$fqd_tl" "$FQ_PR" "$fqd_dk" ps -aq --no-trunc </dev/null) in
    *[Pp]'ermission denied'*) fqd_end noperm ;;
    *'daemon running'* | *'daemon is running'* | *'onnect to the Docker daemon'* | *'onnect to the docker API'*) fqd_end nodaemon ;;
    *) fqd_end fail ;;
    esac
    return
    ;;
  esac
  [ -z "$fqd_bad" ] || { fqd_end fail; return; }
  [ "$#" -le 200 ] || { fqd_end toomany; return; }
  [ "$#" -gt 0 ] || { fq_rec 'dend st=ok c=0 r=0'; return; }
  fqd_left || { fqd_end timeout; return; }

  # inspect에 주는 틀입니다. 컨테이너 하나를 낱말 열셋의 한 줄로 찍게 합니다. 없을 수 있는 키는 index로만 읽습니다.
  fqd_tm='FQC {{.Id}} nm='
  fqd_tv .Name 129
  fqd_tm="$fqd_tm im="
  fqd_tv .Config.Image 512
  fqd_tm="$fqd_tm st="
  fqd_tv .State.Status 16
  fqd_tm="$fqd_tm hl={{with index .State \"Health\"}}"
  fqd_tv "index . \"Status\"" 16
  fqd_tm="$fqd_tm{{end}} rc={{.RestartCount}} ec={{.State.ExitCode}} pj="
  fqd_tb com.docker.compose.project 128
  fqd_tm="$fqd_tm sv="
  fqd_tb com.docker.compose.service 128
  fqd_tm="$fqd_tm wd="
  fqd_tb com.docker.compose.project.working_dir 512
  fqd_tm="$fqd_tm rv="
  fqd_tb org.opencontainers.image.revision 64
  fqd_tm="$fqd_tm so="
  fqd_tb org.opencontainers.image.source 512

  fqd_out 1048576 fq_limit 2 "$fqd_tl" "$FQ_PR" "$fqd_dk" inspect --type container --format "$fqd_tm" "$@" </dev/null | fqd_take "$#"
}
