// 받아 오지 못한 까닭의 낱말입니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    Address,
    NoKey,
    OddPath,
    HostKey,
    Unreachable,
    Denied,
    NoBranch,
    Timeout,
    FirstSync,
    OddCopy,
    Git,
}

impl Reason {
    // 8.2 표의 글입니다. 줄의 괄호 안과 결과 project.sync-failed의 근거에 씁니다.
    pub fn text(self) -> &'static str {
        match self {
            Reason::Address => "받지 않는 주소 꼴",
            Reason::NoKey => "열쇠 파일이 없음",
            Reason::OddPath => "경로에 받지 않는 글자가 있음",
            Reason::HostKey => "호스트 열쇠를 모름",
            Reason::Unreachable => "닿지 못함",
            Reason::Denied => "권한 없음",
            Reason::NoBranch => "기준 가지가 원격에 없음",
            Reason::Timeout => "시간 넘김",
            Reason::FirstSync => "처음 받기는 사람이 합니다",
            Reason::OddCopy => "복사본의 자리가 폴더가 아님",
            Reason::Git => "git 오류",
        }
    }
}

// 표준 오류의 글에서 까닭을 가르는 표입니다. 위에서부터 먼저 맞는 줄의 낱말을 씁니다(줄의 차례가 아니라 표의 차례).
// git과 ssh가 찍는 대소문자 그대로 찾습니다.
const REASONS: [(Reason, &[&str]); 5] = [
    (
        Reason::HostKey,
        &[
            "Host key verification failed",
            "REMOTE HOST IDENTIFICATION HAS CHANGED",
        ],
    ),
    (
        Reason::Denied,
        &[
            "Permission denied",
            "Authentication failed",
            "Repository not found",
            "' not found",
            "does not appear to be a git repository",
            "returned error: 401",
            "returned error: 403",
            "returned error: 404",
            "terminal prompts disabled",
        ],
    ),
    (
        Reason::Unreachable,
        &[
            "Could not resolve host",
            "Could not resolve proxy",
            "Connection refused",
            "timed out",
            "No route to host",
            "Network is unreachable",
            "Host is down",
            "Failed to connect",
            "Connection closed",
            "Connection reset",
            "kex_exchange_identification",
            "unable to access",
        ],
    ),
    (
        Reason::NoBranch,
        &["couldn't find remote ref", "Couldn't find remote ref"],
    ),
    // 연결이 선 뒤에 끊겼거나 원격이 답 없이 끊은 때 남는 글입니다. 맨 뒤에 두어 위의 네 줄이 먼저 이깁니다.
    (
        Reason::Unreachable,
        &[
            "closed by remote host",
            "Broken pipe",
            "not responding",
            "unexpected disconnect",
            "early EOF",
            "RPC failed",
            "Could not read from remote repository",
            "expected flush after capabilities",
            "expected flush after ref listing",
            "hung up upon initial contact",
        ],
    ),
];

// 표준 오류의 글에서 낱말을 고릅니다. 글은 낱말을 고를 때만 보고 어디에도 옮기지 않습니다.
// 줄은 \n으로만 가르고, remote:로 시작하는 줄(원격이 고른 글)은 \r 뒤의 글까지 통째로 보지 않습니다.
// 위에서부터 먼저 맞는 표의 줄이고, 맞는 것이 없으면 Git입니다.
pub fn classify(stderr: &str) -> Reason {
    let own: Vec<&str> = stderr
        .split('\n')
        .filter(|line| !line.trim_start().starts_with("remote:"))
        .collect();
    let hit = |texts: &[&str]| {
        texts
            .iter()
            .any(|text| own.iter().any(|line| line.contains(text)))
    };
    REASONS
        .iter()
        .find(|(_, texts)| hit(texts))
        .map_or(Reason::Git, |(reason, _)| *reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: [(Reason, &str, &str); 11] = [
        (Reason::Address, "address", "받지 않는 주소 꼴"),
        (Reason::NoKey, "no-key", "열쇠 파일이 없음"),
        (Reason::OddPath, "odd-path", "경로에 받지 않는 글자가 있음"),
        (Reason::HostKey, "host-key", "호스트 열쇠를 모름"),
        (Reason::Unreachable, "unreachable", "닿지 못함"),
        (Reason::Denied, "denied", "권한 없음"),
        (Reason::NoBranch, "no-branch", "기준 가지가 원격에 없음"),
        (Reason::Timeout, "timeout", "시간 넘김"),
        (Reason::FirstSync, "first-sync", "처음 받기는 사람이 합니다"),
        (Reason::OddCopy, "odd-copy", "복사본의 자리가 폴더가 아님"),
        (Reason::Git, "git", "git 오류"),
    ];
    const DESIGNED: [(Reason, &[&str]); 5] = [
        (
            Reason::HostKey,
            &[
                "Host key verification failed",
                "REMOTE HOST IDENTIFICATION HAS CHANGED",
            ],
        ),
        (
            Reason::Denied,
            &[
                "Permission denied",
                "Authentication failed",
                "Repository not found",
                "' not found",
                "does not appear to be a git repository",
                "returned error: 401",
                "returned error: 403",
                "returned error: 404",
                "terminal prompts disabled",
            ],
        ),
        (
            Reason::Unreachable,
            &[
                "Could not resolve host",
                "Could not resolve proxy",
                "Connection refused",
                "timed out",
                "No route to host",
                "Network is unreachable",
                "Host is down",
                "Failed to connect",
                "Connection closed",
                "Connection reset",
                "kex_exchange_identification",
                "unable to access",
            ],
        ),
        (
            Reason::NoBranch,
            &["couldn't find remote ref", "Couldn't find remote ref"],
        ),
        (
            Reason::Unreachable,
            &[
                "closed by remote host",
                "Broken pipe",
                "not responding",
                "unexpected disconnect",
                "early EOF",
                "RPC failed",
                "Could not read from remote repository",
                "expected flush after capabilities",
                "expected flush after ref listing",
                "hung up upon initial contact",
            ],
        ),
    ];

    #[test]
    fn the_words_and_texts_are_the_designed_table() {
        for (reason, word, text) in TABLE {
            assert_eq!(
                (serde_json::to_string(&reason).unwrap(), reason.text()),
                (format!("\"{word}\""), text)
            );
            // 변형은 열하나뿐이다: 하나를 더하면 이 match가 지어지지 않는다.
            match reason {
                Reason::Address
                | Reason::NoKey
                | Reason::OddPath
                | Reason::HostKey
                | Reason::Unreachable
                | Reason::Denied
                | Reason::NoBranch
                | Reason::Timeout
                | Reason::FirstSync
                | Reason::OddCopy
                | Reason::Git => {}
            }
        }
    }

    #[test]
    fn the_words_round_trip_and_an_unknown_word_fails() {
        for (reason, word, _) in TABLE {
            assert_eq!(
                serde_json::from_str::<Reason>(&format!("\"{word}\"")).unwrap(),
                reason
            );
        }
        for text in [
            "\"Git\"",
            "\"no_key\"",
            "\"NoKey\"",
            "\"gone\"",
            "\"\"",
            "null",
            "3",
        ] {
            assert!(serde_json::from_str::<Reason>(text).is_err(), "{text}");
        }
    }

    #[test]
    fn each_marker_text_picks_its_reason() {
        assert_eq!(REASONS, DESIGNED);
        for (reason, texts) in DESIGNED {
            for text in texts {
                assert_eq!(
                    classify(&format!("fatal: {text}: demo\n")),
                    reason,
                    "{text}"
                );
            }
        }
        assert_eq!(classify("permission denied\n"), Reason::Git);
    } // 대소문자를 가린다

    #[test]
    fn the_first_matching_row_wins_and_the_rest_is_git() {
        // 줄의 차례가 아니라 표의 차례다.
        assert_eq!(
            classify(
                "Connection closed by 192.0.2.1 port 22\ngit@example.com: Permission denied (publickey).\n"
            ),
            Reason::Denied
        );
        assert_eq!(
            classify(
                "git@example.com: Permission denied (publickey).\nConnection closed by 192.0.2.1 port 22\n"
            ),
            Reason::Denied
        );
        assert_eq!(
            classify(
                "fatal: unable to access 'https://example.com/demo/demo-site.git/': The requested URL returned error: 403\n"
            ),
            Reason::Denied
        );
        assert_eq!(
            classify(
                "Permission denied\n@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @@@\n"
            ),
            Reason::HostKey
        );
        assert_eq!(
            classify("fatal: couldn't find remote ref refs/heads/demo\nConnection reset by peer\n"),
            Reason::Unreachable
        );
        // 연결이 선 뒤에 끊겼거나 원격이 답 없이 끊은 때 git이 남기는 글이다(팩을 받던 중의 셋, 답이 없을 때, 답의 앞머리와 목록에서, 요청을 보내다가).
        for text in [
            "fetch-pack: unexpected disconnect while reading sideband packet\nfatal: protocol error: bad pack header\n",
            "fetch-pack: unexpected disconnect while reading sideband packet\nfatal: early EOF\nfatal: fetch-pack: invalid index-pack output\n",
            "fetch-pack: unexpected disconnect while reading sideband packet\nfatal: error in sideband demultiplexer\n",
            "fatal: Could not read from remote repository.\n\nPlease make sure you have the correct access rights\nand the repository exists.\n",
            "fatal: expected flush after capabilities\n",
            "fatal: expected flush after ref listing\n",
            "fatal: the remote end hung up upon initial contact\n",
            "fatal: unable to write request to remote: Broken pipe\n",
        ] {
            assert_eq!(classify(text), Reason::Unreachable, "{text:?}");
        }
        // 가지가 없다는 줄이 함께 있으면 끊긴 글이 있어도 no-branch다(끊긴 글의 줄은 표의 맨 뒤다).
        assert_eq!(
            classify(
                "fatal: couldn't find remote ref refs/heads/demo\nfetch-pack: unexpected disconnect while reading sideband packet\n"
            ),
            Reason::NoBranch
        );
        // 저장소가 아닌 폴더, 받지 않은 객체, 이쪽의 git이 죽었을 때 원격도 찍는 글, 깨진 팩은 끊긴 것이 아니다.
        for text in [
            "",
            "\n",
            "fatal: bad object demo\n",
            "error: demo\n",
            "fatal: not a git repository (or any of the parent directories): .git\n",
            "error: object demo: missingCommitter: invalid format - expected 'committer' line\nfatal: fsck error in packed object\nfatal: fetch-pack: invalid index-pack output\n",
            "fatal: the remote end hung up unexpectedly\n",
            "error: inflate: data stream error (incorrect header check)\nfatal: packed object demo (stored in .git/objects/pack/pack-demo.pack) is corrupt\nfatal: the remote end hung up unexpectedly\n",
        ] {
            assert_eq!(classify(text), Reason::Git, "{text:?}");
        }
    }

    #[test]
    fn a_remote_line_cannot_pick_the_reason() {
        for text in [
            "remote: Host key verification failed\n",
            "remote: Permission denied\n",
            "remote: Host key verification failed\nremote: Permission denied\n",
            "remote:Permission denied",
            "  remote: Permission denied\n",
            "remote: ok\rPermission denied\n",
            "remote: Counting\rremote: Host key verification failed\r\n",
            "error: demo\nremote: Could not resolve host\nremote: couldn't find remote ref demo\n",
        ] {
            assert_eq!(classify(text), Reason::Git, "{text:?}");
        }
        // git과 ssh 자신의 줄은 remote: 줄 사이에 있어도 본다. remote라는 낱말이 들었다고 건너뛰지 않는다.
        assert_eq!(
            classify(
                "remote: Permission denied\nfatal: Could not resolve host: example.com\nremote: Host key verification failed\n"
            ),
            Reason::Unreachable
        );
        assert_eq!(
            classify("fatal: couldn't find remote ref refs/heads/demo\n"),
            Reason::NoBranch
        );
        assert_eq!(
            classify(
                "fatal: Could not read from remote repository.\nPermission denied (publickey).\n"
            ),
            Reason::Denied
        );
    }
}
