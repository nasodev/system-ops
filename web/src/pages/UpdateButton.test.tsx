// 프로그램 표의 `올리기` 단추와 확인 창, 그 아래 줄의 시험입니다. 손으로 지은 UpdatesApi로 ProgramTable을 그리고,
// 받은 값을 그리는지만 봅니다(상태를 바꾸는 것은 state/useUpdates.ts의 일입니다).
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ProgramRow } from "../lib/programs";
import { NO_UPDATES, updateKey, updateNote, type UpdateNote, type UpdatesApi } from "../lib/update";
import { deviceView, programRow } from "../test/fixtures";
import type { UpdateBranch } from "../types";
import { ProgramTable } from "./programParts";

const MINI = deviceView({
  name: "demo-mini",
  kind: "pc",
  scope: "personal",
  ssh: "demo-mini-alias",
});
const BOOK = deviceView({
  name: "demo-book",
  kind: "pc",
  scope: "personal",
  ssh: "demo-book-alias",
});
const KEY = updateKey("demo-mini", "claude");
const RUNNING = "올리는 중입니다. 몇 분 걸릴 수 있습니다. 이 탭을 닫아도 올리기는 계속 돕니다.";
const DONE: UpdateNote = {
  text: "2.1.97 → 2.1.98 올림 · 표와 업데이트 기록은 지금 점검 뒤에 바뀝니다",
  role: "status",
  done: true,
  tone: "plain",
};

// 손으로 지은 상태입니다. busy는 Task 9의 훅처럼 running과 following에서 짓습니다.
function updatesOf(overrides: Partial<UpdatesApi> = {}): UpdatesApi {
  const merged = { ...NO_UPDATES, run: vi.fn(async () => {}), ...overrides };
  return { ...merged, busy: merged.running !== null || merged.following };
}

function table(
  rows: ProgramRow[],
  updates: UpdatesApi,
  { dimmed = false, checking = false, device = MINI } = {},
) {
  return <ProgramTable rows={rows} dimmed={dimmed} updating={{ updates, device, checking }} />;
}

const button = (name = "claude") => screen.getByRole("button", { name: `${name} 올리기` });
const noButton = (name = "claude") =>
  expect(screen.queryByRole("button", { name: `${name} 올리기` })).not.toBeInTheDocument();

describe("UpdateButton", () => {
  it("shows 올리기 with its accessible name on a row that offers it", () => {
    render(table([programRow(), programRow({ name: "gh", update: null })], updatesOf()));
    expect(button()).toHaveTextContent(/^올리기$/);
    noButton("gh");
    // 단추는 업데이트 방식의 첫 줄 안에 있습니다. 두 줄의 글이 같아 claude의 줄 안에서 찾습니다.
    const claudeRow = within(screen.getByRole("row", { name: /^claude\b/ }));
    expect(
      claudeRow.getByText("자동 업데이트 (올려도 됨)", { selector: "span" }).parentElement,
    ).toContainElement(button());
  });

  it("shows no button on a dimmed table or after an 올림 result", () => {
    render(table([programRow()], updatesOf(), { dimmed: true }));
    noButton();
    cleanup();

    render(table([programRow()], updatesOf({ notes: new Map([[KEY, DONE]]) })));
    noButton();
    expect(screen.getByRole("status")).toHaveTextContent(DONE.text);
  });

  it("the confirm dialog shows the device, the versions and the way in", async () => {
    const user = userEvent.setup();
    render(table([programRow({ version: "2.1.98", latest: "2.1.101" })], updatesOf()));
    await user.click(button());
    const dialog = screen.getByRole("dialog", { name: "프로그램 올리기" });
    expect(dialog).toHaveFocus();
    const inside = within(dialog);
    for (const text of [
      "demo-mini(개발 PC · 개인)의 claude를 올립니다.",
      "지금 깔린 버전",
      "2.1.98",
      "올릴 버전",
      "나온 지 3일이 지난 가장 새 버전(급한 취약점을 고친 버전은 3일을 기다리지 않음). 누른 뒤에 정합니다",
      "점검이 본 최신",
      "2.1.101",
      "ssh 별칭 demo-mini-alias로 들어가 올립니다. 몇 분 걸릴 수 있습니다.",
    ]) {
      expect(inside.getByText(text)).toBeInTheDocument();
    }
    expect(inside.getAllByRole("button").map((b) => b.textContent)).toEqual(["취소", "올리기"]);
  });

  it("취소 sends nothing and 올리기 closes the dialog first and calls run once", async () => {
    const user = userEvent.setup();
    const run = vi.fn(async () => {});
    render(table([programRow()], updatesOf({ run })));
    const dialog = () => screen.queryByRole("dialog", { name: "프로그램 올리기" });
    const openDialog = () => screen.getByRole("dialog", { name: "프로그램 올리기" });

    await user.click(button());
    await user.click(within(openDialog()).getByRole("button", { name: "취소" }));
    expect(dialog()).not.toBeInTheDocument();
    expect(run).not.toHaveBeenCalled();

    await user.click(button());
    await user.keyboard("{Escape}");
    expect(dialog()).not.toBeInTheDocument();
    expect(run).not.toHaveBeenCalled();

    await user.click(button());
    await user.click(within(openDialog()).getByRole("button", { name: "올리기" }));
    expect(dialog()).not.toBeInTheDocument();
    expect(run).toHaveBeenCalledTimes(1);
    expect(run).toHaveBeenCalledWith({ device: "demo-mini", kind: "program", name: "claude" });
  });

  it("a press outside the dialog closes it and sends nothing, and Enter right after opening sends nothing", async () => {
    const user = userEvent.setup();
    const run = vi.fn(async () => {});
    render(table([programRow()], updatesOf({ run })));
    const dialog = () => screen.queryByRole("dialog", { name: "프로그램 올리기" });

    await user.click(button());
    // 바깥은 창을 둘러싼 어두운 바탕입니다.
    const backdrop = dialog()?.parentElement;
    expect(backdrop).toBeInstanceOf(HTMLElement);
    await user.click(backdrop as HTMLElement);
    expect(dialog()).not.toBeInTheDocument();
    expect(run).not.toHaveBeenCalled();

    // 열린 창은 제 몸에 초점이 있어 Enter가 어느 단추도 누르지 않습니다. 창은 열린 채이고 보내지 않습니다.
    await user.click(button());
    await user.keyboard("{Enter}");
    expect([dialog() !== null, run.mock.calls.length]).toEqual([true, 0]);
  });

  it("the dialog does not come back by itself after the button condition went away and returned", async () => {
    const user = userEvent.setup();
    const run = vi.fn(async () => {});
    const u = updatesOf({ run });
    const { rerender } = render(table([programRow()], u));
    await user.click(button());
    expect(screen.getByRole("dialog", { name: "프로그램 올리기" })).toBeInTheDocument();

    rerender(table([programRow()], u, { dimmed: true }));
    noButton();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    rerender(table([programRow()], u));
    expect(button()).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(run).not.toHaveBeenCalled();
  });

  it("the running row shows the spinner, aria-disabled and the progress line", async () => {
    const user = userEvent.setup();
    render(table([programRow()], updatesOf({ running: KEY })));
    await user.click(button());
    expect(button()).toBeEnabled();
    expect(button()).toHaveAttribute("aria-disabled", "true");
    expect(button().querySelector(".animate-spin")).not.toBeNull();
    expect(screen.getByText(RUNNING)).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("other rows are disabled with the title while one runs or is followed", () => {
    render(table([programRow(), programRow({ name: "gh" })], updatesOf({ running: KEY })));
    expect(button("gh")).toBeDisabled();
    expect(button("gh")).toHaveAttribute("title", "다른 올리기가 끝난 뒤에 누르세요");
    expect(screen.getAllByText(RUNNING)).toHaveLength(1);
    cleanup();

    render(table([programRow()], updatesOf({ following: true })));
    expect(button()).toBeDisabled();
    expect(button()).toHaveAttribute("title", "다른 올리기가 끝난 뒤에 누르세요");
    expect(screen.queryByText(RUNNING)).not.toBeInTheDocument();
  });

  it("the button is disabled with the check title while a check runs", () => {
    render(table([programRow()], updatesOf(), { checking: true }));
    expect(button()).toBeDisabled();
    expect(button()).toHaveAttribute("title", "점검이 끝난 뒤에 누르세요");
    expect(button().querySelector(".animate-spin")).toBeNull();
  });

  it("a result line is a status for 올림 and 올리지 않음 and an alert for the rest", () => {
    const notes: UpdateNote[] = [
      { text: "올리지 않음 (올려도 됨이 아님)", role: "status", done: false, tone: "plain" },
      { text: "하지 못함 (설정을 다시 읽지 못함)", role: "alert", done: false, tone: "blocked" },
    ];
    for (const note of notes) {
      cleanup();
      render(table([programRow()], updatesOf({ notes: new Map([[KEY, note]]) })));
      const line = screen.getByText(note.text);
      expect(line).toHaveAttribute("role", note.role);
    }
  });

  it("올리지 않음, 하지 못함 and 실패 are drawn so that they look different", () => {
    // 줄의 글은 갈래에서 updateNote가 지은 그대로입니다. 실패는 서버의 글 뒤에 안내가 붙어 앞만 봅니다.
    const lineOf = (branch: UpdateBranch, text: string) => {
      cleanup();
      const note = updateNote({ kind: "result", result: { branch, text } });
      render(table([programRow()], updatesOf({ notes: new Map([[KEY, note]]) })));
      return screen.getByText(text, { exact: false });
    };
    const skipped = lineOf("skipped", "올리지 않음 (올려도 됨이 아님)");
    expect(skipped).toHaveAttribute("role", "status");
    expect(skipped).not.toHaveClass("text-sev-high");
    expect(skipped).not.toHaveClass("text-sev-urgent");

    const blocked = lineOf("blocked", "하지 못함 (설정을 다시 읽지 못함)");
    expect(blocked).toHaveAttribute("role", "alert");
    expect(blocked).toHaveClass("text-sev-high");
    expect(blocked).not.toHaveClass("text-sev-urgent");

    const failed = lineOf("failed", "실패 (종료 코드 1)");
    expect(failed).toHaveAttribute("role", "alert");
    expect(failed).toHaveClass("text-sev-urgent");
    expect(failed).not.toHaveClass("text-sev-high");
  });

  it("a running row keeps its progress line when the button condition goes away", () => {
    const { rerender } = render(table([programRow()], updatesOf({ running: KEY })));
    expect(screen.getByText(RUNNING)).toBeInTheDocument();

    rerender(
      table(
        [programRow({ update: null, opinionLine: "안내만 (ssh 별칭 없음)" })],
        updatesOf({ running: KEY }),
      ),
    );
    noButton();
    expect(screen.getByText(RUNNING)).toBeInTheDocument();

    const failed: UpdateNote = {
      text: "하지 못함 (설정을 다시 읽지 못함)",
      role: "alert",
      done: false,
      tone: "blocked",
    };
    rerender(
      table([programRow()], updatesOf({ notes: new Map([[KEY, failed]]) }), { dimmed: true }),
    );
    noButton();
    expect(screen.getByRole("alert")).toHaveTextContent(failed.text);
  });

  it("a result shows only on the row of its device", () => {
    const u = updatesOf({ notes: new Map([[KEY, DONE]]) });
    render(
      <>
        {table([programRow()], u)}
        {table([programRow({ update: { device: "demo-book" } })], u, { device: BOOK })}
      </>,
    );
    const [mini, book] = screen.getAllByRole("table");
    expect(within(mini).getByRole("status")).toHaveTextContent(DONE.text);
    expect(within(mini).queryByRole("button", { name: "claude 올리기" })).not.toBeInTheDocument();
    expect(within(book).queryByRole("status")).not.toBeInTheDocument();
    expect(within(book).getByRole("button", { name: "claude 올리기" })).toBeInTheDocument();
  });
});
