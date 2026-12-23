# 가짜 개인 서버입니다. 진짜 서버 대신 e2e-fake-server.sh 가 잠깐 띄웠다가 지웁니다.
# Ubuntu 24.04 + sshd + git(떠 있는 것을 읽는 걸음이 부르는 진짜 git), 사용자 sysops. docker는 넣지 않습니다.
# 빌드: docker build --platform linux/amd64 -t system-ops-fake-server scripts/fake-server
FROM --platform=linux/amd64 ubuntu:24.04

RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends openssh-server git \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /run/sshd

# 사용자 sysops. 암호는 "*"(암호 로그인 불가)로 두어 계정이 잠기지 않게 합니다. (잠기면 sshd가 키 로그인도 거절)
RUN useradd --create-home --shell /bin/bash sysops \
    && usermod -p '*' sysops \
    && mkdir -p ~sysops/.ssh \
    && chmod 700 ~sysops/.ssh \
    && chown -R sysops:sysops ~sysops

# 암호 로그인 끔, 키 로그인만 허용.
RUN printf '%s\n' \
    'PasswordAuthentication no' \
    'KbdInteractiveAuthentication no' \
    'PermitRootLogin no' \
    'PubkeyAuthentication yes' \
    'AllowUsers sysops' \
    > /etc/ssh/sshd_config.d/10-sysops-e2e.conf

COPY entrypoint.sh /entrypoint.sh
RUN chmod 755 /entrypoint.sh

EXPOSE 22
ENTRYPOINT ["/entrypoint.sh"]
