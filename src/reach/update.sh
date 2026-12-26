{
# system-ops update v1. 등록한 프로그램을 올리는 글입니다. /bin/sh -s의 표준 입력으로 들어가며, 고정된 글에 nonce와 제한 시간, 항목 줄을 채워 만듭니다.
# 글 전체가 한 묶음입니다. 첫 줄 {에서 열고 마지막 줄 }에서 닫습니다. 셸은 닫는 }를 읽기 전에는 묶음 안의 아무것도 돌리지 않으므로, 닫는 }가 와야 무엇이든 실행되고 그 앞에서 잘린 글은 아무것도 돌리지 않습니다. 묶음이 없으면 맨 위의 줄이 낱말의 가운데에서 끊길 때, 그 조각(f, fq)과 이름이 같은 프로그램이 장비의 PATH에 있으면 그 프로그램이 돕니다. 묶음 안에서는 함수를 먼저 정의하고 끝에서 한 번만 부릅니다.
# 16진 규약과 시간 제한 장치, 찾는 규칙, 출력을 받는 꼴, 첫 줄들과 PATH 읽기는 읽는 글(gather.sh)의 글 그대로입니다. 이 글이 새로 두는 변수의 이름은 fqu_로 시작합니다.
# 장비에 남기는 것은 홈 아래의 상태 폴더 하나와 그 안의 두 파일(잠금을 거는 빈 파일, 기록)뿐입니다. 한 장비에서는 잠금을 쥔 글 하나만 올리고, 올릴 때마다 기록에 시작 줄과 끝 줄을 남깁니다.
FQ_M=FQ1 FQ_N=@NONCE@

fq_hex() { od -An -v -tx1 | tr -d ' \n'; }
fq_x() { printf '%s' "$1" | fq_hex; }
fq_rec() { printf '%s %s %s\n' "$FQ_M" "$FQ_N" "$1"; }

# fq_unhex HEX: HEX가 나타내는 글을 찍습니다. 항목의 글은 0-9a-f 낱말로만 들어오므로 셸이 풀어 읽을 글자가 없습니다.
fq_unhex() {
  case $1 in *[!0-9a-f]*) return 1 ;; esac
  fq_h=$1 fq_o=
  while :; do
    case $fq_h in ??*) ;; *) break ;; esac
    fq_t=${fq_h#??}
    fq_b=$((0x${fq_h%"$fq_t"}))
    fq_h=$fq_t
    fq_o="$fq_o\\0$((fq_b >> 6))$(( (fq_b >> 3) & 7 ))$((fq_b & 7))"
  done
  printf '%b' "$fq_o"
}

# fq_limit GRACE SECONDS PATH COMMAND [ARG…]: COMMAND(절대 경로)를 그 PATH로, 터미널 없이 돌립니다.
# SECONDS가 지나면 멈추고 상태는 124입니다. GRACE가 0이면 곧바로 KILL을, 아니면 TERM을 보내고 GRACE초 뒤에 KILL을 보냅니다.
# 대화형 셸은 TERM을 무시하므로 PATH 읽기는 GRACE 0으로 부릅니다.
# perl 갈래는 COMMAND가 제대로 끝나도 그 묶음에 남은 프로세스(시작 파일이나 프로그램이 띄운 것)를 KILL로 끝냅니다.
fq_limit() {
  fq_g=$1 fq_s=$2 fq_p=$3
  shift 3
  case $FQ_LIM in
  perl)
    PATH=$fq_p "$FQ_PERL" -MPOSIX=setsid -e '
      $g = shift; $s = shift; $p = fork; exit 125 unless defined $p;
      if (!$p) { setsid(); POSIX::close($_) for 3 .. 255; exec { $ARGV[0] } @ARGV; exit($!{ENOENT} ? 127 : 126) }
      $SIG{ALRM} = sub { if ($g) { kill "TERM", -$p, $p; select(undef, undef, undef, $g) } kill "KILL", -$p, $p; waitpid($p, 0); exit 124 };
      alarm $s; waitpid($p, 0); $st = $?; alarm 0;
      kill "KILL", -$p;
      exit(($st & 127) ? 128 + ($st & 127) : $st >> 8)' "$fq_g" "$fq_s" "$@" 3>&- 4>&-
    return
    ;;
  timeout)
    if [ "$fq_g" = 0 ]; then
      PATH=$fq_p "$FQ_TO" -s KILL "$fq_s" "$@" 3>&- 4>&-
    else
      PATH=$fq_p "$FQ_TO" -k "$fq_g" "$fq_s" "$@" 3>&- 4>&-
    fi
    fq_r=$?
    ;;
  *)
    PATH=$fq_p "$@" 3>&- 4>&- &
    fq_cp=$!
    if [ "$fq_g" = 0 ]; then
      (sleep "$fq_s"; kill -KILL "$fq_cp") >/dev/null 2>&1 3>&- 4>&- &
    else
      (sleep "$fq_s"; kill -TERM "$fq_cp"; sleep "$fq_g"; kill -KILL "$fq_cp") >/dev/null 2>&1 3>&- 4>&- &
    fi
    fq_wp=$!
    wait "$fq_cp" 2>/dev/null
    fq_r=$?
    kill "$fq_wp" 2>/dev/null
    wait "$fq_wp" 2>/dev/null
    ;;
  esac
  case $fq_r in 143 | 137) fq_r=124 ;; esac
  return "$fq_r"
}

# fq_pick: 고른 줄 가운데 P(값)와 S(상태)를 저마다 처음 것만 봅니다. 상태가 있고 124가 아닐 때만 값을 찍습니다.
fq_pick() {
  fq_pv= fq_pp= fq_ps=
  while IFS= read -r fq_ln; do
    case $fq_ln in
    P*) [ -n "$fq_pp" ] || fq_pp=1 fq_pv=${fq_ln#P} ;;
    S*) [ -n "$fq_ps" ] || fq_ps=${fq_ln#S} ;;
    esac
  done
  [ -n "$fq_pp" ] && [ -n "$fq_ps" ] && [ "$fq_ps" != 124 ] && printf '%s\n' "$fq_pv"
}

# fq_shpath FLAGS SECONDS: FLAGS로 띄운 사용자 셸의 PATH 한 줄을 찍거나, 아무것도 찍지 않습니다.
# 셸이 끝난 상태를 표시 줄과 같은 창에 찍어, 제한에 걸렸으면(124) 표시 줄이 찍혔어도 값을 내지 않습니다.
# 0 바이트를 덧붙여, 시작 파일이 띄운 프로세스가 파이프를 쥐고 있어도 읽기가 끝나게 합니다.
fq_shpath() {
  {
    fq_limit 0 "$2" "$FQ_P0" "$FQ_SH" "$1" 'printf "\n%s%s%s\n" "$1" "$PATH" "$2"' fq "FQA$FQ_N" "FQZ$FQ_N" 2>/dev/null
    printf '\nFQS%s %s\n' "$FQ_N" "$?"
    head -c 262144 /dev/zero
  } | head -c 262144 | tr -d '\000' |
    sed -n -e "s/^FQA$FQ_N\(.*\)FQZ$FQ_N\$/P\1/p" -e "s/^FQS$FQ_N \([0-9]*\)\$/S\1/p" | fq_pick
}

# fq_hasabs VALUE: 콜론으로 나눈 VALUE에 / 로 시작하는 폴더가 하나라도 있으면 참입니다. 없으면 프로그램을 찾을 곳이 없습니다.
fq_hasabs() {
  fq_ha=1
  fq_ifs=$IFS
  IFS=:
  set -f
  for fq_d in $1; do
    case $fq_d in /*) fq_ha=0 ;; esac
  done
  IFS=$fq_ifs
  set +f
  return "$fq_ha"
}

fq_real() {
  realpath "$1" 2>/dev/null || readlink -f "$1" 2>/dev/null ||
    { [ -n "$FQ_PERL" ] && "$FQ_PERL" -MCwd -e 'print Cwd::realpath($ARGV[0])' "$1" 2>/dev/null; }
}

# 상태 폴더와 그 안의 잠금 파일, 기록 파일입니다. 홈 아래의 고정된 자리이고 설정이나 받은 값에서 오지 않습니다. 이 세 이름에 값을 넣는 곳은 여기뿐입니다.
# 이 글이 만들거나 쓰는 것은 이 셋과 상태 폴더의 윗폴더 둘뿐입니다. 임시 파일을 두지 않습니다.
FQ_DIR="$HOME/.local/state/system-ops"
FQ_LOCK="$FQ_DIR/lock"
FQ_LOG="$FQ_DIR/updates.log"

# fq_find INDEX HEX: 등록한 프로그램의 파일을 읽는 글과 같은 규칙으로 찾아 fq_f에 둡니다. 찾지 못했으면 fq_f는 빈 글입니다.
# 이 규칙이 찍는 item과 oth 줄은 받는 쪽이 버립니다.
fq_find() {
  fq_c=$(fq_unhex "$2") || fq_c=
  case $fq_c in
  '~') fq_c=$HOME ;;
  '~/'*) fq_c=$HOME/${fq_c#'~/'} ;;
  esac
  fq_f=
  case $fq_c in
  */*)
    if [ ! -e "$fq_c" ]; then
      # 시스템이 없다고 할 때만 없음입니다. 들여다볼 수 없는 폴더는 다른 답입니다.
      case $(ls -d -- "$fq_c" 2>&1 >/dev/null) in
      '' | *'No such file or directory'* | *'Not a directory'*) fq_rec "item i=$1 st=absent" ;;
      *) fq_rec "item i=$1 st=noaccess" ;;
      esac
      return
    fi
    fq_f=$fq_c
    ;;
  *)
    # 사용자 셸의 PATH를 읽지 못했으면 이름만 적은 프로그램은 찾지 않습니다. 대신 쓸 PATH는 없습니다.
    [ "$fq_i" = ok ] || { fq_rec "item i=$1 st=nopath"; return; }
    fq_seen=: fq_n=0
    fq_ifs=$IFS
    IFS=:
    set -f
    for fq_d in $FQ_P; do
      IFS=$fq_ifs
      set +f
      case $fq_d in /*) ;; *) continue ;; esac
      case $fq_seen in *":$fq_d:"*) continue ;; esac
      fq_seen=$fq_seen$fq_d:
      [ -f "$fq_d/$fq_c" ] && [ -x "$fq_d/$fq_c" ] || continue
      if [ -z "$fq_f" ]; then
        fq_f=$fq_d/$fq_c
      elif [ "$fq_n" -lt 8 ]; then
        fq_n=$((fq_n + 1))
        fq_rec "oth i=$1 file=$(fq_x "$fq_d/$fq_c") real=$(fq_x "$(fq_real "$fq_d/$fq_c")")"
      fi
    done
    IFS=$fq_ifs
    set +f
    [ -n "$fq_f" ] || { fq_rec "item i=$1 st=absent"; return; }
    ;;
  esac
}

# fq_ver: fq_f의 --version을 한 번 돌려 fq_mix에 둡니다. 표준 출력은 16진수(0-9a-f)로, 표준 오류는 16진수를 g-v로 옮겨, 상태는 :N:으로 섞어 싣습니다.
# 그 뒤 상태(:N:)를 먼저 떼어 내고, 0-9a-f인 글자(표준 출력)를 fqu_so에, g-v인 글자(표준 오류)를 16진수로 되돌려 fqu_se에 둡니다.
# 두 흐름과 상태가 한 글에 놓이는 차례는 정해져 있지 않고, 상태의 숫자는 16진과 같은 글자입니다. 상태는 쓰지 않습니다.
# 상태가 숫자 한 자리에서 세 자리가 아니거나 남은 글에 0-9a-v가 아닌 글자가 있으면 받는 꼴이 아니므로 거짓으로 돌아가고, 두 값은 빈 글입니다.
fq_ver() {
  fq_mix=$(
    {
      {
        {
          fq_limit 2 @TP@ "$FQ_PR" "$fq_f" --version 2>&3
          printf ':%s:' "$?" >&4
          head -c 4096 /dev/zero
          head -c 1024 /dev/zero >&3
        } | head -c 4096 | tr -d '\000' | fq_hex >&4
      } 3>&1 | head -c 1024 | tr -d '\000' | fq_hex | tr '0-9a-f' 'g-v'
    } 4>&1
  )
  fqu_so= fqu_se=
  fqu_m="$fq_mix"
  case "$fqu_m" in *:*:*) ;; *) return 1 ;; esac
  fqu_a="${fqu_m%%:*}"
  fqu_m="${fqu_m#*:}"
  fqu_s="${fqu_m%%:*}"
  fqu_m="$fqu_a${fqu_m#*:}"
  case "$fqu_s" in '' | *[!0-9]* | ????*) return 1 ;; esac
  case "$fqu_m" in *[!0-9a-v]*) return 1 ;; esac
  fqu_so=$(printf '%s' "$fqu_m" | tr -cd '0-9a-f')
  fqu_se=$(printf '%s' "$fqu_m" | tr -cd 'g-v' | tr 'g-v' '0-9a-f')
}

# fq_now: 장비의 시계를 읽어 1970년부터 지난 초를 찍습니다. 글이 시계를 읽는 곳은 여기 하나입니다.
fq_now() { date +%s 2>/dev/null; }

# fq_take BYTES SECONDS MARK: 표준 입력에서 앞 BYTES바이트만 표준 출력으로 넘기고 그 뒤는 읽어 버립니다. 올리는 명령의 출력을 받는 쪽입니다.
# 윗값을 채운 뒤에도 읽기를 그치지 않으므로, 그보다 많이 찍는 명령이 닫힌 파이프에 쓰다가 죽는 일이 없습니다. 읽은 것은 쌓아 두지 않고, 끝 표시가 걸칠 수 있는 끝의 몇십 바이트만 쥡니다.
# 흐름의 어디에서든 MARK와 줄바꿈 하나가 이어 오면 끝납니다. 끝 표시와 그 뒤는 넘기지 않습니다.
# SECONDS초가 지나도록 끝 표시가 오지 않거나 입력이 먼저 닫히면, 쥐고 있던 것을 BYTES 안에서 넘기고 끝납니다. 넘기는 쓰기가 되는 한 어느 끝이든 종료 상태는 0이고 표준 오류에 아무것도 찍지 않습니다. 그렇지 않은 한 가지(넘길 곳이 죽어 쓰기가 실패하는 때)는 아래에 적습니다.
# 제한은 ALRM의 처리기가 변수 하나만 세워 알립니다. 처리기 없이 ALRM으로 죽게 두면 쥐고 있던 글이 사라지고 셸이 표준 오류에 그 죽음을 찍습니다.
# 읽기 전에 읽을 것이 있는지를 1초까지만 기다립니다. ALRM이 읽기에 들어가기 바로 앞에 와도 1초 안에 그 변수를 다시 봅니다.
# HUP, INT, QUIT, TERM, PIPE는 무시합니다. 이 글의 프로세스 묶음 전체에 그런 신호가 오면 글의 하위 셸과 시간 제한 장치는 죽고, 올리는 명령은 제 세션에서 이어 돕니다.
# 그때 읽는 쪽까지 죽으면 잠금의 서술자 9를 쥔 것이 남지 않아 그 사이에 시작한 다른 올리기가 같은 프로그램을 함께 올리고, 명령은 닫힌 파이프에 쓰다가 죽을 수 있습니다.
# 무시하므로 읽는 쪽은 남아서 명령의 출력을 읽어 버리고 9를 쥡니다(그래서 9는 닫아 주지 않습니다). 그때는 상태와 끝 표시를 찍을 하위 셸이 없어, 명령의 출력이 닫힐 때나 SECONDS초의 제한에 끝납니다.
# 넘길 곳(파이프의 다음 칸)도 죽어 있어 그때의 쓰기는 실패하지만, PIPE를 무시하므로 그 쓰기에 죽지 않습니다. 쓰기가 실패한 때에만 perl이 끝나면서 표준 오류에 한 줄(Unable to flush stdout)을 찍습니다. 그 줄을 찍은 때의 종료 상태는 1이고, 찍지 않은 때에는 쓰기가 실패했어도 0입니다. 이 종료 상태는 어디에서도 쓰지 않습니다. 표준 오류의 방향은 바꾸지 않습니다.
# 무시는 이 perl 안에서 합니다. 셸에서 무시로 두면 그 설정이 올리는 명령에 물려갑니다. 올리는 명령은 다른 프로세스라 이 perl의 설정을 물려받지 않습니다. KILL은 막지 못합니다.
fq_take() { "$FQ_PERL" -e '($n, $s, $m) = @ARGV; $m .= "\n"; $k = length($m) - 1; binmode STDIN; binmode STDOUT; $| = 1; $w = ""; $SIG{ALRM} = sub { $e = 1 }; $SIG{$_} = "IGNORE" for qw(HUP INT QUIT TERM PIPE); alarm $s; until ($e) { $v = ""; vec($v, 0, 1) = 1; $c = select($v, undef, undef, 1); next if !$c || $e; last unless sysread(STDIN, $b, 65536); $w .= $b; $i = index($w, $m); if ($i >= 0) { $w = substr($w, 0, $i); last } $t = length($w) - $k; if ($t > 0) { $o = substr(substr($w, 0, $t, ""), 0, $n); print $o; $n -= length $o } } print substr($w, 0, $n)' "$1" "$2" "$3" 4>&-; }

# fq_up NUMBER xCOMMAND xREAL xOUT xERR METHOD xVERSION xPACKAGE xPREFIX xBEFORE xNAME xFROM ROUTE [xPIECE …]: 올릴 항목 하나입니다.
# xPIECE는 METHOD가 3일 때만 받습니다. 나이 검사에서 꾸러미와 함께 뺄 조각의 이름이고, 낱말 하나에 이름 하나씩 32개까지입니다. 기록에는 적지 않습니다.
# 받은 값을 다시 보고(어긋나면 st=bad. 낱말의 수가 맞지 않는 줄, METHOD가 3이 아닌데 조각이 붙은 줄, 조각의 이름이 하나라도 어긋난 줄도 그렇습니다),
# 장비 하나의 윗값을 보고(넘으면 st=late), 파일을 다시 찾아 실제 경로를 견주고, --version을 다시 읽어 두 흐름을 견줍니다(다르면 st=changed).
# 모두 지나면 (npm이면 쓸 npm을 정한 뒤. 없으면 st=nonpm) 기록에 시작 줄을 쓰고(쓰지 못하면 st=nolog), METHOD의 고정된 명령 줄을 제한 시간 안에서 돌리고, --version을 다시 읽고, 기록에 끝 줄을 씁니다.
# 기록에는 실행한 것만 적습니다. 위에서 돌아간 항목은 한 줄도 적지 않습니다. 신호를 받은 뒤에 불린 항목은 시작하지 않고 답도 하지 않습니다.
# 한 실행에서 시작 줄이나 끝 줄의 붙여 쓰기가 한 번 실패하면, 그 뒤에 불린 항목은 시작 줄을 쓰는 자리에서 st=nolog로 돌아갑니다. 쓰지도 돌리지도 않습니다. 그 앞의 걸음에서 돌아갈 항목은 제 낱말로 돌아갑니다.
# 16진 낱말은 앞에 x가 붙어 옵니다(빈 값은 x 하나). 답은 "up i=NUMBER st=… z=1" 한 줄이고, NUMBER가 숫자가 아니면 답하지 않습니다.
# 명령을 돌린 항목의 답은 "up i=NUMBER st=ran code=… npm=… after=… out=… z=1"입니다. code는 종료 상태(시간 초과는 t), npm은 쓴 npm의 자리(<P>/bin의 것 p, 읽은 PATH의 것 s, npm을 쓰지 않으면 -),
# after는 올린 뒤 --version의 첫 줄, out은 명령이 찍은 글의 앞부분이고 둘 다 16진수입니다.
fq_up() {
  # 신호를 받았거나 읽는 쪽이 사라진 뒤에는 새 항목을 시작하지 않습니다. 답도 찍지 않아, 받는 쪽에서는 결과를 모름입니다. 불리기는 했으므로 끝 기록의 수에는 셉니다.
  case "$fqu_stop" in 1) fqu_k=$((fqu_k + 1)); return ;; esac
  fqu_k=$((fqu_k + 1))
  case "$1" in '' | *[!0-9]*) return ;; esac
  fqu_n="$1"
  # 낱말은 13개입니다. 방법 번호 3만 그 뒤에 조각의 이름을 32개까지 더 받습니다.
  fqu_e=
  case "$#" in
  13) ;;
  1[4-9] | [23][0-9] | 4[0-5]) case "$6" in 3) ;; *) fqu_e=1 ;; esac ;;
  *) fqu_e=1 ;;
  esac
  case "$fqu_e" in 1) fq_rec "up i=$fqu_n st=bad z=1"; return ;; esac
  case "$6" in 1 | 2 | 3) ;; *) fqu_e=1 ;; esac
  case "${13}" in d | a | s) ;; *) fqu_e=1 ;; esac
  # 16진 낱말 열은 x로 시작하고, x를 뗀 나머지가 0-9a-f뿐이며 짝수 길이입니다.
  for fqu_w in "$2" "$3" "$4" "$5" "$7" "$8" "$9" "${10}" "${11}" "${12}"; do
    case "$fqu_w" in x*) ;; *) fqu_e=1 ;; esac
    case "${fqu_w#x}" in *[!0-9a-f]*) fqu_e=1 ;; esac
    fqu_l="${#fqu_w}"
    case "$((fqu_l % 2))" in 0) fqu_e=1 ;; esac
  done
  # 명령 낱말, 실제 경로, 버전, 기록 이름, 전 버전은 비면 안 됩니다. 기록 이름과 전 버전은 기록의 시작 줄의 칸이 되고, 빈 칸이 있으면 줄의 꼴이 깨집니다.
  for fqu_w in "$2" "$3" "$7" "${11}" "${12}"; do
    case "$fqu_w" in x) fqu_e=1 ;; esac
  done
  # 풀어 담는 값은 1024바이트(16진 2048자)까지입니다. 16진 풀기는 같은 글자가 이어진 긴 값에서 길이의 세제곱만큼 일이 들고, 푸는 데에는 시간 제한이 없습니다.
  for fqu_w in "$2" "$3" "$7" "$8" "$9" "${10}"; do
    fqu_l="${#fqu_w}"
    case "$((fqu_l > 2049))" in 1) fqu_e=1 ;; esac
  done
  case "$fqu_e" in 1) fq_rec "up i=$fqu_n st=bad z=1"; return ;; esac
  # 풀어 담은 값은 다시 16진으로 바꾼 글이 받은 낱말과 같아야 합니다. 줄바꿈으로 끝나는 값과 0 바이트가 든 값이 여기서 걸립니다.
  fqu_ch="${2#x}"
  fqu_c=$(fq_unhex "$fqu_ch")
  fqu_x=$(fq_x "$fqu_c")
  case "$fqu_x" in "$fqu_ch") ;; *) fqu_e=1 ;; esac
  fqu_rh="${3#x}"
  fqu_rv=$(fq_unhex "$fqu_rh")
  fqu_x=$(fq_x "$fqu_rv")
  case "$fqu_x" in "$fqu_rh") ;; *) fqu_e=1 ;; esac
  case "$fqu_rv" in /*) ;; *) fqu_e=1 ;; esac
  # 버전은 숫자.숫자.숫자입니다. 조각은 숫자뿐이고 점은 둘입니다.
  fqu_h="${7#x}"
  fqu_vn=$(fq_unhex "$fqu_h")
  fqu_x=$(fq_x "$fqu_vn")
  case "$fqu_x" in "$fqu_h") ;; *) fqu_e=1 ;; esac
  case "$fqu_vn" in
  *[!0-9.]* | *.*.*.* | .* | *. | *..*) fqu_e=1 ;;
  *.*.*) ;;
  *) fqu_e=1 ;;
  esac
  fqu_pkg= fqu_p= fqu_t=
  case "$6" in
  2 | 3)
    # 꾸러미는 영문 소문자나 숫자나 @로 시작하고, 꾸러미 폴더는 /로 시작하고, 때는 고정 꼴 그대로입니다.
    fqu_h="${8#x}"
    fqu_pkg=$(fq_unhex "$fqu_h")
    fqu_x=$(fq_x "$fqu_pkg")
    case "$fqu_x" in "$fqu_h") ;; *) fqu_e=1 ;; esac
    case "$fqu_pkg" in [a-z0-9@]*) ;; *) fqu_e=1 ;; esac
    fqu_h="${9#x}"
    fqu_p=$(fq_unhex "$fqu_h")
    fqu_x=$(fq_x "$fqu_p")
    case "$fqu_x" in "$fqu_h") ;; *) fqu_e=1 ;; esac
    case "$fqu_p" in /*) ;; *) fqu_e=1 ;; esac
    fqu_h="${10#x}"
    fqu_t=$(fq_unhex "$fqu_h")
    fqu_x=$(fq_x "$fqu_t")
    case "$fqu_x" in "$fqu_h") ;; *) fqu_e=1 ;; esac
    case "$fqu_t" in
    [0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z) ;;
    *) fqu_e=1 ;;
    esac
    # 13개 뒤의 낱말은 조각의 이름입니다. 낱말을 한 바퀴 돌리며 1~13은 그대로 두고, 조각은 본 뒤에 인자의 글로 바꿔 제자리에 둡니다.
    # 어긋난 것이 하나라도 있으면 거기서 그칩니다. 그때 낱말의 차례는 깨진 채이지만, 바로 아래에서 st=bad로 돌아가므로 더 쓰지 않습니다.
    # 조각은 꼭 한 번 풀고, 본 그 값을 인자로 씁니다. 조각이 없는 줄(방법 2의 줄은 늘 그렇습니다)은 13번 돌아 제자리로 옵니다.
    fqu_i=0
    for fqu_w in "$@"; do
      shift
      fqu_i=$((fqu_i + 1))
      case "$((fqu_i > 13))" in 0) set -- "$@" "$fqu_w"; continue ;; esac
      # 풀기 전에: x로 시작하고, 나머지가 비지 않은 짝수 길이의 0-9a-f이고, 1024바이트(16진 2048자)까지입니다.
      fqu_h="${fqu_w#x}"
      case "$fqu_w" in x*) ;; *) fqu_e=1 ;; esac
      case "$fqu_h" in '' | *[!0-9a-f]*) fqu_e=1 ;; esac
      fqu_l="${#fqu_h}"
      case "$((fqu_l % 2))" in 1) fqu_e=1 ;; esac
      case "$((fqu_l > 2048))" in 1) fqu_e=1 ;; esac
      case "$fqu_e" in 1) break ;; esac
      fqu_q=$(fq_unhex "$fqu_h")
      fqu_x=$(fq_x "$fqu_q")
      case "$fqu_x" in "$fqu_h") ;; *) fqu_e=1 ;; esac
      # npm은 이 인자의 값을 쉼표로 나눈 목록과 글롭으로 읽습니다. 그런 글자는 받지 않습니다.
      case "$fqu_q" in *[!a-z0-9@/._-]*) fqu_e=1 ;; esac
      # 받은 꾸러미가 @로 시작하고, 조각은 그 이름에 -와 비지 않은 꼬리(소문자, 숫자, -)를 붙인 것입니다.
      # 꾸러미의 이름은 큰따옴표 안에 두어 글자 그대로 견줍니다. 따옴표 밖에 두면 이름에 든 *나 ?가 패턴으로 읽힙니다.
      case "$fqu_pkg" in @*) ;; *) fqu_e=1 ;; esac
      case "$fqu_q" in
      "$fqu_pkg-" | "$fqu_pkg-"*[!a-z0-9-]*) fqu_e=1 ;;
      "$fqu_pkg-"*) ;;
      *) fqu_e=1 ;;
      esac
      case "$fqu_e" in 1) break ;; esac
      set -- "$@" "--min-release-age-exclude=$fqu_q"
    done
    ;;
  esac
  case "$fqu_e" in 1) fq_rec "up i=$fqu_n st=bad z=1"; return ;; esac
  # 장비 하나의 윗값입니다. 시작한 때부터 지난 초에 항목 하나의 예산(@TB@초)을 더한 것이 @TM@초를 넘으면 이 항목은 시작하지 않습니다.
  # 시계의 답이 셈에 넣을 수 있는 수가 아니면 읽지 못한 것이고, 시계를 읽지 못한 장비에서는 아무것도 시작하지 않습니다.
  # 셈에 넣을 수 있는 수는 숫자뿐이고, 0으로 시작하는 여러 자리가 아니고, 열다섯 자리까지입니다. 0으로 시작하는 여러 자리는 셸의 셈이 8진수로 읽고, 자리가 많으면 셈이 넘칩니다.
  # 그런 글을 셈에 넣으면 셸이 그 자리에서 글을 끝내기도 해서, 끝 기록과 남은 항목의 답이 오지 않습니다. 시작의 때와 지금의 때를 같은 법으로 봅니다.
  fqu_now=$(fq_now)
  case "$fqu_t0" in '' | *[!0-9]* | 0?* | ????????????????*) fqu_now= ;; esac
  case "$fqu_now" in '' | *[!0-9]* | 0?* | ????????????????*) fq_rec "up i=$fqu_n st=late z=1"; return ;; esac
  case "$((fqu_now - fqu_t0 + @TB@ > @TM@))" in 1) fq_rec "up i=$fqu_n st=late z=1"; return ;; esac
  # 파일을 다시 찾습니다. 찾지 못했거나, 실행할 수 있는 보통 파일이 아니거나, 실제 경로가 받은 것과 다르면 읽은 뒤에 바뀐 것입니다.
  fq_find "$fqu_n" "$fqu_ch"
  case "$fq_f" in '') fq_rec "up i=$fqu_n st=changed z=1"; return ;; esac
  [ -f "$fq_f" ] && [ -x "$fq_f" ] || { fq_rec "up i=$fqu_n st=changed z=1"; return; }
  fqu_r=$(fq_real "$fq_f")
  fqu_x=$(fq_x "$fqu_r")
  case "$fqu_x" in "$fqu_rh") ;; *) fq_rec "up i=$fqu_n st=changed z=1"; return ;; esac
  # --version을 다시 읽어, 표준 출력과 표준 오류를 따로 받은 두 낱말과 견줍니다. 상태는 견주지 않습니다. 받는 꼴이 아니면 바뀐 것으로 칩니다.
  fq_ver || { fq_rec "up i=$fqu_n st=changed z=1"; return; }
  case "$fqu_so" in "${4#x}") ;; *) fq_rec "up i=$fqu_n st=changed z=1"; return ;; esac
  case "$fqu_se" in "${5#x}") ;; *) fq_rec "up i=$fqu_n st=changed z=1"; return ;; esac
  # (npm) 쓸 npm을 정합니다. <P>/bin/npm이 실행할 수 있는 보통 파일이면 그것을 쓰고 <P>/bin을 PATH 맨 앞에 둡니다. node마다 npm이 따로 있는 장비에서 그 폴더의 것을 쓰게 하려는 것입니다.
  # PATH는 쌍점으로 폴더를 가르므로, 쌍점이 든 <P>의 bin 폴더는 PATH의 폴더 하나가 될 수 없습니다. 앞에 두면 다른 두 폴더(하나는 /로 시작하지 않는 것)가 됩니다.
  # 프로그램에 주는 PATH에는 절대 경로 폴더만 두므로, 그런 <P>에서는 <P>/bin/npm을 쓰지 않습니다.
  # <P>/bin/npm을 쓰지 않으면 읽은 PATH에서 프로그램을 찾는 규칙 그대로 npm을 찾고, PATH는 읽은 그대로 둡니다. 어디에도 없으면 돌리지 않습니다.
  # fq_find가 fq_f를 바꾸므로 옮겨 두었다가 되돌립니다. 올린 뒤의 --version은 위에서 찾은 fq_f를 다시 돌립니다.
  fqu_path="$FQ_PR" fqu_nw=- fqu_npm=
  case "$6" in
  2 | 3)
    fqu_pb="$fqu_p/bin"
    case "$fqu_pb" in *:*) fqu_pb= ;; esac
    if [ -n "$fqu_pb" ] && [ -f "$fqu_pb/npm" ] && [ -x "$fqu_pb/npm" ]; then
      fqu_npm="$fqu_pb/npm" fqu_path="$fqu_pb:$FQ_PR" fqu_nw=p
    else
      fqu_f="$fq_f"
      fq_find "$fqu_n" 6e706d
      fqu_npm="$fq_f"
      fq_f="$fqu_f"
      case "$fqu_npm" in '') fq_rec "up i=$fqu_n st=nonpm z=1"; return ;; esac
      fqu_nw=s
    fi
    ;;
  esac
  # 기록에 시작 줄을 붙여 씁니다. 명령을 돌리기 전에 써서, 이 맥이 먼저 끊기거나 이 글이 도는 중에 죽어도 장비에 흔적이 남습니다.
  # 줄은 "u1 s <nonce>-<번호> <때> <길> p <이름> <전 버전> <찍을 버전>"이고 칸 사이는 공백 하나입니다. 이름과 두 버전은 받은 16진 낱말 그대로 적고 풀지 않습니다.
  # 때는 장비의 시계가 답한 초입니다. 셈에 넣을 수 있는 수가 아니면 시계를 읽지 못한 것이라, 위의 윗값 걸음과 같이 이 항목을 시작하지 않습니다.
  # 줄바꿈까지 @LM@바이트를 넘는 줄은 쓰지 않습니다. 이름이 길어 줄이 넘치는 항목은 올리지 않습니다. 붙여 쓰기는 한 줄에 한 번이고, 쓰지 못하면 올리지 않습니다. 기록 없이 올리지 않습니다.
  # 붙여 쓰기가 실패하면 표시(fqu_nolog)를 세웁니다. 이 실행에서 그 표시가 이미 서 있으면 쓰지 않고 돌리지 않습니다.
  # 실패한 쓰기는 쓰다가 끊긴 줄을 기록의 끝에 남겼을 수 있습니다. 그 뒤에 붙인 시작 줄은 그 줄과 한 줄이 되어 읽히지 않으므로, 돌린 것이 기록에 없게 됩니다.
  # 줄이 길어서 쓰지 않은 것과 시계의 답이 수가 아니어서 쓰지 않은 것은 쓰기의 실패가 아니고, 표시를 세우지 않습니다.
  fqu_at=$(fq_now)
  case "$fqu_at" in '' | *[!0-9]* | 0?* | ????????????????*) fq_rec "up i=$fqu_n st=late z=1"; return ;; esac
  case "$fqu_nolog" in 1) fq_rec "up i=$fqu_n st=nolog z=1"; return ;; esac
  fqu_ls="u1 s $FQ_N-$fqu_n $fqu_at ${13} p ${11#x} ${12#x} ${7#x}"
  fqu_l="${#fqu_ls}"
  case "$((fqu_l + 1 > @LM@))" in 1) fq_rec "up i=$fqu_n st=nolog z=1"; return ;; esac
  { printf '%s\n' "$fqu_ls" >>"$FQ_LOG"; } 2>/dev/null || { fqu_nolog=1; fq_rec "up i=$fqu_n st=nolog z=1"; return; }
  # 명령 줄은 설치 방법 표의 두 줄과 예외의 한 줄입니다. 예외의 줄(3)은 3일 대기의 보안 예외로 고른 npm 전역 버전에만 쓰고, 2의 줄에 그 꾸러미를 나이 검사에서 빼는 낱말 하나가 더 붙습니다.
  # 그 낱말 뒤에는 위에서 다시 본 조각마다 같은 꼴의 낱말이 하나씩, 받은 차례로 붙습니다. 조각이 없으면 붙는 것이 없습니다. 이름 여럿을 낱말 하나에 싣는 쉼표 목록과 글롭은 쓰지 않습니다.
  # 셋 모두 코드의 표가 찍는 글을 그대로 옮긴 것이고, 시험이 표와 글자 그대로 같은지 봅니다. 인자를 다시 짓는 줄은 이 셋과 위에서 조각의 낱말을 돌리는 두 줄, 모두 다섯뿐입니다.
  # 앞의 낱말 13개는 여기서 버립니다. 시작 줄까지 다 쓴 뒤이고, 버리고 남는 것은 조각마다의 낱말뿐입니다(조각이 없으면 하나도 남지 않습니다). 방법 번호는 버리기 전에 옮겨 둡니다.
  # Claude 설치 프로그램은 찾은 링크가 아니라 위에서 다시 확인한 실제 경로의 파일을 돌립니다.
  # 모르는 방법 번호는 값을 다시 보는 걸음이 이미 막았지만 여기서도 막습니다. 인자를 다시 짓지 못한 채 돌리면 그때 남아 있는 낱말들이 명령과 인자가 됩니다.
  fqu_md="$6"
  shift 13
  case "$fqu_md" in
  1) set -- "$fqu_r" install "$fqu_vn" ;;
  2) set -- "$fqu_npm" install -g --prefix "$fqu_p" "--before=$fqu_t" --replace-registry-host=never -- "$fqu_pkg@$fqu_vn" ;;
  3) set -- "$fqu_npm" install -g --prefix "$fqu_p" "--before=$fqu_t" "--min-release-age-exclude=$fqu_pkg" "$@" --replace-registry-host=never -- "$fqu_pkg@$fqu_vn" ;;
  *) fq_rec "up i=$fqu_n st=bad z=1"; return ;;
  esac
  # 그 명령을 돌립니다. PATH는 위에서 정한 것이고, 제한은 @TU@초 뒤 TERM, 그 @TG@초 뒤 KILL입니다. 표준 입력은 글을 부르는 줄이 물려준 /dev/null입니다.
  # 출력은 표준 오류를 합쳐 앞에서 @OC@바이트까지만 16진수로 싣고, 상태는 :N:으로 같은 글에 섞어 싣습니다.
  # 명령이 @OC@바이트보다 많이 찍어도 읽기를 끝내지 않습니다. 읽는 쪽(fq_take)이 그 뒤의 글을 읽어 버리므로 명령은 끊기지 않고 끝까지 돕니다.
  # 윗값에서 읽기를 끝내면, 그 뒤에도 찍는 명령이 닫힌 파이프에 쓰다가 PIPE 신호나 쓰기 오류로 깔던 중에 죽습니다.
  # 명령이 끝나면 상태를 찍고, 이어서 같은 파이프에 끝 표시 줄(FQE와 이번 실행의 nonce)을 찍습니다. 읽는 쪽은 그 줄에서 끝나므로, 명령이 남긴 자식이 파이프를 쥐고 있어도 읽기가 끝납니다.
  # 끝 표시는 줄 하나로 찍고 앞에 줄바꿈을 두지 않습니다. 줄마다 쓰기를 따로 하는 셸에서는 줄바꿈으로 시작하는 표시가 두 번에 나뉘어 나가고, 파이프를 쥔 자식이 계속 찍으면 그 사이에 글이 끼어 읽는 쪽이 표시를 놓칩니다.
  # 끝 표시가 오지 않아도 읽는 쪽은 명령의 제한(@TU@초와 KILL까지의 @TG@초)에 5초를 더한 때에 스스로 끝납니다.
  fqu_o=$(
    {
      {
        fq_limit @TG@ @TU@ "$fqu_path" "$@" 2>&1
        printf ':%s:' "$?" >&4
        printf 'FQE%s\n' "$FQ_N"
      } | fq_take @OC@ $((@TU@ + @TG@ + 5)) "FQE$FQ_N" | tr -d '\000' | fq_hex
    } 4>&1
  )
  # 상태(:N:)를 떼어 냅니다. 남은 글이 받은 출력의 16진수입니다. 받는 꼴이 아니면 명령이 어떻게 끝났는지 알 수 없어 답하지 않습니다(받는 쪽에서는 결과를 모름입니다).
  case "$fqu_o" in *:*:*) ;; *) return ;; esac
  fqu_a="${fqu_o%%:*}"
  fqu_o="${fqu_o#*:}"
  fqu_cd="${fqu_o%%:*}"
  fqu_o="$fqu_a${fqu_o#*:}"
  case "$fqu_cd" in '' | *[!0-9]* | ????*) return ;; esac
  case "$fqu_o" in *[!0-9a-f]*) return ;; esac
  # 시간 제한 장치는 제한에 걸리면 124를 냅니다. 스스로 124로 끝난 명령은 가릴 수 없어 시간 초과로 읽힙니다.
  case "$fqu_cd" in 124) fqu_cd=t ;; esac
  # 올린 뒤 --version을 다시 읽습니다. 돌리는 파일은 위에서 찾은 fq_f이고 다시 찾지 않습니다.
  # 올린 뒤 첫 줄은 표준 출력에서 공백이 아닌 글자가 있는 첫 줄이고, 그런 줄이 없으면 표준 오류에서 같은 법으로 고릅니다. 그 줄의 앞 @LA@바이트를 16진수로 싣습니다. 없으면 빈 값입니다.
  fqu_af=
  fq_ver && fqu_af=$("$FQ_PERL" -e 'for (@ARGV) { for (split /\n/, pack("H*", $_)) { if (/[^ \t\r\013\014]/) { print unpack("H*", substr($_, 0, @LA@)); exit } } }' "$fqu_so" "$fqu_se" 2>/dev/null)
  case "$fqu_af" in *[!0-9a-f]*) fqu_af= ;; esac
  # 기록에 끝 줄을 붙여 씁니다. 결과를 찍기 전에 써서, 읽는 쪽이 사라졌어도 장비에 끝이 남습니다.
  # 줄은 "u1 e <nonce>-<번호> <때> <종료 코드나 t> <올린 뒤 첫 줄이나 ->"입니다. 올린 뒤 첫 줄은 위에서 고른 16진수이고, 없으면 -입니다. 프로그램이 찍은 다른 글은 적지 않습니다.
  # 시작 줄과 같은 법으로 씁니다. 때가 수가 아니거나 줄이 윗값을 넘으면 쓰지 않습니다. 쓰지 않았거나 쓰지 못해도 결과는 찍습니다.
  # 붙여 쓰기가 실패하면 시작 줄과 같이 표시(fqu_nolog)를 세워, 이 실행의 남은 항목을 올리지 않게 합니다. 이 항목의 답은 바뀌지 않습니다. 쓰지 않은 것은 실패가 아닙니다.
  fqu_at=$(fq_now)
  fqu_la="$fqu_af"
  case "$fqu_la" in '') fqu_la=- ;; esac
  fqu_le="u1 e $FQ_N-$fqu_n $fqu_at $fqu_cd $fqu_la"
  fqu_e=
  case "$fqu_at" in '' | *[!0-9]* | 0?* | ????????????????*) fqu_e=1 ;; esac
  fqu_l="${#fqu_le}"
  case "$((fqu_l + 1 > @LM@))" in 1) fqu_e=1 ;; esac
  case "$fqu_e" in '') { printf '%s\n' "$fqu_le" >>"$FQ_LOG"; } 2>/dev/null || fqu_nolog=1 ;; esac
  fq_rec "up i=$fqu_n st=ran code=$fqu_cd npm=$fqu_nw after=$fqu_af out=$fqu_o z=1"
}

fq_main() {
  FQ_P0=$PATH
  PATH=/usr/bin:/bin:/usr/sbin:/sbin
  LC_ALL=C LANG=C RUSTUP_AUTO_INSTALL=0
  export PATH LC_ALL LANG RUSTUP_AUTO_INSTALL
  # 첫 레코드 앞에 빈 줄을 하나 찍습니다. 셸 시작 파일이 줄바꿈 없이 찍은 글이 hello 줄 앞에 붙어 그 줄을 가리지 않게 합니다.
  printf '\n'
  cd "$HOME" 2>/dev/null || cd /
  if [ "$(printf 'a\000b' | head -c 3 | tr -d '\000' | fq_hex)" != 6162 ]; then
    fq_rec 'hello v=1 ok=0'
    exit 0
  fi
  FQ_PERL=$(command -v perl) FQ_TO=$(command -v timeout)
  if [ -n "$FQ_PERL" ] && "$FQ_PERL" -MPOSIX=setsid -e 'exit 0' 2>/dev/null; then
    FQ_LIM=perl
  elif [ -n "$FQ_TO" ] && "$FQ_TO" -k 1 5 true 2>/dev/null; then
    FQ_LIM=timeout
  else
    FQ_LIM=sh
  fi
  FQ_SH=${SHELL:-}
  if [ -z "$FQ_SH" ]; then
    fq_u=$(id -un 2>/dev/null)
    if [ -x /usr/bin/dscl ]; then
      FQ_SH=$(fq_limit 2 3 "$PATH" /usr/bin/dscl . -read "/Users/$fq_u" UserShell 2>/dev/null | sed -n 's/^UserShell: //p')
    elif command -v getent >/dev/null 2>&1; then
      FQ_SH=$(getent passwd "$fq_u" 2>/dev/null | awk -F: '{print $7; exit}')
    else
      FQ_SH=$(awk -F: -v u="$fq_u" '$1 == u {print $7; exit}' /etc/passwd 2>/dev/null)
    fi
  fi
  fq_rec "hello v=1 ok=1 lim=$FQ_LIM os=$(fq_x "$(uname -s)") home=$(fq_x "$HOME") realhome=$(fq_x "$(fq_real "$HOME")") shell=$(fq_x "$FQ_SH")"

  # 이름만 적은 프로그램은 대화형 로그인 셸의 PATH에서만 찾습니다. sh 꼴이 아닌 셸은 읽지 않습니다.
  # 읽지 못하면 대신 쓸 PATH가 없고, 경로를 적은 프로그램만 물려받은 PATH로 돌립니다.
  FQ_P=$FQ_P0 fq_src=none fq_i=unsupported
  case ${FQ_SH##*/} in
  sh | bash | zsh | dash | ksh | ksh93 | mksh | ash)
    fq_i=fail
    fq_v=$(fq_shpath -lic @TI@)
    if [ -n "$fq_v" ] && fq_hasabs "$fq_v"; then
      fq_i=ok fq_src=interactive FQ_P=$fq_v
    fi
    ;;
  esac
  # 프로그램에 주는 PATH는 절대 경로 폴더만 차례대로 둡니다.
  FQ_PR=
  fq_ifs=$IFS
  IFS=:
  set -f
  for fq_d in $FQ_P; do
    case $fq_d in /*) FQ_PR=${FQ_PR:+$FQ_PR:}$fq_d ;; esac
  done
  IFS=$fq_ifs
  set +f
  fq_rec "path src=$fq_src i=$fq_i"
  # 시작의 때입니다. 장비 하나의 윗값을 여기서부터 잽니다.
  fqu_t0=$(fq_now)

  # 올리기는 perl 갈래의 시간 제한 장치와 사용자 셸에서 읽은 PATH가 있어야 합니다. 없으면 아무것도 시작하지 않습니다. 대신 쓸 것은 없습니다.
  case "$FQ_LIM" in
  perl) ;;
  *)
    fq_rec 'dev st=noperl'
    fq_rec 'end n=0'
    return
    ;;
  esac
  case "$fq_i" in
  ok) ;;
  *)
    fq_rec 'dev st=nopath'
    fq_rec 'end n=0'
    return
    ;;
  esac

  # 신호는 무시하지 않고 처리기로 받습니다. 처리기는 표시 하나만 세웁니다. 무시로 두면 그 설정이 올리는 명령에 물려갑니다.
  # 신호를 받거나 읽는 쪽이 사라져도(PIPE) 글은 끝나지 않습니다. 돌던 항목은 끝 줄과 답까지 가고, 남은 항목은 시작하지 않고, 잠금을 풀고 끝 기록을 찍습니다.
  # 셸이 시작할 때 이미 무시로 물려받은 신호는 처리기로 바꿀 수 없어 그대로 무시됩니다.
  fqu_stop=
  trap 'fqu_stop=1' HUP INT QUIT TERM PIPE
  # 기록 줄의 붙여 쓰기가 실패한 때에 fq_up이 세우는 표시입니다. 선 뒤에는 이 실행의 남은 항목을 올리지 않습니다(st=nolog).
  fqu_nolog=

  # 상태 폴더와 두 파일을 봅니다. 윗폴더 둘은 없을 때만 만들고 권한은 물려받은 대로 둡니다. 상태 폴더는 없으면 그 계정만 쓰게 만들고, 링크가 아닌 폴더일 때만 권한을 그렇게 맞춥니다.
  # 두 파일은 링크면 안 되고(없는 곳을 가리키는 링크도), 있으면 보통 파일이어야 합니다. 하나라도 어긋나면 아무것도 시작하지 않습니다. 링크를 따라가 다른 곳에 만들거나 쓰지 않으려는 것입니다.
  # HOME이 /로 시작하지 않으면(빈 값도 그렇습니다) 아무것도 만들지도 보지도 않고 같은 답으로 끝냅니다. 이 글은 먼저 홈으로 옮겨 가므로, 상대 경로인 HOME은 그 뒤에 홈 안에서 다시 풀려 다른 폴더를 가리킵니다. 그대로 가면 상태 폴더와 두 파일이 홈 아래의 그 자리가 아닌 곳에 생깁니다.
  fqu_e=
  case "$HOME" in /*) ;; *) fqu_e=1 ;; esac
  case "$fqu_e" in
  '')
    [ -d "$HOME/.local" ] || mkdir "$HOME/.local" 2>/dev/null
    [ -d "$HOME/.local/state" ] || mkdir "$HOME/.local/state" 2>/dev/null
    [ -d "$FQ_DIR" ] || mkdir -m 700 "$FQ_DIR" 2>/dev/null
    [ -L "$FQ_DIR" ] && fqu_e=1
    [ -d "$FQ_DIR" ] || fqu_e=1
    ;;
  esac
  case "$fqu_e" in
  '')
    chmod 700 "$FQ_DIR" 2>/dev/null || fqu_e=1
    [ -L "$FQ_LOCK" ] && fqu_e=1
    [ -e "$FQ_LOCK" ] && [ ! -f "$FQ_LOCK" ] && fqu_e=1
    [ -L "$FQ_LOG" ] && fqu_e=1
    [ -e "$FQ_LOG" ] && [ ! -f "$FQ_LOG" ] && fqu_e=1
    ;;
  esac
  # 잠금 파일은 하위 셸에서 먼저 열어 봅니다. exec의 방향 바꾸기가 실패하면 셸이 그 자리에서 끝나 끝 기록도 찍지 못합니다.
  # 두 번 엽니다. 파일이 없으면 첫 번째가 만들면서 열고, 두 번째가 아래의 exec처럼 있는 파일을 다시 엽니다.
  # 소유자의 쓰기를 지우는 umask에서는 만들면서 여는 것만 되고, 그렇게 생긴 쓸 수 없는 파일을 다시 여는 것은 되지 않습니다.
  case "$fqu_e" in
  '')
    ( : >>"$FQ_LOCK" ) 2>/dev/null && ( : >>"$FQ_LOCK" ) 2>/dev/null || fqu_e=1
    ;;
  esac
  case "$fqu_e" in
  1)
    fq_rec 'dev st=nostate'
    fq_rec 'end n=0'
    return
    ;;
  esac

  # 잠금은 운영체제의 파일 잠금입니다. 잠금 파일을 서술자 9로 열어 두고, perl이 그 서술자에 기다리지 않는 잠금을 겁니다. 그 서술자를 쥔 프로세스가 모두 끝나면 운영체제가 풉니다.
  # 9를 쥐는 것은 이 글과 이 글이 띄운 것들입니다. 시간 제한 장치도 쥐므로, 이 글이 죽어도 올리는 명령이 도는 동안은 잠금이 남습니다. 올리는 명령과 그 자식은 쥐지 않습니다(시간 제한 장치가 닫아 줍니다).
  # 이 글의 프로세스 묶음 전체에 HUP, INT, QUIT, TERM 가운데 하나가 와서 시간 제한 장치까지 함께 죽어도, 그 신호를 무시하는 출력을 읽는 쪽(fq_take)이 9를 쥔 채 남습니다. 잠금은 명령의 출력이 닫힐 때까지(길어도 읽는 쪽의 제한까지) 남습니다.
  # KILL은 막지 못합니다. 묶음 전체가 KILL로 죽으면 올리는 명령은 제 세션에서 이어 돌고 잠금은 풀립니다. 그 사이에 시작한 다른 올리기가 같은 프로그램을 함께 올릴 수 있습니다.
  # 3과 4는 출력을 받는 꼴이 쓰고 시간 제한 장치가 제 쪽에서도 닫으므로 쓰지 않습니다.
  # 못 잡으면 다른 올리기가 돌고 있는 것으로 보고 기다리지 않고 끝냅니다(busy).
  exec 9>>"$FQ_LOCK"
  "$FQ_PERL" -e 'use Fcntl qw(:flock); open(F, ">>&=", 9) or exit 1; exit(flock(F, LOCK_EX | LOCK_NB) ? 0 : 1)' 2>/dev/null
  case "$?" in
  0) ;;
  *)
    exec 9>&-
    fq_rec 'dev st=busy'
    fq_rec 'end n=0'
    return
    ;;
  esac
  # 잡은 뒤, 새로 연 서술자로는 같은 잠금이 잡히지 않는지 한 번 봅니다. 잡히면 잠금이 듣지 않는 파일 시스템이라 아무것도 시작하지 않습니다(nolock). 새로 열지 못해도 같습니다.
  "$FQ_PERL" -e 'use Fcntl qw(:flock); open(F, ">>", $ARGV[0]) or exit 1; exit(flock(F, LOCK_EX | LOCK_NB) ? 1 : 0)' "$FQ_LOCK" 2>/dev/null
  case "$?" in
  0) ;;
  *)
    exec 9>&-
    fq_rec 'dev st=nolock'
    fq_rec 'end n=0'
    return
    ;;
  esac
  fq_rec 'dev st=locked'

  # 기록 파일이 윗값을 넘었으면 앞을 자릅니다. 잠금을 잡은 직후라 이번에 쓸 줄이 걸리지 않습니다. 임시 파일을 두지 않고, perl 프로세스 하나가 그 파일 안에서 합니다.
  # 파일의 끝에서 @LO@ × @LM@바이트까지만 읽습니다. 줄 수가 @LO@을 넘거나 크기가 @LO@ × @LM@바이트를 넘을 때만, 끝의 @LK@줄에서 첫 시작 줄부터를 파일의 처음에 한 번 쓰고 그 길이로 한 번 줄입니다.
  # 읽은 창이 파일의 처음부터가 아니면 창의 첫 줄은 잘린 줄일 수 있어 버립니다. 쓰기가 끝까지 가지 못했으면 간 데까지의 온전한 줄에서 줄입니다.
  # 기록의 끝이 줄바꿈이 아니면 줄바꿈 하나를 채웁니다. 붙여 쓰기가 줄 가운데에서 끊겼거나 손으로 고친 파일이 그렇습니다. 채우지 않으면 이번의 시작 줄이 파일의 마지막 줄 뒤에 붙어 한 줄이 되고, 기록의 꼴이 아닌 그 줄과 함께 이번 올리기의 시작이 기록에서 빠집니다.
  # 자르지 않을 때는 파일의 끝에 줄바꿈 하나를 붙여 쓰고(끝이 줄바꿈인 파일과 빈 파일에는 아무것도 쓰지 않습니다), 자를 때는 남기는 글의 끝에 채워 함께 씁니다. 어느 쪽이든 쓰기는 한 번입니다.
  # 쓰기와 줄이기 사이에 끊기지 않게 HUP, INT, TERM, PIPE를 무시합니다. 그 사이에 죽으면 뒤에 옛 줄의 조각이 남습니다.
  # 열지 못하거나 실패해도 멈추지 않습니다. 쓸 수 있는지는 항목의 시작 줄이 가립니다.
  "$FQ_PERL" -e '($o, $k, $m) = @ARGV[1 .. 3]; $SIG{$_} = "IGNORE" for qw(HUP INT TERM PIPE); open(L, "+<", $ARGV[0]) or exit; binmode L; $w = $o * $m; $z = -s L; $q = $z > $w ? $z - $w : 0; sysseek(L, $q, 0) or exit; $x = ""; while (length($x) < $w) { last unless sysread(L, $x, $w - length($x), length($x)) } @l = split(/^/, $x); shift @l if $q; unless ($q || @l > $o) { if (length($x) && substr($x, -1) ne "\n") { sysseek(L, 0, 2) or exit; syswrite(L, "\n") } exit } splice(@l, 0, @l - $k) if @l > $k; shift @l while @l && $l[0] !~ /^u1 s /; $t = join("", @l); $t .= "\n" if length($t) && substr($t, -1) ne "\n"; sysseek(L, 0, 0) or exit; $n = syswrite(L, $t); exit unless defined $n; $n = rindex(substr($t, 0, $n), "\n") + 1 if $n < length($t); truncate(L, $n)' "$FQ_LOG" @LO@ @LK@ @LM@ 2>/dev/null

  fqu_k=0
  fq_ups
  # 잠금을 풉니다. 이 글이 띄운 것 가운데 9를 쥔 것이 남아 있으면 그것이 끝날 때 풀립니다.
  exec 9>&-
  fq_rec "end n=$fqu_k"
}

# fq_ups: 올릴 항목의 줄들입니다. 줄마다 fq_up 하나이고, 받은 값은 이 몸 안에만 있습니다.
fq_ups() {
:
@UPS@}
</dev/null fq_main
exit 0
}
