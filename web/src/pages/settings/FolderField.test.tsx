import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { ApiError } from "../../api";
import { EMPTY_CONFIG, holdReply, type FakeHandler } from "../../test/fakeServer";
import { itemView, projectView } from "../../test/fixtures";
import { renderSettings } from "../../test/settingsHarness";
import type { ConfigResponse } from "../../types";

const PROJECT = projectView({ name: "demo-blog", path: "~/code/demo-blog" });
const TOOL = itemView({
  kind: "tool",
  name: "demo-kit",
  scope: "company",
  path: "~/tools/demo-kit",
});
const PROGRAM = itemView({ name: "node" });

// 폴더 고르는 창을 열 수 있는 서버의 설정입니다. (macOS의 화면 서버)
const withPicker =
  (overrides: Partial<ConfigResponse> = {}) =>
  () => ({
    ...EMPTY_CONFIG,
    folderPicker: true,
    ...overrides,
  });

const region = (name: string) => within(screen.getByRole("region", { name }));

// 창에서 고른 폴더(또는 취소면 null)로 답하는 틀입니다.
function picks(...answers: (string | null)[]): FakeHandler {
  let next = 0;
  return (method, path) => {
    if (method === "POST" && path === "/api/pick-folder") {
      return { body: { path: answers[Math.min(next++, answers.length - 1)] } };
    }
  };
}

describe("FolderField", () => {
  it("창을 열 수 없는 서버에서는 폴더 고르기 단추가 없다", async () => {
    const user = userEvent.setup();
    renderSettings(() => ({ ...EMPTY_CONFIG, folderPicker: false }));
    await user.click(region("등록한 항목").getByRole("button", { name: "새 도구" }));
    await user.click(region("등록한 프로젝트").getByRole("button", { name: "새 프로젝트" }));
    await user.click(region("추천").getByRole("button", { name: "폴더 더하기" }));
    await user.click(region("항목 추천").getByRole("button", { name: "폴더 더하기" }));
    expect(region("등록한 항목").getByLabelText("폴더")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /폴더 고르기$/ })).not.toBeInTheDocument();
  });

  it("여섯 폴더 칸 옆에 폴더 고르기 단추가 있고, 프로그램의 명령 칸에는 없다", async () => {
    const user = userEvent.setup();
    renderSettings(withPicker({ projects: [PROJECT], items: [TOOL, PROGRAM] }));
    const items = region("등록한 항목");
    const projects = region("등록한 프로젝트");

    await user.click(items.getByRole("button", { name: "새 도구" }));
    await user.click(projects.getByRole("button", { name: "새 프로젝트" }));
    await user.click(region("추천").getByRole("button", { name: "폴더 더하기" }));
    await user.click(region("항목 추천").getByRole("button", { name: "폴더 더하기" }));
    expect(items.getByRole("button", { name: "폴더 고르기" })).toBeEnabled();
    expect(projects.getByRole("button", { name: "폴더 고르기" })).toBeEnabled();
    expect(region("추천").getByRole("button", { name: "훑을 폴더 고르기" })).toBeEnabled();
    expect(
      region("항목 추천").getByRole("button", { name: "도구를 찾을 폴더 고르기" }),
    ).toBeEnabled();
    // 이름(aria-label)이 칸마다 달라도 단추에 보이는 글은 같습니다.
    expect(region("추천").getByRole("button", { name: "훑을 폴더 고르기" })).toHaveTextContent(
      /^폴더 고르기$/,
    );
    // 단추는 이름표 밖에 있어서 칸의 이름은 그대로입니다.
    expect(items.getByRole("textbox", { name: "폴더" })).toBeInTheDocument();

    await user.click(projects.getByRole("button", { name: "demo-blog 수정" }));
    const projectDialog = within(await screen.findByRole("dialog", { name: "프로젝트 수정" }));
    expect(projectDialog.getByRole("button", { name: "폴더 고르기" })).toBeEnabled();
    await user.click(projectDialog.getByRole("button", { name: "취소" }));

    await user.click(items.getByRole("button", { name: "도구 demo-kit 수정" }));
    const toolDialog = within(await screen.findByRole("dialog", { name: "항목 수정" }));
    expect(toolDialog.getByRole("button", { name: "폴더 고르기" })).toBeEnabled();
    await user.click(toolDialog.getByRole("button", { name: "취소" }));

    // 명령 칸은 폴더가 아니라 파일이나 이름이라 단추가 없습니다.
    await user.click(items.getByRole("button", { name: "프로그램 node 수정" }));
    const programDialog = within(await screen.findByRole("dialog", { name: "항목 수정" }));
    expect(programDialog.getByLabelText("명령 (없으면 이름)")).toBeInTheDocument();
    expect(programDialog.queryByRole("button", { name: /고르기$/ })).not.toBeInTheDocument();
  });

  it("새 프로그램 양식의 명령 칸에도 고르기 단추가 없다", async () => {
    const user = userEvent.setup();
    renderSettings(withPicker());
    const items = region("등록한 항목");
    await user.click(items.getByRole("button", { name: "새 프로그램" }));
    expect(items.getByLabelText("명령 (없으면 이름)")).toBeInTheDocument();
    expect(items.queryByRole("button", { name: /고르기$/ })).not.toBeInTheDocument();
  });

  it("고른 폴더를 칸에 넣고 보내지는 않으며, 칸에 적힌 글을 처음 보일 폴더로 보낸다", async () => {
    const user = userEvent.setup();
    const { bodies, writes } = renderSettings(withPicker(), picks("~/tools/demo-kit", "~/tools"));
    const items = region("등록한 항목");
    await user.click(items.getByRole("button", { name: "새 도구" }));
    const folder = items.getByLabelText("폴더");

    await user.click(items.getByRole("button", { name: "폴더 고르기" }));
    await waitFor(() => expect(folder).toHaveValue("~/tools/demo-kit"));
    // 고르기만으로는 등록하지 않습니다.
    expect(writes()).toEqual(["POST /api/pick-folder"]);
    expect(bodies()[0].body).toEqual({ start: "" });

    // 다시 누르면 지금 칸의 글에서 창이 열립니다.
    await user.click(items.getByRole("button", { name: "폴더 고르기" }));
    await waitFor(() => expect(folder).toHaveValue("~/tools"));
    expect(bodies()[1].body).toEqual({ start: "~/tools/demo-kit" });
  });

  it("창에서 취소하면 칸을 그대로 두고 아무 글도 보이지 않는다", async () => {
    const user = userEvent.setup();
    const { bodies, writes } = renderSettings(withPicker(), picks(null));
    const section = region("항목 추천");
    await user.click(section.getByRole("button", { name: "폴더 더하기" }));
    const folder = section.getByLabelText("도구를 찾을 폴더");
    await user.type(folder, "~/work");

    const button = section.getByRole("button", { name: "도구를 찾을 폴더 고르기" });
    await user.click(button);
    await waitFor(() => expect(writes()).toEqual(["POST /api/pick-folder"]));
    await waitFor(() => expect(button).not.toHaveAttribute("aria-disabled", "true"));
    expect(folder).toHaveValue("~/work");
    expect(section.queryByRole("alert")).not.toBeInTheDocument();
    expect(section.queryByRole("status")).not.toBeInTheDocument();
    // 칸에 보이는 글만이 아니라 양식이 든 값도 그대로입니다. 더하면 적어 둔 글이 갑니다.
    await user.click(section.getByRole("button", { name: "더하기" }));
    await waitFor(() => expect(writes()).toHaveLength(2));
    expect(bodies()[1]).toEqual({
      call: "POST /api/item-suggest/roots",
      body: { path: "~/work" },
    });
  });

  it("창이 열려 있는 동안 단추를 막고 어디에 열렸는지 알린다", async () => {
    const user = userEvent.setup();
    const server = holdReply(picks("~/code/demo-blog"), "POST", "/api/pick-folder");
    const { writes } = renderSettings(withPicker(), server.handle);
    const projects = region("등록한 프로젝트");
    await user.click(projects.getByRole("button", { name: "새 프로젝트" }));
    const button = projects.getByRole("button", { name: "폴더 고르기" });

    server.hold();
    await user.click(button);
    await waitFor(() => expect(server.held()).toBe(true));
    // disabled가 아니라 aria-disabled로 막습니다. disabled로 막으면 브라우저가 누른 단추에서 초점을 거둬(body로 떨어집니다)
    // 수정 대화상자의 Esc가 듣지 않습니다. jsdom은 막힌 단추에서 초점을 거두지 않으므로, 초점이 아니라 속성을 봅니다.
    expect(button).toHaveAttribute("aria-disabled", "true");
    expect(button).not.toBeDisabled();
    expect(button).toHaveFocus();
    expect(
      projects.getByText(
        "system-ops ui를 켠 맥에 폴더 고르는 창을 열었습니다. 보이지 않으면 다른 창 뒤를 보세요",
      ),
    ).toHaveAttribute("role", "status");
    // 막힌 동안에는 다시 눌러도(마우스, Enter, Space) 창을 또 열지 않습니다.
    await user.click(button);
    await user.keyboard("{Enter}");
    await user.keyboard(" ");
    expect(writes()).toEqual(["POST /api/pick-folder"]);
    // 그동안에도 칸에는 직접 적을 수 있습니다.
    expect(projects.getByLabelText("폴더")).toBeEnabled();

    await act(async () => server.release());
    await waitFor(() => expect(projects.getByLabelText("폴더")).toHaveValue("~/code/demo-blog"));
    expect(button).not.toHaveAttribute("aria-disabled", "true");
    expect(button).toHaveFocus();
    expect(
      projects.queryByText(/^system-ops ui를 켠 맥에 폴더 고르는 창을 열었습니다/),
    ).not.toBeInTheDocument();
  });

  it("창이 열린 동안 대화상자를 닫고 다른 항목을 열면, 늦게 온 답이 그 칸에 들어가지 않는다", async () => {
    const user = userEvent.setup();
    const OTHER = itemView({
      kind: "tool",
      name: "demo-extra",
      scope: "company",
      path: "~/tools/demo-extra",
    });
    const server = holdReply(picks("~/tools/demo-late"), "POST", "/api/pick-folder");
    const { reportError } = renderSettings(withPicker({ items: [TOOL, OTHER] }), server.handle);
    const items = region("등록한 항목");

    await user.click(items.getByRole("button", { name: "도구 demo-kit 수정" }));
    const first = within(await screen.findByRole("dialog", { name: "항목 수정" }));
    server.hold();
    await user.click(first.getByRole("button", { name: "폴더 고르기" }));
    await waitFor(() => expect(server.held()).toBe(true));
    await user.click(first.getByRole("button", { name: "취소" }));

    await user.click(items.getByRole("button", { name: "도구 demo-extra 수정" }));
    const second = within(await screen.findByRole("dialog", { name: "항목 수정" }));
    // 먼저 연 창이 아직 열려 있는 동안에도 새로 연 칸의 단추는 막히지 않습니다.
    expect(second.getByRole("button", { name: "폴더 고르기" })).not.toHaveAttribute(
      "aria-disabled",
      "true",
    );
    expect(second.queryByRole("status")).not.toBeInTheDocument();
    // 먼저 연 창의 답이 이제야 옵니다.
    await act(async () => {
      server.release();
      await new Promise<void>((resolve) => {
        setTimeout(resolve, 0);
      });
    });

    expect(second.getByLabelText("폴더")).toHaveValue("~/tools/demo-extra");
    expect(second.getByRole("button", { name: "폴더 고르기" })).not.toHaveAttribute(
      "aria-disabled",
      "true",
    );
    expect(second.queryByRole("status")).not.toBeInTheDocument();
    expect(reportError).not.toHaveBeenCalled();
  });

  it("창이 열린 동안 대화상자를 닫고 다른 프로젝트를 열면, 늦게 온 답이 그 칸에 들어가지 않는다", async () => {
    const user = userEvent.setup();
    const OTHER = projectView({
      name: "demo-notes",
      path: "~/code/demo-notes",
      remote: "git@example.com:demo/demo-notes.git",
    });
    const server = holdReply(picks("~/code/demo-late"), "POST", "/api/pick-folder");
    const { reportError } = renderSettings(
      withPicker({ projects: [PROJECT, OTHER] }),
      server.handle,
    );
    const projects = region("등록한 프로젝트");

    await user.click(projects.getByRole("button", { name: "demo-blog 수정" }));
    const first = within(await screen.findByRole("dialog", { name: "프로젝트 수정" }));
    server.hold();
    await user.click(first.getByRole("button", { name: "폴더 고르기" }));
    await waitFor(() => expect(server.held()).toBe(true));
    await user.click(first.getByRole("button", { name: "취소" }));

    await user.click(projects.getByRole("button", { name: "demo-notes 수정" }));
    const second = within(await screen.findByRole("dialog", { name: "프로젝트 수정" }));
    expect(second.getByRole("button", { name: "폴더 고르기" })).not.toHaveAttribute(
      "aria-disabled",
      "true",
    );
    await act(async () => {
      server.release();
      await new Promise<void>((resolve) => {
        setTimeout(resolve, 0);
      });
    });
    expect(second.getByLabelText("폴더")).toHaveValue("~/code/demo-notes");
    expect(second.getByRole("button", { name: "폴더 고르기" })).not.toHaveAttribute(
      "aria-disabled",
      "true",
    );
    expect(second.queryByRole("status")).not.toBeInTheDocument();
    expect(reportError).not.toHaveBeenCalled();
  });

  it("서버가 거절하면 그 글을 칸 아래에 보이고, 다음에 고르면 지운다", async () => {
    const user = userEvent.setup();
    const refusal = "폴더 고르는 창이 이미 열려 있습니다. 그 창을 닫은 뒤 다시 누르세요";
    let calls = 0;
    renderSettings(withPicker(), (method, path) => {
      if (method === "POST" && path === "/api/pick-folder") {
        calls += 1;
        if (calls === 1) return { status: 409, body: { error: refusal } };
        return { body: { path: "~/tools/demo-kit" } };
      }
    });
    const items = region("등록한 항목");
    await user.click(items.getByRole("button", { name: "새 도구" }));
    const folder = items.getByLabelText("폴더");
    await user.type(folder, "~/x");

    await user.click(items.getByRole("button", { name: "폴더 고르기" }));
    const alert = await items.findByRole("alert");
    expect(alert).toHaveTextContent(refusal);
    expect(alert).toHaveClass("text-sev-urgent");
    expect(folder).toHaveValue("~/x");

    await user.click(items.getByRole("button", { name: "폴더 고르기" }));
    await waitFor(() => expect(folder).toHaveValue("~/tools/demo-kit"));
    expect(items.queryByText(refusal)).not.toBeInTheDocument();
  });

  it("토큰이 틀리면(401) 칸이 아니라 위쪽 오류 띠로 넘긴다", async () => {
    const user = userEvent.setup();
    const { reportError } = renderSettings(withPicker(), (method, path) => {
      if (method === "POST" && path === "/api/pick-folder") {
        return { status: 401, body: { error: "토큰이 맞지 않습니다" } };
      }
    });
    const items = region("등록한 항목");
    await user.click(items.getByRole("button", { name: "새 도구" }));
    await user.click(items.getByRole("button", { name: "폴더 고르기" }));
    await waitFor(() => expect(reportError).toHaveBeenCalledTimes(1));
    expect(reportError.mock.calls[0][0]).toBeInstanceOf(ApiError);
    expect(items.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("단추가 있어도 빈 폴더로 보내려 하면 초점은 폴더 칸으로 간다", async () => {
    const user = userEvent.setup();
    const { writes } = renderSettings(withPicker());
    const items = region("등록한 항목");
    await user.click(items.getByRole("button", { name: "새 도구" }));
    await user.click(items.getByRole("button", { name: "도구 등록" }));
    expect(items.getByText("폴더를 입력하세요")).toBeInTheDocument();
    expect(items.getByLabelText("폴더")).toHaveFocus();

    const roots = region("추천");
    await user.click(roots.getByRole("button", { name: "폴더 더하기" }));
    await user.click(roots.getByRole("button", { name: "더하기" }));
    expect(roots.getByLabelText("훑을 폴더")).toHaveFocus();
    expect(writes()).toEqual([]);
  });
});
