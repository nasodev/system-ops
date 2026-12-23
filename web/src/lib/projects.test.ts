import { describe, expect, it } from "vitest";
import { project, report } from "../test/fixtures";
import type { GitSummary } from "../types";
import { readLine, scopeTabs } from "./projects";

const NOW = new Date("2026-12-10T00:00:00Z");

// git이 null이면 git 저장소가 아니라 폴더를 읽은 줄입니다.
const row = (git: Partial<GitSummary> | null) =>
  project({
    git:
      git === null
        ? null
        : {
            branch: "main",
            head: "a1b2c3d",
            remotes: [],
            lastCommitAt: "2026-12-07T00:00:00Z",
            from: "remoteBase",
            fetchedAt: "2026-12-09T00:00:00Z",
            ...git,
          },
    isGit: git !== null,
  });

describe("readLine", () => {
  it("says which branch and commit were read", () => {
    expect(readLine(row({}), NOW)).toEqual({
      text: "기준 main · a1b2c3d · 3일 전 커밋",
      stale: null,
      advice: null,
    });
  });

  it("leaves out the pieces it does not know", () => {
    expect(readLine(row({ lastCommitAt: null }), NOW)?.text).toBe("기준 main · a1b2c3d");
    expect(readLine(row({ head: null }), NOW)?.text).toBe("기준 main · 3일 전 커밋");
  });

  it("marks a remote branch fetched more than seven days ago", () => {
    expect(readLine(row({ fetchedAt: "2026-12-01T00:00:00Z" }), NOW)?.stale).toBe("받아 둔 지 9일");
    // 꼭 7일은 표시하지 않고, 7일을 조금 넘겨도 날수는 내림이라 표시하지 않는다. (터미널과 같은 규칙)
    expect(readLine(row({ fetchedAt: "2026-12-03T00:00:00Z" }), NOW)?.stale).toBeNull();
    expect(readLine(row({ fetchedAt: "2026-12-02T12:00:00Z" }), NOW)?.stale).toBeNull();
    expect(readLine(row({ fetchedAt: "2026-12-02T00:00:00Z" }), NOW)?.stale).toBe("받아 둔 지 8일");
    expect(readLine(row({ fetchedAt: null }), NOW)?.stale).toBe("받아 온 때를 알 수 없음");
  });

  it("shows no fetch time for a local branch", () => {
    const line = readLine(row({ from: "localBase", fetchedAt: null }), NOW);
    expect(line).toEqual({
      text: "기준 main · a1b2c3d · 3일 전 커밋",
      stale: null,
      advice: null,
    });
    // 받아 온 때가 있어도 로컬 가지에는 붙이지 않는다.
    expect(
      readLine(row({ from: "localBase", fetchedAt: "2026-11-01T00:00:00Z" }), NOW)?.stale,
    ).toBeNull();
  });

  it("says when the folder was read and why", () => {
    expect(readLine(row({ from: "folder" }), NOW)).toEqual({
      text: "폴더 그대로 (기준 가지를 알 수 없음)",
      stale: null,
      advice: "기준 가지를 알 수 없어 폴더를 읽었습니다. 기준 가지를 적으세요",
    });
    expect(readLine(row(null), NOW)).toEqual({ text: "폴더 그대로", stale: null, advice: null });
  });

  it("has nothing to say for a skipped row", () => {
    expect(readLine({ ...row({}), skipped: "baseNotFetched" }, NOW)).toBeNull();
    expect(readLine({ ...row(null), skipped: "folderMissing" }, NOW)).toBeNull();
  });
});

describe("scopeTabs makes the tabs from the two reports", () => {
  const personal = report("personal", {
    generatedAt: "2026-11-04T06:00:00Z",
    projects: [project({ name: "api", checkedAt: "2026-11-04T06:00:00Z" })],
  });
  const local = report("local", {
    projects: [project({ scope: "company", name: "billing" })],
  });

  it("makes the personal tab from the personal report", () => {
    const tabs = scopeTabs({ personal, local, errors: [] });
    expect(tabs.map((t) => t.key)).toEqual(["personal", "company"]);
    expect(tabs[0].report).toBe(personal);
    expect(tabs[0].projects[0].checkedAt).toBe("2026-11-04T06:00:00Z");
  });

  it("makes a tab only for a scope that has project rows, personal first", () => {
    const empty = report("personal", { generatedAt: "2026-11-04T06:00:00Z" });
    expect(scopeTabs({ personal: empty, local, errors: [] }).map((t) => t.key)).toEqual([
      "company",
    ]);
    expect(scopeTabs({ personal, local: null, errors: [] })).toHaveLength(1);
    expect(scopeTabs(null)).toEqual([]);
  });
});
