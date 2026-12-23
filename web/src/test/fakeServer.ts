// 시험에서 쓰는 가짜 화면 서버입니다. fetch를 바꿔 끼워, 요청을 handle 함수가 답하게 합니다.
// 실제 네트워크로는 나가지 않습니다. 부른 요청은 calls에 "GET /api/reports" 모양으로 쌓입니다.
import { vi } from "vitest";
import type {
  CheckResponse,
  ConfigResponse,
  ItemSuggestionsResponse,
  ReportsResponse,
  StatusResponse,
  SuggestionsResponse,
} from "../types";
import { report } from "./fixtures";

// wait가 있으면 몸(body든 text든)을 그것이 풀린 뒤에 읽습니다. holdReply가 씁니다.
export type FakeReply = { status?: number; body?: unknown; text?: string; wait?: Promise<void> };
export type FakeHandler = (method: string, path: string, body: unknown) => FakeReply | undefined;

export const EMPTY_REPORTS: ReportsResponse = {
  personal: null,
  local: null,
  errors: [],
};
export const EMPTY_CONFIG: ConfigResponse = {
  projects: [],
  roots: [],
  notices: [],
  items: [],
  itemRoots: [],
  identity: { personalGithubLogins: [] },
  companyMarketplaces: [],
  claudeEnabled: true,
  devices: [],
  thisDevice: null,
  folderPicker: false,
  knownSources: [],
};
export const EMPTY_SUGGESTIONS: SuggestionsResponse = { candidates: [], missingRoots: [] };
export const EMPTY_ITEM_SUGGESTIONS: ItemSuggestionsResponse = {
  candidates: [],
  missingRoots: [],
  warnings: [],
};
// 프로젝트도 결과도 없는 점검 응답입니다.
export const EMPTY_CHECK: CheckResponse = {
  personal: report("personal"),
  local: report("local"),
  warnings: [],
};
export const IDLE_STATUS: StatusResponse = {
  checking: false,
  updating: false,
  personalAt: null,
  localAt: null,
};

// 처리하지 않은 요청에 답하는 기본값입니다. (빈 보고서·빈 설정·빈 추천·빈 항목 추천·점검 안 함·빈 점검 결과)
// 보고서가 비어 있으면 화면이 열릴 때 자동 점검을 한 번 부르므로, 점검도 진짜 서버처럼 빈 결과로 답합니다.
function defaultReply(method: string, path: string): FakeReply {
  if (method === "GET" && path === "/api/reports") return { body: EMPTY_REPORTS };
  if (method === "GET" && path === "/api/config") return { body: EMPTY_CONFIG };
  if (method === "GET" && path === "/api/suggestions") return { body: EMPTY_SUGGESTIONS };
  if (method === "GET" && path === "/api/item-suggestions") {
    return { body: EMPTY_ITEM_SUGGESTIONS };
  }
  if (method === "GET" && path === "/api/status") return { body: IDLE_STATUS };
  if (method === "POST" && path === "/api/check") return { body: EMPTY_CHECK };
  return { status: 404, body: { error: "없는 API입니다" } };
}

export function installFakeServer(handle: FakeHandler = () => undefined) {
  const calls: string[] = [];
  const tokens: (string | null)[] = [];
  const fetchMock = vi.fn(async (path: string, init: RequestInit = {}) => {
    const method = init.method ?? "GET";
    calls.push(`${method} ${path}`);
    tokens.push(new Headers(init.headers).get("X-System-Ops-Token"));
    const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
    const reply = handle(method, path, body) ?? defaultReply(method, path);
    const status = reply.status ?? 200;
    // 진짜 Response 대신 쓰는 작은 값입니다. api.ts는 ok·status·json()만 씁니다.
    // text는 날것의 몸입니다. 깨진 글이면 json()이 던져, 몸을 읽지 못한 답이 됩니다.
    return {
      ok: status >= 200 && status < 300,
      status,
      json: async () => {
        await reply.wait;
        return reply.text !== undefined ? JSON.parse(reply.text) : reply.body;
      },
    };
  });
  vi.stubGlobal("fetch", fetchMock);
  return { calls, tokens, fetchMock };
}

// 응답 하나를 시험이 풀 때까지 붙잡아 두는 틀입니다. (느린 서버를 흉내 냅니다)
// hold()를 부른 뒤 처음 오는 method path 요청은 handle이 정한 답을 그 자리에서 정해 두고, 본문은 release()를 부를 때 보냅니다.
// 본문을 body로 주든 text로 주든 똑같이 붙잡습니다.
export function holdReply(handle: FakeHandler, method: string, path: string) {
  let armed = false;
  let waiting: (() => void) | null = null;
  const holding: FakeHandler = (m, p, body) => {
    const reply = handle(m, p, body);
    if (!armed || m !== method || p !== path || reply === undefined) return reply;
    armed = false;
    return {
      ...reply,
      wait: new Promise<void>((resolve) => {
        waiting = resolve;
      }),
    };
  };
  return {
    handle: holding,
    hold: () => {
      armed = true;
    },
    // 붙잡아 둔 응답이 있는지
    held: () => waiting !== null,
    release: () => {
      waiting?.();
      waiting = null;
    },
  };
}
