#!/bin/sh
# 컨테이너가 시작될 때 호스트 키를 만들고, 환경변수 ADMIN_PUBKEY(임시 관리자 공개 키)를 authorized_keys에 넣은 뒤 sshd를 띄웁니다.
set -eu

# sysops 의 홈 폴더 (경로를 적지 않고 계정 정보에서 읽습니다)
fake_home="$(getent passwd sysops | cut -d: -f6)"

ssh-keygen -A > /dev/null

if [ -z "${ADMIN_PUBKEY:-}" ]; then
  echo "ADMIN_PUBKEY 환경변수가 필요합니다" >&2
  exit 1
fi
printf '%s\n' "$ADMIN_PUBKEY" > "$fake_home/.ssh"/authorized_keys
chown sysops:sysops "$fake_home/.ssh"/authorized_keys
chmod 600 "$fake_home/.ssh"/authorized_keys

# -D: 앞에서 계속 실행(컨테이너가 끝나지 않게), -e: 로그를 stderr로
exec /usr/sbin/sshd -D -e
