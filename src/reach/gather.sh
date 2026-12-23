{
# system-ops gather v1. 장비에 파일을 두지 않습니다. 그 계정의 셸 시작 파일과 등록한 프로그램의 --version은 돕니다. /bin/sh -s의 표준 입력으로 들어가며, 고정된 글에 nonce와 항목 줄을 채워 만듭니다.
# 글 전체가 한 묶음입니다. 첫 줄 {에서 열고 마지막 줄 }에서 닫습니다. 셸은 닫는 }를 읽기 전에는 묶음 안의 아무것도 돌리지 않으므로, 닫는 }가 와야 무엇이든 실행되고 그 앞에서 잘린 글은 아무것도 돌리지 않습니다. 묶음이 없으면 맨 위의 줄이 낱말의 가운데에서 끊길 때, 그 조각(f, fq)과 이름이 같은 프로그램이 장비의 PATH에 있으면 그 프로그램이 돕니다. 묶음 안에서는 함수를 먼저 정의하고 끝에서 한 번만 부릅니다.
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

# fq_item INDEX HEX: 등록한 프로그램 하나를 봅니다. 글은 이름, 절대 경로, ~/… 가운데 하나이고 셸이 풀어 읽지 않습니다.
fq_item() {
  fq_k=$((fq_k + 1))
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
  fq_fr="file=$(fq_x "$fq_f") real=$(fq_x "$(fq_real "$fq_f")")"
  [ -f "$fq_f" ] && [ -x "$fq_f" ] || { fq_rec "item i=$1 st=notexec $fq_fr"; return; }
  # --version을 한 번 돌립니다. 표준 출력은 16진수(0-9a-f)로, 표준 오류는 16진수를 g-v로 옮겨, 상태는 :N:으로 섞어 싣습니다.
  # 0 바이트를 덧붙이므로 프로그램의 자식이 파이프를 쥐고 있어도 두 읽기가 끝납니다.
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
  fq_rec "item i=$1 st=ran $fq_fr mix=$fq_mix"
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

  fq_k=0
  fq_items
  fq_deploy
  fq_uplog
  fq_rec "end n=$fq_k"
}
@DEPLOY@
@UPLOG@
fq_items() {
:
@ITEMS@}
</dev/null fq_main
exit 0
}
