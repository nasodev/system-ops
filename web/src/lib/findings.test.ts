import { describe, expect, it } from "vitest";
import { finding } from "../test/fixtures";
import {
  actionableCount,
  groupFindingsByProject,
  highestSeverity,
  menuBadgeFindings,
  projectKey,
  severityLabel,
  timeAgo,
} from "./findings";

describe("actionableCount", () => {
  it("counts urgent, high and medium of the menu, but not low", () => {
    const findings = [
      finding({ id: "a", severity: "urgent" }),
      finding({ id: "b", severity: "high" }),
      finding({ id: "c", severity: "medium" }),
      finding({ id: "d", severity: "low" }),
      finding({ id: "e", severity: "low" }),
      // 다른 메뉴의 결과는 세지 않습니다.
      finding({ id: "f", severity: "urgent", menu: "program" }),
    ];
    expect(actionableCount(findings, "project")).toBe(3);
    expect(actionableCount(findings, "program")).toBe(1);
    expect(actionableCount(findings, "plugin")).toBe(0);
  });

  it("is zero when every finding is low", () => {
    expect(actionableCount([finding({ severity: "low" })], "project")).toBe(0);
  });

  it("leaves project-less findings out of the 프로젝트 관리 count", () => {
    const findings = [
      finding({ id: "git.token-in-remote:api", severity: "medium" }),
      // 공개 정보 조회 실패는 프로젝트가 없어 어느 줄에도 없습니다. (머리글의 조회 줄에 보입니다)
      finding({
        id: "lookup.failed:osv",
        severity: "urgent",
        category: "ops",
        project: null,
      }),
      // 프로그램·플러그인 결과는 프로젝트 줄과 상관없이 그대로 셉니다.
      finding({ id: "m", menu: "program", severity: "high", project: null }),
    ];
    expect(actionableCount(findings, "project")).toBe(1);
    expect(menuBadgeFindings(findings, "project").map((f) => f.id)).toEqual([
      "git.token-in-remote:api",
    ]);
    expect(actionableCount(findings, "program")).toBe(1);
  });
});

describe("groupFindingsByProject", () => {
  it("uses the project name as the grouping key, and a missing project is a different key", () => {
    expect(projectKey("데모 블로그")).toBe(projectKey("데모 블로그"));
    expect(projectKey("null")).not.toBe(projectKey(null));
    const buckets = groupFindingsByProject([finding({ id: "x", project: "데모 블로그" })]);
    expect([...buckets.keys()]).toEqual([projectKey("데모 블로그")]);
  });

  it("groups by project name, sorted by severity (high first) then id", () => {
    const findings = [
      finding({ id: "z.low", severity: "low", project: "api" }),
      finding({ id: "b.high", severity: "high", project: "api" }),
      finding({ id: "a.high", severity: "high", project: "api" }),
      finding({ id: "c.urgent", severity: "urgent", project: "api" }),
      finding({ id: "web.one", severity: "medium", project: "web" }),
    ];
    const groups = groupFindingsByProject(findings);

    const api = groups.get(projectKey("api"));
    expect(api?.project).toBe("api");
    expect(api?.findings.map((f) => f.id)).toEqual(["c.urgent", "a.high", "b.high", "z.low"]);
    expect(groups.get(projectKey("web"))?.findings.map((f) => f.id)).toEqual(["web.one"]);
  });

  it("orders the buckets by project name and leaves out findings that belong to no project", () => {
    const findings = [
      finding({ id: "1", project: "b" }),
      // 프로젝트가 없는 결과(장비·조회 실패)는 묶음에 들지 않습니다.
      finding({ id: "2", project: null, host: "macbook" }),
      finding({ id: "3", project: "a" }),
      finding({ id: "4", project: "a" }),
      // 플러그인 결과는 project 칸에 플러그인 이름이 있어도 프로젝트 묶음에 들지 않습니다.
      finding({ id: "5", menu: "plugin", project: "a" }),
    ];
    const buckets = groupFindingsByProject(findings);
    const order = [...buckets.values()].map((b) => [b.project, b.findings.map((f) => f.id)]);
    expect(order).toEqual([
      ["a", ["3", "4"]],
      ["b", ["1"]],
    ]);
    expect(buckets.has(projectKey(null))).toBe(false);
  });

  it("does not change the input order", () => {
    const findings = [
      finding({ id: "b", severity: "low" }),
      finding({ id: "a", severity: "high" }),
    ];
    groupFindingsByProject(findings);
    expect(findings.map((f) => f.id)).toEqual(["b", "a"]);
  });
});

describe("highestSeverity", () => {
  it("returns the highest severity, or null when empty", () => {
    expect(highestSeverity([])).toBeNull();
    expect(highestSeverity([finding({ severity: "medium" }), finding({ severity: "high" })])).toBe(
      "high",
    );
  });
});

describe("severityLabel", () => {
  it("uses Korean labels", () => {
    expect(severityLabel("urgent")).toBe("긴급");
    expect(severityLabel("high")).toBe("높음");
    expect(severityLabel("medium")).toBe("보통");
    expect(severityLabel("low")).toBe("낮음");
  });
});

describe("timeAgo", () => {
  const now = new Date("2026-11-03T12:00:00Z");
  const ago = (ms: number) => new Date(now.getTime() - ms).toISOString();
  const SEC = 1000;
  const MIN = 60 * SEC;
  const HOUR = 60 * MIN;
  const DAY = 24 * HOUR;

  it("says 방금 under one minute", () => {
    expect(timeAgo(ago(0), now)).toBe("방금");
    expect(timeAgo(ago(59 * SEC), now)).toBe("방금");
  });

  it("switches units exactly at the boundaries", () => {
    expect(timeAgo(ago(1 * MIN), now)).toBe("1분 전");
    expect(timeAgo(ago(59 * MIN + 59 * SEC), now)).toBe("59분 전");
    expect(timeAgo(ago(1 * HOUR), now)).toBe("1시간 전");
    expect(timeAgo(ago(23 * HOUR + 59 * MIN), now)).toBe("23시간 전");
    expect(timeAgo(ago(1 * DAY), now)).toBe("1일 전");
    expect(timeAgo(ago(45 * DAY), now)).toBe("45일 전");
  });

  it("treats a future time (clock skew) as 방금", () => {
    expect(timeAgo(ago(-5 * MIN), now)).toBe("방금");
  });

  it("returns 알 수 없음 for a broken time", () => {
    expect(timeAgo("not-a-date", now)).toBe("알 수 없음");
  });
});
