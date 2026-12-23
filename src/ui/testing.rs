// 화면 서버의 올리기를 시험에서 켜는 곳입니다. 시험 빌드에만 있습니다.
// 올리는 글을 보내는 데까지 가는 시험은 이 도우미로만 켜고, 설정과 Edge는 이 도우미가 준 것만 씁니다.

use std::sync::Arc;

use super::AppState;
use crate::update::testing::Rig;

// 시험의 화면 서버가 받는 토큰과 포트입니다.
pub(super) const TOKEN: &str = "test-token-0123";
pub(super) const PORT: u16 = 4321;

// Rig의 임시 설정·데이터·홈으로 올리기를 켠 상태입니다. Edge는 rig.edge()의 것이라 홈은 임시 홈,
// 사용자 셸은 /bin/sh, ssh는 가짜입니다. 가짜 npm이 없으면 PATH의 진짜 npm이 잡힐 수 있어 거절합니다.
pub(super) fn armed(rig: &Rig) -> AppState {
    assert!(
        rig.home.join("bin/npm").is_file(),
        "armed: 가짜 npm이 없습니다"
    );
    let mut state = AppState::new(rig.cfg_path(), rig.data_dir(), rig.home.clone()).unwrap();
    state.token = TOKEN.to_string();
    state.port = PORT;
    // 이 상태로 점검을 불러도 개발자의 장비를 읽지 않는다.
    state.device = false;
    let edge = rig.edge();
    state.update_edge = Some(Arc::new(move || edge.clone()));
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn armed_gives_the_rig_edge_and_the_rig_paths() {
        let rig = Rig::new();
        rig.demo();
        let state = armed(&rig);
        assert_eq!(state.config_path, rig.cfg_path());
        assert_eq!(state.data_dir, rig.data_dir());
        assert_eq!(state.home, rig.home);
        assert_eq!((state.token.as_str(), state.port), (TOKEN, PORT));
        let edge = (state.update_edge.as_ref().unwrap())();
        let want = rig.edge();
        assert_eq!(edge.home, want.home);
        assert_eq!(edge.user_shell, want.user_shell);
        assert_eq!(edge.ssh, want.ssh);
    }

    #[test]
    #[should_panic(expected = "가짜 npm이 없습니다")]
    fn armed_refuses_a_rig_without_the_fake_npm() {
        let rig = Rig::new();
        std::fs::remove_file(rig.home.join("bin/npm")).unwrap();
        armed(&rig);
    }
}
