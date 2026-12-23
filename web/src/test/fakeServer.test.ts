// 시험 도우미인 가짜 화면 서버 자체의 시험입니다.
import { describe, expect, it } from "vitest";
import { holdReply, installFakeServer } from "./fakeServer";

describe("fakeServer", () => {
  it("holdReply holds a reply given as text until the release", async () => {
    const update = holdReply(
      (method, path) =>
        method === "POST" && path === "/api/update" ? { text: '{"branch":"done"}' } : undefined,
      "POST",
      "/api/update",
    );
    installFakeServer(update.handle);
    update.hold();
    const response = await fetch("/api/update", { method: "POST" });
    expect(update.held()).toBe(true);

    let read = false;
    const body = response.json().then((value: unknown) => {
      read = true;
      return value;
    });
    // 쌓인 일을 모두 돌린 뒤에도 풀기 전에는 몸을 읽지 못합니다.
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(read).toBe(false);

    update.release();
    expect(update.held()).toBe(false);
    await expect(body).resolves.toEqual({ branch: "done" });
  });
});
