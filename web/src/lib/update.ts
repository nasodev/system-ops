// 프로그램 표의 `올리기` 단추가 쓰는 계산과 글입니다. 페이지는 그리기만 하고, 상태는 state/useUpdates.ts가 듭니다.
import type { UpdateOutcome, UpdateRequest } from "../api";
import type { DeviceView, Scope, UpdateBranch } from "../types";
import { DEVICE_KIND_LABEL } from "./devices";
import type { ProgramRow } from "./programs";

// 화면의 글입니다(설계 7.6의 글자 그대로. PICKED_LATER만은 보안 예외의 설계 4.6절이 고친 글입니다).
export const UPDATE_LABEL = "올리기";
export const CONFIRM_TITLE = "프로그램 올리기";
export const PICKED_LATER =
  "나온 지 3일이 지난 가장 새 버전(급한 취약점을 고친 버전은 3일을 기다리지 않음). 누른 뒤에 정합니다";
export const RUNNING_TEXT =
  "올리는 중입니다. 몇 분 걸릴 수 있습니다. 이 탭을 닫아도 올리기는 계속 돕니다.";
export const OTHER_RUNNING_TITLE = "다른 올리기가 끝난 뒤에 누르세요";
export const WAIT_CHECK_TITLE = "점검이 끝난 뒤에 누르세요";
export const CHECK_WAITS_TITLE = "올리기가 끝난 뒤에 누르세요";
export const DONE_GUIDE = "표와 업데이트 기록은 지금 점검 뒤에 바뀝니다";
export const FAILED_GUIDE =
  "오류 글은 화면에 보이지 않습니다. 안내의 명령을 터미널에서 치면 보입니다";
export const UNKNOWN_GUIDE = "몇 분 뒤 지금 점검을 누르면 업데이트 기록에 보입니다";
export const LATE_TEXT = "올리지 못했습니다: 내부 오류";
export const LATE_GUIDE =
  "올리기가 시작된 뒤에 난 오류일 수 있습니다. 몇 분 뒤 지금 점검을 누르면 업데이트 기록에 보입니다. 점검이 그 장비를 읽었는데도 기록에 새 줄이 없으면 실행하지 않은 것입니다. 그 장비에 닿지 못했거나 읽지 못했으면 아직 알 수 없습니다";
export const LOST_TEXT =
  "결과를 받지 못했습니다. 몇 분 뒤 지금 점검을 누르면 업데이트 기록에 보입니다. 점검이 그 장비를 읽었는데도 기록에 새 줄이 없으면 실행하지 않은 것입니다. 그 장비에 닿지 못했거나 읽지 못했으면 아직 알 수 없습니다.";
export const UPDATING_NOTICE =
  "올리기가 이미 돌고 있습니다. 끝나면 지금 점검 뒤 업데이트 기록에 보입니다";
export const DISCONNECTED_NOTICE =
  "화면 서버와 끊겼습니다. 올리기가 시작됐다면 장비에서 계속 돕니다. system-ops ui를 다시 켜고 지금 점검을 누르면 업데이트 기록에 보입니다.";

// 확인 창에서 값이 없을 때의 글입니다.
const UNKNOWN = "알 수 없음";

// 장비의 구분마다 확인 창에 보일 낱말입니다.
const SCOPE_TEXT: Record<Scope, string> = { personal: "개인", company: "회사" };

// 결과의 갈래마다 서버의 글 뒤에 ` · `로 잇는 안내입니다. 없는 갈래는 서버의 글뿐입니다.
const RESULT_GUIDE: Partial<Record<UpdateBranch, string>> = {
  done: DONE_GUIDE,
  failed: FAILED_GUIDE,
  unknown: UNKNOWN_GUIDE,
};

// 줄 아래에 남는 결과·오류 글 하나입니다. role은 읽어 주는 방식이고, done은 결과가 `올림`일 때만 참입니다.
// tone은 그리는 꼴입니다. plain은 꾸밈 없는 글, blocked는 `하지 못함`, error는 붉은 오류 글입니다.
export type UpdateNote = {
  text: string;
  role: "status" | "alert";
  done: boolean;
  tone: "plain" | "blocked" | "error";
};

// 화면 쪽 올리기 상태입니다. 열쇠는 updateKey입니다.
export type UpdatesApi = {
  // 이 탭이 올리는 줄의 열쇠
  running: string | null;
  // 다른 곳에서 시작한 올리기를 따라가는 중
  following: boolean;
  // running !== null || following
  busy: boolean;
  // 줄마다 남은 결과·오류 글
  notes: ReadonlyMap<string, UpdateNote>;
  run: (target: UpdateRequest) => Promise<void>;
};

// 단추를 그리지 않는 화면과 시험이 넘기는 빈 값입니다.
export const NO_UPDATES: UpdatesApi = {
  running: null,
  following: false,
  busy: false,
  notes: new Map(),
  run: async () => {},
};

// 줄의 열쇠입니다. 같은 이름의 프로그램이 두 장비에 있어도 겹치지 않고, 이름과 장비의 글자가 섞여도 겹치지 않습니다.
export function updateKey(device: string, name: string): string {
  return JSON.stringify([device, name]);
}

// `올리기` 단추를 보일지입니다. 줄이 조건 1~3을 채웠고(row.update), 흐리게 그린 표가 아니고(조건 4),
// 이 화면에 그 줄의 `올림` 결과가 남아 있지 않을 때(조건 5)입니다.
export function showsUpdateButton(row: ProgramRow, dimmed: boolean, updates: UpdatesApi): boolean {
  return (
    row.update !== null &&
    !dimmed &&
    updates.notes.get(updateKey(row.update.device, row.name))?.done !== true
  );
}

// 줄 아래에 진행 줄이나 결과·오류 글이 있는지입니다. 그 줄이 도는 중이거나 남은 글이 있을 때 참입니다.
// 칸의 `—`와 그 아래 줄을 그릴지가 이 하나로 정해져 서로 어긋나지 않습니다.
export function hasUpdateLine(updates: UpdatesApi, key: string): boolean {
  return updates.running === key || updates.notes.has(key);
}

// 확인 창의 글입니다. lead는 첫 줄, rows는 이름과 값의 줄 셋, ending은 끝 줄입니다.
export type UpdateConfirm = {
  lead: string;
  rows: readonly (readonly [string, string])[];
  ending: string;
};

// 확인 창의 글을 짓습니다. device는 /api/config의 그 장비이고, 없으면 종류·구분·별칭이 알 수 없음입니다.
// 이름과 별칭이 로마자라 받침을 가릴 수 없어 조사는 `를`과 `로`로 둡니다.
export function updateConfirm(row: ProgramRow, device: DeviceView | undefined): UpdateConfirm {
  const name = device?.name ?? row.update?.device ?? UNKNOWN;
  const kind = device ? DEVICE_KIND_LABEL[device.kind] : UNKNOWN;
  const scope = device ? SCOPE_TEXT[device.scope] : UNKNOWN;
  return {
    lead: `${name}(${kind} · ${scope})의 ${row.name}를 올립니다.`,
    rows: [
      ["지금 깔린 버전", row.version ?? UNKNOWN],
      ["올릴 버전", PICKED_LATER],
      ["점검이 본 최신", row.latest ?? UNKNOWN],
    ],
    ending: device?.isThis
      ? "이 장비에서 바로 올립니다. 몇 분 걸릴 수 있습니다."
      : `ssh 별칭 ${device?.ssh ?? UNKNOWN}로 들어가 올립니다. 몇 분 걸릴 수 있습니다.`,
  };
}

// 끝 하나를 줄 아래의 글로 바꿉니다. 결과는 서버의 글에 안내를 잇고, 올림과 올리지 않음만 status입니다.
// 늦은 오류와 잃은 요청은 정해 둔 글, 거절은 서버의 글이고 모두 alert입니다.
// 꼴은 올림과 올리지 않음이 plain, 하지 못함이 blocked, 그 밖이 error라 셋이 달라 보입니다(설계 7.6).
export function updateNote(outcome: UpdateOutcome): UpdateNote {
  switch (outcome.kind) {
    case "result": {
      const { branch, text } = outcome.result;
      // 갈래 낱말로 안내를 찾을 때는 제 열쇠만 봅니다.
      const guide = Object.hasOwn(RESULT_GUIDE, branch) ? RESULT_GUIDE[branch] : undefined;
      const plain = branch === "done" || branch === "skipped";
      return {
        text: guide ? `${text} · ${guide}` : text,
        role: plain ? "status" : "alert",
        done: branch === "done",
        tone: plain ? "plain" : branch === "blocked" ? "blocked" : "error",
      };
    }
    case "late":
      return { text: `${LATE_TEXT} · ${LATE_GUIDE}`, role: "alert", done: false, tone: "error" };
    case "lost":
      return { text: LOST_TEXT, role: "alert", done: false, tone: "error" };
    case "refused":
      return { text: outcome.message, role: "alert", done: false, tone: "error" };
  }
}
