// 장비 탭들이 함께 쓰는 조각 가운데 등록 화면으로 가는 링크를 봅니다.
import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ProgramRow, UpdateLogLook, UpdateLogRow } from "../lib/programs";
import { RegisterGuideContext } from "../state/useRegisterGuide";
import { programRow } from "../test/fixtures";
import { DIMMED, NoteWithLink, ProgramTable, RegisterLink, UpdateLogGroup } from "./programParts";

describe("RegisterLink", () => {
  it("hands the guide its name only when the link carries one", async () => {
    const user = userEvent.setup();
    const spy = vi.fn();
    render(
      <RegisterGuideContext value={spy}>
        <RegisterLink guideFor="demo-home" />
        <NoteWithLink text="demo" />
      </RegisterGuideContext>,
    );
    const [first, second] = screen.getAllByRole("link", { name: "등록 화면으로" });

    await user.click(first);
    expect(spy).toHaveBeenCalledTimes(1);
    expect(spy).toHaveBeenCalledWith("demo-home");

    // NoteWithLink의 링크는 이름을 건네지 않습니다.
    await user.click(second);
    expect(spy).toHaveBeenCalledTimes(1);

    expect(first).toHaveAttribute("href", "#settings");
    expect(second).toHaveAttribute("href", "#settings");
  });

  it("does_not_hand_the_name_over_on_a_click_with_a_modifier_key", () => {
    const spy = vi.fn();
    render(
      <RegisterGuideContext value={spy}>
        <RegisterLink guideFor="demo-home" />
      </RegisterGuideContext>,
    );
    const link = screen.getByRole("link", { name: "등록 화면으로" });
    for (const modifier of ["metaKey", "ctrlKey", "shiftKey", "altKey"]) {
      fireEvent.click(link, { [modifier]: true });
    }
    expect(spy).not.toHaveBeenCalled();
    fireEvent.click(link);
    expect(spy).toHaveBeenCalledTimes(1);
    expect(spy).toHaveBeenCalledWith("demo-home");
  });
});

describe("ProgramTable 업데이트 방식", () => {
  const CMD = "system-ops update program 'claude' --device 'demo-mini'";
  function row(overrides: Partial<ProgramRow> = {}): ProgramRow {
    return {
      name: "claude",
      version: "2.1.97",
      latest: "2.1.98",
      status: "behind",
      statusLabel: "업데이트 있음",
      suggestion: null,
      installText: "Claude 설치 프로그램",
      note: null,
      details: [],
      remark: null,
      vuln: null,
      vulnMissed: false,
      opinionLine: null,
      orderLine: null,
      lastUpdate: null,
      lastUpdateDimmed: false,
      guidePlace: null,
      update: null,
      ...overrides,
    };
  }
  // 그 이름 줄의 마지막 칸(업데이트 방식)입니다.
  function wayCell(name = "claude"): HTMLElement {
    const cells = within(screen.getByRole("row", { name: new RegExp(`^${name}\\b`) })).getAllByRole(
      "cell",
    );
    return cells[cells.length - 1];
  }

  it("draws the three lines of an updatable row", async () => {
    const user = userEvent.setup();
    const last = "12월 16일 21:40   2.1.97 → 2.1.98   올림";
    render(
      <ProgramTable
        rows={[
          row({
            opinionLine: "자동 업데이트 (올려도 됨)",
            lastUpdate: last,
            suggestion: CMD,
            guidePlace: "system-ops를 켠 장비에서",
          }),
        ]}
      />,
    );
    const cell = within(wayCell());
    expect(cell.getByText("자동 업데이트 (올려도 됨)")).toBeInTheDocument();
    // 세 칸 띄운 글은 접히지 않고 그대로 그려집니다(getByText는 공백을 접어 보므로 정규식으로 찾습니다).
    expect(cell.getByText(/^12월 16일 21:40\s+2\.1\.97 → 2\.1\.98\s+올림$/).textContent).toBe(last);
    expect(cell.getByText(/^12월 16일 21:40/)).toHaveClass("whitespace-pre");
    expect(cell.getByText("system-ops를 켠 장비에서")).toBeInTheDocument();
    expect(cell.getByText(CMD).tagName).toBe("CODE");
    await user.click(cell.getByRole("button", { name: "복사" }));
    expect(await navigator.clipboard.readText()).toBe(CMD);
  });

  it("draws the reason and the device place for a brew row", () => {
    render(
      <ProgramTable
        rows={[
          row({
            opinionLine: "자동 업데이트 (올려도 됨) · 이 설치 방법은 system-ops가 올리지 못합니다",
            suggestion: "brew upgrade gh",
            guidePlace: "demo-mini에서",
          }),
        ]}
      />,
    );
    const cell = within(wayCell());
    expect(
      cell.getByText("자동 업데이트 (올려도 됨) · 이 설치 방법은 system-ops가 올리지 못합니다"),
    ).toBeInTheDocument();
    expect(cell.getByText("demo-mini에서")).toBeInTheDocument();
    expect(cell.getByText("brew upgrade gh").tagName).toBe("CODE");
  });

  it("lets a long update mode line wrap between words", () => {
    const long =
      "자동 업데이트 (올려도 됨) · 회사 서버와 ssh 별칭이 같아 system-ops가 올리지 않습니다";
    render(<ProgramTable rows={[row({ opinionLine: long })]} />);
    const line = within(wayCell()).getByText(long);
    expect(line).toHaveClass("whitespace-normal");
    expect(line).toHaveClass("break-keep");
  });

  it("dims the last-result line only when the row says so", () => {
    const last = "12월 16일 21:40   2.1.97 → 2.1.98   도는 중";
    render(
      <ProgramTable
        rows={[
          row({ lastUpdate: last, lastUpdateDimmed: true }),
          row({ name: "gh", lastUpdate: last, lastUpdateDimmed: false }),
        ]}
      />,
    );
    const dimmed = within(wayCell()).getByText(/^12월 16일 21:40/);
    expect(dimmed).toHaveClass(DIMMED);
    expect(dimmed).toHaveClass("whitespace-pre");
    expect(within(wayCell("gh")).getByText(/^12월 16일 21:40/)).not.toHaveClass(DIMMED);
  });

  it("draws the order line under the update mode and above the last result", () => {
    const order = "처리 봇에게 넘김: 1.2.4 · 급함 · 1월 5일 07:10";
    const last = "12월 16일 21:40   2.1.97 → 2.1.98   올림";
    render(
      <ProgramTable
        rows={[
          row({ opinionLine: "자동 업데이트", orderLine: order, lastUpdate: last }),
          row({ name: "gh", orderLine: order }),
        ]}
      />,
    );
    const text = wayCell().textContent ?? "";
    expect(text.indexOf("자동 업데이트")).toBe(0);
    expect(text.indexOf(order)).toBeGreaterThan(text.indexOf("자동 업데이트"));
    expect(text.indexOf(last)).toBeGreaterThan(text.indexOf(order));
    // 이 줄만 있어도 "—"가 아니고 단추는 없습니다.
    expect(wayCell("gh").textContent).toBe(order);
    expect(within(wayCell("gh")).queryByRole("button")).not.toBeInTheDocument();
  });

  it("draws 안내만 alone and a dash when there is nothing", () => {
    render(
      <ProgramTable rows={[row({ opinionLine: "안내만 (ssh 별칭 없음)" }), row({ name: "gh" })]} />,
    );
    expect(wayCell().textContent).toBe("안내만 (ssh 별칭 없음)");
    expect(within(wayCell()).queryByRole("button")).not.toBeInTheDocument();
    expect(wayCell("gh").textContent).toBe("—");
  });

  it("shows a quoted command exactly as the report gave it", async () => {
    const user = userEvent.setup();
    const quoted = "system-ops update program 'a'\\''b' --device 'demo-mini'";
    render(
      <ProgramTable
        rows={[
          row({ suggestion: quoted, guidePlace: "system-ops를 켠 장비에서" }),
          row({ name: "gh", opinionLine: "안내만 (ssh 별칭 없음)" }),
        ]}
      />,
    );
    expect(within(wayCell()).getByText(quoted).textContent).toBe(quoted);
    expect(within(wayCell()).getByText(quoted)).toHaveClass("whitespace-pre-wrap");
    await user.click(within(wayCell()).getByRole("button", { name: "복사" }));
    expect(await navigator.clipboard.readText()).toBe(quoted);
    // suggestion이 없는 줄에는 셋째 줄이 없습니다.
    expect(wayCell("gh").textContent).toBe("안내만 (ssh 별칭 없음)");
  });

  it("has no 올리기 button and no 안내 badge", () => {
    render(
      <ProgramTable
        rows={[
          row({
            opinionLine: "자동 업데이트 (올려도 됨)",
            suggestion: CMD,
            guidePlace: "system-ops를 켠 장비에서",
          }),
        ]}
      />,
    );
    expect(screen.queryByRole("button", { name: /올리기/ })).not.toBeInTheDocument();
    expect(screen.queryByText("안내")).not.toBeInTheDocument();
  });
});

describe("ProgramTable 취약점 줄", () => {
  // 그 이름 줄의 첫 칸(이름)입니다.
  function nameCell(name = "claude"): HTMLElement {
    const row = screen.getByRole("row", { name: new RegExp(`^${name}\\b`) });
    return within(row).getAllByRole("cell")[0];
  }

  it("draws the line with its badge and the missed text under the ended text", () => {
    const texts = [
      "~/.local/bin/claude",
      "2.x는 지원이 끝났습니다.",
      "취약점 3개 · 고친 버전 2.1.98 (없는 것 1개)",
      "취약점 확인 못 함",
    ];
    render(
      <ProgramTable
        rows={[
          programRow({
            note: texts[0],
            details: ["실제 파일 ~/.local/share/claude/versions/2.1.97"],
            remark: texts[1],
            vuln: { text: texts[2], severity: "high" },
            vulnMissed: true,
          }),
        ]}
      />,
    );
    const cell = within(nameCell());
    const nodes = texts.map((text) => cell.getByText(text));
    // 위에서부터 읽은 파일, 지원 종료의 글, 취약점 줄, 확인 못 함의 차례입니다.
    for (const [index, node] of nodes.slice(1).entries()) {
      expect(
        nodes[index].compareDocumentPosition(node) & Node.DOCUMENT_POSITION_FOLLOWING,
      ).toBeTruthy();
      // 펼치는 상자 밖의 줄이라 접히지 않습니다.
      expect(node.closest("details")).toBeNull();
    }
    const badge = cell.getByText("높음");
    expect(badge).toHaveClass("text-sev-high");
    // 배지는 취약점 줄 안에 있고, 두 줄은 낱말 사이에서 줄을 바꿔 표를 옆으로 밀지 않습니다.
    const line = badge.parentElement;
    expect(line).toContainElement(nodes[2]);
    expect(line).not.toContainElement(nodes[3]);
    expect(line).toHaveClass("whitespace-normal", "break-keep");
    expect(nodes[3]).toHaveClass("whitespace-normal", "break-keep");
  });

  it("draws the malicious text with the 긴급 badge", () => {
    const text = "악성으로 알려진 버전 · 지우고 비밀값을 바꾸세요";
    render(<ProgramTable rows={[programRow({ vuln: { text, severity: "urgent" } })]} />);
    const cell = within(nameCell());
    expect(cell.getByText(text)).toBeInTheDocument();
    expect(cell.getByText("긴급")).toHaveClass("text-sev-urgent");
    expect(cell.queryByText("취약점 확인 못 함")).not.toBeInTheDocument();
  });

  it("draws only the missed text on a missed row and nothing on a plain row", () => {
    render(<ProgramTable rows={[programRow({ vulnMissed: true }), programRow({ name: "gh" })]} />);
    // 등급 배지 없이 이름과 그 글뿐입니다.
    expect(nameCell().textContent).toBe("claude취약점 확인 못 함");
    expect(nameCell("gh").textContent).toBe("gh");
  });
});

describe("UpdateLogGroup", () => {
  const LOG_ROW: UpdateLogRow = {
    key: "0",
    at: "12월 17일 03:00",
    name: "claude",
    versions: "2.1.98 → 2.1.100",
    result: "실패 (올린 뒤 버전이 2.1.98입니다)",
    route: "올려도 됨",
  };
  const look = (overrides: Partial<UpdateLogLook> = {}): UpdateLogLook => ({
    readText: "12월 17일 09:02에 읽음",
    note: null,
    rows: [LOG_ROW, { ...LOG_ROW, key: "1", name: "codex" }],
    dimmed: false,
    ...overrides,
  });

  it("renders no group when the section has no updateLog", () => {
    const { container } = render(<UpdateLogGroup look={null} />);
    expect(container).toBeEmptyDOMElement();
  });

  it("draws the head, the read time and the five columns", () => {
    render(<UpdateLogGroup look={look()} />);
    const group = within(screen.getByRole("region", { name: "업데이트 기록" }));
    expect(group.getByRole("heading", { name: "업데이트 기록" })).toBeInTheDocument();
    expect(group.getByText("(2)")).toBeInTheDocument();
    expect(group.getByText("12월 17일 09:02에 읽음")).toBeInTheDocument();
    expect(group.getAllByRole("columnheader").map((h) => h.textContent)).toEqual([
      "때",
      "이름",
      "버전",
      "결과",
      "길",
    ]);
    const [, first] = group.getAllByRole("row");
    expect(
      within(first)
        .getAllByRole("cell")
        .map((c) => c.textContent),
    ).toEqual([
      "12월 17일 03:00",
      "claude",
      "2.1.98 → 2.1.100",
      "실패 (올린 뒤 버전이 2.1.98입니다)",
      "올려도 됨",
    ]);
  });

  it("lets a long record name wrap anywhere", () => {
    const long = `demo-${"x".repeat(120)}\\u{7}`;
    render(<UpdateLogGroup look={look({ rows: [{ ...LOG_ROW, name: long }] })} />);
    const name = screen.getByText(long);
    expect(name).toHaveClass("whitespace-normal");
    expect(name).toHaveClass("break-all");
  });

  it("draws the dimmed table under the unread line", () => {
    const view = render(
      <UpdateLogGroup
        look={look({ note: "이번 점검에서 기록을 읽지 못했습니다.", dimmed: true })}
      />,
    );
    expect(screen.getByText("이번 점검에서 기록을 읽지 못했습니다.")).toBeInTheDocument();
    expect(screen.getByRole("table").closest(`.${DIMMED}`)).not.toBeNull();
    view.unmount();
    // 줄이 없으면 표와 수 없이 한 줄만 그립니다.
    render(
      <UpdateLogGroup
        look={look({
          note: "이 장비에 남은 업데이트 기록이 없습니다.",
          rows: [],
          readText: null,
        })}
      />,
    );
    expect(screen.getByText("이 장비에 남은 업데이트 기록이 없습니다.")).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
    expect(screen.queryByText(/^\(\d+\)$/)).not.toBeInTheDocument();
  });
});
