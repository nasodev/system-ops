// 화면 서버(/api)를 부르는 함수입니다. 모든 요청에 X-System-Ops-Token 머리글을 붙입니다.
// 토큰은 처음 여는 주소의 `#token=…`에서 읽어 sessionStorage(이 탭에서만 남는 저장소)에 둡니다.

import type {
  DeviceKind,
  ItemKind,
  ProjectKind,
  Scope,
  UpdateBranch,
  UpdateResponse,
} from "./types";

const TOKEN_KEY = "system-ops-token";
const TOKEN_HEADER = "X-System-Ops-Token";

export const NO_TOKEN_MESSAGE = "터미널에 나온 화면 주소로 다시 열어 주세요";
const NETWORK_MESSAGE =
  "화면 서버에 연결하지 못했습니다. 터미널에서 system-ops ui가 켜져 있는지 확인하세요";
const BAD_RESPONSE_MESSAGE = "서버 응답을 읽지 못했습니다";
export const UNKNOWN_ERROR = "알 수 없는 오류가 났습니다";

// 서버가 돌려준 오류입니다. message는 서버의 한국어 문구 그대로입니다.
// status: HTTP 상태 코드. 서버에 닿지 못했으면 0, 토큰이 없으면 401입니다.
// unread: 응답은 왔으나 몸을 JSON으로 읽지 못했으면 참입니다.
export class ApiError extends Error {
  readonly status: number;
  readonly unread: boolean;

  constructor(status: number, message: string, unread = false) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.unread = unread;
  }
}

// 사생활 보호 모드 등에서 sessionStorage가 막히면, 이 탭의 메모리에만 둡니다.
let memoryToken: string | null = null;

// 주소의 `#token=…`을 읽어 저장하고, 주소에서는 지웁니다. 읽었으면 true입니다.
// (history.replaceState: 새로고침이나 방문 기록 없이 주소만 바꿉니다. 그래서 hashchange도 생기지 않습니다)
export function captureTokenFromHash(): boolean {
  const token = new URLSearchParams(location.hash.slice(1)).get("token");
  if (!token) return false;
  try {
    sessionStorage.setItem(TOKEN_KEY, token);
  } catch {
    // 저장소가 막혀도 메모리의 토큰으로 계속합니다.
    memoryToken = token;
  }
  history.replaceState(null, "", location.pathname + location.search);
  return true;
}

export function getToken(): string | null {
  try {
    return sessionStorage.getItem(TOKEN_KEY);
  } catch {
    return memoryToken;
  }
}

// 요청 하나를 보내고 JSON을 돌려줍니다. 실패하면 ApiError를 던집니다.
async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const token = getToken();
  if (!token) throw new ApiError(401, NO_TOKEN_MESSAGE);

  const headers = new Headers({ [TOKEN_HEADER]: token, Accept: "application/json" });
  if (body !== undefined) headers.set("Content-Type", "application/json");

  let response: Response;
  try {
    response = await fetch(path, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      cache: "no-store",
    });
  } catch {
    throw new ApiError(0, NETWORK_MESSAGE);
  }

  // 204(내용 없음)는 본문이 없습니다. (삭제, 훑는 폴더·개인 계정 바꾸기)
  if (response.status === 204) return undefined as T;

  let data: unknown;
  try {
    data = await response.json();
  } catch {
    throw new ApiError(response.status, BAD_RESPONSE_MESSAGE, true);
  }
  if (!response.ok) {
    throw new ApiError(
      response.status,
      errorText(data) ?? `요청이 실패했습니다 (${response.status})`,
    );
  }
  return data as T;
}

// 서버 오류 본문 `{ "error": "…" }`에서 글을 꺼냅니다.
function errorText(data: unknown): string | null {
  if (typeof data === "object" && data !== null && "error" in data) {
    const error = (data as { error: unknown }).error;
    if (typeof error === "string") return error;
  }
  return null;
}

// <T>: 돌려받을 JSON의 모양입니다. web/src/types의 응답 타입을 넣어 씁니다. 예: apiGet<ReportsResponse>("/api/reports")
export function apiGet<T>(path: string): Promise<T> {
  return request<T>("GET", path);
}

// 아직 끝나지 않은 apiSend(저장과 점검)의 수입니다. 화면이 다시 보일 때 설정을 조용히 다시 읽을지 가르는 데 씁니다.
let sending = 0;

export function sendsInFlight(): number {
  return sending;
}

// 성공하든 실패하든 답이 오면 수를 되돌립니다. (apiGet은 세지 않습니다)
export async function apiSend<T>(
  method: "POST" | "PUT" | "DELETE",
  path: string,
  body?: unknown,
): Promise<T> {
  sending += 1;
  try {
    return await request<T>(method, path, body);
  } finally {
    sending -= 1;
  }
}

// POST /api/check 본문입니다. 서버의 CheckBody(src/ui/api.rs)와 같은 모양이며, 모두 생략할 수 있습니다.
// (요청 본문 타입은 ts-rs로 내보내지 않아 여기 적습니다)
export type CheckRequest = {
  projects?: string[];
  offline?: boolean;
};

// POST /api/update 본문입니다. 서버는 이 세 칸 말고는 거절합니다(설계 7.1).
export type UpdateRequest = { device: string; kind: ItemKind; name: string };

// POST /api/update의 끝입니다. apiUpdate가 이 넷 가운데 하나로 가릅니다.
// result: 결과 한 줄을 받음. late: 200인데 몸이 error만 있는 꼴(올리기가 시작된 뒤에 난 안쪽 오류).
// lost: 서버에 닿지 못했거나, 상태와 상관없이 몸을 읽지 못했거나, 200인데 두 꼴 어느 것도 아님.
// refused: 200이 아닌 답 가운데 몸을 읽은 것(서버의 상태와 글).
export type UpdateOutcome =
  | { kind: "result"; result: UpdateResponse }
  | { kind: "late" }
  | { kind: "lost" }
  | { kind: "refused"; status: number; message: string };

// 결과의 갈래 낱말 다섯입니다. 그 밖의 낱말은 결과로 읽지 않습니다.
const UPDATE_BRANCH: Record<UpdateBranch, true> = {
  done: true,
  skipped: true,
  blocked: true,
  failed: true,
  unknown: true,
};

// 프로그램 하나를 올리라고 보내고 그 끝을 돌려줍니다. 던지지 않습니다.
// apiSend로 보내 머리글과 보내는 수 세기가 다른 저장·점검과 같습니다. 그래서 요청이 열린 몇 분 동안은
// 화면이 다시 보일 때의 조용한 다시 읽기가 꺼집니다(점검이 도는 동안 읽지 않는 것과 같은 뜻입니다).
// 서버는 결과 앞에 공백을 흘려 보내고, response.json()은 그 공백을 그대로 건너 읽습니다.
export async function apiUpdate(body: UpdateRequest): Promise<UpdateOutcome> {
  let data: unknown;
  try {
    data = await apiSend<unknown>("POST", "/api/update", body);
  } catch (e) {
    if (!(e instanceof ApiError) || e.status === 0 || e.unread) return { kind: "lost" };
    return { kind: "refused", status: e.status, message: e.message };
  }
  return updateOutcomeOf(data);
}

// 200의 몸을 가릅니다. 낱말은 제 열쇠만 봅니다(constructor 같은 낱말에 속지 않습니다).
// 결과에는 error 칸이 없습니다(설계 7.5). 그래서 error가 다른 칸과 함께 있는 몸은 잃은 요청입니다.
function updateOutcomeOf(data: unknown): UpdateOutcome {
  if (typeof data !== "object" || data === null || Array.isArray(data)) return { kind: "lost" };
  const fields = data as Record<string, unknown>;
  if (Object.hasOwn(fields, "error")) {
    return typeof fields.error === "string" && Object.keys(fields).length === 1
      ? { kind: "late" }
      : { kind: "lost" };
  }
  // 결과의 칸은 branch와 text 둘뿐입니다(설계 7.1). 칸이 더 붙은 몸은 결과로 읽지 않습니다.
  if (Object.keys(fields).length !== 2) return { kind: "lost" };
  const branch = Object.hasOwn(fields, "branch") ? fields.branch : undefined;
  const text = Object.hasOwn(fields, "text") ? fields.text : undefined;
  return isUpdateBranch(branch) && typeof text === "string"
    ? { kind: "result", result: { branch, text } }
    : { kind: "lost" };
}

function isUpdateBranch(value: unknown): value is UpdateBranch {
  return typeof value === "string" && Object.hasOwn(UPDATE_BRANCH, value);
}

// POST /api/items 본문입니다. 서버의 AddItemBody(src/ui/items.rs)와 같은 모양(camelCase)입니다.
// 서버는 모르는 필드와, 종류에 맞지 않는 칸(프로그램의 scope, 도구가 아닌 것의 path·remote, 프로그램이 아닌 것의 command·source)을 거절합니다.
// 그래서 그 종류에 쓰는 칸만 담고, 쓰지 않는 값은 생략합니다.
export type AddItemRequest = {
  kind: ItemKind;
  // 도구는 없으면 폴더 이름입니다. 그 밖의 종류는 꼭 있어야 합니다.
  name?: string;
  scope?: Scope;
  // 도구의 폴더와, 견줄 원격의 이름입니다.
  path?: string;
  remote?: string;
  // 프로그램의 실행 명령과 최신을 읽는 곳입니다.
  command?: string;
  source?: string;
  // 항목이 있는 장비입니다. 없으면 이 장비입니다.
  device?: string;
};

// PUT /api/items?device=…&kind=…&name=… 본문입니다. 생략한 칸은 그대로 두고, command·source가 null이면 지웁니다.
// 종류에 맞지 않는 칸은 null이라도 거절되므로 보내지 않습니다.
export type EditItemRequest = {
  scope?: Scope;
  path?: string;
  remote?: string;
  command?: string | null;
  source?: string | null;
};

// POST /api/item-suggest/hidden 본문입니다. key는 후보의 key 칸 그대로입니다. (빼는 요청은 본문 없이 ?kind=…&key=…를 씁니다)
export type HideItemRequest = {
  kind: ItemKind;
  key: string;
};

// POST /api/projects 본문입니다. 서버의 AddProjectBody(src/ui/registration.rs)와 같은 모양(camelCase)입니다.
// 폴더(path)가 있으면 원격 주소는 폴더에서 읽으므로 remote는 폴더 없이 등록할 때만 보냅니다.
// 서버는 모르는 필드가 있으면 거절하므로(deny_unknown_fields), 여기 적은 필드만 보냅니다. 쓰지 않는 값은 생략합니다.
export type AddProjectRequest = {
  path?: string;
  remote?: string;
  remoteName?: string;
  name?: string;
  scope: Scope;
  kind?: ProjectKind;
  // 프로젝트가 떠 있는 곳입니다. `container`나 등록한 서버 이름입니다.
  deployed?: string;
  // 점검이 읽을 기준 가지입니다. 원격 이름을 붙이지 않은 이름이고, 받아 둔 가지여야 합니다.
  base?: string;
};

// PUT /api/projects/{name} 본문입니다. 생략한 칸은 그대로 두고, kind가 null이면 종류를, deployed가 null이면 떠 있는 곳을, base가 null이면 기준 가지를 지웁니다.
export type EditProjectRequest = {
  name?: string;
  scope?: Scope;
  path?: string;
  kind?: ProjectKind | null;
  reread?: boolean;
  deployed?: string | null;
  base?: string | null;
};

// POST /api/devices 본문입니다. 서버의 AddDeviceBody(src/ui/devices.rs)와 같은 모양(camelCase)입니다.
// this가 true면 이 장비로 정합니다. ssh는 그 장비에 들어갈 ssh 별칭이고, 빈 글은 적지 않은 것입니다.
export type AddDeviceRequest = {
  name: string;
  kind: DeviceKind;
  scope: Scope;
  this?: boolean;
  ssh?: string;
};

// PUT /api/devices/{name} 본문입니다. 생략한 칸은 그대로 두고, this가 true면 이 장비로 정합니다.
// ssh가 null이면 ssh 별칭을 지웁니다.
export type EditDeviceRequest = {
  name?: string;
  kind?: DeviceKind;
  scope?: Scope;
  this?: boolean;
  ssh?: string | null;
};

// POST /api/suggest/roots, /api/suggest/hidden, /api/item-suggest/roots 본문입니다. (빼는 요청은 본문 없이 ?path=…를 씁니다)
export type PathRequest = {
  path: string;
};

// POST /api/pick-folder 본문입니다. start는 창이 처음 보일 폴더로 쓸, 칸에 지금 적힌 글입니다. (비어도 됩니다)
export type PickFolderRequest = {
  start?: string;
};

// POST /api/identity/logins 본문입니다.
export type LoginRequest = {
  login: string;
};

// 오류를 화면에 보일 한국어 문구로 바꿉니다. 서버의 문구는 그대로 두고, 그 밖의 오류는 일반 문구입니다.
export function errorMessage(e: unknown): string {
  return e instanceof ApiError ? e.message : UNKNOWN_ERROR;
}
