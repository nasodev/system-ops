import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { lookup } from "../test/fixtures";
import { LookupSummary } from "./LookupSummary";

const NOW = new Date("2026-11-04T00:00:00Z");
const THREE_DAYS_AGO = "2026-11-01T00:00:00Z";

// 출처 이름과 배지를 함께 감싼 한 쌍(마우스를 올리면 보이는 title이 붙은 곳)입니다.
function pairOf(source: string): HTMLElement {
  const pair = screen.getByText(source).closest<HTMLElement>("[title]");
  if (!pair) throw new Error(`${source}의 쌍을 찾지 못했습니다`);
  return pair;
}

describe("LookupSummary", () => {
  it("shows how old a cached lookup is, and the last lookup time as the title", () => {
    render(
      <LookupSummary
        lookups={[lookup({ source: "osv", cached: true, at: THREE_DAYS_AGO })]}
        now={NOW}
      />,
    );
    expect(screen.getByText("캐시 3일 전")).toBeInTheDocument();
    expect(pairOf("osv")).toHaveAttribute(
      "title",
      `마지막 조회 ${new Date(THREE_DAYS_AGO).toLocaleString("ko-KR")}`,
    );
  });

  it("keeps ok, 실패 and 오프라인 badges, and puts the error under the time", () => {
    const at = "2026-11-03T23:00:00Z";
    render(
      <LookupSummary
        lookups={[
          lookup({ source: "osv", at }),
          lookup({ source: "kev", ok: false, error: "시간 초과", at }),
          lookup({ source: "npm", ok: false, error: "오프라인이라 조회하지 않음", at }),
        ]}
        now={NOW}
      />,
    );
    const when = `마지막 조회 ${new Date(at).toLocaleString("ko-KR")}`;
    expect(pairOf("osv")).toHaveTextContent("osvok");
    expect(pairOf("osv")).toHaveAttribute("title", when);
    expect(pairOf("kev")).toHaveTextContent("kev실패");
    expect(pairOf("kev")).toHaveAttribute("title", `${when}\n시간 초과`);
    expect(pairOf("npm")).toHaveTextContent("npm오프라인");
  });

  it("keeps each source and its badge on one line", () => {
    render(
      <LookupSummary
        lookups={[lookup({ source: "endoflife", cached: true, at: THREE_DAYS_AGO })]}
        now={NOW}
      />,
    );
    // 폭 400px에서도 "출처 + 배지" 한 쌍은 끊기지 않고, 쌍 단위로 다음 줄로 넘어갑니다.
    expect(pairOf("endoflife").className).toMatch(/\bwhitespace-nowrap\b/);
    expect(pairOf("endoflife").className).toMatch(/\bshrink-0\b/);
  });
});
