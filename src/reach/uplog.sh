# system-ops uplog v1. 올리기의 기록을 읽는 걸음입니다. 묻는 장비의 스크립트에만 들어갑니다. 읽기만 하고 장비에 파일을 두지 않습니다. 읽는 자리는 홈 아래의 .local/state/system-ops/updates.log 하나이고, 올리는 글이 기록을 남기는 자리와 같습니다.

# fql_end WORD: 파일을 읽지 않고 끝나는 걸음의 끝 기록을 냅니다. 보낸 줄이 없어 수는 0이고 시계는 싣지 않습니다.
fql_end() { fq_rec "lend st=$1 n=0 t=-"; }

# fql_put LINE: 줄 하나를 ulog 기록으로 냅니다. 번호는 0부터 보낸 차례입니다.
# 기록 파일은 믿지 않는 글입니다. 줄의 내용은 따옴표로 싼 변수로만 다루고 16진으로 싸서 보냅니다. 명령의 이름이나 printf의 틀이 되는 일이 없고, 글자 그대로의 값으로만 넘어갑니다.
# 빈 줄과, 줄바꿈까지 @LM@바이트를 넘는 줄은 내용 없이 자리만 보냅니다(skip=1). 값이 빈 토막은 내지 않습니다.
# 길이는 바이트로 잽니다. fq_main이 처음에 LC_ALL=C를 내보내 두었습니다.
fql_put() {
  if [ -z "$1" ] || [ "$((${#1} + 1))" -gt @LM@ ]; then
    fq_rec "ulog i=$fql_n skip=1"
  else
    fq_rec "ulog i=$fql_n l=$(fq_x "$1")"
  fi
  fql_n=$((fql_n + 1))
}

# fql_take CLOCK: 읽은 글을 한 줄씩 받아 ulog 기록을 내고 끝에 끝 기록을 냅니다. 파이프의 끝이라 딸린 셸에서 돌아 센 수가 밖으로 나가지 않으므로, 끝 기록도 여기서 냅니다.
# 줄은 한 줄 늦춰 보냅니다. 끝 표시 줄(이번 nonce의 것만)을 만나면 손에 든 한 줄을 버립니다. 그 줄은 파일이 줄바꿈으로 끝났으면 빈 줄이고, 아니면 쓰다가 끊겼을 수 있는 조각입니다.
# 끝 표시 줄 뒤에 온 글은 읽기만 하고 버립니다. 읽지 않고 끝내면 앞의 명령이 닫힌 파이프에 쓰게 됩니다.
# 읽는 명령의 끝 상태가 0이면 ok, 124(제한 시간)면 timeout, 그 밖이거나 끝 표시 줄이 오지 않았으면 fail입니다.
fql_take() {
  fql_n=0 fql_st= fql_e= fql_h= fql_pv=
  while IFS= read -r fql_ln; do
    [ -z "$fql_e" ] || continue
    case $fql_ln in
    "FQS$FQ_N "*.)
      fql_st=${fql_ln#"FQS$FQ_N "}
      fql_st=${fql_st%.}
      fql_e=1
      continue
      ;;
    esac
    [ -z "$fql_h" ] || fql_put "$fql_pv"
    fql_h=1 fql_pv=$fql_ln
  done
  case $fql_st in
  0) fql_st=ok ;;
  124) fql_st=timeout ;;
  *) fql_st=fail ;;
  esac
  fq_rec "lend st=$fql_st n=$fql_n t=$1"
}

fq_uplog() {
  fql_p="$HOME/.local/state/system-ops/updates.log"
  # 홈이 절대 경로가 아니면 읽지 않습니다. 그런 경로는 작업 폴더에 따라 다른 파일을 가리킵니다.
  case $HOME in /*) ;; *) fql_end fail; return ;; esac
  # 링크는 따라가지 않습니다. 가리키는 곳이 없어도 같습니다.
  [ ! -L "$fql_p" ] || { fql_end odd; return; }
  if [ ! -e "$fql_p" ]; then
    # 없어 보이는 까닭이 들어갈 수 없는 폴더일 수 있습니다. 홈에서 기록까지의 세 폴더 가운데 폴더인데 들어갈 수 없는 것이 있으면 없음이 아니라 읽지 못함입니다.
    # 없음으로 답하면 읽는 쪽이 지난 기록을 지웁니다.
    fql_a=${fql_p%/*}
    fql_b=${fql_a%/*}
    fql_c=${fql_b%/*}
    for fql_d in "$fql_c" "$fql_b" "$fql_a"; do
      if [ -d "$fql_d" ] && [ ! -x "$fql_d" ]; then fql_end fail; return; fi
    done
    fql_end none
    return
  fi
  # 보통 파일만 읽습니다. FIFO는 여는 것만으로 멈추고, 폴더와 장치 파일은 기록이 아닙니다.
  [ -f "$fql_p" ] || { fql_end odd; return; }
  # 장비의 시계는 여기서 한 번만 읽습니다. 읽는 쪽이 이 값으로 도는 중인 올리기와 앞날의 줄을 가르므로, 읽지 못하면 기록도 읽지 않습니다.
  # 수가 아닌 답, 0으로 시작하는 여러 자리 수, 16자리 이상인 수는 읽지 못한 것으로 칩니다. 떠 있는 것을 읽는 걸음과 같은 검사입니다.
  fql_t=$(date +%s 2>/dev/null)
  case $fql_t in '' | *[!0-9]* | 0?* | ????????????????*) fql_end noclock; return ;; esac
  # 파일을 읽는 명령은 하나이고 시간 제한 장치 아래에서 돕니다. 끝의 @LB@바이트만 읽고, 그 끝 상태를 끝 표시 줄(FQS, nonce, 공백, 상태, 마침표)로 잇습니다.
  # 검사와 읽기 사이에 파일이 FIFO로 바뀌어도 @TR@초에 끊깁니다.
  # 그 뒤는 0 바이트를 지우고, 끝의 @LN@줄에 끝 표시 줄과 그 앞의 한 줄 몫으로 둘을 더한 줄만 남겨 fql_take에 넘깁니다.
  # 끝에서 자른 글의 첫 줄은 가운데에서 잘린 조각일 수 있습니다. 따로 가려내지 않고, 기록을 푸는 쪽이 꼴로 거릅니다.
  {
    fq_limit 2 @TR@ "$PATH" /usr/bin/tail -c @LB@ "$fql_p" 2>/dev/null
    printf '\nFQS%s %s.\n' "$FQ_N" "$?"
  } | tr -d '\000' | tail -n "$((@LN@ + 2))" | fql_take "$fql_t"
}
