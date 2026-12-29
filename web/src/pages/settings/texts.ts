// 등록 화면의 구역들이 함께 쓰는 글입니다.
export const NO_REMOTE = "(원격 없음)";
// 프로젝트 양식과 수정 대화상자의 "떠 있는 곳" 칸 아래에 보이는 풀이입니다.
export const DEPLOYED_HINT =
  "클라우드 컨테이너는 장비로 등록하지 않은 곳에 떠 있을 때 고릅니다. system-ops는 그곳을 읽지 않습니다. 등록한 서버 안에서 docker로 도는 프로젝트는 그 서버를 고르세요.";
export const BASE_PLACEHOLDER = "비우면 원격의 기본 가지를 씁니다";

// 장비 항목의 새 양식과 수정 대화상자가 함께 쓰는 칸 이름표입니다.
export const REMOTE_LABEL = "원격 이름 (없으면 origin)";
export const COMMAND_LABEL = "명령 (없으면 이름)";
export const SOURCE_LABEL = "최신을 읽는 곳 (선택)";
export const SOURCE_PLACEHOLDER = "github:example/demo-tool";
export const FOLDER_PLACEHOLDER = "~/tools/demo-tools";

// 항목 수정 대화상자에서 프로그램의 업데이트 방식 아래에 보이는 풀이입니다. 업데이트 방식은 화면에서 바꾸지 않습니다.
export const OPINION_TEXT =
  "자동 업데이트면 봇이 급한지와 언제 올릴지를 정해 깝니다. 올려도 됨으로 두면 system-ops update --allowed와 프로그램 관리 화면의 올리기 단추도 이 항목을 올립니다. 안내만이면 봇은 알리기만 합니다. 언어 런타임은 적지 않으면 안내만이고, --update auto로 두면 봇이 올립니다. --update never로 잠그면 system-ops의 명령도 올리지 않습니다. 업데이트 방식은 터미널에서만 바꿉니다. 올려도 됨을 켤 때 터미널에 찍히는 장비와 들어가는 길이 맞는지 확인하세요. 터미널에서 직접 시킨 업데이트는 잠금만 아니면 이 값과 상관없이 됩니다. 올려도 됨인 항목은 화면 토큰을 가진 쪽도 아무 때나 올리게 할 수 있습니다.";
