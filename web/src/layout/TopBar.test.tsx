import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { deviceSection, project, report } from "../test/fixtures";
import type { ReportsResponse } from "../types";
import { TopBar } from "./TopBar";

const NOW = new Date("2026-11-04T12:00:00Z");

function ago(hours: number): string {
  return new Date(NOW.getTime() - hours * 60 * 60 * 1000).toISOString();
}

function renderBar(reports: ReportsResponse) {
  render(<TopBar reports={reports} now={NOW} checking={false} onCheck={() => {}} />);
}

// "개인 마지막 점검"·"회사 마지막 점검" 글 옆의 시각 글입니다.
function lastCheckOf(label: string): HTMLElement {
  const wrapper = screen.getByText(label).parentElement;
  if (!wrapper) throw new Error(`${label}을 찾지 못했습니다`);
  return wrapper;
}

// 이 시각에 점검한 프로젝트 줄 하나입니다.
function checkedAt(at: string) {
  return [project({ checkedAt: at })];
}

describe("TopBar", () => {
  it("a device-only rewrite does not move the company last check", () => {
    // 개인 프로젝트만 점검한 직후입니다. 장비 정보 때문에 local.json도 방금 다시 쓰였습니다.
    renderBar({
      personal: report("personal", {
        generatedAt: ago(0),
        projects: checkedAt(ago(0)),
      }),
      local: report("local", {
        generatedAt: ago(0),
        devices: [deviceSection({ triedAt: ago(0), checkedAt: ago(0) })],
        projects: checkedAt(ago(3)),
      }),
      errors: [],
    });
    expect(within(lastCheckOf("개인 마지막 점검")).getByText("방금")).toBeInTheDocument();
    expect(within(lastCheckOf("회사 마지막 점검")).getByText("3시간 전")).toBeInTheDocument();
  });

  it("a plugin-only rewrite does not move the personal last check", () => {
    // 회사 프로젝트만 점검했지만 개인 플러그인 때문에 personal.json도 방금 다시 쓰였습니다.
    renderBar({
      personal: report("personal", { generatedAt: ago(0), projects: checkedAt(ago(5)) }),
      local: report("local", { generatedAt: ago(0), projects: checkedAt(ago(0)) }),
      errors: [],
    });
    expect(within(lastCheckOf("개인 마지막 점검")).getByText("5시간 전")).toBeInTheDocument();
    expect(within(lastCheckOf("회사 마지막 점검")).getByText("방금")).toBeInTheDocument();
  });

  it("shows 없음 when a scope has no project row yet", () => {
    renderBar({
      personal: report("personal", { generatedAt: ago(2), projects: checkedAt(ago(2)) }),
      // 회사 프로젝트가 없어 장비 정보만 들어 있는 local.json입니다.
      local: report("local", {
        generatedAt: ago(0),
        devices: [deviceSection({ triedAt: ago(0), checkedAt: ago(0) })],
      }),
      errors: [],
    });
    expect(within(lastCheckOf("개인 마지막 점검")).getByText("2시간 전")).toBeInTheDocument();
    expect(within(lastCheckOf("회사 마지막 점검")).getByText("없음")).toBeInTheDocument();
  });
});
