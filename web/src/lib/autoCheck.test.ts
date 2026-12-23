import { describe, expect, it } from "vitest";
import { deviceSection, deviceView, project, report } from "../test/fixtures";
import type { DeviceView, ReportsResponse, StatusResponse } from "../types";
import { shouldAutoCheck, STALE_MS } from "./autoCheck";

const NOW = new Date("2026-11-04T12:00:00Z");
const HOUR = 60 * 60 * 1000;

function at(msAgo: number): string {
  return new Date(NOW.getTime() - msAgo).toISOString();
}

// 개인 프로젝트 mine·회사 프로젝트 work의 점검 시각과 이 장비 구역의 triedAt을 "몇 ms 전"으로 정합니다.
// null이면 그 줄(장비는 그 구역)이 없습니다.
type Ages = { mine?: number | null; work?: number | null; device?: number | null };

function reports({ mine = null, work = null, device = null }: Ages): ReportsResponse {
  return {
    personal: report("personal", {
      projects: mine === null ? [] : [project({ name: "mine", checkedAt: at(mine) })],
    }),
    local: report("local", {
      projects:
        work === null ? [] : [project({ name: "work", scope: "company", checkedAt: at(work) })],
      devices:
        device === null ? [] : [deviceSection({ triedAt: at(device), checkedAt: at(device) })],
    }),
    errors: [],
  };
}

// 이 장비입니다. 회사 장비면 local.json의, 개인 장비면 personal.json의 이 장비 구역의 triedAt을 봅니다.
const MAC: DeviceView = deviceView({ name: "demo-mac", scope: "company", isThis: true });
const HOME: DeviceView = deviceView({
  name: "demo-home",
  kind: "server",
  scope: "personal",
  isThis: true,
});

const FRESH: Ages = { mine: HOUR, work: HOUR, device: HOUR };
const IDLE: StatusResponse = { checking: false, updating: false, personalAt: null, localAt: null };

describe("shouldAutoCheck", () => {
  it("the oldest project time decides", () => {
    expect(shouldAutoCheck(reports(FRESH), IDLE, NOW, MAC)).toBe(false);
    expect(shouldAutoCheck(reports({ ...FRESH, work: 25 * HOUR }), IDLE, NOW, MAC)).toBe(true);
    expect(shouldAutoCheck(reports({ ...FRESH, mine: 25 * HOUR }), IDLE, NOW, MAC)).toBe(true);
    expect(shouldAutoCheck(reports({ ...FRESH, device: 30 * HOUR }), IDLE, NOW, MAC)).toBe(true);
  });

  it("uses the check times, not generatedAt", () => {
    // 파일은 방금 바뀌었어도(generatedAt) 회사 프로젝트를 오래 점검하지 않았으면 점검합니다.
    const stale = reports({ ...FRESH, work: 48 * HOUR });
    stale.personal!.generatedAt = at(0);
    stale.local!.generatedAt = at(0);
    expect(shouldAutoCheck(stale, IDLE, NOW, MAC)).toBe(true);
    // 파일 시각이 오래돼도 점검 시각이 모두 새로우면 점검하지 않습니다.
    const fresh = reports(FRESH);
    fresh.personal!.generatedAt = at(99 * HOUR);
    fresh.local!.generatedAt = at(99 * HOUR);
    expect(shouldAutoCheck(fresh, IDLE, NOW, MAC)).toBe(false);
  });

  it("no project rows falls back to the device time", () => {
    expect(shouldAutoCheck(reports({ device: HOUR }), IDLE, NOW, MAC)).toBe(false);
    expect(shouldAutoCheck(reports({ device: 25 * HOUR }), IDLE, NOW, MAC)).toBe(true);
  });

  it("a skipped row has a time so it does not retrigger", () => {
    // 점검하지 못한 줄도 시도한 시각이 있어, 화면을 열 때마다 다시 점검하지 않습니다.
    const r = reports(FRESH);
    r.personal!.projects = [
      project({ name: "gone", skipped: "folderMissing", checkedAt: at(HOUR) }),
    ];
    expect(shouldAutoCheck(r, IDLE, NOW, MAC)).toBe(false);
  });

  it("a missing device time is stale", () => {
    expect(shouldAutoCheck(reports({ ...FRESH, device: null }), IDLE, NOW, MAC)).toBe(true);
    // 보고서가 없으면 시각도 없습니다.
    expect(shouldAutoCheck({ ...reports(FRESH), local: null }, IDLE, NOW, MAC)).toBe(true);
    expect(shouldAutoCheck(null, IDLE, NOW, MAC)).toBe(true);
  });

  it("switches exactly after 24 hours", () => {
    expect(shouldAutoCheck(reports({ ...FRESH, mine: STALE_MS }), IDLE, NOW, MAC)).toBe(false);
    expect(shouldAutoCheck(reports({ ...FRESH, mine: STALE_MS + 1 }), IDLE, NOW, MAC)).toBe(true);
  });

  it("reads the device time from the report of this device's scope", () => {
    // 개인 장비: personal에 있는 이 장비 구역의 triedAt이 방금이고 local에는 구역이 없습니다.
    const r = reports({ mine: HOUR });
    r.personal!.devices = [deviceSection({ name: "demo-home", triedAt: at(0), checkedAt: at(0) })];
    expect(shouldAutoCheck(r, IDLE, NOW, HOME)).toBe(false);
    // 같은 보고서를 회사 장비로 보면 local에 이 장비 구역이 없어 오래된 것입니다.
    expect(shouldAutoCheck(r, IDLE, NOW, MAC)).toBe(true);
    // 개인 장비인데 local에만 장비 구역이 있으면 그 구역의 triedAt은 보지 않습니다.
    const other = reports({ mine: HOUR, device: HOUR });
    expect(shouldAutoCheck(other, IDLE, NOW, HOME)).toBe(true);
    expect(shouldAutoCheck(other, IDLE, NOW, MAC)).toBe(false);
  });

  it("ignores the device time when this device is not marked", () => {
    // 프로젝트 줄도 이 장비 구역도 없으면 볼 시각이 없어 점검하지 않습니다.
    expect(shouldAutoCheck(reports({}), IDLE, NOW, null)).toBe(false);
    expect(shouldAutoCheck(reports({ device: 40 * HOUR }), IDLE, NOW, null)).toBe(false);
    expect(shouldAutoCheck(null, IDLE, NOW, null)).toBe(false);
    // 프로젝트 줄이 있으면 그 시각으로 가립니다.
    expect(shouldAutoCheck(reports({ mine: 30 * HOUR }), IDLE, NOW, null)).toBe(true);
    expect(shouldAutoCheck(reports({ mine: HOUR }), IDLE, NOW, null)).toBe(false);
  });

  it("says no while an update runs", () => {
    const stale = reports({ ...FRESH, work: 25 * HOUR });
    expect(shouldAutoCheck(stale, IDLE, NOW, MAC)).toBe(true);
    expect(shouldAutoCheck(stale, { ...IDLE, updating: true }, NOW, MAC)).toBe(false);
  });

  it("a running check is never retriggered", () => {
    const running: StatusResponse = { ...IDLE, checking: true };
    expect(shouldAutoCheck(reports({}), running, NOW, MAC)).toBe(false);
    expect(shouldAutoCheck(reports({}), null, NOW, MAC)).toBe(false);
  });

  it("treats an unreadable time as stale and a future time as fresh", () => {
    const broken = reports(FRESH);
    broken.personal!.projects = [project({ name: "mine", checkedAt: "not a date" })];
    expect(shouldAutoCheck(broken, IDLE, NOW, MAC)).toBe(true);
    expect(shouldAutoCheck(reports({ ...FRESH, device: -HOUR }), IDLE, NOW, MAC)).toBe(false);
  });

  // 읽지 못했거나 닿지 못한 구역도 시도한 시각(triedAt)으로 가려, checkedAt이 오래돼도 다시 점검하지 않습니다.
  it("reads triedAt of this device's section", () => {
    const r = reports({ mine: HOUR });
    r.local!.devices = [
      deviceSection({ state: "unread", reason: "no-answer", triedAt: at(HOUR), checkedAt: null }),
    ];
    expect(shouldAutoCheck(r, IDLE, NOW, MAC)).toBe(false);
    r.local!.devices = [
      deviceSection({
        state: "unreachable",
        reason: "timeout",
        triedAt: at(HOUR),
        checkedAt: at(40 * HOUR),
      }),
    ];
    expect(shouldAutoCheck(r, IDLE, NOW, MAC)).toBe(false);
    r.local!.devices = [deviceSection({ triedAt: at(25 * HOUR), checkedAt: at(25 * HOUR) })];
    expect(shouldAutoCheck(r, IDLE, NOW, MAC)).toBe(true);
  });

  // 보고서에 다른 장비의 구역만 있고 이 장비 이름의 구역이 없으면 오래된 것으로 봅니다.
  it("a missing section of this device is stale", () => {
    const r = reports({ mine: HOUR, work: HOUR });
    r.local!.devices = [deviceSection({ name: "demo-mini", triedAt: at(0), checkedAt: at(0) })];
    expect(shouldAutoCheck(r, IDLE, NOW, MAC)).toBe(true);
  });

  // 꺼진 다른 장비의 오래된 시각 때문에 화면을 열 때마다 점검이 돌지 않게 합니다.
  it("another device's times do not start a check", () => {
    const r = reports(FRESH);
    r.local!.devices.push(
      deviceSection({
        name: "demo-mini",
        state: "unreachable",
        reason: "timeout",
        triedAt: at(40 * HOUR),
        checkedAt: at(48 * HOUR),
      }),
    );
    expect(shouldAutoCheck(r, IDLE, NOW, MAC)).toBe(false);
  });
});
