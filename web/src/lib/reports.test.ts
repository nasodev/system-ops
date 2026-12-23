import { describe, expect, it } from "vitest";
import { deviceSection, finding, lookup, project, report } from "../test/fixtures";
import {
  allFindings,
  allLookups,
  hasLoadError,
  lastCheckedAt,
  latestReport,
  lookupState,
} from "./reports";

describe("allFindings", () => {
  it("joins the personal and local findings", () => {
    const reports = {
      personal: report("personal", { findings: [finding({ id: "p" })] }),
      local: report("local", { findings: [finding({ id: "l", scope: "company" })] }),
      errors: [],
    };
    expect(allFindings(reports).map((f) => f.id)).toEqual(["p", "l"]);
    expect(allFindings({ personal: null, local: null, errors: [] })).toEqual([]);
    expect(allFindings(null)).toEqual([]);
  });

  it("joins only the personal and local findings when the answer still carries a report under the server key", () => {
    // 옛 답을 흉내 낸 값이라 타입을 적지 않습니다.
    // server 키의 보고서가 개인 보고서보다 새롭습니다.
    const old = {
      ...report("personal", {
        generatedAt: "2026-11-04T00:00:00Z",
        findings: [finding({ id: "s", menu: "program", host: "server", project: null })],
      }),
      file: "server" as const,
    };
    const answer = {
      personal: report("personal", {
        generatedAt: "2026-11-01T00:00:00Z",
        findings: [finding({ id: "p" })],
      }),
      local: report("local", { findings: [finding({ id: "l", scope: "company" })] }),
      server: old,
      errors: [],
    };
    expect(allFindings(answer).map((f) => f.id)).toEqual(["p", "l"]);
    // 그 보고서가 개인 보고서보다 오래됐어도 같습니다.
    const older = { ...answer, server: { ...old, generatedAt: "2026-10-01T00:00:00Z" } };
    expect(allFindings(older).map((f) => f.id)).toEqual(["p", "l"]);
  });
});

describe("latestReport", () => {
  it("picks the report with the newer generatedAt", () => {
    const older = report("personal", { generatedAt: "2026-11-01T00:00:00Z" });
    const newer = report("local", { generatedAt: "2026-11-02T00:00:00Z" });
    expect(latestReport({ personal: older, local: newer, errors: [] })).toBe(newer);
    expect(latestReport({ personal: newer, local: older, errors: [] })).toBe(newer);
    expect(latestReport({ personal: older, local: null, errors: [] })).toBe(older);
    expect(latestReport({ personal: null, local: null, errors: [] })).toBeNull();
  });
});

describe("allLookups", () => {
  it("joins the lookups of both scopes by source, keeping the newest status of each source", () => {
    // 범위마다 그 범위가 쓴 출처만 들어 있습니다. 같은 출처가 두 보고서에 있으면 조회 시각(at)이 더 최근인 것을 씁니다.
    const personal = report("personal", {
      generatedAt: "2026-11-01T00:00:00Z",
      lookups: [
        lookup({ source: "endoflife", ok: false, error: "시간 초과", at: "2026-11-01T00:00:00Z" }),
        lookup({ source: "npm", at: "2026-11-01T00:00:00Z" }),
      ],
    });
    const local = report("local", {
      generatedAt: "2026-11-02T00:00:00Z",
      lookups: [
        lookup({ source: "osv", at: "2026-11-02T00:00:00Z" }),
        lookup({ source: "endoflife", at: "2026-11-02T00:00:00Z" }),
      ],
    });
    const joined = allLookups({ personal, local, errors: [] });
    expect(joined.map((l) => [l.source, l.ok])).toEqual([
      ["osv", true],
      ["endoflife", true],
      ["npm", true],
    ]);
    expect(allLookups({ personal, local: null, errors: [] })).toEqual(personal.lookups);
    expect(allLookups(null)).toEqual([]);
  });

  it("picks each source by its own lookup time, not by which file changed last", () => {
    // local.json은 장비 정보만으로도 방금 다시 쓰였지만, 그 안의 endoflife는 사흘 전 캐시입니다.
    // 개인 보고서의 endoflife는 어제 네트워크로 조회한 실패라 더 최근 정보입니다.
    const personal = report("personal", {
      generatedAt: "2026-11-03T00:00:00Z",
      lookups: [
        lookup({ source: "endoflife", ok: false, error: "시간 초과", at: "2026-11-03T00:00:00Z" }),
      ],
    });
    const local = report("local", {
      generatedAt: "2026-11-04T00:00:00Z",
      lookups: [lookup({ source: "endoflife", cached: true, at: "2026-11-01T00:00:00Z" })],
    });
    const [endoflife] = allLookups({ personal, local, errors: [] });
    expect([endoflife.ok, endoflife.at]).toEqual([false, "2026-11-03T00:00:00Z"]);
  });
});

describe("lastCheckedAt", () => {
  it("is the newest project check time, not the file time", () => {
    // 장비 정보만으로 파일을 다시 써서 generatedAt은 방금이지만, 프로젝트를 점검한 시각은 그대로입니다.
    const local = report("local", {
      generatedAt: "2026-11-04T09:00:00Z",
      devices: [
        deviceSection({ triedAt: "2026-11-04T09:00:00Z", checkedAt: "2026-11-04T09:00:00Z" }),
      ],
      projects: [
        project({ name: "corp-a", scope: "company", checkedAt: "2026-11-02T00:00:00Z" }),
        project({ name: "corp-b", scope: "company", checkedAt: "2026-11-03T00:00:00Z" }),
      ],
    });
    expect(lastCheckedAt(local)).toBe("2026-11-03T00:00:00Z");
  });

  it("is null when the report has no project rows", () => {
    // 프로젝트 줄이 없으면 이 범위의 프로젝트를 아직 점검하지 않은 것입니다. (장비·플러그인만 쓴 파일)
    const noProjects = report("local", {
      generatedAt: "2026-11-04T09:00:00Z",
      devices: [
        deviceSection({ triedAt: "2026-11-04T09:00:00Z", checkedAt: "2026-11-04T09:00:00Z" }),
      ],
    });
    expect(lastCheckedAt(noProjects)).toBeNull();
    expect(lastCheckedAt(null)).toBeNull();
    expect(lastCheckedAt(undefined)).toBeNull();
  });
});

describe("lookupState", () => {
  it("matches the terminal summary words", () => {
    expect(lookupState(lookup())).toBe("ok");
    expect(lookupState(lookup({ cached: true }))).toBe("캐시");
    expect(lookupState(lookup({ ok: false, error: "오프라인이라 조회하지 않음" }))).toBe(
      "오프라인",
    );
    expect(lookupState(lookup({ ok: false, error: "시간 초과" }))).toBe("실패");
  });
});

describe("hasLoadError", () => {
  const none = { personal: null, local: null };

  it("is true when the API error is set and no report is loaded", () => {
    expect(hasLoadError({ error: "서버 오류", reports: null })).toBe(true);
    expect(hasLoadError({ error: "서버 오류", reports: { ...none, errors: [] } })).toBe(true);
  });

  it("is true when report files failed to read and both reports are null", () => {
    expect(
      hasLoadError({ error: null, reports: { ...none, errors: ["personal.json 읽기 실패"] } }),
    ).toBe(true);
  });

  it("is false when a report is loaded, even if there is an error", () => {
    const loaded = {
      personal: report("personal"),
      local: null,
      errors: ["local.json 읽기 실패"],
    };
    expect(hasLoadError({ error: "서버 오류", reports: loaded })).toBe(false);
  });

  it("is false for a plain empty state: nothing loaded and nothing failed", () => {
    expect(hasLoadError({ error: null, reports: null })).toBe(false);
    expect(hasLoadError({ error: null, reports: { ...none, errors: [] } })).toBe(false);
  });
});
