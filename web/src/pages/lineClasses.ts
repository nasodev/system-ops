// 화면 파일 여럿이 함께 쓰는 줄 글의 class입니다. 아무것도 가져오지 않아, 어느 파일이 가져와도 모듈 고리가 생기지 않습니다.

// 탭 내용의 작은 회색 글 한 줄입니다. 읽은 때와 그 아래의 알림이고, 표가 있으면 표 위에 놓입니다.
export const LINE_CLASS = "text-[13px] text-muted-foreground";

// 단추 아래의 글 꼴입니다. 낱말 사이에서 줄을 바꿉니다. 색은 아래의 둘이 붙입니다.
const BELOW_BUTTON_CLASS = "mt-1 max-w-[16rem] text-xs break-words whitespace-normal";
// 단추 아래의 오류 글입니다.
export const ERROR_CLASS = `${BELOW_BUTTON_CLASS} text-sev-urgent`;
// 올리기의 `하지 못함` 줄입니다. 오류 글과 같은 꼴에 색만 달라 `실패`와 달라 보입니다(설계 7.6).
export const BLOCKED_CLASS = `${BELOW_BUTTON_CLASS} text-sev-high`;
