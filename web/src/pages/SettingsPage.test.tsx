import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ComponentProps } from "react";
import { describe, expect, it, vi } from "vitest";
import { ApiError } from "../api";
import { registerGuideText } from "../lib/deployActions";
import { EMPTY_CONFIG, holdReply, installFakeServer, type FakeHandler } from "../test/fakeServer";
import { candidate, deviceView, itemCandidate, itemView } from "../test/fixtures";
import type { ConfigResponse, ItemView } from "../types";
import { SettingsPage } from "./SettingsPage";

function configWith(items: ItemView[] = []): ConfigResponse {
  return { ...EMPTY_CONFIG, items };
}

// 가짜 서버: 항목 더하기는 201, 지우기는 204로 답합니다. 다른 응답은 handle이 정합니다. guide로 안내 띠의 props를 넘깁니다.
function setup(
  config: ConfigResponse = configWith(),
  handle: FakeHandler = () => undefined,
  guide: Pick<ComponentProps<typeof SettingsPage>, "guide" | "onDismissGuide"> = {},
) {
  sessionStorage.setItem("system-ops-token", "test-token");
  const server = installFakeServer((method, path, body) => {
    const custom = handle(method, path, body);
    if (custom) return custom;
    if (method === "POST") return { status: 201, body: {} };
    if (method === "DELETE") return { status: 204 };
    return undefined;
  });
  const refresh = vi.fn(async () => {});
  const reportError = vi.fn();
  const view = render(
    <SettingsPage config={config} refresh={refresh} reportError={reportError} {...guide} />,
  );
  // 읽기(추천 불러오기 등)를 뺀, 바꾸는 요청만 모읍니다.
  const writes = () => server.calls.filter((c) => !c.startsWith("GET "));
  return { ...server, refresh, reportError, view, writes };
}

function itemsSection() {
  return screen.getByRole("region", { name: "등록한 항목" });
}

describe("SettingsPage", () => {
  it("is titled 등록 and no longer talks about groups", () => {
    setup();
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("등록");
    expect(screen.getByText("관리할 장비와 프로젝트, 장비 항목을 등록합니다.")).toBeInTheDocument();
    expect(document.body).not.toHaveTextContent("그룹");
    for (const name of [
      "장비",
      "등록한 프로젝트",
      "추천",
      "개인 계정",
      "등록한 항목",
      "항목 추천",
    ]) {
      expect(screen.getByRole("region", { name })).toBeInTheDocument();
    }
  });

  it("구역이 장비, 등록한 프로젝트, 추천, 개인 계정, 등록한 항목, 항목 추천 순서로 보인다", () => {
    setup();
    expect(screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent)).toEqual([
      "장비",
      "등록한 프로젝트",
      "추천",
      "개인 계정",
      "등록한 항목",
      "항목 추천",
    ]);
  });

  it("플러그인 구역이 없다", async () => {
    const { calls } = setup();
    await within(screen.getByRole("region", { name: "항목 추천" })).findByText(
      "추천할 항목이 없습니다",
    );
    expect(screen.queryByRole("region", { name: "플러그인" })).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "플러그인" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "플러그인 추가" })).not.toBeInTheDocument();
    expect(screen.queryByText("등록된 플러그인이 없습니다")).not.toBeInTheDocument();
    expect(calls.some((c) => c.includes("/api/plugins"))).toBe(false);
  });

  it("shows the notices from the config, one line each", () => {
    setup({
      ...configWith(),
      notices: ["옛 설정의 [[projects]] 2개는 옮기지 않았습니다", "설정을 새 모양으로 다시 씁니다"],
    });
    const first = screen.getByText("옛 설정의 [[projects]] 2개는 옮기지 않았습니다");
    const second = screen.getByText("설정을 새 모양으로 다시 씁니다");
    expect(first).not.toBe(second);
    // 저장 위치 안내와 같은 모양으로 보입니다.
    expect(first).toHaveClass("text-muted-foreground");
    expect(first.className).toBe(
      screen.getByText(/이 설정은 이 맥의 ~\/.config\/system-ops\//).className,
    );
  });

  it("shows the storage note and the item list", () => {
    setup(configWith([itemView({ name: "demo-cli", command: "demo" })]));
    expect(
      screen.getByText(
        "이 설정은 이 맥의 ~/.config/system-ops/ 에만 저장되고 저장소에는 들어가지 않습니다.",
      ),
    ).toBeInTheDocument();
    const row = within(itemsSection()).getByRole("row", { name: /^— 프로그램 demo-cli\b/ });
    expect(within(row).getByText("demo", { selector: "code" })).toBeInTheDocument();
  });

  it("sends a 401 to the page-level handler instead of the form", async () => {
    const user = userEvent.setup();
    const { reportError } = setup(configWith(), (method) =>
      method === "POST" ? { status: 401, body: { error: "토큰이 맞지 않습니다" } } : undefined,
    );
    const form = within(itemsSection());
    await user.click(form.getByRole("button", { name: "새 도구" }));
    await user.type(form.getByLabelText("폴더"), "~/tools/demo-kit");
    await user.click(form.getByRole("button", { name: "도구 등록" }));
    await waitFor(() => expect(reportError).toHaveBeenCalledTimes(1));
    expect(reportError.mock.calls[0][0]).toBeInstanceOf(ApiError);
    expect(form.queryByText("토큰이 맞지 않습니다")).not.toBeInTheDocument();
  });

  it("confirms an item delete in a dialog, then deletes and refreshes", async () => {
    const user = userEvent.setup();
    const { writes, refresh } = setup(configWith([itemView({ kind: "tool", name: "demo-kit" })]));
    await user.click(screen.getByRole("button", { name: "도구 demo-kit 삭제" }));

    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("항목 삭제")).toBeInTheDocument();
    expect(
      within(dialog).getByText(
        "demo-kit 항목을 등록에서 뺍니다. 폴더와 설치된 것은 지우지 않습니다.",
      ),
    ).toBeInTheDocument();
    expect(writes()).toEqual([]);

    // 취소하면 아무것도 부르지 않습니다.
    await user.click(within(dialog).getByRole("button", { name: "취소" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(writes()).toEqual([]);

    await user.click(screen.getByRole("button", { name: "도구 demo-kit 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() => expect(refresh).toHaveBeenCalledTimes(1));
    expect(writes()).toEqual(["DELETE /api/items?kind=tool&name=demo-kit"]);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("sends a failed delete to the banner and still reloads the list", async () => {
    const user = userEvent.setup();
    const { reportError, refresh } = setup(
      configWith([itemView({ name: "demo-cli" })]),
      (method) =>
        method === "DELETE"
          ? { status: 404, body: { error: "프로그램을 찾을 수 없습니다: demo-cli" } }
          : undefined,
    );
    await user.click(screen.getByRole("button", { name: "프로그램 demo-cli 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() => expect(reportError).toHaveBeenCalledTimes(1));
    expect((reportError.mock.calls[0][0] as ApiError).message).toBe(
      "프로그램을 찾을 수 없습니다: demo-cli",
    );
    expect(refresh).toHaveBeenCalledTimes(1);
    // 오류 띠를 지우지 않도록, 목록을 다시 불러온 다음에 오류를 알립니다.
    expect(refresh.mock.invocationCallOrder[0]).toBeLessThan(
      reportError.mock.invocationCallOrder[0],
    );
  });

  it("field_errors_are_described_and_focused", async () => {
    const user = userEvent.setup();
    setup();
    const items = within(itemsSection());
    await user.click(items.getByRole("button", { name: "새 도구" }));
    // 빈 양식을 보내면 오류 칸(폴더)으로 초점이 가고, 오류 문구와 이어집니다.
    await user.click(items.getByRole("button", { name: "도구 등록" }));
    const path = items.getByLabelText("폴더");
    expect(path).toHaveFocus();
    expect(path).toHaveAttribute("aria-invalid", "true");
    const message = items.getByText("폴더를 입력하세요");
    expect(path.getAttribute("aria-describedby")).toBe(message.id);
    expect(message.id).not.toBe("");
    // 오류가 없는 칸에는 둘 다 없습니다.
    const remote = items.getByLabelText("원격 이름 (없으면 origin)");
    expect(remote).not.toHaveAttribute("aria-describedby");
    expect(remote).not.toHaveAttribute("aria-invalid");
  });

  it("moves focus to the server error message when the server refuses", async () => {
    const user = userEvent.setup();
    const message = "git 저장소가 아닙니다";
    setup(configWith(), (method) =>
      method === "POST" ? { status: 400, body: { error: message } } : undefined,
    );
    const form = within(itemsSection());
    await user.click(form.getByRole("button", { name: "새 도구" }));
    await user.type(form.getByLabelText("폴더"), "~/tools/none");
    await user.click(form.getByRole("button", { name: "도구 등록" }));
    expect(await form.findByText(message)).toHaveFocus();
  });

  it("moves focus to the section heading after a successful delete", async () => {
    const user = userEvent.setup();
    setup(configWith([itemView({ name: "demo-cli" })]));
    await user.click(screen.getByRole("button", { name: "프로그램 demo-cli 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() =>
      expect(within(itemsSection()).getByRole("heading", { name: "등록한 항목" })).toHaveFocus(),
    );
  });

  it("shows a short message instead of the lists when the config could not be loaded", () => {
    render(<SettingsPage config={null} refresh={async () => {}} reportError={() => {}} />);
    expect(screen.getByText(/설정을 불러오지 못했습니다/)).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "등록한 항목" })).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "항목 추천" })).not.toBeInTheDocument();
  });

  // 눌린 모양은 기본 단추의 aria-expanded: class에 달려 있습니다. 단추마다 속성이 열림을 따라가는지, 그 class가 있는 변형인지 봅니다.
  it("열어 두는 단추 여덟은 닫혀 있으면 aria-expanded가 false이고 열면 true이며, 눌린 모양이 있는 기본 단추다", async () => {
    const user = userEvent.setup();
    setup(
      // 이 장비를 등록해 둔 설정입니다. (등록하지 않았으면 "새 장비"는 열린 채 막혀 있습니다)
      { ...EMPTY_CONFIG, devices: [deviceView({ isThis: true })], thisDevice: "demo-mac" },
      (method, path) => {
        // 숨긴 것이 하나씩 있어야 숨긴 것을 보는 단추 둘이 보입니다.
        if (method === "GET" && path === "/api/suggestions") {
          return { body: { candidates: [candidate({ hidden: true })], missingRoots: [] } };
        }
        if (method === "GET" && path === "/api/item-suggestions") {
          return {
            body: { candidates: [itemCandidate({ hidden: true })], missingRoots: [], warnings: [] },
          };
        }
        return undefined;
      },
    );
    const buttons: [string, string][] = [
      ["장비", "새 장비"],
      ["등록한 프로젝트", "새 프로젝트"],
      ["등록한 항목", "새 도구"],
      ["등록한 항목", "새 프로그램"],
      ["추천", "폴더 더하기"],
      ["항목 추천", "폴더 더하기"],
      ["추천", "숨긴 것 보기 (1)"],
      ["항목 추천", "숨긴 후보 보기 (1)"],
    ];
    for (const [region, name] of buttons) {
      const where = `${region} ${name}`;
      const button = await within(screen.getByRole("region", { name: region })).findByRole(
        "button",
        { name },
      );
      expect(button, where).toHaveAttribute("aria-expanded", "false");
      expect(button.className, where).toContain("aria-expanded:");
      await user.click(button);
      expect(button, where).toHaveAttribute("aria-expanded", "true");
    }
  });

  it("이 장비를 등록하지 않아 양식이 열려 있는 동안 새 장비는 펼친 단추이고 막혀 있다", () => {
    setup();
    const button = within(screen.getByRole("region", { name: "장비" })).getByRole("button", {
      name: "새 장비",
    });
    expect(button).toHaveAttribute("aria-expanded", "true");
    expect(button).toBeDisabled();
  });

  it("shows the register guide on top and closes it", async () => {
    const user = userEvent.setup();
    const onDismissGuide = vi.fn();
    const { view } = setup(configWith(), () => undefined, { guide: "demo-home", onDismissGuide });

    const text = screen.getByText(registerGuideText("demo-home"));
    expect(text).toBeVisible();
    const banner = text.closest("[role=status]") as HTMLElement;
    // 제목 바로 아래입니다.
    expect(banner.previousElementSibling).toContainElement(
      screen.getByRole("heading", { level: 1 }),
    );
    await user.click(within(banner).getByRole("button", { name: "닫기" }));
    expect(onDismissGuide).toHaveBeenCalledTimes(1);

    // 띠의 props 없이 그리면 띠가 없습니다.
    view.unmount();
    setup();
    expect(screen.queryByText(/떠 있는 것을 등록하는 길은 둘입니다/)).not.toBeInTheDocument();
  });

  it("돌아간 의견의 줄은 삭제 확인이 열려도 취소해도 남고, 지우는 요청을 보낼 때 사라진다", async () => {
    const user = userEvent.setup();
    const free = deviceView({ name: "demo-free", kind: "server", scope: "company" });
    const line = /^올려도 됨이던 의견 2개가 알리기만으로 돌아갔습니다\./;
    const path = "/api/devices/demo-free";
    const hold = holdReply(
      (method, p) => {
        if (method === "PUT" && p === path) return { body: { ...free, opinionsReverted: 2 } };
        if (method === "DELETE" && p === path) return { status: 204 };
      },
      "DELETE",
      path,
    );
    const { writes } = setup({ ...EMPTY_CONFIG, devices: [free] }, hold.handle);
    await user.click(screen.getByRole("button", { name: "demo-free 수정" }));
    const edit = within(await screen.findByRole("dialog"));
    await user.selectOptions(edit.getByLabelText("구분"), "개인");
    await user.click(edit.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    const devices = () => within(screen.getByRole("region", { name: "장비" }));
    expect(devices().getByText(line)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "demo-free 삭제" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(devices().getByText(line)).toBeInTheDocument();
    await user.click(dialog.getByRole("button", { name: "취소" }));
    expect(devices().getByText(line)).toBeInTheDocument();

    hold.hold();
    await user.click(screen.getByRole("button", { name: "demo-free 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() => expect(hold.held()).toBe(true));
    expect(devices().queryByText(line)).not.toBeInTheDocument();
    hold.release();
    await waitFor(() => expect(writes()).toContain(`DELETE ${path}`));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await waitFor(() => expect(devices().getByRole("heading", { name: "장비" })).toHaveFocus());
  });
});
