import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  DISCONNECTED_NOTICE,
  LOST_TEXT,
  UPDATING_NOTICE,
  updateKey,
  updateNote,
} from "../lib/update";
import {
  EMPTY_CHECK,
  IDLE_STATUS,
  holdReply,
  installFakeServer,
  type FakeHandler,
  type FakeReply,
} from "../test/fakeServer";
import { MAX_STATUS_FAILURES, POLL_MS, useReports } from "./useReports";

const TARGET = { device: "demo-mini", kind: "program", name: "claude" } as const;
const KEY = updateKey("demo-mini", "claude");
const DONE = { branch: "done", text: "2.1.97 → 2.1.98 올림" } as const;
const ALREADY = "올리기가 이미 돌고 있습니다. 끝난 뒤에 다시 누르세요";

async function advance(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

// 처음 불러오기를 끝낸 useReports입니다. 가짜 시계에서 돕니다.
// following은 그릴 때마다의 updates.following을 쌓습니다(한 번도 참이 아니었는지 볼 때 씁니다).
async function started(handle: FakeHandler) {
  vi.useFakeTimers();
  sessionStorage.setItem("system-ops-token", "test-token");
  const server = installFakeServer(handle);
  const following: boolean[] = [];
  const { result, unmount } = renderHook(() => {
    const data = useReports();
    following.push(data.updates.following);
    return data;
  });
  await advance(0);
  expect(result.current.loaded).toBe(true);
  return { server, result, following, unmount };
}

const count = (calls: string[], call: string) => calls.filter((c) => c === call).length;

// 상태의 답입니다. updating만 시험이 바꿉니다.
const statusOf = (updating: boolean): FakeReply => ({ body: { ...IDLE_STATUS, updating } });

afterEach(() => {
  vi.useRealTimers();
});

describe("useUpdates", () => {
  it("run sends one request and keeps the row running until the answer", async () => {
    const sent: unknown[] = [];
    const update = holdReply(
      (method, path, body) => {
        if (method === "POST" && path === "/api/update") {
          sent.push(body);
          return { body: DONE };
        }
      },
      "POST",
      "/api/update",
    );
    const { server, result } = await started(update.handle);
    update.hold();

    let done: Promise<void> = Promise.resolve();
    act(() => {
      done = result.current.updates.run(TARGET);
    });
    await advance(0);
    expect(update.held()).toBe(true);
    expect(result.current.updates).toMatchObject({ running: KEY, following: false, busy: true });
    expect(count(server.calls, "POST /api/update")).toBe(1);
    expect(sent).toEqual([TARGET]);

    await act(async () => {
      update.release();
      await done;
    });
    expect(result.current.updates).toMatchObject({ running: null, busy: false });
    expect(result.current.updates.notes.get(KEY)).toEqual(
      updateNote({ kind: "result", result: DONE }),
    );
  });

  it("a second run while one runs sends nothing", async () => {
    const update = holdReply(
      (method, path) => {
        if (method === "POST" && path === "/api/update") return { body: DONE };
        if (method === "POST" && path === "/api/check") return { body: EMPTY_CHECK };
      },
      "POST",
      "/api/update",
    );
    const check = holdReply(update.handle, "POST", "/api/check");
    const { server, result } = await started(check.handle);

    // 첫째: 올리기 하나가 붙잡힌 동안 한 번 더 누릅니다.
    update.hold();
    let done: Promise<void> = Promise.resolve();
    act(() => {
      done = result.current.updates.run(TARGET);
    });
    await advance(0);
    expect(update.held()).toBe(true);
    await act(async () => {
      await result.current.updates.run(TARGET);
    });
    expect(count(server.calls, "POST /api/update")).toBe(1);
    await act(async () => {
      update.release();
      await done;
    });
    expect(count(server.calls, "POST /api/update")).toBe(1);

    // 둘째: 점검이 도는 동안의 run은 아무것도 보내지 않습니다.
    check.hold();
    let checked: Promise<unknown> = Promise.resolve();
    act(() => {
      checked = result.current.runCheck();
    });
    await advance(0);
    expect(check.held()).toBe(true);
    await act(async () => {
      await result.current.updates.run(TARGET);
    });
    expect(count(server.calls, "POST /api/update")).toBe(1);
    await act(async () => {
      check.release();
      await checked;
    });
  });

  it("after the answer the config and the reports are read again and no check starts", async () => {
    const { server, result } = await started((method, path) => {
      if (method === "POST" && path === "/api/update") return { body: DONE };
    });
    const before = server.calls.length;
    await act(() => result.current.updates.run(TARGET));
    expect(server.calls.slice(before)).toEqual([
      "POST /api/update",
      "GET /api/reports",
      "GET /api/config",
      "GET /api/status",
    ]);
  });

  it("each outcome leaves its note on the row", async () => {
    let reply: FakeReply = { body: DONE };
    const { result } = await started((method, path) => {
      if (method === "POST" && path === "/api/update") return reply;
    });
    const branches = [
      { branch: "done", text: "2.1.97 → 2.1.98 올림" },
      { branch: "skipped", text: "올리지 않음 (올려도 됨이 아님)" },
      { branch: "blocked", text: "하지 못함 (설정을 다시 읽지 못함)" },
      { branch: "failed", text: "실패 (종료 코드 1)" },
      { branch: "unknown", text: "결과를 모름 (끊김. 장비에서 계속 돌 수 있음)" },
    ] as const;
    for (const answer of branches) {
      reply = { body: answer };
      await act(() => result.current.updates.run(TARGET));
      expect(result.current.updates.notes.get(KEY), answer.branch).toEqual(
        updateNote({ kind: "result", result: answer }),
      );
      expect(result.current.updates.running).toBeNull();
      expect(result.current.error).toBeNull();
    }

    reply = { body: { error: "올리지 못했습니다: 내부 오류" } };
    await act(() => result.current.updates.run(TARGET));
    expect(result.current.updates.notes.get(KEY)).toEqual(updateNote({ kind: "late" }));
    expect(result.current.updates.running).toBeNull();
    expect(result.current.error).toBeNull();

    const message = "장비를 찾을 수 없습니다: demo-none";
    reply = { status: 404, body: { error: message } };
    await act(() => result.current.updates.run(TARGET));
    expect(result.current.updates.notes.get(KEY)).toEqual(
      updateNote({ kind: "refused", status: 404, message }),
    );
    expect(result.current.updates.running).toBeNull();
    expect(result.current.error).toBeNull();
  });

  it("a 401 opens the token screen", async () => {
    const { result } = await started((method, path) => {
      if (method === "POST" && path === "/api/update") {
        return { status: 401, body: { error: "토큰이 맞지 않습니다" } };
      }
    });
    await act(() => result.current.updates.run(TARGET));
    expect(result.current.needsToken).toBe(true);
    expect(result.current.updates.running).toBeNull();
    expect(result.current.updates.notes.has(KEY)).toBe(false);
  });

  it("a 409 asks the status once and follows a running update keeping the text", async () => {
    // 처음 불러올 때는 올리는 중이 아닙니다(그러면 화면이 처음부터 따라가 run이 아무것도 보내지 않습니다).
    let updating = false;
    const { server, result, following } = await started((method, path) => {
      if (method === "POST" && path === "/api/update") {
        return { status: 409, body: { error: ALREADY } };
      }
      if (method === "GET" && path === "/api/status") return statusOf(updating);
    });
    updating = true;

    let done: Promise<void> = Promise.resolve();
    act(() => {
      done = result.current.updates.run(TARGET);
    });
    await advance(0);
    expect(result.current.updates.notes.get(KEY)?.text).toBe(ALREADY);
    expect(result.current.notice).toBe(UPDATING_NOTICE);
    expect(result.current.updates.following).toBe(true);
    expect(result.current.updates.busy).toBe(true);
    expect(count(server.calls, "GET /api/status")).toBe(2); // 처음 + 한 번

    const reports = count(server.calls, "GET /api/reports");
    updating = false;
    await advance(POLL_MS);
    await act(async () => {
      await done;
    });
    expect(result.current.notice).toBeNull();
    expect(result.current.updates.following).toBe(false);
    expect(result.current.updates.notes.get(KEY)?.text).toBe(ALREADY);
    expect(count(server.calls, "GET /api/reports")).toBe(reports + 1);

    // 올리는 중이 아니면 글만 남깁니다. 상태는 한 번만 묻고, 그 뒤는 다시 읽기입니다.
    const before = server.calls.length;
    const seen = following.length;
    await act(() => result.current.updates.run(TARGET));
    expect(result.current.updates.notes.get(KEY)?.text).toBe(ALREADY);
    expect(result.current.notice).toBeNull();
    expect(following.slice(seen)).not.toContain(true);
    expect(server.calls.slice(before)).toEqual([
      "POST /api/update",
      "GET /api/status",
      "GET /api/reports",
      "GET /api/config",
      "GET /api/status",
    ]);
  });

  it("a lost request polls the status and then leaves the lost text", async () => {
    const answers: { name: string; lost: () => FakeReply }[] = [
      {
        name: "fetch",
        lost: () => {
          // 가짜 fetch가 거절됩니다(서버에 닿지 못함).
          throw new TypeError("Failed to fetch");
        },
      },
      // 몸이 끝의 JSON 전에 끊긴 200입니다.
      { name: "cut", lost: () => ({ text: '   {"branch":"do' }) },
    ];
    for (const { name, lost } of answers) {
      // 처음 불러올 때는 올리는 중이 아니고, 요청을 보낸 뒤부터 올리는 중입니다.
      let updating = false;
      const { server, result, unmount } = await started((method, path) => {
        if (method === "POST" && path === "/api/update") return lost();
        if (method === "GET" && path === "/api/status") return statusOf(updating);
      });
      updating = true;
      const reports = count(server.calls, "GET /api/reports");

      let done: Promise<void> = Promise.resolve();
      act(() => {
        done = result.current.updates.run(TARGET);
      });
      await advance(0);
      await advance(POLL_MS);
      expect(result.current.updates.running, name).toBe(KEY);
      expect(result.current.updates.notes.has(KEY)).toBe(false);
      expect(result.current.notice).toBeNull();

      updating = false;
      await advance(POLL_MS);
      await act(async () => {
        await done;
      });
      expect(result.current.updates.notes.get(KEY), name).toEqual({
        text: LOST_TEXT,
        role: "alert",
        done: false,
        tone: "error",
      });
      expect(result.current.updates.running).toBeNull();
      expect(result.current.error).toBeNull();
      expect(count(server.calls, "GET /api/reports")).toBe(reports + 1);
      // 다음 갈래의 훅만 붙어 있도록 이 갈래의 훅을 뗍니다.
      unmount();
    }
  });

  it("a 401 while polling opens the token screen", async () => {
    let expired = false;
    const { server, result } = await started((method, path) => {
      if (method === "POST" && path === "/api/update") {
        expired = true;
        throw new TypeError("Failed to fetch");
      }
      if (method === "GET" && path === "/api/status" && expired) {
        return { status: 401, body: { error: "토큰이 맞지 않습니다" } };
      }
    });

    let done: Promise<void> = Promise.resolve();
    act(() => {
      done = result.current.updates.run(TARGET);
    });
    await advance(0);
    await advance(POLL_MS);
    await act(async () => {
      await done;
    });
    expect(result.current.needsToken).toBe(true);
    expect(result.current.updates.running).toBeNull();

    const asked = count(server.calls, "GET /api/status");
    await advance(POLL_MS);
    expect(count(server.calls, "GET /api/status")).toBe(asked);
  });

  it("three failed polls raise the disconnected notice and a later refresh lowers it", async () => {
    let down = false;
    const { result } = await started((method, path) => {
      if (down) throw new TypeError("Failed to fetch");
      if (method === "POST" && path === "/api/update") {
        down = true;
        throw new TypeError("Failed to fetch");
      }
    });

    let done: Promise<void> = Promise.resolve();
    act(() => {
      done = result.current.updates.run(TARGET);
    });
    await advance(0);
    for (let i = 1; i < MAX_STATUS_FAILURES; i += 1) {
      await advance(POLL_MS);
      expect(result.current.notice, String(i)).toBeNull();
      expect(result.current.updates.running).toBe(KEY);
    }
    await advance(POLL_MS);
    await act(async () => {
      await done;
    });
    expect(result.current.notice).toBe(DISCONNECTED_NOTICE);
    expect(result.current.updates.running).toBeNull();

    // 띠는 오류가 아니라 알림이라, 다시 읽기가 실패하는 동안 남습니다.
    await act(() => result.current.refresh());
    expect(result.current.notice).toBe(DISCONNECTED_NOTICE);

    down = false;
    await act(() => result.current.refresh());
    expect(result.current.notice).toBeNull();
  });
});
