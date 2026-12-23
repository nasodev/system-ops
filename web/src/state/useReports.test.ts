import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { apiSend } from "../api";
import { UPDATING_NOTICE, updateKey } from "../lib/update";
import { report } from "../test/fixtures";
import {
  EMPTY_CHECK,
  EMPTY_CONFIG,
  EMPTY_REPORTS,
  IDLE_STATUS,
  holdReply,
  installFakeServer,
  type FakeReply,
} from "../test/fakeServer";
import { MAX_STATUS_FAILURES, POLL_MS, useReports } from "./useReports";

const TOKEN = "test-token";

// 가짜 시계에서 기다리던 일(타이머·Promise)을 모두 끝냅니다.
async function advance(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

// 문서가 보임이나 숨김으로 바뀐 것을 흉내 냅니다. (jsdom의 visibilityState는 늘 visible이라 덮어씁니다)
function becomes(state: "visible" | "hidden") {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  document.dispatchEvent(new Event("visibilitychange"));
}

const configReads = (calls: string[]) => calls.filter((c) => c === "GET /api/config").length;

afterEach(() => {
  vi.useRealTimers();
  // 덮어쓴 값을 지워 문서 원래의 값으로 돌립니다.
  Reflect.deleteProperty(document, "visibilityState");
});

describe("useReports", () => {
  it("loads reports, config and status on mount", async () => {
    sessionStorage.setItem("system-ops-token", TOKEN);
    const personal = report("personal");
    const server = installFakeServer((_method, path) =>
      path === "/api/reports" ? { body: { ...EMPTY_REPORTS, personal } } : undefined,
    );
    const { result } = renderHook(() => useReports());
    expect(result.current.loaded).toBe(false);

    await waitFor(() => expect(result.current.loaded).toBe(true));
    expect(result.current.reports?.personal).toEqual(personal);
    expect(result.current.config?.items).toEqual([]);
    expect(result.current.status?.checking).toBe(false);
    expect([...server.calls].sort()).toEqual([
      "GET /api/config",
      "GET /api/reports",
      "GET /api/status",
    ]);
    expect(server.tokens.every((t) => t === TOKEN)).toBe(true);
  });

  it("runs a check, keeps its warnings and reloads", async () => {
    sessionStorage.setItem("system-ops-token", TOKEN);
    const server = installFakeServer((method, path, body) => {
      if (method === "POST" && path === "/api/check") {
        expect(body).toEqual({ offline: true });
        return {
          body: { personal: report("personal"), local: report("local"), warnings: ["경고 하나"] },
        };
      }
    });
    const { result } = renderHook(() => useReports());
    await waitFor(() => expect(result.current.loaded).toBe(true));

    await act(async () => {
      await result.current.runCheck({ offline: true });
    });
    expect(result.current.warnings).toEqual(["경고 하나"]);
    expect(result.current.checking).toBe(false);
    expect(server.calls.filter((c) => c === "GET /api/reports")).toHaveLength(2);
  });

  it("on 409 shows the busy notice, polls status every 2s, then reloads", async () => {
    vi.useFakeTimers();
    sessionStorage.setItem("system-ops-token", TOKEN);
    // 다른 점검이 돌고 있어 409를 받고, 상태를 두 번 물으면 끝난다고 답하는 서버입니다.
    let busyPolls = 0;
    const server = installFakeServer((method, path) => {
      if (method === "POST" && path === "/api/check") {
        busyPolls = 1;
        return { status: 409, body: { error: "이미 점검 중입니다" } };
      }
      if (path === "/api/status") {
        const checking = busyPolls > 0;
        busyPolls = Math.max(0, busyPolls - 1);
        return { body: { checking, updating: false, personalAt: null, localAt: null } };
      }
    });
    const { result } = renderHook(() => useReports());
    await advance(0);
    expect(result.current.loaded).toBe(true);

    let done: Promise<unknown> = Promise.resolve();
    act(() => {
      done = result.current.runCheck();
    });
    await advance(0);
    expect(result.current.notice).toBe("점검이 이미 돌고 있습니다");
    expect(result.current.checking).toBe(true);
    expect(result.current.error).toBeNull();

    const statusCalls = () => server.calls.filter((c) => c === "GET /api/status").length;
    expect(statusCalls()).toBe(1); // 처음 불러올 때 한 번

    await advance(POLL_MS - 1);
    expect(statusCalls()).toBe(1); // 2초가 되기 전에는 묻지 않습니다.
    await advance(1);
    expect(statusCalls()).toBe(2); // 아직 점검 중
    expect(result.current.checking).toBe(true);

    await advance(POLL_MS);
    expect(statusCalls()).toBe(4); // 끝났다는 답 + 다시 불러오기
    await act(async () => {
      await done;
    });
    expect(result.current.checking).toBe(false);
    expect(result.current.notice).toBeNull();
    expect(server.calls.filter((c) => c === "GET /api/reports")).toHaveLength(2);
    expect(POLL_MS).toBe(2000);
  });

  it("keeps polling after a transient status failure, then reloads when the check ends", async () => {
    vi.useFakeTimers();
    sessionStorage.setItem("system-ops-token", TOKEN);
    // 409 뒤의 상태 묻기 답입니다: 첫 번째는 일시적인 서버 오류, 두 번째는 점검이 끝났다는 답입니다.
    const statusReplies: FakeReply[] = [];
    const server = installFakeServer((method, path) => {
      if (method === "POST" && path === "/api/check") {
        statusReplies.push({ status: 500, body: { error: "잠깐 실패" } }, { body: IDLE_STATUS });
        return { status: 409, body: { error: "이미 점검 중입니다" } };
      }
      // 줄 선 답이 없으면(처음 불러오기) undefined라서 기본값(점검 안 함)으로 답합니다.
      if (path === "/api/status") return statusReplies.shift();
    });
    const { result } = renderHook(() => useReports());
    await advance(0);

    let done: Promise<unknown> = Promise.resolve();
    act(() => {
      done = result.current.runCheck();
    });
    await advance(0);
    await advance(POLL_MS);
    // 한 번 실패해도 멈추지 않고, 오류 띠도 띄우지 않고 계속 기다립니다.
    expect(result.current.error).toBeNull();
    expect(result.current.notice).toBe("점검이 이미 돌고 있습니다");
    expect(result.current.checking).toBe(true);

    await advance(POLL_MS);
    await act(async () => {
      await done;
    });
    expect(server.calls.filter((c) => c === "GET /api/reports")).toHaveLength(2);
    expect(result.current.error).toBeNull();
    expect(result.current.checking).toBe(false);
    expect(result.current.notice).toBeNull();
  });

  it("stops following after three status failures in a row and shows the error", async () => {
    vi.useFakeTimers();
    sessionStorage.setItem("system-ops-token", TOKEN);
    let failing = false;
    const server = installFakeServer((method, path) => {
      if (method === "POST" && path === "/api/check") {
        failing = true;
        return { status: 409, body: { error: "이미 점검 중입니다" } };
      }
      if (path === "/api/status" && failing) {
        return { status: 500, body: { error: "상태를 읽지 못했습니다" } };
      }
    });
    const { result } = renderHook(() => useReports());
    await advance(0);

    let done: Promise<unknown> = Promise.resolve();
    act(() => {
      done = result.current.runCheck();
    });
    await advance(0);
    await advance(POLL_MS * (MAX_STATUS_FAILURES - 1));
    expect(result.current.error).toBeNull();
    expect(result.current.checking).toBe(true);

    await advance(POLL_MS);
    await act(async () => {
      await done;
    });
    expect(result.current.error).toBe("상태를 읽지 못했습니다");
    expect(result.current.checking).toBe(false);
    expect(result.current.notice).toBeNull();
    // 처음 불러오기 1번 + 연달아 실패한 3번. 다시 불러오지는 않습니다.
    expect(server.calls.filter((c) => c === "GET /api/status")).toHaveLength(4);
    expect(server.calls.filter((c) => c === "GET /api/reports")).toHaveLength(1);
    expect(MAX_STATUS_FAILURES).toBe(3);
  });

  it("stops following at once when the status request says 401", async () => {
    vi.useFakeTimers();
    sessionStorage.setItem("system-ops-token", TOKEN);
    let expired = false;
    installFakeServer((method, path) => {
      if (method === "POST" && path === "/api/check") {
        expired = true;
        return { status: 409, body: { error: "이미 점검 중입니다" } };
      }
      if (path === "/api/status" && expired) {
        return { status: 401, body: { error: "토큰이 맞지 않습니다" } };
      }
    });
    const { result } = renderHook(() => useReports());
    await advance(0);

    let done: Promise<unknown> = Promise.resolve();
    act(() => {
      done = result.current.runCheck();
    });
    await advance(0);
    await advance(POLL_MS);
    await act(async () => {
      await done;
    });
    // 토큰이 틀린 것은 다시 물어도 낫지 않으므로, 주소를 다시 열라는 화면으로 바로 갑니다.
    expect(result.current.needsToken).toBe(true);
    expect(result.current.checking).toBe(false);
  });

  it("asks for the address again on 401", async () => {
    sessionStorage.setItem("system-ops-token", "old-token");
    installFakeServer(() => ({ status: 401, body: { error: "토큰이 맞지 않습니다" } }));
    const { result } = renderHook(() => useReports());
    await waitFor(() => expect(result.current.needsToken).toBe(true));
  });

  it("shows the server's error text as-is", async () => {
    sessionStorage.setItem("system-ops-token", TOKEN);
    installFakeServer((method, path) => {
      if (path === "/api/config")
        return { status: 500, body: { error: "설정 파일을 읽지 못했습니다" } };
      if (method === "POST")
        return { status: 400, body: { error: "프로젝트를 찾을 수 없습니다: demo" } };
    });
    const { result } = renderHook(() => useReports());
    await waitFor(() => expect(result.current.error).toBe("설정 파일을 읽지 못했습니다"));
    // 보고서는 따로 불러와 보여 줍니다.
    expect(result.current.reports).toEqual(EMPTY_REPORTS);

    await act(async () => {
      await result.current.runCheck();
    });
    expect(result.current.error).toBe("프로젝트를 찾을 수 없습니다: demo");
    act(() => result.current.dismissError());
    expect(result.current.error).toBeNull();
  });

  it("forgets the config when reading it again fails", async () => {
    sessionStorage.setItem("system-ops-token", TOKEN);
    let broken = false;
    installFakeServer((_method, path) => {
      if (path === "/api/config" && broken)
        return { status: 500, body: { error: "설정 파일을 읽지 못했습니다" } };
    });
    const { result } = renderHook(() => useReports());
    await waitFor(() => expect(result.current.config).not.toBeNull());
    broken = true;
    await act(async () => {
      await result.current.refresh();
    });
    expect(result.current.config).toBeNull();
    expect(result.current.error).toBe("설정 파일을 읽지 못했습니다");
  });

  it("picks up a new #token from the address and reloads", async () => {
    const server = installFakeServer();
    const { result } = renderHook(() => useReports());
    await waitFor(() => expect(result.current.needsToken).toBe(true));
    expect(server.calls).toEqual([]); // 토큰이 없으면 서버를 부르지 않습니다.

    act(() => {
      history.replaceState(null, "", "/#token=new-token");
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    await waitFor(() => expect(result.current.needsToken).toBe(false));
    expect(server.tokens).toContain("new-token");
    expect(location.hash).toBe("");
  });

  it("re-reads only the config when the page becomes visible again", async () => {
    sessionStorage.setItem("system-ops-token", TOKEN);
    let marked: string | null = null;
    const server = installFakeServer((_method, path) =>
      path === "/api/config" ? { body: { ...EMPTY_CONFIG, thisDevice: marked } } : undefined,
    );
    const { result } = renderHook(() => useReports());
    await waitFor(() => expect(result.current.loaded).toBe(true));
    const before = server.calls.length;
    marked = "demo-mini";
    act(() => becomes("hidden"));
    expect(server.calls).toHaveLength(before);
    act(() => becomes("visible"));
    await waitFor(() => expect(result.current.config?.thisDevice).toBe("demo-mini"));
    expect(server.calls.slice(before)).toEqual(["GET /api/config"]);
  });

  it("keeps the config it has when the quiet re-read fails", async () => {
    for (const status of [500, 401]) {
      sessionStorage.setItem("system-ops-token", TOKEN);
      let broken = false;
      const server = installFakeServer((_method, path) =>
        path === "/api/config" && broken
          ? { status, body: { error: "설정 파일을 읽지 못했습니다" } }
          : undefined,
      );
      const { result, unmount } = renderHook(() => useReports());
      await waitFor(() => expect(result.current.config).not.toBeNull());
      const kept = result.current.config;
      broken = true;
      act(() => becomes("visible"));
      await waitFor(() => expect(configReads(server.calls)).toBe(2));
      await act(async () => {});
      expect(result.current.config, String(status)).toBe(kept);
      expect(result.current.error).toBeNull();
      expect(result.current.needsToken).toBe(false);
      unmount();
    }
  });

  it("does not re-read while a check is running, a save is in flight or a dialog is open", async () => {
    sessionStorage.setItem("system-ops-token", TOKEN);
    // 1) 점검이 도는 동안: 처음 상태가 점검 중이라 기다리기만 합니다(보내는 요청은 없고 busy만 참).
    let server = installFakeServer((_method, path) =>
      path === "/api/status" ? { body: { ...IDLE_STATUS, checking: true } } : undefined,
    );
    let hook = renderHook(() => useReports());
    await waitFor(() => expect(hook.result.current.checking).toBe(true));
    act(() => becomes("visible"));
    expect(configReads(server.calls)).toBe(1);
    hook.unmount();

    // 2) 저장하는 요청이 가는 동안: 답을 붙잡아 둔 apiSend 하나.
    const save = holdReply(
      (method, path) =>
        method === "PUT" && path === "/api/devices/demo-mini" ? { body: {} } : undefined,
      "PUT",
      "/api/devices/demo-mini",
    );
    server = installFakeServer(save.handle);
    hook = renderHook(() => useReports());
    await waitFor(() => expect(hook.result.current.loaded).toBe(true));
    save.hold();
    const sending = apiSend("PUT", "/api/devices/demo-mini", {});
    await waitFor(() => expect(save.held()).toBe(true));
    act(() => becomes("visible"));
    expect(configReads(server.calls)).toBe(1);
    save.release();
    await sending;
    act(() => becomes("visible"));
    await waitFor(() => expect(configReads(server.calls)).toBe(2));

    // 3) 수정·확인 창이 열려 있는 동안.
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    document.body.append(dialog);
    act(() => becomes("visible"));
    expect(configReads(server.calls)).toBe(2);
    dialog.remove();
    // 창이 닫히면 다시 읽습니다.
    act(() => becomes("visible"));
    await waitFor(() => expect(configReads(server.calls)).toBe(3));
    hook.unmount();
  });

  it("drops a quiet answer that a full reload overtook", async () => {
    sessionStorage.setItem("system-ops-token", TOKEN);
    let marked = "demo-old";
    const quiet = holdReply(
      (_method, path) =>
        path === "/api/config" ? { body: { ...EMPTY_CONFIG, thisDevice: marked } } : undefined,
      "GET",
      "/api/config",
    );
    installFakeServer(quiet.handle);
    const { result } = renderHook(() => useReports());
    await waitFor(() => expect(result.current.loaded).toBe(true));
    quiet.hold();
    act(() => becomes("visible"));
    await waitFor(() => expect(quiet.held()).toBe(true));
    marked = "demo-new";
    await act(async () => {
      await result.current.refresh();
    });
    expect(result.current.config?.thisDevice).toBe("demo-new");
    await act(async () => {
      quiet.release();
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(result.current.config?.thisDevice).toBe("demo-new");
  });

  it("stops listening when the page goes away", async () => {
    sessionStorage.setItem("system-ops-token", TOKEN);
    const server = installFakeServer();
    const { result, unmount } = renderHook(() => useReports());
    await waitFor(() => expect(result.current.loaded).toBe(true));
    unmount();
    becomes("visible");
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(configReads(server.calls)).toBe(1);
  });

  it("a screen opened during an update shows the notice, follows it, then refreshes", async () => {
    vi.useFakeTimers();
    sessionStorage.setItem("system-ops-token", TOKEN);
    let updating = true;
    const server = installFakeServer((method, path) =>
      method === "GET" && path === "/api/status"
        ? { body: { ...IDLE_STATUS, updating } }
        : undefined,
    );
    const { result } = renderHook(() => useReports());
    await advance(0);
    expect(result.current.notice).toBe(UPDATING_NOTICE);
    expect(result.current.updates.following).toBe(true);
    expect(result.current.updates.busy).toBe(true);
    // 점검 중으로 보이지 않습니다.
    expect(result.current.checking).toBe(false);

    updating = false;
    await advance(POLL_MS);
    expect(result.current.notice).toBeNull();
    expect(result.current.updates.following).toBe(false);
    expect(server.calls.filter((c) => c === "GET /api/reports")).toHaveLength(2);
  });

  it("with a check and an update both running the check notice comes first", async () => {
    vi.useFakeTimers();
    sessionStorage.setItem("system-ops-token", TOKEN);
    const state = { checking: true, updating: true };
    installFakeServer((method, path) =>
      method === "GET" && path === "/api/status"
        ? { body: { ...IDLE_STATUS, ...state } }
        : undefined,
    );

    // 가: 점검이 먼저 끝납니다. 점검의 띠가 내려간 뒤 올리기의 띠가 올라옵니다.
    let hook = renderHook(() => useReports());
    await advance(0);
    expect(hook.result.current.notice).toBe("점검이 이미 돌고 있습니다");
    await advance(POLL_MS);
    expect(hook.result.current.notice).toBe("점검이 이미 돌고 있습니다");
    state.checking = false;
    await advance(POLL_MS);
    await advance(POLL_MS);
    expect(hook.result.current.notice).toBe(UPDATING_NOTICE);
    state.updating = false;
    await advance(POLL_MS);
    expect(hook.result.current.notice).toBeNull();
    hook.unmount();

    // 나: 올리기가 먼저 끝나도 점검의 띠가 남습니다(올리기의 따라가기는 제 글만 내립니다).
    state.checking = true;
    state.updating = true;
    hook = renderHook(() => useReports());
    await advance(0);
    expect(hook.result.current.notice).toBe("점검이 이미 돌고 있습니다");
    state.updating = false;
    await advance(POLL_MS);
    await advance(POLL_MS);
    expect(hook.result.current.updates.following).toBe(false);
    expect(hook.result.current.notice).toBe("점검이 이미 돌고 있습니다");
    state.checking = false;
    await advance(POLL_MS);
    expect(hook.result.current.notice).toBeNull();
    hook.unmount();
  });

  it("notes are cleared only by this tab's own successful check", async () => {
    vi.useFakeTimers();
    sessionStorage.setItem("system-ops-token", TOKEN);
    const key = updateKey("demo-mini", "claude");
    let checkReply: FakeReply = { status: 500, body: { error: "점검하지 못했습니다" } };
    // 점검 뒤의 다시 읽기를 붙잡아, 새 보고서가 오기 전과 뒤를 봅니다.
    const reload = holdReply(
      (method, path) => {
        if (method === "POST" && path === "/api/update") {
          return { body: { branch: "done", text: "2.1.97 → 2.1.98 올림" } };
        }
        if (method === "POST" && path === "/api/check") return checkReply;
        if (method === "GET" && path === "/api/reports") return { body: EMPTY_REPORTS };
      },
      "GET",
      "/api/reports",
    );
    installFakeServer(reload.handle);
    const { result } = renderHook(() => useReports());
    await advance(0);
    await act(() =>
      result.current.updates.run({ device: "demo-mini", kind: "program", name: "claude" }),
    );
    expect(result.current.updates.notes.has(key)).toBe(true);

    // 다시 읽기는 지우지 않습니다.
    await act(() => result.current.refresh());
    expect(result.current.updates.notes.has(key)).toBe(true);

    // 실패한 점검은 지우지 않습니다.
    await act(async () => {
      await result.current.runCheck();
    });
    expect(result.current.updates.notes.has(key)).toBe(true);

    // 따라간 점검(다른 곳이 돌린 것)은 지우지 않습니다.
    checkReply = { status: 409, body: { error: "이미 점검 중입니다" } };
    let done: Promise<unknown> = Promise.resolve();
    act(() => {
      done = result.current.runCheck();
    });
    await advance(0);
    await advance(POLL_MS);
    await act(async () => {
      await done;
    });
    expect(result.current.checking).toBe(false);
    expect(result.current.updates.notes.has(key)).toBe(true);

    // 이 탭이 돌린 점검이 성공하면 지웁니다. 새 보고서를 받기 전에는 남깁니다.
    checkReply = { body: EMPTY_CHECK };
    reload.hold();
    let checked: Promise<unknown> = Promise.resolve();
    act(() => {
      checked = result.current.runCheck();
    });
    await advance(0);
    expect(reload.held()).toBe(true);
    expect(result.current.updates.notes.has(key)).toBe(true);
    await act(async () => {
      reload.release();
      await checked;
    });
    expect(result.current.updates.notes.size).toBe(0);
  });
});
