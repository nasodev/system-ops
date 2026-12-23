import { afterEach, describe, expect, it, vi } from "vitest";
import {
  ApiError,
  NO_TOKEN_MESSAGE,
  apiGet,
  apiSend,
  apiUpdate,
  captureTokenFromHash,
  getToken,
  sendsInFlight,
} from "./api";

// fetch를 모의로 바꿉니다. 실제 네트워크로는 나가지 않습니다.
function mockFetch(status: number, body: unknown) {
  const fn = vi.fn(
    async () => new Response(body === undefined ? null : JSON.stringify(body), { status }),
  );
  vi.stubGlobal("fetch", fn);
  return fn;
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("token", () => {
  it("moves #token from the address into sessionStorage and clears the hash", () => {
    history.replaceState(null, "", "/?x=1#token=abc123");
    expect(captureTokenFromHash()).toBe(true);
    expect(location.hash).toBe("");
    expect(location.search).toBe("?x=1");
    expect(getToken()).toBe("abc123");
    // 해시가 지워진 뒤에도 sessionStorage에서 읽습니다.
    expect(captureTokenFromHash()).toBe(false);
    expect(getToken()).toBe("abc123");
  });

  it("ignores a page hash such as #projects", () => {
    history.replaceState(null, "", "/#projects");
    expect(captureTokenFromHash()).toBe(false);
    expect(location.hash).toBe("#projects");
    expect(getToken()).toBeNull();
  });
});

describe("apiGet / apiSend", () => {
  it("sends the token header and returns the JSON", async () => {
    sessionStorage.setItem("system-ops-token", "tok");
    const fetch = mockFetch(200, { ok: true });
    await expect(apiGet<{ ok: boolean }>("/api/health")).resolves.toEqual({ ok: true });
    const [path, init] = fetch.mock.calls[0] as unknown as [string, RequestInit];
    expect(path).toBe("/api/health");
    expect(new Headers(init.headers).get("X-System-Ops-Token")).toBe("tok");
  });

  it("sends a JSON body with POST", async () => {
    sessionStorage.setItem("system-ops-token", "tok");
    const fetch = mockFetch(200, { done: 1 });
    await apiSend("POST", "/api/check", { offline: true });
    const [, init] = fetch.mock.calls[0] as unknown as [string, RequestInit];
    expect(init.method).toBe("POST");
    expect(init.body).toBe('{"offline":true}');
    expect(new Headers(init.headers).get("Content-Type")).toBe("application/json");
  });

  it("returns undefined for 204", async () => {
    sessionStorage.setItem("system-ops-token", "tok");
    mockFetch(204, undefined);
    await expect(apiSend("DELETE", "/api/items?kind=program&name=demo")).resolves.toBeUndefined();
  });

  it("throws the server's Korean error text with the status", async () => {
    sessionStorage.setItem("system-ops-token", "tok");
    mockFetch(409, { error: "이미 점검 중입니다" });
    const error = await apiSend("POST", "/api/check", {}).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).status).toBe(409);
    expect((error as ApiError).message).toBe("이미 점검 중입니다");
  });

  it("does not call the server without a token", async () => {
    const fetch = mockFetch(200, {});
    const error = await apiGet("/api/reports").catch((e: unknown) => e);
    expect(fetch).not.toHaveBeenCalled();
    expect((error as ApiError).status).toBe(401);
    expect((error as ApiError).message).toBe(NO_TOKEN_MESSAGE);
    expect(NO_TOKEN_MESSAGE).toBe("터미널에 나온 화면 주소로 다시 열어 주세요");
  });

  it("turns a network failure into a Korean error", async () => {
    sessionStorage.setItem("system-ops-token", "tok");
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))),
    );
    const error = await apiGet("/api/status").catch((e: unknown) => e);
    expect((error as ApiError).status).toBe(0);
    expect((error as ApiError).message).toBe(
      "화면 서버에 연결하지 못했습니다. 터미널에서 system-ops ui가 켜져 있는지 확인하세요",
    );
  });

  it("sendsInFlight counts a send until it settles, also when it fails", async () => {
    sessionStorage.setItem("system-ops-token", "tok");
    let finish: (reply: Response) => void = () => {};
    vi.stubGlobal(
      "fetch",
      vi.fn(() => new Promise<Response>((resolve) => (finish = resolve))),
    );
    const sending = apiSend("POST", "/api/check", {});
    expect(sendsInFlight()).toBe(1);
    finish(new Response(JSON.stringify({}), { status: 200 }));
    await sending;
    expect(sendsInFlight()).toBe(0);

    mockFetch(400, { error: "프로젝트를 찾을 수 없습니다: demo" });
    await expect(apiSend("DELETE", "/api/items?kind=program&name=demo")).rejects.toThrow(ApiError);
    expect(sendsInFlight()).toBe(0);

    vi.stubGlobal(
      "fetch",
      vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))),
    );
    await expect(apiSend("PUT", "/api/devices/demo-mini", {})).rejects.toThrow();
    expect(sendsInFlight()).toBe(0);

    // apiGet은 세지 않습니다.
    vi.stubGlobal(
      "fetch",
      vi.fn(() => new Promise<Response>(() => {})),
    );
    void apiGet("/api/config");
    expect(sendsInFlight()).toBe(0);
  });
});

describe("apiUpdate", () => {
  const BODY = { device: "demo-mini", kind: "program", name: "claude" } as const;
  const DONE = { branch: "done", text: "2.1.97 → 2.1.98 올림" };
  // 몸을 날것의 글 그대로 답합니다. (흘리는 몸의 앞 공백, 끝의 JSON 전에 끊긴 몸)
  function mockText(status: number, text: string) {
    const fn = vi.fn(async () => new Response(text, { status }));
    vi.stubGlobal("fetch", fn);
    return fn;
  }

  it("apiUpdate reads a body with leading spaces as the result", async () => {
    sessionStorage.setItem("system-ops-token", "tok");
    const fetch = mockText(200, `   ${JSON.stringify(DONE)}`);
    await expect(apiUpdate(BODY)).resolves.toEqual({ kind: "result", result: DONE });
    const [path, init] = fetch.mock.calls[0] as unknown as [string, RequestInit];
    expect([path, init.method, init.body]).toEqual([
      "/api/update",
      "POST",
      '{"device":"demo-mini","kind":"program","name":"claude"}',
    ]);
    expect(new Headers(init.headers).get("X-System-Ops-Token")).toBe("tok");
    expect(sendsInFlight()).toBe(0);
  });

  it("apiUpdate tells the late error shape from a result", async () => {
    sessionStorage.setItem("system-ops-token", "tok");
    mockText(200, '  {"error":"올리지 못했습니다: 내부 오류"}');
    await expect(apiUpdate(BODY)).resolves.toEqual({ kind: "late" });
  });

  it("apiUpdate calls a failed fetch and an unreadable 200 body lost", async () => {
    sessionStorage.setItem("system-ops-token", "tok");
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))),
    );
    await expect(apiUpdate(BODY)).resolves.toEqual({ kind: "lost" });
    for (const text of [
      '   {"branch":"do',
      '{"ok":true}',
      '{"branch":"brand-new","text":"x"}',
      '{"branch":"done"}',
      '{"error":"x","branch":"done","text":"y"}',
      // 프로토타입에서 온 낱말은 갈래가 아닙니다.
      '{"branch":"constructor","text":"x"}',
      '{"branch":"__proto__","text":"x"}',
      '{"branch":"toString","text":"x"}',
      '{"error":1}',
      '{"branch":"done","text":1}',
      // 결과의 칸은 branch와 text 둘뿐입니다.
      '{"branch":"done","text":"x","more":1}',
    ]) {
      mockText(200, text);
      await expect(apiUpdate(BODY), text).resolves.toEqual({ kind: "lost" });
    }
    // 몸을 읽지 못한 답은 상태와 상관없이 잃은 요청입니다(설계 7.6).
    mockText(502, "<html>");
    await expect(apiUpdate(BODY)).resolves.toEqual({ kind: "lost" });
    expect(new ApiError(500, "demo").unread).toBe(false);
  });

  it("apiUpdate passes a refusal with its status and text", async () => {
    sessionStorage.setItem("system-ops-token", "tok");
    const refusals: [number, string][] = [
      [400, "요청 형식이 맞지 않습니다"],
      [401, "토큰이 맞지 않습니다"],
      [404, "장비를 찾을 수 없습니다: demo-none"],
      [409, "올리기가 이미 돌고 있습니다. 끝난 뒤에 다시 누르세요"],
      [500, "올리지 못했습니다: 내부 오류"],
      [501, "이 화면 서버에서는 올리기를 쓸 수 없습니다"],
    ];
    for (const [status, message] of refusals) {
      mockFetch(status, { error: message });
      await expect(apiUpdate(BODY)).resolves.toEqual({ kind: "refused", status, message });
    }
    // 토큰이 없으면 보내지 않고 401입니다.
    sessionStorage.clear();
    const fetch = mockFetch(200, DONE);
    await expect(apiUpdate(BODY)).resolves.toEqual({
      kind: "refused",
      status: 401,
      message: NO_TOKEN_MESSAGE,
    });
    expect(fetch).not.toHaveBeenCalled();
  });
});
